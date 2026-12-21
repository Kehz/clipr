//! Audio capture with cpal (WASAPI on Windows), streamed into FFmpeg over a private named pipe
//! (a local TCP socket on other systems).
//!
//! * The device callbacks hand frames to the feeder through lock-free ring buffers, so the
//!   real-time audio thread never waits on a lock.
//! * System audio: building an *input* stream on an *output* device makes WASAPI use loopback mode.
//! * All sources are resampled to 48 kHz stereo and sent to FFmpeg as ONE interleaved stream
//!   (system L/R, mic L/R, mix L/R). FFmpeg pauses its screen capture whenever an audio input
//!   lags, so we never let FFmpeg wait on audio: one input, paced by the wall clock, with
//!   silence filled in immediately when a device has nothing (loopback is silent when nothing
//!   plays) and excess dropped when a device clock runs fast. The mix is done here too, because
//!   FFmpeg's `amix` waits for the slowest input.

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Rate of the stream sent to FFmpeg.
pub const OUT_RATE: u32 = 48_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// What you hear (loopback of an output device).
    System,
    /// Microphone / line-in.
    Mic,
}

fn device_name(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| d.to_string())
}

/// Runs `f` (cpal device lookup / stream setup) on a fresh thread in COM's multithreaded
/// apartment, and waits for it.
///
/// cpal's WASAPI calls run in whatever COM apartment the calling thread is in. Clipr's UI thread
/// is a single-threaded apartment (winit sets one up for drag and drop), and some audio drivers
/// then refuse to activate the device with RPC_E_CHANGED_MODE ("Cannot change thread mode after
/// it is set"): seen with a wireless headset when the capture restarted after the PC woke up. A
/// new thread carries no such state. The process-wide MTA usage count keeps the apartment (and
/// the objects made in it) alive after the thread exits.
fn in_mta<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        s.spawn(|| {
            #[cfg(windows)]
            let inited = unsafe {
                use std::sync::Once;
                use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
                static MTA: Once = Once::new();
                MTA.call_once(|| {
                    let mut cookie = std::ptr::null_mut();
                    CoIncrementMTAUsage(&mut cookie); // never released: the MTA lives as long as Clipr
                });
                CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) >= 0
            };
            let out = f();
            #[cfg(windows)]
            if inited {
                unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
            }
            out
        })
        .join()
        .unwrap_or_else(|p| std::panic::resume_unwind(p))
    })
}

/// Device names for the settings dropdowns.
pub fn list_devices(kind: Kind) -> Vec<String> {
    in_mta(|| list_devices_here(kind))
}

fn list_devices_here(kind: Kind) -> Vec<String> {
    let host = cpal::default_host();
    let devs = match kind {
        Kind::System => host.output_devices().map(|d| d.collect::<Vec<_>>()),
        Kind::Mic => host.input_devices().map(|d| d.collect::<Vec<_>>()),
    };
    devs.map(|v| v.iter().map(device_name).collect()).unwrap_or_default()
}

/// The enumerated device called `name` (a specific endpoint, not the "follow the default" handle).
fn named_device(kind: Kind, name: &str) -> Option<cpal::Device> {
    let host = cpal::default_host();
    match kind {
        Kind::System => host.output_devices().ok().and_then(|mut d| d.find(|d| device_name(d) == name)),
        Kind::Mic => host.input_devices().ok().and_then(|mut d| d.find(|d| device_name(d) == name)),
    }
}

/// The device to open, and whether it is the system default (used when `name` is empty or gone).
fn find_device(kind: Kind, name: &str) -> Result<(cpal::Device, bool)> {
    if !name.is_empty()
        && let Some(d) = named_device(kind, name)
    {
        return Ok((d, false));
    }
    let host = cpal::default_host();
    match kind {
        Kind::System => host.default_output_device(),
        Kind::Mic => host.default_input_device(),
    }
    .map(|d| (d, true))
    .ok_or_else(|| anyhow!("no default {} device", if kind == Kind::System { "output" } else { "input" }))
}

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now_ms() -> u64 {
    EPOCH.elapsed().as_millis() as u64
}

/// Receiving end of one device's frames (stereo), plus when data last arrived.
struct Ring {
    rx: rtrb::Consumer<[f32; 2]>,
    last_push: Arc<AtomicU64>,
}

impl Ring {
    fn stalled(&self) -> bool {
        now_ms().saturating_sub(self.last_push.load(Ordering::Relaxed)) >= 50
    }
}

pub struct AudioSource {
    pub kind: Kind,
    rate: u32,
    ring: Option<Ring>,
    stream: cpal::Stream,
}

