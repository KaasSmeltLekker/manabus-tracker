use crate::socket_bridge::{
    broadcast_buses_batch, now_unix, LiveCache, RawBus, UpstreamHealth,
};
use anyhow::{anyhow, Context};
use axum::body::Bytes;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use socketioxide::SocketIo;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        client::IntoClientRequest,
        http::HeaderValue,
        Message as WsMessage,
    },
};

pub const JAKARTA_PREF: &str = "3101";

pub const BRT_CORRIDORS: &[&str] = &[
    "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14",
];

const ROYALTRANS_CORRIDORS: &[&str] = &[
    "1K", "1T", "1U", "6P", "B13", "B14", "D31", "D32", "S12", "S13", "S14", "S31",
];

const MAX_UPSTREAM_JSON_BYTES: usize = 16 * 1024 * 1024;
const MAX_FALLBACK_BUS_JSON_BYTES: usize = 48 * 1024 * 1024;
const TOKEN_REFRESH_MARGIN_S: i64 = 60;
const FALLBACK_TOKEN_TTL_S: i64 = 10 * 60;
const MQTT_KEEPALIVE_S: u16 = 30;
const MQTT_PING_INTERVAL_S: u64 = 20;
const MQTT_SILENCE_RECONNECT_S: i64 = 60;
const MQTT_FALLBACK_POLL_AFTER_S: i64 = 45;
const BATCH_FLUSH_INTERVAL_MS: u64 = 2000;
const FALLBACK_CENTER_LAT: f64 = -6.2088;
const FALLBACK_CENTER_LNG: f64 = 106.8456;
const FALLBACK_RADIUS_KM: u32 = 12;

fn read_trimmed_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn trim_trailing_slash(raw: String) -> String {
    raw.trim_end_matches('/').to_string()
}

fn normalize_env_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("/{trimmed}")
    }
}

const NETWORK_REFRESH_INTERVAL_S: u64 = 6 * 3600;
const NETWORK_RETRY_DELAY_S: u64 = 60;
const ETA_STALE_AFTER_S: i64 = 180;
const MAX_ETA_MINUTES: i32 = 20;
const MAX_ROUTE_DETAILS: usize = 512;
const MAX_MQTT_RX_BUF: usize = 2 * 1024 * 1024;
const MAX_BUS_ETAS: usize = 10_000;
const MAX_STOPS_PER_BUS_ETA: usize = 256;

pub(crate) fn is_valid_tj_route_id(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && s != "."
        && s != ".."
        && !s.contains("..")
        && !s.starts_with('.')
        && !s.ends_with('.')
}

#[derive(Clone)]
struct NetworkSnapshot {
    bytes: Bytes,
    routes: Vec<Value>,
    stops: Vec<Value>,
    ready: bool,
    etag: String,
}

#[derive(Clone, Debug)]
pub(crate) struct TjBusEtaRecord {
    pub(crate) bus_id: String,
    pub(crate) bus_name: String,
    pub(crate) corridor: String,
    pub(crate) color: String,
    pub(crate) destination: Option<String>,
    pub(crate) next_stop: Option<String>,
    pub(crate) prev_stop: Option<String>,
    pub(crate) lat: f64,
    pub(crate) lng: f64,
    pub(crate) speed_kmh: Option<i32>,
    pub(crate) updated_at: i64,
    pub(crate) stop_etas: HashMap<String, i32>,
}

#[derive(Clone, Debug)]
struct TjCatalogRoute {
    code: String,
    desc: String,
}

#[derive(Clone, Debug)]
struct TjStopAccum {
    id: String,
    name: String,
    lat: f64,
    lng: f64,
    routes: Vec<(String, String, String)>, // (code, color, desc)
}

fn is_tj_mikrotrans_route(code: &str, desc: &str) -> bool {
    let lower = desc.to_ascii_lowercase();
    if lower.contains("mikrotrans") || lower.contains("jaklingko") {
        return true;
    }
    code.trim().to_ascii_uppercase().starts_with("JAK")
}

pub(crate) fn classify_route_category(code: &str, desc: &str) -> &'static str {
    let upper = code.trim().to_ascii_uppercase();
    if BRT_CORRIDORS.contains(&upper.as_str()) {
        return "brt";
    }
    if is_tj_mikrotrans_route(&upper, desc) {
        return "mikro";
    }
    if desc.to_ascii_lowercase().contains("royaltrans")
        || ROYALTRANS_CORRIDORS.contains(&upper.as_str())
    {
        return "royaltrans";
    }
    if upper.starts_with("SH")
        && upper[2..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return "bandara";
    }
    if matches!(
        upper.as_bytes().first(),
        Some(b'S' | b'T' | b'D' | b'B' | b'P')
    ) && upper[1..]
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
    {
        return "jabodetabek";
    }
    if desc.trim().eq_ignore_ascii_case("BRT") {
        return "lintas";
    }
    if desc.trim().eq_ignore_ascii_case("Bus Wisata") {
        return "wisata";
    }
    "non_brt"
}

fn leading_route_number(code: &str) -> u32 {
    let digits: String = code.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().unwrap_or(u32::MAX)
}

fn tj_route_sort_key(code: &str, desc: &str) -> (u8, u32, usize, String) {
    let upper = code.trim().to_ascii_uppercase();
    if let Some(pos) = BRT_CORRIDORS.iter().position(|&b| b == upper) {
        return (0, (pos + 1) as u32, upper.len(), upper);
    }
    let num = leading_route_number(&upper);
    let tier = if desc.eq_ignore_ascii_case("BRT") {
        1
    } else if is_tj_mikrotrans_route(&upper, desc) {
        4
    } else if desc.to_ascii_lowercase().contains("integrasi") {
        2
    } else {
        3
    };
    (tier, num, upper.len(), upper)
}

fn build_network_snapshot(
    routes: &[Value],
    stops: &[Value],
    ready: bool,
    loaded_routes: usize,
    total_routes: usize,
) -> NetworkSnapshot {
    let updated_at = now_unix();
    let payload = json!({
        "ok": true,
        "ready": ready,
        "loaded_routes": loaded_routes,
        "total_routes": total_routes,
        "updated_at": updated_at,
        "routes": routes,
        "stops": stops,
    });
    let bytes = Bytes::from(serde_json::to_vec(&payload).unwrap_or_else(|_| {
        br#"{"ok":true,"ready":false,"loaded_routes":0,"total_routes":0,"routes":[],"stops":[]}"#
            .to_vec()
    }));
    let etag = format!(
        "\"mb-net-{updated_at}-{loaded_routes}-{}\"",
        if ready { 1 } else { 0 }
    );
    NetworkSnapshot {
        bytes,
        routes: routes.to_vec(),
        stops: stops.to_vec(),
        ready,
        etag,
    }
}

async fn read_bounded_json(mut resp: reqwest::Response, max_bytes: usize) -> anyhow::Result<Value> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            anyhow::bail!("upstream response exceeded size limit ({len} > {max_bytes})");
        }
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp.chunk().await.context("upstream body read failed")? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            anyhow::bail!("upstream response exceeded size limit ({max_bytes} bytes)");
        }
        buf.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buf).context("upstream returned invalid JSON")
}

pub(crate) struct JakartaClient {
    http: reqwest::Client,
    api_base: String,
    mqtt_url: String,
    mqtt_topic: String,
    login_path: String,
    routes_path: String,
    bus_path: String,
    device_id: String,
    app_version: String,
    app_os: String,
    user_agent: String,
    token_cache: RwLock<Option<(String, i64)>>,
    token_lock: Mutex<()>,
    route_details: RwLock<HashMap<String, Value>>,
    network_snapshot: RwLock<NetworkSnapshot>,
    network_ready: AtomicBool,
    network_lock: Mutex<()>,
    bus_etas: RwLock<HashMap<String, TjBusEtaRecord>>,
    stop_coords: RwLock<HashMap<String, (f64, f64)>>,
    stop_slug_to_raw: RwLock<HashMap<String, String>>,
    stop_raw_to_slug: RwLock<HashMap<String, String>>,
}

