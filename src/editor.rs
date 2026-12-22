//! Non-destructive timeline: a list of pieces (source file + in/out). Trimming, cutting and
//! merging all just edit that list; nothing touches the originals until you export.

use crate::ffmpeg::{self, MediaInfo, Tools};
use anyhow::{Result, anyhow};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct Source {
    pub file: PathBuf,
    pub info: MediaInfo,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub src: usize,
    pub start: f64,
    pub end: f64,
}
impl Piece {
    pub fn len(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

#[derive(Default)]
pub struct Timeline {
    pub sources: Vec<Source>,
    pub pieces: Vec<Piece>,
    undo: Vec<Vec<Piece>>,
    redo: Vec<Vec<Piece>>,
}

impl Timeline {
    #[cfg(test)]
    pub fn add_source(&mut self, tools: &Tools, file: &Path) -> Result<()> {
        let info = ffmpeg::probe(tools, file)?;
        self.add_probed(file, info)
    }

    /// Add a clip whose details were already read with `ffmpeg::probe`.
    pub fn add_probed(&mut self, file: &Path, info: ffmpeg::MediaInfo) -> Result<()> {
        if info.duration <= 0.0 || info.width == 0 {
            return Err(anyhow!("{} has no video", file.display()));
        }
        // opening the first clip isn't an edit: undoing it would leave an empty timeline
        if !self.sources.is_empty() {
            self.checkpoint();
        }
        self.sources.push(Source { file: file.to_path_buf(), info: info.clone() });
        self.pieces.push(Piece { src: self.sources.len() - 1, start: 0.0, end: info.duration });
        Ok(())
    }

    pub fn duration(&self) -> f64 {
        self.pieces.iter().map(Piece::len).sum()
    }

    /// Timeline time → (piece index, time inside its source file).
    pub fn locate(&self, t: f64) -> Option<(usize, f64)> {
        let mut acc = 0.0;
        for (i, p) in self.pieces.iter().enumerate() {
            if t < acc + p.len() || i == self.pieces.len() - 1 {
                return Some((i, p.start + (t - acc).clamp(0.0, p.len())));
            }
            acc += p.len();
        }
        None
    }

    /// Start time of each piece on the timeline.
    pub fn piece_offsets(&self) -> Vec<f64> {
        let mut acc = 0.0;
        self.pieces
            .iter()
            .map(|p| {
                let o = acc;
                acc += p.len();
                o
            })
            .collect()
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.pieces.clone());
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn undo(&mut self) {
        if let Some(p) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.pieces, p));
        }
    }
    pub fn redo(&mut self) {
        if let Some(p) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.pieces, p));
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Remove timeline range [a, b). Trim start = remove(0, t); trim end = remove(t, end).
    pub fn remove_range(&mut self, a: f64, b: f64) {
        let (a, b) = (a.min(b), a.max(b));
        if b - a < 0.01 || self.duration() - (b - a) < 0.05 {
            return; // nothing to do, or would delete everything
        }
        self.checkpoint();
        let mut out = Vec::new();
        let mut acc = 0.0;
        for p in &self.pieces {
            let (ps, pe) = (acc, acc + p.len());
            acc = pe;
            if pe <= a || ps >= b {
                out.push(p.clone());
                continue;
            }
            if ps < a {
                out.push(Piece { src: p.src, start: p.start, end: p.start + (a - ps) });
            }
            if pe > b {
                out.push(Piece { src: p.src, start: p.start + (b - ps), end: p.end });
            }
        }
        out.retain(|p| p.len() > 0.01);
        self.pieces = out;
    }

    pub fn move_piece(&mut self, i: usize, up: bool) {
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        if let Some(j) = j.filter(|&j| j < self.pieces.len()) {
            self.checkpoint();
            self.pieces.swap(i, j);
        }
    }

    pub fn delete_piece(&mut self, i: usize) {
        if self.pieces.len() > 1 && i < self.pieces.len() {
            self.checkpoint();
            self.pieces.remove(i);
        }
    }

    /// Most audio tracks any source has, and the best title we know for each.
    pub fn audio_tracks(&self) -> Vec<String> {
        let n = self.sources.iter().map(|s| s.info.audio_tracks.len()).max().unwrap_or(0);
        (0..n)
            .map(|k| {
                self.sources
                    .iter()
                    .filter_map(|s| s.info.audio_tracks.get(k))
                    .find(|t| !t.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("Track {}", k + 1))
            })
            .collect()
    }

    /// The files the timeline uses, each once. Not the ones whose pieces were all removed.
    pub fn used_files(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        for p in &self.pieces {
            let f = &self.sources[p.src].file;
            if !v.contains(f) {
                v.push(f.clone());
            }
        }
        v
    }

    /// Default volumes: everything at 100%, except a Kept "Mixed" track when the separate
    /// tracks exist too (otherwise you'd hear everything twice).
    pub fn default_volumes(&self) -> Vec<f32> {
        let t = self.audio_tracks();
        let has_mixed_plus_separate = t.len() > 1 && t[0].eq_ignore_ascii_case("mixed");
        (0..t.len()).map(|k| if k == 0 && has_mixed_plus_separate { 0.0 } else { 1.0 }).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SizeMode {
    Quality(u32),
    TargetMb(f64),
}

#[derive(Clone, Debug)]
pub struct ExportOpts {
    pub out: PathBuf,
    pub encoder: String,
    pub size: SizeMode,
    /// 0 = same as first clip.
    pub height: u32,
    /// 0 = same as first clip.
    pub fps: u32,
    pub volumes: Vec<f32>,
    /// Keep each audio track as its own track instead of mixing into one.
    pub separate_tracks: bool,
    pub audio_kbps: u32,
    /// Stream copy: instant and lossless, but cuts snap to keyframes and no size/scale options.
    pub fast_copy: bool,
    /// Kept in the exported file's "genre" tag.
    pub game: Option<String>,
    /// What was captured ("Monitor 1"), kept in the exported file's "description" tag.
    pub source: Option<String>,
    /// Clips to delete once the export is saved and checked.
    pub delete_after: Vec<PathBuf>,
    /// Put the finished video on the clipboard.
    pub copy_after: bool,
}

#[derive(Default)]
pub struct ExportState {
    pub running: bool,
    pub progress: f32,
    pub result: Option<Result<PathBuf, String>>,
    /// Set with a good result when the originals should go: the clips that are safe to delete
    /// now, or why they're kept.
    pub originals: Option<Result<Vec<PathBuf>, String>>,
    /// Set when the finished video should go on the clipboard: whether it did.
    pub copied: Option<Result<(), String>>,
    child: Option<Child>,
}

pub type SharedExport = Arc<Mutex<ExportState>>;

pub fn cancel(state: &SharedExport) {
    if let Some(c) = state.lock().unwrap().child.as_mut() {
        let _ = c.kill();
    }
}

#[allow(clippy::type_complexity)]
pub fn build_export_args(tl: &Timeline, o: &ExportOpts) -> Result<(Vec<String>, Option<(PathBuf, String)>)> {
    if tl.pieces.is_empty() {
        return Err(anyhow!("timeline is empty"));
    }
    let mut a: Vec<String> = vec!["-progress".into(), "pipe:1".into(), "-nostats".into()];
    let s = |x: &str| x.to_string();

    if o.fast_copy {
        // concat demuxer with inpoint/outpoint: no re-encode.
        let mut list = String::new();
        for p in &tl.pieces {
            let f = &tl.sources[p.src].file;
            list += &format!("file '{}'\ninpoint {:.3}\noutpoint {:.3}\n", ffmpeg::concat_escape(f), p.start, p.end);
        }
        let list_path = std::env::temp_dir().join(format!("kept_export_{}.txt", std::process::id()));
        a.extend([s("-f"), s("concat"), s("-safe"), s("0"), s("-i")]);
        a.push(list_path.to_string_lossy().into_owned());
        a.extend([s("-map"), s("0"), s("-c"), s("copy"), s("-movflags"), s("+faststart"), s("-metadata"), s("comment=Edited with Kept")]);
        a.extend(ffmpeg::clip_tag_args(o.game.as_deref(), o.source.as_deref()));
        a.extend(crate::recorder::title_args(&tl.audio_tracks()));
        a.push(o.out.to_string_lossy().into_owned());
        return Ok((a, Some((list_path, list))));
    }

    let first = &tl.sources[tl.pieces[0].src].info;
    let h = if o.height > 0 { o.height } else { first.height } & !1;
    let w = ((h as f64 * first.width as f64 / first.height.max(1) as f64 / 2.0).round() as u32 * 2).max(2);
    let fps = if o.fps > 0 {
        o.fps as f64
    } else if first.fps > 1.0 {
        first.fps.round()
    } else {
        60.0
    };

    for p in &tl.pieces {
        a.extend([s("-ss"), format!("{:.3}", p.start), s("-t"), format!("{:.3}", p.len()), s("-i")]);
        a.push(tl.sources[p.src].file.to_string_lossy().into_owned());
    }

    let n_tracks = tl.audio_tracks().len();
    let vol = |k: usize| o.volumes.get(k).copied().unwrap_or(1.0);
    let norm = "aresample=48000,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo";
    // Output audio streams: each kept track (separate), or one mix of all audible tracks.
    // Track 1 is always a mix of the audible tracks (per the volume sliders), so the file plays
    // right anywhere. With "keep separate", each real source track follows it on its own.
    let names = tl.audio_tracks();
    let has_old_mix = n_tracks > 1 && names[0].eq_ignore_ascii_case("mixed");
    let audible: Vec<usize> = (0..n_tracks).filter(|&k| vol(k) > 0.0).collect();
    let mut out_titles: Vec<String> = Vec::new();
    let out_tracks: Vec<Vec<usize>> = if n_tracks == 0 {
        vec![]
    } else if o.separate_tracks && n_tracks > 1 {
        let singles: Vec<usize> = (0..n_tracks).filter(|&k| !(has_old_mix && k == 0)).collect();
        out_titles.push("Mixed".into());
        out_titles.extend(singles.iter().map(|&k| names[k].clone()));
        std::iter::once(audible.clone()).chain(singles.into_iter().map(|k| vec![k])).collect()
    } else {
        vec![audible]
    };

    let mut g: Vec<String> = Vec::new();
    let mut concat_in = String::new();
    for (i, p) in tl.pieces.iter().enumerate() {
        g.push(format!(
            "[{i}:v]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p[v{i}]"
        ));
        concat_in += &format!("[v{i}]");
        let have = tl.sources[p.src].info.audio_tracks.len();
        for (t, tracks) in out_tracks.iter().enumerate() {
            let present: Vec<usize> = tracks.iter().copied().filter(|&k| k < have).collect();
            let label = format!("a{i}_{t}");
            if present.is_empty() {
                g.push(format!("anullsrc=r=48000:cl=stereo,atrim=duration={:.3},{norm}[{label}]", p.len()));
            } else {
                for &k in &present {
                    g.push(format!("[{i}:a:{k}]volume={:.3},{norm}[{label}_{k}]", vol(k)));
                }
                if present.len() == 1 {
                    g.push(format!("[{label}_{}]anull[{label}]", present[0]));
                } else {
                    let ins: String = present.iter().map(|k| format!("[{label}_{k}]")).collect();
                    g.push(format!("{ins}amix=inputs={}:normalize=0:duration=first[{label}]", present.len()));
                }
            }
            concat_in += &format!("[{label}]");
        }
    }
    let outs: String = (0..out_tracks.len()).map(|t| format!("[ao{t}]")).collect();
    g.push(format!("{concat_in}concat=n={}:v=1:a={}[vout]{outs}", tl.pieces.len(), out_tracks.len()));

    a.extend([s("-filter_complex"), g.join(";"), s("-map"), s("[vout]")]);
    for t in 0..out_tracks.len() {
        a.extend([s("-map"), format!("[ao{t}]")]);
    }
    if !out_titles.is_empty() {
        a.extend(crate::recorder::title_args(&out_titles));
    }
    a.extend([s("-c:v"), o.encoder.clone()]);
    match o.size {
        SizeMode::Quality(q) => a.extend(ffmpeg::quality_args(&o.encoder, q)),
        SizeMode::TargetMb(mb) => {
            let dur = tl.duration().max(0.5);
            let total_kbps = mb * 1_000_000.0 * 8.0 * 0.93 / dur / 1000.0; // 7% headroom for container
            let audio = (o.audio_kbps as usize * out_tracks.len()) as f64;
            let v = (total_kbps - audio).max(150.0) as u32;
            a.extend(ffmpeg::bitrate_args(&o.encoder, v));
        }
    }
    if !out_tracks.is_empty() {
        a.extend([s("-c:a"), s("aac"), s("-b:a"), format!("{}k", o.audio_kbps)]);
    }
    a.extend([s("-movflags"), s("+faststart"), s("-metadata"), s("comment=Edited with Kept")]);
    a.extend(ffmpeg::clip_tag_args(o.game.as_deref(), o.source.as_deref()));
    a.push(o.out.to_string_lossy().into_owned());
    Ok((a, None))
}

/// Whether the exported file can be opened and is as long as it should be, so it can replace the
/// originals.
fn check_export(tools: &Tools, out: &Path, expected: f64) -> Result<(), String> {
    let info = ffmpeg::probe(tools, out).map_err(|e| format!("the export couldn't be checked: {e:#}"))?;
    if info.width == 0 {
        return Err("the export has no picture".into());
    }
    // a little shorter is normal: cuts land on whole frames
    if info.duration < expected * 0.95 - 0.5 || info.duration <= 0.0 {
        return Err(format!("the export is {:.1} s instead of {expected:.1} s", info.duration));
    }
    Ok(())
}

/// Run the export in the background; progress and result land in `state`.
pub fn start_export(tools: &Tools, tl: &Timeline, o: ExportOpts, state: SharedExport, ctx: eframe::egui::Context) {
    let total = tl.duration();
    let prepared = build_export_args(tl, &o);
    let tools = tools.clone();
    {
        let mut st = state.lock().unwrap();
        *st = ExportState { running: true, ..Default::default() };
    }
    std::thread::spawn(move || {
        let finish = |r: Result<PathBuf, String>| {
            let mut st = state.lock().unwrap();
            st.running = false;
            st.child = None;
            st.result = Some(r);
            ctx.request_repaint();
        };
        let (args, list) = match prepared {
            Ok(x) => x,
            Err(e) => return finish(Err(e.to_string())),
        };
        if let Some((p, body)) = &list
            && let Err(e) = std::fs::write(p, body)
        {
            return finish(Err(e.to_string()));
        }
        let child = tools.ffmpeg().args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => return finish(Err(format!("couldn't start ffmpeg: {e}"))),
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        state.lock().unwrap().child = Some(child);
        let err_buf = Arc::new(Mutex::new(String::new()));
        let eb = err_buf.clone();
        let err_thread = std::thread::spawn(move || {
            if let Some(e) = stderr {
                for l in BufReader::new(e).lines().map_while(Result::ok) {
                    eb.lock().unwrap().push_str(&(l + "\n"));
                }
            }
        });
        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms="))
                    && let Ok(us) = v.trim().parse::<f64>()
                {
                    state.lock().unwrap().progress = ((us / 1e6) / total.max(0.01)).clamp(0.0, 1.0) as f32;
                    ctx.request_repaint();
                }
            }
        }
        let _ = err_thread.join();
        let status = state.lock().unwrap().child.as_mut().map(|c| c.wait());
        if let Some((p, _)) = list {
            let _ = std::fs::remove_file(p);
        }
        match status {
            Some(Ok(s)) if s.success() => {
                if !o.delete_after.is_empty() {
                    let ok = check_export(&tools, &o.out, total).map(|()| o.delete_after.clone());
                    state.lock().unwrap().originals = Some(ok);
                }
                if o.copy_after {
                    // from here, so it also works while the window is minimized
                    let copied = crate::winutil::copy_files_to_clipboard(std::slice::from_ref(&o.out));
                    state.lock().unwrap().copied = Some(copied);
                }
                finish(Ok(o.out.clone()))
            }
            _ => {
                let _ = std::fs::remove_file(&o.out);
                let e = err_buf.lock().unwrap().trim().to_string();
                finish(Err(if e.is_empty() { "export cancelled".into() } else { e }))
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The originals are only given up after an export that's really there, and complete.
    #[test]
    fn originals_go_only_after_a_good_export() {
        let Ok(tools) = Tools::locate("") else { return }; // no FFmpeg on this PC
        let dir = std::env::temp_dir().join(format!("kept_export_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut tl = Timeline::default();
        for name in ["a.mp4", "b.mp4", "unused.mp4"] {
            let f = dir.join(name);
            let made = tools.ffmpeg().args(["-f", "lavfi", "-i", "testsrc2=size=128x72:rate=30:duration=2"]).arg(&f).output().unwrap();
            assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            tl.add_source(&tools, &f).unwrap();
        }
        tl.delete_piece(2);
        tl.remove_range(0.5, 1.0); // a.mp4 is now in two pieces
        let used = vec![dir.join("a.mp4"), dir.join("b.mp4")];
        assert_eq!(tl.used_files(), used);

        let opts = ExportOpts {
            out: dir.join("out.mp4"),
            encoder: "libx264".into(),
            size: SizeMode::Quality(28),
            height: 0,
            fps: 0,
            volumes: Vec::new(),
            separate_tracks: false,
            audio_kbps: 128,
            fast_copy: false,
            game: None,
            source: None,
            delete_after: tl.used_files(),
            copy_after: false,
        };
        let export = |o: ExportOpts| {
            let st = SharedExport::default();
            start_export(&tools, &tl, o, st.clone(), eframe::egui::Context::default());
            while st.lock().unwrap().running {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let mut st = st.lock().unwrap();
            (st.result.take().unwrap(), st.originals.take())
        };
        let good = export(opts.clone());
        let unasked = export(ExportOpts { delete_after: Vec::new(), ..opts.clone() });
        let failed = export(ExportOpts { out: dir.join("missing/out.mp4"), ..opts.clone() });
        let short = check_export(&tools, &opts.out, 10.0);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(good, (Ok(opts.out.clone()), Some(Ok(used))));
        assert_eq!(unasked, (Ok(opts.out), None));
        assert!(failed.0.is_err() && failed.1.is_none());
        assert!(short.is_err());
    }

    #[test]
    #[ignore = "needs local test media in /tmp/t"]
    fn export_variants() {
        let tools = Tools::locate("").unwrap();
        let mut tl = Timeline::default();
        tl.add_source(&tools, Path::new("/tmp/t/out_a.mp4")).unwrap();
        tl.add_source(&tools, Path::new("/tmp/t/out_b.mp4")).unwrap();
        assert_eq!(tl.audio_tracks(), vec!["Mixed", "System", "Microphone"]);
        assert_eq!(tl.default_volumes(), vec![0.0, 1.0, 1.0]);
        let d0 = tl.duration();
        tl.remove_range(1.0, 2.0); // cut middle of clip A
        tl.remove_range(0.0, 0.5); // trim start
        let d = tl.duration();
        assert!((d0 - d - 1.5).abs() < 0.01, "{d0} {d}");
        tl.remove_range(d - 0.5, d); // trim end
        assert_eq!(tl.pieces.len(), 3);
        tl.undo();
        assert!((tl.duration() - d).abs() < 0.01);
        tl.redo();
        let vols = tl.default_volumes();
        let base = ExportOpts {
            out: "/tmp/t/exp_q.mp4".into(),
            encoder: "libx264".into(),
            size: SizeMode::Quality(28),
            height: 240,
            fps: 30,
            volumes: vols.clone(),
            separate_tracks: false,
            audio_kbps: 128,
            fast_copy: false,
            game: Some("Test Game".into()),
            source: Some("Monitor 1".into()),
            delete_after: Vec::new(),
            copy_after: false,
        };
        let cases = vec![
            base.clone(),
            ExportOpts { out: "/tmp/t/exp_sep.mp4".into(), separate_tracks: true, ..base.clone() },
            ExportOpts { out: "/tmp/t/exp_size.mp4".into(), size: SizeMode::TargetMb(0.5), height: 0, fps: 0, ..base.clone() },
            ExportOpts { out: "/tmp/t/exp_fast.mp4".into(), fast_copy: true, ..base.clone() },
        ];
        for o in cases {
            let (args, list) = build_export_args(&tl, &o).unwrap();
            if let Some((p, body)) = &list {
                std::fs::write(p, body).unwrap();
            }
            let out = tools.ffmpeg().args(&args).output().unwrap();
            assert!(out.status.success(), "{}: {}", o.out.display(), String::from_utf8_lossy(&out.stderr));
            let info = crate::ffmpeg::probe(&tools, &o.out).unwrap();
            println!(
                "{} dur={:.2} {}x{} tracks={:?} size={}",
                o.out.display(),
                info.duration,
                info.width,
                info.height,
                info.audio_tracks,
                info.size_bytes
            );
        }
    }
}
