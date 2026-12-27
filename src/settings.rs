//! What the user chose in Settings, kept in a small text file (`key=value` lines) in the app's
//! data folder. Start with Windows is not in it: the system's own startup list is the truth.

use crate::platform;
use crate::selection::{self, Ratio, RectI};
use std::path::PathBuf;

/// How the media browser shows a folder's files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum View {
    /// Rows with columns.
    #[default]
    Details,
    /// A picture with the file's facts beside it.
    Tiles,
    /// A big picture over the name.
    Big,
}

/// What the media browser's preview shows while a sound plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SoundLook {
    /// The album's picture.
    #[default]
    Cover,
    /// The whole sound's shape, to see and press where it is.
    Wave,
    /// Bars that move with the music.
    Bars,
}

/// A column of the media browser's details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Length,
    Modified,
    Size,
    Dimensions,
    Type,
    Created,
    FrameRate,
    BitRate,
}

/// Every column with the name it has in the settings file and its width at first, points; the
/// order they stand in at first: the name, what tells two takes apart, then the rarer facts. The
/// last three are off until chosen.
pub const COLUMNS: [(Column, &str, f32); 9] = [
    (Column::Name, "name", 236.0),
    (Column::Length, "length", 74.0),
    (Column::Modified, "modified", 132.0),
    (Column::Size, "size", 82.0),
    (Column::Dimensions, "dimensions", 100.0),
    (Column::Type, "type", 70.0),
    (Column::Created, "created", 132.0),
    (Column::FrameRate, "frame_rate", 90.0),
    (Column::BitRate, "bit_rate", 90.0),
];
const SHOWN_AT_FIRST: usize = 6;
pub const COLUMN_MIN: f32 = 48.0;

/// What the media browser remembers.
#[derive(Clone, Debug, PartialEq)]
pub struct Browsing {
    pub view: View,
    /// Every column once, in its order: its width in points and whether it shows.
    pub columns: Vec<(Column, f32, bool)>,
    pub sort: Column,
    pub descending: bool,
    /// The preview's share of the window's width.
    pub preview: f32,
    /// The preview's volume, 0..1; Mute leaves it and lasts until the app closes.
    pub volume: f32,
    pub sound: SoundLook,
    /// The preview goes on with the next file at the end of one; else it plays the same one again.
    pub auto_next: bool,
    /// The folder shown last, empty = the drives; None = the recordings folder.
    pub folder: Option<PathBuf>,
}

impl Default for Browsing {
    fn default() -> Self {
        Self {
            view: View::default(),
            columns: COLUMNS.iter().enumerate().map(|(i, (c, _, width))| (*c, *width, i < SHOWN_AT_FIRST)).collect(),
            sort: Column::Name,
            descending: false,
            preview: 0.36,
            volume: 1.0,
            sound: SoundLook::default(),
            auto_next: false,
            folder: None,
        }
    }
}

fn column_name(column: Column) -> &'static str {
    COLUMNS.iter().find(|(c, ..)| *c == column).map_or("", |(_, name, _)| name)
}

fn column_named(name: &str) -> Option<Column> {
    COLUMNS.iter().find(|(_, n, _)| *n == name).map(|(c, ..)| *c)
}

impl Browsing {
    /// "name:250:1,length:74:0": a column the text lacks goes last, as it is at first.
    fn parse_columns(&mut self, text: &str) {
        let mut found: Vec<(Column, f32, bool)> = Vec::new();
        for part in text.split(',') {
            let mut fields = part.split(':');
            let (Some(column), Some(width), Some(shown)) = (fields.next().and_then(column_named), fields.next().and_then(|w| w.parse::<f32>().ok()), fields.next()) else { continue };
            if width.is_finite() && !found.iter().any(|(c, ..)| *c == column) {
                found.push((column, width.clamp(COLUMN_MIN, 2000.0), shown == "1" || column == Column::Name));
            }
        }
        if !found.is_empty() {
            found.extend(self.columns.iter().filter(|(c, ..)| !found.iter().any(|(f, ..)| f == c)).copied().collect::<Vec<_>>());
            self.columns = found;
        }
    }

