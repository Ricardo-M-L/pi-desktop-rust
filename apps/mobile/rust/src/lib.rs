#[cfg(all(target_os = "android", feature = "ui"))]
mod android;
mod connection;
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
        Box::new(move |_| Ok(Box::new(Companion::on_android(app)?))),
    ) {
        eprintln!("Pi Mobile startup failed: {error}");
    }
}
