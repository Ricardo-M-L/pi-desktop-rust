//! Native renderers for the registered pi-ui components.
use chrono::{Datelike, NaiveDate};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use egui::cache::{ComputerMut, FrameCache};
use serde_json::{Value, json};
use std::{borrow::Cow, cmp::Ordering, collections::HashMap, sync::Arc};

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or(&[])
}
fn index(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}
fn value_text(v: &Value) -> Cow<'_, str> {
    match v {
        Value::String(s) => Cow::Borrowed(s),
        Value::Null => Cow::Borrowed(""),
        _ => Cow::Owned(v.to_string()),
    }
}
fn series_color(i: usize) -> Color32 {
    const RGB: [[u8; 3]; 8] = [
        [64, 136, 218],
        [55, 164, 122],
        [187, 114, 213],
        [226, 143, 61],
        [44, 164, 177],
        [212, 95, 125],
        [145, 150, 58],
        [138, 122, 215],
    ];
    let [r, g, b] = RGB[i % RGB.len()];
    Color32::from_rgb(r, g, b)
}
fn tick(v: f64) -> String {
    if v.abs() >= 1.0e9 {
        return format!("{:.1}B", v / 1.0e9);
    }
    if v.abs() >= 1.0e6 {
        return format!("{:.1}M", v / 1.0e6);
    }
    if v.abs() >= 1.0e5 {
        return format!("{:.1}k", v / 1000.);
    }
    format!("{v:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
fn toggle(list: &Value, value: &str) -> Value {
    let mut result = array(list).to_vec();
    if result.iter().any(|v| v == value) {
        result.retain(|v| v != value)
    } else {
        result.push(json!(value))
    }
    Value::Array(result)
}

enum Field {
    Text,
    Number,
    Bool,
    NullableNumber,
    Choice(&'static [&'static str]),
    Object(&'static [(&'static str, Field)]),
    Array(&'static Field, usize, usize),
    Record,
    Answer,
    Refs,
    Date,
}
use Field::*;
const MAX: usize = usize::MAX;
const STAT: &[(&str, Field)] = &[
    ("label", Text),
    ("value", Text),
    ("unit?", Text),
    ("delta?", Text),
    ("trend?", Choice(&["up", "down", "flat"])),
    ("note?", Text),
    ("history?", Array(&NullableNumber, 0, MAX)),
];
const CARD: &[(&str, Field)] = &[
    ("title", Text),
    ("summary?", Text),
    ("tag?", Text),
    ("source?", Text),
    ("url?", Text),
];
const SERIES: &[(&str, Field)] = &[
    ("name", Text),
    ("data", Array(&NullableNumber, 0, 500)),
    ("type?", Choice(&["line", "bar", "area"])),
    ("axis?", Choice(&["left", "right"])),
];
const TASK: &[(&str, Field)] = &[
    ("name", Text),
    ("id?", Text),
    ("group?", Text),
    ("start", Date),
    ("end?", Date),
    ("duration?", Number),
    ("progress?", Number),
    ("milestone?", Bool),
    ("dependsOn?", Refs),
];
fn schema(component: &str) -> Option<Field> {
    Some(match component {
        "stat-grid" => Object(&[
            ("title?", Text),
            ("periods?", Array(&Text, 0, MAX)),
            ("items", Array(&Object(STAT), 1, 24)),
        ]),
        "card-grid" => Object(&[("title?", Text), ("items", Array(&Object(CARD), 1, 60))]),
        "data-table" => Object(&[
            ("title?", Text),
            (
                "columns?",
                Array(
                    &Object(&[
                        ("key", Text),
                        ("label?", Text),
                        ("type?", Choice(&["string", "number", "date", "boolean"])),
                    ]),
                    0,
                    MAX,
                ),
            ),
            ("rows", Array(&Record, 0, 2000)),
            ("pageSize?", Number),
        ]),
        "chart" => Object(&[
            ("title?", Text),
            (
                "type",
                Choice(&[
                    "line",
                    "bar",
                    "area",
                    "horizontal-bar",
                    "pie",
                    "donut",
                    "scatter",
                ]),
            ),
            ("x?", Array(&Text, 0, 500)),
            ("series", Array(&Object(SERIES), 1, 12)),
            ("unit?", Text),
            ("rightUnit?", Text),
            ("stacked?", Bool),
            ("height?", Number),
        ]),
        "diff" => Object(&[
            ("title?", Text),
            ("before", Text),
            ("after", Text),
            ("language?", Text),
            ("beforeLabel?", Text),
            ("afterLabel?", Text),
        ]),
        "gantt" => Object(&[
            ("title?", Text),
            ("today?", Text),
            ("scale?", Choice(&["day", "week", "month"])),
            ("tasks", Array(&Object(TASK), 1, 200)),
        ]),
        "decision-tree" => Object(&[
            ("title?", Text),
            ("start?", Text),
            (
                "nodes",
                Array(
                    &Object(&[
                        ("id", Text),
                        ("text", Text),
                        ("detail?", Text),
                        (
                            "options?",
                            Array(&Object(&[("label", Text), ("next", Text)]), 0, MAX),
                        ),
                    ]),
                    1,
                    200,
                ),
            ),
        ]),
        "quiz" => Object(&[
            ("title?", Text),
            ("mode?", Choice(&["step", "list"])),
            (
                "questions",
                Array(
                    &Object(&[
                        ("question", Text),
                        ("options", Array(&Text, 2, 10)),
                        ("answer?", Answer),
                        ("explanation?", Text),
                    ]),
                    1,
                    50,
                ),
            ),
        ]),
        _ => return None,
    })
}
fn parse_number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| {
            v.as_str()?
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, ',' | '_'))
                .collect::<String>()
                .parse()
                .ok()
        })
        .filter(|v| v.is_finite())
}
fn day(v: &Value) -> Option<i32> {
    // Upstream accepts either date separators or the date prefix of an ISO timestamp.
    let src = v.as_str()?.trim();
    let parse = |s: &str, limit: usize| {
        let count = s.bytes().take(limit).take_while(u8::is_ascii_digit).count();
        (count > 0).then(|| (s[..count].parse::<i32>().ok(), count))
    };
    let (year, n) = parse(src, 4)?;
    if n != 4 {
        return None;
    }
    let tail = src[n..].strip_prefix(['-', '/', '.'])?;
    let (month, n) = parse(tail, 2)?;
    let tail = tail[n..].strip_prefix(['-', '/', '.'])?;
    let (date, _) = parse(tail, 2)?;
    NaiveDate::from_ymd_opt(year?, month? as u32, date? as u32).map(|d| d.num_days_from_ce())
}
fn validate(f: &Field, v: &Value) -> Result<Value, String> {
    Ok(match f {
        Text if v.is_string() || v.is_boolean() || v.is_number() => json!(value_text(v)),
        NullableNumber if v.is_null() || v == "" => Value::Null,
        Number | NullableNumber => json!(parse_number(v).ok_or("expected number")?),
        Bool => match v {
            Value::Bool(_) => v.clone(),
            _ if v == "true" || v == 1 => json!(true),
            _ if v == "false" || v == 0 => json!(false),
            _ => return Err("expected boolean".into()),
        },
        Choice(values) => {
            let s = text(v).trim().to_lowercase();
            if !values.contains(&s.as_str()) {
                return Err(format!("expected {}", values.join(" | ")));
            }
            json!(s)
        }
        Object(fields) if v.is_object() => {
            let mut map = serde_json::Map::new();
            for (key, kind) in *fields {
                let name = key.trim_end_matches('?');
                let field = &v[name];
                if key.ends_with('?') && field.is_null() {
                    continue;
                }
                map.insert(
                    name.into(),
                    validate(kind, field).map_err(|e| format!("{name}: {e}"))?,
                );
            }
            Value::Object(map)
        }
        Array(kind, min, max) if v.is_array() && array(v).len() >= *min => Value::Array(
            array(v)
                .iter()
                .take(*max)
                .enumerate()
                .map(|(i, x)| validate(kind, x).map_err(|e| format!("[{i}] {e}")))
                .collect::<Result<_, _>>()?,
        ),
        Record if v.is_object() => v.clone(),
        Answer
            if v.is_string()
                || v.is_number()
                || v.as_array().is_some_and(|a| {
                    !a.is_empty() && a.iter().all(|x| x.is_number() || x.is_string())
                }) =>
        {
            v.clone()
        }
        Refs => {
            if v.is_array() {
                validate(&Array(&Text, 0, MAX), v)?
            } else {
                validate(&Text, v)?
            }
        }
        Date if day(v).is_some() => v.clone(),
        _ => return Err("missing or invalid value".into()),
    })
}
#[derive(Default)]
struct Prepare;
impl ComputerMut<(&str, &Value), Arc<Result<Value, String>>> for Prepare {
    fn compute(&mut self, (name, props): (&str, &Value)) -> Arc<Result<Value, String>> {
        Arc::new(
            schema(name)
                .ok_or_else(|| format!("Unknown component {name}"))
                .and_then(|s| validate(&s, props)),
        )
    }
}

