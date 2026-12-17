use crate::admin::norm_code;
use crate::socket_bridge::Bus;
use crate::{client_ip_key, AppState};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PUBLIC_RATE_LIMIT: u32 = 120;
const PUBLIC_RATE_WINDOW: Duration = Duration::from_secs(60);
const PUBLIC_LIMITER_MAX_KEYS: usize = 4096;
const PARKED_AFTER_S: i64 = 10 * 60;

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum CitySource {
    Brt,
    TemanBus,
    Transjakarta,
}

impl CitySource {
    fn source_name(self) -> &'static str {
        match self {
            CitySource::Brt => "brt",
            CitySource::TemanBus => "temanbus",
            CitySource::Transjakarta => "jakarta",
        }
    }
}

#[derive(Clone, Copy)]
struct CityMeta {
    slug: &'static str,
    pref: &'static str,
    name: &'static str,
    operator: &'static str,
    short_code: &'static str,
    center: [f64; 2],
    aliases: &'static [&'static str],
    source: CitySource,
}

const CITIES: &[CityMeta] = &[
    CityMeta {
        slug: "jakarta",
        pref: "3101",
        name: "DKI Jakarta",
        operator: "Transjakarta",
        short_code: "B",
        center: [-6.2088, 106.8456],
        aliases: &["jakarta", "dki", "dki-jakarta", "jkt", "tj", "b", "3101"],
        source: CitySource::Transjakarta,
    },
    CityMeta {
        slug: "surabaya",
        pref: "3501",
        name: "Kota Surabaya",
        operator: "Suroboyo Bus",
        short_code: "SB",
        center: [-7.2575, 112.7521],
        aliases: &["surabaya", "sby", "sb", "3501"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "yogyakarta",
        pref: "1",
        name: "Yogyakarta",
        operator: "Trans Jogja Istimewa",
        short_code: "YK",
        center: [-7.7956, 110.3695],
        aliases: &["yogyakarta", "jogja", "yk", "1"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "bandung",
        pref: "63",
        name: "Kota Bandung",
        operator: "Metro Jabar Trans",
        short_code: "BD",
        center: [-6.925593, 107.607578],
        aliases: &["bandung", "mjt", "bdo", "bd", "63"],
        source: CitySource::TemanBus,
    },
    CityMeta {
        slug: "jatim",
        pref: "5",
        name: "Jawa Timur",
        operator: "Trans Jatim",
        short_code: "JTM",
        center: [-7.350171, 112.575799],
        aliases: &["jatim", "jawa-timur", "jtm", "5"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "bali",
        pref: "15",
        name: "Bali",
        operator: "Trans Metro Dewata, Sarbagita & Intaran",
        short_code: "DK",
        center: [-8.657325, 115.220325],
        aliases: &["bali", "dewata", "sarbagita", "intaran", "denpasar", "dk", "15"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "solo",
        pref: "60",
        name: "Kota Surakarta",
        operator: "Batik Solo Trans",
        short_code: "SLO",
        center: [-7.562046, 110.812096],
        aliases: &["solo", "surakarta", "bst", "slo", "soc", "60"],
        source: CitySource::TemanBus,
    },
    CityMeta {
        slug: "jateng",
        pref: "3",
        name: "Jawa Tengah",
        operator: "Trans Jateng",
        short_code: "JTG",
        center: [-7.370373, 110.07534],
        aliases: &["jateng", "jawa-tengah", "jt", "jtg", "3"],
        source: CitySource::Brt,
    },
];

fn resolve_city(raw: &str) -> Option<CityMeta> {
    let key = raw.trim().to_ascii_lowercase();
    CITIES
        .iter()
        .copied()
        .find(|c| c.aliases.iter().any(|a| *a == key))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RateDecision {
    pub allowed: bool,
    pub limit: u32,
    pub remaining: u32,
    pub retry_after_s: u64,
}

struct WindowEntry {
    count: u32,
    started_at: Instant,
}

pub(crate) struct PublicRateLimiter {
    entries: Mutex<HashMap<String, WindowEntry>>,
}

impl PublicRateLimiter {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, key: &str, now: Instant) -> RateDecision {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| now.saturating_duration_since(v.started_at) < PUBLIC_RATE_WINDOW);
        if !guard.contains_key(key) && guard.len() >= PUBLIC_LIMITER_MAX_KEYS {
            if let Some(evict) = guard
                .iter()
                .filter(|(_, v)| v.count < PUBLIC_RATE_LIMIT)
                .min_by_key(|(_, v)| v.started_at)
                .map(|(k, _)| k.clone())
                .or_else(|| {
                    guard
                        .iter()
                        .min_by_key(|(_, v)| v.started_at)
                        .map(|(k, _)| k.clone())
                })
            {
                guard.remove(&evict);
            }
        }
        let entry = guard.entry(key.to_string()).or_insert(WindowEntry {
            count: 0,
            started_at: now,
        });
        let elapsed = now.saturating_duration_since(entry.started_at);
        let retry_after_s = PUBLIC_RATE_WINDOW
            .saturating_sub(elapsed)
            .as_secs()
            .max(1);
        if entry.count >= PUBLIC_RATE_LIMIT {
            return RateDecision {
                allowed: false,
                limit: PUBLIC_RATE_LIMIT,
                remaining: 0,
                retry_after_s,
            };
        }
        entry.count = entry.count.saturating_add(1);
        RateDecision {
            allowed: true,
            limit: PUBLIC_RATE_LIMIT,
            remaining: PUBLIC_RATE_LIMIT.saturating_sub(entry.count),
            retry_after_s,
        }
    }
}

pub(crate) fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/v1", get(api_index))
        .route("/api/v1/", get(api_index))
        .route("/api/v1/status", get(api_status))
        .route("/api/v1/cities", get(api_cities))
        .route("/api/v1/cities/:city/corridors", get(api_corridors))
        .route(
            "/api/v1/cities/:city/corridors/:code/stops",
            get(api_corridor_stops),
        )
        .route("/api/v1/cities/:city/stops", get(api_stops))
        .route("/api/v1/cities/:city/buses", get(api_buses))
}

fn public_json(
    status: StatusCode,
    body: Value,
    cache_control: &'static str,
    rate: RateDecision,
) -> Response {
    let bytes = Bytes::from(serde_json::to_vec(&body).unwrap_or_default());
    let mut resp = (
        status,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache_control)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response();
    let headers = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&rate.limit.to_string()) {
        headers.insert("x-ratelimit-limit", v);
    }
    if let Ok(v) = HeaderValue::from_str(&rate.remaining.to_string()) {
        headers.insert("x-ratelimit-remaining", v);
    }
    if !rate.allowed {
        if let Ok(v) = HeaderValue::from_str(&rate.retry_after_s.to_string()) {
            headers.insert(header::RETRY_AFTER, v);
        }
    }
    resp
}

pub(crate) fn rate_limited_response(rate: RateDecision) -> Response {
    public_json(
        StatusCode::TOO_MANY_REQUESTS,
        json!({
            "ok": false,
            "error": "rate limit exceeded",
            "retry_after_s": rate.retry_after_s,
        }),
        "no-store",
        rate,
    )
}

fn city_paused(rate: RateDecision) -> Response {
    public_json(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "ok": false,
            "paused": true,
            "error": "coming soon",
        }),
        "no-store",
        rate,
    )
}

