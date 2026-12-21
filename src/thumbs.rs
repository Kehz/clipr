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

/// The tags Kept keeps inside a clip (see `ffmpeg::clip_tag_args`).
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
    /// Tags read without making a thumbnail, so clips scrolled out of view can be searched and
    /// filtered by game too. None = still being read.
    tags: Arc<Mutex<HashMap<PathBuf, Option<Tags>>>>,
    tags_tx: Sender<PathBuf>,
}

impl Thumbs {
    pub fn new(detect: Detect, ctx: egui::Context) -> Self {
        let map: Arc<Mutex<HashMap<PathBuf, State>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = unbounded::<PathBuf>();
        let m = map.clone();
        let tags: Arc<Mutex<HashMap<PathBuf, Option<Tags>>>> = Arc::new(Mutex::new(HashMap::new()));
        let (tags_tx, tags_rx) = unbounded::<PathBuf>();
        {
            let (tags, detect, ctx) = (tags.clone(), detect.clone(), ctx.clone());
            std::thread::spawn(move || {
                for path in tags_rx {
                    let t = wait_for_tools(&detect).and_then(|t| read_tags(&t, &path)).unwrap_or_default();
                    tags.lock().unwrap().insert(path, Some(t));
                    ctx.request_repaint();
                }
            });
        }
        std::thread::spawn(move || {
            for path in rx {
                let tools = wait_for_tools(&detect);
                let state = match tools.and_then(|t| make(&t, &path)) {
                    Some((img, dur, tags)) => {
                        let ci = crate::preview_video::opaque_image(img.width() as usize, img.height() as usize, img.into_raw());
                        State::Ready(ci, dur, tags)
                    }
                    None => State::Failed,
                };
                m.lock().unwrap().insert(path, state);
                ctx.request_repaint();
            }
        });
        Self { map, tx, tags, tags_tx }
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

    /// The tags stored in a clip, once its thumbnail has been made or `want_tags` has read them;
    /// None until then.
    pub fn tags(&self, path: &Path) -> Option<Tags> {
        if let Some(State::Ready(_, _, t) | State::Loaded(_, _, t)) = self.map.lock().unwrap().get(path) {
            return Some(t.clone());
        }
        self.tags.lock().unwrap().get(path).cloned().flatten()
    }

    /// Read a clip's tags in the background (once), without making its thumbnail.
    pub fn want_tags(&self, path: &Path) {
        let mut tags = self.tags.lock().unwrap();
        if !tags.contains_key(path) {
            tags.insert(path.to_path_buf(), None);
            let _ = self.tags_tx.send(path.to_path_buf());
        }
    }

    /// A clip was renamed: its tags are the same, so keep them (the thumbnail is made again).
    pub fn renamed(&self, old: &Path, new: &Path) {
        let known = self.tags(old);
        self.forget(old);
        if known.is_some() {
            self.tags.lock().unwrap().insert(new.to_path_buf(), known);
        }
    }

    /// Forget a clip (e.g. it was deleted) so its texture is freed.
    pub fn forget(&self, path: &Path) {
        self.map.lock().unwrap().remove(path);
        self.tags.lock().unwrap().remove(path);
    }
}

/// Wait for FFmpeg to be found; None if it isn't installed.
pub fn wait_for_tools(detect: &Detect) -> Option<Tools> {
    loop {
        if let Some(r) = detect.lock().unwrap().clone() {
            return r.ok().map(|(t, _)| t);
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// The cache's text file: duration on the first line, game on the second, capture source on the
/// third.
fn read_cached(txt: &Path) -> Option<(f64, Tags)> {
    let t = std::fs::read_to_string(txt).ok()?;
    let line = |i: usize| t.lines().nth(i).map(|g| g.trim().to_string()).filter(|g| !g.is_empty());
    let d = t.lines().next()?.trim().parse::<f64>().ok()?;
    Some((d, Tags { game: line(1), source: line(2) }))
}

fn write_cached(txt: &Path, info: &ffmpeg::MediaInfo) {
    if let Some(dir) = txt.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let (g, s) = (info.game.as_deref().unwrap_or_default(), info.source.as_deref().unwrap_or_default());
    let _ = std::fs::write(txt, format!("{}\n{g}\n{s}", info.duration));
}

/// The tags stored in a clip, from the cache if it's been read before. None if it can't be read.
pub fn read_tags(tools: &Tools, path: &Path) -> Option<Tags> {
    let txt = cache_paths(path).map(|(_, txt)| txt);
    if let Some((_, tags)) = txt.as_deref().and_then(read_cached) {
        return Some(tags);
    }
    let info = ffmpeg::probe(tools, path).ok()?;
    if let Some(txt) = &txt {
        write_cached(txt, &info);
    }
    Some(Tags { game: info.game, source: info.source })
}

fn cache_paths(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    THUMB_H.hash(&mut h);
    meta.len().hash(&mut h);
    meta.modified().ok()?.hash(&mut h);
    let dir = crate::config::own_folder(&dirs::cache_dir()?, "kept", "clipr").join("thumbs");
    let key = format!("{:016x}", h.finish());
    Some((dir.join(format!("{key}.png")), dir.join(format!("{key}.txt"))))
}

fn make(tools: &Tools, path: &Path) -> Option<(image::RgbaImage, f64, Tags)> {
    let cached = cache_paths(path);
    if let Some((png, txt)) = &cached
        && let (Ok(img), Some((d, tags))) = (image::open(png), read_cached(txt))
    {
        return Some((img.to_rgba8(), d, tags));
    }
    let info = ffmpeg::probe(tools, path).ok()?;
    // A third of the way in (max 10 s): the first frame is often a black or static screen.
    let t = (info.duration / 3.0).min(10.0);
    let img = ffmpeg::frame_at(tools, path, t, THUMB_H).ok()?;
    if let Some((png, txt)) = cached {
        write_cached(&txt, &info);
        let _ = img.save(&png);
    }
    Some((img, info.duration, Tags { game: info.game, source: info.source }))
}
