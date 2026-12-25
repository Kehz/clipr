//! The capture engine.
//!
//! One FFmpeg process captures continuously and streams MPEG-TS to us over a pipe. We keep it
//! in memory, split at video keyframes (one per second), so the replay buffer never touches the
//! disk:
//!
//! * **Replay buffer**: the newest N one-second chunks stay in RAM; "save" remuxes them to .mp4
//!   (stream copy, so saving is instant and lossless).
//! * **Manual recording**: from the moment you press record, the stream is also written to a temp
//!   file (it can be hours long, too big for RAM) and remuxed to .mp4 when you stop.

use crate::audio::{self, AudioSource, Feeder, Kind};
use crate::config::{AudioLayout, CaptureTarget, Config, make_game_folder, subfolders};
use crate::ffmpeg::{self, Tools};
use anyhow::{Context, Result, anyhow};
use crossbeam_channel::Sender;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Keyframe interval = chunk length.
pub const SEGMENT_SECS: u32 = 1;

const TS: usize = 188;
/// FFmpeg's MPEG-TS muxer defaults: PAT on PID 0, PMT on 0x1000, first stream (video) on 0x100.
const PID_PAT: u16 = 0;
const PID_PMT: u16 = 0x1000;
const PID_VIDEO: u16 = 0x100;

#[derive(Debug, Clone)]
pub enum Event {
    Info(String),
    ClipSaved(PathBuf),
    Error(String),
    /// An older clip was moved into its game's folder: (from, to).
    ClipMoved(PathBuf, PathBuf),
    /// All older clips are in their game's folder now.
    ClipsSorted,
    /// The capture process ended (normally or not).
    Stopped,
    /// The PC's screen turned off (`false`) or on again (`true`).
    Screen(bool),
    /// The capture can't keep audio in step any more (e.g. after the PC slept): restart it.
    Restart(String),
}

/// One finished keyframe-to-keyframe stretch of the stream (≈1 s). Never changes once closed,
/// so saving a clip or the live preview can share it instead of copying it.
pub type Chunk = Arc<[u8]>;

/// A manual recording, written straight to a (fragmented) .mp4 by a second FFmpeg as it
/// comes in: no temp file, nothing to remux at the end, and the file stays playable even if
/// Kept or the PC goes down mid-recording.
struct ManualRec {
    /// Where FFmpeg writes while recording (`<final>.part`, so the Clips list ignores it).
    part: PathBuf,
    /// The finished file.
    path: PathBuf,
    /// Stream data for the writer thread (`None` once finishing).
    tx: Option<crossbeam_channel::Sender<Vec<u8>>>,
    /// Feeds FFmpeg; returns its exit status and the end of its error output.
    writer: JoinHandle<Result<()>>,
}

#[derive(Default)]
struct Buffer {
    /// Finished chunks, oldest first.
    chunks: VecDeque<Chunk>,
    /// The chunk being filled (starts at the newest keyframe).
    cur: Option<Vec<u8>>,
    /// Latest PAT/PMT packets, put in front of every saved clip so it opens cleanly.
    pat: Option<[u8; TS]>,
    pmt: Option<[u8; TS]>,
    manual: Option<ManualRec>,
}

impl Buffer {
    fn header(&self) -> Vec<u8> {
        let mut h = Vec::with_capacity(TS * 2);
        if let Some(p) = &self.pat {
            h.extend_from_slice(p);
        }
        if let Some(p) = &self.pmt {
            h.extend_from_slice(p);
        }
        h
    }
}

struct Inner {
    tools: Tools,
    cfg: Config,
    encoder: String,
    events: Sender<Event>,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    audio: Mutex<Option<Feeder>>,
    audio_kinds: Vec<Kind>,
    stderr_tail: Arc<Mutex<Vec<String>>>,
    buf: Mutex<Buffer>,
    reader: Mutex<Option<JoinHandle<()>>>,
    bytes_in: AtomicU64,
    /// Size of the replay buffer and how many finished chunks it holds, kept up to date by the
    /// reader so the UI can show them without taking the buffer lock every frame.
    buf_bytes: AtomicU64,
    buf_chunks: AtomicU32,
    /// A manual recording is running (mirrors `buf.manual`, readable without the lock).
    manual_on: AtomicBool,
    /// Audio track names, re-applied when remuxing (MPEG-TS can't store them).
    track_titles: Vec<String>,
    /// The screen capture resizes on the GPU (`gpu_resize`); if FFmpeg fails right away with
    /// that, the next start goes back to the CPU path.
    gpu_scale: bool,
    stopping: AtomicBool,
    exited: AtomicBool,
}

/// Set when FFmpeg couldn't resize in the screen capture on this PC: later captures use the CPU path.
static GPU_SCALE_FAILED: AtomicBool = AtomicBool::new(false);

const AUDIO_SYSTEM: &str = "system audio";
const AUDIO_MIC: &str = "microphone";

/// Did `Recorder::start` fail because an audio device couldn't be opened? (Often brief: a
/// wireless headset still reconnecting after the PC wakes.)
pub fn is_audio_error(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        let s = c.to_string();
        s == AUDIO_SYSTEM || s == AUDIO_MIC
    })
}

#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Inner>,
}

