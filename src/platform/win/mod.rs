//! Windows: monitors, the frozen screen, windows to snap to, the app window, folders.

mod audio;
mod drag;
mod files;
mod frame;
mod recorder;
mod system;
mod video;
mod window;

pub use drag::{cancel_drag, drag_file, dragging};
pub use files::{Meta, Watch, compare_names, date_text, drives, hidden, meta, thumbnail, watch, with_shell};
pub use frame::{hide_area_frame, show_area_frame};
pub use recorder::Recorder;
pub use video::{Frame, Player, VideoInfo, cut_video, thumbnails, waveform};
pub use system::{move_old_name, pick_file, pick_folder, set_starts_with_os, settings_file, starts_with_os};
pub use window::{after_frame, bar_rect, bring_to_front, drag_window, install_create_hook, on_close_asked, on_panel_lost, park_window, set_title, show_window, start_resize};

use super::{Monitor, Shot};
use crate::selection::RectI;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING};

/// The monitor under the mouse.
pub fn monitor_at_cursor() -> Monitor {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    monitor_at(p.x, p.y)
}

/// The monitor holding a desktop point (the nearest one when none does).
pub fn monitor_at(x: i32, y: i32) -> Monitor {
    let p = POINT { x, y };
    unsafe {
        let handle = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(handle, &mut info);
        let (r, w) = (info.rcMonitor, info.rcWork);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        Monitor {
            handle: handle.0 as isize,
            rect: RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top),
            work: RectI::new(w.left, w.top, w.right - w.left, w.bottom - w.top),
            scale: dx as f32 / 96.0,
        }
    }
}

/// Where the mouse is, desktop pixels.
pub fn cursor_position() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// Whether a mouse button is down now, whichever window it was pressed in.
pub fn mouse_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    // Both: with swapped buttons the main one is the right.
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 }
}

/// A picture of the monitor as it is now (GDI; one frame, for the picker's frozen background).
pub fn screenshot(monitor: &Monitor) -> Option<Shot> {
    window::leave_captures();
    let RectI { x, y, w: width, h: height } = monitor.rect;
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let shot = CreateDIBSection(Some(screen), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .ok()
            .and_then(|bitmap| {
                let old = SelectObject(memory, bitmap.into());
                let copied = BitBlt(memory, 0, 0, width, height, Some(screen), x, y, SRCCOPY | CAPTUREBLT).is_ok();
                let len = (width * height * 4) as usize;
                let shot = copied.then(|| Shot {
                    width,
                    height,
                    bgra: std::slice::from_raw_parts(bits as *const u8, len).to_vec(),
                });
                SelectObject(memory, old);
                let _ = DeleteObject(bitmap.into());
                shot
            });
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        shot
    }
}

/// The app windows shown on the monitor, topmost first, in the monitor's pixels (their visible
/// frame, without the shadow). Our own windows and the desktop are left out.
pub fn window_rects(monitor: &Monitor) -> Vec<RectI> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
        true.into()
    }
    let own = std::process::id();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut found as *mut _ as isize));
    }
    found
        .into_iter()
        .filter_map(|hwnd| unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
                return None;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == own {
                return None;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if cloaked != 0 {
                return None;
            }
            let mut class = [0u16; 32];
            let n = GetClassNameW(hwnd, &mut class) as usize;
            let class = String::from_utf16_lossy(&class[..n]);
            if class == "Progman" || class == "WorkerW" {
                return None;
            }
            let mut r = RECT::default();
            DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32).ok()?;
            let rect = RectI::new(r.left - monitor.rect.x, r.top - monitor.rect.y, r.right - r.left, r.bottom - r.top);
            (rect.w > 0 && rect.h > 0).then_some(rect)
        })
        .collect()
}

/// The user's Videos folder (it may live on OneDrive or another drive).
pub fn videos_folder() -> PathBuf {
    unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|p| {
                let path = p.to_string().ok().map(PathBuf::from);
                windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _));
                path
            })
            .unwrap_or_else(|| PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Videos"))
    }
}

/// Local date and time for file names: 2026-12-03 14-05-33.
pub fn file_stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Opens Explorer with the file selected.
pub fn reveal(path: &Path) {
    // Raw: Rust would quote the whole `/select,...` argument (the name has spaces), and Explorer
    // reads a quoted switch as nothing and opens Documents.
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

pub fn can_share() -> bool {
    true
}

/// Opens the Windows share sheet for a file, over the app's window.
pub fn share(path: &Path) {
    if let Err(e) = share_file(path) {
        eprintln!("share: {e}");
    }
}

thread_local! {
    /// The handler of the last share: one at a time on the window.
    static SHARING: std::cell::Cell<Option<(windows::ApplicationModel::DataTransfer::DataTransferManager, i64)>> = const { std::cell::Cell::new(None) };
}

fn share_file(path: &Path) -> windows::core::Result<()> {
    use windows::ApplicationModel::DataTransfer::{DataRequestedEventArgs, DataTransferManager};
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::{IStorageItem, StorageFile};
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;
    use windows::core::Interface;
    let Some(hwnd) = window::main_window() else { return Ok(()) };
    let interop = windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd)? };
    if let Some((old, token)) = SHARING.take() {
        let _ = old.RemoveDataRequested(token);
    }
    let (path, name) = (HSTRING::from(path), HSTRING::from(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    let token = manager.DataRequested(&TypedEventHandler::new(move |_, args: windows::core::Ref<DataRequestedEventArgs>| {
        let data = args.ok()?.Request()?.Data()?;
        data.Properties()?.SetTitle(&name)?;
        let file = StorageFile::GetFileFromPathAsync(&path)?.join()?;
        let items: windows_collections::IIterable<IStorageItem> = vec![Some(file.cast::<IStorageItem>()?)].into();
        data.SetStorageItemsReadOnly(&items)
    }))?;
    SHARING.set(Some((manager, token)));
    unsafe { interop.ShowShareUIForWindow(hwnd) }
}

/// The window in front now, to give the keyboard back to it after the picker.
pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn set_foreground(window: isize) {
    if window != 0 {
        unsafe {
            let _ = SetForegroundWindow(HWND(window as _));
        }
    }
}

/// Full screen is the browser cutter's: the desktop cutter is a window of its own.
pub fn can_full_screen() -> bool {
    false
}
pub fn toggle_full_screen() {}
