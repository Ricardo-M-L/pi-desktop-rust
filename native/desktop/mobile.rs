//! Device pairing, status and revocation for the original Android companion protocol.
mod attachments;
mod auth;
pub(crate) mod control;
mod crypto;
mod guide;
mod library;
mod server;

use crate::{app::App, model_settings::target, storage};
use anyhow::{Context, Result};
use auth::{Config, Device};
use eframe::egui::{self, Color32, TextureHandle};
use server::Server;
use std::{
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

struct Offer {
    link: String,
    expiry: i64,
    image: TextureHandle,
}
#[derive(Default)]
pub(crate) struct Page {
    file: PathBuf,
    cfg: Config,
    library: std::sync::Arc<library::Library>,
    projects_dirty: bool,
    server: Option<Server>,
    pending: Option<mpsc::Receiver<Result<Server>>>,
    interfaces: Option<Vec<IpAddr>>,
    view: Option<server::View>,
    offer: Option<Offer>,
    browser_guide: bool,
    guide_image: Option<(String, TextureHandle)>,
    error: String,
}
impl Page {
    pub(crate) fn settings_changed(&self, kind: &'static str) {
        if let Some(server)=&self.server {server.settings_changed(kind,self.library.revision());}
    }

    pub(crate) fn init(&mut self, dir: &Path, ctx: &egui::Context) {
        self.file = dir.join("native-mobile.json");
        match storage::read_json::<Config>(&self.file) {
            Ok(cfg) => {
                self.library.grants(&cfg.projects);
                self.cfg = cfg;
                if self.cfg.enabled {
                    self.start(ctx);
                }
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn start(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() || self.server.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.error.clear();
        let library = self.library.clone();
        let file = self.file.clone();
        let cfg = self.cfg.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let result =
                Server::start(file.clone(), cfg.clone(), library, wake.clone()).and_then(|s| {
                    auth::update(&file, |c| {
                        c.enabled = true;
                        c.port = cfg.port;
                        c.address = cfg.address;
                    })?;
                    Ok(s)
                });
            let _ = tx.send(result);
            wake.request_repaint();
        });
    }
    fn stop(&mut self) -> Result<()> {
        let _lock = self
            .server
            .is_none()
            .then(|| server::lock_profile(&self.file))
            .transpose()?;
        self.cfg = auth::update(&self.file, |c| c.enabled = false)?;
        self.server.take();
        self.library.clear_index();
        self.error.clear();
        self.view = None;
        self.offer = None;
        Ok(())
    }
    fn poll(&mut self, ctx: &egui::Context) {
        let result = self.pending.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(out) => Some(out),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow::anyhow!("Mobile service did not start")))
            }
        });
        if let Some(result) = result {
            self.pending = None;
            match result {
                Ok(s) => {
                    match storage::read_json::<Config>(&self.file) {
                        Ok(saved) => self.cfg = saved,
                        Err(e) => self.error = e.to_string(),
                    }
                    self.cfg.enabled = true;
                    self.server = Some(s);
                    self.view = None;
                }
                Err(e) => self.error = format!("{e:#}"),
            }
        }
        if let Some(s) = &self.server
            && let Some(view) = s.info(self.view.as_ref().map_or(0, |v| v.version), ctx)
        {
            if !view.offer_active {
                self.offer = None;
            }
            self.view = Some(view);
        }
        if self.offer.as_ref().is_some_and(|v| v.expiry <= auth::now()) {
            self.offer = None;
        }
    }
    fn create_offer(&mut self, ctx: &egui::Context) -> Result<()> {
        let (link, expiry) = self
            .server
            .as_ref()
            .context("Mobile service is off")?
            .offer()?;
        let image = Self::qr(ctx, &link)?;
        self.offer = Some(Offer { link, expiry, image });
        Ok(())
    }
    fn qr(ctx: &egui::Context, data: &str) -> Result<TextureHandle> {
        let code = qrcodegen::QrCode::encode_text(data, qrcodegen::QrCodeEcc::Medium)
            .map_err(|_| anyhow::anyhow!("Pairing link is too long for a QR code"))?;
        let width = (code.size() + 8) as usize;
        let pixels = (0..width * width)
            .map(|i| {
                if code.get_module((i % width) as i32 - 4, (i / width) as i32 - 4) {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                }
            })
            .collect();
        let image = ctx.load_texture(
            "mobile pairing",
            egui::ColorImage::new([width, width], pixels),
            egui::TextureOptions::NEAREST,
        );
        Ok(image)
    }
    fn devices(&self) -> impl Iterator<Item = (&Device, bool)> {
        let active = self
            .view
            .as_ref()
            .into_iter()
            .flat_map(|v| v.devices.iter().map(|(d, on)| (d, *on)));
        let saved = self.cfg.devices.iter().take(if self.view.is_some() {
            0
        } else {
            self.cfg.devices.len()
        });
        active.chain(saved.map(|d| (d, false)))
    }
    pub(super) fn share_project(&mut self, path: &Path, allow: bool) -> Result<()> {
        let _lock = self
            .server
            .is_none()
            .then(|| server::lock_profile(&self.file))
            .transpose()?;
        let known = self.library.projects();
        anyhow::ensure!(
            !allow || known.iter().any(|p| p.path == path),
            "Unknown workspace"
        );
        let grant = allow.then(|| library::Grant::for_root(path)).transpose()?;
        self.cfg = auth::update(&self.file, |c| {
            c.projects.retain(|g| !g.matches(path));
            if let Some(g) = grant {
                c.projects.push(g);
            }
        })?;
        self.library.grants(&self.cfg.projects);
        Ok(())
    }
    pub(crate) fn catalog_changed(&self, root: &Path, rows: &[(PathBuf, crate::sessions::Summary)]) {
        self.library.catalog_changed(root, rows);
    }
    pub(crate) fn capture(&self, chat: &crate::conversation::Chat, event: &crate::rpc::Event) {
        if self.server.is_some() { self.library.capture(chat, Some(event)); }
    }
    pub(crate) fn supply_live(&self, chats: &[crate::conversation::Chat]) {
        self.library.supply(chats);
    }
    fn set_role(&mut self, id: &str, role: auth::Role) -> Result<()> {
        if let Some(server) = &self.server {
            return server.set_role(id, role);
        }
        let _lock = server::lock_profile(&self.file)?;
        self.cfg = storage::edit_json(&self.file, |cfg: &mut Config| {
            let device = cfg.devices.iter_mut()
                .find(|d| d.id == id && d.revoked_at.is_none())
                .context("Device is not paired")?;
            device.role = role;
            Ok(())
        })?;
        Ok(())
    }
    fn change(&mut self, id: &str, forget: bool) -> Result<()> {
        if let Some(s) = &self.server {
            return s.change(id, forget);
        }
        let _lock = server::lock_profile(&self.file)?;
        self.cfg = storage::edit_json(&self.file, |c: &mut Config| {
            let i = c
                .devices
                .iter()
                .position(|d| d.id == id)
                .context("Device not found")?;
            if forget {
                anyhow::ensure!(c.devices[i].revoked_at.is_some(), "Unpair the device first");
                c.devices.remove(i);
            } else {
                c.devices[i].revoked_at = Some(auth::now());
            }
            Ok(())
        })?;
        Ok(())
    }
}
fn interfaces() -> Vec<IpAddr> {
    let mut list = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.ip())
        .filter(|ip| {
            server::private(*ip)
                && !ip.is_loopback()
                && !matches!(ip,IpAddr::V6(v) if v.segments()[0]&0xffc0==0xfe80)
        })
        .collect::<Vec<_>>();
    list.sort();
    list.dedup();
    list.insert(0, Ipv4Addr::LOCALHOST.into());
    list
}
impl App {
    pub(crate) fn sync_mobile_projects(&mut self) {
        let page = &mut self.preferences.mobile;
        if !page.cfg.enabled
            && (!self.settings || self.preferences.section != crate::preferences::Section::Mobile)
        {
            page.projects_dirty = true;
            return;
        }
        page.projects_dirty = false;
        use crate::sidebar::path_key;
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        let hidden: HashSet<_> = self
            .config
            .get("hiddenWorktrees")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .map(|p| path_key(Path::new(p)))
            .collect();
        let mut projects = Vec::new();
        let mut add = |path: &Path, branch: &str, repo: Option<&Path>| {
            let key = path_key(path);
            if hidden.contains(&key) || !seen.insert(key.clone()) {
                return;
            }
            let name = self
                .config
                .get("projectDisplayNames")
                .and_then(|v| v.get(key.to_string_lossy().as_ref()))
                .and_then(|v| v.as_str())
                .or_else(|| self.sidebar_data.sandbox_label(path))
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                        .into_owned()
                });
            projects.push(library::Project {
                path: path.into(),
                name,
                branch: branch.into(),
                repo: repo.map(Path::to_owned),
                temporary: path.starts_with(self.paths.desktop.join("sandbox-workspaces")),
            });
        };
        let known_roots: HashSet<_> = self
            .project
            .iter()
            .chain(&self.recent)
            .map(|p| path_key(p))
            .collect();
        for group in &self.sidebar_data.groups {
            if !group
                .projects
                .iter()
                .any(|t| known_roots.contains(&path_key(&t.path)))
            {
                continue;
            }
            for tree in &group.projects {
                add(&tree.path, &tree.branch, group.repository.as_deref());
            }
        }
        for p in self.project.iter().chain(&self.recent) {
            add(p, "", None);
        }
        projects.sort_by_key(|p| p.temporary);
        self.preferences
            .mobile
            .library
            .set_projects(&self.paths, projects);
    }

    pub(crate) fn answer_extension_dialog(
        &mut self,
        chat: usize,
        id: &str,
        reply: serde_json::Value,
        by: &str,
    ) -> Result<bool> {
        if !self.chats[chat].reply_dialog(id, reply)? {
            return Ok(false);
        }
        if let Some(file) = &self.chats[chat].file {
            self.preferences
                .mobile
                .library
                .streams
                .dismiss(file, id, by);
        }
        Ok(true)
    }
    pub(crate) fn answer_front_dialog(&mut self, chat: usize, reply: serde_json::Value) {
        let Some(id) = self.chats[chat]
            .dialog
            .front()
            .and_then(|d| d.req["id"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        if let Err(error) = self.answer_extension_dialog(chat, &id, reply, "desktop") {
            self.chats[chat].error = error.to_string();
        }
    }
    pub(crate) fn mobile_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.preferences.mobile.projects_dirty {
            self.sync_mobile_projects();
        }
        let l = self.lang;
        let p = &mut self.preferences.mobile;
        p.poll(ctx);
        let running = p.server.is_some();
        let busy = p.pending.is_some();
        ui.add_enabled_ui(!running && !busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(l.t("Listen on", "监听地址", "Адрес"));
                let available = p.interfaces.get_or_insert_with(interfaces);
                egui::ComboBox::from_id_salt("mobile-address")
                    .selected_text(p.cfg.address.to_string())
                    .show_ui(ui, |ui| {
                        for &ip in available.iter() {
                            let label = if ip.is_loopback() {
                                format!("{} · {ip}", l.t("This computer", "本机", "Этот компьютер"))
                            } else {
                                ip.to_string()
                            };
                            ui.selectable_value(&mut p.cfg.address, ip, label);
                        }
                    });
                ui.label(l.t("Port", "端口", "Порт"));
                let r = ui.add(egui::DragValue::new(&mut p.cfg.port).range(1024..=65535));
                target(ui, &r, "Mobile port");
                if ui
                    .small_button(l.t("Refresh addresses", "刷新地址", "Обновить адреса"))
                    .clicked()
                {
                    p.interfaces = None;
                }
            });
        });
        ui.horizontal(|ui| {
            let b = ui.add_enabled(
                !busy,
                egui::Button::new(if running {
                    l.t(
                        "Turn off mobile access",
                        "关闭手机访问",
                        "Отключить мобильный доступ",
                    )
                } else {
                    l.t(
                        "Enable mobile access",
                        "启用手机访问",
                        "Включить мобильный доступ",
                    )
                }),
            );
            target(ui, &b, "Mobile enable");
            if b.clicked() {
                if running {
                    if let Err(e) = p.stop() {
                        p.error = e.to_string();
                    }
                } else {
                    p.start(ctx);
                }
            }
            if busy {
                ui.spinner();
            } else if running {
                ui.monospace(format!(
                    "ws://{}",
                    std::net::SocketAddr::new(p.cfg.address, p.cfg.port)
                ));
            }
        });
        if !running
            && !busy
            && p.cfg.enabled
            && ui
                .button(l.t(
                    "Disable automatic startup",
                    "取消自动启动",
                    "Отключить автозапуск",
                ))
                .clicked()
            && let Err(e) = p.stop()
        {
            p.error = e.to_string();
        }
        if running {
            ui.separator();
            ui.strong(l.t("Connect a phone", "连接手机", ""));
            ui.horizontal_wrapped(|ui| {
                let native = ui.selectable_value(&mut p.browser_guide, false, "Pi Remote");
                target(ui, &native, "Mobile native tab");
                let guide = ui.selectable_value(&mut p.browser_guide, true, l.t("WeChat / browser", "微信 / 浏览器", ""));
                target(ui, &guide, "Mobile guide tab");
            });
            if p.cfg.address.is_loopback() {
                ui.weak(l.t(
                    "Only this computer can connect. To use your phone, change the listening address to your Wi-Fi or Ethernet IP and enable mobile access again.",
                    "当前仅本机可访问。连接手机时，请更改监听地址，选择电脑的 Wi-Fi 或有线网 IP，再启用手机访问。",
                    "Для телефона в той же сети выберите локальный сетевой адрес.",
                ));
                if ui.button(l.t("Stop and change address", "停止服务并更改地址", "")).clicked() {
                    if let Err(e) = p.stop() { p.error = e.to_string(); }
                    return;
                }
            }
            if p.browser_guide {
                if let Some(url) = guide::url(p.cfg.address, p.cfg.port, l == crate::app::Lang::Zh) {
                    if p.guide_image.as_ref().is_none_or(|(key, _)| key != &url) {
                        match Page::qr(ctx, &url) {
                            Ok(image) => p.guide_image = Some((url.clone(), image)),
                            Err(error) => p.error = error.to_string(),
                        }
                    }
                    if let Some((key, image)) = &p.guide_image && key == &url {
                        crate::preferences::settings_group(ui, |ui| {
                            let details = |ui: &mut egui::Ui| {
                                ui.strong(l.t("Local connection guide", "局域网连接指南", ""));
                                ui.label(l.t("Scan with WeChat or your camera. Pairing takes place in Pi Remote for Android.",
                                    "用微信或系统相机扫码查看连接步骤。配对请在 Android 版 Pi Remote 中完成。", ""));
                                ui.add_space(4.);
                                ui.monospace(&url);
                                if ui.button(l.t("Copy web address", "复制网页地址", "")).clicked() {
                                    ctx.copy_text(url.clone());
                                }
                                ui.weak(l.t("If WeChat cannot open the guide, use your phone’s browser on the same Wi-Fi.",
                                    "若微信未能打开，请在同一局域网内用手机浏览器访问上方网址。", ""));
                            };
                            let qr = |ui: &mut egui::Ui| {
                                let size = image.size()[0] as f32;
                                let scale = (ui.available_width().min(168.) / size).floor().max(1.);
                                ui.image((image.id(), egui::Vec2::splat(scale * size)));
                            };
                            if ui.available_width() >= 440. {
                                ui.horizontal_top(|ui| {
                                    qr(ui);
                                    ui.add_space(8.);
                                    ui.vertical(details);
                                });
                            } else {
                                qr(ui);
                                details(ui);
                            }
                        });
                    }
                }
            } else {
                ui.label(l.t("In Pi Remote for Android, choose Scan QR code. This private code grants one device access.", "在 Android 版 Pi Remote 中选择「扫码连接」。此码仅用于授权一台设备，请勿分享。", ""));
                let b = ui.button(if p.cfg.address.is_loopback() && p.offer.is_none() {
                    l.t("Create local test code", "生成本机调试码", "")
                } else if p.offer.is_some() {
                    l.t(
                        "Replace pairing code",
                        "更新配对码",
                        "Обновить код сопряжения",
                    )
                } else {
                    l.t(
                        "Create pairing code",
                        "生成配对码",
                        "Создать код сопряжения",
                    )
                });
                target(ui, &b, "Mobile pair");
                if b.clicked()
                    && let Err(e) = p.create_offer(ctx)
                {
                    p.error = e.to_string();
                }
                if let Some(o) = &p.offer {
                    let size = o.image.size()[0] as f32;
                    let scale = (ui.available_width().min(248.) / size).floor().max(1.);
                    ui.image((o.image.id(), egui::Vec2::splat(scale * size)));
                    let seconds = ((o.expiry - auth::now()).max(0) + 999) / 1000;
                    ui.label(format!(
                        "{} {:02}:{:02}",
                        l.t("Expires in", "剩余时间", "Истекает через"),
                        seconds / 60,
                        seconds % 60
                    ));
                    let b = ui.button(l.t("Copy pairing link", "复制配对链接", "Копировать ссылку"));
                    target(ui, &b, "Mobile copy pairing link");
                    if b.clicked() {
                        #[cfg(feature = "qa-input")]
                        if let Some(path) = std::env::var_os("PI_DESKTOP_QA_MOBILE_LINK_FILE") {
                            if let Err(e) = std::fs::write(path, &o.link) {
                                p.error = e.to_string();
                            }
                            return;
                        }
                        ctx.copy_text(o.link.clone());
                    }
                    ctx.request_repaint_after(Duration::from_secs(1));
                }
            }
            if p.view.as_ref().is_some_and(|v| v.ephemeral) {
                ui.weak(l.t("The system key store is unavailable. This host identity lasts until mobile access stops.","系统密钥库不可用，本次主机身份将在手机访问停止后失效。","Хранилище ключей недоступно. Этот ключ действует до выключения доступа."));
            }
        }
        ui.separator();
        ui.strong(l.t("Shared workspaces", "共享工作区", "Общие рабочие области"));
        ui.weak(l.t(
            "Paired devices can access the workspaces you select. Manage sending permission per device.",
            "选择可访问的工作区。每台设备的发送权限可在下方调整。",
            "Устройствам доступны выбранные рабочие области. Право отправлять сообщения настраивается для каждого устройства.",
        ));
        let projects = p.library.projects();
        let row_height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("mobile-workspaces")
            .max_height(180.)
            .show_rows(ui, row_height, projects.len(), |ui, range| {
                for project in &projects[range] {
                    let mut allowed = p.cfg.projects.iter().any(|g| g.matches(&project.path));
                    let label = if project.branch.is_empty() {
                        project.name.clone()
                    } else {
                        format!("{} · {}", project.name, project.branch)
                    };
                    let row = ui.add_enabled(!busy, egui::Checkbox::new(&mut allowed, label));
                    target(
                        ui,
                        &row,
                        &format!("Mobile share {}", project.path.display()),
                    );
                    if row
                        .on_hover_text(project.path.display().to_string())
                        .changed()
                        && let Err(e) = p.share_project(&project.path, allowed)
                    {
                        p.error = e.to_string();
                    }
                }
            });
        ui.separator();
        ui.strong(l.t("Paired devices", "已配对设备", "Сопряжённые устройства"));
        let mut action = None;
        let mut role_change = None;
        let mut devices = p.devices().peekable();
        if devices.peek().is_none() {
            ui.weak(l.t(
                "No paired devices",
                "暂无已配对设备",
                "Нет сопряжённых устройств",
            ));
        }
        for (d, on) in devices {
            ui.push_id(&d.id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&d.name);
                    ui.weak(&d.platform);
                    ui.label(if d.revoked_at.is_some() {
                        l.t("Revoked", "已撤销", "Отозвано")
                    } else if on {
                        l.t("Online", "在线", "В сети")
                    } else {
                        l.t("Offline", "离线", "Не в сети")
                    });
                    let forget = d.revoked_at.is_some();
                    if !forget {
                        let mut operate = d.role == auth::Role::Operator;
                        let label = l.t("Can send messages", "可发送消息", "Может отправлять сообщения");
                        let response = ui.checkbox(&mut operate, label);
                        target(ui, &response, &format!("Mobile operator {}", d.id));
                        if response.changed() {
                            let role = if operate { auth::Role::Operator } else { auth::Role::Viewer };
                            role_change = Some((d.id.clone(), role));
                        }
                    }
                    let r = ui.small_button(if forget {
                        l.t("Forget", "移除", "Удалить")
                    } else {
                        l.t("Unpair", "撤销配对", "Отозвать доступ")
                    });
                    target(
                        ui,
                        &r,
                        &format!(
                            "Mobile {} {}",
                            if forget { "forget" } else { "revoke" },
                            d.id
                        ),
                    );
                    if r.clicked() {
                        action = Some((d.id.clone(), forget));
                    }
                });
            });
        }
        if let Some((id, role)) = role_change
            && let Err(e) = p.set_role(&id, role)
        {
            p.error = e.to_string();
        }
        if let Some((id, forget)) = action
            && let Err(e) = p.change(&id, forget)
        {
            p.error = e.to_string();
        }
        #[cfg(feature = "qa-input")]
        if ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::new("qa-mobile-status"))) == Some(true)
        {
            let devices:Vec<_> = p.devices().map(|(d,on)|serde_json::json!({
                "id":d.id,"name":d.name,"role":d.role.name(),"state":if d.revoked_at.is_some() {"revoked"} else if on {"online"} else {"offline"}
            })).collect();
            eprintln!(
                "PI_MOBILE {}",
                serde_json::json!({"running":running,"busy":busy,"devices":devices,"offer":p.offer.is_some(),"error":p.error,"ephemeral":p.view.as_ref().is_some_and(|v|v.ephemeral)})
            );
        }
        if !p.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &p.error);
        }
    }
}