impl Recorder {
    pub fn start(tools: Tools, cfg: Config, encoder: String, events: Sender<Event>) -> Result<Self> {
        let _ = std::fs::remove_dir_all(cfg.temp_dir()); // leftovers from older versions
        std::fs::create_dir_all(&cfg.output_dir).context("creating output folder")?;
        recover_parts(&cfg.output_dir);
        for dir in subfolders(&cfg.output_dir) {
            recover_parts(&dir);
        }

        // Open audio first: FFmpeg needs to know each stream's rate/channels.
        let mut audio = Vec::new();
        if cfg.record_system_audio {
            audio.push(AudioSource::open(Kind::System, &cfg.system_device).context(AUDIO_SYSTEM)?);
        }
        if cfg.record_mic {
            audio.push(AudioSource::open(Kind::Mic, &cfg.mic_device).context(AUDIO_MIC)?);
        }
        // All audio goes to FFmpeg as one stream through one pipe (see audio.rs for why).
        let endpoint = audio::Endpoint::new()?;
        let specs: Vec<AudioSpec> = audio.iter().map(|a| AudioSpec { url: endpoint.url.clone(), kind: a.kind }).collect();

        let source = pick_video_source(&tools, &cfg)?;
        let _ = events.send(Event::Info(format!("Video capture: {}", source.describe())));
        let resize = gpu_resize(&cfg, &source);
        let gpu_scale = resize.is_some();
        let args = build_capture_args(&cfg, &encoder, &specs, &source, resize);
        let _ = events.send(Event::Info(format!("ffmpeg {}", args.join(" "))));
        let track_titles = track_titles(&cfg, &specs);
        let mut child = ffmpeg::quiet(&tools.ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting ffmpeg")?;
        let boost = crate::winutil::boost_process(child.id());
        if !boost.is_empty() {
            let _ = events.send(Event::Info(boost));
        }
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no ffmpeg output pipe"))?;
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(err) = child.stderr.take() {
            let tail = stderr_tail.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let mut t = tail.lock().unwrap();
                    t.push(line);
                    if t.len() > 30 {
                        t.remove(0);
                    }
                }
            });
        }
        let opts: Vec<audio::SourceOpts> = audio
            .iter()
            .map(|a| match a.kind {
                Kind::System => audio::SourceOpts { gain: cfg.system_volume as f32 / 100.0, denoise: false },
                Kind::Mic => audio::SourceOpts { gain: cfg.mic_volume as f32 / 100.0, denoise: cfg.mic_noise_suppression },
            })
            .collect();
        let audio_kinds: Vec<Kind> = audio.iter().map(|a| a.kind).collect();
        let feeder = (!audio.is_empty()).then(|| Feeder::start(audio, opts, endpoint));

        let inner = Arc::new(Inner {
            tools,
            cfg,
            encoder,
            events,
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            audio: Mutex::new(feeder),
            audio_kinds,
            stderr_tail,
            buf: Mutex::new(Buffer::default()),
            reader: Mutex::new(None),
            bytes_in: AtomicU64::new(0),
            buf_bytes: AtomicU64::new(0),
            buf_chunks: AtomicU32::new(0),
            manual_on: AtomicBool::new(false),
            track_titles,
            gpu_scale,
            stopping: AtomicBool::new(false),
            exited: AtomicBool::new(false),
        });
        let reader = {
            let inner = inner.clone();
            std::thread::spawn(move || read_stream(&inner, stdout))
        };
        *inner.reader.lock().unwrap() = Some(reader);
        let me = Self { inner };
        me.spawn_monitor();
        Ok(me)
    }

    #[allow(dead_code)]
    pub fn is_alive(&self) -> bool {
        !self.inner.exited.load(Ordering::Relaxed)
    }

    /// Bytes of video+audio currently held in memory for the replay buffer.
    #[cfg(test)]
    pub fn buffer_bytes(&self) -> u64 {
        self.inner.buf_bytes.load(Ordering::Relaxed)
    }

    /// Roughly how many seconds the replay buffer holds (one chunk ≈ one second).
    pub fn buffered_secs(&self) -> u32 {
        self.inner.buf_chunks.load(Ordering::Relaxed).min(self.inner.cfg.replay_seconds)
    }

    /// The newest complete keyframe chunk, playable on its own (for the live preview):
    /// the stream header, then the chunk. Shared, not copied.
    pub fn latest_chunk(&self) -> Option<Vec<Chunk>> {
        let b = self.inner.buf.lock().unwrap();
        let last = b.chunks.back()?.clone();
        Some(vec![b.header().into(), last])
    }

    /// Peak level (0..1) of each audio source since the last call: (is_mic, level).
    pub fn audio_levels(&self) -> Vec<(bool, f32)> {
        let a = self.inner.audio.lock().unwrap();
        let Some(f) = a.as_ref() else { return Vec::new() };
        f.levels.iter().zip(&self.inner.audio_kinds).map(|(l, k)| (*k == Kind::Mic, f32::from_bits(l.swap(0, Ordering::Relaxed)))).collect()
    }

    pub fn is_manual(&self) -> bool {
        self.inner.manual_on.load(Ordering::Relaxed)
    }

    /// Notices if FFmpeg dies or never produces anything.
    fn spawn_monitor(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let mut warned = false;
            loop {
                std::thread::sleep(Duration::from_millis(300));
                let status = inner.child.lock().unwrap().try_wait();
                if let Ok(Some(st)) = status {
                    inner.exited.store(true, Ordering::Relaxed);
                    if !inner.stopping.load(Ordering::Relaxed) {
                        let tail = inner.stderr_tail.lock().unwrap().join("\n");
                        if inner.gpu_scale && started.elapsed() < Duration::from_secs(15) {
                            gpu_scale_failed(&inner, &tail);
                            return;
                        }
                        let _ = inner.events.send(Event::Error(format!(
                            "Capture stopped unexpectedly ({st}).\n{}",
                            if tail.is_empty() { "No output from FFmpeg.".into() } else { tail }
                        )));
                        let _ = inner.events.send(Event::Stopped);
                    }
                    return;
                }
                let jumped = inner.audio.lock().unwrap().as_ref().is_some_and(|f| f.resync.swap(false, Ordering::Relaxed));
                if jumped && !inner.stopping.load(Ordering::Relaxed) {
                    let _ = inner.events.send(Event::Restart(
                        "Audio fell out of step with the video (PC asleep, or FFmpeg stopped reading): restarting the capture.".into(),
                    ));
                }
                if !warned && started.elapsed() > Duration::from_secs(8) && inner.bytes_in.load(Ordering::Relaxed) == 0 {
                    warned = true; // nothing after 8 s: almost always a capture/encoder problem
                    let tail = inner.stderr_tail.lock().unwrap().join("\n");
                    if inner.gpu_scale && !inner.stopping.load(Ordering::Relaxed) {
                        gpu_scale_failed(&inner, &tail);
                        continue; // the restart stops this capture
                    }
                    let _ = inner.events.send(Event::Error(format!(
                        "FFmpeg isn't producing video.\n{}",
                        if tail.is_empty() { "(no error output)".into() } else { tail }
                    )));
                }
            }
        });
    }

    /// Save the last `replay_seconds` as an .mp4 (runs in the background). `name` (e.g. the
    /// game) starts the file name instead of "Replay"; `game` is kept in the file's tags.
    pub fn save_replay(&self, name: Option<String>, game: Option<String>) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            // Let the encoder catch up so the clip includes the moment the hotkey was pressed.
            std::thread::sleep(Duration::from_millis(400));
            let r = (|| -> Result<PathBuf> {
                // Only the chunk list is copied while the reader waits; the video itself is
                // shared (plus the newest, unfinished chunk: under a second of it).
                let parts: Vec<Chunk> = {
                    let b = inner.buf.lock().unwrap();
                    let n = (inner.cfg.replay_seconds / SEGMENT_SECS) as usize;
                    let skip = b.chunks.len().saturating_sub(n);
                    let mut v: Vec<Chunk> = Vec::with_capacity(n + 2);
                    v.push(b.header().into());
                    v.extend(b.chunks.iter().skip(skip).cloned());
                    if let Some(c) = &b.cur {
                        v.push(c.as_slice().into());
                    }
                    v
                };
                if parts.iter().map(|p| p.len()).sum::<usize>() < TS * 50 {
                    return Err(anyhow!("buffer is empty, nothing recorded yet"));
                }
                remux(&inner, parts, name.as_deref().unwrap_or("Replay"), game.as_deref())
            })();
            report(&inner, r);
        });
    }

    /// Start writing the stream to a file (from the current keyframe chunk on).
    pub fn begin_manual(&self, name: Option<String>, game: Option<String>) {
        let r = (|| -> Result<()> {
            let inner = &self.inner;
            let prefix = name.as_deref().unwrap_or("Recording");
            let path = make_game_folder(&inner.cfg.output_dir, game.as_deref())
                .join(format!("{prefix}_{}.mp4", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")));
            let part = part_path(&path);
            let mut child = inner
                .tools
                .ffmpeg()
                .args(["-f", "mpegts", "-i", "pipe:0", "-map", "0", "-c", "copy", "-bsf:a", "aac_adtstoasc", "-f", "mp4"])
                // Fragmented: written as it goes, playable at any point. delay_moov waits for
                // the first fragment so the codec headers from the stream are in the file.
                .args(["-movflags", "+frag_keyframe+empty_moov+delay_moov+default_base_moof"])
                .args(ffmpeg::mp4_tag_args(&inner.encoder))
                .args(title_args(&inner.track_titles))
                .args(ffmpeg::clip_tag_args(game.as_deref(), Some(&capture_label(&inner.cfg))))
                .arg(&part)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .context("starting ffmpeg")?;
            let stdin = child.stdin.take().ok_or_else(|| anyhow!("no ffmpeg input pipe"))?;
            let err = child.stderr.take().map(|e| {
                std::thread::spawn(move || {
                    // keep reading (a full pipe would stall FFmpeg), remember the last lines
                    let mut tail: VecDeque<String> = VecDeque::new();
                    for line in BufReader::new(e).lines().map_while(Result::ok) {
                        tail.push_back(line);
                        if tail.len() > 20 {
                            tail.pop_front();
                        }
                    }
                    Vec::from(tail).join("\n")
                })
            });
            let (tx, rx) = crossbeam_channel::unbounded::<Vec<u8>>();
            // Its own thread, so a slow disk never holds up the capture.
            let writer = std::thread::spawn(move || -> Result<()> {
                let mut w = std::io::BufWriter::with_capacity(1 << 20, stdin);
                let mut ok = true;
                for buf in rx {
                    ok = ok && w.write_all(&buf).is_ok();
                }
                ok = w.flush().is_ok() && ok;
                drop(w); // closing the pipe lets FFmpeg finish the file
                let st = child.wait()?;
                let msg = err.and_then(|h| h.join().ok()).unwrap_or_default();
                if !st.success() || !ok {
                    return Err(anyhow!(
                        "{}",
                        if msg.trim().is_empty() { format!("ffmpeg exited with {st}") } else { msg.trim().to_string() }
                    ));
                }
                Ok(())
            });
            let mut b = inner.buf.lock().unwrap();
            let mut first = b.header();
            if let Some(c) = &b.cur {
                first.extend_from_slice(c);
            }
            let _ = tx.send(first);
            b.manual = Some(ManualRec { part, path, tx: Some(tx), writer });
            inner.manual_on.store(true, Ordering::Relaxed);
            Ok(())
        })();
        let _ = self.inner.events.send(match r {
            Ok(()) => Event::Info("Recording…".into()),
            Err(e) => Event::Error(format!("Couldn't start recording: {e:#}")),
        });
    }

    /// Finish a manual recording but keep capturing (replay buffer keeps running).
    pub fn end_manual(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400)); // include the last moment
            let m = take_manual(&inner);
            if let Some(m) = m {
                report(&inner, finish_manual(m));
            }
        });
    }

    /// Stop capturing. Finishes a manual recording first if one is running.
    pub fn shutdown(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            inner.stopping.store(true, Ordering::Relaxed);
            if let Some(mut s) = inner.stdin.lock().unwrap().take() {
                let _ = s.write_all(b"q\n"); // graceful: FFmpeg flushes the last frames
            }
            // Give FFmpeg up to 6 s to finish, but only while it's still writing: a stuck one
            // (e.g. the screen capture waiting on a still screen) never quits on its own, and
            // waiting it out left a 6 s hole on every restart.
            let deadline = Instant::now() + Duration::from_secs(6);
            let (mut seen, mut last_out) = (inner.bytes_in.load(Ordering::Relaxed), Instant::now());
            loop {
                if let Ok(Some(_)) = inner.child.lock().unwrap().try_wait() {
                    break;
                }
                let now = inner.bytes_in.load(Ordering::Relaxed);
                if now != seen {
                    (seen, last_out) = (now, Instant::now());
                }
                if Instant::now() > deadline || last_out.elapsed() > Duration::from_millis(1500) {
                    let _ = inner.child.lock().unwrap().kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if let Some(h) = inner.reader.lock().unwrap().take() {
                let _ = h.join(); // everything FFmpeg wrote is in the buffer/file now
            }
            if let Some(mut f) = inner.audio.lock().unwrap().take() {
                f.stop();
            }
            inner.exited.store(true, Ordering::Relaxed);
            let m = take_manual(&inner);
            if let Some(m) = m {
                report(&inner, finish_manual(m));
            }
            {
                let mut b = inner.buf.lock().unwrap(); // free the RAM
                b.chunks.clear();
                b.cur = None;
            }
            inner.buf_bytes.store(0, Ordering::Relaxed);
            inner.buf_chunks.store(0, Ordering::Relaxed);
            let _ = inner.events.send(Event::Stopped);
        });
    }
}

