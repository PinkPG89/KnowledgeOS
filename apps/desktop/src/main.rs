#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod attachments;
#[cfg(test)]
mod axum_integration;
mod drafts;
mod platform;
mod workspace;

use eframe::egui;

fn main() -> eframe::Result {
    let demo = std::env::args_os().any(|arg| arg == "--demo");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 740.0])
            .with_min_inner_size([700.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "KnowledgeOS",
        options,
        Box::new(move |context| Ok(Box::new(app::App::new(&context.egui_ctx, demo)?))),
    )
}
