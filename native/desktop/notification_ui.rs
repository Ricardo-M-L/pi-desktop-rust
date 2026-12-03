use crate::{
    app::{App, Lang},
    notifications::{Card, Inbox, Settings},
    ui::attempt,
};
use eframe::egui::{self, Ui, ViewportCommand, ViewportId};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

struct Popup {
    card: Card,
    until: Instant,
}
enum Action {
    Open(Card),
    Dismiss(u64),
    Mute(u64),
    Hover(bool),
    SystemFinished(Option<(Card, String)>),
}
pub struct Panel {
    pub inbox: Inbox,
    pub open: bool,
    only_unread: bool,
    popups: VecDeque<Popup>,
    hover: bool,
    tx: Sender<Action>,
    rx: Receiver<Action>,
    system_active: usize,
}
impl Default for Panel {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            inbox: Default::default(),
            open: false,
            only_unread: false,
            popups: Default::default(),
            hover: false,
            tx,
            rx,
            system_active: 0,
        }
    }
}
impl Panel {
    fn custom(&mut self, card: Card, timeout: Duration) {
        if self.popups.len() == 3 {
            self.popups.pop_front();
        }
        self.popups.push_back(Popup {
            card,
            until: Instant::now() + timeout,
        });
    }
    fn present(&mut self, card: Card, settings: &Settings, l: Lang, ctx: &egui::Context) {
        if settings.system && settings.popup && self.system_active < 3 {
            let sender = self.tx.clone();
            let wake = ctx.clone();
            let sound = settings.sound;
            let timeout = settings.timeout;
            self.system_active += 1;
            std::thread::spawn(move || {
                let result = (|| -> notify_rust::error::Result<()> {
                    let mut notification = notify_rust::Notification::new();
                    let label = l.t("Open session", "返回会话", "Открыть сессию");
                    notification
                        .appname("pi Desktop")
                        .summary(&card.title)
                        .body(&card.body)
                        .timeout(timeout)
                        .action("open", label);
                    if sound {
                        #[cfg(target_os = "macos")]
                        notification.sound_name("Glass");
                        #[cfg(not(target_os = "macos"))]
                        notification.sound_name("message");
                    }
                    #[cfg(all(unix, not(target_os = "macos")))]
                    if !sound {
                        notification.hint(notify_rust::Hint::SuppressSound(true));
                    }
                    let handle = notification.show()?;
                    handle.wait_for_response(|answer: &notify_rust::NotificationResponse| {
                        if matches!(
                            answer,
                            notify_rust::NotificationResponse::Default
                                | notify_rust::NotificationResponse::Action(_)
                        ) {
                            let _ = sender.send(Action::Open(card.clone()));
                            wake.request_repaint_of(ViewportId::ROOT);
                        }
                    })?;
                    Ok(())
                })();
                let _ = sender.send(Action::SystemFinished(
                    result.err().map(|e| (card, e.to_string())),
                ));
                wake.request_repaint_of(ViewportId::ROOT);
            });
        } else {
            if settings.sound {
                crate::notification_sound::play();
            }
            if settings.popup {
                self.custom(card, settings.timeout);
            }
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }
    pub fn button(&mut self, ui: &mut Ui, l: Lang, waiting: usize) {
        let name = l.t("Notifications", "通知", "Уведомления");
        let n = self.inbox.unread() + waiting;
        let title = if n > 0 {
            format!("☷ {n}")
        } else {
            "☷".into()
        };
        let r = ui.button(title);
        ui.ctx()
            .accesskit_node_builder(r.id, |node| node.set_label(name));
        if r.on_hover_text(name).clicked() {
            self.open = !self.open;
        }
    }
    fn popup_window(&mut self, ctx: &egui::Context, l: Lang) {
        if self.popups.is_empty() {
            self.hover = false;
            return;
        }
        let now = Instant::now();
        if !self.hover {
            self.popups.retain(|p| p.until > now);
            if let Some(next) = self.popups.iter().map(|p| p.until).min() {
                ctx.request_repaint_after(next.saturating_duration_since(now));
            }
        }
        if self.popups.is_empty() {
            return;
        }
        let cards: Vec<_> = self.popups.iter().map(|p| p.card.clone()).collect();
        let height = cards.len() as f32 * 131. + 12.;
        let size = egui::vec2(354., height);
        let mut builder = egui::ViewportBuilder::default()
            .with_title("pi Desktop · Notifications")
            .with_inner_size(size)
            .with_resizable(false)
            .with_active(false)
            .with_always_on_top()
            .with_decorations(false)
            .with_taskbar(false);
        if let Some(screen) = ctx.input(|i| i.viewport().monitor_size) {
            builder = builder.with_position(egui::pos2(
                (screen.x - size.x - 16.).max(0.),
                (screen.y - size.y - 54.).max(0.),
            ));
        }
        let tx = self.tx.clone();
        ctx.show_viewport_deferred(popup_id(), builder, move |ctx, class| {
            let send = |a| {
                let _ = tx.send(a);
                ctx.request_repaint_of(ViewportId::ROOT);
            };
            let mut content = |ui: &mut Ui| {
                for c in &cards {
                    ui.push_id(c.id, |ui| {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width((ui.available_width() - 2.).max(60.));
                            ui.horizontal(|ui| {
                                ui.weak(
                                    c.root
                                        .file_name()
                                        .and_then(|p| p.to_str())
                                        .unwrap_or("pi Desktop"),
                                );
                                ui.weak(c.outcome.label(l));
                                if c.elapsed.as_secs() > 0 {
                                    ui.weak(format!("{}s", c.elapsed.as_secs()));
                                }
                            });
                            ui.add(
                                egui::Label::new(egui::RichText::new(&c.title).strong()).truncate(),
                            )
                            .on_hover_text(&c.title);
                            ui.add(egui::Label::new(&c.body).truncate())
                                .on_hover_text(&c.body);
                            ui.horizontal(|ui| {
                                let open =
                                    ui.button(l.t("Open session", "返回会话", "Открыть сессию"));
                                #[cfg(feature = "qa-input")]
                                ctx.data_mut(|data| {
                                    data.insert_temp(
                                        egui::Id::new("qa-notice-button"),
                                        open.rect.center(),
                                    )
                                });
                                if open.clicked() {
                                    send(Action::Open(c.clone()));
                                }
                                if ui
                                    .small_button(l.t(
                                        "Mute 30 min",
                                        "勿扰 30 分钟",
                                        "Тишина 30 мин",
                                    ))
                                    .clicked()
                                {
                                    send(Action::Mute(c.id));
                                }
                                if ui.small_button(l.t("Dismiss", "关闭", "Закрыть")).clicked()
                                {
                                    send(Action::Dismiss(c.id));
                                }
                            });
                        });
                    });
                }
            };
            if class == egui::ViewportClass::Embedded {
                egui::Window::new(l.t("Completion", "任务完成", "Завершение"))
                    .id(egui::Id::new("embedded-notice"))
                    .collapsible(false)
                    .show(ctx, &mut content);
            } else {
                egui::CentralPanel::default().show(ctx, &mut content);
                let bounds = ctx.content_rect();
                let hovered =
                    ctx.input(|i| i.pointer.hover_pos().is_some_and(|p| bounds.contains(p)));
                let was = ctx.data_mut(|d| {
                    d.get_temp::<bool>(egui::Id::new("popup-hovered"))
                        .unwrap_or(false)
                });
                if hovered != was {
                    ctx.data_mut(|d| d.insert_temp(egui::Id::new("popup-hovered"), hovered));
                    send(Action::Hover(hovered));
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    for c in &cards {
                        send(Action::Dismiss(c.id));
                    }
                }
            }
        });
    }
}
pub(crate) fn popup_id() -> ViewportId {
    ViewportId::from_hash_of("pi-completion-cards")
}