impl AudioSource {
    pub fn open(kind: Kind, name: &str) -> Result<Self> {
        in_mta(|| Self::open_here(kind, name)).or_else(|first| {
            // Some drivers (seen with a HyperX wireless headset right after the PC wakes) refuse
            // activation with RPC_E_CHANGED_MODE from the MTA too. One more go on a plain new
            // thread, where cpal sets up its own (single-threaded) apartment; if that also fails,
            // report the first error. The app retries the whole start a little later.
            std::thread::scope(|s| s.spawn(|| Self::open_here(kind, name)).join())
                .unwrap_or_else(|p| std::panic::resume_unwind(p))
                .map_err(|_| first)
        })
    }

    fn open_here(kind: Kind, name: &str) -> Result<Self> {
        let (dev, is_default) = find_device(kind, name)?;
        match Self::open_device(kind, &dev) {
            // cpal opens the default device through ActivateAudioInterfaceAsync (so the stream
            // follows default-device changes). After the PC wakes, with a wireless headset as the
            // default, that activation has failed with RPC_E_CHANGED_MODE. Fall back to opening
            // the endpoint itself, by name; if that fails too, report the first error.
            Err(e) if is_default => match named_device(kind, &device_name(&dev)) {
                Some(d) => Self::open_device(kind, &d).map_err(|_| e),
                None => Err(e),
            },
            r => r,
        }
    }

    fn open_device(kind: Kind, dev: &cpal::Device) -> Result<Self> {
        let sup = match kind {
            Kind::System => dev.default_output_config(),
            Kind::Mic => dev.default_input_config(),
        }
        .with_context(|| format!("querying audio format of '{}'", device_name(dev)))?;
        let config = sup.config();
        let (rate, channels) = (config.sample_rate, config.channels as usize);
        // Holds up to ~5 s; if nothing reads it (stalled feeder), new audio is dropped.
        let (mut tx, rx) = rtrb::RingBuffer::<[f32; 2]>::new(rate as usize * 5);
        let last_push = Arc::new(AtomicU64::new(now_ms()));

        let last = last_push.clone();
        let mut frame: Vec<f32> = Vec::with_capacity(channels);
        let push = move |samples: &mut dyn Iterator<Item = f32>| {
            for s in samples {
                frame.push(s);
                if frame.len() == channels {
                    let _ = tx.push(to_stereo(&frame));
                    frame.clear();
                }
            }
            last.store(now_ms(), Ordering::Relaxed);
        };
        let stream =
            build_stream(dev, config, sup.sample_format(), push).with_context(|| format!("opening audio device '{}'", device_name(dev)))?;
        stream.play().context("starting audio stream")?;
        Ok(Self { kind, rate, ring: Some(Ring { rx, last_push }), stream })
    }
}

/// Down/up-mix any channel layout to stereo.
fn to_stereo(f: &[f32]) -> [f32; 2] {
    const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
    match f.len() {
        0 => [0.0, 0.0],
        1 => [f[0], f[0]],
        2 => [f[0], f[1]],
        // WASAPI order: FL FR FC LFE (BL BR) (SL SR)
        n => {
            let (mut l, mut r) = (f[0] + K * f[2], f[1] + K * f[2]);
            let mut i = 4;
            while i + 1 < n {
                l += K * f[i];
                r += K * f[i + 1];
                i += 2;
            }
            [l, r]
        }
    }
}

/// Number of interleaved channels FFmpeg receives for `n` sources: 2, or 6 (a, b, mix).
pub fn stream_channels(n: usize) -> u16 {
    if n >= 2 { 6 } else { 2 }
}

/// Per-source processing applied before sending to FFmpeg.
#[derive(Clone, Copy, Debug)]
pub struct SourceOpts {
    /// Linear gain (1.0 = unchanged).
    pub gain: f32,
    /// RNNoise noise suppression.
    pub denoise: bool,
}

/// RNNoise works on mono 480-sample (10 ms) frames at 48 kHz; this streams through it with a
/// fixed 10 ms delay so it can process any number of frames per call.
struct Denoiser {
    state: Box<nnnoiseless::DenoiseState<'static>>,
    inq: Vec<f32>,
    outq: VecDeque<f32>,
    frame: Vec<f32>,
}

impl Denoiser {
    fn new() -> Self {
        let n = nnnoiseless::DenoiseState::FRAME_SIZE;
        Self {
            state: nnnoiseless::DenoiseState::new(),
            inq: Vec::with_capacity(n * 2),
            outq: std::iter::repeat_n(0.0, n).collect(),
            frame: vec![0.0; n],
        }
    }

    fn process(&mut self, frames: &mut [[f32; 2]]) {
        let n = nnnoiseless::DenoiseState::FRAME_SIZE;
        for f in frames.iter() {
            self.inq.push((f[0] + f[1]) * 0.5 * 32768.0); // RNNoise expects 16-bit-range floats
        }
        while self.inq.len() >= n {
            self.state.process_frame(&mut self.frame, &self.inq[..n]);
            self.outq.extend(self.frame.iter().map(|v| v / 32768.0));
            self.inq.drain(..n);
        }
        for f in frames.iter_mut() {
            let v = self.outq.pop_front().unwrap_or(0.0);
            *f = [v, v];
        }
    }
}

