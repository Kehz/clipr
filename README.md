# Clipr

A lightweight Windows clip recorder + editor in Rust (egui UI, FFmpeg for capture/encoding).

## Features
- **Replay buffer**: always recording in the background; a hotkey saves the last N seconds (instant, lossless stitch).
- **Manual recording**: start/stop with a hotkey. Works with or without the replay buffer running.
- **Capture**: a full monitor (DXGI Desktop Duplication, GPU) or a single window (by title).
- **Audio**: system audio (WASAPI loopback) and/or microphone, as one mixed track or **separate tracks**
  (track 1 = mix, 2 = system, 3 = mic).
- **GPU encoding**: auto-picks NVENC → AMF → QuickSync → x264.
- **Editor**: trim start/end, cut out middle sections, keep a selection, merge/reorder clips, undo/redo,
  per-track volume, export by quality or **target file size** (Discord 10 MB etc.), or fast lossless copy.
- **Configurable**: hotkeys (click *Set* and press a combo) and save folder (Settings tab).

## Setup
1. Install FFmpeg 6.0+ (Desktop Duplication `ddagrab` needs ≥ 6.0). Easiest:
   `winget install Gyan.FFmpeg`, or download a "full" build from https://www.gyan.dev/ffmpeg/builds/.
   Clipr looks for `ffmpeg.exe` + `ffprobe.exe` next to `clipr.exe`, in `ffmpeg\bin` next to it, on PATH,
   or in the folder set in Settings.
2. Build & run:
   ```
   cargo run --release
   ```
   The release exe is `target\release\clipr.exe` (no console window).

## Default hotkeys
| Action | Default |
|---|---|
| Save replay | Ctrl+Shift+F10 |
| Start / stop recording | Ctrl+Shift+F9 |
| Replay buffer on / off | Ctrl+Shift+F11 |

## Editor keys
Space play/pause (rough preview, no audio) · ←/→ step a frame (Shift = 1 s) · I / O set in/out ·
Del cut in→out · Ctrl+Z / Ctrl+Y undo/redo. Click or drag on the timeline to scrub.

## How it works
- `recorder.rs`: one FFmpeg process writes 1-second MPEG-TS segments to `%TEMP%\clipr-buffer` plus a
  CSV of finished segments. Saving a replay stitches the newest segments with `-c copy`. Manual recording
  "pins" segments from the press so they aren't pruned. Stopping sends `q` so the last segment is complete.
- `audio.rs`: cpal captures system audio (loopback) and mic, streaming PCM into FFmpeg over localhost TCP.
  Loopback is silent-padded so audio stays in sync when nothing is playing.
- `editor.rs`: a non-destructive list of (file, in, out) pieces. Export builds one FFmpeg filter graph
  (scale/pad/fps → concat, per-track volume/mix) with progress reporting.
- Settings live in `%APPDATA%\clipr\config.json`.

## Known limits / ideas
- Window capture uses GDI: some games (exclusive fullscreen / DirectX) show black. Use monitor
  capture with borderless windowed instead.
- Editor preview decodes frames on demand (no audio); use *Play* to open in your player.
- Next ideas: tray icon, on-screen "clip saved" toast, Windows.Graphics.Capture for window capture,
  thumbnails in the Clips list, HEVC/AV1 output.
