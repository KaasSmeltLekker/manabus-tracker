mod admin;
mod bali;
mod bogor;
mod crypto;
mod jakarta;
mod public_api;
mod socket_bridge;
mod temanbus;

use admin::{
    apply_corridor_overrides, apply_leg_stop_overrides_full, apply_stop_overrides, norm_code,
    resolve_upstream_leg_endpoints_with_dir, verify_secret, AdminStore, CityPopup, CustomBus,
    CustomCorridor, CustomStop, GistConfig, MenuLink,
};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use crypto::AesKey;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header as JwtHeader, Validation};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use socketioxide::SocketIo;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex as StdMutex,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, RwLock};
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

const TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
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
    http: reqwest::Client,
    gps_api_base: String,
    socket_api_base: String,
    gps_key: AesKey,
    default_pref: String,
    env_path: Option<PathBuf>,
    admin_username: Option<String>,
    admin_secret: Option<String>,
    pub(crate) admin_store: AdminStore,
    pub(crate) live: socket_bridge::LiveCache,
    pub(crate) upstream_health: socket_bridge::UpstreamHealth,
    pub(crate) temanbus: Option<Arc<temanbus::TemanBusClient>>,
    pub(crate) temanbus_health: Option<socket_bridge::UpstreamHealth>,
    pub(crate) bali: Option<Arc<bali::BaliClient>>,
    pub(crate) bogor: Option<Arc<bogor::BogorClient>>,
    pub(crate) jakarta: Option<Arc<jakarta::JakartaClient>>,
    pub(crate) jakarta_health: Option<socket_bridge::UpstreamHealth>,
    io: SocketIo,
    token_cache: RwLock<Option<(String, Instant)>>,
    token_refresh_lock: Mutex<()>,
    response_cache: RwLock<HashMap<String, CachedEntry>>,
    in_flight: Mutex<HashSet<String>>,
    admin_limiter: AdminRateLimiter,
    admin_sessions: AdminSessionManager,
    pub(crate) public_limiter: public_api::PublicRateLimiter,
    pub(crate) trust_proxy: bool,
    allowed_origins: Vec<HeaderValue>,
}

fn is_fresh(age: Duration) -> bool {
    age < CACHE_FRESH_TTL
}

fn is_stale(age: Duration) -> bool {
    age < CACHE_STALE_TTL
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

async fn warm_entry<F, Fut>(state: &AppState, key: String, fetcher: F)
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = anyhow::Result<Value>>,
{
    if let Ok(v) = fetcher().await {
        if v.get("data").is_some() {
            if let Ok(vec) = serde_json::to_vec(&v) {
                let mut guard = state.response_cache.write().await;
                cache_insert(
                    &mut guard,
                    key,
                    CachedEntry {
                        body: Bytes::from(vec),
                        fetched_at: Instant::now(),
                    },
                );
            }
        }
    }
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

    let (socket_layer, io) = SocketIo::new_layer();
    let live = socket_bridge::LiveCache::default();
    let upstream_health = socket_bridge::UpstreamHealth::new();
    socket_bridge::register_namespace(&io, live.clone());
    socket_bridge::spawn_upstream(
        std::env::var("SOCKET_API_BASE")?,
        io.clone(),
        live.clone(),
        upstream_health.clone(),
    );

    let temanbus = temanbus::TemanBusClient::from_env(http.clone());
    let temanbus_health = if let Some(tb) = temanbus.as_ref().filter(|c| c.stream_api_base().is_some()) {
        let tb_health = socket_bridge::UpstreamHealth::new();
        temanbus::spawn_stream(tb.clone(), io.clone(), live.clone(), tb_health.clone());
        Some(tb_health)
    } else {
        None
    };

    let bali = bali::BaliClient::from_env(http.clone());
    if let Some(b) = bali.as_ref() {
        b.clone().spawn_poller(io.clone(), live.clone());
    }
    let bogor = bogor::BogorClient::from_env(http.clone());
    if let Some(bg) = bogor.as_ref() {
        bg.clone().spawn_poller(io.clone(), live.clone());
    }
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
        http,
        gps_api_base: std::env::var("GPS_API_BASE")?,
        socket_api_base: std::env::var("SOCKET_API_BASE")?,
        gps_key: AesKey::from_secret(&std::env::var("GPS_KEY")?)?,
        default_pref: std::env::var("DEFAULT_PREF").unwrap_or_else(|_| "3501".into()),
        env_path,
        admin_username,
        admin_secret,
        admin_store,
        live,
        upstream_health,
        temanbus,
        temanbus_health,
        bali,
        bogor,
        jakarta,
        jakarta_health,
        io,
        token_cache: RwLock::new(None),
        token_refresh_lock: Mutex::new(()),
        response_cache: RwLock::new(HashMap::new()),
        in_flight: Mutex::new(HashSet::new()),
        admin_limiter: AdminRateLimiter::new(),
        admin_sessions: AdminSessionManager::from_env(),
        public_limiter: public_api::PublicRateLimiter::new(),
        trust_proxy: std::env::var("TRUST_PROXY")
            .ok()
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")),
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

    let warm_state = state.clone();
    tokio::spawn(async move {
        let _ = get_gps_token(&warm_state).await;
        tokio::join!(
            warm_entry(&warm_state, "corridors:3501".into(), || fetch_corridors_merged(&warm_state, "3501")),
            warm_entry(&warm_state, "routes:3501".into(), || fetch_routes_merged(&warm_state, "3501")),
            warm_entry(&warm_state, "corridors:1".into(), || fetch_corridors_merged(&warm_state, "1")),
            warm_entry(&warm_state, "routes:1".into(), || fetch_routes_merged(&warm_state, "1")),
            warm_entry(&warm_state, "corridors:5".into(), || fetch_corridors_merged(&warm_state, "5")),
            warm_entry(&warm_state, "routes:5".into(), || fetch_routes_merged(&warm_state, "5")),
            warm_entry(&warm_state, "corridors:15".into(), || fetch_corridors_merged(&warm_state, "15")),
            warm_entry(&warm_state, "routes:15".into(), || fetch_routes_merged(&warm_state, "15")),
            warm_entry(&warm_state, "corridors:0".into(), || fetch_corridors_merged(&warm_state, "0")),
            warm_entry(&warm_state, "routes:0".into(), || fetch_routes_merged(&warm_state, "0")),
        );
        if warm_state.temanbus.is_some() {
            tokio::join!(
                warm_entry(&warm_state, "corridors:63".into(), || fetch_corridors_merged(&warm_state, "63")),
                warm_entry(&warm_state, "routes:63".into(), || fetch_routes_merged(&warm_state, "63")),
                warm_entry(&warm_state, "corridors:59".into(), || fetch_corridors_merged(&warm_state, "59")),
                warm_entry(&warm_state, "routes:59".into(), || fetch_routes_merged(&warm_state, "59")),
                warm_entry(&warm_state, "corridors:60".into(), || fetch_corridors_merged(&warm_state, "60")),
                warm_entry(&warm_state, "routes:60".into(), || fetch_routes_merged(&warm_state, "60")),
            );
        }
        for pref in ["3", "4", "6", "7", "9", "10", "11", "12", "13", "23", "70", "3502"] {
            warm_entry(&warm_state, format!("corridors:{pref}"), || fetch_corridors_merged(&warm_state, pref)).await;
            warm_entry(&warm_state, format!("routes:{pref}"), || fetch_routes_merged(&warm_state, pref)).await;
        }
        if warm_state.temanbus.is_some() {
            for pref in ["61", "64", "71", "100"] {
                warm_entry(&warm_state, format!("corridors:{pref}"), || fetch_corridors_merged(&warm_state, pref)).await;
                warm_entry(&warm_state, format!("routes:{pref}"), || fetch_routes_merged(&warm_state, pref)).await;
            }
        }
        if warm_state.bogor.is_some() {
            tokio::join!(
                warm_entry(&warm_state, "corridors:68".into(), || fetch_corridors_merged(&warm_state, "68")),
                warm_entry(&warm_state, "routes:68".into(), || fetch_routes_merged(&warm_state, "68")),
            );
        }
        tracing::info!("cache prewarmed");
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
            "last_event_age_s": last_event_age_s,
            "buses": buses,
            "uptime_s": uptime_s,
        }),
    )
}

