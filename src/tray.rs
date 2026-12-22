//! System tray icon (Windows): lets Kept keep running in the background with the window closed.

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

/// Kept's logo in its own colours, for the tray icon and the window/taskbar icon.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    logo_rgba(size, crate::theme::LOGO.0, crate::theme::LOGO.1)
}

/// The logo as RGBA pixels: a rounded square with a K whose stem is a bookmark ribbon.
/// Drawn on a 100 x 100 grid, so it is the same shape at every size.
pub fn logo_rgba(size: u32, tile: egui::Color32, mark: egui::Color32) -> Vec<u8> {
    const TILE_RADIUS: f32 = 26.0;
    /// The ribbon, drawn in by its corner radius.
    const RIBBON: [(f32, f32); 5] = [(18.2, 16.2), (37.0, 16.2), (37.0, 82.4), (27.6, 73.0), (18.2, 82.4)];
    const RIBBON_RADIUS: f32 = 2.6;
    /// The K's two arms: thick lines with round ends.
    const ARMS: [(f32, f32); 3] = [(76.6, 22.6), (49.6, 49.6), (76.6, 78.6)];
    const ARM_RADIUS: f32 = 7.75;

    let to_line = |x: f32, y: f32, a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (x - a.0 - t * dx).hypot(y - a.1 - t * dy)
    };
    let in_tile = |x: f32, y: f32| {
        let q = |v: f32| ((v - 50.0).abs() - (50.0 - TILE_RADIUS)).max(0.0);
        q(x).hypot(q(y)) <= TILE_RADIUS
    };
    let in_mark = |x: f32, y: f32| {
        if ARMS.windows(2).any(|l| to_line(x, y, l[0], l[1]) <= ARM_RADIUS) {
            return true;
        }
        let mut inside = false;
        for (i, &a) in RIBBON.iter().enumerate() {
            let b = RIBBON[(i + 1) % RIBBON.len()];
            if to_line(x, y, a, b) <= RIBBON_RADIUS {
                return true;
            }
            if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0) {
                inside = !inside;
            }
        }
        inside
    };

    const N: u32 = 6; // samples per pixel each way, for smooth edges
    let step = 100.0 / (size * N) as f32;
    let mut px = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut tiles, mut marks) = (0u32, 0u32);
            for s in 0..N * N {
                let (gx, gy) = (((x * N + s % N) as f32 + 0.5) * step, ((y * N + s / N) as f32 + 0.5) * step);
                if in_tile(gx, gy) {
                    tiles += 1;
                    marks += in_mark(gx, gy) as u32;
                }
            }
            let t = marks as f32 / tiles.max(1) as f32;
            for (a, b) in [(tile.r(), mark.r()), (tile.g(), mark.g()), (tile.b(), mark.b())] {
                px.push((a as f32 * (1.0 - t) + b as f32 * t).round() as u8);
            }
            px.push((tiles * 255 / (N * N)) as u8);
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
            let open = MenuItem::new("Open Kept", true, None);
            let save = MenuItem::new("Save replay", false, None);
            let replay = MenuItem::new("Turn on replay", true, None);
            let record = MenuItem::new("Start recording", true, None);
            let quit = MenuItem::new("Quit Kept", true, None);
            let menu = Menu::new();
            menu.append_items(&[&open, &PredefinedMenuItem::separator(), &save, &replay, &record, &PredefinedMenuItem::separator(), &quit])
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
                let show = matches!(
                    e,
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                        | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                );
                if show {
                    let _ = tx.send(TrayCmd::Show);
                    ctx.request_repaint();
                }
            }));

            let icon = Icon::from_rgba(icon_rgba(32), 32, 32).ok()?;
            let icon = TrayIconBuilder::new()
                .with_icon(icon)
                .with_tooltip("Kept")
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
            self.save.set_text(format!("Save last {}", crate::app::fmt_len(replay_secs)));
            self.save.set_enabled(replay_on);
            self.replay.set_text(if replay_on { "Turn off replay" } else { "Turn on replay" });
            self.record.set_text(if recording { "Stop recording" } else { "Start recording" });
            let tip = match (replay_on, recording) {
                (_, true) => "Kept — recording".to_string(),
                (true, false) => format!("Kept — replay on ({})", crate::app::fmt_len(replay_secs)),
                _ => "Kept — idle".to_string(),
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
