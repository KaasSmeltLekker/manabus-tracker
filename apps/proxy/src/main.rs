mod admin;
mod jakarta;
mod public_api;
mod socket_bridge;

use admin::{
    verify_secret, AdminStore, CityPopup, CustomBus, CustomCorridor, CustomStop, GistConfig,
    MenuLink,
};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header as JwtHeader, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use socketioxide::SocketIo;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex as StdMutex,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::RwLock;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

const CACHE_FRESH_TTL: Duration = Duration::from_secs(15 * 60);
const CACHE_STALE_TTL: Duration = Duration::from_secs(60 * 60);
const MAX_CACHE_ENTRIES: usize = 512;
const ADMIN_MAX_FAILS: u32 = 8;
const ADMIN_RATE_WINDOW: Duration = Duration::from_secs(15 * 60);
const ADMIN_LIMITER_MAX_KEYS: usize = 1024;
const ADMIN_SESSION_COOKIE: &str = "manabus_admin";
const ADMIN_SESSION_TTL_SECS: u64 = 8 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AdminSessionClaims {
    sub: String,
    jti: String,
    iat: usize,
    exp: usize,
}

struct AdminSessionManager {
    signing_key: Vec<u8>,
    revoked: StdMutex<HashMap<String, usize>>,
    counter: AtomicU64,
}

impl AdminSessionManager {
    fn from_env() -> Self {
        let signing_key = std::env::var("ADMIN_SESSION_SECRET")
            .ok()
            .map(|v| v.trim().as_bytes().to_vec())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(Self::generate_ephemeral_key);
        Self::with_key(signing_key)
    }

    fn with_key(signing_key: Vec<u8>) -> Self {
        Self {
            signing_key,
            revoked: StdMutex::new(HashMap::new()),
            counter: AtomicU64::new(1),
        }
    }

    fn generate_ephemeral_key() -> Vec<u8> {
        let mut buf = [0u8; 32];
        getrandom::getrandom(&mut buf).expect("OS CSPRNG unavailable");
        buf.to_vec()
    }

    fn now_unix_secs() -> usize {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as usize
    }

    fn issue(&self, username: &str) -> anyhow::Result<String> {
        let now = Self::now_unix_secs();
        let exp = now.saturating_add(ADMIN_SESSION_TTL_SECS as usize);
        let seq = self.counter.fetch_add(1, Ordering::Relaxed);
        let jti = format!("{now}-{seq}");
        let claims = AdminSessionClaims {
            sub: username.to_string(),
            jti,
            iat: now,
            exp,
        };
        let token = encode(
            &JwtHeader::new(Algorithm::HS256),
            &claims,
            &EncodingKey::from_secret(&self.signing_key),
        )?;
        Ok(token)
    }

    fn decode_claims(&self, token: &str) -> Option<AdminSessionClaims> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        decode::<AdminSessionClaims>(
            token,
            &DecodingKey::from_secret(&self.signing_key),
            &validation,
        )
        .ok()
        .map(|data| data.claims)
    }

    fn verify(&self, token: &str) -> Option<AdminSessionClaims> {
        let claims = self.decode_claims(token)?;
        let now = Self::now_unix_secs();
        let mut guard = self.revoked.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, &mut exp| exp > now);
        if guard.contains_key(&claims.jti) {
            return None;
        }
        Some(claims)
    }

    fn revoke(&self, token: &str) {
        let Some(claims) = self.decode_claims(token) else {
            return;
        };
        let now = Self::now_unix_secs();
        let mut guard = self.revoked.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, &mut exp| exp > now);
        if claims.exp > now {
            guard.insert(claims.jti, claims.exp);
        }
    }
}

#[derive(Clone)]
#[allow(dead_code)]
struct CachedEntry {
    body: Bytes,
    fetched_at: Instant,
}

struct AdminRateLimiter {
    entries: StdMutex<HashMap<String, (u32, Instant)>>,
}

impl AdminRateLimiter {
    fn new() -> Self {
        Self {
            entries: StdMutex::new(HashMap::new()),
        }
    }

    fn is_blocked(&self, key: &str, now: Instant) -> bool {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, (_, first)| now.saturating_duration_since(*first) < ADMIN_RATE_WINDOW);
        matches!(guard.get(key), Some((count, _)) if *count >= ADMIN_MAX_FAILS)
    }

    fn record_failure(&self, key: &str, now: Instant) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, (_, first)| now.saturating_duration_since(*first) < ADMIN_RATE_WINDOW);
        if !guard.contains_key(key) && guard.len() >= ADMIN_LIMITER_MAX_KEYS {
            if let Some(evict) = guard
                .iter()
                .filter(|(_, (count, _))| *count < ADMIN_MAX_FAILS)
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone())
                .or_else(|| {
                    guard
                        .iter()
                        .min_by_key(|(_, (_, ts))| *ts)
                        .map(|(k, _)| k.clone())
                })
            {
                guard.remove(&evict);
            }
        }
        guard
            .entry(key.to_string())
            .and_modify(|(count, _)| *count = count.saturating_add(1))
            .or_insert((1, now));
    }

    fn clear(&self, key: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(key);
    }
}

pub(crate) struct AppState {
    default_pref: String,
    env_path: Option<PathBuf>,
    admin_username: Option<String>,
    admin_secret: Option<String>,
    pub(crate) admin_store: AdminStore,
    pub(crate) live: socket_bridge::LiveCache,
    pub(crate) upstream_health: socket_bridge::UpstreamHealth,
    pub(crate) jakarta: Option<Arc<jakarta::JakartaClient>>,
    pub(crate) jakarta_health: Option<socket_bridge::UpstreamHealth>,
    io: SocketIo,
    response_cache: RwLock<HashMap<String, CachedEntry>>,
    admin_limiter: AdminRateLimiter,
    admin_sessions: AdminSessionManager,
    pub(crate) public_limiter: public_api::PublicRateLimiter,
    pub(crate) trust_proxy: bool,
    pub(crate) jakarta_only: bool,
    allowed_origins: Vec<HeaderValue>,
}

