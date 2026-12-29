#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod api;
mod app;
mod attachments;
#[cfg(test)]
mod axum_integration;
mod drafts;
mod launch_log;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThemeMode {
    Dark,
    Light,
}

fn parse_cli_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> (LaunchOption, [f32; 2], ThemeMode) {
    let mut iter = args.into_iter().skip(1);
    let mut launch = LaunchOption::Picker;
    let mut window_size = [1160.0_f32, 740.0_f32];
    let mut theme = ThemeMode::Dark;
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
        } else if arg == "--theme"
            && let Some(raw) = iter.next().and_then(|v| v.into_string().ok())
        {
            theme = match raw.trim().to_ascii_lowercase().as_str() {
                "light" => ThemeMode::Light,
                _ => ThemeMode::Dark,
            };
        }
    }
    (launch, window_size, theme)
}

fn main() -> eframe::Result {
    launch_log::init();
    let (launch, window_size, theme) = parse_cli_args(std::env::args_os());
    let mode = match &launch {
        LaunchOption::Picker => "picker",
        LaunchOption::Demo => "demo",
        LaunchOption::LocalVault(_) => "local",
    };
    launch_log::record(format_args!("starting mode={mode} renderer=wgpu"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([700.0, 520.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "KnowledgeOS",
        options,
        Box::new(move |context| {
            launch_log::record(format_args!("graphics initialized"));
            let app = app::App::new_with_theme(&context.egui_ctx, launch, theme)?;
            launch_log::record(format_args!("app initialized"));
            Ok(Box::new(app))
        }),
    );
    match &result {
        Ok(()) => launch_log::record(format_args!("closed")),
        Err(eframe::Error::AppCreation(_)) => {
            launch_log::record(format_args!("app creation failed"))
        }
        Err(error) => launch_log::record(format_args!("window error: {error}")),
    }
    result
}
