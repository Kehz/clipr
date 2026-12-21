//! A plain-text log on disk (%LOCALAPPDATA%\kept\logs\kept.log), so problems can be looked
//! at after the fact. Kept small: when it passes 2 MB it becomes kept.old.log.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
const MAX: u64 = 2 * 1024 * 1024;

pub fn dir() -> PathBuf {
    crate::config::own_folder(&dirs::data_local_dir().unwrap_or_else(std::env::temp_dir), "kept", "clipr").join("logs")
}

pub fn path() -> PathBuf {
    dir().join("kept.log")
}

fn open() -> Option<std::fs::File> {
    let p = path();
    let _ = std::fs::create_dir_all(dir());
    if std::fs::metadata(&p).map(|m| m.len() > MAX).unwrap_or(false) {
        let _ = std::fs::rename(&p, dir().join("kept.old.log"));
    }
    std::fs::OpenOptions::new().create(true).append(true).open(p).ok()
}

/// Append one line (with time and level).
pub fn write(line: &str, error: bool) {
    let Ok(mut f) = FILE.lock() else { return };
    if f.is_none() {
        *f = open();
    }
    if let Some(file) = f.as_mut() {
        let level = if error { "ERROR" } else { "info " };
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        for (i, l) in line.lines().enumerate() {
            let _ = writeln!(file, "{now} {level} {}{l}", if i > 0 { "    " } else { "" });
        }
        let _ = file.flush();
        if file.metadata().map(|m| m.len() > MAX).unwrap_or(false) {
            *f = None; // rotate on the next write
        }
    }
}

/// Write crashes to the log too (the release build has no console to print them to).
///
/// A crash on the window's thread (e.g. the GPU driver resetting under the renderer) closes
/// Kept, so it is opened again, unless it crashed within a minute of starting (then it would
/// just crash again).
pub fn install_panic_hook() {
    let started = std::time::Instant::now();
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The release exe is stripped, so its backtrace is only "<unknown>" lines.
        let bt = if cfg!(debug_assertions) { format!("\n{}", std::backtrace::Backtrace::force_capture()) } else { String::new() };
        write(&format!("crash: {info}{bt}"), true);
        if std::thread::current().name() == Some("main") && started.elapsed() > std::time::Duration::from_secs(60) {
            crate::winutil::relaunch_after_crash();
        }
        default(info);
    }));
}
