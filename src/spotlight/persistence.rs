//! Atomic JSON state persistence (`%LOCALAPPDATA%\glass-shell\spotlight_state.json`)
//! for frecency, pins, quick keys/aliases, clipboard history, custom snippets,
//! custom quicklinks, and recent emojis. Uses `serde_json::Value` (zero extra deps).

use super::quicklinks::Quicklink;
use super::snippets::Snippet;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub const MAX_PERSISTED_CLIPBOARD: usize = 100;
pub const MAX_RECENT_EMOJIS: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrecencyRecord {
    pub count: u32,
    pub last_used_secs: u64,
    pub query_boosts: HashMap<String, u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistedClipboardItem {
    pub id: u64,
    pub title: String,
    pub kind_tag: String, // "text" | "url" | "color"
    pub color_rgb: Option<[u8; 3]>,
    pub copy_text: String,
    pub source_app: String,
    pub source_badge: String,
    pub timestamp_label: String,
    pub pinned: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PersistedState {
    pub frecency: HashMap<String, FrecencyRecord>,
    pub pinned: Vec<String>,
    pub quick_keys: HashMap<String, String>,
    pub clipboard: Vec<PersistedClipboardItem>,
    /// `None` means snippets have never been persisted yet (seed defaults).
    pub snippets: Option<Vec<Snippet>>,
    pub custom_quicklinks: Vec<Quicklink>,
    pub recent_emojis: Vec<String>,
}

impl PersistedState {
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(
            PathBuf::from(base)
                .join("glass-shell")
                .join("spotlight_state.json"),
        )
    }

    pub fn load_default() -> Self {
        Self::default_path()
            .and_then(|p| Self::load_from(&p).ok())
            .unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn save_default(&self) {
        if let Some(path) = Self::default_path() {
            let _ = self.save_to(&path);
        }
    }

    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let text = fs::read_to_string(path)?;
        let root: Value = serde_json::from_str(&text)?;
        Ok(Self::from_json(&root))
    }

    /// Atomic write via sibling `.tmp` file + rename.
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let payload = serde_json::to_string_pretty(&self.to_json())?;
        fs::write(&tmp, payload)?;
        if let Err(err) = fs::rename(&tmp, path) {
            // Fallback on Windows if target is locked momentarily.
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).map_err(|_| err)?;
        }
        Ok(())
    }

    pub fn record_use(&mut self, item_id: &str, query: &str, now_secs: u64) {
        let rec = self.frecency.entry(item_id.to_string()).or_default();
        rec.count = rec.count.saturating_add(1);
        rec.last_used_secs = now_secs;
        let q = query.trim().to_ascii_lowercase();
        if !q.is_empty() && q.len() <= 32 {
            let hits = rec.query_boosts.entry(q).or_insert(0);
            *hits = hits.saturating_add(1);
            if rec.query_boosts.len() > 16
                && let Some(min_k) = rec
                    .query_boosts
                    .iter()
                    .min_by_key(|(_, v)| *v)
                    .map(|(k, _)| k.clone())
            {
                rec.query_boosts.remove(&min_k);
            }
        }
    }

    pub fn frecency_bonus(&self, item_id: &str, query: &str, now_secs: u64) -> i32 {
        let Some(rec) = self.frecency.get(item_id) else {
            return 0;
        };
        let age = now_secs.saturating_sub(rec.last_used_secs);
        let decay = if age < 3600 {
            4.0
        } else if age < 86_400 {
            2.4
        } else if age < 7 * 86_400 {
            1.5
        } else {
            1.0
        };
        let base = ((rec.count as f64 + 1.0).ln() * 35.0 * decay).round() as i32;
        let q = query.trim().to_ascii_lowercase();
        let q_boost = if q.is_empty() {
            0
        } else {
            rec.query_boosts
                .get(&q)
                .map(|&n| (n as i32 * 65).min(280))
                .unwrap_or(0)
        };
        base.min(220) + q_boost
    }

    pub fn is_pinned(&self, item_id: &str) -> bool {
        self.pinned.iter().any(|p| p == item_id)
    }

    pub fn toggle_pin(&mut self, item_id: &str) -> bool {
        if let Some(pos) = self.pinned.iter().position(|p| p == item_id) {
            self.pinned.remove(pos);
            false
        } else {
            self.pinned.insert(0, item_id.to_string());
            true
        }
    }

    pub fn record_recent_emoji(&mut self, glyph: &str) {
        self.recent_emojis.retain(|g| g != glyph);
        self.recent_emojis.insert(0, glyph.to_string());
        self.recent_emojis.truncate(MAX_RECENT_EMOJIS);
    }

    fn to_json(&self) -> Value {
        let mut frec_map = Map::new();
        for (id, rec) in &self.frecency {
            let mut qb = Map::new();
            for (q, c) in &rec.query_boosts {
                qb.insert(q.clone(), json!(c));
            }
            frec_map.insert(
                id.clone(),
                json!({
                    "count": rec.count,
                    "last_used_secs": rec.last_used_secs,
                    "query_boosts": qb,
                }),
            );
        }

        let mut qk_map = Map::new();
        for (id, key) in &self.quick_keys {
            qk_map.insert(id.clone(), json!(key));
        }

        let clip_arr: Vec<Value> = self
            .clipboard
            .iter()
            .take(MAX_PERSISTED_CLIPBOARD)
            .map(|c| {
                json!({
                    "id": c.id,
                    "title": c.title,
                    "kind_tag": c.kind_tag,
                    "color_rgb": c.color_rgb.map(|[r, g, b]| json!([r, g, b])),
                    "copy_text": c.copy_text,
                    "source_app": c.source_app,
                    "source_badge": c.source_badge,
                    "timestamp_label": c.timestamp_label,
                    "pinned": c.pinned,
                })
            })
            .collect();

        let snips_val = match &self.snippets {
            None => Value::Null,
            Some(list) => Value::Array(
                list.iter()
                    .map(|s| {
                        json!({
                            "id": s.id,
                            "title": s.title,
                            "keyword": s.keyword,
                            "content": s.content,
                        })
                    })
                    .collect(),
            ),
        };

        let ql_arr: Vec<Value> = self
            .custom_quicklinks
            .iter()
            .map(|q| {
                json!({
                    "id": q.id,
                    "name": q.name,
                    "keyword": q.keyword,
                    "url_template": q.url_template,
                })
            })
            .collect();

        json!({
            "version": 1,
            "frecency": frec_map,
            "pinned": self.pinned,
            "quick_keys": qk_map,
            "clipboard": clip_arr,
            "snippets": snips_val,
            "custom_quicklinks": ql_arr,
            "recent_emojis": self.recent_emojis,
        })
    }

    fn from_json(root: &Value) -> Self {
        let mut out = Self::default();

        if let Some(obj) = root.get("frecency").and_then(Value::as_object) {
            for (id, v) in obj {
                let count = v.get("count").and_then(Value::as_u64).unwrap_or(0) as u32;
                let last_used_secs = v.get("last_used_secs").and_then(Value::as_u64).unwrap_or(0);
                let mut query_boosts = HashMap::new();
                if let Some(qb) = v.get("query_boosts").and_then(Value::as_object) {
                    for (q, c) in qb {
                        if let Some(n) = c.as_u64() {
                            query_boosts.insert(q.clone(), n as u32);
                        }
                    }
                }
                out.frecency.insert(
                    id.clone(),
                    FrecencyRecord {
                        count,
                        last_used_secs,
                        query_boosts,
                    },
                );
            }
        }

        if let Some(arr) = root.get("pinned").and_then(Value::as_array) {
            out.pinned = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }

        if let Some(obj) = root.get("quick_keys").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    out.quick_keys.insert(k.clone(), s.to_string());
                }
            }
        }

        if let Some(arr) = root.get("clipboard").and_then(Value::as_array) {
            for v in arr.iter().take(MAX_PERSISTED_CLIPBOARD) {
                let Some(copy_text) = v.get("copy_text").and_then(Value::as_str) else {
                    continue;
                };
                if copy_text.is_empty() {
                    continue;
                }
                let color_rgb = v
                    .get("color_rgb")
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 3)
                    .and_then(|a| {
                        Some([
                            a[0].as_u64()? as u8,
                            a[1].as_u64()? as u8,
                            a[2].as_u64()? as u8,
                        ])
                    });
                out.clipboard.push(PersistedClipboardItem {
                    id: v.get("id").and_then(Value::as_u64).unwrap_or(0),
                    title: v
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(copy_text)
                        .to_string(),
                    kind_tag: v
                        .get("kind_tag")
                        .and_then(Value::as_str)
                        .unwrap_or("text")
                        .to_string(),
                    color_rgb,
                    copy_text: copy_text.to_string(),
                    source_app: v
                        .get("source_app")
                        .and_then(Value::as_str)
                        .unwrap_or("Windows")
                        .to_string(),
                    source_badge: v
                        .get("source_badge")
                        .and_then(Value::as_str)
                        .unwrap_or("W")
                        .to_string(),
                    timestamp_label: v
                        .get("timestamp_label")
                        .and_then(Value::as_str)
                        .unwrap_or("Saved")
                        .to_string(),
                    pinned: v.get("pinned").and_then(Value::as_bool).unwrap_or(false),
                });
            }
        }

        if let Some(arr) = root.get("snippets").and_then(Value::as_array) {
            let mut snips = Vec::new();
            for v in arr {
                let (Some(id), Some(title), Some(content)) = (
                    v.get("id").and_then(Value::as_str),
                    v.get("title").and_then(Value::as_str),
                    v.get("content").and_then(Value::as_str),
                ) else {
                    continue;
                };
                snips.push(Snippet {
                    id: id.to_string(),
                    title: title.to_string(),
                    keyword: v
                        .get("keyword")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    content: content.to_string(),
                });
            }
            out.snippets = Some(snips);
        }

        if let Some(arr) = root.get("custom_quicklinks").and_then(Value::as_array) {
            for v in arr {
                let (Some(id), Some(name), Some(url_template)) = (
                    v.get("id").and_then(Value::as_str),
                    v.get("name").and_then(Value::as_str),
                    v.get("url_template").and_then(Value::as_str),
                ) else {
                    continue;
                };
                out.custom_quicklinks.push(Quicklink {
                    id: id.to_string(),
                    name: name.to_string(),
                    keyword: v
                        .get("keyword")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    url_template: url_template.to_string(),
                    custom: true,
                });
            }
        }

        if let Some(arr) = root.get("recent_emojis").and_then(Value::as_array) {
            out.recent_emojis = arr
                .iter()
                .filter_map(Value::as_str)
                .take(MAX_RECENT_EMOJIS)
                .map(str::to_string)
                .collect();
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_persistence_round_trips_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spotlight_state.json");

        let mut state = PersistedState::default();
        state.record_use("app:code", "vs", 1_700_000_000);
        state.toggle_pin("app:code");
        state.quick_keys.insert("act:dark".into(), "dm".into());
        state.record_recent_emoji("🚀");
        state.snippets = Some(vec![Snippet {
            id: "s1".into(),
            title: "Greeting".into(),
            keyword: "!hi".into(),
            content: "Hello {date}".into(),
        }]);
        state.custom_quicklinks.push(Quicklink {
            id: "ql:docs".into(),
            name: "Docs".into(),
            keyword: "docs".into(),
            url_template: "https://docs.rs/{query}".into(),
            custom: true,
        });
        state.clipboard.push(PersistedClipboardItem {
            id: 7,
            title: "#FF5733".into(),
            kind_tag: "color".into(),
            color_rgb: Some([255, 87, 51]),
            copy_text: "#FF5733".into(),
            source_app: "Code".into(),
            source_badge: "CO".into(),
            timestamp_label: "1:00 PM".into(),
            pinned: true,
        });

        state.save_to(&path).unwrap();
        let loaded = PersistedState::load_from(&path).unwrap();
        assert_eq!(loaded, state);
        assert!(loaded.frecency_bonus("app:code", "vs", 1_700_000_100) > 100);
    }
}
