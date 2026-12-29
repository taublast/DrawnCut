//! The app's one window, switched between the picker, the recording bar and the Settings and
//! About panels, the trimmer and the browser (these get a native title bar to move them by).
//!
//! DrawnUI's desktop host opens a normal window; this module makes it a borderless, topmost tool
//! window (no taskbar button, never in Alt+Tab), keeps the picker and the bar out of screen
//! captures (the windows with a title bar show in them, as any window), and parks it
//! off screen while idle so it keeps drawing frames. A move to its place on screen waits for the
//! frame drawn at its new size, so the picker never flashes the previous content.

use super::super::WindowMode;
use crate::selection::RectI;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWINDOWATTRIBUTE, DwmFlush, DwmGetWindowAttribute, DwmSetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

const PARKED: i32 = -32000;

static MAIN: AtomicIsize = AtomicIsize::new(0);
static TITLE: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static STYLED: AtomicBool = AtomicBool::new(false);
static CROSSHAIR: AtomicBool = AtomicBool::new(false);
static NO_ACTIVATE: AtomicBool = AtomicBool::new(true);
/// A show waiting for its frame: the window's rectangle, its mode, the client size it needs.
static PENDING: Mutex<Option<(RectI, WindowMode, (i32, i32))>> = Mutex::new(None);
static PLACED: Mutex<Option<RectI>> = Mutex::new(None);
/// A panel (Settings, About) is up: it closes when another window takes the keyboard.
static PANEL: AtomicBool = AtomicBool::new(false);
/// A resizable window is up (the cutter): its smallest size, pixels; 0 = none.
static MIN_SIZE: Mutex<(i32, i32)> = Mutex::new((0, 0));
static ON_PANEL_LOST: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();
static ON_CLOSE: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// `f` runs when a panel loses the keyboard to another app (not to a dialog of its own).
pub fn on_panel_lost(f: fn()) {
    let _ = ON_PANEL_LOST.set(f);
}

/// `f` runs on the title bar's close button or Alt+F4, in place of closing the app.
pub fn on_close_asked(f: fn()) {
    let _ = ON_CLOSE.set(f);
}

/// Call before `drawnui::run`: the window with this title is created off screen, so its first
/// frames never show.
pub fn install_create_hook(title: &str) {
    *TITLE.lock().unwrap() = title.encode_utf16().collect();
    unsafe {
        let _ = SetWindowsHookExW(WH_CBT, Some(on_create), None, GetCurrentThreadId());
    }
}

