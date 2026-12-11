//! The tray icon with its menu, and the recording hotkey. Both crates work on Windows and macOS
//! (the menu bar extra there). Their events come on the UI thread's message loop and go to the app
//! through `app::post`. Everything here lives on the UI thread.

use crate::app::{Event, post};
use crate::i18n::{tr, trf};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::cell::RefCell;
use std::str::FromStr;
use tray_icon::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

struct Tray {
    manager: Option<GlobalHotKeyManager>,
    /// The hotkey registered now, with its text ("Alt+4").
    hotkey: Option<(HotKey, String)>,
    /// Record, last area, cut, folder, settings, about, exit: their texts change with the language.
    items: [MenuItem; 7],
    icon: Option<TrayIcon>,
    menu: Menu,
    /// "Download DrawnCut 0.2.0…" with its separator, at the top while a newer version is out.
    update: (MenuItem, PredefinedMenuItem),
    update_version: Option<String>,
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
        "update" => post(Event::GetUpdate),
        _ => {}
    })));

    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip("DrawnCut")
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
            menu,
            update: (MenuItem::with_id("update", "", true, None), PredefinedMenuItem::separator()),
            update_version: None,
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
        // macOS shows the hotkey as the menu's own key symbols (⌥4); Windows after a tab.
        #[cfg(target_os = "macos")]
        {
            t.items[0].set_text(record);
            let key = t.hotkey.as_ref().and_then(|(_, text)| text.parse::<tray_icon::menu::accelerator::Accelerator>().ok());
            let _ = t.items[0].set_accelerator(key);
        }
        #[cfg(not(target_os = "macos"))]
        t.items[0].set_text(shown.as_ref().map_or(record.to_string(), |key| format!("{record}\t{key}")));
        t.items[1].set_text(tr("Last area again"));
        t.items[2].set_text(tr("Trim video…"));
        t.items[3].set_text(tr("Open recordings folder"));
        t.items[4].set_text(tr("Settings…"));
        t.items[5].set_text(tr("About DrawnCut"));
        t.items[6].set_text(if cfg!(target_os = "macos") { tr("Quit DrawnCut") } else { tr("Exit") });
        if let Some(version) = &t.update_version {
            t.update.0.set_text(trf("Download DrawnCut {version}…", &[("version", version)]));
        }
        if let Some(icon) = &t.icon {
            let tip = shown.map_or("DrawnCut".to_string(), |key| trf("DrawnCut: {key} records an area", &[("key", &key)]));
            let _ = icon.set_tooltip(Some(tip));
        }
    });
}

/// Shows the newer version's download at the top of the menu, or takes it away (None).
pub fn show_update(version: Option<&str>) {
    TRAY.with_borrow_mut(|t| {
        let Some(t) = t else { return };
        let was = t.update_version.take();
        t.update_version = version.map(str::to_owned);
        let items: [&dyn IsMenuItem; 2] = [&t.update.0, &t.update.1];
        match (was.is_some(), version.is_some()) {
            (false, true) => {
                let _ = t.menu.prepend_items(&items);
            }
            (true, false) => {
                for item in items {
                    let _ = t.menu.remove(item);
                }
            }
            _ => {}
        }
    });
    show_texts();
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
        // The menu bar is 22 points high: the 44 pixel picture would be best, 48 is the nearest.
        let (rgba, w, h) = ico_rgba(include_bytes!("../icon.ico"), 48).expect("icon.ico");
        Icon::from_rgba(rgba, w, h).expect("icon pixels")
    }
}

/// The picture nearest `size` pixels in an .ico of PNG pictures, as RGBA (decoded by Skia).
#[cfg(not(windows))]
fn ico_rgba(ico: &[u8], size: u32) -> Option<(Vec<u8>, u32, u32)> {
    use drawnui::skia::{AlphaType, ColorType, Data, Image, ImageInfo};
    let u16_at = |i: usize| u16::from_le_bytes([ico[i], ico[i + 1]]) as usize;
    let u32_at = |i: usize| u32::from_le_bytes([ico[i], ico[i + 1], ico[i + 2], ico[i + 3]]) as usize;
    let count = u16_at(4);
    let entry = (0..count)
        .map(|i| 6 + 16 * i)
        .min_by_key(|&e| (if ico[e] == 0 { 256 } else { ico[e] as i32 } - size as i32).abs())?;
    let (len, offset) = (u32_at(entry + 8), u32_at(entry + 12));
    let image = Image::from_encoded(Data::new_copy(ico.get(offset..offset + len)?))?;
    let (w, h) = (image.width(), image.height());
    let info = ImageInfo::new((w, h), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    image.read_pixels(&info, &mut rgba, (w * 4) as usize, (0, 0), drawnui::skia::image::CachingHint::Disallow).then_some(())?;
    Some((rgba, w as u32, h as u32))
}
