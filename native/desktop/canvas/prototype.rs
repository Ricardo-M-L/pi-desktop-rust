//! Compile visible offline prototypes. Only the isolated WebView executes their JavaScript.
mod modules;

use anyhow::{Result, ensure};
use eframe::egui;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    time::Duration,
};

const MAX_SOURCE: usize = 2 * 1024 * 1024;
const MAX_FILES: usize = 128;

struct Input {
    source: Arc<String>,
    file: String,
    files: BTreeMap<String, String>,
    css: String,
    react: bool,
    scripts: bool,
    tailwind: bool,
    dark: bool,
}

fn react_mode(source: &str, p: &Value) -> bool {
    if let Some(mode @ ("react" | "html")) = p["mode"].as_str() {
        return mode == "react";
    }
    let ext = p["filePath"]
        .as_str()
        .unwrap_or("")
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jsx" | "tsx" => return true,
        "htm" | "html" => return false,
        _ => (),
    }
    if p["files"].as_object().is_some_and(|map| {
        map.keys().any(|name| {
            matches!(
                name.rsplit('.').next(),
                Some("tsx" | "jsx" | "js" | "ts" | "mjs")
            )
        })
    }) {
        return true;
    }
    let s = source.trim_start();
    if s.starts_with('<') {
        return false;
    }
    static DETECT: OnceLock<regex::Regex> = OnceLock::new();
    DETECT.get_or_init(|| regex::Regex::new(r#"(?s)\bimport\s+.*?from\s*["'](?:react|lucide-react)["']|\bexport\s+default\s+|\buse(?:State|Effect|Memo|Callback|Ref|Reducer)\s*(?:<[^>]*>)?\s*\(|\bReact\.createElement\b"#).unwrap()).is_match(s)
}

impl Input {
    fn new(source: Arc<String>, p: &Value, dark: bool) -> Result<Self> {
        let css = p["css"].as_str().unwrap_or("");
        let mut total = source.len() + css.len();
        let mut files = BTreeMap::new();
        ensure!(
            total <= MAX_SOURCE,
            "Prototype exceeds the 2 MiB source limit"
        );
        if let Some(map) = p["files"].as_object() {
            ensure!(
                map.len() <= MAX_FILES,
                "Prototype has more than {MAX_FILES} virtual files"
            );
            for (name, value) in map {
                let body = value
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("{name}: expected source text"))?;
                total += name.len() + body.len();
                ensure!(
                    total <= MAX_SOURCE,
                    "Prototype exceeds the 2 MiB source limit"
                );
                files.insert(name.clone(), body.to_owned());
            }
        }
        Ok(Self {
            react: react_mode(&source, p),
            source,
            files,
            css: css.into(),
            file: p["filePath"].as_str().unwrap_or("App.tsx").into(),
            scripts: p["allowScripts"] != false,
            tailwind: p["tailwind"] != false,
            dark,
        })
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn page(input: &Input) -> Result<String> {
    let scripts = if !input.scripts {
        "'none'"
    } else if input.react {
        "'unsafe-inline' data:"
    } else {
        "'unsafe-inline'"
    };
    let theme = if input.dark { "dark" } else { "light" };
    let mut doc = format!(
        r#"<!doctype html><html class="{theme}"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src {scripts}; style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"><style>:root{{color-scheme:{theme}}}*{{box-sizing:border-box}}"#
    );
    if input.tailwind {
        let mut config = encre_css::Config::default();
        config.theme.dark_mode = encre_css::config::DarkMode::new_class(".dark");
        config.preflight = encre_css::Preflight::None;
        for (name, value) in include_str!("prototype/vendor/shades.txt")
            .lines()
            .filter_map(|l| l.split_once(' '))
        {
            config.theme.colors.add(name, value);
        }
        if input.react {
            doc.push_str(include_str!("prototype/vendor/preflight.css"));
        }
        let sources =
            std::iter::once(input.source.as_str()).chain(input.files.values().map(String::as_str));
        doc.push_str(&encre_css::generate(sources, &config).replace('<', "\\3c "));
    }
    doc.push_str(&input.css.replace('<', "\\3c "));
    doc.push_str("</style>");
    if !input.react {
        doc.push_str(&input.source);
        return Ok(doc);
    }
    doc.push_str("</head><body><div id=\"root\"></div>");
    if input.scripts {
        modules::append(input, &mut doc)?;
    } else {
        doc.push_str("<p>Scripts are disabled for this React prototype.</p>");
    }
    doc.push_str("</body></html>");
    Ok(doc)
}

fn error_page(error: &anyhow::Error) -> String {
    format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\"><pre role=alert>{}</pre>",
        escape(&error.to_string())
    )
}

struct Job {
    input: Input,
    cancel: Arc<AtomicBool>,
    sender: mpsc::Sender<Arc<String>>,
    ctx: egui::Context,
}

fn worker() -> &'static SyncSender<Job> {
    static QUEUE: OnceLock<SyncSender<Job>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(2);
        let _ = std::thread::Builder::new()
            .name("pi-canvas-prototype".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    if job.cancel.load(Ordering::Acquire) {
                        continue;
                    }
                    let result =
                        std::panic::catch_unwind(|| page(&job.input)).unwrap_or_else(|_| {
                            Err(anyhow::anyhow!("Unable to compile this prototype"))
                        });
                    let html = result.unwrap_or_else(|e| error_page(&e));
                    if job.sender.send(Arc::new(html)).is_ok() {
                        job.ctx.request_repaint();
                    }
                }
            });
        tx
    })
}

