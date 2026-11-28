use super::{Browser, Lang, Ui};
use crate::browser::{CloseTabs, Tab};
use eframe::egui::{self, Response};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Duplicate,
    Pin,
    Sleep,
    Close,
    CloseOthers,
    CloseRight,
}

pub(super) fn item(ui: &mut Ui, text: &str, _qa_label: &str, enabled: bool) -> bool {
    let r = ui.add_enabled(enabled, egui::Button::new(text));
    #[cfg(feature = "qa-input")]
    crate::qa_input::target(ui.ctx(), _qa_label, r.rect.center());
    if r.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

pub(super) fn show(response: Response, l: Lang, tab: &Tab, active: bool) -> Option<Action> {
    let mut selected = None;
    response.on_hover_text(&tab.url).context_menu(|ui| {
        let choices = [
            (
                Action::Duplicate,
                l.t("Duplicate tab", "复制标签页", "Дублировать вкладку"),
                "Duplicate browser tab",
            ),
            (
                Action::Pin,
                if tab.pinned {
                    l.t("Unpin tab", "取消固定", "Открепить вкладку")
                } else {
                    l.t("Pin tab", "固定标签页", "Закрепить вкладку")
                },
                "Pin or unpin browser tab",
            ),
        ];
        for (action, text, label) in choices {
            if item(ui, text, label, true) {
                selected = Some(action);
            }
        }
        if !active && !tab.sleeping {
            let text = if tab.sleep_pending {
                l.t(
                    "Sleeping after download",
                    "下载完成后休眠",
                    "Уснёт после загрузки",
                )
            } else {
                l.t(
                    "Sleep tab (free memory)",
                    "立即休眠（释放内存）",
                    "Усыпить вкладку (освободить память)",
                )
            };
            if item(ui, text, "Sleep browser tab", !tab.sleep_pending) {
                selected = Some(Action::Sleep);
            }
        }
        ui.separator();
        for (action, text, label) in [
            (
                Action::CloseOthers,
                l.t(
                    "Close other tabs",
                    "关闭其他标签页",
                    "Закрыть остальные вкладки",
                ),
                "Close other browser tabs",
            ),
            (
                Action::CloseRight,
                l.t(
                    "Close tabs to the right",
                    "关闭右侧标签页",
                    "Закрыть вкладки справа",
                ),
                "Close browser tabs to the right",
            ),
            (
                Action::Close,
                l.t("Close tab", "关闭标签页", "Закрыть вкладку"),
                "Close this browser tab",
            ),
        ] {
            if item(ui, text, label, true) {
                selected = Some(action);
            }
        }
    });
    selected
}

impl Browser {
    pub(super) fn tab_action(&mut self, id: u64, action: Action) {
        match action {
            Action::Duplicate => {
                if let Err(error) = self.duplicate_tab(id) {
                    self.error = error.to_string();
                }
            }
            Action::Pin => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.pinned = !tab.pinned;
                }
            }
            Action::Sleep => self.sleep_tab(id),
            Action::Close => self.close(id),
            Action::CloseOthers => self.close_siblings(id, CloseTabs::Others),
            Action::CloseRight => self.close_siblings(id, CloseTabs::ToRight),
        }
    }
}
