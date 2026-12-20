#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod attachments;
#[cfg(test)]
mod axum_integration;
mod drafts;
mod local_core;
mod platform;
mod sync;
mod workspace;

use std::path::PathBuf;

use eframe::egui;

pub(crate) enum LaunchOption {
    Picker,
    Demo,
    LocalVault(PathBuf),
}

fn parse_launch_option(args: impl IntoIterator<Item = std::ffi::OsString>) -> LaunchOption {
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        if arg == "--demo" {
            return LaunchOption::Demo;
        }
        if arg == "--vault"
            && let Some(path) = iter.next()
            && !path.is_empty()
        {
            return LaunchOption::LocalVault(PathBuf::from(path));
        }
    }
    LaunchOption::Picker
}

fn main() -> eframe::Result {
    let launch = parse_launch_option(std::env::args_os());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 740.0])
            .with_min_inner_size([700.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "KnowledgeOS",
        options,
        Box::new(move |context| Ok(Box::new(app::App::new(&context.egui_ctx, launch)?))),
    )
}