fn parse_jakarta_only_flag(val: Option<&str>) -> bool {
    let Some(raw) = val else {
        return true;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return true;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

fn city_paused_response() -> Response {
    no_store_json(
        StatusCode::SERVICE_UNAVAILABLE,
        serde_json::json!({
            "ok": false,
            "paused": true,
            "error": "coming soon",
        }),
    )
}

fn json_bytes_response(body: Bytes, cache_control: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache_control)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        body,
    )
        .into_response()
}

pub(crate) fn no_store_json(status: StatusCode, body: Value) -> Response {
    let bytes = Bytes::from(serde_json::to_vec(&body).unwrap_or_default());
    (
        status,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response()
}

fn cache_insert(cache: &mut HashMap<String, CachedEntry>, key: String, entry: CachedEntry) {
    if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(&key) {
        cache.retain(|_, v| v.fetched_at.elapsed() < CACHE_STALE_TTL);
    }
    while cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(&key) {
        let evict_key = cache
            .iter()
            .filter(|(k, _)| k.starts_with("route-corridor:"))
            .min_by_key(|(_, v)| v.fetched_at)
            .map(|(k, _)| k.clone())
            .or_else(|| {
                cache
                    .iter()
                    .min_by_key(|(_, v)| v.fetched_at)
                    .map(|(k, _)| k.clone())
            });
        match evict_key {
            Some(k) => {
                cache.remove(&k);
            }
            None => break,
        }
    }
    cache.insert(key, entry);
}

fn parse_cors_origins(raw: &str) -> Vec<HeaderValue> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<HeaderValue>().ok())
        .collect()
}

fn parse_explicit_cors_origins(raw: &str) -> Vec<HeaderValue> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        .filter_map(|s| s.parse::<HeaderValue>().ok())
        .collect()
}

fn resolve_allowed_origins(raw: &str) -> Vec<HeaderValue> {
    let trimmed = raw.trim();
    if trimmed == "*" {
        return Vec::new();
    }
    let origins = parse_cors_origins(trimmed);
    if origins.is_empty() {
        vec![HeaderValue::from_static("http://localhost:5173")]
    } else {
        origins
    }
}

fn build_cors_layer(raw: &str) -> CorsLayer {
    let origins = resolve_allowed_origins(raw);
    let layer = if origins.is_empty() {
        CorsLayer::new().allow_origin(Any)
    } else {
        CorsLayer::new().allow_origin(AllowOrigin::list(origins))
    };
    layer.allow_methods(Any).allow_headers(Any)
}

fn build_admin_cors_layer(raw: &str) -> CorsLayer {
    let mut origins = parse_explicit_cors_origins(raw);
    if origins.is_empty() {
        tracing::warn!(
            "ALLOW_ORIGIN is wildcard or empty; restricting admin CORS to explicit defaults"
        );
        origins = vec![
            HeaderValue::from_static("http://localhost:5173"),
            HeaderValue::from_static("https://manabus-tracker.pages.dev"),
        ];
    }
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_credentials(true)
        .allow_methods([Method::GET, Method::POST, Method::DELETE, Method::OPTIONS])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            HeaderName::from_static("x-requested-with"),
        ])
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let env_path = dotenvy::dotenv().ok().or_else(|| find_env_file(None));
    tracing_subscriber::fmt::init();

    let http = reqwest::Client::builder()
        .tcp_nodelay(true)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .pool_max_idle_per_host(8)
        .build()?;

    let admin_username = std::env::var("ADMIN_USERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let admin_secret = std::env::var("ADMIN_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let admin_data_path = std::env::var("ADMIN_DATA_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("admin_overrides.json"));
    let admin_store = AdminStore::load_with_gist(admin_data_path, GistConfig::from_env(http.clone())).await;

    let jakarta_only = parse_jakarta_only_flag(std::env::var("JAKARTA_ONLY").ok().as_deref());
    tracing::info!(jakarta_only, "non-Jakarta NGI upstreams paused");

    let (socket_layer, io) = SocketIo::new_layer();
    let live = socket_bridge::LiveCache::default();
    let upstream_health = socket_bridge::UpstreamHealth::new();
    socket_bridge::register_namespace(&io, live.clone());

    let jakarta = jakarta::JakartaClient::from_env(http.clone());
    let jakarta_health = if let Some(tj) = jakarta.as_ref() {
        let tj_health = socket_bridge::UpstreamHealth::new();
        jakarta::spawn_stream(tj.clone(), io.clone(), live.clone(), tj_health.clone());
        Some(tj_health)
    } else {
        None
    };

    let allow_origin = std::env::var("ALLOW_ORIGIN").unwrap_or_else(|_| "http://localhost:5173".into());
    let allowed_origins = resolve_allowed_origins(&allow_origin);

    let state = Arc::new(AppState {
        default_pref: std::env::var("DEFAULT_PREF").unwrap_or_else(|_| "3101".into()),
        env_path,
        admin_username,
        admin_secret,
        admin_store,
        live,
        upstream_health,
        jakarta,
        jakarta_health,
        io,
        response_cache: RwLock::new(HashMap::new()),
        admin_limiter: AdminRateLimiter::new(),
        admin_sessions: AdminSessionManager::from_env(),
        public_limiter: public_api::PublicRateLimiter::new(),
        trust_proxy: std::env::var("TRUST_PROXY")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")),
        jakarta_only,
        allowed_origins,
    });

    let cors = build_cors_layer(&allow_origin);
    let admin_cors = build_admin_cors_layer(&allow_origin);
    let public_cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::OPTIONS])
        .allow_headers(Any);

    let fake_bus_state = state.clone();
    tokio::spawn(async move {
        loop {
            sync_fake_buses(&fake_bus_state).await;
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    });

    let public_app = public_api::router()
        .layer(CompressionLayer::new())
        .layer(public_cors)
        .with_state(state.clone());

    let admin_app = Router::new()
        .route(
            "/api/admin/auth",
            post(admin_auth).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/admin/session", get(admin_session))
        .route("/api/admin/logout", post(admin_logout))
        .route("/api/admin/state", get(admin_state))
        .route("/api/admin/menu-links", post(admin_set_menu_links))
        .route(
            "/api/admin/popup",
            post(admin_set_popup).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route("/api/admin/corridors", post(admin_upsert_corridor))
        .route("/api/admin/corridors/order", post(admin_set_corridor_order))
        .route("/api/admin/corridors/groups", post(admin_set_corridor_groups))
        .route("/api/admin/corridors/stop-order", post(admin_set_leg_stop_order))
        .route("/api/admin/corridors/termini", post(admin_set_corridor_termini))
        .route("/api/admin/corridors/:pref/:code", delete(admin_remove_corridor))
        .route("/api/admin/corridors/:pref/:code/restore", post(admin_restore_corridor))
        .route("/api/admin/stops", post(admin_upsert_stop))
        .route("/api/admin/stops/bold", post(admin_set_stop_bold))
        .route("/api/admin/stops/:pref/:id", delete(admin_remove_stop))
        .route("/api/admin/stops/:pref/:id/restore", post(admin_restore_stop))
        .route("/api/admin/buses", post(admin_upsert_bus))
        .route("/api/admin/buses/:pref/:id", delete(admin_remove_bus))
        .route("/api/admin/reset/:pref", post(admin_reset_city))
        .layer(CompressionLayer::new())
        .layer(admin_cors)
        .with_state(state.clone());

    let internal_app = Router::new()
        .route("/api/health", get(health))
        .route("/api/status", get(get_status))
        .route("/api/trans", get(get_trans))
        .route("/api/corridors", get(get_corridors))
        .route("/api/routes", get(get_routes))
        .route("/api/route-corridor", get(get_route_corridor))
        .route("/api/network", get(get_network))
        .route("/api/route-detail", get(get_route_detail))
        .route("/api/stop-arrivals", get(get_stop_arrivals))
        .route("/api/site-config", get(get_site_config))
        .layer(CompressionLayer::new())
        .layer(socket_layer)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            guard_socketio,
        ))
        .layer(cors)
        .with_state(state);

    let app = Router::new()
        .merge(public_app)
        .merge(admin_app)
        .fallback_service(internal_app);

    let bind_addr = std::env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    tracing::info!("listening on {bind_addr}");
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

async fn health() -> &'static str {
    "ok"
}

