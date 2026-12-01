use crate::admin::norm_code;
use crate::crypto::AesKey;
use crate::socket_bridge::{broadcast_bus, now_unix, LiveCache, RawBus};
use anyhow::anyhow;
use serde_json::{json, Value};
use socketioxide::SocketIo;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};

const USER_AGENT: &str = "okhttp/5.0.0-alpha.2";
const TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
const SOCKET_JWT_TTL: Duration = Duration::from_secs(20 * 60);
const POLL_INTERVAL: Duration = Duration::from_secs(5);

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

fn encode_form_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decrypt_or_json(key: &AesKey, body: &str) -> anyhow::Result<Value> {
    if let Ok(parsed) = serde_json::from_str::<Value>(body) {
        return Ok(parsed);
    }
    let plaintext = key.decrypt_from_b64(body.trim())?;
    Ok(serde_json::from_str::<Value>(&plaintext)?)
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

struct SocketConfig {
    api_base: String,
    key: AesKey,
    key_bus_gps: String,
}

pub(crate) struct BaliClient {
    http: reqwest::Client,
    gps_api_base: String,
    gps_key: AesKey,
    socket: Option<SocketConfig>,
    token_cache: RwLock<Option<(String, Instant)>>,
    token_lock: Mutex<()>,
    jwt_cache: RwLock<Option<(String, Instant)>>,
    jwt_lock: Mutex<()>,
}

impl BaliClient {
    pub(crate) fn from_env(http: reqwest::Client) -> Option<Arc<Self>> {
        let gps_api_base = ensure_trailing_slash(read_trimmed_env("BALI_GPS_API_BASE")?);
        let secret = match read_trimmed_env("BALI_GPS_KEY") {
            Some(s) => s,
            None => {
                tracing::warn!("BALI_GPS_API_BASE is set without BALI_GPS_KEY; Bali client disabled");
                return None;
            }
        };
        let gps_key = match AesKey::from_secret(&secret) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!("invalid BALI_GPS_KEY: {e}; Bali client disabled");
                return None;
            }
        };
        let socket = read_trimmed_env("BALI_SOCKET_API_BASE").and_then(|base| {
            let sk = read_trimmed_env("BALI_SOCKET_KEY")?;
            let key = AesKey::from_secret(&sk).ok()?;
            let key_bus_gps = read_trimmed_env("BALI_KEY_BUS_GPS")?;
            Some(SocketConfig {
                api_base: ensure_trailing_slash(base),
                key,
                key_bus_gps,
            })
        });
        tracing::info!(
            socket_enabled = socket.is_some(),
            "Bali (14/15/19 merged) upstream integration enabled"
        );
        Some(Arc::new(Self {
            http,
            gps_api_base,
            gps_key,
            socket,
            token_cache: RwLock::new(None),
            token_lock: Mutex::new(()),
            jwt_cache: RwLock::new(None),
            jwt_lock: Mutex::new(()),
        }))
    }

    async fn get_gps_token(&self) -> anyhow::Result<String> {
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, fetched)) = guard.as_ref() {
                if fetched.elapsed() < TOKEN_TTL {
                    return Ok(tok.clone());
                }
            }
        }
        let _lock = self.token_lock.lock().await;
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, fetched)) = guard.as_ref() {
                if fetched.elapsed() < TOKEN_TTL {
                    return Ok(tok.clone());
                }
            }
        }
        let resp = self
            .http
            .get(format!("{}getToken", self.gps_api_base))
            .header("User-Agent", USER_AGENT)
            .header("Content-Type", "application/json")
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("bali getToken status {}", resp.status());
        }
        let body = resp.text().await?;
        let parsed = decrypt_or_json(&self.gps_key, &body)?;
        let token = parsed["data"]["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("missing token in bali getToken"))?;
        let mut guard = self.token_cache.write().await;
        *guard = Some((token.clone(), Instant::now()));
        Ok(token)
    }

    async fn invalidate_gps_token(&self) {
        *self.token_cache.write().await = None;
    }

    async fn post_gps(&self, endpoint: &str, form: &str) -> anyhow::Result<Value> {
        for attempt in 0..2 {
            let token = self.get_gps_token().await?;
            let body = self.gps_key.encrypt_to_b64(form);
            let resp = self
                .http
                .post(format!("{}{endpoint}", self.gps_api_base))
                .header("User-Agent", USER_AGENT)
                .header("Content-Type", "application/json")
                .bearer_auth(token)
                .body(body)
                .send()
                .await?;
            let status = resp.status();
            if (status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN)
                && attempt == 0
            {
                self.invalidate_gps_token().await;
                continue;
            }
            if !status.is_success() {
                anyhow::bail!("bali {endpoint} status {status}");
            }
            let text = resp.text().await?;
            return decrypt_or_json(&self.gps_key, &text);
        }
        anyhow::bail!("bali {endpoint} auth failed")
    }

    pub(crate) async fn fetch_corridors(&self) -> anyhow::Result<Value> {
        let raw = self.post_gps("getCorridor", "pref=15").await?;
        Ok(normalize_bali_corridors(&raw))
    }

    pub(crate) async fn fetch_stops(&self) -> anyhow::Result<Value> {
        let raw = self.post_gps("getAllRoutes", "pref=15").await?;
        Ok(normalize_bali_stops(&raw))
    }

    pub(crate) async fn fetch_route_corridor(
        &self,
        kor: &str,
        origin: &str,
        toward: &str,
        upstream_pref: &str,
    ) -> anyhow::Result<Value> {
        let form = format!(
            "kor={}&origin={}&toward={}&pref={}",
            encode_form_component(kor),
            encode_form_component(origin),
            encode_form_component(toward),
            encode_form_component(upstream_pref),
        );
        let raw = self.post_gps("getRoutes", &form).await?;
        Ok(unwrap_bali_leg_stops(&raw))
    }

    async fn get_socket_jwt(&self) -> anyhow::Result<String> {
        let sock = self
            .socket
            .as_ref()
            .ok_or_else(|| anyhow!("bali socket not configured"))?;
        {
            let guard = self.jwt_cache.read().await;
            if let Some((jwt, fetched)) = guard.as_ref() {
                if fetched.elapsed() < SOCKET_JWT_TTL {
                    return Ok(jwt.clone());
                }
            }
        }
        let _lock = self.jwt_lock.lock().await;
        {
            let guard = self.jwt_cache.read().await;
            if let Some((jwt, fetched)) = guard.as_ref() {
                if fetched.elapsed() < SOCKET_JWT_TTL {
                    return Ok(jwt.clone());
                }
            }
        }
        let raw_json = serde_json::to_string(&json!({
            "email": "user@mail.com",
            "id": "0",
        }))?;
        let cipher_b64 = sock.key.encrypt_to_b64(&raw_json);
        let resp = self
            .http
            .post(format!("{}api/authToken", sock.api_base))
            .header("User-Agent", USER_AGENT)
            .json(&json!({ "value": cipher_b64 }))
            .send()
            .await?;
        if !resp.status().is_success() {
            anyhow::bail!("bali socket authToken status {}", resp.status());
        }
        let text = resp.text().await?;
        let parsed = decrypt_or_json(&sock.key, &text)?;
        let jwt = parsed["data"]["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("missing token in bali socket authToken"))?;
        *self.jwt_cache.write().await = Some((jwt.clone(), Instant::now()));
        Ok(jwt)
    }

    async fn poll_buses_once(&self, io: &SocketIo, cache: &LiveCache) -> anyhow::Result<usize> {
        let sock = self
            .socket
            .as_ref()
            .ok_or_else(|| anyhow!("bali socket not configured"))?;
        let raw_json = serde_json::to_string(&json!({
            "key": sock.key_bus_gps,
            "pref": "15",
        }))?;
        let cipher_b64 = sock.key.encrypt_to_b64(&raw_json);
        for attempt in 0..2 {
            let jwt = self.get_socket_jwt().await?;
            let resp = self
                .http
                .post(format!("{}api/findAll", sock.api_base))
                .header("User-Agent", USER_AGENT)
                .header("Authorization", jwt)
                .json(&json!({ "value": cipher_b64 }))
                .send()
                .await?;
            let status = resp.status();
            if (status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN)
                && attempt == 0
            {
                *self.jwt_cache.write().await = None;
                continue;
            }
            if !status.is_success() {
                anyhow::bail!("bali findAll status {status}");
            }
            let val: Value = resp.json().await?;
            let now = now_unix();
            let mut count = 0;
            if let Some(rows) = val.get("data").and_then(Value::as_array) {
                for row in rows {
                    if let Ok(raw_bus) = serde_json::from_value::<RawBus>(row.clone()) {
                        count += 1;
                        if let Some(bus) = cache.ingest("15", raw_bus, now) {
                            broadcast_bus(io, &bus);
                        }
                    }
                }
            }
            return Ok(count);
        }
        anyhow::bail!("bali findAll auth failed")
    }

    pub(crate) fn spawn_poller(self: Arc<Self>, io: SocketIo, cache: LiveCache) {
        if self.socket.is_none() {
            return;
        }
        tokio::spawn(async move {
            loop {
                if let Err(e) = self.poll_buses_once(&io, &cache).await {
                    tracing::warn!("bali live poll failed: {e:#}");
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        });
    }
}

pub(crate) fn bali_upstream_pref_for_kor(corridors_payload: &Value, kor: &str) -> String {
    let target = norm_code(kor);
    if let Some(rows) = corridors_payload.get("data").and_then(Value::as_array) {
        for row in rows {
            let code = row_str(row, &["kor", "kode", "corridor", "route_code"]);
            if !code.is_empty() && norm_code(&code) == target {
                let sp = row_str(row, &["source_pref", "pref"]);
                if !sp.is_empty() {
                    return sp;
                }
            }
        }
    }
    "15".to_string()
}

pub(crate) fn normalize_bali_corridors(raw: &Value) -> Value {
    let rows = raw
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let out: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut obj = row.as_object().cloned().unwrap_or_default();
            let orig_pref = row_str(row, &["pref"]);
            if !orig_pref.is_empty() {
                obj.insert("source_pref".into(), Value::String(orig_pref));
            }
            obj.insert("pref".into(), Value::String("15".into()));

            let existing_name = row_str(row, &["route_name", "name"]);
            if existing_name.is_empty() {
                let origin = row_str(row, &["origin"]);
                let toward = row_str(row, &["toward"]);
                let fallback = if !origin.is_empty() && !toward.is_empty() {
                    format!("{origin} - {toward}")
                } else {
                    row_str(row, &["trayek", "kor"])
                };
                obj.insert("route_name".into(), Value::String(fallback));
            } else {
                obj.insert("route_name".into(), Value::String(existing_name));
            }

            if obj
                .get("jam_operasional")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
            {
                let jam = row_str(row, &["jam_ops"]);
                if !jam.is_empty() {
                    obj.insert("jam_operasional".into(), Value::String(jam));
                }
            }
            Value::Object(obj)
        })
        .collect();
    json!({
        "status": raw.get("status").cloned().unwrap_or(json!(1)),
        "message": raw.get("message").cloned().unwrap_or(json!("Success")),
        "data": out,
    })
}