pub(crate) fn show(
    ui: &mut Ui,
    id: &str,
    payload: &Value,
    interactions: Option<&Value>,
    copy_label: &str,
) -> Option<Value> {
    let component = text(&payload["component"]);
    let p = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<Arc<Result<Value, String>>, Prepare>>()
            .get((component, &payload["props"]))
    });
    let s = interactions.unwrap_or(&Value::Null);
    ui.push_id(("canvas-block", id, component), |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(RichText::new(copy_label).small()).frame(false))
                    .clicked()
                    && let Ok(source) = serde_json::to_string_pretty(payload)
                {
                    ui.ctx().copy_text(source);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let heading = payload["props"]["title"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(component);
                    ui.add(egui::Label::new(RichText::new(heading).strong().size(17.)).wrap());
                });
            });
        });
        if let Some(caption) = payload["caption"].as_str() {
            ui.weak(caption);
        }
        let p = match p.as_ref() {
            Ok(p) => p,
            Err(error) => {
                ui.label(error);
                ui.collapsing("Show source", |ui| ui.code(payload.to_string()));
                return None;
            }
        };
        match component {
            "stat-grid" => {
                stats(ui, p);
                None
            }
            "card-grid" => cards(ui, p, s),
            "data-table" => table(ui, p, s),
            "chart" => chart(ui, p, s),
            "diff" => diff(ui, p, s),
            "decision-tree" => tree(ui, p, s),
            "quiz" => quiz(ui, p, s),
            "gantt" => gantt(ui, p, s),
            _ => None,
        }
    })
    .inner
}
fn grid_cards(ui: &mut Ui, items: &[&Value], mut render: impl FnMut(&mut Ui, &Value)) {
    let cols = ((ui.available_width() / 170.) as usize).clamp(1, 4);
    for row in items.chunks(cols) {
        ui.columns(cols, |uis| {
            for (cell, item) in uis.iter_mut().zip(row) {
                egui::Frame::group(cell.style()).show(cell, |ui| {
                    ui.set_min_width(ui.available_width().max(0.));
                    render(ui, item);
                });
            }
        });
        ui.add_space(3.);
    }
}
fn stats(ui: &mut Ui, p: &Value) {
    grid_cards(
        ui,
        &array(&p["items"]).iter().collect::<Vec<_>>(),
        |ui, item| {
            ui.weak(text(&item["label"]));
            ui.label(
                RichText::new(format!("{} {}", text(&item["value"]), text(&item["unit"])))
                    .strong()
                    .size(20.),
            );
            let delta = text(&item["delta"]);
            let direction = if delta.trim().starts_with(['+', '↑', '▲']) {
                "up"
            } else if delta.trim().starts_with(['-', '−', '↓', '▼']) {
                "down"
            } else {
                "flat"
            };
            let trend = item["trend"].as_str().unwrap_or(direction);
            let color = match trend {
                "up" => series_color(1),
                "down" => series_color(5),
                _ => ui.visuals().weak_text_color(),
            };
            if !delta.is_empty() {
                ui.colored_label(
                    color,
                    format!(
                        "{} {delta}",
                        match direction {
                            "up" => "▲",
                            "down" => "▼",
                            _ => "■",
                        }
                    ),
                );
            }
            if let Some(note) = item["note"].as_str() {
                ui.small(note);
            }
            let values = array(&item["history"]);
            let range = values
                .iter()
                .filter_map(Value::as_f64)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), n| {
                    (a.min(n), b.max(n))
                });
            if values.len() > 1 && range.0.is_finite() {
                let (r, res) =
                    ui.allocate_exact_size(vec2(ui.available_width().max(1.), 36.), Sense::hover());
                let point = |i: usize, n: f64| {
                    pos2(
                        r.left() + r.width() * i as f32 / (values.len() - 1) as f32,
                        r.bottom()
                            - 2.
                            - (r.height() - 4.)
                                * ((n - range.0) / (range.1 - range.0).max(f64::EPSILON)) as f32,
                    )
                };
                for (i, w) in values.windows(2).enumerate() {
                    if let (Some(a), Some(b)) = (w[0].as_f64(), w[1].as_f64()) {
                        ui.painter().line_segment(
                            [point(i, a), point(i + 1, b)],
                            Stroke::new(1.8_f32, color),
                        );
                    }
                }
                if let Some(mouse) = res.hover_pos() {
                    let i = (((mouse.x - r.left()) / r.width()) * (values.len() - 1) as f32).round()
                        as usize;
                    if let Some(n) = values.get(i).and_then(Value::as_f64) {
                        ui.painter().circle_filled(point(i, n), 3., color);
                        res.on_hover_text(format!("{} · {}", category(&p["periods"], i), tick(n)));
                    }
                }
            }
        },
    )
}
fn cards(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let items = array(&p["items"]);
    let tag = text(&s["tag"]);
    let mut tags = vec![];
    for item in items {
        if let Some(t) = item["tag"]
            .as_str()
            .filter(|t| !t.is_empty() && !tags.contains(t))
        {
            tags.push(t);
        }
    }
    let mut patch = None;
    if tags.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for t in std::iter::once("").chain(tags) {
                if ui
                    .selectable_label(tag == t, if t.is_empty() { "All" } else { t })
                    .clicked()
                {
                    patch = Some(json!({"tag":t}));
                }
            }
        });
    }
    let visible = items
        .iter()
        .filter(|x| tag.is_empty() || x["tag"] == tag)
        .collect::<Vec<_>>();
    grid_cards(ui, &visible, |ui, x| {
        let title = text(&x["title"]);
        let url = text(&x["url"]).trim();
        if url::Url::parse(url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
        {
            ui.hyperlink_to(title, url);
        } else {
            ui.strong(title);
        }
        if let Some(summary) = x["summary"].as_str() {
            ui.label(summary);
        }
        ui.horizontal_wrapped(|ui| {
            for k in ["tag", "source"] {
                if let Some(t) = x[k].as_str() {
                    ui.small(t);
                }
            }
        });
    });
    patch
}
fn category(labels: &Value, i: usize) -> String {
    labels
        .get(i)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| (i + 1).to_string())
}
fn numeric_cell(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| {
            v.as_str()?
                .chars()
                .filter(|c| !c.is_whitespace() && !matches!(c, ',' | '%' | '$' | '¥' | '€' | '£'))
                .collect::<String>()
                .parse()
                .ok()
        })
        .filter(|v| v.is_finite())
}
fn natural(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    while let (Some(&x), Some(&y)) = (a.peek(), b.peek()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let aa = take_digits(&mut a);
            let bb = take_digits(&mut b);
            let aa = aa.trim_start_matches('0');
            let bb = bb.trim_start_matches('0');
            aa.len().cmp(&bb.len()).then_with(|| aa.cmp(bb))
        } else {
            a.next();
            b.next();
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if !order.is_eq() {
            return order;
        }
    }
    a.peek().is_some().cmp(&b.peek().is_some())
}
fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut digits = String::new();
    while let Some(c) = chars.next_if(char::is_ascii_digit) {
        digits.push(c);
    }
    digits
}
fn cell_cmp(a: &Value, b: &Value, kind: &str) -> Ordering {
    if a.is_null() || b.is_null() {
        return a.is_null().cmp(&b.is_null());
    }
    match kind {
        "number" => numeric_cell(a)
            .unwrap_or(0.)
            .total_cmp(&numeric_cell(b).unwrap_or(0.)),
        "date" => date_time(a)
            .partial_cmp(&date_time(b))
            .unwrap_or(Ordering::Equal),
        "boolean" => truthy(a).cmp(&truthy(b)),
        _ => natural(&value_text(a), &value_text(b)),
    }
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(x) => *x,
        Value::Null => false,
        Value::Number(x) => x.as_f64() != Some(0.),
        Value::String(x) => !x.is_empty(),
        _ => true,
    }
}
fn date_time(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text(v))
        .ok()
        .map(|t| t.timestamp_millis())
        .or_else(|| {
            NaiveDate::from_num_days_from_ce_opt(day(v)?)?
                .and_hms_opt(0, 0, 0)
                .map(|d| d.and_utc().timestamp_millis())
        })
}
fn csv_field(s: &str) -> String {
    if s.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}