pub(super) struct Document {
    pending: Option<Job>,
    result: Receiver<Arc<String>>,
    pub(super) html: Option<Arc<String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Document {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Document {
    pub(super) fn new(source: Arc<String>, p: &Value, dark: bool, ctx: &egui::Context) -> Self {
        let (sender, result) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut html = None;
        let pending = match Input::new(source, p, dark) {
            Ok(input) => Some(Job {
                input,
                sender,
                ctx: ctx.clone(),
                cancel: cancel.clone(),
            }),
            Err(e) => {
                html = Some(Arc::new(error_page(&e)));
                None
            }
        };
        Self {
            pending,
            result,
            html,
            cancel,
        }
    }

    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        if self.html.is_some() {
            return;
        }
        if let Some(job) = self.pending.take() {
            match worker().try_send(job) {
                Ok(()) => (),
                Err(TrySendError::Full(job)) => {
                    self.pending = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(70));
                }
                Err(TrySendError::Disconnected(_)) => {
                    self.html = Some(Arc::new(error_page(&anyhow::anyhow!(
                        "Prototype compiler stopped"
                    ))))
                }
            }
        }
        if self.html.is_none() {
            match self.result.try_recv() {
                Ok(done) => self.html = Some(done),
                Err(TryRecvError::Disconnected) => {
                    self.html = Some(Arc::new(error_page(&anyhow::anyhow!(
                        "Prototype compiler stopped"
                    ))));
                }
                Err(TryRecvError::Empty) => (),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;
    fn compile(s: &str, p: Value) -> Result<String> {
        page(&Input::new(Arc::new(s.into()), &p, false)?)
    }

    fn imports(doc: &str) -> BTreeMap<String, String> {
        let start = doc.split_once("<script type=\"importmap\">").unwrap().1;
        let json: Value = serde_json::from_str(start.split_once("</script>").unwrap().0).unwrap();
        json["imports"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, url)| {
                let b64 = url
                    .as_str()
                    .unwrap()
                    .strip_prefix("data:text/javascript;base64,")
                    .unwrap();
                (
                    key.clone(),
                    String::from_utf8(STANDARD.decode(b64).unwrap()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn prototype_compiles_typed_nested_modules_reexports_and_offline_icons() {
        let main = r#"import { useState } from 'react';
import { CheckCircle2 as Check } from "lucide-react";
import type { Account } from 'types-only';
import { Badge } from './parts';
export default function App(){const [n]=useState<number>(1); return <Badge><Check/>{n}</Badge>}"#;
        let doc=compile(main,json!({"files":{
            "./parts/index.ts":"export {default as Badge} from './Badge'",
            "parts/Badge.tsx":"import '../theme.css'; export default ({children}:{children: React.ReactNode})=><b>{children}</b>",
            "theme.css":"b{color:blue}"}})).unwrap();
        let data = imports(&doc);
        assert!(
            data["pi-prototype-main"].contains("pi-local-")
                && !data["pi-prototype-main"].contains("types-only")
        );
        assert!(!data["pi-prototype-main"].contains("<Badge>"));
        assert!(data["lucide-react"].contains("const CheckCircle2=icon"));
        assert!(!data["lucide-react"].contains("const Sparkles=icon"));
        assert!(
            data.values()
                .any(|v| v.contains("document.createElement('style')"))
        );
        assert!(!doc.contains("'unsafe-eval'"));
    }

    #[test]
    fn prototype_generates_tailwind_from_html_and_typescript_files() {
        let doc=compile("export default ()=><div className=\"min-h-screen grid grid-cols-[120px_1fr] bg-[#1a2b3c] dark:bg-zinc-950 p-6\"/>",
            json!({"files":{"Badge.tsx":"export default ()=><span className=\"text-amber-300 hover:bg-emerald-500/20\"/>"}})).unwrap();
        let style = doc.split_once("</style>").unwrap().0;
        for rule in [
            "#1a2b3c",
            "120px 1fr",
            "text-amber-300",
            "dark",
            "padding: 1.5rem",
        ] {
            assert!(
                style.contains(rule),
                "missing {rule} in {}",
                &style[style.len().saturating_sub(3400)..]
            );
        }
        let doc = compile("<div class='p-6'>ok</div>", json!({"tailwind":false})).unwrap();
        assert!(!doc.contains(".p-6"));
    }

    #[test]
    fn prototype_limits_and_reports_virtual_source_diagnostics() {
        for spec in [
            "https://example.test/module",
            "node:fs",
            "../outside",
            "./missing",
        ] {
            let src = format!("import {spec:?}; export default function App(){{return <i/>}}");
            assert!(compile(&src, json!({})).is_err(), "{spec}");
        }
        let result = compile(
            "export default ()=><i/>",
            json!({"files":{"broken.tsx":"\nconst val: number = ;"}}),
        );
        assert!(result.unwrap_err().to_string().contains("broken.tsx:2:"));
        let many = (0..=MAX_FILES)
            .map(|i| (format!("{i}.ts"), json!("")))
            .collect::<serde_json::Map<_, _>>();
        assert!(compile("ok", json!({"files":many})).is_err());
        assert!(!react_mode("<div class='p-4'>Hi</div>", &json!({})));
    }

    #[test]
    fn prototype_preserves_script_disable_and_origin_policy() {
        let doc = compile(
            "export default ()=><button/>",
            json!({"allowScripts":false}),
        )
        .unwrap();
        assert!(doc.contains("script-src 'none'") && !doc.contains("<script"));
        let html = compile(
            "<div id='hello'>Hi</div><script>run()</script>",
            json!({"mode":"html","allowScripts":false}),
        )
        .unwrap();
        assert!(html.contains("id='hello'"));
        for directive in [
            "script-src 'none'",
            "connect-src 'none'",
            "frame-src 'none'",
            "worker-src 'none'",
        ] {
            assert!(html.contains(directive));
        }
    }
}
