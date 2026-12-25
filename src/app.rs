use crate::audio::{self, Kind};
use crate::config::{AudioLayout, CaptureTarget, Config, EDITED_DIR, make_game_folder, subfolders};
use crate::editor::{self, ExportOpts, SharedExport, SizeMode, Timeline};
use crate::ffmpeg::{self, Tools};
use crate::recorder::{Event, Recorder};
use crate::theme::{self, icon};
use crate::tray::{Tray, TrayCmd};
use crate::updater::{self, Release};
use crate::winutil;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod clips;
mod editor_ui;
mod record;
mod settings;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, RichText};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long the fade between tabs takes.
const TAB_FADE_SECS: f32 = 0.18;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Record,
    Clips,
    Editor,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    SaveReplay,
    ToggleRecord,
    ToggleReplay,
}

const HOTKEY_NAMES: [(&str, Action); 3] =
    [("Save replay", Action::SaveReplay), ("Start / stop recording", Action::ToggleRecord), ("Turn replay on / off", Action::ToggleReplay)];

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        rel: Release,
        done: Arc<AtomicU64>,
        cancel: Arc<AtomicBool>,
    },
    /// Downloaded; the UI thread starts the installer and quits.
    Ready(PathBuf),
    Failed(String),
}

type Detect = Arc<Mutex<Option<Result<(Tools, Vec<String>), String>>>>;

struct ClipEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    /// When it was recorded (from its name, else the file's date). Exports keep the original's.
    taken: chrono::NaiveDateTime,
    selected: bool,
    /// Made with the editor (lives in the Edited folder, or named *_edit).
    edited: bool,
    /// Worked out once (see `labels`), not on every frame.
    title: String,
    /// Lowercase title + file name, for the search box.
    search: String,
    /// "Today, 1:11 AM".
    when: String,
    /// Group heading: "Today", "Yesterday", "Mon, Dec 12".
    day: String,
}

impl ClipEntry {
    fn new(path: PathBuf, size: u64, modified: SystemTime, selected: bool, edited: bool) -> Self {
        let taken = record::parse_clip_name(&path).when.unwrap_or_else(|| chrono::DateTime::<chrono::Local>::from(modified).naive_local());
        let mut c = Self {
            path,
            size,
            modified,
            taken,
            selected,
            edited,
            title: String::new(),
            search: String::new(),
            when: String::new(),
            day: String::new(),
        };
        c.labels();
        c
    }

    /// (Re)make the text shown for this clip. "Today"/"Yesterday" change at midnight, so the
    /// Clips tab calls this again when the date changes.
    fn labels(&mut self) {
        self.title = record::clip_title(&self.path);
        let file = self.path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        self.search = format!("{}\n{file}", self.title.to_lowercase());
        self.when = record::clip_when(&self.path);
        self.day = clips::day_label(self.taken.date());
    }
}

fn is_edited(path: &Path, clips_dir: &Path) -> bool {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    path.starts_with(clips_dir.join(EDITED_DIR)) || stem.contains("_edit")
}

/// The videos in the clips folder: in the folder itself, in its game folders, and the same two
/// levels in `Edited`. The clips folder can be one other apps save to as well (like Videos), so
/// from a game folder only files named the way Kept names clips count.
fn find_clips(dir: &Path) -> Vec<(PathBuf, std::fs::Metadata)> {
    let edited = dir.join(EDITED_DIR);
    let mut folders = vec![(dir.to_path_buf(), true), (edited.clone(), true)];
    folders.extend(subfolders(dir).into_iter().filter(|d| *d != edited).map(|d| (d, false)));
    folders.extend(subfolders(&edited).into_iter().map(|d| (d, true)));
    let mut v = Vec::new();
    for (folder, any_name) in folders {
        let Ok(rd) = std::fs::read_dir(&folder) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
            if !matches!(ext.as_str(), "mp4" | "mkv" | "mov" | "webm") || !(any_name || record::parse_clip_name(&p).when.is_some()) {
                continue;
            }
            if let Ok(m) = e.metadata() {
                v.push((p, m));
            }
        }
    }
    v
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Playhead,
    In,
    Out,
    /// Dragging across the bar to select a region; `anchor` is where the drag began.
    Select {
        anchor: f64,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Preset {
    Original,
    Mb(f64),
    Custom,
}

struct EditorUi {
    tl: Timeline,
    playhead: f64,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
    playing: bool,
    last_tick: Instant,
    // preview
    req_tx: Sender<FrameReq>,
    frame: Arc<Mutex<Option<(u64, egui::ColorImage)>>>,
    texture: Option<egui::TextureHandle>,
    frame_gen: u64,
    shown_gen: u64,
    last_req: Option<(usize, f64)>,
    /// Decode height for the preview, picked from its size on screen (360 / 540 / 720).
    preview_h: u32,
    /// The last frame request was made while dragging on the timeline: until the exact frame
    /// arrives, show the nearest timeline thumbnail so scrubbing feels instant.
    scrub_req: bool,
    // timeline thumbnails (per source file), filled by background threads
    thumbs: Arc<Mutex<std::collections::HashMap<PathBuf, Option<egui::ColorImage>>>>,
    thumb_tex: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    /// What the current timeline drag is moving.
    drag: Option<Drag>,
    /// Timeline zoom: 1 = the whole timeline, 10 = a tenth of it. `view_start` is the time at the
    /// left edge.
    zoom: f64,
    view_start: f64,
    /// Where the playhead was last frame, to scroll it into view when it moves.
    last_playhead: f64,
    /// Sound for preview playback (also the playback clock while playing).
    audio: Option<crate::preview_audio::AudioPreview>,
    /// Continuously decoded frames while playing.
    video: Option<crate::preview_video::VideoPreview>,
    // export
    preset: Preset,
    custom_mb: f64,
    quality: u32,
    height: u32,
    fps: u32,
    volumes: Vec<f32>,
    /// Volume each track had before it was muted with the speaker icon.
    muted_from: Vec<Option<f32>>,
    separate_tracks: bool,
    fast_copy: bool,
    export: SharedExport,
    /// The clip the last export was made from: its result only shows while that clip is open.
    export_of: Option<PathBuf>,
    /// A click in the editor's part of the top bar: "back", "rename", "undo" or "redo".
    header_click: Option<&'static str>,
}

pub struct ClipApp {
    cfg: Config,
    saved_cfg: Config,
    tab: Tab,
    detect: Detect,
    rec: Option<Recorder>,
    /// A recorder that is finishing up (we wait for its Stopped event).
    stopping: Option<Recorder>,
    /// Recorder was started only for a manual recording; stop it when that ends.
    auto_stop: bool,
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    log: Vec<(Instant, String, bool)>,
    last_saved: Option<PathBuf>,
    // hotkeys
    hk_manager: Option<GlobalHotKeyManager>,
    hk_registered: Vec<(HotKey, Action)>,
    hk_rx: Receiver<u32>,
    capturing_hotkey: Option<usize>,
    hk_error: Option<String>,
    // settings lists
    windows: Vec<String>,
    monitors: Vec<winutil::Monitor>,
    out_devices: Vec<String>,
    in_devices: Vec<String>,
    // clips + editor
    clips: Vec<ClipEntry>,
    /// The date the clips' "Today"/"Yesterday" labels were made for.
    clips_labels_day: Option<chrono::NaiveDate>,
    /// Clips waiting for the user to confirm deletion.
    pending_delete: Option<Vec<PathBuf>>,
    /// Exported originals to move to the Recycle Bin: the clips, the export, when to try, tries so far.
    originals: Option<(Vec<PathBuf>, PathBuf, Instant, u32)>,
    /// Which sub-tab of Clips is showing: false = Recordings, true = Edited.
    clips_edited_view: bool,
    /// When the current manual recording started (for the REC timer).
    rec_started: Option<Instant>,
    /// Log length when the user dismissed the error box (older errors stay hidden).
    errors_dismissed: usize,
    thumbs: crate::thumbs::Thumbs,
    /// Plays in the thumbnail the mouse is on, in the Clips tab.
    hover: Option<crate::hover_preview::HoverPreview>,
    ed: EditorUi,
    ctx: egui::Context,
    // tray / background
    tray: Option<Tray>,
    tray_rx: Receiver<TrayCmd>,
    /// Frames left in which to keep the window hidden (started with --tray).
    hide_frames: u8,
    /// Whether "Start with Windows" is on (read from the registry).
    autostart: bool,
    autostart_error: Option<String>,
    /// Shown once, the first time closing the window sends Kept to the tray.
    tray_notice: bool,
    // updates
    update: Arc<Mutex<UpdateState>>,
    update_hidden: bool,
    // redesign
    live: LivePreview,
    /// Smoothed meter levels (system, mic), 0..1.
    meters: [f32; 2],
    /// "Clip saved" pop-up: which clip and when.
    toast: Option<(PathBuf, Instant)>,
    clip_search: String,
    clip_sort: SortBy,
    /// "Custom" is picked for the replay length, even if the number is one of the quick picks.
    custom_length: bool,
    /// Which game's clips the Clips tab shows.
    clip_game: GameFilter,
    /// Seconds in the replay being saved, for the in-game pop-up.
    saving_secs: Option<u32>,
    // auto monitor
    capture_monitor: Option<u32>,
    last_monitor_check: Option<Instant>,
    restart_after_stop: bool,
    /// When the screen turned off (`None` while it's on).
    screen_off_since: Option<Instant>,
    /// Replay is on, but its capture is stopped until the screen is back on.
    screen_paused: bool,
    /// When to start the replay buffer again, and how many tries so far: an audio device wasn't
    /// ready, or the screen has just come back on.
    audio_retry: Option<(Instant, u32)>,
    /// The settings the running capture was started with, to spot changes that need a restart.
    rec_cfg: Option<Config>,
    /// When a setting last changed, so the buffer restarts only once the user stops fiddling.
    settings_changed_at: Option<Instant>,
    /// The part of Settings that's showing.
    settings_tab: settings::SettingsTab,
    /// "Rename clip" dialog: which clip, and the name being typed.
    renaming: Option<(PathBuf, String)>,
    rename_error: Option<String>,
    /// Clips being probed in the background before the editor opens them (and whether they're
    /// added to the current timeline).
    opening: Option<(Receiver<OpenResult>, bool)>,
    /// The tab shown last frame and when the tab last changed (for the fade between tabs).
    shown_tab: Tab,
    tab_changed: Option<Instant>,
}

type OpenResult = Vec<(PathBuf, Result<ffmpeg::MediaInfo, String>)>;

/// A request for one exact editor preview frame: file, time in it, generation, picture size.
type FrameReq = (PathBuf, f64, u64, u32, u32);

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Newest,
    Oldest,
    Largest,
}