fn check_rate(
    state: &AppState,
    headers: &HeaderMap,
    addr: SocketAddr,
) -> Result<RateDecision, Box<Response>> {
    let key = client_ip_key(headers, Some(addr.ip()), state.trust_proxy);
    let rate = state.public_limiter.check(&key, Instant::now());
    if !rate.allowed {
        return Err(Box::new(rate_limited_response(rate)));
    }
    Ok(rate)
}

fn city_not_found(rate: RateDecision) -> Response {
    let supported: Vec<&str> = CITIES.iter().map(|c| c.slug).collect();
    public_json(
        StatusCode::NOT_FOUND,
        json!({
            "ok": false,
            "error": "unknown city",
            "supported_cities": supported,
        }),
        "no-store",
        rate,
    )
}

fn jakarta_unavailable(rate: RateDecision) -> Response {
    public_json(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "ok": false,
            "error": "jakarta upstream not configured",
        }),
        "no-store",
        rate,
    )
}

async fn api_index(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let cities: Vec<Value> = CITIES
        .iter()
        .map(|c| {
            json!({
                "id": c.slug,
                "pref": c.pref,
                "name": c.name,
                "operator": c.operator,
                "short_code": c.short_code,
                "source": c.source.source_name(),
            })
        })
        .collect();
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "version": "v1",
            "rate_limit": {
                "requests_per_minute": PUBLIC_RATE_LIMIT,
            },
            "cities": cities,
            "endpoints": {
                "status": "/api/v1/status",
                "cities": "/api/v1/cities",
                "corridors": "/api/v1/cities/:city/corridors?q=",
                "corridor_stops": "/api/v1/cities/:city/corridors/:code/stops?direction=a|b",
                "stops": "/api/v1/cities/:city/stops?corridor=&q=",
                "buses": "/api/v1/cities/:city/buses?corridor=&include_stale=true|false",
            }
        }),
        "public, max-age=300",
        rate,
    )
}

