//! Everything that differs per operating system, behind one set of functions and types:
//! monitors, the frozen picture of the screen, the windows to snap to, the app window's modes,
//! folders, and the `Recorder` (capture + encode + sound). Windows lives in `win`, macOS in `mac`
//! (ScreenCaptureKit + AVAssetWriter for the recorder), the browser in `web`: the same names in each.

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(target_os = "emscripten")]
mod web;
#[cfg(target_os = "emscripten")]
pub use web::*;

use crate::selection::RectI;

/// A monitor: its rectangle on the desktop in physical pixels, the part of it without taskbar and
/// docked bars (`work`), and its scale (1.0 = 96 dpi).
#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub handle: isize,
    pub rect: RectI,
    pub work: RectI,
    pub scale: f32,
}

/// What goes into a recording besides the picture.
#[derive(Clone, Copy, Debug)]
pub struct RecordOptions {
    /// What the speakers play.
    pub sound: bool,
    /// The mouse cursor.
    pub cursor: bool,
}

/// A picture of a monitor: BGRA pixels, top row first.
pub struct Shot {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
}

/// How the app window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    /// Covers a monitor, takes the keyboard, crosshair cursor: picking the area.
    Picker,
    /// A small bar that never takes the keyboard away from the app being recorded.
    Bar,
    /// A native window with this title and a close button, movable, not resizable, that takes
    /// the keyboard (Settings, About).
    Panel(&'static str),
    /// Like a panel, but an app window among the others, not kept on top (the cutter).
    Window(&'static str),
    /// A window that also minimizes and plays on (the media browser).
    #[cfg(windows)]
    Browser(&'static str),
}

impl WindowMode {
    /// The native title bar's text, for the modes that have one.
    pub fn title(self) -> Option<&'static str> {
        match self {
            WindowMode::Panel(t) | WindowMode::Window(t) => Some(t),
            #[cfg(windows)]
            WindowMode::Browser(t) => Some(t),
            _ => None,
        }
    }
}
