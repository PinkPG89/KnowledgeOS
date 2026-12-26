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

fn parse_cli_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> (LaunchOption, [f32; 2]) {
    let mut iter = args.into_iter().skip(1);
    let mut launch = LaunchOption::Picker;
    let mut window_size = [1160.0_f32, 740.0_f32];
    while let Some(arg) = iter.next() {
        if arg == "--demo" {
            launch = LaunchOption::Demo;
        } else if arg == "--vault"
            && let Some(path) = iter.next()
            && !path.is_empty()
        {
            launch = LaunchOption::LocalVault(PathBuf::from(path));
        } else if arg == "--window-size"
            && let Some(raw) = iter.next().and_then(|v| v.into_string().ok())
            && let Some((w_str, h_str)) = raw.split_once('x')
            && let (Ok(w), Ok(h)) = (w_str.parse::<f32>(), h_str.parse::<f32>())
        {
            window_size = [w.max(700.0), h.max(520.0)];
        }
    }
    (launch, window_size)
}

fn main() -> eframe::Result {
    let (launch, window_size) = parse_cli_args(std::env::args_os());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([700.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "KnowledgeOS",
        options,
        Box::new(move |context| Ok(Box::new(app::App::new(&context.egui_ctx, launch)?))),
    )
}