impl JakartaClient {
    pub(crate) fn from_env(http: reqwest::Client) -> Option<Arc<Self>> {
        if let Some(enabled) = read_trimmed_env("TJ_ENABLED") {
            if matches!(enabled.to_ascii_lowercase().as_str(), "0" | "false" | "no") {
                return None;
            }
        }
        let (
            Some(api_base_raw),
            Some(mqtt_url),
            Some(mqtt_topic),
            Some(login_path_raw),
            Some(routes_path_raw),
            Some(bus_path_raw),
        ) = (
            read_trimmed_env("TJ_API_BASE"),
            read_trimmed_env("TJ_MQTT_URL"),
            read_trimmed_env("TJ_MQTT_TOPIC"),
            read_trimmed_env("TJ_LOGIN_PATH"),
            read_trimmed_env("TJ_ROUTES_PATH"),
            read_trimmed_env("TJ_BUS_PATH"),
        )
        else {
            tracing::info!("jakarta upstream integration disabled (missing env configuration)");
            return None;
        };
        let api_base = trim_trailing_slash(api_base_raw);
        let login_path = normalize_env_path(&login_path_raw);
        let routes_path = normalize_env_path(&routes_path_raw);
        let bus_path = normalize_env_path(&bus_path_raw);
        let device_id = read_trimmed_env("TJ_DEVICE_ID")
            .unwrap_or_else(|| format!("web-{}", generate_random_hex(6)));
        let app_version = read_trimmed_env("TJ_APP_VERSION").unwrap_or_default();
        let app_os = read_trimmed_env("TJ_APP_OS").unwrap_or_else(|| "android".into());
        let user_agent =
            read_trimmed_env("TJ_USER_AGENT").unwrap_or_else(|| "manabus-proxy/1.0".into());
        let empty_network = build_network_snapshot(&[], &[], false, 0, 0);
        Some(Arc::new(Self {
            http,
            api_base,
            mqtt_url,
            mqtt_topic,
            login_path,
            routes_path,
            bus_path,
            device_id,
            app_version,
            app_os,
            user_agent,
            token_cache: RwLock::new(None),
            token_lock: Mutex::new(()),
            route_details: RwLock::new(HashMap::new()),
            network_snapshot: RwLock::new(empty_network),
            network_ready: AtomicBool::new(false),
            network_lock: Mutex::new(()),
            bus_etas: RwLock::new(HashMap::new()),
            stop_coords: RwLock::new(HashMap::new()),
            stop_slug_to_raw: RwLock::new(HashMap::new()),
            stop_raw_to_slug: RwLock::new(HashMap::new()),
        }))
    }

    fn attach_headers(&self, mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req = req
            .header("Accept", "application/json")
            .header("User-Agent", &self.user_agent);
        if !self.app_os.is_empty() {
            req = req.header("X-App-OS", &self.app_os);
        }
        if !self.app_version.is_empty() {
            req = req.header("X-App-Version", &self.app_version);
        }
        if !self.device_id.is_empty() {
            req = req.header("X-Device-ID", &self.device_id);
        }
        req
    }

    async fn invalidate_token(&self) {
        let mut guard = self.token_cache.write().await;
        *guard = None;
    }

    async fn guest_login(&self) -> anyhow::Result<(String, i64)> {
        let url = format!("{}{}", self.api_base, self.login_path);
        let resp = self
            .attach_headers(
                self.http
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .json(&json!({ "device_id": self.device_id })),
            )
            .send()
            .await
            .context("jakarta auth request failed")?;
        let status = resp.status();
        let body = read_bounded_json(resp, MAX_UPSTREAM_JSON_BYTES)
            .await
            .context("jakarta auth returned invalid JSON")?;
        if !status.is_success() {
            let msg = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("auth failed");
            anyhow::bail!("jakarta auth failed ({status}): {msg}");
        }
        let token = body
            .get("token")
            .and_then(Value::as_str)
            .or_else(|| body.get("data").and_then(|d| d.get("token")).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("jakarta auth missing token"))?
            .to_string();
        let now = now_unix();
        let min_exp = now + TOKEN_REFRESH_MARGIN_S + 60;
        let max_exp = now + 24 * 3600;
        let exp = decode_jwt_exp(&token)
            .map(|e| e.clamp(min_exp, max_exp))
            .unwrap_or(now + FALLBACK_TOKEN_TTL_S);
        Ok((token, exp))
    }