unsafe extern "system" fn on_create(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code == HCBT_CREATEWND as i32 && MAIN.load(Relaxed) == 0 {
            let create = &*(l.0 as *const CBT_CREATEWNDW);
            let cs = &mut *create.lpcs;
            // A name below 0x10000 is an atom, not a string.
            if cs.lpszName.0 as usize > 0xFFFF && cs.lpszName.as_wide() == TITLE.lock().unwrap().as_slice() {
                cs.x = PARKED;
                cs.y = PARKED;
                MAIN.store(w.0 as isize, Relaxed);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

/// The window is on screen, not parked.
pub(super) fn on_screen(hwnd: HWND) -> bool {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() && r.left > PARKED / 2
}

pub(super) fn main_window() -> Option<HWND> {
    let h = MAIN.load(Relaxed);
    if h != 0 {
        return Some(HWND(h as _));
    }
    let title = TITLE.lock().unwrap().clone();
    // No title yet (tests, before `install_create_hook`): never match another app's untitled window.
    if title.is_empty() {
        return None;
    }
    let title = title.into_iter().chain([0]).collect::<Vec<_>>();
    let found = unsafe { FindWindowW(None, PCWSTR(title.as_ptr())) }.ok()?;
    MAIN.store(found.0 as isize, Relaxed);
    Some(found)
}

/// Hands the window to Windows' own resize from its bottom right corner, as if that corner was
/// dragged: the size grip of the trim window.
pub fn start_resize() {
    let Some(hwnd) = main_window() else { return };
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        let _ = PostMessageW(Some(hwnd), WM_NCLBUTTONDOWN, WPARAM(HTBOTTOMRIGHT as usize), LPARAM(0));
    }
}

/// The window's title (a panel's, after a language change).
pub fn set_title(title: &str) {
    let Some(hwnd) = main_window() else { return };
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
    }
}

/// Shows the window with its content over `rect` (desktop pixels) in `mode`, once a frame at
/// that size is drawn. A panel's title bar goes above `rect`.
pub fn show_window(rect: RectI, mode: WindowMode) {
    let Some(hwnd) = main_window() else { return };
    let panel = mode.title().is_some();
    in_captures(panel);
    CROSSHAIR.store(mode == WindowMode::Picker, Relaxed);
    NO_ACTIVATE.store(mode == WindowMode::Bar, Relaxed);
    PANEL.store(panel, Relaxed);
    unsafe {
        // Minimized it has no size to go by, and gets no frames.
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ex = if mode == WindowMode::Bar {
            ex | WS_EX_NOACTIVATE.0 as isize
        } else {
            ex & !(WS_EX_NOACTIVATE.0 as isize)
        };
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
        taskbar_button(hwnd, panel);
        // A panel: title bar with only the close button, no resizing border. A window (the
        // cutter, the browser) also resizes, minimizes and maximizes.
        // Only the frame bits change: WS_VISIBLE stays, a hidden window would get no frames.
        let frame = (WS_CAPTION | WS_SYSMENU).0 as isize;
        let sizing = (WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX).0 as isize;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) & !(frame | sizing);
        let resizable = matches!(mode, WindowMode::Window(_));
        SetWindowLongPtrW(
            hwnd,
            GWL_STYLE,
            style | if panel { frame } else { 0 } | if resizable { sizing } else { 0 },
        );
        // Its smallest size: two thirds of the size it opens at.
        *MIN_SIZE.lock().unwrap() = if resizable { (rect.w * 2 / 3, rect.h * 2 / 3) } else { (0, 0) };
        let title = match mode.title() {
            Some(title) => title.encode_utf16().chain([0]).collect::<Vec<_>>(),
            None => TITLE.lock().unwrap().iter().copied().chain([0]).collect(),
        };
        let _ = SetWindowTextW(hwnd, PCWSTR(title.as_ptr()));
        if panel {
            dark_title_bar(hwnd);
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        // The window's size for that client size, with the frame this window has now.
        let (mut wr, mut cr) = (RECT::default(), RECT::default());
        let _ = GetWindowRect(hwnd, &mut wr);
        let _ = GetClientRect(hwnd, &mut cr);
        let (fw, fh) = ((wr.right - wr.left) - cr.right, (wr.bottom - wr.top) - cr.bottom);
        let outer = RectI::new(rect.x - fw / 2, rect.y - (fh - fw / 2), rect.w + fw, rect.h + fh);
        if client_size(hwnd) != (rect.w, rect.h) {
            let _ = SetWindowPos(hwnd, None, 0, 0, outer.w, outer.h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
        *PENDING.lock().unwrap() = Some((outer, mode, (rect.w, rect.h)));
    }
    *PLACED.lock().unwrap() = None;
}

/// A taskbar button while Settings, About or the cutter is up, so a window gone under others is
/// found again; none for the bar, the picker and while parked. The taskbar reads the style when a
/// window shows: hidden and shown again when it changes.
unsafe fn taskbar_button(hwnd: HWND, on: bool) {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let (tool, app) = (WS_EX_TOOLWINDOW.0 as isize, WS_EX_APPWINDOW.0 as isize);
        let want = if on { (ex & !tool) | app } else { (ex | tool) & !app };
        if want != ex {
            let _ = ShowWindow(hwnd, SW_HIDE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
    }
}

/// Where the bar is, or is about to show; None while something else is up.
pub fn bar_rect() -> Option<RectI> {
    if let Some((rect, mode, _)) = *PENDING.lock().unwrap() {
        return (mode == WindowMode::Bar).then_some(rect);
    }
    *PLACED.lock().unwrap()
}

/// Whether the window shows in screenshots and recordings.
fn in_captures(on: bool) {
    if let Some(hwnd) = main_window() {
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, if on { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE });
        }
    }
}

/// Out of the picture about to be taken of the screen; `show_window` lets it back in.
pub(super) fn leave_captures() {
    in_captures(false);
    // The desktop is composed without it from the next frame on.
    unsafe {
        let _ = DwmFlush();
        let _ = DwmFlush();
    }
}

/// The window up now (a card over the cutter) comes in front of the others with the keyboard.
pub fn bring_to_front() {
    let Some(hwnd) = main_window() else { return };
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Windows 11: a dark title bar a step darker than the panel, so the header reads as its own
/// strip, and a thin light edge around the window (older Windows ignore these).
unsafe fn dark_title_bar(hwnd: HWND) {
    // DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR.
    let set = |attribute: i32, value: u32| unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(attribute), &value as *const u32 as _, 4);
    };
    set(20, 1);
    // Colors as 0x00BBGGRR. Panel surface is RGB(28, 31, 38).
    set(34, 0x004A_4440); // RGB(64, 68, 74)
    set(35, 0x0018_1411); // RGB(17, 20, 24)
    set(36, 0x00F2_EEEC); // RGB(236, 238, 242)
}

/// Back off screen; the window keeps its size and draws nothing new until asked.
pub fn park_window() {
    let Some(hwnd) = main_window() else { return };
    let had_keyboard = PANEL.load(Relaxed) && unsafe { GetForegroundWindow() } == hwnd;
    *PENDING.lock().unwrap() = None;
    *PLACED.lock().unwrap() = None;
    CROSSHAIR.store(false, Relaxed);
    NO_ACTIVATE.store(true, Relaxed);
    PANEL.store(false, Relaxed);
    in_captures(false);
    *MIN_SIZE.lock().unwrap() = (0, 0);
    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        taskbar_button(hwnd, false);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), PARKED, PARKED, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        // A closed panel gives the keyboard to the window under it, as a closed window does.
        if had_keyboard {
            activate_next(hwnd);
        }
    }
}

