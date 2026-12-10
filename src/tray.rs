//! The tray icon with its menu, and the recording hotkey. Both crates work on Windows and macOS
//! (the menu bar extra there). Their events come on the UI thread's message loop and go to the app
//! through `app::post`. Everything here lives on the UI thread.

use crate::app::{Event, post};
use crate::i18n::{tr, trf};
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
    /// Record, last area, cut, folder, settings, about, exit: their texts change with the language.
    items: [MenuItem; 7],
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

    // Ordered by use: record first, the last area again next to it, then cutting one, then where
    // recordings go; settings and about; exit last.
    let menu = Menu::new();
    let items = ["record", "last", "cut", "folder", "settings", "about", "exit"].map(|id| MenuItem::with_id(id, "", true, None));
    let [record, last, cut, folder, settings, about, exit] = &items;
    let _ = menu.append_items(&[
        record,
        last,
        cut,
        folder,
        &PredefinedMenuItem::separator(),
        settings,
        about,
        &PredefinedMenuItem::separator(),
        exit,
    ]);
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| match e.id.0.as_str() {
        "record" => post(Event::Record),
        "last" => post(Event::LastArea),
        "cut" => post(Event::CutVideo),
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
            items,
            icon,
        })
    });
    if let Err(e) = set_hotkey(hotkey) {
        eprintln!("{e}");
    }
    show_texts();
}

/// The menu's texts and the tooltip in the current language (at start and after a language change).
pub fn show_texts() {
    TRAY.with_borrow(|t| {
        let Some(t) = t else { return };
        let shown = t.hotkey.as_ref().map(|(_, text)| crate::settings::shown(text));
        let record = tr("Record area");
        t.items[0].set_text(shown.as_ref().map_or(record.to_string(), |key| format!("{record}\t{key}")));
        t.items[1].set_text(tr("Last area again"));
        t.items[2].set_text(tr("Cut a video…"));
        t.items[3].set_text(tr("Open recordings folder"));
        t.items[4].set_text(tr("Settings…"));
        t.items[5].set_text(tr("About DrawnRecorder"));
        t.items[6].set_text(tr("Exit"));
        if let Some(icon) = &t.icon {
            let tip = shown.map_or("DrawnRecorder".to_string(), |key| trf("DrawnRecorder: {key} records an area", &[("key", &key)]));
            let _ = icon.set_tooltip(Some(tip));
        }
    });
}

/// Registers `text` ("Ctrl+Shift+R") as the recording hotkey in place of the current one. On an
/// error (unknown keys, used by another app) the current one stays.
pub fn set_hotkey(text: &str) -> Result<(), String> {
    let hotkey = HotKey::from_str(text).map_err(|_| trf("{key} is not a key combination", &[("key", text)]))?;
    TRAY.with_borrow_mut(|t| {
        let t = t.as_mut().ok_or("no tray")?;
        if t.hotkey.as_ref().is_some_and(|(h, _)| *h == hotkey) {
            return Ok(());
        }
        let manager = t.manager.as_ref().ok_or(tr("Hotkeys are not available"))?;
        manager.register(hotkey).map_err(|_| trf("{key} is used by another app", &[("key", text)]))?;
        if let Some((old, _)) = t.hotkey.take() {
            let _ = manager.unregister(old);
        }
        t.hotkey = Some((hotkey, text.to_string()));
        Ok::<(), String>(())
    })?;
    show_texts();
    Ok(())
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
