//! Explicit, per-document transfers from the browser toolbar to an editable chat draft.
mod logs;
#[cfg(test)]
mod tests;

use super::{Browser, sleep::View, snapshot};
use crate::{app::Lang, conversation::Chat};
use anyhow::{Context, Result, anyhow, ensure};
use eframe::egui;
use image::codecs::jpeg::JpegEncoder;
use logs::Document;
use serde::Deserialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub(super) type PageDocument = Arc<Document>;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Screenshot,
    Page,
    Selection,
    Logs,
}

pub(super) struct Choice {
    kind: Kind,
    view: View,
    revision: u64,
}

fn utf16_prefix(text: &str, limit: usize) -> &str {
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > limit {
            return &text[..at];
        }
    }
    text
}

impl Kind {
    fn label(self, l: Lang) -> &'static str {
        match self {
            Self::Screenshot => l.t("Screenshot", "屏幕截图", "Снимок экрана"),
            Self::Page => l.t("Page content", "页面内容", "Содержимое страницы"),
            Self::Selection => l.t("Selected text", "选中的文本", "Выделенный текст"),
            Self::Logs => l.t(
                "Console & network errors",
                "控制台和网络错误",
                "Ошибки консоли и сети",
            ),
        }
    }
    fn description(self, l: Lang) -> &'static str {
        match self {
            Self::Screenshot => l.t("Visible area", "当前可见区域", "Видимая область"),
            Self::Page => l.t(
                "Text saved as a .md attachment",
                "将正文保存为 Markdown 附件",
                "Текст в файле .md",
            ),
            Self::Selection => l.t("Insert as a quote", "插入为引用", "Вставить как цитату"),
            Self::Logs => l.t(
                "Latest 30 errors and warnings",
                "最近 30 条错误和警告",
                "Последние 30 ошибок и предупреждений",
            ),
        }
    }
}

pub(crate) fn menu(ui: &mut egui::Ui, lang: Lang, enabled: bool) -> Option<Kind> {
    let title = lang.t("Send to chat", "发送到对话", "Отправить в чат");
    let id = ui.make_persistent_id("browser-share-menu");
    let selected = egui::Popup::is_id_open(ui.ctx(), id);
    let anchor = ui.add_enabled(enabled, egui::Button::selectable(selected, title));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(ui, &anchor, title);
    if anchor.clicked() {
        egui::Popup::toggle_id(ui.ctx(), id);
    }
    if !enabled || !egui::Popup::is_id_open(ui.ctx(), id) {
        return None;
    }
    #[allow(deprecated)]
    ui.memory_mut(|m| m.keep_popup_open(id));
    let mut choice = None;
    let popup = egui::Area::new(id)
        .kind(egui::UiKind::Popup)
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(anchor.rect.right_bottom())
        .movable(false)
        .fade_in(false)
        .default_width(209.)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(199.);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    for kind in [Kind::Screenshot, Kind::Page, Kind::Selection, Kind::Logs] {
                        let mut label = egui::text::LayoutJob::default();
                        label.append(
                            kind.label(lang),
                            0.,
                            egui::TextFormat::simple(
                                egui::FontId::proportional(13.),
                                ui.visuals().text_color(),
                            ),
                        );
                        label.append("\n", 0., Default::default());
                        label.append(
                            kind.description(lang),
                            0.,
                            egui::TextFormat::simple(
                                egui::FontId::proportional(11.),
                                ui.visuals().weak_text_color(),
                            ),
                        );
                        let response = ui.add(egui::Button::new(label).frame_when_inactive(false));
                        #[cfg(feature = "qa-input")]
                        crate::qa_input::target_widget(ui, &response, kind.label(lang));
                        if response.clicked() {
                            choice = Some(kind);
                        }
                    }
                });
            });
        });
    if choice.is_some()
        || ui.input(|i| i.key_pressed(egui::Key::Escape))
        || (!anchor.clicked() && popup.response.clicked_elsewhere())
    {
        egui::Popup::close_id(ui.ctx(), id);
    }

    choice
}

