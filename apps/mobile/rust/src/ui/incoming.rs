use eframe::egui;
use serde::Deserialize;

type Destination = (String, String);

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Envelope {
    subject: Option<String>,
    text: String,
    uris: Vec<String>,
    pub link: Option<String>,
}
impl Envelope {
    fn message(self) -> String {
        let subject = self.subject.unwrap_or_default();
        if subject.trim().is_empty() || subject == self.text {
            self.text
        } else if self.text.trim().is_empty() {
            subject
        } else {
            format!("{subject}\n{}", self.text)
        }
    }
}
struct Batch<T> {
    text: String,
    files: Vec<T>,
    remaining: Option<Vec<String>>,
    preparing: bool,
    failed: usize,
    origin: Option<Destination>,
    target: Option<Destination>,
}
impl<T> Batch<T> {
    fn new(mut input: Envelope, origin: Option<Destination>) -> Option<Self> {
        input.uris.truncate(9);
        let uris = std::mem::take(&mut input.uris);
        let text = input.message();
        if text.trim().is_empty() && uris.is_empty() {
            return None;
        }
        let preparing = !uris.is_empty();
        Some(Self {
            text,
            files: vec![],
            remaining: preparing.then_some(uris),
            preparing,
            failed: 0,
            origin,
            target: None,
        })
    }
    fn opened(&mut self, key: Destination) {
        if self.origin.as_ref() != Some(&key) {
            self.target = Some(key);
        }
    }
    fn can_apply(&self, key: Option<&Destination>) -> bool {
        !self.preparing
            && key.is_some()
            && self.target.as_ref() == key
            && !(self.text.trim().is_empty() && self.files.is_empty())
    }
    fn show(&self, ui: &mut egui::Ui, zh: bool, can_attach: bool) -> (bool, bool) {
        let t = |en, cn| if zh { cn } else { en };
        let mut add = false;
        let mut discard = false;
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(10)
            .inner_margin(10)
            .show(ui, |ui| {
                let title = if self.preparing {
                    t("Preparing shared files…", "正在准备分享的文件…").to_owned()
                } else if self.failed > 0 {
                    if zh {
                        format!("{} 个文件未能读取", self.failed)
                    } else {
                        format!("Could not read {} shared files", self.failed)
                    }
                } else if !self.files.is_empty() {
                    if zh {
                        format!("收到 {} 个文件", self.files.len())
                    } else {
                        format!("Shared files · {}", self.files.len())
                    }
                } else {
                    t("Shared text", "收到分享的文字").to_owned()
                };
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    let width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 44.),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            discard = ui
                                .add(
                                    egui::Button::new(t("Discard", "丢弃分享"))
                                        .min_size(egui::vec2(48., 44.))
                                        .frame(false),
                                )
                                .clicked();
                            ui.allocate_ui_with_layout(
                                ui.available_size(),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(title).strong())
                                            .wrap(),
                                    );
                                    if let Some(line) =
                                        self.text.lines().find(|s| !s.trim().is_empty())
                                    {
                                        ui.add(egui::Label::new(line).truncate());
                                    }
                                },
                            );
                        },
                    );
                });
                let has_content = !self.files.is_empty() || !self.text.trim().is_empty();
                if can_attach && has_content {
                    add = ui
                        .add_enabled(
                            !self.preparing,
                            egui::Button::new(t("Add to draft", "加入草稿"))
                                .min_size(egui::vec2(0., 44.)),
                        )
                        .clicked();
                } else if !self.preparing && has_content {
                    ui.weak(t(
                        "Open a writable session to add it to a draft.",
                        "打开可编辑会话即可加入草稿。",
                    ));
                }
            });
        (add, discard)
    }
}
fn append(draft: &mut String, text: String) {
    if text.trim().is_empty() {
        return;
    }
    if draft.trim().is_empty() {
        *draft = text;
    } else {
        draft.push('\n');
        draft.push_str(&text);
    }
}