#[derive(Default)]
struct TableOrder;
type TableKey<'a> = (
    &'a [Value],
    &'a [(&'a str, &'a str, &'a str)],
    &'a str,
    &'a str,
    bool,
);
impl ComputerMut<TableKey<'_>, Arc<Vec<usize>>> for TableOrder {
    fn compute(&mut self, (rows, cols, query, key, desc): TableKey<'_>) -> Arc<Vec<usize>> {
        let search = query.trim().to_lowercase();
        let mut sorted: Vec<_> = (0..rows.len())
            .filter(|&i| {
                let r = &rows[i];
                search.is_empty()
                    || cols
                        .iter()
                        .any(|(k, _, _)| value_text(&r[*k]).to_lowercase().contains(&search))
            })
            .collect();
        if let Some((_, _, kind)) = cols.iter().find(|(k, _, _)| *k == key) {
            sorted.sort_by(|a, b| {
                let c = cell_cmp(&rows[*a][key], &rows[*b][key], kind);
                if desc { c.reverse() } else { c }
            });
        }
        Arc::new(sorted)
    }
}
#[cfg(feature = "qa-input")]
fn qa_target(ui: &Ui, label: &str, r: &egui::Response) {
    if ui.clip_rect().contains(r.rect.center()) {
        crate::qa_input::target(ui.ctx(), label, r.rect.center());
    }
}
fn table(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let rows = array(&p["rows"]);
    let mut cols: Vec<(&str, &str, &str)> = array(&p["columns"])
        .iter()
        .map(|c| {
            (
                text(&c["key"]),
                c["label"].as_str().unwrap_or(text(&c["key"])),
                text(&c["type"]),
            )
        })
        .collect();
    if cols.is_empty()
        && let Some(first) = rows.first().and_then(Value::as_object)
    {
        for key in first.keys() {
            let numbers = rows
                .iter()
                .all(|r| r[key].is_null() || numeric_cell(&r[key]).is_some());
            cols.push((key, key, if numbers { "number" } else { "string" }));
        }
    }
    let page_size = p["pageSize"]
        .as_f64()
        .unwrap_or(10.)
        .round()
        .clamp(5., 100.) as usize;
    let mut patch = None;
    let mut query = text(&s["query"]).to_owned();
    let mut export = false;
    ui.horizontal_wrapped(|ui| {
        if rows.len() > page_size
            && ui
                .add(
                    egui::TextEdit::singleline(&mut query)
                        .hint_text("Search")
                        .desired_width(130.),
                )
                .changed()
        {
            patch = Some(json!({"query":query,"page":0}));
        }
        export = ui.button(crate::pi_table_export::LABEL).clicked();
    });
    let sort = &s["sort"];
    let key = text(&sort["key"]);
    let desc = sort["dir"] == "desc";
    let sorted = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<Arc<Vec<usize>>, TableOrder>>()
            .get((rows, cols.as_slice(), query.as_str(), key, desc))
    });
    if export {
        let name = p["title"]
            .as_str()
            .unwrap_or("table")
            .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        crate::pi_table_export::write(ui, &name, || {
            let mut csv = String::from("\u{feff}");
            csv.push_str(
                &cols
                    .iter()
                    .map(|(_, label, _)| csv_field(label))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            for &idx in sorted.iter() {
                let row = &rows[idx];
                csv.push('\n');
                csv.push_str(
                    &cols
                        .iter()
                        .map(|(k, _, _)| csv_field(&value_text(&row[*k])))
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            csv
        });
    }
    let pages = sorted.len().div_ceil(page_size).max(1);
    let page = index(&s["page"]).min(pages - 1);
    egui::ScrollArea::horizontal()
        .id_salt("table-scroll")
        .show(ui, |ui| {
            egui::Grid::new("table").striped(true).show(ui, |ui| {
                for (k, label, _) in &cols {
                    let mark = if *k == key {
                        if desc { " ↓" } else { " ↑" }
                    } else {
                        ""
                    };
                    let response = ui.button(format!("{label}{mark}"));
                    #[cfg(feature = "qa-input")]
                    qa_target(ui, &format!("Canvas column {label}"), &response);
                    if response.clicked() {
                        let next = if *k != key {
                            json!({"key":k,"dir":"asc"})
                        } else if !desc {
                            json!({"key":k,"dir":"desc"})
                        } else {
                            Value::Null
                        };
                        patch = Some(json!({"sort":next}));
                    }
                }
                ui.end_row();
                for (at, &idx) in sorted
                    .iter()
                    .skip(page * page_size)
                    .take(page_size)
                    .enumerate()
                {
                    let row = &rows[idx];
                    for (k, _, kind) in &cols {
                        let v = &row[*k];
                        if v.is_null() || v == "" {
                            ui.weak("—");
                        } else if *kind == "boolean" {
                            ui.label(if v == true || v == "true" || v == 1 {
                                "✓"
                            } else {
                                "✕"
                            });
                        } else {
                            let cell = ui.label(value_text(v).as_ref());
                            #[cfg(feature = "qa-input")]
                            if at == 0 && cols.first().is_some_and(|c| c.0 == *k) {
                                qa_target(ui, &format!("Canvas first {}", value_text(v)), &cell);
                            }
                            #[cfg(not(feature = "qa-input"))]
                            let _ = (at, cell);
                        }
                    }
                    ui.end_row();
                }
            })
        });
    if sorted.is_empty() {
        ui.weak("No rows");
    }
    if rows.len() > page_size {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(page > 0, egui::Button::new("Previous"))
                .clicked()
            {
                patch = Some(json!({"page":page-1}));
            }
            ui.label(format!(
                "{}–{} / {}",
                if sorted.is_empty() {
                    0
                } else {
                    page * page_size + 1
                },
                ((page + 1) * page_size).min(sorted.len()),
                sorted.len()
            ));
            let next = ui.add_enabled(page + 1 < pages, egui::Button::new("Next"));
            #[cfg(feature = "qa-input")]
            qa_target(ui, "Canvas next page", &next);
            if next.clicked() {
                patch = Some(json!({"page":page+1}));
            }
        });
    }
    patch
}
fn tree(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let nodes = array(&p["nodes"]);
    let by_id: HashMap<_, _> = nodes.iter().map(|n| (text(&n["id"]), n)).collect();
    let mut current = by_id.get(text(&p["start"])).copied().unwrap_or(&nodes[0]);
    let steps = array(&s["steps"]);
    let mut trail = Vec::new();
    for step in steps {
        if current["id"] != step["node"] {
            break;
        }
        let Some(opt) = current["options"].get(index(&step["choice"])) else {
            break;
        };
        let Some(next) = by_id.get(text(&opt["next"])).copied() else {
            break;
        };
        trail.push(text(&opt["label"]));
        current = next;
    }
    let mut patch = None;
    if !trail.is_empty() {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Back").clicked() {
                patch = Some(json!({"steps":&steps[..trail.len()-1]}));
            }
            if ui.button("Reset").clicked() {
                patch = Some(json!({"steps":[]}));
            }
            for (i, label) in trail.iter().enumerate() {
                if ui.link(*label).clicked() {
                    patch = Some(json!({"steps":&steps[..i]}));
                }
            }
        });
    }
    ui.strong(text(&current["text"]));
    if let Some(detail) = current["detail"].as_str() {
        ui.label(detail);
    }
    let options = array(&current["options"]);
    if options.is_empty() {
        ui.weak("Conclusion");
        if ui.button("Start over").clicked() {
            patch = Some(json!({"steps":[]}));
        }
    }
    for (i, opt) in options.iter().enumerate() {
        if ui
            .add_enabled(
                by_id.contains_key(text(&opt["next"])),
                egui::Button::new(text(&opt["label"])),
            )
            .clicked()
        {
            let mut record = steps[..trail.len()].to_vec();
            record.push(json!({"node":current["id"],"choice":i}));
            patch = Some(json!({"steps":record}));
        }
    }
    patch
}
fn stripped_option(s: &str, i: usize) -> Option<&str> {
    let mut chars = s.trim_start().trim_start_matches('(').chars();
    let letter = chars.next()?.to_ascii_uppercase();
    if letter as u32 != 'A' as u32 + i as u32 {
        return None;
    }
    if !matches!(chars.next()?, ')' | '.' | ':' | '：' | '、' | '．') {
        return None;
    }
    let rest = chars.as_str();
    rest.starts_with(char::is_whitespace)
        .then(|| rest.trim_start())
}
fn options(q: &Value) -> Vec<&str> {
    let raw = array(&q["options"]);
    raw.iter()
        .enumerate()
        .map(|(i, v)| stripped_option(text(v), i))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_else(|| raw.iter().map(text).collect())
}
fn answer_index(raw: &Value, original: &[Value], display: &[&str]) -> Option<usize> {
    if let Some(n) = raw.as_f64() {
        return (n >= 0. && n.fract() == 0. && n < original.len() as f64).then_some(n as usize);
    }
    let input = raw.as_str()?.trim();
    if let Some(i) = original
        .iter()
        .position(|v| text(v).trim().to_lowercase() == input.to_lowercase())
        .or_else(|| {
            display
                .iter()
                .position(|v| v.trim().to_lowercase() == input.to_lowercase())
        })
    {
        return Some(i);
    }
    let letter = input
        .strip_prefix('(')
        .unwrap_or(input)
        .trim_end_matches(['.', ':', '：', '、', '．'])
        .trim_end_matches(')');
    if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() {
        let i = usize::from(letter.as_bytes()[0].to_ascii_uppercase() - b'A');
        return (i < original.len()).then_some(i);
    }
    input.parse::<usize>().ok().filter(|i| *i < original.len())
}
fn correct_answers(q: &Value) -> Vec<usize> {
    let raw = &q["answer"];
    let answers = raw
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(raw));
    let opts = options(q);
    let mut indices: Vec<_> = answers
        .iter()
        .filter_map(|v| answer_index(v, array(&q["options"]), &opts))
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
}
fn quiz(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let questions = array(&p["questions"]);
    let total = questions.len();
    let step_mode = p["mode"].as_str().map(|m| m == "step").unwrap_or(total > 3);
    let step = index(&s["step"]).min(total);
    let answers = &s["answers"];
    let mut graded = 0;
    let mut score = 0;
    let mut answered = 0;
    let correct: Vec<_> = questions.iter().map(correct_answers).collect();
    for (i, keys) in correct.iter().enumerate() {
        let picked = answers.get(i.to_string());
        answered += usize::from(picked.is_some());
        if !keys.is_empty() {
            graded += 1;
            score += usize::from(
                picked.is_some_and(|v| array(v).iter().map(index).eq(keys.iter().copied())),
            );
        }
    }
    let done = answered == total;
    let mut patch = None;
    let restart = || json!({"answers":{},"step":0,"draft":{}});
    ui.horizontal(|ui| {
        if done && graded > 0 {
            ui.strong(format!("Score {score}/{graded}"));
        } else {
            ui.label(format!("{answered}/{total}"));
        }
        if answered > 0 && ui.button("Restart").clicked() {
            patch = Some(restart());
        }
    });
    if step_mode {
        ui.add(egui::ProgressBar::new(answered as f32 / total as f32));
    }
    let summary = step_mode && step == total && done;
    for (i, q) in questions.iter().enumerate() {
        let idx = i.to_string();
        let chosen = answers.get(&idx);
        let keys = &correct[i];
        let picked: Vec<_> = array(chosen.unwrap_or(&Value::Null))
            .iter()
            .map(index)
            .collect();
        if summary {
            let mark = if keys.is_empty() {
                "•"
            } else if picked == *keys {
                "✓"
            } else {
                "✕"
            };
            if ui
                .button(format!("{mark}  {}", text(&q["question"])))
                .clicked()
            {
                patch = Some(json!({"step":i}));
            }
            continue;
        }
        if step_mode && i != step.min(total - 1) {
            continue;
        }
        ui.separator();
        ui.strong(format!("{}. {}", i + 1, text(&q["question"])));
        let multi = keys.len() > 1;
        let mut draft: Vec<_> = array(&s["draft"][&idx]).iter().map(index).collect();
        let mut commit = None;
        for (at, option) in options(q).into_iter().enumerate() {
            let checked = if chosen.is_some() {
                picked.contains(&at)
            } else {
                draft.contains(&at)
            };
            let letter = (b'A' + at as u8) as char;
            let mut caption = RichText::new(format!("{letter}. {option}"));
            if chosen.is_some() {
                if keys.contains(&at) {
                    caption = caption.color(series_color(1));
                } else if checked && !keys.is_empty() {
                    caption = caption.color(series_color(5));
                }
            }
            let clicked = ui
                .add_enabled_ui(chosen.is_none(), |ui| {
                    if multi {
                        let mut on = checked;
                        ui.checkbox(&mut on, caption).clicked()
                    } else {
                        ui.radio(checked, caption).clicked()
                    }
                })
                .inner;
            if clicked && multi {
                if checked {
                    draft.retain(|v| *v != at)
                } else {
                    draft.push(at)
                }
                let mut drafts = s["draft"].as_object().cloned().unwrap_or_default();
                drafts.insert(idx.clone(), json!(draft));
                patch = Some(json!({"draft":drafts}));
            } else if clicked {
                commit = Some(vec![at]);
            }
        }
        if chosen.is_none()
            && multi
            && ui
                .add_enabled(!draft.is_empty(), egui::Button::new("Check answer"))
                .clicked()
        {
            draft.sort_unstable();
            commit = Some(draft);
        }
        if let Some(change) = commit {
            let mut map = answers.as_object().cloned().unwrap_or_default();
            map.insert(idx, json!(change));
            patch = Some(json!({"answers":map}));
        }
        if chosen.is_some() {
            if !keys.is_empty() {
                if picked == *keys {
                    ui.colored_label(series_color(1), "Correct");
                } else {
                    ui.colored_label(series_color(5), "Incorrect");
                }
            }
            if let Some(explanation) = q["explanation"].as_str() {
                ui.label(explanation);
            }
        }
    }
    if step_mode && !summary {
        ui.horizontal(|ui| {
            let current = step.min(total - 1);
            if ui
                .add_enabled(current > 0, egui::Button::new("Previous"))
                .clicked()
            {
                patch = Some(json!({"step":current-1}));
            }
            ui.label(format!("{} / {total}", current + 1));
            let last = current + 1 == total;
            let enabled = if last {
                done
            } else {
                answers.get(current.to_string()).is_some()
            };
            if ui
                .add_enabled(
                    enabled,
                    egui::Button::new(if last { "See result" } else { "Next" }),
                )
                .clicked()
            {
                patch = Some(json!({"step":current+1}));
            }
        });
    }
    patch
}

