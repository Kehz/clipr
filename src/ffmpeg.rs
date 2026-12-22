//! Locating FFmpeg, spawning it quietly, picking an encoder and probing files.

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    /// `dir` from settings first, then next to our exe, then PATH.
    pub fn locate(dir: &str) -> Result<Self> {
        let exe = |name: &str| {
            if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
        };
        let mut candidates: Vec<PathBuf> = Vec::new();
        if !dir.trim().is_empty() {
            candidates.push(PathBuf::from(dir.trim()));
        }
        if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            candidates.push(d.join("ffmpeg").join("bin"));
            candidates.push(d.clone());
        }
        // Common install spots, in case PATH hasn't refreshed since installing FFmpeg.
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local = PathBuf::from(local);
            candidates.push(local.join("Microsoft").join("WinGet").join("Links"));
            // winget's Gyan.FFmpeg package unpacks into a versioned folder.
            if let Ok(rd) = std::fs::read_dir(local.join("Microsoft").join("WinGet").join("Packages")) {
                for pkg in rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("Gyan.FFmpeg")) {
                    if let Ok(inner) = std::fs::read_dir(pkg.path()) {
                        for v in inner.flatten() {
                            candidates.push(v.path().join("bin"));
                        }
                    }
                }
            }
        }
        candidates.push(PathBuf::from(r"C:\ffmpeg\bin"));
        for d in candidates {
            let (f, p) = (d.join(exe("ffmpeg")), d.join(exe("ffprobe")));
            if f.is_file() && p.is_file() {
                return Ok(Self { ffmpeg: f, ffprobe: p });
            }
        }
        // Fall back to PATH.
        let t = Self { ffmpeg: "ffmpeg".into(), ffprobe: "ffprobe".into() };
        if quiet(&t.ffmpeg).arg("-version").output().map(|o| o.status.success()).unwrap_or(false) {
            return Ok(t);
        }
        Err(anyhow!(
            "FFmpeg not found. Put ffmpeg.exe and ffprobe.exe next to kept.exe, add them to PATH, \
             or set the FFmpeg folder in Settings."
        ))
    }

    pub fn ffmpeg(&self) -> Command {
        let mut c = quiet(&self.ffmpeg);
        c.args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"]);
        c
    }
}

/// A Command that doesn't flash a console window on Windows.
pub fn quiet(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.stdin(Stdio::null());
    c
}

/// Let everything else (like a running game) go first.
pub fn low_priority(c: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        c.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    c
}

/// Video formats Kept can record in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Codec {
    /// Plays everywhere (Discord, phones, browsers).
    H264,
    /// ~30–40% smaller at the same quality.
    Hevc,
    /// ~40–50% smaller; needs a recent GPU (NVIDIA RTX 40, AMD RX 7000, Intel Arc).
    Av1,
}

impl Codec {
    pub fn label(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC (H.265)",
            Codec::Av1 => "AV1",
        }
    }
}

/// Encoders in order of preference. Hardware first: they keep the game running smoothly.
pub const ENCODERS: &[&str] = &[
    "h264_nvenc",
    "h264_amf",
    "h264_qsv",
    "libx264",
    "hevc_nvenc",
    "hevc_amf",
    "hevc_qsv",
    "libx265",
    "av1_nvenc",
    "av1_amf",
    "av1_qsv",
    "libsvtav1",
];

pub fn codec_of(encoder: &str) -> Codec {
    if encoder.starts_with("hevc") || encoder == "libx265" {
        Codec::Hevc
    } else if encoder.starts_with("av1") || encoder.contains("av1") {
        Codec::Av1
    } else {
        Codec::H264
    }
}

/// The best working encoder for `codec`, if any.
pub fn best_encoder(available: &[String], codec: Codec) -> Option<String> {
    available.iter().find(|e| codec_of(e) == codec).cloned()
}

