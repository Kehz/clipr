use crate::audio::{self, Kind};
use crate::config::{AudioLayout, CaptureTarget, Config};
use crate::editor::{self, ExportOpts, SharedExport, SizeMode, Timeline};
use crate::ffmpeg::{self, Tools};
use crate::recorder::{Event, Recorder};
use crate::tray::{Tray, TrayCmd};
use crate::updater::{self, Release};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use crate::winutil;
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, RichText};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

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

const HOTKEY_NAMES: [(&str, Action); 3] = [
    ("Save replay", Action::SaveReplay),
    ("Start / stop recording", Action::ToggleRecord),
    ("Turn replay buffer on / off", Action::ToggleReplay),
];

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading { rel: Release, done: Arc<AtomicU64>, cancel: Arc<AtomicBool> },
    /// Downloaded; the UI thread starts the installer and quits.
    Ready(PathBuf),
    Failed(String),
}

type Detect = Arc<Mutex<Option<Result<(Tools, Vec<String>), String>>>>;

struct ClipEntry {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    selected: bool,
    /// Made with the editor (lives in the Edited folder, or named *_edit).
    edited: bool,
}

/// Subfolder of the clips folder that editor exports go to.
const EDITED_DIR: &str = "Edited";

fn is_edited(path: &Path, clips_dir: &Path) -> bool {
    let in_edited_dir = path.parent().is_some_and(|d| d == clips_dir.join(EDITED_DIR));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    in_edited_dir || stem.contains("_edit")
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Playhead,
    In,
    Out,
    /// Dragging across the bar to select a region; `anchor` is where the drag began.
    Select { anchor: f64 },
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
    req_tx: Sender<(PathBuf, f64, u64)>,
    frame: Arc<Mutex<Option<(u64, egui::ColorImage)>>>,
    texture: Option<egui::TextureHandle>,
    frame_gen: u64,
    shown_gen: u64,
    last_req: Option<(usize, f64)>,
    // timeline thumbnails (per source file), filled by background threads
    thumbs: Arc<Mutex<std::collections::HashMap<PathBuf, Option<egui::ColorImage>>>>,
    thumb_tex: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    /// What the current timeline drag is moving.
    drag: Option<Drag>,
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
    out_devices: Vec<String>,
    in_devices: Vec<String>,
    // clips + editor
    clips: Vec<ClipEntry>,
    /// Clips waiting for the user to confirm deletion.
    pending_delete: Option<Vec<PathBuf>>,
    /// Which sub-tab of Clips is showing: false = Recordings, true = Edited.
    clips_edited_view: bool,
    /// When the current manual recording started (for the REC timer).
    rec_started: Option<Instant>,
    /// Log length when the user dismissed the error box (older errors stay hidden).
    errors_dismissed: usize,
    thumbs: crate::thumbs::Thumbs,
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
    /// Shown once, the first time closing the window sends Clipr to the tray.
    tray_notice: bool,
    // updates
    update: Arc<Mutex<UpdateState>>,
    update_hidden: bool,
}

impl ClipApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        let cfg = Config::load();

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

        // Tray icon (+ a second copy of Clipr asking us to show ourselves).
        let (tray_tx, tray_rx) = unbounded::<TrayCmd>();
        let tray = Tray::new(tray_tx.clone(), ctx.clone());
        {
            let ctx = ctx.clone();
            winutil::on_second_instance(move || {
                let _ = tray_tx.send(TrayCmd::Show);
                ctx.request_repaint();
            });
        }
        // Keep the startup entry pointing at this exe if Clipr was moved/updated.
        let registered = winutil::autostart_registered();
        let autostart = registered.is_some();
        if autostart && registered != winutil::autostart_command() {
            let _ = winutil::set_autostart(true);
        }
        let hide_frames = if start_hidden && tray.is_some() { 3 } else { 0 };

        // Look for updates shortly after startup, then twice a day (Clipr can run for days in the tray).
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
            hk_error: None,
            windows: Vec::new(),
            out_devices: audio::list_devices(Kind::System),
            in_devices: audio::list_devices(Kind::Mic),
            clips: Vec::new(),
            pending_delete: None,
            clips_edited_view: false,
            rec_started: None,
            errors_dismissed: 0,
            thumbs,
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
                thumbs: Arc::new(Mutex::new(std::collections::HashMap::new())),
                thumb_tex: std::collections::HashMap::new(),
                drag: None,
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
        };
        app.register_hotkeys();
        app.refresh_clips();
        if app.cfg.start_replay_on_launch {
            app.pending_autostart();
        }
        app
    }

    fn pending_autostart(&mut self) {
        // Encoders may still be detecting; poll for up to ~10 s from `logic`.
        self.msg("Starting replay buffer…", false);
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
        self.log.push((Instant::now(), s.into(), err));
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
                    Err(_) => errors.push(format!("{s} is already used by another app (NVIDIA/AMD overlays often use Alt+F9/F10). Pick another in Settings.")),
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
                if self.replay_running() { self.stop_capture() } else { self.start_replay() }
            }
        }
    }

    // ---------------------------------------------------------------- capture control

    fn replay_running(&self) -> bool {
        self.rec.is_some() && !self.auto_stop
    }

    fn manual_running(&self) -> bool {
        self.rec.as_ref().is_some_and(|r| r.is_manual())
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
        match Recorder::start(tools, self.cfg.clone(), encoder.clone(), self.events_tx.clone()) {
            Ok(r) => {
                self.rec = Some(r);
                self.msg(format!("Capture started ({encoder})."), false);
                true
            }
            Err(e) => {
                self.msg(format!("Couldn't start capture: {e:#}"), true);
                false
            }
        }
    }

    fn start_replay(&mut self) {
        if self.rec.is_some() {
            // Already capturing for a manual recording: just keep it running afterwards.
            self.auto_stop = false;
            self.msg("Replay buffer on.", false);
            return;
        }
        self.auto_stop = false;
        if self.start_recorder() {
            self.msg(format!("Replay buffer on: last {} s kept.", self.cfg.replay_seconds), false);
        }
    }

    fn save_replay(&mut self) {
        match &self.rec {
            Some(r) if !self.auto_stop => {
                r.save_replay();
                self.msg("Saving replay…", false);
            }
            _ => self.msg("Replay buffer is off; turn it on first.", true),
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
                self.auto_stop = true;
                if !self.start_recorder() {
                    self.auto_stop = false;
                    return;
                }
            }
            self.rec.as_ref().unwrap().begin_manual();
            self.rec_started = Some(Instant::now());
            winutil::beep();
        }
    }

    fn stop_capture(&mut self) {
        if let Some(r) = self.rec.take() {
            r.shutdown();
            self.stopping = Some(r);
            self.auto_stop = false;
            self.msg("Capture stopped.", false);
        }
    }

    fn handle_events(&mut self) {
        while let Ok(e) = self.events_rx.try_recv() {
            match e {
                Event::Info(s) if s == "__autostart" => self.start_replay(),
                Event::Info(s) => self.msg(s, false),
                Event::Error(s) => self.msg(s, true),
                Event::ClipSaved(p) => {
                    winutil::beep();
                    self.msg(format!("Saved {}", p.display()), false);
                    self.last_saved = Some(p);
                    self.refresh_clips();
                }
                Event::Stopped => {
                    if self.stopping.take().is_none() {
                        // The active recorder died on its own.
                        self.rec = None;
                        self.auto_stop = false;
                    }
                }
            }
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
        let accent = Color32::from_rgb(70, 130, 220);
        egui::Panel::top("update").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| match &show {
                Show::Available(rel) => {
                    ui.label(RichText::new(format!("Clipr {} is available", rel.version)).strong().color(accent));
                    ui.label(RichText::new(format!("(you have {})", updater::current_version())).weak());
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
                            let b = if busy { b.on_disabled_hover_text("Finish your recording first.") } else { b.on_hover_text("Downloads the update, closes Clipr, installs it and opens the new version.") };
                            if b.clicked() {
                                self.start_update();
                            }
                        } else if ui.button("Download").on_hover_text("Opens the release page. Use the setup .exe to get automatic updates.").clicked() {
                            updater::open_url(&rel.page);
                        }
                    });
                }
                Show::Downloading(rel, done) => {
                    let total = rel.setup.as_ref().map(|s| s.1).unwrap_or(0).max(1);
                    ui.label(format!("Downloading Clipr {}…", rel.version));
                    let frac = (*done as f32 / total as f32).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).desired_width(220.0).text(format!("{:.0} / {:.0} MB", *done as f64 / 1e6, total as f64 / 1e6)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancel").clicked() {
                            if let UpdateState::Downloading { cancel, .. } = &*self.update.lock().unwrap() {
                                cancel.store(true, Ordering::Relaxed);
                            }
                        }
                    });
                }
                Show::Failed(e) => {
                    ui.label(RichText::new(format!("Update: {e}")).color(Color32::from_rgb(235, 110, 110)));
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

    fn ui_tray_notice(&mut self, ui: &mut egui::Ui) {
        if !self.tray_notice {
            return;
        }
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("tray_notice")).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.heading("Keep Clipr running?");
            ui.add_space(6.0);
            ui.label("Clipr can keep running in the system tray when you close the window, so your hotkeys and replay buffer keep working.");
            ui.add_space(4.0);
            ui.label(RichText::new("Click the tray icon to open Clipr again, or right-click it to quit. You can change this in Settings.").weak());
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Keep running in the tray").strong()).clicked() {
                    choice = Some(true);
                }
                if ui.button("Quit Clipr").clicked() {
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

    fn refresh_clips(&mut self) {
        let selected: Vec<PathBuf> = self.clips.iter().filter(|c| c.selected).map(|c| c.path.clone()).collect();
        let mut v = Vec::new();
        let dir = self.cfg.output_dir.clone();
        for folder in [dir.clone(), dir.join(EDITED_DIR)] {
            let Ok(rd) = std::fs::read_dir(&folder) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase();
                if !matches!(ext.as_str(), "mp4" | "mkv" | "mov" | "webm") {
                    continue;
                }
                if let Ok(m) = e.metadata() {
                    v.push(ClipEntry {
                        selected: selected.contains(&p),
                        edited: is_edited(&p, &dir),
                        path: p,
                        size: m.len(),
                        modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    });
                }
            }
        }
        v.sort_by(|a, b| b.modified.cmp(&a.modified));
        self.clips = v;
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
        if !append {
            self.ed.tl = Timeline::default();
            self.ed.playhead = 0.0;
            self.ed.mark_in = None;
            self.ed.mark_out = None;
        }
        for f in files {
            if let Err(e) = self.ed.tl.add_source(&tools, f) {
                self.msg(format!("{e:#}"), true);
            }
        }
        self.ed.volumes = self.ed.tl.default_volumes();
        self.ed.muted_from = vec![None; self.ed.volumes.len()];
        // keep System/Mic as separate tracks on export by default, so they stay editable
        self.ed.separate_tracks = self.ed.tl.audio_tracks().len() > 1;
        self.ed.last_req = None;
        self.tab = Tab::Editor;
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
fn spawn_preview_worker(detect: Detect, ctx: egui::Context) -> (Sender<(PathBuf, f64, u64)>, FrameSlot) {
    let (tx, rx) = unbounded::<(PathBuf, f64, u64)>();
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
            if let Ok(img) = ffmpeg::frame_at(&tools, &req.0, req.1, 360) {
                let size = [img.width() as usize, img.height() as usize];
                let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                *out.lock().unwrap() = Some((req.2, ci));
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

fn fmt_size(b: u64) -> String {
    if b >= 1 << 30 {
        format!("{:.2} GB", b as f64 / (1u64 << 30) as f64)
    } else {
        format!("{:.1} MB", b as f64 / (1u64 << 20) as f64)
    }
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
        Ok(None) => if manual { UpdateState::UpToDate } else { UpdateState::Idle },
        Err(e) => if manual { UpdateState::Failed(e) } else { UpdateState::Idle },
    };
    drop(st);
    ctx.request_repaint();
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
        // No periodic redraws: recorder events and hotkeys wake the UI themselves.
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_events();

        // Started at sign-in with --tray: eframe shows the window after its first frame, so keep
        // hiding it for a few frames.
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.ctx.request_repaint();
        }
        // Closing the window keeps Clipr running in the tray (hotkeys keep working).
        if self.tray.is_some() && self.cfg.close_to_tray && ui.ctx().input(|i| i.viewport().close_requested()) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.cfg.tray_tip_shown {
                self.hide_to_tray();
            } else {
                // First time: explain where Clipr went instead of silently vanishing.
                self.tray_notice = true;
            }
        }
        self.ui_tray_notice(ui);

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Clipr").size(20.0).strong());
                ui.add_space(12.0);
                for (t, name) in [(Tab::Record, "●  Record"), (Tab::Clips, "🎞  Clips"), (Tab::Settings, "⚙  Settings")] {
                    // the editor is opened from Clips, so Clips stays highlighted while editing
                    let active = self.tab == t || (t == Tab::Clips && self.tab == Tab::Editor);
                    let b = egui::Button::selectable(active, RichText::new(name).size(15.0)).min_size(egui::vec2(96.0, 28.0));
                    if ui.add(b).clicked() {
                        if t == Tab::Clips {
                            self.refresh_clips();
                        }
                        self.ed.playing = false;
                        self.ed.audio = None;
                        self.ed.video = None;
                        self.tab = t;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.manual_running() {
                        let secs = self.rec_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                        pill(ui, &format!("● REC {}:{:02}", secs / 60, secs % 60), Color32::from_rgb(200, 50, 50));
                        // redraw just in time for the timer's next second, not continuously
                        let ms = self.rec_started.map(|t| t.elapsed().as_millis() as u64 % 1000).unwrap_or(0);
                        ui.ctx().request_repaint_after(Duration::from_millis(1000 - ms + 5));
                    }
                    if self.replay_running() {
                        pill(ui, &format!("⟲ Buffer {}s", self.cfg.replay_seconds), Color32::from_rgb(40, 140, 80));
                    }
                });
            });
            ui.add_space(6.0);
        });

        self.ui_update_banner(ui);

        egui::Panel::bottom("status").show(ui, |ui| {
            if let Some((_, m, err)) = self.log.last() {
                let c = if *err { Color32::from_rgb(235, 110, 110) } else { ui.visuals().text_color() };
                ui.label(RichText::new(m.lines().next().unwrap_or("")).color(c)).on_hover_text(m.as_str());
            } else {
                ui.label("Ready.");
            }
        });

        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Record => self.ui_record(ui),
            Tab::Clips => self.ui_clips(ui),
            Tab::Editor => self.ui_editor(ui),
            Tab::Settings => self.ui_settings(ui),
        });

        self.ui_delete_confirm(ui);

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
            if hotkeys_changed && self.capturing_hotkey.is_none() {
                self.register_hotkeys();
            }
        }
    }

    fn on_exit(&mut self) {
        self.shutdown_capture();
    }
}

