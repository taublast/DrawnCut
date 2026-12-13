//! What the user chose in Settings, kept in a small text file (`key=value` lines) in the app's
//! data folder. Start with Windows is not in it: the system's own startup list is the truth.

use crate::platform;
use crate::selection::{self, Ratio, RectI};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The key combination that starts and stops a recording, as `global_hotkey` reads it ("Alt+4").
    pub hotkey: String,
    /// 3, 2, 1 before the first frame.
    pub countdown: bool,
    /// What the speakers play goes into the video.
    pub sound: bool,
    /// The mouse cursor is drawn into the video.
    pub cursor: bool,
    /// Where recordings go.
    pub folder: PathBuf,
    /// After a recording the bar stays, to record the same area again.
    pub keep_area: bool,
    /// The shape the picked area is held to; None = free.
    pub aspect: Option<Ratio>,
    /// The app's language code ("de"); empty = the system's.
    pub language: String,
    /// The last area recorded, desktop pixels: the tray brings the bar back on it.
    pub last_area: Option<RectI>,
    /// Asks GitHub for a newer version at start and once a day.
    pub updates: bool,
    /// The trim window's keys (key codes, "Space"): play / pause, a frame back, a frame on.
    pub key_play: String,
    pub key_previous: String,
    pub key_next: String,
    /// The version that last opened Settings at its first start: a new install or update opens
    /// them once, so the user sees the app is running (it lives in the tray / menu bar).
    pub welcomed: String,
}

/// A key code as people read it: "Space", "←", "P", "5".
pub fn key_label(code: &str) -> String {
    match code {
        "Space" => crate::i18n::tr("Space").to_string(),
        "ArrowLeft" => "←".into(),
        "ArrowRight" => "→".into(),
        "ArrowUp" => "↑".into(),
        "ArrowDown" => "↓".into(),
        "Comma" => ",".into(),
        "Period" => ".".into(),
        "Slash" => "/".into(),
        "Semicolon" => ";".into(),
        "Quote" => "'".into(),
        "BracketLeft" => "[".into(),
        "BracketRight" => "]".into(),
        "Minus" => "-".into(),
        "Equal" => "=".into(),
        _ => code.strip_prefix("Key").or_else(|| code.strip_prefix("Digit")).or_else(|| code.strip_prefix("Numpad")).unwrap_or(code).into(),
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // macOS: Cmd+4 (Nick's choice; Cmd+Shift+4 stays the system's screenshot).
            hotkey: if cfg!(target_os = "macos") { "Super+4" } else { "Alt+4" }.into(),
            countdown: false,
            sound: true,
            cursor: false,
            folder: platform::videos_folder(),
            keep_area: false,
            updates: true,
            key_play: "Space".into(),
            key_previous: "ArrowLeft".into(),
            key_next: "ArrowRight".into(),
            aspect: None,
            language: String::new(),
            last_area: None,
            welcomed: String::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        #[cfg(target_os = "emscripten")]
        let text = platform::stored_settings();
        #[cfg(not(target_os = "emscripten"))]
        let text = std::fs::read_to_string(platform::settings_file()).unwrap_or_default();
        Self::parse(&text)
    }

    pub fn save(&self) {
        // The browser keeps them in the page's local storage.
        #[cfg(target_os = "emscripten")]
        return platform::store_settings(&self.to_text());
        #[allow(unreachable_code)]
        let file = platform::settings_file();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&file, self.to_text()) {
            eprintln!("settings not saved to {}: {e}", file.display());
        }
    }

    /// Unknown keys and bad values keep their defaults.
    fn parse(text: &str) -> Self {
        let mut s = Self::default();
        let flag = |v: &str, old: bool| match v {
            "true" => true,
            "false" => false,
            _ => old,
        };
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "hotkey" if !value.is_empty() => s.hotkey = value.into(),
                "countdown" => s.countdown = flag(value, s.countdown),
                "sound" => s.sound = flag(value, s.sound),
                "cursor" => s.cursor = flag(value, s.cursor),
                "folder" if !value.is_empty() => s.folder = value.into(),
                "keep_area" | "keep_bar" => s.keep_area = flag(value, s.keep_area),
                "aspect" => {
                    if let Some(r) = selection::RATIOS.iter().find(|r| selection::ratio_name(**r) == value) {
                        s.aspect = *r;
                    }
                }
                "language" => s.language = value.into(),
                "updates" => s.updates = flag(value, s.updates),
                "key_play" if !value.is_empty() => s.key_play = value.into(),
                "key_previous" if !value.is_empty() => s.key_previous = value.into(),
                "key_next" if !value.is_empty() => s.key_next = value.into(),
                "welcomed" => s.welcomed = value.into(),
                "last_area" => {
                    let n: Vec<i32> = value.split(',').filter_map(|v| v.trim().parse().ok()).collect();
                    if let [x, y, w, h] = n[..] {
                        s.last_area = Some(RectI::new(x, y, w, h));
                    }
                }
                _ => {}
            }
        }
        s
    }

    fn to_text(&self) -> String {
        format!(
            "hotkey={}\ncountdown={}\nsound={}\ncursor={}\nfolder={}\nkeep_area={}\naspect={}\nlanguage={}\nlast_area={}\nupdates={}\nkey_play={}\nkey_previous={}\nkey_next={}\nwelcomed={}\n",
            self.hotkey,
            self.countdown,
            self.sound,
            self.cursor,
            self.folder.display(),
            self.keep_area,
            selection::ratio_name(self.aspect),
            self.language,
            self.last_area.map_or(String::new(), |r| format!("{},{},{},{}", r.x, r.y, r.w, r.h)),
            self.updates,
            self.key_play,
            self.key_previous,
            self.key_next,
            self.welcomed
        )
    }
}

/// A hotkey as people say it on this system: Win for the Super key on Windows; Cmd, Option and
/// Control on macOS.
pub fn shown(text: &str) -> String {
    if cfg!(windows) {
        text.replace("Super", "Win")
    } else if cfg!(target_os = "macos") {
        // The menu's symbols in the Mac's order: ⌃⌥⇧⌘ then the key ("⌘4", "⌥⇧R").
        let parts: Vec<&str> = text.split('+').collect();
        let (mods, key) = parts.split_at(parts.len().saturating_sub(1));
        let symbol = |name: &str| match name {
            "Ctrl" => Some(('⌃', 0)),
            "Alt" => Some(('⌥', 1)),
            "Shift" => Some(('⇧', 2)),
            "Super" => Some(('⌘', 3)),
            _ => None,
        };
        let mut held: Vec<(char, i32)> = mods.iter().filter_map(|m| symbol(m)).collect();
        held.sort_by_key(|(_, order)| *order);
        held.iter().map(|(c, _)| *c).collect::<String>() + key.first().copied().unwrap_or("")
    } else {
        text.replace("Super", "Cmd")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_bad_lines_keep_defaults() {
        let s = Settings {
            hotkey: "Ctrl+Shift+R".into(),
            countdown: true,
            sound: false,
            cursor: false,
            folder: "D:\\Clips and demos".into(),
            keep_area: true,
            aspect: Some((9, 16)),
            language: "sr".into(),
            last_area: Some(RectI::new(-1920, 40, 800, 450)),
            updates: false,
            key_play: "KeyP".into(),
            key_previous: "Comma".into(),
            key_next: "Period".into(),
            welcomed: "0.1.0".into(),
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        let d = Settings::parse("sound=maybe\nnonsense\nhotkey=\n");
        assert_eq!(d, Settings::default());
    }
}
