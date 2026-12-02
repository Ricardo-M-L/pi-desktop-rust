#[cfg(all(target_os = "android", feature = "ui"))]
mod android;
#[cfg(feature = "ui")]
mod appearance;
mod connection;
#[cfg(feature = "ui")]
mod inbox_search;
#[cfg(feature = "ui")]
mod markdown;
#[cfg(feature = "ui")]
mod model_picker;
#[cfg(feature = "ui")]
mod navigation;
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
