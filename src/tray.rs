//! System tray icon (Windows): lets Clipr keep running in the background with the window closed.

use crossbeam_channel::Sender;
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum TrayCmd {
    Show,
    SaveReplay,
    ToggleReplay,
    ToggleRecord,
    Quit,
}

/// Clipr's logo as RGBA pixels: a red rounded square with a white "record" dot.
/// Used for the tray icon and the window/taskbar icon.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let (red, white) = ([255u8, 79, 69], [255u8, 255, 255]);
    let radius = s * 0.24;
    let dot = s * 0.2;
    let c = s / 2.0;
    let mut px = vec![0u8; (size * size * 4) as usize];
    // 4x4 supersampling for smooth edges
    for y in 0..size {
        for x in 0..size {
            let (mut cover, mut dot_cover) = (0.0f32, 0.0f32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = x as f32 + (sx as f32 + 0.5) / 4.0;
                    let fy = y as f32 + (sy as f32 + 0.5) / 4.0;
                    // rounded square = distance to the inner rectangle <= radius
                    let qx = (fx - c).abs() - (c - radius);
                    let qy = (fy - c).abs() - (c - radius);
                    let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0);
                    if d <= radius {
                        cover += 1.0 / 16.0;
                        if ((fx - c).powi(2) + (fy - c).powi(2)).sqrt() <= dot {
                            dot_cover += 1.0 / 16.0;
                        }
                    }
                }
            }
            let i = ((y * size + x) * 4) as usize;
            let t = if cover > 0.0 { dot_cover / cover } else { 0.0 };
            for k in 0..3 {
                px[i + k] = (red[k] as f32 * (1.0 - t) + white[k] as f32 * t).round() as u8;
            }
            px[i + 3] = (cover * 255.0).round() as u8;
        }
    }
    px
}

pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: icon_rgba(64), width: 64, height: 64 }
}

#[cfg(windows)]
pub use imp::Tray;

#[cfg(windows)]
mod imp {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        save: MenuItem,
        replay: MenuItem,
        record: MenuItem,
        last: Option<(bool, bool, u32)>,
    }

    impl Tray {
        /// Must be called on the UI thread (it owns a hidden window for tray messages).
        pub fn new(tx: Sender<TrayCmd>, ctx: egui::Context) -> Option<Self> {
            let open = MenuItem::new("Open Clipr", true, None);
            let save = MenuItem::new("Save replay", false, None);
            let replay = MenuItem::new("Start replay buffer", true, None);
            let record = MenuItem::new("Start recording", true, None);
            let quit = MenuItem::new("Quit Clipr", true, None);
            let menu = Menu::new();
            menu.append_items(&[
                &open,
                &PredefinedMenuItem::separator(),
                &save,
                &replay,
                &record,
                &PredefinedMenuItem::separator(),
                &quit,
            ])
            .ok()?;

            let ids = [
                (open.id().clone(), TrayCmd::Show),
                (save.id().clone(), TrayCmd::SaveReplay),
                (replay.id().clone(), TrayCmd::ToggleReplay),
                (record.id().clone(), TrayCmd::ToggleRecord),
                (quit.id().clone(), TrayCmd::Quit),
            ];
            {
                let (tx, ctx) = (tx.clone(), ctx.clone());
                MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                    if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == e.id) {
                        let _ = tx.send(*cmd);
                        ctx.request_repaint();
                    }
                })));
            }
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                let show = match e {
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => true,
                    TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => true,
                    _ => false,
                };
                if show {
                    let _ = tx.send(TrayCmd::Show);
                    ctx.request_repaint();
                }
            }));

            let icon = Icon::from_rgba(icon_rgba(32), 32, 32).ok()?;
            let icon = TrayIconBuilder::new()
                .with_icon(icon)
                .with_tooltip("Clipr")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .build()
                .ok()?;
            Some(Self { icon, save, replay, record, last: None })
        }

        /// Keep the menu labels and tooltip in sync with what's running.
        pub fn update(&mut self, replay_on: bool, recording: bool, replay_secs: u32) {
            let now = (replay_on, recording, replay_secs);
            if self.last == Some(now) {
                return;
            }
            self.last = Some(now);
            self.save.set_text(format!("Save last {replay_secs} s"));
            self.save.set_enabled(replay_on);
            self.replay.set_text(if replay_on { "Stop replay buffer" } else { "Start replay buffer" });
            self.record.set_text(if recording { "Stop recording" } else { "Start recording" });
            let tip = match (replay_on, recording) {
                (_, true) => "Clipr — recording".to_string(),
                (true, false) => format!("Clipr — replay buffer on ({replay_secs} s)"),
                _ => "Clipr — idle".to_string(),
            };
            let _ = self.icon.set_tooltip(Some(tip));
        }
    }
}

/// No tray outside Windows; the window just behaves normally.
#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn new(_tx: Sender<TrayCmd>, _ctx: egui::Context) -> Option<Self> {
        None
    }
    pub fn update(&mut self, _replay_on: bool, _recording: bool, _replay_secs: u32) {}
}

#[cfg(test)]
mod tests {
    /// Writes the logo at the sizes Windows uses for the exe icon (assets/icon-*.png).
    #[test]
    #[ignore]
    fn export_icon_pngs() {
        std::fs::create_dir_all("assets").unwrap();
        for size in [16u32, 24, 32, 48, 64, 128, 256] {
            let img = image::RgbaImage::from_raw(size, size, super::icon_rgba(size)).unwrap();
            img.save(format!("assets/icon-{size}.png")).unwrap();
        }
    }
}