fn check_internal_rate(state: &AppState, headers: &HeaderMap, addr: SocketAddr) -> Option<Response> {
    let key = client_ip_key(headers, Some(addr.ip()), state.trust_proxy);
    let rate = state.public_limiter.check(&key, Instant::now());
    if !rate.allowed {
        return Some(public_api::rate_limited_response(rate));
    }
    None
}

async fn guard_socketio(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if req.uri().path().starts_with("/socket.io") {
        if !state.allowed_origins.is_empty() {
            if let Some(origin) = req.headers().get(header::ORIGIN) {
                if !state.allowed_origins.iter().any(|allowed| allowed == origin) {
                    return no_store_json(
                        StatusCode::FORBIDDEN,
                        serde_json::json!({ "error": "origin not allowed" }),
                    );
                }
            }
        }
        if let Some(ConnectInfo(addr)) = req.extensions().get::<ConnectInfo<SocketAddr>>().copied() {
            if let Some(resp) = check_internal_rate(&state, req.headers(), addr) {
                return resp;
            }
        }
    }
    next.run(req).await
}

async fn get_status(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    let now = socket_bridge::now_unix();
    let buses = state.live.counts(now);
    let upstream_connected = state.upstream_health.is_connected();
    let jakarta_connected = state
        .jakarta_health
        .as_ref()
        .map(|h| h.is_connected())
        .unwrap_or(false);
    let last_event_age_s = state.upstream_health.last_event_age_s(now);
    let uptime_s = state.upstream_health.uptime_s();
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "upstream_connected": upstream_connected,
            "jakarta_connected": jakarta_connected,
            "jakarta_only": state.jakarta_only,
            "last_event_age_s": last_event_age_s,
            "buses": buses,
            "uptime_s": uptime_s,
        }),
    )
}

async fn get_trans(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    city_paused_response()
}

#[derive(Deserialize)]
struct PrefQuery {
    pref: Option<String>,
}

fn resolve_pref<'a>(requested: Option<&'a str>, default: &'a str) -> &'a str {
    match requested.map(str::trim) {
        Some(p) if socket_bridge::operator_offset(p).is_some() => p,
        _ => default,
    }
}

#[derive(Deserialize)]
struct NetworkQuery {
    pref: Option<String>,
}

#[derive(Deserialize)]
struct RouteDetailQuery {
    pref: Option<String>,
    code: Option<String>,
}

#[derive(Deserialize)]
struct StopArrivalsQuery {
    pref: Option<String>,
    stop_id: Option<String>,
}

async fn get_network(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<NetworkQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    if q.pref.as_deref().map(str::trim) != Some(jakarta::JAKARTA_PREF) {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid city scope" }),
        );
    }
    let Some(client) = state.jakarta.clone() else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "service unavailable" }),
        );
    };
    let (bytes, ready, etag) = client.network_snapshot().await;
    if !ready {
        return json_bytes_response(bytes, "no-store");
    }
    let etag_val = HeaderValue::from_str(&etag)
        .unwrap_or_else(|_| HeaderValue::from_static("\"mb-net-ready\""));
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|inm| {
            inm.split(',')
                .map(str::trim)
                .any(|tag| tag == etag || tag.trim_start_matches("W/") == etag)
        })
    {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=300, stale-while-revalidate=600"),
                ),
                (header::ETAG, etag_val),
                (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            ],
        )
            .into_response();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300, stale-while-revalidate=600"),
            ),
            (header::ETAG, etag_val),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response()
}