// ==================================================================== tabs

impl ClipApp {
    fn ui_record(&mut self, ui: &mut egui::Ui) {
        let green = Color32::from_rgb(80, 200, 120);
        let red = Color32::from_rgb(230, 70, 70);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(6.0);
            // ---- status card
            card(ui, |ui| {
                let det = self.detect.lock().unwrap().clone();
                match &det {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Getting ready…");
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(red, e);
                    }
                    Some(Ok(_)) => {
                        let (dot, text, col) = if self.manual_running() {
                            let secs = self.rec_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                            ("●", format!("Recording  {}:{:02}", secs / 60, secs % 60), red)
                        } else if self.replay_running() {
                            ("●", format!("Replay buffer on, keeping the last {} s", self.cfg.replay_seconds), green)
                        } else {
                            ("○", "Not capturing".to_string(), ui.visuals().weak_text_color())
                        };
                        ui.label(RichText::new(format!("{dot}  {text}")).size(18.0).color(col).strong());
                    }
                }
                ui.add_space(4.0);
                let target = match self.cfg.target {
                    CaptureTarget::Monitor => format!("Monitor {}", self.cfg.monitor_index + 1),
                    CaptureTarget::Window if self.cfg.window_title.is_empty() => "Window (none picked)".to_string(),
                    CaptureTarget::Window => format!("Window \"{}\"", self.cfg.window_title),
                };
                let mut audio = Vec::new();
                if self.cfg.record_system_audio {
                    audio.push("system audio");
                }
                if self.cfg.record_mic {
                    audio.push("mic");
                }
                let encoder = match &det {
                    Some(Ok((_, enc))) if self.cfg.encoder.is_empty() => ffmpeg::best_encoder(enc, self.cfg.codec)
                        .or_else(|| ffmpeg::best_encoder(enc, ffmpeg::Codec::H264))
                        .map(|e| encoder_label(&e).to_string())
                        .unwrap_or_else(|| "no encoder".into()),
                    _ => encoder_label(&self.cfg.encoder).to_string(),
                };
                ui.label(
                    RichText::new(format!(
                        "{target}  ·  {} fps  ·  {}  ·  {encoder}",
                        self.cfg.fps,
                        if audio.is_empty() { "no audio".to_string() } else { audio.join(" + ") }
                    ))
                    .weak(),
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Saving to {}", self.cfg.output_dir.display())).weak());
                    if ui.small_button("Open").clicked() {
                        let _ = std::fs::create_dir_all(&self.cfg.output_dir);
                        open_path(&self.cfg.output_dir);
                    }
                });
            });

            // ---- actions
            ui.add_space(10.0);
            let w = ((ui.available_width() - 20.0) / 3.0).clamp(160.0, 300.0);
            let mut act: Option<Action> = None;
            ui.horizontal(|ui| {
                let replay = self.replay_running();
                if action_button(ui, w, if replay { "Stop replay buffer" } else { "Start replay buffer" }, &self.cfg.hotkey_toggle_replay, true, None) {
                    act = Some(Action::ToggleReplay);
                }
                if action_button(ui, w, &format!("Save last {} s", self.cfg.replay_seconds), &self.cfg.hotkey_save_replay, replay, Some(Color32::from_rgb(40, 110, 70))) {
                    act = Some(Action::SaveReplay);
                }
                let rec = self.manual_running();
                if action_button(ui, w, if rec { "■  Stop recording" } else { "●  Start recording" }, &self.cfg.hotkey_toggle_record, true, rec.then_some(Color32::from_rgb(150, 40, 40))) {
                    act = Some(Action::ToggleRecord);
                }
            });
            if let Some(a) = act {
                self.run_action(a);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Replay length");
                ui.add(egui::Slider::new(&mut self.cfg.replay_seconds, 5..=600).suffix(" s"));
                if self.replay_running() {
                    ui.label(RichText::new("(applies when the buffer restarts)").weak().small());
                }
            });

            // ---- last clip
            if let Some(p) = self.last_saved.clone() {
                ui.add_space(10.0);
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some((tex, _)) = self.thumbs.get(ui.ctx(), &p) {
                            ui.add(egui::Image::new((tex.id(), egui::vec2(112.0, 63.0))).corner_radius(3.0));
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Last clip").weak().small());
                            ui.label(RichText::new(p.file_name().unwrap_or_default().to_string_lossy()).strong());
                            ui.horizontal(|ui| {
                                if ui.button("Edit").clicked() {
                                    self.open_in_editor(&[p.clone()], false);
                                }
                                if ui.button("Play").clicked() {
                                    open_path(&p);
                                }
                                if ui.button("Show in folder").clicked() {
                                    reveal_path(&p);
                                }
                            });
                        });
                    });
                });
            }

            // ---- problems
            if let Some(e) = &self.hk_error {
                ui.add_space(10.0);
                ui.colored_label(Color32::from_rgb(235, 170, 90), format!("Hotkey problem: {e}"));
            }
            let last_err = self.log.iter().enumerate().rev().find(|(_, (_, _, err))| *err).map(|(i, (_, m, _))| (i, m.clone()));
            if let Some((i, m)) = last_err.filter(|(i, _)| *i >= self.errors_dismissed) {
                ui.add_space(10.0);
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(red, RichText::new("Something went wrong").strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                self.errors_dismissed = i + 1;
                            }
                            if ui.small_button("Copy").clicked() {
                                ui.ctx().copy_text(m.clone());
                            }
                        });
                    });
                    let mut text = m.clone();
                    ui.add(egui::TextEdit::multiline(&mut text).desired_width(f32::INFINITY).desired_rows(3).font(egui::TextStyle::Monospace));
                });
            }

            ui.add_space(10.0);
            egui::CollapsingHeader::new(RichText::new("Log").weak()).default_open(false).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).show(ui, |ui| {
                    for (t, m, err) in &self.log {
                        let c = if *err { red } else { ui.visuals().weak_text_color() };
                        ui.label(RichText::new(format!("[{:>4}s ago] {m}", t.elapsed().as_secs())).color(c).monospace().small());
                    }
                });
            });
        });
    }

    fn ui_clips(&mut self, ui: &mut egui::Ui) {
        let n_rec = self.clips.iter().filter(|c| !c.edited).count();
        let n_ed = self.clips.len() - n_rec;
        // sub-tabs
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (edited, label, n) in [(false, "🎥  Recordings", n_rec), (true, "✂  Edited clips", n_ed)] {
                let b = egui::Button::selectable(self.clips_edited_view == edited, RichText::new(format!("{label}  ({n})")).size(14.0))
                    .min_size(egui::vec2(150.0, 26.0));
                if ui.add(b).clicked() && self.clips_edited_view != edited {
                    self.clips_edited_view = edited;
                    for c in &mut self.clips {
                        c.selected = false; // selections belong to the sub-tab they were made in
                    }
                }
            }
        });
        ui.add_space(2.0);

        ui.horizontal(|ui| {
            if ui.button("⟳ Refresh").clicked() {
                self.refresh_clips();
            }
            if ui.button("Open folder").clicked() {
                let _ = std::fs::create_dir_all(&self.cfg.output_dir);
                open_path(&self.cfg.output_dir);
            }
            let view = self.clips_edited_view;
            let sel: Vec<PathBuf> = self.clips.iter().filter(|c| c.selected && c.edited == view).map(|c| c.path.clone()).collect();
            if ui.add_enabled(sel.len() >= 2, egui::Button::new(format!("Merge {} selected in editor", sel.len()))).clicked() {
                // oldest first feels natural for merging
                let mut merge = sel.clone();
                merge.reverse();
                self.open_in_editor(&merge, false);
            }
            let n_sel = sel.len();
            if ui.add_enabled(n_sel > 0, egui::Button::new(format!("🗑 Delete {n_sel} selected"))).clicked() {
                self.pending_delete = Some(sel.clone());
            }
            if ui.button("Open other file…").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mkv", "mov", "webm", "ts"]).pick_files() {
                    self.open_in_editor(&files, false);
                }
            }
        });
        ui.separator();
        let mut open: Option<PathBuf> = None;
        let mut delete: Option<PathBuf> = None;

        let edited = self.clips_edited_view;
        if (if edited { n_ed } else { n_rec }) == 0 {
            ui.add_space(12.0);
            ui.label(RichText::new(if edited {
                "Nothing yet. Clips you export from the editor show up here."
            } else {
                "No recordings yet. Start the replay buffer on the Record tab."
            }).weak());
        } else {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let thumbs = &self.thumbs;
                egui::Grid::new(if edited { "clips_edited" } else { "clips_rec" }).striped(true).num_columns(7).spacing([10.0, 6.0]).show(ui, |ui| {
                    for c in self.clips.iter_mut().filter(|c| c.edited == edited) {
                        clip_row(ui, thumbs, c, &mut open, &mut delete);
                    }
                });
            });
        }
        if let Some(p) = open {
            self.open_in_editor(&[p], false);
        }
        if let Some(p) = delete {
            self.pending_delete = Some(vec![p]);
        }
    }

    /// "Delete these clips?" dialog. Clips go to the Recycle Bin so a mistake can be undone.
    fn ui_delete_confirm(&mut self, ui: &mut egui::Ui) {
        let Some(paths) = self.pending_delete.clone() else { return };
        let total: u64 = paths.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
        let mut choice: Option<bool> = None;
        let modal = egui::Modal::new(egui::Id::unique("delete_confirm")).show(ui.ctx(), |ui| {
            ui.set_max_width(460.0);
            let what = if paths.len() == 1 { "this clip".to_string() } else { format!("these {} clips", paths.len()) };
            ui.heading(format!("Delete {what}?"));
            ui.add_space(6.0);
            for p in paths.iter().take(8) {
                ui.label(format!("• {}", p.file_name().unwrap_or_default().to_string_lossy()));
            }
            if paths.len() > 8 {
                ui.label(format!("…and {} more", paths.len() - 8));
            }
            ui.add_space(6.0);
            ui.label(format!("{} will be moved to the Recycle Bin (you can restore from there).", fmt_size(total)));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Move to Recycle Bin").strong()).fill(Color32::from_rgb(150, 40, 40))).clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => {
                self.pending_delete = None;
                match trash::delete_all(&paths) {
                    Ok(()) => {
                        for p in &paths {
                            self.thumbs.forget(p);
                        }
                        // Don't leave the editor pointing at files that are gone.
                        if self.ed.tl.sources.iter().any(|s| paths.contains(&s.file)) {
                            self.ed.tl = Timeline::default();
                            self.ed.playing = false;
                            self.ed.audio = None;
                        self.ed.video = None;
                            self.ed.mark_in = None;
                            self.ed.mark_out = None;
                        }
                        if self.last_saved.as_ref().is_some_and(|p| paths.contains(p)) {
                            self.last_saved = None;
                        }
                        let n = paths.len();
                        self.msg(format!("Moved {n} clip{} ({}) to the Recycle Bin.", if n == 1 { "" } else { "s" }, fmt_size(total)), false);
                    }
                    Err(e) => self.msg(format!("Couldn't delete: {e}. Is the clip open in another program?"), true),
                }
                self.refresh_clips();
            }
            Some(false) => self.pending_delete = None,
            None => {}
        }
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let label_w = 170.0;
        let mut set_clicked = None;
        let mut check_now = false;
        let mut clear_clicked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            // keep a readable column on wide windows
            let width = ui.available_width().min(780.0);
            ui.vertical(|ui| {
                ui.set_max_width(width);
                let c = &mut self.cfg;

                section(ui, "General", |ui| {
                    egui::Grid::new("general").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Save clips to");
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(c.output_dir.display().to_string()).monospace());
                            if ui.button("Change…").clicked() {
                                if let Some(d) = rfd::FileDialog::new().set_directory(&c.output_dir).pick_folder() {
                                    c.output_dir = d;
                                }
                            }
                        });
                        ui.end_row();
                        ui.label("Startup");
                        ui.vertical(|ui| {
                            let mut on = self.autostart;
                            if ui.checkbox(&mut on, "Start Clipr when I sign in to Windows").on_hover_text("Starts quietly in the system tray, with no window.").changed() {
                                match winutil::set_autostart(on) {
                                    Ok(()) => {
                                        self.autostart = on;
                                        self.autostart_error = None;
                                    }
                                    Err(e) => self.autostart_error = Some(e),
                                }
                            }
                            if let Some(e) = &self.autostart_error {
                                ui.label(RichText::new(e).color(Color32::from_rgb(235, 110, 110)));
                            }
                            ui.checkbox(&mut c.start_replay_on_launch, "Start the replay buffer when Clipr opens");
                            if self.autostart && !c.start_replay_on_launch {
                                ui.label(RichText::new("Tip: turn this on too, so clips are ready as soon as you sign in.").weak().small());
                            }
                        });
                        ui.end_row();
                        ui.label("Closing the window");
                        ui.vertical(|ui| {
                            ui.add_enabled(self.tray.is_some(), egui::Checkbox::new(&mut c.close_to_tray, "Keep Clipr running in the system tray"));
                            ui.label(RichText::new("Hotkeys keep working. Right-click the tray icon to quit.").weak().small());
                        });
                        ui.end_row();
                        ui.label("Updates");
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(format!("Version {}", updater::current_version()));
                                let checking = matches!(*self.update.lock().unwrap(), UpdateState::Checking);
                                if ui.add_enabled(!checking, egui::Button::new("Check now")).clicked() {
                                    check_now = true;
                                }
                                let status = match &*self.update.lock().unwrap() {
                                    UpdateState::Checking => Some(("Checking…".to_string(), None)),
                                    UpdateState::UpToDate => Some(("You're up to date.".to_string(), None)),
                                    UpdateState::Available(r) => Some((format!("Version {} is available (see the bar at the top).", r.version), None)),
                                    UpdateState::Failed(e) => Some((e.clone(), Some(Color32::from_rgb(235, 110, 110)))),
                                    _ => None,
                                };
                                if let Some((t, c)) = status {
                                    let mut rt = RichText::new(t).small();
                                    if let Some(c) = c { rt = rt.color(c) } else { rt = rt.weak() }
                                    ui.label(rt);
                                }
                            });
                            ui.checkbox(&mut c.check_updates, "Check for updates automatically");
                            if !updater::is_installed() {
                                ui.label(RichText::new("Installed with the setup program, Clipr can update itself. This copy can only link to the download.").weak().small());
                            }
                        });
                        ui.end_row();
                    });
                });

                section(ui, "Video", |ui| {
                    egui::Grid::new("video").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label("Capture");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut c.target, CaptureTarget::Monitor, "Full monitor");
                            ui.selectable_value(&mut c.target, CaptureTarget::Window, "Single window");
                        });
                        ui.end_row();
                        match c.target {
                            CaptureTarget::Monitor => {
                                ui.label("Monitor");
                                let mut n = c.monitor_index + 1;
                                ui.add(egui::DragValue::new(&mut n).range(1..=8).prefix("Monitor "));
                                c.monitor_index = n - 1;
                                ui.end_row();
                            }
                            CaptureTarget::Window => {
                                ui.label("Window");
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_id_salt("win")
                                        .width(340.0)
                                        .selected_text(if c.window_title.is_empty() { "Pick a window…" } else { c.window_title.as_str() })
                                        .show_ui(ui, |ui| {
                                            for w in &self.windows {
                                                ui.selectable_value(&mut c.window_title, w.clone(), w);
                                            }
                                        });
                                    if ui.button("⟳").on_hover_text("Refresh window list").clicked() || self.windows.is_empty() {
                                        self.windows = winutil::list_windows();
                                    }
                                });
                                ui.end_row();
                            }
                        }
                        ui.label("Frame rate");
                        ui.horizontal(|ui| {
                            for f in [30, 60, 120] {
                                ui.selectable_value(&mut c.fps, f, format!("{f} fps"));
                            }
                        });
                        ui.end_row();
                        ui.label("Resolution");
                        ui.horizontal(|ui| {
                            for h in [0, 1440, 1080, 720] {
                                ui.selectable_value(&mut c.output_height, h, if h == 0 { "Native".to_string() } else { format!("{h}p") });
                            }
                        });
                        ui.end_row();
                        ui.label("Quality");
                        ui.horizontal(|ui| {
                            for (q, name) in [(18, "High"), (23, "Balanced"), (28, "Small files")] {
                                ui.selectable_value(&mut c.quality, q, name);
                            }
                            if ![18, 23, 28].contains(&c.quality) {
                                ui.label(RichText::new(format!("custom ({})", c.quality)).weak());
                            }
                        });
                        ui.end_row();
                        ui.label("Format");
                        let encs = match &*self.detect.lock().unwrap() {
                            Some(Ok((_, e))) => e.clone(),
                            _ => vec![],
                        };
                        ui.horizontal(|ui| {
                            for (codec, hint) in [
                                (ffmpeg::Codec::H264, "Plays everywhere"),
                                (ffmpeg::Codec::Hevc, "~35% smaller files. Plays in most players; Discord previews may not."),
                                (ffmpeg::Codec::Av1, "~45% smaller files. Needs a recent GPU (RTX 40 / RX 7000 / Arc)."),
                            ] {
                                let have = ffmpeg::best_encoder(&encs, codec).is_some();
                                let label = if have { codec.label().to_string() } else { format!("{} (n/a)", codec.label()) };
                                ui.add_enabled_ui(have || encs.is_empty(), |ui| {
                                    ui.selectable_value(&mut c.codec, codec, label).on_hover_text(hint)
                                });
                            }
                        });
                        ui.end_row();
                        ui.label("Mouse cursor");
                        ui.checkbox(&mut c.draw_mouse, "Show in recordings");
                        ui.end_row();
                    });
                });

                section(ui, "Audio", |ui| {
                    egui::Grid::new("audio").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.checkbox(&mut c.record_system_audio, RichText::new("System audio").strong());
                        ui.horizontal(|ui| {
                            device_combo(ui, "sysdev", &mut c.system_device, &self.out_devices, "Default output");
                            if ui.button("⟳").on_hover_text("Refresh devices").clicked() {
                                self.out_devices = audio::list_devices(Kind::System);
                                self.in_devices = audio::list_devices(Kind::Mic);
                            }
                        });
                        ui.end_row();
                        ui.label("      Volume");
                        ui.add_enabled(c.record_system_audio, egui::Slider::new(&mut c.system_volume, 0..=200).suffix("%"));
                        ui.end_row();

                        ui.checkbox(&mut c.record_mic, RichText::new("Microphone").strong());
                        device_combo(ui, "micdev", &mut c.mic_device, &self.in_devices, "Default microphone");
                        ui.end_row();
                        ui.label("      Volume");
                        ui.add_enabled(c.record_mic, egui::Slider::new(&mut c.mic_volume, 0..=400).suffix("%"));
                        ui.end_row();
                        ui.label("      Noise suppression");
                        ui.add_enabled(c.record_mic, egui::Checkbox::new(&mut c.mic_noise_suppression, "Remove background noise"));
                        ui.end_row();

                        if c.record_system_audio && c.record_mic {
                            ui.label("Tracks");
                            ui.horizontal(|ui| {
                                ui.selectable_value(&mut c.audio_layout, AudioLayout::Separate, "Separate (mix + system + mic)");
                                ui.selectable_value(&mut c.audio_layout, AudioLayout::Mixed, "One mixed track");
                            });
                            ui.end_row();
                        }
                    });
                });

                section(ui, "Hotkeys", |ui| {
                    egui::Grid::new("hk").num_columns(3).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                        for (i, (name, _)) in HOTKEY_NAMES.iter().enumerate() {
                            ui.label(*name);
                            let current = match i {
                                0 => &c.hotkey_save_replay,
                                1 => &c.hotkey_toggle_record,
                                _ => &c.hotkey_toggle_replay,
                            };
                            if self.capturing_hotkey == Some(i) {
                                let m = ui.input(|inp| inp.modifiers);
                                let mut held = String::new();
                                if m.ctrl { held += "Ctrl+"; }
                                if m.alt { held += "Alt+"; }
                                if m.shift { held += "Shift+"; }
                                let t = if held.is_empty() { "Press a key combo… (Esc cancels)".to_string() } else { format!("{held}…") };
                                ui.label(RichText::new(t).color(Color32::from_rgb(240, 200, 80)));
                            } else {
                                ui.add(egui::Label::new(RichText::new(if current.is_empty() { "(none)" } else { current.as_str() }).monospace().strong()));
                            }
                            ui.horizontal(|ui| {
                                if ui.button("Change").clicked() {
                                    set_clicked = Some(i);
                                }
                                if ui.button("Clear").clicked() {
                                    clear_clicked = Some(i);
                                }
                            });
                            ui.end_row();
                        }
                    });
                    if let Some(e) = &self.hk_error {
                        ui.colored_label(Color32::from_rgb(235, 170, 90), e);
                    }
                });

                ui.add_space(10.0);
                egui::CollapsingHeader::new(RichText::new("Advanced").size(16.0)).default_open(false).show(ui, |ui| {
                    card(ui, |ui| {
                        egui::Grid::new("adv").num_columns(2).min_col_width(label_w).spacing([12.0, 8.0]).show(ui, |ui| {
                            ui.label("FFmpeg folder");
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut c.ffmpeg_dir).hint_text("automatic").desired_width(300.0));
                                if ui.button("Browse…").clicked() {
                                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                                        c.ffmpeg_dir = d.display().to_string();
                                    }
                                }
                            });
                            ui.end_row();
                            ui.label("Video encoder");
                            let encs = match &*self.detect.lock().unwrap() {
                                Some(Ok((_, e))) => e.clone(),
                                _ => vec![],
                            };
                            egui::ComboBox::from_id_salt("enc")
                                .selected_text(if c.encoder.is_empty() { "Automatic".to_string() } else { encoder_label(&c.encoder).to_string() })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut c.encoder, String::new(), "Automatic");
                                    for e in encs {
                                        ui.selectable_value(&mut c.encoder, e.clone(), encoder_label(&e));
                                    }
                                });
                            ui.end_row();
                            ui.label("Quality (custom)");
                            ui.add(egui::Slider::new(&mut c.quality, 15..=35).text("lower = better, bigger files"));
                            ui.end_row();
                            ui.label("Audio bitrate");
                            ui.horizontal(|ui| {
                                for b in [128, 160, 192, 256, 320] {
                                    ui.selectable_value(&mut c.audio_bitrate_k, b, format!("{b}k"));
                                }
                            });
                            ui.end_row();
                        });
                    });
                });
                if self.rec.is_some() {
                    ui.add_space(8.0);
                    ui.label(RichText::new("Capture settings apply the next time the buffer or a recording starts.").weak());
                }
                ui.add_space(16.0);
            });
        });
        if let Some(i) = clear_clicked {
            *hotkey_slot(&mut self.cfg, i) = String::new();
        }
        if check_now {
            self.check_updates_now();
        }
        if let Some(i) = set_clicked {
            self.capturing_hotkey = Some(i);
            self.unregister_hotkeys(); // otherwise Windows swallows the combo
        }

        // Hotkey capture
        if let Some(i) = self.capturing_hotkey {
            let mut done: Option<Option<String>> = None;
            ui.input(|inp| {
                for e in &inp.events {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
                        use egui::Key as K;
                        // Modifier keys arrive as their own key presses: keep waiting for the main key.
                        if matches!(
                            key,
                            K::ShiftLeft | K::ShiftRight | K::ControlLeft | K::ControlRight | K::AltLeft | K::AltRight | K::SuperLeft | K::SuperRight
                        ) {
                            continue;
                        }
                        if *key == egui::Key::Escape {
                            done = Some(None);
                            break;
                        }
                        let mut parts = Vec::new();
                        if modifiers.ctrl {
                            parts.push("Ctrl".to_string());
                        }
                        if modifiers.alt {
                            parts.push("Alt".to_string());
                        }
                        if modifiers.shift {
                            parts.push("Shift".to_string());
                        }
                        parts.push(key.name().to_string());
                        done = Some(Some(parts.join("+")));
                        break;
                    }
                }
            });
            if let Some(res) = done {
                if let Some(s) = res {
                    if HotKey::from_str(&s).is_ok() {
                        *hotkey_slot(&mut self.cfg, i) = s;
                    } else {
                        self.msg(format!("\"{s}\" can't be used as a global hotkey."), true);
                    }
                }
                self.capturing_hotkey = None;
                self.register_hotkeys();
            }
        }
    }
}

