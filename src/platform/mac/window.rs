//! The app's one window, switched between the picker, the recording bar and the Settings and
//! About panels (these get a native title bar to move them by) and the cutter.
//!
//! DrawnUI's desktop host opens a normal window; this module makes it a borderless window that
//! floats over the others, on every Space, never in the Dock or the app switcher. While idle it
//! stays on screen, fully transparent and click-through: a window ordered out draws no frames on
//! macOS, and the app's events run before a frame. A show places it at once, still transparent,
//! and makes it opaque once a frame at its new size is drawn, so the picker never flashes the
//! previous content. Recordings leave the app's windows out (`capture`).

use super::super::WindowMode;
use super::{mtm, to_cocoa, to_points};
use crate::selection::RectI;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameDarkAqua, NSApplication, NSApplicationActivationPolicy, NSApplicationDidResignActiveNotification, NSCursor, NSWindow,
    NSAppearanceCustomization, NSWindowButton, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

const LEVEL_NORMAL: isize = 0;
const LEVEL_FLOATING: isize = 3;
/// Over the menu bar (24) and the Dock (20).
const LEVEL_STATUS: isize = 25;
const LEVEL_PICKER: isize = 1000;

static TITLE: OnceLock<String> = OnceLock::new();
static ON_PANEL_LOST: OnceLock<fn()> = OnceLock::new();
static ON_CLOSE: OnceLock<fn()> = OnceLock::new();

thread_local! {
    static MAIN: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
    static STYLED: Cell<bool> = const { Cell::new(false) };
    /// A show waiting for its frame: its mode and the content size it needs (pixels).
    static PENDING: Cell<Option<(WindowMode, (i32, i32), (f64, f64))>> = const { Cell::new(None) };
    static MODE: Cell<Option<WindowMode>> = const { Cell::new(None) };
    /// Bumps with every show and park, so a late fallback never shows an older one.
    static ROUND: Cell<u32> = const { Cell::new(0) };
    /// The app that had the keyboard when the bar showed: it gets it back after a click on the bar.
    static BAR_OWNER: Cell<i32> = const { Cell::new(0) };
    /// The share menu is up: it keeps the keyboard, the bar does not give it back meanwhile.
    static SHARING: Cell<bool> = const { Cell::new(false) };
    static CLOSER: RefCell<Option<Retained<Closer>>> = const { RefCell::new(None) };
    static OBSERVER: RefCell<Option<Retained<objc2::runtime::ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>>> = const { RefCell::new(None) };
}

define_class!(
    /// The target of the title bar's close button: asks the app instead of closing the window.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "DrawnCutCloser"]
    struct Closer;

    impl Closer {
        #[unsafe(method(closeAsked:))]
        fn close_asked(&self, _sender: Option<&AnyObject>) {
            if let Some(f) = ON_CLOSE.get() {
                f();
            }
        }
    }
);

impl Closer {
    fn new() -> Retained<Self> {
        let this = Self::alloc(mtm()).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// `f` runs when a panel loses the keyboard to another app (not to a panel of its own).
pub fn on_panel_lost(f: fn()) {
    let _ = ON_PANEL_LOST.set(f);
    if OBSERVER.with_borrow(|o| o.is_some()) {
        return;
    }
    let center = NSNotificationCenter::defaultCenter();
    let block = block2::RcBlock::new(|_n: std::ptr::NonNull<NSNotification>| {
        if MODE.get().is_some_and(|m| matches!(m, WindowMode::Panel(_))) {
            if let Some(f) = ON_PANEL_LOST.get() {
                f();
            }
        }
    });
    let observer = unsafe { center.addObserverForName_object_queue_usingBlock(Some(NSApplicationDidResignActiveNotification), None, None, &block) };
    OBSERVER.with_borrow_mut(|o| *o = Some(observer));
    let _ = main_window();
}

/// `f` runs on the title bar's close button, in place of closing the app.
pub fn on_close_asked(f: fn()) {
    let _ = ON_CLOSE.set(f);
    let _ = main_window();
}

/// Call before `drawnui::run`: the window with this title becomes the app's window. It opens
/// without taking the keyboard from the app in use.
pub fn install_create_hook(title: &str) {
    let _ = TITLE.set(title.to_string());
    // In the app bundle the assets are in Contents/Resources (code only beside the binary, or the
    // signature breaks): drawnui reads them from the working folder after the binary's own.
    if let Some(resources) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.join("Resources")))
        && resources.join("assets").is_dir()
    {
        let _ = std::env::set_current_dir(resources);
    }
    // drawnui's host reads it when it opens the window.
    unsafe { std::env::set_var("DRAWNUI_NO_ACTIVATE", "1") };
}

pub(super) fn main_window() -> Option<Retained<NSWindow>> {
    if let Some(w) = MAIN.with_borrow(|m| m.clone()) {
        return Some(w);
    }
    let title = NSString::from_str(TITLE.get()?);
    let app = NSApplication::sharedApplication(mtm());
    let found = app.windows().iter().find(|w| w.title().isEqualToString(&title))?;
    MAIN.with_borrow_mut(|m| *m = Some(found.clone()));
    first_style(&found);
    Some(found)
}