/// The filter buttons above the clips.
#[derive(Clone, PartialEq)]
enum GameFilter {
    All,
    Game(String),
    /// Clips with no game stored in them.
    Other,
}

/// Low-rate picture of what's being captured, decoded from the replay buffer's newest keyframe.
struct LivePreview {
    tex: Option<egui::TextureHandle>,
    pending: Arc<Mutex<Option<egui::ColorImage>>>,
    busy: Arc<AtomicBool>,
    last: Option<Instant>,
}

impl ClipApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::install(&ctx);
        let cfg = Config::load();
        theme::apply(&ctx, cfg.theme);

        // Recorder events → UI (and wake the UI even when it's minimized).
        let (events_tx, events_rx) = unbounded::<Event>();
        let (rec_tx, rec_rx) = unbounded::<Event>();
        {
            let (tx, ctx) = (events_tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                for e in rec_rx {
                    let _ = tx.send(e);
                    ctx.request_repaint();
                }
            });
        }

        // Global hotkeys (manager must live on this, the UI, thread).
        let (hk_tx, hk_rx) = unbounded::<u32>();
        {
            let ctx = ctx.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                if e.state == HotKeyState::Pressed {
                    let _ = hk_tx.send(e.id);
                    ctx.request_repaint();
                }
            }));
        }
        let hk_manager = GlobalHotKeyManager::new().ok();

        // Tray icon (+ a second copy of Kept asking us to show ourselves).
        let (tray_tx, tray_rx) = unbounded::<TrayCmd>();
        let tray = Tray::new(tray_tx.clone(), ctx.clone());
        {
            let ctx = ctx.clone();
            winutil::on_second_instance(move || {
                let _ = tray_tx.send(TrayCmd::Show);
                ctx.request_repaint();
            });
        }
        {
            let (tx, ctx) = (events_tx.clone(), ctx.clone());
            winutil::on_screen_power(move |on| {
                let _ = tx.send(Event::Screen(on));
                ctx.request_repaint();
            });
        }
        // Keep the startup entry pointing at this exe if Kept was moved/updated.
        let registered = winutil::autostart_registered();
        let autostart = registered.is_some();
        if autostart && registered != winutil::autostart_command() {
            let _ = winutil::set_autostart(true);
        }
        let hide_frames = if start_hidden && tray.is_some() { 3 } else { 0 };

        // Look for updates shortly after startup, then twice a day (Kept can run for days in the tray).
        let update = Arc::new(Mutex::new(UpdateState::Idle));
        if cfg.check_updates && updater::is_release_build() {
            let (update, ctx) = (update.clone(), ctx.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(5));
                loop {
                    run_update_check(&update, &ctx, false);
                    std::thread::sleep(Duration::from_secs(12 * 3600));
                }
            });
        }

        // Find FFmpeg + working encoders in the background (takes a second or two).
        let detect: Detect = Arc::new(Mutex::new(None));
        spawn_detect(&cfg, detect.clone(), ctx.clone());
        let thumbs = crate::thumbs::Thumbs::new(detect.clone(), ctx.clone());

        let (req_tx, frame) = spawn_preview_worker(detect.clone(), ctx.clone());

        let mut app = Self {
            saved_cfg: cfg.clone(),
            tab: Tab::Record,
            detect,
            rec: None,
            stopping: None,
            auto_stop: false,
            events_tx: rec_tx,
            events_rx,
            log: Vec::new(),
            last_saved: None,
            hk_manager,
            hk_registered: Vec::new(),
            hk_rx,
            capturing_hotkey: None,
            settings_tab: settings::SettingsTab::Clips,
            hk_error: None,
            windows: Vec::new(),
            monitors: winutil::list_monitors(),
            out_devices: audio::list_devices(Kind::System),
            in_devices: audio::list_devices(Kind::Mic),
            clips: Vec::new(),
            clips_labels_day: None,
            pending_delete: None,
            originals: None,
            clips_edited_view: false,
            rec_started: None,
            errors_dismissed: 0,
            thumbs,
            hover: None,
            ed: EditorUi {
                tl: Timeline::default(),
                playhead: 0.0,
                mark_in: None,
                mark_out: None,
                playing: false,
                last_tick: Instant::now(),
                req_tx,
                frame,
                texture: None,
                frame_gen: 0,
                shown_gen: 0,
                last_req: None,
                preview_h: 360,
                scrub_req: false,
                thumbs: Arc::new(Mutex::new(std::collections::HashMap::new())),
                thumb_tex: std::collections::HashMap::new(),
                drag: None,
                zoom: 1.0,
                view_start: 0.0,
                last_playhead: 0.0,
                audio: None,
                video: None,
                preset: Preset::Original,
                custom_mb: 20.0,
                quality: 23,
                height: 0,
                fps: 0,
                volumes: Vec::new(),
                muted_from: Vec::new(),
                separate_tracks: false,
                fast_copy: false,
                export: Arc::new(Mutex::new(editor::ExportState::default())),
                export_of: None,
                header_click: None,
            },
            cfg,
            ctx,
            tray,
            tray_rx,
            hide_frames,
            autostart,
            autostart_error: None,
            tray_notice: false,
            update,
            update_hidden: false,
            live: LivePreview { tex: None, pending: Arc::new(Mutex::new(None)), busy: Arc::new(AtomicBool::new(false)), last: None },
            meters: [0.0; 2],
            toast: None,
            clip_search: String::new(),
            clip_sort: SortBy::Newest,
            custom_length: false,
            clip_game: GameFilter::All,
            saving_secs: None,
            capture_monitor: None,
            last_monitor_check: None,
            restart_after_stop: false,
            screen_off_since: None,
            screen_paused: false,
            audio_retry: None,
            rec_cfg: None,
            settings_changed_at: None,
            renaming: None,
            rename_error: None,
            opening: None,
            shown_tab: Tab::Record,
            tab_changed: None,
        };
        app.register_hotkeys();
        app.refresh_clips();
        if !app.cfg.clips_in_folders {
            let (dir, detect, tx) = (app.cfg.output_dir.clone(), app.detect.clone(), app.events_tx.clone());
            std::thread::spawn(move || clips::sort_into_folders(&dir, &detect, &tx));
        }
        if app.cfg.start_replay_on_launch {
            app.pending_autostart();
        }
        app
    }

    fn pending_autostart(&mut self) {
        // Encoders may still be detecting; poll for up to ~10 s from `logic`.
        self.msg("Turning on replay…", false);
        let detect = self.detect.clone();
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            for _ in 0..100 {
                if detect.lock().unwrap().is_some() {
                    let _ = tx.send(Event::Info("__autostart".into()));
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }

    fn msg(&mut self, s: impl Into<String>, err: bool) {
        let s = s.into();
        crate::logfile::write(&s, err);
        self.log.push((Instant::now(), s, err));
        if self.log.len() > 50 {
            self.log.remove(0);
        }
    }

    // ---------------------------------------------------------------- hotkeys

    fn register_hotkeys(&mut self) {
        let Some(m) = &self.hk_manager else {
            self.hk_error = Some("Global hotkeys unavailable on this system.".into());
            return;
        };
        for (hk, _) in self.hk_registered.drain(..) {
            let _ = m.unregister(hk);
        }
        let mut errors = Vec::new();
        let binds = [
            (&self.cfg.hotkey_save_replay, Action::SaveReplay),
            (&self.cfg.hotkey_toggle_record, Action::ToggleRecord),
            (&self.cfg.hotkey_toggle_replay, Action::ToggleReplay),
        ];
        for (s, action) in binds {
            if s.trim().is_empty() {
                continue;
            }
            match HotKey::from_str(s) {
                Ok(hk) => match m.register(hk) {
                    Ok(()) => self.hk_registered.push((hk, action)),
                    Err(_) => errors.push(format!(
                        "{s} is already used by another app (NVIDIA/AMD overlays often use Alt+F9/F10). Pick another in Settings."
                    )),
                },
                Err(e) => errors.push(format!("{s}: {e}")),
            }
        }
        self.hk_error = (!errors.is_empty()).then(|| errors.join("\n"));
    }

    fn unregister_hotkeys(&mut self) {
        if let Some(m) = &self.hk_manager {
            for (hk, _) in self.hk_registered.drain(..) {
                let _ = m.unregister(hk);
            }
        }
    }

    fn run_action(&mut self, a: Action) {
        match a {
            Action::SaveReplay => self.save_replay(),
            Action::ToggleRecord => self.toggle_record(),
            Action::ToggleReplay => {
                if self.replay_running() {
                    self.stop_capture()
                } else {
                    self.screen_off_since = None; // someone is here, whatever Windows said last
                    self.start_replay()
                }
            }
        }
    }

    // ---------------------------------------------------------------- capture control

    /// Replay is on (also while it's paused because the screen is off).
    fn replay_running(&self) -> bool {
        self.screen_paused || (self.rec.is_some() && !self.auto_stop)
    }

    fn manual_running(&self) -> bool {
        self.rec.as_ref().is_some_and(|r| r.is_manual())
    }

    /// After a failed start because of an audio device, try again a few times (3, 6, 12, 24 s).
    fn retry_audio_start(&mut self) {
        let Some((at, tries)) = self.audio_retry else { return };
        if self.rec.is_some() {
            self.audio_retry = None;
            return;
        }
        if Instant::now() < at || self.stopping.is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        self.audio_retry = None;
        self.start_replay(); // fails on audio again => start_recorder sets audio_retry anew
        if let Some(r) = self.audio_retry.as_mut() {
            if tries >= 3 {
                self.audio_retry = None;
                self.msg(
                    "Still couldn't open the audio device, so replay is off. Turn it back on once the device is ready, or pick another one in Settings.",
                    true,
                );
            } else {
                *r = (Instant::now() + Duration::from_secs(3 << (tries + 1)), tries + 1);
            }
        }
    }

    fn start_recorder(&mut self) -> bool {
        if self.rec.is_some() {
            return true;
        }
        if self.stopping.is_some() {
            self.msg("Still finishing the previous recording, try again in a moment.", true);
            return false;
        }
        let det = self.detect.lock().unwrap().clone();
        let (tools, encoders) = match det {
            None => {
                self.msg("Still detecting FFmpeg/encoders, try again in a second.", true);
                return false;
            }
            Some(Err(e)) => {
                self.msg(e, true);
                return false;
            }
            Some(Ok(x)) => x,
        };
        let encoder = if !self.cfg.encoder.is_empty() {
            self.cfg.encoder.clone()
        } else if let Some(e) = ffmpeg::best_encoder(&encoders, self.cfg.codec) {
            e
        } else if let Some(e) = ffmpeg::best_encoder(&encoders, ffmpeg::Codec::H264) {
            self.msg(format!("No working {} encoder on this PC; recording H.264 instead.", self.cfg.codec.label()), true);
            e
        } else {
            self.msg("No working video encoder found in your FFmpeg build.", true);
            return false;
        };
        if self.cfg.target == CaptureTarget::Window && self.cfg.window_title.trim().is_empty() {
            self.msg("Pick a window to capture in Settings first.", true);
            return false;
        }
        let mut cfg = self.cfg.clone();
        if cfg.auto_monitor && cfg.target == CaptureTarget::Monitor {
            // follow the game: capture the monitor a fullscreen app is on (else the chosen one)
            if let Some(m) = winutil::foreground_app().filter(|a| a.fullscreen).and_then(|a| a.monitor) {
                cfg.monitor_index = m as u32;
            }
        }
        let monitor = cfg.monitor_index;
        match Recorder::start(tools, cfg, encoder.clone(), self.events_tx.clone()) {
            Ok(r) => {
                self.screen_paused = false;
                self.rec = Some(r);
                self.rec_cfg = Some(self.cfg.clone());
                self.capture_monitor = Some(monitor);
                self.msg(format!("Capture started ({encoder})."), false);
                true
            }
            Err(e) => {
                self.msg(format!("Couldn't start capture: {e:#}"), true);
                if crate::recorder::is_audio_error(&e) && !self.auto_stop {
                    // Usually brief (a headset still reconnecting): retry_audio_start tries again.
                    self.msg("Trying again in a few seconds…", false);
                    self.audio_retry = Some((Instant::now() + Duration::from_secs(3), 0));
                    self.ctx.request_repaint_after(Duration::from_millis(500));
                }
                false
            }
        }
    }

    fn start_replay(&mut self) {
        if self.rec.is_some() {
            // Already capturing for a manual recording: just keep it running afterwards.
            self.auto_stop = false;
            self.msg("Replay is on.", false);
            return;
        }
        self.auto_stop = false;
        self.screen_paused = self.screen_off_since.is_some();
        if self.screen_paused {
            self.msg("The screen is off: replay is paused until it's back on.", false);
            return;
        }
        if self.start_recorder() {
            self.msg(format!("Replay is on: the last {} are kept.", fmt_len(self.cfg.replay_seconds)), false);
        }
    }

    fn save_replay(&mut self) {
        match &self.rec {
            Some(r) if !self.auto_stop => {
                let (name, game) = self.clip_name();
                r.save_replay(name, game);
                self.saving_secs = (!self.manual_running()).then_some(r.buffered_secs());
                self.msg("Saving replay…", false);
            }
            _ if self.screen_paused => {
                self.msg("Replay was paused while the screen was off, so there was nothing to save. Turning it back on.", true);
                // The key press means the screen is on, so don't wait to be told.
                self.nothing_saved("Replay was paused while the screen was off");
                self.screen_changed(true);
            }
            _ => {
                self.msg("Replay is off. Turn it on first.", true);
                self.nothing_saved("Replay is off");
            }
        }
    }

    /// Tell the player their clip wasn't saved: the lower sound, and the pop-up over the game.
    fn nothing_saved(&mut self, why: &str) {
        self.saving_secs = None;
        winutil::clip_failed_sound();
        self.game_popup(false, "Nothing saved", why);
    }

    /// The pop-up over the game. Not while Kept itself is in front: it shows its own message.
    fn game_popup(&self, ok: bool, title: &str, detail: &str) {
        if self.cfg.game_popup && !winutil::kept_in_front() {
            crate::popup::show(ok, title, detail);
        }
    }

    fn toggle_record(&mut self) {
        if self.manual_running() {
            let r = self.rec.as_ref().unwrap().clone();
            if self.auto_stop {
                r.shutdown(); // finishes the recording, then stops capture
                self.stopping = self.rec.take();
                self.auto_stop = false;
            } else {
                r.end_manual();
            }
            self.msg("Finishing recording…", false);
        } else {
            let was_running = self.rec.is_some();
            if !was_running {
                self.auto_stop = !self.screen_paused; // paused replay carries on after the recording
                if !self.start_recorder() {
                    self.auto_stop = false;
                    return;
                }
            }
            let (name, game) = self.clip_name();
            self.rec.as_ref().unwrap().begin_manual(name, game);
            self.rec_started = Some(Instant::now());
            winutil::beep();
        }
    }

    /// The game being recorded: (start of the file name, when that setting is on; the game's
    /// name, always kept in the clip's tags so it survives renaming). The game is the captured
    /// window in window mode, else whatever is in front.
    fn clip_name(&self) -> (Option<String>, Option<String>) {
        let game = match self.cfg.target {
            CaptureTarget::Window => Some(self.cfg.window_title.trim().to_string()),
            CaptureTarget::Monitor => winutil::foreground_app().map(|a| a.name.trim().to_string()),
        }
        .filter(|g| !g.is_empty());
        let name = game.as_deref().filter(|_| self.cfg.name_clips_after_game).map(winutil::file_safe_name).filter(|n| !n.is_empty());
        (name, game)
    }

    fn screen_changed(&mut self, on: bool) {
        if !on {
            self.screen_off_since.get_or_insert_with(Instant::now); // `pause_while_screen_off` takes it from here
            return;
        }
        self.screen_off_since = None;
        if self.screen_paused {
            // Give the monitor a moment to come back before capturing it.
            self.audio_retry = Some((Instant::now() + Duration::from_secs(2), 0));
            self.ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    /// Stop capturing for the replay buffer once the screen has been off for a minute. Windows
    /// sends no picture then, so there is nothing to keep, and the capture would only stall and
    /// restart over and over. Shorter than that, the buffer is kept in case someone comes
    /// straight back. A manual recording is never paused.
    fn pause_while_screen_off(&mut self) {
        const WAIT: Duration = Duration::from_secs(60);
        let Some(since) = self.screen_off_since else { return };
        if self.rec.is_none() || self.auto_stop || self.manual_running() {
            return;
        }
        let off_for = since.elapsed();
        if off_for < WAIT {
            self.ctx.request_repaint_after(WAIT - off_for);
            return;
        }
        self.msg("The screen is off: pausing replay until it's back on.", false);
        self.stop_capture();
        self.screen_paused = true;
    }

    /// Auto monitor: if a fullscreen game is on a different monitor than the one being captured,
    /// restart the replay buffer there. Checked every couple of seconds.
    fn follow_game_monitor(&mut self) {
        if self.rec.is_none() || self.cfg.target != CaptureTarget::Monitor || self.manual_running() {
            return;
        }
        if self.last_monitor_check.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        self.last_monitor_check = Some(Instant::now());
        let Some(m) = winutil::foreground_app().filter(|a| a.fullscreen).and_then(|a| a.monitor) else { return };
        if self.capture_monitor != Some(m as u32) {
            self.msg(format!("Your game is on monitor {}: switching the capture to it.", m + 1), false);
            self.stop_capture();
            self.restart_after_stop = true;
        }
    }

    /// When a setting the capture depends on changes while the replay buffer runs, restart the
    /// buffer so it applies right away. Waits until the user has stopped changing things (no
    /// restart per slider step or typed letter), and never cuts off a manual recording: in that
    /// case the restart happens once the recording ends.
    fn auto_restart_buffer(&mut self) {
        if self.rec.is_none() || self.auto_stop || self.manual_running() || self.stopping.is_some() || self.restart_after_stop {
            return;
        }
        let Some(started_with) = &self.rec_cfg else { return };
        if capture_settings(started_with) == capture_settings(&self.cfg) {
            return;
        }
        let quiet_for = self.settings_changed_at.map_or(Duration::MAX, |t| t.elapsed());
        let settle = Duration::from_millis(1200);
        if quiet_for < settle || self.ctx.input(|i| i.pointer.any_down()) {
            self.ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        self.msg("Settings changed: restarting replay to apply them.", false);
        self.stop_capture();
        self.restart_after_stop = true;
    }

    fn stop_capture(&mut self) {
        self.screen_paused = false;
        self.audio_retry = None;
        if let Some(r) = self.rec.take() {
            r.shutdown();
            self.stopping = Some(r);
            self.auto_stop = false;
            self.msg("Capture stopped.", false);
        }
    }

    fn handle_events(&mut self) {
        let mut moved = false;
        while let Ok(e) = self.events_rx.try_recv() {
            match e {
                Event::Info(s) if s == "__autostart" => self.start_replay(),
                Event::Info(s) => self.msg(s, false),
                Event::Error(s) => {
                    let save_failed = s.starts_with(crate::recorder::SAVE_FAILED);
                    self.msg(s, true);
                    if save_failed {
                        self.nothing_saved("Open Kept to see what went wrong");
                    }
                }
                Event::Screen(on) => self.screen_changed(on),
                Event::Restart(s) => {
                    if self.rec.is_some() && self.stopping.is_none() && !self.restart_after_stop {
                        self.msg(s, false);
                        // A manual recording is saved by the stop; only the replay buffer comes back.
                        let replay = self.replay_running();
                        self.stop_capture();
                        self.restart_after_stop = replay;
                    }
                }
                Event::ClipSaved(p) => {
                    winutil::clip_saved_sound();
                    let name = record::clip_title(&p);
                    let detail = match self.saving_secs.take() {
                        Some(n) if n > 0 => format!("{name}, last {n} seconds"),
                        _ => name,
                    };
                    self.game_popup(true, "Clip saved", &detail);
                    self.msg(format!("Saved {}", p.display()), false);
                    self.toast = Some((p.clone(), Instant::now()));
                    self.last_saved = Some(p);
                    self.refresh_clips();
                }
                Event::ClipMoved(old, new) => {
                    self.clip_moved(&old, &new);
                    moved = true;
                }
                Event::ClipsSorted => {
                    self.cfg.clips_in_folders = true;
                    self.saved_cfg.clips_in_folders = true;
                    self.saved_cfg.save();
                }
                Event::Stopped => {
                    if self.stopping.take().is_none() {
                        // The active recorder died on its own.
                        self.rec = None;
                        self.auto_stop = false;
                    }
                    if std::mem::take(&mut self.restart_after_stop) && self.rec.is_none() {
                        self.start_replay();
                    }
                }
            }
        }
        if moved {
            self.refresh_clips();
        }
        while let Ok(cmd) = self.tray_rx.try_recv() {
            match cmd {
                TrayCmd::Show => self.show_window(),
                TrayCmd::SaveReplay => self.run_action(Action::SaveReplay),
                TrayCmd::ToggleReplay => self.run_action(Action::ToggleReplay),
                TrayCmd::ToggleRecord => self.run_action(Action::ToggleRecord),
                TrayCmd::Quit => self.quit(),
            }
        }
        let ready = match &*self.update.lock().unwrap() {
            UpdateState::Ready(p) => Some(p.clone()),
            _ => None,
        };
        if let Some(p) = ready {
            match updater::launch_installer(&p) {
                Ok(()) => self.quit(),
                Err(e) => *self.update.lock().unwrap() = UpdateState::Failed(e),
            }
        }
        let (replay, rec, secs) = (self.replay_running(), self.manual_running(), self.cfg.replay_seconds);
        if let Some(t) = &mut self.tray {
            t.update(replay, rec, secs);
        }
        while let Ok(id) = self.hk_rx.try_recv() {
            if self.capturing_hotkey.is_some() {
                continue;
            }
            if let Some(&(_, a)) = self.hk_registered.iter().find(|(h, _)| h.id() == id) {
                self.run_action(a);
            }
        }
    }

    // ---------------------------------------------------------------- window / tray

    fn show_window(&mut self) {
        self.hide_frames = 0;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ctx.request_repaint();
    }

    fn hide_to_tray(&mut self) {
        // Stop editor playback so nothing keeps decoding in the background.
        self.ed.playing = false;
        self.ed.audio = None;
        self.ed.video = None;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// Quit for real (from the tray menu): finish any recording, remove the tray icon, exit.
    fn quit(&mut self) {
        self.shutdown_capture();
        self.tray = None; // removes the icon now, so no ghost icon is left in the tray
        std::process::exit(0);
    }

    // ---------------------------------------------------------------- updates

    fn check_updates_now(&mut self) {
        *self.update.lock().unwrap() = UpdateState::Checking;
        self.update_hidden = false;
        let (update, ctx) = (self.update.clone(), self.ctx.clone());
        std::thread::spawn(move || run_update_check(&update, &ctx, true));
    }

    fn start_update(&mut self) {
        let rel = match &*self.update.lock().unwrap() {
            UpdateState::Available(r) => r.clone(),
            _ => return,
        };
        let (done, cancel) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        *self.update.lock().unwrap() = UpdateState::Downloading { rel: rel.clone(), done: done.clone(), cancel: cancel.clone() };
        let (update, ctx) = (self.update.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            // keep the progress bar moving
            let ticker = {
                let (ctx, cancel) = (ctx.clone(), cancel.clone());
                std::thread::spawn(move || {
                    while !cancel.load(Ordering::Relaxed) {
                        ctx.request_repaint();
                        std::thread::sleep(Duration::from_millis(250));
                    }
                })
            };
            let res = updater::download(&rel, done, cancel.clone());
            let cancelled = cancel.swap(true, Ordering::Relaxed);
            let _ = ticker.join();
            *update.lock().unwrap() = match res {
                Ok(path) => UpdateState::Ready(path),
                Err(_) if cancelled => UpdateState::Available(rel),
                Err(e) => UpdateState::Failed(e),
            };
            ctx.request_repaint();
        });
    }

    /// The "new version available" bar under the tabs.
    fn ui_update_banner(&mut self, ui: &mut egui::Ui) {
        enum Show {
            Available(Release),
            Downloading(Release, u64),
            Failed(String),
        }
        let show = match &*self.update.lock().unwrap() {
            UpdateState::Available(r) => Show::Available(r.clone()),
            UpdateState::Downloading { rel, done, .. } => Show::Downloading(rel.clone(), done.load(Ordering::Relaxed)),
            UpdateState::Failed(e) if !self.update_hidden => Show::Failed(e.clone()),
            _ => return,
        };
        if self.update_hidden && matches!(show, Show::Available(_)) {
            return;
        }
        let accent = theme::accent();
        let frame = egui::Frame::new().fill(theme::surface()).inner_margin(egui::Margin::symmetric(28, 6));
        egui::Panel::top("update").frame(frame).show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| match &show {
                Show::Available(rel) => {
                    ui.label(RichText::new(format!("Kept {} is available", rel.version)).strong().color(accent));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Later").clicked() {
                            self.update_hidden = true;
                        }
                        if ui.button("What's new").clicked() {
                            updater::open_url(&rel.page);
                        }
                        if updater::is_installed() && rel.setup.is_some() {
                            let busy = self.manual_running();
                            let b = ui.add_enabled(!busy, egui::Button::new(RichText::new("Update now").strong()));
                            let b = if busy {
                                b.on_disabled_hover_text("Finish your recording first.")
                            } else {
                                b.on_hover_text("Downloads the update, closes Kept, installs it and opens the new version.")
                            };
                            if b.clicked() {
                                self.start_update();
                            }
                        } else if ui
                            .button("Download")
                            .on_hover_text("Opens the release page. Use the setup .exe to get automatic updates.")
                            .clicked()
                        {
                            updater::open_url(&rel.page);
                        }
                    });
                }
                Show::Downloading(rel, done) => {
                    let total = rel.setup.as_ref().map(|s| s.1).unwrap_or(0).max(1);
                    ui.label(format!("Downloading Kept {}…", rel.version));
                    let frac = (*done as f32 / total as f32).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(220.0));
                    ui.label(RichText::new(format!("{:.0} / {:.0} MB", *done as f64 / 1e6, total as f64 / 1e6)).color(theme::muted()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked()
                            && let UpdateState::Downloading { cancel, .. } = &*self.update.lock().unwrap()
                        {
                            cancel.store(true, Ordering::Relaxed);
                        }
                    });
                }
                Show::Failed(e) => {
                    ui.label(RichText::new(format!("Update: {e}")).color(theme::red_text()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Dismiss").clicked() {
                            self.update_hidden = true;
                        }
                    });
                }
            });
            ui.add_space(4.0);
        });
    }

    // ---------------------------------------------------------------- window chrome

    fn go(&mut self, t: Tab) {
        if t == Tab::Clips {
            self.refresh_clips();
        }
        self.cancel_hotkey_capture();
        if t != Tab::Editor {
            self.ed.playing = false;
            self.ed.audio = None;
            self.ed.video = None;
        }
        self.tab = t;
    }

    /// Navigation rail on the left: logo, Record and Clips, Settings at the bottom.
    fn ui_nav_rail(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(theme::surface()).inner_margin(egui::Margin { left: 16, right: 16, top: 18, bottom: 20 });
        let current = if self.tab == Tab::Editor { Tab::Clips } else { self.tab };
        let mut go_to: Option<Tab> = None;
        egui::Panel::left("nav").frame(frame).exact_size(72.0).resizable(false).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                theme::logo(ui, 36.0).on_hover_text(format!("Kept {}", updater::current_version()));
                ui.add_space(26.0);
                for (tab, glyph, tip) in [(Tab::Record, icon::NAV_RECORD, "Record"), (Tab::Clips, icon::NAV_CLIPS, "Clips")] {
                    if nav_button(ui, glyph, theme::icon_bold(23.0), tip, current == tab).clicked() {
                        go_to = Some(tab);
                    }
                    ui.add_space(6.0);
                }
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                if nav_button(ui, icon::NAV_SETTINGS, theme::icon_fill(26.0), "Settings", current == Tab::Settings).clicked() {
                    go_to = Some(Tab::Settings);
                }
            });
        });
        if let Some(t) = go_to
            && (t != current || self.tab == Tab::Editor && t == Tab::Clips)
        {
            self.go(t);
        }
    }

    /// Page title (in the editor: the clip's name, back and undo), with the replay switch on the right.
    fn ui_top_bar(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin { left: 28, right: 28, top: 0, bottom: 0 });
        let resp = egui::Panel::top("top").frame(frame).exact_size(72.0).show(ui, |ui| {
            // the right side first, so a long clip name gets what's left
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.ui_replay_switch(ui);
                if self.manual_running() {
                    let secs = self.rec_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                    theme::pill(
                        ui,
                        &format!("REC {}:{:02}", secs / 60, secs % 60),
                        theme::red_text(),
                        theme::red().gamma_multiply(0.18),
                        true,
                    );
                    // redraw just in time for the timer's next second, not continuously
                    let ms = self.rec_started.map(|t| t.elapsed().as_millis() as u64 % 1000).unwrap_or(0);
                    ui.ctx().request_repaint_after(Duration::from_millis(1000 - ms + 5));
                }
                let title = match self.tab {
                    Tab::Record => "Record",
                    Tab::Clips => "Clips",
                    Tab::Editor if self.opening.is_none() && !self.ed.tl.pieces.is_empty() => return self.ui_editor_header(ui),
                    Tab::Editor => "Edit clip",
                    Tab::Settings => "Settings",
                };
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(RichText::new(title).font(theme::display(22.0)).color(theme::text()));
                });
            });
        });
        // hairline under the header
        let r = resp.response.rect;
        ui.painter().hline(r.x_range(), r.bottom(), egui::Stroke::new(1.0, theme::border()));
    }

    /// Turns replay on and off from any page, and shows which it is.
    fn ui_replay_switch(&mut self, ui: &mut egui::Ui) {
        let on = self.replay_running();
        let ready = matches!(*self.detect.lock().unwrap(), Some(Ok(_)));
        let label = if on { format!("Replay on · {}", fmt_len(self.cfg.replay_seconds)) } else { "Replay off".to_string() };
        let key = &self.cfg.hotkey_toggle_replay;
        let tip = match (on, key.is_empty()) {
            (true, true) => "Turn off replay".to_string(),
            (false, true) => "Turn on replay".to_string(),
            (true, false) => format!("Turn off replay ({key})"),
            (false, false) => format!("Turn on replay ({key})"),
        };
        if theme::switch_pill(ui, &label, on, ready).on_hover_text(tip).clicked() {
            self.run_action(Action::ToggleReplay);
        }
    }

    /// One quiet line at the bottom with the latest message. Errors stay; the rest fades out of
    /// the way after a few seconds.
    fn ui_status_bar(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin::symmetric(28, 6));
        egui::Panel::bottom("status").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                const SHOWN: Duration = Duration::from_secs(8);
                let last = self.log.last().filter(|(t, _, err)| *err || t.elapsed() < SHOWN);
                if let Some((t, _, false)) = last {
                    ui.ctx().request_repaint_after(SHOWN.saturating_sub(t.elapsed()));
                }
                let (text, col) = match last {
                    Some((_, m, true)) => (m.lines().next().unwrap_or("").to_string(), theme::red_text()),
                    Some((_, m, false)) => (m.lines().next().unwrap_or("").to_string(), theme::muted()),
                    None => (" ".to_string(), theme::muted()), // keeps the line's height
                };
                let full = last.map(|l| l.1.clone());
                let r = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(col)).truncate());
                if let Some(full) = full {
                    r.on_hover_text(full);
                }
            });
        });
    }

    /// "Clip saved" pop-up in the bottom-right corner for a few seconds.
    fn ui_toast(&mut self, ui: &mut egui::Ui) {
        let Some((path, at)) = self.toast.clone() else { return };
        let shown_for = at.elapsed();
        if shown_for > Duration::from_secs(5) || !path.exists() {
            self.toast = None;
            return;
        }
        ui.ctx().request_repaint_after(Duration::from_secs(5) - shown_for);
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut edit = false;
        let mut close = false;
        let mut copy = false;
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-28.0, -40.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme::surface2())
                    .stroke(egui::Stroke::new(1.0, theme::border2()))
                    .corner_radius(14)
                    .inner_margin(egui::Margin { left: 10, right: 14, top: 10, bottom: 10 })
                    .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: egui::Color32::from_black_alpha(115) })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            match self.thumbs.get(ui.ctx(), &path) {
                                Some((tex, _)) => {
                                    ui.add(egui::Image::new((tex.id(), egui::vec2(72.0, 40.0))).corner_radius(8.0));
                                }
                                None => {
                                    let (r, _) = ui.allocate_exact_size(egui::vec2(72.0, 40.0), egui::Sense::hover());
                                    ui.painter().rect_filled(r, 8.0, theme::raised());
                                }
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(format!("{}  Clip saved", icon::CHECK_CIRCLE))
                                        .font(theme::semibold(14.0))
                                        .color(theme::text()),
                                );
                                let dur = self.thumbs.get(ui.ctx(), &path).map(|(_, d)| fmt_duration(d)).unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("{dur}{}{}", if dur.is_empty() { "" } else { " · " }, fmt_size(size)))
                                        .size(12.0)
                                        .color(theme::muted()),
                                );
                            });
                            ui.add_space(10.0);
                            if ui
                                .add(
                                    egui::Label::new(RichText::new("Copy").font(theme::semibold(13.0)).color(theme::text()))
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text("Copy the clip")
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                copy = true;
                            }
                            if ui
                                .add(
                                    egui::Label::new(RichText::new("Edit").font(theme::semibold(13.0)).color(theme::accent()))
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                edit = true;
                            }
                            if ui
                                .add(egui::Label::new(RichText::new(icon::X).size(14.0).color(theme::muted())).sense(egui::Sense::click()))
                                .clicked()
                            {
                                close = true;
                            }
                        });
                    });
            });
        if copy {
            self.copy_clips(std::slice::from_ref(&path));
        }
        if edit {
            self.toast = None;
            self.open_in_editor(&[path], false);
        } else if close {
            self.toast = None;
        }
    }

    fn ui_tray_notice(&mut self, ui: &mut egui::Ui) {
        if !self.tray_notice {
            return;
        }
        let mut choice = None;
        theme::dialog(ui, "tray_notice", |ui| {
            ui.set_width(380.0);
            ui.heading("Keep running in the tray?");
            ui.add_space(6.0);
            ui.label("Your hotkeys and replay keep working while it's in the tray. Right-click the tray icon to quit.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::button(ui, None, "Keep running in the tray", theme::Kind::Accent, true).clicked() {
                    choice = Some(true);
                }
                if theme::button(ui, None, "Quit Kept", theme::Kind::Grey, true).clicked() {
                    choice = Some(false);
                }
            });
        });
        if let Some(keep) = choice {
            self.tray_notice = false;
            self.cfg.tray_tip_shown = true;
            if keep {
                self.hide_to_tray();
            } else {
                self.cfg.close_to_tray = false;
                self.cfg.save();
                self.quit();
            }
        }
    }

    fn shutdown_capture(&mut self) {
        if let Some(r) = self.rec.take() {
            let manual = r.is_manual();
            r.shutdown();
            if manual {
                std::thread::sleep(Duration::from_secs(2)); // let a manual recording finalize
            }
        }
    }

    // ---------------------------------------------------------------- clips

    /// Put clips on the clipboard as files.
    fn copy_clips(&mut self, paths: &[PathBuf]) {
        match winutil::copy_files_to_clipboard(paths) {
            Ok(()) => {
                let total: u64 = paths.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
                let what = if paths.len() == 1 { "Clip".to_string() } else { format!("{} clips", paths.len()) };
                self.msg(format!("{what} copied ({}).", fmt_size(total)), false);
            }
            Err(e) => self.msg(e, true),
        }
    }

    /// Rename a clip on disk, keeping its date/time (and _edit) so it still sorts and shows
    /// right. Returns the new path.
    fn rename_clip(&mut self, old: &Path, new_name: &str) -> Result<PathBuf, String> {
        let new = renamed_path(old, new_name)?;
        if new == old {
            return Ok(new);
        }
        if new.exists() {
            return Err("There's already a clip with that name and time.".into());
        }
        // the preview may have the file open
        self.ed.playing = false;
        self.ed.audio = None;
        self.ed.video = None;
        std::fs::rename(old, &new).map_err(|e| format!("Couldn't rename: {e}. Is the clip open in another program?"))?;
        self.clip_moved(old, &new);
        self.refresh_clips();
        self.msg(format!("Renamed to {}", new.file_name().unwrap_or_default().to_string_lossy()), false);
        Ok(new)
    }

    /// A clip's file has a new path: everything that points at it follows. `refresh_clips` after
    /// this keeps it selected.
    fn clip_moved(&mut self, old: &Path, new: &Path) {
        self.thumbs.renamed(old, new);
        for s in self.ed.tl.sources.iter_mut().filter(|s| s.file == old) {
            s.file = new.to_path_buf();
        }
        if let Some(t) = self.ed.thumb_tex.remove(old) {
            self.ed.thumb_tex.insert(new.to_path_buf(), t);
        }
        {
            let mut m = self.ed.thumbs.lock().unwrap();
            if let Some(v) = m.remove(old) {
                m.insert(new.to_path_buf(), v);
            }
        }
        let held = self
            .last_saved
            .iter_mut()
            .chain(self.toast.iter_mut().map(|(p, _)| p))
            .chain(self.renaming.iter_mut().map(|(p, _)| p))
            .chain(self.pending_delete.iter_mut().flatten())
            .chain(self.clips.iter_mut().map(|c| &mut c.path));
        for p in held.filter(|p| *p == old) {
            *p = new.to_path_buf();
        }
    }

    /// The "Rename clip" dialog.
    fn ui_rename(&mut self, ui: &mut egui::Ui) {
        let Some((path, mut text)) = self.renaming.clone() else { return };
        let mut choice: Option<bool> = None;
        let modal = theme::dialog(ui, "rename_clip", |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new("Rename clip").font(theme::display(20.0)).color(theme::text()));
            ui.add_space(6.0);
            let r = ui
                .add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY).hint_text("Clip name").font(theme::regular(15.0)));
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                choice = Some(true);
            }
            let preview = winutil::file_safe_name(&text);
            if let Some(e) = &self.rename_error {
                ui.label(RichText::new(e).color(theme::red_text()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::button(ui, Some(icon::CHECK), "Rename", theme::Kind::Accent, !preview.is_empty()).clicked() {
                    choice = Some(true);
                }
                if theme::button(ui, None, "Cancel", theme::Kind::Grey, true).clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => match self.rename_clip(&path, &text) {
                Ok(_) => {
                    self.renaming = None;
                    self.rename_error = None;
                }
                Err(e) => {
                    self.rename_error = Some(e);
                    self.renaming = Some((path, text));
                }
            },
            Some(false) => {
                self.renaming = None;
                self.rename_error = None;
            }
            None => self.renaming = Some((path, text)),
        }
    }

    fn start_rename(&mut self, p: &Path) {
        self.rename_error = None;
        self.renaming = Some((p.to_path_buf(), record::clip_title(p)));
    }

    fn refresh_clips(&mut self) {
        let selected: Vec<PathBuf> = self.clips.iter().filter(|c| c.selected).map(|c| c.path.clone()).collect();
        let dir = self.cfg.output_dir.clone();
        let mut v: Vec<ClipEntry> = find_clips(&dir)
            .into_iter()
            .map(|(p, m)| {
                let (sel, ed) = (selected.contains(&p), is_edited(&p, &dir));
                ClipEntry::new(p, m.len(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), sel, ed)
            })
            .collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.modified));
        self.clips = v;
        self.clips_labels_day = Some(chrono::Local::now().date_naive());
    }

    fn open_in_editor(&mut self, files: &[PathBuf], append: bool) {
        let det = self.detect.lock().unwrap().clone();
        let tools = match det {
            Some(Ok((t, _))) => t,
            Some(Err(e)) => return self.msg(e, true),
            None => return self.msg("Still detecting FFmpeg, try again in a second.", true),
        };
        let same: Vec<&PathBuf> = self.ed.tl.sources.iter().map(|s| &s.file).collect();
        if !append && !self.ed.tl.pieces.is_empty() && same.len() == files.len() && same.iter().zip(files).all(|(a, b)| *a == b) {
            self.tab = Tab::Editor; // same clip(s) as before: keep the edits in progress
            return;
        }
        // Reading the clips' details takes a moment: do it off the UI thread so the window never
        // hitches, and show a loading state in the editor meanwhile.
        let (tx, rx) = unbounded::<OpenResult>();
        let (files, ctx) = (files.to_vec(), self.ctx.clone());
        std::thread::spawn(move || {
            let res = files.into_iter().map(|f| {
                let info = ffmpeg::probe(&tools, &f).map_err(|e| format!("{e:#}"));
                (f, info)
            });
            let _ = tx.send(res.collect());
            ctx.request_repaint();
        });
        self.ed.playing = false;
        self.ed.audio = None;
        self.ed.video = None;
        self.opening = Some((rx, append));
        self.tab = Tab::Editor;
    }

    /// Finish opening clips once their details have been read in the background.
    fn poll_opening(&mut self) {
        let Some((rx, append)) = &self.opening else { return };
        let append = *append;
        let res = match rx.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(_) => Vec::new(),
        };
        self.opening = None;
        if !append {
            self.ed.tl = Timeline::default();
            self.ed.playhead = 0.0;
            self.ed.zoom = 1.0;
            self.ed.view_start = 0.0;
            self.ed.mark_in = None;
            self.ed.mark_out = None;
            self.ed.texture = None;
            if !self.ed.export.lock().unwrap().running {
                self.ed.export_of = None; // that export is done with
            }
        }
        for (f, info) in res {
            let r = info.map_err(anyhow::Error::msg).and_then(|i| self.ed.tl.add_probed(&f, i));
            if let Err(e) = r {
                self.msg(format!("{e:#}"), true);
            }
        }
        self.ed.volumes = self.ed.tl.default_volumes();
        self.ed.muted_from = vec![None; self.ed.volumes.len()];
        // keep System/Mic as separate tracks on export by default, so they stay editable
        self.ed.separate_tracks = self.ed.tl.audio_tracks().len() > 1;
        self.ed.last_req = None;
    }
}