// Store only indices. The cache evicts discarded canvases and identical frames reuse the edit script.
#[derive(Default)]
struct DiffComputer;
#[derive(Clone, Copy, Hash)]
struct Pair {
    old: Option<usize>,
    new: Option<usize>,
}
struct DiffModel {
    rows: Vec<Pair>,
    old: Vec<std::ops::Range<usize>>,
    new: Vec<std::ops::Range<usize>>,
    added: usize,
    removed: usize,
}
impl ComputerMut<(&str, &str), Arc<DiffModel>> for DiffComputer {
    fn compute(&mut self, (a, b): (&str, &str)) -> Arc<DiffModel> {
        let old: Vec<_> = a.split('\n').map(|s| s.trim_end_matches('\r')).collect();
        let new: Vec<_> = b.split('\n').map(|s| s.trim_end_matches('\r')).collect();
        let mut matches = vec![];
        if old.len() + new.len() <= 6000 {
            common_lines(&old, &new, 0, 0, &mut matches);
        }
        let mut rows = vec![];
        let (mut i, mut j) = (0, 0);
        for (x, y) in matches
            .into_iter()
            .chain(std::iter::once((old.len(), new.len())))
        {
            for at in i..x {
                rows.push(Pair {
                    old: Some(at),
                    new: None,
                });
            }
            for at in j..y {
                rows.push(Pair {
                    old: None,
                    new: Some(at),
                });
            }
            if x < old.len() {
                rows.push(Pair {
                    old: Some(x),
                    new: Some(y),
                });
            }
            i = x + 1;
            j = y + 1;
        }
        let offsets = |value: &str| {
            let mut from = 0;
            value
                .split('\n')
                .map(|line| {
                    let range = from..from + line.trim_end_matches('\r').len();
                    from += line.len() + 1;
                    range
                })
                .collect()
        };
        let added = rows.iter().filter(|r| r.old.is_none()).count();
        let removed = rows.iter().filter(|r| r.new.is_none()).count();
        Arc::new(DiffModel {
            rows,
            old: offsets(a),
            new: offsets(b),
            added,
            removed,
        })
    }
}
// Hirschberg's LCS bounds auxiliary storage by the number of lines, even for unrelated inputs.
fn lcs_lengths<'a>(a: impl Iterator<Item = &'a &'a str>, b: &[&str], reverse: bool) -> Vec<usize> {
    let mut lengths = vec![0; b.len() + 1];
    for x in a {
        let mut diagonal = 0;
        for j in 0..b.len() {
            let old = lengths[j + 1];
            let y = b[if reverse { b.len() - 1 - j } else { j }];
            lengths[j + 1] = if *x == y {
                diagonal + 1
            } else {
                old.max(lengths[j])
            };
            diagonal = old;
        }
    }
    lengths
}
fn common_lines(
    a: &[&str],
    b: &[&str],
    mut left: usize,
    mut right: usize,
    out: &mut Vec<(usize, usize)>,
) {
    let mut a = a;
    let mut b = b;
    while !a.is_empty() && !b.is_empty() && a[0] == b[0] {
        out.push((left, right));
        left += 1;
        right += 1;
        a = &a[1..];
        b = &b[1..];
    }
    if a.is_empty() || b.is_empty() {
        return;
    }
    if a.len() == 1 {
        if let Some(j) = b.iter().position(|s| *s == a[0]) {
            out.push((left, right + j));
        }
        return;
    }
    let mid = a.len() / 2;
    let pivot = {
        let forward = lcs_lengths(a[..mid].iter(), b, false);
        let back = lcs_lengths(a[mid..].iter().rev(), b, true);
        (0..=b.len())
            .max_by_key(|j| forward[*j] + back[b.len() - *j])
            .unwrap_or(0)
    };
    common_lines(&a[..mid], &b[..pivot], left, right, out);
    common_lines(&a[mid..], &b[pivot..], left + mid, right + pivot, out);
}
#[derive(Clone, Copy)]
enum DiffLine {
    Context(usize, usize),
    Change {
        old: Option<usize>,
        new: Option<usize>,
        side: Option<bool>,
    },
    Fold {
        at: usize,
        count: usize,
    },
}
#[derive(Default)]
struct DiffView;
impl ComputerMut<(&[Pair], bool, &Value), Arc<Vec<DiffLine>>> for DiffView {
    fn compute(&mut self, (rows, split, expanded): (&[Pair], bool, &Value)) -> Arc<Vec<DiffLine>> {
        let mut lines = vec![];
        let mut at = 0;
        while at < rows.len() {
            let context = rows[at].old.is_some() && rows[at].new.is_some();
            let end = at
                + rows[at..]
                    .iter()
                    .take_while(|r| (r.old.is_some() && r.new.is_some()) == context)
                    .count();
            if context {
                let lead = if at == 0 { 0 } else { 3 };
                let tail = if end == rows.len() { 0 } else { 3 };
                let fold = format!("fold-{at}");
                let hidden =
                    end - at > lead + tail + 2 && !array(expanded).iter().any(|v| v == &fold);
                let mut i = at;
                while i < end {
                    if hidden && i == at + lead {
                        let count = end - at - lead - tail;
                        lines.push(DiffLine::Fold { at, count });
                        i += count;
                    } else {
                        let r = rows[i];
                        lines.push(DiffLine::Context(r.old.unwrap(), r.new.unwrap()));
                        i += 1;
                    }
                }
            } else {
                let dels: Vec<_> = rows[at..end].iter().filter_map(|r| r.old).collect();
                let adds: Vec<_> = rows[at..end].iter().filter_map(|r| r.new).collect();
                if split {
                    for i in 0..dels.len().max(adds.len()) {
                        lines.push(DiffLine::Change {
                            old: dels.get(i).copied(),
                            new: adds.get(i).copied(),
                            side: None,
                        });
                    }
                } else {
                    for (i, &old) in dels.iter().enumerate() {
                        lines.push(DiffLine::Change {
                            old: Some(old),
                            new: adds.get(i).copied(),
                            side: Some(false),
                        });
                    }
                    for (i, &new) in adds.iter().enumerate() {
                        lines.push(DiffLine::Change {
                            old: dels.get(i).copied(),
                            new: Some(new),
                            side: Some(true),
                        });
                    }
                }
            }
            at = end;
        }
        Arc::new(lines)
    }
}
fn tokens(s: &str) -> Vec<&str> {
    let mut starts = vec![];
    let mut last = None;
    for (i, c) in s.char_indices() {
        let kind = if c.is_whitespace() {
            0
        } else if c.is_ascii_alphanumeric() || c == '_' {
            1
        } else {
            2
        };
        if last != Some(kind) || kind == 2 {
            starts.push(i)
        }
        last = Some(kind);
    }
    starts.push(s.len());
    starts.windows(2).map(|r| &s[r[0]..r[1]]).collect()
}
#[derive(Default)]
struct WordDiff;
type Highlights = Arc<(Vec<(usize, bool)>, Vec<(usize, bool)>)>;
impl ComputerMut<(&str, &str), Highlights> for WordDiff {
    fn compute(&mut self, (before, after): (&str, &str)) -> Highlights {
        let a = tokens(before);
        let b = tokens(after);
        let mut pairs = vec![];
        if a.len() + b.len() <= 6000 {
            common_lines(&a, &b, 0, 0, &mut pairs);
        }
        let runs = |words: &[&str], old: bool| {
            let mut kept = pairs
                .iter()
                .map(|(a, b)| if old { *a } else { *b })
                .peekable();
            let mut chunks: Vec<(usize, bool)> = vec![];
            let mut end = 0;
            for (idx, word) in words.iter().enumerate() {
                end += word.len();
                let changed = kept.next_if_eq(&idx).is_none();
                if let Some(last) = chunks.last_mut()
                    && last.1 == changed
                {
                    last.0 = end;
                } else {
                    chunks.push((end, changed));
                }
            }
            chunks
        };
        Arc::new((runs(&a, true), runs(&b, false)))
    }
}
fn diff_text(ui: &mut Ui, n: usize, line: &str, added: bool, pieces: &[(usize, bool)]) {
    let color = series_color(if added { 1 } else { 5 });
    let mark = if added { '+' } else { '−' };
    let normal = egui::TextFormat {
        font_id: FontId::monospace(12.),
        color,
        ..Default::default()
    };
    let accent = egui::TextFormat {
        background: color.gamma_multiply(0.24),
        ..normal.clone()
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(&format!("{:>3} {mark} ", n + 1), 0., normal.clone());
    if pieces.is_empty() {
        job.append(line, 0., normal)
    } else {
        let mut from = 0;
        for &(end, changed) in pieces {
            job.append(
                &line[from..end],
                0.,
                if changed {
                    accent.clone()
                } else {
                    normal.clone()
                },
            );
            from = end;
        }
    }
    let response = ui.add(egui::Label::new(job).truncate());
    if response.hovered() {
        response.on_hover_text(line);
    }
}
fn diff(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let (before, after) = (text(&p["before"]), text(&p["after"]));
    let model = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<Arc<DiffModel>, DiffComputer>>()
            .get((before, after))
    });
    let split = s["view"] == "split";
    let mut patch = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("+{}  −{}", model.added, model.removed));
        for (view, name) in [("unified", "Unified"), ("split", "Split")] {
            if ui
                .selectable_label(split == (view == "split"), name)
                .clicked()
            {
                patch = Some(json!({"view":view}));
            }
        }
        if ui.button("Copy after").clicked() {
            ui.ctx().copy_text(after.to_owned());
        }
    });
    if split {
        ui.columns(2, |c| {
            c[0].strong(p["beforeLabel"].as_str().unwrap_or("Before"));
            c[1].strong(p["afterLabel"].as_str().unwrap_or("After"));
        });
    }
    let lines = ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<Arc<Vec<DiffLine>>, DiffView>>()
            .get((model.rows.as_slice(), split, &s["expanded"]))
    });
    let old = |i: usize| &before[model.old[i].clone()];
    let new = |i: usize| &after[model.new[i].clone()];
    let row_height = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Monospace));
    egui::ScrollArea::vertical().max_height(520.).id_salt("diff-scroll").show_rows(ui,row_height,lines.len(),|ui,range|{
        for i in range {ui.allocate_ui_with_layout(vec2(ui.available_width(),row_height),egui::Layout::top_down(egui::Align::Min),|ui|{
            match lines[i]{
                DiffLine::Context(a,b)=>{
                    let label=|ui:&mut Ui,prefix:String|{let response=ui.add(egui::Label::new(RichText::new(format!("{prefix}  {}",old(a))).monospace()).truncate());if response.hovered(){response.on_hover_text(old(a));}};
                    if split{ui.columns(2,|c|{label(&mut c[0],format!("{:>3}",a+1));label(&mut c[1],format!("{:>3}",b+1));})}
                    else{label(ui,format!("{:>3} {:>3}",a+1,b+1));}
                }
                DiffLine::Fold{at,count}=>{if ui.button(format!("Show {count} unchanged lines")).clicked(){patch=Some(json!({"expanded":toggle(&s["expanded"],&format!("fold-{at}"))}));}}
                DiffLine::Change{old:a,new:b,side}=>{
                    let words=a.zip(b).map(|(a,b)|ui.memory_mut(|m|m.caches.cache::<FrameCache<Highlights,WordDiff>>().get((old(a),new(b)))));
                    let display=|ui:&mut Ui,added|{if added{if let Some(b)=b{diff_text(ui,b,new(b),true,words.as_ref().map(|p|p.1.as_slice()).unwrap_or(&[]));}}
                        else if let Some(a)=a{diff_text(ui,a,old(a),false,words.as_ref().map(|p|p.0.as_slice()).unwrap_or(&[]));}};
                    if let Some(added)=side{display(ui,added);}else{ui.columns(2,|c|{display(&mut c[0],false);display(&mut c[1],true);});}
                }
            }
        });}
    });
    patch
}