/// The window's class from now on: a panel (only a panel can take clicks without activating the
/// app, which the bar needs), that still takes the keyboard when borderless (the picker), as
/// winit's own window class does. NSPanel adds no storage to NSWindow, so the class can change
/// under the live window.
fn panel_class() -> &'static AnyClass {
    static CLASS: OnceLock<&'static AnyClass> = OnceLock::new();
    CLASS.get_or_init(|| {
        extern "C-unwind" fn yes(_this: &AnyObject, _cmd: Sel) -> Bool {
            Bool::YES
        }
        let mut builder = ClassBuilder::new(c"DrawnCutPanel", objc2_app_kit::NSPanel::class()).expect("DrawnCutPanel is new");
        unsafe {
            builder.add_method(sel!(canBecomeKeyWindow), yes as extern "C-unwind" fn(_, _) -> _);
            builder.add_method(sel!(canBecomeMainWindow), yes as extern "C-unwind" fn(_, _) -> _);
        }
        builder.register()
    })
}

/// Borderless, transparent until a mode shows it, on every Space, out of the window cycle; a
/// panel from now on (`panel_class`).
fn first_style(window: &NSWindow) {
    // Borderless first: the title bar's views observe the window (KVO) under its class, and go
    // with the title bar, before the class changes.
    window.setStyleMask(NSWindowStyleMask::Borderless);
    let class = panel_class();
    if window.class().instance_size() == class.instance_size() {
        unsafe { AnyObject::set_class(window, class) };
        // A panel hides when its app goes to the background by default.
        window.setHidesOnDeactivate(false);
    }
    window.setAlphaValue(0.0);
    window.setIgnoresMouseEvents(true);
    window.setHasShadow(false);
    window.setLevel(LEVEL_STATUS);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle,
    );
    unsafe { window.setReleasedWhenClosed(false) };
    let closer = Closer::new();
    CLOSER.with_borrow_mut(|c| *c = Some(closer));
}

/// The trim window's size grip: none on macOS (its windows resize from every edge), so nothing
/// calls this; here for the same names as Windows.
#[allow(dead_code)]
pub fn start_resize() {}

/// The window's title (a panel's, after a language change).
pub fn set_title(title: &str) {
    if let Some(w) = main_window() {
        w.setTitle(&NSString::from_str(title));
    }
}

/// Shows the window with its content over `rect` (desktop pixels) in `mode`, once a frame at that
/// size is drawn. A panel's title bar goes above `rect`.
pub fn show_window(rect: RectI, mode: WindowMode) {
    let Some(window) = main_window() else { return };
    let mtm = mtm();
    let content = to_points(rect);
    let titled = mode.title().is_some();
    let mut mask = if titled { NSWindowStyleMask::Titled | NSWindowStyleMask::Closable } else { NSWindowStyleMask::Borderless };
    // The bar takes clicks without taking the app being recorded out of the front.
    if mode == WindowMode::Bar {
        mask |= NSWindowStyleMask::NonactivatingPanel;
    }
    if matches!(mode, WindowMode::Window(_)) {
        mask |= NSWindowStyleMask::Resizable | NSWindowStyleMask::Miniaturizable;
    }
    let was_hidden = window.alphaValue() == 0.0;
    window.setStyleMask(mask);
    window.setTitle(&NSString::from_str(mode.title().unwrap_or(TITLE.get().map_or("", |t| t.as_str()))));
    window.setHasShadow(mode != WindowMode::Picker);
    let appearance = titled.then(|| NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua })).flatten();
    window.setAppearance(appearance.as_deref());
    if titled {
        // The close button asks the app (Settings and About close, the cutter closes).
        if let Some(button) = window.standardWindowButton(NSWindowButton::CloseButton) {
            CLOSER.with_borrow(|c| unsafe {
                button.setTarget(c.as_deref().map(|c| c as &AnyObject));
                button.setAction(Some(sel!(closeAsked:)));
            });
        }
        // A panel has only the close button, as on Windows; the cutter also minimizes and zooms.
        let panel = matches!(mode, WindowMode::Panel(_));
        for kind in [NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            if let Some(button) = window.standardWindowButton(kind) {
                button.setHidden(panel);
            }
        }
    }
    let (level, behavior) = match mode {
        WindowMode::Picker => (LEVEL_PICKER, NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle),
        WindowMode::Bar => (LEVEL_STATUS, NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle),
        WindowMode::Panel(_) => (LEVEL_FLOATING, NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::FullScreenAuxiliary | NSWindowCollectionBehavior::IgnoresCycle),
        WindowMode::Window(_) => (LEVEL_NORMAL, NSWindowCollectionBehavior::MoveToActiveSpace | NSWindowCollectionBehavior::FullScreenAuxiliary),
    };
    window.setLevel(level);
    window.setCollectionBehavior(behavior);
    dock_icon(titled);
    let frame = window.frameRectForContentRect(to_cocoa(content));
    // A titled window: the title bar above the content, as on Windows.
    window.setFrame_display(frame, true);
    if matches!(mode, WindowMode::Window(_)) {
        window.setContentMinSize(CGSize::new(content.size.width * 2.0 / 3.0, content.size.height * 2.0 / 3.0));
    } else {
        window.setContentMinSize(CGSize::new(1.0, 1.0));
    }
    if mode == WindowMode::Bar {
        BAR_OWNER.set(super::foreground() as i32);
    }
    MODE.set(Some(mode));
    let round = ROUND.get() + 1;
    ROUND.set(round);
    if was_hidden {
        // Transparent but on screen: it draws, and shows once the frame at this size is there.
        window.setAlphaValue(0.0);
        window.orderFrontRegardless();
        PENDING.set(Some((mode, (rect.w, rect.h), (content.size.width, content.size.height))));
        // Frames never came (a covered Space): show it anyway.
        let _ = mtm;
        dispatch2::DispatchQueue::main().after(dispatch2::DispatchTime::NOW.time(250_000_000), move || {
            if ROUND.get() == round && PENDING.take().is_some() {
                place(mode);
            }
        }).ok();
    } else {
        PENDING.set(None);
        place(mode);
    }
}

