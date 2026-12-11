//! The settings file's place, the file and folder panels, and Open at Login.

use super::{home, mtm};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSArray, NSString, NSURL};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// `~/Library/Application Support/DrawnCut/settings.txt`; tests use a file of their own, so a
/// test run never changes the user's settings.
pub fn settings_file() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("DrawnCut test").join("settings.txt");
    }
    home().join("Library/Application Support/DrawnCut/settings.txt")
}

/// The system folder panel titled `title`, opened at `start`. It does not block: the app keeps
/// drawing, and `done` gets the chosen folder, or None when the user cancelled.
pub fn pick_folder(start: &Path, title: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    pick(start, title, None, done);
}

/// The system file panel for videos, titled `title`, opened at `start`. `done` gets the chosen
/// file, or None when the user cancelled.
pub fn pick_file(start: &Path, title: &str, kind: &str, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    pick(start, title, Some(kind), done);
}

thread_local! {
    /// The panel open now: kept alive until it answers.
    static PANEL: RefCell<Option<Retained<NSOpenPanel>>> = const { RefCell::new(None) };
}

fn pick(start: &Path, title: &str, kind: Option<&str>, done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let mtm = mtm();
    if PANEL.with_borrow(|p| p.is_some()) {
        return;
    }
    let panel = NSOpenPanel::openPanel(mtm);
    let folders = kind.is_none();
    panel.setCanChooseDirectories(folders);
    panel.setCanChooseFiles(!folders);
    panel.setCanCreateDirectories(folders);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str(title)));
    panel.setTitle(Some(&NSString::from_str(title)));
    if !folders {
        let types: Vec<_> = ["mp4", "m4v", "mov", "wmv", "avi", "mkv"]
            .iter()
            .filter_map(|ext| objc2_uniform_type_identifiers::UTType::typeWithFilenameExtension(&NSString::from_str(ext)))
            .collect();
        let types = NSArray::from_retained_slice(&types);
        panel.setAllowedContentTypes(&types);
    }
    let folder = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&start.to_string_lossy()), true);
    panel.setDirectoryURL(Some(&folder));
    // An app without a Dock icon is behind the others: come forward so the panel is in front.
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    let done = RefCell::new(Some(done));
    let answer = RcBlock::new(move |response: isize| {
        let chosen = PANEL.with_borrow_mut(|p| p.take()).and_then(|panel| {
            if response != NSModalResponseOK {
                return None;
            }
            panel.URL().and_then(|url| url.path()).map(|p| PathBuf::from(p.to_string()))
        });
        if let Some(done) = done.borrow_mut().take() {
            done(chosen);
        }
    });
    PANEL.with_borrow_mut(|p| *p = Some(panel.clone()));
    panel.beginWithCompletionHandler(&answer);
    panel.makeKeyAndOrderFront(None);
}

/// Nothing to move on macOS: the app never had another name here.
pub fn move_old_name() {}

const AGENT: &str = "com.appomobi.drawncut";

/// The login item: a LaunchAgent that starts this app when the user logs in.
fn agent_file() -> PathBuf {
    home().join("Library/LaunchAgents").join(format!("{AGENT}.plist"))
}

/// This app opens at login.
pub fn starts_with_os() -> bool {
    agent_file().exists()
}

/// Adds this app to the login items, or takes it off.
pub fn set_starts_with_os(on: bool) -> Result<(), String> {
    let file = agent_file();
    if !on {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Inside an app bundle `open` starts the bundle, so the app keeps its own identity (and its
    // Screen Recording permission); a bare binary starts as it is.
    let bundle = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app"));
    let args = match bundle {
        Some(app) => vec!["/usr/bin/open".to_string(), app.display().to_string()],
        None => vec![exe.display().to_string()],
    };
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let args = args.iter().map(|a| format!("        <string>{}</string>\n", escape(a))).collect::<String>();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{AGENT}</string>
    <key>ProgramArguments</key>
    <array>
{args}    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, plist).map_err(|e| e.to_string())
}
