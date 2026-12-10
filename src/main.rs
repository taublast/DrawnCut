// Release builds are a plain Windows app with no console window; debug builds keep the console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cutter;
mod i18n;
mod picker;
mod platform;
mod selection;
mod settings;
mod tray;

fn main() {
    app::run();
}
