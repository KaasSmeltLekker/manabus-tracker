use crate::admin::norm_code;
use crate::crypto::AesKey;
use crate::socket_bridge::{
    broadcast_bus, de_num, now_unix, operator_offset, prefix_corridor_code, prefix_stop_id,
    LiveCache, RawBus, UpstreamHealth,
};
use anyhow::anyhow;
use rust_socketio::{
    asynchronous::{Client, ClientBuilder},
    Event, Payload, TransportType,
};
use serde::Deserialize;
use serde_json::{json, Value};
use socketioxide::SocketIo;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};

pub(crate) const TEMANBUS_PREFS: &[(&str, &str)] = &[
    ("59", "3"),
    ("60", "8"),
    ("61", "27"),
    ("63", "26"),
    ("64", "44"),
    ("71", "29"),
    ("100", "59"),
];

const USER_AGENT: &str = "okhttp/5.0.0-alpha.2";
const NGI_TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
const STREAM_SILENCE_S: i64 = 90;
const STREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_DISCONNECT_TIMEOUT: Duration = Duration::from_secs(5);

struct StreamConfig {
    api_base: String,
    user: Option<String>,
    pass: Option<String>,
    key: Option<String>,
}

pub(crate) struct TemanBusClient {
    http: reqwest::Client,
    fms_api_base: String,
    key: AesKey,
    stream: Option<StreamConfig>,
    token_cache: RwLock<Option<(String, Instant)>>,
    token_refresh_lock: Mutex<()>,
}

#[derive(Deserialize, Debug)]
struct RawTemanBus {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    gps_sn: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    nopol: Option<String>,
    #[serde(default, deserialize_with = "de_num")]
    lat: Option<f64>,
    #[serde(default, deserialize_with = "de_num")]
    lon: Option<f64>,
    #[serde(default, deserialize_with = "de_num")]
    direction: Option<f64>,
    #[serde(default, deserialize_with = "de_num")]
    speed: Option<f64>,
    #[serde(default)]
    kor: Option<String>,
    #[serde(default)]
    toward: Option<String>,
    #[serde(default)]
    stime: Option<String>,
    #[serde(default)]
    gps_time: Option<String>,
    #[serde(default, deserialize_with = "de_num")]
    ago: Option<f64>,
    #[serde(default)]
    new_shel_t: Option<String>,
    #[serde(default)]
    old_shel_t: Option<String>,
}

impl RawTemanBus {
    fn into_raw_bus(self) -> Option<RawBus> {
        let id = self
            .id
            .or(self.gps_sn)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        Some(RawBus {
            id,
            name: self.name,
            plate_number: self.nopol,
            lat: self.lat,
            lng: self.lon,
            angle: self.direction,
            speed: self.speed,
            kor: self.kor,
            toward: self.toward,
            dt_server: self.stime.or(self.gps_time),
            ago: self.ago,
            passenger: None,
            new_shel_t: self.new_shel_t,
            old_shel_t: self.old_shel_t,
            color: None,
            route_name: None,
            vehicle_type: None,
        })
    }
}

fn read_trimmed_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn ensure_trailing_slash(raw: String) -> String {
    if raw.ends_with('/') {
        raw
    } else {
        format!("{raw}/")
    }
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + i64::from(m <= 2), m, d)
}

fn format_wib_timestamp(unix_s: i64) -> String {
    let local = unix_s + 7 * 3600;
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let h = rem / 3600;
    let mi = (rem % 3600) / 60;
    let se = rem % 60;
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{se:02}")
}

fn decrypt_or_json(key: &AesKey, body: &str) -> anyhow::Result<Value> {
    if let Ok(parsed) = serde_json::from_str::<Value>(body) {
        return Ok(parsed);
    }
    let plaintext = key.decrypt_from_b64(body.trim())?;
    Ok(serde_json::from_str::<Value>(&plaintext)?)
}