#[derive(Deserialize)]
struct ContextData {
    title: String,
    url: String,
    text: String,
    selection: String,
    truncated: bool,
}

fn caption(title: &str, url: &str, lang: Lang) -> String {
    let page = lang.t("Page", "页面", "Страница");
    let name = if title.is_empty() { url } else { title };
    format!("{page}: {name} ({url})")
}

fn page_name(title: &str) -> String {
    let name: String = utf16_prefix(title, 40)
        .chars()
        .map(|ch| {
            if ch.is_control() || r#"<>:"/\|?*"#.contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let name = name.trim().trim_matches('.');
    if name.is_empty() {
        "page".into()
    } else {
        name.to_owned()
    }
}

pub(crate) fn file_label(name: &str, lang: Lang) -> Option<&str> {
    if name.starts_with("pi-clipboard-browser-screenshot-") {
        return Some(lang.t("Page screenshot", "网页截图", "Снимок страницы"));
    }
    if name.starts_with("pi-clipboard-browser-annotations-") {
        return Some(lang.t("Browser annotations", "浏览器批注", "Аннотации браузера"));
    }
    let (id, name) = name
        .strip_prefix("pi-clipboard-browser-page-")?
        .split_once('-')?;
    (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(name)
}

struct Attachment {
    file: NamedTempFile,
    path: PathBuf,
}

impl Attachment {
    fn new(
        dir: &Path,
        name: String,
        write: impl FnOnce(&mut NamedTempFile) -> Result<()>,
    ) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let mut file = NamedTempFile::new_in(dir)?;
        write(&mut file)?;
        Ok(Self {
            file,
            path: dir.join(name),
        })
    }
}

struct Transfer {
    caption: String,
    attachment: Option<Attachment>,
}

impl Transfer {
    fn text(caption: String) -> Self {
        Self {
            caption,
            attachment: None,
        }
    }

    fn from_context(doc: ContextData, kind: Kind, dir: &Path, lang: Lang) -> Result<Self> {
        let mut label = caption(&doc.title, &doc.url, lang);
        if kind == Kind::Selection {
            ensure!(
                !doc.selection.is_empty(),
                "{}",
                lang.t(
                    "Nothing is selected on the page",
                    "页面上没有选中文本",
                    "На странице нет выделенного текста"
                )
            );
            label.push_str("\n\n> ");
            label.push_str(&doc.selection.replace('\n', "\n> "));
            return Ok(Self::text(label));
        }
        let name = format!(
            "pi-clipboard-browser-page-{}-{}.md",
            uuid::Uuid::new_v4().simple(),
            page_name(&doc.title)
        );
        let title = if doc.title.is_empty() {
            &doc.url
        } else {
            &doc.title
        };
        let suffix = if doc.truncated { " (truncated)" } else { "" };
        let file = Attachment::new(dir, name, |f| {
            write!(
                f,
                "# {title}\n\nSource: {}{suffix}\n\n{}",
                doc.url, doc.text
            )?;
            Ok(())
        })?;
        Ok(Self {
            caption: label,
            attachment: Some(file),
        })
    }

    fn screenshot(image: image::DynamicImage, label: String, dir: &Path) -> Result<Self> {
        let img = image.into_rgb8();
        let name = format!(
            "pi-clipboard-browser-screenshot-{}.jpg",
            uuid::Uuid::new_v4().simple()
        );
        let file = Attachment::new(dir, name, |f| {
            JpegEncoder::new_with_quality(&mut *f, 80).encode_image(&img)?;
            ensure!(
                f.as_file().metadata()?.len() <= crate::clipboard_html::MAX_IMAGE_BYTES as u64,
                "Browser screenshot exceeds the attachment size limit"
            );
            Ok(())
        })?;
        Ok(Self {
            caption: label,
            attachment: Some(file),
        })
    }

    fn apply(self, chat: &mut Chat) -> Result<()> {
        if let Some(file) = self.attachment {
            file.file.persist_noclobber(&file.path)?;
            chat.attachments.push(file.path);
        }
        chat.append_browser_caption(&self.caption);
        Ok(())
    }
}

#[derive(Clone)]
struct Job {
    tx: Sender<Result<Transfer>>,
    ctx: egui::Context,
}

impl Job {
    fn finish(&self, result: Result<Transfer>) {
        if self.tx.send(result).is_ok() {
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }
    fn background(&self, task: impl FnOnce() -> Result<Transfer> + Send + 'static) {
        let job = self.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("pi-browser-attachment".into())
            .spawn(move || job.finish(task()))
        {
            self.finish(Err(err.into()));
        }
    }
}

pub(crate) struct Pending {
    result: Receiver<Result<Transfer>>,
    page: Weak<Document>,
    revision: u64,
    deadline: Instant,
}

impl Pending {
    fn read(&self, lang: Lang) -> Option<Result<Transfer>> {
        if !self
            .page
            .upgrade()
            .is_some_and(|doc| doc.revision() == self.revision)
        {
            return Some(Err(anyhow!(lang.t(
                "The page changed before it could be attached",
                "网页已切换，无法添加这份内容",
                "Страница изменилась до прикрепления"
            ))));
        }
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) if Instant::now() < self.deadline => None,
            Err(_) => Some(Err(anyhow!(lang.t(
                "Could not read the page; check for an open dialog",
                "无法读取页面，请检查是否有弹窗",
                "Не удалось прочитать страницу. Проверьте диалоговые окна"
            )))),
        }
    }
}
impl Browser {
    pub(crate) fn choose_share(&mut self, kind: Kind) {
        if let Some(tab) = self.selected() {
            self.share_choice = Some(Choice {
                kind,
                view: tab.view_id(),
                revision: tab.document.revision(),
            });
        }
    }
    pub(crate) fn start_share(
        &mut self,
        ctx: &egui::Context,
        profile: &Path,
        lang: Lang,
    ) -> Result<Option<Pending>> {
        let Some(choice) = self.share_choice.take() else {
            return Ok(None);
        };
        let tab = self
            .selected()
            .filter(|t| t.accepts(choice.view) && t.document.revision() == choice.revision)
            .context("The browser tab changed")?;
        let view = tab.view.as_ref().context("The page is not ready")?;
        let (tx, result) = mpsc::channel();
        let job = Job {
            tx,
            ctx: ctx.clone(),
        };
        let dir = profile.join("clipboard-images");
        match choice.kind {
            Kind::Logs => job.finish(Ok(Transfer::text(tab.document.caption(&tab.url, lang)))),
            Kind::Screenshot => {
                let label = caption(&tab.title, &tab.url, lang);
                snapshot::read(view, move |image| {
                    job.finish(image.and_then(|im| Transfer::screenshot(im, label.clone(), &dir)));
                })?;
            }
            kind => {
                let op = if kind == Kind::Selection {
                    "selection"
                } else {
                    "page"
                };
                let js = format!("{}('{op}')", include_str!("share/context.js"));
                view.evaluate_script_with_callback(&js, move |response| {
                    let dir = dir.clone();
                    job.background(move || {
                        let doc: ContextData = serde_json::from_str(&response)
                            .context("The browser did not return page content")?;
                        Transfer::from_context(doc, kind, &dir, lang)
                    });
                })?;
            }
        }
        ctx.request_repaint_after(TIMEOUT);
        Ok(Some(Pending {
            result,
            page: Arc::downgrade(&tab.document),
            revision: choice.revision,
            deadline: Instant::now() + TIMEOUT,
        }))
    }
}

impl Chat {
    pub(crate) fn append_browser_caption(&mut self, caption: &str) {
        if !self.draft.is_empty() {
            self.draft.push_str("\n\n");
        }
        self.draft.push_str(caption);
    }
    pub(crate) fn accept_browser_shares(&mut self, lang: Lang) -> bool {
        let mut changed = false;
        while let Some(result) = self.browser_shares.front().and_then(|p| p.read(lang)) {
            self.browser_shares.pop_front();
            match result.and_then(|t| t.apply(self)) {
                Ok(()) => changed = true,
                Err(e) => self.notice = e.to_string(),
            }
        }
        changed
    }
}
