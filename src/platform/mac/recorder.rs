//! Recording on macOS:
//!
//! ScreenCaptureKit captures the area of the display (in its pixels, the cursor if asked, what the
//! speakers play) as NV12 pixel buffers; AVAssetWriter's H.264 encoder (VideoToolbox, the media
//! engine) reads them directly. No frame is copied by the CPU. The app's own windows (the bar,
//! the area's frame) are left out of the capture.
//!
//! The video is a constant 60 fps, as on Windows: every frame is stamped by its capture time on
//! the 1/60 s grid, a tick with no new frame repeats the last picture (ScreenCaptureKit sends
//! frames only when the screen changes), a second frame in the same tick only replaces what that
//! tick shows. Sound is stamped on the same clock (the host clock of both).

use super::super::{Monitor, RecordOptions};
use super::av::{self, Writer};
use super::capture::{self, SendBox};
use crate::selection::RectI;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_media::{CMClock, CMSampleBuffer, CMSampleTimingInfo, CMTime};
use objc2_core_video::{CVPixelBuffer, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FPS: i64 = 60;
const RATE: u32 = 48_000;
const CHANNELS: u32 = 2;

/// Now on the host clock (the clock of capture and sound timestamps), seconds.
fn host_now() -> f64 {
    unsafe { CMClock::host_time_clock().time().seconds() }
}

/// A recording in progress. `stop` ends it and writes the file; `cancel` ends it and deletes it.
/// `done` is called once, from the recording's thread, with the file or what went wrong. Started
/// `armed`, it gets capture and the encoder ready and waits for `go` to take the first frame.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    clock: Arc<Clock>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The recording's start. Capture begins with the first frame after `go` (its time is the origin
/// of every timestamp); an armed recording holds the newest frame meanwhile, and `go` starts the
/// clock at once from it, so a still screen starts too.
#[derive(Default)]
struct Clock {
    go: AtomicBool,
    /// A frame is held for an armed start.
    held: AtomicBool,
    /// Host clock, seconds.
    origin: Mutex<Option<f64>>,
    started: Mutex<Option<Instant>>,
}

impl Clock {
    fn go(&self) {
        self.go.store(true, Relaxed);
        if self.held.load(Relaxed) {
            self.begin(host_now());
        }
    }

    fn begin(&self, at: f64) {
        let mut origin = self.origin.lock().unwrap();
        if origin.is_none() {
            *origin = Some(at);
            *self.started.lock().unwrap() = Some(Instant::now());
        }
    }

    fn origin(&self) -> Option<f64> {
        *self.origin.lock().unwrap()
    }
}

impl Recorder {
    pub fn start(
        monitor: &Monitor,
        area: RectI,
        options: RecordOptions,
        armed: bool,
        path: PathBuf,
        done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) -> Recorder {
        let (stop, cancel) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let clock = Arc::new(Clock::default());
        let (s, c, k, monitor) = (stop.clone(), cancel.clone(), clock.clone(), *monitor);
        let thread = std::thread::Builder::new()
            .name("recording".into())
            .spawn(move || {
                if !armed {
                    k.go.store(true, Relaxed);
                }
                let result = match super::av::catching(|| record(&monitor, area, options, &k, &path, &s)) {
                    Ok(()) if c.load(Relaxed) => Err("cancelled".to_string()),
                    Ok(()) => Ok(path.clone()),
                    Err(e) => Err(e),
                };
                if result.is_err() {
                    let _ = std::fs::remove_file(&path);
                }
                done(result);
            })
            .expect("no thread");
        Recorder {
            stop,
            cancel,
            clock,
            thread: Some(thread),
        }
    }

    pub fn elapsed(&self) -> Duration {
        self.clock.started.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default()
    }

    /// An armed recording captures from now on.
    pub fn go(&self) {
        self.clock.go();
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
        self.stop.store(true, Relaxed);
    }

    /// Stops and waits until the file is written (app exit).
    pub fn finish(mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// In the background, asks ScreenCaptureKit for the displays once: the first ask of an app run
    /// is the slow one. Never asks for the permission.
    pub fn warm_up() {
        if !objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            return;
        }
        let _ = std::thread::Builder::new().name("capture warm-up".into()).spawn(|| {
            let _ = capture::content();
        });
    }
}

/// What the capture queue holds between frames.
struct Pipe {
    writer: Writer,
    clock: Arc<Clock>,
    /// The picture waiting to be written, at its tick: it is replaced by a newer one in the same
    /// tick, and written (repeated up to the new tick) when a later one comes.
    pending: Option<(i64, CFRetained<CVPixelBuffer>)>,
    /// Frames the encoder had no room for.
    dropped: u32,
    failed: Option<String>,
}

impl Pipe {
    fn write(&mut self, tick: i64, buffer: &CVPixelBuffer) {
        if !av::ready(&self.writer.video, 0) {
            self.dropped += 1;
            return;
        }
        let ok = unsafe { self.writer.adaptor.appendPixelBuffer_withPresentationTime(buffer, CMTime::new(tick, FPS as i32)) };
        if !ok && self.failed.is_none() {
            self.failed = Some(av::error(&self.writer.writer));
        }
    }

    fn on_video(&mut self, sample: &CMSampleBuffer) {
        if !complete(sample) {
            return;
        }
        let Some(buffer) = (unsafe { sample.image_buffer() }) else { return };
        let at = unsafe { sample.presentation_time_stamp().seconds() };
        if !self.clock.go.load(Relaxed) {
            // Armed: the newest picture becomes the first frame.
            self.pending = Some((0, buffer));
            self.clock.held.store(true, Relaxed);
            return;
        }
        self.clock.begin(at);
        let Some(origin) = self.clock.origin() else { return };
        let tick = (((at - origin) * FPS as f64).floor() as i64).max(0);
        match self.pending.take() {
            Some((t, old)) if tick > t => {
                self.write(t, &old);
                for repeat in t + 1..tick {
                    self.write(repeat, &old);
                }
                self.pending = Some((tick, buffer));
            }
            Some((t, _)) => self.pending = Some((t, buffer)),
            None => self.pending = Some((tick, buffer)),
        }
    }

    fn on_audio(&mut self, sample: &CMSampleBuffer) {
        let (Some(input), Some(origin)) = (&self.writer.audio, self.clock.origin()) else { return };
        unsafe {
            let mut timing = CMSampleTimingInfo {
                duration: CMTime::new(0, 0),
                presentationTimeStamp: CMTime::new(0, 0),
                decodeTimeStamp: CMTime::new(0, 0),
            };
            let mut count = 0;
            if sample.sample_timing_info_array(1, &mut timing, &mut count) != 0 {
                return;
            }
            let at = timing.presentationTimeStamp.seconds() - origin;
            if at < 0.0 {
                return;
            }
            timing.presentationTimeStamp = CMTime::new((at * RATE as f64).round() as i64, RATE as i32);
            timing.decodeTimeStamp = CMTime::new(0, 0);
            let mut out: *mut CMSampleBuffer = std::ptr::null_mut();
            if CMSampleBuffer::create_copy_with_new_timing(None, sample, 1, &timing, std::ptr::NonNull::from(&mut out)) != 0 || out.is_null() {
                return;
            }
            let out = CFRetained::from_raw(std::ptr::NonNull::new_unchecked(out));
            if input.isReadyForMoreMediaData() {
                input.appendSampleBuffer(&out);
            }
        }
    }

    /// The last picture, repeated up to `end` (the stop's tick).
    fn flush(&mut self, end: i64) {
        if let Some((t, buffer)) = self.pending.take() {
            for tick in t..end.max(t + 1) {
                if av::ready(&self.writer.video, 100) {
                    self.write(tick, &buffer);
                }
            }
        }
    }
}

/// ScreenCaptureKit marks frames without new content (idle, blank): only complete ones count.
fn complete(sample: &CMSampleBuffer) -> bool {
    let Some(array) = (unsafe { sample.sample_attachments_array(false) }) else { return false };
    let array: &NSArray<NSDictionary<NSString, NSObject>> = unsafe { &*(CFRetained::as_ptr(&array).as_ptr() as *const _) };
    let Some(first) = array.firstObject() else { return false };
    let status = first
        .objectForKey(unsafe { SCStreamFrameInfoStatus })
        .and_then(|n| n.downcast::<NSNumber>().ok())
        .map_or(-1, |n| n.integerValue());
    status == SCFrameStatus::Complete.0
}

struct Ivars {
    pipe: RefCell<Option<Pipe>>,
}

define_class!(
    /// Receives the stream's frames and sound on the capture queue.
    #[unsafe(super(NSObject))]
    #[name = "DrawnCutStreamOutput"]
    #[ivars = Ivars]
    struct Output;

    unsafe impl NSObjectProtocol for Output {}

    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            let mut pipe = self.ivars().pipe.borrow_mut();
            let Some(pipe) = pipe.as_mut() else { return };
            if kind == SCStreamOutputType::Screen {
                pipe.on_video(sample);
            } else if kind == SCStreamOutputType::Audio {
                pipe.on_audio(sample);
            }
        }
    }
);