async fn get_stop_arrivals(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<StopArrivalsQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    if q.pref.as_deref().map(str::trim) != Some(jakarta::JAKARTA_PREF) {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid city scope" }),
        );
    }
    let id = q.stop_id.as_deref().unwrap_or("").trim().to_ascii_lowercase();
    if id.is_empty()
        || id.len() > 48
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid stop id" }),
        );
    }
    let Some(client) = state.jakarta.clone() else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "service unavailable" }),
        );
    };
    no_store_json(StatusCode::OK, client.stop_arrivals(&id).await)
}

async fn get_route_detail(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<RouteDetailQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    if q.pref.as_deref().map(str::trim) != Some(jakarta::JAKARTA_PREF) {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid city scope" }),
        );
    }
    let id = q.code.as_deref().unwrap_or("").trim().to_uppercase();
    if !jakarta::is_valid_tj_route_id(&id) {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid route code" }),
        );
    }
    let Some(client) = state.jakarta.clone() else {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "service unavailable" }),
        );
    };
    match client.fetch_route_detail(&id).await {
        Ok(val) => {
            let bytes = Bytes::from(serde_json::to_vec(&val).unwrap_or_default());
            json_bytes_response(bytes, "public, max-age=300")
        }
        Err(e) if e.to_string().contains("route not found") => no_store_json(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "route not found" }),
        ),
        Err(e) => {
            tracing::warn!(%id, "route detail fetch failed: {e:#}");
            no_store_json(
                StatusCode::BAD_GATEWAY,
                serde_json::json!({ "error": "upstream unavailable" }),
            )
        }
    }
}

async fn invalidate_city_cache(state: &AppState, pref: &str) {
    let mut guard = state.response_cache.write().await;
    guard.remove(&format!("corridors:{pref}"));
    guard.remove(&format!("routes:{pref}"));
    let prefix = format!("route-corridor:{pref}:");
    guard.retain(|k, _| !k.starts_with(&prefix));
}

async fn get_corridors(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PrefQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    let pref = resolve_pref(q.pref.as_deref(), &state.default_pref).to_string();
    if pref == jakarta::JAKARTA_PREF {
        return no_store_json(
            StatusCode::OK,
            serde_json::json!({ "status": 1, "message": "Success", "data": [] }),
        );
    }
    city_paused_response()
}

async fn get_routes(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PrefQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    let pref = resolve_pref(q.pref.as_deref(), &state.default_pref).to_string();
    if pref == jakarta::JAKARTA_PREF {
        return no_store_json(
            StatusCode::OK,
            serde_json::json!({ "status": 1, "message": "Success", "data": [] }),
        );
    }
    city_paused_response()
}

#[derive(Deserialize)]
pub(crate) struct RouteCorridorQuery {
    pub(crate) pref: Option<String>,
    pub(crate) kor: String,
    pub(crate) origin: String,
    pub(crate) toward: String,
}

async fn get_route_corridor(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<RouteCorridorQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    let kor = q.kor.trim();
    if kor.is_empty() || kor.len() > 32 || q.origin.len() > 120 || q.toward.len() > 120 {
        return no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid corridor query" }),
        );
    }
    let _pref = resolve_pref(q.pref.as_deref(), &state.default_pref);
    city_paused_response()
}

fn find_env_file(initial: Option<&FsPath>) -> Option<PathBuf> {
    if let Some(p) = initial {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for dir in cwd.ancestors() {
            let candidate = dir.join(".env");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            for dir in parent.ancestors() {
                let candidate = dir.join(".env");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn parse_env_file(path: &FsPath) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return map;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(trimmed);
        let Some((raw_key, raw_val)) = body.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if key.is_empty() {
            continue;
        }
        let val = raw_val.trim();
        let unquoted = if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            &val[1..val.len() - 1]
        } else {
            val
        };
        map.insert(key.to_string(), unquoted.to_string());
    }
    map
}

fn push_admin_account(accounts: &mut Vec<(String, String)>, user: &str, secret: &str) {
    let u = user.trim();
    let s = secret.trim();
    if u.is_empty() || s.is_empty() {
        return;
    }
    if !accounts.iter().any(|(eu, es)| eu == u && es == s) {
        accounts.push((u.to_string(), s.to_string()));
    }
}

fn parse_admin_accounts_from_map(vars: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut accounts = Vec::new();
    if let Some(secret) = vars
        .get("ADMIN_SECRET")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let user = vars
            .get("ADMIN_USERNAME")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("admin");
        push_admin_account(&mut accounts, user, secret);
    }
    if let Some(raw_list) = vars.get("ADMIN_ACCOUNTS") {
        for entry in raw_list.split([',', ';']) {
            if let Some((u, s)) = entry.trim().split_once(':') {
                push_admin_account(&mut accounts, u, s);
            }
        }
    }
    let mut suffixed_keys: Vec<(&String, &String)> = vars
        .iter()
        .filter(|(k, _)| k.starts_with("ADMIN_SECRET_"))
        .collect();
    suffixed_keys.sort_by(|a, b| a.0.cmp(b.0));
    for (k, secret_val) in suffixed_keys {
        let Some(suffix) = k.strip_prefix("ADMIN_SECRET_") else {
            continue;
        };
        let secret = secret_val.trim();
        if secret.is_empty() {
            continue;
        }
        let user_key = format!("ADMIN_USERNAME_{suffix}");
        if let Some(user) = vars
            .get(&user_key)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            push_admin_account(&mut accounts, user, secret);
        }
    }
    accounts
}

fn current_admin_accounts(state: &AppState) -> Vec<(String, String)> {
    let mut vars: HashMap<String, String> = std::env::vars()
        .filter(|(k, _)| k.starts_with("ADMIN_"))
        .collect();
    if let Some(u) = &state.admin_username {
        vars.entry("ADMIN_USERNAME".to_string())
            .or_insert_with(|| u.clone());
    }
    if let Some(s) = &state.admin_secret {
        vars.entry("ADMIN_SECRET".to_string())
            .or_insert_with(|| s.clone());
    }
    if let Some(path) = find_env_file(state.env_path.as_deref()) {
        for (k, v) in parse_env_file(&path) {
            if k.starts_with("ADMIN_") {
                vars.insert(k, v);
            }
        }
    }
    parse_admin_accounts_from_map(&vars)
}

