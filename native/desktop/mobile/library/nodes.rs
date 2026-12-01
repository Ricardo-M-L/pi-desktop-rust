//! Render saved Pi tool calls in the wire format consumed by the Android client.
use crate::{adapters::Catalog, sessions::Row, storage::Paths};
use serde_json::{Map, Value, json};
use std::{borrow::Cow, cell::OnceCell, path::Path};

pub(super) struct Cards<'a> {
    paths: &'a Paths,
    project: &'a Path,
    catalog: OnceCell<Catalog>,
}
impl<'a> Cards<'a> {
    pub fn new(paths: &'a Paths, project: &'a Path) -> Self {
        Self {
            paths,
            project,
            catalog: OnceCell::new(),
        }
    }

    fn adapter(&self, name: &str) -> Option<&Value> {
        let catalog = self.catalog.get_or_init(|| {
            let base = self
                .paths
                .agent
                .parent()
                .unwrap_or(&self.paths.agent)
                .join("desktop/adapters");
            Catalog::load(&base, Some(self.project))
        });
        catalog.tool(name)?.data.get("toolCard")
    }

    pub fn node(&self, name: &str, args: &Value, result: Option<&Row>) -> (&'static str, Value) {
        self.render(name, args, result, false)
    }

    pub fn render(
        &self,
        name: &str,
        args: &Value,
        result: Option<&Row>,
        running: bool,
    ) -> (&'static str, Value) {
        let details = result.map_or(&Value::Null, |row| &row.details);
        let raw = result.map_or("", |row| row.text.as_str());
        let decoded = decode_output(raw);
        let output = decoded.as_deref().unwrap_or(raw);
        let status = if running {
            "running"
        } else if result.is_some_and(|row| row.failed) {
            "error"
        } else {
            "ok"
        };
        if name.eq_ignore_ascii_case("codemode") {
            return (
                "run",
                super::codemode::render(name, args, details, output, status),
            );
        }
        let string = |key: &str| args[key].as_str().unwrap_or("");
        let path = string("path");
        let lower = name.to_ascii_lowercase();
        let mut preview = Cow::Borrowed(output);
        let mut tail = false;
        let mut limit = 2048;
        let mut field_clipped = false;
        let mut icon = None;
        let (category, template, title, fields, fallback) = match lower.as_str() {
            "bash" | "run_terminal_cmd" => {
                tail = true;
                limit = 4096;
                let command = string("command");
                let mut fields = json!({"command":command});
                if details["exitCode"].is_number() {
                    fields["exitCode"] = details["exitCode"].clone();
                }
                (
                    "run",
                    "bash",
                    label(&first_line(command, 160), name),
                    fields,
                    format!("{name} {}", first_line(command, 80))
                        .trim()
                        .to_owned(),
                )
            }
            "read" => {
                let mut fields = json!({"path":path});
                for key in ["offset", "limit"] {
                    if args[key].is_number() {
                        fields[key] = args[key].clone();
                    }
                }
                (
                    "read",
                    "read",
                    label(path, name),
                    fields,
                    format!("{name} {path}").trim().into(),
                )
            }
            "write" => {
                let content = args["content"].as_str().unwrap_or_else(|| {
                    details
                        .as_str()
                        .or_else(|| details["output"].as_str())
                        .unwrap_or(if details.is_null() { output } else { "" })
                });
                let add = line_count(string("content"));
                preview = Cow::Borrowed(clip(content, 2000, false).0);
                (
                    "write",
                    "write",
                    label(path, name),
                    json!({"path":path,"add":add}),
                    format!("{name} {path} +{add}").trim().into(),
                )
            }
            "edit" => {
                limit = 65536;
                let diff = details["diff"]
                    .as_str()
                    .or_else(|| args["diff"].as_str())
                    .filter(|s| !s.is_empty());
                let (add, del) = if let Some(diff) = diff {
                    preview = Cow::Borrowed(diff);
                    (
                        diff.lines()
                            .filter(|s| s.starts_with('+') && !s.starts_with("+++"))
                            .count(),
                        diff.lines()
                            .filter(|s| s.starts_with('-') && !s.starts_with("---"))
                            .count(),
                    )
                } else {
                    let mut add = 0;
                    let mut del = 0;
                    let mut pairs = Vec::new();
                    for edit in args["edits"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|e| e.is_object())
                    {
                        let old = edit["oldText"].as_str().unwrap_or("");
                        let new = edit["newText"].as_str().unwrap_or("");
                        add += line_count(new);
                        del += line_count(old);
                        let lines = old
                            .split_terminator('\n')
                            .map(|s| format!("-{s}"))
                            .chain(new.split_terminator('\n').map(|s| format!("+{s}")))
                            .collect::<Vec<_>>();
                        if !lines.is_empty() {
                            pairs.push(lines.join("\n"));
                        }
                    }
                    preview = Cow::Owned(pairs.join("\n ...\n"));
                    (add, del)
                };
                (
                    "edit",
                    "edit",
                    label(path, name),
                    json!({"path":path,"add":add,"del":del}),
                    format!("{name} {path} +{add} −{del}").trim().into(),
                )
            }
            "grep" | "ffgrep" | "find" | "fffind" => {
                let pattern = string("pattern");
                let kind = if lower.ends_with("grep") {
                    "grep"
                } else {
                    "find"
                };
                let mut fields = json!({"kind":kind,"pattern":pattern});
                if !path.is_empty() {
                    fields["path"] = json!(path);
                }
                (
                    "search",
                    "search",
                    label(pattern, name),
                    fields,
                    format!("{name} {pattern}").trim().into(),
                )
            }
            _ => {
                let card = self.adapter(name).unwrap_or(&Value::Null);
                let template = card["template"].as_str().unwrap_or("default");
                let category = match (lower.as_str(), template) {
                    ("ls", _) => "search",
                    (_, "hashline") => "edit",
                    _ => "other",
                };
                let (fields, clipped) = mapped_fields(card, args, details, raw);
                field_clipped = clipped;
                icon = card["icon"].as_str().filter(|s| !s.is_empty());
                let title = label(fields["title"].as_str().unwrap_or(""), name);
                (
                    category,
                    if template == "hashline" || template.is_empty() {
                        "default"
                    } else {
                        template
                    },
                    title,
                    fields,
                    name.into(),
                )
            }
        };
        let (preview, clipped) = clip(&preview, limit, tail);
        let mut node = json!({"template":template,"title":title,"status":status,"fields":fields,"fallbackText":fallback});
        if let Some(icon) = icon {
            node["icon"] = json!(icon);
        }
        if !preview.is_empty() {
            node["preview"] = json!(preview);
        }
        if clipped || field_clipped {
            node["detail"] = true.into();
        }
        (category, node)
    }
}