/// A Dock icon (and Cmd+Tab) while Settings, About or the cutter is up, so a window gone under
/// others is found again; the menu bar icon alone otherwise.
fn dock_icon(on: bool) {
    let app = NSApplication::sharedApplication(mtm());
    let policy = if on { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
    if app.activationPolicy() != policy {
        app.setActivationPolicy(policy);
    }
}

/// The window up now (a card over the cutter) comes in front of the others with the keyboard.
pub fn bring_to_front() {
    if let Some(mode) = MODE.get() {
        place(mode);
    }
}

/// Opaque, in front; every mode but the bar takes the keyboard.
fn place(mode: WindowMode) {
    let Some(window) = main_window() else { return };
    window.setAlphaValue(1.0);
    window.setIgnoresMouseEvents(false);
    if mode == WindowMode::Bar {
        window.orderFrontRegardless();
        return;
    }
    let app = NSApplication::sharedApplication(mtm());
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    // A style change rebuilds the frame and drops the first responder: the keys go to drawnui's view.
    if let Some(view) = window.contentView() {
        window.makeFirstResponder(Some(&view));
    }
    if mode == WindowMode::Picker {
        NSCursor::crosshairCursor().set();
    }
}

/// Transparent and click-through; the window keeps its size and draws nothing new until asked.
pub fn park_window() {
    let Some(window) = main_window() else { return };
    let had_keyboard = MODE.get().is_some_and(|m| m.title().is_some()) && window.isKeyWindow();
    PENDING.set(None);
    MODE.set(None);
    SHARING.set(false);
    ROUND.set(ROUND.get() + 1);
    window.setAlphaValue(0.0);
    window.setIgnoresMouseEvents(true);
    window.setStyleMask(NSWindowStyleMask::Borderless);
    window.setHasShadow(false);
    window.setLevel(LEVEL_STATUS);
    window.orderFrontRegardless();
    dock_icon(false);
    // A closed panel gives the keyboard back to the app in use before, as a closed window does.
    if had_keyboard {
        let app = NSApplication::sharedApplication(mtm());
        app.hide(None);
        app.unhideWithoutActivation();
    }
}

/// While a frame is drawn: the first one finishes the styling; a pending show becomes visible once
/// a frame is drawn at its size (`drawn` = that frame's size).
pub fn after_frame(drawn: (i32, i32)) {
    let Some(_window) = main_window() else { return };
    if !STYLED.replace(true) {
        // A bare binary (no bundle with LSUIElement): no Dock icon, no menu bar of its own.
        NSApplication::sharedApplication(mtm()).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        if MODE.get().is_none() {
            park_window();
        }
    }
    if let Some((mode, pixels, points)) = PENDING.get() {
        let near = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1;
        if near(drawn, pixels) || near(drawn, (points.0.round() as i32, points.1.round() as i32)) {
            PENDING.set(None);
            place(mode);
        }
    }
    match MODE.get() {
        Some(WindowMode::Picker) => NSCursor::crosshairCursor().set(),
        // A click on the bar made this app active: the keyboard goes back to the app recorded.
        Some(WindowMode::Bar) => bar_gives_keys_back(),
        _ => {}
    }
}

/// The share menu opened (true) or closed.
pub(super) fn set_sharing(on: bool) {
    SHARING.set(on);
}

/// On the bar, this app active (a click, the share menu): the keyboard goes back to the app recorded.
pub(super) fn bar_gives_keys_back() {
    if MODE.get() == Some(WindowMode::Bar) && !SHARING.get() && NSApplication::sharedApplication(mtm()).isActive() {
        let owner = BAR_OWNER.get();
        if owner != 0 {
            super::set_foreground(owner as isize);
        }
    }
}

#[allow(dead_code)]
fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

/// Moves the window with the mouse from a press on its own drag area (the bar's grip), the way
/// a title bar does.
pub fn drag_window() {
    MAIN.with_borrow(|window| {
        let Some(window) = window else { return };
        if let Some(event) = NSApplication::sharedApplication(mtm()).currentEvent() {
            window.performWindowDragWithEvent(&event);
        }
    });
}