impl App {
    pub(crate) fn notification_tick(&mut self, ctx: &egui::Context) {
        let settings = Settings::read(&self.config);
        let wall = chrono::Utc::now().timestamp_millis();
        let now = Instant::now();
        let foreground = ctx.input(|i| {
            i.viewport().focused.unwrap_or(i.focused) && i.viewport().minimized != Some(true)
        });
        for (id, c) in self.chats.iter_mut().enumerate() {
            for event in c.notifications.signals.drain(..) {
                self.notifications.inbox.event(
                    id,
                    &c.root,
                    c.file.as_deref(),
                    event,
                    now,
                    &settings,
                );
            }
        }
        let deliver = self.notifications.inbox.advance(
            now,
            wall,
            self.selected,
            foreground,
            &settings,
            self.lang,
        );
        if let Some(at) = self.notifications.inbox.next_deadline() {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
        for c in deliver {
            self.notifications.present(c, &settings, self.lang, ctx);
        }
        while let Ok(action) = self.notifications.rx.try_recv() {
            let panel = &mut self.notifications;
            match action {
                Action::Dismiss(id) => panel.popups.retain(|p| p.card.id != id),
                Action::Mute(id) => {
                    panel.popups.retain(|p| p.card.id != id);
                    attempt!(
                        self,
                        self.setting("completionNotificationDndUntil", json!(wall + 30 * 60_000))
                    );
                }
                Action::Hover(v) => {
                    if v {
                        for p in &mut panel.popups {
                            p.until = p.until.max(now + Duration::from_secs(30));
                        }
                    }
                    panel.hover = v;
                }
                Action::SystemFinished(failure) => {
                    panel.system_active = panel.system_active.saturating_sub(1);
                    if let Some((card, err)) = failure {
                        panel.custom(card, settings.timeout);
                        self.error = err;
                    }
                }
                Action::Open(card) => {
                    panel.popups.retain(|p| p.card.id != card.id);
                    attempt!(self, self.open_notice(ctx, &card));
                }
            }
        }
    }
    pub(crate) fn open_notice(&mut self, ctx: &egui::Context, card: &Card) -> anyhow::Result<()> {
        use anyhow::ensure;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        if let Some(id) = card.chat {
            if let Some(file) = &card.file {
                ensure!(file.is_file(), "The session file is no longer available");
            }
            if let Some(chat) = self
                .chats
                .get(id)
                .filter(|c| c.root == card.root && (card.file.is_none() || c.file == card.file))
            {
                let root = chat.root.clone();
                if self.project.as_ref() != Some(&root) {
                    self.activate_project(&root, true)?;
                }
                self.select_chat(id);
            } else if let Some(file) = &card.file {
                self.activate_project(&card.root, true)?;
                self.open_session(file.clone(), None)?;
            } else {
                anyhow::bail!("This conversation is no longer available");
            }
        }
        for c in &mut self.notifications.inbox.cards {
            if c.chat == card.chat || c.id == card.id {
                c.unread = false;
            }
        }
        self.notifications.open = false;
        #[cfg(feature = "qa-input")]
        if self.qa_input.is_some()
            && card.chat == self.selected
            && self
                .notifications
                .inbox
                .cards
                .iter()
                .any(|c| c.id == card.id && !c.unread)
        {
            println!("PI_QA_NOTICE_OPENED_READ");
        }
        Ok(())
    }
    pub(crate) fn notification_windows(&mut self, ctx: &egui::Context) {
        let l = self.lang;
        self.notifications.popup_window(ctx, l);
        if !self.notifications.open {
            return;
        }
        let mut opened = true;
        let mut target = None;
        let mut waiting = None;
        egui::Window::new(l.t("Notifications", "通知", "Уведомления"))
            .id(egui::Id::new("inbox"))
            .collapsible(false)
            .open(&mut opened)
            .default_width(370.)
            .show(ctx, |ui| {
                let n = &mut self.notifications;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut n.only_unread, false, l.t("All", "全部", "Все"));
                    ui.selectable_value(
                        &mut n.only_unread,
                        true,
                        l.t("Unread", "未读", "Непрочитанные"),
                    );
                });
                egui::ScrollArea::vertical()
                    .max_height(470.)
                    .show(ui, |ui| {
                        let mut header = false;
                        for (id, c) in self
                            .chats
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| !c.dialog.is_empty())
                        {
                            if !header {
                                ui.heading(l.t(
                                    "Needs your attention",
                                    "需要你处理",
                                    "Требует внимания",
                                ));
                                header = true;
                            }
                            if ui.button(&c.title).clicked() {
                                waiting = Some(id);
                            }
                        }
                        ui.heading(l.t("Recently completed", "最近完成", "Недавно завершено"));
                        if n.inbox.cards.iter().all(|c| n.only_unread && !c.unread) {
                            ui.weak(l.t("No notifications", "暂无通知", "Нет уведомлений"));
                        }
                        for c in n
                            .inbox
                            .cards
                            .iter_mut()
                            .filter(|c| !n.only_unread || c.unread)
                        {
                            ui.push_id(c.id, |ui| {
                                ui.horizontal(|ui| {
                                    let text = if c.unread {
                                        egui::RichText::new(&c.title).strong()
                                    } else {
                                        egui::RichText::new(&c.title)
                                    };
                                    if ui.button(text).clicked() {
                                        target = Some(c.clone());
                                    }
                                    let read = l.t("Mark read", "标为已读", "Отметить прочитанным");
                                    let unread =
                                        l.t("Mark unread", "标为未读", "Отметить непрочитанным");
                                    if ui
                                        .small_button(if c.unread { read } else { unread })
                                        .clicked()
                                    {
                                        c.unread = !c.unread;
                                    }
                                });
                                ui.label(&c.body);
                                let date = chrono::DateTime::from_timestamp_millis(c.created)
                                    .map(|d| {
                                        d.with_timezone(&chrono::Local)
                                            .format("%m-%d %H:%M")
                                            .to_string()
                                    })
                                    .unwrap_or_default();
                                ui.weak(format!("{} · {date}", c.outcome.label(l)));
                                ui.separator();
                            });
                        }
                    });
            });
        self.notifications.open = opened;
        if let Some(c) = target {
            attempt!(self, self.open_notice(ctx, &c));
        }
        if let Some(id) = waiting {
            let root = self.chats[id].root.clone();
            if self.project.as_ref() != Some(&root) {
                attempt!(self, self.activate_project(&root, true));
            }
            self.select_chat(id);
            self.notifications.open = false;
        }
    }
    pub(crate) fn notification_settings(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        for (key, name, default) in [
            (
                "alertNotificationEnabled",
                l.t(
                    "Show completion notifications",
                    "显示完成通知",
                    "Уведомлять о завершении",
                ),
                true,
            ),
            (
                "alertSoundEnabled",
                l.t(
                    "Play notification sound",
                    "播放通知声音",
                    "Звук уведомления",
                ),
                true,
            ),
            (
                "alertOnRunIdle",
                l.t("Notify on success", "成功时通知", "Уведомлять об успехе"),
                true,
            ),
            (
                "alertOnRunFailed",
                l.t("Notify on failure", "失败时通知", "Уведомлять об ошибке"),
                true,
            ),
            (
                "alertOnBackgroundRunIdle",
                l.t(
                    "Notify for background sessions",
                    "通知后台会话",
                    "Уведомлять о фоновых сессиях",
                ),
                false,
            ),
            (
                "completionNotificationOnlyWhenUnfocused",
                l.t(
                    "Only when this conversation is unfocused",
                    "仅在未关注此会话时",
                    "Только если диалог не в фокусе",
                ),
                true,
            ),
        ] {
            let mut v = self
                .config
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(default);
            if ui.checkbox(&mut v, name).changed() {
                attempt!(self, self.setting(key, json!(v)));
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(l.t("Delivery", "通知方式", "Способ доставки"));
            for (v, label) in [
                ("auto", l.t("Auto", "自动", "Авто")),
                ("custom", l.t("Popup card", "弹窗卡片", "Карточка")),
                (
                    "system",
                    l.t("System notification", "系统通知", "Системное уведомление"),
                ),
            ] {
                if ui
                    .selectable_label(
                        self.config
                            .get("completionNotificationDelivery")
                            .and_then(Value::as_str)
                            .unwrap_or("auto")
                            == v,
                        label,
                    )
                    .clicked()
                {
                    attempt!(
                        self,
                        self.setting("completionNotificationDelivery", json!(v))
                    );
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (v, label) in [
                (
                    "response",
                    l.t("Response preview", "回复预览", "Текст ответа"),
                ),
                (
                    "fixed",
                    l.t("Fixed message", "固定消息", "Фиксированный текст"),
                ),
            ] {
                if ui
                    .selectable_label(
                        self.config
                            .get("completionNotificationPreview")
                            .and_then(Value::as_str)
                            .unwrap_or("response")
                            == v,
                        label,
                    )
                    .clicked()
                {
                    attempt!(
                        self,
                        self.setting("completionNotificationPreview", json!(v))
                    );
                }
            }
            let mut timeout = Settings::read(&self.config).timeout.as_secs();
            ui.label(l.t("Seconds", "显示秒数", "Секунды"));
            if ui
                .add(egui::DragValue::new(&mut timeout).range(5..=60))
                .changed()
            {
                attempt!(
                    self,
                    self.setting("completionNotificationTimeoutSeconds", json!(timeout))
                );
            }
        });
        let now = chrono::Utc::now().timestamp_millis();
        ui.horizontal_wrapped(|ui| {
            let until = Settings::read(&self.config).dnd;
            ui.label(l.t("Do not disturb", "勿扰", "Не беспокоить"));
            if until > now {
                if let Some(date) = chrono::DateTime::from_timestamp_millis(until) {
                    ui.weak(
                        date.with_timezone(&chrono::Local)
                            .format("%H:%M")
                            .to_string(),
                    );
                }
            }
            for (min, label) in [
                (0, l.t("Off", "关闭", "Выкл.")),
                (3, "3 min"),
                (30, "30 min"),
                (60, "1 h"),
            ] {
                if ui.small_button(label).clicked() {
                    attempt!(
                        self,
                        self.setting(
                            "completionNotificationDndUntil",
                            if min == 0 {
                                Value::Null
                            } else {
                                json!(now + min * 60_000)
                            }
                        )
                    );
                }
            }
        });
        if ui
            .button(l.t("Test notification", "测试提醒", "Тестовое уведомление"))
            .clicked()
        {
            let c = self.notifications.inbox.test_card(l);
            self.notifications
                .present(c, &Settings::read(&self.config), l, ctx);
        }
    }
}