/// Where FFmpeg reads the audio from. On Windows a named pipe that only this PC can open and
/// only one client can connect to; elsewhere a localhost TCP port that FFmpeg listens on.
pub struct Endpoint {
    /// What to give FFmpeg's `-i`.
    pub url: String,
    #[cfg(windows)]
    pipe: usize,
    #[cfg(not(windows))]
    port: u16,
}

impl Endpoint {
    #[cfg(windows)]
    pub fn new() -> Result<Self> {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND};
        use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let url = format!(r"\\.\pipe\clipr-audio-{}-{:x}", std::process::id(), nonce);
        let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1 << 20,
                0,
                0,
                std::ptr::null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(anyhow!("couldn't create the audio pipe: {}", std::io::Error::last_os_error()));
        }
        Ok(Self { url, pipe: h as usize })
    }

    #[cfg(not(windows))]
    pub fn new() -> Result<Self> {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        let port = l.local_addr()?.port();
        Ok(Self { url: format!("tcp://127.0.0.1:{port}?listen=1"), port })
    }

    /// Wait for FFmpeg to open the audio input. `None` if stopped first or it never came.
    #[cfg(windows)]
    fn connect(self, stop: &AtomicBool) -> Option<Box<dyn Write + Send>> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError};
        use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
        let h = self.pipe as windows_sys::Win32::Foundation::HANDLE;
        // Owning the handle as a File closes it whatever happens next.
        let file = unsafe { std::fs::File::from_raw_handle(h as _) };
        let ok = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) } != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
        if !ok || stop.load(Ordering::Relaxed) {
            return None;
        }
        Some(Box::new(file))
    }

    #[cfg(not(windows))]
    fn connect(self, stop: &AtomicBool) -> Option<Box<dyn Write + Send>> {
        // FFmpeg opens its inputs one by one, so keep retrying for a while.
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if stop.load(Ordering::Relaxed) || Instant::now() > deadline {
                return None;
            }
            match std::net::TcpStream::connect(("127.0.0.1", self.port)) {
                Ok(s) => {
                    let _ = s.set_nodelay(true);
                    return Some(Box::new(s));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(30)),
            }
        }
    }
}

