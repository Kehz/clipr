//! The small "Clip saved" / "Nothing saved" pop-up shown over a game. It's its own plain window,
//! so it also works while Kept sits in the tray: always on top, never takes focus or clicks, and
//! is left out of recordings. Exclusive-fullscreen games cover it, which is why both cases also
//! have their own sound.

/// Show the pop-up for about 3 seconds on the screen the game is on, replacing an earlier one.
#[cfg(windows)]
pub fn show(ok: bool, title: &str, detail: &str) {
    let card = imp::Card { ok, title: title.to_string(), detail: detail.to_string() };
    std::thread::spawn(move || imp::run(card));
}

#[cfg(not(windows))]
pub fn show(_ok: bool, _title: &str, _detail: &str) {}

#[cfg(windows)]
mod imp {
    use crate::theme;
    use eframe::egui::Color32;
    use std::cell::RefCell;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, AddFontMemResourceEx, BeginPaint, CreateFontW, CreatePen, CreateRoundRectRgn, CreateSolidBrush,
        DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint,
        GetMonitorInfoW, HDC, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, PAINTSTRUCT, PS_SOLID, RoundRect, SelectObject,
        SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetForegroundWindow, HWND_TOPMOST, LWA_ALPHA, MSG,
        PM_REMOVE, PeekMessageW, RegisterClassW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
        SetWindowPos, WDA_EXCLUDEFROMCAPTURE, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    const SHOW_FOR: Duration = Duration::from_secs(3);
    /// Size and margin at 100% scaling.
    const W: i32 = 290;
    const H: i32 = 64;
    const MARGIN: i32 = 20;

    pub struct Card {
        pub ok: bool,
        pub title: String,
        pub detail: String,
    }

    /// Counts pop-ups, so an older one knows when a newer one replaces it.
    static LATEST: AtomicU32 = AtomicU32::new(0);

    thread_local! {
        static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn rgb(c: Color32) -> COLORREF {
        c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16
    }

    /// Load the icon font for this process, once.
    fn load_icons() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        static ICONS: &[u8] = include_bytes!("../assets/fonts/Phosphor.ttf");
        ONCE.call_once(|| unsafe {
            let n = 0u32;
            AddFontMemResourceEx(ICONS.as_ptr() as *const _, ICONS.len() as u32, null(), &n);
        });
    }

    /// Creates the window, keeps it up for a moment and removes it. Runs on its own thread.
    pub fn run(card: Card) {
        let id = LATEST.fetch_add(1, Ordering::Relaxed) + 1;
        load_icons();
        CARD.with(|c| *c.borrow_mut() = Some(card));
        unsafe {
            let class = wide("KeptPopup");
            let instance = GetModuleHandleW(null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = instance;
            wc.lpszClassName = class.as_ptr();
            RegisterClassW(&wc); // fails harmlessly when it's already registered

            // top right of the screen the game is on
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY), &mut mi) == 0 {
                return;
            }
            let screen = mi.rcMonitor;
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let hwnd = CreateWindowExW(
                style,
                class.as_ptr(),
                null(),
                WS_POPUP,
                screen.left,
                screen.top,
                W,
                H,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
            // Keep it out of recordings. Windows older than 10 2004 can't: then don't show it.
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                crate::logfile::write("The in-game pop-up needs Windows 10 version 2004 or newer.", false);
                DestroyWindow(hwnd);
                return;
            }
            let px = |v: i32| scaled(hwnd, v);
            let (w, h, m) = (px(W), px(H), px(MARGIN));
            SetLayeredWindowAttributes(hwnd, 0, 245, LWA_ALPHA);
            SetWindowRgn(hwnd, CreateRoundRectRgn(0, 0, w + 1, h + 1, px(24), px(24)), 0);
            SetWindowPos(hwnd, HWND_TOPMOST, screen.right - w - m, screen.top + m, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);

            let until = Instant::now() + SHOW_FOR;
            while Instant::now() < until && LATEST.load(Ordering::Relaxed) == id {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            DestroyWindow(hwnd);
        }
    }

    unsafe fn scaled(hwnd: HWND, v: i32) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
        v * dpi / 96
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe {
            if msg != WM_PAINT {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            CARD.with(|c| {
                if let Some(card) = &*c.borrow() {
                    paint(hwnd, dc, card);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
    }

    unsafe fn paint(hwnd: HWND, dc: HDC, card: &Card) {
        unsafe {
            let px = |v: i32| scaled(hwnd, v);
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut r);
            // background with a thin outline
            let brush = CreateSolidBrush(rgb(theme::surface2()));
            let pen = CreatePen(PS_SOLID, px(1), rgb(theme::pressed()));
            let (old_brush, old_pen) = (SelectObject(dc, brush), SelectObject(dc, pen));
            RoundRect(dc, 0, 0, r.right, r.bottom, px(24), px(24));
            SelectObject(dc, old_brush);
            SelectObject(dc, old_pen);
            DeleteObject(brush);
            DeleteObject(pen);

            SetBkMode(dc, TRANSPARENT as i32);
            let text = |s: &str, face: &str, size: i32, weight: i32, color: Color32, rect: [i32; 4]| {
                let face = wide(face);
                let font = CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as _,
                    0,
                    0,
                    ANTIALIASED_QUALITY as _,
                    0,
                    face.as_ptr(),
                );
                let old = SelectObject(dc, font);
                SetTextColor(dc, rgb(color));
                let s = wide(s);
                let mut r = RECT { left: px(rect[0]), top: px(rect[1]), right: px(rect[2]), bottom: px(rect[3]) };
                DrawTextW(dc, s.as_ptr(), -1, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS);
                SelectObject(dc, old);
                DeleteObject(font);
            };
            let (glyph, color) =
                if card.ok { (theme::icon::CHECK_CIRCLE, theme::accent()) } else { (theme::icon::WARNING, theme::amber()) };
            text(glyph, "Phosphor", 26, 400, color, [16, 0, 48, H]);
            text(&card.title, "Segoe UI", 15, 600, theme::text(), [56, 11, W - 14, 33]);
            text(&card.detail, "Segoe UI", 13, 400, theme::muted(), [56, 32, W - 14, 52]);
        }
    }
}
