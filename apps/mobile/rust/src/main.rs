fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([440., 760.]),
        ..Default::default()
    };
    eframe::run_native(
        "Pi Mobile",
        options,
        Box::new(|cc| Ok(Box::new(pi_mobile_native::Companion::new(&cc.egui_ctx)?))),
    )
}
