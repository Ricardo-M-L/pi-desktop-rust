mod live;

use crate::{
    app::{App, Lang},
    storage,
    theme::{self, PRESETS},
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Theme, Ui};
use serde_json::{Map, Value, json};
use std::{fs, path::PathBuf};

struct Draft {
    shell: Value,
    original_shell: Option<Value>,
    mode: String,
    variants: Value,
    custom_css: Value,
    background: crate::background::Settings,
    original_background: Option<Value>,
    original_mode: Option<Value>,
    original_variants: Option<Value>,
    original_css: Option<Value>,
}
impl Draft {
    fn from(config: &Map<String, Value>) -> Self {
        Self {
            shell: config
                .get("uiCustomization")
                .cloned()
                .unwrap_or(Value::Null),
            original_shell: config.get("uiCustomization").cloned(),
            mode: config
                .get("theme")
                .and_then(Value::as_str)
                .unwrap_or("system")
                .into(),
            variants: config
                .get("customTheme")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({})),
            custom_css: config
                .get("customCssOverride")
                .cloned()
                .unwrap_or(Value::Null),
            background: crate::background::Settings::from(config.get("background")),
            original_background: config.get("background").cloned(),
            original_mode: config.get("theme").cloned(),
            original_variants: config.get("customTheme").cloned(),
            original_css: config.get("customCssOverride").cloned(),
        }
    }
    fn save(&self, path: &std::path::Path) -> Result<Map<String, Value>> {
        storage::try_edit_object(path, |m| {
            ensure!(
                m.get("theme") == self.original_mode.as_ref()
                    && m.get("customTheme") == self.original_variants.as_ref()
                    && m.get("customCssOverride") == self.original_css.as_ref()
                    && m.get("background") == self.original_background.as_ref()
                    && (self.original_shell.as_ref().unwrap_or(&Value::Null) == &self.shell
                        || m.get("uiCustomization") == self.original_shell.as_ref()),
                "Appearance changed on disk. Reopen settings to load it."
            );
            if self.background
                != crate::background::Settings::from(self.original_background.as_ref())
            {
                m.insert("background".into(), serde_json::to_value(&self.background)?);
            }
            if self.original_shell.as_ref().unwrap_or(&Value::Null) != &self.shell {
                m.insert("uiCustomization".into(), self.shell.clone());
            }
            m.insert("theme".into(), json!(self.mode));
            m.insert(
                "customTheme".into(),
                if self.variants.as_object().is_none_or(|m| m.is_empty()) {
                    Value::Null
                } else {
                    self.variants.clone()
                },
            );
            if !self.custom_css.is_null() {
                m.insert("customCssOverride".into(), self.custom_css.clone());
            }
            Ok(())
        })
    }
    fn pack(&self, name: &str) -> Result<Value> {
        theme::pack(
            &json!({"name":name,"theme":self.variants,"customCss":self.custom_css.get("css")}),
            name,
        )
    }
}

