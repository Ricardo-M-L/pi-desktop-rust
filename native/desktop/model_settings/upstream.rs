//! Resolve the same models.dev metadata used by the Electron model editor.
use crate::latest::Latest;
use eframe::egui;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{collections::HashMap, path::Path, sync::LazyLock};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Snapshot {
    pub source: String,
    pub models: Vec<Spec>,
    pub updated_at: i64,
    pub stale: bool,
    pub error: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spec {
    pub id: String,
    pub normalized_id: String,
    pub canonical_id: String,
    pub name: String,
    pub provider_id: String,
    pub provider_name: String,
    pub provider_api: String,
    pub release_date: String,
    pub reasoning: bool,
    pub thinking_levels: Vec<String>,
    pub input: Vec<String>,
    pub context_window: Option<u64>,
    pub max_tokens: Option<u64>,
    pub cost: Option<Value>,
}

static CONTEXT_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\d+[km]\]$").unwrap());
static VERSION_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-(?:20\d{2}-?\d{2}-?\d{2}|latest|preview)$").unwrap());
static REASONING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(o\d|gpt-5|claude-opus|claude-sonnet-4|deepseek-reasoner|deepseek-r1|qwq|think|glm-5|kimi-k2)").unwrap()
});
static VISION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(vision|gpt-4o|gpt-4\.1|gpt-5|gemini|claude-3|claude-4|claude-sonnet-4|claude-opus-4|vl|image)").unwrap()
});

fn normalize(s: &str) -> String {
    let id = s
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let id = id.trim().to_lowercase().replace('@', "-");
    CONTEXT_SUFFIX.replace(&id, "").trim().to_owned()
}
fn host(s: &str) -> String {
    url::Url::parse(s)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|s| s.to_lowercase().trim_start_matches("www.").to_owned())
        })
        .unwrap_or_default()
}
fn same_provider(hint: &str, provider: &str) -> bool {
    provider.eq_ignore_ascii_case(hint)
        || match hint {
            "moonshot" => provider.starts_with("moonshotai"),
            "zhipu" => provider.starts_with("zhipuai"),
            "gemini" => provider == "google",
            "qwen" => provider.starts_with("alibaba"),
            "minimax" => provider.starts_with("minimax"),
            _ => false,
        }
}

struct Indexed {
    direct: String,
    canonical: String,
    stripped: String,
    host: String,
    richness: u8,
}
#[derive(Default)]
pub struct Catalog {
    pub snapshot: Snapshot,
    index: Vec<Indexed>,
    // IDs, aliases and undated variants share a lookup to avoid scanning every model on each frame.
    candidates: HashMap<String, Vec<usize>>,
}
impl Catalog {
    fn new(snapshot: Snapshot) -> Self {
        let mut candidates: HashMap<String, Vec<usize>> = HashMap::new();
        let mut index = Vec::with_capacity(snapshot.models.len());
        for (i, spec) in snapshot.models.iter().enumerate() {
            let direct = spec.id.to_lowercase();
            let canonical = normalize(&spec.canonical_id);
            let stripped = VERSION_SUFFIX
                .replace(&spec.normalized_id, "")
                .trim()
                .to_owned();
            for key in [&direct, &spec.normalized_id, &canonical, &stripped] {
                if !key.is_empty() {
                    let rows = candidates.entry(key.clone()).or_default();
                    if rows.last() != Some(&i) {
                        rows.push(i);
                    }
                }
            }
            let richness = 3 * u8::from(spec.context_window.is_some_and(|n| n > 0))
                + 2 * u8::from(spec.max_tokens.is_some_and(|n| n > 0))
                + 3 * u8::from(spec.cost.is_some())
                + u8::from(spec.reasoning)
                + u8::from(!spec.thinking_levels.is_empty())
                + u8::from(spec.vision())
                + u8::from(!spec.release_date.is_empty())
                + 4 * u8::from(
                    spec.canonical_id.is_empty()
                        || spec
                            .canonical_id
                            .starts_with(&format!("{}/", spec.provider_id)),
                );
            index.push(Indexed {
                direct,
                canonical,
                stripped,
                richness: richness.min(9),
                host: host(&spec.provider_api),
            });
        }
        Self {
            snapshot,
            index,
            candidates,
        }
    }
    pub fn resolve(&self, id: &str, provider: &str, base_url: &str) -> Option<&Spec> {
        let raw = id.trim().to_lowercase();
        let norm = normalize(id);
        if norm.is_empty() {
            return None;
        }
        let stripped = VERSION_SUFFIX.replace(&norm, "");
        let provider = provider.trim().to_lowercase();
        let endpoint = host(base_url);
        let mut best: Option<(u16, usize)> = None;
        for key in [raw.as_str(), norm.as_str(), stripped.as_ref()] {
            for &i in self.candidates.get(key).into_iter().flatten() {
                let spec = &self.snapshot.models[i];
                let row = &self.index[i];
                let same = same_provider(&provider, &spec.provider_id)
                    || (!endpoint.is_empty() && endpoint == row.host);
                let rank: u16 = if row.direct == raw {
                    if same { 100 } else { 85 }
                } else if spec.normalized_id == norm {
                    if same { 95 } else { 80 }
                } else if row.canonical == norm {
                    if same { 90 } else { 75 }
                } else if stripped.len() >= 4 && row.stripped == stripped {
                    if same { 70 } else { 58 }
                } else {
                    continue;
                };
                let score = rank * 10 + u16::from(row.richness);
                if best.is_none_or(|(prev, idx)| score > prev || (score == prev && i < idx)) {
                    best = Some((score, i));
                }
            }
        }
        best.map(|(_, i)| &self.snapshot.models[i])
    }
}