fn check_admin_accounts(
    accounts: &[(String, String)],
    provided_user: &str,
    provided_secret: &str,
) -> bool {
    let mut matched = false;
    for (expected_user, expected_secret) in accounts {
        let user_ok = verify_secret(&Some(expected_user.clone()), provided_user);
        let secret_ok = verify_secret(&Some(expected_secret.clone()), provided_secret);
        matched |= user_ok && secret_ok;
    }
    matched
}

fn check_active_admin_user(state: &AppState, sub: &str) -> bool {
    let accounts = current_admin_accounts(state);
    accounts
        .iter()
        .any(|(user, _)| verify_secret(&Some(user.clone()), sub))
}

pub(crate) fn normalize_ip_key(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => {
            let segs = v6.segments();
            format!(
                "{:x}:{:x}:{:x}:{:x}::/64",
                segs[0], segs[1], segs[2], segs[3]
            )
        }
    }
}

pub(crate) fn client_ip_key(
    headers: &HeaderMap,
    peer: Option<IpAddr>,
    trust_proxy: bool,
) -> String {
    if trust_proxy {
        if let Some(cf) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
            if let Ok(ip) = cf.trim().parse::<IpAddr>() {
                return normalize_ip_key(ip);
            }
        }
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(last) = xff.rsplit(',').next().map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(ip) = last.parse::<IpAddr>() {
                    return normalize_ip_key(ip);
                }
            }
        }
    }
    peer.map(normalize_ip_key)
        .unwrap_or_else(|| "unknown".into())
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = auth.trim();
        if let Some(token) = trimmed.strip_prefix("Bearer ") {
            let tok = token.trim();
            if !tok.is_empty() {
                return Some(tok.to_string());
            }
        }
    }
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let mut kv = part.trim().splitn(2, '=');
            let k = kv.next().map(str::trim).unwrap_or("");
            let v = kv.next().map(str::trim).unwrap_or("");
            if k == ADMIN_SESSION_COOKIE && !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn is_https_request(headers: &HeaderMap, trust_proxy: bool) -> bool {
    if trust_proxy
        && headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
    {
        return true;
    }
    headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("https://"))
}

fn build_session_cookie(token: &str, max_age: u64, secure: bool) -> HeaderValue {
    let raw = if secure {
        format!(
            "{ADMIN_SESSION_COOKIE}={token}; Path=/api/admin; HttpOnly; SameSite=None; Secure; Max-Age={max_age}"
        )
    } else {
        format!(
            "{ADMIN_SESSION_COOKIE}={token}; Path=/api/admin; HttpOnly; SameSite=Lax; Max-Age={max_age}"
        )
    };
    HeaderValue::from_str(&raw).unwrap_or_else(|_| {
        HeaderValue::from_static("manabus_admin=; Path=/api/admin; HttpOnly; Max-Age=0")
    })
}

fn has_csrf_header(headers: &HeaderMap) -> bool {
    headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty())
        || headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim_start().starts_with("Bearer "))
}

fn require_admin(state: &AppState, headers: &HeaderMap, peer: Option<IpAddr>) -> Option<Response> {
    let client_key = format!("ip:{}", client_ip_key(headers, peer, state.trust_proxy));
    let now = Instant::now();
    if state.admin_limiter.is_blocked(&client_key, now) {
        return Some(no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({ "error": "terlalu banyak percobaan gagal, coba lagi nanti" }),
        ));
    }
    if !has_csrf_header(headers) {
        return Some(no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        ));
    }
    let Some(token) = extract_session_token(headers) else {
        return Some(no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        ));
    };
    let Some(claims) = state.admin_sessions.verify(&token) else {
        state.admin_limiter.record_failure(&client_key, now);
        return Some(no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        ));
    };
    if !check_active_admin_user(state, &claims.sub) {
        state.admin_sessions.revoke(&token);
        return Some(no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        ));
    }
    None
}

#[derive(Deserialize)]
struct AuthPayload {
    username: String,
    secret: String,
}

async fn admin_auth(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<AuthPayload>,
) -> Response {
    let client_ip = client_ip_key(&headers, Some(addr.ip()), state.trust_proxy);
    let ip_key = format!("ip:{client_ip}");
    let username = payload.username.trim();
    let user_norm = username.to_ascii_lowercase();
    let user_key = (!user_norm.is_empty()).then(|| format!("ipuser:{client_ip}:{user_norm}"));
    let now = Instant::now();
    if state.admin_limiter.is_blocked(&ip_key, now)
        || user_key
            .as_deref()
            .is_some_and(|uk| state.admin_limiter.is_blocked(uk, now))
    {
        return no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({ "error": "terlalu banyak percobaan gagal, coba lagi nanti" }),
        );
    }
    let accounts = current_admin_accounts(&state);
    if accounts.is_empty() {
        return no_store_json(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({ "error": "admin secret not configured" }),
        );
    }
    if check_admin_accounts(&accounts, username, payload.secret.trim()) {
        state.admin_limiter.clear(&ip_key);
        if let Some(ref uk) = user_key {
            state.admin_limiter.clear(uk);
        }
        let Ok(token) = state.admin_sessions.issue(username) else {
            return no_store_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({ "error": "failed to issue session" }),
            );
        };
        let cookie = build_session_cookie(
            &token,
            ADMIN_SESSION_TTL_SECS,
            is_https_request(&headers, state.trust_proxy),
        );
        let mut resp = no_store_json(
            StatusCode::OK,
            serde_json::json!({
                "ok": true,
                "username": username,
                "token": token,
                "expires_in": ADMIN_SESSION_TTL_SECS,
            }),
        );
        resp.headers_mut().append(header::SET_COOKIE, cookie);
        resp
    } else {
        state.admin_limiter.record_failure(&ip_key, now);
        if let Some(ref uk) = user_key {
            state.admin_limiter.record_failure(uk, now);
        }
        no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "username atau password salah" }),
        )
    }
}

