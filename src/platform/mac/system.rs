//! The settings file's place, the file and folder panels, the share menu, and Open at Login.

use super::{home, mtm};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSModalResponseOK, NSOpenPanel, NSSharingService, NSSharingServicePicker, NSSharingServicePickerDelegate};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSRectEdge, NSString, NSURL};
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

/// macOS shares files from any app: AirDrop, Mail, Messages and the rest of the share menu.
pub fn can_share() -> bool {
    true
}

/// The share menu for `path` under the mouse, which is on the Share button just pressed; at the
/// window's middle when the mouse is outside it (the button pressed from the keyboard).
pub fn share(path: &Path) {
    let Some(window) = super::window::main_window() else { return };
    let Some(view) = window.contentView() else { return };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let items = NSArray::from_retained_slice(&[url]);
    // SAFETY: an NSArray of NSURL is an NSArray of objects.
    let items: Retained<NSArray> = unsafe { Retained::cast_unchecked(items) };
    let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &items) };
    let bounds = view.bounds();
    let mouse = view.convertPoint_fromView(window.mouseLocationOutsideOfEventStream(), None);
    let inside = mouse.x >= 0.0 && mouse.y >= 0.0 && mouse.x <= bounds.size.width && mouse.y <= bounds.size.height;
    let at = if inside { mouse } else { CGPoint::new(bounds.size.width / 2.0, bounds.size.height / 2.0) };
    let rect = CGRect::new(CGPoint::new(at.x - 1.0, at.y - 1.0), CGSize::new(2.0, 2.0));
    let delegate = ShareDone::new();
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    SHARING.with_borrow_mut(|p| *p = Some((picker.clone(), delegate)));
    super::window::set_sharing(true);
    picker.showRelativeToRect_ofView_preferredEdge(rect, &view, NSRectEdge::MinY);
}

define_class!(
    /// The share menu's delegate: a menu dismissed from the bar gives the keyboard back to the
    /// app recorded (a chosen service keeps it: AirDrop's window is this app's).
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DrawnCutShareDone"]
    struct ShareDone;

    unsafe impl NSObjectProtocol for ShareDone {}

    unsafe impl NSSharingServicePickerDelegate for ShareDone {
        #[unsafe(method(sharingServicePicker:didChooseSharingService:))]
        fn chose(&self, _picker: &NSSharingServicePicker, service: Option<&NSSharingService>) {
            super::window::set_sharing(false);
            if service.is_none() {
                // Once the menu is gone: while it closes, macOS keeps this app in front.
                let later = dispatch2::DispatchTime::NOW.time(150_000_000);
                let _ = dispatch2::DispatchQueue::main().after(later, super::window::bar_gives_keys_back);
            }
        }
    }
);

impl ShareDone {
    fn new() -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

thread_local! {
    /// The share menu shown last: kept alive while it is up.
    static SHARING: RefCell<Option<(Retained<NSSharingServicePicker>, Retained<ShareDone>)>> = const { RefCell::new(None) };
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
