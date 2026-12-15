//! Audio capture with cpal (WASAPI on Windows), streamed into FFmpeg over a local TCP socket.
//!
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
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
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

/// Device names for the settings dropdowns.
pub fn list_devices(kind: Kind) -> Vec<String> {
    let host = cpal::default_host();
    let devs = match kind {
        Kind::System => host.output_devices().map(|d| d.collect::<Vec<_>>()),
        Kind::Mic => host.input_devices().map(|d| d.collect::<Vec<_>>()),
    };
    devs.map(|v| v.iter().map(device_name).collect()).unwrap_or_default()
}

fn find_device(kind: Kind, name: &str) -> Result<cpal::Device> {
    let host = cpal::default_host();
    if !name.is_empty() {
        let found = match kind {
            Kind::System => host.output_devices().ok().and_then(|mut d| d.find(|d| device_name(d) == name)),
            Kind::Mic => host.input_devices().ok().and_then(|mut d| d.find(|d| device_name(d) == name)),
        };
        if let Some(d) = found {
            return Ok(d);
        }
    }
    match kind {
        Kind::System => host.default_output_device(),
        Kind::Mic => host.default_input_device(),
    }
    .ok_or_else(|| anyhow!("no default {} device", if kind == Kind::System { "output" } else { "input" }))
}

/// Captured stereo frames from one device, plus when data last arrived.
struct Captured {
    q: VecDeque<[f32; 2]>,
    last_push: Instant,
}

pub struct AudioSource {
    pub kind: Kind,
    rate: u32,
    buf: Arc<Mutex<Captured>>,
    stream: cpal::Stream,
}

impl AudioSource {
    pub fn open(kind: Kind, name: &str) -> Result<Self> {
        let dev = find_device(kind, name)?;
        let sup = match kind {
            Kind::System => dev.default_output_config(),
            Kind::Mic => dev.default_input_config(),
        }
        .with_context(|| format!("querying audio format of '{}'", device_name(&dev)))?;
        let config = sup.config();
        let (rate, channels) = (config.sample_rate, config.channels as usize);
        let buf = Arc::new(Mutex::new(Captured { q: VecDeque::new(), last_push: Instant::now() }));
        // Never hold more than ~5 s (drop the oldest rather than eat RAM if something stalls).
        let cap = rate as usize * 5;

        let b = buf.clone();
        let mut frame: Vec<f32> = Vec::with_capacity(channels);
        let push = move |samples: &mut dyn Iterator<Item = f32>| {
            let Ok(mut c) = b.lock() else { return };
            for s in samples {
                frame.push(s);
                if frame.len() == channels {
                    c.q.push_back(to_stereo(&frame));
                    frame.clear();
                }
            }
            while c.q.len() > cap {
                c.q.pop_front();
            }
            c.last_push = Instant::now();
        };
        let stream = build_stream(&dev, config, sup.sample_format(), push)
            .with_context(|| format!("opening audio device '{}'", device_name(&dev)))?;
        stream.play().context("starting audio stream")?;
        Ok(Self { kind, rate, buf, stream })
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
        Self { state: nnnoiseless::DenoiseState::new(), inq: Vec::with_capacity(n * 2), outq: std::iter::repeat_n(0.0, n).collect(), frame: vec![0.0; n] }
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

/// Owns the open devices and the thread that feeds FFmpeg.
pub struct Feeder {
    sources: Vec<AudioSource>,
    /// Peak level per source since it was last read (f32 bits), for the UI's meters.
    pub levels: Arc<Vec<std::sync::atomic::AtomicU32>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Feeder {
    /// Connect to FFmpeg's `tcp://127.0.0.1:port?listen=1` input and stream to it.
    pub fn start(sources: Vec<AudioSource>, opts: Vec<SourceOpts>, port: u16) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let srcs: Vec<(Arc<Mutex<Captured>>, f64, SourceOpts)> = sources
            .iter()
            .zip(opts)
            .map(|(s, o)| (s.buf.clone(), s.rate as f64 / OUT_RATE as f64, o))
            .collect();
        let st = stop.clone();
        let levels: Arc<Vec<std::sync::atomic::AtomicU32>> = Arc::new((0..sources.len()).map(|_| std::sync::atomic::AtomicU32::new(0)).collect());
        let lv = levels.clone();
        let thread = std::thread::spawn(move || feed(srcs, port, st, lv));
        Self { sources, levels, stop, thread: Some(thread) }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for s in &self.sources {
            let _ = s.stream.pause();
        }
        if let Some(h) = self.thread.take() {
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
    buf: Arc<Mutex<Captured>>,
    ratio: f64, // input frames per output frame
    pos: f64,   // fractional read position into the queue front
    gain: f32,
    denoise: Option<Denoiser>,
}

fn feed(srcs: Vec<(Arc<Mutex<Captured>>, f64, SourceOpts)>, port: u16, stop: Arc<AtomicBool>, levels: Arc<Vec<std::sync::atomic::AtomicU32>>) {
    // FFmpeg opens its inputs one by one, so keep retrying for a while.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut sock = loop {
        if stop.load(Ordering::Relaxed) || Instant::now() > deadline {
            return;
        }
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => break s,
            Err(_) => std::thread::sleep(Duration::from_millis(30)),
        }
    };
    let _ = sock.set_nodelay(true);
    let mut rs: Vec<Rs> = srcs
        .into_iter()
        .map(|(buf, ratio, o)| Rs { buf, ratio, pos: 0.0, gain: o.gain, denoise: o.denoise.then(Denoiser::new) })
        .collect();
    for r in &rs {
        r.buf.lock().unwrap().q.clear(); // start "now"
    }
    let n_src = rs.len();
    let out_ch = stream_channels(n_src) as usize;
    let rate = OUT_RATE as u64;
    let lead = rate * 40 / 1000; // run 40 ms ahead of the clock
    let slack = rate * 40 / 1000; // drift allowed before padding/dropping
    let start = Instant::now();
    let mut written: u64 = 0;
    let mut out: Vec<[f32; 2]> = Vec::new();
    let mut bytes: Vec<u8> = Vec::with_capacity(64 * 1024);

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
        let target = (start.elapsed().as_secs_f64() * rate as f64) as u64 + lead;
        if target <= written {
            continue;
        }
        let desired = target - written;

        // How many output frames each source can supply; silent/stalled devices don't hold us back.
        let mut n = desired;
        let mut best = 0u64;
        for r in &rs {
            let c = r.buf.lock().unwrap();
            let can = ((c.q.len() as f64 - 1.0 - r.pos) / r.ratio).floor().max(0.0) as u64;
            best = best.max(can);
            if c.last_push.elapsed() < Duration::from_millis(50) {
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

        bytes.clear();
        let mut per_src: Vec<Vec<[f32; 2]>> = Vec::with_capacity(n_src);
        for r in rs.iter_mut() {
            out.clear();
            let mut c = r.buf.lock().unwrap();
            for j in 0..n {
                let x = r.pos + j as f64 * r.ratio;
                let i = x as usize;
                let f = (x - i as f64) as f32;
                match (c.q.get(i), c.q.get(i + 1)) {
                    (Some(a), Some(b)) => out.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]),
                    (Some(a), None) => out.push(*a),
                    _ => out.push([0.0, 0.0]), // device had nothing: silence
                }
            }
            let adv = r.pos + n as f64 * r.ratio;
            let consumed = (adv as usize).min(c.q.len());
            c.q.drain(..consumed);
            r.pos = if consumed < adv as usize { 0.0 } else { adv - adv.floor() };
            // Device running ahead of the clock: drop the excess (keep ~10 ms).
            let keep = (rate as f64 * r.ratio * 0.010) as usize + 1;
            let excess_limit = (slack as f64 * r.ratio) as usize;
            if c.q.len() > excess_limit + keep {
                let d = c.q.len() - keep;
                c.q.drain(..d);
                r.pos = 0.0;
            }
            drop(c);
            if let Some(d) = r.denoise.as_mut() {
                d.process(&mut out);
            }
            if r.gain != 1.0 {
                for f in out.iter_mut() {
                    f[0] = (f[0] * r.gain).clamp(-1.0, 1.0);
                    f[1] = (f[1] * r.gain).clamp(-1.0, 1.0);
                }
            }
            let peak = out.iter().fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
            if let Some(l) = levels.get(per_src.len()) {
                l.fetch_max(peak.to_bits(), Ordering::Relaxed); // positive f32 bits order like the values
            }
            per_src.push(out.clone());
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
        written += n;
        if sock.write_all(&bytes).is_err() {
            return; // FFmpeg closed
        }
    }
    let _ = sock.shutdown(std::net::Shutdown::Both);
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
mod tests {
    use super::*;
    use std::io::Read;

    /// Fake device: pushes a sine at `rate` in 10 ms bursts, like WASAPI does.
    fn fake(rate: u32, freq: f32, stop: Arc<AtomicBool>, silent_after: Option<f64>) -> Arc<Mutex<Captured>> {
        let buf = Arc::new(Mutex::new(Captured { q: VecDeque::new(), last_push: Instant::now() }));
        let b = buf.clone();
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
                let mut c = b.lock().unwrap();
                while n < want {
                    let v = 0.3 * (2.0 * std::f32::consts::PI * freq * n as f32 / rate as f32).sin();
                    c.q.push_back([v, v]);
                    n += 1;
                }
                c.last_push = Instant::now();
            }
        });
        buf
    }

