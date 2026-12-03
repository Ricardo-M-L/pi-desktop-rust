use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

mod project_paths;
pub(crate) use project_paths::same_project;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub cwd: PathBuf,
    pub name: String,
    pub first: String,
    pub parent: Option<PathBuf>,
    #[serde(default)]
    pub forked: bool,
    pub messages: usize,
    pub activity: i64,
}

pub(crate) fn session_workspace(file: &Path) -> Result<PathBuf> {
    let mut header = Vec::new();
    BufReader::new(File::open(file)?)
        .take(1 << 20)
        .read_until(b'\n', &mut header)?;
    let head: Head = serde_json::from_slice(&header)?;
    head.cwd
        .map(|cwd| crate::wsl::path::metadata_path(file, &cwd))
        .context("Missing session workspace")
}

pub(crate) fn preview_text(input: &str) -> String {
    input
        .split_whitespace()
        .filter_map(|word| {
            let (mention, path) = word.strip_prefix('@').map_or((false, word), |p| (true, p));
            let bytes = path.as_bytes();
            let absolute = (bytes.len() > 2
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\'))
                || path.starts_with(r"\\")
                || path
                    .strip_prefix('/')
                    .is_some_and(|tail| !tail.starts_with('/') && tail.contains('/'));
            if !absolute {
                return Some(std::borrow::Cow::Borrowed(word));
            }
            if path.rsplit_once('.').is_some_and(|(_, ext)| {
                [
                    "png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "heic", "avif",
                ]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
            }) {
                return None;
            }
            let name = path
                .rsplit(['/', '\\'])
                .find(|s| !s.is_empty())
                .unwrap_or(path);
            Some(if mention {
                std::borrow::Cow::Owned(format!("@{name}"))
            } else {
                std::borrow::Cow::Borrowed(name)
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}
impl Summary {
    pub fn title(&self) -> &str {
        let title = self.content_title();
        if title.is_empty() { "New session" } else { title }
    }

    pub(crate) fn content_title(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else {
            self.first
                .lines()
                .find(|s| !s.trim().is_empty())
                .unwrap_or(&self.first)
        }
    }
}

// Ignore binary attachments and other large block payloads when indexing the sidebar.
#[derive(Deserialize)]
struct Head {
    #[serde(rename = "type")]
    kind: String,
    id: Option<String>,
    cwd: Option<PathBuf>,
    name: Option<String>,
    #[serde(rename = "parentSession")]
    parent: Option<PathBuf>,
    timestamp: Option<String>,
    message: Option<SummaryMessage>,
}
#[derive(Deserialize)]
struct SummaryMessage {
    role: String,
    content: Option<Content>,
    timestamp: Option<i64>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Content {
    Plain(String),
    Blocks(Vec<TextBlock>),
}
#[derive(Deserialize)]
struct TextBlock {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Cache {
    summary: Summary,
    #[serde(skip)]
    last_id: Option<String>,
    size: u64,
    stamp: u128,
    file_id: u64,
    offset: u64,
    header: Option<bool>,
    #[serde(default)]
    header_time: i64,
    #[serde(default)]
    saw_entry_time: bool,
}

impl Cache {
    fn ingest(&mut self, line: &[u8], track_tail: bool) {
        let Ok(entry) = serde_json::from_slice::<Head>(line) else {
            // Extensions can persist message shapes the sidebar does not display.
            // Such an entry still belongs to the tree when a mobile rename follows it.
            if track_tail && self.header == Some(true) {
                #[derive(Deserialize)]
                struct EntryId {
                    id: String,
                }
                if let Ok(entry) = serde_json::from_slice::<EntryId>(line) {
                    self.last_id = Some(entry.id);
                }
            }
            return;
        };
        if self.header.is_none() {
            self.header = Some(entry.kind == "session" && entry.cwd.is_some());
            self.summary.id = entry.id.unwrap_or_default();
            self.summary.cwd = entry.cwd.unwrap_or_default();
            self.summary.parent = entry.parent;
            self.header_time = timestamp(&entry.timestamp);
            self.summary.activity = self.header_time;
            return;
        }
        if track_tail && entry.id.is_some() && entry.kind != "session" {
            self.last_id = entry.id;
        }
        if !self.saw_entry_time && entry.timestamp.is_some() {
            self.saw_entry_time = true;
            let first_time = timestamp(&entry.timestamp);
            self.summary.forked = self.summary.parent.is_some()
                && first_time != 0
                && self.header_time != 0
                && first_time < self.header_time;
        }
        if entry.kind == "session_info" {
            self.summary.name = entry.name.unwrap_or_default().trim().into();
            self.summary.activity = self.summary.activity.max(timestamp(&entry.timestamp));
        }
        if entry.kind != "message" {
            return;
        }
        self.summary.messages += 1;
        let Some(msg) = entry.message else { return };
        if matches!(msg.role.as_str(), "user" | "assistant") {
            self.summary.activity = self
                .summary
                .activity
                .max(msg.timestamp.unwrap_or_else(|| timestamp(&entry.timestamp)));
        }
        if msg.role == "user" && self.summary.first.is_empty() {
            let first = match msg.content {
                Some(Content::Plain(s)) => s,
                Some(Content::Blocks(b)) => b
                    .into_iter()
                    .filter(|b| b.kind == "text")
                    .filter_map(|b| b.text)
                    .collect::<Vec<_>>()
                    .join(" "),
                None => String::new(),
            };
            self.summary.first = first.trim().chars().take(4000).collect();
        }
    }
}

fn timestamp(s: &Option<String>) -> i64 {
    s.as_deref()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(0, |t| t.timestamp_millis())
}

#[derive(Default, Serialize, Deserialize)]
pub struct SessionIndex {
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    aliases: HashMap<PathBuf, Vec<PathBuf>>,
    cache: HashMap<PathBuf, Cache>,
    #[serde(skip)]
    verify_workspace_headers: bool,
}

fn file_revision(info: &fs::Metadata) -> std::io::Result<(u64, u128, u64)> {
    #[cfg(unix)]
    let file_id = std::os::unix::fs::MetadataExt::ino(info);
    #[cfg(not(unix))]
    let file_id = 0;
    let stamp = info.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    Ok((info.len(), stamp, file_id))
}

pub(crate) struct SavedTail {
    revision: (u64, u128, u64),
    pub parent: Option<String>,
}

impl SavedTail {
    pub fn current(&self, opened: &File) -> bool {
        opened.metadata()
            .and_then(|m| file_revision(&m))
            .is_ok_and(|v| v == self.revision)
    }
}

pub(crate) fn name_entry(name: &str, parent: Option<&str>) -> Value {
    serde_json::json!({"type":"session_info","id":uuid::Uuid::new_v4().simple().to_string(),"parentId":parent,
        "name":name,"timestamp":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis,true)})
}

impl SessionIndex {
    pub fn load(path: &Path) -> Self {
        File::open(path)
            .ok()
            .and_then(|f| serde_json::from_reader(BufReader::new(f)).ok())
            .unwrap_or_default()
    }
    /// A reader serving a shared workspace starts with only the aliases recorded
    /// by the desktop. Session metadata is built from the current files on disk.
    pub(crate) fn verified_project_index(path: &Path) -> Self {
        #[derive(Default, Deserialize)]
        struct Folders {
            #[serde(default)]
            aliases: HashMap<PathBuf, Vec<PathBuf>>,
        }
        let folders: Folders = File::open(path)
            .ok()
            .and_then(|f| serde_json::from_reader(BufReader::new(f)).ok())
            .unwrap_or_default();
        Self {
            aliases: folders.aliases,
            verify_workspace_headers: true,
            ..Self::default()
        }
    }
    /// A verified index starts empty and knows the last complete entry even in aliased files.
    pub(crate) fn saved_tail(&self, path: &Path) -> Option<SavedTail> {
        let cached = self.cache.get(path)?;
        (self.verify_workspace_headers && cached.header == Some(true) && cached.offset == cached.size)
            .then(|| SavedTail {
                revision: (cached.size, cached.stamp, cached.file_id),
                parent: cached.last_id.clone(),
            })
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let dir = path.parent().context("Invalid cache path")?;
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn list(&mut self, dir: &Path, project: &Path) -> Result<(Vec<(PathBuf, Summary)>, bool)> {
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut matching = HashMap::new();
        let mut dirty = false;
        let walk = match fs::read_dir(dir) {
            Ok(dir) => Some(dir),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        for file in walk.into_iter().flatten() {
            let file = file?;
            let path = file.path();
            if path.extension().is_none_or(|e| e != "jsonl") || !file.file_type()?.is_file() {
                continue;
            }
            seen.insert(path.clone());
            let info = file.metadata()?;
            let (size, stamp, file_id) = file_revision(&info)?;
            let cache = self.cache.entry(path.clone()).or_default();
            if (size, stamp, file_id) != (cache.size, cache.stamp, cache.file_id) {
                if size <= cache.size || file_id != cache.file_id {
                    *cache = Cache::default();
                }
                let mut f = File::open(&path)?;
                if self.verify_workspace_headers && cache.offset > 0 {
                    // pi normally appends. An in-place external rewrite can preserve its inode
                    // and grow the file while assigning it to a different workspace.
                    let mut header = Vec::new();
                    BufReader::new((&mut f).take(1 << 20)).read_until(b'\n', &mut header)?;
                    if !serde_json::from_slice::<Head>(&header).is_ok_and(|h| {
                        h.kind == "session"
                            && h.cwd.as_deref() == Some(cache.summary.cwd.as_path())
                            && h.id.as_deref().unwrap_or_default() == cache.summary.id
                    }) {
                        *cache = Cache::default();
                    }
                }
                f.seek(SeekFrom::Start(cache.offset))?;
                let mut r = BufReader::new(f.take(size.saturating_sub(cache.offset)));
                let mut line = Vec::new();
                loop {
                    line.clear();
                    let n = r.read_until(b'\n', &mut line)?;
                    if n == 0 || !line.ends_with(b"\n") {
                        break;
                    }
                    cache.offset += n as u64;
                    cache.ingest(&line, self.verify_workspace_headers);
                    if cache.header == Some(false) {
                        break;
                    }
                }
                cache.size = size;
                cache.stamp = stamp;
                cache.file_id = file_id;
                dirty = true;
            }
            let cwd = &cache.summary.cwd;
            if cache.header == Some(true)
                && (cwd == project
                    || *matching
                        .entry(cwd.clone())
                        .or_insert_with(|| same_project(cwd, project)))
            {
                let mut summary = cache.summary.clone();
                summary.first = preview_text(&summary.first);
                if cfg!(windows) {
                    summary.cwd = crate::wsl::path::metadata_path(&path, &summary.cwd);
                    summary.parent = summary
                        .parent
                        .as_deref()
                        .map(|parent| crate::wsl::path::metadata_path(&path, parent));
                }
                rows.push((path, summary));
            }
        }
        self.cache.retain(|p, _| {
            let keep = p.parent() != Some(dir) || seen.contains(p);
            dirty |= !keep;
            keep
        });
        Self::sort_rows(&mut rows);
        Ok((rows, dirty))
    }
}

#[derive(Default, Debug, Clone)]
pub struct Row {
    pub id: String,
    pub parent: Option<String>,
    pub role: String,
    pub text: String,
    pub kind: String,
    pub label: String,
    pub time: String,
    pub on_path: bool,
    pub parts: Vec<Part>,
    pub image_references: Box<[crate::media::Reference]>,
    pub tool_name: String,
    pub(crate) custom_type: Option<Box<str>>,
    pub tool_id: String,
    pub failed: bool,
    pub interrupted: Option<Box<crate::reply_status::Interrupted>>,
    pub details: Value,
}
#[derive(Clone, Debug)]
pub enum Part {
    Text(std::ops::Range<usize>),
    Thinking(String),
    Tool {
        id: String,
        name: String,
        args: Value,
    },
    Image(crate::media::MessageImage),
}
impl Row {
    pub fn message(msg: &Value) -> Self {
        Self::from_message(msg, None)
    }
    fn from_message(msg: &Value, record: Option<crate::media::Record>) -> Self {
        let mut row = Row {
            role: msg["role"].as_str().unwrap_or("custom_message").into(),
            kind: "message".into(),
            tool_name: msg["toolName"].as_str().unwrap_or("").into(),
            custom_type: msg["customType"].as_str().map(Into::into),
            tool_id: msg["toolCallId"]
                .as_str()
                .or_else(|| msg["toolUseId"].as_str())
                .unwrap_or("")
                .into(),
            failed: msg["isError"].as_bool().unwrap_or(false),
            ..Default::default()
        };
        if let Some(blocks) = msg["content"].as_array() {
            for (index, b) in blocks.iter().enumerate() {
                match b["type"].as_str() {
                    Some("text") => {
                        if let Some(v) = b["text"].as_str() {
                            row.add_text(v);
                        }
                    }
                    Some("thinking") => {
                        if let Some(v) = b["thinking"].as_str().filter(|v| !v.is_empty()) {
                            row.parts.push(Part::Thinking(v.into()));
                        }
                    }
                    Some("toolCall") => {
                        let legacy = &b["toolCall"];
                        let args = b
                            .get("arguments")
                            .filter(|v| !v.is_null())
                            .or_else(|| legacy.get("input"))
                            .or_else(|| legacy.get("arguments"));
                        row.parts.push(Part::Tool {
                            id: b["id"]
                                .as_str()
                                .or_else(|| legacy["id"].as_str())
                                .unwrap_or("")
                                .into(),
                            name: b["name"]
                                .as_str()
                                .or_else(|| legacy["name"].as_str())
                                .unwrap_or("tool")
                                .into(),
                            args: args.cloned().unwrap_or(Value::Null),
                        });
                    }
                    Some("image") => row.parts.push(Part::Image(crate::media::MessageImage::new(
                        b, index, record,
                    ))),
                    _ => {}
                }
            }
        } else if let Some(v) = msg["content"].as_str() {
            row.add_text(v);
        }
        if row.role == "bashExecution" {
            row.add_text(&format!(
                "$ {}\n{}",
                msg["command"].as_str().unwrap_or(""),
                msg["output"].as_str().unwrap_or("")
            ));
        }
        if row.role == "user" {
            row.image_references = crate::media::Reference::parse(&row.text);
        }
        row.interrupted = crate::reply_status::Interrupted::from_message(&row, msg);
        if let Some(error) = msg["errorMessage"].as_str().filter(|s| !s.is_empty()) {
            if row.role != "assistant" {
                row.add_text(error);
            }
            row.failed = true;
        }
        if msg["details"].is_object() || msg["details"].is_array() {
            row.details = msg["details"].clone();
            if row.role == "toolResult"
                && (row.tool_name.eq_ignore_ascii_case("codemode")
                    || msg["nestedCalls"].is_object())
            {
                let nested = msg["details"]
                    .get("nestedCalls")
                    .unwrap_or(&msg["nestedCalls"]);
                crate::review::codemode::merge_paths(&mut row.details, nested);
            }
        }
        row
    }
    fn add_text(&mut self, text: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        let start = self.text.len();
        self.text.push_str(text);
        self.parts.push(Part::Text(start..self.text.len()));
    }
    pub fn preview(&self) -> &str {
        if !self.text.trim().is_empty() {
            return &self.text;
        }
        self.parts
            .iter()
            .find_map(|p| match p {
                Part::Tool { name, .. } => Some(name.as_str()),
                Part::Thinking(_) => Some("Thinking"),
                Part::Image(_) => Some("Image"),
                Part::Text(_) => None,
            })
            .unwrap_or(&self.role)
    }
}
pub fn message_text(msg: &Value) -> String {
    let mut parts = vec![];
    match &msg["content"] {
        Value::String(s) => parts.push(s.clone()),
        Value::Array(b) => {
            for block in b {
                match block["type"].as_str().unwrap_or_default() {
                    "text" => parts.push(block["text"].as_str().unwrap_or_default().into()),
                    "thinking" => parts.push(block["thinking"].as_str().unwrap_or_default().into()),
                    "toolCall" => parts.push(format!(
                        "{}  {}",
                        block["name"].as_str().unwrap_or("tool"),
                        block["arguments"]
                    )),
                    "image" => parts.push("[image]".to_string()),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    if msg["role"] == "bashExecution" {
        parts.push(format!(
            "$ {}\n{}",
            msg["command"].as_str().unwrap_or(""),
            msg["output"].as_str().unwrap_or("")
        ));
    }
    if let Some(e) = msg["errorMessage"].as_str() {
        if !e.is_empty() {
            parts.push(e.into());
        }
    }
    parts.join("\n")
}

#[derive(Default)]
pub struct Transcript {
    pub(crate) widget_records: Vec<(usize, crate::adapters::widgets::Record)>,
    pub rows: Vec<Row>,
    pub active: Vec<usize>,
    pub branches: Vec<(usize, usize)>,
    pub turns: Vec<usize>,
    pub results: HashMap<String, usize>,
    pub loaded: bool,
}
fn check_header(head: &Value, project: &Path) -> Result<()> {
    if head["type"] != "session"
        || !head["cwd"]
            .as_str()
            .is_some_and(|cwd| same_project(Path::new(cwd), project))
    {
        bail!("Session belongs to another project");
    }
    Ok(())
}

/// Check the already-opened file before serving an in-memory replay.
pub(crate) fn verify_workspace(file: &mut File, project: &Path) -> Result<()> {
    let mut buf = Vec::new();
    BufReader::new(file.take(1 << 20)).read_until(b'\n', &mut buf)?;
    let head: Value = serde_json::from_slice(&buf).context("Invalid Pi session header")?;
    check_header(&head, project)?;
    file.rewind()?;
    Ok(())
}
impl Transcript {
    pub fn load(path: &Path, project: &Path) -> Result<Self> {
        Self::from_file(File::open(path)?, project, false)
    }
    pub(crate) fn from_file(file: File, project: &Path, retain_nested_calls: bool) -> Result<Self> {
        Self::parse_file(file, project, retain_nested_calls, None)
    }
    pub(crate) fn load_with_widgets(path: &Path, project: &Path, widgets: &crate::adapters::widgets::Catalog) -> Result<Self> {
        Self::parse_file(File::open(path)?, project, false, Some(widgets))
    }
    fn parse_file(file: File, project: &Path, retain_nested_calls: bool, widgets: Option<&crate::adapters::widgets::Catalog>) -> Result<Self> {
        let mut r = BufReader::new(file);
        let mut buf = Vec::new();
        r.read_until(b'\n', &mut buf)?;
        let head: Value = serde_json::from_slice(&buf).context("Invalid Pi session header")?;
        check_header(&head, project)?;
        let mut rows: Vec<Row> = Vec::new();
        let mut widget_records = Vec::new();
        let version = head["version"].as_u64().unwrap_or(1);
        let mut labels = HashMap::new();
        let mut offset = buf.len() as u64;
        loop {
            buf.clear();
            let len = r.read_until(b'\n', &mut buf)? as u64;
            if len == 0 {
                break;
            }
            let source = Some(crate::media::Record { at: offset, len });
            offset += len;
            let Ok(mut v) = serde_json::from_slice::<Value>(&buf) else {
                continue;
            };
            let (id, parent) = if version < 2 {
                (
                    format!("desktop-legacy/{}", rows.len()),
                    rows.last().map(|row| row.id.clone()),
                )
            } else {
                let Some(id) = v["id"].as_str() else { continue };
                (id.to_owned(), v["parentId"].as_str().map(str::to_owned))
            };
            let kind = v["type"].as_str().unwrap_or("");
            if kind == "label" {
                if let Some(t) = v["targetId"].as_str() {
                    labels.insert(t.to_owned(), v["label"].as_str().unwrap_or("").to_owned());
                }
            }
            let msg = &v["message"];
            if let Some(widget) = widgets.and_then(|specs| specs.history(&v)) {
                widget_records.push((rows.len(),widget));
            }
            let mut row = match kind {
                "message" => Row::from_message(msg, source),
                "custom_message" => Row::from_message(&v, source),
                _ => Row {
                    text: match kind {
                        "compaction" | "branch_summary" => v["summary"].as_str().unwrap_or(""),
                        "session_info" => v["name"].as_str().unwrap_or(""),
                        _ => "",
                    }
                    .into(),
                    ..Default::default()
                },
            };
            row.id = id;
            row.parent = parent;
            row.kind = kind.into();
            row.role = match msg["role"].as_str() {
                Some("hookMessage") if version < 3 => "custom",
                other => other.unwrap_or(kind),
            }
            .into();
            row.time = v["timestamp"].as_str().unwrap_or("").into();
            // Pi 1.5 can store nested call arguments beside details. The mobile
            // projector needs these for file stats; the desktop only retains paths.
            if retain_nested_calls && row.role == "toolResult"
                && row.tool_name.eq_ignore_ascii_case("codemode")
                && row.details.get("nestedCalls").is_none()
                && let Some(nested) = v.get_mut("message").and_then(|m| m.get_mut("nestedCalls"))
                && nested["calls"].as_array().is_some_and(|calls| !calls.is_empty())
            {
                row.details["nestedCalls"] = nested.take();
            }
            rows.push(row);
        }
        for row in &mut rows {
            if let Some(label) = labels.remove(&row.id) {
                row.label = label;
            }
        }
        let mut out = Self {
            rows,
            widget_records,
            loaded: true,
            ..Self::default()
        };
        out.compute_branches();
        out.select_leaf(None);
        Ok(out)
    }
    fn compute_branches(&mut self) {
        let lookup: HashMap<_, _> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.as_str(), i))
            .collect();
        let mut children = vec![Vec::new(); self.rows.len()];
        let mut roots = vec![];
        for (i, row) in self.rows.iter().enumerate() {
            match row.parent.as_deref().and_then(|p| lookup.get(p)) {
                Some(&p) if p != i => children[p].push(i),
                _ => roots.push(i),
            }
        }
        let mut seen = vec![false; self.rows.len()];
        for start in roots.into_iter().chain(0..self.rows.len()) {
            if seen[start] {
                continue;
            }
            let mut stack = vec![(start, 0)];
            while let Some((i, depth)) = stack.pop() {
                if std::mem::replace(&mut seen[i], true) {
                    continue;
                }
                self.branches.push((i, depth));
                for &child in children[i].iter().rev() {
                    stack.push((child, depth + usize::from(children[i].len() > 1)));
                }
            }
        }
    }
    pub fn clear_active(&mut self) {
        for row in &mut self.rows {
            row.on_path = false;
        }
        self.active.clear();
        self.turns.clear();
        self.results.clear();
    }
    pub fn select_leaf(&mut self, leaf: Option<&str>) {
        self.clear_active();
        let by_id: HashMap<_, _> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.as_str(), i))
            .collect();
        let mut next = match leaf {
            Some(id) => by_id.get(id).copied(),
            None => self.rows.len().checked_sub(1),
        };
        let mut visited = HashSet::new();
        self.active.clear();
        while let Some(i) = next {
            if !visited.insert(i) {
                break;
            }
            let row = &self.rows[i];
            if matches!(
                row.kind.as_str(),
                "message" | "custom_message" | "branch_summary" | "compaction"
            ) {
                self.active.push(i);
            }
            next = row.parent.as_deref().and_then(|id| by_id.get(id).copied());
        }
        self.active.reverse();
        // Metadata and custom entries belong to the branch even when the timeline hides them.
        for i in visited {
            self.rows[i].on_path = true;
        }
        for (offset, &i) in self.active.iter().enumerate() {
            if !self.rows[i].tool_id.is_empty() {
                self.results.insert(self.rows[i].tool_id.clone(), i);
            }
            if self.rows[i].role == "user" {
                self.turns.push(offset);
            }
        }
    }
}
