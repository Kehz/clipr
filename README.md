# Clipr

A lightweight Windows clip recorder and editor written in Rust (egui UI, FFmpeg for capture and encoding).

## Features

**Recording**
- **Replay buffer** kept in RAM: a hotkey saves the last N seconds instantly (stream copy, no re-encode).
- **Manual recording**: start/stop with a hotkey, with or without the replay buffer running.
- **Capture** a full monitor or a single window via Windows Graphics Capture (FFmpeg 8.1+; falls back to
  Desktop Duplication / GDI on older FFmpeg). Captures at 2x the output rate so clips are a true 60 fps.
- **GPU encoding** (NVENC / AMF / Quick Sync, CPU fallback) in **H.264, HEVC or AV1**.
- **Audio**: system audio (WASAPI loopback) and microphone, mixed or as separate tracks
  (track 1 = mix, 2 = system, 3 = mic), with per-source volume and **RNNoise noise suppression** for the mic.

**Clips & editor**
- Clips list with thumbnails and durations, split into **Recordings** and **Edited clips**.
- Delete to the Recycle Bin.
- Editor: thumbnail timeline with ruler, drag-to-select, trim, cut, keep-only, merge/reorder clips, undo/redo.
- Preview playback with sound, in sync.
- Export by quality or **target file size** (e.g. under 10 MB for Discord), or fast lossless copy.
  Exports keep a fresh mix as track 1 plus the separate tracks, and go to `Clips\Edited`.

## Setup
1. Install FFmpeg 8.1+ (`winget install Gyan.FFmpeg`). Clipr finds it next to `clipr.exe`, in winget's
   install folder, on PATH, or in the folder set under Settings → Advanced.
2. Build and run:
   ```
   cargo run --release
   ```
   The release exe is `target\release\clipr.exe` (no console window).

## Default hotkeys (change in Settings)
| Action | Default |
|---|---|
| Save replay | Ctrl+Shift+F10 |
| Start / stop recording | Ctrl+Shift+F9 |
| Replay buffer on / off | Ctrl+Shift+F11 |

## Editor keys
Space play/pause · ←/→ step a frame (Shift = 1 s) · I / O set in/out · Del cut selection ·
double-click the selection to keep only it · Ctrl+Z / Ctrl+Y undo/redo · Esc back to clips.

## How it works
- `recorder.rs`: one FFmpeg process captures and streams MPEG-TS over a pipe. Clipr keeps it in RAM split at
  keyframes (one per second); saving remuxes the newest chunks to MP4. Manual recordings stream to a temp file.
- `audio.rs`: cpal captures system audio (loopback) and mic; Clipr resamples, applies volume/noise
  suppression, mixes, and sends FFmpeg a single paced 48 kHz stream (so audio never stalls the video).
- `editor.rs`: non-destructive timeline of (file, in, out) pieces; export builds one FFmpeg filter graph.
- `preview_audio.rs` / `preview_video.rs`: editor playback. `thumbs.rs`: cached clip thumbnails.
- Settings live in `%APPDATA%\clipr\config.json`.

## Tests
`cargo test` runs the quick tests. Some tests need FFmpeg or sample media and are marked `#[ignore]`;
run them with `cargo test -- --ignored`.