async fn invalidate_gps_token(state: &AppState) {
    let mut guard = state.token_cache.write().await;
    *guard = None;
}

async fn get_gps_token(state: &AppState) -> anyhow::Result<String> {
    {
        let guard = state.token_cache.read().await;
        if let Some((tok, fetched_at)) = guard.as_ref() {
            if fetched_at.elapsed() < TOKEN_TTL {
                return Ok(tok.clone());
            }
        }
    }
    let _refresh_guard = state.token_refresh_lock.lock().await;
    {
        let guard = state.token_cache.read().await;
        if let Some((tok, fetched_at)) = guard.as_ref() {
            if fetched_at.elapsed() < TOKEN_TTL {
                return Ok(tok.clone());
            }
        }
    }
    let resp = state
        .http
        .get(format!("{}getToken", state.gps_api_base))
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("getToken status {}", resp.status());
    }
    let body = resp.text().await?;
    let plaintext = state.gps_key.decrypt_from_b64(body.trim())?;
    let parsed: Value = serde_json::from_str(&plaintext)?;
    let token = parsed["data"]["token"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow::anyhow!("no token in response"))?;
    let mut guard = state.token_cache.write().await;
    *guard = Some((token.clone(), Instant::now()));
    Ok(token)
}

#[allow(dead_code)]
async fn get_socket_auth_token(state: &AppState) -> anyhow::Result<String> {
    let plaintext = serde_json::json!({ "email": "user@mail.com", "id": "0" }).to_string();
    let encrypted = state.gps_key.encrypt_to_b64(&plaintext);
    let body = serde_json::json!({ "value": encrypted });

    let resp = state
        .http
        .post(format!("{}api/authToken", state.socket_api_base))
        .json(&body)
        .send()
        .await?
        .text()
        .await?;

    let decrypted = state.gps_key.decrypt_from_b64(resp.trim())?;
    let parsed: Value = serde_json::from_str(&decrypted)?;
    parsed["data"]["token"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow::anyhow!("no token in authToken response"))
}

async fn cached_json_bytes<F, Fut>(
    state: Arc<AppState>,
    key: String,
    fetcher: F,
) -> Result<Bytes, StatusCode>
where
    F: FnOnce(Arc<AppState>) -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<Value>> + Send,
{
    let cached = {
        let guard = state.response_cache.read().await;
        guard.get(&key).cloned()
    };
    if let Some(ref entry) = cached {
        let age = entry.fetched_at.elapsed();
        if is_fresh(age) {
            return Ok(entry.body.clone());
        }
        if is_stale(age) {
            let should_refresh = {
                let mut inflight = state.in_flight.lock().await;
                inflight.insert(key.clone())
            };
            if should_refresh {
                let bg_state = state.clone();
                let bg_key = key.clone();
                tokio::spawn(async move {
                    if let Ok(v) = fetcher(bg_state.clone()).await {
                        if v.get("data").is_some() {
                            if let Ok(vec) = serde_json::to_vec(&v) {
                                let mut guard = bg_state.response_cache.write().await;
                                cache_insert(
                                    &mut guard,
                                    bg_key.clone(),
                                    CachedEntry {
                                        body: Bytes::from(vec),
                                        fetched_at: Instant::now(),
                                    },
                                );
                            }
                        }
                    }
                    let mut inflight = bg_state.in_flight.lock().await;
                    inflight.remove(&bg_key);
                });
            }
            return Ok(entry.body.clone());
        }
    }

    match fetcher(state.clone()).await {
        Ok(v) => {
            let bytes = Bytes::from(serde_json::to_vec(&v).unwrap_or_default());
            if v.get("data").is_some() {
                let mut guard = state.response_cache.write().await;
                cache_insert(
                    &mut guard,
                    key,
                    CachedEntry {
                        body: bytes.clone(),
                        fetched_at: Instant::now(),
                    },
                );
            }
            Ok(bytes)
        }
        Err(e) => {
            if let Some(entry) = cached {
                tracing::warn!(%key, "upstream fetch failed, serving stale cache: {e:#}");
                return Ok(entry.body);
            }
            tracing::warn!(%key, "upstream fetch failed: {e:#}");
            Err(StatusCode::BAD_GATEWAY)
        }
    }
}

pub(crate) async fn cached_json_value<F, Fut>(
    state: Arc<AppState>,
    key: String,
    fetcher: F,
) -> Result<Value, StatusCode>
where
    F: FnOnce(Arc<AppState>) -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<Value>> + Send,
{
    let bytes = cached_json_bytes(state, key, fetcher).await?;
    serde_json::from_slice::<Value>(&bytes).map_err(|_| StatusCode::BAD_GATEWAY)
}

async fn serve_cached<F, Fut>(state: Arc<AppState>, key: String, fetcher: F) -> Response
where
    F: FnOnce(Arc<AppState>) -> Fut + Send + 'static,
    Fut: Future<Output = anyhow::Result<Value>> + Send,
{
    match cached_json_bytes(state, key, fetcher).await {
        Ok(bytes) => json_bytes_response(bytes, "no-store"),
        Err(status) => no_store_json(status, serde_json::json!({ "error": "upstream unavailable" })),
    }
}

async fn get_trans(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = check_internal_rate(&state, &headers, addr) {
        return resp;
    }
    serve_cached(state, "trans".into(), |st| async move {
        fetch_trans(&st).await
    })
    .await
}

async fn fetch_trans(state: &AppState) -> anyhow::Result<Value> {
    let token = get_gps_token(state).await?;
    let resp = state
        .http
        .get(format!("{}getTrans", state.gps_api_base))
        .bearer_auth(token)
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        invalidate_gps_token(state).await;
        anyhow::bail!("upstream auth status {status}");
    }
    if !status.is_success() {
        anyhow::bail!("upstream status {status}");
    }
    Ok(resp.json::<Value>().await?)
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