fn spawn_detect(cfg: &Config, detect: Detect, ctx: egui::Context) {
    let dir = cfg.ffmpeg_dir.clone();
    *detect.lock().unwrap() = None;
    std::thread::spawn(move || {
        let r = Tools::locate(&dir).map_err(|e| e.to_string()).map(|t| {
            let enc = ffmpeg::detect_encoders(&t);
            (t, enc)
        });
        *detect.lock().unwrap() = Some(r);
        ctx.request_repaint();
    });
}

type FrameSlot = Arc<Mutex<Option<(u64, egui::ColorImage)>>>;

/// Decodes preview frames off the UI thread; only the newest request matters.
fn spawn_preview_worker(detect: Detect, ctx: egui::Context) -> (Sender<FrameReq>, FrameSlot) {
    let (tx, rx) = unbounded::<FrameReq>();
    let slot: FrameSlot = Arc::new(Mutex::new(None));
    let out = slot.clone();
    std::thread::spawn(move || {
        while let Ok(mut req) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                req = newer;
            }
            let tools = match detect.lock().unwrap().clone() {
                Some(Ok((t, _))) => t,
                _ => continue,
            };
            let (file, t, generation, w, h) = req;
            if let Ok(img) = ffmpeg::frame_rgba(&tools, &file, t, w, h) {
                let ci = crate::preview_video::opaque_image(img.width() as usize, img.height() as usize, img.into_raw());
                *out.lock().unwrap() = Some((generation, ci));
                ctx.request_repaint();
            }
        }
    });
    (tx, slot)
}

