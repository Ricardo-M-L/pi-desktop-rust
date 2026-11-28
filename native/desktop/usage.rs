use crate::storage::{self, Paths};
use anyhow::Result;
use chrono::{DateTime, Datelike, Timelike, Utc};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct CostParts {
    pub input: f64,
    pub output: f64,
    pub read: f64,
    pub write: f64,
}
impl CostParts {
    fn add(&mut self, r: &Self) {
        self.input += r.input;
        self.output += r.output;
        self.read += r.read;
        self.write += r.write;
    }
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Calls {
    pub input: u64,
    pub output: u64,
    pub read: u64,
    pub write: u64,
    pub reasoning: u64,
    pub write_hour: u64,
    pub costs: CostParts,
    pub p50_duration: Option<f64>,
    pub p50_ttft: Option<f64>,
    pub p90_ttft: Option<f64>,
    output_tokens: u64,
    output_ms: f64,
    streamed_tokens: u64,
    streamed_ms: f64,
    #[serde(skip)]
    durations: Vec<f64>,
    #[serde(skip)]
    first_delays: Vec<f64>,
    pub cost: f64,
    pub count: u64,
    pub errors: u64,
    pub aborted: u64,
    pub length: u64,
    pub duration_ms: f64,
    pub timed: u64,
    pub ttft_ms: f64,
    pub first_tokens: u64,
}
impl Calls {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.read + self.write
    }
    pub fn total_tps(&self) -> Option<f64> {
        (self.output_ms > 0.).then(|| self.output_tokens as f64 * 1000. / self.output_ms)
    }
    pub fn gen_tps(&self) -> Option<f64> {
        (self.streamed_ms > 0.).then(|| self.streamed_tokens as f64 * 1000. / self.streamed_ms)
    }
    pub fn cache_rates(&self) -> Option<(f64, f64)> {
        let prompt = self.input as f64 + self.read as f64 + self.write as f64;
        (prompt > 0.).then(|| (self.read as f64 / prompt, self.write as f64 / prompt))
    }
    fn finish(&mut self) {
        let mut durations = std::mem::take(&mut self.durations);
        let mut delays = std::mem::take(&mut self.first_delays);
        durations.sort_unstable_by(f64::total_cmp);
        delays.sort_unstable_by(f64::total_cmp);
        self.p50_duration = quantile(&durations, 0.5);
        self.p50_ttft = quantile(&delays, 0.5);
        self.p90_ttft = quantile(&delays, 0.9);
    }
    fn add(&mut self, r: &Record) {
        self.add_call(r, true)
    }
    fn add_call(&mut self, r: &Record, collect_latency: bool) {
        self.input += r.input;
        self.output += r.output;
        self.read += r.read;
        self.write += r.write;
        self.reasoning += r.reasoning;
        self.cost += r.cost;
        self.costs.add(&r.costs);
        self.write_hour += r.write_hour;
        self.count += 1;
        match r.stop.as_str() {
            "error" => {
                self.errors += 1;
                return;
            }
            "aborted" => {
                self.aborted += 1;
                return;
            }
            "length" => self.length += 1,
            _ => {}
        }
        if let Some(d) = r.duration.filter(|v| *v > 0.) {
            self.duration_ms += d;
            self.timed += 1;
            if collect_latency {
                self.durations.push(d);
            }
            if r.output > 0 {
                self.output_tokens += r.output;
                self.output_ms += d;
            }
        }
        if let Some(t) = r.ttft {
            self.ttft_ms += t;
            self.first_tokens += 1;
            if collect_latency {
                self.first_delays.push(t);
            }
            if let Some(d) = r.duration {
                let generated = if matches!(r.first_kind.as_deref(), Some("text" | "toolCall")) {
                    r.output.saturating_sub(r.reasoning)
                } else {
                    r.output
                };
                if generated > 0 {
                    self.streamed_tokens += generated;
                    self.streamed_ms += (d - t).max(100.);
                }
            }
        }
    }
}
fn quantile(sorted: &[f64], q: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let pos = last as f64 * q;
    let lo = sorted[pos.floor() as usize];
    let hi = sorted[pos.ceil() as usize];
    Some((lo + (hi - lo) * pos.fract()).round())
}
#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Record {
    pub first_kind: Option<String>,
    pub write_hour: u64,
    pub costs: CostParts,
    pub response_model: Option<String>,
    pub response_id: Option<String>,
    pub error_message: Option<String>,
    pub provider: String,
    pub model: String,
    pub api: String,
    pub stop: String,
    pub input: u64,
    pub output: u64,
    pub read: u64,
    pub write: u64,
    pub reasoning: u64,
    pub cost: f64,
    pub duration: Option<f64>,
    pub ttft: Option<f64>,
}
#[derive(Clone)]
pub struct LogRow {
    pub when: i64,
    pub file: PathBuf,
    pub title: String,
    pub entry: String,
    pub project: PathBuf,
    pub record: Record,
}
pub struct Report {
    pub total: Calls,
    pub models: BTreeMap<String, Calls>,
    pub days: BTreeMap<String, Calls>,
    pub projects: BTreeMap<String, Calls>,
    pub sessions: Vec<(String, Calls)>,
    pub heat: Vec<Calls>,
    pub log: Vec<LogRow>,
    pub matches: usize,
    pub scanned: usize,
    pub appended: usize,
}
#[derive(Clone)]
pub struct Query {
    pub days: u32,
    pub search: String,
    pub page: usize,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            days: 30,
            search: String::new(),
            page: 0,
        }
    }
}
pub const PAGE: usize = 40;
#[derive(Default)]
struct FileState {
    size: i64,
    mtime: i64,
    offset: i64,
    line: i64,
    tail: Vec<u8>,
    created: i64,
    project: String,
    title: String,
    named: bool,
}