/// One row of the Clips list.
fn clip_row(ui: &mut egui::Ui, thumbs: &crate::thumbs::Thumbs, c: &mut ClipEntry, open: &mut Option<PathBuf>, delete: &mut Option<PathBuf>) {
    ui.checkbox(&mut c.selected, "");
    // thumbnail (bigger preview on hover)
    let size = egui::vec2(96.0, 54.0);
    match thumbs.get(ui.ctx(), &c.path) {
        Some((tex, _)) => {
            let r = ui.add(egui::Image::new((tex.id(), size)).corner_radius(3.0).sense(egui::Sense::click()));
            if r.clicked() {
                *open = Some(c.path.clone());
            }
            r.on_hover_ui(|ui| {
                ui.add(egui::Image::new((tex.id(), tex.resolution_vec2() * 2.0)));
            });
        }
        None => {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            ui.painter().rect_filled(rect, 3.0, Color32::from_gray(40));
        }
    }
    ui.horizontal(|ui| {
        if c.edited {
            pill(ui, "EDITED", Color32::from_rgb(120, 80, 170));
        }
        ui.label(c.path.file_name().unwrap_or_default().to_string_lossy());
    });
    ui.label(match thumbs.get(ui.ctx(), &c.path) {
        Some((_, d)) => RichText::new(fmt_duration(d)).monospace(),
        None => RichText::new("…").weak(),
    });
    ui.label(fmt_size(c.size));
    let age = c.modified.elapsed().map(|d| d.as_secs()).unwrap_or(0);
    ui.label(match age {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", age / 60),
        3600..=86399 => format!("{} h ago", age / 3600),
        _ => format!("{} d ago", age / 86400),
    });
    ui.horizontal(|ui| {
        if ui.button("Edit").clicked() {
            *open = Some(c.path.clone());
        }
        if ui.button("Play").clicked() {
            open_path(&c.path);
        }
        if ui.button("Show").clicked() {
            reveal_path(&c.path);
        }
        if ui.button("🗑").on_hover_text("Delete (moves to Recycle Bin)").clicked() {
            *delete = Some(c.path.clone());
        }
    });
    ui.end_row();
}

