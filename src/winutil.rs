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