async fn fetch_with_cache<F, Fut>(
    state: &AppState,
    raw_key: String,
    fetcher: F,
) -> anyhow::Result<Value>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = anyhow::Result<Value>>,
{
    let cached = {
        let guard = state.response_cache.read().await;
        guard.get(&raw_key).cloned()
    };
    if let Some(entry) = &cached {
        if is_fresh(entry.fetched_at.elapsed()) {
            if let Ok(parsed) = serde_json::from_slice::<Value>(&entry.body) {
                return Ok(parsed);
            }
        }
    }
    match fetcher().await {
        Ok(val) => {
            if val.get("data").is_some() {
                if let Ok(vec) = serde_json::to_vec(&val) {
                    let mut guard = state.response_cache.write().await;
                    cache_insert(
                        &mut guard,
                        raw_key,
                        CachedEntry {
                            body: Bytes::from(vec),
                            fetched_at: Instant::now(),
                        },
                    );
                }
            }
            Ok(val)
        }
        Err(e) => {
            if let Some(entry) = cached {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&entry.body) {
                    tracing::warn!(%raw_key, "raw upstream fetch failed, serving stale cache: {e:#}");
                    return Ok(parsed);
                }
            }
            Err(e)
        }
    }
}

async fn fetch_temanbus_raw_routes(
    state: &AppState,
    bts_id: &str,
    pref: &str,
) -> anyhow::Result<Value> {
    let client = state
        .temanbus
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("temanbus disabled"))?;
    fetch_with_cache(state, format!("raw:tb:routes:{pref}"), || {
        client.fetch_routes(bts_id, pref)
    })
    .await
}

async fn fetch_temanbus_raw_stops(
    state: &AppState,
    bts_id: &str,
    pref: &str,
) -> anyhow::Result<Value> {
    let client = state
        .temanbus
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("temanbus disabled"))?;
    fetch_with_cache(state, format!("raw:tb:stops:{pref}"), || {
        client.fetch_stops(bts_id, pref)
    })
    .await
}

async fn fetch_bogor_raw_routes(state: &AppState) -> anyhow::Result<Value> {
    let client = state
        .bogor
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("bogor disabled"))?;
    fetch_with_cache(state, "raw:bg:routes".into(), || client.fetch_routes()).await
}

async fn fetch_bogor_raw_stops(state: &AppState) -> anyhow::Result<Value> {
    let client = state
        .bogor
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("bogor disabled"))?;
    fetch_with_cache(state, "raw:bg:stops".into(), || client.fetch_stops()).await
}

async fn fetch_raw_cached(state: &AppState, endpoint: &str, pref: &str) -> anyhow::Result<Value> {
    if pref == "68" && state.bogor.is_some() {
        if endpoint == "getCorridor" {
            let raw = fetch_bogor_raw_routes(state).await?;
            return Ok(temanbus::routes_to_corridors(&raw, pref));
        }
        if endpoint == "getRoutes" {
            return fetch_bogor_raw_stops(state).await;
        }
    }
    if pref == "61" && matches!(endpoint, "getCorridor" | "getRoutes") {
        return fetch_with_cache(state, format!("raw:{endpoint}:61"), || {
            fetch_da_merged_raw(state, endpoint)
        })
        .await;
    }
    if pref == "13" && matches!(endpoint, "getCorridor" | "getRoutes") {
        return fetch_with_cache(state, format!("raw:{endpoint}:13"), || {
            fetch_bg_merged_raw(state, endpoint)
        })
        .await;
    }
    if let Some(bts_id) = temanbus::bts_id_for_pref(pref) {
        if matches!(pref, "60" | "59") {
            if endpoint == "getCorridor" {
                let (tb_res, jtg_res) = tokio::join!(
                    fetch_temanbus_raw_routes(state, bts_id, pref),
                    fetch_with_cache(state, "raw:getCorridor:3".into(), || {
                        fetch_gps_raw(state, "getCorridor", "3")
                    }),
                );
                let mut base = temanbus::routes_to_corridors(&tb_res?, pref);
                match jtg_res {
                    Ok(jtg) => merge_jateng_corridors(&mut base, &jtg, pref),
                    Err(e) => tracing::warn!(%pref, %endpoint, "failed to merge Trans Jateng: {e:#}"),
                }
                return Ok(base);
            }
            if endpoint == "getRoutes" {
                let (tb_res, jtg_res) = tokio::join!(
                    fetch_temanbus_raw_stops(state, bts_id, pref),
                    fetch_with_cache(state, "raw:getRoutes:3".into(), || {
                        fetch_gps_raw(state, "getRoutes", "3")
                    }),
                );
                let mut base = tb_res?;
                match jtg_res {
                    Ok(jtg) => merge_jateng_stops(&mut base, &jtg, pref),
                    Err(e) => tracing::warn!(%pref, %endpoint, "failed to merge Trans Jateng: {e:#}"),
                }
                return Ok(base);
            }
        }
        if endpoint == "getCorridor" {
            let raw = fetch_temanbus_raw_routes(state, bts_id, pref).await?;
            return Ok(temanbus::routes_to_corridors(&raw, pref));
        }
        if endpoint == "getRoutes" {
            return fetch_temanbus_raw_stops(state, bts_id, pref).await;
        }
    }
    fetch_with_cache(state, format!("raw:{endpoint}:{pref}"), || {
        fetch_with_pref(state, endpoint, pref)
    })
    .await
}

async fn fetch_corridors_merged(state: &AppState, pref: &str) -> anyhow::Result<Value> {
    if pref == jakarta::JAKARTA_PREF {
        return Ok(serde_json::json!({ "status": 1, "message": "Success", "data": [] }));
    }
    let mut val = fetch_raw_cached(state, "getCorridor", pref).await?;
    let data = state.admin_store.snapshot().await;
    apply_corridor_overrides(&mut val, &data, pref);
    Ok(val)
}