async fn api_status(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let now = crate::socket_bridge::now_unix();
    let counts = state.live.counts_public(now);
    let mut buses = serde_json::Map::new();
    for c in CITIES {
        buses.insert(
            c.slug.into(),
            json!(counts.get(c.pref).copied().unwrap_or(0)),
        );
    }
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "upstream_connected": state.upstream_health.is_connected(),
            "jakarta_connected": state.jakarta_health.as_ref().map(|h| h.is_connected()),
            "jakarta_only": state.jakarta_only,
            "last_event_age_s": state.upstream_health.last_event_age_s(now),
            "uptime_s": state.upstream_health.uptime_s(),
            "buses": buses,
        }),
        "no-store",
        rate,
    )
}

async fn api_cities(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let now = crate::socket_bridge::now_unix();
    let counts = state.live.counts_public(now);
    let data: Vec<Value> = CITIES
        .iter()
        .map(|c| {
            let paused = state.jakarta_only && !matches!(c.source, CitySource::Transjakarta);
            json!({
                "id": c.slug,
                "pref": c.pref,
                "name": c.name,
                "operator": c.operator,
                "short_code": c.short_code,
                "source": c.source.source_name(),
                "center": c.center,
                "paused": paused,
                "live_buses": if paused { 0 } else { counts.get(c.pref).copied().unwrap_or(0) },
            })
        })
        .collect();
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "count": data.len(),
            "data": data,
        }),
        "no-store",
        rate,
    )
}

#[derive(Deserialize)]
struct CorridorsQuery {
    q: Option<String>,
}

async fn api_corridors(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(city_raw): Path<String>,
    Query(q): Query<CorridorsQuery>,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let Some(city) = resolve_city(&city_raw) else {
        return city_not_found(rate);
    };
    if !matches!(city.source, CitySource::Transjakarta) {
        return city_paused(rate);
    }
    let Some(client) = state.jakarta.as_ref() else {
        return jakarta_unavailable(rate);
    };
    let now = crate::socket_bridge::now_unix();
    let buses = state.live.snapshot_public(city.pref, now);
    let mut bus_counts: HashMap<String, usize> = HashMap::new();
    for b in &buses {
        if let Some(code) = b
            .corridor
            .as_deref()
            .map(|c| resolve_bus_corridor(c, city.pref))
            .filter(|c| !c.is_empty())
        {
            *bus_counts.entry(norm_code(&code)).or_insert(0) += 1;
        }
    }
    let query = q
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    let (routes, _, _) = client.network_data().await;
    let mut data = Vec::new();
    for r in routes {
        let code = r["code"].as_str().unwrap_or("").trim().to_string();
        if code.is_empty() {
            continue;
        }
        let name = r["name"].as_str().unwrap_or("").trim().to_string();
        let category = r["category"].as_str().unwrap_or("non_brt").to_string();
        if let Some(needle) = &query {
            if !code.to_ascii_lowercase().contains(needle)
                && !name.to_ascii_lowercase().contains(needle)
                && !category.to_ascii_lowercase().contains(needle)
            {
                continue;
            }
        }
        let active_buses = bus_counts.get(&norm_code(&code)).copied().unwrap_or(0);
        data.push(json!({
            "id": code,
            "code": code,
            "name": if name.is_empty() { Value::String(code.clone()) } else { Value::String(name) },
            "category": category,
            "color": opt_str(r.get("color")),
            "active_buses": active_buses,
        }));
    }

    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "city": city.slug,
            "count": data.len(),
            "data": data,
        }),
        "public, max-age=60",
        rate,
    )
}

