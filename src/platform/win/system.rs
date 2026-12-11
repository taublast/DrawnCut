//! The settings file's place, the folder picker and Start with Windows.

use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::UI::Shell::{
    Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, w};

/// `%APPDATA%\DrawnCut\settings.txt`.
pub fn settings_file() -> PathBuf {
    // Tests save settings too: never over the user's own.
    #[cfg(test)]
    return std::env::temp_dir().join("drawncut-tests").join("settings.txt");
    #[allow(unreachable_code)]
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default())
        .join("DrawnCut")
        .join("settings.txt")
}

/// The system folder picker titled `title`, opened at `start`, on its own thread so the app keeps
/// drawing. `done` gets the chosen folder, or None when the user cancelled.
pub fn pick_folder(start: &Path, title: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    pick(start, title, None, done);
}

/// The system file picker for videos, titled `title`, opened at `start`; `kind` names the filter
/// ("Videos"). `done` gets the chosen file, or None when the user cancelled.
pub fn pick_file(start: &Path, title: &str, kind: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    pick(start, title, Some(kind.to_string()), done);
}

/// `kind`: None picks a folder, else a video file under that filter name.
fn pick(start: &Path, title: &str, kind: Option<String>, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let start = start.to_path_buf();
    let title = HSTRING::from(title);
    let owner = super::window::main_window().filter(|&h| super::window::on_screen(h)).map(|h| h.0 as isize);
    let _ = std::thread::Builder::new().name("file picker".into()).spawn(move || {
        let chosen = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let chosen = (|| -> windows::core::Result<PathBuf> {
                let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                match &kind {
                    None => dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?,
                    Some(kind) => {
                        dialog.SetOptions(dialog.GetOptions()? | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
                        let (name, spec) = (HSTRING::from(kind.as_str()), w!("*.mp4;*.m4v;*.mov;*.wmv;*.avi;*.mkv"));
                        dialog.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: windows::core::PCWSTR(name.as_ptr()), pszSpec: spec }])?;
                    }
                }
                dialog.SetTitle(&title)?;
                if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_path()), None) {
                    let _ = dialog.SetFolder(&folder);
                }
                dialog.Show(owner.map(|h| windows::Win32::Foundation::HWND(h as _)))?;
                let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let text = path.to_string()?;
                windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as _));
                Ok(PathBuf::from(text))
            })()
            .ok();
            CoUninitialize();
            chosen
        };
        done(chosen);
    });
}

/// The app was called DrawnRecorder before: its settings move to DrawnCut's folder once, and a
/// startup entry under the old name becomes one under the new name, pointing at this exe.
pub fn move_old_name() {
    let appdata = PathBuf::from(std::env::var("APPDATA").unwrap_or_default());
    let (old, new) = (appdata.join("DrawnRecorder").join("settings.txt"), settings_file());
    if !new.exists() && old.exists() {
        if let Some(dir) = new.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::copy(&old, &new);
    }
    const OLD_RUN_NAME: windows::core::PCWSTR = w!("DrawnRecorder");
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, OLD_RUN_NAME, RRF_RT_REG_SZ, None, None, None).is_ok() {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, OLD_RUN_NAME);
            let _ = set_starts_with_os(true);
        }
    }
}

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_NAME: windows::core::PCWSTR = w!("DrawnCut");

/// This exe is in the user's startup list.
pub fn starts_with_os() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None).is_ok() }
}

/// Adds this exe to the user's startup list, or takes it off.
pub fn set_starts_with_os(on: bool) -> Result<(), String> {
    unsafe {
        let result = if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let value: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_NAME,
                REG_SZ.0,
                Some(value.as_ptr() as _),
                (value.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME)
        };
        result.ok().map_err(|e| e.message().to_string())
    }
}