/// FFmpeg couldn't scale on the GPU here: remember that and restart the capture on the CPU path.
fn gpu_scale_failed(inner: &Inner, ffmpeg_said: &str) {
    GPU_SCALE_FAILED.store(true, Ordering::Relaxed);
    crate::logfile::write(&format!("GPU resizing in the screen capture failed, using the CPU instead:\n{ffmpeg_said}"), true);
    let _ = inner.events.send(Event::Restart("GPU scaling didn't work on this PC: restarting the capture with CPU scaling.".into()));
}

/// Where a manual recording is written until it's finished.
fn part_path(path: &std::path::Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}

fn take_manual(inner: &Inner) -> Option<ManualRec> {
    let m = inner.buf.lock().unwrap().manual.take();
    inner.manual_on.store(false, Ordering::Relaxed);
    m
}

/// Recordings left as `.mp4.part` (Kept or the PC went down mid-recording) are playable
/// (fragmented MP4): give them their real name so they show up with the other clips.
fn recover_parts(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
        if let Some(real) = name.strip_suffix(".part")
            && real.to_lowercase().ends_with(".mp4")
        {
            if e.metadata().map(|m| m.len()).unwrap_or(0) == 0 {
                let _ = std::fs::remove_file(&p);
            } else if !dir.join(real).exists() {
                let _ = std::fs::rename(&p, dir.join(real)); // fails (and is skipped) if still open
            }
        }
    }
}