    async fn get_token(&self) -> anyhow::Result<String> {
        let now = now_unix();
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, exp)) = guard.as_ref() {
                if now + TOKEN_REFRESH_MARGIN_S < *exp {
                    return Ok(tok.clone());
                }
            }
        }
        let _lock = self.token_lock.lock().await;
        let now = now_unix();
        {
            let guard = self.token_cache.read().await;
            if let Some((tok, exp)) = guard.as_ref() {
                if now + TOKEN_REFRESH_MARGIN_S < *exp {
                    return Ok(tok.clone());
                }
            }
        }
        let (tok, exp) = self.guest_login().await?;
        let mut guard = self.token_cache.write().await;
        *guard = Some((tok.clone(), exp));
        Ok(tok)
    }

    async fn get_authed_json(&self, path: &str, timeout: Duration) -> anyhow::Result<Value> {
        self.get_authed_json_bounded(path, timeout, MAX_UPSTREAM_JSON_BYTES)
            .await
    }

    async fn get_authed_json_bounded(
        &self,
        path: &str,
        timeout: Duration,
        max_bytes: usize,
    ) -> anyhow::Result<Value> {
        let url = format!("{}{}", self.api_base, path);
        let mut retried_auth = false;
        let mut retried_net = false;
        loop {
            let token = self.get_token().await?;
            let res = self
                .attach_headers(self.http.get(&url).timeout(timeout).bearer_auth(&token))
                .send()
                .await;
            match res {
                Ok(resp) => {
                    let status = resp.status();
                    if status == reqwest::StatusCode::UNAUTHORIZED && !retried_auth {
                        retried_auth = true;
                        self.invalidate_token().await;
                        continue;
                    }
                    if !status.is_success() {
                        anyhow::bail!("jakarta upstream request failed with status {status}");
                    }
                    return read_bounded_json(resp, max_bytes).await;
                }
                Err(e) if !retried_net => {
                    retried_net = true;
                    tracing::debug!("jakarta upstream GET transient error, retrying: {e:#}");
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    async fn fetch_route_detail_upstream(&self, route_id: &str) -> anyhow::Result<Value> {
        let trimmed = route_id.trim();
        if !is_valid_tj_route_id(trimmed) {
            anyhow::bail!("invalid route id");
        }
        let payload = self
            .get_authed_json(
                &format!("{}/{trimmed}", self.routes_path),
                Duration::from_secs(15),
            )
            .await?;
        normalize_route_detail(trimmed, &payload)
    }

    pub(crate) async fn fetch_route_detail(&self, route_id: &str) -> anyhow::Result<Value> {
        let trimmed = route_id.trim();
        if !is_valid_tj_route_id(trimmed) {
            anyhow::bail!("invalid route id");
        }
        let upper = trimmed.to_uppercase();
        if let Some(cached) = self.route_details.read().await.get(&upper) {
            return Ok(cached.clone());
        }
        if self.network_ready.load(Ordering::Acquire) {
            anyhow::bail!("route not found");
        }
        let raw_detail = self.fetch_route_detail_upstream(trimmed).await?;
        let detail = {
            let raw_map = self.stop_raw_to_slug.read().await;
            rewrite_detail_stop_ids(&raw_detail, &raw_map, true)
        };
        let mut guard = self.route_details.write().await;
        if guard.len() < MAX_ROUTE_DETAILS {
            if let Some(code) = detail
                .get("data")
                .and_then(|d| d.get("code"))
                .and_then(Value::as_str)
            {
                guard.insert(code.to_uppercase(), detail.clone());
            }
            guard.insert(upper, detail.clone());
        }
        Ok(detail)
    }

    pub(crate) async fn network_snapshot(&self) -> (Bytes, bool, String) {
        let guard = self.network_snapshot.read().await;
        (guard.bytes.clone(), guard.ready, guard.etag.clone())
    }

    pub(crate) async fn network_data(&self) -> (Vec<Value>, Vec<Value>, bool) {
        let guard = self.network_snapshot.read().await;
        (guard.routes.clone(), guard.stops.clone(), guard.ready)
    }

    async fn fetch_route_catalog(&self) -> anyhow::Result<Vec<TjCatalogRoute>> {
        let payload = self
            .get_authed_json(
                &format!("{}?offset=0&limit=500", self.routes_path),
                Duration::from_secs(20),
            )
            .await?;
        let rows = payload
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("jakarta route catalog returned empty"))?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<TjCatalogRoute> = Vec::with_capacity(rows.len());
        for row in rows {
            let code = row
                .get("route_id")
                .or_else(|| row.get("route_short_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(code) = code else {
                continue;
            };
            let upper = code.to_uppercase();
            if !seen.insert(upper) {
                continue;
            }
            let desc = row
                .get("route_desc")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            out.push(TjCatalogRoute {
                code: code.to_string(),
                desc,
            });
        }
        out.sort_by(|a, b| tj_route_sort_key(&a.code, &a.desc).cmp(&tj_route_sort_key(&b.code, &b.desc)));
        Ok(out)
    }

    pub(crate) async fn refresh_network(self: &Arc<Self>) -> anyhow::Result<()> {
        let _lock = self.network_lock.lock().await;
        let started = std::time::Instant::now();
        let _ = self.get_token().await?;
        let catalog = self.fetch_route_catalog().await?;
        let total_routes = catalog.len();
        if total_routes == 0 {
            anyhow::bail!("jakarta route catalog was empty");
        }

        let mut route_summaries: Vec<Value> = Vec::with_capacity(total_routes);
        let mut stop_map: HashMap<String, TjStopAccum> = HashMap::new();
        let mut details_acc: HashMap<String, Value> = HashMap::with_capacity(total_routes);

        let mut chunks: Vec<&[TjCatalogRoute]> = Vec::new();
        let brt_split = catalog
            .iter()
            .take_while(|r| BRT_CORRIDORS.contains(&r.code.to_uppercase().as_str()))
            .count();
        if brt_split > 0 {
            chunks.push(&catalog[..brt_split]);
        }
        for rest in catalog[brt_split..].chunks(40) {
            chunks.push(rest);
        }

        let chunk_count = chunks.len();
        for (chunk_idx, chunk) in chunks.into_iter().enumerate() {
            let chunk_vec: Vec<TjCatalogRoute> = chunk.to_vec();
            let mut results: Vec<(usize, TjCatalogRoute, anyhow::Result<Value>)> =
                futures_util::stream::iter(0..chunk_vec.len())
                    .map(|idx| {
                        let this = Arc::clone(self);
                        let item = chunk_vec[idx].clone();
                        async move {
                            let res = this.fetch_route_detail_upstream(&item.code).await;
                            (idx, item, res)
                        }
                    })
                    .buffer_unordered(4)
                    .collect()
                    .await;
            let retry_indices: Vec<usize> = results
                .iter()
                .filter_map(|(idx, _, res)| if res.is_err() { Some(*idx) } else { None })
                .collect();
            if !retry_indices.is_empty() {
                tokio::time::sleep(Duration::from_millis(600)).await;
                let retries: Vec<(usize, TjCatalogRoute, anyhow::Result<Value>)> =
                    futures_util::stream::iter(retry_indices)
                        .map(|idx| {
                            let this = Arc::clone(self);
                            let item = chunk_vec[idx].clone();
                            async move {
                                let res = this.fetch_route_detail_upstream(&item.code).await;
                                (idx, item, res)
                            }
                        })
                        .buffer_unordered(3)
                        .collect()
                        .await;
                for retry in retries {
                    if let Some(slot) = results.iter_mut().find(|(i, _, _)| *i == retry.0) {
                        *slot = retry;
                    }
                }
            }
            results.sort_by_key(|(idx, _, _)| *idx);

            for (_, item, res) in results {
                let Ok(detail) = res else {
                    if let Err(e) = res {
                        tracing::debug!(code = %item.code, "failed to fetch jakarta route detail: {e:#}");
                    }
                    continue;
                };
                let Some(data) = detail.get("data").filter(|v| v.is_object()) else {
                    continue;
                };
                let code = data
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or(&item.code)
                    .to_uppercase();
                let name = data.get("name").and_then(Value::as_str).unwrap_or("");
                let category = data
                    .get("category")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| classify_route_category(&code, &item.desc));
                let color = data
                    .get("color")
                    .and_then(Value::as_str)
                    .unwrap_or("#00609C");
                let polylines = data.get("polylines").cloned().unwrap_or_else(|| json!([]));

                details_acc.insert(item.code.to_uppercase(), detail.clone());
                details_acc.insert(code.clone(), detail.clone());

                route_summaries.push(json!({
                    "code": code,
                    "name": name,
                    "category": category,
                    "color": color,
                    "polylines": polylines,
                }));

                if let Some(stops_arr) = data.get("stops").and_then(Value::as_array) {
                    for st in stops_arr {
                        let Some(stop_id) = st.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let (Some(lat), Some(lng)) = (
                            st.get("lat").and_then(Value::as_f64),
                            st.get("lng").and_then(Value::as_f64),
                        ) else {
                            continue;
                        };
                        let stop_name = st.get("name").and_then(Value::as_str).unwrap_or("Halte");
                        let acc = stop_map.entry(stop_id.to_string()).or_insert_with(|| TjStopAccum {
                            id: stop_id.to_string(),
                            name: stop_name.to_string(),
                            lat,
                            lng,
                            routes: Vec::new(),
                        });
                        if !acc.routes.iter().any(|(c, _, _)| c == &code) {
                            acc.routes
                                .push((code.clone(), color.to_string(), item.desc.clone()));
                        }
                    }
                }
            }

            let is_last = chunk_idx + 1 == chunk_count;
            let brt_loaded = route_summaries
                .iter()
                .filter(|r| {
                    r.get("code")
                        .and_then(Value::as_str)
                        .is_some_and(|c| BRT_CORRIDORS.contains(&c))
                })
                .count();
            let enough_routes = route_summaries.len() >= (total_routes / 2).max(1)
                && (brt_split == 0 || brt_loaded >= (brt_split + 1) / 2);
            let snapshot_ready = is_last && enough_routes;
            let (stops_json, slug_to_raw, raw_to_slug) = build_stops_json(&stop_map);
            let coords_acc: HashMap<String, (f64, f64)> = stop_map
                .iter()
                .map(|(k, v)| (k.to_uppercase(), (v.lat, v.lng)))
                .collect();
            let snapshot = build_network_snapshot(
                &route_summaries,
                &stops_json,
                snapshot_ready,
                route_summaries.len(),
                total_routes,
            );
            {
                let mut guard = self.stop_slug_to_raw.write().await;
                *guard = slug_to_raw;
            }
            {
                let mut guard = self.stop_raw_to_slug.write().await;
                *guard = raw_to_slug.clone();
            }
            {
                let mut guard = self.route_details.write().await;
                if is_last {
                    let mut rewritten = HashMap::with_capacity(details_acc.len());
                    for (k, v) in details_acc.drain() {
                        rewritten.insert(k, rewrite_detail_stop_ids(&v, &raw_to_slug, false));
                    }
                    *guard = rewritten;
                } else {
                    for (k, v) in &details_acc {
                        if guard.len() < MAX_ROUTE_DETAILS || guard.contains_key(k) {
                            guard.insert(k.clone(), rewrite_detail_stop_ids(v, &raw_to_slug, false));
                        }
                    }
                }
            }
            {
                let mut guard = self.stop_coords.write().await;
                *guard = coords_acc;
            }
            {
                let mut guard = self.network_snapshot.write().await;
                *guard = snapshot;
            }
            if is_last {
                self.network_ready.store(snapshot_ready, Ordering::Release);
            }
        }

        let brt_loaded = route_summaries
            .iter()
            .filter(|r| {
                r.get("code")
                    .and_then(Value::as_str)
                    .is_some_and(|c| BRT_CORRIDORS.contains(&c))
            })
            .count();
        if route_summaries.len() < (total_routes / 2).max(1)
            || (brt_split > 0 && brt_loaded < (brt_split + 1) / 2)
        {
            anyhow::bail!(
                "jakarta network index incomplete ({}/{total_routes} routes, {brt_loaded}/{brt_split} brt)",
                route_summaries.len()
            );
        }

        tracing::info!(
            loaded_routes = route_summaries.len(),
            total_routes,
            stops = stop_map.len(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "jakarta network index refreshed"
        );
        Ok(())
    }

    pub(crate) async fn stop_arrivals(&self, stop_id: &str) -> Value {
        let key = stop_id.trim().to_ascii_lowercase();
        let now = now_unix();
        if key.is_empty() {
            return json!({ "ok": true, "stop_id": key, "updated_at": now, "data": [] });
        }
        let target = {
            let guard = self.stop_slug_to_raw.read().await;
            guard
                .get(&key)
                .cloned()
                .unwrap_or_else(|| stop_id.trim().to_uppercase())
        };
        let stop_pos = self.stop_coords.read().await.get(&target).copied();
        let guard = self.bus_etas.read().await;
        let mut matches: Vec<(i32, i32, Value)> = Vec::new();
        for rec in guard.values() {
            if now - rec.updated_at > ETA_STALE_AFTER_S {
                continue;
            }
            let Some(&eta_min) = rec.stop_etas.get(&target) else {
                continue;
            };
            if eta_min > MAX_ETA_MINUTES {
                continue;
            }
            let distance_m = match stop_pos {
                Some((slat, slng)) => approx_meters(rec.lat, rec.lng, slat, slng).round() as i32,
                None => eta_min.max(0) * 300,
            };
            let is_arriving_now = eta_min <= 1 || distance_m <= 120;
            let segment_text = match (&rec.prev_stop, &rec.next_stop) {
                (Some(prev), Some(next)) if prev != next => format!("{prev} → {next}"),
                (_, Some(next)) => format!("Menuju {next}"),
                _ => String::new(),
            };
            matches.push((
                eta_min,
                distance_m,
                json!({
                    "bus_id": rec.bus_id,
                    "bus_name": rec.bus_name,
                    "corridor": rec.corridor,
                    "color": rec.color,
                    "eta_minutes": eta_min.max(1),
                    "is_arriving_now": is_arriving_now,
                    "distance_m": distance_m,
                    "segment_text": segment_text,
                    "destination": rec.destination,
                    "speed_kmh": rec.speed_kmh,
                }),
            ));
        }
        matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        matches.truncate(30);
        let data: Vec<Value> = matches.into_iter().map(|(_, _, v)| v).collect();
        json!({
            "ok": true,
            "stop_id": key,
            "updated_at": now,
            "data": data,
        })
    }

    async fn fetch_fallback_buses(&self) -> anyhow::Result<(Vec<RawBus>, Vec<TjBusEtaRecord>)> {
        let path = format!(
            "{}?latitude={FALLBACK_CENTER_LAT}&longitude={FALLBACK_CENTER_LNG}&radius={FALLBACK_RADIUS_KM}",
            self.bus_path
        );
        let payload = self
            .get_authed_json_bounded(&path, Duration::from_secs(30), MAX_FALLBACK_BUS_JSON_BYTES)
            .await?;
        let Some(rows) = payload.get("data").and_then(Value::as_array) else {
            return Ok((Vec::new(), Vec::new()));
        };
        let now = now_unix();
        let mut buses = Vec::with_capacity(rows.len());
        let mut etas = Vec::with_capacity(rows.len());
        for row in rows {
            if let Ok(mut tj) = serde_json::from_value::<TjBusPayload>(row.clone()) {
                let fallback_stops = tj.stops.take();
                let eta_map = tj
                    .eta_by_parent_stop_id
                    .take()
                    .filter(|m| !m.is_empty())
                    .or_else(|| build_fallback_eta_map(fallback_stops.as_deref()));
                if let Some(raw) = normalize_tj_bus(tj) {
                    if let Some(eta_rec) = extract_tj_eta_record(eta_map.as_ref(), &raw, now) {
                        etas.push(eta_rec);
                    }
                    buses.push(raw);
                }
            }
        }
        Ok((buses, etas))
    }
}

fn decode_jwt_exp(token: &str) -> Option<i64> {
    let mut parts = token.split('.');
    let _hdr = parts.next()?;
    let payload_b64 = parts.next()?;
    let decoded = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let v: Value = serde_json::from_slice(&decoded).ok()?;
    v.get("exp").and_then(Value::as_i64)
}

fn ensure_hash_color(raw: Option<&str>) -> Option<String> {
    let hex = raw?.trim().strip_prefix('#').unwrap_or(raw?.trim());
    if matches!(hex.len(), 3 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(format!("#{hex}"))
    } else {
        None
    }
}

fn clean_stop_label(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some((prefix, rest)) = s.split_once('-') {
        let p = prefix.trim();
        let r = rest.trim();
        if !r.is_empty() && p.len() <= 16 && p.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Some(r.to_string());
        }
    }
    Some(s.to_string())
}

fn normalize_route_detail(fallback_code: &str, payload: &Value) -> anyhow::Result<Value> {
    let data = payload
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow!("route not found"))?;
    let meta = data.get("route").filter(|v| v.is_object()).unwrap_or(data);
    let code = meta
        .get("route_short_name")
        .or_else(|| meta.get("route_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_code)
        .to_uppercase();
    let name = meta
        .get("route_long_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let desc = meta
        .get("route_desc")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let color = ensure_hash_color(meta.get("route_color").and_then(Value::as_str))
        .unwrap_or_else(|| "#00609C".to_string());
    let category = classify_route_category(&code, &desc);

    let mut polylines: Vec<String> = Vec::new();
    let mut stops: Vec<Value> = Vec::new();
    let mut seen_stops: HashSet<String> = HashSet::new();

    for key in ["inbound", "outbound", "loop"] {
        let Some(dir_val) = data.get(key) else {
            continue;
        };
        let legs: Vec<&Value> = match dir_val {
            Value::Object(_) => vec![dir_val],
            Value::Array(arr) => arr.iter().filter(|v| v.is_object()).collect(),
            _ => Vec::new(),
        };
        for leg in legs {
            if let Some(poly) = leg
                .get("polyline")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !polylines.iter().any(|p| p == poly) {
                    polylines.push(poly.to_string());
                }
            }
            if let Some(arr) = leg.get("stops").and_then(Value::as_array) {
                for st in arr {
                    let lat = st.get("stop_lat").and_then(Value::as_f64);
                    let lng = st.get("stop_lon").and_then(Value::as_f64);
                    let (Some(lat), Some(lng)) = (lat, lng) else {
                        continue;
                    };
                    if !lat.is_finite() || !lng.is_finite() || (lat == 0.0 && lng == 0.0) {
                        continue;
                    }
                    let stop_id = st
                        .get("stop_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{lat:.5},{lng:.5}"));
                    if !seen_stops.insert(stop_id.clone()) {
                        continue;
                    }
                    let stop_name = st
                        .get("stop_name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Halte");
                    stops.push(json!({
                        "id": stop_id,
                        "name": stop_name,
                        "lat": lat,
                        "lng": lng,
                        "is_hub": stop_id.starts_with('H'),
                        "corridor": code,
                        "color": color,
                    }));
                }
            }
        }
    }

    Ok(json!({
        "ok": true,
        "data": {
            "code": code,
            "name": name,
            "category": category,
            "color": color,
            "polylines": polylines,
            "stops": stops,
        }
    }))
}

#[derive(Deserialize, Debug, Clone)]
pub(crate) struct TjFallbackStopEta {
    #[serde(default)]
    pub(crate) parent_stop_id: Option<String>,
    #[serde(default)]
    pub(crate) stop_id: Option<String>,
    #[serde(default)]
    pub(crate) eta: Option<Value>,
}

#[derive(Deserialize, Debug, Clone)]
pub(crate) struct TjBusPayload {
    #[serde(default)]
    pub(crate) bus_body_no: Option<String>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) latitude: Option<f64>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) longitude: Option<f64>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) snap_latitude: Option<f64>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) snap_longitude: Option<f64>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) speed: Option<f64>,
    #[serde(default, deserialize_with = "crate::socket_bridge::de_num")]
    pub(crate) bearing: Option<f64>,
    #[serde(default)]
    pub(crate) route_code: Option<String>,
    #[serde(default)]
    pub(crate) route_name: Option<String>,
    #[serde(default)]
    pub(crate) route_long_name: Option<String>,
    #[serde(default)]
    pub(crate) route_color: Option<String>,
    #[serde(default)]
    pub(crate) trip_headsign: Option<String>,
    #[serde(default, rename = "type")]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) bus_type: Option<String>,
    #[serde(default)]
    pub(crate) next_stops: Option<String>,
    #[serde(default)]
    pub(crate) prev_stops: Option<String>,
    #[serde(default)]
    pub(crate) eta_by_parent_stop_id: Option<HashMap<String, Value>>,
    #[serde(default)]
    pub(crate) stops: Option<Vec<TjFallbackStopEta>>,
}