/// A titled card used to group settings.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).size(16.0).strong());
    ui.add_space(4.0);
    card(ui, add);
}

fn card(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .fill(ui.visuals().faint_bg_color)
        .inner_margin(egui::Margin::same(12))
        .corner_radius(6.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Small coloured status badge.
fn pill(ui: &mut egui::Ui, text: &str, fill: Color32) {
    egui::Frame::new().fill(fill).corner_radius(10.0).inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).color(Color32::WHITE).strong());
    });
}

/// Big button with its hotkey underneath. Returns true when clicked.
fn action_button(ui: &mut egui::Ui, width: f32, text: &str, hotkey: &str, enabled: bool, fill: Option<Color32>) -> bool {
    let mut clicked = false;
    ui.vertical(|ui| {
        ui.set_width(width);
        let mut b = egui::Button::new(RichText::new(text).size(16.0));
        if let (Some(f), true) = (fill, enabled) {
            b = b.fill(f);
        }
        clicked = ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, 48.0], b)).inner.clicked();
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(if hotkey.is_empty() { "no hotkey" } else { hotkey }).monospace().weak().small());
        });
    });
    clicked
}

fn encoder_label(e: &str) -> String {
    if e.is_empty() {
        return "Automatic".into();
    }
    let vendor = if e.ends_with("_nvenc") {
        "NVIDIA"
    } else if e.ends_with("_amf") {
        "AMD"
    } else if e.ends_with("_qsv") {
        "Intel"
    } else {
        "CPU"
    };
    format!("{} · {vendor}", ffmpeg::codec_of(e).label())
}

