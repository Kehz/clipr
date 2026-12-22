// Hide the console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod config;
mod editor;
mod ffmpeg;
mod hover_preview;
mod logfile;
mod popup;
mod preview_audio;
mod preview_video;
mod recorder;
mod theme;
mod thumbs;
mod tray;
mod updater;
mod winutil;

fn main() -> eframe::Result {
    if winutil::hand_over_from_old_name() {
        return Ok(());
    }
    // Reopened after a crash: let the crashed copy close first.
    winutil::wait_for_crashed_copy();
    // Only one Kept at a time: a second launch just brings the running one to the front.
    if !winutil::claim_single_instance() {
        return Ok(());
    }
    logfile::install_panic_hook();
    logfile::write(&format!("Kept {} starting", updater::current_version()), false);
    // `--tray` = started at Windows sign-in: run in the background with no window.
    let start_hidden = std::env::args().any(|a| a == "--tray");
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Kept")
            .with_inner_size([1100.0, 780.0])
            .with_min_inner_size([760.0, 560.0])
            .with_icon(std::sync::Arc::new(tray::window_icon())),
        ..Default::default()
    };
    eframe::run_native("Kept", options, Box::new(|cc| Ok(Box::new(app::ClipApp::new(cc, start_hidden)))))
}
