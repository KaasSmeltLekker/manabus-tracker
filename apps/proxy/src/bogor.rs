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

fn decrypt_or_json(key: &AesKey, body: &str) -> anyhow::Result<Value> {
    if let Ok(parsed) = serde_json::from_str::<Value>(body) {
        return Ok(parsed);
    }
    let plaintext = key.decrypt_from_b64(body.trim())?;
    Ok(serde_json::from_str::<Value>(&plaintext)?)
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

struct SocketConfig {
    api_base: String,
    key: AesKey,
    key_bus_gps: String,
}

pub(crate) struct BogorClient {
    http: reqwest::Client,
    fms_api_base: String,
    fms_key: AesKey,
    main_api: Option<(String, AesKey)>,
    socket: Option<SocketConfig>,
    token_cache: RwLock<Option<(String, Instant)>>,
    token_lock: Mutex<()>,
    jwt_cache: RwLock<Option<(String, Instant)>>,
    jwt_lock: Mutex<()>,
}

impl BogorClient {
    pub(crate) fn from_env(http: reqwest::Client) -> Option<Arc<Self>> {
        let fms_api_base = ensure_trailing_slash(read_trimmed_env("BOGOR_FMS_API_BASE")?);
        let secret = match read_trimmed_env("BOGOR_FMS_KEY") {
            Some(s) => s,
            None => {
                tracing::warn!("BOGOR_FMS_API_BASE is set without BOGOR_FMS_KEY; Bogor disabled");
                return None;
            }
        };
        let fms_key = match AesKey::from_secret(&secret) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!("invalid BOGOR_FMS_KEY: {e}; Bogor disabled");
                return None;
            }
        };
        let main_api = read_trimmed_env("BOGOR_MAIN_API_BASE").and_then(|base| {
            let mk = read_trimmed_env("BOGOR_MAIN_KEY")?;
            let key = AesKey::from_secret(&mk).ok()?;
            Some((ensure_trailing_slash(base), key))
        });
        let socket = read_trimmed_env("BOGOR_SOCKET_API_BASE").and_then(|base| {
            let sk = read_trimmed_env("BOGOR_SOCKET_KEY")?;
            let key = AesKey::from_secret(&sk).ok()?;
            let key_bus_gps = read_trimmed_env("BOGOR_KEY_BUS_GPS")?;
            Some(SocketConfig {
                api_base: ensure_trailing_slash(base),
                key,
                key_bus_gps,
            })
        });
        tracing::info!(
            socket_enabled = socket.is_some(),
            "Bogor (68 · BisKita Trans Pakuan) upstream integration enabled"
        );
        Some(Arc::new(Self {
            http,
            fms_api_base,
            fms_key,
            main_api,
            socket,
            token_cache: RwLock::new(None),
            token_lock: Mutex::new(()),
            jwt_cache: RwLock::new(None),
            jwt_lock: Mutex::new(()),
        }))
    }

    async fn mint_token_at(&self, base_url: &str, key: &AesKey) -> anyhow::Result<String> {
        let ts = format_wib_timestamp(now_unix());
        let sig_resp = self
            .http
            .get(format!("{base_url}tokenencryption/signature"))
            .header("User-Agent", USER_AGENT)
            .header("X-TIMESTAMP", &ts)
            .send()
            .await?;
        if !sig_resp.status().is_success() {
            anyhow::bail!("bogor signature status {}", sig_resp.status());
        }
        let sig_body = sig_resp.text().await?;
        let sig_json = decrypt_or_json(key, &sig_body)?;
        let signature = sig_json["signature"]
            .as_str()
            .ok_or_else(|| anyhow!("missing signature in bogor response"))?;

        let enc_body = key.encrypt_to_b64(&format!("signature={signature}"));
        let ts2 = format_wib_timestamp(now_unix());
        let jwt_resp = self
            .http
            .post(format!("{base_url}tokenencryption/jwt"))
            .header("User-Agent", USER_AGENT)
            .header("X-TIMESTAMP", &ts2)
            .header("Content-Type", "application/json")
            .body(enc_body)
            .send()
            .await?;
        if !jwt_resp.status().is_success() {
            anyhow::bail!("bogor jwt status {}", jwt_resp.status());
        }
        let jwt_body = jwt_resp.text().await?;
        let jwt_json = decrypt_or_json(key, &jwt_body)?;
        jwt_json["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("missing token in bogor jwt response"))
    }

    async fn get_ngi_token(&self) -> anyhow::Result<String> {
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
        let token = match self.mint_token_at(&self.fms_api_base, &self.fms_key).await {
            Ok(tok) => tok,
            Err(err) => {
                let Some((main_base, main_key)) = self.main_api.as_ref() else {
                    return Err(err);
                };
                self.mint_token_at(main_base, main_key).await?
            }
        };
        *self.token_cache.write().await = Some((token.clone(), Instant::now()));
        Ok(token)
    }

    async fn post_fms(&self, endpoint: &str) -> anyhow::Result<Value> {
        let body = self.fms_key.encrypt_to_b64("pref=68");
        for attempt in 0..2 {
            let token = self.get_ngi_token().await?;
            let resp = self
                .http
                .post(format!("{}{endpoint}", self.fms_api_base))
                .header("User-Agent", USER_AGENT)
                .header("X-NGI-TOKEN", token)
                .header("Content-Type", "application/json")
                .body(body.clone())
                .send()
                .await?;
            let status = resp.status();
            if (status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN)
                && attempt == 0
            {
                *self.token_cache.write().await = None;
                continue;
            }
            if !status.is_success() {
                anyhow::bail!("bogor fms {endpoint} status {status}");
            }
            let text = resp.text().await?;
            return decrypt_or_json(&self.fms_key, &text);
        }
        anyhow::bail!("bogor fms {endpoint} auth failed")
    }

    pub(crate) async fn fetch_routes(&self) -> anyhow::Result<Value> {
        self.post_fms("v3/getBtsRouteKota").await
    }

    pub(crate) async fn fetch_stops(&self) -> anyhow::Result<Value> {
        self.post_fms("v3/getAllBtsBusStopv2").await
    }

    async fn get_socket_jwt(&self) -> anyhow::Result<String> {
        let sock = self
            .socket
            .as_ref()
            .ok_or_else(|| anyhow!("bogor socket not configured"))?;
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
            anyhow::bail!("bogor socket authToken status {}", resp.status());
        }
        let text = resp.text().await?;
        let parsed = decrypt_or_json(&sock.key, &text)?;
        let jwt = parsed["data"]["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!("missing token in bogor socket authToken"))?;
        *self.jwt_cache.write().await = Some((jwt.clone(), Instant::now()));
        Ok(jwt)
    }

    async fn poll_buses_once(&self, io: &SocketIo, cache: &LiveCache) -> anyhow::Result<usize> {
        let sock = self
            .socket
            .as_ref()
            .ok_or_else(|| anyhow!("bogor socket not configured"))?;
        let raw_json = serde_json::to_string(&json!({
            "key": sock.key_bus_gps,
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
                anyhow::bail!("bogor findAll status {status}");
            }
            let val: Value = resp.json().await?;
            let now = now_unix();
            let mut count = 0;
            if let Some(rows) = val.get("data").and_then(Value::as_array) {
                for row in rows {
                    if let Ok(raw_bus) = serde_json::from_value::<RawBus>(row.clone()) {
                        count += 1;
                        if let Some(bus) = cache.ingest("68", raw_bus, now) {
                            broadcast_bus(io, &bus);
                        }
                    }
                }
            }
            return Ok(count);
        }
        anyhow::bail!("bogor findAll auth failed")
    }

    pub(crate) fn spawn_poller(self: Arc<Self>, io: SocketIo, cache: LiveCache) {
        if self.socket.is_none() {
            return;
        }
        tokio::spawn(async move {
            loop {
                if let Err(e) = self.poll_buses_once(&io, &cache).await {
                    tracing::warn!("bogor live poll failed: {e:#}");
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        });
    }
}
