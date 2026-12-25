//! Window enumeration for "capture a single window".

/// Titles of visible, top-level, non-tool windows.
#[cfg(windows)]
pub fn list_windows() -> Vec<String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible, WS_EX_TOOLWINDOW,
    };

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            let out = &mut *(lparam as *mut Vec<String>);
            if IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            if (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW != 0 {
                return 1;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return 1;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            if !title.trim().is_empty() && title != "Program Manager" && !out.contains(&title) {
                out.push(title);
            }
            1
        }
    }

    let mut out: Vec<String> = Vec::new();
    unsafe {
        EnumWindows(Some(cb), &mut out as *mut _ as LPARAM);
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

#[cfg(not(windows))]
pub fn list_windows() -> Vec<String> {
    Vec::new()
}

/// Short system sound so you know a clip saved / recording started while in a game.
pub fn beep() {
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(windows_sys::Win32::UI::WindowsAndMessaging::MB_OK);
    }
}

/// The "clip saved" sound (assets/clip-saved.wav, baked into the exe). Plays without blocking.
pub fn clip_saved_sound() {
    play_sound(include_bytes!("../assets/clip-saved.wav"));
}

/// The lower "nothing was saved" sound (assets/clip-failed.wav).
pub fn clip_failed_sound() {
    play_sound(include_bytes!("../assets/clip-failed.wav"));
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn play_sound(wav: &'static [u8]) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
        unsafe {
            PlaySoundW(wav.as_ptr() as *const u16, std::ptr::null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
    }
}

/// Whether one of Kept's own windows is in front (then the app itself shows what happened).
#[cfg(windows)]
pub fn kept_in_front() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), &mut pid);
        pid == GetCurrentProcessId()
    }
}

#[cfg(not(windows))]
pub fn kept_in_front() -> bool {
    true
}

/// Give the capture process high CPU and GPU scheduling priority so a game maxing out the GPU
/// can't starve screen capture (same trick OBS uses). Returns a short status for the log.
#[cfg(windows)]
pub fn boost_process(pid: u32) -> String {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};
    use windows_sys::Win32::System::Threading::{
        HIGH_PRIORITY_CLASS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass,
    };
    // D3DKMT_SCHEDULINGPRIORITYCLASS: NORMAL=2, ABOVE_NORMAL=3, HIGH=4, REALTIME=5
    type SetGpuPrio = unsafe extern "system" fn(process: *mut core::ffi::c_void, class: i32) -> i32;
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return "couldn't raise capture priority".into();
        }
        let cpu_ok = SetPriorityClass(h, HIGH_PRIORITY_CLASS) != 0;
        let mut gpu = "normal";
        let gdi = LoadLibraryA(c"gdi32.dll".as_ptr() as *const u8);
        if !gdi.is_null()
            && let Some(f) = GetProcAddress(gdi, c"D3DKMTSetProcessSchedulingPriorityClass".as_ptr() as *const u8)
        {
            let f: SetGpuPrio = std::mem::transmute(f);
            if f(h, 4) == 0 {
                gpu = "high";
            } else if f(h, 3) == 0 {
                gpu = "above normal (run Kept as administrator for high)";
            }
        }
        CloseHandle(h);
        format!("Capture priority: CPU {}, GPU {gpu}.", if cpu_ok { "high" } else { "normal" })
    }
}

#[cfg(not(windows))]
pub fn boost_process(_pid: u32) -> String {
    String::new()
}

/// Window handle (as an integer) for a window with exactly this title.
#[cfg(windows)]
pub fn find_window(title: &str) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
    (!h.is_null()).then_some(h as isize)
}

#[cfg(not(windows))]
pub fn find_window(_title: &str) -> Option<isize> {
    None
}

// ------------------------------------------------------------ the old name

/// The app was called Clipr up to 0.9, and its updater reopens `clipr.exe` when it's done (so do
/// shortcuts pinned to the taskbar). The installer leaves a copy of this exe under that name; it
/// only starts `kept.exe` next to it. Returns `true` if it did, and this process should exit.
pub fn hand_over_from_old_name() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let Some(kept) = renamed_exe(&exe) else { return false };
    std::process::Command::new(kept).args(std::env::args_os().skip(1)).spawn().is_ok()
}

/// `kept.exe` next to `exe`, if `exe` goes by the old name.
fn renamed_exe(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let old = exe.file_stem()?.to_str()?.eq_ignore_ascii_case("clipr");
    let kept = exe.with_file_name(format!("kept{}", std::env::consts::EXE_SUFFIX));
    (old && kept.is_file()).then_some(kept)
}

