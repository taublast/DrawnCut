//! macOS: monitors, the frozen screen, windows to snap to, the app window, folders.
//!
//! Desktop pixels: the shared code works in pixels on one desktop, as on Windows. macOS places
//! screens in points (top-left origin, `CGDisplayBounds`), each with its own backing scale. A
//! screen's pixel rectangle here starts at its point origin times the largest scale of all
//! screens and is its point size times its own scale, so screens never overlap in pixels and every
//! pixel inside one maps back to exactly one point (`to_points`, `to_pixels`).

mod av;
mod capture;
mod frame;
mod recorder;
mod system;
mod video;
mod window;

pub use frame::{hide_area_frame, show_area_frame};
pub use recorder::Recorder;
pub use system::{can_share, move_old_name, pick_file, pick_folder, set_starts_with_os, settings_file, share, starts_with_os};
pub use video::{Frame, Player, VideoInfo, cut_video, thumbnails};
#[allow(unused_imports)]
pub use window::start_resize;
pub use window::{after_frame, bring_to_front, drag_window, install_create_hook, on_close_asked, on_panel_lost, park_window, set_title, show_window};

use super::{Monitor, Shot};
use crate::selection::RectI;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplicationActivationOptions, NSEvent, NSRunningApplication, NSScreen, NSWorkspace};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSString;
use std::path::{Path, PathBuf};

/// A screen as macOS places it: points, top-left origin.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Screen {
    pub id: u32,
    pub frame: CGRect,
    pub visible: CGRect,
    pub scale: f64,
}

pub(crate) fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("platform calls come on the main thread")
}

/// All screens, top-left point coordinates (Cocoa's are bottom-left from the first screen's).
pub(crate) fn screens() -> Vec<Screen> {
    let list = NSScreen::screens(mtm());
    let Some(first) = list.firstObject() else { return Vec::new() };
    let top = first.frame().size.height;
    let flip = |r: CGRect| CGRect::new(CGPoint::new(r.origin.x, top - r.origin.y - r.size.height), r.size);
    list.iter()
        .map(|s| {
            let number = s.deviceDescription().objectForKey(&NSString::from_str("NSScreenNumber"));
            let id = number
                .and_then(|n| n.downcast::<objc2_foundation::NSNumber>().ok())
                .map_or(0, |n| n.unsignedIntValue());
            Screen {
                id,
                frame: flip(s.frame()),
                visible: flip(s.visibleFrame()),
                scale: s.backingScaleFactor(),
            }
        })
        .collect()
}

/// The largest scale of all screens: the factor between point origins and pixel origins.
fn grid(screens: &[Screen]) -> f64 {
    screens.iter().map(|s| s.scale).fold(1.0, f64::max)
}

fn contains(r: CGRect, x: f64, y: f64) -> bool {
    x >= r.origin.x && y >= r.origin.y && x < r.origin.x + r.size.width && y < r.origin.y + r.size.height
}

/// The screen's rectangle in desktop pixels.
fn pixel_rect(s: &Screen, g: f64) -> RectI {
    RectI::new(
        (s.frame.origin.x * g).round() as i32,
        (s.frame.origin.y * g).round() as i32,
        (s.frame.size.width * s.scale).round() as i32,
        (s.frame.size.height * s.scale).round() as i32,
    )
}

/// The screen holding a point (points), else the nearest one.
fn screen_at_point(screens: &[Screen], x: f64, y: f64) -> Option<Screen> {
    screens.iter().find(|s| contains(s.frame, x, y)).copied().or_else(|| {
        let distance = |s: &&Screen| {
            let dx = (s.frame.origin.x - x).max(0.0).max(x - (s.frame.origin.x + s.frame.size.width));
            let dy = (s.frame.origin.y - y).max(0.0).max(y - (s.frame.origin.y + s.frame.size.height));
            dx * dx + dy * dy
        };
        screens.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).copied()
    })
}