/// Read FFmpeg's MPEG-TS output, split it into keyframe chunks, and tee it to a manual recording.
fn read_stream(inner: &Inner, mut out: impl Read) {
    // finished chunks to keep (the clip takes `replay_seconds` of them plus the unfinished one)
    let keep = (inner.cfg.replay_seconds / SEGMENT_SECS) as usize + 2;
    let mut pending: Vec<u8> = Vec::with_capacity(TS * 1024);
    let mut buf = vec![0u8; TS * 512];
    let mut last_split = Instant::now();
    let mut saw_keyframe_flag = false;
    // Size for the next chunk's buffer: a little over the last one, so it rarely has to grow.
    let mut next_cap: usize = 1 << 20;
    let mut done_bytes: u64 = 0;
    loop {
        let n = match out.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        inner.bytes_in.fetch_add(n as u64, Ordering::Relaxed);
        pending.extend_from_slice(&buf[..n]);
        // resync if we ever lose packet alignment
        if pending.first().is_some_and(|&x| x != 0x47) {
            let k = pending.iter().position(|&x| x == 0x47).unwrap_or(pending.len());
            pending.drain(..k);
        }
        let whole = pending.len() / TS * TS;
        let mut guard = inner.buf.lock().unwrap();
        let b = &mut *guard;
        let mut start = 0;
        for i in (0..whole).step_by(TS) {
            let p = &pending[i..i + TS];
            let pid = (((p[1] & 0x1f) as u16) << 8) | p[2] as u16;
            let afc = (p[3] >> 4) & 3;
            let rai = afc & 2 != 0 && p[4] > 0 && p[5] & 0x40 != 0;
            match pid {
                PID_PAT => b.pat = Some(p.try_into().unwrap()),
                PID_PMT => b.pmt = Some(p.try_into().unwrap()),
                _ => {}
            }
            // New chunk at each video keyframe. (Fallback: by time, if the encoder never flags them.)
            let key = pid == PID_VIDEO && rai;
            saw_keyframe_flag |= key;
            let split = key || (!saw_keyframe_flag && last_split.elapsed() >= Duration::from_secs(SEGMENT_SECS as u64));
            if split || b.cur.is_none() {
                if let Some(mut c) = b.cur.take() {
                    c.extend_from_slice(&pending[start..i]);
                    next_cap = (c.len() + c.len() / 4).max(64 << 10);
                    done_bytes += c.len() as u64;
                    b.chunks.push_back(Chunk::from(c)); // exact size: no spare capacity held
                    while b.chunks.len() > keep {
                        if let Some(old) = b.chunks.pop_front() {
                            done_bytes -= old.len() as u64;
                        }
                    }
                }
                start = i;
                b.cur = Some(Vec::with_capacity(next_cap));
                last_split = Instant::now();
            }
        }
        if let Some(c) = b.cur.as_mut() {
            c.extend_from_slice(&pending[start..whole]);
        }
        if let Some(tx) = b.manual.as_ref().and_then(|m| m.tx.as_ref()) {
            let _ = tx.send(pending[..whole].to_vec());
        }
        inner.buf_chunks.store(b.chunks.len() as u32, Ordering::Relaxed);
        inner.buf_bytes.store(done_bytes + b.cur.as_ref().map_or(0, |c| c.len() as u64), Ordering::Relaxed);
        drop(guard);
        pending.drain(..whole);
    }
}

