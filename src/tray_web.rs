//! The browser has no tray and no system-wide hotkey: the trimmer is the whole page.

pub fn install(_hotkey: &str) {}

pub fn show_texts() {}

pub fn show_update(_version: Option<&str>) {}

pub fn set_hotkey(_text: &str) -> Result<(), String> {
    Ok(())
}

pub fn hotkey() -> Option<String> {
    None
}

pub fn set_last_area(_on: bool) {}
pub fn set_busy(_busy: bool) {}