#[derive(Deserialize)]
struct StopsQuery {
    corridor: Option<String>,
    q: Option<String>,
}

async fn api_stops(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(city_raw): Path<String>,
    Query(q): Query<StopsQuery>,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let Some(city) = resolve_city(&city_raw) else {
        return city_not_found(rate);
    };
    if !matches!(city.source, CitySource::Transjakarta) {
        return city_paused(rate);
    }
    let Some(client) = state.jakarta.as_ref() else {
        return jakarta_unavailable(rate);
    };
    let filter_corridor = q
        .corridor
        .as_deref()
        .map(norm_code)
        .filter(|s| !s.is_empty());
    let query = q
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let (_, stops, _) = client.network_data().await;
    let mut data = Vec::new();
    for st in stops {
        if let Some(target) = &filter_corridor {
            let serves = st["corridors"]
                .as_array()
                .is_some_and(|arr| {
                    arr.iter()
                        .any(|c| norm_code(c.as_str().unwrap_or("")) == *target)
                })
                || st["primary_corridor"]
                    .as_str()
                    .is_some_and(|c| norm_code(c) == *target);
            if !serves {
                continue;
            }
        }
        if let Some(needle) = &query {
            let name = st["name"].as_str().unwrap_or("").to_ascii_lowercase();
            let id = st["id"].as_str().unwrap_or("").to_ascii_lowercase();
            if !name.contains(needle) && !id.contains(needle) {
                continue;
            }
        }
        data.push(st);
    }
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "city": city.slug,
            "count": data.len(),
            "data": data,
        }),
        "public, max-age=60",
        rate,
    )
}

#[derive(Deserialize)]
struct BusesQuery {
    corridor: Option<String>,
    include_stale: Option<bool>,
}

async fn api_buses(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(city_raw): Path<String>,
    Query(q): Query<BusesQuery>,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let Some(city) = resolve_city(&city_raw) else {
        return city_not_found(rate);
    };
    if !matches!(city.source, CitySource::Transjakarta) {
        return city_paused(rate);
    }
    if state.jakarta.is_none() {
        return jakarta_unavailable(rate);
    }
    let include_stale = q.include_stale.unwrap_or(true);
    let filter_corridor = q
        .corridor
        .as_deref()
        .map(norm_code)
        .filter(|s| !s.is_empty());
    let now = crate::socket_bridge::now_unix();
    let list = state.live.snapshot_public(city.pref, now);
    let mut data: Vec<Value> = list
        .iter()
        .filter(|b| include_stale || !b.stale)
        .filter_map(|b| {
            let bus_json = normalize_bus_json(b, city.pref);
            if let Some(target) = &filter_corridor {
                let code = bus_json["corridor"].as_str().unwrap_or("");
                if norm_code(code) != *target {
                    return None;
                }
            }
            Some(bus_json)
        })
        .collect();
    data.sort_by(|a, b| {
        a["id"]
            .as_str()
            .unwrap_or("")
            .cmp(b["id"].as_str().unwrap_or(""))
    });
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "city": city.slug,
            "count": data.len(),
            "updated_at": now,
            "data": data,
        }),
        "no-store",
        rate,
    )
}

