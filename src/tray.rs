//! The tray icon with its menu, and the Alt+4 hotkey. Both crates work on Windows and macOS (the
//! menu bar extra there). Their events come on the UI thread's message loop and go to the app
//! through `app::post`.

use crate::app::{Event, post};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder};

/// Makes the tray icon and registers the hotkey; both live as long as the app.
pub fn install() {
    let hotkey_ok = GlobalHotKeyManager::new()
        .and_then(|manager| {
            manager.register(HotKey::new(Some(Modifiers::ALT), Code::Digit4))?;
            Box::leak(Box::new(manager));
            Ok(())
        })
        .map_err(|e| eprintln!("Alt+4 is not available: {e}"))
        .is_ok();
    GlobalHotKeyEvent::set_event_handler(Some(|e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed {
            post(Event::Record);
        }
    }));

    // Ordered by use: record first, then where recordings go; settings and about; exit last.
    let menu = Menu::new();
    let record = MenuItem::with_id("record", if hotkey_ok { "Record area\tAlt+4" } else { "Record area" }, true, None);
    let folder = MenuItem::with_id("folder", "Open Videos folder", true, None);
    let settings = MenuItem::with_id("settings", "Settings (coming soon)", false, None);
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
        "about" => post(Event::About),
        "exit" => post(Event::Exit),
        _ => {}
    })));

    let tooltip = if hotkey_ok {
        "DrawnRecorder: Alt+4 records an area"
    } else {
        "DrawnRecorder: Alt+4 is used by another app"
    };
    let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip(tooltip).with_icon(icon()).build();
    match tray {
        Ok(tray) => {
            Box::leak(Box::new(tray));
        }
        Err(e) => eprintln!("no tray icon: {e}"),
    }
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
