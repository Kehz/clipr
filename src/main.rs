// Hide the console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod config;
mod editor;
mod ffmpeg;
mod logfile;
mod preview_audio;
mod preview_video;
mod recorder;
mod theme;
mod thumbs;
mod tray;
mod updater;
mod winutil;

fn main() -> eframe::Result {
    // Reopened after a crash: let the crashed copy close first.
    winutil::wait_for_crashed_copy();
    // Only one Clipr at a time: a second launch just brings the running one to the front.
    if !winutil::claim_single_instance() {
        return Ok(());
    }
    logfile::install_panic_hook();
    logfile::write(&format!("Clipr {} starting", updater::current_version()), false);
    // `--tray` = started at Windows sign-in: run in the background with no window.
    let start_hidden = std::env::args().any(|a| a == "--tray");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Clipr")
            .with_inner_size([1100.0, 780.0])
            .with_min_inner_size([760.0, 560.0])
            .with_icon(std::sync::Arc::new(tray::window_icon())),
        ..Default::default()
    };
    eframe::run_native("Clipr", options, Box::new(|cc| Ok(Box::new(app::ClipApp::new(cc, start_hidden)))))
}