#[derive(Deserialize)]
struct DirectionQuery {
    direction: Option<String>,
}

async fn api_corridor_stops(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path((city_raw, code_raw)): Path<(String, String)>,
    Query(q): Query<DirectionQuery>,
) -> Response {
    let rate = match check_rate(&state, &headers, addr) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };
    let Some(city) = resolve_city(&city_raw) else {
        return city_not_found(rate);
    };
    if !matches!(city.source, CitySource::Transjakarta) {
        return city_paused(rate);
    }
    let code_trim = code_raw.trim();
    if code_trim.is_empty() || code_trim.len() > 32 {
        return public_json(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid corridor code" }),
            "no-store",
            rate,
        );
    }
    let dir = match q
        .direction
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        None | Some("") | Some("a") => "a",
        Some("b") => "b",
        Some(_) => {
            return public_json(
                StatusCode::BAD_REQUEST,
                json!({ "ok": false, "error": "direction must be 'a' or 'b'" }),
                "no-store",
                rate,
            );
        }
    };
    let Some(client) = state.jakarta.as_ref() else {
        return jakarta_unavailable(rate);
    };
    if !crate::jakarta::is_valid_tj_route_id(code_trim) {
        return public_json(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": "invalid corridor code" }),
            "no-store",
            rate,
        );
    }
    let detail = match client.fetch_route_detail(code_trim).await {
        Ok(v) => v,
        Err(e) if e.to_string().contains("route not found") => {
            return public_json(
                StatusCode::NOT_FOUND,
                json!({ "ok": false, "error": "corridor not found" }),
                "no-store",
                rate,
            );
        }
        Err(_) => {
            return public_json(
                StatusCode::BAD_GATEWAY,
                json!({ "ok": false, "error": "upstream unavailable" }),
                "no-store",
                rate,
            );
        }
    };
    let data_obj = detail.get("data").cloned().unwrap_or(Value::Null);
    let canonical = data_obj["code"].as_str().unwrap_or(code_trim).to_string();
    let stops: Vec<Value> = data_obj["stops"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(idx, mut s)| {
            if let Some(obj) = s.as_object_mut() {
                obj.insert("sequence".into(), json!(idx + 1));
            }
            s
        })
        .collect();
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "city": city.slug,
            "corridor": canonical,
            "direction": dir,
            "count": stops.len(),
            "data": stops,
        }),
        "public, max-age=60",
        rate,
    )
}

fn opt_str(val: Option<&Value>) -> Option<String> {
    let s = val?.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn merged_corridor_target(pref: &str, code: &str) -> Option<&'static str> {
    match (pref, norm_code(code).as_str()) {
        ("3501", "SBT") => Some("R1"),
        ("3501", "JTML1") => Some("JTM1"),
        ("5", "JTML1") => Some("JTM1"),
        ("5", "JTML4") => Some("JTM4"),
        _ => None,
    }
}

fn resolve_bus_corridor(raw: &str, pref: &str) -> String {
    let trimmed = raw.trim().to_uppercase();
    let tracked = merged_corridor_target(pref, &trimmed)
        .map(str::to_string)
        .unwrap_or(trimmed);
    if norm_code(&tracked).is_empty() {
        return String::new();
    }
    tracked
}