impl TemanBusClient {
    pub(crate) fn from_env(http: reqwest::Client) -> Option<Arc<Self>> {
        let fms_api_base = ensure_trailing_slash(read_trimmed_env("TEMANBUS_FMS_API_BASE")?);
        let secret = match read_trimmed_env("TEMANBUS_KEY") {
            Some(s) => s,
            None => {
                tracing::warn!("TEMANBUS_FMS_API_BASE is set without TEMANBUS_KEY; Teman Bus disabled");
                return None;
            }
        };
        let key = match AesKey::from_secret(&secret) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!("invalid TEMANBUS_KEY: {e}; Teman Bus disabled");
                return None;
            }
        };
        let stream = read_trimmed_env("TEMANBUS_STREAM_API_BASE").map(|base| StreamConfig {
            api_base: ensure_trailing_slash(base),
            user: read_trimmed_env("TEMANBUS_STREAM_USER"),
            pass: read_trimmed_env("TEMANBUS_STREAM_PASS"),
            key: read_trimmed_env("TEMANBUS_STREAM_KEY"),
        });
        tracing::info!(
            stream_enabled = stream.is_some(),
            "Teman Bus upstream integration enabled"
        );
        Some(Arc::new(Self {
            http,
            fms_api_base,
            key,
            stream,
            token_cache: RwLock::new(None),
            token_refresh_lock: Mutex::new(()),
        }))
    }

    pub(crate) fn stream_api_base(&self) -> Option<&str> {
        self.stream.as_ref().map(|s| s.api_base.as_str())
    }

    async fn invalidate_token(&self) {
        let mut guard = self.token_cache.write().await;
        *guard = None;
    }

    async fn get_ngi_token(&self) -> anyhow::Result<String> {
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, fetched_at)) = guard.as_ref() {
                if fetched_at.elapsed() < NGI_TOKEN_TTL {
                    return Ok(tok.clone());
                }
            }
        }
        let _refresh_guard = self.token_refresh_lock.lock().await;
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, fetched_at)) = guard.as_ref() {
                if fetched_at.elapsed() < NGI_TOKEN_TTL {
                    return Ok(tok.clone());
                }
            }
        }

        let ts = format_wib_timestamp(now_unix());
        let sig_resp = self
            .http
            .get(format!("{}tokenencryption/signature", self.fms_api_base))
            .header("User-Agent", USER_AGENT)
            .header("X-TIMESTAMP", &ts)
            .send()
            .await?;
        if !sig_resp.status().is_success() {
            anyhow::bail!("temanbus signature status {}", sig_resp.status());
        }
        let sig_body = sig_resp.text().await?;
        let sig_json = decrypt_or_json(&self.key, &sig_body)?;
        let signature = sig_json["signature"]
            .as_str()
            .ok_or_else(|| anyhow!("missing signature in temanbus response"))?;

        let enc_body = self.key.encrypt_to_b64(&format!("signature={signature}"));
        let jwt_resp = self
            .http
            .post(format!("{}tokenencryption/jwt", self.fms_api_base))
            .header("User-Agent", USER_AGENT)
            .header("X-TIMESTAMP", &ts)
            .header("Content-Type", "text/plain")
            .body(enc_body)
            .send()
            .await?;
        if !jwt_resp.status().is_success() {
            anyhow::bail!("temanbus jwt status {}", jwt_resp.status());
        }
        let jwt_body = jwt_resp.text().await?;
        let jwt_json = decrypt_or_json(&self.key, &jwt_body)?;
        let token = jwt_json["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("missing token in temanbus jwt response"))?;
        let mut guard = self.token_cache.write().await;
        *guard = Some((token.clone(), Instant::now()));
        Ok(token)
    }

    async fn post_fms(&self, endpoint: &str, bts_id: &str, pref: &str) -> anyhow::Result<Value> {
        let token = self.get_ngi_token().await?;
        let body = self
            .key
            .encrypt_to_b64(&format!("bts_id={bts_id}&pref={pref}"));
        let resp = self
            .http
            .post(format!("{}{endpoint}", self.fms_api_base))
            .header("User-Agent", USER_AGENT)
            .header("X-NGI-TOKEN", token)
            .header("Content-Type", "text/plain")
            .body(body)
            .send()
            .await?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            self.invalidate_token().await;
            anyhow::bail!("temanbus fms auth status {status}");
        }
        if !status.is_success() {
            anyhow::bail!("temanbus fms status {status}");
        }
        let text = resp.text().await?;
        decrypt_or_json(&self.key, &text)
    }

    pub(crate) async fn fetch_routes(&self, bts_id: &str, pref: &str) -> anyhow::Result<Value> {
        self.post_fms("v3/getBtsRouteKota", bts_id, pref).await
    }

    pub(crate) async fn fetch_stops(&self, bts_id: &str, pref: &str) -> anyhow::Result<Value> {
        self.post_fms("v3/getAllBtsBusStopv2", bts_id, pref).await
    }

    pub(crate) async fn seed_snapshots(&self, cache: &LiveCache) {
        let Some(stream) = self.stream.as_ref() else {
            return;
        };
        let (Some(user), Some(pass), Some(stream_key)) = (
            stream.user.as_deref(),
            stream.pass.as_deref(),
            stream.key.as_deref(),
        ) else {
            return;
        };

        for &(pref, _) in TEMANBUS_PREFS {
            let payload = json!({
                "kor": "",
                "group_nm": "",
                "key": stream_key,
                "poName": "",
                "pref": pref,
                "route_id": "",
                "jenroute": "BTS",
            });
            let resp = self
                .http
                .post(format!("{}api/btsmobileFindByPref", stream.api_base))
                .header("User-Agent", USER_AGENT)
                .basic_auth(user, Some(pass))
                .json(&payload)
                .send()
                .await;
            let Ok(resp) = resp else {
                tracing::warn!(%pref, "temanbus snapshot request failed");
                continue;
            };
            if !resp.status().is_success() {
                tracing::warn!(%pref, status = %resp.status(), "temanbus snapshot bad status");
                continue;
            }
            let Ok(val) = resp.json::<Value>().await else {
                tracing::warn!(%pref, "temanbus snapshot invalid json");
                continue;
            };
            let now = now_unix();
            if let Some(rows) = val.get("data").and_then(Value::as_array) {
                for row in rows {
                    if let Ok(parsed) = serde_json::from_value::<RawTemanBus>(row.clone()) {
                        if let Some(raw_bus) = parsed.into_raw_bus() {
                            ingest_temanbus_live(None, cache, pref, raw_bus, now);
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn spawn_stream(
    client: Arc<TemanBusClient>,
    io: SocketIo,
    cache: LiveCache,
    health: UpstreamHealth,
) {
    let Some(url) = client.stream_api_base().map(|s| s.trim_end_matches('/').to_string()) else {
        return;
    };
    tokio::spawn(async move {
        let last_event = Arc::new(AtomicI64::new(now_unix()));
        let mut retry_delay_s: u64 = 2;
        loop {
            client.seed_snapshots(&cache).await;
            match tokio::time::timeout(
                STREAM_CONNECT_TIMEOUT,
                connect_stream(&url, io.clone(), cache.clone(), last_event.clone(), health.clone()),
            )
            .await
            {
                Ok(Ok(socket)) => {
                    retry_delay_s = 2;
                    last_event.store(now_unix(), Ordering::Relaxed);
                    loop {
                        tokio::time::sleep(Duration::from_secs(15)).await;
                        let silent = now_unix() - last_event.load(Ordering::Relaxed);
                        if silent > STREAM_SILENCE_S {
                            tracing::warn!(silent, "temanbus stream silent, reconnecting");
                            health.set_connected(false);
                            let _ = tokio::time::timeout(
                                STREAM_DISCONNECT_TIMEOUT,
                                socket.disconnect(),
                            )
                            .await;
                            break;
                        }
                    }
                }
                Ok(Err(e)) => {
                    health.set_connected(false);
                    tracing::error!("temanbus stream connect failed: {e:#}, retrying in {retry_delay_s}s");
                    tokio::time::sleep(Duration::from_secs(retry_delay_s)).await;
                    retry_delay_s = (retry_delay_s * 2).min(30);
                }
                Err(_) => {
                    health.set_connected(false);
                    tracing::warn!("temanbus stream connect timed out, retrying in {retry_delay_s}s");
                    tokio::time::sleep(Duration::from_secs(retry_delay_s)).await;
                    retry_delay_s = (retry_delay_s * 2).min(30);
                }
            }
        }
    });
}

async fn connect_stream(
    url: &str,
    io: SocketIo,
    cache: LiveCache,
    last_event: Arc<AtomicI64>,
    health: UpstreamHealth,
) -> anyhow::Result<Client> {
    let close_last_event = last_event.clone();
    let connect_health = health.clone();
    let close_health = health.clone();
    let event_health = health;
    let client = ClientBuilder::new(url)
        .transport_type(TransportType::Websocket)
        .reconnect(true)
        .reconnect_on_disconnect(true)
        .on(Event::Connect, move |_, _| {
            let connect_health = connect_health.clone();
            Box::pin(async move {
                connect_health.set_connected(true);
                tracing::info!("temanbus stream socket connected");
            })
        })
        .on(Event::Close, move |_, _| {
            let close_last_event = close_last_event.clone();
            let close_health = close_health.clone();
            Box::pin(async move {
                close_last_event.store(0, Ordering::Relaxed);
                close_health.set_connected(false);
                close_health.reset_event();
                tracing::warn!("temanbus stream socket closed");
            })
        })
        .on(Event::Error, |p, _| {
            Box::pin(async move { tracing::warn!(?p, "temanbus stream socket error") })
        })
        .on_any(move |event, payload, _| {
            let (io, cache, last_event, event_health) = (
                io.clone(),
                cache.clone(),
                last_event.clone(),
                event_health.clone(),
            );
            Box::pin(async move {
                let name = event.as_str();
                let Some(pref) = name.strip_prefix("BTS-") else { return };
                let now = now_unix();
                last_event.store(now, Ordering::Relaxed);
                event_health.mark_event(now);
                event_health.set_connected(true);
                if operator_offset(pref).is_none() {
                    return;
                }
                let Payload::Text(values) = payload else { return };
                for v in values {
                    match serde_json::from_value::<RawTemanBus>(v) {
                        Ok(parsed) => {
                            if let Some(raw) = parsed.into_raw_bus() {
                                ingest_temanbus_live(Some(&io), &cache, pref, raw, now);
                            }
                        }
                        Err(e) => tracing::debug!(%pref, "unparseable temanbus event: {e}"),
                    }
                }
            })
        })
        .connect()
        .await?;
    Ok(client)
}

pub(crate) fn ingest_temanbus_live(
    io: Option<&SocketIo>,
    cache: &LiveCache,
    pref: &str,
    mut raw: RawBus,
    now: i64,
) {
    if pref == "64" {
        let mut bg_raw = raw.clone();
        bg_raw.new_shel_t = prefix_stop_id("tm", bg_raw.new_shel_t);
        bg_raw.old_shel_t = prefix_stop_id("tm", bg_raw.old_shel_t);
        if let Some(bg_bus) = cache.ingest("13", bg_raw, now) {
            if let Some(io) = io {
                broadcast_bus(io, &bg_bus);
            }
        }
    } else if pref == "61" {
        raw.kor = prefix_corridor_code("BKL", raw.kor);
        raw.new_shel_t = prefix_stop_id("bkl", raw.new_shel_t);
        raw.old_shel_t = prefix_stop_id("bkl", raw.old_shel_t);
    }
    if let Some(bus) = cache.ingest(pref, raw, now) {
        if let Some(io) = io {
            broadcast_bus(io, &bus);
        }
    }
}

pub(crate) fn bts_id_for_pref(pref: &str) -> Option<&'static str> {
    TEMANBUS_PREFS
        .iter()
        .find_map(|&(p, bts)| (p == pref).then_some(bts))
}

fn row_str(row: &Value, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(s) = row.get(k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn opt_str_field(row: &Value, keys: &[&str]) -> Option<String> {
    let s = row_str(row, keys);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn id_string(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

struct GroupedCorridor {
    id: Value,
    kor: String,
    route_name: String,
    origin: String,
    toward: String,
    jam_operasional: Option<String>,
    color: Option<String>,
    points_a: Option<String>,
    points_b: Option<String>,
}

pub(crate) fn routes_to_corridors(raw: &Value, pref: &str) -> Value {
    let rows = raw
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, GroupedCorridor> = HashMap::new();
    for row in rows {
        let kor = row_str(row, &["kor", "kode", "corridor", "route_code"]);
        if kor.is_empty() {
            continue;
        }
        let key = norm_code(&kor);
        if let Some(acc) = grouped.get_mut(&key) {
            if acc.points_b.is_none() {
                acc.points_b = opt_str_field(row, &["points", "points_b"]);
            }
            continue;
        }
        let route_id_str = id_string(row.get("route_id"));
        let id = if !route_id_str.is_empty() {
            Value::String(route_id_str)
        } else {
            let fallback = id_string(row.get("id"));
            if fallback.is_empty() {
                Value::Null
            } else {
                Value::String(fallback)
            }
        };
        let route_name = row_str(row, &["route", "route_name"]);
        grouped.insert(
            key.clone(),
            GroupedCorridor {
                id,
                kor: kor.clone(),
                route_name: if route_name.is_empty() {
                    kor
                } else {
                    route_name
                },
                origin: row_str(row, &["origin"]),
                toward: row_str(row, &["toward"]),
                jam_operasional: opt_str_field(row, &["jam_ops", "jam_operasional"]),
                color: opt_str_field(row, &["color"]),
                points_a: opt_str_field(row, &["points", "points_a"]),
                points_b: opt_str_field(row, &["points_b"]),
            },
        );
        order.push(key);
    }
    let data: Vec<Value> = order
        .into_iter()
        .filter_map(|key| grouped.remove(&key))
        .map(|acc| {
            json!({
                "id": acc.id,
                "kor": acc.kor,
                "route_name": acc.route_name,
                "origin": acc.origin,
                "toward": acc.toward,
                "jam_operasional": acc.jam_operasional,
                "color": acc.color,
                "points_a": acc.points_a,
                "points_b": acc.points_b,
                "pref": pref,
            })
        })
        .collect();
    json!({ "data": data })
}

pub(crate) fn route_corridor_stops(
    routes: &Value,
    stops: &Value,
    kor: &str,
    origin: &str,
    toward: &str,
) -> Value {
    let target_norm = norm_code(kor);
    let route_rows = routes
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let legs: Vec<&Value> = route_rows
        .iter()
        .filter(|row| {
            let code = row_str(row, &["kor", "kode", "corridor", "route_code"]);
            !code.is_empty() && norm_code(&code) == target_norm
        })
        .collect();
    let want_origin = origin.trim();
    let want_toward = toward.trim();
    let matched_leg = legs
        .iter()
        .copied()
        .find(|row| {
            let o = row_str(row, &["origin"]);
            let t = row_str(row, &["toward"]);
            o.eq_ignore_ascii_case(want_origin) && t.eq_ignore_ascii_case(want_toward)
        })
        .or_else(|| {
            if want_toward.is_empty() {
                None
            } else {
                legs.iter()
                    .copied()
                    .find(|row| row_str(row, &["toward"]).eq_ignore_ascii_case(want_toward))
            }
        })
        .or_else(|| {
            if legs.len() >= 2
                && !want_origin.is_empty()
                && !want_toward.is_empty()
                && row_str(legs[0], &["origin"]).eq_ignore_ascii_case(want_toward)
                && row_str(legs[0], &["toward"]).eq_ignore_ascii_case(want_origin)
            {
                Some(legs[1])
            } else if legs.len() == 1 && want_origin.is_empty() && want_toward.is_empty() {
                Some(legs[0])
            } else {
                None
            }
        });
    let Some(leg) = matched_leg else {
        return json!({ "data": [] });
    };
    let fleet_route_id = id_string(leg.get("id"));
    if fleet_route_id.is_empty() {
        return json!({ "data": [] });
    }
    let stop_rows = stops
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let data: Vec<Value> = stop_rows
        .iter()
        .filter(|row| id_string(row.get("fleet_route_id")) == fleet_route_id)
        .cloned()
        .collect();
    json!({ "data": data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_wib_timestamp_correctly() {
        assert_eq!(format_wib_timestamp(0), "1970-01-01 07:00:00");
        assert_eq!(format_wib_timestamp(1_795_092_079), "2026-11-19 19:41:19");
    }

    #[test]
    fn decrypt_or_json_handles_plain_and_encrypted() {
        let key = AesKey::from_secret("0123456789abcdef0123456789abcdef").unwrap();
        let plain = decrypt_or_json(&key, r#"{"token":"abc"}"#).unwrap();
        assert_eq!(plain["token"], "abc");

        let enc = key.encrypt_to_b64(r#"{"signature":"sig123"}"#);
        let decoded = decrypt_or_json(&key, &enc).unwrap();
        assert_eq!(decoded["signature"], "sig123");
    }

    #[test]
    fn converts_raw_temanbus_to_raw_bus() {
        let json_str = r#"{"ago":"3","direction":"110","gps_sn":"869066065357411","gps_time":"2026-11-29 09:28:44","id":"869066065357411","kor":"K1BM","lat":-7.410479,"lon":109.155991,"name":"TB I 07","new_shel_t":"0037545","nopol":"R 7297 OA","old_shel_t":"0037544","pref":"59","speed":38,"stime":"2026-11-29 09:28:44","toward":"TERMINAL PASAR PON"}"#;
        let parsed: RawTemanBus = serde_json::from_str(json_str).unwrap();
        let bus = parsed.into_raw_bus().unwrap();
        assert_eq!(bus.id, "869066065357411");
        assert_eq!(bus.name.as_deref(), Some("TB I 07"));
        assert_eq!(bus.plate_number.as_deref(), Some("R 7297 OA"));
        assert_eq!(bus.lng, Some(109.155991));
        assert_eq!(bus.angle, Some(110.0));
        assert_eq!(bus.dt_server.as_deref(), Some("2026-11-29 09:28:44"));
        assert!(bus.passenger.is_none());
    }

    #[test]
    fn converts_temanbus_routes_and_matches_leg_stops() {
        assert_eq!(bts_id_for_pref("63"), Some("26"));
        assert_eq!(bts_id_for_pref("3501"), None);

        let routes = json!({
            "data": [
                {
                    "id": "2122",
                    "route_id": "2122",
                    "kor": "FD-1",
                    "color": "#22b473",
                    "points": "abc_a",
                    "route": "Simpang Soetta Kircon - Pasar Baru ABC",
                    "origin": "Simpang Soetta Kiaracondong 2",
                    "toward": "Pasar Baru ABC",
                    "jam_ops": "04:30 - 20:00"
                },
                {
                    "id": "2123",
                    "route_id": "2123",
                    "kor": "FD-1",
                    "color": "#22b473",
                    "points": "abc_b",
                    "route": "Simpang Soetta Kircon - Pasar Baru ABC",
                    "origin": "Pasar Baru ABC",
                    "toward": "Simpang Soetta Kiaracondong",
                    "jam_ops": "04:30 - 20:00"
                }
            ]
        });
        let corridors = routes_to_corridors(&routes, "63");
        let list = corridors["data"].as_array().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["kor"], "FD-1");
        assert_eq!(list[0]["points_a"], "abc_a");
        assert_eq!(list[0]["points_b"], "abc_b");
        assert_eq!(list[0]["pref"], "63");

        let stops = json!({
            "data": [
                { "sh_id": "s1", "fleet_route_id": "2122", "sh_name": "Stop A" },
                { "sh_id": "s2", "fleet_route_id": "2123", "sh_name": "Stop B" }
            ]
        });
        let leg_a = route_corridor_stops(
            &routes,
            &stops,
            "FD-1",
            "Simpang Soetta Kiaracondong 2",
            "Pasar Baru ABC",
        );
        assert_eq!(leg_a["data"].as_array().unwrap().len(), 1);
        assert_eq!(leg_a["data"][0]["sh_id"], "s1");

        let leg_b = route_corridor_stops(
            &routes,
            &stops,
            "FD-1",
            "Pasar Baru ABC",
            "Simpang Soetta Kiaracondong 2",
        );
        assert_eq!(leg_b["data"].as_array().unwrap().len(), 1);
        assert_eq!(leg_b["data"][0]["sh_id"], "s2");
    }

    #[test]
    fn mirrors_trans_musi_into_bg_and_prefixes_bkl_for_da() {
        let cache = LiveCache::default();
        let now = 1_796_000_000;
        let tm_bus: RawTemanBus = serde_json::from_str(
            r#"{"id":"tm-1","kor":"K2P","lat":-2.97,"lon":104.73,"ago":1,"new_shel_t":"0041234"}"#,
        )
        .unwrap();
        ingest_temanbus_live(None, &cache, "64", tm_bus.into_raw_bus().unwrap(), now);
        let bg = cache.snapshot("13", now);
        assert_eq!(bg.len(), 1);
        assert_eq!(bg[0].corridor.as_deref(), Some("K2P"));
        assert_eq!(bg[0].next_halte.as_deref(), Some("tm:0041234"));
        assert_eq!(cache.snapshot("64", now).len(), 1);

        let bkl_bus: RawTemanBus = serde_json::from_str(
            r#"{"id":"bkl-1","kor":"K2","lat":-3.42,"lon":114.71,"ago":1,"new_shel_t":"0049999"}"#,
        )
        .unwrap();
        ingest_temanbus_live(None, &cache, "61", bkl_bus.into_raw_bus().unwrap(), now);
        let da = cache.snapshot("61", now);
        assert_eq!(da.len(), 1);
        assert_eq!(da[0].corridor.as_deref(), Some("BKL-K2"));
        assert_eq!(da[0].next_halte.as_deref(), Some("bkl:0049999"));
    }
}
