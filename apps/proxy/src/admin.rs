use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, RwLock};

static NEXT_CUSTOM_STOP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MenuLink {
    pub enabled: bool,
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CityPopup {
    pub enabled: bool,
    pub title: String,
    pub text: String,
    pub image_url: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AdminData {
    pub cities: HashMap<String, CityOverrides>,
    pub menu_links: Vec<MenuLink>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CityOverrides {
    pub added_corridors: Vec<CustomCorridor>,
    pub removed_corridors: Vec<String>,
    pub corridor_order: Vec<String>,
    pub corridor_groups: Vec<String>,
    pub leg_stop_orders: HashMap<String, Vec<String>>,
    pub corridor_termini: HashMap<String, Vec<String>>,
    pub bold_stops: Vec<String>,
    pub added_stops: Vec<CustomStop>,
    pub removed_stops: Vec<String>,
    pub added_buses: Vec<CustomBus>,
    pub welcome_popup: Option<CityPopup>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomCorridor {
    pub id: String,
    pub kor: String,
    #[serde(default)]
    pub source_kor: Option<String>,
    pub route_name: String,
    #[serde(default)]
    pub via: Option<String>,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub toward: String,
    #[serde(default)]
    pub jam_operasional: Option<String>,
    #[serde(default = "default_corridor_color")]
    pub color: String,
    pub pref: String,
    #[serde(default)]
    pub points_a: Option<String>,
    #[serde(default)]
    pub points_b: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomStop {
    #[serde(default)]
    pub sh_id: String,
    pub sh_name: String,
    pub sh_lat: f64,
    pub sh_lng: f64,
    #[serde(default)]
    pub kor: String,
    #[serde(default)]
    pub in_koridor: String,
    #[serde(default)]
    pub color_koridor: String,
    #[serde(default = "default_stop_color")]
    pub color: String,
    #[serde(default)]
    pub toward: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CustomBus {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub plate: Option<String>,
    pub corridor: String,
    #[serde(default)]
    pub toward: Option<String>,
    pub lat: f64,
    pub lng: f64,
    #[serde(default)]
    pub heading: Option<f64>,
    #[serde(default)]
    pub speed: Option<f64>,
    #[serde(default)]
    pub passengers: Option<u32>,
}

fn default_corridor_color() -> String {
    "#0284c7".to_string()
}

fn default_stop_color() -> String {
    "#64748b".to_string()
}

#[derive(Clone)]
pub struct GistConfig {
    http: reqwest::Client,
    id: String,
    token: String,
    file: String,
}

#[derive(Debug, PartialEq, Eq)]
enum GistContent {
    Inline(String),
    RawUrl(String),
}

fn extract_gist_content(payload: &Value, file: &str) -> Option<GistContent> {
    let entry = payload.get("files")?.get(file)?;
    let truncated = entry
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if truncated {
        if let Some(url) = entry
            .get("raw_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(GistContent::RawUrl(url.to_string()));
        }
    }
    let content = entry
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(GistContent::Inline(content))
}

impl GistConfig {
    pub fn from_env(http: reqwest::Client) -> Option<Self> {
        let id = std::env::var("ADMIN_GIST_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let token = std::env::var("ADMIN_GIST_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let file = std::env::var("ADMIN_GIST_FILE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "admin_overrides.json".to_string());
        Some(Self {
            http,
            id,
            token,
            file,
        })
    }

    async fn load(&self) -> anyhow::Result<Option<AdminData>> {
        let resp = self
            .http
            .get(format!("https://api.github.com/gists/{}", self.id))
            .bearer_auth(&self.token)
            .header("User-Agent", "manabus-proxy")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("GitHub Gist fetch failed with status {status}");
        }
        let payload = resp.json::<Value>().await?;
        let raw = match extract_gist_content(&payload, &self.file) {
            None => return Ok(None),
            Some(GistContent::Inline(text)) => text,
            Some(GistContent::RawUrl(url)) => {
                if !url.starts_with("https://gist.githubusercontent.com/") {
                    anyhow::bail!("GitHub Gist raw URL had unexpected origin");
                }
                let mut raw_resp = self
                    .http
                    .get(&url)
                    .header("User-Agent", "manabus-proxy")
                    .send()
                    .await?;
                let raw_status = raw_resp.status();
                if !raw_status.is_success() {
                    anyhow::bail!("GitHub Gist raw download failed with status {raw_status}");
                }
                const MAX_GIST_BYTES: usize = 16 * 1024 * 1024;
                if let Some(len) = raw_resp.content_length() {
                    if len > MAX_GIST_BYTES as u64 {
                        anyhow::bail!("GitHub Gist raw payload exceeded 16 MiB limit");
                    }
                }
                let mut raw_bytes = Vec::new();
                while let Some(chunk) = raw_resp.chunk().await? {
                    if raw_bytes.len().saturating_add(chunk.len()) > MAX_GIST_BYTES {
                        anyhow::bail!("GitHub Gist raw payload exceeded 16 MiB limit");
                    }
                    raw_bytes.extend_from_slice(&chunk);
                }
                String::from_utf8(raw_bytes)?
            }
        };
        if raw.trim().is_empty() {
            return Ok(Some(AdminData::default()));
        }
        let parsed = serde_json::from_str::<AdminData>(&raw)?;
        Ok(Some(parsed))
    }

    async fn save(&self, body: &str) -> anyhow::Result<()> {
        let mut files = Map::new();
        let mut file_obj = Map::new();
        file_obj.insert("content".into(), Value::String(body.to_string()));
        files.insert(self.file.clone(), Value::Object(file_obj));
        let payload = serde_json::json!({ "files": Value::Object(files) });
        let resp = self
            .http
            .patch(format!("https://api.github.com/gists/{}", self.id))
            .bearer_auth(&self.token)
            .header("User-Agent", "manabus-proxy")
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .json(&payload)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("GitHub Gist save failed with status {status}");
        }
        Ok(())
    }
}

pub struct AdminStore {
    path: PathBuf,
    gist: Option<GistConfig>,
    data: RwLock<AdminData>,
    save_lock: Mutex<()>,
}

impl AdminStore {
    #[cfg(test)]
    pub async fn load(path: PathBuf) -> Self {
        Self::load_with_gist(path, None).await
    }

    pub async fn load_with_gist(path: PathBuf, gist: Option<GistConfig>) -> Self {
        if let Some(ref cfg) = gist {
            match cfg.load().await {
                Ok(Some(remote)) => {
                    let _ = Self::persist_local(&path, &remote).await;
                    tracing::info!(file = %cfg.file, "loaded admin overrides from GitHub Gist");
                    return Self {
                        path,
                        gist,
                        data: RwLock::new(remote),
                        save_lock: Mutex::new(()),
                    };
                }
                Ok(None) => {
                    tracing::warn!(
                        file = %cfg.file,
                        "file missing in GitHub Gist, falling back to local file"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        "failed to load admin overrides from GitHub Gist, falling back to local file: {e:#}"
                    );
                }
            }
        }
        let parsed = match tokio::fs::read_to_string(&path).await {
            Ok(raw) => serde_json::from_str::<AdminData>(&raw).unwrap_or_default(),
            Err(_) => AdminData::default(),
        };
        Self {
            path,
            gist,
            data: RwLock::new(parsed),
            save_lock: Mutex::new(()),
        }
    }

    pub async fn snapshot(&self) -> AdminData {
        self.data.read().await.clone()
    }

    pub async fn city_overrides(&self, pref: &str) -> CityOverrides {
        let guard = self.data.read().await;
        guard.cities.get(pref).cloned().unwrap_or_default()
    }

    async fn persist_local_str(path: &PathBuf, body: &str) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let tmp = PathBuf::from(format!("{}.tmp", path.display()));
        tokio::fs::write(&tmp, body.as_bytes()).await?;
        tokio::fs::rename(&tmp, path).await?;
        Ok(())
    }

    async fn persist_local(path: &PathBuf, data: &AdminData) -> anyhow::Result<String> {
        let body = serde_json::to_string_pretty(data)?;
        Self::persist_local_str(path, &body).await?;
        Ok(body)
    }

    async fn mutate_and_persist<T, F>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(&mut AdminData) -> anyhow::Result<T>,
    {
        let _save_guard = self.save_lock.lock().await;
        let mut candidate = {
            let guard = self.data.read().await;
            guard.clone()
        };
        let result = f(&mut candidate)?;
        let body = serde_json::to_string_pretty(&candidate)?;
        if let Some(gist) = &self.gist {
            gist.save(&body).await?;
        }
        Self::persist_local_str(&self.path, &body).await?;
        {
            let mut guard = self.data.write().await;
            *guard = candidate;
        }
        Ok(result)
    }

    pub async fn upsert_corridor(
        &self,
        pref: &str,
        mut corridor: CustomCorridor,
    ) -> anyhow::Result<CityOverrides> {
        let kor = corridor.kor.trim().to_uppercase();
        let route_name = corridor.route_name.trim().to_string();
        if kor.is_empty() || route_name.is_empty() {
            anyhow::bail!("kor and route_name are required");
        }
        let key = norm_code(&kor);
        let src_norm = corridor
            .source_kor
            .as_deref()
            .map(norm_code)
            .filter(|s| !s.is_empty());
        corridor.kor = kor.clone();
        corridor.source_kor = corridor
            .source_kor
            .as_deref()
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty());
        corridor.route_name = route_name;
        corridor.via = corridor
            .via
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        corridor.origin = corridor.origin.trim().to_string();
        corridor.toward = corridor.toward.trim().to_string();
        corridor.jam_operasional = corridor
            .jam_operasional
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        corridor.color = normalize_hex_color(&corridor.color, "#0284c7");
        corridor.pref = pref.to_string();
        if corridor.id.trim().is_empty() {
            corridor.id = format!("custom-{pref}-{}", key.to_lowercase());
        }
        corridor.points_a = corridor
            .points_a
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        corridor.points_b = corridor
            .points_b
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        corridor.group = corridor.group.map(|g| g.trim().to_string());

        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            if let Some(ref g) = corridor.group {
                if !g.is_empty()
                    && !is_builtin_group(pref, g)
                    && !city
                        .corridor_groups
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(g))
                {
                    city.corridor_groups.push(g.clone());
                }
            }
            city.removed_corridors
                .retain(|c| norm_code(c) != key && src_norm.as_deref() != Some(norm_code(c).as_str()));
            let existing_pos = city.added_corridors.iter().position(|c| {
                let ck = norm_code(&c.kor);
                let cs = c.source_kor.as_deref().map(norm_code);
                if let Some(src) = &src_norm {
                    cs.as_deref() == Some(src.as_str()) || (cs.is_none() && ck == *src)
                } else {
                    (!corridor.id.is_empty() && c.id == corridor.id)
                        || (cs.is_none() && ck == key)
                }
            });
            if let Some(pos) = existing_pos {
                city.added_corridors[pos] = corridor;
            } else {
                city.added_corridors.push(corridor);
            }
            if let Some(src) = src_norm {
                if src != key {
                    let colliding = city
                        .added_corridors
                        .iter()
                        .filter(|c| norm_code(&c.kor) == key)
                        .count()
                        > 1;
                    if !colliding {
                        for item in &mut city.corridor_order {
                            if norm_code(item) == src {
                                *item = key.clone();
                            }
                        }
                    }
                }
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn set_corridor_order(
        &self,
        pref: &str,
        order: Vec<String>,
    ) -> anyhow::Result<CityOverrides> {
        let mut seen = HashSet::new();
        let mut cleaned = Vec::new();
        for raw in order {
            let key = norm_code(&raw);
            if !key.is_empty() && seen.insert(key.clone()) {
                cleaned.push(key);
            }
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.corridor_order = cleaned;
            Ok(city.clone())
        })
        .await
    }

    pub async fn set_corridor_groups(
        &self,
        pref: &str,
        groups: Vec<String>,
    ) -> anyhow::Result<CityOverrides> {
        let mut cleaned: Vec<String> = Vec::new();
        for raw in groups {
            let name = raw.trim().to_string();
            if name.is_empty()
                || is_builtin_group(pref, &name)
                || cleaned.iter().any(|g| g.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            cleaned.push(name);
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.corridor_groups = cleaned;
            Ok(city.clone())
        })
        .await
    }

    pub async fn set_leg_stop_order(
        &self,
        pref: &str,
        code: &str,
        dir: &str,
        stop_ids: Vec<String>,
    ) -> anyhow::Result<CityOverrides> {
        let code_key = norm_code(code);
        let dir_key = dir.trim().to_ascii_lowercase();
        if code_key.is_empty() || (dir_key != "a" && dir_key != "b") {
            anyhow::bail!("valid corridor code and dir (a/b) are required");
        }
        let cleaned: Vec<String> = stop_ids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let leg_key = format!("{code_key}|{dir_key}");
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            if cleaned.is_empty() {
                city.leg_stop_orders.remove(&leg_key);
            } else {
                city.leg_stop_orders.insert(leg_key, cleaned);
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn set_corridor_termini(
        &self,
        pref: &str,
        code: &str,
        stop_ids: Option<Vec<String>>,
    ) -> anyhow::Result<CityOverrides> {
        let code_key = norm_code(code);
        if code_key.is_empty() {
            anyhow::bail!("valid corridor code is required");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            match stop_ids {
                None => {
                    city.corridor_termini.remove(&code_key);
                }
                Some(ids) => {
                    let mut seen = HashSet::new();
                    let mut cleaned = Vec::with_capacity(ids.len());
                    for raw in ids {
                        let s = raw.trim().to_string();
                        if !s.is_empty() && seen.insert(s.clone()) {
                            cleaned.push(s);
                        }
                    }
                    city.corridor_termini.insert(code_key, cleaned);
                }
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn set_stop_bold(
        &self,
        pref: &str,
        sh_id: &str,
        bold: bool,
    ) -> anyhow::Result<CityOverrides> {
        let id = sh_id.trim().to_string();
        if id.is_empty() {
            anyhow::bail!("sh_id is required");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.bold_stops.retain(|x| x != &id);
            if bold {
                city.bold_stops.push(id);
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn remove_corridor(
        &self,
        pref: &str,
        code: &str,
        hide_upstream: bool,
    ) -> anyhow::Result<CityOverrides> {
        let key = norm_code(code);
        if key.is_empty() {
            anyhow::bail!("code is required");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            let mut orig_source: Option<String> = None;
            let before = city.added_corridors.len();
            let has_source_match = city.added_corridors.iter().any(|c| {
                c.source_kor
                    .as_deref()
                    .map(norm_code)
                    .as_deref()
                    == Some(key.as_str())
            });
            city.added_corridors.retain(|c| {
                let cs = c.source_kor.as_deref().map(norm_code);
                let matches = if has_source_match {
                    cs.as_deref() == Some(key.as_str())
                } else {
                    norm_code(&c.kor) == key
                };
                if matches {
                    if let Some(src) = &c.source_kor {
                        orig_source = Some(norm_code(src));
                    }
                    false
                } else {
                    true
                }
            });
            let removed_custom = city.added_corridors.len() < before;
            let target_hide = orig_source.unwrap_or_else(|| key.clone());
            if (hide_upstream || !removed_custom)
                && !city
                    .removed_corridors
                    .iter()
                    .any(|c| norm_code(c) == target_hide)
            {
                city.removed_corridors.push(target_hide.clone());
            }
            if hide_upstream || !removed_custom {
                city.corridor_order
                    .retain(|c| norm_code(c) != target_hide && (has_source_match || norm_code(c) != key));
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn restore_corridor(
        &self,
        pref: &str,
        code: &str,
    ) -> anyhow::Result<CityOverrides> {
        let key = norm_code(code);
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.removed_corridors.retain(|c| norm_code(c) != key);
            Ok(city.clone())
        })
        .await
    }

    pub async fn upsert_stop(
        &self,
        pref: &str,
        mut stop: CustomStop,
    ) -> anyhow::Result<CityOverrides> {
        let name = stop.sh_name.trim().to_string();
        if name.is_empty() || !stop.sh_lat.is_finite() || !stop.sh_lng.is_finite() {
            anyhow::bail!("valid sh_name, sh_lat, and sh_lng are required");
        }
        if stop.sh_lat.abs() > 90.0 || stop.sh_lng.abs() > 180.0 {
            anyhow::bail!("coordinates out of range");
        }
        stop.sh_name = name;
        let sh_id = stop.sh_id.trim().to_string();
        stop.sh_id = if sh_id.is_empty() {
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let seq = NEXT_CUSTOM_STOP_SEQ.fetch_add(1, Ordering::Relaxed);
            format!("custom-{ms}-{seq}")
        } else {
            sh_id
        };

        let codes: Vec<String> = stop
            .in_koridor
            .split(['|', ','])
            .map(|s| s.trim().to_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        let fallback_kor = stop.kor.trim().to_uppercase();
        let final_codes = if codes.is_empty() && !fallback_kor.is_empty() {
            vec![fallback_kor.clone()]
        } else {
            codes
        };
        if final_codes.is_empty() {
            anyhow::bail!("at least one serving corridor is required");
        }
        stop.kor = if fallback_kor.is_empty() {
            final_codes[0].clone()
        } else {
            fallback_kor
        };
        stop.in_koridor = final_codes.join("|");

        let raw_colors: Vec<String> = stop
            .color_koridor
            .split(['|', ','])
            .map(|s| normalize_hex_color(s, "#64748b"))
            .collect();
        let primary_color = normalize_hex_color(&stop.color, "#64748b");
        let final_colors: Vec<String> = (0..final_codes.len())
            .map(|i| {
                raw_colors
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| primary_color.clone())
            })
            .collect();
        stop.color = primary_color;
        stop.color_koridor = final_colors.join("|");
        stop.toward = stop.toward.trim().to_string();

        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.removed_stops.retain(|id| id != &stop.sh_id);
            if let Some(pos) = city
                .added_stops
                .iter()
                .position(|s| s.sh_id == stop.sh_id)
            {
                city.added_stops[pos] = stop;
            } else {
                city.added_stops.push(stop);
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn remove_stop(
        &self,
        pref: &str,
        id: &str,
        hide_upstream: bool,
    ) -> anyhow::Result<CityOverrides> {
        let target = id.trim().to_string();
        if target.is_empty() {
            anyhow::bail!("stop id is required");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            let before = city.added_stops.len();
            city.added_stops.retain(|s| s.sh_id != target);
            let removed_custom = city.added_stops.len() < before;
            if (hide_upstream || !removed_custom) && !city.removed_stops.iter().any(|s| s == &target) {
                city.removed_stops.push(target);
            }
            Ok(city.clone())
        })
        .await
    }

    pub async fn restore_stop(&self, pref: &str, id: &str) -> anyhow::Result<CityOverrides> {
        let target = id.trim().to_string();
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.removed_stops.retain(|s| s != &target);
            Ok(city.clone())
        })
        .await
    }

    pub async fn upsert_bus(
        &self,
        pref: &str,
        mut bus: CustomBus,
    ) -> anyhow::Result<(CustomBus, CityOverrides)> {
        let name = bus.name.trim().to_string();
        let corridor = bus.corridor.trim().to_uppercase();
        if name.is_empty() || corridor.is_empty() || !bus.lat.is_finite() || !bus.lng.is_finite() {
            anyhow::bail!("valid name, corridor, lat, and lng are required");
        }
        if bus.lat.abs() > 90.0 || bus.lng.abs() > 180.0 {
            anyhow::bail!("coordinates out of range");
        }
        bus.name = name;
        bus.corridor = corridor;
        let id = bus.id.trim().to_string();
        bus.id = if id.is_empty() {
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("fake-{ms}")
        } else {
            id
        };
        bus.plate = bus
            .plate
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        bus.toward = bus
            .toward
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
        bus.heading = bus.heading.filter(|h| h.is_finite()).map(|h| h.rem_euclid(360.0));
        bus.speed = bus.speed.filter(|s| s.is_finite()).map(|s| s.max(0.0));

        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            if let Some(pos) = city.added_buses.iter().position(|b| b.id == bus.id) {
                city.added_buses[pos] = bus.clone();
            } else {
                city.added_buses.push(bus.clone());
            }
            Ok((bus, city.clone()))
        })
        .await
    }

    pub async fn remove_bus(&self, pref: &str, id: &str) -> anyhow::Result<CityOverrides> {
        let target = id.trim().to_string();
        if target.is_empty() {
            anyhow::bail!("bus id is required");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            city.added_buses.retain(|b| b.id != target);
            Ok(city.clone())
        })
        .await
    }

    pub async fn reset_city_scope(
        &self,
        pref: &str,
        scope: &str,
    ) -> anyhow::Result<(CityOverrides, Vec<String>)> {
        let pref_owned = pref.to_string();
        let scope_owned = scope.to_string();
        self.mutate_and_persist(move |data| {
            let city = data.cities.entry(pref_owned).or_default();
            let mut removed_bus_ids = Vec::new();
            match scope_owned.as_str() {
                "routes" => {
                    city.added_corridors.clear();
                    city.removed_corridors.clear();
                    city.corridor_order.clear();
                    city.corridor_groups.clear();
                    city.leg_stop_orders.clear();
                    city.corridor_termini.clear();
                }
                "stops" => {
                    city.added_stops.clear();
                    city.removed_stops.clear();
                    city.bold_stops.clear();
                }
                "buses" => {
                    removed_bus_ids = city.added_buses.iter().map(|b| b.id.clone()).collect();
                    city.added_buses.clear();
                }
                "all" => {
                    city.added_corridors.clear();
                    city.removed_corridors.clear();
                    city.corridor_order.clear();
                    city.corridor_groups.clear();
                    city.leg_stop_orders.clear();
                    city.corridor_termini.clear();
                    city.added_stops.clear();
                    city.removed_stops.clear();
                    city.bold_stops.clear();
                    removed_bus_ids = city.added_buses.iter().map(|b| b.id.clone()).collect();
                    city.added_buses.clear();
                }
                _ => anyhow::bail!("invalid reset scope"),
            }
            Ok((city.clone(), removed_bus_ids))
        })
        .await
    }

    pub async fn menu_links(&self) -> Vec<MenuLink> {
        let guard = self.data.read().await;
        guard.menu_links.clone()
    }

    pub async fn set_menu_links(&self, links: Vec<MenuLink>) -> anyhow::Result<Vec<MenuLink>> {
        let mut out = Vec::with_capacity(links.len());
        for mut item in links {
            item.label = item.label.trim().to_string();
            item.url = item.url.trim().to_string();
            if item.enabled {
                if item.label.is_empty() || item.url.is_empty() {
                    anyhow::bail!("Label dan link wajib diisi untuk tombol yang aktif");
                }
                if !is_safe_redirect_url(&item.url) {
                    anyhow::bail!("Link harus diawali https:// atau path internal /");
                }
            } else if !item.url.is_empty() && !is_safe_redirect_url(&item.url) {
                anyhow::bail!("Link harus diawali https:// atau path internal /");
            }
            out.push(item);
        }
        self.mutate_and_persist(move |data| {
            data.menu_links = out.clone();
            Ok(out)
        })
        .await
    }

    pub async fn city_popup(&self, pref: &str) -> CityPopup {
        let guard = self.data.read().await;
        guard
            .cities
            .get(pref)
            .and_then(|c| c.welcome_popup.clone())
            .unwrap_or_default()
    }

    pub async fn set_city_popup(
        &self,
        pref: &str,
        mut popup: CityPopup,
    ) -> anyhow::Result<CityPopup> {
        popup.title = popup.title.trim().to_string();
        popup.text = popup.text.trim().to_string();
        popup.image_url = popup.image_url.trim().to_string();
        if !popup.image_url.is_empty() {
            if !is_safe_image_url(&popup.image_url) {
                anyhow::bail!("Gambar harus berupa URL https://, path /, atau berkas gambar yang diunggah");
            }
            if popup.image_url.len() > 3_000_000 {
                anyhow::bail!("Ukuran gambar terlalu besar (maksimal 2 MB)");
            }
        }
        if popup.enabled
            && popup.title.is_empty()
            && popup.text.is_empty()
            && popup.image_url.is_empty()
        {
            anyhow::bail!("Isi minimal teks atau gambar untuk mengaktifkan popup");
        }
        let pref_owned = pref.to_string();
        self.mutate_and_persist(move |data| {
            data.cities
                .entry(pref_owned)
                .or_default()
                .welcome_popup = Some(popup.clone());
            Ok(popup)
        })
        .await
    }
}

fn is_safe_internal_path(trimmed: &str) -> bool {
    trimmed.starts_with('/') && !trimmed.starts_with("//") && !trimmed.starts_with("/\\")
}

fn is_safe_https_url(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") && trimmed.len() > "https://".len()
}

fn is_safe_redirect_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    is_safe_https_url(trimmed) || is_safe_internal_path(trimmed)
}

fn is_safe_image_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    for prefix in [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/webp;base64,",
        "data:image/gif;base64,",
    ] {
        if lower.starts_with(prefix) {
            let b64 = &trimmed[prefix.len()..];
            return !b64.is_empty()
                && !b64.chars().any(|c| c.is_whitespace())
                && BASE64_STANDARD.decode(b64).is_ok();
        }
    }
    !trimmed.chars().any(|c| c.is_whitespace())
        && (is_safe_https_url(trimmed) || is_safe_internal_path(trimmed))
}

pub fn norm_code(s: &str) -> String {
    s.trim()
        .to_uppercase()
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect()
}

fn normalize_hex_color(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        format!("#{}", hex.to_lowercase())
    } else {
        fallback.to_string()
    }
}

pub fn verify_secret(expected: &Option<String>, provided: &str) -> bool {
    let Some(exp) = expected.as_deref() else {
        return false;
    };
    let a = exp.as_bytes();
    let b = provided.as_bytes();
    if a.is_empty() {
        return false;
    }
    let max_len = a.len().max(b.len());
    let mut diff: usize = a.len() ^ b.len();
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn value_string(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn is_builtin_group(pref: &str, name: &str) -> bool {
    match pref {
        "5" => {
            name.eq_ignore_ascii_case("Gerbangkertosusila")
                || name.eq_ignore_ascii_case("Malang Raya")
        }
        "13" => name.eq_ignore_ascii_case("Trans Musi") || name.eq_ignore_ascii_case("Feeder LRT"),
        "61" => {
            name.eq_ignore_ascii_case("Trans Banjarbakula")
                || name.eq_ignore_ascii_case("Trans Banjarmasin")
                || name.eq_ignore_ascii_case("Trans Banjarbaru")
        }
        _ => false,
    }
}

fn corridor_row_code(row: &Value) -> String {
    for key in ["kor", "kode", "corridor", "route_code"] {
        if let Some(v) = row.get(key) {
            let s = value_string(v);
            let norm = norm_code(&s);
            if !norm.is_empty() {
                return norm;
            }
        }
    }
    String::new()
}

fn patch_corridor_object(obj: &mut Map<String, Value>, custom: &CustomCorridor) {
    obj.insert("kor".into(), Value::String(custom.kor.clone()));
    for alt in ["kode", "corridor", "route_code"] {
        if obj.contains_key(alt) {
            obj.insert(alt.into(), Value::String(custom.kor.clone()));
        }
    }
    if let Some(src) = &custom.source_kor {
        if !src.trim().is_empty() {
            obj.insert("source_kor".into(), Value::String(src.clone()));
        }
    }
    obj.insert("custom".into(), Value::Bool(true));
    obj.insert(
        "route_name".into(),
        Value::String(custom.route_name.clone()),
    );
    obj.insert(
        "via".into(),
        Value::String(custom.via.clone().unwrap_or_default()),
    );
    obj.insert("origin".into(), Value::String(custom.origin.clone()));
    obj.insert("toward".into(), Value::String(custom.toward.clone()));
    if let Some(hours) = &custom.jam_operasional {
        obj.insert("jam_operasional".into(), Value::String(hours.clone()));
    }
    obj.insert("color".into(), Value::String(custom.color.clone()));
    if let Some(pts_a) = &custom.points_a {
        obj.insert("points_a".into(), Value::String(pts_a.clone()));
    }
    if let Some(pts_b) = &custom.points_b {
        obj.insert("points_b".into(), Value::String(pts_b.clone()));
    }
    if let Some(group) = &custom.group {
        obj.insert("group".into(), Value::String(group.clone()));
    }
}

pub fn upstream_kor_for(data: &AdminData, pref: &str, kor: &str) -> String {
    let target = norm_code(kor);
    if let Some(city) = data.cities.get(pref) {
        for c in &city.added_corridors {
            if let Some(src) = &c.source_kor {
                if !src.trim().is_empty() && norm_code(src) == target {
                    return src.clone();
                }
            }
        }
        let matching_display: Vec<&CustomCorridor> = city
            .added_corridors
            .iter()
            .filter(|c| norm_code(&c.kor) == target)
            .collect();
        if matching_display.len() == 1 {
            if let Some(src) = &matching_display[0].source_kor {
                if !src.trim().is_empty() {
                    return src.clone();
                }
            }
        }
    }
    kor.to_string()
}

pub fn resolve_upstream_leg_endpoints_with_dir(
    raw_corridors: &[Value],
    data: &AdminData,
    pref: &str,
    kor: &str,
    req_origin: &str,
    req_toward: &str,
) -> (String, String, String, &'static str) {
    let upstream_kor = upstream_kor_for(data, pref, kor);
    let target_upstream = norm_code(&upstream_kor);
    let raw_row = raw_corridors
        .iter()
        .find(|row| corridor_row_source_code(row) == target_upstream)
        .or_else(|| {
            raw_corridors.iter().find(|row| {
                ["kor", "kode", "corridor", "route_code"]
                    .iter()
                    .filter_map(|k| row.get(*k).and_then(Value::as_str))
                    .any(|v| norm_code(v) == target_upstream)
            })
        });
    let Some(row) = raw_row else {
        return (upstream_kor, req_origin.to_string(), req_toward.to_string(), "a");
    };
    let raw_origin = row.get("origin").and_then(Value::as_str).unwrap_or("");
    let raw_toward = row.get("toward").and_then(Value::as_str).unwrap_or("");
    if raw_origin.trim().is_empty() || raw_toward.trim().is_empty() {
        return (upstream_kor, req_origin.to_string(), req_toward.to_string(), "a");
    }

    let ro = req_origin.trim();
    let rt = req_toward.trim();
    let target_kor = norm_code(kor);
    let ov_corridor = data.cities.get(pref).and_then(|city| {
        city.added_corridors
            .iter()
            .find(|c| norm_code(&c.kor) == target_kor || c.source_kor.as_deref().map(norm_code).as_deref() == Some(target_upstream.as_str()))
    });

    let is_reverse = if let Some(ov) = ov_corridor {
        let ov_o = ov.origin.trim();
        let ov_t = ov.toward.trim();
        if !ov_o.is_empty() && !ov_t.is_empty() && !ov_o.eq_ignore_ascii_case(ov_t) {
            if ro.eq_ignore_ascii_case(ov_t) && rt.eq_ignore_ascii_case(ov_o) {
                true
            } else if ro.eq_ignore_ascii_case(ov_o) && rt.eq_ignore_ascii_case(ov_t) {
                false
            } else if ro.eq_ignore_ascii_case(raw_toward.trim())
                && rt.eq_ignore_ascii_case(raw_origin.trim())
            {
                true
            } else if ro.eq_ignore_ascii_case(raw_origin.trim())
                && rt.eq_ignore_ascii_case(raw_toward.trim())
            {
                false
            } else {
                let fwd = toward_matches_leg(ro, raw_origin) && toward_matches_leg(rt, raw_toward);
                let rev = toward_matches_leg(ro, raw_toward) && toward_matches_leg(rt, raw_origin);
                rev && !fwd
            }
        } else if ro.eq_ignore_ascii_case(raw_toward.trim())
            && rt.eq_ignore_ascii_case(raw_origin.trim())
        {
            true
        } else if ro.eq_ignore_ascii_case(raw_origin.trim())
            && rt.eq_ignore_ascii_case(raw_toward.trim())
        {
            false
        } else {
            let fwd = toward_matches_leg(ro, raw_origin) && toward_matches_leg(rt, raw_toward);
            let rev = toward_matches_leg(ro, raw_toward) && toward_matches_leg(rt, raw_origin);
            rev && !fwd
        }
    } else if ro.eq_ignore_ascii_case(raw_toward.trim())
        && rt.eq_ignore_ascii_case(raw_origin.trim())
    {
        true
    } else if ro.eq_ignore_ascii_case(raw_origin.trim())
        && rt.eq_ignore_ascii_case(raw_toward.trim())
    {
        false
    } else {
        let fwd = toward_matches_leg(ro, raw_origin) && toward_matches_leg(rt, raw_toward);
        let rev = toward_matches_leg(ro, raw_toward) && toward_matches_leg(rt, raw_origin);
        rev && !fwd
    };

    if is_reverse {
        (upstream_kor, raw_toward.to_string(), raw_origin.to_string(), "b")
    } else {
        (upstream_kor, raw_origin.to_string(), raw_toward.to_string(), "a")
    }
}

fn renamed_corridor_map(city: &CityOverrides) -> HashMap<String, String> {
    let mut target_counts: HashMap<String, usize> = HashMap::new();
    for c in &city.added_corridors {
        let tk = norm_code(&c.kor);
        if !tk.is_empty() {
            *target_counts.entry(tk).or_insert(0) += 1;
        }
    }
    let mut map = HashMap::new();
    for c in &city.added_corridors {
        if let Some(src) = &c.source_kor {
            let s = norm_code(src);
            let tk = norm_code(&c.kor);
            if !s.is_empty() && s != tk && target_counts.get(&tk).copied().unwrap_or(0) <= 1 {
                map.insert(s, c.kor.clone());
            }
        }
    }
    map
}

fn corridor_row_source_code(row: &Value) -> String {
    if let Some(v) = row.get("source_kor") {
        let s = norm_code(&value_string(v));
        if !s.is_empty() {
            return s;
        }
    }
    corridor_row_code(row)
}

fn rewrite_stop_corridors(row: &mut Value, renames: &HashMap<String, String>) {
    if renames.is_empty() {
        return;
    }
    let Some(obj) = row.as_object_mut() else {
        return;
    };
    if let Some(kor) = obj.get("kor").and_then(Value::as_str).map(norm_code) {
        if let Some(new_kor) = renames.get(&kor) {
            obj.insert("kor".into(), Value::String(new_kor.clone()));
        }
    }
    if let Some(in_kor) = obj.get("in_koridor").and_then(Value::as_str) {
        let updated: Vec<String> = in_kor
            .split('|')
            .map(|part| {
                let norm = norm_code(part);
                renames
                    .get(&norm)
                    .cloned()
                    .unwrap_or_else(|| part.trim().to_string())
            })
            .collect();
        obj.insert("in_koridor".into(), Value::String(updated.join("|")));
    }
}

pub fn apply_corridor_overrides(payload: &mut Value, data: &AdminData, pref: &str) {
    let Some(city) = data.cities.get(pref) else {
        return;
    };
    let Some(arr) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    let removed: HashSet<String> = city.removed_corridors.iter().map(|c| norm_code(c)).collect();
    if !removed.is_empty() {
        arr.retain(|row| {
            !removed.contains(&corridor_row_source_code(row))
                && !removed.contains(&corridor_row_code(row))
        });
    }
    let orig_sources: Vec<String> = arr.iter().map(corridor_row_source_code).collect();
    let orig_codes: Vec<String> = arr.iter().map(corridor_row_code).collect();
    for custom in &city.added_corridors {
        let src_target = custom
            .source_kor
            .as_deref()
            .map(norm_code)
            .filter(|s| !s.is_empty());
        let match_idx = if let Some(ref src) = src_target {
            orig_sources
                .iter()
                .position(|rc| rc == src)
                .or_else(|| orig_codes.iter().position(|rc| rc == src))
        } else {
            let fallback = norm_code(&custom.kor);
            orig_sources
                .iter()
                .position(|rc| rc == &fallback)
                .or_else(|| orig_codes.iter().position(|rc| rc == &fallback))
        };
        if let Some(existing) = match_idx.and_then(|idx| arr.get_mut(idx)).and_then(Value::as_object_mut) {
            patch_corridor_object(existing, custom);
        } else if let Ok(val) = serde_json::to_value(custom) {
            arr.push(val);
        }
    }
    if !city.corridor_order.is_empty() {
        let ranks: HashMap<String, usize> = city
            .corridor_order
            .iter()
            .enumerate()
            .map(|(idx, c)| (norm_code(c), idx))
            .collect();
        for row in arr.iter_mut() {
            let src = corridor_row_source_code(row);
            let rc = corridor_row_code(row);
            if let (Some(&rank), Some(obj)) = (
                ranks.get(&src).or_else(|| ranks.get(&rc)),
                row.as_object_mut(),
            ) {
                obj.insert("sort_order".into(), Value::Number(rank.into()));
            }
        }
        arr.sort_by_key(|row| {
            let src = corridor_row_source_code(row);
            let rc = corridor_row_code(row);
            ranks
                .get(&src)
                .or_else(|| ranks.get(&rc))
                .copied()
                .unwrap_or(usize::MAX)
        });
    }
    if !city.corridor_termini.is_empty() {
        for row in arr.iter_mut() {
            let src = corridor_row_source_code(row);
            let rc = corridor_row_code(row);
            if let (Some(ids), Some(obj)) = (
                city.corridor_termini
                    .get(&src)
                    .or_else(|| city.corridor_termini.get(&rc)),
                row.as_object_mut(),
            ) {
                obj.insert(
                    "termini".into(),
                    Value::Array(ids.iter().cloned().map(Value::String).collect()),
                );
            }
        }
    }
    if !city.corridor_groups.is_empty() {
        if let Some(root) = payload.as_object_mut() {
            root.insert(
                "corridor_groups".into(),
                Value::Array(
                    city.corridor_groups
                        .iter()
                        .cloned()
                        .map(Value::String)
                        .collect(),
                ),
            );
        }
    }
}

pub fn apply_stop_overrides(payload: &mut Value, data: &AdminData, pref: &str) {
    let Some(city) = data.cities.get(pref) else {
        return;
    };
    let Some(arr) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    let removed: HashSet<&str> = city.removed_stops.iter().map(String::as_str).collect();
    if !removed.is_empty() {
        arr.retain(|row| {
            let id = row.get("sh_id").map(value_string).unwrap_or_default();
            !removed.contains(id.as_str())
        });
    }
    let renames = renamed_corridor_map(city);
    if !renames.is_empty() {
        for row in arr.iter_mut() {
            rewrite_stop_corridors(row, &renames);
        }
    }
    for custom in &city.added_stops {
        if let Ok(val) = serde_json::to_value(custom) {
            if let Some(existing) = arr
                .iter_mut()
                .find(|row| row.get("sh_id").map(value_string).as_deref() == Some(&custom.sh_id))
            {
                *existing = val;
            } else {
                arr.push(val);
            }
        }
    }
    if !city.bold_stops.is_empty() {
        let bold: HashSet<&str> = city.bold_stops.iter().map(String::as_str).collect();
        for row in arr.iter_mut() {
            let id = row.get("sh_id").map(value_string).unwrap_or_default();
            if bold.contains(id.as_str()) {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("bold".into(), Value::Bool(true));
                }
            }
        }
    }
}

fn toward_matches_leg(custom_tw: &str, target_tw: &str) -> bool {
    let c = custom_tw.trim();
    let t = target_tw.trim();
    if c.is_empty() || t.is_empty() || c.eq_ignore_ascii_case(t) {
        return true;
    }
    let c_lc = c.to_ascii_lowercase();
    let t_lc = t.to_ascii_lowercase();
    let min_len = c_lc.len().min(t_lc.len());
    min_len >= 4 && (t_lc.contains(&c_lc) || c_lc.contains(&t_lc))
}

pub fn apply_leg_stop_overrides_full(
    payload: &mut Value,
    data: &AdminData,
    pref: &str,
    kor: &str,
    dir: &str,
    want_toward: &str,
    raw_stops: &[Value],
) {
    let Some(city) = data.cities.get(pref) else {
        return;
    };
    let Some(arr) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };
    let removed: HashSet<&str> = city.removed_stops.iter().map(String::as_str).collect();
    if !removed.is_empty() {
        arr.retain(|row| {
            let id = row.get("sh_id").map(value_string).unwrap_or_default();
            !removed.contains(id.as_str())
        });
    }
    let renames = renamed_corridor_map(city);
    if !renames.is_empty() {
        for row in arr.iter_mut() {
            rewrite_stop_corridors(row, &renames);
        }
    }
    let target_kor = norm_code(kor);
    let upstream_key = norm_code(&upstream_kor_for(data, pref, kor));
    let mut match_codes = HashSet::new();
    match_codes.insert(target_kor.clone());
    match_codes.insert(upstream_key.clone());
    if let Some(alias) = renames.get(&upstream_key) {
        match_codes.insert(norm_code(alias));
    }
    let target_tw = want_toward.trim();
    for custom in &city.added_stops {
        let serves = match_codes.contains(&norm_code(&custom.kor))
            || custom
                .in_koridor
                .split(['|', ','])
                .any(|c| match_codes.contains(&norm_code(c)));
        if !serves {
            arr.retain(|row| {
                row.get("sh_id").map(value_string).as_deref() != Some(custom.sh_id.as_str())
            });
            continue;
        }
        let mut patched_any = false;
        for row in arr.iter_mut() {
            if row.get("sh_id").map(value_string).as_deref() == Some(custom.sh_id.as_str()) {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("sh_name".into(), Value::String(custom.sh_name.clone()));
                    obj.insert("sh_lat".into(), serde_json::json!(custom.sh_lat));
                    obj.insert("sh_lng".into(), serde_json::json!(custom.sh_lng));
                    obj.insert("in_koridor".into(), Value::String(custom.in_koridor.clone()));
                    obj.insert(
                        "color_koridor".into(),
                        Value::String(custom.color_koridor.clone()),
                    );
                }
                patched_any = true;
            }
        }
        if patched_any {
            continue;
        }
        let custom_tw = custom.toward.trim();
        if toward_matches_leg(custom_tw, target_tw) {
            if let Ok(mut val) = serde_json::to_value(custom) {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("added_override".into(), Value::Bool(true));
                }
                arr.push(val);
            }
        }
    }

    let custom_order = city
        .leg_stop_orders
        .get(&format!("{upstream_key}|{dir}"))
        .or_else(|| city.leg_stop_orders.get(&format!("{target_kor}|{dir}")));
    let has_custom_order = if let Some(order_ids) = custom_order {
        if order_ids.is_empty() {
            false
        } else {
            let mut by_id: HashMap<String, Value> = HashMap::new();
            for row in raw_stops {
                let id = row.get("sh_id").map(value_string).unwrap_or_default();
                if !id.is_empty() && !removed.contains(id.as_str()) {
                    by_id.entry(id).or_insert_with(|| row.clone());
                }
            }
            for custom in &city.added_stops {
                if !removed.contains(custom.sh_id.as_str()) {
                    if let Ok(val) = serde_json::to_value(custom) {
                        by_id.insert(custom.sh_id.clone(), val);
                    }
                }
            }
            for row in arr.iter() {
                let id = row.get("sh_id").map(value_string).unwrap_or_default();
                if !id.is_empty() {
                    by_id.insert(id, row.clone());
                }
            }
            let mut reordered: Vec<Value> = Vec::with_capacity(order_ids.len());
            for id in order_ids {
                if let Some(row) = by_id.get(id) {
                    let mut cloned = row.clone();
                    if !renames.is_empty() {
                        rewrite_stop_corridors(&mut cloned, &renames);
                    }
                    reordered.push(cloned);
                }
            }
            if reordered.is_empty() {
                false
            } else {
                *arr = reordered;
                true
            }
        }
    } else {
        false
    };

    if !city.bold_stops.is_empty() {
        let bold: HashSet<&str> = city.bold_stops.iter().map(String::as_str).collect();
        for row in arr.iter_mut() {
            let id = row.get("sh_id").map(value_string).unwrap_or_default();
            if bold.contains(id.as_str()) {
                if let Some(obj) = row.as_object_mut() {
                    obj.insert("bold".into(), Value::Bool(true));
                }
            }
        }
    }
    if has_custom_order {
        if let Some(root) = payload.as_object_mut() {
            root.insert("custom_order".into(), Value::Bool(true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verify_secret_constant_time_checks() {
        assert!(!verify_secret(&None, "abc"));
        assert!(!verify_secret(&Some(String::new()), ""));
        assert!(!verify_secret(&Some("secret123".into()), "secret12"));
        assert!(!verify_secret(&Some("secret123".into()), "secret1234"));
        assert!(!verify_secret(&Some("secret123".into()), "secret124"));
        assert!(verify_secret(&Some("secret123".into()), "secret123"));
    }

    #[test]
    fn is_safe_image_url_blocks_svg_and_invalid_data_uris() {
        assert!(is_safe_image_url("https://cdn.example.com/banner.png"));
        assert!(is_safe_image_url("/assets/banner.png"));
        assert!(is_safe_image_url("data:image/png;base64,iVBORw0KGgo="));
        assert!(is_safe_image_url("DATA:IMAGE/JPEG;BASE64,/9j/4AAQ"));
        assert!(!is_safe_image_url("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="));
        assert!(!is_safe_image_url("data:image/png,<script>alert(1)</script>"));
        assert!(!is_safe_image_url("data:image/png;base64,not valid base64!"));
        assert!(!is_safe_image_url("javascript:alert(1)"));
    }

    #[test]
    fn corridor_overrides_add_patch_and_hide() {
        let mut data = AdminData::default();
        data.cities.insert(
            "3501".into(),
            CityOverrides {
                added_corridors: vec![
                    CustomCorridor {
                        id: "override-r1".into(),
                        kor: "S1".into(),
                        source_kor: Some("R1".into()),
                        route_name: "Rute R1 Edited".into(),
                        via: Some("via Tunjungan".into()),
                        origin: "Origin A".into(),
                        toward: "Toward B".into(),
                        jam_operasional: Some("05:00-22:00".into()),
                        color: "#ff0000".into(),
                        pref: "3501".into(),
                        points_a: None,
                        points_b: Some("encoded_b".into()),
                        group: None,
                    },
                    CustomCorridor {
                        id: "custom-k1".into(),
                        kor: "K1".into(),
                        source_kor: None,
                        route_name: "Koridor Baru".into(),
                        via: None,
                        origin: "Alpha".into(),
                        toward: "Beta".into(),
                        jam_operasional: None,
                        color: "#123456".into(),
                        pref: "3501".into(),
                        points_a: Some("abc".into()),
                        points_b: None,
                        group: None,
                    },
                ],
                removed_corridors: vec!["FD2".into()],
                corridor_order: vec!["K1".into(), "S1".into()],
                corridor_groups: vec![],
                leg_stop_orders: HashMap::new(),
                corridor_termini: HashMap::new(),
                bold_stops: vec![],
                added_stops: vec![],
                removed_stops: vec![],
                added_buses: vec![],
                welcome_popup: None,
            },
        );

        let mut payload = json!({
            "data": [
                {
                    "id": "1",
                    "kor": "R1",
                    "route_name": "Original",
                    "color": "#111111",
                    "points_a": "orig_a",
                    "points_b": "orig_b"
                },
                {
                    "id": "2",
                    "kor": "FD2",
                    "route_name": "Hidden Corridor",
                    "color": "#222222"
                }
            ]
        });

        apply_corridor_overrides(&mut payload, &data, "3501");
        let list = payload["data"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["kor"], "K1");
        assert_eq!(list[0]["sort_order"], 0);
        assert_eq!(list[1]["kor"], "S1");
        assert_eq!(list[1]["source_kor"], "R1");
        assert_eq!(list[1]["route_name"], "Rute R1 Edited");
        assert_eq!(list[1]["via"], "via Tunjungan");
        assert_eq!(list[1]["points_a"], "orig_a");
        assert_eq!(list[1]["points_b"], "encoded_b");
        assert_eq!(list[1]["sort_order"], 1);
    }

    #[tokio::test]
    async fn colliding_renames_stay_independent_and_support_stop_order_and_bold() {
        let dir = std::env::temp_dir().join(format!(
            "manabus_collide_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = AdminStore::load_with_gist(dir.join("overrides.json"), None).await;
        for (id, src, name) in [
            ("edit-5-mlg1", "MLG1", "Malang 1"),
            ("edit-5-jtm1", "JTM1", "Jatim 1"),
        ] {
            store
                .upsert_corridor(
                    "5",
                    CustomCorridor {
                        id: id.into(),
                        kor: "1".into(),
                        source_kor: Some(src.into()),
                        route_name: name.into(),
                        via: None,
                        origin: "A".into(),
                        toward: "B".into(),
                        jam_operasional: None,
                        color: "#111111".into(),
                        pref: "5".into(),
                        points_a: None,
                        points_b: None,
                        group: None,
                    },
                )
                .await
                .unwrap();
        }
        let ov = store
            .set_leg_stop_order("5", "MLG1", "a", vec!["TOW".into(), "TIJ".into(), "TOW".into()])
            .await
            .unwrap();
        assert_eq!(
            ov.leg_stop_orders.get("MLG1|a").cloned().unwrap(),
            vec!["TOW", "TIJ", "TOW"]
        );
        let ov = store.set_stop_bold("5", "TIJ", true).await.unwrap();
        assert_eq!(ov.bold_stops, vec!["TIJ"]);

        let data = store.snapshot().await;
        let mut cor_payload = json!({
            "data": [
                { "id": "323", "kor": "JTM1", "route_name": "Orig JTM", "color": "#36780a" },
                { "id": "378", "kor": "MLG1", "route_name": "Orig MLG", "color": "#0849c0" }
            ]
        });
        apply_corridor_overrides(&mut cor_payload, &data, "5");
        let list = cor_payload["data"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["kor"], "1");
        assert_eq!(list[0]["source_kor"], "JTM1");
        assert_eq!(list[0]["route_name"], "Jatim 1");
        assert_eq!(list[1]["kor"], "1");
        assert_eq!(list[1]["source_kor"], "MLG1");
        assert_eq!(list[1]["route_name"], "Malang 1");

        let mut leg_payload = json!({
            "data": [
                { "sh_id": "TOW", "sh_name": "TOW", "sh_lat": -7.2, "sh_lng": 112.6, "kor": "MLG1", "in_koridor": "MLG1" },
                { "sh_id": "TOW", "sh_name": "TOW", "sh_lat": -7.2, "sh_lng": 112.6, "kor": "MLG1", "in_koridor": "MLG1" },
                { "sh_id": "TIJ", "sh_name": "TIJ", "sh_lat": -7.3, "sh_lng": 112.7, "kor": "MLG1", "in_koridor": "MLG1" }
            ]
        });
        apply_leg_stop_overrides_full(&mut leg_payload, &data, "5", "MLG1", "a", "B", &[]);
        assert_eq!(leg_payload["custom_order"], true);
        let stops = leg_payload["data"].as_array().unwrap();
        assert_eq!(stops.len(), 3);
        assert_eq!(stops[0]["sh_id"], "TOW");
        assert_eq!(stops[1]["sh_id"], "TIJ");
        assert_eq!(stops[1]["bold"], true);
        assert_eq!(stops[2]["sh_id"], "TOW");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn corridor_groups_and_explicit_empty_group() {
        let dir = std::env::temp_dir().join(format!(
            "manabus_groups_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = AdminStore::load_with_gist(dir.join("overrides.json"), None).await;
        let updated = store
            .set_corridor_groups(
                "5",
                vec![
                    "Malang Raya".into(),
                    "Tapal Kuda".into(),
                    "tapal kuda".into(),
                    "  Madura  ".into(),
                ],
            )
            .await
            .unwrap();
        assert_eq!(updated.corridor_groups, vec!["Tapal Kuda", "Madura"]);

        let ov = store
            .upsert_corridor(
                "5",
                CustomCorridor {
                    id: "mlg1".into(),
                    kor: "M1".into(),
                    source_kor: Some("MLG1".into()),
                    route_name: "Malang 1".into(),
                    via: None,
                    origin: "A".into(),
                    toward: "B".into(),
                    jam_operasional: None,
                    color: "#0849c0".into(),
                    pref: "5".into(),
                    points_a: None,
                    points_b: None,
                    group: Some("".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(ov.corridor_groups, vec!["Tapal Kuda", "Madura"]);

        let ov = store
            .upsert_corridor(
                "5",
                CustomCorridor {
                    id: "c1".into(),
                    kor: "TK1".into(),
                    source_kor: None,
                    route_name: "Tapal Kuda 1".into(),
                    via: None,
                    origin: "X".into(),
                    toward: "Y".into(),
                    jam_operasional: None,
                    color: "#0284c7".into(),
                    pref: "5".into(),
                    points_a: None,
                    points_b: None,
                    group: Some("Madiun Raya".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            ov.corridor_groups,
            vec!["Tapal Kuda", "Madura", "Madiun Raya"]
        );

        let data = store.snapshot().await;
        let mut payload = serde_json::json!({
            "data": [
                { "id": "378", "kor": "MLG1", "route_name": "Malang", "color": "#0849c0" }
            ]
        });
        apply_corridor_overrides(&mut payload, &data, "5");
        assert_eq!(payload["data"][0]["kor"], "M1");
        assert_eq!(payload["data"][0]["group"], "");
        assert_eq!(
            payload["corridor_groups"],
            serde_json::json!(["Tapal Kuda", "Madura", "Madiun Raya"])
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stop_overrides_add_hide_and_rename() {
        let mut data = AdminData::default();
        data.cities.insert(
            "1".into(),
            CityOverrides {
                added_corridors: vec![CustomCorridor {
                    id: "edit-1a".into(),
                    kor: "1X".into(),
                    source_kor: Some("1A".into()),
                    route_name: "Renamed 1A".into(),
                    via: None,
                    origin: String::new(),
                    toward: String::new(),
                    jam_operasional: None,
                    color: "#ff0000".into(),
                    pref: "1".into(),
                    points_a: None,
                    points_b: None,
                    group: None,
                }],
                removed_corridors: vec![],
                corridor_order: vec![],
                corridor_groups: vec![],
                leg_stop_orders: HashMap::new(),
                corridor_termini: HashMap::new(),
                bold_stops: vec![],
                added_stops: vec![CustomStop {
                    sh_id: "custom-1".into(),
                    sh_name: "Halte Baru".into(),
                    sh_lat: -7.79,
                    sh_lng: 110.36,
                    kor: "1X".into(),
                    in_koridor: "1X|2A".into(),
                    color_koridor: "#ff0000|#00ff00".into(),
                    color: "#ff0000".into(),
                    toward: "Prambanan".into(),
                }],
                removed_stops: vec!["00100".into()],
                added_buses: vec![],
                welcome_popup: None,
            },
        );

        let mut payload = json!({
            "data": [
                { "sh_id": "00100", "sh_name": "Old Stop", "kor": "1A", "in_koridor": "1A" },
                { "sh_id": "00101", "sh_name": "Keep Stop", "kor": "1A", "in_koridor": "1A|3A" }
            ]
        });

        apply_stop_overrides(&mut payload, &data, "1");
        let list = payload["data"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["sh_id"], "00101");
        assert_eq!(list[0]["kor"], "1X");
        assert_eq!(list[0]["in_koridor"], "1X|3A");
        assert_eq!(list[1]["sh_id"], "custom-1");
    }

    #[tokio::test]
    async fn reset_city_scope_clears_selected_categories_only() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("suroboyo-reset-test-{nanos}.json"));
        let store = AdminStore::load(path.clone()).await;

        store
            .upsert_corridor(
                "3501",
                CustomCorridor {
                    id: "c1".into(),
                    kor: "AF1".into(),
                    source_kor: None,
                    route_name: "Test".into(),
                    via: None,
                    origin: "A".into(),
                    toward: "B".into(),
                    jam_operasional: None,
                    color: "#ff0000".into(),
                    pref: "3501".into(),
                    points_a: None,
                    points_b: None,
                    group: None,
                },
            )
            .await
            .unwrap();
        store
            .upsert_stop(
                "3501",
                CustomStop {
                    sh_id: "s1".into(),
                    sh_name: "Stop 1".into(),
                    sh_lat: -7.25,
                    sh_lng: 112.75,
                    kor: "AF1".into(),
                    in_koridor: "AF1".into(),
                    color_koridor: "#ff0000".into(),
                    color: "#ff0000".into(),
                    toward: "B".into(),
                },
            )
            .await
            .unwrap();
        store
            .upsert_bus(
                "3501",
                CustomBus {
                    id: "b1".into(),
                    name: "Bus 1".into(),
                    plate: None,
                    corridor: "AF1".into(),
                    toward: None,
                    lat: -7.25,
                    lng: 112.75,
                    heading: None,
                    speed: None,
                    passengers: None,
                },
            )
            .await
            .unwrap();

        let (ov, removed) = store.reset_city_scope("3501", "buses").await.unwrap();
        assert_eq!(removed, vec!["b1"]);
        assert!(ov.added_buses.is_empty());
        assert_eq!(ov.added_corridors.len(), 1);
        assert_eq!(ov.added_stops.len(), 1);

        let (ov, removed) = store.reset_city_scope("3501", "stops").await.unwrap();
        assert!(removed.is_empty());
        assert!(ov.added_stops.is_empty());
        assert_eq!(ov.added_corridors.len(), 1);

        let (ov, _) = store.reset_city_scope("3501", "routes").await.unwrap();
        assert!(ov.added_corridors.is_empty());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn leg_stop_overrides_preserve_and_patch_multi_corridor_hub() {
        let mut data = AdminData::default();
        data.cities.insert(
            "1".into(),
            CityOverrides {
                added_stops: vec![
                    CustomStop {
                        sh_id: "0044688".into(),
                        sh_name: "Ngabean - Transit".into(),
                        sh_lat: -7.803712,
                        sh_lng: 110.356239,
                        kor: "10".into(),
                        in_koridor: "10|1B".into(),
                        color_koridor: "#e6ac00|#f4a2a6".into(),
                        color: "#e6ac00".into(),
                        toward: "Kusumanegara".into(),
                    },
                    CustomStop {
                        sh_id: "0009999".into(),
                        sh_name: "Detached Stop".into(),
                        sh_lat: -7.8,
                        sh_lng: 110.36,
                        kor: "2B".into(),
                        in_koridor: "2B".into(),
                        color_koridor: "#a0cfeb".into(),
                        color: "#a0cfeb".into(),
                        toward: "Halte Ngabean".into(),
                    },
                    CustomStop {
                        sh_id: "custom-new-1b".into(),
                        sh_name: "Custom New 1B".into(),
                        sh_lat: -7.79,
                        sh_lng: 110.38,
                        kor: "1B".into(),
                        in_koridor: "1B".into(),
                        color_koridor: "#f4a2a6".into(),
                        color: "#f4a2a6".into(),
                        toward: "Halte Ngabean".into(),
                    },
                ],
                ..Default::default()
            },
        );

        let mut leg_to_ngabean = json!({
            "data": [
                { "sh_id": "0009999", "sh_name": "Detached Stop", "kor": "1B", "toward": "Halte Ngabean" },
                { "sh_id": "0044688", "sh_name": "Ngabean", "sh_lat": "-7.803712", "sh_lng": "110.356239", "kor": "1B", "in_koridor": "10|1B", "toward": "Halte Ngabean" }
            ]
        });
        apply_leg_stop_overrides_full(&mut leg_to_ngabean, &data, "1", "1B", "a", "Halte Ngabean 1", &[]);
        let list_a = leg_to_ngabean["data"].as_array().unwrap();
        assert_eq!(list_a.len(), 2);
        assert_eq!(list_a[0]["sh_id"], "0044688");
        assert_eq!(list_a[0]["sh_name"], "Ngabean - Transit");
        assert_eq!(list_a[0]["kor"], "1B");
        assert_eq!(list_a[0]["toward"], "Halte Ngabean");
        assert_eq!(list_a[1]["sh_id"], "custom-new-1b");
        assert_eq!(list_a[1]["added_override"], true);

        let mut leg_from_ngabean = json!({
            "data": [
                { "sh_id": "0044688", "sh_name": "Ngabean", "sh_lat": "-7.803712", "sh_lng": "110.356239", "kor": "1B", "in_koridor": "10|1B", "toward": "Bandara Adi Sutjipto" }
            ]
        });
        apply_leg_stop_overrides_full(&mut leg_from_ngabean, &data, "1", "1B", "b", "Bandara Adi Sutjipto", &[]);
        let list_b = leg_from_ngabean["data"].as_array().unwrap();
        assert_eq!(list_b.len(), 1);
        assert_eq!(list_b[0]["sh_id"], "0044688");
        assert_eq!(list_b[0]["sh_name"], "Ngabean - Transit");
    }

    #[test]
    fn resolves_upstream_leg_endpoints_for_overrides_and_trailing_spaces() {
        let mut data = AdminData::default();
        data.cities.insert(
            "3501".into(),
            CityOverrides {
                added_corridors: vec![
                    CustomCorridor {
                        id: "r2".into(),
                        kor: "R2".into(),
                        source_kor: None,
                        route_name: "Kejawan Putih Tambak-UNESA".into(),
                        via: None,
                        origin: "Kejawan Putih Tambak".into(),
                        toward: "UNESA".into(),
                        jam_operasional: None,
                        color: "#009973".into(),
                        pref: "3501".into(),
                        points_a: None,
                        points_b: None,
                        group: None,
                    },
                    CustomCorridor {
                        id: "fd2".into(),
                        kor: "2".into(),
                        source_kor: Some("FD2".into()),
                        route_name: "PnR Mayjend-Balai Kota".into(),
                        via: None,
                        origin: "Park and Ride Mayjend Sungkono".into(),
                        toward: "Halte Balai Kota Surabaya".into(),
                        jam_operasional: None,
                        color: "#6b3324".into(),
                        pref: "3501".into(),
                        points_a: None,
                        points_b: None,
                        group: None,
                    },
                ],
                ..Default::default()
            },
        );
        let raw_corridors = vec![
            json!({
                "kor": "R2",
                "origin": "Halte Kejawan Putih Tambak",
                "toward": "Halte Unesa"
            }),
            json!({
                "kor": "FD2",
                "origin": "Park and Ride Mayjen Sungkono",
                "toward": "Halte Balai Kota Surabaya"
            }),
            json!({
                "kor": "FD5",
                "origin": "Halte RS Bhakti Dharma Husada ",
                "toward": "Park and Ride Mayjen Sungkono"
            }),
        ];

        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "R2",
                "Kejawan Putih Tambak",
                "UNESA"
            ),
            (
                "R2".into(),
                "Halte Kejawan Putih Tambak".into(),
                "Halte Unesa".into(),
                "a"
            )
        );
        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "R2",
                "UNESA",
                "Kejawan Putih Tambak"
            ),
            (
                "R2".into(),
                "Halte Unesa".into(),
                "Halte Kejawan Putih Tambak".into(),
                "b"
            )
        );
        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "2",
                "Park and Ride Mayjend Sungkono",
                "Halte Balai Kota Surabaya"
            ),
            (
                "FD2".into(),
                "Park and Ride Mayjen Sungkono".into(),
                "Halte Balai Kota Surabaya".into(),
                "a"
            )
        );
        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "FD5",
                "Park and Ride Mayjen Sungkono",
                "Halte RS Bhakti Dharma Husada"
            ),
            (
                "FD5".into(),
                "Park and Ride Mayjen Sungkono".into(),
                "Halte RS Bhakti Dharma Husada ".into(),
                "b"
            )
        );
    }

    #[tokio::test]
    async fn menu_links_save_and_reject_unsafe_urls() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("suroboyo-menu-test-{nanos}.json"));
        let store = AdminStore::load(path.clone()).await;

        assert!(store.menu_links().await.is_empty());
        for bad_url in [
            "javascript:alert(1)",
            "http://example.com/insecure",
            "//evil.com/phish",
            "/\\evil.com",
            "https://",
        ] {
            assert!(
                store
                    .set_menu_links(vec![MenuLink {
                        enabled: true,
                        label: "Bad".into(),
                        url: bad_url.into(),
                    }])
                    .await
                    .is_err(),
                "expected {bad_url} to be rejected"
            );
        }

        let saved = store
            .set_menu_links(vec![
                MenuLink {
                    enabled: true,
                    label: " Info Tarif ".into(),
                    url: " https://example.com/tarif ".into(),
                },
                MenuLink {
                    enabled: false,
                    label: "Cadangan".into(),
                    url: "/rute".into(),
                },
                MenuLink {
                    enabled: true,
                    label: "Bantuan".into(),
                    url: "https://example.com/bantuan".into(),
                },
            ])
            .await
            .unwrap();
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0].label, "Info Tarif");
        assert_eq!(saved[0].url, "https://example.com/tarif");
        assert!(saved[0].enabled);
        assert_eq!(saved[2].label, "Bantuan");

        let reloaded = AdminStore::load(path.clone()).await;
        assert_eq!(reloaded.menu_links().await, saved);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn city_popup_is_isolated_per_city_and_survives_transit_reset() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("suroboyo-popup-test-{nanos}.json"));
        let store = AdminStore::load(path.clone()).await;

        let sby = store
            .set_city_popup(
                "3501",
                CityPopup {
                    enabled: true,
                    title: "Pengumuman Surabaya".into(),
                    text: "Layanan normal".into(),
                    image_url: "https://example.com/sby.png".into(),
                },
            )
            .await
            .unwrap();
        let yk = store
            .set_city_popup(
                "1",
                CityPopup {
                    enabled: false,
                    title: String::new(),
                    text: "Info Jogja".into(),
                    image_url: String::new(),
                },
            )
            .await
            .unwrap();

        assert_eq!(store.city_popup("3501").await, sby);
        assert_eq!(store.city_popup("1").await, yk);
        assert_ne!(store.city_popup("3501").await, store.city_popup("1").await);

        store.reset_city_scope("3501", "all").await.unwrap();
        assert_eq!(store.city_popup("3501").await, sby);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn extracts_gist_inline_and_truncated_raw_url() {
        let inline_payload = serde_json::json!({
            "files": {
                "admin_overrides.json": {
                    "truncated": false,
                    "content": "{\"menu_links\":[]}",
                    "raw_url": "https://gist.githubusercontent.com/example/raw"
                }
            }
        });
        assert_eq!(
            extract_gist_content(&inline_payload, "admin_overrides.json"),
            Some(GistContent::Inline("{\"menu_links\":[]}".into()))
        );

        let truncated_payload = serde_json::json!({
            "files": {
                "admin_overrides.json": {
                    "truncated": true,
                    "content": "partial",
                    "raw_url": "https://gist.githubusercontent.com/example/raw-full"
                }
            }
        });
        assert_eq!(
            extract_gist_content(&truncated_payload, "admin_overrides.json"),
            Some(GistContent::RawUrl(
                "https://gist.githubusercontent.com/example/raw-full".into()
            ))
        );

        assert_eq!(
            extract_gist_content(&truncated_payload, "missing.json"),
            None
        );
    }

    #[test]
    fn resolves_leg_endpoints_with_accurate_direction_flag() {
        let mut data = AdminData::default();
        data.cities.insert(
            "3501".into(),
            CityOverrides {
                added_corridors: vec![CustomCorridor {
                    id: "edit-r2".into(),
                    kor: "2".into(),
                    source_kor: Some("R2".into()),
                    route_name: "Kejawan-UNESA".into(),
                    via: None,
                    origin: "Kejawan".into(),
                    toward: "UNESA".into(),
                    jam_operasional: None,
                    color: "#009973".into(),
                    pref: "3501".into(),
                    points_a: None,
                    points_b: None,
                    group: None,
                }],
                ..Default::default()
            },
        );
        let raw_corridors = vec![json!({
            "kor": "R2",
            "origin": "Halte Kejawan Putih",
            "toward": "Halte Unesa"
        })];

        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "R2",
                "Kejawan",
                "UNESA"
            ),
            (
                "R2".into(),
                "Halte Kejawan Putih".into(),
                "Halte Unesa".into(),
                "a"
            )
        );
        assert_eq!(
            resolve_upstream_leg_endpoints_with_dir(
                &raw_corridors,
                &data,
                "3501",
                "R2",
                "UNESA",
                "Kejawan"
            ),
            (
                "R2".into(),
                "Halte Unesa".into(),
                "Halte Kejawan Putih".into(),
                "b"
            )
        );
    }

    #[test]
    fn custom_leg_stop_order_reorders_duplicates_omits_extras_and_marks_bold() {
        let mut data = AdminData::default();
        let mut leg_stop_orders = HashMap::new();
        leg_stop_orders.insert(
            "FD8|a".into(),
            vec!["tow".into(), "tij".into(), "tow".into()],
        );
        leg_stop_orders.insert("FD8|b".into(), vec!["tij".into(), "tow".into()]);
        data.cities.insert(
            "3501".into(),
            CityOverrides {
                leg_stop_orders,
                bold_stops: vec!["tij".into()],
                ..Default::default()
            },
        );

        let raw_stops = vec![
            json!({ "sh_id": "tow", "sh_name": "TOW", "kor": "FD8" }),
            json!({ "sh_id": "tij", "sh_name": "TIJ", "kor": "FD8" }),
            json!({ "sh_id": "extra", "sh_name": "Extra", "kor": "FD8" }),
        ];

        let mut payload_a = json!({
            "data": [
                { "sh_id": "tow", "sh_name": "TOW", "kor": "FD8" },
                { "sh_id": "tow", "sh_name": "TOW", "kor": "FD8" },
                { "sh_id": "tij", "sh_name": "TIJ", "kor": "FD8" },
                { "sh_id": "extra", "sh_name": "Extra", "kor": "FD8" }
            ]
        });
        apply_leg_stop_overrides_full(&mut payload_a, &data, "3501", "FD8", "a", "UNESA", &raw_stops);
        assert_eq!(payload_a["custom_order"], true);
        let ids_a: Vec<&str> = payload_a["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["sh_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids_a, vec!["tow", "tij", "tow"]);
        assert_eq!(payload_a["data"][1]["bold"], true);
        assert!(payload_a["data"][0].get("bold").is_none());

        let mut payload_b = json!({
            "data": [
                { "sh_id": "tow", "sh_name": "TOW", "kor": "FD8" },
                { "sh_id": "tij", "sh_name": "TIJ", "kor": "FD8" },
                { "sh_id": "extra", "sh_name": "Extra", "kor": "FD8" }
            ]
        });
        apply_leg_stop_overrides_full(&mut payload_b, &data, "3501", "FD8", "b", "TOW", &raw_stops);
        assert_eq!(payload_b["custom_order"], true);
        let ids_b: Vec<&str> = payload_b["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["sh_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids_b, vec!["tij", "tow"]);
        assert_eq!(payload_b["data"][0]["bold"], true);
    }

    #[tokio::test]
    async fn duplicate_custom_stops_with_same_name_get_unique_ids() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("suroboyo-dup-stop-{nanos}.json"));
        let store = AdminStore::load(path.clone()).await;

        let make_stop = || CustomStop {
            sh_id: String::new(),
            sh_name: "Halte Kembar".into(),
            sh_lat: -7.25,
            sh_lng: 112.75,
            kor: "R1".into(),
            in_koridor: "R1".into(),
            color_koridor: "#ff0000".into(),
            color: "#ff0000".into(),
            toward: "Purabaya".into(),
        };

        let ov1 = store.upsert_stop("3501", make_stop()).await.unwrap();
        let ov2 = store.upsert_stop("3501", make_stop()).await.unwrap();
        assert_eq!(ov1.added_stops.len(), 1);
        assert_eq!(ov2.added_stops.len(), 2);
        assert_ne!(ov2.added_stops[0].sh_id, ov2.added_stops[1].sh_id);
        assert_eq!(ov2.added_stops[0].sh_name, "Halte Kembar");
        assert_eq!(ov2.added_stops[1].sh_name, "Halte Kembar");

        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn corridor_termini_override_set_empty_and_reset() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("manabus-termini-{nanos}.json"));
        let store = AdminStore::load(path.clone()).await;

        let ov = store
            .set_corridor_termini(
                "63",
                "K2",
                Some(vec!["001".into(), " 002 ".into(), "001".into()]),
            )
            .await
            .unwrap();
        assert_eq!(ov.corridor_termini.get("K2").cloned().unwrap(), vec!["001", "002"]);

        let mut payload = json!({
            "data": [{ "id": "1", "kor": "K2", "route_name": "KBP - Alun-Alun" }]
        });
        let data = AdminData {
            cities: HashMap::from([("63".into(), ov)]),
            menu_links: vec![],
        };
        apply_corridor_overrides(&mut payload, &data, "63");
        assert_eq!(payload["data"][0]["termini"], json!(["001", "002"]));

        let ov_empty = store
            .set_corridor_termini("63", "K2", Some(vec![]))
            .await
            .unwrap();
        let mut payload_empty = json!({
            "data": [{ "id": "1", "kor": "K2", "route_name": "KBP - Alun-Alun" }]
        });
        let data_empty = AdminData {
            cities: HashMap::from([("63".into(), ov_empty)]),
            menu_links: vec![],
        };
        apply_corridor_overrides(&mut payload_empty, &data_empty, "63");
        assert_eq!(payload_empty["data"][0]["termini"], json!([]));

        let ov_reset = store.set_corridor_termini("63", "K2", None).await.unwrap();
        assert!(!ov_reset.corridor_termini.contains_key("K2"));

        let _ = std::fs::remove_file(&path);
    }
}