fn hotkey_slot(c: &mut Config, i: usize) -> &mut String {
    match i {
        0 => &mut c.hotkey_save_replay,
        1 => &mut c.hotkey_toggle_record,
        _ => &mut c.hotkey_toggle_replay,
    }
}

fn device_combo(ui: &mut egui::Ui, id: &str, value: &mut String, list: &[String], default: &str) {
    egui::ComboBox::from_id_salt(id)
        .width(300.0)
        .selected_text(if value.is_empty() { default } else { value.as_str() })
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), default);
            for d in list {
                ui.selectable_value(value, d.clone(), d);
            }
        });
}

// ==================================================================== editor

impl ClipApp {
    fn ui_editor(&mut self, ui: &mut egui::Ui) {
        if self.ed.tl.pieces.is_empty() {
            self.tab = Tab::Clips; // nothing to edit
            return;
        }
        // header: back to the list + what's being edited
        let mut back = false;
        ui.horizontal(|ui| {
            if ui.button(RichText::new("⬅  Back to clips").size(14.0)).clicked() {
                back = true;
            }
            ui.add_space(8.0);
            let names: Vec<String> = self.ed.tl.sources.iter().map(|s| s.file.file_name().unwrap_or_default().to_string_lossy().to_string()).collect();
            let title = match names.len() {
                1 => format!("Editing {}", names[0]),
                n => format!("Editing {n} clips merged"),
            };
            ui.label(RichText::new(title).strong()).on_hover_text(names.join("\n"));
        });
        ui.add_space(4.0);
        if back || ui.input(|i| i.key_pressed(egui::Key::Escape)) && self.ed.mark_in.is_none() && self.ed.mark_out.is_none() {
            self.ed.playing = false;
            self.ed.audio = None;
                        self.ed.video = None;
            self.refresh_clips();
            self.tab = Tab::Clips;
            return;
        }
        let total = self.ed.tl.duration();
        let ed = &mut self.ed;

        // --- playback clock: follows the audio actually played when there is audio
        if ed.playing {
            match &ed.audio {
                Some(a) => {
                    ed.playhead = a.position();
                    if a.finished() {
                        ed.playing = false;
                    }
                }
                None => ed.playhead += ed.last_tick.elapsed().as_secs_f64(),
            }
            if ed.playhead >= total {
                ed.playhead = total;
                ed.playing = false;
            }
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        ed.last_tick = Instant::now();
        ed.playhead = ed.playhead.clamp(0.0, total);

        // --- keyboard
        let fps = ed.tl.sources[0].info.fps.max(1.0);
        let mut want: Vec<&str> = Vec::new();
        if !ui.ctx().egui_wants_keyboard_input() {
            ui.input(|i| {
                let step = if i.modifiers.shift { 1.0 } else { 1.0 / fps };
                if i.key_pressed(egui::Key::ArrowLeft) {
                    ed.playhead -= step;
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    ed.playhead += step;
                }
                if i.key_pressed(egui::Key::Space) {
                    want.push("play");
                }
                if i.key_pressed(egui::Key::I) {
                    want.push("in");
                }
                if i.key_pressed(egui::Key::O) {
                    want.push("out");
                }
                if i.key_pressed(egui::Key::Delete) {
                    want.push("cut");
                }
                if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                    want.push(if i.modifiers.shift { "redo" } else { "undo" });
                }
                if i.modifiers.command && i.key_pressed(egui::Key::Y) {
                    want.push("redo");
                }
            });
        }

        // --- preview frame: continuous decode while playing, single frames when scrubbing
        if let (true, Some(v)) = (ed.playing, &ed.video) {
            if let Some(img) = v.frame_for(ed.playhead) {
                match &mut ed.texture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => ed.texture = Some(ui.ctx().load_texture("preview", img, egui::TextureOptions::LINEAR)),
                }
            }
            ed.last_req = None; // fetch an exact frame again once playback stops
        } else if let Some((piece, src_t)) = ed.tl.locate(ed.playhead.min(total - 0.001)) {
            let key = (piece, (src_t * 20.0).round() / 20.0);
            if ed.last_req != Some(key) {
                ed.last_req = Some(key);
                ed.frame_gen += 1;
                let file = ed.tl.sources[ed.tl.pieces[piece].src].file.clone();
                let _ = ed.req_tx.send((file, src_t, ed.frame_gen));
            }
        }
        if let Some((g, img)) = ed.frame.lock().unwrap().take() {
            if g > ed.shown_gen {
                ed.shown_gen = g;
                match &mut ed.texture {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => ed.texture = Some(ui.ctx().load_texture("preview", img, egui::TextureOptions::LINEAR)),
                }
            }
        }