async fn fetch_routes_merged(state: &AppState, pref: &str) -> anyhow::Result<Value> {
    if pref == jakarta::JAKARTA_PREF {
        return Ok(serde_json::json!({ "status": 1, "message": "Success", "data": [] }));
    }
    let mut val = fetch_raw_cached(state, "getRoutes", pref).await?;
    let data = state.admin_store.snapshot().await;
    apply_stop_overrides(&mut val, &data, pref);
    Ok(val)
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
    let key = format!("corridors:{pref}");
    serve_cached(state, key, move |st| async move {
        fetch_corridors_merged(&st, &pref).await
    })
    .await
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
    let key = format!("routes:{pref}");
    serve_cached(state, key, move |st| async move {
        fetch_routes_merged(&st, &pref).await
    })
    .await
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
    let pref = resolve_pref(q.pref.as_deref(), &state.default_pref).to_string();
    let key = format!("route-corridor:{pref}:{}:{}:{}", kor, q.origin, q.toward);
    serve_cached(state, key, move |st| async move {
        fetch_route_corridor(&st, &q, &pref).await
    })
    .await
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

async fn fetch_route_corridor_upstream(
    state: &AppState,
    pref: &str,
    kor: &str,
    origin: &str,
    toward: &str,
) -> anyhow::Result<Value> {
    if pref == "68" && state.bogor.is_some() {
        let (routes, stops) = tokio::try_join!(
            fetch_bogor_raw_routes(state),
            fetch_bogor_raw_stops(state),
        )?;
        return Ok(temanbus::route_corridor_stops(&routes, &stops, kor, origin, toward));
    }
    if pref == "15" {
        if let Some(client) = state.bali.as_ref() {
            let upstream_pref = match fetch_raw_cached(state, "getCorridor", "15").await {
                Ok(raw_corridors) => bali::bali_upstream_pref_for_kor(&raw_corridors, kor),
                Err(_) => "15".to_string(),
            };
            return client
                .fetch_route_corridor(kor, origin, toward, &upstream_pref)
                .await;
        }
    }
    if pref == "61" {
        let kor_up = kor.trim().to_ascii_uppercase();
        if let Some(raw_kor) = kor_up.strip_prefix("BJM-") {
            let mut parsed =
                fetch_brt_route_corridor(state, "7", raw_kor, origin, toward).await?;
            rewrite_leg_stops_tagged(&mut parsed, "61", "7", "bjm", Some("BJM"));
            return Ok(parsed);
        }
        if let Some(raw_kor) = kor_up.strip_prefix("BJB-") {
            let mut parsed =
                fetch_brt_route_corridor(state, "10", raw_kor, origin, toward).await?;
            rewrite_leg_stops_tagged(&mut parsed, "61", "10", "bjb", Some("BJB"));
            return Ok(parsed);
        }
        let raw_kor = kor_up.strip_prefix("BKL-").unwrap_or(&kor_up);
        let (routes, stops) = tokio::try_join!(
            fetch_temanbus_raw_routes(state, "27", "61"),
            fetch_temanbus_raw_stops(state, "27", "61"),
        )?;
        let mut parsed = temanbus::route_corridor_stops(&routes, &stops, raw_kor, origin, toward);
        rewrite_leg_stops_tagged(&mut parsed, "61", "61", "bkl", Some("BKL"));
        return Ok(parsed);
    }
    if pref == "13" && state.temanbus.is_some() {
        if let Ok(tm_routes) = fetch_temanbus_raw_routes(state, "44", "64").await {
            let tm_corridors = temanbus::routes_to_corridors(&tm_routes, "64");
            let target = norm_code(kor);
            let is_tm = tm_corridors
                .get("data")
                .and_then(Value::as_array)
                .is_some_and(|rows| rows.iter().any(|r| norm_code(jtm_corridor_code(r)) == target));
            if is_tm {
                let stops = fetch_temanbus_raw_stops(state, "44", "64").await?;
                let mut parsed = temanbus::route_corridor_stops(&tm_routes, &stops, kor, origin, toward);
                rewrite_leg_stops_tagged(&mut parsed, "13", "64", "tm", None);
                return Ok(parsed);
            }
        }
    }
    if matches!(pref, "0" | "60" | "59") && socket_bridge::is_jateng_mirrored_for_pref(pref, kor) {
        let mut parsed = fetch_brt_route_corridor(state, "3", kor, origin, toward).await?;
        rewrite_mirrored_jateng_leg_stops(&mut parsed, pref);
        return Ok(parsed);
    }
    if let Some(bts_id) = temanbus::bts_id_for_pref(pref) {
        let (routes, stops) = tokio::try_join!(
            fetch_temanbus_raw_routes(state, bts_id, pref),
            fetch_temanbus_raw_stops(state, bts_id, pref),
        )?;
        return Ok(temanbus::route_corridor_stops(&routes, &stops, kor, origin, toward));
    }
    let upstream_pref = if pref == "3501" && socket_bridge::is_sby_mirrored_jtm_kor(kor) {
        "5"
    } else {
        pref
    };
    let mut parsed = fetch_brt_route_corridor(state, upstream_pref, kor, origin, toward).await?;
    if pref == "3501" && upstream_pref == "5" {
        rewrite_mirrored_jtm_leg_stops(&mut parsed);
    }
    Ok(parsed)
}

async fn fetch_brt_route_corridor(
    state: &AppState,
    upstream_pref: &str,
    kor: &str,
    origin: &str,
    toward: &str,
) -> anyhow::Result<Value> {
    let token = get_gps_token(state).await?;
    let form = format!(
        "pref={}&kor={}&toward={}&origin={}",
        encode_form_component(upstream_pref),
        encode_form_component(kor),
        encode_form_component(toward),
        encode_form_component(origin),
    );
    let body = state.gps_key.encrypt_to_b64(&form);
    let resp = state
        .http
        .post(format!("{}getRouteCorridor", state.gps_api_base))
        .bearer_auth(token)
        .header("Content-Type", "text/plain")
        .body(body)
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        invalidate_gps_token(state).await;
        anyhow::bail!("upstream auth status {status}");
    }
    if !status.is_success() {
        anyhow::bail!("upstream status {status}");
    }
    Ok(resp.json::<Value>().await?)
}