// ------------------------------------------------------------ single instance

/// Makes sure only one Kept runs. The names below are from when the app was called Clipr: they
/// stay, so an old copy and a new one can't run together and old installers still wait for us.
/// Returns `false` if another copy is already running; that copy
/// has then been asked to show its window, and this one should just exit.
#[cfg(windows)]
pub fn claim_single_instance() -> bool {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};
    let name = wide("Local\\Clipr-show-window");
    unsafe {
        let h = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if h.is_null() {
            return true; // can't tell; don't block startup
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            SetEvent(h);
            return false;
        }
        let _ = SHOW_EVENT.set(h as usize);
        // Held for the life of the process so the installer can tell Kept is running.
        let m = wide("Clipr-running");
        let _ = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, m.as_ptr());
    }
    true
}

#[cfg(windows)]
static SHOW_EVENT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Calls `f` (on a background thread) whenever a second copy of Kept is started.
#[cfg(windows)]
pub fn on_second_instance(f: impl Fn() + Send + 'static) {
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    let Some(&h) = SHOW_EVENT.get() else { return };
    std::thread::spawn(move || {
        loop {
            if unsafe { WaitForSingleObject(h as _, INFINITE) } != 0 {
                return;
            }
            f();
        }
    });
}

#[cfg(not(windows))]
pub fn claim_single_instance() -> bool {
    true
}
#[cfg(not(windows))]
pub fn on_second_instance(_f: impl Fn() + Send + 'static) {}

// ------------------------------------------------------------ reopen after a crash

/// Command-line flag for a copy started by `relaunch_after_crash`, followed by the crashed
/// copy's process id.
pub const AFTER_CRASH: &str = "--after-crash";

/// Start a new Kept that waits for this one to close, then opens normally.
#[cfg(windows)]
pub fn relaunch_after_crash() {
    let Ok(exe) = std::env::current_exe() else { return };
    let pid = std::process::id().to_string();
    if std::process::Command::new(exe).args([AFTER_CRASH, &pid]).spawn().is_ok() {
        crate::logfile::write("Reopening Kept after the crash.", false);
    }
}

#[cfg(not(windows))]
pub fn relaunch_after_crash() {}

/// If started by `relaunch_after_crash`: wait (up to 10 s) for the crashed copy to close, so this
/// one can take over as the only Kept.
pub fn wait_for_crashed_copy() {
    let args: Vec<String> = std::env::args().collect();
    let Some(pid) = args.iter().position(|a| a == AFTER_CRASH).and_then(|i| args.get(i + 1)?.parse::<u32>().ok()) else {
        return;
    };
    crate::logfile::write("Kept reopened after a crash.", false);
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 10_000);
            CloseHandle(h);
        }
    }
    #[cfg(not(windows))]
    let _ = pid;
}

// ------------------------------------------------------------ start with Windows

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "Kept";
/// The entry's name while the app was called Clipr (up to 0.9).
#[cfg(windows)]
const OLD_RUN_VALUE: &str = "Clipr";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command Windows runs at sign-in: this exe, started quietly in the tray.
pub fn autostart_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --tray", exe.display()))
}

/// What's registered to run at sign-in for Kept, if anything. An entry under the old name comes
/// first: it doesn't match `autostart_command`, so the app replaces it when it opens.
#[cfg(windows)]
pub fn autostart_registered() -> Option<String> {
    run_entry(OLD_RUN_VALUE).or_else(|| run_entry(RUN_VALUE))
}

#[cfg(windows)]
fn run_entry(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, val) = (wide(RUN_KEY), wide(name));
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            val.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut _,
            &mut bytes,
        )
    };
    if r != 0 {
        return None;
    }
    let n = (bytes as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n]);
    Some(s.trim_end_matches('\0').to_string())
}

/// Turn "start Kept when I sign in to Windows" on or off (per user, no admin needed).
#[cfg(windows)]
pub fn set_autostart(on: bool) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    let (key, val, old_val) = (wide(RUN_KEY), wide(RUN_VALUE), wide(OLD_RUN_VALUE));
    let r = unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), old_val.as_ptr());
        if on {
            let cmd = wide(&autostart_command().ok_or("can't find Kept's exe")?);
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr(), REG_SZ, cmd.as_ptr() as *const _, (cmd.len() * 2) as u32)
        } else {
            match RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), val.as_ptr()) {
                2 => 0, // ERROR_FILE_NOT_FOUND: already off
                e => e,
            }
        }
    };
    if r == 0 { Ok(()) } else { Err(format!("Windows refused to change the startup setting (error {r}).")) }
}

