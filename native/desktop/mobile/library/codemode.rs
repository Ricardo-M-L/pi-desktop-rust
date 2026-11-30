//! Present Codemode calls stored in Pi session history.
use super::nodes::clip;
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};

mod stats;

static OUTPUT_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^Script (?:completed|failed)\r?\nWall time ([0-9.]+) seconds\r?\nOutput:\r?\n?")
        .unwrap()
});

fn stripped_output(output: &str) -> (&str, Option<f64>) {
    let Some(header) = OUTPUT_HEADER.captures(output) else {
        return (output.trim(), None);
    };
    let seconds = header[1].parse::<f64>().ok().filter(|n| n.is_finite());
    (output[header.get(0).unwrap().end()..].trim(), seconds)
}

// Pi may truncate call.args in the middle of its JSON. A complete quoted field still survives.
fn partial_field(raw: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{key}\"");
    for (offset, _) in raw.match_indices(&pattern) {
        let tail = raw[offset + pattern.len()..].trim_start();
        let Some(literal) = tail
            .strip_prefix(':')
            .map(str::trim_start)
            .filter(|s| s.starts_with('"'))
        else {
            continue;
        };
        let mut escaped = false;
        for (i, ch) in literal[1..].char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                let end = i + 1;
                return Some(
                    serde_json::from_str(&literal[..=end])
                        .unwrap_or_else(|_| literal[1..end].to_owned()),
                );
            }
        }
    }
    None
}

struct Args<'a> {
    raw: &'a str,
    parsed: Option<Value>,
}

impl<'a> Args<'a> {
    fn new(raw: &'a str) -> Self {
        Self {
            raw,
            parsed: serde_json::from_str(raw).ok(),
        }
    }

    fn field(&self, key: &str) -> Option<String> {
        self.parsed
            .as_ref()
            .and_then(|v| v.get(key)?.as_str())
            .map(str::to_owned)
            .or_else(|| partial_field(self.raw, key))
    }
}

fn arg_field(raw: &str, key: &str) -> Option<String> {
    Args::new(raw).field(key)
}

fn shortened(text: &str, limit: usize) -> String {
    if !clip(text, limit, false).1 {
        return text.to_owned();
    }
    format!("{}…", clip(text, limit - 1, false).0)
}

fn running_arg(name: &str, raw: &str) -> String {
    let args = Args::new(raw.trim());
    let field = |k| args.field(k);
    let candidate = match name.to_ascii_lowercase().as_str() {
        "read" | "edit" | "write" | "ls" => field("path").or_else(|| field("file_path")),
        "bash" => field("command").or_else(|| field("cmd")),
        "grep" | "ffgrep" | "find" | "fffind" => field("pattern")
            .or_else(|| field("glob"))
            .filter(|p| !p.is_empty())
            .map(|pattern| match field("path").filter(|s| !s.is_empty()) {
                Some(path) => format!("\"{pattern}\" in {path}"),
                None => format!("\"{pattern}\""),
            }),
        "ctx_reduce" => field("drop")
            .filter(|v| !v.is_empty())
            .map(|v| format!("drop {v}")),
        _ => None,
    };
    let candidate = candidate.filter(|v| !v.is_empty()).or_else(|| {
        [
            "query",
            "url",
            "path",
            "file_path",
            "command",
            "pattern",
            "action",
        ]
        .iter()
        .find_map(|k| field(k).filter(|v| !v.is_empty()))
    });
    let fallback = args.raw.strip_prefix('{').unwrap_or(args.raw);
    let text = candidate
        .as_deref()
        .unwrap_or_else(|| fallback.strip_suffix('}').unwrap_or(fallback));
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    shortened(&single_line, 42)
}