async fn fetch_route_corridor(
    state: &AppState,
    q: &RouteCorridorQuery,
    pref: &str,
) -> anyhow::Result<Value> {
    let data = state.admin_store.snapshot().await;
    let raw_corridors = fetch_raw_cached(state, "getCorridor", pref).await.ok();
    let raw_rows: &[Value] = raw_corridors
        .as_ref()
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let (upstream_kor, up_origin, up_toward, dir) =
        resolve_upstream_leg_endpoints_with_dir(raw_rows, &data, pref, &q.kor, &q.origin, &q.toward);
    let mut parsed =
        fetch_route_corridor_upstream(state, pref, &upstream_kor, &up_origin, &up_toward).await?;
    let raw_stops_val = fetch_raw_cached(state, "getRoutes", pref).await.ok();
    let raw_stop_rows: &[Value] = raw_stops_val
        .as_ref()
        .and_then(|v| v.get("data"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    apply_leg_stop_overrides_full(
        &mut parsed,
        &data,
        pref,
        &q.kor,
        dir,
        &q.toward,
        raw_stop_rows,
    );
    Ok(parsed)
}

pub(crate) async fn fetch_route_corridor_raw(
    state: &AppState,
    q: &RouteCorridorQuery,
    pref: &str,
) -> anyhow::Result<Value> {
    fetch_route_corridor_upstream(state, pref, &q.kor, &q.origin, &q.toward).await
}

fn jtm_corridor_code(row: &Value) -> &str {
    ["kor", "kode", "corridor", "route_code", "id"]
        .into_iter()
        .find_map(|k| row.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("")
}

fn filter_mirrored_in_koridor(obj: &mut serde_json::Map<String, Value>, pred: impl Fn(&str) -> bool) {
    let raw_in = obj
        .get("in_koridor")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let raw_colors = obj
        .get("color_koridor")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let colors: Vec<&str> = raw_colors.split('|').collect();
    let mut kept_kors = Vec::new();
    let mut kept_colors = Vec::new();
    for (idx, code) in raw_in.split('|').enumerate() {
        let trimmed = code.trim();
        if pred(trimmed) {
            kept_kors.push(trimmed.to_ascii_uppercase());
            if let Some(col) = colors.get(idx) {
                let col_trimmed = col.trim();
                if !col_trimmed.is_empty() {
                    kept_colors.push(col_trimmed.to_string());
                }
            }
        }
    }
    if kept_kors.is_empty() {
        if let Some(kor) = obj.get("kor").and_then(Value::as_str).map(str::trim) {
            if pred(kor) {
                kept_kors.push(kor.to_ascii_uppercase());
            }
        }
    }
    if !kept_kors.is_empty() {
        obj.insert("in_koridor".into(), Value::String(kept_kors.join("|")));
    } else if obj.contains_key("in_koridor") {
        obj.insert("in_koridor".into(), Value::String(String::new()));
    }
    if obj.contains_key("color_koridor") {
        obj.insert("color_koridor".into(), Value::String(kept_colors.join("|")));
    }
}

fn prefix_mirrored_sh_id(obj: &mut serde_json::Map<String, Value>, prefix: &str) {
    let full_prefix = format!("{prefix}:");
    if let Some(sh_id) = obj.get("sh_id").and_then(Value::as_str).map(str::trim) {
        if !sh_id.is_empty() && !sh_id.starts_with(&full_prefix) {
            obj.insert("sh_id".into(), Value::String(format!("{prefix}:{sh_id}")));
        }
    }
}

fn normalize_mirrored_stop(
    row: &Value,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    pred: impl Fn(&str) -> bool,
) -> Option<Value> {
    let mut obj = row.as_object()?.clone();
    let kor_is_mirrored = obj
        .get("kor")
        .and_then(Value::as_str)
        .is_some_and(&pred);
    let has_mirrored_in_kor = obj
        .get("in_koridor")
        .and_then(Value::as_str)
        .is_some_and(|s| s.split('|').any(&pred));
    if !kor_is_mirrored && !has_mirrored_in_kor {
        return None;
    }
    obj.insert("pref".into(), Value::String(target_pref.to_string()));
    obj.insert("source_pref".into(), Value::String(source_pref.to_string()));
    prefix_mirrored_sh_id(&mut obj, sh_prefix);
    filter_mirrored_in_koridor(&mut obj, &pred);
    if !kor_is_mirrored {
        if let Some(first) = obj
            .get("in_koridor")
            .and_then(Value::as_str)
            .and_then(|s| s.split('|').next())
            .filter(|s| !s.is_empty())
        {
            obj.insert("kor".into(), Value::String(first.to_string()));
        }
    }
    Some(Value::Object(obj))
}

fn merge_mirrored_corridors(
    target: &mut Value,
    extra: &Value,
    target_pref: &str,
    source_pref: &str,
    pred: impl Fn(&str) -> bool,
) {
    let Some(target_rows) = target.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(extra_rows) = extra.get("data").and_then(Value::as_array) else {
        return;
    };
    let mut seen: HashSet<String> = target_rows
        .iter()
        .map(|row| norm_code(jtm_corridor_code(row)))
        .filter(|c| !c.is_empty())
        .collect();
    for row in extra_rows {
        let code = jtm_corridor_code(row);
        if !pred(code) {
            continue;
        }
        let norm = norm_code(code);
        if !seen.insert(norm) {
            continue;
        }
        if let Some(mut obj) = row.as_object().cloned() {
            obj.insert("pref".into(), Value::String(target_pref.to_string()));
            obj.insert("source_pref".into(), Value::String(source_pref.to_string()));
            target_rows.push(Value::Object(obj));
        }
    }
}

fn merge_mirrored_stops(
    target: &mut Value,
    extra: &Value,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    pred: impl Fn(&str) -> bool,
) {
    let Some(target_rows) = target.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(extra_rows) = extra.get("data").and_then(Value::as_array) else {
        return;
    };
    for row in extra_rows {
        if let Some(normalized) =
            normalize_mirrored_stop(row, target_pref, source_pref, sh_prefix, &pred)
        {
            target_rows.push(normalized);
        }
    }
}

fn rewrite_mirrored_leg_stops(
    payload: &mut Value,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    pred: impl Fn(&str) -> bool,
) {
    let Some(rows) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    for row in rows {
        if let Some(obj) = row.as_object_mut() {
            obj.insert("pref".into(), Value::String(target_pref.to_string()));
            obj.insert("source_pref".into(), Value::String(source_pref.to_string()));
            prefix_mirrored_sh_id(obj, sh_prefix);
            filter_mirrored_in_koridor(obj, &pred);
        }
    }
}

fn merge_sby_jtm_corridors(sby: &mut Value, jtm: &Value) {
    merge_mirrored_corridors(sby, jtm, "3501", "5", socket_bridge::is_sby_mirrored_jtm_kor);
}

fn merge_sby_jtm_stops(sby: &mut Value, jtm: &Value) {
    merge_mirrored_stops(sby, jtm, "3501", "5", "jtm", socket_bridge::is_sby_mirrored_jtm_kor);
}

fn rewrite_mirrored_jtm_leg_stops(payload: &mut Value) {
    rewrite_mirrored_leg_stops(payload, "3501", "5", "jtm", socket_bridge::is_sby_mirrored_jtm_kor);
}

fn merge_jateng_corridors(city: &mut Value, jtg: &Value, target_pref: &str) {
    merge_mirrored_corridors(city, jtg, target_pref, "3", |code| {
        socket_bridge::is_jateng_mirrored_for_pref(target_pref, code)
    });
}

fn merge_jateng_stops(city: &mut Value, jtg: &Value, target_pref: &str) {
    merge_mirrored_stops(city, jtg, target_pref, "3", "jtg", |code| {
        socket_bridge::is_jateng_mirrored_for_pref(target_pref, code)
    });
}

fn rewrite_mirrored_jateng_leg_stops(payload: &mut Value, target_pref: &str) {
    rewrite_mirrored_leg_stops(payload, target_pref, "3", "jtg", |code| {
        socket_bridge::is_jateng_mirrored_for_pref(target_pref, code)
    });
}

fn prefix_pipe_codes(raw: &str, prefix: &str) -> String {
    let needle = format!("{}-", prefix.to_ascii_uppercase());
    raw.split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let up = s.to_ascii_uppercase();
            if up.starts_with(&needle) {
                up
            } else {
                format!("{prefix}-{up}")
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn prefix_obj_sh_id(obj: &mut serde_json::Map<String, Value>, sh_prefix: &str) {
    let needle = format!("{sh_prefix}:");
    if let Some(sh_id) = obj.get("sh_id").and_then(Value::as_str).map(str::trim) {
        if !sh_id.is_empty() && !sh_id.starts_with(&needle) {
            obj.insert("sh_id".into(), Value::String(format!("{sh_prefix}:{sh_id}")));
        }
    }
}

fn tag_corridor_rows(
    payload: &Value,
    target_pref: &str,
    source_pref: &str,
    kor_prefix: Option<&str>,
) -> Vec<Value> {
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(mut obj) = row.as_object().cloned() else {
            continue;
        };
        obj.insert("pref".into(), Value::String(target_pref.into()));
        obj.insert("source_pref".into(), Value::String(source_pref.into()));
        if let Some(prefix) = kor_prefix {
            let code = jtm_corridor_code(row).to_ascii_uppercase();
            if !code.is_empty() {
                let needle = format!("{}-", prefix.to_ascii_uppercase());
                let tagged = if code.starts_with(&needle) {
                    code.clone()
                } else {
                    format!("{prefix}-{code}")
                };
                obj.insert("source_kor".into(), Value::String(tagged));
            }
        }
        out.push(Value::Object(obj));
    }
    out
}

fn tag_stop_row_obj(
    obj: &mut serde_json::Map<String, Value>,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    kor_prefix: Option<&str>,
) {
    obj.insert("pref".into(), Value::String(target_pref.into()));
    obj.insert("source_pref".into(), Value::String(source_pref.into()));
    prefix_obj_sh_id(obj, sh_prefix);
    if let Some(prefix) = kor_prefix {
        if let Some(kor) = obj.get("kor").and_then(Value::as_str).map(str::trim) {
            if !kor.is_empty() {
                obj.insert("kor".into(), Value::String(prefix_pipe_codes(kor, prefix)));
            }
        }
        if let Some(in_kor) = obj.get("in_koridor").and_then(Value::as_str).map(str::trim) {
            if !in_kor.is_empty() {
                obj.insert(
                    "in_koridor".into(),
                    Value::String(prefix_pipe_codes(in_kor, prefix)),
                );
            }
        }
    }
}

fn tag_stop_rows(
    payload: &Value,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    kor_prefix: Option<&str>,
) -> Vec<Value> {
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(mut obj) = row.as_object().cloned() {
            tag_stop_row_obj(&mut obj, target_pref, source_pref, sh_prefix, kor_prefix);
            out.push(Value::Object(obj));
        }
    }
    out
}

fn rewrite_leg_stops_tagged(
    payload: &mut Value,
    target_pref: &str,
    source_pref: &str,
    sh_prefix: &str,
    kor_prefix: Option<&str>,
) {
    let Some(rows) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    for row in rows {
        if let Some(obj) = row.as_object_mut() {
            tag_stop_row_obj(obj, target_pref, source_pref, sh_prefix, kor_prefix);
        }
    }
}

fn merge_da_corridors_and_stops(
    endpoint: &str,
    bkl: Option<Value>,
    bjm: Option<Value>,
    bjb: Option<Value>,
) -> Value {
    let mut merged = Vec::new();
    for (src_pref, sh_prefix, kor_prefix, val) in [
        ("61", "bkl", "BKL", bkl),
        ("7", "bjm", "BJM", bjm),
        ("10", "bjb", "BJB", bjb),
    ] {
        let Some(payload) = val else { continue };
        if endpoint == "getCorridor" {
            merged.extend(tag_corridor_rows(&payload, "61", src_pref, Some(kor_prefix)));
        } else {
            merged.extend(tag_stop_rows(&payload, "61", src_pref, sh_prefix, Some(kor_prefix)));
        }
    }
    serde_json::json!({ "status": 1, "message": "Success", "data": merged })
}

fn merge_bg_corridors_and_stops(
    endpoint: &str,
    feeder: Option<Value>,
    trans_musi: Option<Value>,
) -> Value {
    let mut merged = Vec::new();
    if endpoint == "getCorridor" {
        let mut seen = HashSet::new();
        for (src_pref, payload_opt) in [("64", trans_musi), ("13", feeder)] {
            let Some(payload) = payload_opt else { continue };
            for row in tag_corridor_rows(&payload, "13", src_pref, None) {
                let code = norm_code(jtm_corridor_code(&row));
                if !code.is_empty() && seen.insert(code) {
                    merged.push(row);
                }
            }
        }
    } else {
        if let Some(f) = feeder {
            if let Some(rows) = f.get("data").and_then(Value::as_array) {
                merged.extend(rows.iter().cloned());
            }
        }
        if let Some(tm) = trans_musi {
            merged.extend(tag_stop_rows(&tm, "13", "64", "tm", None));
        }
    }
    serde_json::json!({ "status": 1, "message": "Success", "data": merged })
}

async fn fetch_da_merged_raw(state: &AppState, endpoint: &str) -> anyhow::Result<Value> {
    let bkl_fut = async {
        if state.temanbus.is_none() {
            return Ok(None);
        }
        if endpoint == "getCorridor" {
            fetch_temanbus_raw_routes(state, "27", "61")
                .await
                .map(|raw| Some(temanbus::routes_to_corridors(&raw, "61")))
        } else {
            fetch_temanbus_raw_stops(state, "27", "61").await.map(Some)
        }
    };
    let bjm_fut = fetch_with_cache(state, format!("raw:{endpoint}:7"), || {
        fetch_gps_raw(state, endpoint, "7")
    });
    let bjb_fut = fetch_with_cache(state, format!("raw:{endpoint}:10"), || {
        fetch_gps_raw(state, endpoint, "10")
    });
    let (bkl_res, bjm_res, bjb_res) = tokio::join!(bkl_fut, bjm_fut, bjb_fut);
    let bkl = match bkl_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(%endpoint, "DA BKL upstream failed: {e:#}");
            None
        }
    };
    let bjm = match bjm_res {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(%endpoint, "DA BJM upstream failed: {e:#}");
            None
        }
    };
    let bjb = match bjb_res {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(%endpoint, "DA BJB upstream failed: {e:#}");
            None
        }
    };
    if bkl.is_none() && bjm.is_none() && bjb.is_none() {
        anyhow::bail!("all DA upstreams failed for {endpoint}");
    }
    Ok(merge_da_corridors_and_stops(endpoint, bkl, bjm, bjb))
}

