use super::*;
use crate::app::Lang;

#[derive(Default)]
pub(crate) struct Thumbnails {
    visible: Vec<String>,
    worker: Option<
        crate::latest::Latest<(std::path::PathBuf, Vec<String>), Vec<(String, egui::ColorImage)>>,
    >,
    textures: std::collections::HashMap<String, egui::TextureHandle>,
}
impl Thumbnails {
    fn update(&mut self, ctx: &egui::Context, folder: &Path, bg: &Settings) {
        let names = bg
            .light
            .iter()
            .chain(bg.dark.iter().filter(|_| !bg.shared))
            .map(|p| p.file.as_str());
        if !self.visible.iter().map(String::as_str).eq(names.clone()) {
            self.visible = names.map(str::to_owned).collect();
            self.textures.retain(|k, _| self.visible.contains(k));
            let missing: Vec<_> = self
                .visible
                .iter()
                .filter(|s| !self.textures.contains_key(*s))
                .cloned()
                .collect();
            if !missing.is_empty() {
                let worker = self.worker.get_or_insert_with(|| {
                    crate::latest::Latest::start(
                        ctx,
                        |(dir, names): (std::path::PathBuf, Vec<String>), cancelled| {
                            let mut out = Vec::new();
                            for name in names {
                                if cancelled() {
                                    break;
                                }
                                if let Ok(picture) = super::render::thumbnail(&dir, &name) {
                                    out.push((name, picture));
                                }
                            }
                            Ok(out)
                        },
                    )
                });
                let _ = worker.submit((folder.join("backgrounds"), missing));
            }
        }
        if let Some(Ok(done)) = self.worker.as_ref().and_then(crate::latest::Latest::take) {
            for (name, image) in done {
                if self.visible.contains(&name) {
                    self.textures.insert(
                        name,
                        ctx.load_texture(
                            "background-thumbnail",
                            image,
                            egui::TextureOptions::LINEAR,
                        ),
                    );
                }
            }
        }
    }
}
fn pick(ui: &Ui) -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(path) = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<std::path::PathBuf>(egui::Id::new("test-background-file")))
    {
        return Some(path);
    }
    let _ = ui;
    rfd::FileDialog::new()
        .add_filter("Images", EXTENSIONS)
        .pick_file()
}
fn select(ui: &mut Ui, label: &str, selected: &mut String, choices: &[(&str, &str)]) {
    egui::ComboBox::from_label(label)
        .selected_text(
            choices
                .iter()
                .find(|(v, _)| v == selected)
                .map(|(_, s)| *s)
                .unwrap_or_default(),
        )
        .show_ui(ui, |ui| {
            for &(key, title) in choices {
                ui.selectable_value(selected, key.into(), title);
            }
        });
}
fn layer(ui: &mut Ui, l: Lang, layer: &mut Layer, content: bool) {
    let opacity = if content {
        l.t(
            "Chat & right panel opacity",
            "聊天区与右侧栏不透明度",
            "Непрозрачность чата и правой панели",
        )
    } else {
        l.t(
            "Interface opacity",
            "界面不透明度",
            "Непрозрачность интерфейса",
        )
    };
    let material = if content {
        l.t(
            "Chat & right panel material",
            "聊天区与右侧栏材质",
            "Материал чата и правой панели",
        )
    } else {
        l.t("Pane material", "面板材质", "Материал панелей")
    };
    let blur = if content {
        l.t(
            "Chat & right panel blur",
            "聊天区与右侧栏模糊",
            "Размытие чата и правой панели",
        )
    } else {
        l.t("Pane blur", "面板模糊", "Размытие панелей")
    };
    ui.add(
        egui::Slider::new(&mut layer.ui_opacity, 0.15..=1.)
            .fixed_decimals(2)
            .text(opacity),
    );
    select(
        ui,
        material,
        &mut layer.material,
        &[
            ("frosted", l.t("Frosted", "磨砂", "Матовое стекло")),
            ("glass", l.t("Liquid glass", "液态玻璃", "Жидкое стекло")),
            (
                "clear",
                l.t(
                    "Clear (tint only)",
                    "通透（仅着色）",
                    "Прозрачно (только оттенок)",
                ),
            ),
        ],
    );
    ui.add(
        egui::Slider::new(&mut layer.pane_blur, 0..=40)
            .suffix(" px")
            .text(blur),
    );
}
fn edit(ui: &mut Ui, l: Lang, p: &mut Picture) {
    ui.add(
        egui::Slider::new(&mut p.opacity, 0.05..=1.)
            .fixed_decimals(2)
            .text(l.t("Image strength", "图片强度", "Яркость картинки")),
    );
    ui.add(
        egui::Slider::new(&mut p.blur, 0..=24)
            .suffix(" px")
            .text(l.t("Image blur", "图片模糊", "Размытие картинки")),
    );
    ui.add(
        egui::Slider::new(&mut p.brightness, 0.4..=1.3)
            .fixed_decimals(2)
            .text(l.t("Image brightness", "图片亮度", "Яркость картинки")),
    );
    ui.add(
        egui::Slider::new(&mut p.saturation, 0.0..=1.6)
            .fixed_decimals(2)
            .text(l.t("Image saturation", "图片饱和度", "Насыщенность картинки")),
    );
    ui.checkbox(&mut p.vignette, l.t("Vignette", "暗角", "Виньетка"));
    ui.checkbox(
        &mut p.full_cover,
        l.t(
            "Show through the whole interface",
            "透出整个界面",
            "Показывать сквозь весь интерфейс",
        ),
    );
    layer(ui, l, &mut p.layer, false);
    let mut separate = p.content.is_some();
    if ui
        .checkbox(
            &mut separate,
            l.t(
                "Tune chat and right panel separately",
                "单独调整聊天区和右侧栏",
                "Настраивать чат и правую панель отдельно",
            ),
        )
        .changed()
    {
        p.content = separate.then(|| p.layer.clone());
    }
    if let Some(c) = &mut p.content {
        ui.push_id("content-layer", |ui| layer(ui, l, c, true));
    }
    select(
        ui,
        l.t("Fit", "适配方式", "Масштабирование"),
        &mut p.fit,
        &[
            ("cover", l.t("Fill", "填充", "Заполнить")),
            ("contain", l.t("Fit", "适应", "Вписать")),
            ("tile", l.t("Tile", "平铺", "Плиткой")),
            ("center", l.t("Center", "居中", "По центру")),
        ],
    );
    if p.fit == "cover" {
        select(
            ui,
            l.t("Position", "位置", "Позиция"),
            &mut p.position,
            &[
                ("center", l.t("Center", "居中", "По центру")),
                ("top", l.t("Top", "顶部", "Сверху")),
                ("bottom", l.t("Bottom", "底部", "Снизу")),
            ],
        );
    }
}
pub(crate) fn settings(
    ui: &mut Ui,
    l: Lang,
    bg: &mut Settings,
    dir: &Path,
    status: &mut String,
    assets: &mut Assets,
    thumbs: &mut Thumbnails,
) {
    thumbs.update(ui.ctx(), dir, bg);
    egui::CollapsingHeader::new(l.t("Background", "背景图", "Фон"))
        .default_open(true)
        .show(ui, |ui| {
            ui.checkbox(
                &mut bg.shared,
                l.t(
                    "Same image in light and dark",
                    "浅色和深色使用同一张",
                    "Одна картинка для светлого и тёмного",
                ),
            );
            for dark in [false, true] {
                if dark && bg.shared {
                    break;
                }
                let slot = if dark { &mut bg.dark } else { &mut bg.light };
                ui.push_id(dark, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if !bg.shared {
                            ui.label(if dark {
                                l.t("Dark mode image", "深色模式图片", "Картинка тёмного режима")
                            } else {
                                l.t(
                                    "Light mode image",
                                    "浅色模式图片",
                                    "Картинка светлого режима",
                                )
                            });
                        }
                        if let Some(texture) =
                            slot.as_ref().and_then(|p| thumbs.textures.get(&p.file))
                        {
                            ui.image((texture.id(), egui::vec2(80., 48.)));
                        }
                        let label = if slot.is_some() {
                            l.t("Replace…", "更换…", "Заменить…")
                        } else {
                            l.t("Choose image…", "选择图片…", "Выбрать картинку…")
                        };
                        if ui.button(label).clicked()
                            && let Some(path) = pick(ui)
                        {
                            let dir = dir.join("backgrounds");
                            let result = fs::create_dir_all(&dir)
                                .map_err(anyhow::Error::from)
                                .and_then(|_| assets.open(&dir, None))
                                .and_then(|_| import(&dir, &path));
                            match result {
                                Ok(file) => {
                                    if let Some(p) = slot {
                                        p.file = file
                                    } else {
                                        *slot = Some(Picture::new(file, &Value::Null))
                                    }
                                    status.clear();
                                }
                                Err(e) => *status = e.to_string(),
                            }
                        }
                        if slot.is_some() && ui.button(l.t("Remove", "移除", "Убрать")).clicked()
                        {
                            *slot = None;
                        }
                    });
                    if let Some(p) = slot {
                        edit(ui, l, p);
                    }
                });
            }
        });
}
