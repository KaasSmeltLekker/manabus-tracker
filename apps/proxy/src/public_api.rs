use crate::admin::norm_code;
use crate::socket_bridge::Bus;
use crate::{
    cached_json_value, client_ip_key, fetch_route_corridor_raw, fetch_with_pref, AppState,
    RouteCorridorQuery,
};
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
enum CitySource {
    Brt,
    TemanBus { bts_id: &'static str },
    Bogor,
    Transjakarta,
}

impl CitySource {
    fn source_name(self) -> &'static str {
        match self {
            CitySource::Brt => "brt",
            CitySource::TemanBus { .. } | CitySource::Bogor => "temanbus",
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
        slug: "semarang",
        pref: "0",
        name: "Kota Semarang",
        operator: "Trans Semarang",
        short_code: "SM",
        center: [-7.038243, 110.395329],
        aliases: &["semarang", "sm", "smg", "0"],
        source: CitySource::Brt,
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
    CityMeta {
        slug: "batam",
        pref: "4",
        name: "Kota Batam",
        operator: "Trans Batam",
        short_code: "BP",
        center: [1.088486, 104.031265],
        aliases: &["batam", "btm", "bp", "4"],
        source: CitySource::Brt,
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
        slug: "tangerang",
        pref: "6",
        name: "Kota Tangerang",
        operator: "Trans Tangerang Tayo",
        short_code: "TNG",
        center: [-6.180141, 106.633685],
        aliases: &["tangerang", "tng", "tgr", "tayo", "6"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "pekanbaru",
        pref: "70",
        name: "Kota Pekanbaru",
        operator: "Trans Metro Pekanbaru",
        short_code: "BM",
        center: [0.500945, 101.448804],
        aliases: &["pekanbaru", "pku", "bm", "70"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "banjarmasin",
        pref: "7",
        name: "Kota Banjarmasin",
        operator: "Trans Banjarmasin",
        short_code: "DA",
        center: [-3.314916, 114.58788],
        aliases: &["banjarmasin", "bjm", "7"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "aceh",
        pref: "9",
        name: "Aceh",
        operator: "Trans Koetaradja",
        short_code: "BL",
        center: [5.528812, 95.326565],
        aliases: &["aceh", "koetaradja", "banda-aceh", "bl", "9"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "banjarbaru",
        pref: "10",
        name: "Kota Banjarbaru",
        operator: "Trans Banjarbaru",
        short_code: "DA",
        center: [-3.445954, 114.785569],
        aliases: &["banjarbaru", "bjb", "10"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "donggala",
        pref: "11",
        name: "Kab. Donggala",
        operator: "Trans Donggala",
        short_code: "DN/B",
        center: [-0.767792, 119.76567],
        aliases: &["donggala", "dgl", "dn/b", "11"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "palu",
        pref: "12",
        name: "Kota Palu",
        operator: "Trans Palu",
        short_code: "DN/A",
        center: [-0.814841, 119.875584],
        aliases: &["palu", "plw", "dn/a", "12"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "palembang",
        pref: "13",
        name: "Kota Palembang",
        operator: "Trans Musi & Feeder LRT",
        short_code: "BG",
        center: [-2.964593, 104.742944],
        aliases: &["palembang", "plg", "bg", "13"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "medan",
        pref: "3502",
        name: "Kota Medan",
        operator: "Trans Medan WB",
        short_code: "MDN",
        center: [3.642671, 98.682589],
        aliases: &["medan", "mdn", "3502"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "bali",
        pref: "15",
        name: "Bali",
        operator: "Trans Metro Dewata",
        short_code: "BAL",
        center: [-8.657325, 115.220325],
        aliases: &["bali", "dewata", "denpasar", "15"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "banyumas",
        pref: "59",
        name: "Kab. Banyumas",
        operator: "Trans Banyumas",
        short_code: "BMS",
        center: [-7.428331, 109.236722],
        aliases: &["banyumas", "purwokerto", "bms", "59"],
        source: CitySource::TemanBus { bts_id: "3" },
    },
    CityMeta {
        slug: "solo",
        pref: "60",
        name: "Kota Surakarta",
        operator: "Batik Solo Trans",
        short_code: "SLO",
        center: [-7.562046, 110.812096],
        aliases: &["solo", "surakarta", "bst", "slo", "soc", "60"],
        source: CitySource::TemanBus { bts_id: "8" },
    },
    CityMeta {
        slug: "banjarbakula",
        pref: "61",
        name: "Kota Banjarmasin",
        operator: "Trans Banjarbakula",
        short_code: "DA",
        center: [-3.426123, 114.71136],
        aliases: &["banjarbakula", "trans-banjarbakula", "bkl", "da", "kalsel", "61"],
        source: CitySource::TemanBus { bts_id: "27" },
    },
    CityMeta {
        slug: "bandung",
        pref: "63",
        name: "Kota Bandung",
        operator: "Metro Jabar Trans",
        short_code: "BDO",
        center: [-6.925593, 107.607578],
        aliases: &["bandung", "mjt", "bdo", "63"],
        source: CitySource::TemanBus { bts_id: "26" },
    },
    CityMeta {
        slug: "trans-musi",
        pref: "64",
        name: "Kota Palembang",
        operator: "Trans Musi",
        short_code: "MSI",
        center: [-2.97031, 104.733857],
        aliases: &["trans-musi", "musi", "palembang-bts", "msi", "64"],
        source: CitySource::TemanBus { bts_id: "44" },
    },
    CityMeta {
        slug: "balikpapan",
        pref: "71",
        name: "Kota Balikpapan",
        operator: "Balikpapan City Trans",
        short_code: "BPN",
        center: [-1.253674, 116.85239],
        aliases: &["balikpapan", "bct", "bpn", "71"],
        source: CitySource::TemanBus { bts_id: "29" },
    },
    CityMeta {
        slug: "manado",
        pref: "100",
        name: "Kota Manado",
        operator: "Trans Manado",
        short_code: "DB",
        center: [1.488675, 124.860216],
        aliases: &["manado", "mdc", "db", "100"],
        source: CitySource::TemanBus { bts_id: "59" },
    },
    CityMeta {
        slug: "makassar",
        pref: "23",
        name: "Kota Makassar",
        operator: "Trans Sulsel",
        short_code: "MKS",
        center: [-5.1477, 119.4327],
        aliases: &["makassar", "mks", "sulsel", "mamminasata", "dd", "23"],
        source: CitySource::Brt,
    },
    CityMeta {
        slug: "bogor",
        pref: "68",
        name: "Kota Bogor",
        operator: "BisKita Trans Pakuan",
        short_code: "BOO/F",
        center: [-6.597147, 106.806039],
        aliases: &["bogor", "biskita", "pakuan", "bgr", "boo", "boo/f", "68"],
        source: CitySource::Bogor,
    },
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

fn temanbus_unavailable(rate: RateDecision) -> Response {
    public_json(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "ok": false,
            "error": "temanbus upstream not configured",
        }),
        "no-store",
        rate,
    )
}

async fn fetch_temanbus_routes(
    state: Arc<AppState>,
    bts_id: &'static str,
    pref: &'static str,
    rate: RateDecision,
) -> Result<Value, Box<Response>> {
    if state.temanbus.is_none() {
        return Err(Box::new(temanbus_unavailable(rate)));
    }
    let bts_owned = bts_id.to_string();
    let pref_owned = pref.to_string();
    cached_json_value(
        state,
        format!("raw:tb:routes:{pref}"),
        move |st| async move {
            let client = st
                .temanbus
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("temanbus disabled"))?;
            client.fetch_routes(&bts_owned, &pref_owned).await
        },
    )
    .await
    .map_err(|status| {
        Box::new(public_json(
            status,
            json!({ "ok": false, "error": "upstream unavailable" }),
            "no-store",
            rate,
        ))
    })
}

async fn fetch_temanbus_stops(
    state: Arc<AppState>,
    bts_id: &'static str,
    pref: &'static str,
    rate: RateDecision,
) -> Result<Value, Box<Response>> {
    if state.temanbus.is_none() {
        return Err(Box::new(temanbus_unavailable(rate)));
    }
    let bts_owned = bts_id.to_string();
    let pref_owned = pref.to_string();
    cached_json_value(
        state,
        format!("raw:tb:stops:{pref}"),
        move |st| async move {
            let client = st
                .temanbus
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("temanbus disabled"))?;
            client.fetch_stops(&bts_owned, &pref_owned).await
        },
    )
    .await
    .map_err(|status| {
        Box::new(public_json(
            status,
            json!({ "ok": false, "error": "upstream unavailable" }),
            "no-store",
            rate,
        ))
    })
}

async fn fetch_bogor_routes(state: Arc<AppState>, rate: RateDecision) -> Result<Value, Box<Response>> {
    if state.bogor.is_none() {
        return Err(Box::new(temanbus_unavailable(rate)));
    }
    cached_json_value(state, "raw:bg:routes".into(), move |st| async move {
        let client = st
            .bogor
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("bogor disabled"))?;
        client.fetch_routes().await
    })
    .await
    .map_err(|status| {
        Box::new(public_json(
            status,
            json!({ "ok": false, "error": "upstream unavailable" }),
            "no-store",
            rate,
        ))
    })
}

async fn fetch_bogor_stops(state: Arc<AppState>, rate: RateDecision) -> Result<Value, Box<Response>> {
    if state.bogor.is_none() {
        return Err(Box::new(temanbus_unavailable(rate)));
    }
    cached_json_value(state, "raw:bg:stops".into(), move |st| async move {
        let client = st
            .bogor
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("bogor disabled"))?;
        client.fetch_stops().await
    })
    .await
    .map_err(|status| {
        Box::new(public_json(
            status,
            json!({ "ok": false, "error": "upstream unavailable" }),
            "no-store",
            rate,
        ))
    })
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
            "temanbus_connected": state.temanbus_health.as_ref().map(|h| h.is_connected()),
            "jakarta_connected": state.jakarta_health.as_ref().map(|h| h.is_connected()),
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
            json!({
                "id": c.slug,
                "pref": c.pref,
                "name": c.name,
                "operator": c.operator,
                "short_code": c.short_code,
                "source": c.source.source_name(),
                "center": c.center,
                "live_buses": counts.get(c.pref).copied().unwrap_or(0),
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

fn corridor_matches_query(
    needle: &str,
    code: &str,
    name: &str,
    via: Option<&str>,
    origin: &str,
    toward: &str,
) -> bool {
    code.to_ascii_lowercase().contains(needle)
        || name.to_ascii_lowercase().contains(needle)
        || via.is_some_and(|v| v.to_ascii_lowercase().contains(needle))
        || origin.to_ascii_lowercase().contains(needle)
        || toward.to_ascii_lowercase().contains(needle)
}

struct TemanBusCorridorAcc {
    id: Value,
    code: String,
    name: String,
    origin: String,
    toward: String,
    operating_hours: Option<String>,
    color: Option<String>,
    polyline_a: Option<String>,
    polyline_b: Option<String>,
}

fn group_temanbus_corridors(
    rows: &[Value],
    bus_counts: &HashMap<String, usize>,
    query: Option<&str>,
) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, TemanBusCorridorAcc> = HashMap::new();
    for row in rows {
        let code = corridor_str(row, &["kor", "kode", "corridor", "route_code"]);
        if code.is_empty() {
            continue;
        }
        let key = norm_code(&code);
        let pts = opt_str(row.get("points"));
        if let Some(acc) = grouped.get_mut(&key) {
            if acc.polyline_b.is_none() {
                acc.polyline_b = pts;
            }
            continue;
        }
        let name = corridor_str(row, &["route", "route_name"]);
        let origin = corridor_str(row, &["origin"]);
        let toward = corridor_str(row, &["toward"]);
        let id = match row.get("route_id") {
            Some(v) if !val_id(Some(v)).as_str().unwrap_or("").is_empty() => val_id(Some(v)),
            _ => val_id(row.get("id")),
        };
        grouped.insert(
            key.clone(),
            TemanBusCorridorAcc {
                id,
                code,
                name,
                origin,
                toward,
                operating_hours: opt_str(row.get("jam_ops")).or_else(|| opt_str(row.get("jam_operasional"))),
                color: opt_str(row.get("color")),
                polyline_a: pts,
                polyline_b: None,
            },
        );
        order.push(key);
    }

    let mut data = Vec::new();
    for key in order {
        let Some(acc) = grouped.get(&key) else {
            continue;
        };
        if let Some(needle) = query {
            if !corridor_matches_query(needle, &acc.code, &acc.name, None, &acc.origin, &acc.toward) {
                continue;
            }
        }
        let active_buses = bus_counts.get(&key).copied().unwrap_or(0);
        data.push(json!({
            "id": acc.id,
            "code": acc.code,
            "name": if acc.name.is_empty() { Value::String(acc.code.clone()) } else { Value::String(acc.name.clone()) },
            "via": Value::Null,
            "origin": if acc.origin.is_empty() { Value::Null } else { Value::String(acc.origin.clone()) },
            "toward": if acc.toward.is_empty() { Value::Null } else { Value::String(acc.toward.clone()) },
            "operating_hours": acc.operating_hours,
            "color": acc.color,
            "polyline_a": acc.polyline_a,
            "polyline_b": acc.polyline_b,
            "active_buses": active_buses,
        }));
    }
    data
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

    let data = match city.source {
        CitySource::TemanBus { bts_id } => {
            let payload = match fetch_temanbus_routes(state.clone(), bts_id, city.pref, rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            };
            let rows = payload
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            group_temanbus_corridors(&rows, &bus_counts, query.as_deref())
        }
        CitySource::Bogor => {
            let payload = match fetch_bogor_routes(state.clone(), rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            };
            let rows = payload
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            group_temanbus_corridors(&rows, &bus_counts, query.as_deref())
        }
        CitySource::Transjakarta => {
            let Some(client) = state.jakarta.as_ref() else {
                return temanbus_unavailable(rate);
            };
            let (routes, _, _) = client.network_data().await;
            let mut list = Vec::new();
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
                list.push(json!({
                    "id": code,
                    "code": code,
                    "name": if name.is_empty() { Value::String(code.clone()) } else { Value::String(name) },
                    "category": category,
                    "color": opt_str(r.get("color")),
                    "active_buses": active_buses,
                }));
            }
            list
        }
        CitySource::Brt => {
            let pref = city.pref.to_string();
            let payload = match cached_json_value(
                state.clone(),
                format!("raw:getCorridor:{pref}"),
                move |st| async move { fetch_with_pref(&st, "getCorridor", &pref).await },
            )
            .await
            {
                Ok(v) => v,
                Err(status) => {
                    return public_json(
                        status,
                        json!({ "ok": false, "error": "upstream unavailable" }),
                        "no-store",
                        rate,
                    );
                }
            };
            let rows = payload
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut list = Vec::new();
            for row in &rows {
                let code = corridor_str(row, &["kor", "kode", "corridor", "route_code"]);
                if code.is_empty() || merged_corridor_target(city.pref, &code).is_some() {
                    continue;
                }
                let name = corridor_str(row, &["route_name"]);
                let via = opt_str(row.get("via"));
                let origin = corridor_str(row, &["origin"]);
                let toward = corridor_str(row, &["toward"]);
                if let Some(needle) = &query {
                    if !corridor_matches_query(needle, &code, &name, via.as_deref(), &origin, &toward) {
                        continue;
                    }
                }
                let active_buses = bus_counts.get(&norm_code(&code)).copied().unwrap_or(0);
                list.push(json!({
                    "id": val_id(row.get("id")),
                    "code": code,
                    "name": if name.is_empty() { Value::String(code.clone()) } else { Value::String(name) },
                    "via": via,
                    "origin": if origin.is_empty() { Value::Null } else { Value::String(origin) },
                    "toward": if toward.is_empty() { Value::Null } else { Value::String(toward) },
                    "operating_hours": opt_str(row.get("jam_operasional")),
                    "color": opt_str(row.get("color")),
                    "polyline_a": opt_str(row.get("points_a")),
                    "polyline_b": opt_str(row.get("points_b")),
                    "active_buses": active_buses,
                }));
            }
            list
        }
    };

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
    let payload = match city.source {
        CitySource::TemanBus { bts_id } => {
            match fetch_temanbus_stops(state.clone(), bts_id, city.pref, rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            }
        }
        CitySource::Bogor => {
            match fetch_bogor_stops(state.clone(), rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            }
        }
        CitySource::Transjakarta => {
            let Some(client) = state.jakarta.as_ref() else {
                return temanbus_unavailable(rate);
            };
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
            return public_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "city": city.slug,
                    "count": data.len(),
                    "data": data,
                }),
                "public, max-age=60",
                rate,
            );
        }
        CitySource::Brt => {
            let pref = city.pref.to_string();
            match cached_json_value(
                state.clone(),
                format!("raw:getRoutes:{pref}"),
                move |st| async move { fetch_with_pref(&st, "getRoutes", &pref).await },
            )
            .await
            {
                Ok(v) => v,
                Err(status) => {
                    return public_json(
                        status,
                        json!({ "ok": false, "error": "upstream unavailable" }),
                        "no-store",
                        rate,
                    );
                }
            }
        }
    };
    let rows = payload
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut data = Vec::new();
    for row in &rows {
        let Some(stop) = normalize_stop_json(row, city.pref, None) else {
            continue;
        };
        if let Some(target) = &filter_corridor {
            let serves = stop["corridors"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|c| norm_code(c.as_str().unwrap_or("")) == *target))
                || stop["primary_corridor"]
                    .as_str()
                    .is_some_and(|c| norm_code(c) == *target);
            if !serves {
                continue;
            }
        }
        if let Some(needle) = &query {
            let name = stop["name"].as_str().unwrap_or("").to_ascii_lowercase();
            let id = stop["id"].as_str().unwrap_or("").to_ascii_lowercase();
            if !name.contains(needle) && !id.contains(needle) {
                continue;
            }
        }
        data.push(stop);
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
    if matches!(city.source, CitySource::TemanBus { .. }) && state.temanbus.is_none() {
        return temanbus_unavailable(rate);
    }
    if matches!(city.source, CitySource::Bogor) && state.bogor.is_none() {
        return temanbus_unavailable(rate);
    }
    if matches!(city.source, CitySource::Transjakarta) && state.jakarta.is_none() {
        return temanbus_unavailable(rate);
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
    let target_norm = norm_code(code_trim);

    if matches!(city.source, CitySource::Transjakarta) {
        let Some(client) = state.jakarta.as_ref() else {
            return temanbus_unavailable(rate);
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
        return public_json(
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
        );
    }
    if matches!(city.source, CitySource::TemanBus { .. } | CitySource::Bogor) {
        let routes_payload = match city.source {
            CitySource::TemanBus { bts_id } => {
                match fetch_temanbus_routes(state.clone(), bts_id, city.pref, rate).await {
                    Ok(v) => v,
                    Err(resp) => return *resp,
                }
            }
            CitySource::Bogor => match fetch_bogor_routes(state.clone(), rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            },
            CitySource::Brt | CitySource::Transjakarta => unreachable!(),
        };
        let route_rows = routes_payload
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let legs: Vec<&Value> = route_rows
            .iter()
            .filter(|row| {
                let code = corridor_str(row, &["kor", "kode", "corridor", "route_code"]);
                norm_code(&code) == target_norm
            })
            .collect();
        if legs.is_empty() {
            return public_json(
                StatusCode::NOT_FOUND,
                json!({ "ok": false, "error": "corridor not found" }),
                "no-store",
                rate,
            );
        }
        let canonical_code = corridor_str(legs[0], &["kor", "kode", "corridor", "route_code"]);
        let leg = if dir == "a" { legs.first().copied() } else { legs.get(1).copied() };
        let Some(leg_row) = leg else {
            return public_json(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "city": city.slug,
                    "corridor": canonical_code,
                    "direction": dir,
                    "origin": Value::Null,
                    "toward": Value::Null,
                    "count": 0,
                    "data": [],
                }),
                "public, max-age=60",
                rate,
            );
        };
        let origin = corridor_str(leg_row, &["origin"]);
        let toward = corridor_str(leg_row, &["toward"]);
        let fleet_route_id = val_id(leg_row.get("id"));
        let stops_payload = match city.source {
            CitySource::TemanBus { bts_id } => {
                match fetch_temanbus_stops(state.clone(), bts_id, city.pref, rate).await {
                    Ok(v) => v,
                    Err(resp) => return *resp,
                }
            }
            CitySource::Bogor => match fetch_bogor_stops(state.clone(), rate).await {
                Ok(v) => v,
                Err(resp) => return *resp,
            },
            CitySource::Brt | CitySource::Transjakarta => unreachable!(),
        };
        let stop_rows = stops_payload
            .get("data")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut data = Vec::new();
        for row in &stop_rows {
            if val_id(row.get("fleet_route_id")) != fleet_route_id {
                continue;
            }
            let pos = data.len() + 1;
            if let Some(stop) = normalize_stop_json(row, city.pref, Some(pos)) {
                data.push(stop);
            }
        }
        return public_json(
            StatusCode::OK,
            json!({
                "ok": true,
                "city": city.slug,
                "corridor": canonical_code,
                "direction": dir,
                "origin": if origin.is_empty() { Value::Null } else { Value::String(origin) },
                "toward": if toward.is_empty() { Value::Null } else { Value::String(toward) },
                "count": data.len(),
                "data": data,
            }),
            "public, max-age=60",
            rate,
        );
    }

    let pref = city.pref.to_string();
    let corridors_payload = match cached_json_value(
        state.clone(),
        format!("raw:getCorridor:{pref}"),
        move |st| async move { fetch_with_pref(&st, "getCorridor", &pref).await },
    )
    .await
    {
        Ok(v) => v,
        Err(status) => {
            return public_json(
                status,
                json!({ "ok": false, "error": "upstream unavailable" }),
                "no-store",
                rate,
            );
        }
    };
    let corridors = corridors_payload
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let found = corridors.iter().find(|row| {
        let code = corridor_str(row, &["kor", "kode", "corridor", "route_code"]);
        norm_code(&code) == target_norm
    });
    let Some(corridor_row) = found else {
        return public_json(
            StatusCode::NOT_FOUND,
            json!({ "ok": false, "error": "corridor not found" }),
            "no-store",
            rate,
        );
    };
    let canonical_code = corridor_str(corridor_row, &["kor", "kode", "corridor", "route_code"]);
    let raw_origin_exact = corridor_row
        .get("origin")
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw_toward_exact = corridor_row
        .get("toward")
        .and_then(Value::as_str)
        .unwrap_or("");
    if raw_origin_exact.trim().is_empty() || raw_toward_exact.trim().is_empty() {
        return public_json(
            StatusCode::OK,
            json!({
                "ok": true,
                "city": city.slug,
                "corridor": canonical_code,
                "direction": dir,
                "origin": Value::Null,
                "toward": Value::Null,
                "count": 0,
                "data": [],
            }),
            "public, max-age=60",
            rate,
        );
    }
    let (up_origin, up_toward) = if dir == "a" {
        (raw_origin_exact.to_string(), raw_toward_exact.to_string())
    } else {
        (raw_toward_exact.to_string(), raw_origin_exact.to_string())
    };
    let pref_clone = city.pref.to_string();
    let leg_key = format!("raw:route-corridor:{pref_clone}:{canonical_code}:{up_origin}:{up_toward}");
    let query_obj = RouteCorridorQuery {
        pref: Some(pref_clone.clone()),
        kor: canonical_code.clone(),
        origin: up_origin.clone(),
        toward: up_toward.clone(),
    };
    let origin = up_origin.trim().to_string();
    let toward = up_toward.trim().to_string();
    let stops_payload = match cached_json_value(state.clone(), leg_key, move |st| async move {
        fetch_route_corridor_raw(&st, &query_obj, &pref_clone).await
    })
    .await
    {
        Ok(v) => v,
        Err(status) => {
            return public_json(
                status,
                json!({ "ok": false, "error": "upstream unavailable" }),
                "no-store",
                rate,
            );
        }
    };
    let rows = stops_payload
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut data = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        if let Some(stop) = normalize_stop_json(row, city.pref, Some(idx + 1)) {
            data.push(stop);
        }
    }
    public_json(
        StatusCode::OK,
        json!({
            "ok": true,
            "city": city.slug,
            "corridor": canonical_code,
            "direction": dir,
            "origin": origin,
            "toward": toward,
            "count": data.len(),
            "data": data,
        }),
        "public, max-age=60",
        rate,
    )
}

fn corridor_str(row: &Value, keys: &[&str]) -> String {
    for k in keys {
        if let Some(val) = row.get(*k) {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                if !t.is_empty() {
                    return t.to_string();
                }
            } else if let Some(n) = val.as_i64() {
                return n.to_string();
            }
        }
    }
    String::new()
}

fn opt_str(val: Option<&Value>) -> Option<String> {
    let s = val?.as_str()?.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

fn val_id(val: Option<&Value>) -> Value {
    match val {
        Some(Value::String(s)) => Value::String(s.trim().to_string()),
        Some(Value::Number(n)) => Value::String(n.to_string()),
        _ => Value::String(String::new()),
    }
}

fn parse_f64_field(val: Option<&Value>) -> Option<f64> {
    match val? {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn normalize_stop_json(row: &Value, pref: &str, order: Option<usize>) -> Option<Value> {
    let lat = parse_f64_field(row.get("sh_lat"))?;
    let lng = parse_f64_field(row.get("sh_lng"))?;
    if lat == 0.0 && lng == 0.0 {
        return None;
    }
    let primary_raw = corridor_str(row, &["kor"]);
    let primary = if merged_corridor_target(pref, &primary_raw).is_some() {
        String::new()
    } else {
        primary_raw.to_uppercase()
    };
    let in_kor = corridor_str(row, &["in_koridor", "kor"]);
    let mut corridors = Vec::new();
    for piece in in_kor.split('|') {
        let code = piece.trim().to_uppercase();
        if code.is_empty() || merged_corridor_target(pref, &code).is_some() {
            continue;
        }
        if !corridors.contains(&code) {
            corridors.push(code);
        }
    }
    if corridors.is_empty() && !primary.is_empty() {
        corridors.push(primary.clone());
    }
    let id = match row.get("sh_id") {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let name = corridor_str(row, &["sh_name"]);
    let toward = opt_str(row.get("toward"));
    let primary_val = if primary.is_empty() {
        corridors
            .first()
            .cloned()
            .map(Value::String)
            .unwrap_or(Value::Null)
    } else {
        Value::String(primary)
    };
    let mut obj = serde_json::Map::new();
    if let Some(pos) = order {
        obj.insert("order".into(), json!(pos));
    }
    obj.insert("id".into(), Value::String(id));
    obj.insert("name".into(), Value::String(name));
    obj.insert("lat".into(), json!(lat));
    obj.insert("lng".into(), json!(lng));
    obj.insert("primary_corridor".into(), primary_val);
    obj.insert("corridors".into(), json!(corridors));
    obj.insert("toward".into(), json!(toward));
    Some(Value::Object(obj))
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
        group_temanbus_corridors, normalize_bus_json, resolve_city, CitySource,
        PublicRateLimiter, PARKED_AFTER_S, PUBLIC_RATE_LIMIT,
    };
    use crate::socket_bridge::Bus;
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::time::Instant;

    #[test]
    fn resolves_city_slugs_and_rejects_unknown() {
        assert_eq!(resolve_city("surabaya").unwrap().pref, "3501");
        assert_eq!(resolve_city("sby").unwrap().pref, "3501");
        assert_eq!(resolve_city("3501").unwrap().slug, "surabaya");
        assert_eq!(resolve_city("yogyakarta").unwrap().pref, "1");
        assert_eq!(resolve_city("jogja").unwrap().pref, "1");
        assert_eq!(resolve_city("yk").unwrap().pref, "1");
        assert_eq!(resolve_city("semarang").unwrap().pref, "0");
        assert_eq!(resolve_city("0").unwrap().slug, "semarang");
        assert_eq!(resolve_city("jatim").unwrap().pref, "5");
        assert_eq!(resolve_city("bali").unwrap().pref, "15");
        assert_eq!(resolve_city("medan").unwrap().pref, "3502");
        assert_eq!(resolve_city("banjarmasin").unwrap().pref, "7");
        assert!(matches!(resolve_city("banjarmasin").unwrap().source, CitySource::Brt));
        assert_eq!(resolve_city("palembang").unwrap().pref, "13");
        assert!(matches!(resolve_city("palembang").unwrap().source, CitySource::Brt));

        assert_eq!(resolve_city("banyumas").unwrap().pref, "59");
        assert_eq!(resolve_city("purwokerto").unwrap().slug, "banyumas");
        assert_eq!(resolve_city("solo").unwrap().pref, "60");
        assert_eq!(resolve_city("banjarbakula").unwrap().pref, "61");
        assert_eq!(resolve_city("bandung").unwrap().pref, "63");
        assert_eq!(resolve_city("trans-musi").unwrap().pref, "64");
        assert_eq!(resolve_city("balikpapan").unwrap().pref, "71");
        assert_eq!(resolve_city("manado").unwrap().pref, "100");
        assert!(matches!(
            resolve_city("bandung").unwrap().source,
            CitySource::TemanBus { bts_id: "26" }
        ));
        assert_eq!(resolve_city("jakarta").unwrap().pref, "3101");
        assert!(matches!(
            resolve_city("dki-jakarta").unwrap().source,
            CitySource::Transjakarta
        ));
        assert!(resolve_city("jayapura").is_none());
    }

    #[test]
    fn groups_temanbus_route_legs_and_filters_query() {
        let rows: Vec<Value> = vec![
            json!({
                "id": "1795",
                "route_id": "542",
                "kor": "K1BM",
                "color": "#3b79be",
                "points": "polyA",
                "route": "Terminal Pasar PON - Terminal Ajibarang",
                "origin": "TERMINAL PASAR PON",
                "toward": "TERMINAL AJIBARANG",
                "jam_ops": "04:30 - 20:30"
            }),
            json!({
                "id": "1796",
                "route_id": "542",
                "kor": "K1BM",
                "color": "#3b79be",
                "points": "polyB",
                "route": "Terminal Pasar PON - Terminal Ajibarang",
                "origin": "TERMINAL AJIBARANG",
                "toward": "TERMINAL PASAR PON",
                "jam_ops": "04:30 - 20:30"
            }),
            json!({
                "id": "1803",
                "route_id": "543",
                "kor": "K2BM",
                "color": "#ef302d",
                "points": "poly2",
                "route": "Notog - Baturraden",
                "origin": "TERMINAL NOTOG",
                "toward": "TERMINAL BATURRADEN",
                "jam_ops": "05:00 - 20:00"
            }),
        ];
        let mut counts = HashMap::new();
        counts.insert("K1BM".to_string(), 7);
        let all = group_temanbus_corridors(&rows, &counts, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["code"], "K1BM");
        assert_eq!(all[0]["polyline_a"], "polyA");
        assert_eq!(all[0]["polyline_b"], "polyB");
        assert_eq!(all[0]["active_buses"], 7);
        assert_eq!(all[1]["code"], "K2BM");
        assert_eq!(all[1]["polyline_b"], Value::Null);

        let filtered = group_temanbus_corridors(&rows, &counts, Some("ajibarang"));
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0]["code"], "K1BM");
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