pub(crate) fn normalize_bali_stops(raw: &Value) -> Value {
    let rows = raw
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let out: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut obj = row.as_object().cloned().unwrap_or_default();
            obj.insert("pref".into(), Value::String("15".into()));
            Value::Object(obj)
        })
        .collect();
    json!({
        "status": raw.get("status").cloned().unwrap_or(json!(1)),
        "message": raw.get("message").cloned().unwrap_or(json!("Success")),
        "data": out,
    })
}

pub(crate) fn unwrap_bali_leg_stops(raw: &Value) -> Value {
    let data = raw.get("data");
    if let Some(arr) = data.and_then(Value::as_array) {
        return json!({
            "status": raw.get("status").cloned().unwrap_or(json!(1)),
            "message": raw.get("message").cloned().unwrap_or(json!("Success")),
            "data": arr,
        });
    }
    let route_rows = data
        .and_then(|d| d.get("route"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    json!({
        "status": raw.get("status").cloned().unwrap_or(json!(1)),
        "message": raw.get("message").cloned().unwrap_or(json!("Success")),
        "data": route_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        bali_upstream_pref_for_kor, normalize_bali_corridors, normalize_bali_stops,
        unwrap_bali_leg_stops,
    };
    use serde_json::json;

    #[test]
    fn normalizes_bali_corridors_and_preserves_source_pref() {
        let raw = json!({
            "status": 1,
            "message": "Success",
            "data": [
                {
                    "id": "328",
                    "kor": "S1",
                    "pref": "14",
                    "name": null,
                    "origin": "GOR Ngurah Rai",
                    "toward": "Garuda Wisnu Kencana",
                    "jam_operasional": "06:00 - 18:00"
                },
                {
                    "id": "353",
                    "kor": "I1",
                    "pref": "19",
                    "origin": "Mertasari",
                    "toward": "Segara Ayu",
                    "jam_ops": "06:00 - 22:00"
                }
            ]
        });
        let norm = normalize_bali_corridors(&raw);
        let rows = norm["data"].as_array().unwrap();
        assert_eq!(rows[0]["pref"], "15");
        assert_eq!(rows[0]["source_pref"], "14");
        assert_eq!(rows[0]["route_name"], "GOR Ngurah Rai - Garuda Wisnu Kencana");
        assert_eq!(rows[1]["pref"], "15");
        assert_eq!(rows[1]["source_pref"], "19");
        assert_eq!(rows[1]["jam_operasional"], "06:00 - 22:00");
        assert_eq!(bali_upstream_pref_for_kor(&norm, "S1"), "14");
        assert_eq!(bali_upstream_pref_for_kor(&norm, "I1"), "19");
        assert_eq!(bali_upstream_pref_for_kor(&norm, "K1B"), "15");
    }

    #[test]
    fn normalizes_bali_stops_and_unwraps_leg_route() {
        let stops = normalize_bali_stops(&json!({
            "data": [{ "sh_id": "0046014", "kor": "I1", "pref": "19" }]
        }));
        assert_eq!(stops["data"][0]["pref"], "15");

        let leg = unwrap_bali_leg_stops(&json!({
            "status": 1,
            "data": {
                "polyline": "abc",
                "route": [{ "sh_id": "0044220", "sh_name": "Gor Ngurah Rai" }]
            }
        }));
        let arr = leg["data"].as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["sh_id"], "0044220");
    }
}