fn build_fallback_eta_map(stops: Option<&[TjFallbackStopEta]>) -> Option<HashMap<String, Value>> {
    let list = stops?;
    let mut best: HashMap<String, i32> = HashMap::new();
    for item in list {
        let Some(eta_val) = item.eta.as_ref() else {
            continue;
        };
        let Some(mins) = parse_eta_minutes(eta_val) else {
            continue;
        };
        for raw_key in [item.parent_stop_id.as_deref(), item.stop_id.as_deref()] {
            let Some(k) = raw_key.map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let upper = k.to_uppercase();
            best.entry(upper)
                .and_modify(|prev| {
                    if mins < *prev {
                        *prev = mins;
                    }
                })
                .or_insert(mins);
        }
    }
    if best.is_empty() {
        return None;
    }
    Some(best.into_iter().map(|(k, v)| (k, json!(v))).collect())
}

fn approx_meters(lat1: f64, lng1: f64, lat2: f64, lng2: f64) -> f64 {
    let cos_lat = ((lat1 + lat2) * 0.5).to_radians().cos();
    let dy = (lat2 - lat1) * 111_320.0;
    let dx = (lng2 - lng1) * 111_320.0 * cos_lat;
    (dx * dx + dy * dy).sqrt()
}

fn parse_eta_minutes(v: &Value) -> Option<i32> {
    let raw = match v {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !raw.is_finite() {
        return None;
    }
    let rounded = raw.round() as i32;
    if !(0..=MAX_ETA_MINUTES).contains(&rounded) {
        return None;
    }
    Some(rounded)
}

pub(crate) fn extract_tj_eta_record(
    eta_map: Option<&HashMap<String, Value>>,
    raw: &RawBus,
    now: i64,
) -> Option<TjBusEtaRecord> {
    let map = eta_map?;
    let (lat, lng) = (raw.lat?, raw.lng?);
    let corridor = raw.kor.as_deref()?.trim().to_uppercase();
    if corridor.is_empty() {
        return None;
    }
    let mut stop_etas: HashMap<String, i32> = HashMap::new();
    for (k, v) in map {
        if stop_etas.len() >= MAX_STOPS_PER_BUS_ETA {
            break;
        }
        let key = k.trim().to_uppercase();
        if key.is_empty() {
            continue;
        }
        if let Some(mins) = parse_eta_minutes(v) {
            stop_etas.insert(key, mins);
        }
    }
    if stop_etas.is_empty() {
        return None;
    }
    Some(TjBusEtaRecord {
        bus_id: raw.id.clone(),
        bus_name: raw.name.clone().unwrap_or_else(|| raw.id.clone()),
        corridor,
        color: raw.color.clone().unwrap_or_else(|| "#00609C".to_string()),
        destination: raw.toward.clone(),
        next_stop: raw.new_shel_t.clone(),
        prev_stop: raw.old_shel_t.clone(),
        lat,
        lng,
        speed_kmh: raw.speed.map(|s| s.round() as i32),
        updated_at: now,
        stop_etas,
    })
}

fn valid_coord_pair(lat: Option<f64>, lng: Option<f64>) -> Option<(f64, f64)> {
    let (Some(lat), Some(lng)) = (lat, lng) else {
        return None;
    };
    if !lat.is_finite()
        || !lng.is_finite()
        || lat.abs() > 90.0
        || lng.abs() > 180.0
        || (lat == 0.0 && lng == 0.0)
    {
        return None;
    }
    Some((lat, lng))
}

pub(crate) fn normalize_tj_bus(p: TjBusPayload) -> Option<RawBus> {
    let id = p
        .bus_body_no
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let (lat, lng) = valid_coord_pair(p.snap_latitude, p.snap_longitude)
        .or_else(|| valid_coord_pair(p.latitude, p.longitude))?;

    let kor = p
        .route_code
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_uppercase());
    let route_name = p
        .route_long_name
        .or(p.route_name)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let toward = p
        .trip_headsign
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| route_name.clone());
    let color = ensure_hash_color(p.route_color.as_deref());
    let vehicle_type = p
        .kind
        .or(p.bus_type)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let next_halte = clean_stop_label(p.next_stops.as_deref());
    let prev_halte = clean_stop_label(p.prev_stops.as_deref());

    Some(RawBus {
        id: id.clone(),
        name: Some(id),
        plate_number: None,
        lat: Some(lat),
        lng: Some(lng),
        angle: p.bearing.filter(|b| b.is_finite()),
        speed: p.speed.filter(|s| s.is_finite() && *s >= 0.0),
        kor,
        toward,
        dt_server: None,
        ago: Some(0.0),
        passenger: None,
        new_shel_t: next_halte,
        old_shel_t: prev_halte,
        color,
        route_name,
        vehicle_type,
    })
}