/// How the error for a clip that couldn't be saved starts.
pub const SAVE_FAILED: &str = "Couldn't save clip";

fn report(inner: &Inner, r: Result<PathBuf>) {
    let _ = inner.events.send(match r {
        Ok(p) => Event::ClipSaved(p),
        Err(e) => Event::Error(format!("{SAVE_FAILED}: {e:#}")),
    });
}

/// Let the recording's FFmpeg finish the file, then give it its real name.
fn finish_manual(mut m: ManualRec) -> Result<PathBuf> {
    drop(m.tx.take()); // no more data: the writer closes FFmpeg's input
    let r = m.writer.join().unwrap_or_else(|_| Err(anyhow!("recording writer panicked")));
    let has_data = std::fs::metadata(&m.part).map(|x| x.len() > 0).unwrap_or(false);
    if has_data {
        std::fs::rename(&m.part, &m.path).context("renaming the finished recording")?;
    } else {
        let _ = std::fs::remove_file(&m.part);
    }
    r.map(|()| m.path)
}

/// MPEG-TS → .mp4 by stream copy (no re-encode), restoring the audio track names.
/// The game and what was captured go in the file's tags, so they survive renaming the clip.
fn remux(inner: &Inner, parts: Vec<Chunk>, prefix: &str, game: Option<&str>) -> Result<PathBuf> {
    let name = format!("{prefix}_{}.mp4", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"));
    let out = make_game_folder(&inner.cfg.output_dir, game).join(name);
    let mut child = inner
        .tools
        .ffmpeg()
        .args(["-f", "mpegts", "-i", "pipe:0", "-map", "0", "-c", "copy", "-movflags", "+faststart"])
        .args(ffmpeg::mp4_tag_args(&inner.encoder))
        .args(title_args(&inner.track_titles))
        .args(ffmpeg::clip_tag_args(game, Some(&capture_label(&inner.cfg))))
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().unwrap();
    let w = std::thread::spawn(move || {
        for p in &parts {
            if stdin.write_all(p).is_err() {
                break;
            }
        }
    });
    let o = child.wait_with_output()?;
    let _ = w.join();
    if !o.status.success() {
        let _ = std::fs::remove_file(&out);
        return Err(anyhow!("{}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(out)
}

/// What a clip captured, kept in its tags: "Monitor 2" for a whole screen, "Window" for one app.
pub fn capture_label(cfg: &Config) -> String {
    match cfg.target {
        CaptureTarget::Monitor => format!("Monitor {}", cfg.monitor_index + 1),
        CaptureTarget::Window => "Window".to_string(),
    }
}

/// Which FFmpeg screen-capture source to use.
#[derive(Clone, Debug)]
pub enum VideoSource {
    /// Windows.Graphics.Capture (`gfxcapture`, FFmpeg 8.1+). Sees every frame of games and
    /// hardware-accelerated video (which Desktop Duplication misses when they use overlay planes).
    Wgc { monitor: Option<u32>, hwnd: Option<isize> },
    /// Desktop Duplication (`ddagrab`): fallback for older FFmpeg.
    Dda { monitor: u32 },
    /// GDI window capture (`gdigrab`): fallback for older FFmpeg.
    Gdi { title: String },
}

impl VideoSource {
    fn describe(&self) -> String {
        match self {
            VideoSource::Wgc { monitor: Some(m), .. } => format!("Windows Graphics Capture, monitor {}", m + 1),
            VideoSource::Wgc { .. } => "Windows Graphics Capture, window".into(),
            VideoSource::Dda { monitor } => {
                format!("Desktop Duplication, monitor {} (update FFmpeg to 8.1+ for smoother capture)", monitor + 1)
            }
            VideoSource::Gdi { .. } => "GDI window capture (update FFmpeg to 8.1+ for games/video)".into(),
        }
    }
}

fn has_gfxcapture(tools: &Tools) -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        tools
            .ffmpeg()
            .args(["-h", "filter=gfxcapture"])
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("monitor_idx"))
            .unwrap_or(false)
    })
}