#[cfg(target_os = "android")]
mod android {
    use super::*;
    use crate::android::attachments::{SharedFile, Source};
    use crate::ui::{
        Companion,
        attachments::{Item, Phase},
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    struct Signal {
        context: egui::Context,
        arrived: AtomicBool,
    }
    static SIGNAL: std::sync::Mutex<std::sync::Weak<Signal>> =
        std::sync::Mutex::new(std::sync::Weak::new());
    #[unsafe(no_mangle)]
    extern "system" fn Java_dev_pi_remote_rust_PiActivity_wakeForIncoming(
        _: *mut jni::sys::JNIEnv,
        _: jni::sys::jclass,
    ) {
        let signal = SIGNAL.lock().ok().and_then(|weak| weak.upgrade());
        if let Some(signal) = signal {
            signal.arrived.store(true, Ordering::Release);
            signal.context.request_repaint();
        }
    }

    type Staged = (Vec<SharedFile>, usize);
    struct Worker {
        cancel: Arc<AtomicBool>,
        rx: mpsc::Receiver<Staged>,
    }
    #[derive(Default)]
    pub(in crate::ui) struct Inbox {
        signal: Option<Arc<Signal>>,
        pending: Option<Batch<SharedFile>>,
        worker: Option<Worker>,
    }
    impl Inbox {
        pub(in crate::ui) fn listen(&mut self, context: &egui::Context) {
            let signal = Arc::new(Signal {
                context: context.clone(),
                arrived: AtomicBool::new(true),
            });
            *SIGNAL.lock().unwrap() = Arc::downgrade(&signal);
            self.signal = Some(signal);
        }

        pub(in crate::ui) fn left(&mut self) {
            if let Some(batch) = &mut self.pending {
                batch.origin = None;
                batch.target = None;
            }
        }
        pub(in crate::ui) fn opened(&mut self, host: Option<&String>, session: Option<&String>) {
            if let (Some(batch), Some(host), Some(session)) = (&mut self.pending, host, session) {
                batch.opened((host.clone(), session.clone()));
            }
        }
        fn discard(&mut self) {
            if let Some(job) = &self.worker {
                job.cancel.store(true, Ordering::Release);
            }
            self.pending = None;
        }
    }
    impl Companion {
        fn share_destination(&self) -> Option<Destination> {
            if !self.operator || self.link.is_none() || self.moving || self.timeline.state.is_null()
            {
                return None;
            }
            let key = (self.saved.active_host_id.clone()?, self.session.clone()?);
            (!self
                .drafts
                .get(&key)
                .is_some_and(|d| d.sending || d.editing_queue))
            .then_some(key)
        }
        pub(in crate::ui) fn update_incoming(&mut self, ctx: &egui::Context) {
            let Some(app) = self.activity.clone() else {
                return;
            };
            if self
                .inbox
                .signal
                .as_ref()
                .is_some_and(|s| s.arrived.swap(false, Ordering::AcqRel))
            {
                let incoming = crate::android::attachments::incoming(&app).and_then(|value| {
                    value
                        .map(serde_json::from_value::<Vec<Envelope>>)
                        .transpose()
                        .map_err(Into::into)
                });
                match incoming {
                    Ok(Some(inputs)) => {
                        for input in inputs {
                            if let Some(link) = input.link {
                                if crate::PairOffer::decode(&link).is_ok() {
                                    self.disconnect();
                                    self.resume = None;
                                    self.invite = link;
                                }
                            } else {
                                let origin =
                                    self.saved.active_host_id.clone().zip(self.session.clone());
                                if let Some(batch) = Batch::new(input, origin) {
                                    self.inbox.discard();
                                    self.inbox.pending = Some(batch);
                                }
                            }
                        }
                    }
                    Err(error) => self.error = error.to_string(),
                    Ok(None) => {}
                }
            }
            if let Some(job) = &self.inbox.worker {
                match job.rx.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => return,
                    result => {
                        if !job.cancel.load(Ordering::Acquire)
                            && let Some(batch) = &mut self.inbox.pending
                        {
                            let (files, failed) = result.unwrap_or_else(|_| (vec![], 1));
                            batch.files = files;
                            batch.failed = failed;
                            batch.preparing = false;
                        }
                        self.inbox.worker = None;
                    }
                }
            }
            if let Some(batch) = &mut self.inbox.pending
                && let Some(uris) = batch.remaining.take()
            {
                let count = uris.len();
                let cancel = Arc::new(AtomicBool::new(false));
                let cancelled = cancel.clone();
                let (tx, rx) = mpsc::channel();
                let repaint = ctx.clone();
                match std::thread::Builder::new()
                    .name("pi-share-intake".into())
                    .spawn(move || {
                        let mut files = vec![];
                        let mut failed = 0;
                        for uri in uris {
                            if cancelled.load(Ordering::Acquire) {
                                break;
                            }
                            match SharedFile::stage(&app, &uri) {
                                Ok(f) => files.push(f),
                                Err(_) => failed += 1,
                            }
                        }
                        let _ = tx.send((files, failed));
                        repaint.request_repaint();
                    }) {
                    Ok(_) => self.inbox.worker = Some(Worker { cancel, rx }),
                    Err(_) => {
                        batch.preparing = false;
                        batch.failed = count;
                    }
                }
            }
            self.apply_incoming();
        }
        fn apply_incoming(&mut self) {
            if self.inbox.pending.is_none() {
                return;
            }
            let key = self.share_destination();
            if !self
                .inbox
                .pending
                .as_ref()
                .is_some_and(|b| b.can_apply(key.as_ref()))
            {
                return;
            }
            let batch = self.inbox.pending.take().unwrap();
            let draft = self.drafts.entry(key.unwrap()).or_default();
            append(&mut draft.text, batch.text);
            for file in batch.files {
                self.picker.serial += 1;
                draft.attachments.push(Item {
                    id: self.picker.serial,
                    name: file.name.clone(),
                    phase: Phase::Queued,
                    source: Source::Shared(Arc::new(file)),
                });
            }
            if batch.failed > 0 {
                self.error = if self.chinese {
                    format!("{} 个分享文件未能读取", batch.failed)
                } else {
                    format!("Could not read {} shared files", batch.failed)
                };
            }
        }
        pub(in crate::ui) fn incoming_banner(&mut self, ui: &mut egui::Ui) {
            let Some(batch) = &self.inbox.pending else {
                return;
            };
            let key = self.share_destination();
            let (add, discard) = batch.show(ui, self.chinese, key.is_some());
            if discard {
                self.inbox.discard();
            } else if add {
                self.inbox.pending.as_mut().unwrap().target = key;
                self.apply_incoming();
                ui.ctx().request_repaint();
            }
        }
    }
}
#[cfg(target_os = "android")]
pub(super) use android::Inbox;

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn shared_subject_and_body_preserve_existing_drafts_and_deduplicate() {
        let input = |s: &str, t: &str| Envelope {
            subject: Some(s.into()),
            text: t.into(),
            ..Default::default()
        };
        let mut draft = "Existing\nline".to_owned();
        append(
            &mut draft,
            input("Roadmap", "https://example.com/release").message(),
        );
        assert_eq!(
            draft,
            "Existing\nline\nRoadmap\nhttps://example.com/release"
        );
        assert_eq!(input("Memo", "Memo").message(), "Memo");
        assert_eq!(
            input("", "https://example.com").message(),
            "https://example.com"
        );
        assert!(Batch::<()>::new(input(" ", "\n"), None).is_none());
    }
    #[test]
    fn staging_caps_streams_and_never_targets_an_existing_or_different_host_implicitly() {
        let first = ("host A".to_owned(), "chat".to_owned());
        let other = ("host B".to_owned(), "chat".to_owned());
        let input = Envelope {
            uris: (0..12).map(|n| n.to_string()).collect(),
            ..Default::default()
        };
        let mut batch = Batch::new(input, Some(first.clone())).unwrap();
        assert_eq!(batch.remaining.take().unwrap().len(), 9);
        batch.opened(first.clone());
        assert!(!batch.can_apply(Some(&first)));
        batch.opened(other.clone());
        assert!(!batch.can_apply(Some(&other)));
        batch.preparing = false;
        batch.files.push("Release-notes.txt");
        assert!(!batch.can_apply(None));
        assert!(!batch.can_apply(Some(&first)));
        assert!(batch.can_apply(Some(&other)));
    }
    #[test]
    fn share_card_fits_narrow_screens_and_offers_attachment_only_to_writers() {
        for zh in [false, true] {
            let batch = Batch::<()>::new(
                Envelope {
                    text: "发布进度".repeat(60),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
            let mut h = Harness::builder()
                .with_size(egui::vec2(320., 350.))
                .build_ui_state(
                    |ui, state: &mut (bool, bool, bool)| {
                        let (add, discard) = batch.show(ui, zh, state.0);
                        state.1 |= add;
                        state.2 |= discard;
                        assert!(ui.min_rect().width() <= 320.);
                    },
                    (false, false, false),
                );
            let label = if zh { "加入草稿" } else { "Add to draft" };
            h.run_steps(2);
            assert!(h.query_by_label(label).is_none());
            h.state_mut().0 = true;
            h.run_steps(2);
            h.get_by_label(label).click();
            h.run_steps(2);
            assert!(h.state().1);
            h.get_by_label(if zh { "丢弃分享" } else { "Discard" })
                .click();
            h.run_steps(2);
            assert!(h.state().2);
        }
    }
}