/// The screen holding a desktop pixel, else the nearest one.
fn screen_at_pixel(screens: &[Screen], x: i32, y: i32) -> Option<Screen> {
    let g = grid(screens);
    screens
        .iter()
        .find(|s| {
            let r = pixel_rect(s, g);
            x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
        })
        .copied()
        .or_else(|| screen_at_point(screens, x as f64 / g, y as f64 / g))
}

/// A point (top-left coordinates) in desktop pixels.
pub(crate) fn to_pixels(x: f64, y: f64) -> (i32, i32) {
    let screens = screens();
    let g = grid(&screens);
    match screen_at_point(&screens, x, y) {
        Some(s) => (
            (s.frame.origin.x * g + (x - s.frame.origin.x) * s.scale).round() as i32,
            (s.frame.origin.y * g + (y - s.frame.origin.y) * s.scale).round() as i32,
        ),
        None => (x as i32, y as i32),
    }
}

/// A desktop pixel rectangle in points (top-left coordinates), by the screen holding its middle.
pub(crate) fn to_points(r: RectI) -> CGRect {
    let screens = screens();
    let g = grid(&screens);
    match screen_at_pixel(&screens, r.x + r.w / 2, r.y + r.h / 2) {
        Some(s) => CGRect::new(
            CGPoint::new(
                s.frame.origin.x + (r.x as f64 - s.frame.origin.x * g) / s.scale,
                s.frame.origin.y + (r.y as f64 - s.frame.origin.y * g) / s.scale,
            ),
            CGSize::new(r.w as f64 / s.scale, r.h as f64 / s.scale),
        ),
        None => CGRect::new(CGPoint::new(r.x as f64, r.y as f64), CGSize::new(r.w as f64, r.h as f64)),
    }
}

/// Top-left point coordinates to Cocoa's (bottom-left from the first screen), for a rectangle.
pub(crate) fn to_cocoa(r: CGRect) -> CGRect {
    let top = NSScreen::screens(mtm()).firstObject().map_or(0.0, |s| s.frame().size.height);
    CGRect::new(CGPoint::new(r.origin.x, top - r.origin.y - r.size.height), r.size)
}

fn monitor_of(s: &Screen, g: f64) -> Monitor {
    let rect = pixel_rect(s, g);
    let v = s.visible;
    let work = RectI::new(
        rect.x + ((v.origin.x - s.frame.origin.x) * s.scale).round() as i32,
        rect.y + ((v.origin.y - s.frame.origin.y) * s.scale).round() as i32,
        (v.size.width * s.scale).round() as i32,
        (v.size.height * s.scale).round() as i32,
    );
    Monitor {
        handle: s.id as isize,
        rect,
        work,
        scale: s.scale as f32,
    }
}

/// The mouse, top-left point coordinates.
fn mouse_points() -> (f64, f64) {
    let p = NSEvent::mouseLocation();
    let top = NSScreen::screens(mtm()).firstObject().map_or(0.0, |s| s.frame().size.height);
    (p.x, top - p.y)
}

/// The monitor under the mouse.
pub fn monitor_at_cursor() -> Monitor {
    let (x, y) = mouse_points();
    let screens = screens();
    let g = grid(&screens);
    screen_at_point(&screens, x, y).map_or_else(fallback_monitor, |s| monitor_of(&s, g))
}

/// The monitor holding a desktop point (the nearest one when none does).
pub fn monitor_at(x: i32, y: i32) -> Monitor {
    let screens = screens();
    let g = grid(&screens);
    screen_at_pixel(&screens, x, y).map_or_else(fallback_monitor, |s| monitor_of(&s, g))
}

fn fallback_monitor() -> Monitor {
    let r = RectI::new(0, 0, 1920, 1080);
    Monitor { handle: 0, rect: r, work: r, scale: 1.0 }
}

/// Where the mouse is, desktop pixels.
pub fn cursor_position() -> (i32, i32) {
    let (x, y) = mouse_points();
    to_pixels(x, y)
}

/// A picture of the monitor as it is now, without our own windows (ScreenCaptureKit; asks for
/// the Screen Recording permission the first time).
pub fn screenshot(monitor: &Monitor) -> Option<Shot> {
    capture::screenshot(monitor)
}