        let avail = ui.available_size();
        let preview_h = (avail.y - 400.0).clamp(160.0, 560.0);
        ui.vertical_centered(|ui| {
            if let Some(t) = &ed.texture {
                let s = t.resolution_vec2();
                let scale = (preview_h / s.y).min(avail.x / s.x);
                ui.image((t.id(), s * scale));
            } else {
                ui.allocate_space(egui::vec2(avail.x, preview_h));
            }
        });

        // --- thumbnails: request any missing strips, upload finished ones
        for src in &ed.tl.sources {
            let mut map = ed.thumbs.lock().unwrap();
            if !map.contains_key(&src.file) {
                map.insert(src.file.clone(), None);
                let (file, dur, slot) = (src.file.clone(), src.info.duration, ed.thumbs.clone());
                let (det, ctx) = (self.detect.clone(), ui.ctx().clone());
                std::thread::spawn(move || {
                    let tools = match det.lock().unwrap().clone() {
                        Some(Ok((t, _))) => t,
                        _ => return,
                    };
                    let count = (dur.ceil() as u32).clamp(8, 80);
                    if let Ok(img) = ffmpeg::thumb_strip(&tools, &file, dur, count, 54) {
                        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                        slot.lock().unwrap().insert(file, Some(ci));
                        ctx.request_repaint();
                    }
                });
            } else if !ed.thumb_tex.contains_key(&src.file) {
                if let Some(Some(img)) = map.get_mut(&src.file).map(|o| o.take()) {
                    let tex = ui.ctx().load_texture(format!("thumbs:{}", src.file.display()), img, egui::TextureOptions::LINEAR);
                    ed.thumb_tex.insert(src.file.clone(), tex);
                }
            }
        }