fn fmt_time(t: f64) -> String {
    let t = t.max(0.0);
    format!("{}:{:05.2}", (t / 60.0) as u64, t % 60.0)
}

fn fmt_duration(t: f64) -> String {
    let t = t.round() as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

/// A replay length: "30 s", "2 min".
pub fn fmt_len(secs: u32) -> String {
    if secs >= 60 && secs.is_multiple_of(60) { format!("{} min", secs / 60) } else { format!("{secs} s") }
}

fn fmt_size(b: u64) -> String {
    if b >= 1 << 30 { format!("{:.2} GB", b as f64 / (1u64 << 30) as f64) } else { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) }
}

/// Ask GitHub for a newer release. `manual` = the user clicked "Check now" (show errors).
fn run_update_check(update: &Arc<Mutex<UpdateState>>, ctx: &egui::Context, manual: bool) {
    let res = updater::check();
    let mut st = update.lock().unwrap();
    // never interrupt a download / install in progress
    if matches!(*st, UpdateState::Downloading { .. } | UpdateState::Ready(_)) {
        return;
    }
    *st = match res {
        Ok(Some(rel)) => UpdateState::Available(rel),
        Ok(None) => {
            if manual {
                UpdateState::UpToDate
            } else {
                UpdateState::Idle
            }
        }
        Err(e) => {
            if manual {
                UpdateState::Failed(e)
            } else {
                UpdateState::Idle
            }
        }
    };
    drop(st);
    ctx.request_repaint();
}

