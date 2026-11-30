//! Diff counters for persisted codemode calls. Script literals are inspected as text.
use regex::Regex;
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

type Counts = (usize, usize);

fn line_diff(old: &str, new: &str) -> Counts {
    if old == new {
        return (0, 0);
    }
    let old: Vec<_> = old.lines().collect();
    let new: Vec<_> = new.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[prefix..], &new[prefix..]);
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (m, n) = (old.len() - suffix, new.len() - suffix);
    if m == 0 || n == 0 || m.saturating_mul(n) > 40_000 {
        return (n, m);
    }
    let mut lengths = vec![0u16; n + 1];
    for a in &old[..m] {
        let mut diagonal = 0;
        for (i, b) in new[..n].iter().enumerate() {
            let above = lengths[i + 1];
            lengths[i + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(lengths[i])
            };
            diagonal = above;
        }
    }
    let common = usize::from(lengths[n]);
    (n - common, m - common)
}

fn edit(object: &Value) -> Counts {
    // Pi checks for nullish aliases before checking the selected value's type.
    let field = |keys: &[&str]| {
        keys.iter()
            .map(|k| &object[*k])
            .find(|v| !v.is_null())
            .and_then(Value::as_str)
            .unwrap_or("")
    };
    line_diff(
        field(&["oldText", "old_text", "oldString", "old_string"]),
        field(&["newText", "new_text", "newString", "new_string"]),
    )
}

fn arg_counts(name: &str, args: &Value) -> Counts {
    if let Some(patch) = args["patch"].as_str() {
        let mut counts = (0, 0);
        for line in patch.lines() {
            if line.starts_with('+') && !line.starts_with("+++") {
                counts.0 += 1;
            } else if line.starts_with('-') && !line.starts_with("---") {
                counts.1 += 1;
            }
        }
        if counts != (0, 0) {
            return counts;
        }
    }
    if name == "edit" {
        if let Some(edits) = args["edits"].as_array().filter(|e| !e.is_empty()) {
            return edits
                .iter()
                .filter(|e| e.is_object())
                .map(edit)
                .fold((0, 0), |(a, d), (plus, minus)| (a + plus, d + minus));
        }
        return edit(args);
    }
    let text = ["content", "new_string", "newString", "newText"]
        .iter()
        .find_map(|key| args[*key].as_str())
        .unwrap_or("");
    (text.lines().count(), 0)
}

static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u:\b)tools\s*\.\s*(edit|write|insert)\s*\(").unwrap());
static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?:^|[,\{\s])(?:"(path|file_path|content|oldText|newText)"|'(path|file_path|content|oldText|newText)'|(path|file_path|content|oldText|newText))\s*:"#,
).unwrap()
});
static ESCAPE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\\(r\n|\n|\r|n|r|t|\\|'|"`|`|\$)"#).unwrap());

fn read_literal(source: &str) -> Option<(String, &str)> {
    let source = source.trim_start();
    let quote = *source.as_bytes().first()?;
    if !matches!(quote, b'"' | b'\'' | b'`') {
        return None;
    }
    let bytes = source.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if quote == b'`' && bytes[i..].starts_with(b"${") {
            return None;
        }
        if bytes[i] == quote {
            let raw = &source[1..i];
            let rest = &source[i + 1..];
            if quote == b'"'
                && let Ok(value) = serde_json::from_str::<String>(&source[..=i])
            {
                return Some((value, rest));
            }
            let value = ESCAPE.replace_all(raw, |m: &regex::Captures<'_>| match &m[1] {
                "n" => "\n".to_owned(),
                "r" => "\r".to_owned(),
                "t" => "\t".to_owned(),
                "\n" | "\r" | "\r\n" => String::new(),
                other => other.to_owned(),
            });
            return Some((value.into_owned(), rest));
        }
        i += 1;
    }
    None
}

fn fields<'a>(slice: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    FIELD.captures_iter(slice).filter_map(move |m| {
        let name = m.get(1).or_else(|| m.get(2)).or_else(|| m.get(3))?;
        (name.as_str() == key).then(|| &slice[m.get(0).unwrap().end()..])
    })
}

