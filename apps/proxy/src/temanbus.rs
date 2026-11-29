use crate::crypto::AesKey;
use crate::socket_bridge::{
    de_num, now_unix, operator_offset, room, LiveCache, RawBus, UpstreamHealth,
};
use anyhow::anyhow;
use rust_socketio::{
    asynchronous::{Client, ClientBuilder},
    Event, Payload, TransportType,
};
use serde::Deserialize;
use serde_json::{json, Value};
use socketioxide::SocketIo;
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
                            let _ = cache.ingest(pref, raw_bus, now);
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
                                if let Some(bus) = cache.ingest(pref, raw, now) {
                                    let _ = io.to(room(pref)).emit("bus", &bus);
                                }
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
}