impl Output {
    fn new(pipe: Pipe) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Ivars { pipe: RefCell::new(Some(pipe)) });
        unsafe { msg_send![super(this), init] }
    }
}

/// Waits for a ScreenCaptureKit completion handler.
fn wait(f: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<(), String> {
    let (tx, rx) = channel();
    let block = block2::RcBlock::new(move |error: *mut NSError| {
        let _ = tx.send(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()));
    });
    f(&block);
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => Err(e),
        Err(_) => Err("ScreenCaptureKit did not answer".into()),
    }
}

fn record(monitor: &Monitor, area: RectI, options: RecordOptions, clock: &Arc<Clock>, path: &Path, stop: &AtomicBool) -> Result<(), String> {
    if !capture::allowed() {
        return Err("Screen Recording is not allowed for DrawnCut (System Settings → Privacy & Security)".into());
    }
    let content = capture::content()?;
    let (filter, _display) = capture::filter(&content, monitor)?;
    let (w, h) = (area.w as u32 & !1, area.h as u32 & !1);
    let scale = monitor.scale as f64;
    unsafe {
        let config = SCStreamConfiguration::new();
        config.setSourceRect(CGRect::new(
            CGPoint::new(area.x as f64 / scale, area.y as f64 / scale),
            CGSize::new(w as f64 / scale, h as f64 / scale),
        ));
        config.setWidth(w as usize);
        config.setHeight(h as usize);
        config.setScalesToFit(false);
        config.setMinimumFrameInterval(CMTime::new(1, FPS as i32));
        config.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        // The framework's own constant: the configuration keeps the pointer without retaining it.
        config.setColorMatrix(objc2_core_graphics::kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        config.setShowsCursor(options.cursor);
        // The encoder holds a few frames; the stream needs room for new ones meanwhile.
        config.setQueueDepth(8);
        if options.sound {
            config.setCapturesAudio(true);
            config.setSampleRate(RATE as isize);
            config.setChannelCount(CHANNELS as isize);
            config.setExcludesCurrentProcessAudio(true);
        }

        let writer = Writer::new(path, w, h, FPS as f64, options.sound.then_some((RATE, CHANNELS)), true)?;
        let output = Output::new(Pipe {
            writer,
            clock: clock.clone(),
            pending: None,
            dropped: 0,
            failed: None,
        });
        let queue = dispatch2::DispatchQueue::new("DrawnCut capture", None);
        let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None);
        let as_output = ProtocolObject::from_ref(&*output);
        stream.addStreamOutput_type_sampleHandlerQueue_error(as_output, SCStreamOutputType::Screen, Some(&queue)).map_err(|e| e.localizedDescription().to_string())?;
        if options.sound {
            stream.addStreamOutput_type_sampleHandlerQueue_error(as_output, SCStreamOutputType::Audio, Some(&queue)).map_err(|e| e.localizedDescription().to_string())?;
        }
        if let Err(e) = wait(|b| stream.startCaptureWithCompletionHandler(Some(b))) {
            if let Some(pipe) = output.ivars().pipe.borrow_mut().take() {
                pipe.writer.cancel();
            }
            return Err(e);
        }
        while !stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let end = clock.origin().map_or(0, |o| ((host_now() - o) * FPS as f64).floor() as i64);
        let _ = wait(|b| stream.stopCaptureWithCompletionHandler(Some(b)));
        // The queue may still run a frame: take the pipe on it.
        let (tx, rx) = channel();
        let out = SendBox(output.clone());
        queue.exec_sync(move || {
            let out = out;
            let _ = tx.send(SendBox(out.0.ivars().pipe.borrow_mut().take()));
        });
        let Some(mut pipe) = rx.recv().ok().and_then(|p| p.0) else { return Err("no recording".into()) };
        if clock.origin().is_none() {
            pipe.writer.cancel();
            return Err("cancelled".into());
        }
        pipe.flush(end);
        if pipe.dropped > 0 {
            eprintln!("recording: {} frames found the encoder busy", pipe.dropped);
        }
        if let Some(e) = pipe.failed.take() {
            pipe.writer.cancel();
            return Err(e);
        }
        pipe.writer.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records two seconds of the main display's top-left 640 × 360 pixels with sound into
    /// DRAWNCUT_TEST_IN (default: drawncut-test.mp4 in the temp folder), the cutter test's input.
    /// Needs the Screen Recording permission: `cargo test records_a_video -- --ignored`.
    #[test]
    #[ignore]
    fn records_a_video() {
        let path = std::env::var_os("DRAWNCUT_TEST_IN")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("drawncut-test.mp4"));
        let display = objc2_core_graphics::CGMainDisplayID();
        let r = RectI::new(0, 0, 2560, 1440);
        let monitor = Monitor { handle: display as isize, rect: r, work: r, scale: 2.0 };
        let (tx, rx) = channel();
        let recorder = Recorder::start(&monitor, RectI::new(0, 0, 640, 360), RecordOptions { sound: true, cursor: true }, false, path, move |r| {
            tx.send(r).unwrap()
        });
        std::thread::sleep(Duration::from_secs(2));
        recorder.stop();
        let out = rx.recv().unwrap().expect("recorded");
        println!("{}", out.display());
    }
}
