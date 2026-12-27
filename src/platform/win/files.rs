//! What the media browser asks Windows: the drives, a media file's length and size, its picture
//! from Explorer's own thumbnail cache, dates as this Windows writes them, Explorer's name order.

use super::video::Frame;
use std::cmp::Ordering;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::Win32::Foundation::{PROPERTYKEY, SIZE, SYSTEMTIME};
use windows::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::*;
use windows::Win32::Storage::FileSystem::{GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY, StrCmpLogicalW};
use windows::core::{HSTRING, PCWSTR};

/// What a media file says about itself; 0 = unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meta {
    /// 100 ns units.
    pub duration: i64,
    pub width: u32,
    pub height: u32,
    /// Frames per second.
    pub fps: f32,
    /// Bits per second.
    pub bitrate: u32,
}

/// Runs `f` with the shell ready on this thread: around `meta` and `thumbnail`.
pub fn with_shell<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = f();
        CoUninitialize();
        out
    }
}

pub fn meta(path: &Path) -> Meta {
    let mut m = Meta::default();
    unsafe {
        let Ok(store) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(&HSTRING::from(path), None, GPS_DEFAULT) else { return m };
        let number = |key: PROPERTYKEY| -> u64 {
            store.GetValue(&key).ok().map_or(0, |v| u64::try_from(&v).or_else(|_| u32::try_from(&v).map(u64::from)).unwrap_or(0))
        };
        m.duration = number(PKEY_Media_Duration) as i64;
        m.width = number(PKEY_Video_FrameWidth) as u32;
        m.height = number(PKEY_Video_FrameHeight) as u32;
        // A phone's upright video is stored lying down with a turn.
        if matches!(number(PKEY_Video_Orientation), 90 | 270) {
            (m.width, m.height) = (m.height, m.width);
        }
        m.fps = number(PKEY_Video_FrameRate) as f32 / 1000.0;
        m.bitrate = match number(PKEY_Video_TotalBitrate) {
            0 => number(PKEY_Audio_EncodingBitrate) as u32,
            total => total as u32,
        };
    }
    m
}

/// The file's picture (a video's frame, an audio file's cover) at most `size` pixels wide and
/// high, as Explorer shows it; None when it has none.
pub fn thumbnail(path: &Path, size: i32) -> Option<Frame> {
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let bitmap = factory.GetImage(SIZE { cx: size, cy: size }, SIIGBF_THUMBNAILONLY).ok()?;
        let frame = pixels(bitmap);
        let _ = DeleteObject(bitmap.into());
        frame
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<Frame> {
    unsafe {
        let mut b = BITMAP::default();
        if GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _)) == 0 || b.bmWidth <= 0 || b.bmHeight == 0 {
            return None;
        }
        let (width, height) = (b.bmWidth, b.bmHeight.abs());
        let mut info = BITMAPINFO {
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
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let screen = GetDC(None);
        let rows = GetDIBits(screen, bitmap, 0, height as u32, Some(bgra.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, screen);
        (rows > 0).then_some(Frame { width, height, bgra, time: 0 })
    }
}

/// The drives with their names: "Windows (C:)".
pub fn drives() -> Vec<(PathBuf, String)> {
    let present = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| present & (1 << i) != 0)
        .map(|i| {
            let letter = (b'A' + i) as char;
            let root = format!("{letter}:\\");
            let mut label = [0u16; 64];
            let named = unsafe { GetVolumeInformationW(&HSTRING::from(root.as_str()), Some(&mut label), None, None, None, None) }.is_ok();
            let end = label.iter().position(|c| *c == 0).unwrap_or(0);
            let label = if named { String::from_utf16_lossy(&label[..end]) } else { String::new() };
            (PathBuf::from(&root), if label.is_empty() { format!("{letter}:") } else { format!("{label} ({letter}:)") })
        })
        .collect()
}

/// Hidden and system files stay out of the browser, as in Explorer.
pub fn hidden(m: &std::fs::Metadata) -> bool {
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    m.file_attributes() & (HIDDEN | SYSTEM) != 0
}

/// Date and time in the user's own format: "27.12.2026 14:05".
pub fn date_text(time: SystemTime) -> String {
    let Ok(since) = time.duration_since(SystemTime::UNIX_EPOCH) else { return String::new() };
    // 100 ns units from 1601.
    let ticks = since.as_nanos() as u64 / 100 + 116_444_736_000_000_000;
    let file = windows::Win32::Foundation::FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let text = |buffer: &[u16], n: i32| String::from_utf16_lossy(&buffer[..(n.max(1) - 1) as usize]);
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return String::new();
        }
        let (mut date, mut clock) = ([0u16; 64], [0u16; 64]);
        let d = GetDateFormatEx(PCWSTR::null(), DATE_SHORTDATE, Some(&local), PCWSTR::null(), Some(&mut date), PCWSTR::null());
        let c = GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&local), PCWSTR::null(), Some(&mut clock));
        format!("{} {}", text(&date, d), text(&clock, c))
    }
}

/// Explorer's order: "clip 2" before "clip 10", capitals ignored.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    unsafe { StrCmpLogicalW(&HSTRING::from(a), &HSTRING::from(b)) }.cmp(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_as_in_explorer() {
        let mut names = vec!["clip 10", "Clip 2", "clip 1"];
        names.sort_by(|a, b| compare_names(a, b));
        assert_eq!(names, ["clip 1", "Clip 2", "clip 10"]);
    }

    #[test]
    fn dates_and_drives_read() {
        assert!(date_text(SystemTime::now()).len() > 8);
        assert!(drives().iter().any(|(root, _)| root.exists()));
    }
}
