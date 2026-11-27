#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod compile;
mod completion;
mod config;
mod doc;
mod editor;
mod highlight;
mod outline;
mod pdf;
mod project;
mod spell;
mod symbols;
mod synctex;
mod templates;
mod theme;
mod update;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Folio")
            .with_inner_size([1400.0, 860.0])
            .with_min_inner_size([720.0, 420.0])
            .with_drag_and_drop(true),
        persist_window: true,
        ..Default::default()
    };
    eframe::run_native("Folio", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
