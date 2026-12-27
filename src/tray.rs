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

    let builder = TrayIconBuilder::new().with_menu(Box::new(menu.clone())).with_tooltip("DrawnCut");
    // macOS tints a template picture for the menu bar (white on a dark bar), as its own icons.
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon());
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon());
    let icon = builder
        .build()
        .map_err(|e| eprintln!("no tray icon: {e}"))
        .ok();
    // The square slot of the menu bar's own icons and most others (24 points here); the
    // variable length gives an 18 point picture 34 and sets ours apart.
    #[cfg(target_os = "macos")]
    if let Some(item) = icon.as_ref().and_then(|i| i.ns_status_item()) {
        item.setLength(objc2_app_kit::NSSquareStatusItemLength);
    }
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
        #[cfg(windows)]
        t.items[3].set_text(tr("Browse media…"));
        #[cfg(not(windows))]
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
/// "Last area again" works only once an area was recorded.
pub fn set_last_area(on: bool) {
    LAST.set(on);
    apply_enabled();
}

thread_local! {
    static LAST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While an area is picked or a take records or saves, the items that would open another window
/// are off: only Record (cancel, stop), the folder and Exit act then.
pub fn set_busy(busy: bool) {
    if BUSY.replace(busy) != busy {
        apply_enabled();
    }
}

fn apply_enabled() {
    let (last, busy) = (LAST.get(), BUSY.get());
    TRAY.with_borrow(|t| {
        if let Some(t) = t {
            t.items[1].set_enabled(last && !busy);
            // The folder is the media browser on Windows: it takes the window too.
            #[cfg(windows)]
            t.items[3].set_enabled(!busy);
            for i in [2, 4, 5] {
                t.items[i].set_enabled(!busy);
            }
        }
    });
}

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
    #[cfg(target_os = "macos")]
    {
        // 18 points at 2x, like the system's own menu bar glyphs.
        let (rgba, size) = menu_bar_glyph(36);
        Icon::from_rgba_with_scale(rgba, size, size, 2.0).expect("icon pixels")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let (rgba, w, h) = ico_rgba(include_bytes!("../icon.ico"), 48).expect("icon.ico");
        Icon::from_rgba(rgba, w, h).expect("icon pixels")
    }
}

/// The DrawnCut mark without its tile, black on transparent, `size` pixels square and filling
/// it: an open ring, a dot and a cut stroke (the menu bar glyph, drawn here; 44..212 of 256).
#[cfg(target_os = "macos")]
fn menu_bar_glyph(size: u32) -> (Vec<u8>, u32) {
    use drawnui::skia::{AlphaType, ColorType, ImageInfo, Paint, PaintCap, PaintStyle, PathBuilder, Rect, surfaces};
    let info = ImageInfo::new((size as i32, size as i32), ColorType::RGBA8888, AlphaType::Premul, None);
    let mut surface = surfaces::raster(&info, None, None).expect("glyph surface");
    let canvas = surface.canvas();
    let k = size as f32 / 168.0;
    canvas.scale((k, k));
    canvas.translate((-44.0, -44.0));
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(drawnui::skia::Color::BLACK);
    // Three quarters of a circle, from the top round the left to the right.
    paint.set_style(PaintStyle::Stroke).set_stroke_width(16.0).set_stroke_cap(PaintCap::Round);
    let mut ring = PathBuilder::new();
    ring.add_arc(Rect::from_ltrb(52.0, 52.0, 204.0, 204.0), -90.0, -270.0);
    canvas.draw_path(&ring.detach(), &paint);
    paint.set_stroke_width(18.0);
    canvas.draw_line((150.0, 58.0), (196.0, 104.0), &paint);
    paint.set_style(PaintStyle::Fill);
    canvas.draw_circle((128.0, 128.0), 50.0, &paint);
    let out = ImageInfo::new((size as i32, size as i32), ColorType::RGBA8888, AlphaType::Unpremul, None);
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    assert!(surface.read_pixels(&out, &mut rgba, (size * 4) as usize, (0, 0)), "glyph pixels");
    (rgba, size)
}

/// The picture nearest `size` pixels in an .ico of PNG pictures, as RGBA (decoded by Skia).
#[cfg(not(any(windows, target_os = "macos")))]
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
