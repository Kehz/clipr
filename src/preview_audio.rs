//! Audio for the editor preview: FFmpeg decodes the timeline's audio (skipping cut parts, using
//! the export volume sliders) and cpal plays it. The editor's playhead follows the number of
//! samples actually played, so picture and sound stay in sync.

use crate::ffmpeg::Tools;
use anyhow::{Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One stretch of audio to play: `len` seconds of `file` from `start`, mixing `tracks` (index, volume).
pub struct Seg {
    pub file: PathBuf,
    pub start: f64,
    pub len: f64,
    pub tracks: Vec<(usize, f32)>,
}

pub struct AudioPreview {
    _stream: cpal::Stream,
    buf: Arc<Mutex<VecDeque<f32>>>,
    played: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    rate: u32,
    start_t: f64,
}

impl AudioPreview {
    pub fn start(tools: &Tools, segs: Vec<Seg>, start_t: f64) -> Result<Self> {
        let host = cpal::default_host();
        let dev = host.default_output_device().ok_or_else(|| anyhow!("no audio output device"))?;
        let sup = dev.default_output_config()?;
        let config = sup.config();
        let (rate, ch) = (config.sample_rate, config.channels as usize);

        let buf: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
        let played = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));

        // Output callback: take what's decoded, pad with silence if the decoder is behind.
        let fill = {
            let (buf, played) = (buf.clone(), played.clone());
            move |out: &mut dyn Iterator<Item = &mut f32>| {
                let mut q = buf.lock().unwrap();
                let mut n = 0u64;
                for (i, s) in out.enumerate() {
                    match q.pop_front() {
                        Some(v) => {
                            *s = v;
                            if i % ch == 0 {
                                n += 1;
                            }
                        }
                        None => *s = 0.0,
                    }
                }
                played.fetch_add(n, Ordering::Relaxed);
            }
        };
        let stream = build_output(&dev, config, sup.sample_format(), fill)?;
        stream.play()?;

        // Decoder thread.
        {
            let (buf, stop, done, tools) = (buf.clone(), stop.clone(), done.clone(), tools.clone());
            let cap = rate as usize * ch * 2; // keep ~2 s decoded ahead
            std::thread::spawn(move || {
                let wait_room = |need: usize| -> bool {
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            return false;
                        }
                        if buf.lock().unwrap().len() + need <= cap {
                            return true;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                };
                for seg in segs {
                    if seg.len <= 0.0 {
                        continue;
                    }
                    if seg.tracks.is_empty() {
                        // No audible tracks: play silence for the piece's length.
                        let mut left = (seg.len * rate as f64) as usize * ch;
                        while left > 0 {
                            let n = left.min(rate as usize * ch / 10);
                            if !wait_room(n) {
                                return;
                            }
                            buf.lock().unwrap().extend(std::iter::repeat_n(0.0, n));
                            left -= n;
                        }
                        continue;
                    }
                    let graph = if seg.tracks.len() == 1 {
                        format!("[0:a:{}]volume={:.3}[out]", seg.tracks[0].0, seg.tracks[0].1)
                    } else {
                        let mut g: Vec<String> =
                            seg.tracks.iter().map(|(k, v)| format!("[0:a:{k}]volume={v:.3}[t{k}]")).collect();
                        let ins: String = seg.tracks.iter().map(|(k, _)| format!("[t{k}]")).collect();
                        g.push(format!("{ins}amix=inputs={}:normalize=0[out]", seg.tracks.len()));
                        g.join(";")
                    };
                    let child = tools
                        .ffmpeg()
                        .args(["-ss", &format!("{:.3}", seg.start), "-t", &format!("{:.3}", seg.len), "-i"])
                        .arg(&seg.file)
                        .args(["-filter_complex", &graph, "-map", "[out]", "-f", "f32le"])
                        .args(["-ar", &rate.to_string(), "-ac", &ch.to_string(), "-"])
                        .stdout(Stdio::piped())
                        .stderr(Stdio::null())
                        .spawn();
                    let Ok(mut child) = child else { continue };
                    let mut out = child.stdout.take().unwrap();
                    let mut bytes = vec![0u8; 16 * 1024];
                    let mut carry: Vec<u8> = Vec::new();
                    loop {
                        let n = match out.read(&mut bytes) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        carry.extend_from_slice(&bytes[..n]);
                        let whole = carry.len() / 4 * 4;
                        let samples: Vec<f32> =
                            carry[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                        carry.drain(..whole);
                        if !wait_room(samples.len()) {
                            let _ = child.kill();
                            return;
                        }
                        buf.lock().unwrap().extend(samples);
                    }
                    let _ = child.wait();
                }
                done.store(true, Ordering::Relaxed);
            });
        }

        Ok(Self { _stream: stream, buf, played, stop, done, rate, start_t })
    }

    /// Timeline position of what's being heard right now.
    pub fn position(&self) -> f64 {
        self.start_t + self.played.load(Ordering::Relaxed) as f64 / self.rate as f64
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed) && self.buf.lock().unwrap().is_empty()
    }
}

impl Drop for AudioPreview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn build_output<F>(dev: &cpal::Device, config: cpal::StreamConfig, fmt: cpal::SampleFormat, mut fill: F) -> Result<cpal::Stream>
where
    F: FnMut(&mut dyn Iterator<Item = &mut f32>) + Send + 'static,
{
    use cpal::SampleFormat as S;
    let err = |e| eprintln!("preview audio error: {e}");
    let s = match fmt {
        S::F32 => dev.build_output_stream::<f32, _, _>(config, move |d: &mut [f32], _| fill(&mut d.iter_mut()), err, None)?,
        S::I16 => {
            let mut tmp: Vec<f32> = Vec::new();
            dev.build_output_stream::<i16, _, _>(
                config,
                move |d: &mut [i16], _| {
                    tmp.resize(d.len(), 0.0);
                    fill(&mut tmp.iter_mut());
                    for (o, v) in d.iter_mut().zip(&tmp) {
                        *o = (v.clamp(-1.0, 1.0) * 32767.0) as i16;
                    }
                },
                err,
                None,
            )?
        }
        S::I32 => {
            let mut tmp: Vec<f32> = Vec::new();
            dev.build_output_stream::<i32, _, _>(
                config,
                move |d: &mut [i32], _| {
                    tmp.resize(d.len(), 0.0);
                    fill(&mut tmp.iter_mut());
                    for (o, v) in d.iter_mut().zip(&tmp) {
                        *o = (v.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32;
                    }
                },
                err,
                None,
            )?
        }
        other => return Err(anyhow!("unsupported output sample format {other:?}")),
    };
    Ok(s)
}
