//! The quick look a clip's thumbnail gives while the mouse is on it: a few short moments from
//! across the clip, silent, over and over. FFmpeg decodes them once into small frames kept in
//! memory, so going round again costs nothing; everything is freed when the mouse leaves.
//!
//! A game may be running next to Kept, so this is kept light: few frames, on the processor only
//! (nothing taken from the graphics card), two threads at low priority, and each moment is decoded
//! only when the one before it is nearly over.

use crate::ffmpeg::{self, Tools};
use crate::preview_video::{opaque_image, preview_size};
use eframe::egui;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FPS: f64 = 15.0;
/// How many moments, and how long each one is.
const PARTS: u32 = 4;
const PART_SECS: f64 = 1.2;
/// Decode the next moment when this many frames are left to play.
const AHEAD: usize = 12;
/// The mouse has to rest on a clip this long, so moving across the list starts nothing.
const REST: Duration = Duration::from_millis(200);

#[derive(Default)]
struct Decoded {
    frames: Vec<egui::ColorImage>,
    /// The frame being shown.
    at: usize,
    done: bool,
}

pub struct HoverPreview {
    path: PathBuf,
    since: Instant,
    started: bool,
    decoded: Arc<Mutex<Decoded>>,
    stop: Arc<AtomicBool>,
    /// Where it is, in frames.
    pos: f64,
    last_tick: Instant,
    shown: Option<usize>,
    texture: Option<egui::TextureHandle>,
}

impl HoverPreview {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            since: Instant::now(),
            started: false,
            decoded: Default::default(),
            stop: Default::default(),
            pos: 0.0,
            last_tick: Instant::now(),
            shown: None,
            texture: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The picture to show instead of the thumbnail; None until there is one.
    pub fn texture(&self) -> Option<&egui::TextureHandle> {
        self.texture.as_ref()
    }

    /// Call every frame while the mouse is on the clip. `size`: the thumbnail's size in pixels.
    pub fn tick(&mut self, ctx: &egui::Context, tools: &Tools, duration: f64, size: [usize; 2]) {
        if !self.started {
            let rested = self.since.elapsed();
            if rested < REST {
                return ctx.request_repaint_after(REST - rested);
            }
            self.started = true;
            let (w, h) = preview_size(size[0] as u32, size[1] as u32, crate::thumbs::THUMB_H);
            let (tools, path, ctx) = (tools.clone(), self.path.clone(), ctx.clone());
            let (decoded, stop) = (self.decoded.clone(), self.stop.clone());
            std::thread::spawn(move || {
                for (start, len) in moments(duration) {
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        let d = decoded.lock().unwrap();
                        if d.frames.len() <= d.at + AHEAD {
                            break;
                        }
                        drop(d);
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    decode(&tools, &path, (start, len), (w, h), &decoded, &stop, &ctx);
                }
                decoded.lock().unwrap().done = true;
            });
        }

        let dt = self.last_tick.elapsed().as_secs_f64();
        self.last_tick = Instant::now();
        let mut d = self.decoded.lock().unwrap();
        if d.frames.is_empty() {
            return; // the decoder asks for a repaint when it has one
        }
        if self.shown.is_some() {
            self.pos += dt * FPS;
        }
        let n = d.frames.len();
        if self.pos >= n as f64 {
            // round again, or wait for the decoder
            self.pos = if d.done { self.pos % n as f64 } else { (n - 1) as f64 };
        }
        let i = self.pos as usize;
        if self.shown != Some(i) {
            self.shown = Some(i);
            d.at = i;
            let img = d.frames[i].clone();
            match &mut self.texture {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("hover_preview", img, egui::TextureOptions::LINEAR)),
            }
        }
        ctx.request_repaint_after(Duration::from_secs_f64((1.0 - self.pos.fract()) / FPS));
    }
}

impl Drop for HoverPreview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The parts of a clip to show, as (start, length): all of a short clip, else moments spread from
/// its start to its end (where a saved replay's best part usually is). They start on whole seconds,
/// where Kept's recordings have a full picture, so nothing is decoded just to get there.
fn moments(duration: f64) -> Vec<(f64, f64)> {
    if duration <= PARTS as f64 * PART_SECS {
        return vec![(0.0, duration.max(0.1))];
    }
    let last = (duration - PART_SECS).floor();
    (0..PARTS).map(|k| ((last * k as f64 / (PARTS - 1) as f64).floor(), PART_SECS)).collect()
}

fn decode(
    tools: &Tools,
    path: &Path,
    (start, len): (f64, f64),
    (w, h): (u32, u32),
    decoded: &Mutex<Decoded>,
    stop: &AtomicBool,
    ctx: &egui::Context,
) {
    let child = ffmpeg::low_priority(&mut tools.ffmpeg())
        // the loop filter smooths details far too small to see at this size
        .args(["-threads", "2", "-skip_loop_filter", "all"])
        .args(["-ss", &format!("{start:.3}"), "-t", &format!("{len:.3}"), "-i"])
        .arg(path)
        .args(["-an", "-sn", "-filter_threads", "1"])
        .args(["-vf", &format!("fps={FPS},scale={w}:{h}:flags=bilinear,format=rgba"), "-f", "rawvideo", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return };
    let mut out = child.stdout.take().unwrap();
    // never more than asked for, whatever the file's timestamps say
    for _ in 0..(len * FPS).ceil() as usize {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        if stop.load(Ordering::Relaxed) || out.read_exact(&mut buf).is_err() {
            break;
        }
        decoded.lock().unwrap().frames.push(opaque_image(w as usize, h as usize, buf));
        ctx.request_repaint();
    }
    // also lets go of the file, so the clip can be renamed or deleted
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_stay_inside_the_clip() {
        assert_eq!(moments(4.0), [(0.0, 4.0)]);
        for dur in [5.0, 6.1, 30.0, 600.0] {
            let m = moments(dur);
            assert_eq!(m.len(), PARTS as usize);
            assert!(m.windows(2).all(|p| p[0].0 < p[1].0));
            let (start, len) = m[m.len() - 1];
            assert!(start + len <= dur && start + len > dur - 1.0 - 1e-6);
        }
    }
}