#[derive(Clone, Copy)]
struct Axis {
    lo: f64,
    hi: f64,
}
impl Axis {
    fn empty() -> Self {
        Self {
            lo: f64::INFINITY,
            hi: f64::NEG_INFINITY,
        }
    }
    fn include(&mut self, n: f64) {
        if n.is_finite() {
            self.lo = self.lo.min(n);
            self.hi = self.hi.max(n);
        }
    }
    fn finish(self) -> Self {
        if !self.lo.is_finite() {
            return Self { lo: 0., hi: 1. };
        }
        if self.lo == self.hi {
            let pad = self.lo.abs().max(1.) * 0.1;
            return Self {
                lo: self.lo - pad,
                hi: self.hi + pad,
            };
        }
        self
    }
    fn fraction(self, n: f64) -> f32 {
        let span = self.hi - self.lo;
        let ratio = if span.is_finite() {
            (n - self.lo) / span
        } else {
            (n * 0.5 - self.lo * 0.5) / (self.hi * 0.5 - self.lo * 0.5)
        };
        ratio.clamp(0., 1.) as f32
    }
}
fn mark_text(ui: &Ui, pos: Pos2, anchor: Align2, value: impl ToString) {
    ui.painter().text(
        pos,
        anchor,
        value.to_string(),
        FontId::proportional(10.),
        ui.visuals().weak_text_color(),
    );
}
fn chart(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let ty = text(&p["type"]);
    let series = array(&p["series"]);
    let full: Vec<_> = series.iter().enumerate().collect();
    if matches!(ty, "pie" | "donut") {
        pie(ui, p, ty == "donut");
        return None;
    }
    let mut patch = None;
    let hide = array(&s["hidden"]);
    let mut visible: Vec<_> = full
        .iter()
        .copied()
        .filter(|(_, entry)| !hide.iter().any(|h| h == text(&entry["name"])))
        .collect();
    if series.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for (i, entry) in &full {
                let name = text(&entry["name"]);
                let on = !hide.iter().any(|h| h == name);
                if ui
                    .selectable_label(on, RichText::new(name).color(series_color(*i)))
                    .clicked()
                {
                    patch = Some(json!({"hidden":toggle(&s["hidden"],name)}));
                }
            }
        });
    }
    if visible.is_empty() {
        visible = full;
    }
    let count = visible
        .iter()
        .map(|(_, s)| array(&s["data"]).len())
        .max()
        .unwrap_or(0)
        .max(array(&p["x"]).len())
        .max(1);
    let horizontal = ty == "horizontal-bar";
    let scatter = ty == "scatter";
    let stacked = p["stacked"] == true;
    let kind = |entry: &Value| -> &'static str {
        if horizontal {
            "bar"
        } else if scatter {
            "scatter"
        } else {
            match entry["type"].as_str().unwrap_or(ty) {
                "bar" => "bar",
                "area" => "area",
                _ => "line",
            }
        }
    };
    let mut axes = [Axis::empty(); 2];
    let mut sums = vec![[[0f64; 2]; 2]; count];
    let mut bands = Vec::with_capacity(visible.len());
    for (i, entry) in &visible {
        let axis = usize::from(!horizontal && entry["axis"] == "right");
        let kind = kind(entry);
        let stack = stacked && matches!(kind, "bar" | "area");
        if matches!(kind, "bar" | "area") {
            axes[axis].include(0.);
        }
        let mut points = Vec::with_capacity(array(&entry["data"]).len());
        for (at, v) in array(&entry["data"]).iter().enumerate() {
            points.push(v.as_f64().map(|n| {
                let sum = &mut sums[at][axis][usize::from(n < 0.)];
                let start = if stack { *sum } else { 0. };
                let end = start + n;
                if stack {
                    *sum = end;
                }
                axes[axis].include(end);
                (start, end)
            }));
        }
        bands.push((*i, *entry, axis, kind, points));
    }
    let axes = axes.map(Axis::finish);
    let row_h = if stacked {
        24.
    } else {
        (visible.len() as f32 * 10. + 10.).max(26.)
    };
    let height = if horizontal {
        row_h * count as f32 + 26.
    } else {
        p["height"]
            .as_f64()
            .unwrap_or(220.)
            .round()
            .clamp(160., 420.) as f32
    };
    let (bounds, response) =
        ui.allocate_exact_size(vec2(ui.available_width().max(1.), height), Sense::hover());
    let margin = if horizontal {
        (bounds.width() * 0.24).min(100.)
    } else {
        40.min((bounds.width() * 0.2) as i32) as f32
    };
    let right = if visible.iter().any(|(_, s)| s["axis"] == "right") {
        42.
    } else {
        10.
    };
    let r = Rect::from_min_max(
        bounds.min + vec2(margin, 8.),
        pos2(
            (bounds.right() - right).max(bounds.left() + margin + 1.),
            bounds.bottom() - 24.,
        ),
    );
    let bars = bands.iter().filter(|(_, _, _, t, _)| *t == "bar").count();
    let step = r.width() / count as f32;
    let xs: Vec<_> = (0..count)
        .map(|i| {
            text(&p["x"][i])
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .unwrap_or(i as f64)
        })
        .collect();
    let mut xaxis = Axis::empty();
    for n in &xs {
        xaxis.include(*n);
    }
    let xaxis = xaxis.finish();
    let x = |i: usize| {
        if scatter {
            r.left() + xaxis.fraction(xs[i]) * r.width()
        } else if bars > 0 || count == 1 {
            r.left() + (i as f32 + 0.5) * step
        } else {
            r.left() + i as f32 * r.width() / (count - 1) as f32
        }
    };
    let y = |axis: usize, n: f64| r.bottom() - axes[axis].fraction(n) * r.height();
    let line = Stroke::new(1_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let painter = ui.painter_at(r);
    for i in 0..=4 {
        let f = i as f32 / 4.;
        if horizontal {
            let xx = r.left() + f * r.width();
            painter.line_segment([pos2(xx, r.top()), pos2(xx, r.bottom())], line);
            mark_text(
                ui,
                pos2(xx, r.bottom() + 2.),
                Align2::CENTER_TOP,
                tick(axes[0].lo * (1. - f as f64) + axes[0].hi * f as f64),
            );
        } else {
            let yy = r.bottom() - f * r.height();
            painter.line_segment([pos2(r.left(), yy), pos2(r.right(), yy)], line);
            for (a, &axis) in axes.iter().enumerate() {
                if a == 0 || bands.iter().any(|b| b.2 == 1) {
                    mark_text(
                        ui,
                        pos2(
                            if a == 0 {
                                r.left() - 3.
                            } else {
                                r.right() + 3.
                            },
                            yy,
                        ),
                        if a == 0 {
                            Align2::RIGHT_CENTER
                        } else {
                            Align2::LEFT_CENTER
                        },
                        tick(axis.lo * (1. - f as f64) + axis.hi * f as f64),
                    );
                }
            }
        }
    }
    let label_every = (count as f32 / (r.width() / 50.).max(1.)).ceil().max(1.) as usize;
    for at in 0..count {
        if horizontal {
            let yy = r.top() + r.height() * (at as f32 + 0.5) / count as f32;
            if ui.clip_rect().y_range().contains(yy) {
                mark_text(
                    ui,
                    pos2(r.left() - 3., yy),
                    Align2::RIGHT_CENTER,
                    category(&p["x"], at),
                );
            }
        } else if at % label_every == 0 {
            mark_text(
                ui,
                pos2(x(at), r.bottom() + 6.),
                if !scatter && bars == 0 && count > 1 && at == 0 {
                    Align2::LEFT_TOP
                } else if !scatter && bars == 0 && count > 1 && at + 1 == count {
                    Align2::RIGHT_TOP
                } else {
                    Align2::CENTER_TOP
                },
                category(&p["x"], at),
            );
        }
    }
    let mut bar_group = 0;
    for (i, _, axis, kind, points) in &bands {
        let col = series_color(*i);
        let groups = if stacked { 1 } else { bars.max(1) } as f32;
        let mut previous = None;
        for (at, point) in points.iter().enumerate() {
            let Some((start, end)) = point else {
                previous = None;
                continue;
            };
            let hi = pos2(x(at), y(*axis, *end));
            let lo = pos2(hi.x, y(*axis, *start));
            match *kind {
                "bar" => {
                    let rect = if horizontal {
                        let rh = r.height() / count as f32;
                        let band = (rh * 0.75) / groups;
                        let top = r.top() + (at as f32 + 0.125) * rh + bar_group as f32 * band;
                        Rect::from_two_pos(
                            pos2(r.left() + axes[*axis].fraction(*start) * r.width(), top),
                            pos2(
                                r.left() + axes[*axis].fraction(*end) * r.width(),
                                top + band,
                            ),
                        )
                    } else {
                        let band = step * 0.78 / groups;
                        let left = hi.x - step * 0.39 + bar_group as f32 * band;
                        Rect::from_two_pos(pos2(left, lo.y), pos2(left + band.max(1.), hi.y))
                    };
                    if ui.is_rect_visible(rect) {
                        painter.rect_filled(rect, 1., col);
                    }
                }
                "scatter" => {
                    painter.circle_filled(hi, 3., col);
                }
                _ => {
                    if let Some((old_hi, old_lo)) = previous {
                        if *kind == "area" {
                            painter.add(egui::Shape::convex_polygon(
                                vec![old_hi, hi, lo, old_lo],
                                col.gamma_multiply(0.32),
                                Stroke::NONE,
                            ));
                        }
                        painter.line_segment([old_hi, hi], Stroke::new(2_f32, col));
                    } else {
                        painter.circle_filled(hi, 2., col);
                    }
                    previous = Some((hi, lo));
                }
            }
        }
        if *kind == "bar" && !stacked {
            bar_group += 1;
        }
    }
    if let Some(pos) = response.hover_pos().filter(|pos| r.contains(*pos)) {
        let at = if horizontal {
            (((pos.y - r.top()) / r.height() * count as f32) as usize).min(count - 1)
        } else {
            (0..count)
                .min_by(|a, b| (x(*a) - pos.x).abs().total_cmp(&(x(*b) - pos.x).abs()))
                .unwrap_or(0)
        };
        response.on_hover_ui(|ui| {
            ui.strong(category(&p["x"], at));
            for (i, entry) in &visible {
                if let Some(n) = entry["data"][at].as_f64() {
                    let unit = if entry["axis"] == "right" {
                        text(&p["rightUnit"])
                    } else {
                        text(&p["unit"])
                    };
                    ui.colored_label(
                        series_color(*i),
                        format!("{}  {} {unit}", text(&entry["name"]), tick(n)),
                    );
                }
            }
        });
    }
    patch
}
fn pie(ui: &mut Ui, p: &Value, donut: bool) {
    let series = array(&p["series"]);
    let per_series = series.len() > 1 && series.iter().all(|e| array(&e["data"]).len() <= 1);
    let slices: Vec<_> = if per_series {
        series
            .iter()
            .enumerate()
            .filter_map(|(i, e)| Some((i, text(&e["name"]).to_owned(), e["data"][0].as_f64()?)))
            .collect()
    } else {
        array(&series[0]["data"])
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some((i, category(&p["x"], i), v.as_f64()?)))
            .collect()
    };
    let slices: Vec<_> = slices.into_iter().filter(|(_, _, v)| *v > 0.).collect();
    let max = slices.iter().map(|s| s.2).fold(0f64, f64::max);
    let total: f64 = slices.iter().map(|s| s.2 / max).sum();
    let size = ui.available_width().clamp(1., 195.);
    let (r, response) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let center = r.center();
    let radius = (size / 2. - 4.).max(1.);
    let inner = if donut { radius * 0.62 } else { 0. };
    let mut angle = -std::f32::consts::FRAC_PI_2;
    let mut hover = None;
    for (i, label, n) in &slices {
        let part = (n / max / total) as f32;
        let len = part * std::f32::consts::TAU;
        let subdivision = (part * 128.).ceil().max(1.) as usize;
        for at in 0..subdivision {
            let a = angle + len * at as f32 / subdivision as f32;
            let b = angle + len * (at + 1) as f32 / subdivision as f32;
            let dir = |v: f32| vec2(v.cos(), v.sin());
            let mut points = vec![
                center + radius * dir(a),
                center + radius * dir(b),
                center + inner * dir(b),
            ];
            if donut {
                points.push(center + inner * dir(a));
            }
            ui.painter().add(egui::Shape::convex_polygon(
                points,
                series_color(*i),
                Stroke::NONE,
            ));
        }
        if let Some(pos) = response.hover_pos() {
            let v = pos - center;
            let a = (v.angle() + std::f32::consts::FRAC_PI_2).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::FRAC_PI_2;
            if (inner..=radius).contains(&v.length()) && a >= angle && a <= angle + len {
                hover = Some(format!(
                    "{label} · {} {} ({:.1}%)",
                    tick(*n),
                    text(&p["unit"]),
                    part * 100.
                ));
            }
        }
        angle += len;
    }
    if let Some(label) = hover {
        response.on_hover_text(label);
    }
    ui.horizontal_wrapped(|ui| {
        for (i, name, n) in slices {
            ui.colored_label(
                series_color(i),
                format!("● {name}  {}  ({:.1}%)", tick(n), n / max / total * 100.),
            );
        }
    });
}

