use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureTarget {
    /// Desktop Duplication (DXGI) via FFmpeg's `ddagrab`. Fast, GPU based, captures one monitor.
    Monitor,
    /// GDI capture of a single window by its title (`gdigrab`).
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioLayout {
    /// One track: system + mic mixed.
    Mixed,
    /// Track 1 = mix (so normal players still play everything), track 2 = system, track 3 = mic.
    Separate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Empty = look next to the exe, then on PATH.
    pub ffmpeg_dir: String,
    pub output_dir: PathBuf,

    pub target: CaptureTarget,
    pub monitor_index: u32,
    pub window_title: String,
    pub fps: u32,
    /// 0 = native resolution, otherwise output height (keeps aspect).
    pub output_height: u32,
    pub draw_mouse: bool,

    /// Video format to record in.
    pub codec: crate::ffmpeg::Codec,
    /// Empty = best encoder for `codec`. Set in Advanced to force one.
    pub encoder: String,
    /// Quality (CRF/CQ/QP style number, lower = better). 18-28 is sensible.
    pub quality: u32,

    pub record_system_audio: bool,
    /// Empty = default output device.
    pub system_device: String,
    pub record_mic: bool,
    /// Empty = default input device.
    pub mic_device: String,
    pub audio_layout: AudioLayout,
    pub audio_bitrate_k: u32,
    /// Percent. 100 = unchanged.
    pub system_volume: u32,
    /// Percent. 100 = unchanged (up to 400 to boost quiet mics).
    pub mic_volume: u32,
    /// RNNoise noise suppression on the microphone.
    pub mic_noise_suppression: bool,

    pub replay_seconds: u32,
    pub start_replay_on_launch: bool,
    /// Closing the window hides Kept to the system tray instead of quitting.
    pub close_to_tray: bool,
    /// The "Kept keeps running in the tray" explanation has been shown.
    pub tray_tip_shown: bool,
    /// Look for a newer release on GitHub at startup (and twice a day while running).
    pub check_updates: bool,
    /// Capture whichever monitor a fullscreen game is on (instead of `monitor_index`).
    pub auto_monitor: bool,
    /// Start clip file names with the game's name instead of "Replay"/"Recording".
    pub name_clips_after_game: bool,
    /// Show a small pop-up over the game when a clip is saved, or couldn't be.
    pub game_popup: bool,
    /// Clips from before game folders existed (or `Desktop`) have been moved into them.
    pub clips_in_folders: bool,
    /// The editor's "Delete the original after" checkbox, as it was last left.
    pub delete_original: bool,
    /// The editor's "Copy to clipboard" checkbox, as it was last left.
    pub copy_export: bool,
    /// Colours of the app.
    pub theme: crate::theme::Theme,

    pub hotkey_save_replay: String,
    pub hotkey_toggle_record: String,
    pub hotkey_toggle_replay: String,
}

/// Kept's folder inside `base`. The app was called Clipr up to 0.9: a folder from back then stays
/// in use, so settings, logs and clips are where they were.
pub fn own_folder(base: &Path, name: &str, old_name: &str) -> PathBuf {
    let old = base.join(old_name);
    if old.is_dir() { old } else { base.join(name) }
}

/// Subfolder of the clips folder that editor exports go to.
pub const EDITED_DIR: &str = "Edited";
/// Folder for clips with no game, named like their filter on the Clips tab.
pub const DESKTOP_DIR: &str = "Desktop";

/// The folder for a game's clips inside `base` (the clips folder, or `Edited` in it). Clips with
/// no game go in `Desktop`.
pub fn game_folder(base: &Path, game: Option<&str>) -> PathBuf {
    let name = crate::winutil::file_safe_name(game.unwrap_or_default());
    if name.is_empty() {
        return base.join(DESKTOP_DIR);
    }
    // Windows refuses these as folder names, with or without an extension ("CON", "nul.x")
    let first = name.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = |p: &str| first.strip_prefix(p).is_some_and(|n| n.len() == 1 && n != "0" && n.as_bytes()[0].is_ascii_digit());
    let reserved = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT");
    if reserved || name.eq_ignore_ascii_case(EDITED_DIR) { base.join(format!("Game {name}")) } else { base.join(name) }
}

/// `game_folder`, created if needed. Falls back to `base` when it can't be, so a clip is never
/// lost over its folder.
pub fn make_game_folder(base: &Path, game: Option<&str>) -> PathBuf {
    let dir = game_folder(base, game);
    match std::fs::create_dir_all(&dir) {
        Ok(()) => dir,
        Err(e) => {
            crate::logfile::write(&format!("Couldn't create {}: {e}", dir.display()), true);
            base.to_path_buf()
        }
    }
}

/// The folders directly inside `dir`.
pub fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

impl Default for Config {
    fn default() -> Self {
        let output_dir = own_folder(&dirs::video_dir().unwrap_or_else(|| PathBuf::from(".")), "Kept", "Clipr");
        Self {
            ffmpeg_dir: String::new(),
            output_dir,
            target: CaptureTarget::Monitor,
            monitor_index: 0,
            window_title: String::new(),
            fps: 60,
            output_height: 0,
            draw_mouse: true,
            codec: crate::ffmpeg::Codec::H264,
            encoder: String::new(),
            quality: 23,
            record_system_audio: true,
            system_device: String::new(),
            record_mic: false,
            mic_device: String::new(),
            audio_layout: AudioLayout::Separate,
            audio_bitrate_k: 160,
            system_volume: 100,
            mic_volume: 100,
            mic_noise_suppression: true,
            replay_seconds: 30,
            start_replay_on_launch: false,
            close_to_tray: true,
            tray_tip_shown: false,
            check_updates: true,
            auto_monitor: false,
            name_clips_after_game: true,
            game_popup: true,
            clips_in_folders: false,
            delete_original: false,
            copy_export: false,
            theme: Default::default(),
            hotkey_save_replay: "Ctrl+Shift+F10".into(),
            hotkey_toggle_record: "Ctrl+Shift+F9".into(),
            hotkey_toggle_replay: "Ctrl+Shift+F11".into(),
        }
    }
}

impl Config {
    fn path() -> PathBuf {
        own_folder(&dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")), "kept", "clipr").join("config.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }

    /// Where replay-buffer segments live while recording.
    pub fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir().join("kept-buffer")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_folders_have_safe_names() {
        let base = Path::new("/c");
        assert_eq!(game_folder(base, Some("Deadlock")), Path::new("/c/Deadlock"));
        assert_eq!(game_folder(base, Some("Half-Life: Alyx")), Path::new("/c/Half-Life Alyx"));
        assert_eq!(game_folder(base, Some("..")), Path::new("/c/Desktop"));
        assert_eq!(game_folder(base, None), Path::new("/c/Desktop"));
        assert_eq!(game_folder(base, Some(" ?")), Path::new("/c/Desktop"));
        // never the exports folder, or a name Windows refuses
        assert_eq!(game_folder(base, Some("edited")), Path::new("/c/Game edited"));
        assert_eq!(game_folder(base, Some("CON")), Path::new("/c/Game CON"));
        assert_eq!(game_folder(base, Some("com1.exe")), Path::new("/c/Game com1.exe"));
        assert_eq!(game_folder(base, Some("Control")), Path::new("/c/Control"));
    }

    /// Settings, logs and clips from when the app was called Clipr stay in use.
    #[test]
    fn keeps_the_old_folder() {
        let base = std::env::temp_dir().join(format!("kept_folder_test_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        assert_eq!(own_folder(&base, "kept", "clipr"), base.join("kept"));
        std::fs::create_dir(base.join("clipr")).unwrap();
        assert_eq!(own_folder(&base, "kept", "clipr"), base.join("clipr"));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
