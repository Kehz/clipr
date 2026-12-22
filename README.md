<img src="assets/kept.png" alt="" width="96">

# Kept

**Something great just happened in your game? Press a key and the last 30 seconds are saved.**

Kept is a small, free app for Windows that records your games and lets you trim the clips. It runs quietly in the
background. There's no account, and your clips stay on your PC.

## Get Kept

1. Open the [latest release](https://github.com/Kehz/kept/releases/latest) and download the file ending in **`-setup.exe`**.
2. Run it. Windows may say it doesn't recognize the app: click **More info**, then **Run anyway**.
3. Open Kept and press **Turn on replay**. You're ready to play.

Everything it needs is included. Kept tells you when a new version is out and can install it for you.

**Using Clipr?** Kept is the new name for Clipr. Update from inside the app as usual: your settings and clips stay
where they are.

## Save a clip

While replay is on, Kept always remembers the last few seconds of your game. When something good happens,
press **Ctrl+Shift+F10**. A sound and a small pop-up tell you the clip was saved.

| To do this | Press |
|---|---|
| Save the last moments | Ctrl+Shift+F10 |
| Start or stop a full recording | Ctrl+Shift+F9 |
| Turn replay on or off | Ctrl+Shift+F11 |

You can change these keys, and how far back a clip goes, whenever you like.

## What it can do

- **Record** a whole monitor or just one window, smoothly and with little effect on your game.
- **Capture sound** from your game and your microphone, with background noise removed from your voice.
- **Find clips** by game or by name. Kept names them after the game you were playing.
- **Edit clips:** trim the ends, cut out the boring parts, or join several clips together.
- **Share clips:** pick a file size, such as under 20 MB for Discord, and Kept makes the clip fit. Tick **Copy to clipboard** to
  paste it straight into a chat.
- **Look how you like,** with seven color themes: Petrol, Ember, Moss, Dusk, Slate, Graphite and Daylight.

## Editing keys

| To do this | Press |
|---|---|
| Play or pause | Space |
| Move one frame (one second with Shift) | ← or → |
| Mark the start or end of a selection | I or O |
| Cut out the selection | Delete |
| Keep only the selection | Double-click it |
| Undo or redo | Ctrl+Z or Ctrl+Y |
| Zoom the timeline | Ctrl+scroll |
| Move along the timeline | Shift+scroll |

## Good to know

- Clips are saved in your **Videos** folder, inside **Kept** (or **Clipr**, if you used it before the new name). Each
  game gets its own folder, clips without a game go in **Desktop**, and edited clips go in **Edited**, sorted the same
  way. You can pick another folder in Settings.
- Closing the window doesn't quit Kept. It keeps running next to the clock; right-click its icon there to quit.
- Some games in exclusive fullscreen cover the pop-up. The clip is still saved, and you'll still hear the sound.
- Deleted clips go to the Recycle Bin. Tick **Delete the original after** when you export to send the full clip there too.
- Something wrong? [Report it here](https://github.com/Kehz/kept/issues). The log file under **Settings → Advanced**
  helps a lot.

## For developers

Kept is written in Rust with egui, and uses [FFmpeg](https://ffmpeg.org) to record and export. To build it, install Rust
and FFmpeg 8.1 or newer (`winget install Gyan.FFmpeg`), then run `cargo run --release`. `cargo test` runs the tests.