fn target(name: &str, raw: &str) -> Option<String> {
    let args = Args::new(raw);
    match name {
        "edit" | "read" | "write" => {
            let path = args.field("path").or_else(|| args.field("file_path"))?;
            let file = path.rsplit(['/', '\\']).next().unwrap_or("");
            Some(if file.is_empty() {
                path
            } else {
                file.to_owned()
            })
        }
        "bash" => args
            .field("command")
            .map(|s| s.split(char::is_whitespace).next().unwrap_or("").to_owned()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn wall_time(value: f64) -> String {
    // In binary floating point, .25 is the exact half-tenth on which nearest-even
    // differs from JavaScript's toFixed(1) for a positive value.
    if value >= 1.0e21 {
        format!("{value:e}").replace('e', "e+")
    } else if value.fract() == 0.25 {
        format!("{:.0}.3", value.trunc())
    } else {
        format!("{value:.1}")
    }
}

fn title(calls: &[&Value], running: bool, seconds: Option<f64>) -> String {
    let last = calls.last().unwrap();
    fn name(call: &Value) -> &str {
        call["name"].as_str().unwrap()
    }
    if running {
        let active = calls
            .iter()
            .find(|call| call["status"] == "running")
            .unwrap_or(last);
        let completed = calls.iter().filter(|c| c["status"] != "running").count();
        let arg = running_arg(name(active), active["args"].as_str().unwrap_or(""));
        let space = if arg.is_empty() { "" } else { " " };
        return format!("{completed}/{} · {}{space}{arg}", calls.len(), name(active));
    }
    let mut distinct = HashSet::new();
    let mut leading: Vec<(&str, usize, Option<String>)> = Vec::new();
    let mut failed = 0;
    for call in calls {
        let tool = call["name"].as_str().unwrap();
        if distinct.insert(tool) && leading.len() < 4 {
            leading.push((tool, 0, None));
        }
        if let Some((_, count, target_name)) = leading.iter_mut().find(|g| g.0 == tool) {
            *count += 1;
            if *count == 1 {
                *target_name = target(tool, call["args"].as_str().unwrap_or(""));
            }
        }
        if call["status"] == "error" {
            failed += 1;
        }
    }
    let mut text = leading
        .into_iter()
        .map(|(name, count, target)| match (count, target) {
            (1, Some(target)) => format!("{name} {target}"),
            (1, None) => name.to_owned(),
            _ => format!("{name} ×{count}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    if distinct.len() > 4 {
        text += &format!(" +{}", distinct.len() - 4);
    }
    if failed > 0 {
        text += &format!(" · {failed} failed");
    }
    if let Some(s) = seconds.filter(|s| *s > 0.) {
        text += &format!(" · {}s", wall_time(s));
    }
    text
}

pub(super) fn render(
    name: &str,
    args: &Value,
    details: &Value,
    output: &str,
    status: &str,
) -> Value {
    let full_code = args["code"].as_str().unwrap_or("");
    let code = clip(full_code, 8000, false).0;
    let calls: Vec<_> = details["calls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["name"].is_string())
        .collect();
    let (body, seconds) = stripped_output(output);
    let mut summary = if calls.is_empty() {
        String::new()
    } else {
        title(&calls, status == "running", seconds)
    };
    if summary.is_empty() {
        summary = full_code
            .lines()
            .map(str::trim)
            .find(|line| {
                !line.is_empty()
                    && !line.starts_with("//")
                    && !line.starts_with("/*")
                    && !line.starts_with('*')
            })
            .map(|s| shortened(s, 64))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.to_owned());
    }
    let mut fields = json!({"command": code});
    if !calls.is_empty() {
        fields["calls"] = json!(calls.len());
    }
    let (add, del) = stats::totals(details, code);
    for (key, count) in [("add", add), ("del", del)] {
        if count > 0.0 {
            fields[key] = if count.fract() == 0. && count < u64::MAX as f64 {
                json!(count as u64)
            } else {
                json!(count)
            };
        }
    }
    let (preview, detail) = clip(body, 4096, true);
    let mut node = json!({"template":"bash","title":summary,"status":status,"fields":fields,
        "fallbackText":format!("codemode {summary}").trim()});
    if !preview.is_empty() {
        node["preview"] = json!(preview);
    }
    if detail {
        node["detail"] = json!(true);
    }
    node
}