impl Spec {
    fn vision(&self) -> bool {
        self.input.iter().any(|s| s == "image")
    }
    fn thinking(&self) -> Value {
        if self.thinking_levels.is_empty() {
            return json!({"xhigh":"xhigh","max":"max"});
        }
        Value::Object(
            self.thinking_levels
                .iter()
                .map(|s| (s.clone(), Value::from(s.as_str())))
                .collect(),
        )
    }
    pub fn fill(&self, row: &mut Map<String, Value>, overwrite: bool) -> bool {
        let mut changed = false;
        let mut set = |key: &str, value: Value, missing: fn(&Map<String, Value>, &str) -> bool| {
            if (overwrite || missing(row, key)) && row.get(key) != Some(&value) {
                if value.is_null() {
                    changed |= row.remove(key).is_some();
                } else {
                    row.insert(key.to_owned(), value);
                    changed = true;
                }
            }
        };
        if !self.name.is_empty() {
            set("name", self.name.as_str().into(), |r, k| {
                r.get(k).and_then(Value::as_str).is_none_or(str::is_empty)
                    || r.get(k) == r.get("id")
            });
        }
        for (key, value) in [
            ("contextWindow", self.context_window),
            ("maxTokens", self.max_tokens),
        ] {
            if let Some(value) = value {
                set(key, value.into(), |r, k| {
                    r.get(k).is_none_or(Value::is_null)
                });
            }
        }
        set(
            "reasoning",
            if self.reasoning {
                true.into()
            } else {
                Value::Null
            },
            |r, k| !r.contains_key(k),
        );
        if let Some(cost) = &self.cost {
            set("cost", cost.clone(), |r, k| {
                r.get(k).is_none_or(Value::is_null)
            });
        }
        if self.reasoning {
            set("thinkingLevelMap", self.thinking(), |r, k| {
                r.get(k).is_none_or(Value::is_null)
            });
        }
        let current = row.get("input").and_then(Value::as_array);
        if overwrite
            || current.is_none()
            || (self.vision() && !current.is_some_and(|v| v.iter().any(|v| v == "image")))
        {
            let value = if self.vision() {
                json!(["text", "image"])
            } else {
                json!(["text"])
            };
            if row.get("input") != Some(&value) {
                row.insert("input".into(), value);
                changed = true;
            }
        }
        changed
    }
}
pub fn new_entry(id: &str, spec: Option<&Spec>) -> Map<String, Value> {
    let mut row = Map::from_iter([("id".into(), id.into()), ("name".into(), id.into())]);
    if let Some(spec) = spec {
        spec.fill(&mut row, true);
    } else {
        row.insert(
            "input".into(),
            if VISION.is_match(id) {
                json!(["text", "image"])
            } else {
                json!(["text"])
            },
        );
        if REASONING.is_match(&normalize(id)) {
            row.insert("reasoning".into(), true.into());
            row.insert(
                "thinkingLevelMap".into(),
                json!({"xhigh":"xhigh","max":"max"}),
            );
        }
    }
    row
}

