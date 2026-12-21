//! Smooth video for editor playback: FFmpeg decodes the timeline continuously at a fixed rate
//! (GPU decoding when available) into small RGBA frames; the editor shows whichever frame
//! matches the playback clock (which follows the audio).

use crate::ffmpeg::Tools;
use eframe::egui;
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PREVIEW_FPS: f64 = 30.0;

/// Preview picture size for a `src_w`×`src_h` source shown at most `max_h` pixels tall
/// (never upscaled; even sizes, as FFmpeg's scaler likes).
pub fn preview_size(src_w: u32, src_h: u32, max_h: u32) -> (u32, u32) {
    let h = max_h.min(src_h.max(2)) & !1;
    let w = ((h as f64 * src_w as f64 / src_h.max(1) as f64 / 2.0).round() as u32 * 2).max(2);
    (w, h.max(2))
}

/// `len` seconds of `file` from `start`, shown at timeline time `tl_start`; source size `w`×`h`.
pub struct Seg {
    pub file: PathBuf,
    pub start: f64,
    pub len: f64,
    pub tl_start: f64,
    pub src_w: u32,
    pub src_h: u32,
}

/// A video frame (RGBA, always opaque) as an egui image without a pass over every pixel:
/// the bytes are reused as the image's pixels (opaque colours are the same premultiplied or not).
pub fn opaque_image(w: usize, h: usize, mut rgba: Vec<u8>) -> egui::ColorImage {
    rgba.truncate(w * h * 4);
    match bytemuck::allocation::try_cast_vec::<u8, egui::Color32>(rgba) {
        Ok(pixels) => egui::ColorImage::new([w, h], pixels),
        Err((_, rgba)) => egui::ColorImage::from_rgba_premultiplied([w, h], &rgba),
    }
}

type Frames = Arc<Mutex<VecDeque<(f64, egui::ColorImage)>>>;

pub struct VideoPreview {
    frames: Frames,
    stop: Arc<AtomicBool>,
}

impl VideoPreview {
    /// `max_h`: decode height, picked from how big the preview is on screen.
    pub fn start(tools: &Tools, segs: Vec<Seg>, max_h: u32, ctx: egui::Context) -> Self {
        let frames: Frames = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (f, st, tools) = (frames.clone(), stop.clone(), tools.clone());
        std::thread::spawn(move || {
            for seg in segs {
                if st.load(Ordering::Relaxed) {
                    return;
                }
                let (w, h) = preview_size(seg.src_w, seg.src_h, max_h);
                let vf = format!("fps={PREVIEW_FPS},scale={w}:{h},format=rgba");
                let child = tools
                    .ffmpeg()
                    .args(["-hwaccel", "auto", "-ss", &format!("{:.3}", seg.start), "-t", &format!("{:.3}", seg.len), "-i"])
                    .arg(&seg.file)
                    .args(["-an", "-vf", &vf, "-f", "rawvideo", "-"])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn();
                let Ok(mut child) = child else { continue };
                let mut out = child.stdout.take().unwrap();
                let size = (w * h * 4) as usize;
                let mut k = 0u64;
                loop {
                    // a fresh buffer per frame: it becomes the frame's pixels, uncopied
                    let mut buf = vec![0u8; size];
                    if out.read_exact(&mut buf).is_err() {
                        break;
                    }
                    // keep ~0.4 s decoded ahead; wait for the UI to catch up
                    while f.lock().unwrap().len() >= 12 {
                        if st.load(Ordering::Relaxed) {
                            let _ = child.kill();
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let img = opaque_image(w as usize, h as usize, buf);
                    f.lock().unwrap().push_back((seg.tl_start + k as f64 / PREVIEW_FPS, img));
                    ctx.request_repaint();
                    k += 1;
                }
                let _ = child.wait();
            }
        });
        Self { frames, stop }
    }

    /// The newest decoded frame at or before timeline time `t` (older ones are dropped).
    pub fn frame_for(&self, t: f64) -> Option<egui::ColorImage> {
        let mut q = self.frames.lock().unwrap();
        let mut best = None;
        while q.front().is_some_and(|(ft, _)| *ft <= t + 0.5 / PREVIEW_FPS) {
            best = q.pop_front().map(|(_, img)| img);
        }
        best
    }
}

impl Drop for VideoPreview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