    #[test]
    fn feeder_paces_resamples_and_mixes() {
        let stop = Arc::new(AtomicBool::new(false));
        let sys = fake(48_000, 440.0, stop.clone(), Some(1.0)); // goes silent after 1 s
        let mic = fake(44_100, 880.0, stop.clone(), None);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let st = stop.clone();
        let h = std::thread::spawn(move || feed(
            vec![
                (sys, 1.0, SourceOpts { gain: 1.0, denoise: false }),
                (mic, 44_100.0 / 48_000.0, SourceOpts { gain: 1.0, denoise: false }),
            ],
            port,
            st,
            Arc::new(vec![std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)]),
        ));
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
        let f: Vec<f32> = data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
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
                while i < frames && mic[i] == 0.0 { i += 1; }
                if i - st > 2 { runs.push((st as f64 / 48000.0, i - st)); }
            }
            i += 1;
        }
        println!("zero runs (t, len): {:?}", runs);
        let jl: Vec<f64> = mic[skip..frames - 4800].windows(2).enumerate().filter(|(_, w)| (w[1] - w[0]).abs() > 0.1).map(|(k, _)| (k + skip) as f64 / 48000.0).collect();
        println!("jumps at {:?}", jl);
        // system channel silent after ~1 s, mix = sys + mic
        let mix_err = (skip..frames).map(|i| (f[i * 6 + 4] - (f[i * 6] + f[i * 6 + 2]).clamp(-1.0, 1.0)).abs()).fold(0.0, f32::max);
        println!("mix error {mix_err}");
        assert!(mix_err < 1e-6);
        assert!(jumps < 20, "mic audio has {jumps} glitches");
    }
}

#[cfg(test)]
mod denoise_tests {
    use super::*;
    #[test]
    #[ignore = "needs /tmp/noisy.f32"]
    fn denoiser_on_real_voice() {
        let d = std::fs::read("/tmp/noisy.f32").unwrap();
        let x: Vec<f32> = d.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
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
