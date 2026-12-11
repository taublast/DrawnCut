//! ScreenCaptureKit's parts the picker and the recorder share: the display with every window of
//! this app left out (the bar and the area's frame never show), and the picker's frozen picture.

use super::super::{Monitor, Shot};
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::CMSampleBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration};
use std::sync::mpsc::channel;
use std::time::Duration;

/// The Screen Recording permission: true when granted. The first time it is missing, macOS asks
/// (System Settings opens from its prompt); the app works once it is allowed.
pub fn allowed() -> bool {
    if CGPreflightScreenCaptureAccess() {
        return true;
    }
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !ASKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return CGRequestScreenCaptureAccess();
    }
    false
}

/// What can be captured now; waits for ScreenCaptureKit's answer.
pub fn content() -> Result<Retained<SCShareableContent>, String> {
    let (tx, rx) = channel();
    let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        let result = match unsafe { Retained::retain(content) } {
            Some(c) => Ok(c),
            None => Err(unsafe { error.as_ref() }.map_or("no shareable content".into(), |e| e.localizedDescription().to_string())),
        };
        let _ = tx.send(SendBox(result));
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "ScreenCaptureKit did not answer".to_string())?.0
}

/// Moves an Objective-C object from the completion handler's queue to the waiting thread.
pub struct SendBox<T>(pub T);
unsafe impl<T> Send for SendBox<T> {}

/// The display of `monitor` with every window of this app left out.
pub fn filter(content: &SCShareableContent, monitor: &Monitor) -> Result<(Retained<SCContentFilter>, Retained<SCDisplay>), String> {
    let displays = unsafe { content.displays() };
    let display = displays
        .iter()
        .find(|d| unsafe { d.displayID() } as isize == monitor.handle)
        .ok_or("the display is gone")?;
    let own = std::process::id() as i32;
    let apps = unsafe { content.applications() };
    let ours: Vec<_> = apps.iter().filter(|a| unsafe { a.processID() } == own).collect();
    let ours = NSArray::from_retained_slice(&ours);
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(SCContentFilter::alloc(), &display, &ours, &NSArray::new())
    };
    Ok((filter, display))
}

/// The whole monitor in its pixels, BGRA.
pub fn screenshot(monitor: &Monitor) -> Option<Shot> {
    if !allowed() {
        return None;
    }
    let content = content().map_err(|e| eprintln!("screenshot: {e}")).ok()?;
    let (filter, _) = filter(&content, monitor).map_err(|e| eprintln!("screenshot: {e}")).ok()?;
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(monitor.rect.w as usize);
        config.setHeight(monitor.rect.h as usize);
        config.setPixelFormat(kCVPixelFormatType_32BGRA);
        config.setShowsCursor(false);
    }
    let (tx, rx) = channel();
    let block = RcBlock::new(move |sample: *mut CMSampleBuffer, error: *mut NSError| {
        let shot = unsafe { sample.as_ref() }.and_then(|s| unsafe { s.image_buffer() }).map(|b| copy_bgra(&b));
        if shot.is_none() {
            eprintln!("screenshot: {}", unsafe { error.as_ref() }.map_or("no picture".into(), |e| e.localizedDescription().to_string()));
        }
        let _ = tx.send(SendBox(shot));
    });
    unsafe { SCScreenshotManager::captureSampleBufferWithFilter_configuration_completionHandler(&filter, &config, Some(&block)) };
    rx.recv_timeout(Duration::from_secs(5)).ok()?.0
}

/// A BGRA pixel buffer's pixels, rows packed.
pub fn copy_bgra(buffer: &CVPixelBuffer) -> Shot {
    unsafe {
        CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        let (w, h) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
        let stride = CVPixelBufferGetBytesPerRow(buffer);
        let base = CVPixelBufferGetBaseAddress(buffer) as *const u8;
        let mut bgra = vec![0u8; w * h * 4];
        for y in 0..h {
            std::ptr::copy_nonoverlapping(base.add(y * stride), bgra.as_mut_ptr().add(y * w * 4), w * 4);
        }
        CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        Shot { width: w as i32, height: h as i32, bgra }
    }
}