/// When recording below native resolution from a whole monitor: the size to have Windows
/// Graphics Capture deliver frames at (resized on the GPU, keeping the monitor's shape), so
/// full-size frames are never copied to the CPU just to be shrunk there. With NVENC/AMF the
/// frames then go straight to the encoder. `None`: resize on the CPU as before.
/// (FFmpeg's `scale_d3d11` would also do this, but fails to create its texture on NVIDIA here.)
fn gpu_resize(cfg: &Config, source: &VideoSource) -> Option<(u32, u32)> {
    let VideoSource::Wgc { monitor: Some(m), .. } = source else { return None };
    if cfg.output_height == 0 || GPU_SCALE_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let mon = crate::winutil::list_monitors().into_iter().nth(*m as usize)?;
    if mon.width <= 0 || mon.height <= 0 || cfg.output_height as i32 >= mon.height {
        return None; // not shrinking: nothing to gain
    }
    let h = cfg.output_height & !1;
    let w = ((h as f64 * mon.width as f64 / mon.height as f64 / 2.0).round() as u32 * 2).max(2);
    Some((w, h))
}

fn pick_video_source(tools: &Tools, cfg: &Config) -> Result<VideoSource> {
    let wgc = has_gfxcapture(tools);
    Ok(match cfg.target {
        CaptureTarget::Monitor if wgc => VideoSource::Wgc { monitor: Some(cfg.monitor_index), hwnd: None },
        CaptureTarget::Monitor => VideoSource::Dda { monitor: cfg.monitor_index },
        CaptureTarget::Window if wgc => {
            let h = crate::winutil::find_window(&cfg.window_title)
                .ok_or_else(|| anyhow!("window \"{}\" not found; is it open? (refresh the list in Settings)", cfg.window_title))?;
            VideoSource::Wgc { monitor: None, hwnd: Some(h) }
        }
        CaptureTarget::Window => VideoSource::Gdi { title: cfg.window_title.clone() },
    })
}

/// Names of the audio tracks the capture will produce, in order.
pub fn track_titles(cfg: &Config, audio: &[AudioSpec]) -> Vec<String> {
    let label = |k: Kind| if k == Kind::System { "System" } else { "Microphone" }.to_string();
    match (audio.len(), cfg.audio_layout) {
        (0, _) => vec![],
        (1, _) => vec![label(audio[0].kind)],
        (_, AudioLayout::Mixed) => vec!["Mixed".into()],
        (_, AudioLayout::Separate) => vec!["Mixed".into(), label(audio[0].kind), label(audio[1].kind)],
    }
}

/// MP4 only keeps a track's name in `handler_name`; set `title` too for MKV/players that use it.
pub fn title_args(titles: &[String]) -> Vec<String> {
    let mut v = Vec::new();
    for (i, t) in titles.iter().enumerate() {
        v.push(format!("-metadata:s:a:{i}"));
        v.push(format!("title={t}"));
        v.push(format!("-metadata:s:a:{i}"));
        v.push(format!("handler_name={t}"));
    }
    v
}

/// One audio source; all sources share one FFmpeg input (`url`).
pub struct AudioSpec {
    pub url: String,
    pub kind: Kind,
}