/// Wake a feeder that is still waiting for FFmpeg to connect (by connecting ourselves).
#[cfg(windows)]
fn unblock(url: &str) {
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe { CreateFileW(wide.as_ptr(), GENERIC_READ, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h != INVALID_HANDLE_VALUE {
        unsafe { CloseHandle(h) };
    }
}

#[cfg(not(windows))]
fn unblock(_url: &str) {}

/// Owns the open devices and the thread that feeds FFmpeg.
pub struct Feeder {
    sources: Vec<AudioSource>,
    /// Peak level per source since it was last read (f32 bits), for the UI's meters.
    pub levels: Arc<Vec<std::sync::atomic::AtomicU32>>,
    /// Set when the audio clock jumped (PC slept, or FFmpeg stopped reading for seconds): the
    /// capture should be restarted, since audio and video can't be lined up again.
    pub resync: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    url: String,
    thread: Option<JoinHandle<()>>,
}

impl Feeder {
    /// Stream the sources to FFmpeg through `endpoint` once FFmpeg opens it.
    pub fn start(mut sources: Vec<AudioSource>, opts: Vec<SourceOpts>, endpoint: Endpoint) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let srcs: Vec<(Ring, f64, SourceOpts)> =
            sources.iter_mut().zip(opts).filter_map(|(s, o)| s.ring.take().map(|r| (r, s.rate as f64 / OUT_RATE as f64, o))).collect();
        let st = stop.clone();
        let levels: Arc<Vec<std::sync::atomic::AtomicU32>> =
            Arc::new((0..srcs.len()).map(|_| std::sync::atomic::AtomicU32::new(0)).collect());
        let lv = levels.clone();
        let resync = Arc::new(AtomicBool::new(false));
        let rsy = resync.clone();
        let url = endpoint.url.clone();
        let thread = std::thread::spawn(move || {
            if let Some(out) = endpoint.connect(&st) {
                feed(srcs, out, st, lv, rsy);
            }
        });
        Self { sources, levels, resync, stop, url, thread: Some(thread) }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for s in &self.sources {
            let _ = s.stream.pause();
        }
        if let Some(h) = self.thread.take() {
            if !h.is_finished() {
                unblock(&self.url); // in case it's still waiting for FFmpeg
            }
            let _ = h.join();
        }
    }
}

impl Drop for Feeder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Per-source resampling state (linear interpolation into 48 kHz).
struct Rs {
    ring: Ring,
    ratio: f64, // input frames per output frame
    pos: f64,   // fractional read position into the queue front
    gain: f32,
    denoise: Option<Denoiser>,
}

/// Most audio sent in one go (100 ms). Keeps every buffer and pipe write small, whatever happens.
const MAX_CHUNK_MS: u64 = 100;
/// Behind the clock by more than this (the PC slept): don't try to make it up. Filling hours of
/// silence at once is what ran FFmpeg out of memory.
const MAX_GAP_MS: u64 = 5_000;
/// Most audio held back while FFmpeg isn't reading it. FFmpeg stops reading audio whenever the
/// video has no new frames (Windows only sends a frame when something on screen changes, so a
/// still desktop can go a minute with only the taskbar clock ticking). That audio is kept here
/// and handed over once frames come again, so the two stay in step without a restart. Memory is
/// only used while the screen is still (about 1.2 MB a second with three tracks) and is freed as
/// soon as FFmpeg reads it. Past this, the capture is restarted as before.
const MAX_BACKLOG_MS: u64 = if cfg!(test) { 3_000 } else { 90_000 };
/// Spare write buffers kept for reuse, so a steady stream doesn't allocate.
const SPARE_BUFFERS: usize = 8;

/// Write all of `buf` (whole frames). A short write keeps its place, so the stream never gets
/// out of frame alignment, and brief errors are retried instead of closing the pipe mid-frame.
/// `false` once FFmpeg has gone away.
fn write_frames(out: &mut dyn Write, mut buf: &[u8], stop: &AtomicBool) -> bool {
    use std::io::ErrorKind as K;
    let mut fails = 0;
    while !buf.is_empty() {
        match out.write(buf) {
            Ok(0) => return false,
            Ok(n) => {
                buf = &buf[n..];
                fails = 0;
            }
            Err(e) if matches!(e.kind(), K::BrokenPipe | K::NotConnected | K::ConnectionReset | K::ConnectionAborted) => return false,
            Err(e) if e.kind() == K::Interrupted => {}
            Err(e) => {
                fails += 1;
                if fails > 50 || stop.load(Ordering::Relaxed) {
                    crate::logfile::write(&format!("Audio pipe write failed: {e}"), true);
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    true
}

/// Hands audio to FFmpeg on its own thread, so the clock-paced feeder never blocks on the pipe.
/// Chunks wait in a queue while FFmpeg isn't reading; `backlog` counts their bytes.
struct PipeWriter {
    tx: std::sync::mpsc::Sender<Vec<u8>>,
    spare: std::sync::mpsc::Receiver<Vec<u8>>,
    backlog: Arc<AtomicU64>,
    gone: Arc<AtomicBool>,
}

impl PipeWriter {
    fn start(mut sock: Box<dyn Write + Send>, stop: Arc<AtomicBool>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (spare_tx, spare) = std::sync::mpsc::sync_channel::<Vec<u8>>(SPARE_BUFFERS);
        let backlog = Arc::new(AtomicU64::new(0));
        let gone = Arc::new(AtomicBool::new(false));
        let (bl, gn) = (backlog.clone(), gone.clone());
        // Not joined: if FFmpeg is stuck, a write can block until FFmpeg is closed, and closing
        // the pipe (FFmpeg exiting) is what ends it.
        std::thread::spawn(move || {
            while let Ok(mut buf) = rx.recv() {
                let ok = !stop.load(Ordering::Relaxed) && write_frames(&mut *sock, &buf, &stop);
                bl.fetch_sub(buf.len() as u64, Ordering::Relaxed);
                if !ok {
                    gn.store(true, Ordering::Relaxed);
                    return; // FFmpeg closed (or we're stopping): the rest is dropped with `rx`
                }
                buf.clear();
                let _ = spare_tx.try_send(buf); // reuse it unless enough are spare already
            }
            let _ = sock.flush();
        });
        Self { tx, spare, backlog, gone }
    }

    /// An empty buffer for `len` bytes (a reused one when there is one). Sized to fit, so a
    /// long backlog of small chunks doesn't hold much more memory than the audio itself.
    fn buffer(&self, len: usize) -> Vec<u8> {
        let mut b = self.spare.try_recv().unwrap_or_default();
        b.reserve_exact(len);
        b
    }

    /// Queue `buf` for FFmpeg. `false` once FFmpeg has gone away.
    fn send(&self, buf: Vec<u8>) -> bool {
        if self.gone.load(Ordering::Relaxed) {
            return false;
        }
        self.backlog.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.tx.send(buf).is_ok()
    }

    fn backlog_bytes(&self) -> u64 {
        self.backlog.load(Ordering::Relaxed)
    }
}

fn feed(
    srcs: Vec<(Ring, f64, SourceOpts)>,
    sock: Box<dyn Write + Send>,
    stop: Arc<AtomicBool>,
    levels: Arc<Vec<std::sync::atomic::AtomicU32>>,
    resync: Arc<AtomicBool>,
) {
    let pipe = PipeWriter::start(sock, stop.clone());
    let mut rs: Vec<Rs> = srcs
        .into_iter()
        .map(|(ring, ratio, o)| Rs { ring, ratio, pos: 0.0, gain: o.gain, denoise: o.denoise.then(Denoiser::new) })
        .collect();
    for r in rs.iter_mut() {
        // start "now"
        let n = r.ring.rx.slots();
        if let Ok(c) = r.ring.rx.read_chunk(n) {
            c.commit_all();
        }
    }
    let n_src = rs.len();
    let out_ch = stream_channels(n_src) as usize;
    let rate = OUT_RATE as u64;
    let lead = rate * 40 / 1000; // run 40 ms ahead of the clock
    let slack = rate * 40 / 1000; // drift allowed before padding/dropping
    let max_chunk = rate * MAX_CHUNK_MS / 1000;
    let max_gap = rate * MAX_GAP_MS / 1000;
    let mut start = Instant::now();
    let mut written: u64 = 0;
    // One buffer per source, reused every pass (no allocations in the steady state).
    let mut per_src: Vec<Vec<[f32; 2]>> = vec![Vec::new(); n_src];
    let max_backlog = rate * MAX_BACKLOG_MS / 1000 * out_ch as u64 * 4; // bytes
    let mut backlog_full = false;

    while !stop.load(Ordering::Relaxed) {
        // 5 ms passes: devices deliver every ~10 ms, and waking at the same rate as them
        // lines up badly (tested: 10 ms passes glitch the mic several times more often).
        std::thread::sleep(Duration::from_millis(5));
        let mut target = (start.elapsed().as_secs_f64() * rate as f64) as u64 + lead;
        if target <= written {
            continue;
        }
        if target - written > max_gap {
            // Big jump: move our clock instead of sending the whole gap, and ask for a restart.
            let behind = (target - written) as f64 / rate as f64;
            start += Duration::from_secs_f64((target - written - lead) as f64 / rate as f64);
            target = written + lead;
            for r in rs.iter_mut() {
                let n = r.ring.rx.slots(); // what piled up meanwhile is stale
                if let Ok(c) = r.ring.rx.read_chunk(n) {
                    c.commit_all();
                }
                r.pos = 0.0;
            }
            crate::logfile::write(&format!("Audio clock jumped {behind:.1} s (PC asleep)."), true);
            resync.store(true, Ordering::Relaxed);
        }
        let desired = (target - written).min(max_chunk);

        // How many output frames each source can supply; silent/stalled devices don't hold us back.
        let mut n = desired;
        let mut best = 0u64;
        for r in &rs {
            let can = ((r.ring.rx.slots() as f64 - 1.0 - r.pos) / r.ratio).floor().max(0.0) as u64;
            best = best.max(can);
            if !r.ring.stalled() {
                n = n.min(can);
            }
        }
        // Never fall more than `slack` behind the clock. Go as far as the best-supplied source
        // can (only the stalled one gets silence); if every source is stalled, pad them all.
        if written + n + slack < target {
            n = if best > 0 { best.min(desired) } else { desired.saturating_sub(slack / 2) };
        }
        if n == 0 {
            continue;
        }

        let mut bytes = pipe.buffer(n as usize * out_ch * 4);
        for (k, r) in rs.iter_mut().enumerate() {
            let out = &mut per_src[k];
            out.clear();
            let avail = r.ring.rx.slots();
            let Ok(chunk) = r.ring.rx.read_chunk(avail) else {
                out.resize(n as usize, [0.0, 0.0]);
                continue;
            };
            let (s1, s2) = chunk.as_slices();
            let get = |i: usize| if i < s1.len() { s1.get(i) } else { s2.get(i - s1.len()) };
            for j in 0..n {
                let x = r.pos + j as f64 * r.ratio;
                let i = x as usize;
                let f = (x - i as f64) as f32;
                match (get(i), get(i + 1)) {
                    (Some(a), Some(b)) => out.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]),
                    (Some(a), None) => out.push(*a),
                    _ => out.push([0.0, 0.0]), // device had nothing: silence
                }
            }
            let adv = r.pos + n as f64 * r.ratio;
            let mut consumed = (adv as usize).min(avail);
            r.pos = if consumed < adv as usize { 0.0 } else { adv - adv.floor() };
            // Device running ahead of the clock: drop the excess (keep ~10 ms).
            let keep = (rate as f64 * r.ratio * 0.010) as usize + 1;
            let excess_limit = (slack as f64 * r.ratio) as usize;
            let left = avail - consumed;
            if left > excess_limit + keep {
                consumed += left - keep;
                r.pos = 0.0;
            }
            chunk.commit(consumed);
            if let Some(d) = r.denoise.as_mut() {
                d.process(out);
            }
            if r.gain != 1.0 {
                for f in out.iter_mut() {
                    f[0] = (f[0] * r.gain).clamp(-1.0, 1.0);
                    f[1] = (f[1] * r.gain).clamp(-1.0, 1.0);
                }
            }
            let peak = out.iter().fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
            if let Some(l) = levels.get(k) {
                l.fetch_max(peak.to_bits(), Ordering::Relaxed); // positive f32 bits order like the values
            }
        }
        for j in 0..n as usize {
            for s in &per_src {
                bytes.extend_from_slice(&s[j][0].to_le_bytes());
                bytes.extend_from_slice(&s[j][1].to_le_bytes());
            }
            if out_ch == 6 {
                let l = (per_src[0][j][0] + per_src[1][j][0]).clamp(-1.0, 1.0);
                let r = (per_src[0][j][1] + per_src[1][j][1]).clamp(-1.0, 1.0);
                bytes.extend_from_slice(&l.to_le_bytes());
                bytes.extend_from_slice(&r.to_le_bytes());
            }
        }
        debug_assert_eq!(bytes.len(), n as usize * out_ch * 4);
        written += n;
        if pipe.backlog_bytes() + bytes.len() as u64 > max_backlog {
            // FFmpeg hasn't read audio for a long time (still screen, or FFmpeg is stuck):
            // stop holding more and ask for a restart, as after a sleep.
            if !backlog_full {
                backlog_full = true;
                crate::logfile::write(&format!("FFmpeg hasn't read audio for {} s: restarting the capture.", MAX_BACKLOG_MS / 1000), true);
                resync.store(true, Ordering::Relaxed);
            }
            continue;
        }
        if !pipe.send(bytes) {
            return; // FFmpeg closed
        }
    }
}

fn build_stream<F>(dev: &cpal::Device, config: cpal::StreamConfig, fmt: cpal::SampleFormat, mut push: F) -> Result<cpal::Stream>
where
    F: FnMut(&mut dyn Iterator<Item = f32>) + Send + 'static,
{
    use cpal::SampleFormat as S;
    let err = |e| eprintln!("audio stream error: {e}");
    macro_rules! conv {
        ($t:ty, $f:expr) => {
            dev.build_input_stream::<$t, _, _>(config, move |d: &[$t], _| push(&mut d.iter().map($f)), err, None)
        };
    }
    let s = match fmt {
        S::F32 => conv!(f32, |&s| s),
        S::F64 => conv!(f64, |&s| s as f32),
        S::I16 => conv!(i16, |&s| s as f32 / 32768.0),
        S::I32 => conv!(i32, |&s| s as f32 / 2147483648.0),
        S::U16 => conv!(u16, |&s| (s as f32 - 32768.0) / 32768.0),
        S::U8 => conv!(u8, |&s| (s as f32 - 128.0) / 128.0),
        S::I8 => conv!(i8, |&s| s as f32 / 128.0),
        other => return Err(anyhow!("unsupported sample format {other:?}")),
    }?;
    Ok(s)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::Read;

    /// Fake device: pushes a sine at `rate` in 10 ms bursts, like WASAPI does.
    pub(super) fn fake(rate: u32, freq: f32, stop: Arc<AtomicBool>, silent_after: Option<f64>) -> Ring {
        let (mut tx, rx) = rtrb::RingBuffer::<[f32; 2]>::new(rate as usize * 5);
        let last_push = Arc::new(AtomicU64::new(now_ms()));
        let last = last_push.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let mut n: u64 = 0;
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                let el = t0.elapsed().as_secs_f64();
                if silent_after.is_some_and(|s| el > s) {
                    continue; // like loopback when nothing plays
                }
                let want = (el * rate as f64) as u64;
                while n < want {
                    let v = 0.3 * (2.0 * std::f32::consts::PI * freq * n as f32 / rate as f32).sin();
                    let _ = tx.push([v, v]);
                    n += 1;
                }
                last.store(now_ms(), Ordering::Relaxed);
            }
        });
        Ring { rx, last_push }
    }

    #[test]
    fn feeder_paces_resamples_and_mixes() {
        let stop = Arc::new(AtomicBool::new(false));
        let sys = fake(48_000, 440.0, stop.clone(), Some(1.0)); // goes silent after 1 s
        let mic = fake(44_100, 880.0, stop.clone(), None);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let st = stop.clone();
        let sock: Box<dyn Write + Send> = Box::new(std::net::TcpStream::connect(("127.0.0.1", port)).unwrap());
        let h = std::thread::spawn(move || {
            feed(
                vec![
                    (sys, 1.0, SourceOpts { gain: 1.0, denoise: false }),
                    (mic, 44_100.0 / 48_000.0, SourceOpts { gain: 1.0, denoise: false }),
                ],
                sock,
                st,
                Arc::new(vec![std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)]),
                Arc::new(AtomicBool::new(false)),
            )
        });
        let (mut s, _) = l.accept().unwrap();
        let t0 = Instant::now();
        let mut data = Vec::new();
        let mut buf = [0u8; 65536];
        let mut lags = Vec::new();
        while t0.elapsed() < Duration::from_secs(3) {
            let n = s.read(&mut buf).unwrap();
            data.extend_from_slice(&buf[..n]);
            let frames = data.len() / (6 * 4);
            lags.push(t0.elapsed().as_secs_f64() - frames as f64 / 48_000.0);
        }
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let f: Vec<f32> = data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let frames = f.len() / 6;
        let max_behind = lags.iter().cloned().fold(f64::MIN, f64::max);
        println!("frames {frames} ({:.3} s in 3 s), worst lag behind clock {:.0} ms", frames as f64 / 48_000.0, max_behind * 1000.0);
        assert!(max_behind < 0.06, "audio fell behind the clock by {max_behind}");
        // mic channel (2) must be a continuous sine: count dropouts (zero samples mid-stream)
        let mic: Vec<f32> = (0..frames).map(|i| f[i * 6 + 2]).collect();
        let skip = 48_000 / 5;
        let zeros = mic[skip..frames - 4800].iter().filter(|v| **v == 0.0).count();
        // big jumps = glitches
        let jumps = mic[skip..frames - 4800].windows(2).filter(|w| (w[1] - w[0]).abs() > 0.1).count();
        println!("mic zeros {zeros}, jumps {jumps}");
        let mut runs = Vec::new();
        let mut i = skip;
        while i < frames - 4800 {
            if mic[i] == 0.0 {
                let st = i;
                while i < frames && mic[i] == 0.0 {
                    i += 1;
                }
                if i - st > 2 {
                    runs.push((st as f64 / 48000.0, i - st));
                }
            }
            i += 1;
        }
        println!("zero runs (t, len): {:?}", runs);
        let jl: Vec<f64> = mic[skip..frames - 4800]
            .windows(2)
            .enumerate()
            .filter(|(_, w)| (w[1] - w[0]).abs() > 0.1)
            .map(|(k, _)| (k + skip) as f64 / 48000.0)
            .collect();
        println!("jumps at {:?}", jl);
        // system channel silent after ~1 s, mix = sys + mic
        let mix_err = (skip..frames).map(|i| (f[i * 6 + 4] - (f[i * 6] + f[i * 6 + 2]).clamp(-1.0, 1.0)).abs()).fold(0.0, f32::max);
        println!("mix error {mix_err}");
        assert!(mix_err < 1e-6);
        assert!(jumps < 20, "mic audio has {jumps} glitches");
    }

    /// Records each write; the first one blocks for a while, like FFmpeg not reading.
    struct SlowSink {
        writes: Arc<std::sync::Mutex<Vec<usize>>>,
        stall: Duration,
    }
    impl Write for SlowSink {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let mut w = self.writes.lock().unwrap();
            if w.is_empty() {
                std::thread::sleep(self.stall);
            }
            // take an odd number of bytes now and then: short writes must not break frames
            let n = if w.len() % 3 == 1 { b.len().min(13) } else { b.len() };
            w.push(n);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Runs the feeder for `run` into a sink that blocks for `stall` on its first write (FFmpeg
    /// not reading while the screen is still). Returns (restart asked, seconds of audio sent).
    fn run_stalled(stall: Duration, run: Duration) -> (bool, f64) {
        let stop = Arc::new(AtomicBool::new(false));
        let sys = fake(48_000, 440.0, stop.clone(), None);
        let mic = fake(48_000, 880.0, stop.clone(), None);
        let writes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let resync = Arc::new(AtomicBool::new(false));
        let sink: Box<dyn Write + Send> = Box::new(SlowSink { writes: writes.clone(), stall });
        let (st, rs) = (stop.clone(), resync.clone());
        let h = std::thread::spawn(move || {
            feed(
                vec![(sys, 1.0, SourceOpts { gain: 1.0, denoise: false }), (mic, 1.0, SourceOpts { gain: 1.0, denoise: false })],
                sink,
                st,
                Arc::new(vec![std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)]),
                rs,
            )
        });
        std::thread::sleep(run);
        let w = writes.lock().unwrap().clone();
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        let total: usize = w.iter().sum();
        let biggest = *w.iter().max().unwrap();
        println!("{} writes, {total} bytes, biggest {biggest}", w.len());
        assert_eq!(total % 24, 0, "stream must stay whole 6-channel frames");
        assert!(biggest <= 4800 * 24, "one write was {biggest} bytes");
        (resync.load(Ordering::Relaxed), total as f64 / 24.0 / 48_000.0)
    }

    #[test]
    fn still_screen_keeps_audio_in_step() {
        // FFmpeg stops reading for 2 s, then catches up: everything arrives, no restart.
        let (resync, secs) = run_stalled(Duration::from_secs(2), Duration::from_secs(4));
        assert!(!resync, "a short stall shouldn't restart the capture");
        assert!(secs > 3.7, "only {secs:.2} s of audio arrived (should be ~4 s, gap-free)");
    }

    #[test]
    fn stall_past_backlog_limit_restarts() {
        // Held audio is capped (3 s in tests): past that, ask for a restart and stop holding more.
        let (resync, secs) = run_stalled(Duration::from_secs(6), Duration::from_secs(8));
        assert!(resync, "a stall past the backlog limit should ask for a restart");
        assert!(secs < 6.0, "sent {secs:.2} s: the backlog should have been capped");
    }
}