/// Where a clip goes when renamed to `new_name`: the date/time (and _edit) are kept so it still
/// sorts and shows the right date.
fn renamed_path(old: &Path, new_name: &str) -> Result<PathBuf, String> {
    let name = winutil::file_safe_name(new_name);
    if name.is_empty() {
        return Err("Type a name first.".into());
    }
    let parsed = record::parse_clip_name(old);
    let when = parsed.when.or_else(|| {
        let m = std::fs::metadata(old).and_then(|m| m.modified()).ok()?;
        Some(chrono::DateTime::<chrono::Local>::from(m).naive_local())
    });
    let stamp = when.map(|w| w.format("_%Y-%m-%d_%H-%M-%S").to_string()).unwrap_or_default();
    let ext = old.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
    Ok(old.with_file_name(format!("{name}{stamp}{}.{ext}", if parsed.edited { "_edit" } else { "" })))
}

/// Icon button in the navigation rail. The current page gets a raised tile and an accent-coloured marker.
fn nav_button(ui: &mut egui::Ui, glyph: &str, font: egui::FontId, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::click());
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 10.0, theme::raised());
        // marker on the rail's left edge
        let x = ui.max_rect().left() - 16.0;
        p.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x, rect.top() + 10.0), egui::pos2(x + 3.0, rect.bottom() - 10.0)),
            2.0,
            theme::accent(),
        );
    } else if resp.hovered() {
        p.rect_filled(rect, 10.0, theme::surface2());
    }
    let col = if on || resp.hovered() { theme::text() } else { theme::muted() };
    p.text(rect.center(), egui::Align2::CENTER_CENTER, glyph, font, col);
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn open_path(p: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(p).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(p).spawn();
}