fn normalize_bus_json(bus: &Bus, pref: &str) -> Value {
    let corridor = bus
        .corridor
        .as_deref()
        .map(|c| resolve_bus_corridor(c, pref))
        .filter(|c| !c.is_empty());
    let parked = bus.speed.is_some_and(|s| s.round() == 0.0) && bus.stopped_s >= PARKED_AFTER_S;
    json!({
        "id": bus.id,
        "name": bus.name,
        "plate": bus.plate,
        "corridor": corridor,
        "toward": bus.toward,
        "lat": bus.lat,
        "lng": bus.lng,
        "heading": bus.heading,
        "speed_kmh": bus.speed,
        "next_stop_id": bus.next_halte,
        "prev_stop_id": bus.prev_halte,
        "passengers": bus.passengers,
        "fix_age_s": bus.fix_age_s,
        "stale": bus.stale,
        "parked": parked,
        "stopped_s": bus.stopped_s,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_bus_json, resolve_city, CitySource, PublicRateLimiter, PARKED_AFTER_S,
        PUBLIC_RATE_LIMIT,
    };
    use crate::socket_bridge::Bus;
    use std::time::Instant;

    #[test]
    fn resolves_city_slugs_and_rejects_unknown() {
        assert_eq!(resolve_city("jakarta").unwrap().pref, "3101");
        assert!(matches!(
            resolve_city("dki-jakarta").unwrap().source,
            CitySource::Transjakarta
        ));
        assert_eq!(resolve_city("surabaya").unwrap().pref, "3501");
        assert_eq!(resolve_city("sby").unwrap().pref, "3501");
        assert_eq!(resolve_city("3501").unwrap().slug, "surabaya");
        assert_eq!(resolve_city("yogyakarta").unwrap().pref, "1");
        assert_eq!(resolve_city("jogja").unwrap().pref, "1");
        assert_eq!(resolve_city("yk").unwrap().pref, "1");
        assert_eq!(resolve_city("bandung").unwrap().pref, "63");
        assert!(matches!(
            resolve_city("bandung").unwrap().source,
            CitySource::TemanBus
        ));
        assert_eq!(resolve_city("jatim").unwrap().pref, "5");
        assert_eq!(resolve_city("bali").unwrap().pref, "15");
        assert_eq!(resolve_city("solo").unwrap().pref, "60");
        assert_eq!(resolve_city("jateng").unwrap().pref, "3");

        assert!(resolve_city("semarang").is_none());
        assert!(resolve_city("makassar").is_none());
        assert!(resolve_city("bogor").is_none());
        assert!(resolve_city("jayapura").is_none());
    }

    #[test]
    fn public_rate_limiter_enforces_limit_and_isolates_clients() {
        let limiter = PublicRateLimiter::new();
        let now = Instant::now();
        for i in 0..PUBLIC_RATE_LIMIT {
            let d = limiter.check("10.0.0.1", now);
            assert!(d.allowed);
            assert_eq!(d.remaining, PUBLIC_RATE_LIMIT - i - 1);
        }
        let blocked = limiter.check("10.0.0.1", now);
        assert!(!blocked.allowed);
        assert_eq!(blocked.remaining, 0);
        let other = limiter.check("10.0.0.2", now);
        assert!(other.allowed);
    }

    #[test]
    fn normalizes_bus_parked_and_keeps_upstream_corridor() {
        let bus = Bus {
            id: "b1".into(),
            pref: "1".into(),
            name: Some("Bus 01".into()),
            plate: Some("AB 1234 XY".into()),
            lat: -7.79,
            lng: 110.36,
            heading: Some(90.0),
            speed: Some(0.0),
            corridor: Some("1A".into()),
            toward: Some("Prambanan".into()),
            next_halte: None,
            prev_halte: None,
            passengers: Some(12),
            color: None,
            route_name: None,
            vehicle_type: None,
            fix_age_s: 20,
            stale: false,
            stopped_s: PARKED_AFTER_S,
        };
        let out = normalize_bus_json(&bus, "1");
        assert_eq!(out["corridor"], "1A");
        assert_eq!(out["parked"], true);
        assert_eq!(out["speed_kmh"], 0.0);

        let sbt_bus = Bus {
            id: "b2".into(),
            pref: "3501".into(),
            corridor: Some("SBT".into()),
            ..bus
        };
        let sbt_out = normalize_bus_json(&sbt_bus, "3501");
        assert_eq!(sbt_out["corridor"], "R1");
        assert_eq!(super::resolve_bus_corridor("JTML1", "3501"), "JTM1");
        assert_eq!(super::resolve_bus_corridor("JTML1", "5"), "JTM1");
        assert_eq!(super::resolve_bus_corridor("JTML4", "5"), "JTM4");
    }
}