fn literal_field(slice: &str, key: &str) -> Option<String> {
    read_literal(fields(slice, key).next()?).map(|(v, _)| v)
}

struct Literal<'a> {
    name: &'a str,
    slice: &'a str,
    path: Option<String>,
    used: bool,
}

fn literals(code: &str) -> Vec<Literal<'_>> {
    CALL.captures_iter(code)
        .filter_map(|m| {
            let tail = &code[m.get(0)?.end()..];
            let mut depth = 1usize;
            let mut quote = None;
            let mut escaped = false;
            for (index, byte) in tail.bytes().enumerate() {
                if let Some(delimiter) = quote {
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == delimiter {
                        quote = None;
                    }
                } else {
                    match byte {
                        b'"' | b'\'' | b'`' => quote = Some(byte),
                        b'(' => depth += 1,
                        b')' if depth == 1 => {
                            let slice = &tail[..index];
                            let path = literal_field(slice, "path")
                                .or_else(|| literal_field(slice, "file_path"));
                            return Some(Literal {
                                name: m.get(1)?.as_str(),
                                slice,
                                path: path.filter(|s| !s.is_empty()),
                                used: false,
                            });
                        }
                        b')' => depth -= 1,
                        _ => {}
                    }
                }
            }
            None
        })
        .collect()
}

fn literal_counts(lit: &Literal<'_>) -> Counts {
    if lit.name != "edit" {
        return (
            literal_field(lit.slice, "content").map_or(0, |s| s.lines().count()),
            0,
        );
    }
    fields(lit.slice, "oldText")
        .filter_map(|after_key| {
            let (old, after_old) = read_literal(after_key)?;
            let new = literal_field(after_old, "newText")?;
            Some(line_diff(&old, &new))
        })
        .fold((0, 0), |(a, d), (plus, minus)| (a + plus, d + minus))
}

pub(super) fn totals(details: &Value, code: &str) -> (f64, f64) {
    let Some(calls) = details["calls"].as_array() else {
        return (0.0, 0.0);
    };
    let nested = details["nestedCalls"]["calls"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let by_id: HashMap<_, _> = nested
        .iter()
        .filter_map(|n| {
            n["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(|id| (id, n))
        })
        .collect();
    let mut source = None;
    let mut total = (0.0, 0.0);
    for (i, call) in calls.iter().enumerate() {
        let Some(name) = call["name"].as_str() else {
            continue;
        };
        if matches!(call["status"].as_str(), Some("error" | "cancelled")) {
            continue;
        }
        let (adds, dels) = (call["additions"].as_f64(), call["deletions"].as_f64());
        if adds.is_some() || dels.is_some() {
            total.0 += adds.unwrap_or(0.);
            total.1 += dels.unwrap_or(0.);
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !matches!(lower.as_str(), "edit" | "write" | "insert") {
            continue;
        }
        let raw = call["args"].as_str().unwrap_or("");
        let matched = call["id"]
            .as_str()
            .and_then(|id| by_id.get(id).copied())
            .or_else(|| nested.get(i).filter(|n| n["name"].as_str() == Some(name)));
        let nested_args = matched.map(|n| &n["arguments"]).filter(|v| v.is_object());
        let counts = if let Some(args) = nested_args {
            arg_counts(&lower, args)
        } else if let Some(args) = serde_json::from_str::<Value>(raw)
            .ok()
            .filter(Value::is_object)
        {
            arg_counts(&lower, &args)
        } else if !code.is_empty() {
            let path = call["path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| super::arg_field(raw, "path"))
                .or_else(|| super::arg_field(raw, "file_path"));
            let paths = source.get_or_insert_with(|| literals(code));
            let Some(lit) = paths.iter_mut().find(|lit| {
                !lit.used
                    && lit.name == lower
                    && (path.as_deref().is_none_or(str::is_empty)
                        || lit.path.is_none()
                        || lit.path == path)
            }) else {
                continue;
            };
            lit.used = true;
            literal_counts(lit)
        } else {
            (0, 0)
        };
        total.0 += counts.0 as f64;
        total.1 += counts.1 as f64;
    }
    total
}