    fn to_text(&self) -> String {
        let columns: Vec<String> = self.columns.iter().map(|(c, width, shown)| format!("{}:{}:{}", column_name(*c), width.round(), *shown as u8)).collect();
        format!(
            "browser_view={}\nbrowser_columns={}\nbrowser_sort={}\nbrowser_descending={}\nbrowser_preview={}\nbrowser_volume={}\nbrowser_sound={}\nbrowser_auto_next={}\nbrowser_folder={}\n",
            match self.view {
                View::Details => "details",
                View::Tiles => "tiles",
                View::Big => "big",
            },
            columns.join(","),
            column_name(self.sort),
            self.descending,
            self.preview,
            self.volume,
            match self.sound {
                SoundLook::Cover => "cover",
                SoundLook::Wave => "wave",
                SoundLook::Bars => "bars",
            },
            self.auto_next,
            // No file name has a star: the drives.
            self.folder.as_ref().map_or(String::new(), |f| if f.as_os_str().is_empty() { "*".into() } else { f.display().to_string() }),
        )
    }
}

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
    pub browsing: Browsing,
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
            browsing: Browsing::default(),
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
    pub(crate) fn parse(text: &str) -> Self {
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
                "browser_view" => {
                    s.browsing.view = match value {
                        "tiles" => View::Tiles,
                        "big" => View::Big,
                        _ => View::Details,
                    }
                }
                "browser_columns" => s.browsing.parse_columns(value),
                "browser_sort" => s.browsing.sort = column_named(value).unwrap_or(s.browsing.sort),
                "browser_descending" => s.browsing.descending = flag(value, s.browsing.descending),
                "browser_preview" => {
                    if let Ok(v) = value.parse::<f32>() {
                        s.browsing.preview = v.clamp(0.2, 0.8);
                    }
                }
                "browser_volume" => {
                    if let Ok(v) = value.parse::<f32>() {
                        // Silence is never what a new start begins with.
                        s.browsing.volume = if v > 0.0 { v.min(1.0) } else { 1.0 };
                    }
                }
                "browser_sound" => {
                    s.browsing.sound = match value {
                        "wave" => SoundLook::Wave,
                        "bars" => SoundLook::Bars,
                        _ => SoundLook::Cover,
                    }
                }
                "browser_auto_next" => s.browsing.auto_next = flag(value, s.browsing.auto_next),
                "browser_folder" => s.browsing.folder = (!value.is_empty()).then(|| if value == "*" { PathBuf::new() } else { value.into() }),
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

    pub(crate) fn to_text(&self) -> String {
        format!(
            "hotkey={}\ncountdown={}\nsound={}\ncursor={}\nfolder={}\nkeep_area={}\naspect={}\nlanguage={}\nlast_area={}\nupdates={}\nkey_play={}\nkey_previous={}\nkey_next={}\nwelcomed={}\n{}",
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
            self.welcomed,
            self.browsing.to_text()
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
            browsing: Browsing {
                view: View::Tiles,
                columns: {
                    let mut c = Browsing::default().columns;
                    c.swap(1, 3);
                    c[0].1 = 333.0;
                    c[4].2 = false;
                    c
                },
                sort: Column::Size,
                descending: true,
                preview: 0.5,
                volume: 0.25,
                sound: SoundLook::Bars,
                auto_next: true,
                folder: Some("D:\\Clips".into()),
            },
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        let d = Settings::parse("sound=maybe\nnonsense\nhotkey=\n");
        assert_eq!(d, Settings::default());
        // Columns: a lost one comes back last, the name never hides, nonsense stays out.
        let b = Settings::parse("browser_columns=size:90:1,name:10:0,size:1:1,moon:5:1\nbrowser_preview=7\n").browsing;
        assert_eq!(b.columns.len(), COLUMNS.len());
        assert_eq!(b.columns[..2], [(Column::Size, 90.0, true), (Column::Name, COLUMN_MIN, true)]);
        assert_eq!(b.preview, 0.8);
        let drives = Settings { browsing: Browsing { folder: Some(PathBuf::new()), ..Default::default() }, ..Default::default() };
        assert_eq!(Settings::parse(&drives.to_text()), drives, "the drives are a place to come back to");
    }
}