fn reveal_path(p: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", p.display())).spawn();
    }
    #[cfg(not(windows))]
    if let Some(d) = p.parent() {
        open_path(d)
    }
}

impl eframe::App for ClipApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events();
        self.retry_audio_start();
        self.pause_while_screen_off();
        self.delete_originals();
        if self.cfg.auto_monitor && self.rec.is_some() && !self.auto_stop {
            self.follow_game_monitor();
            ctx.request_repaint_after(Duration::from_secs(2)); // keep checking, even in the tray
        }
        // No periodic redraws: recorder events and hotkeys wake the UI themselves.
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();

        // With G-SYNC / FreeSync on for windowed apps, the monitor refreshes only as often as the
        // focused window draws. Kept only redraws when something changes, so once the cursor left
        // its window the whole screen (cursor included) dropped to a few frames a second. While
        // Kept has focus, keep drawing every refresh so the display stays at full rate. It stops
        // as soon as another window (like a game) has focus, or Kept is minimized or in the tray.
        let (focused, minimized) = ui.ctx().input(|i| (i.viewport().focused, i.viewport().minimized));
        if focused == Some(true) && minimized != Some(true) {
            ui.ctx().request_repaint();
        }

        // Started at sign-in with --tray: eframe shows the window after its first frame, so keep
        // hiding it for a few frames.
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.ctx.request_repaint();
        }
        // Closing the window keeps Kept running in the tray (hotkeys keep working).
        if self.tray.is_some() && self.cfg.close_to_tray && ui.ctx().input(|i| i.viewport().close_requested()) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.cfg.tray_tip_shown {
                self.hide_to_tray();
            } else {
                // First time: explain where Kept went instead of silently vanishing.
                self.tray_notice = true;
            }
        }
        self.ui_tray_notice(ui);

        self.ui_nav_rail(ui);
        self.ui_top_bar(ui);
        self.ui_update_banner(ui);
        self.ui_status_bar(ui);

        self.poll_opening();
        // Fade (and nudge up) the page content for a moment whenever the tab changes.
        if self.tab != self.shown_tab {
            self.shown_tab = self.tab;
            self.hover = None;
            self.tab_changed = Some(Instant::now());
        }
        let fade = match self.tab_changed {
            Some(at) => {
                let k = (at.elapsed().as_secs_f32() / TAB_FADE_SECS).min(1.0);
                if k >= 1.0 {
                    self.tab_changed = None;
                } else {
                    self.ctx.request_repaint();
                }
                1.0 - (1.0 - k).powi(3) // ease out
            }
            None => 1.0,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::bg()).inner_margin(egui::Margin { left: 28, right: 28, top: 22, bottom: 12 }))
            .show(ui, |ui| {
                if fade < 1.0 {
                    ui.multiply_opacity(fade);
                    ui.add_space((1.0 - fade) * 10.0);
                }
                match self.tab {
                    Tab::Record => self.ui_record(ui),
                    Tab::Clips => self.ui_clips(ui),
                    Tab::Editor => self.ui_editor(ui),
                    Tab::Settings => self.ui_settings(ui),
                }
            });

        self.ui_delete_confirm(ui);
        self.ui_rename(ui);
        self.ui_toast(ui);

        if self.cfg != self.saved_cfg {
            let hotkeys_changed = self.cfg.hotkey_save_replay != self.saved_cfg.hotkey_save_replay
                || self.cfg.hotkey_toggle_record != self.saved_cfg.hotkey_toggle_record
                || self.cfg.hotkey_toggle_replay != self.saved_cfg.hotkey_toggle_replay;
            if self.cfg.ffmpeg_dir != self.saved_cfg.ffmpeg_dir {
                spawn_detect(&self.cfg, self.detect.clone(), self.ctx.clone());
            }
            if self.cfg.output_dir != self.saved_cfg.output_dir {
                self.refresh_clips();
            }
            self.cfg.save();
            self.saved_cfg = self.cfg.clone();
            self.settings_changed_at = Some(Instant::now());
            if hotkeys_changed && self.capturing_hotkey.is_none() {
                self.register_hotkeys();
            }
        }
        self.auto_restart_buffer();
    }

    fn on_exit(&mut self) {
        self.shutdown_capture();
    }
}

