#[cfg(all(target_os = "android", feature = "ui"))]
mod android;
#[cfg(feature = "ui")]
mod appearance;
mod connection;
#[cfg(all(feature = "ui", any(test, target_os = "android")))]
mod scanner;
#[cfg(feature = "ui")]
mod inbox_search;
#[cfg(feature = "ui")]
mod markdown;
#[cfg(feature = "ui")]
#[allow(unexpected_cfgs)] // The shared renderers expose QA targets in the desktop build.
#[path = "../../../../native/desktop/canvas/blocks.rs"]
mod pi_ui_blocks;
#[cfg(feature = "ui")]
mod pi_table_export {
    use eframe::egui::Ui;
    pub(crate) const LABEL: &str = "Copy CSV";
    pub(crate) fn write(ui: &mut Ui, _: &str, csv: impl FnOnce() -> String) {
        ui.ctx()
            .copy_text(csv().trim_start_matches('\u{feff}').to_owned());
    }
}
#[cfg(feature = "ui")]
mod model_picker;
#[cfg(feature = "ui")]
mod navigation;
#[cfg(feature = "ui")]
#[allow(unexpected_cfgs)]
#[path = "../../../../native/shared/image_review.rs"]
mod image_review;
#[cfg(feature = "ui")]
#[path = "../../../../native/shared/questionnaire.rs"]
mod questionnaire;
#[cfg(feature = "ui")]
mod questions;
#[cfg(feature = "ui")]
mod queue;
#[cfg(feature = "ui")]
mod reader;
#[cfg(feature = "ui")]
mod rename;
#[cfg(feature = "ui")]
mod review;
#[cfg(feature = "ui")]
mod slash;
#[cfg(feature = "ui")]
mod tools_panel;
#[cfg(feature = "ui")]
mod workspace_files;
pub use connection::{Connection, PairOffer, SavedHost};

#[cfg(feature = "ui")]
mod timeline;
#[cfg(feature = "ui")]
mod ui;
#[cfg(feature = "ui")]
pub use ui::Companion;

#[cfg(all(target_os = "android", feature = "ui"))]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    let options = eframe::NativeOptions {
        android_app: Some(app.clone()),
        ..Default::default()
    };
    if let Err(error) = eframe::run_native(
        "Pi Mobile",
        options,
        Box::new(move |cc| Ok(Box::new(Companion::on_android(app, &cc.egui_ctx)?))),
    ) {
        eprintln!("Pi Mobile startup failed: {error}");
    }
}