/// Actually try each encoder, writing MPEG-TS like the recorder does (being listed by
/// `-encoders` doesn't mean the GPU/driver supports it, or that it fits in MPEG-TS).
/// Runs the tests in parallel so startup stays quick.
pub fn detect_encoders(tools: &Tools) -> Vec<String> {
    let ok: Vec<bool> = std::thread::scope(|s| {
        let handles: Vec<_> = ENCODERS
            .iter()
            .map(|enc| {
                s.spawn(move || {
                    tools
                        .ffmpeg()
                        .args(["-f", "lavfi", "-i", "color=black:s=320x240:r=30", "-frames:v", "3", "-c:v", enc, "-f", "mpegts", "-"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or(false)).collect()
    });
    ENCODERS.iter().zip(ok).filter(|(_, ok)| *ok).map(|(e, _)| e.to_string()).collect()
}

/// Encoder options for a "quality" number (lower = better, ~18–28).
pub fn quality_args(encoder: &str, q: u32) -> Vec<String> {
    let qs = q.to_string();
    let v: Vec<String> = if encoder.ends_with("_nvenc") {
        ["-preset", "p4", "-tune", "hq", "-rc", "vbr", "-cq", &qs, "-b:v", "0"].map(String::from).to_vec()
    } else if encoder.ends_with("_amf") {
        ["-quality", "balanced", "-rc", "cqp", "-qp_i", &qs, "-qp_p", &qs].map(String::from).to_vec()
    } else if encoder.ends_with("_qsv") {
        ["-preset", "medium", "-global_quality", &qs].map(String::from).to_vec()
    } else if encoder == "libsvtav1" {
        // SVT-AV1's CRF scale runs higher than x264's for similar quality
        ["-preset", "8", "-crf", &(q + 8).to_string()].map(String::from).to_vec()
    } else {
        ["-preset", "veryfast", "-crf", &qs].map(String::from).to_vec()
    };
    v
}

/// Bitrate-targeted options (used when compressing to a file size).
pub fn bitrate_args(encoder: &str, kbps: u32) -> Vec<String> {
    let b = format!("{kbps}k");
    let buf = format!("{}k", kbps * 2);
    let mut v: Vec<String> = if encoder.ends_with("_nvenc") {
        vec!["-preset".into(), "p5".into(), "-rc".into(), "vbr".into()]
    } else if encoder.ends_with("_amf") {
        vec!["-quality".into(), "quality".into(), "-rc".into(), "vbr_peak".into()]
    } else if encoder.ends_with("_qsv") {
        vec!["-preset".into(), "slow".into()]
    } else if encoder == "libsvtav1" {
        vec!["-preset".into(), "8".into()]
    } else {
        vec!["-preset".into(), "medium".into()]
    };
    v.extend(["-b:v".into(), b.clone(), "-maxrate".into(), b, "-bufsize".into(), buf]);
    v
}

/// Extra MP4 flags per codec (HEVC needs the `hvc1` tag to play in Apple/Windows players).
pub fn mp4_tag_args(encoder: &str) -> Vec<String> {
    match codec_of(encoder) {
        Codec::Hevc => vec!["-tag:v".into(), "hvc1".into()],
        _ => vec![],
    }
}

/// Kept's own tags, written inside the .mp4 so they stay with the clip when it's renamed or
/// moved: the game ("genre") and what was captured ("description", e.g. "Monitor 1").
pub fn clip_tag_args(game: Option<&str>, source: Option<&str>) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(g) = game.map(str::trim).filter(|g| !g.is_empty()) {
        v.push("-metadata".to_string());
        v.push(format!("genre={g}"));
    }
    if let Some(s) = source.map(str::trim).filter(|s| !s.is_empty()) {
        v.push("-metadata".to_string());
        v.push(format!("description={s}"));
    }
    v
}

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Title of each audio track (may be empty).
    pub audio_tracks: Vec<String>,
    pub size_bytes: u64,
    /// The game the clip is from (stored in the file's "genre" tag by Kept).
    pub game: Option<String>,
    /// What was captured, e.g. "Monitor 1" or "Window" (the file's "description" tag).
    pub source: Option<String>,
}

#[derive(Deserialize)]
struct ProbeOut {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}
#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    size: Option<String>,
    #[serde(default)]
    tags: std::collections::HashMap<String, String>,
}

pub fn probe(tools: &Tools, file: &Path) -> Result<MediaInfo> {
    let out = quiet(&tools.ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(file)
        .output()
        .context("running ffprobe")?;
    if !out.status.success() {
        return Err(anyhow!("ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let p: ProbeOut = serde_json::from_slice(&out.stdout).context("parsing ffprobe output")?;
    let mut info = MediaInfo::default();
    if let Some(f) = p.format {
        info.duration = f.duration.and_then(|d| d.parse().ok()).unwrap_or(0.0);
        info.size_bytes = f.size.and_then(|d| d.parse().ok()).unwrap_or(0);
        let tag = |name: &str| {
            f.tags.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty())
        };
        info.game = tag("genre");
        info.source = tag("description");
    }
    for s in p.streams {
        match s.codec_type.as_deref() {
            Some("video") if info.width == 0 => {
                info.width = s.width.unwrap_or(0);
                info.height = s.height.unwrap_or(0);
                info.fps = s.avg_frame_rate.as_deref().map(parse_rate).unwrap_or(0.0);
            }
            Some("audio") => {
                let title = s
                    .tags
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("title") || k.eq_ignore_ascii_case("handler_name"))
                    .map(|(_, v)| v.trim().to_string())
                    .filter(|v| !v.is_empty() && v != "SoundHandler")
                    .unwrap_or_default();
                info.audio_tracks.push(title);
            }
            _ => {}
        }
    }
    Ok(info)
}

fn parse_rate(r: &str) -> f64 {
    match r.split_once('/') {
        Some((a, b)) => {
            let (a, b): (f64, f64) = (a.parse().unwrap_or(0.0), b.parse().unwrap_or(1.0));
            if b > 0.0 { a / b } else { 0.0 }
        }
        None => r.parse().unwrap_or(0.0),
    }
}

/// Grab one frame at `t` seconds as RGBA (scaled to `height` px tall) for the editor preview.
pub fn frame_at(tools: &Tools, file: &Path, t: f64, height: u32) -> Result<image::RgbaImage> {
    let out = tools
        .ffmpeg()
        .args(["-ss", &format!("{:.3}", t.max(0.0))])
        .arg("-i")
        .arg(file)
        .args(["-frames:v", "1", "-vf", &format!("scale=-2:{height}"), "-f", "image2pipe", "-c:v", "png", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()?;
    if out.stdout.is_empty() {
        return Err(anyhow!("no frame at {t:.2}s"));
    }
    Ok(image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)?.to_rgba8())
}

/// One exact frame at `t` as raw RGBA, scaled to `w`×`h` (skips PNG encode/decode, so it's much
/// quicker than `frame_at`; used for scrubbing in the editor).
pub fn frame_rgba(tools: &Tools, file: &Path, t: f64, w: u32, h: u32) -> Result<image::RgbaImage> {
    let out = tools
        .ffmpeg()
        .args(["-ss", &format!("{:.3}", t.max(0.0))])
        .arg("-i")
        .arg(file)
        .args(["-an", "-sn", "-frames:v", "1", "-vf", &format!("scale={w}:{h},format=rgba"), "-f", "rawvideo", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()?;
    let need = (w * h * 4) as usize;
    if out.stdout.len() < need {
        return Err(anyhow!("no frame at {t:.2}s"));
    }
    let mut buf = out.stdout;
    buf.truncate(need);
    image::RgbaImage::from_raw(w, h, buf).ok_or_else(|| anyhow!("bad frame size"))
}

/// Decode the first picture of an in-memory MPEG-TS chunk (the live preview), `width` px wide.
/// `parts` are written one after another. Comes back as PAM (raw RGBA behind a tiny text
/// header with the size), so there's no PNG to encode and decode again.
pub fn frame_from_ts(tools: &Tools, parts: Vec<std::sync::Arc<[u8]>>, width: u32) -> Result<image::RgbaImage> {
    use std::io::{Read, Write};
    let mut child = tools
        .ffmpeg()
        .args(["-skip_frame", "nokey", "-f", "mpegts", "-i", "pipe:0", "-an", "-frames:v", "1", "-threads", "2"])
        .args(["-vf", &format!("scale={width}:-2"), "-pix_fmt", "rgba", "-f", "image2pipe", "-c:v", "pam", "pipe:1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
    let writer = std::thread::spawn(move || {
        for p in &parts {
            if stdin.write_all(p).is_err() {
                break; // ffmpeg closes early once it has its frame
            }
        }
    });
    let mut buf = Vec::new();
    child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?.read_to_end(&mut buf)?;
    let _ = child.wait();
    let _ = writer.join();
    if buf.is_empty() {
        return Err(anyhow!("no picture in the buffer yet"));
    }
    parse_pam_rgba(buf)
}

/// An RGBA PAM image ("P7" header, then raw pixels) as an RgbaImage, without copying the pixels.
fn parse_pam_rgba(mut buf: Vec<u8>) -> Result<image::RgbaImage> {
    const END: &[u8] = b"ENDHDR\n";
    let end = buf.windows(END.len()).position(|w| w == END).ok_or_else(|| anyhow!("bad picture header"))? + END.len();
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let field = |k: &str| head.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse::<u32>().ok());
    let (w, h, d) = (field("WIDTH "), field("HEIGHT "), field("DEPTH "));
    let (Some(w), Some(h), Some(4)) = (w, h, d) else { return Err(anyhow!("unexpected picture format")) };
    buf.drain(..end);
    buf.truncate((w * h * 4) as usize);
    image::RgbaImage::from_raw(w, h, buf).ok_or_else(|| anyhow!("picture too short"))
}

/// Escape a path for use inside a single-quoted entry of an ffmpeg concat list.
pub fn concat_escape(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")
}

/// How many thumbnails a timeline strip gets: about one a second, but never so many that the
/// strip (one wide picture) is wider than `max_side`, the widest texture the GPU accepts.
pub fn strip_count(duration: f64, width: u32, height: u32, h: u32, max_side: usize) -> u32 {
    let (w, ht) = (width.max(1) as f64, height.max(1) as f64);
    // FFmpeg turns rotated clips (phones) upright, so allow for either way round.
    let aspect = (w / ht).max(ht / w);
    let frame_w = (h as f64 * aspect).ceil() as usize + 2; // FFmpeg rounds to an even width
    let fits = (max_side / frame_w).max(1) as u32;
    (duration.ceil() as u32).clamp(8, 80).min(fits)
}

/// A horizontal strip of `count` thumbnails (each `h` px tall) spread evenly over the file,
/// for the editor timeline. Only decodes keyframes, so it's quick even for long clips.
pub fn thumb_strip(tools: &Tools, file: &Path, duration: f64, count: u32, h: u32) -> Result<image::RgbaImage> {
    let count = count.max(1);
    let vf = format!("tpad=stop_mode=clone:stop_duration=3,fps={count}/{:.3},scale=-2:{h},tile={count}x1", duration.max(0.1));
    let out = tools
        .ffmpeg()
        .args(["-skip_frame", "nokey", "-i"])
        .arg(file)
        .args(["-an", "-vf", &vf, "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()?;
    if out.stdout.is_empty() {
        return Err(anyhow!("couldn't make thumbnails"));
    }
    Ok(image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)?.to_rgba8())
}

#[cfg(test)]
mod strip_tests {
    use super::*;
    #[test]
    fn strips_fit_in_a_texture() {
        // a 10-minute 16:9 recording used to give 80 x 128 px = 10240 px and crash the editor
        for (w, h) in [(1920, 1080), (2560, 1440), (3440, 1440), (5120, 1440), (1080, 1920), (1024, 768)] {
            for dur in [0.0, 5.0, 30.0, 65.0, 600.0, 7200.0] {
                let n = strip_count(dur, w, h, 72, 8192);
                let frame_w = (72.0 * w as f64 / h as f64 / 2.0).round() as u32 * 2;
                assert!(n >= 1 && n * frame_w <= 8192, "{w}x{h}, {dur} s: {n} x {frame_w}");
            }
        }
        assert_eq!(strip_count(30.0, 1920, 1080, 72, 8192), 30);
    }
}
