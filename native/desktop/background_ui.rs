use super::*;
use crate::app::Lang;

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
            "聊天与右侧面板不透明度",
            "Непрозрачность чата и панели",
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
            "聊天与右侧面板材质",
            "Материал чата и панели",
        )
    } else {
        l.t("Pane material", "面板材质", "Материал панели")
    };
    let blur = if content {
        l.t(
            "Chat & right panel blur",
            "聊天与右侧面板模糊度",
            "Размытие чата и панели",
        )
    } else {
        l.t("Pane blur", "面板模糊度", "Размытие панели")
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
            ("frosted", l.t("Frosted", "磨砂", "Матовое")),
            ("glass", l.t("Liquid glass", "液态玻璃", "Жидкое стекло")),
            ("clear", l.t("Clear", "透明", "Прозрачное")),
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
            .text(l.t("Image strength", "图片强度", "Интенсивность изображения")),
    );
    ui.add(
        egui::Slider::new(&mut p.blur, 0..=24)
            .suffix(" px")
            .text(l.t("Image blur", "图片模糊度", "Размытие изображения")),
    );
    ui.add(
        egui::Slider::new(&mut p.brightness, 0.4..=1.3)
            .fixed_decimals(2)
            .text(l.t("Image brightness", "图片亮度", "Яркость изображения")),
    );
    ui.add(
        egui::Slider::new(&mut p.saturation, 0.0..=1.6)
            .fixed_decimals(2)
            .text(l.t("Image saturation", "图片饱和度", "Насыщенность изображения")),
    );
    ui.checkbox(&mut p.vignette, l.t("Vignette", "暗角", "Виньетка"));
    ui.checkbox(
        &mut p.full_cover,
        l.t(
            "Show through the whole interface",
            "透过整个界面显示",
            "Показывать под всем интерфейсом",
        ),
    );
    layer(ui, l, &mut p.layer, false);
    let mut separate = p.content.is_some();
    if ui
        .checkbox(
            &mut separate,
            l.t(
                "Tune chat and right panel separately",
                "单独调整聊天与右侧面板",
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
        l.t("Image fit", "图片适应方式", "Масштабирование"),
        &mut p.fit,
        &[
            ("cover", l.t("Cover", "铺满", "Заполнить")),
            ("contain", l.t("Contain", "适应", "Вписать")),
            ("tile", l.t("Tile", "平铺", "Замостить")),
            ("center", l.t("Center", "居中", "По центру")),
        ],
    );
    if p.fit == "cover" {
        select(
            ui,
            l.t("Position", "位置", "Положение"),
            &mut p.position,
            &[
                ("center", l.t("Center", "居中", "По центру")),
                ("top", l.t("Top", "顶部", "Сверху")),
                ("bottom", l.t("Bottom", "底部", "Снизу")),
            ],
        );
    }
}
pub(crate) fn settings(ui: &mut Ui, l: Lang, bg: &mut Settings, dir: &Path, status: &mut String) {
    egui::CollapsingHeader::new(l.t("Background image", "背景图片", "Фоновое изображение"))
        .default_open(true)
        .show(ui, |ui| {
            ui.checkbox(
                &mut bg.shared,
                l.t(
                    "Use the same image for light and dark",
                    "浅色和深色主题使用同一张图片",
                    "Общее изображение для светлой и тёмной темы",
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
                                l.t("Dark image", "深色背景", "Тёмный фон")
                            } else {
                                l.t("Light image", "浅色背景", "Светлый фон")
                            });
                        }
                        let label = if slot.is_some() {
                            l.t("Replace image…", "更换图片…", "Заменить изображение…")
                        } else {
                            l.t("Choose image…", "选择图片…", "Выбрать изображение…")
                        };
                        if ui.button(label).clicked()
                            && let Some(path) = pick(ui)
                        {
                            match import(&dir.join("backgrounds"), &path) {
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
                        if slot.is_some() && ui.button(l.t("Remove", "移除", "Удалить")).clicked()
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