/// The first app window below `hwnd` gets the keyboard.
unsafe fn activate_next(hwnd: HWND) {
    unsafe {
        let mut next = GetWindow(hwnd, GW_HWNDNEXT);
        while let Ok(w) = next {
            let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
            // Hidden store apps stay "visible" but cloaked.
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(w, DWMWA_CLOAKED, &mut cloaked as *mut u32 as _, 4);
            if cloaked == 0 && IsWindowVisible(w).as_bool() && !IsIconic(w).as_bool() && ex & WS_EX_TOOLWINDOW.0 == 0 && GetWindowTextLengthW(w) > 0 {
                let _ = SetForegroundWindow(w);
                return;
            }
            next = GetWindow(w, GW_HWNDNEXT);
        }
    }
}

/// While a frame is drawn: the first one styles the window; a pending show moves the window to
/// its place once a frame is drawn at the new size (`drawn` = that frame's size in pixels).
pub fn after_frame(drawn: (i32, i32)) {
    let Some(hwnd) = main_window() else { return };
    if !STYLED.swap(true, Relaxed) {
        style(hwnd);
    }
    let pending = *PENDING.lock().unwrap();
    if let Some((rect, mode, client)) = pending {
        let size = unsafe { client_size(hwnd) };
        if size == client && (drawn.0 - client.0).abs() <= 1 && (drawn.1 - client.1).abs() <= 1 {
            place(hwnd, rect, mode);
            *PENDING.lock().unwrap() = None;
            // The user moves a panel where they like: only the picker and the bar are held in place.
            if mode.title().is_none() {
                *PLACED.lock().unwrap() = Some(rect);
            }
        }
    } else if let Some(rect) = *PLACED.lock().unwrap() {
        // A move onto a monitor of another scale makes Windows resize the window: put it back.
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
            if (r.left, r.top, r.right - r.left, r.bottom - r.top) != (rect.x, rect.y, rect.w, rect.h) {
                let _ = SetWindowPos(hwnd, None, rect.x, rect.y, rect.w, rect.h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}

fn place(hwnd: HWND, rect: RectI, mode: WindowMode) {
    let activate = mode != WindowMode::Bar;
    let flags = if activate { SWP_SHOWWINDOW } else { SWP_SHOWWINDOW | SWP_NOACTIVATE };
    unsafe {
        // Settings, About and the cutter are windows among the others; the picker and the bar float.
        let z = if mode.title().is_some() { HWND_NOTOPMOST } else { HWND_TOPMOST };
        let _ = SetWindowPos(hwnd, Some(z), rect.x, rect.y, rect.w, rect.h, flags);
        if activate {
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

unsafe fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
    }
    (r.right - r.left, r.bottom - r.top)
}

/// Borderless, topmost, no taskbar button, left out of every screen capture until a window with a
/// title bar shows, parked off screen.
fn style(hwnd: HWND) {
    unsafe {
        // Hidden while the styles change: the taskbar drops the button only on the next show.
        let _ = ShowWindow(hwnd, SW_HIDE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE).0 as isize);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), PARKED, PARKED, 0, 0, SWP_NOSIZE | SWP_FRAMECHANGED | SWP_NOACTIVATE);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = SetWindowSubclass(hwnd, Some(subclass), 0x5245, 0);
        // The event loop takes any file dropped here and nothing comes of it: a file dragged out of
        // the media browser shows it can't be dropped on its own window.
        let _ = windows::Win32::System::Ole::RevokeDragDrop(hwnd);
    }
}

/// The crosshair over the picker; the bar takes clicks without taking the keyboard.
unsafe extern "system" fn subclass(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_SETCURSOR if CROSSHAIR.load(Relaxed) && (l.0 & 0xFFFF) as u32 == HTCLIENT => {
                SetCursor(LoadCursorW(None, IDC_CROSS).ok());
                LRESULT(1)
            }
            WM_GETMINMAXINFO if MIN_SIZE.lock().unwrap().0 > 0 => {
                let (w, h) = *MIN_SIZE.lock().unwrap();
                let info = &mut *(l.0 as *mut MINMAXINFO);
                info.ptMinTrackSize.x = w;
                info.ptMinTrackSize.y = h;
                LRESULT(0)
            }
            WM_MOUSEACTIVATE if NO_ACTIVATE.load(Relaxed) => LRESULT(MA_NOACTIVATE as isize),
            // The app ends from the tray only; here a close button or Alt+F4 closes what is up.
            WM_CLOSE => {
                if let Some(f) = ON_CLOSE.get() {
                    f();
                }
                LRESULT(0)
            }
            WM_ACTIVATE if PANEL.load(Relaxed) && (w.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                // The folder picker is owned by the panel: the panel stays while it is open.
                let other = HWND(l.0 as _);
                let own_dialog = !other.is_invalid() && GetWindow(other, GW_OWNER).is_ok_and(|owner| owner == hwnd);
                if !own_dialog && let Some(f) = ON_PANEL_LOST.get() {
                    f();
                }
                DefSubclassProc(hwnd, msg, w, l)
            }
            _ => DefSubclassProc(hwnd, msg, w, l),
        }
    }
}

