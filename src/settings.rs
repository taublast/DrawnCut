//! What the user chose in Settings, kept in a small text file (`key=value` lines) in the app's
//! data folder. Start with Windows is not in it: the system's own startup list is the truth.

use crate::platform;
use crate::selection::{self, Ratio};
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
    pub keep_bar: bool,
    /// The shape the picked area is held to; None = free.
    pub aspect: Option<Ratio>,
    /// The app's language code ("de"); empty = the system's.
    pub language: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: "Alt+4".into(),
            countdown: false,
            sound: true,
            cursor: true,
            folder: platform::videos_folder(),
            keep_bar: false,
            aspect: None,
            language: String::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let text = std::fs::read_to_string(platform::settings_file()).unwrap_or_default();
        Self::parse(&text)
    }

    pub fn save(&self) {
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
                "keep_bar" => s.keep_bar = flag(value, s.keep_bar),
                "aspect" => {
                    if let Some(r) = selection::RATIOS.iter().find(|r| selection::ratio_name(**r) == value) {
                        s.aspect = *r;
                    }
                }
                "language" => s.language = value.into(),
                _ => {}
            }
        }
        s
    }

    fn to_text(&self) -> String {
        format!(
            "hotkey={}\ncountdown={}\nsound={}\ncursor={}\nfolder={}\nkeep_bar={}\naspect={}\nlanguage={}\n",
            self.hotkey,
            self.countdown,
            self.sound,
            self.cursor,
            self.folder.display(),
            self.keep_bar,
            selection::ratio_name(self.aspect),
            self.language
        )
    }
}

/// A hotkey as people say it on this system: Win for the Super key on Windows.
pub fn shown(text: &str) -> String {
    if cfg!(windows) {
        text.replace("Super", "Win")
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
            keep_bar: true,
            aspect: Some((9, 16)),
            language: "sr".into(),
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        let d = Settings::parse("sound=maybe\nnonsense\nhotkey=\n");
        assert_eq!(d, Settings::default());
    }
}
