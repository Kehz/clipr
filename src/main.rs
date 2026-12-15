// Hide the console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod audio;
mod config;
mod editor;
mod ffmpeg;
mod preview_audio;
mod preview_video;
mod recorder;
mod thumbs;
mod winutil;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Clipr")
            .with_inner_size([1100.0, 780.0])
            .with_min_inner_size([760.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("Clipr", options, Box::new(|cc| Ok(Box::new(app::ClipApp::new(cc)))))
}
