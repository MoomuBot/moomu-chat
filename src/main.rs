// Never open a console window on Windows.
#![windows_subsystem = "windows"]

mod app;
mod backend;
mod chat;
mod emotes;
mod eventsub;
mod icons;
mod images;
mod irc;
mod kick;
mod lines;
mod links;
mod live;
mod oauth;
mod platform;
mod secrets;
mod settings;
mod theme;
mod twitch;
mod ui_events;
mod youtube;

use eframe::egui;

fn main() -> eframe::Result {
    let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(rt) => rt,
        Err(e) => return Err(eframe::Error::AppCreation(Box::new(e))),
    };
    let handle = rt.handle().clone();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Sylva Chat")
        .with_app_id("app.sylva.chat")
        .with_inner_size([420.0, 820.0])
        .with_min_inner_size([300.0, 640.0])
        .with_decorations(false);
    if let Ok(icon) = image::load_from_memory(include_bytes!("../icons/128x128.png")) {
        let icon = icon.to_rgba8();
        let (w, h) = icon.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: icon.into_raw(), width: w, height: h });
    }
    let options = eframe::NativeOptions {
        viewport,
        // Only redraw when something changes: idle chat costs nothing.
        run_and_return: false,
        ..Default::default()
    };
    let result = eframe::run_native("Sylva Chat", options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, handle)))));
    drop(rt);
    result
}