async fn fetch_bg_merged_raw(state: &AppState, endpoint: &str) -> anyhow::Result<Value> {
    let feeder_fut = fetch_with_cache(state, format!("raw:{endpoint}:13:brt"), || {
        fetch_gps_raw(state, endpoint, "13")
    });
    let tm_fut = async {
        if state.temanbus.is_none() {
            return Ok(None);
        }
        if endpoint == "getCorridor" {
            fetch_temanbus_raw_routes(state, "44", "64")
                .await
                .map(|raw| Some(temanbus::routes_to_corridors(&raw, "64")))
        } else {
            fetch_temanbus_raw_stops(state, "44", "64").await.map(Some)
        }
    };
    let (feeder_res, tm_res) = tokio::join!(feeder_fut, tm_fut);
    let feeder = match feeder_res {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!(%endpoint, "BG feeder upstream failed: {e:#}");
            None
        }
    };
    let trans_musi = match tm_res {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(%endpoint, "BG trans-musi upstream failed: {e:#}");
            None
        }
    };
    if feeder.is_none() && trans_musi.is_none() {
        anyhow::bail!("all BG upstreams failed for {endpoint}");
    }
    Ok(merge_bg_corridors_and_stops(endpoint, feeder, trans_musi))
}

async fn fetch_gps_raw(state: &AppState, endpoint: &str, pref: &str) -> anyhow::Result<Value> {
    let token = get_gps_token(state).await?;
    let body = state
        .gps_key
        .encrypt_to_b64(&format!("pref={}", encode_form_component(pref)));
    let resp = state
        .http
        .post(format!("{}{}", state.gps_api_base, endpoint))
        .bearer_auth(token)
        .header("Content-Type", "text/plain")
        .body(body)
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        invalidate_gps_token(state).await;
        anyhow::bail!("upstream auth status {status}");
    }
    if !status.is_success() {
        anyhow::bail!("upstream status {status}");
    }
    Ok(resp.json::<Value>().await?)
}