/// The app windows shown on the monitor, topmost first, in the monitor's pixels. Our own windows,
/// the menu bar, the Dock and the desktop are left out.
pub fn window_rects(monitor: &Monitor) -> Vec<RectI> {
    use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
    use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID};
    let screens = screens();
    let g = grid(&screens);
    let Some(screen) = screens.iter().find(|s| s.id as isize == monitor.handle).copied() else { return Vec::new() };
    let Some(list) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements, kCGNullWindowID) else {
        return Vec::new();
    };
    let own = std::process::id() as i64;
    let list: CFRetained<CFArray<CFDictionary<CFString, CFType>>> = unsafe { CFRetained::cast_unchecked(list) };
    let number = |d: &CFDictionary<CFString, CFType>, key: &str| -> Option<f64> {
        let v = d.get(&CFString::from_str(key))?;
        v.downcast_ref::<CFNumber>()?.as_f64()
    };
    let _ = g;
    list.iter()
        .filter_map(|d| {
            // Layer 0: app windows (the menu bar, the Dock and status items sit above).
            if number(&d, "kCGWindowLayer")? != 0.0 || number(&d, "kCGWindowOwnerPID")? as i64 == own {
                return None;
            }
            if number(&d, "kCGWindowAlpha").unwrap_or(1.0) <= 0.0 {
                return None;
            }
            let bounds = d.get(&CFString::from_str("kCGWindowBounds"))?;
            let bounds: &CFDictionary<CFString, CFType> = unsafe { &*(bounds.as_ref() as *const CFType).cast() };
            let (x, y) = (number(bounds, "X")?, number(bounds, "Y")?);
            let (w, h) = (number(bounds, "Width")?, number(bounds, "Height")?);
            let s = screen.scale;
            let rect = RectI::new(
                ((x - screen.frame.origin.x) * s).round() as i32,
                ((y - screen.frame.origin.y) * s).round() as i32,
                (w * s).round() as i32,
                (h * s).round() as i32,
            );
            (rect.w > 0 && rect.h > 0 && rect.x < monitor.rect.w && rect.y < monitor.rect.h && rect.x + rect.w > 0 && rect.y + rect.h > 0).then_some(rect)
        })
        .collect()
}

/// The user's Movies folder.
pub fn videos_folder() -> PathBuf {
    home().join("Movies")
}

pub(crate) fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// Local date and time for file names: 2026-12-03 14-05-33.
pub fn file_stamp() -> String {
    unsafe {
        let now = libc_time();
        let mut t: Tm = std::mem::zeroed();
        localtime_r(&now, &mut t);
        format!(
            "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            t.tm_year + 1900,
            t.tm_mon + 1,
            t.tm_mday,
            t.tm_hour,
            t.tm_min,
            t.tm_sec
        )
    }
}

#[repr(C)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: std::ffi::c_long,
    tm_zone: *const std::ffi::c_char,
}

unsafe extern "C" {
    fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    fn time(out: *mut i64) -> i64;
}

fn libc_time() -> i64 {
    unsafe { time(std::ptr::null_mut()) }
}

/// Opens a file or folder with its default app.
pub fn open_path(path: &Path) {
    let _ = std::process::Command::new("open").arg(path).spawn();
}

/// Opens Finder with the file selected.
pub fn reveal(path: &Path) {
    let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
}

/// The app in front now (its process id), to give the keyboard back to it after the picker.
pub fn foreground() -> isize {
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    front.map_or(0, |app| {
        let pid = app.processIdentifier();
        if pid as u32 == std::process::id() { 0 } else { pid as isize }
    })
}

pub fn set_foreground(window: isize) {
    if window == 0 {
        return;
    }
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(window as i32) {
        #[allow(deprecated)]
        app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps);
    }
}

/// Full screen is the browser cutter's: the desktop cutter is a window of its own.
pub fn can_full_screen() -> bool {
    false
}
pub fn toggle_full_screen() {}
