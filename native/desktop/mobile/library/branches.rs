//! Read-only branch summaries for a shared session. Compute inherited branch
//! metadata once per tree node so shared ancestors are not reread for every tip.
use crate::sessions::{Part, Row, Transcript};
use chrono::DateTime;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

const TREE_LIMIT: usize = 4000;

fn preview(row: &Row) -> String {
    static ESCAPES: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?:\x1b\][^\x07\x1b\x{009c}]*(?:\x07|\x1b\\|\x{009c})|(?:\x1b\[|\x{009b})[0-?]*[ -/]*[@-~])").unwrap()
    });
    let mut blocks = row.parts.iter().filter_map(|part| match part {
        Part::Text(range) => Some(&row.text[range.clone()]),
        _ => None,
    });
    let first = blocks.next().unwrap_or("");
    let text = match blocks.next() {
        None => std::borrow::Cow::Borrowed(first),
        Some(second) => {
            let mut joined = String::from(first);
            joined.push_str(second);
            joined.extend(blocks);
            std::borrow::Cow::Owned(joined)
        }
    };
    let plain = if text.contains(['\x1b', '\u{009b}']) {
        ESCAPES.replace_all(text.as_ref(), "")
    } else {
        text
    };
    let clipped = super::nodes::clip(plain.trim(), 96, false).0;
    clipped.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Copy, Clone, Default)]
struct Trail {
    message: Option<usize>,
    user: Option<usize>,
    reply: Option<usize>,
    diverged: Option<usize>,
    turns: usize,
}

pub(super) fn list(transcript: &Transcript, override_leaf: Option<&Option<String>>) -> Value {
    let rows = &transcript.rows;
    let ids: HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    let parents: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            row.parent
                .as_deref()
                .and_then(|p| ids.get(p))
                .copied()
                .filter(|p| *p != i)
        })
        .collect();
    let times: Vec<_> = rows
        .iter()
        .map(|r| {
            DateTime::parse_from_rfc3339(&r.time)
                .ok()
                .map(|t| t.timestamp_millis())
        })
        .collect();
    let mut children = vec![Vec::new(); rows.len()];
    let mut stack = Vec::new();
    for (i, parent) in parents.iter().enumerate().rev() {
        if let Some(p) = parent {
            children[*p].push(i);
        } else {
            stack.push(i);
        }
    }
    let mut tree = Vec::new();
    while let Some(i) = stack.pop() {
        tree.push(i);
        if tree.len() == TREE_LIMIT {
            break;
        }
        // Reverse file order above also keeps equal timestamps stable as the stack unwinds.
        children[i].sort_by_key(|j| std::cmp::Reverse(times[*j].unwrap_or(0)));
        stack.extend_from_slice(&children[i]);
    }
    let leaf = match override_leaf {
        Some(id) => id.as_deref().and_then(|id| ids.get(id)).copied(),
        None => rows
            .iter()
            .rposition(|r| r.kind == "message" && r.role == "assistant")
            .or_else(|| rows.len().checked_sub(1)),
    }
    .filter(|i| tree.contains(i));
    let mut active = HashSet::new();
    let mut at = leaf;
    while let Some(i) = at {
        if !active.insert(i) {
            break;
        }
        at = parents[i];
    }
    let mut trails = HashMap::new();
    let mut has_child = HashSet::new();
    let mut previews = HashMap::new();
    for &i in &tree {
        let mut trail: Trail = parents[i]
            .and_then(|p| trails.get(&p))
            .copied()
            .unwrap_or_default();
        has_child.extend(parents[i]);
        let row = &rows[i];
        if row.kind == "message" {
            trail.message = Some(i);
            if matches!(row.role.as_str(), "user" | "assistant") {
                let text = preview(row);
                if row.role == "user" {
                    trail.user = Some(i);
                    trail.turns += 1;
                    if !active.contains(&i) {
                        trail.diverged.get_or_insert(i);
                    }
                } else if !text.is_empty() {
                    trail.reply = Some(i);
                }
                previews.insert(i, text);
            }
        }
        trails.insert(i, trail);
    }
    let current = leaf.and_then(|i| trails[&i].message);
    let mut seen = HashSet::new();
    let mut branches = Vec::new();
    for tip in tree
        .iter()
        .copied()
        .filter(|i| !has_child.contains(i))
        .chain(leaf)
    {
        let t = trails[&tip];
        let (Some(last), Some(user)) = (t.message, t.user) else {
            continue;
        };
        if !seen.insert(last) {
            continue;
        }
        let title = &previews[&user];
        let is_current = Some(last) == current;
        let mut info = json!({"leafId":rows[last].id,"title":if title.is_empty() {"…"} else {title},"turns":t.turns,"current":is_current});
        if let Some(ts) = times[tip] {
            info["updatedAt"] = ts.into();
        }
        if let Some(reply) = t.reply {
            info["reply"] = json!(previews[&reply]);
        }
        if let Some(first) = t.diverged.filter(|first| !is_current && *first != user) {
            info["divergedAt"] = json!(previews[&first]);
        }
        branches.push((
            std::cmp::Reverse((is_current, times[tip].unwrap_or(0))),
            info,
        ));
    }
    branches.sort_by_key(|(key, _)| *key);
    json!({"branches":branches.into_iter().map(|(_,info)| info).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Transcript {
        let mut rows = Vec::new();
        for (id, parent, role, text) in [
            ("u", None, "user", "First"),
            ("a", Some("u"), "assistant", "Initial reply"),
            ("left", Some("a"), "user", "Use retries"),
            ("right", Some("a"), "user", "Coalesce requests"),
            (
                "a2",
                Some("right"),
                "assistant",
                "\x1b[32mCompleted\x1b[0m   once",
            ),
            ("more", Some("left"), "user", "Log the result"),
        ] {
            let mut row = Row::message(&json!({"role":role,"content":text}));
            row.id = id.into();
            row.parent = parent.map(str::to_owned);
            rows.push(row);
        }
        rows.push(Row {
            id: "label".into(),
            parent: Some("a2".into()),
            kind: "label".into(),
            ..Default::default()
        });
        Transcript {
            rows,
            ..Default::default()
        }
    }

    #[test]
    fn default_tip_is_the_last_assistant_and_a_rewind_can_select_an_internal_node() {
        let t = tree();
        let result = list(&t, None);
        let branches = result["branches"].as_array().unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(
            branches[0],
            json!({"leafId":"a2","title":"Coalesce requests","reply":"Completed once","current":true,"turns":2})
        );
        assert_eq!(branches[1]["divergedAt"], "Use retries");
        let rewind = list(&t, Some(&Some("a".into())));
        assert_eq!(
            rewind["branches"][0],
            json!({"leafId":"a","title":"First","reply":"Initial reply","current":true,"turns":1})
        );
        assert_eq!(rewind["branches"].as_array().unwrap().len(), 3);
        assert!(
            list(&t, Some(&None))["branches"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b["current"] == false)
        );
    }
}