/// Moves the window with the mouse from a press on its own drag area (the bar's grip), the way
/// a title bar does; the bar then stays where it was dropped.
pub fn drag_window() {
    let Some(hwnd) = main_window() else { return };
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
        // Returns once the button is released.
        SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            let mut placed = PLACED.lock().unwrap();
            if placed.is_some() {
                *placed = Some(RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small magenta window for a moment in the corner of the screen: it shows in screenshots as
    /// any window, and never in the picture the picker is made of.
    #[test]
    #[ignore]
    fn the_picker_never_shows_our_own_window() {
        use windows::Win32::Graphics::Gdi::*;
        use windows::core::w;

        unsafe extern "system" fn magenta(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, w, l) }
        }

        let monitor = crate::platform::monitor_at(0, 0);
        let (x, y) = (monitor.work.x + 4, monitor.work.y + 4);
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(magenta),
                lpszClassName: w!("DrawnCutMagenta"),
                hbrBackground: CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x00FF_00FF)),
                ..Default::default()
            };
            RegisterClassW(&class);
            let style = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(style, class.lpszClassName, w!(""), WS_POPUP, x, y, 24, 24, None, None, None, None).unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = UpdateWindow(hwnd);
            MAIN.store(hwnd.0 as isize, Relaxed);
            let shows = || {
                let screen = GetDC(None);
                let color = GetPixel(screen, x + 12, y + 12);
                ReleaseDC(None, screen);
                color.0 == 0x00FF_00FF
            };
            for round in 0..5 {
                in_captures(true);
                let _ = DwmFlush();
                std::thread::sleep(std::time::Duration::from_millis(60));
                assert!(shows(), "round {round}: other apps capture it");
                let shot = crate::platform::screenshot(&monitor).unwrap();
                let at = (((y + 12 - monitor.rect.y) * shot.width + x + 12 - monitor.rect.x) * 4) as usize;
                assert_ne!(shot.bgra[at..at + 3], [255, 0, 255], "round {round}: in the picker's picture");
            }
            MAIN.store(0, Relaxed);
            let _ = DestroyWindow(hwnd);
        }
    }
}