pub(crate) async fn fetch_with_pref(state: &AppState, endpoint: &str, pref: &str) -> anyhow::Result<Value> {
    if pref == "15" {
        if let Some(client) = state.bali.as_ref() {
            if endpoint == "getCorridor" {
                return client.fetch_corridors().await;
            }
            if endpoint == "getRoutes" {
                return client.fetch_stops().await;
            }
        }
    }
    if pref == "3501" && matches!(endpoint, "getCorridor" | "getRoutes") {
        let (sby_res, jtm_res) = tokio::join!(
            fetch_gps_raw(state, endpoint, "3501"),
            fetch_with_cache(state, format!("raw:{endpoint}:5"), || {
                fetch_gps_raw(state, endpoint, "5")
            }),
        );
        let mut sby = sby_res?;
        match jtm_res {
            Ok(jtm) => {
                if endpoint == "getCorridor" {
                    merge_sby_jtm_corridors(&mut sby, &jtm);
                } else {
                    merge_sby_jtm_stops(&mut sby, &jtm);
                }
            }
            Err(e) => {
                tracing::warn!(%endpoint, "failed to merge JTM1/2/5 into Surabaya: {e:#}");
            }
        }
        return Ok(sby);
    }
    if pref == "0" && matches!(endpoint, "getCorridor" | "getRoutes") {
        let (smg_res, jtg_res) = tokio::join!(
            fetch_gps_raw(state, endpoint, "0"),
            fetch_with_cache(state, format!("raw:{endpoint}:3"), || {
                fetch_gps_raw(state, endpoint, "3")
            }),
        );
        let mut smg = smg_res?;
        match jtg_res {
            Ok(jtg) => {
                if endpoint == "getCorridor" {
                    merge_jateng_corridors(&mut smg, &jtg, "0");
                } else {
                    merge_jateng_stops(&mut smg, &jtg, "0");
                }
            }
            Err(e) => {
                tracing::warn!(%endpoint, "failed to merge Trans Jateng into Semarang: {e:#}");
            }
        }
        return Ok(smg);
    }
    if pref == "13" && matches!(endpoint, "getCorridor" | "getRoutes") {
        return fetch_bg_merged_raw(state, endpoint).await;
    }
    if pref == "61" && matches!(endpoint, "getCorridor" | "getRoutes") {
        return fetch_da_merged_raw(state, endpoint).await;
    }
    fetch_gps_raw(state, endpoint, pref).await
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
    let (raw_corridors, raw_stops, overrides, menu_links) = if pref == jakarta::JAKARTA_PREF {
        let (overrides, menu_links) = tokio::join!(
            state.admin_store.city_overrides(&pref),
            state.admin_store.menu_links(),
        );
        (
            Ok(serde_json::json!({ "data": [] })),
            Ok(serde_json::json!({ "data": [] })),
            overrides,
            menu_links,
        )
    } else {
        tokio::join!(
            fetch_raw_cached(&state, "getCorridor", &pref),
            fetch_raw_cached(&state, "getRoutes", &pref),
            state.admin_store.city_overrides(&pref),
            state.admin_store.menu_links(),
        )
    };
    let upstream_corridors = raw_corridors
        .ok()
        .and_then(|v| v.get("data").cloned())
        .unwrap_or_else(|| Value::Array(vec![]));
    let upstream_stops = raw_stops
        .ok()
        .and_then(|v| v.get("data").cloned())
        .unwrap_or_else(|| Value::Array(vec![]));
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
        cache_insert, client_ip_key, extract_session_token, is_fresh, is_https_request, is_stale,
        merge_bg_corridors_and_stops, merge_da_corridors_and_stops, merge_jateng_corridors,
        merge_jateng_stops, merge_sby_jtm_corridors, merge_sby_jtm_stops, normalize_ip_key,
        parse_admin_accounts_from_map, parse_cors_origins, parse_env_file,
        parse_explicit_cors_origins, resolve_pref, rewrite_leg_stops_tagged,
        rewrite_mirrored_jateng_leg_stops, rewrite_mirrored_jtm_leg_stops, AdminRateLimiter,
        AdminSessionManager, CachedEntry, ADMIN_LIMITER_MAX_KEYS, ADMIN_MAX_FAILS,
        CACHE_FRESH_TTL, CACHE_STALE_TTL, MAX_CACHE_ENTRIES,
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
        assert!(is_fresh(Duration::from_secs(0)));
        assert!(is_fresh(CACHE_FRESH_TTL - Duration::from_secs(1)));
        assert!(!is_fresh(CACHE_FRESH_TTL));
        assert!(is_stale(CACHE_FRESH_TTL));
        assert!(is_stale(CACHE_STALE_TTL - Duration::from_secs(1)));
        assert!(!is_stale(CACHE_STALE_TTL));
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
    fn merges_jtm1_2_5_corridors_stops_and_legs_into_surabaya() {
        let mut sby_cor = serde_json::json!({
            "data": [{ "id": "1", "kor": "R1", "pref": "3501" }]
        });
        let jtm_cor = serde_json::json!({
            "data": [
                { "id": "323", "kor": "JTM1", "pref": "5" },
                { "id": "245", "kor": "JTML1", "pref": "5" },
                { "id": "188", "kor": "JTM2", "pref": "5" },
                { "id": "999", "kor": "JTM3", "pref": "5" },
                { "id": "273", "kor": "JTM5", "pref": "5" },
                { "id": "888", "kor": "MLG1", "pref": "5" }
            ]
        });
        merge_sby_jtm_corridors(&mut sby_cor, &jtm_cor);
        let rows = sby_cor["data"].as_array().unwrap();
        let codes: Vec<&str> = rows.iter().map(|r| r["kor"].as_str().unwrap()).collect();
        assert_eq!(codes, vec!["R1", "JTM1", "JTML1", "JTM2", "JTM5"]);
        assert_eq!(rows[1]["pref"], "3501");
        assert_eq!(rows[1]["source_pref"], "5");

        let mut sby_stops = serde_json::json!({
            "data": [{ "sh_id": "0040417", "sh_name": "Halte Darma Mulya B", "kor": "FD4", "pref": "3501" }]
        });
        let jtm_stops = serde_json::json!({
            "data": [
                {
                    "sh_id": "0040417",
                    "sh_name": "Rambu Pogot",
                    "kor": "JTM1",
                    "in_koridor": "JTM1|JTM3|JTM6|JTML1|JTML4",
                    "color_koridor": "#36780a|#e65100|#e8a3c2|#870f87|#e147c5",
                    "pref": "5"
                },
                {
                    "sh_id": "0009001",
                    "sh_name": "Halte Mojokerto",
                    "kor": "JTM3",
                    "in_koridor": "JTM3",
                    "color_koridor": "#e65100",
                    "pref": "5"
                }
            ]
        });
        merge_sby_jtm_stops(&mut sby_stops, &jtm_stops);
        let stop_rows = sby_stops["data"].as_array().unwrap();
        assert_eq!(stop_rows.len(), 2);
        assert_eq!(stop_rows[0]["sh_id"], "0040417");
        assert_eq!(stop_rows[1]["sh_id"], "jtm:0040417");
        assert_eq!(stop_rows[1]["pref"], "3501");
        assert_eq!(stop_rows[1]["source_pref"], "5");
        assert_eq!(stop_rows[1]["in_koridor"], "JTM1|JTML1");
        assert_eq!(stop_rows[1]["color_koridor"], "#36780a|#870f87");

        let mut leg = serde_json::json!({
            "data": [{
                "sh_id": "0008018",
                "kor": "JTM1",
                "in_koridor": "JTM1|JTM6|JTML1",
                "color_koridor": "#36780a|#e8a3c2|#870f87",
                "pref": "5"
            }]
        });
        rewrite_mirrored_jtm_leg_stops(&mut leg);
        assert_eq!(leg["data"][0]["sh_id"], "jtm:0008018");
        assert_eq!(leg["data"][0]["pref"], "3501");
        assert_eq!(leg["data"][0]["in_koridor"], "JTM1|JTML1");
        assert_eq!(leg["data"][0]["color_koridor"], "#36780a|#870f87");
    }

    #[test]
    fn merges_da_and_bg_corridors_stops_and_legs() {
        let da_cor = merge_da_corridors_and_stops(
            "getCorridor",
            Some(serde_json::json!({ "data": [{ "id": "1", "kor": "K2", "pref": "61" }] })),
            Some(serde_json::json!({ "data": [{ "id": "2", "kor": "1", "pref": "7" }] })),
            Some(serde_json::json!({ "data": [{ "id": "3", "kor": "K2", "pref": "10" }] })),
        );
        let da_rows = da_cor["data"].as_array().unwrap();
        assert_eq!(da_rows.len(), 3);
        assert_eq!(da_rows[0]["kor"], "K2");
        assert_eq!(da_rows[0]["source_kor"], "BKL-K2");
        assert_eq!(da_rows[1]["source_kor"], "BJM-1");
        assert_eq!(da_rows[2]["kor"], "K2");
        assert_eq!(da_rows[2]["source_kor"], "BJB-K2");

        let da_stops = merge_da_corridors_and_stops(
            "getRoutes",
            Some(serde_json::json!({ "data": [{ "sh_id": "100", "kor": "K2", "in_koridor": "K2|K3" }] })),
            None,
            Some(serde_json::json!({ "data": [{ "sh_id": "100", "kor": "K2", "in_koridor": "K2" }] })),
        );
        let da_s = da_stops["data"].as_array().unwrap();
        assert_eq!(da_s[0]["sh_id"], "bkl:100");
        assert_eq!(da_s[0]["in_koridor"], "BKL-K2|BKL-K3");
        assert_eq!(da_s[1]["sh_id"], "bjb:100");
        assert_eq!(da_s[1]["kor"], "BJB-K2");

        let bg_cor = merge_bg_corridors_and_stops(
            "getCorridor",
            Some(serde_json::json!({ "data": [{ "id": "1", "kor": "K1F", "pref": "13" }] })),
            Some(serde_json::json!({ "data": [{ "id": "2", "kor": "K2P", "pref": "64" }] })),
        );
        let bg_rows = bg_cor["data"].as_array().unwrap();
        assert_eq!(bg_rows[0]["kor"], "K2P");
        assert_eq!(bg_rows[0]["pref"], "13");
        assert_eq!(bg_rows[0]["source_pref"], "64");
        assert_eq!(bg_rows[1]["kor"], "K1F");

        let mut leg = serde_json::json!({ "data": [{ "sh_id": "55", "kor": "K2", "in_koridor": "K2" }] });
        rewrite_leg_stops_tagged(&mut leg, "61", "10", "bjb", Some("BJB"));
        assert_eq!(leg["data"][0]["sh_id"], "bjb:55");
        assert_eq!(leg["data"][0]["kor"], "BJB-K2");
    }

    #[test]
    fn merges_jateng_into_semarang_solo_and_banyumas() {
        let jtg_corridors = serde_json::json!({
            "data": [
                { "id": "10", "kor": "K1", "pref": "3" },
                { "id": "11", "kor": "K2", "pref": "3" },
                { "id": "12", "kor": "K3", "pref": "3" },
                { "id": "13", "kor": "S1", "pref": "3" },
                { "id": "14", "kor": "S2", "pref": "3" },
                { "id": "15", "kor": "B1", "pref": "3" },
                { "id": "16", "kor": "P1", "pref": "3" }
            ]
        });
        let jtg_stops = serde_json::json!({
            "data": [
                { "sh_id": "101", "kor": "K1", "in_koridor": "K1|P1|S1", "color_koridor": "#111|#222|#333", "pref": "3" },
                { "sh_id": "102", "kor": "S2", "in_koridor": "S1|S2|B1", "color_koridor": "#444|#555|#666", "pref": "3" },
                { "sh_id": "103", "kor": "B1", "in_koridor": "B1", "color_koridor": "#777", "pref": "3" },
                { "sh_id": "104", "kor": "P1", "in_koridor": "P1", "color_koridor": "#888", "pref": "3" }
            ]
        });

        let mut smg = serde_json::json!({ "data": [{ "id": "1", "kor": "1", "pref": "0" }] });
        merge_jateng_corridors(&mut smg, &jtg_corridors, "0");
        let smg_codes: Vec<&str> = smg["data"].as_array().unwrap().iter().map(|r| r["kor"].as_str().unwrap()).collect();
        assert_eq!(smg_codes, vec!["1", "K1", "K2", "K3"]);
        assert_eq!(smg["data"][1]["source_pref"], "3");

        let mut solo = serde_json::json!({ "data": [{ "id": "1", "kor": "K1", "pref": "60" }] });
        merge_jateng_corridors(&mut solo, &jtg_corridors, "60");
        let solo_codes: Vec<&str> = solo["data"].as_array().unwrap().iter().map(|r| r["kor"].as_str().unwrap()).collect();
        assert_eq!(solo_codes, vec!["K1", "S1", "S2"]);

        let mut bms = serde_json::json!({ "data": [{ "id": "1", "kor": "1", "pref": "59" }] });
        merge_jateng_corridors(&mut bms, &jtg_corridors, "59");
        let bms_codes: Vec<&str> = bms["data"].as_array().unwrap().iter().map(|r| r["kor"].as_str().unwrap()).collect();
        assert_eq!(bms_codes, vec!["1", "B1"]);

        let mut smg_stops = serde_json::json!({ "data": [] });
        merge_jateng_stops(&mut smg_stops, &jtg_stops, "0");
        assert_eq!(smg_stops["data"].as_array().unwrap().len(), 1);
        assert_eq!(smg_stops["data"][0]["sh_id"], "jtg:101");
        assert_eq!(smg_stops["data"][0]["in_koridor"], "K1");
        assert_eq!(smg_stops["data"][0]["color_koridor"], "#111");

        let mut solo_stops = serde_json::json!({ "data": [] });
        merge_jateng_stops(&mut solo_stops, &jtg_stops, "60");
        assert_eq!(solo_stops["data"].as_array().unwrap().len(), 2);
        assert_eq!(solo_stops["data"][0]["kor"], "S1");
        assert_eq!(solo_stops["data"][1]["in_koridor"], "S1|S2");

        let mut leg = serde_json::json!({ "data": [{ "sh_id": "200", "kor": "B1", "in_koridor": "B1|S1", "color_koridor": "#aaa|#bbb", "pref": "3" }] });
        rewrite_mirrored_jateng_leg_stops(&mut leg, "59");
        assert_eq!(leg["data"][0]["sh_id"], "jtg:200");
        assert_eq!(leg["data"][0]["pref"], "59");
        assert_eq!(leg["data"][0]["in_koridor"], "B1");
    }
}