/// The full FFmpeg command line for capturing. Kept separate so it can be tested/inspected.
/// `resize`: have the screen capture deliver frames at this size (see `gpu_resize`).
pub fn build_capture_args(
    cfg: &Config,
    encoder: &str,
    audio: &[AudioSpec],
    source: &VideoSource,
    resize: Option<(u32, u32)>,
) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|s| s.to_string()));
    push(&["-hide_banner", "-loglevel", "error", "-y"]);

    let fps = cfg.fps.max(1).to_string();
    let mouse = if cfg.draw_mouse { "1" } else { "0" };
    let gpu_frames = !matches!(source, VideoSource::Gdi { .. });
    // NVENC/AMF take the capture's GPU frames directly (no copy back to RAM).
    let direct = encoder.ends_with("_nvenc") || encoder.ends_with("_amf");
    let resize = resize.filter(|_| matches!(source, VideoSource::Wgc { .. }));
    // already the right size: NVENC/AMF take the capture's GPU frames directly (no copy to RAM)
    let zero_copy = gpu_frames && (cfg.output_height == 0 || resize.is_some()) && direct;

    match source {
        VideoSource::Wgc { monitor, hwnd } => {
            let target = match (monitor, hwnd) {
                (_, Some(h)) => format!("hwnd={h}"),
                (Some(m), None) => format!("monitor_idx={m}"),
                (None, None) => "monitor_idx=0".into(),
            };
            // Capture at up to 2x the output rate: when the game runs faster than the recording,
            // every output slot then gets a fresh frame (at exactly 1x, the game's frame times
            // don't line up with the slots and ~1 in 6 slots repeats a frame).
            let cap_rate = cfg.fps.max(1) * 2;
            let mut src = format!("gfxcapture={target}:max_framerate={cap_rate}:capture_cursor={mouse}");
            if let Some((w, h)) = resize {
                src += &format!(":width={w}:height={h}:resize_mode=scale_aspect");
            }
            push(&["-f", "lavfi", "-i", &src]);
        }
        VideoSource::Dda { monitor } => {
            let src = format!("ddagrab=output_idx={monitor}:framerate={fps}:draw_mouse={mouse}");
            push(&["-f", "lavfi", "-i", &src]);
        }
        VideoSource::Gdi { title } => {
            let title = format!("title={title}");
            push(&["-f", "gdigrab", "-framerate", &fps, "-draw_mouse", mouse, "-i", &title]);
        }
    }
    if let Some(first) = audio.first() {
        let ch = audio::stream_channels(audio.len()).to_string();
        push(&["-f", "f32le", "-ar", &audio::OUT_RATE.to_string(), "-ac", &ch, "-i", &first.url]);
    }

    // ---- filter graph
    let mut graph: Vec<String> = Vec::new();
    let scale =
        if cfg.output_height > 0 { format!("scale=-2:{}", cfg.output_height) } else { "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string() };
    // Windows Graphics Capture only delivers a frame when the content changes; `fps` turns that
    // into a steady frame rate (duplicating when idle) so the segments stay evenly timed.
    let steady = if matches!(source, VideoSource::Wgc { .. }) { format!("fps={fps},") } else { String::new() };
    graph.push(match (gpu_frames, zero_copy) {
        (true, true) => format!("[0:v]{steady}null[v]"),
        (true, false) if resize.is_some() => format!("[0:v]{steady}hwdownload,format=bgra,format=yuv420p[v]"),
        (true, false) => format!("[0:v]{steady}hwdownload,format=bgra,{scale},format=yuv420p[v]"),
        (false, _) => format!("[0:v]{scale},format=yuv420p[v]"),
    });
    // The audio input is already 48 kHz and paced; channels: [a L,R][b L,R][mix L,R] for two sources.
    let fmt = "aformat=sample_fmts=fltp:channel_layouts=stereo";
    let titles = track_titles(cfg, audio);
    let mut tracks: Vec<(String, String)> = Vec::new(); // (pad, title)
    match (audio.len(), cfg.audio_layout) {
        (0, _) => {}
        (1, _) => {
            graph.push(format!("[1:a]{fmt}[a1]"));
            tracks.push(("[a1]".into(), titles[0].clone()));
        }
        (_, AudioLayout::Mixed) => {
            graph.push(format!("[1:a]pan=stereo|c0=c4|c1=c5,{fmt}[mix]"));
            tracks.push(("[mix]".into(), titles[0].clone()));
        }
        (_, AudioLayout::Separate) => {
            graph.push(format!(
                "[1:a]asplit=3[x][y][z];[x]pan=stereo|c0=c4|c1=c5,{fmt}[mix];[y]pan=stereo|c0=c0|c1=c1,{fmt}[a1];[z]pan=stereo|c0=c2|c1=c3,{fmt}[a2]"
            ));
            tracks.push(("[mix]".into(), titles[0].clone()));
            tracks.push(("[a1]".into(), titles[1].clone()));
            tracks.push(("[a2]".into(), titles[2].clone()));
        }
    }
    // Video and audio in separate filter graphs: in a shared graph, waiting audio can stall the video.
    push(&["-filter_complex", &graph[0]]);
    if graph.len() > 1 {
        let audio_graph = graph[1..].join(";");
        push(&["-filter_complex", &audio_graph]);
    }
    push(&["-map", "[v]"]);
    for (i, (pad, title)) in tracks.iter().enumerate() {
        push(&["-map", pad, &format!("-metadata:s:a:{i}"), &format!("title={title}")]);
    }

    // ---- encoding
    push(&["-c:v", encoder]);
    a.extend(ffmpeg::quality_args(encoder, cfg.quality));
    let mut push = |xs: &[&str]| a.extend(xs.iter().map(|s| s.to_string()));
    let gop = (cfg.fps * SEGMENT_SECS).to_string();
    push(&["-g", &gop, "-force_key_frames", &format!("expr:gte(t,n_forced*{SEGMENT_SECS})")]);
    if encoder.ends_with("_nvenc") {
        push(&["-forced-idr", "1"]);
    }
    if !tracks.is_empty() {
        push(&["-c:a", "aac", "-b:a", &format!("{}k", cfg.audio_bitrate_k)]);
    }

    // ---- stream MPEG-TS to our stdout (kept in RAM; see read_stream)
    push(&["-thread_queue_size", "1024", "-f", "mpegts", "-muxdelay", "0", "-muxpreload", "0", "pipe:1"]);
    a
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "needs local test media in /tmp/t"]
    fn print_capture_args() {
        let mut c = Config::default();
        c.target = CaptureTarget::Window;
        c.window_title = "TESTWIN".into();
        c.fps = 30;
        c.record_mic = true;
        let a = vec![
            AudioSpec { url: "tcp://127.0.0.1:50211?listen=1".into(), kind: Kind::System },
            AudioSpec { url: "tcp://127.0.0.1:50211?listen=1".into(), kind: Kind::Mic },
        ];
        let args = build_capture_args(&c, "libx264", &a, &VideoSource::Gdi { title: "TESTWIN".into() }, None);
        std::fs::write("/tmp/t/capture_args.json", serde_json::to_string(&args).unwrap()).unwrap();
        let mut c2 = Config::default();
        c2.fps = 60;
        for (enc, h) in [("h264_nvenc", 0), ("h264_nvenc", 1080), ("libx264", 0)] {
            c2.output_height = h;
            for gpu in [None, Some((1920, 1080))] {
                let a2 = build_capture_args(&c2, enc, &a[..1], &VideoSource::Wgc { monitor: Some(0), hwnd: None }, gpu);
                println!("{}", a2.join(" "));
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default)]
mod ram_tests {
    use super::*;

    #[test]
    #[ignore = "runs a 9 s live FFmpeg stream"]
    fn ram_buffer_replay_and_manual() {
        let tools = Tools::locate("").unwrap();
        let mut cfg = Config::default();
        cfg.replay_seconds = 3;
        cfg.output_dir = std::env::temp_dir().join("kept_ramtest");
        let _ = std::fs::remove_dir_all(&cfg.output_dir);
        std::fs::create_dir_all(&cfg.output_dir).unwrap();
        // a live source at real-time speed, shaped like Kept's capture output
        let mut child = std::process::Command::new(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=60",
                "-re",
                "-f",
                "lavfi",
                "-i",
                "sine=440",
                "-t",
                "9",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-map",
                "1:a",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-g",
                "60",
                "-force_key_frames",
                "expr:gte(t,n_forced*1)",
                "-c:a",
                "aac",
                "-f",
                "mpegts",
                "-muxdelay",
                "0",
                "-muxpreload",
                "0",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let inner = Arc::new(Inner {
            tools: tools.clone(),
            cfg,
            encoder: "libx264".into(),
            events: tx,
            child: Mutex::new(child),
            stdin: Mutex::new(None),
            audio: Mutex::new(None),
            audio_kinds: Vec::new(),
            stderr_tail: Arc::new(Mutex::new(vec![])),
            buf: Mutex::new(Buffer::default()),
            reader: Mutex::new(None),
            bytes_in: AtomicU64::new(0),
            buf_bytes: AtomicU64::new(0),
            buf_chunks: AtomicU32::new(0),
            manual_on: AtomicBool::new(false),
            track_titles: vec!["Mixed".into(), "System".into(), "Microphone".into()],
            gpu_scale: false,
            stopping: AtomicBool::new(false),
            exited: AtomicBool::new(false),
        });
        let i2 = inner.clone();
        let reader = std::thread::spawn(move || read_stream(&i2, stdout));
        let rec = Recorder { inner: inner.clone() };
        std::thread::sleep(Duration::from_secs(2));
        rec.begin_manual(None, None);
        assert!(rec.is_manual());
        std::thread::sleep(Duration::from_secs(4)); // t = 6 s
        rec.save_replay(Some("Test Game".into()), Some("Test Game".into()));
        rec.end_manual();
        let mut saved = vec![];
        let deadline = Instant::now() + Duration::from_secs(15);
        while saved.len() < 2 && Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(Event::ClipSaved(p)) => saved.push(p),
                Ok(Event::Error(e)) => panic!("{e}"),
                _ => {}
            }
        }
        let _ = inner.child.lock().unwrap().kill();
        let _ = reader.join();
        assert_eq!(saved.len(), 2, "both clips saved");
        let dirs: std::collections::HashSet<_> = saved.iter().map(|p| p.parent().unwrap().to_path_buf()).collect();
        let base = inner.cfg.output_dir.clone();
        assert_eq!(dirs, [base.join("Test Game"), base.join("Desktop")].into(), "each clip is in its folder");
        println!("chunks held in RAM: {}", inner.buf.lock().unwrap().chunks.len());
        // live preview: newest keyframe chunk decodes to a picture
        let ts = rec.latest_chunk().expect("a complete chunk");
        let img = crate::ffmpeg::frame_from_ts(&tools, ts, 160).expect("live preview frame");
        println!("live preview frame {}x{}, buffer {} bytes, {} s", img.width(), img.height(), rec.buffer_bytes(), rec.buffered_secs());
        for p in saved {
            let info = crate::ffmpeg::probe(&tools, &p).unwrap();
            let o = std::process::Command::new(&tools.ffprobe)
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v",
                    "-show_entries",
                    "frame=key_frame",
                    "-read_intervals",
                    "%+#1",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&p)
                .output()
                .unwrap();
            println!(
                "{}  duration {:.2}s  {}x{}  tracks {:?}  first frame keyframe: {}",
                p.file_name().unwrap().to_string_lossy(),
                info.duration,
                info.width,
                info.height,
                info.audio_tracks,
                String::from_utf8_lossy(&o.stdout).trim()
            );
        }
    }
}
