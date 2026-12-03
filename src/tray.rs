//! The tray icon with its menu, and the recording hotkey. Both crates work on Windows and macOS
//! (the menu bar extra there). Their events come on the UI thread's message loop and go to the app
//! through `app::post`. Everything here lives on the UI thread.

use crate::app::{Event, post};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::cell::RefCell;
use std::str::FromStr;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    manager: Option<GlobalHotKeyManager>,
    /// The hotkey registered now, with its text ("Alt+4").
    hotkey: Option<(HotKey, String)>,
    record: MenuItem,
    icon: Option<TrayIcon>,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Makes the tray icon and registers `hotkey` (as Settings holds it); both live as long as the app.
pub fn install(hotkey: &str) {
    GlobalHotKeyEvent::set_event_handler(Some(|e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed {
            post(Event::Record);
        }
    }));

    // Ordered by use: record first, then where recordings go; settings and about; exit last.
    let menu = Menu::new();
    let record = MenuItem::with_id("record", "Record area", true, None);
    let folder = MenuItem::with_id("folder", "Open recordings folder", true, None);
    let settings = MenuItem::with_id("settings", "Settings…", true, None);
    let about = MenuItem::with_id("about", "About DrawnRecorder", true, None);
    let exit = MenuItem::with_id("exit", "Exit", true, None);
    let _ = menu.append_items(&[
        &record,
        &folder,
        &PredefinedMenuItem::separator(),
        &settings,
        &about,
        &PredefinedMenuItem::separator(),
        &exit,
    ]);
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| match e.id.0.as_str() {
        "record" => post(Event::Record),
        "folder" => post(Event::OpenFolder),
        "settings" => post(Event::Settings),
        "about" => post(Event::About),
        "exit" => post(Event::Exit),
        _ => {}
    })));

    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("DrawnRecorder")
        .with_icon(icon())
        .build()
        .map_err(|e| eprintln!("no tray icon: {e}"))
        .ok();
    let manager = GlobalHotKeyManager::new().map_err(|e| eprintln!("no hotkeys: {e}")).ok();
    TRAY.with_borrow_mut(|t| {
        *t = Some(Tray {
            manager,
            hotkey: None,
            record,
            icon,
        })
    });
    if let Err(e) = set_hotkey(hotkey) {
        eprintln!("{e}");
    }
}

/// Registers `text` ("Ctrl+Shift+R") as the recording hotkey in place of the current one. On an
/// error (unknown keys, used by another app) the current one stays.
pub fn set_hotkey(text: &str) -> Result<(), String> {
    let hotkey = HotKey::from_str(text).map_err(|e| format!("{text} is not a key combination: {e}"))?;
    TRAY.with_borrow_mut(|t| {
        let t = t.as_mut().ok_or("no tray")?;
        if t.hotkey.as_ref().is_some_and(|(h, _)| *h == hotkey) {
            return Ok(());
        }
        let manager = t.manager.as_ref().ok_or("hotkeys are not available")?;
        manager.register(hotkey).map_err(|_| format!("{text} is used by another app"))?;
        if let Some((old, _)) = t.hotkey.take() {
            let _ = manager.unregister(old);
        }
        t.hotkey = Some((hotkey, text.to_string()));
        let shown = crate::settings::shown(text);
        t.record.set_text(format!("Record area\t{shown}"));
        if let Some(icon) = &t.icon {
            let _ = icon.set_tooltip(Some(format!("DrawnRecorder: {shown} records an area")));
        }
        Ok(())
    })
}

/// The hotkey text in effect, None when none could be registered.
pub fn hotkey() -> Option<String> {
    TRAY.with_borrow(|t| t.as_ref().and_then(|t| t.hotkey.as_ref().map(|(_, s)| s.clone())))
}

/// The app icon, from the exe's icon resource on Windows.
fn icon() -> Icon {
    #[cfg(windows)]
    {
        Icon::from_resource(1, Some((32, 32))).expect("icon resource 1")
    }
    #[cfg(not(windows))]
    {
        unimplemented!("macOS: Icon::from_rgba of icon.ico")
    }
}