fn database(paths: &Paths) -> Result<Connection> {
    fs::create_dir_all(&paths.desktop)?;
    let mut db = Connection::open(paths.desktop.join("native-usage-v1.sqlite"))?;
    db.busy_timeout(std::time::Duration::from_secs(8))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS files(
           file INTEGER PRIMARY KEY,path BLOB NOT NULL UNIQUE,display TEXT NOT NULL,
           size INTEGER NOT NULL DEFAULT 0,mtime INTEGER NOT NULL DEFAULT 0,offset INTEGER NOT NULL DEFAULT 0,
           line INTEGER NOT NULL DEFAULT 0,tail BLOB NOT NULL DEFAULT X'',created INTEGER NOT NULL DEFAULT 0,
           project TEXT NOT NULL DEFAULT '',title TEXT NOT NULL DEFAULT '',named INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS calls(file INTEGER NOT NULL REFERENCES files(file) ON DELETE CASCADE,
           line INTEGER NOT NULL,entry TEXT NOT NULL,ts INTEGER NOT NULL,payload TEXT NOT NULL,
           PRIMARY KEY(file,line));
        CREATE INDEX IF NOT EXISTS calls_time ON calls(ts);")?;
    // Previous caches omitted the first streamed token kind and the component costs.
    // Re-index the local session logs once, including files with unchanged mtimes.
    if db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? < 2 {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 2 {
            tx.execute("DELETE FROM files", [])?;
            tx.pragma_update(None, "user_version", 2)?;
        }
        tx.commit()?;
    }
    Ok(db)
}
fn collect(folder: &Path, depth: usize, files: &mut HashSet<PathBuf>) -> Result<()> {
    let reader = match fs::read_dir(folder) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for ent in reader {
        let ent = ent?;
        let t = ent.file_type()?;
        let p = ent.path();
        if t.is_dir() && depth < 2 {
            collect(&p, depth + 1, files)?;
        } else if t.is_file() && p.extension().is_some_and(|e| e == "jsonl") {
            files.insert(fs::canonicalize(p)?);
        }
    }
    Ok(())
}
fn timestamp(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| {
        DateTime::parse_from_rfc3339(v.as_str()?)
            .ok()
            .map(|dt| dt.timestamp_millis())
    })
}
fn positive(v: &Value) -> f64 {
    v.as_f64()
        .filter(|n| n.is_finite() && *n >= 0.)
        .unwrap_or(0.)
}
fn milliseconds(v: &Value) -> Option<f64> {
    v.as_f64()
        .filter(|n| *n >= 0. && n.is_finite())
        .map(f64::round)
}
fn record(m: &Value, e: &Value) -> Option<(i64, Record)> {
    if m["role"] != "assistant" || !m["usage"].is_object() {
        return None;
    }
    let entry_time = timestamp(&e["timestamp"]);
    let message_time = timestamp(&m["timestamp"]);
    let ts = message_time.or(entry_time)?;
    let duration = milliseconds(&m["durationMs"]).or_else(|| {
        let d = entry_time?.checked_sub(message_time?)?;
        (0..=3600000).contains(&d).then_some(d as f64)
    });
    let ttft = milliseconds(&m["ttftMs"]).map(|t| duration.map_or(t, |d| t.min(d)));
    let u = &m["usage"];
    Some((
        ts,
        Record {
            provider: m["provider"].as_str().unwrap_or("").into(),
            model: m["model"].as_str().unwrap_or("unknown").into(),
            api: m["api"].as_str().unwrap_or("").into(),
            stop: m["stopReason"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("stop")
                .into(),
            input: positive(&u["input"]) as u64,
            output: positive(&u["output"]) as u64,
            read: positive(&u["cacheRead"]) as u64,
            write: positive(&u["cacheWrite"]) as u64,
            reasoning: positive(&u["reasoning"]) as u64,
            cost: positive(&u["cost"]["total"]),
            costs: CostParts {
                input: positive(&u["cost"]["input"]),
                output: positive(&u["cost"]["output"]),
                read: positive(&u["cost"]["cacheRead"]),
                write: positive(&u["cost"]["cacheWrite"]),
            },
            write_hour: positive(&u["cacheWrite1h"]) as u64,
            first_kind: m["firstTokenKind"]
                .as_str()
                .filter(|v| matches!(*v, "text" | "toolCall" | "thinking"))
                .map(str::to_owned),
            response_model: m["responseModel"]
                .as_str()
                .filter(|v| !v.is_empty() && Some(*v) != m["model"].as_str())
                .map(str::to_owned),
            response_id: m["responseId"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            error_message: m["errorMessage"]
                .as_str()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.chars().take(240).collect()),
            duration,
            ttft,
        },
    ))
}
fn tail(f: &mut File, end: u64) -> Result<Vec<u8>> {
    let count = end.min(64);
    f.seek(SeekFrom::Start(end - count))?;
    let mut buf = vec![0; count as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}
fn has(line: &[u8], word: &[u8]) -> bool {
    line.windows(word.len()).any(|v| v == word)
}
fn scan(tx: &Transaction<'_>, path: &Path) -> Result<(i64, bool, bool)> {
    let mut input = File::open(path)?;
    let meta = input.metadata()?;
    let size = meta.len() as i64;
    let mtime = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64;
    tx.execute(
        "INSERT INTO files(path,display) VALUES(?1,?2) ON CONFLICT(path) DO NOTHING",
        params![
            path.as_os_str().as_encoded_bytes(),
            path.to_string_lossy().as_ref()
        ],
    )?;
    let (id,old):(i64,FileState)=tx.query_row("SELECT file,size,mtime,offset,line,tail,created,project,title,named FROM files WHERE path=?1",[path.as_os_str().as_encoded_bytes()],|r|Ok((r.get(0)?,FileState{size:r.get(1)?,mtime:r.get(2)?,offset:r.get(3)?,line:r.get(4)?,tail:r.get(5)?,created:r.get(6)?,project:r.get(7)?,title:r.get(8)?,named:r.get(9)?})))?;
    if old.size == size && old.mtime == mtime {
        return Ok((id, false, false));
    }
    let append = old.offset > 0
        && old.offset == old.size
        && size > old.size
        && old.tail.ends_with(b"\n")
        && tail(&mut input, old.offset as u64)? == old.tail;
    let mut s = if append {
        old
    } else {
        tx.execute("DELETE FROM calls WHERE file=?1", [id])?;
        FileState::default()
    };
    input.seek(SeekFrom::Start(s.offset as u64))?;
    let mut lines = BufReader::new((&mut input).take((size - s.offset) as u64));
    let mut line = vec![];
    let mut insert =
        tx.prepare_cached("INSERT INTO calls(file,line,entry,ts,payload) VALUES(?1,?2,?3,?4,?5)")?;
    while {
        line.clear();
        lines.read_until(b'\n', &mut line)? != 0
    } {
        s.line += 1;
        if s.line != 1
            && !has(&line, b"\"session_info\"")
            && !(s.title.is_empty() && has(&line, b"\"user\""))
            && !(has(&line, b"\"usage\"") && has(&line, b"\"assistant\""))
        {
            continue;
        }
        let Ok(e) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let m = &e["message"];
        match e["type"].as_str() {
            Some("session") => {
                s.project = e["cwd"].as_str().unwrap_or("").into();
                s.created = timestamp(&e["timestamp"]).unwrap_or(0);
            }
            Some("session_info") => {
                if let Some(name) = e["name"].as_str().map(str::trim).filter(|v| !v.is_empty()) {
                    s.title = name.into();
                    s.named = true;
                }
            }
            Some("message") if m["role"] == "user" && s.title.is_empty() => {
                let text = m["content"]
                    .as_str()
                    .or_else(|| {
                        m["content"]
                            .as_array()?
                            .iter()
                            .find_map(|p| p["text"].as_str().filter(|s| !s.trim().is_empty()))
                    })
                    .unwrap_or("");
                s.title = text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(80)
                    .collect();
            }
            Some("message") => {
                if let Some((ts, r)) = record(m, &e) {
                    if s.created == 0 {
                        s.created = ts;
                    }
                    insert.execute(params![
                        id,
                        s.line,
                        e["id"].as_str().unwrap_or(""),
                        ts,
                        serde_json::to_string(&r)?
                    ])?;
                }
            }
            _ => {}
        }
    }
    let end = tail(&mut input, size as u64)?;
    tx.execute("UPDATE files SET size=?2,mtime=?3,offset=?2,line=?4,tail=?5,created=?6,project=?7,title=?8,named=?9 WHERE file=?1",
        params![id,size,mtime,s.line,end,s.created,s.project,s.title,s.named])?;
    Ok((id, true, append))
}
fn sync(db: &mut Connection, paths: &Paths, projects: &[PathBuf]) -> Result<(usize, usize)> {
    let mut roots = vec![paths.agent.join("sessions")];
    let settings = storage::read_object(&paths.settings())?;
    if let Some(s) = settings
        .get("sessionDir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let custom = storage::expand(Path::new(s));
        roots.push(paths.agent.join(&custom));
        if !custom.is_absolute() {
            roots.extend(projects.iter().map(|p| p.join(&custom)));
        }
    }
    if let Some(custom) = std::env::var_os("PI_CODING_AGENT_SESSION_DIR") {
        roots.push(storage::expand(Path::new(&custom)));
    }
    let mut files = HashSet::new();
    for root in roots {
        collect(&root, 0, &mut files)?;
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS seen(file INTEGER PRIMARY KEY); DELETE FROM seen;",
    )?;
    let (mut read, mut appended) = (0, 0);
    for path in files {
        match scan(&tx, &path) {
            Ok((id, scanned, inc)) => {
                tx.execute("INSERT INTO seen VALUES(?1)", [id])?;
                read += usize::from(scanned);
                appended += usize::from(inc);
            }
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|err| err.kind() == std::io::ErrorKind::NotFound) => {}
            Err(e) => return Err(e.context(format!("Indexing {}", path.display()))),
        }
    }
    tx.execute(
        "DELETE FROM files WHERE file NOT IN (SELECT file FROM seen)",
        [],
    )?;
    tx.commit()?;
    Ok((read, appended))
}
pub fn report(
    paths: &Paths,
    projects: &[PathBuf],
    query: &Query,
    now: i64,
    offset_minutes: i32,
) -> Result<Report> {
    let mut db = database(paths)?;
    let (scanned, appended) = sync(&mut db, paths, projects)?;
    let day = 86400000i64;
    let offset = i64::from(offset_minutes) * 60000;
    let today = now - (now + offset).rem_euclid(day);
    let from = if query.days == 0 {
        i64::MIN
    } else {
        today - i64::from(query.days - 1) * day
    };
    let filter = query.search.trim().to_lowercase();
    let mut result = Report {
        total: Default::default(),
        days: BTreeMap::new(),
        models: BTreeMap::new(),
        projects: BTreeMap::new(),
        sessions: vec![],
        heat: vec![Calls::default(); 168],
        log: vec![],
        matches: 0,
        scanned,
        appended,
    };
    let mut sessions = BTreeMap::<(String, String), Calls>::new();
    let mut stmt=db.prepare("WITH ranked AS(
       SELECT c.*, f.display, f.title, f.project,
       row_number() OVER(PARTITION BY c.entry,c.ts,
          CASE WHEN c.entry='' OR substr(c.entry,1,1)='@' THEN c.file ELSE 0 END,
          CASE WHEN c.entry='' OR substr(c.entry,1,1)='@' THEN c.line ELSE 0 END
          ORDER BY f.created,f.display,c.line) AS rank
       FROM calls c JOIN files f ON c.file=f.file WHERE c.ts>=?1 AND c.ts<?2)
       SELECT ts,display,title,project,entry,payload,line FROM ranked WHERE rank=1 ORDER BY ts DESC,display,line DESC")?;
    let mut rows = stmt.query(params![from, now])?;
    while let Some(row) = rows.next()? {
        let when = row.get::<_, i64>(0)?;
        let file = row.get::<_, String>(1)?;
        let title = row.get::<_, String>(2)?;
        let project = row.get::<_, String>(3)?;
        let mut entry = row.get::<_, String>(4)?;
        if entry.is_empty() {
            entry = format!("@line:{}", row.get::<_, i64>(6)? - 1);
        }
        let r: Record = serde_json::from_str(row.get_ref(5)?.as_str()?)?;
        let model = if r.provider.is_empty() {
            r.model.clone()
        } else {
            format!("{}/{}", r.provider, r.model)
        };
        result.total.add(&r);
        result.models.entry(model.clone()).or_default().add(&r);
        result.projects.entry(project.clone()).or_default().add(&r);
        sessions
            .entry((file.clone(), title.clone()))
            .or_default()
            .add(&r);
        if let Some(dt) = when
            .checked_add(offset)
            .and_then(DateTime::<Utc>::from_timestamp_millis)
        {
            result
                .days
                .entry(dt.format("%Y-%m-%d").to_string())
                .or_default()
                .add(&r);
            result.heat[(dt.weekday().num_days_from_monday() * 24 + dt.hour()) as usize]
                .add_call(&r, false);
        }
        if !filter.is_empty()
            && ![
                model.as_str(),
                project.as_str(),
                title.as_str(),
                entry.as_str(),
                r.api.as_str(),
                r.stop.as_str(),
                r.response_model.as_deref().unwrap_or_default(),
                r.response_id.as_deref().unwrap_or_default(),
                r.error_message.as_deref().unwrap_or_default(),
            ]
            .iter()
            .any(|v| v.to_lowercase().contains(&filter))
        {
            continue;
        }
        let ordinal = result.matches;
        result.matches += 1;
        if ordinal / PAGE == query.page {
            result.log.push(LogRow {
                when,
                file: file.into(),
                title,
                entry,
                project: project.into(),
                record: r,
            });
        }
    }
    for bucket in std::iter::once(&mut result.total)
        .chain(result.models.values_mut())
        .chain(result.projects.values_mut())
        .chain(result.days.values_mut())
        .chain(sessions.values_mut())
    {
        bucket.finish();
    }
    result.sessions = sessions
        .into_iter()
        .map(|((file, title), calls)| (if title.is_empty() { file } else { title }, calls))
        .collect();
    result.sessions.sort_by(|a, b| {
        b.1.cost
            .total_cmp(&a.1.cost)
            .then_with(|| b.1.tokens().cmp(&a.1.tokens()))
    });
    result.sessions.truncate(10);
    Ok(result)
}

#[cfg(test)]
mod performance_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn weighted_timing_cache_and_percentiles_match_streamed_and_hidden_reasoning() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths {
            agent: tmp.path().join("agent"),
            desktop: tmp.path().join("desktop"),
        };
        let folder = paths.agent.join("sessions/test");
        fs::create_dir_all(&folder).unwrap();
        let mut lines = vec![
            json!({"type":"session","cwd":"/fixture","timestamp":"2026-05-01T00:00:00Z"})
                .to_string(),
        ];
        // Different durations expose weighting errors; legacy m2 only has entry/message timestamps.
        let base = 1_777_593_600_000;
        for (i, (output, reasoning, duration, first, kind, status)) in [
            (300, 100, 4000, Some(1000), Some("thinking"), "stop"),
            (100, 0, 2000, None, None, "toolUse"),
            (550, 500, 5500, Some(5000), Some("text"), "stop"),
            (9, 0, 10, Some(2), Some("text"), "error"),
            (8, 0, 18, Some(3), Some("toolCall"), "aborted"),
        ]
        .into_iter()
        .enumerate()
        {
            let t = base + i as i64 * 10_000;
            let mut msg = json!({"role":"assistant","timestamp":t,"provider":"fixture","model":"q","stopReason":status,
            "durationMs":duration,"firstTokenKind":kind,"ttftMs":first,"usage":{"input":30,"output":output,"reasoning":reasoning,"cacheRead":90,"cacheWrite":30,"cacheWrite1h":12,"cost":{"input":0.1,"output":0.2,"cacheRead":0.01,"cacheWrite":0.04,"total":0.35}}});
            if i == 1 {
                msg.as_object_mut().unwrap().remove("durationMs");
            }
            lines.push(json!({"type":"message","id":i.to_string(),"timestamp":DateTime::from_timestamp_millis(t+duration).unwrap().to_rfc3339(),"message":msg}).to_string());
        }
        fs::write(folder.join("timed.jsonl"), lines.join("\n")).unwrap();
        let get = || {
            report(
                &paths,
                &[],
                &Query {
                    days: 0,
                    ..Default::default()
                },
                base + 100_000,
                0,
            )
            .unwrap()
        };
        let r = get();
        let model = &r.models["fixture/q"];
        for c in [
            &r.total,
            model,
            r.days.values().next().unwrap(),
            r.projects.values().next().unwrap(),
            &r.sessions[0].1,
        ] {
            assert_eq!(
                (c.count, c.timed, c.first_tokens, c.errors, c.aborted),
                (5, 3, 2, 1, 1)
            );
            assert_eq!(
                (c.p50_duration, c.p50_ttft, c.p90_ttft),
                (Some(4000.), Some(3000.), Some(4600.))
            );
            assert!((c.total_tps().unwrap() - 950. / 11.5).abs() < 1e-8);
            assert!((c.gen_tps().unwrap() - 100.).abs() < 1e-8);
            assert_eq!(c.cache_rates(), Some((0.6, 0.2)));
            assert_eq!(c.write_hour, 60);
            assert!((c.costs.input - 0.5).abs() < 1e-8);
            assert!(c.durations.is_empty());
        }
        let db = database(&paths).unwrap();
        db.execute(
            "UPDATE calls SET payload=json_remove(payload,'$.first_kind','$.write_hour','$.costs')",
            [],
        )
        .unwrap();
        db.pragma_update(None, "user_version", 0).unwrap();
        drop(db);
        let updated = get();
        assert_eq!(updated.scanned, 1);
        assert_eq!(updated.total.write_hour, 60);
        assert!((updated.total.gen_tps().unwrap() - 100.).abs() < 1e-8);
        assert_eq!(get().scanned, 0);
    }
}