fn push_mqtt_string(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(u16::MAX as usize) as u16;
    buf.extend_from_slice(&len.to_be_bytes());
    buf.extend_from_slice(&bytes[..len as usize]);
}

fn encode_mqtt_packet(header_byte: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(header_byte);
    let mut n = payload.len();
    loop {
        let mut byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(payload);
    out
}

fn encode_connect(client_id: &str, keepalive_s: u16) -> Vec<u8> {
    let mut body = Vec::with_capacity(32);
    push_mqtt_string(&mut body, "MQTT");
    body.push(4); // MQTT 3.1.1
    body.push(0x02); // clean session
    body.extend_from_slice(&keepalive_s.to_be_bytes());
    push_mqtt_string(&mut body, client_id);
    encode_mqtt_packet(0x10, &body)
}

fn encode_subscribe(packet_id: u16, topic: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + topic.len());
    body.extend_from_slice(&packet_id.to_be_bytes());
    push_mqtt_string(&mut body, topic);
    body.push(0); // QoS 0
    encode_mqtt_packet(0x82, &body)
}

enum MqttPacket<'a> {
    ConnAck(u8),
    SubAck,
    Publish { payload: &'a [u8] },
    PingResp,
    Other,
}

fn parse_next_mqtt_packet(buf: &[u8]) -> Result<Option<(usize, MqttPacket<'_>)>, ()> {
    if buf.len() < 2 {
        return Ok(None);
    }
    let header_byte = buf[0];
    let ptype = header_byte >> 4;
    let qos = (header_byte >> 1) & 0x03;

    let mut mult: usize = 1;
    let mut rem_len: usize = 0;
    let mut idx = 1;
    loop {
        if idx >= buf.len() {
            return Ok(None);
        }
        let b = buf[idx];
        idx += 1;
        rem_len = rem_len.saturating_add(((b & 0x7f) as usize).saturating_mul(mult));
        if rem_len > MAX_MQTT_RX_BUF {
            return Err(());
        }
        if (b & 0x80) == 0 {
            break;
        }
        if idx >= 5 {
            return Err(());
        }
        mult = mult.saturating_mul(128);
    }
    let Some(total_len) = idx.checked_add(rem_len) else {
        return Err(());
    };
    if total_len > MAX_MQTT_RX_BUF {
        return Err(());
    }
    if buf.len() < total_len {
        return Ok(None);
    }
    let body = &buf[idx..total_len];
    let pkt = match ptype {
        2 if body.len() >= 2 => MqttPacket::ConnAck(body[1]),
        3 if body.len() >= 2 => {
            let topic_len = u16::from_be_bytes([body[0], body[1]]) as usize;
            let mut pos = 2 + topic_len;
            if qos > 0 {
                pos += 2;
            }
            if pos <= body.len() {
                MqttPacket::Publish {
                    payload: &body[pos..],
                }
            } else {
                MqttPacket::Other
            }
        }
        9 => MqttPacket::SubAck,
        13 => MqttPacket::PingResp,
        _ => MqttPacket::Other,
    };
    Ok(Some((total_len, pkt)))
}

fn fill_random_bytes(dst: &mut [u8]) {
    getrandom::getrandom(dst).expect("OS CSPRNG unavailable");
}