fn label(text: &str, fallback: &str) -> String {
    if text.is_empty() {
        fallback.into()
    } else {
        text.into()
    }
}

fn line_count(text: &str) -> usize {
    text.split_terminator('\n').count()
}

// Upstream counts JavaScript UTF-16 units. Keep supplementary characters intact.
pub(super) fn clip(s: &str, max: usize, tail: bool) -> (&str, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let mut units = 0;
    if tail {
        for (i, c) in s.char_indices().rev() {
            units += c.len_utf16();
            if units > max {
                return (&s[i + c.len_utf8()..], true);
            }
        }
    } else {
        for (i, c) in s.char_indices() {
            units += c.len_utf16();
            if units > max {
                return (&s[..i], true);
            }
        }
    }
    (s, false)
}

fn first_line(s: &str, max: usize) -> String {
    let line = s.split('\n').next().unwrap_or("");
    if clip(line, max, false).1 {
        format!("{}…", clip(line, max - 1, false).0)
    } else {
        line.into()
    }
}

fn decode_output(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with(['{', '"']) {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    let text = if let Some(parts) = value["content"].as_array() {
        parts.iter().filter_map(|p| p["text"].as_str()).collect()
    } else {
        value
            .as_str()
            .or_else(|| value["text"].as_str())?
            .to_owned()
    };
    (!text.is_empty()).then_some(text)
}

fn mapped_fields(card: &Value, args: &Value, details: &Value, raw: &str) -> (Value, bool) {
    let mut out = Map::new();
    if let Some(mapping) = card["fields"].as_object() {
        let output = OnceCell::new();
        for (key, path) in mapping {
            let Some(path) = path.as_str() else { continue };
            let raw_output = if path.starts_with("$.output.") {
                output.get_or_init(|| {
                    serde_json::from_str(raw).unwrap_or_else(|_| json!({"text":raw}))
                })
            } else {
                &Value::Null
            };
            if let Some(value) = crate::adapters::card_field(path, args, details, raw_output) {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    if !out.is_empty()
        && serde_json::to_string(&out).is_ok_and(|s| s.encode_utf16().take(16385).count() > 16384)
    {
        out.retain(|_, v| match v.as_str() {
            Some(s) => {
                *v = json!(clip(s, 1024, false).0);
                true
            }
            None => v.is_null() || v.is_boolean() || v.is_number(),
        });
        return (Value::Object(out), true);
    }
    (Value::Object(out), false)
}