async fn admin_session(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let client_key = format!("ip:{}", client_ip_key(&headers, Some(addr.ip()), state.trust_proxy));
    let now = Instant::now();
    if state.admin_limiter.is_blocked(&client_key, now) {
        return no_store_json(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({ "error": "terlalu banyak percobaan gagal, coba lagi nanti" }),
        );
    }
    if !has_csrf_header(&headers) {
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    }
    let Some(token) = extract_session_token(&headers) else {
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    };
    let Some(claims) = state.admin_sessions.verify(&token) else {
        state.admin_limiter.record_failure(&client_key, now);
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    };
    if !check_active_admin_user(&state, &claims.sub) {
        state.admin_sessions.revoke(&token);
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    }
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "username": claims.sub,
        }),
    )
}

async fn admin_logout(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    if !has_csrf_header(&headers) {
        return no_store_json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    }
    if let Some(token) = extract_session_token(&headers) {
        state.admin_sessions.revoke(&token);
    }
    let cookie = build_session_cookie("", 0, is_https_request(&headers, state.trust_proxy));
    let mut resp = no_store_json(StatusCode::OK, serde_json::json!({ "ok": true }));
    resp.headers_mut().append(header::SET_COOKIE, cookie);
    resp
}

async fn admin_state(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PrefQuery>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(q.pref.as_deref(), &state.default_pref).to_string();
    let (overrides, menu_links) = tokio::join!(
        state.admin_store.city_overrides(&pref),
        state.admin_store.menu_links(),
    );
    let upstream_corridors = Value::Array(vec![]);
    let upstream_stops = Value::Array(vec![]);
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "pref": pref,
            "upstream_corridors": upstream_corridors,
            "upstream_stops": upstream_stops,
            "overrides": overrides,
            "menu_links": menu_links,
        }),
    )
}

async fn get_site_config(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<PrefQuery>,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    let pref = resolve_pref(q.pref.as_deref(), &state.default_pref).to_string();
    let (menu_links, welcome_popup) = tokio::join!(
        state.admin_store.menu_links(),
        state.admin_store.city_popup(&pref),
    );
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "ok": true,
            "pref": pref,
            "jakarta_only": state.jakarta_only,
            "menu_links": menu_links,
            "welcome_popup": welcome_popup,
        }),
    )
}

#[derive(Deserialize)]
struct MenuLinksPayload {
    links: Vec<MenuLink>,
}