#[derive(Default)]
pub struct Studio {
    draft: Option<Draft>,
    pub live_open: bool,
    tab: LiveTab,
    wallpaper: crate::background::Canvas,
    background_assets: crate::background::Assets,
    background_thumbs: crate::background::Thumbnails,
    saved_background: Option<(Value, crate::background::Settings)>,
    pub fonts: crate::theme_fonts::Fonts,
    pub snippets: crate::snippets::Library,
    pub disabled: bool,
    packs: Option<Vec<(PathBuf, Value)>>,
    remove: Option<PathBuf>,
    name: String,
    code: String,
    destination_dark: bool,
    status: String,
}
impl Studio {
    pub fn new(disabled: bool) -> Self {
        Self {
            disabled,
            ..Default::default()
        }
    }
    pub(crate) fn background_loading(&self) -> bool {
        self.wallpaper.loading()
    }
    pub(crate) fn paint_background(
        &mut self,
        ctx: &egui::Context,
        config: &Map<String, Value>,
        dir: &std::path::Path,
    ) {
        let current = config.get("background").unwrap_or(&Value::Null);
        if self
            .saved_background
            .as_ref()
            .is_none_or(|(raw, _)| raw != current)
        {
            let settings = crate::background::Settings::from(Some(current));
            if self.saved_background.is_none()
                && let Err(error) = self
                    .background_assets
                    .open(&dir.join("backgrounds"), Some(&settings))
            {
                self.status = error.to_string();
            }
            self.saved_background = Some((current.clone(), settings));
        }
        let settings = self
            .draft
            .as_ref()
            .map(|draft| &draft.background)
            .or_else(|| self.saved_background.as_ref().map(|(_, s)| s));
        let active = settings
            .filter(|_| !self.disabled)
            .and_then(|s| s.active(ctx.style().visuals.dark_mode));
        self.wallpaper.paint(ctx, dir, active);
    }
    pub fn appearance<'a>(
        &'a self,
        config: &'a Map<String, Value>,
    ) -> (&'a str, &'a Value, &'a Value) {
        let (mode, theme, css) = if let Some(d) = &self.draft {
            (d.mode.as_str(), &d.variants, &d.custom_css)
        } else {
            (
                config
                    .get("theme")
                    .and_then(Value::as_str)
                    .unwrap_or("system"),
                config.get("customTheme").unwrap_or(&Value::Null),
                config.get("customCssOverride").unwrap_or(&Value::Null),
            )
        };
        if self.disabled {
            (mode, &Value::Null, &Value::Null)
        } else {
            (mode, theme, css)
        }
    }
    pub(crate) fn shell<'a>(&'a self, config: &'a Map<String, Value>) -> Option<&'a Value> {
        if self.live_open && !self.disabled {
            self.draft.as_ref().map(|draft| &draft.shell)
        } else {
            config.get("uiCustomization")
        }
    }
    pub fn close(&mut self) -> bool {
        self.live_open = false;
        self.packs = None;
        self.remove = None;
        self.draft.take().is_some()
    }
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum LiveTab {
    Shell,
    Workbench,
    #[default]
    Theme,
    Css,
}

fn mark(_ui: &Ui, _r: &egui::Response, _label: &str) {
    #[cfg(feature = "qa-input")]
    crate::qa_input::target_widget(_ui, _r, _label);
}

fn css_controls(ui: &mut Ui, l: Lang, draft: &mut Draft) -> bool {
    let mut enabled = draft.custom_css["enabled"].as_bool().unwrap_or(false);
    let mut css = draft.custom_css["css"].as_str().unwrap_or("").to_owned();
    let toggle = ui
        .checkbox(
            &mut enabled,
            l.t("Enable CSS overrides", "启用 CSS 覆盖", "Включить CSS"),
        )
        .changed();
    let field = ui.add(
        egui::TextEdit::multiline(&mut css)
            .code_editor()
            .desired_rows(4)
            .desired_width(f32::INFINITY)
            .char_limit(50000),
    );
    mark(ui, &field, "Studio CSS source");
    if toggle || field.changed() {
        draft.custom_css = json!({"enabled":enabled,"css":css});
        return true;
    }
    false
}

fn material_controls(ui: &mut Ui, l: Lang, v: &mut Value, mode: Theme) -> bool {
    let title = l.t("Window material", "窗口材质", "Материал окна");
    ui.label(title);
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (key, label) in [
            ("none", l.t("None", "无", "Нет")),
            ("mica", "Mica"),
            ("acrylic", "Acrylic"),
            ("tabbed", "Tabbed"),
        ] {
            let selected = v["windowMaterial"].as_str().unwrap_or("none") == key;
            let r = ui.selectable_label(selected, label);
            mark(ui, &r, &format!("{} material {key}", theme::key(mode)));
            if r.clicked() && !selected {
                if !v.is_object() {
                    *v = theme::base_variant(mode);
                }
                v["windowMaterial"] = json!(key);
                v["preset"] = Value::Null;
                changed = true;
            }
        }
    });
    changed
}

fn presets(ui: &mut Ui, l: Lang, variants: &mut Value, mode: Theme) -> bool {
    let mut changed = false;
    let key = theme::key(mode);
    ui.horizontal_wrapped(|ui| {
        for p in PRESETS.iter() {
            let data = p.variant(mode);
            if p.id != "default" && data.is_null() {
                continue;
            }
            let chosen = variants[key]["preset"].as_str() == Some(&p.id)
                || p.id == "default" && variants[key].is_null();
            let title = &p.labels[match l {
                Lang::En => 0,
                Lang::Zh => 1,
                Lang::Ru => 2,
            }];
            if ui.radio(chosen, title).clicked() {
                if data.is_null() {
                    if let Some(m) = variants.as_object_mut() {
                        m.remove(key);
                    }
                } else {
                    variants[key] = data.clone();
                }
                changed = true;
            }
        }
    });
    changed
}