#[cfg(not(windows))]
pub fn autostart_registered() -> Option<String> {
    None
}
#[cfg(not(windows))]
pub fn set_autostart(_on: bool) -> Result<(), String> {
    Err("Only available on Windows.".into())
}

// ------------------------------------------------------------ monitors

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

/// Connected monitors in Windows' enumeration order (the order FFmpeg's capture index uses).
#[cfg(windows)]
pub fn list_monitors() -> Vec<Monitor> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};

    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> windows_sys::core::BOOL {
        unsafe {
            let out = &mut *(lparam as *mut Vec<Monitor>);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(m, &mut mi) != 0 {
                let r = mi.rcMonitor;
                out.push(Monitor { width: r.right - r.left, height: r.bottom - r.top, primary: mi.dwFlags & 1 != 0 });
            }
            1
        }
    }

    let mut out: Vec<Monitor> = Vec::new();
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut out as *mut _ as LPARAM);
    }
    out
}

#[cfg(not(windows))]
pub fn list_monitors() -> Vec<Monitor> {
    Vec::new()
}

/// Calls `f` with whether the screen is on: once right away, then each time Windows turns it off
/// or on. Windows does the telling, so this costs nothing in between.
#[cfg(windows)]
pub fn on_screen_power(f: impl Fn(bool) + Send + Sync + 'static) {
    use windows_sys::Win32::System::Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING, PowerSettingRegisterNotification};
    use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};

    type Callback = Box<dyn Fn(bool) + Send + Sync>;

    unsafe extern "system" fn changed(context: *const core::ffi::c_void, kind: u32, setting: *const core::ffi::c_void) -> u32 {
        if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
            unsafe {
                let state = (*(setting as *const POWERBROADCAST_SETTING)).Data[0];
                (*(context as *const Callback))(state != 0); // 0 off, 1 on, 2 dimmed
            }
        }
        0
    }

    // Both live as long as Kept does.
    let callback: Callback = Box::new(f);
    let callback: &'static Callback = Box::leak(Box::new(callback));
    let params = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
        Callback: Some(changed),
        Context: callback as *const Callback as *mut core::ffi::c_void,
    }));
    let mut handle = std::ptr::null_mut();
    let err = unsafe {
        PowerSettingRegisterNotification(&GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_CALLBACK, params as *mut _ as _, &mut handle)
    };
    if err != 0 {
        crate::logfile::write(&format!("Can't tell when the screen turns off (error {err})."), true);
    }
}

#[cfg(not(windows))]
pub fn on_screen_power(_f: impl Fn(bool) + Send + Sync + 'static) {}

// ------------------------------------------------------------ the game in front

/// The app in the foreground (normally the game you're playing when you press a hotkey).
#[derive(Clone, Debug, PartialEq)]
pub struct ForegroundApp {
    /// Window title, or the exe name if the title is empty.
    pub name: String,
    /// Index of its monitor in `list_monitors()` order.
    pub monitor: Option<usize>,
    /// Covers its whole monitor (fullscreen or borderless), like a game does.
    pub fullscreen: bool,
}

#[cfg(windows)]
fn monitor_handles() -> Vec<usize> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> windows_sys::core::BOOL {
        unsafe { (*(lparam as *mut Vec<usize>)).push(m as usize) };
        1
    }
    let mut out: Vec<usize> = Vec::new();
    unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut out as *mut _ as LPARAM) };
    out
}

/// What's in the foreground, unless it's Kept itself or the desktop / taskbar.
#[cfg(windows)]
pub fn foreground_app() -> Option<ForegroundApp> {
    use windows_sys::Win32::Foundation::{CloseHandle, RECT};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            return None;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
        let class = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow") {
            return None;
        }
        // exe name
        let mut exe = String::new();
        let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !ph.is_null() {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(ph, 0, buf.as_mut_ptr(), &mut len) != 0 {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                exe = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            }
            CloseHandle(ph);
        }
        if exe.eq_ignore_ascii_case("explorer") {
            return None;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        let title = String::from_utf16_lossy(&title[..n.max(0) as usize]).trim().to_string();
        // monitor + fullscreen
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let monitor = monitor_handles().iter().position(|&m| m == hmon as usize);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        let mut wr: RECT = std::mem::zeroed();
        let fullscreen = GetMonitorInfoW(hmon, &mut mi) != 0 && GetWindowRect(hwnd, &mut wr) != 0 && {
            let m = mi.rcMonitor;
            wr.left <= m.left && wr.top <= m.top && wr.right >= m.right && wr.bottom >= m.bottom
        };
        let name = if title.is_empty() { exe } else { title };
        (!name.is_empty()).then_some(ForegroundApp { name, monitor, fullscreen })
    }
}

