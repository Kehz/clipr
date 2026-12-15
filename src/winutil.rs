//! Window enumeration for "capture a single window".

/// Titles of visible, top-level, non-tool windows.
#[cfg(windows)]
pub fn list_windows() -> Vec<String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
        WS_EX_TOOLWINDOW,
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
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(
            windows_sys::Win32::UI::WindowsAndMessaging::MB_OK,
        );
    }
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
        let gdi = LoadLibraryA(b"gdi32.dll\0".as_ptr());
        if !gdi.is_null() {
            if let Some(f) = GetProcAddress(gdi, b"D3DKMTSetProcessSchedulingPriorityClass\0".as_ptr()) {
                let f: SetGpuPrio = std::mem::transmute(f);
                if f(h, 4) == 0 {
                    gpu = "high";
                } else if f(h, 3) == 0 {
                    gpu = "above normal (run Clipr as administrator for high)";
                }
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

// ------------------------------------------------------------ single instance

/// Makes sure only one Clipr runs. Returns `false` if another copy is already running; that copy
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
        // Held for the life of the process so the installer can tell Clipr is running.
        let m = wide("Clipr-running");
        let _ = windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, m.as_ptr());
    }
    true
}

#[cfg(windows)]
static SHOW_EVENT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Calls `f` (on a background thread) whenever a second copy of Clipr is started.
#[cfg(windows)]
pub fn on_second_instance(f: impl Fn() + Send + 'static) {
    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    let Some(&h) = SHOW_EVENT.get() else { return };
    std::thread::spawn(move || loop {
        if unsafe { WaitForSingleObject(h as _, INFINITE) } != 0 {
            return;
        }
        f();
    });
}

#[cfg(not(windows))]
pub fn claim_single_instance() -> bool {
    true
}
#[cfg(not(windows))]
pub fn on_second_instance(_f: impl Fn() + Send + 'static) {}

// ------------------------------------------------------------ start with Windows

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "Clipr";

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The command Windows runs at sign-in: this exe, started quietly in the tray.
pub fn autostart_command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --tray", exe.display()))
}

/// What's registered to run at sign-in for Clipr, if anything.
#[cfg(windows)]
pub fn autostart_registered() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, val) = (wide(RUN_KEY), wide(RUN_VALUE));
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

/// Turn "start Clipr when I sign in to Windows" on or off (per user, no admin needed).
#[cfg(windows)]
pub fn set_autostart(on: bool) -> Result<(), String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    let (key, val) = (wide(RUN_KEY), wide(RUN_VALUE));
    let r = unsafe {
        if on {
            let cmd = wide(&autostart_command().ok_or("can't find Clipr's exe")?);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                val.as_ptr(),
                REG_SZ,
                cmd.as_ptr() as *const _,
                (cmd.len() * 2) as u32,
            )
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