fn colors(ui: &mut Ui, l: Lang, v: &mut Value, mode: Theme) -> bool {
    let mut changed = false;
    let values = if v.is_object() {
        v.clone()
    } else {
        theme::base_variant(mode)
    };
    ui.horizontal_wrapped(|ui| {
        for (k, label) in [
            ("accent", l.t("Accent", "强调色", "Акцент")),
            ("surface", l.t("Surface", "背景", "Фон")),
            ("ink", l.t("Text", "文字", "Текст")),
            ("diffAdded", l.t("Added", "新增", "Добавлено")),
            ("diffRemoved", l.t("Removed", "删除", "Удалено")),
        ] {
            let fallback = if k == "diffAdded" {
                "#059669"
            } else {
                "#e11d48"
            };
            let c = values[k]
                .as_str()
                .and_then(theme::hex)
                .unwrap_or_else(|| theme::hex(fallback).unwrap());
            let mut rgb = [c.r(), c.g(), c.b()];
            ui.label(label);
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                if !v.is_object() {
                    *v = values.clone();
                }
                v[k] = json!(theme::format_hex(egui::Color32::from_rgb(
                    rgb[0], rgb[1], rgb[2]
                )));
                v["preset"] = Value::Null;
                changed = true;
            }
        }
    });
    for (k, label, min, max, default) in [
        (
            "contrast",
            l.t("Contrast", "对比度", "Контраст"),
            0.,
            100.,
            45.,
        ),
        (
            "chatFontSize",
            l.t("Chat font size", "对话字号", "Размер шрифта"),
            12.,
            18.,
            14.,
        ),
        (
            "chatLineHeight",
            l.t("Line height", "行高", "Интервал"),
            1.3,
            2.,
            1.66,
        ),
        (
            "radius",
            l.t("Corner radius", "圆角", "Скругление"),
            0.,
            20.,
            8.,
        ),
    ] {
        let mut n = values[k].as_f64().unwrap_or(default);
        if ui
            .add(egui::Slider::new(&mut n, min..=max).text(label))
            .changed()
        {
            if !v.is_object() {
                *v = values.clone();
            }
            v[k] = json!(n);
            v["preset"] = Value::Null;
            changed = true;
        }
    }
    for (k, label) in [
        (
            "fontUi",
            l.t("Interface font", "界面字体", "Шрифт интерфейса"),
        ),
        ("fontCode", l.t("Code font", "代码字体", "Шрифт кода")),
        (
            "fontDisplay",
            l.t("Heading font", "标题字体", "Шрифт заголовков"),
        ),
    ] {
        ui.horizontal(|ui| {
            let anchor = ui.label(label);
            let mut name = values[k].as_str().unwrap_or("").to_owned();
            let r = ui.text_edit_singleline(&mut name).labelled_by(anchor.id);
            if r.changed() {
                if !v.is_object() {
                    *v = values.clone();
                }
                v[k] = if name.trim().is_empty() {
                    Value::Null
                } else {
                    json!(name)
                };
                v["preset"] = Value::Null;
            }
            if r.lost_focus() {
                changed = true;
            }
        });
    }
    changed
}