fn generate_random_hex(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    fill_random_bytes(&mut bytes);
    let mut out = String::with_capacity(byte_len * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn generate_random_client_id() -> String {
    format!("mqttjs_{}", generate_random_hex(4))
}

async fn flush_eta_batch(client: &JakartaClient, dirty_etas: &mut HashMap<String, TjBusEtaRecord>, last_prune: &mut i64) {
    let now = now_unix();
    let should_prune = now - *last_prune >= 60;
    if dirty_etas.is_empty() && !should_prune {
        return;
    }
    let mut guard = client.bus_etas.write().await;
    if should_prune {
        *last_prune = now;
        guard.retain(|_, rec| now - rec.updated_at <= ETA_STALE_AFTER_S);
    }
    for (k, v) in dirty_etas.drain() {
        if guard.len() < MAX_BUS_ETAS || guard.contains_key(&k) {
            guard.insert(k, v);
        }
    }
}

async fn run_mqtt_session(
    client: &JakartaClient,
    io: &SocketIo,
    live: &LiveCache,
    health: &UpstreamHealth,
    last_msg_at: &AtomicI64,
) -> anyhow::Result<()> {
    let mqtt_url = client.mqtt_url.as_str();
    let mut req = mqtt_url
        .into_client_request()
        .context("invalid TJ_MQTT_URL")?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("mqtt"));

    let (ws_stream, _) = tokio::time::timeout(Duration::from_secs(15), connect_async(req))
        .await
        .context("MQTT WebSocket connect timed out")?
        .context("MQTT WebSocket connect failed")?;
    let (mut sink, mut stream) = ws_stream.split();

    let client_id = generate_random_client_id();
    sink.send(WsMessage::Binary(encode_connect(&client_id, MQTT_KEEPALIVE_S)))
        .await
        .context("failed to send MQTT CONNECT")?;

    let mut rx_buf: Vec<u8> = Vec::with_capacity(16 * 1024);
    let mut connack_ok = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !connack_ok {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remain.is_zero() {
            anyhow::bail!("MQTT CONNACK timed out");
        }
        let msg = tokio::time::timeout(remain, stream.next())
            .await
            .context("MQTT CONNACK timed out")?
            .ok_or_else(|| anyhow!("MQTT socket closed before CONNACK"))??;
        if let WsMessage::Binary(data) = msg {
            if rx_buf.len().saturating_add(data.len()) > MAX_MQTT_RX_BUF {
                anyhow::bail!("MQTT rx buffer exceeded limit");
            }
            rx_buf.extend_from_slice(&data);
            loop {
                let parsed = parse_next_mqtt_packet(&rx_buf)
                    .map_err(|()| anyhow!("malformed MQTT frame during CONNACK"))?;
                let Some((consumed, pkt)) = parsed else {
                    break;
                };
                match pkt {
                    MqttPacket::ConnAck(code) => {
                        if code != 0 {
                            anyhow::bail!("MQTT CONNACK rejected with code {code}");
                        }
                        connack_ok = true;
                    }
                    _ => {}
                }
                rx_buf.drain(..consumed);
                if connack_ok {
                    break;
                }
            }
        }
    }

    sink.send(WsMessage::Binary(encode_subscribe(1, &client.mqtt_topic)))
        .await
        .context("failed to send stream SUBSCRIBE")?;
    health.set_connected(true);
    tracing::info!(%client_id, "jakarta stream connected");

    let mut ping_interval = tokio::time::interval(Duration::from_secs(MQTT_PING_INTERVAL_S));
    ping_interval.tick().await;
    let mut flush_interval = tokio::time::interval(Duration::from_millis(BATCH_FLUSH_INTERVAL_MS));
    flush_interval.tick().await;
    let mut dirty_batch: HashMap<String, crate::socket_bridge::Bus> = HashMap::new();
    let mut dirty_etas: HashMap<String, TjBusEtaRecord> = HashMap::new();
    let mut last_eta_prune = now_unix();
    let mut session_last_rx = now_unix();

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                if now_unix() - session_last_rx > MQTT_SILENCE_RECONNECT_S {
                    anyhow::bail!("MQTT stream silent, reconnecting");
                }
                sink.send(WsMessage::Binary(vec![0xC0, 0x00])).await?;
            }
            _ = flush_interval.tick() => {
                if !dirty_batch.is_empty() {
                    let batch: Vec<_> = dirty_batch.drain().map(|(_, v)| v).collect();
                    broadcast_buses_batch(io, JAKARTA_PREF, batch);
                }
                flush_eta_batch(client, &mut dirty_etas, &mut last_eta_prune).await;
            }
            frame = stream.next() => {
                let Some(msg_res) = frame else {
                    if !dirty_batch.is_empty() {
                        let batch: Vec<_> = dirty_batch.drain().map(|(_, v)| v).collect();
                        broadcast_buses_batch(io, JAKARTA_PREF, batch);
                    }
                    flush_eta_batch(client, &mut dirty_etas, &mut last_eta_prune).await;
                    anyhow::bail!("MQTT WebSocket closed by peer");
                };
                match msg_res? {
                    WsMessage::Binary(data) => {
                        let now = now_unix();
                        session_last_rx = now;
                        if rx_buf.len().saturating_add(data.len()) > MAX_MQTT_RX_BUF {
                            anyhow::bail!("MQTT rx buffer exceeded limit");
                        }
                        rx_buf.extend_from_slice(&data);
                        loop {
                            let parsed = parse_next_mqtt_packet(&rx_buf)
                                .map_err(|()| anyhow!("malformed MQTT frame"))?;
                            let Some((consumed, pkt)) = parsed else {
                                break;
                            };
                            if let MqttPacket::Publish { payload } = pkt {
                                last_msg_at.store(now, Ordering::Relaxed);
                                health.mark_event(now);
                                if let Ok(mut tj) = serde_json::from_slice::<TjBusPayload>(payload) {
                                    let fallback_stops = tj.stops.take();
                                    let eta_map = tj
                                        .eta_by_parent_stop_id
                                        .take()
                                        .filter(|m| !m.is_empty())
                                        .or_else(|| build_fallback_eta_map(fallback_stops.as_deref()));
                                    if let Some(raw) = normalize_tj_bus(tj) {
                                        if let Some(eta_rec) = extract_tj_eta_record(eta_map.as_ref(), &raw, now) {
                                            dirty_etas.insert(eta_rec.bus_id.clone(), eta_rec);
                                        }
                                        if let Some(bus) = live.ingest(JAKARTA_PREF, raw, now) {
                                            dirty_batch.insert(bus.id.clone(), bus);
                                        }
                                    }
                                }
                            }
                            rx_buf.drain(..consumed);
                        }
                    }
                    WsMessage::Ping(p) => {
                        let _ = sink.send(WsMessage::Pong(p)).await;
                    }
                    WsMessage::Close(_) => {
                        anyhow::bail!("MQTT WebSocket received close frame");
                    }
                    _ => {}
                }
            }
        }
    }
}

pub(crate) fn spawn_stream(
    client: Arc<JakartaClient>,
    io: SocketIo,
    live: LiveCache,
    health: UpstreamHealth,
) {
    let last_msg_at = Arc::new(AtomicI64::new(0));

    let last_fallback_at = Arc::new(AtomicI64::new(0));
    let mqtt_last = last_msg_at.clone();
    let mqtt_fallback = last_fallback_at.clone();
    let mqtt_client = client.clone();
    let mqtt_io = io.clone();
    let mqtt_live = live.clone();
    let mqtt_health = health.clone();
    tokio::spawn(async move {
        let mut backoff_s = 2u64;
        loop {
            let started = now_unix();
            if let Err(e) =
                run_mqtt_session(&mqtt_client, &mqtt_io, &mqtt_live, &mqtt_health, &mqtt_last).await
            {
                let fb_age = now_unix() - mqtt_fallback.load(Ordering::Relaxed);
                if fb_age > 45 {
                    mqtt_health.set_connected(false);
                }
                tracing::warn!("jakarta stream disconnected: {e:#}, retrying in {backoff_s}s");
            }
            if now_unix() - started > 60 {
                backoff_s = 2;
            } else {
                backoff_s = (backoff_s * 2).min(30);
            }
            tokio::time::sleep(Duration::from_secs(backoff_s)).await;
        }
    });

    // Fallback REST poller whenever live stream has delivered nothing recently.
    let poll_client = client.clone();
    let poll_health = health;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(8)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        let mut last_eta_prune = now_unix();
        let mut logged_active = false;
        loop {
            interval.tick().await;
            let now = now_unix();
            let last = last_msg_at.load(Ordering::Relaxed);
            if last > 0 && now - last < MQTT_FALLBACK_POLL_AFTER_S {
                logged_active = false;
                continue;
            }
            match poll_client.fetch_fallback_buses().await {
                Ok((raw_list, eta_list)) => {
                    let ing_now = now_unix();
                    if !raw_list.is_empty() {
                        last_fallback_at.store(ing_now, Ordering::Relaxed);
                        poll_health.set_connected(true);
                        poll_health.mark_event(ing_now);
                        if !logged_active {
                            logged_active = true;
                            tracing::info!(
                                buses = raw_list.len(),
                                "jakarta fallback poll active"
                            );
                        }
                    }
                    let mut batch = Vec::new();
                    for raw in raw_list {
                        if let Some(bus) = live.ingest(JAKARTA_PREF, raw, ing_now) {
                            batch.push(bus);
                        }
                    }
                    if !eta_list.is_empty() {
                        let mut dirty_etas: HashMap<String, TjBusEtaRecord> = eta_list
                            .into_iter()
                            .map(|rec| (rec.bus_id.clone(), rec))
                            .collect();
                        flush_eta_batch(&poll_client, &mut dirty_etas, &mut last_eta_prune).await;
                    }
                    broadcast_buses_batch(&io, JAKARTA_PREF, batch);
                }
                Err(e) => {
                    poll_health.set_connected(false);
                    tracing::warn!("jakarta fallback poll failed: {e:#}");
                }
            }
        }
    });

    // Background warmer for Jakarta routes + deduplicated stops.
    tokio::spawn(async move {
        loop {
            let sleep_s = match client.refresh_network().await {
                Ok(()) => NETWORK_REFRESH_INTERVAL_S,
                Err(e) => {
                    tracing::warn!("jakarta network refresh failed: {e:#}");
                    NETWORK_RETRY_DELAY_S
                }
            };
            tokio::time::sleep(Duration::from_secs(sleep_s)).await;
        }
    });
}

