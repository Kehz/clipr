//! Thumbnails (and durations) for the Clips list. Made one at a time on a background thread and
//! cached on disk, keyed by path + size + modified time, so they're only made once per clip.

use crate::ffmpeg::{self, Tools};
use crossbeam_channel::{Sender, unbounded};
use eframe::egui;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const THUMB_H: u32 = 216;

/// The tags Clipr keeps inside a clip (see `ffmpeg::clip_tag_args`).
#[derive(Clone, Debug, Default)]
pub struct Tags {
    pub game: Option<String>,
    /// "Monitor 1" / "Window".
    pub source: Option<String>,
}

pub enum State {
    Pending,
    /// Decoded, waiting to be uploaded as a texture by the UI thread.
    Ready(egui::ColorImage, f64, Tags),
    Loaded(egui::TextureHandle, f64, Tags),
    Failed,
}

pub type Detect = Arc<Mutex<Option<Result<(Tools, Vec<String>), String>>>>;

pub struct Thumbs {
    map: Arc<Mutex<HashMap<PathBuf, State>>>,
    tx: Sender<PathBuf>,
}

impl Thumbs {
    pub fn new(detect: Detect, ctx: egui::Context) -> Self {
        let map: Arc<Mutex<HashMap<PathBuf, State>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = unbounded::<PathBuf>();
        let m = map.clone();
        std::thread::spawn(move || {
            for path in rx {
                // wait for FFmpeg detection
                let tools = loop {
                    if let Some(r) = detect.lock().unwrap().clone() {
                        break r.ok().map(|(t, _)| t);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                };
                let state = match tools.and_then(|t| make(&t, &path)) {
                    Some((img, dur, tags)) => {
                        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                        State::Ready(ci, dur, tags)
                    }
                    None => State::Failed,
                };
                m.lock().unwrap().insert(path, state);
                ctx.request_repaint();
            }
        });
        Self { map, tx }
    }

    /// The thumbnail texture and duration for `path`, if ready (queues it otherwise).
    pub fn get(&self, ctx: &egui::Context, path: &Path) -> Option<(egui::TextureHandle, f64)> {
        let mut map = self.map.lock().unwrap();
        match map.get(path) {
            None => {
                map.insert(path.to_path_buf(), State::Pending);
                let _ = self.tx.send(path.to_path_buf());
                None
            }
            Some(State::Ready(..)) => {
                let Some(State::Ready(img, dur, tags)) = map.remove(path) else { unreachable!() };
                let tex = ctx.load_texture(format!("clipthumb:{}", path.display()), img, egui::TextureOptions::LINEAR);
                map.insert(path.to_path_buf(), State::Loaded(tex.clone(), dur, tags));
                Some((tex, dur))
            }
            Some(State::Loaded(t, d, _)) => Some((t.clone(), *d)),
            Some(_) => None,
        }
    }

    /// The tags stored in a clip, once its thumbnail has been made (call `get` first); None
    /// until then.
    pub fn tags(&self, path: &Path) -> Option<Tags> {
        match self.map.lock().unwrap().get(path) {
            Some(State::Ready(_, _, t) | State::Loaded(_, _, t)) => Some(t.clone()),
            _ => None,
        }
    }

    /// Forget a clip (e.g. it was deleted) so its texture is freed.
    pub fn forget(&self, path: &Path) {
        self.map.lock().unwrap().remove(path);
    }
}

fn cache_paths(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    THUMB_H.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok()?.hash(&mut h);
    let dir = dirs::cache_dir()?.join("clipr").join("thumbs");
    let key = format!("{:016x}", h.finish());
    Some((dir.join(format!("{key}.png")), dir.join(format!("{key}.txt"))))
}

fn make(tools: &Tools, path: &Path) -> Option<(image::RgbaImage, f64, Tags)> {
    let cached = cache_paths(path);
    // cache .txt: duration on the first line, game on the second, capture source on the third
    if let Some((png, txt)) = &cached
        && let (Ok(img), Ok(t)) = (image::open(png), std::fs::read_to_string(txt))
        && let Some(Ok(d)) = t.lines().next().map(|l| l.trim().parse::<f64>())
    {
        let line = |i: usize| t.lines().nth(i).map(|g| g.trim().to_string()).filter(|g| !g.is_empty());
        return Some((img.to_rgba8(), d, Tags { game: line(1), source: line(2) }));
    }
    let info = ffmpeg::probe(tools, path).ok()?;
    // A third of the way in (max 10 s): the first frame is often a black or static screen.
    let t = (info.duration / 3.0).min(10.0);
    let img = ffmpeg::frame_at(tools, path, t, THUMB_H).ok()?;
    if let Some((png, txt)) = cached {
        if let Some(dir) = png.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = img.save(&png);
        let (g, s) = (info.game.as_deref().unwrap_or_default(), info.source.as_deref().unwrap_or_default());
        let _ = std::fs::write(txt, format!("{}\n{g}\n{s}", info.duration));
    }
    Some((img, info.duration, Tags { game: info.game, source: info.source }))
}