pub enum Operation {
    Read,
    Refresh(bool),
}
pub fn worker(ctx: &egui::Context, agent: &Path, desktop: &Path) -> Latest<Operation, Catalog> {
    let agent = agent.to_owned();
    let dir = desktop.to_owned();
    Latest::start(ctx, move |op, cancelled| {
        let snapshot: Snapshot = match op {
            Operation::Read => {
                let path = dir.join("models-dev-catalog-cache.json");
                let mut cached = std::fs::File::open(path)
                    .ok()
                    .and_then(|f| {
                        serde_json::from_reader::<_, Snapshot>(std::io::BufReader::new(f)).ok()
                    })
                    .filter(|s| s.source == "models.dev")
                    .unwrap_or_default();
                cached.stale = cached.models.is_empty()
                    || chrono::Utc::now()
                        .timestamp_millis()
                        .saturating_sub(cached.updated_at)
                        >= 86_400_000;
                cached
            }
            Operation::Refresh(force) => super::service::invoke(
                &agent,
                &json!({"operation":"upstream","dataDir":dir,"force":force}),
                cancelled,
            )?,
        };
        Ok(Catalog::new(snapshot))
    })
}

pub struct Suggestion {
    pub id: String,
    pub name: String,
    pub source: String,
    pub context: Option<u64>,
    pub output: Option<u64>,
    pub added: bool,
    score: u16,
}
struct Search<'a> {
    query: String,
    norm: String,
    tokens: Vec<String>,
    existing: std::collections::HashSet<&'a str>,
}
impl Search<'_> {
    fn score(&self, id: &str, name: &str, same: bool, bonus: u16) -> Option<u16> {
        if self.query.is_empty() {
            return Some(bonus + if same { 40 } else { 0 });
        }
        let low = id.to_lowercase();
        let norm = normalize(id);
        let name = name.to_lowercase();
        let q = self.query.as_str();
        let score = if low == q || norm == self.norm {
            120
        } else if low.starts_with(q) || norm.starts_with(&self.norm) {
            95
        } else if low.contains(q) || norm.contains(&self.norm) {
            72
        } else if name.contains(q) {
            60
        } else if self.tokens.len() > 1
            && self
                .tokens
                .iter()
                .all(|t| low.contains(t) || name.contains(t))
        {
            64
        } else {
            return None;
        };
        Some(score + bonus + if same { 22 } else { 0 })
    }
}
impl Catalog {
    pub fn suggestions(
        &self,
        query: &str,
        provider: &str,
        url: &str,
        remote: &[String],
        sdk: &[super::service::Provider],
        configured: &[Value],
    ) -> Vec<Suggestion> {
        let query = query.trim().to_lowercase();
        let search = Search {
            norm: normalize(&query),
            tokens: query.split_whitespace().map(str::to_owned).collect(),
            query,
            existing: configured.iter().filter_map(|r| r["id"].as_str()).collect(),
        };
        let mut results: HashMap<(bool, String), Suggestion> = HashMap::new();
        for id in remote {
            let spec = self.resolve(id, provider, url);
            let name = spec.map_or(id.as_str(), |s| s.name.as_str());
            if let Some(score) = search.score(id, name, true, 30) {
                results.insert(
                    (true, id.to_lowercase()),
                    Suggestion {
                        id: id.clone(),
                        name: name.into(),
                        source: "remote".into(),
                        context: spec.and_then(|s| s.context_window),
                        output: spec.and_then(|s| s.max_tokens),
                        added: search.existing.contains(id.as_str()),
                        score,
                    },
                );
            }
        }
        let endpoint = host(url);
        let hint = provider.to_lowercase();
        for (spec, idx) in self.snapshot.models.iter().zip(&self.index) {
            let same = same_provider(&hint, &spec.provider_id)
                || (!endpoint.is_empty() && endpoint == idx.host);
            let bonus = if spec.release_date.as_str() >= "2025-06" {
                20
            } else {
                12
            };
            let Some(score) = search.score(&spec.id, &spec.name, same, bonus) else {
                continue;
            };
            let exact = (true, idx.direct.clone());
            let key = if results.contains_key(&exact) {
                exact
            } else {
                (false, spec.normalized_id.clone())
            };
            if results.get(&key).is_none_or(|prev| score > prev.score) {
                results.insert(
                    key,
                    Suggestion {
                        id: spec.id.clone(),
                        name: spec.name.clone(),
                        source: "models.dev".into(),
                        context: spec.context_window,
                        output: spec.max_tokens,
                        added: search.existing.contains(spec.id.as_str()),
                        score,
                    },
                );
            }
        }
        for p in sdk {
            for m in &p.models {
                let name = m.name.as_deref().unwrap_or(&m.id);
                let Some(score) = search.score(&m.id, name, p.id.eq_ignore_ascii_case(provider), 6)
                else {
                    continue;
                };
                let key = (false, normalize(&m.id));
                if !results.contains_key(&(true, m.id.to_lowercase()))
                    && !results.contains_key(&key)
                {
                    results.insert(
                        key,
                        Suggestion {
                            id: m.id.clone(),
                            name: name.into(),
                            source: format!("SDK · {}", p.id),
                            context: m.context_window,
                            output: m.max_output,
                            added: search.existing.contains(m.id.as_str()),
                            score,
                        },
                    );
                }
            }
        }
        let mut rows: Vec<_> = results.into_values().collect();
        rows.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.added.cmp(&b.added))
                .then_with(|| a.id.cmp(&b.id))
        });
        rows.truncate(24);
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upstream_resolution_prioritizes_provider_and_fills_only_matching_fields() {
        let c = Catalog::new(serde_json::from_value(json!({"models":[
            {"id":"alpha-5","normalizedId":"alpha-5","name":"Relay","providerId":"relay","contextWindow":80},
            {"id":"alpha-5","normalizedId":"alpha-5","name":"Direct","providerId":"google","providerApi":"https://one.invalid/v1","input":["text","image"],"contextWindow":200,"maxTokens":19,"reasoning":true,"thinkingLevels":["low","high"],"cost":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0}},
            {"id":"another-name","normalizedId":"another-name","canonicalId":"official/alpha-alias","providerId":"relay"}
        ]})).unwrap());
        for (id, provider, url) in [
            ("proxy/alpha-5:fast", "gemini", ""),
            ("alpha-5-20250301", "unknown", "https://one.invalid/v2"),
        ] {
            let spec = c.resolve(id, provider, url).unwrap();
            assert_eq!(spec.name, "Direct");
            let mut row =
                json!({"id":id,"name":"Custom","contextWindow":64,"compat":{"private":1}})
                    .as_object()
                    .unwrap()
                    .clone();
            assert!(spec.fill(&mut row, false));
            assert_eq!(row["contextWindow"], 64);
            assert_eq!(row["name"], "Custom");
            assert_eq!(row["maxTokens"], 19);
            assert_eq!(row["thinkingLevelMap"], json!({"low":"low","high":"high"}));
            assert_eq!(row["compat"], json!({"private":1}));
            assert!(!spec.fill(&mut row, false));
            assert!(spec.fill(&mut row, true));
            assert_eq!(row["contextWindow"], 200);
        }
        assert_eq!(
            c.resolve("alpha-alias", "x", "").unwrap().id,
            "another-name"
        );
        let remote = vec!["proxy/alpha-5".to_string()];
        let options = c.suggestions("alpha", "gemini", "", &remote, &[], &[]);
        assert_eq!(options[0].id, remote[0]);
        assert_eq!(options[0].context, Some(200));
        assert!(c.resolve("other", "relay", "").is_none());
        assert_eq!(
            new_entry("local/gpt-5", None)["input"],
            json!(["text", "image"])
        );
    }
}