pub(crate) fn slugify_stop_name(name: &str) -> String {
    const MAX_SLUG_LEN: usize = 22;
    let trimmed = name.trim();
    let bytes = trimmed.as_bytes();
    let without_brt = if bytes.len() > 6 && bytes[bytes.len() - 6..].eq_ignore_ascii_case(b" - brt") {
        trimmed[..trimmed.len() - 6].trim()
    } else {
        trimmed
    };
    let mut slug = String::with_capacity(without_brt.len());
    let mut prev_dash = false;
    for b in without_brt.as_bytes() {
        if b.is_ascii_alphanumeric() {
            slug.push(b.to_ascii_lowercase() as char);
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        return "halte".to_string();
    }
    if slug.len() > MAX_SLUG_LEN {
        let candidate = &slug[..MAX_SLUG_LEN];
        let shortened = if let Some(pos) = candidate.rfind('-') {
            if pos >= 6 {
                &candidate[..pos]
            } else {
                candidate
            }
        } else {
            candidate
        };
        return shortened.trim_end_matches('-').to_string();
    }
    slug
}

fn rewrite_detail_stop_ids(
    detail: &Value,
    raw_to_slug: &HashMap<String, String>,
    fallback_slug: bool,
) -> Value {
    let mut cloned = detail.clone();
    if let Some(arr) = cloned
        .get_mut("data")
        .and_then(|d| d.get_mut("stops"))
        .and_then(Value::as_array_mut)
    {
        for st in arr {
            let Some(obj) = st.as_object_mut() else {
                continue;
            };
            let raw_id = obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_uppercase();
            if raw_id.is_empty() {
                continue;
            }
            if let Some(slug) = raw_to_slug.get(&raw_id) {
                obj.insert("id".into(), Value::String(slug.clone()));
            } else if fallback_slug {
                let name = obj.get("name").and_then(Value::as_str).unwrap_or("Halte");
                obj.insert("id".into(), Value::String(slugify_stop_name(name)));
            }
        }
    }
    cloned
}

fn build_stops_json(
    stop_map: &HashMap<String, TjStopAccum>,
) -> (Vec<Value>, HashMap<String, String>, HashMap<String, String>) {
    let mut entries: Vec<(&TjStopAccum, bool, Vec<String>, Vec<String>, String, String)> =
        Vec::with_capacity(stop_map.len());
    for acc in stop_map.values() {
        let mut routes = acc.routes.clone();
        routes.sort_by(|a, b| tj_route_sort_key(&a.0, &a.2).cmp(&tj_route_sort_key(&b.0, &b.2)));
        let Some((primary_code, primary_color, _)) = routes.first().cloned() else {
            continue;
        };
        let corridors: Vec<String> = routes.iter().map(|(c, _, _)| c.clone()).collect();
        let corridor_colors: Vec<String> = routes.iter().map(|(_, col, _)| col.clone()).collect();
        let is_hub = acc.id.starts_with('H');
        entries.push((acc, is_hub, corridors, corridor_colors, primary_code, primary_color));
    }
    entries.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.len().cmp(&a.2.len()))
            .then_with(|| a.0.name.cmp(&b.0.name))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });

    let mut stops: Vec<Value> = Vec::with_capacity(entries.len());
    let mut slug_to_raw: HashMap<String, String> = HashMap::with_capacity(entries.len());
    let mut raw_to_slug: HashMap<String, String> = HashMap::with_capacity(entries.len());
    for (acc, is_hub, corridors, corridor_colors, primary_code, primary_color) in entries {
        let base = slugify_stop_name(&acc.name);
        let slug = if !slug_to_raw.contains_key(&base) {
            base
        } else {
            let mut n = 2usize;
            loop {
                let candidate = format!("{base}-{n}");
                if !slug_to_raw.contains_key(&candidate) {
                    break candidate;
                }
                n += 1;
            }
        };
        let raw_upper = acc.id.trim().to_uppercase();
        slug_to_raw.insert(slug.clone(), raw_upper.clone());
        raw_to_slug.insert(raw_upper, slug.clone());
        stops.push(json!({
            "id": slug,
            "name": acc.name,
            "lat": acc.lat,
            "lng": acc.lng,
            "is_hub": is_hub,
            "primary_corridor": primary_code,
            "color": primary_color,
            "corridors": corridors,
            "corridor_colors": corridor_colors,
        }));
    }
    (stops, slug_to_raw, raw_to_slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_connect_and_parses_publish_frames() {
        let pkt = encode_connect("mqttjs_test1", 30);
        assert_eq!(pkt[0], 0x10);
        let sub = encode_subscribe(7, "/stream/#");
        assert_eq!(sub[0], 0x82);

        let topic = b"/stream/0013/3D/BUS-062";
        let payload = br#"{"bus_body_no":"BUS-062","latitude":-6.15,"longitude":106.77}"#;
        let mut body = Vec::new();
        body.extend_from_slice(&(topic.len() as u16).to_be_bytes());
        body.extend_from_slice(topic);
        body.extend_from_slice(payload);
        let frame = encode_mqtt_packet(0x30, &body);

        // Partial frame returns None until complete
        assert!(matches!(parse_next_mqtt_packet(&frame[..frame.len() - 1]), Ok(None)));
        let (consumed, parsed) = parse_next_mqtt_packet(&frame)
            .expect("valid frame")
            .expect("complete frame");
        assert_eq!(consumed, frame.len());
        match parsed {
            MqttPacket::Publish { payload: got } => assert_eq!(got, payload),
            _ => panic!("expected Publish packet"),
        }
    }

    #[test]
    fn normalizes_tj_bus_and_route_detail() {
        let json_bus = serde_json::json!({
            "bus_body_no": "MYS-18120",
            "latitude": -6.192925,
            "longitude": 106.881743,
            "snap_latitude": -6.193,
            "snap_longitude": 106.882,
            "bearing": 97,
            "route_code": "10h",
            "route_long_name": "Tanjung Priok - Bundaran Senayan",
            "route_color": "9B1F21",
            "trip_headsign": "Bundaran Senayan",
            "type": "BRT",
            "next_stops": "H00134P-Pademangan",
            "stops": [{"stop_id": "huge"}]
        });
        let parsed: TjBusPayload = serde_json::from_value(json_bus).unwrap();
        let raw = normalize_tj_bus(parsed).expect("valid bus");
        assert_eq!(raw.id, "MYS-18120");
        assert_eq!(raw.lat, Some(-6.193));
        assert_eq!(raw.kor.as_deref(), Some("10H"));
        assert_eq!(raw.color.as_deref(), Some("#9B1F21"));
        assert_eq!(raw.new_shel_t.as_deref(), Some("Pademangan"));
        assert_eq!(raw.vehicle_type.as_deref(), Some("BRT"));

        let route_payload = serde_json::json!({
            "code": 200,
            "data": {
                "route": {
                    "route_short_name": "1",
                    "route_long_name": "Blok M - Kota",
                    "route_desc": "BRT",
                    "route_color": "D62126",
                    "route_text_color": "FFFFFF"
                },
                "inbound": {
                    "polyline": "abcd",
                    "stops": [{ "stop_id": "S1", "stop_name": "Blok M", "stop_lat": -6.24, "stop_lon": 106.80 }]
                },
                "outbound": {
                    "polyline": "efgh",
                    "stops": [
                        { "stop_id": "S1", "stop_name": "Blok M", "stop_lat": -6.24, "stop_lon": 106.80 },
                        { "stop_id": "S2", "stop_name": "Kota", "stop_lat": -6.13, "stop_lon": 106.81 }
                    ]
                }
            }
        });
        let detail = normalize_route_detail("1", &route_payload).unwrap();
        assert_eq!(detail["ok"], true);
        assert_eq!(detail["data"]["category"], "brt");
        assert_eq!(detail["data"]["color"], "#D62126");
        assert_eq!(detail["data"]["polylines"].as_array().unwrap().len(), 2);
        let stops_arr = detail["data"]["stops"].as_array().unwrap();
        assert_eq!(stops_arr.len(), 2);
        assert_eq!(stops_arr[0]["id"], "S1");
        assert!(stops_arr[0].get("sh_id").is_none());
    }

    #[test]
    fn builds_sorted_halte_first_stops_and_corridors() {
        let mut map = HashMap::new();
        map.insert(
            "B001".to_string(),
            TjStopAccum {
                id: "B001".to_string(),
                name: "Jln. Test".to_string(),
                lat: -6.2,
                lng: 106.8,
                routes: vec![("JAK.01".into(), "#4CB1E1".into(), "Mikrotrans".into())],
            },
        );
        map.insert(
            "H001".to_string(),
            TjStopAccum {
                id: "H001".to_string(),
                name: "Harmoni".to_string(),
                lat: -6.16,
                lng: 106.82,
                routes: vec![
                    ("3H".into(), "#FDCB1C".into(), "BRT".into()),
                    ("1".into(), "#D62126".into(), "BRT".into()),
                ],
            },
        );
        let (stops, slug_to_raw, raw_to_slug) = build_stops_json(&map);
        assert_eq!(stops[0]["id"], "harmoni");
        assert_eq!(stops[0]["is_hub"], true);
        assert_eq!(stops[0]["primary_corridor"], "1");
        assert_eq!(stops[0]["corridors"], serde_json::json!(["1", "3H"]));
        assert_eq!(stops[1]["id"], "jln-test");
        assert_eq!(stops[1]["is_hub"], false);
        assert_eq!(slug_to_raw.get("harmoni").map(String::as_str), Some("H001"));
        assert_eq!(raw_to_slug.get("B001").map(String::as_str), Some("jln-test"));
    }

    #[test]
    fn slugifies_and_shortens_stop_names() {
        assert_eq!(slugify_stop_name("Petojo"), "petojo");
        assert_eq!(slugify_stop_name("Petojo - BRT"), "petojo");
        assert_eq!(slugify_stop_name("Halte Tes Panjang\u{00a0}A12345"), "halte-tes-panjang");
        assert_eq!(slugify_stop_name("Halte Uji\u{00a0} - BRT"), "halte-uji");
        assert_eq!(slugify_stop_name("Monumen Nasional"), "monumen-nasional");
        let long_slug = slugify_stop_name("Simpang Pramuka Pemuda Rawamangun Selatan");
        assert!(long_slug.len() <= 22);
        assert!(!long_slug.ends_with('-'));

        let mut map = HashMap::new();
        map.insert(
            "B1".to_string(),
            TjStopAccum {
                id: "B1".to_string(),
                name: "Petojo".to_string(),
                lat: -6.16,
                lng: 106.81,
                routes: vec![("1A".into(), "#00609C".into(), "Non-BRT".into())],
            },
        );
        map.insert(
            "H001".to_string(),
            TjStopAccum {
                id: "H001".to_string(),
                name: "Petojo".to_string(),
                lat: -6.16,
                lng: 106.81,
                routes: vec![("3".into(), "#FDCB1C".into(), "BRT".into())],
            },
        );
        let (stops, slug_to_raw, _) = build_stops_json(&map);
        assert_eq!(stops[0]["id"], "petojo");
        assert_eq!(stops[1]["id"], "petojo-2");
        assert_eq!(slug_to_raw.get("petojo").map(String::as_str), Some("H001"));
        assert_eq!(slug_to_raw.get("petojo-2").map(String::as_str), Some("B1"));
    }

    #[test]
    fn extracts_fallback_stop_etas() {
        let json_payload = serde_json::json!({
            "bus_body_no": "TJ-223",
            "latitude": -6.20,
            "longitude": 106.82,
            "route_code": "1",
            "stops": [
                { "stop_id": "G00024", "parent_stop_id": "H00131P", "eta": 4 },
                { "stop_id": "G00025", "parent_stop_id": "H00131P", "eta": 2 },
                { "stop_id": "G00099", "parent_stop_id": "H00999P", "eta": 25 }
            ]
        });
        let mut tj: TjBusPayload = serde_json::from_value(json_payload).unwrap();
        let fallback_stops = tj.stops.take();
        let eta_map = build_fallback_eta_map(fallback_stops.as_deref()).unwrap();
        let raw = normalize_tj_bus(tj).unwrap();
        let rec = extract_tj_eta_record(Some(&eta_map), &raw, 1000).unwrap();
        assert_eq!(rec.stop_etas.get("H00131P"), Some(&2));
        assert_eq!(rec.stop_etas.get("G00025"), Some(&2));
        assert!(!rec.stop_etas.contains_key("H00999P"));
    }

    #[test]
    fn classifies_jakarta_route_categories() {
        assert_eq!(classify_route_category("1", "BRT"), "brt");
        assert_eq!(classify_route_category("14", ""), "brt");
        assert_eq!(classify_route_category("3H", "BRT"), "lintas");
        assert_eq!(classify_route_category("JAK.10", "Mikrotrans"), "mikro");
        assert_eq!(classify_route_category("SH1", "Bandara"), "bandara");
        assert_eq!(classify_route_category("1K", ""), "royaltrans");
        assert_eq!(classify_route_category("B13", "Angkutan Umum"), "royaltrans");
        assert_eq!(classify_route_category("9X", "Royaltrans"), "royaltrans");
        assert_eq!(classify_route_category("D41", "Transjabodetabek"), "jabodetabek");
        assert_eq!(classify_route_category("S21", ""), "jabodetabek");
        assert_eq!(classify_route_category("BW1", "Bus Wisata"), "wisata");
        assert_eq!(classify_route_category("1B", "Angkutan Umum Integrasi"), "non_brt");
    }

    #[test]
    fn extracts_eta_record_from_parent_stop_map() {
        let mut eta_map = HashMap::new();
        eta_map.insert("h00131p".to_string(), serde_json::json!(3));
        eta_map.insert("B00102P".to_string(), serde_json::json!("20"));
        eta_map.insert("OVER_20".to_string(), serde_json::json!(21));
        eta_map.insert("TOO_FAR".to_string(), serde_json::json!(999));

        let payload: TjBusPayload = serde_json::from_value(serde_json::json!({
            "bus_body_no": "DMR-731",
            "latitude": -6.176,
            "longitude": 106.823,
            "route_code": "1",
            "route_color": "D62126",
            "trip_headsign": "Blok M",
            "next_stops": "H00268S-Kebon Sirih",
            "prev_stops": "H00131P-Monumen Nasional"
        }))
        .unwrap();
        let raw = normalize_tj_bus(payload).unwrap();
        let rec = extract_tj_eta_record(Some(&eta_map), &raw, 1000).expect("valid eta record");
        assert_eq!(rec.bus_id, "DMR-731");
        assert_eq!(rec.corridor, "1");
        assert_eq!(rec.stop_etas.get("H00131P"), Some(&3));
        assert_eq!(rec.stop_etas.get("B00102P"), Some(&20));
        assert!(!rec.stop_etas.contains_key("OVER_20"));
        assert!(!rec.stop_etas.contains_key("TOO_FAR"));
    }

    #[test]
    fn rejects_invalid_colors_and_path_traversal_route_ids() {
        assert_eq!(ensure_hash_color(Some("D62126")).as_deref(), Some("#D62126"));
        assert_eq!(ensure_hash_color(Some(" #abc ")).as_deref(), Some("#abc"));
        assert_eq!(ensure_hash_color(Some("red;background:url(https://evil.com)")), None);
        assert_eq!(ensure_hash_color(Some("000000;expr")), None);

        assert!(is_valid_tj_route_id("1"));
        assert!(is_valid_tj_route_id("JAK.10"));
        assert!(is_valid_tj_route_id("D41"));
        assert!(!is_valid_tj_route_id(".."));
        assert!(!is_valid_tj_route_id("."));
        assert!(!is_valid_tj_route_id("1..2"));
        assert!(!is_valid_tj_route_id(".hidden"));
        assert!(!is_valid_tj_route_id("1/2"));
    }

    #[test]
    fn rejects_malformed_mqtt_varint() {
        // 5-byte remaining length with continuation bit set on every byte
        let malformed = [0x30, 0x80, 0x80, 0x80, 0x80, 0x01];
        assert!(parse_next_mqtt_packet(&malformed).is_err());
    }
}