struct Task<'a> {
    raw: &'a Value,
    key: String,
    group: &'a str,
    start: i32,
    end: i32,
    milestone: bool,
    progress: Option<f32>,
    deps: Vec<usize>,
}
fn tasks(p: &Value) -> Vec<Task<'_>> {
    let mut tasks = vec![];
    let mut refs = HashMap::new();
    let mut used = std::collections::HashSet::new();
    for (i, raw) in array(&p["tasks"]).iter().enumerate() {
        let name = text(&raw["name"]);
        let mut key = raw["id"].as_str().unwrap_or(name).trim().to_owned();
        if key.is_empty() {
            key = format!("task-{i}");
        }
        if !used.insert(key.clone()) {
            key = format!("{key}#{i}");
            used.insert(key.clone());
        }
        if let Some(id) = raw["id"].as_str() {
            refs.entry(id).or_insert(i);
        }
        refs.entry(name).or_insert(i);
        let start = day(&raw["start"]).unwrap_or(0);
        let end = day(&raw["end"]).map(|s| s + 1).unwrap_or_else(|| {
            start.saturating_add(
                raw["duration"]
                    .as_f64()
                    .map(|v| v.round().clamp(0., i32::MAX as f64) as i32)
                    .unwrap_or(i32::from(raw["milestone"] != true)),
            )
        });
        let milestone = raw["milestone"] == true || end == start;
        let end = if milestone { start } else { end.max(start + 1) };
        let progress = raw["progress"]
            .as_f64()
            .map(|x| (if x > 1. { x / 100. } else { x }).clamp(0., 1.) as f32);
        tasks.push(Task {
            raw,
            key,
            group: text(&raw["group"]).trim(),
            start,
            end,
            milestone,
            progress,
            deps: vec![],
        });
    }
    for (i, t) in tasks.iter_mut().enumerate() {
        let d = &t.raw["dependsOn"];
        let values = d
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(d));
        for v in values {
            if let Some(&j) = refs.get(text(v).trim())
                && j != i
                && !t.deps.contains(&j)
            {
                t.deps.push(j);
            }
        }
    }
    tasks
}
fn chain(tasks: &[Task<'_>], root: usize) -> Vec<bool> {
    let mut seen = vec![false; tasks.len()];
    seen[root] = true;
    for upstream in [true, false] {
        let mut todo = vec![root];
        while let Some(i) = todo.pop() {
            for j in 0..tasks.len() {
                if !seen[j]
                    && if upstream {
                        tasks[i].deps.contains(&j)
                    } else {
                        tasks[j].deps.contains(&i)
                    }
                {
                    seen[j] = true;
                    todo.push(j);
                }
            }
        }
    }
    seen
}
fn date_label(n: i32) -> String {
    NaiveDate::from_num_days_from_ce_opt(n)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}
fn gantt(ui: &mut Ui, p: &Value, s: &Value) -> Option<Value> {
    let tasks = tasks(p);
    let low = tasks.iter().map(|t| t.start).min().unwrap_or(1);
    let high = tasks
        .iter()
        .map(|t| t.end.max(t.start + 1))
        .max()
        .unwrap_or(low + 1);
    let span = (i64::from(high) - i64::from(low)).max(1);
    let scale = s["scale"]
        .as_str()
        .or(p["scale"].as_str())
        .unwrap_or(if span <= 35 {
            "day"
        } else if span <= 200 {
            "week"
        } else {
            "month"
        });
    let mut patch = None;
    ui.horizontal(|ui| {
        for name in ["day", "week", "month"] {
            if ui.selectable_label(scale == name, name).clicked() {
                patch = Some(json!({"scale":name}));
            }
        }
    });
    let focus = tasks.iter().position(|t| s["focus"] == t.key);
    let highlight = focus.map(|i| chain(&tasks, i));
    let collapsed = array(&s["collapsed"]);
    enum Row<'a> {
        Group(&'a str, Vec<usize>),
        Item(usize),
    }
    let mut rows = vec![];
    let mut groups = vec![];
    for (i, t) in tasks.iter().enumerate() {
        if t.group.is_empty() {
            rows.push(Row::Item(i));
        } else if !groups.contains(&t.group) {
            groups.push(t.group);
            let members: Vec<_> = tasks
                .iter()
                .enumerate()
                .filter(|(_, a)| a.group == t.group)
                .map(|(j, _)| j)
                .collect();
            rows.push(Row::Group(t.group, members.clone()));
            if !collapsed.iter().any(|g| g == t.group) {
                rows.extend(members.into_iter().map(Row::Item));
            }
        }
    }
    let min_day = low.saturating_sub(1);
    let total = (span + 2) as f32;
    let labels = ui.available_width().clamp(105., 175.);
    let density = match scale {
        "day" => 22.,
        "week" => 7.,
        _ => 1.7,
    };
    let width = (total * density)
        .min(16000.)
        .max(ui.available_width() - labels)
        .max(120.);
    let rh = 27.;
    let header = 33.;
    let height = header + rh * rows.len() as f32;
    egui::ScrollArea::horizontal()
        .id_salt("gantt-time")
        .show(ui, |ui| {
            let (r, response) =
                ui.allocate_exact_size(vec2(labels + width, height), Sense::click());
            let x = |n: i32| {
                r.left() + labels + width * ((i64::from(n) - i64::from(min_day)) as f32 / total)
            };
            let positions: HashMap<_, _> = rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| match row {
                    Row::Item(i) => Some((*i, r.top() + header + (index as f32 + 0.5) * rh)),
                    _ => None,
                })
                .collect();
            let track = Rect::from_min_max(pos2(r.left() + labels, r.top()), r.max);
            let paint = ui.painter_at(track);
            let today = day(&p["today"])
                .unwrap_or_else(|| chrono::Local::now().date_naive().num_days_from_ce());
            let day_width = width / total;
            let mut date_i = match scale {
                "week" => min_day.saturating_sub(
                    NaiveDate::from_num_days_from_ce_opt(min_day)
                        .map(|d| d.weekday().num_days_from_monday() as i32)
                        .unwrap_or_default(),
                ),
                "month" => NaiveDate::from_num_days_from_ce_opt(min_day)
                    .and_then(|d| d.with_day(1))
                    .map(|d| d.num_days_from_ce())
                    .unwrap_or(min_day),
                _ => min_day,
            };
            // Only iterate calendar ticks fitting the allocated timeline. Very long ranges retain dates on hover.
            let skip = ((50. / day_width).ceil() as i32).max(1);
            while date_i <= high {
                let xx = x(date_i);
                if xx >= track.left() && xx <= track.right() {
                    paint.line_segment(
                        [pos2(xx, r.top() + header - 4.), pos2(xx, r.bottom())],
                        Stroke::new(1_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
                    );
                    if let Some(date) = NaiveDate::from_num_days_from_ce_opt(date_i) {
                        let fmt = if scale == "month" { "%b %Y" } else { "%b %d" };
                        paint.text(
                            pos2(xx + 2., r.top() + 3.),
                            Align2::LEFT_TOP,
                            date.format(fmt).to_string(),
                            FontId::proportional(10.),
                            ui.visuals().text_color(),
                        );
                    }
                }
                let step = match scale {
                    "week" => 7 * ((skip as i64 + 6) / 7) as i32,
                    "month" => NaiveDate::from_num_days_from_ce_opt(date_i)
                        .and_then(|d| {
                            d.checked_add_months(chrono::Months::new((skip as u32).div_ceil(28)))
                        })
                        .map(|d| d.num_days_from_ce() - date_i)
                        .unwrap_or(skip),
                    _ => skip,
                };
                let Some(next) = date_i.checked_add(step) else {
                    break;
                };
                date_i = next;
            }
            if today >= min_day && today <= high {
                let xx = x(today) + day_width * 0.5;
                paint.line_segment(
                    [pos2(xx, r.top() + 12.), pos2(xx, r.bottom())],
                    Stroke::new(1_f32, series_color(5)),
                );
                paint.text(
                    pos2(xx + 2., r.top() + 14.),
                    Align2::LEFT_TOP,
                    "Today",
                    FontId::proportional(10.),
                    series_color(5),
                );
            }
            for (i, t) in tasks.iter().enumerate() {
                if let Some(&target) = positions.get(&i) {
                    for dep in &t.deps {
                        if let Some(&start) = positions.get(dep) {
                            let x1 = x(tasks[*dep].end);
                            let x2 = x(t.start);
                            let elbow = if x2 >= x1 + 10. {
                                x1 + 6.
                            } else {
                                x1.max(x2) + 5.
                            };
                            let line = Stroke::new(
                                1_f32,
                                if highlight.as_ref().is_some_and(|seen| seen[i] && seen[*dep]) {
                                    series_color(0)
                                } else {
                                    ui.visuals().weak_text_color().gamma_multiply(0.5)
                                },
                            );
                            paint.line_segment([pos2(x1, start), pos2(elbow, start)], line);
                            paint.line_segment([pos2(elbow, start), pos2(elbow, target)], line);
                            paint.arrow(pos2(elbow, target), vec2(x2 - elbow, 0.), line);
                        }
                    }
                }
            }
            let mut clicked = false;
            for (at, row) in rows.iter().enumerate() {
                let yy = r.top() + header + rh * at as f32;
                let line = Rect::from_min_max(pos2(r.left(), yy), pos2(r.right(), yy + rh));
                if !ui.is_rect_visible(line) {
                    continue;
                }
                let lhs = Rect::from_min_max(line.min, pos2(track.left() - 4., line.bottom()));
                match row {
                    Row::Group(name, indices) => {
                        let closed = collapsed.iter().any(|v| v == *name);
                        if ui
                            .put(
                                lhs,
                                egui::Button::new(format!(
                                    "{} {name} ({})",
                                    if closed { "▸" } else { "▾" },
                                    indices.len()
                                )),
                            )
                            .clicked()
                        {
                            patch = Some(json!({"collapsed":toggle(&s["collapsed"],name)}));
                            clicked = true;
                        }
                        let start = indices.iter().map(|i| tasks[*i].start).min().unwrap_or(low);
                        let end = indices.iter().map(|i| tasks[*i].end).max().unwrap_or(high);
                        paint.line_segment(
                            [
                                pos2(x(start), line.center().y),
                                pos2(x(end), line.center().y),
                            ],
                            Stroke::new(3_f32, ui.visuals().text_color()),
                        );
                    }
                    Row::Item(i) => {
                        let t = &tasks[*i];
                        let name = text(&t.raw["name"]);
                        let group = groups.iter().position(|g| *g == t.group).unwrap_or(0);
                        let mut color = series_color(group);
                        if highlight.as_ref().is_some_and(|seen| !seen[*i]) {
                            color = color.gamma_multiply(0.3);
                        }
                        let label = ui.put(lhs, egui::Button::selectable(focus == Some(*i), name));
                        let cy = line.center().y;
                        let rect = if t.milestone {
                            let c = pos2(x(t.start), cy);
                            let d = 5.;
                            paint.add(egui::Shape::convex_polygon(
                                vec![
                                    c + vec2(0., -d),
                                    c + vec2(d, 0.),
                                    c + vec2(0., d),
                                    c + vec2(-d, 0.),
                                ],
                                color,
                                Stroke::NONE,
                            ));
                            Rect::from_center_size(c, vec2(12., 14.))
                        } else {
                            let rect = Rect::from_min_max(
                                pos2(x(t.start), cy - 6.),
                                pos2(x(t.end).max(x(t.start) + 2.), cy + 6.),
                            );
                            paint.rect_filled(
                                rect,
                                2.,
                                color.gamma_multiply(if t.progress.is_some() { 0.48 } else { 1. }),
                            );
                            if let Some(progress) = t.progress {
                                paint.rect_filled(
                                    Rect::from_min_max(
                                        rect.min,
                                        pos2(rect.left() + progress * rect.width(), rect.bottom()),
                                    ),
                                    2.,
                                    color,
                                );
                            }
                            rect
                        };
                        let bar =
                            ui.interact(rect, ui.id().with(("gantt-task", i)), Sense::click());
                        if bar.clicked() || label.clicked() {
                            patch = Some(
                                json!({"focus":if focus==Some(*i){Value::Null}else{json!(t.key)}}),
                            );
                            clicked = true;
                        }
                        bar.on_hover_ui(|ui| {
                            ui.strong(name);
                            ui.label(format!(
                                "{} – {}",
                                date_label(t.start),
                                date_label(if t.milestone { t.start } else { t.end - 1 })
                            ));
                            if let Some(p) = t.progress {
                                ui.label(format!("{:.0}%", p * 100.));
                            }
                            for dep in &t.deps {
                                ui.label(format!("Depends on {}", text(&tasks[*dep].raw["name"])));
                            }
                        });
                    }
                }
            }
            if response.clicked() && !clicked && focus.is_some() {
                patch = Some(json!({"focus":null}));
            }
        });
    patch
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    fn example(id: &str) -> Value {
        let docs = include_str!("../../../doc/guide/pi-ui-examples.md");
        let fence = String::from_utf8(vec![96; 3]).unwrap();
        for body in docs.split(&format!("{fence}pi-ui\n")).skip(1) {
            let data: Value =
                serde_json::from_str(body.split_once(&format!("\n{fence}")).unwrap().0).unwrap();
            if data["id"] == id {
                return data;
            }
        }
        panic!("Missing reference fixture {id}");
    }
    fn harness(payload: Value) -> Harness<'static, Value> {
        Harness::builder()
            .with_size(vec2(1024., 800.))
            .build_ui_state(
                move |ui, s: &mut Value| {
                    if let Some(patch) =
                        show(ui, text(&payload["id"]), &payload, Some(s), "Copy JSON")
                    {
                        for (k, v) in patch.as_object().unwrap() {
                            s[k] = v.clone();
                        }
                    }
                },
                json!({}),
            )
    }
    fn click(h: &mut Harness<'_, Value>, label: &str) {
        h.get_by_label(label).click();
        h.run_steps(3);
    }
    #[test]
    fn renders_upstream_skill_examples_and_chart_variants() {
        for id in [
            "q3-kpis",
            "orders-vs-conversion",
            "traffic-sources",
            "dep-audit",
            "reading-list",
            "retry-fix",
            "app-wont-start",
            "js-event-loop",
            "v06-plan",
        ] {
            let payload = example(id);
            let title = text(&payload["props"]["title"]).to_owned();
            let h = harness(payload);
            h.get_by_label(&title);
        }
        for ty in [
            "line",
            "area",
            "bar",
            "scatter",
            "horizontal-bar",
            "pie",
            "donut",
        ] {
            let mut payload = example("orders-vs-conversion");
            payload["props"]["type"] = json!(ty);
            payload["props"]["stacked"] = json!(true);
            harness(payload).get_by_label("订单量与转化率");
        }
        let h = harness(json!({"component":"chart","props":{"type":"invalid"}}));
        h.get_by_label("Show source");
    }
    #[test]
    fn interactive_headers_write_canvas_read_state() {
        let mut table = harness(example("dep-audit"));
        click(&mut table, "体积 (KB)");
        assert_eq!(table.state()["sort"], json!({"key":"size","dir":"asc"}));
        click(&mut table, "体积 (KB) ↑");
        assert_eq!(table.state()["sort"]["dir"], "desc");
        click(&mut table, "体积 (KB) ↓");
        assert!(table.state()["sort"].is_null());
        let mut chart = harness(example("orders-vs-conversion"));
        click(&mut chart, "转化率");
        assert_eq!(chart.state()["hidden"], json!(["转化率"]));
        let mut diff = harness(example("retry-fix"));
        click(&mut diff, "Split");
        assert_eq!(diff.state()["view"], "split");
        let mut gantt = harness(example("v06-plan"));
        click(&mut gantt, "▾ 开发 (2)");
        assert_eq!(gantt.state()["collapsed"], json!(["开发"]));
        assert!(gantt.query_by_label("前端实现").is_none());
        click(&mut gantt, "联调测试");
        assert_eq!(gantt.state()["focus"], "qa");
        click(&mut gantt, "month");
        assert_eq!(gantt.state()["scale"], "month");
    }
    #[test]
    fn answers_quiz_and_replays_tree_via_real_controls() {
        let p = example("js-event-loop");
        let q = &p["props"]["questions"][0];
        let answer = correct_answers(q)[0];
        let label = format!("{}. {}", (b'A' + answer as u8) as char, options(q)[answer]);
        let mut h = harness(p);
        click(&mut h, &label);
        h.get_by_label("Correct");
        click(&mut h, "A. setTimeout");
        click(&mut h, "B. queueMicrotask");
        click(&mut h, "Check answer");
        h.get_by_label("Incorrect");
        h.get_by_label("Score 1/2");
        click(&mut h, "Restart");
        assert_eq!(h.state()["answers"], json!({}));
        let tree = example("app-wont-start");
        let first = &tree["props"]["nodes"][0];
        let label = text(&first["options"][0]["label"]).to_owned();
        let mut h = harness(tree);
        click(&mut h, &label);
        assert_eq!(h.state()["steps"][0]["choice"], 0);
        click(&mut h, "Back");
        assert_eq!(h.state()["steps"], json!([]));
    }
    #[test]
    fn diff_highlights_words_and_limits_the_number_of_visible_rows() {
        let mut computer = WordDiff;
        let (before, after) = ("retry request soon", "retry operation soon");
        let pieces = computer.compute((before, after));
        assert_eq!(pieces.0, vec![(6, false), (13, true), (18, false)]);
        assert_eq!(pieces.1, vec![(6, false), (15, true), (20, false)]);
        let before = (0..2000)
            .map(|i| format!("before {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = (0..2000)
            .map(|i| format!("after {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut view = harness(json!({"component":"diff","props":{"before":before,"after":after}}));
        let count = view.query_all_by_label_contains("before ").count();
        assert!((1..80).contains(&count), "Visible removal rows: {count}");
        click(&mut view, "Split");
        assert!(view.query_all_by_label_contains("after ").count() < 80);
        let source = (0..80)
            .map(|i| format!("unchanged {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut identical =
            harness(json!({"component":"diff","props":{"before":source,"after":source}}));
        click(&mut identical, "Show 80 unchanged lines");
        assert_eq!(identical.state()["expanded"], json!(["fold-0"]));
    }
}