#[cfg(all(test, windows))]
mod pipe_tests {
    use super::*;

    /// FFmpeg reads the mixed audio through the named pipe (the real recording path).
    #[test]
    #[ignore = "needs ffmpeg on PATH"]
    fn pipe_into_ffmpeg() {
        let stop = Arc::new(AtomicBool::new(false));
        let ep = Endpoint::new().unwrap();
        let url = ep.url.clone();
        let out = std::env::temp_dir().join("clipr_pipe_test.wav");
        let mut child = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "f32le", "-ar", "48000", "-ac", "6", "-i", &url, "-t", "2"])
            .arg(&out)
            .spawn()
            .expect("ffmpeg on PATH");
        let srcs = vec![
            (super::tests::fake(48_000, 440.0, stop.clone(), None), 1.0, SourceOpts { gain: 1.0, denoise: false }),
            (super::tests::fake(44_100, 880.0, stop.clone(), None), 44_100.0 / 48_000.0, SourceOpts { gain: 1.0, denoise: false }),
        ];
        let st = stop.clone();
        let h = std::thread::spawn(move || {
            let w = ep.connect(&st).expect("ffmpeg connected to the pipe");
            feed(
                srcs,
                w,
                st,
                Arc::new(vec![std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)]),
                Arc::new(AtomicBool::new(false)),
            );
        });
        let status = child.wait().unwrap();
        stop.store(true, Ordering::Relaxed);
        h.join().unwrap();
        assert!(status.success(), "ffmpeg failed");
        let size = std::fs::metadata(&out).unwrap().len();
        println!("wav from pipe: {size} bytes");
        assert!(size > 1_000_000, "expected ~2 s of 6-channel audio, got {size} bytes");
    }

    /// Stopping before FFmpeg connects must not hang.
    #[test]
    fn pipe_wait_can_be_cancelled() {
        let stop = Arc::new(AtomicBool::new(false));
        let ep = Endpoint::new().unwrap();
        let url = ep.url.clone();
        let st = stop.clone();
        let h = std::thread::spawn(move || ep.connect(&st).is_none());
        std::thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::Relaxed);
        unblock(&url);
        let t0 = Instant::now();
        while !h.is_finished() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(h.is_finished(), "connect() still waiting after stop");
        assert!(h.join().unwrap(), "connect() should give up when stopped");
    }
}