/// The part of the settings a running capture depends on. Everything else (hotkeys, startup,
/// tray, updates, clip naming, Follow my game) is cleared so changing it never restarts the buffer.
fn capture_settings(c: &Config) -> Config {
    let d = Config::default();
    Config {
        ffmpeg_dir: d.ffmpeg_dir,
        start_replay_on_launch: d.start_replay_on_launch,
        close_to_tray: d.close_to_tray,
        tray_tip_shown: d.tray_tip_shown,
        check_updates: d.check_updates,
        auto_monitor: d.auto_monitor,
        name_clips_after_game: d.name_clips_after_game,
        game_popup: d.game_popup,
        clips_in_folders: d.clips_in_folders,
        delete_original: d.delete_original,
        copy_export: d.copy_export,
        theme: d.theme,
        hotkey_save_replay: d.hotkey_save_replay,
        hotkey_toggle_record: d.hotkey_toggle_record,
        hotkey_toggle_replay: d.hotkey_toggle_replay,
        ..c.clone()
    }
}

#[cfg(test)]
mod naming_tests {
    use super::*;

    #[test]
    fn finds_clips_in_game_folders() {
        let dir = std::env::temp_dir().join(format!("kept_find_test_{}", std::process::id()));
        let shown = [
            ("Replay_2026-12-15_01-11-08.mp4", false),
            ("old.mp4", false),
            ("Deadlock/Deadlock_2026-12-15_01-11-08.mp4", false),
            ("Edited/Old_2026-12-15_01-11-08_edit.mp4", true),
            ("Edited/Deadlock/my montage.mp4", true),
        ];
        let hidden =
            ["Captures/other app.mp4", "Deadlock/Deadlock_2026-12-15_01-11-09.mp4.part", "Deadlock/deep/A_2026-12-15_01-11-08.mp4"];
        for f in shown.iter().map(|(f, _)| *f).chain(hidden) {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let mut got: Vec<(PathBuf, bool)> = find_clips(&dir).into_iter().map(|(p, _)| (p.clone(), is_edited(&p, &dir))).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        got.sort();
        let mut want: Vec<(PathBuf, bool)> = shown.iter().map(|(f, e)| (dir.join(f), *e)).collect();
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn rename_keeps_date_and_edit() {
        let p = Path::new("/c/Deadlock_2026-12-15_01-11-08.mp4");
        assert_eq!(renamed_path(p, "Insane flick").unwrap(), Path::new("/c/Insane flick_2026-12-15_01-11-08.mp4"));
        let e = Path::new("/c/Edited/Deadlock_2026-12-15_01-11-08_edit.mp4");
        assert_eq!(renamed_path(e, "Clutch: 1v5?").unwrap(), Path::new("/c/Edited/Clutch 1v5_2026-12-15_01-11-08_edit.mp4"));
        assert!(renamed_path(p, "  ").is_err());
        let n = record::parse_clip_name(Path::new("/c/Insane flick_2026-12-15_01-11-08.mp4"));
        assert_eq!(n.name, "Insane flick");
        assert!(n.when.is_some() && !n.edited);
        // names with underscores from other apps still parse
        assert_eq!(record::parse_clip_name(Path::new("/c/my_clip.mp4")).name, "my_clip");
    }
}
