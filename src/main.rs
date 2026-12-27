// Release builds are a plain Windows app with no console window; debug builds keep the console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// The browser build is the trimmer alone: the recorder's parts stay unused there.
#![cfg_attr(target_os = "emscripten", allow(dead_code))]

mod app;
// The media browser: Windows first, the other systems once it is approved.
#[cfg(windows)]
mod browser;
mod cutter;
mod i18n;
mod menu;
mod picker;
mod platform;
mod selection;
mod settings;
#[cfg(windows)]
mod spectrum;
#[cfg_attr(target_os = "emscripten", path = "tray_web.rs")]
mod tray;
mod update;

fn main() {
    app::run();
}