        // --- timeline
        let bar_h = 64.0;
        let ruler_h = 18.0;
        let (full, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0 + bar_h + ruler_h), egui::Sense::click_and_drag());
        let rect = egui::Rect::from_min_max(egui::pos2(full.left() + 8.0, full.top() + 16.0), egui::pos2(full.right() - 8.0, full.top() + 16.0 + bar_h));
        let painter = ui.painter_at(full);
        let total_f = total.max(0.001);
        let x_of = |t: f64| rect.left() + (t / total_f) as f32 * rect.width();
        let t_of = |x: f32| (((x - rect.left()) / rect.width()) as f64 * total).clamp(0.0, total);
        let palette = [
            Color32::from_rgb(70, 110, 170),
            Color32::from_rgb(190, 120, 60),
            Color32::from_rgb(80, 160, 100),
            Color32::from_rgb(160, 90, 160),
        ];
        painter.rect_filled(rect, 4.0, Color32::from_gray(24));
        let offsets = ed.tl.piece_offsets();
        for (i, p) in ed.tl.pieces.iter().enumerate() {
            let r = egui::Rect::from_x_y_ranges(x_of(offsets[i])..=x_of(offsets[i] + p.len()), rect.y_range());
            let src = &ed.tl.sources[p.src];
            if let Some(tex) = ed.thumb_tex.get(&src.file) {
                // Tile thumbnails at their real aspect ratio (never stretched): each tile shows the
                // strip frame nearest to the time at its centre.
                let d = src.info.duration.max(0.001);
                let [tw, th] = tex.resolution();
                let aspect = src.info.width.max(1) as f32 / src.info.height.max(1) as f32;
                let frame_px = (th as f32 * aspect).round().max(1.0);
                let count = ((tw as f32 / frame_px).round() as usize).max(1);
                let tile_w = (r.height() * aspect).max(8.0);
                let piece_painter = painter.with_clip_rect(r.intersect(painter.clip_rect()));
                let mut x = r.left();
                while x < r.right() {
                    let center_x = (x + tile_w / 2.0).min(r.right());
                    let t_src = p.start + ((center_x - r.left()) / r.width().max(1.0)) as f64 * p.len();
                    let idx = ((t_src / d * count as f64) as usize).min(count - 1);
                    let uv = egui::Rect::from_min_max(
                        egui::pos2(idx as f32 / count as f32, 0.0),
                        egui::pos2((idx + 1) as f32 / count as f32, 1.0),
                    );
                    let tile = egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(tile_w, r.height()));
                    piece_painter.image(tex.id(), tile, uv, Color32::WHITE);
                    x += tile_w;
                }
            } else {
                painter.rect_filled(r, 0.0, palette[p.src % palette.len()].gamma_multiply(0.6));
            }
            // colour strip on the bottom edge shows which clip each piece came from
            let strip = egui::Rect::from_x_y_ranges(r.x_range(), (r.bottom() - 4.0)..=r.bottom());
            painter.rect_filled(strip, 0.0, palette[p.src % palette.len()]);
            if i > 0 {
                painter.line_segment([r.left_top(), r.left_bottom()], egui::Stroke::new(2.0, Color32::BLACK));
            }
        }
        painter.rect_stroke(rect, 4.0, egui::Stroke::new(1.0, Color32::from_gray(70)), egui::StrokeKind::Outside);

        // ruler
        let steps = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
        let step = steps.iter().copied().find(|s| (s / total_f) as f32 * rect.width() >= 70.0).unwrap_or(1200.0);
        let font = egui::FontId::proportional(11.0);
        let mut t = 0.0;
        while t <= total + 1e-6 {
            let x = x_of(t);
            painter.line_segment([egui::pos2(x, rect.bottom()), egui::pos2(x, rect.bottom() + 5.0)], egui::Stroke::new(1.0, Color32::from_gray(140)));
            let label = if step < 1.0 { format!("{}:{:04.1}", (t / 60.0) as u64, t % 60.0) } else { format!("{}:{:02}", (t / 60.0) as u64, (t % 60.0) as u64) };
            let anchor = if x - rect.left() < 20.0 {
                egui::Align2::LEFT_TOP
            } else if rect.right() - x < 20.0 {
                egui::Align2::RIGHT_TOP
            } else {
                egui::Align2::CENTER_TOP
            };
            painter.text(egui::pos2(x, rect.bottom() + 6.0), anchor, label, font.clone(), Color32::from_gray(150));
            let mut sub = 1;
            while sub < 5 {
                let st = t + step * sub as f64 / 5.0;
                if st > total { break; }
                let sx = x_of(st);
                painter.line_segment([egui::pos2(sx, rect.bottom()), egui::pos2(sx, rect.bottom() + 2.5)], egui::Stroke::new(1.0, Color32::from_gray(90)));
                sub += 1;
            }
            t += step;
        }

        // selection between IN and OUT
        let green = Color32::from_rgb(80, 220, 120);
        let red = Color32::from_rgb(240, 85, 85);
        if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
            let r = egui::Rect::from_x_y_ranges(x_of(a.min(b))..=x_of(a.max(b)), rect.y_range());
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(240, 70, 70, 80));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(2.0, Color32::from_rgba_unmultiplied(255, 120, 120, 200)), egui::StrokeKind::Inside);
        }
        // IN / OUT flags
        for (m, col, txt) in [(ed.mark_in, green, "IN"), (ed.mark_out, red, "OUT")] {
            if let Some(t) = m {
                let x = x_of(t);
                painter.line_segment([egui::pos2(x, rect.top() - 14.0), egui::pos2(x, rect.bottom())], egui::Stroke::new(3.0, col));
                let tag = painter.text(egui::pos2(if txt == "IN" { x + 3.0 } else { x - 3.0 }, rect.top() - 15.0),
                    if txt == "IN" { egui::Align2::LEFT_TOP } else { egui::Align2::RIGHT_TOP },
                    format!(" {txt} {} ", fmt_time(t)), egui::FontId::proportional(11.0), Color32::BLACK);
                painter.rect_filled(tag.expand(1.0), 2.0, col);
                painter.text(tag.left_top(), egui::Align2::LEFT_TOP, format!(" {txt} {} ", fmt_time(t)), egui::FontId::proportional(11.0), Color32::BLACK);
            }
        }
        // hover guide
        if let Some(h) = resp.hover_pos() {
            if ed.drag.is_none() && rect.x_range().contains(h.x) {
                painter.line_segment([egui::pos2(h.x, rect.top()), egui::pos2(h.x, rect.bottom())], egui::Stroke::new(1.0, Color32::from_white_alpha(90)));
                painter.text(egui::pos2(h.x, rect.bottom() - 6.0), egui::Align2::CENTER_BOTTOM, fmt_time(t_of(h.x)),
                    egui::FontId::proportional(11.0), Color32::from_white_alpha(200));
            }
        }
        // playhead: thick line, handle and time label
        let px = x_of(ed.playhead);
        painter.line_segment([egui::pos2(px, rect.top()), egui::pos2(px, rect.bottom())], egui::Stroke::new(3.0, Color32::WHITE));
        painter.add(egui::Shape::convex_polygon(
            vec![egui::pos2(px - 7.0, rect.top() - 1.0), egui::pos2(px + 7.0, rect.top() - 1.0), egui::pos2(px, rect.top() + 8.0)],
            Color32::WHITE,
            egui::Stroke::NONE,
        ));

        // Mouse on the timeline:
        //   click                      → move the playhead
        //   drag across the thumbnails → select a region (sets IN/OUT)
        //   drag the playhead / ruler  → scrub
        //   drag an IN/OUT flag        → adjust it
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                ed.playhead = t_of(pos.x);
                ed.playing = false;
            }
        }
        // Double-click inside the selection keeps only that part (Ctrl+Z undoes).
        if resp.double_clicked() {
            if let (Some(pos), Some(a), Some(b)) = (resp.interact_pointer_pos(), ed.mark_in, ed.mark_out) {
                let t = t_of(pos.x);
                if t >= a.min(b) && t <= a.max(b) && rect.y_range().contains(pos.y) {
                    want.push("keep");
                }
            }
        }
        if resp.drag_started() {
            if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                // Distance to each marker; the label tags sit inward of the line, so count those too.
                let dist = |m: Option<f64>, inward: f32| -> f32 {
                    m.map(|t| {
                        let x = x_of(t);
                        let d = origin.x - x;
                        if origin.y < rect.top() && d * inward > 0.0 && d.abs() < 70.0 { 0.0 } else { d.abs() }
                    })
                    .unwrap_or(f32::MAX)
                };
                let (din, dout) = (dist(ed.mark_in, 1.0), dist(ed.mark_out, -1.0));
                let grab = 12.0;
                let on_playhead = (x_of(ed.playhead) - origin.x).abs() <= 8.0;
                let on_ruler = origin.y > rect.bottom() || origin.y < rect.top();
                ed.drag = Some(if din <= grab && din <= dout {
                    Drag::In
                } else if dout <= grab {
                    Drag::Out
                } else if on_playhead || on_ruler {
                    Drag::Playhead
                } else {
                    Drag::Select { anchor: t_of(origin.x) }
                });
                ed.playing = false;
            }
        }
        let min_gap = 1.0 / ed.tl.sources[0].info.fps.max(1.0);
        if let (Some(d), true, Some(pos)) = (ed.drag, resp.dragged(), resp.interact_pointer_pos()) {
            let t = t_of(pos.x);
            match d {
                Drag::Playhead => ed.playhead = t,
                // IN can't pass OUT (and vice versa); keep at least one frame between them.
                Drag::In => {
                    let t = match ed.mark_out { Some(o) => t.min(o - min_gap).max(0.0), None => t };
                    ed.mark_in = Some(t);
                    ed.playhead = t;
                }
                Drag::Out => {
                    let t = match ed.mark_in { Some(i) => t.max(i + min_gap).min(total), None => t };
                    ed.mark_out = Some(t);
                    ed.playhead = t;
                }
                Drag::Select { anchor } => {
                    ed.mark_in = Some(anchor.min(t));
                    ed.mark_out = Some(anchor.max(t));
                    ed.playhead = t; // preview shows the edge you're dragging
                }
            }
        }
        if resp.drag_stopped() {
            // a tiny accidental drag isn't a selection
            if let (Some(Drag::Select { .. }), Some(a), Some(b)) = (ed.drag, ed.mark_in, ed.mark_out) {
                if (b - a).abs() < 0.05 {
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
            }
            ed.drag = None;
        }
        if let Some(h) = resp.hover_pos() {
            let near = |m: Option<f64>| m.is_some_and(|t| (x_of(t) - h.x).abs() <= 12.0);
            if near(ed.mark_in) || near(ed.mark_out) || matches!(ed.drag, Some(Drag::In | Drag::Out)) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
        }

        ui.horizontal(|ui| {
            if ui.button(if ed.playing { "⏸" } else { "▶" }).on_hover_text("Play (Space)").clicked() {
                want.push("play");
            }
            ui.monospace(format!("{} / {}", fmt_time(ed.playhead), fmt_time(total)));
            ui.separator();
            if ui.button("Set in [I]").clicked() {
                want.push("in");
            }
            if ui.button("Set out [O]").clicked() {
                want.push("out");
            }
            let has_sel = ed.mark_in.is_some() && ed.mark_out.is_some();
            if ui.add_enabled(has_sel, egui::Button::new("✂ Cut out in→out [Del]")).clicked() {
                want.push("cut");
            }
            if ui.add_enabled(has_sel, egui::Button::new("Keep only in→out")).clicked() {
                want.push("keep");
            }
            if ed.mark_in.is_some() || ed.mark_out.is_some() {
                if ui.small_button("Clear marks").clicked() {
                    want.push("clear");
                }
            }
            ui.separator();
            if ui.button("⟤ Trim start here").clicked() {
                want.push("trim_start");
            }
            if ui.button("Trim end here ⟥").clicked() {
                want.push("trim_end");
            }
            ui.separator();
            if ui.add_enabled(ed.tl.can_undo(), egui::Button::new("↶")).on_hover_text("Undo (Ctrl+Z)").clicked() {
                want.push("undo");
            }
            if ui.add_enabled(ed.tl.can_redo(), egui::Button::new("↷")).on_hover_text("Redo (Ctrl+Y)").clicked() {
                want.push("redo");
            }
        });

        ui.horizontal(|ui| {
            let fmt = |m: Option<f64>| m.map(fmt_time).unwrap_or_else(|| "—".into());
            ui.label(RichText::new(format!("IN {}", fmt(ed.mark_in))).color(Color32::from_rgb(80, 220, 120)).monospace());
            ui.label(RichText::new(format!("OUT {}", fmt(ed.mark_out))).color(Color32::from_rgb(240, 85, 85)).monospace());
            if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
                ui.label(RichText::new(format!("selection {:.2} s", (a - b).abs())).monospace());
            }
            ui.label(RichText::new("Drag across the clip to select · double-click the selection to keep only it · click to move playhead · drag the ▼ handle or ruler to scrub · drag IN/OUT to adjust").weak().small());
        });

        for w in want {
            let ph = ed.playhead;
            match w {
                "play" => {
                    if ed.playhead >= total - 0.01 {
                        ed.playhead = 0.0;
                    }
                    ed.playing = !ed.playing;
                    ed.audio = None;
                    ed.video = None;
                    if ed.playing {
                        let det = self.detect.lock().unwrap().clone();
                        if let Some(Ok((tools, _))) = det {
                            // Audio for the rest of the timeline from the playhead, with export volumes.
                            let mut segs = Vec::new();
                            if let Some((first, src_t)) = ed.tl.locate(ed.playhead) {
                                for (i, p) in ed.tl.pieces.iter().enumerate().skip(first) {
                                    let src = &ed.tl.sources[p.src];
                                    let start = if i == first { src_t } else { p.start };
                                    let tracks = (0..src.info.audio_tracks.len())
                                        .map(|k| (k, ed.volumes.get(k).copied().unwrap_or(1.0)))
                                        .filter(|(_, v)| *v > 0.0)
                                        .collect();
                                    segs.push(crate::preview_audio::Seg { file: src.file.clone(), start, len: p.end - start, tracks });
                                }
                            }
                            // smooth picture: decode continuously from the playhead
                            let mut vsegs = Vec::new();
                            if let Some((first, src_t)) = ed.tl.locate(ed.playhead) {
                                let offsets = ed.tl.piece_offsets();
                                for (i, p) in ed.tl.pieces.iter().enumerate().skip(first) {
                                    let src = &ed.tl.sources[p.src];
                                    let start = if i == first { src_t } else { p.start };
                                    vsegs.push(crate::preview_video::Seg {
                                        file: src.file.clone(),
                                        start,
                                        len: p.end - start,
                                        tl_start: offsets[i] + (start - p.start),
                                        src_w: src.info.width,
                                        src_h: src.info.height,
                                    });
                                }
                            }
                            ed.video = Some(crate::preview_video::VideoPreview::start(&tools, vsegs, ui.ctx().clone()));
                            match crate::preview_audio::AudioPreview::start(&tools, segs, ed.playhead) {
                                Ok(a) => ed.audio = Some(a),
                                Err(e) => self.log.push((Instant::now(), format!("Preview audio unavailable: {e}"), true)),
                            }
                        }
                    }
                }
                "in" => {
                    ed.mark_in = Some(ph);
                    if ed.mark_out.is_some_and(|o| o <= ph) {
                        ed.mark_out = None; // IN set past OUT: start a new selection
                    }
                }
                "out" => {
                    ed.mark_out = Some(ph);
                    if ed.mark_in.is_some_and(|i| i >= ph) {
                        ed.mark_in = None;
                    }
                }
                "cut" => {
                    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
                        ed.tl.remove_range(a, b);
                        ed.playhead = a.min(b);
                        ed.mark_in = None;
                        ed.mark_out = None;
                    }
                }
                "keep" => {
                    if let (Some(a), Some(b)) = (ed.mark_in, ed.mark_out) {
                        let (a, b) = (a.min(b), a.max(b));
                        ed.tl.remove_range(b, total);
                        ed.tl.remove_range(0.0, a);
                        ed.playhead = 0.0;
                        ed.mark_in = None;
                        ed.mark_out = None;
                    }
                }
                "trim_start" => {
                    ed.tl.remove_range(0.0, ph);
                    ed.playhead = 0.0;
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "trim_end" => {
                    ed.tl.remove_range(ph, total);
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "clear" => {
                    ed.mark_in = None;
                    ed.mark_out = None;
                }
                "undo" => ed.tl.undo(),
                "redo" => ed.tl.redo(),
                _ => {}
            }
            if w != "play" && w != "in" && w != "out" && w != "clear" {
                ed.playing = false; // the timeline changed under the playback
            }
            ed.last_req = None;
        }

        if !ed.playing {
            ed.audio = None;
                    ed.video = None;
        }

        ui.separator();
        let mut add_clicked = false;
        ui.columns(2, |cols| {
            // ---- pieces list
            let ui = &mut cols[0];
            ui.horizontal(|ui| {
                ui.strong("Clips on timeline");
                if ui.small_button("+ Add clip…").clicked() {
                    add_clicked = true;
                }
            });
            let mut action: Option<(usize, i32)> = None;
            egui::ScrollArea::vertical().id_salt("pieces").max_height(200.0).show(ui, |ui| {
                for (i, p) in ed.tl.pieces.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let name = ed.tl.sources[p.src].file.file_name().unwrap_or_default().to_string_lossy().to_string();
                        ui.colored_label(palette[p.src % palette.len()], "■");
                        ui.label(format!("{name}  {}–{}", fmt_time(p.start), fmt_time(p.end)));
                        if ui.small_button("▲").clicked() {
                            action = Some((i, -1));
                        }
                        if ui.small_button("▼").clicked() {
                            action = Some((i, 1));
                        }
                        if ui.small_button("✖").clicked() {
                            action = Some((i, 0));
                        }
                    });
                }
            });
            match action {
                Some((i, -1)) => ed.tl.move_piece(i, true),
                Some((i, 1)) => ed.tl.move_piece(i, false),
                Some((i, _)) => ed.tl.delete_piece(i),
                None => {}
            }
            if action.is_some() {
                ed.last_req = None;
            }

            // ---- export
            let ui = &mut cols[1];
            ui.strong("Export");
            egui::Grid::new("export").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                ui.label("Mode");
                ui.checkbox(&mut ed.fast_copy, "Fast (no re-encode; cuts snap to nearest second)");
                ui.end_row();
                ui.add_enabled_ui(!ed.fast_copy, |ui| ui.label("Size"));
                ui.add_enabled_ui(!ed.fast_copy, |ui| {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("preset")
                            .selected_text(match ed.preset {
                                Preset::Original => "Quality-based".to_string(),
                                Preset::Mb(m) => format!("Under {m} MB"),
                                Preset::Custom => "Custom size".to_string(),
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut ed.preset, Preset::Original, "Quality-based");
                                ui.selectable_value(&mut ed.preset, Preset::Mb(10.0), "Under 10 MB (Discord free)");
                                ui.selectable_value(&mut ed.preset, Preset::Mb(50.0), "Under 50 MB");
                                ui.selectable_value(&mut ed.preset, Preset::Mb(500.0), "Under 500 MB (Nitro)");
                                ui.selectable_value(&mut ed.preset, Preset::Custom, "Custom size…");
                            });
                        match ed.preset {
                            Preset::Original => {
                                ui.add(egui::DragValue::new(&mut ed.quality).range(15..=40).prefix("q "));
                            }
                            Preset::Custom => {
                                ui.add(egui::DragValue::new(&mut ed.custom_mb).range(1.0..=4000.0).suffix(" MB"));
                            }
                            _ => {}
                        }
                    });
                });
                ui.end_row();
                ui.add_enabled_ui(!ed.fast_copy, |ui| ui.label("Resolution"));
                ui.add_enabled_ui(!ed.fast_copy, |ui| {
                    egui::ComboBox::from_id_salt("eh")
                        .selected_text(if ed.height == 0 { "Same as source".into() } else { format!("{}p", ed.height) })
                        .show_ui(ui, |ui| {
                            for h in [0, 1080, 720, 480] {
                                ui.selectable_value(&mut ed.height, h, if h == 0 { "Same as source".into() } else { format!("{h}p") });
                            }
                        });
                    egui::ComboBox::from_id_salt("ef")
                        .selected_text(if ed.fps == 0 { "Same fps".into() } else { format!("{} fps", ed.fps) })
                        .show_ui(ui, |ui| {
                            for f in [0, 60, 30] {
                                ui.selectable_value(&mut ed.fps, f, if f == 0 { "Same fps".into() } else { format!("{f} fps") });
                            }
                        });
                });
                ui.end_row();
                let tracks = ed.tl.audio_tracks();
                ed.volumes.resize(tracks.len(), 1.0);
                ed.muted_from.resize(tracks.len(), None);
                for (k, name) in tracks.iter().enumerate() {
                    let muted = ed.volumes[k] <= 0.0;
                    ui.add_enabled_ui(!ed.fast_copy, |ui| {
                        // click the speaker to mute; click again to restore the previous volume
                        let icon = if muted { "🔇" } else { "🔊" };
                        let r = ui
                            .add(egui::Button::new(format!("{icon} {name}")).frame(false))
                            .on_hover_text(if muted { "Click to unmute" } else { "Click to mute" });
                        if r.clicked() {
                            if muted {
                                ed.volumes[k] = ed.muted_from[k].take().filter(|v| *v > 0.0).unwrap_or(1.0);
                            } else {
                                ed.muted_from[k] = Some(ed.volumes[k]);
                                ed.volumes[k] = 0.0;
                            }
                        }
                    });
                    ui.add_enabled_ui(!ed.fast_copy, |ui| {
                        let mut pct = ed.volumes[k] * 100.0;
                        if ui.add(egui::Slider::new(&mut pct, 0.0..=200.0).suffix("%")).changed() {
                            ed.volumes[k] = pct / 100.0;
                            ed.muted_from[k] = None; // a manual change replaces the remembered volume
                        }
                    });
                    ui.end_row();
                }
                if tracks.len() > 1 {
                    ui.label("");
                    ui.add_enabled_ui(!ed.fast_copy, |ui| {
                        ui.checkbox(&mut ed.separate_tracks, "Keep separate tracks (track 1 is always the mix)");
                    });
                    ui.end_row();
                }
            });

            let st = ed.export.lock().unwrap();
            if st.running {
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(st.progress).show_percentage().desired_width(220.0));
                    if ui.button("Cancel").clicked() {
                        drop(st);
                        editor::cancel(&ed.export);
                        return;
                    }
                });
            } else {
                let mut start = false;
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Export…").strong()).clicked() {
                        start = true;
                    }
                    match &st.result {
                        Some(Ok(p)) => {
                            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                            ui.label(format!("✔ {} ({})", p.file_name().unwrap_or_default().to_string_lossy(), fmt_size(size)));
                            if ui.small_button("Play").clicked() {
                                open_path(p);
                            }
                            if ui.small_button("Show").clicked() {
                                reveal_path(p);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(Color32::from_rgb(235, 110, 110), "Export failed").on_hover_text(e.as_str());
                        }
                        None => {}
                    }
                });
                drop(st);
                if start {
                    let first = &ed.tl.sources[ed.tl.pieces[0].src].file;
                    let stem = first.file_stem().unwrap_or_default().to_string_lossy().to_string();
                    let stem = stem.split("_edit").next().unwrap_or(&stem).to_string();
                    let dir = self.cfg.output_dir.join(EDITED_DIR);
                    let _ = std::fs::create_dir_all(&dir);
                    if let Some(out) = rfd::FileDialog::new()
                        .set_directory(&dir)
                        .set_file_name(format!("{stem}_edit.mp4"))
                        .add_filter("MP4", &["mp4"])
                        .save_file()
                    {
                        let det = self.detect.lock().unwrap().clone();
                        if let Some(Ok((tools, encs))) = det {
                            // Exports default to H.264 so they play everywhere (Discord, phones).
                            let encoder = ffmpeg::best_encoder(&encs, ffmpeg::Codec::H264).unwrap_or("libx264".into());
                            let opts = ExportOpts {
                                out,
                                encoder,
                                size: match ed.preset {
                                    Preset::Original => SizeMode::Quality(ed.quality),
                                    Preset::Mb(m) => SizeMode::TargetMb(m),
                                    Preset::Custom => SizeMode::TargetMb(ed.custom_mb),
                                },
                                height: ed.height,
                                fps: ed.fps,
                                volumes: ed.volumes.clone(),
                                separate_tracks: ed.separate_tracks,
                                audio_kbps: self.cfg.audio_bitrate_k.min(160),
                                fast_copy: ed.fast_copy,
                            };
                            editor::start_export(&tools, &ed.tl, opts, ed.export.clone(), ui.ctx().clone());
                        }
                    }
                }
            }
        });

        if add_clicked {
            if let Some(files) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mkv", "mov", "webm", "ts"]).pick_files() {
                self.open_in_editor(&files, true);
            }
        }
    }
}