async fn admin_set_menu_links(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<MenuLinksPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    match state.admin_store.set_menu_links(payload.links).await {
        Ok(menu_links) => no_store_json(
            StatusCode::OK,
            serde_json::json!({ "ok": true, "menu_links": menu_links }),
        ),
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct CityPopupPayload {
    pref: Option<String>,
    #[serde(flatten)]
    popup: CityPopup,
}

async fn admin_set_popup(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CityPopupPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state.admin_store.set_city_popup(&pref, payload.popup).await {
        Ok(welcome_popup) => no_store_json(
            StatusCode::OK,
            serde_json::json!({ "ok": true, "pref": pref, "welcome_popup": welcome_popup }),
        ),
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct RemoveQuery {
    upstream: Option<bool>,
}

async fn admin_upsert_corridor(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(corridor): Json<CustomCorridor>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&corridor.pref), &state.default_pref).to_string();
    match state.admin_store.upsert_corridor(&pref, corridor).await {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct OrderPayload {
    pref: Option<String>,
    order: Vec<String>,
}

async fn admin_set_corridor_order(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<OrderPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state.admin_store.set_corridor_order(&pref, payload.order).await {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct GroupsPayload {
    pref: Option<String>,
    groups: Vec<String>,
}

async fn admin_set_corridor_groups(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<GroupsPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state
        .admin_store
        .set_corridor_groups(&pref, payload.groups)
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct LegStopOrderPayload {
    pref: Option<String>,
    code: String,
    dir: String,
    stop_ids: Vec<String>,
}

async fn admin_set_leg_stop_order(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<LegStopOrderPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state
        .admin_store
        .set_leg_stop_order(&pref, &payload.code, &payload.dir, payload.stop_ids)
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct CorridorTerminiPayload {
    pref: Option<String>,
    code: String,
    stop_ids: Option<Vec<String>>,
    reset: Option<bool>,
}

async fn admin_set_corridor_termini(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<CorridorTerminiPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    let target = if payload.reset.unwrap_or(false) {
        None
    } else {
        payload.stop_ids
    };
    match state
        .admin_store
        .set_corridor_termini(&pref, &payload.code, target)
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct BoldStopPayload {
    pref: Option<String>,
    sh_id: String,
    bold: bool,
}

async fn admin_set_stop_bold(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<BoldStopPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state
        .admin_store
        .set_stop_bold(&pref, &payload.sh_id, payload.bold)
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

async fn admin_remove_corridor(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((pref_raw, code)): Path<(String, String)>,
    Query(q): Query<RemoveQuery>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    match state
        .admin_store
        .remove_corridor(&pref, &code, q.upstream.unwrap_or(false))
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

async fn admin_restore_corridor(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((pref_raw, code)): Path<(String, String)>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    match state.admin_store.restore_corridor(&pref, &code).await {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct UpsertStopPayload {
    pref: Option<String>,
    #[serde(flatten)]
    stop: CustomStop,
}

async fn admin_upsert_stop(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<UpsertStopPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state.admin_store.upsert_stop(&pref, payload.stop).await {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

async fn admin_remove_stop(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((pref_raw, id)): Path<(String, String)>,
    Query(q): Query<RemoveQuery>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    match state
        .admin_store
        .remove_stop(&pref, &id, q.upstream.unwrap_or(false))
        .await
    {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

async fn admin_restore_stop(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((pref_raw, id)): Path<(String, String)>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    match state.admin_store.restore_stop(&pref, &id).await {
        Ok(overrides) => {
            invalidate_city_cache(&state, &pref).await;
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

fn to_live_bus(pref: &str, custom: &CustomBus) -> socket_bridge::Bus {
    socket_bridge::Bus {
        id: custom.id.clone(),
        pref: pref.to_string(),
        name: Some(custom.name.clone()),
        plate: custom.plate.clone(),
        lat: custom.lat,
        lng: custom.lng,
        heading: custom.heading,
        speed: custom.speed,
        corridor: Some(custom.corridor.clone()),
        toward: custom.toward.clone(),
        next_halte: None,
        prev_halte: None,
        passengers: custom.passengers,
        color: None,
        route_name: None,
        vehicle_type: None,
        fix_age_s: 0,
        stale: false,
        stopped_s: 0,
    }
}

async fn sync_fake_buses(state: &AppState) {
    let data = state.admin_store.snapshot().await;
    let now = socket_bridge::now_unix();
    for (pref, city) in &data.cities {
        for custom in &city.added_buses {
            let live_bus = state.live.upsert_custom(to_live_bus(pref, custom), now);
            socket_bridge::broadcast_bus(&state.io, &live_bus);
        }
    }
}

#[derive(Deserialize)]
struct UpsertBusPayload {
    pref: Option<String>,
    #[serde(flatten)]
    bus: CustomBus,
}

async fn admin_upsert_bus(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(payload): Json<UpsertBusPayload>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(payload.pref.as_deref(), &state.default_pref).to_string();
    match state.admin_store.upsert_bus(&pref, payload.bus).await {
        Ok((saved, overrides)) => {
            let now = socket_bridge::now_unix();
            let live_bus = state.live.upsert_custom(to_live_bus(&pref, &saved), now);
            socket_bridge::broadcast_bus(&state.io, &live_bus);
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

async fn admin_remove_bus(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((pref_raw, id)): Path<(String, String)>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    match state.admin_store.remove_bus(&pref, &id).await {
        Ok(overrides) => {
            if let Some(removed) = state.live.remove_custom(&pref, id.trim()) {
                socket_bridge::broadcast_bus(&state.io, &removed);
            }
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[derive(Deserialize)]
struct ResetQuery {
    scope: Option<String>,
}

async fn admin_reset_city(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(pref_raw): Path<String>,
    Query(q): Query<ResetQuery>,
) -> Response {
    if let Some(resp) = require_admin(&state, &headers, Some(addr.ip())) {
        return resp;
    }
    let pref = resolve_pref(Some(&pref_raw), &state.default_pref).to_string();
    let scope = q
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("all");
    match state.admin_store.reset_city_scope(&pref, scope).await {
        Ok((overrides, removed_bus_ids)) => {
            if matches!(scope, "all" | "routes" | "stops") {
                invalidate_city_cache(&state, &pref).await;
            }
            for bus_id in removed_bus_ids {
                if let Some(removed) = state.live.remove_custom(&pref, &bus_id) {
                    socket_bridge::broadcast_bus(&state.io, &removed);
                }
            }
            no_store_json(
                StatusCode::OK,
                serde_json::json!({ "ok": true, "overrides": overrides }),
            )
        }
        Err(e) => no_store_json(
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": e.to_string() }),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cache_insert, client_ip_key, extract_session_token, is_https_request, normalize_ip_key,
        parse_admin_accounts_from_map, parse_cors_origins, parse_env_file,
        parse_explicit_cors_origins, resolve_pref, AdminRateLimiter, AdminSessionManager,
        CachedEntry, ADMIN_LIMITER_MAX_KEYS, ADMIN_MAX_FAILS, CACHE_FRESH_TTL, CACHE_STALE_TTL,
        MAX_CACHE_ENTRIES,
    };
    use axum::body::Bytes;
    use axum::http::{header, HeaderMap, HeaderValue};
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn resolves_valid_or_default_pref() {
        assert_eq!(resolve_pref(None, "3501"), "3501");
        assert_eq!(resolve_pref(Some("1"), "3501"), "1");
        assert_eq!(resolve_pref(Some(" 3501 "), "1"), "3501");
        assert_eq!(resolve_pref(Some("3101"), "3501"), "3101");
        assert_eq!(resolve_pref(Some("bogus"), "3501"), "3501");
        assert_eq!(resolve_pref(Some(""), "3501"), "3501");
        assert_eq!(resolve_pref(Some("   "), "3501"), "3501");
        assert_eq!(resolve_pref(Some("1&x=2"), "3501"), "3501");
    }

    #[test]
    fn cache_freshness_windows() {
        assert_eq!(CACHE_FRESH_TTL, Duration::from_secs(15 * 60));
        assert_eq!(CACHE_STALE_TTL, Duration::from_secs(60 * 60));
    }

    #[test]
    fn parses_env_file_resiliently() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("suroboyo-env-test-{nanos}.env"));
        let content = "# comment\n\nMALFORMED_LINE\nexport ADMIN_USERNAME='alice'\nADMIN_SECRET=\"secret123\"";
        std::fs::write(&path, content).unwrap();
        let parsed = parse_env_file(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(parsed.get("ADMIN_USERNAME").map(String::as_str), Some("alice"));
        assert_eq!(parsed.get("ADMIN_SECRET").map(String::as_str), Some("secret123"));
        assert!(!parsed.contains_key("MALFORMED_LINE"));
    }

    #[test]
    fn parses_single_list_and_numbered_admin_accounts() {
        let mut vars = HashMap::new();
        vars.insert("ADMIN_USERNAME".into(), "alice".into());
        vars.insert("ADMIN_SECRET".into(), "secret123".into());
        vars.insert("ADMIN_ACCOUNTS".into(), "editor:pass:with:colons; viewer : view123".into());
        vars.insert("ADMIN_USERNAME_2".into(), "backup".into());
        vars.insert("ADMIN_SECRET_2".into(), "backupSecret".into());

        let accounts = parse_admin_accounts_from_map(&vars);
        assert_eq!(accounts.len(), 4);
        assert!(accounts.contains(&("alice".into(), "secret123".into())));
        assert!(accounts.contains(&("editor".into(), "pass:with:colons".into())));
        assert!(accounts.contains(&("viewer".into(), "view123".into())));
        assert!(accounts.contains(&("backup".into(), "backupSecret".into())));
    }

    #[test]
    fn rate_limiter_blocks_and_resets() {
        let limiter = AdminRateLimiter::new();
        let now = Instant::now();
        for _ in 0..ADMIN_MAX_FAILS {
            assert!(!limiter.is_blocked("1.2.3.4", now));
            limiter.record_failure("1.2.3.4", now);
        }
        assert!(limiter.is_blocked("1.2.3.4", now));
        assert!(!limiter.is_blocked("5.6.7.8", now));
        limiter.clear("1.2.3.4");
        assert!(!limiter.is_blocked("1.2.3.4", now));
    }

    #[test]
    fn cache_evicts_route_corridor_entries_first_at_limit() {
        let mut cache = HashMap::new();
        let now = Instant::now();
        for i in 0..MAX_CACHE_ENTRIES {
            let key = if i == 0 {
                "corridors:3501".to_string()
            } else {
                format!("route-corridor:3501:{i}")
            };
            cache_insert(
                &mut cache,
                key,
                CachedEntry {
                    body: Bytes::from_static(b"{}"),
                    fetched_at: now,
                },
            );
        }
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        cache_insert(
            &mut cache,
            "corridors:1".to_string(),
            CachedEntry {
                body: Bytes::from_static(b"{}"),
                fetched_at: now,
            },
        );
        assert_eq!(cache.len(), MAX_CACHE_ENTRIES);
        assert!(cache.contains_key("corridors:3501"));
        assert!(cache.contains_key("corridors:1"));
    }

    #[test]
    fn parses_multiple_cors_origins() {
        let parsed = parse_cors_origins("https://manabus.id, http://localhost:5173 , ");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], "https://manabus.id");
        assert_eq!(parsed[1], "http://localhost:5173");
    }

    #[test]
    fn client_ip_key_ignores_spoofed_headers_unless_trusted() {
        let peer = Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)));
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.2.3.4, 203.0.113.5"),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("203.0.113.8"));
        assert_eq!(client_ip_key(&headers, peer, false), "198.51.100.9");
        assert_eq!(client_ip_key(&headers, peer, true), "203.0.113.5");
        headers.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.12"));
        assert_eq!(client_ip_key(&headers, peer, true), "203.0.113.12");
        headers.remove("cf-connecting-ip");
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("not-an-ip"),
        );
        assert_eq!(client_ip_key(&headers, peer, true), "198.51.100.9");

        let v6_a = IpAddr::V6("2001:db8:abcd:0012::1".parse::<Ipv6Addr>().unwrap());
        let v6_b = IpAddr::V6("2001:db8:abcd:0012:ffff::99".parse::<Ipv6Addr>().unwrap());
        assert_eq!(normalize_ip_key(v6_a), normalize_ip_key(v6_b));
        assert_eq!(normalize_ip_key(v6_a), "2001:db8:abcd:12::/64");
    }

    #[test]
    fn is_https_request_respects_trust_proxy_flag() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert!(!is_https_request(&headers, false));
        assert!(is_https_request(&headers, true));

        let mut orig_headers = HeaderMap::new();
        orig_headers.insert(header::ORIGIN, HeaderValue::from_static("https://manabus-tracker.pages.dev"));
        assert!(is_https_request(&orig_headers, false));
    }

    #[test]
    fn admin_limiter_evicts_unblocked_before_blocked() {
        let limiter = AdminRateLimiter::new();
        let now = Instant::now();
        for _ in 0..ADMIN_MAX_FAILS {
            limiter.record_failure("attacker", now);
        }
        for i in 0..ADMIN_LIMITER_MAX_KEYS {
            limiter.record_failure(&format!("noise-{i}"), now + Duration::from_secs(1));
        }
        assert!(limiter.is_blocked("attacker", now + Duration::from_secs(2)));
    }

    #[test]
    fn admin_cors_filters_wildcards_and_sessions_verify_and_revoke() {
        let origins = parse_explicit_cors_origins("*, https://manabus-tracker.pages.dev , * , http://localhost:5173");
        assert_eq!(origins.len(), 2);
        assert_eq!(origins[0], "https://manabus-tracker.pages.dev");
        assert_eq!(origins[1], "http://localhost:5173");
        assert!(parse_explicit_cors_origins("*").is_empty());

        let mgr = AdminSessionManager::with_key(b"test-signing-key-32-bytes-long!!".to_vec());
        let tok = mgr.issue("keju").unwrap();
        let claims = mgr.verify(&tok).expect("valid token");
        assert_eq!(claims.sub, "keju");

        let mut hdrs = HeaderMap::new();
        hdrs.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("manabus_admin={tok}")).unwrap(),
        );
        assert_eq!(extract_session_token(&hdrs).as_deref(), Some(tok.as_str()));

        mgr.revoke(&tok);
        assert!(mgr.verify(&tok).is_none());
    }

    #[test]
    fn parses_jakarta_only_flag_with_true_default() {
        use crate::parse_jakarta_only_flag;
        assert!(parse_jakarta_only_flag(None));
        assert!(parse_jakarta_only_flag(Some("")));
        assert!(parse_jakarta_only_flag(Some("  ")));
        assert!(parse_jakarta_only_flag(Some("true")));
        assert!(parse_jakarta_only_flag(Some("1")));
        assert!(!parse_jakarta_only_flag(Some("false")));
        assert!(!parse_jakarta_only_flag(Some(" FALSE ")));
        assert!(!parse_jakarta_only_flag(Some("0")));
        assert!(!parse_jakarta_only_flag(Some("no")));
        assert!(!parse_jakarta_only_flag(Some("off")));
    }
}
