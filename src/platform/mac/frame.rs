//! The line around the area (red while it records, gray while the bar waits for the next take):
//! a borderless, transparent window whose layer draws only its border, click-through, above the
//! other windows. Recordings leave the app's windows out (`capture`), so it never shows in the video.

use super::{mtm, to_cocoa, to_points};
use crate::selection::RectI;
use objc2::rc::Retained;
use objc2::MainThreadOnly;
use objc2_app_kit::{NSBackingStoreType, NSColor, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_core_foundation::CGFloat;
use std::cell::RefCell;

thread_local! {
    static FRAME: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

fn frame_window() -> Retained<NSWindow> {
    if let Some(w) = FRAME.with_borrow(|f| f.clone()) {
        return w;
    }
    let mtm = mtm();
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            objc2_core_foundation::CGRect::default(),
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    window.setLevel(25);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle
            | NSWindowCollectionBehavior::Stationary,
    );
    if let Some(view) = window.contentView() {
        view.setWantsLayer(true);
    }
    FRAME.with_borrow_mut(|f| *f = Some(window.clone()));
    window
}

/// Shows the ring with its outer edge at `outer` (desktop pixels), `thickness` wide, in `rgb`.
pub fn show_area_frame(outer: RectI, thickness: i32, rgb: (u8, u8, u8)) {
    let window = frame_window();
    let rect = to_points(outer);
    let scale = outer.w as f64 / rect.size.width.max(1.0);
    window.setFrame_display(to_cocoa(rect), true);
    if let Some(layer) = window.contentView().and_then(|v| v.layer()) {
        let color = NSColor::colorWithSRGBRed_green_blue_alpha(rgb.0 as CGFloat / 255.0, rgb.1 as CGFloat / 255.0, rgb.2 as CGFloat / 255.0, 1.0);
        layer.setBorderColor(Some(&color.CGColor()));
        layer.setBorderWidth(thickness as f64 / scale);
    }
    window.orderFrontRegardless();
}

pub fn hide_area_frame() {
    FRAME.with_borrow(|f| {
        if let Some(w) = f {
            w.orderOut(None);
        }
    });
}
