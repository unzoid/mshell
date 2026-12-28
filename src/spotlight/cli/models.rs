//! Model names are discovered at runtime. "Fastest" is an intent, so a saved
//! selection can track new releases without pinning a specific model version.
use super::{Choice, Provider, Value, env, fs, home, valid_model};
use std::sync::Mutex;

pub const FASTEST: &str = "@fastest";
pub const LEVELS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
const COMMON: &[&str] = &["low", "medium", "high", "xhigh", "max"];

pub fn effort_name(id: &str) -> &'static str {
    match id {
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        "max" => "Max",
        "ultra" => "Ultra",
        _ => "CLI default",
    }
}

#[derive(Clone)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub levels: Vec<&'static str>,
    // Some Antigravity installations publish separate model IDs per effort.
    variants: Vec<(&'static str, String)>,
    speed: u8,
}

impl Model {
    fn new(id: &str, name: &str, speed: u8) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            levels: COMMON.to_vec(),
            variants: vec![],
            speed,
        }
    }
    pub fn matches(&self, id: &str) -> bool {
        self.id == id || self.variants.iter().any(|(_, v)| v == id)
    }
    pub fn variant(&self, effort: &str) -> &str {
        self.variants
            .iter()
            .find(|(e, _)| *e == effort)
            .map_or(&self.id, |(_, id)| id.as_str())
    }
}

#[derive(Default, Clone)]
pub struct Catalog(pub Vec<Model>);
static AGY: Mutex<Option<Catalog>> = Mutex::new(None);

fn speed_hint(description: &str) -> u8 {
    let lower = description.to_ascii_lowercase();
    let has = |patterns: &[&str]| patterns.iter().any(|s| lower.contains(s));
    if has(&["legacy", "previous generation", "deprecated"]) {
        0
    } else if has(&[
        "fastest",
        "low latency",
        "low-latency",
        "flash",
        "fast and affordable",
    ]) {
        2
    } else if has(&["fast", "quick"]) {
        1
    } else {
        0
    }
}

impl Catalog {
    pub fn for_provider(provider: Provider) -> Self {
        match provider {
            Provider::Codex => env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| home().map(|p| p.join(".codex")))
                .and_then(|p| fs::read(p.join("models_cache.json")).ok())
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .map(|v| Self::codex(&v))
                .unwrap_or_default(),
            Provider::Claude => Self(vec![
                Model::new("haiku", "Haiku", 2),
                Model::new("sonnet", "Sonnet", 0),
                Model::new("opus", "Opus", 0),
            ]),
            Provider::Antigravity => AGY.lock().unwrap().clone().unwrap_or_default(),
        }
    }

    fn codex(v: &Value) -> Self {
        Self(
            v["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|row| {
                    let id = row["slug"].as_str()?;
                    if row["visibility"] != "list" || id.is_empty() || !valid_model(id) {
                        return None;
                    }
                    let mut model = Model::new(
                        id,
                        row["display_name"].as_str().unwrap_or(id),
                        speed_hint(row["description"].as_str().unwrap_or_default()),
                    );
                    if let Some(levels) = row["supported_reasoning_levels"].as_array() {
                        model.levels = LEVELS
                            .iter()
                            .copied()
                            .filter(|e| levels.iter().any(|l| l["effort"] == **e))
                            .collect();
                    }
                    Some(model)
                })
                .collect(),
        )
    }

    pub fn antigravity(lines: &str) -> Self {
        let mut models = Vec::<Model>::new();
        for line in lines.lines() {
            let Some((id, title)) = line.split_once('\t') else {
                continue;
            };
            if id.is_empty() || !valid_model(id) {
                continue;
            }
            let name = title.trim();
            let speed = speed_hint(name);
            if let Some((_, suffix)) = id.rsplit_once('-')
                && let Some(&level) = LEVELS.iter().find(|&&e| e == suffix)
                && let Some((base, label)) = name.rsplit_once(" (")
                && label.trim_end_matches(')').eq_ignore_ascii_case(level)
            {
                let idx = models
                    .iter()
                    .position(|m| m.name == base && !m.variants.is_empty())
                    .unwrap_or_else(|| {
                        let mut model = Model::new(id, base, speed.max(1));
                        model.levels.clear();
                        models.push(model);
                        models.len() - 1
                    });
                let m = &mut models[idx];
                if !m.levels.contains(&level) {
                    m.levels.push(level);
                    m.levels.sort_by_key(|e| LEVELS.iter().position(|l| l == e));
                    m.variants.push((level, id.into()));
                }
            } else {
                models.push(Model::new(id, name, speed));
            }
        }
        Self(models)
    }

    pub fn remember(&self) {
        if !self.0.is_empty() {
            *AGY.lock().unwrap() = Some(self.clone());
        }
    }

    pub fn find(&self, id: &str) -> Option<&Model> {
        if id == FASTEST {
            // Keep the CLI's order for ties. Never enable a paid fast tier.
            self.0
                .iter()
                .filter(|m| m.speed > 0)
                .min_by_key(|m| std::cmp::Reverse(m.speed))
        } else {
            self.0.iter().find(|m| m.matches(id))
        }
    }

    pub fn levels(&self, id: &str) -> &[&'static str] {
        self.find(id).map_or(COMMON, |m| &m.levels)
    }

    pub fn resolve(&self, choice: &Choice) -> (String, &'static str) {
        let levels = self.levels(&choice.model);
        let effort = if choice.effort.is_empty() || levels.contains(&choice.effort) {
            choice.effort
        } else {
            levels.first().copied().unwrap_or_default()
        };
        let id = match self.find(&choice.model) {
            Some(m) => m.variant(effort).to_owned(),
            None if choice.model == FASTEST => String::new(),
            None => choice.model.clone(),
        };
        (id, effort)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn fast_is_resolved_from_the_visible_catalog() {
        let c = Catalog::codex(&json!({"models":[
            {"slug":"legacy","visibility":"list","description":"Legacy fast model"},
            {"slug":"hidden","visibility":"hide","description":"Fastest"},
            {"slug":"new","visibility":"list","description":"Fast and affordable model",
                "supported_reasoning_levels":[{"effort":"medium"},{"effort":"high"}]},
            {"slug":"first","visibility":"list","description":"Fast model"}
        ]}));
        let mut choice = Choice::fastest(Provider::Codex);
        assert_eq!(c.resolve(&choice), ("new".into(), "medium"));
        assert_eq!(Catalog::default().resolve(&choice), ("".into(), "low"));
        choice.model = "first".into();
        assert_eq!(c.resolve(&choice).0, "first");
    }

    #[test]
    fn antigravity_uses_only_advertised_variants() {
        let c = Catalog::antigravity("m-high\tModel (High)\nm-low\tModel (Low)\nother\tOther\n");
        assert_eq!(c.0.len(), 2);
        let mut choice = Choice::fastest(Provider::Antigravity);
        assert_eq!(c.resolve(&choice), ("m-low".into(), "low"));
        choice.model = "m-low".into();
        choice.effort = "high";
        assert_eq!(c.resolve(&choice), ("m-high".into(), "high"));
    }
}