impl App {
    pub(crate) fn theme_settings(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let l = self.lang;
        let path = self.paths.desktop.join("themes");
        let studio = &mut self.themes;
        if studio.packs.is_none() {
            match theme::list(&path) {
                Ok(v) => studio.packs = Some(v),
                Err(e) => {
                    studio.status = e.to_string();
                    studio.packs = Some(Vec::new());
                }
            }
        }
        let draft = studio
            .draft
            .get_or_insert_with(|| Draft::from(&self.config));
        let open_studio = ui.add_enabled(
            !studio.disabled,
            egui::Button::new(l.t(
                "Open live theme studio",
                "打开实时主题编辑器",
                "Открыть редактор темы",
            )),
        );
        mark(ui, &open_studio, "Open live theme studio");
        if open_studio.clicked() {
            studio.live_open = true;
            studio.tab = LiveTab::Theme;
            studio.status.clear();
            self.settings = false;
            ctx.request_repaint();
            return;
        }
        let mut preview = false;
        let mut save = false;
        let mut close = false;
        let mut reload = false;
        let mut error: Option<anyhow::Error> = None;
        ui.horizontal_wrapped(|ui| {
            for (id, label) in [
                ("system", l.t("Follow system", "跟随系统", "Как в системе")),
                ("light", l.t("Light", "浅色", "Светлая")),
                ("dark", l.t("Dark", "深色", "Тёмная")),
            ] {
                preview |= ui
                    .selectable_value(&mut draft.mode, id.into(), label)
                    .changed();
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("theme-settings")
            .max_height(430.)
            .show(ui, |ui| {
                crate::background::settings(
                    ui,
                    l,
                    &mut draft.background,
                    &self.paths.desktop,
                    &mut studio.status,
                    &mut studio.background_assets,
                    &mut studio.background_thumbs,
                );
                if !studio.wallpaper.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &studio.wallpaper.error);
                }

                ui.set_max_width(590.);
                for mode in [Theme::Light, Theme::Dark] {
                    let key = theme::key(mode);
                    ui.push_id(key, |ui| {
                        ui.heading(if mode == Theme::Light {
                            l.t("Light theme", "浅色主题", "Светлая тема")
                        } else {
                            l.t("Dark theme", "深色主题", "Тёмная тема")
                        });
                        preview |= presets(ui, l, &mut draft.variants, mode);
                        ui.collapsing(l.t("Customize", "自定义", "Настроить"), |ui| {
                            let mut v = draft.variants[key].clone();
                            preview |= material_controls(ui, l, &mut v, mode);
                            preview |= colors(ui, l, &mut v, mode);
                            if !v.is_null() {
                                draft.variants[key] = v;
                            }
                        });
                    });
                }
                ui.separator();
                ui.collapsing(
                    l.t(
                        "Import or copy theme string",
                        "导入或复制主题字符串",
                        "Импорт или копирование строки темы",
                    ),
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.selectable_value(
                                &mut studio.destination_dark,
                                false,
                                l.t("Light theme", "浅色主题", "Светлая тема"),
                            );
                            ui.selectable_value(
                                &mut studio.destination_dark,
                                true,
                                l.t("Dark theme", "深色主题", "Тёмная тема"),
                            );
                        });
                        ui.add(
                            egui::TextEdit::multiline(&mut studio.code)
                                .desired_width(f32::INFINITY)
                                .desired_rows(3),
                        );
                        let mode = if studio.destination_dark {
                            Theme::Dark
                        } else {
                            Theme::Light
                        };
                        ui.horizontal(|ui| {
                            if ui
                                .button(l.t("Apply string", "应用字符串", "Применить строку"))
                                .clicked()
                            {
                                match theme::from_string(&studio.code, mode) {
                                    Ok((target, data)) => {
                                        draft.variants[theme::key(target)] = data;
                                        preview = true;
                                    }
                                    Err(e) => error = Some(e),
                                }
                            }
                            if ui
                                .button(l.t("Copy string", "复制字符串", "Копировать строку"))
                                .clicked()
                            {
                                let v = &draft.variants[theme::key(mode)];
                                match theme::as_string(
                                    &if v.is_null() {
                                        theme::base_variant(mode)
                                    } else {
                                        v.clone()
                                    },
                                    mode,
                                ) {
                                    Ok(s) => {
                                        studio.code = s.clone();
                                        ctx.copy_text(s);
                                    }
                                    Err(e) => error = Some(e),
                                }
                            }
                        });
                    },
                );
                ui.collapsing(
                    l.t("Custom CSS", "自定义 CSS", "Пользовательский CSS"),
                    |ui| {
                        preview |= css_controls(ui, l, draft);
                    },
                );
                ui.collapsing(
                    l.t("Theme library", "主题库", "Библиотека тем"),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let label = ui.label(l.t("Theme name", "主题名称", "Название темы"));
                            ui.text_edit_singleline(&mut studio.name)
                                .labelled_by(label.id);
                            if ui
                                .button(l.t(
                                    "Save to library",
                                    "保存到主题库",
                                    "Сохранить в библиотеку",
                                ))
                                .clicked()
                            {
                                match draft
                                    .pack(&studio.name)
                                    .and_then(|v| theme::save_new(&path, &v))
                                {
                                    Ok(_) => reload = true,
                                    Err(e) => error = Some(e),
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .button(l.t("Import pack", "导入主题包", "Импорт темы"))
                                .clicked()
                                && let Some(file) = rfd::FileDialog::new()
                                    .add_filter("Pi theme", &["json"])
                                    .pick_file()
                            {
                                let fallback = file
                                    .file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("Imported Theme");
                                match theme::read_json(&file)
                                    .and_then(|v| theme::pack(&v, fallback))
                                    .and_then(|v| theme::save_new(&path, &v))
                                {
                                    Ok(_) => reload = true,
                                    Err(e) => error = Some(e),
                                }
                            }
                            if ui
                                .button(l.t("Export pack", "导出主题包", "Экспорт темы"))
                                .clicked()
                            {
                                match draft.pack(&studio.name) {
                                    Ok(value) => {
                                        if let Some(file) = rfd::FileDialog::new()
                                            .add_filter("Pi theme", &["json"])
                                            .set_file_name("pi-theme.json")
                                            .save_file()
                                            && let Err(e) = theme::write_pack(&file, value, false)
                                        {
                                            error = Some(e);
                                        }
                                    }
                                    Err(e) => error = Some(e),
                                }
                            }
                        });
                        for (file, v) in studio.packs.iter().flatten() {
                            ui.push_id(file, |ui| {
                                ui.horizontal(|ui| {
                                    if ui.button(v["name"].as_str().unwrap_or("Theme")).clicked() {
                                        draft.variants = v["theme"].clone();
                                        if let Some(css) = v["customCss"].as_str() {
                                            draft.custom_css = json!({"enabled":true,"css":css});
                                        }
                                        preview = true;
                                    }
                                    if ui.small_button(l.t("Delete", "删除", "Удалить")).clicked()
                                    {
                                        studio.remove = Some(file.clone());
                                    }
                                })
                            });
                        }
                        if let Some(file) = studio.remove.clone() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    file.file_stem().and_then(|s| s.to_str()).unwrap_or("Theme"),
                                );
                                if ui
                                    .button(l.t(
                                        "Confirm deletion",
                                        "确认删除",
                                        "Подтвердить удаление",
                                    ))
                                    .clicked()
                                {
                                    match fs::remove_file(file) {
                                        Ok(()) => {
                                            studio.remove = None;
                                            reload = true;
                                        }
                                        Err(e) => error = Some(e.into()),
                                    }
                                }
                                if ui.button(l.t("Cancel", "取消", "Отмена")).clicked() {
                                    studio.remove = None;
                                }
                            });
                        }
                    },
                );
                studio
                    .snippets
                    .show(ui, &self.paths.desktop.join("snippets"), l);
                if !studio.status.is_empty() {
                    ui.label(&studio.status);
                }
            });
        ui.separator();
        ui.horizontal(|ui| {
            save = ui.button(l.t("Save", "保存", "Сохранить")).clicked();
            close = ui.button(l.t("Back", "返回", "Назад")).clicked();
        });
        if reload {
            studio.packs = None;
        }
        if let Some(e) = error {
            studio.status = e.to_string();
        }
        if save {
            let result = draft.save(&self.paths.config());
            match result {
                Ok(config) => {
                    self.config = config;
                    studio.draft = Some(Draft::from(&self.config));
                    studio.status = l.t("Saved", "已保存", "Сохранено").into();
                    preview = true;
                }
                Err(e) => studio.status = e.to_string(),
            }
        }
        if close {
            self.settings = false;
        }
        if preview {
            self.apply_style(ctx);
        }
    }
    pub(crate) fn finish_theme_preview(&mut self, ctx: &egui::Context) {
        if !self.settings && !self.themes.live_open && self.themes.close() {
            self.apply_style(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_merges_external_preferences_and_checks_edited_shell_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pi-desktop.json");
        let config = storage::edit_object(&path, |m| {
            m.insert(
                "uiCustomization".into(),
                json!({"shellLaunchpadCompact":false,"kept":5}),
            );
        })
        .unwrap();
        let mut draft = Draft::from(&config);
        let mut light = theme::base_variant(Theme::Light);
        light["windowMaterial"] = json!("mica");
        draft.variants["light"] = light;
        storage::edit_object(&path, |m| {
            m.insert("unrelated".into(), json!(43));
            m.get_mut("uiCustomization").unwrap()["kept"] = json!(6);
        })
        .unwrap();
        let saved = draft.save(&path).unwrap();
        assert_eq!(saved["uiCustomization"]["kept"], 6);
        assert_eq!(saved["unrelated"], 43);
        assert_eq!(saved["customTheme"]["light"]["windowMaterial"], "mica");

        let mut stale = Draft::from(&saved);
        stale.shell["shellLaunchpadCompact"] = json!(true);
        storage::edit_object(&path, |m| {
            m.get_mut("uiCustomization").unwrap()["kept"] = json!(7);
        })
        .unwrap();
        assert!(stale.save(&path).is_err());
        let persisted = storage::read_object(&path).unwrap();
        assert_eq!(
            persisted["uiCustomization"],
            json!({"shellLaunchpadCompact":false,"kept":7})
        );
    }
}
