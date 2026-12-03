//! The line around the area (red while it records, gray while the bar waits for the next take):
//! a window shaped to a thin ring, filled by its class brush (no drawing code, no frames), click-through, topmost, and left out of every
//! capture, so it never shows in the video.

use crate::selection::RectI;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, HGDIOBJ, InvalidateRect, RGN_DIFF, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

static FRAME: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn frame_window() -> Option<HWND> {
    let h = FRAME.load(Relaxed);
    if h != 0 {
        return Some(HWND(h as _));
    }
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(frame_proc),
            hInstance: instance.into(),
            lpszClassName: w!("DrawnRecorderFrame"),
            // The record red, as RGB(229, 72, 77).
            hbrBackground: CreateSolidBrush(COLORREF(229 | (72 << 8) | (77 << 16))),
            ..Default::default()
        };
        RegisterClassW(&class);
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(
            ex,
            w!("DrawnRecorderFrame"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        FRAME.store(hwnd.0 as isize, Relaxed);
        Some(hwnd)
    }
}

/// Shows the ring with its outer edge at `outer` (desktop pixels), `thickness` wide, in `rgb`.
pub fn show_area_frame(outer: RectI, thickness: i32, rgb: (u8, u8, u8)) {
    let Some(hwnd) = frame_window() else { return };
    let (w, h, t) = (outer.w, outer.h, thickness);
    unsafe {
        let brush = CreateSolidBrush(COLORREF(rgb.0 as u32 | (rgb.1 as u32) << 8 | (rgb.2 as u32) << 16));
        let old = SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
        if old != 0 {
            let _ = DeleteObject(HGDIOBJ(old as _));
        }
        let _ = InvalidateRect(Some(hwnd), None, true);
        let ring = CreateRectRgn(0, 0, w, h);
        let hole = CreateRectRgn(t, t, w - t, h - t);
        CombineRgn(Some(ring), Some(ring), Some(hole), RGN_DIFF);
        let _ = DeleteObject(hole.into());
        // The window owns the region from here on.
        SetWindowRgn(hwnd, Some(ring), false);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), outer.x, outer.y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

pub fn hide_area_frame() {
    if let Some(hwnd) = frame_window() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}
