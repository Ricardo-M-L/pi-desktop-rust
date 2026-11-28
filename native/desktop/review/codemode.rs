//! Recover paths from the recorded calls made inside a successful codemode result.
use regex::Regex;
use serde_json::Value;
use std::{collections::HashMap, sync::LazyLock};

pub(crate) fn mutation(name: &str) -> bool {
    ["write", "edit", "insert"]
        .iter()
        .any(|tool| name.eq_ignore_ascii_case(tool))
}
pub(super) fn path(args: &Value) -> Option<&str> {
    ["path", "file_path", "filePath"]
        .iter()
        .find_map(|key| args[*key].as_str().filter(|s| !s.is_empty()))
}

// Persist just the path when tool result messages carry full arguments outside `details`.
// Nested arguments can contain entire file bodies and the timeline already owns the details.
pub(crate) fn merge_paths(details: &mut Value, nested: &Value) {
    let Some(records) = nested["calls"].as_array() else {
        return;
    };
    let Some(calls) = details.get_mut("calls").and_then(Value::as_array_mut) else {
        return;
    };
    let by_id: HashMap<_, _> = records
        .iter()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect();
    for (i, call) in calls.iter_mut().enumerate() {
        if call["path"].as_str().is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let Some(name) = call["name"].as_str().filter(|n| mutation(n)) else {
            continue;
        };
        let id = call["id"].as_str().filter(|v| !v.is_empty());
        let nested = id.and_then(|id| by_id.get(id).copied()).or_else(|| {
            records.get(i).filter(|r| {
                r["name"] == name && (id.is_none() || r["id"].as_str().is_none_or(str::is_empty))
            })
        });
        if let Some(p) = nested.and_then(|r| path(&r["arguments"])) {
            call["path"] = p.into();
        }
    }
}

static FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?:^|[,{\s])(?:path|file_path|filePath|"path"|"file_path"|"filePath"|'path'|'file_path'|'filePath')\s*:\s*"#).unwrap()
});
static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\btools\s*\.\s*(edit|write|insert)\s*\(").unwrap());

fn literal(args: &str) -> Option<String> {
    let raw = args.get(FIELD.find(args)?.end()..)?;
    let mut chars = raw.char_indices();
    let (_, quote) = chars.next()?;
    if !matches!(quote, '\'' | '"' | '`') {
        return None;
    }
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        if c == quote {
            if quote == '"' {
                return serde_json::from_str(&raw[..=i]).ok();
            }
            return Some(out);
        }
        if quote == '`' && c == '$' && raw[i + 1..].starts_with('{') {
            return None;
        }
        if c == '\\' {
            let (_, escaped) = chars.next()?;
            match escaped {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '\n' => (),
                other => out.push(other),
            };
        } else {
            out.push(c);
        }
    }
    None
}

fn script_paths(code: &str) -> Vec<(&str, Option<String>)> {
    CALL.captures_iter(code)
        .filter_map(|m| {
            let args = code.get(m.get(0)?.end()..)?;
            let mut depth = 1u32;
            let mut quote = None;
            let mut chars = args.char_indices();
            while let Some((i, c)) = chars.next() {
                // Keep parentheses inside string contents out of the call boundary.
                if let Some(q) = quote {
                    if c == '\\' {
                        chars.next();
                        continue;
                    }
                    if c == q {
                        quote = None;
                    }
                } else if matches!(c, '"' | '\'' | '`') {
                    quote = Some(c);
                } else if c == '(' {
                    depth += 1;
                } else if c == ')' {
                    depth -= 1;
                    if depth == 0 {
                        return Some((m.get(1)?.as_str(), literal(&args[..i])));
                    }
                }
            }
            None
        })
        .collect()
}

pub(super) fn paths(details: &Value, code: Option<&str>, mut add: impl FnMut(&str)) {
    let Some(calls) = details["calls"].as_array() else {
        return;
    };
    let mut literals = None;
    for (index, call) in calls.iter().enumerate() {
        let Some(name) = call["name"].as_str().filter(|n| mutation(n)) else {
            continue;
        };
        let failed = matches!(call["status"].as_str(), Some("error" | "cancelled"));
        if let Some(p) = recorded_path(call) {
            if !failed {
                add(&p)
            }
            if let Some(choices) = &mut literals {
                take_literal(choices, name, Some(&p));
            }
        } else if let Some(code) = code {
            // Read source only when display arguments were truncated. A literal must correspond
            // to a recorded call and earlier calls (including failed ones) reserve their literals.
            let choices = literals.get_or_insert_with(|| {
                let mut paths = script_paths(code);
                for earlier in &calls[..index] {
                    if let Some(n) = earlier["name"].as_str().filter(|n| mutation(n)) {
                        let recorded = recorded_path(earlier);
                        take_literal(&mut paths, n, recorded.as_deref());
                    }
                }
                paths
            });
            if let Some(p) = take_literal(choices, name, None)
                && !failed
            {
                add(&p)
            }
        }
    }
}

fn recorded_path(call: &Value) -> Option<std::borrow::Cow<'_, str>> {
    path(call)
        .or_else(|| path(&call["arguments"]))
        .or_else(|| path(&call["args"]))
        .map(std::borrow::Cow::Borrowed)
        .or_else(|| {
            call["args"]
                .as_str()
                .and_then(literal)
                .map(std::borrow::Cow::Owned)
        })
}

fn take_literal(
    choices: &mut Vec<(&str, Option<String>)>,
    name: &str,
    path: Option<&str>,
) -> Option<String> {
    let i = choices.iter().position(|(n, p)| {
        name.eq_ignore_ascii_case(n) && path.is_none_or(|s| p.as_deref() == Some(s))
    })?;
    choices.remove(i).1
}