#[cfg(all(test, windows))]
mod device_tests {
    use super::*;

    /// Devices open from a thread already in a single-threaded COM apartment, like the UI thread.
    #[test]
    #[ignore = "needs audio devices"]
    fn open_devices_from_sta_thread() {
        std::thread::spawn(|| {
            use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
            assert!(unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) } >= 0);
            let outs = list_devices(Kind::System);
            assert!(!outs.is_empty(), "no output devices");
            let mut a = AudioSource::open(Kind::System, "").unwrap();
            assert!(a.rate > 0);
            std::thread::sleep(Duration::from_millis(300));
            assert!(a.ring.take().is_some());
            // The fallback path: the default device's own endpoint, opened by name.
            let (dev, is_default) = find_device(Kind::System, "").unwrap();
            assert!(is_default);
            let named = named_device(Kind::System, &device_name(&dev)).expect("default device not enumerated");
            assert!(AudioSource::open_device(Kind::System, &named).unwrap().rate > 0);
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod denoise_tests {
    use super::*;
    #[test]
    #[ignore = "needs /tmp/noisy.f32"]
    fn denoiser_on_real_voice() {
        let d = std::fs::read("/tmp/noisy.f32").unwrap();
        let x: Vec<f32> = d.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut frames: Vec<[f32; 2]> = x.iter().map(|v| [*v, *v]).collect();
        let mut dn = Denoiser::new();
        // feed in uneven chunks like the feeder does
        let mut i = 0;
        let mut k = 0;
        while i < frames.len() {
            let n = [240usize, 517, 96, 1000][k % 4].min(frames.len() - i);
            dn.process(&mut frames[i..i + n]);
            i += n;
            k += 1;
        }
        let out: Vec<f32> = frames.iter().map(|f| f[0]).collect();
        let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write("/tmp/denoised.f32", bytes).unwrap();
    }
}