#[cfg(not(windows))]
pub fn foreground_app() -> Option<ForegroundApp> {
    None
}

/// Turn a window title into something safe and tidy for a file name ("Marvel Rivals").
pub fn file_safe_name(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_control() || r#"<>:"/\|?*_"#.contains(c) { ' ' } else { c }).collect();
    let mut out = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    // keep names short; cut at a char boundary
    if out.chars().count() > 48 {
        out = out.chars().take(48).collect::<String>().trim_end().to_string();
    }
    out.trim_end_matches(['.', ' ']).to_string()
}

// ------------------------------------------------------------ clipboard

/// Put files on the clipboard like Explorer's "Copy", so they can be pasted into Discord, a
/// chat, or a folder.
#[cfg(windows)]
pub fn copy_files_to_clipboard(paths: &[std::path::PathBuf]) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_HDROP: u32 = 15;

    // DROPFILES header (20 bytes) followed by NUL-separated wide paths and a final NUL.
    let mut list: Vec<u16> = Vec::new();
    for p in paths {
        let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        // canonicalize gives \\?\C:\..., which some apps don't accept: strip it.
        let s = abs.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        list.extend(s.encode_utf16());
        list.push(0);
    }
    list.push(0);
    let header: [u32; 5] = [20, 0, 0, 0, 1]; // pFiles = 20, pt = (0,0), fNC = 0, fWide = 1

    unsafe fn global(bytes: &[u8]) -> Option<*mut core::ffi::c_void> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() {
                return None;
            }
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                GlobalFree(h);
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
            Some(h)
        }
    }

    let mut drop: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
    drop.extend(list.iter().flat_map(|c| c.to_le_bytes()));
    unsafe {
        // the clipboard can be briefly busy with another app
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            return Err("The clipboard is busy. Try again.".into());
        }
        EmptyClipboard();
        let ok = match global(&drop) {
            Some(h) => {
                let set = !SetClipboardData(CF_HDROP, h).is_null();
                if !set {
                    GlobalFree(h);
                }
                set
            }
            None => false,
        };
        // tell Explorer it's a copy, not a cut
        let fmt: Vec<u16> = "Preferred DropEffect".encode_utf16().chain(std::iter::once(0)).collect();
        let id = RegisterClipboardFormatW(fmt.as_ptr());
        if ok
            && id != 0
            && let Some(h) = global(&1u32.to_le_bytes())
            && SetClipboardData(id, h).is_null()
        {
            GlobalFree(h);
        }
        CloseClipboard();
        if ok { Ok(()) } else { Err("Couldn't put the clip on the clipboard.".into()) }
    }
}

#[cfg(not(windows))]
pub fn copy_files_to_clipboard(_paths: &[std::path::PathBuf]) -> Result<(), String> {
    Err("Copying files is only supported on Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows reports the screen's state as soon as we ask to be told about it.
    #[cfg(windows)]
    #[test]
    fn screen_power_is_reported() {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        super::on_screen_power(move |on| {
            let _ = tx.lock().unwrap().send(on);
        });
        let on = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("no report from Windows");
        println!("screen on: {on}");
    }

    #[test]
    fn old_exe_name_hands_over() {
        let dir = std::env::temp_dir().join(format!("kept_exe_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = |name: &str| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(renamed_exe(&exe("clipr")), None); // nothing to hand over to
        std::fs::write(exe("kept"), "").unwrap();
        assert_eq!(renamed_exe(&exe("clipr")), Some(exe("kept")));
        assert_eq!(renamed_exe(&exe("Clipr")), Some(exe("kept")));
        assert_eq!(renamed_exe(&exe("kept")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn safe_names() {
        assert_eq!(file_safe_name("Marvel Rivals  "), "Marvel Rivals");
        assert_eq!(file_safe_name("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(file_safe_name("a/b:c_d*e?"), "a b c d e");
        assert_eq!(file_safe_name("trailing..."), "trailing");
        assert_eq!(file_safe_name(""), "");
    }
}
