//! Videos for the cutter on macOS: AVAssetReader decodes (VideoToolbox, on the media engine) into
//! BGRA, vImage fits the pictures to the preview. The preview plays frames as BGRA pictures with
//! the sound through drawnui-audio, the timeline gets small pictures along the video, and a cut
//! is encoded again with AVAssetWriter, so it starts and ends on the exact frames chosen. The same
//! design as Windows (`platform/win/video.rs`), with AVFoundation in place of Media Foundation.

use super::av::{self, Writer, dict, key, num};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_avf_audio::{AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey};
use objc2_core_foundation::{CFRange, CFRetained};
use objc2_core_media::{CMSampleBuffer, CMSampleTimingInfo, CMTime, CMTimeRange};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_32BGRA, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSString, NSURL};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECOND: i64 = 10_000_000;

/// A decoded picture: BGRA rows, top first; `time` in 100 ns units from the video's start.
pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
    pub time: i64,
}

/// What the cutter needs to know about a video. Times in 100 ns units.
#[derive(Clone, Copy, Debug)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration: i64,
    /// One frame's duration.
    pub frame: i64,
}

/// 100 ns units of a CMTime.
fn units(t: CMTime) -> i64 {
    if t.timescale <= 0 {
        return 0;
    }
    (t.value as i128 * SECOND as i128 / t.timescale as i128) as i64
}

fn cm(t: i64) -> CMTime {
    unsafe { CMTime::new(t, SECOND as i32) }
}

fn range(from: i64, to: i64) -> CMTimeRange {
    CMTimeRange { start: cm(from.max(0)), duration: cm((to - from.max(0)).max(0)) }
}

/// The asset and its first video track (and sound track, when it has one).
struct Source {
    asset: Retained<AVURLAsset>,
    video: Retained<AVAssetTrack>,
    audio: Option<Retained<AVAssetTrack>>,
    info: VideoInfo,
}

#[allow(deprecated)]
fn open_source(path: &Path) -> Result<Source, String> {
    if !path.is_file() {
        return Err("no such file".into());
    }
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let video = asset.tracksWithMediaType(key(AVMediaTypeVideo)).firstObject().ok_or("the file has no video")?;
        let audio = asset.tracksWithMediaType(key(AVMediaTypeAudio)).firstObject();
        let size = video.naturalSize();
        let min = video.minFrameDuration();
        let frame = if min.timescale > 0 && min.value > 0 {
            units(min)
        } else {
            let rate = video.nominalFrameRate() as f64;
            (SECOND as f64 / if rate > 1.0 { rate } else { 60.0 }) as i64
        };
        let info = VideoInfo {
            width: size.width.round() as u32,
            height: size.height.round() as u32,
            duration: units(asset.duration()),
            frame: frame.max(1),
        };
        Ok(Source { asset, video, audio, info })
    }
}

/// The largest even size of the video's shape inside `fit`, never larger than the video.
fn fitted(info: &VideoInfo, fit: (u32, u32)) -> (u32, u32) {
    let k = (fit.0 as f64 / info.width as f64).min(fit.1 as f64 / info.height as f64).min(1.0);
    (((info.width as f64 * k) as u32 & !1).max(2), ((info.height as f64 * k) as u32 & !1).max(2))
}

fn pixel_settings(format: u32) -> Retained<objc2_foundation::NSDictionary<NSString, AnyObject>> {
    let k: &NSString = unsafe { &*(kCVPixelBufferPixelFormatTypeKey as *const _ as *const NSString) };
    dict(&[(k, num(format as f64))])
}

/// A reader of one track from `from` on, through `output`.
fn reader(source: &Source, output: &AVAssetReaderTrackOutput, from: i64) -> Result<Retained<AVAssetReader>, String> {
    unsafe {
        let reader = AVAssetReader::assetReaderWithAsset_error(&source.asset).map_err(|e| e.localizedDescription().to_string())?;
        output.setAlwaysCopiesSampleData(false);
        reader.addOutput(output);
        if from > 0 {
            reader.setTimeRange(range(from, source.info.duration.max(from) + SECOND));
        }
        if !reader.startReading() {
            return Err(reader.error().map_or("the video cannot be read".into(), |e| e.localizedDescription().to_string()));
        }
        Ok(reader)
    }
}

/// Decodes the video track into BGRA pictures fitted into a size.
struct Reader {
    source: Source,
    size: (u32, u32),
    info: VideoInfo,
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
    /// Time of the last frame read, None after a seek.
    last: Option<i64>,
}

fn video_output(source: &Source, format: u32) -> Retained<AVAssetReaderTrackOutput> {
    unsafe { AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(&source.video, Some(&pixel_settings(format))) }
}

impl Reader {
    fn open(path: &Path, fit: (u32, u32)) -> Result<Self, String> {
        let source = open_source(path)?;
        let info = source.info;
        let output = video_output(&source, kCVPixelFormatType_32BGRA);
        let reader = reader(&source, &output, 0)?;
        Ok(Self { size: fitted(&info, fit), info, source, reader, output, last: None })
    }

    fn seek(&mut self, time: i64) -> Result<(), String> {
        self.last = None;
        unsafe { self.reader.cancelReading() };
        self.output = video_output(&self.source, kCVPixelFormatType_32BGRA);
        // From a little before: the frame shown at `time` may start before it.
        self.reader = reader(&self.source, &self.output, time - self.info.frame)?;
        Ok(())
    }

    /// The next decoded picture and its time; None at the end.
    fn next_sample(&mut self) -> Option<(CFRetained<CVPixelBuffer>, i64)> {
        loop {
            let sample = unsafe { self.output.copyNextSampleBuffer() }?;
            let Some(buffer) = (unsafe { sample.image_buffer() }) else { continue };
            let time = units(unsafe { sample.presentation_time_stamp() });
            self.last = Some(time);
            return Some((buffer, time));
        }
    }

    fn picture(&self, buffer: &CVPixelBuffer, time: i64) -> Frame {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        let mut bgra = vec![0u8; w * h * 4];
        unsafe {
            CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
            let (bw, bh) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
            let stride = CVPixelBufferGetBytesPerRow(buffer);
            let base = CVPixelBufferGetBaseAddress(buffer);
            if (bw, bh) == (w, h) {
                for y in 0..h {
                    std::ptr::copy_nonoverlapping((base as *const u8).add(y * stride), bgra.as_mut_ptr().add(y * w * 4), w * 4);
                }
            } else {
                let src = VImageBuffer { data: base, height: bh, width: bw, row_bytes: stride };
                let dst = VImageBuffer { data: bgra.as_mut_ptr().cast(), height: h, width: w, row_bytes: w * 4 };
                vImageScale_ARGB8888(&src, &dst, std::ptr::null_mut(), 0);
            }
            CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly);
        }
        Frame { width: w as i32, height: h as i32, bgra, time }
    }

    /// The frame shown at `time`: from the last frame read when it is a little ahead, else from
    /// a fresh read starting just before it. Frames before it are decoded but not copied.
    fn frame_at(&mut self, time: i64) -> Result<Option<Frame>, String> {
        let ahead = self.last.is_some_and(|last| time > last && time - last < SECOND / 2);
        if !ahead {
            self.seek(time)?;
        }
        let mut before = None;
        while let Some((buffer, t)) = self.next_sample() {
            if t + self.info.frame / 2 > time {
                return Ok(Some(self.picture(&buffer, t)));
            }
            before = Some((buffer, t));
        }
        // Past the last frame: show the last one.
        Ok(before.map(|(b, t)| self.picture(&b, t)))
    }
}

#[repr(C)]
struct VImageBuffer {
    data: *mut std::ffi::c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}

#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageScale_ARGB8888(src: *const VImageBuffer, dst: *const VImageBuffer, temp: *mut std::ffi::c_void, flags: u32) -> isize;
}

/// Linear PCM settings for a reader: interleaved, little endian, `bits` (32 = float), at `rate`.
fn pcm(rate: u32, channels: u32, bits: u32) -> Retained<objc2_foundation::NSDictionary<NSString, AnyObject>> {
    dict(&[
        (key(unsafe { AVFormatIDKey }), num(u32::from_be_bytes(*b"lpcm") as f64)),
        (key(unsafe { AVSampleRateKey }), num(rate as f64)),
        (key(unsafe { AVNumberOfChannelsKey }), num(channels as f64)),
        (key(unsafe { AVLinearPCMBitDepthKey }), num(bits as f64)),
        (key(unsafe { AVLinearPCMIsFloatKey }), objc2_foundation::NSNumber::new_bool(bits == 32).into()),
        (key(unsafe { AVLinearPCMIsNonInterleaved }), objc2_foundation::NSNumber::new_bool(false).into()),
        (key(unsafe { AVLinearPCMIsBigEndianKey }), objc2_foundation::NSNumber::new_bool(false).into()),
    ])
}

/// A sample buffer's bytes.
fn bytes(sample: &CMSampleBuffer) -> Vec<u8> {
    unsafe {
        let Some(block) = sample.data_buffer() else { return Vec::new() };
        let len = block.data_length();
        let mut out = vec![0u8; len];
        if block.copy_data_bytes(0, len, std::ptr::NonNull::new_unchecked(out.as_mut_ptr().cast())) != 0 {
            return Vec::new();
        }
        out
    }
}

/// The video's sound for the preview, through drawnui-audio: decoded to stereo float at the
/// output's rate and pushed a little ahead of the picture.
struct Sound {
    audio: drawnui_audio::Audio,
    stream: Option<drawnui_audio::AudioStream>,
    source: Source,
    reader: Option<(Retained<AVAssetReader>, Retained<AVAssetReaderTrackOutput>)>,
    rate: u32,
    /// Sound before this time is not pushed (a read starts on the packet before it).
    from: i64,
    /// The end of the sound pushed so far.
    pushed: i64,
}

impl Sound {
    /// None when the video has no sound or no output device.
    fn open(path: &Path) -> Option<Sound> {
        let source = open_source(path).ok()?;
        source.audio.as_ref()?;
        let audio = drawnui_audio::Audio::open().ok()?;
        let rate = audio.sample_rate();
        Some(Sound { audio, stream: None, source, reader: None, rate, from: 0, pushed: 0 })
    }

    /// Sound from `time` on, in a fresh stream (what the old one held is dropped with it).
    fn start(&mut self, time: i64) {
        self.stream = Some(self.audio.stream(drawnui_audio::Layout::Stereo, 1000));
        if let Some((r, _)) = self.reader.take() {
            unsafe { r.cancelReading() };
        }
        let track = self.source.audio.as_ref().unwrap();
        let output = unsafe { AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(&pcm(self.rate, 2, 32))) };
        self.reader = reader(&self.source, &output, time).ok().map(|r| (r, output));
        self.from = time;
        self.pushed = time;
    }

    fn stop(&mut self) {
        self.stream = None;
    }

    /// Pushes the sound up to `until`.
    fn fill(&mut self, until: i64) {
        let (Some(stream), Some((_, output))) = (&self.stream, &self.reader) else { return };
        while self.pushed < until {
            let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                self.pushed = i64::MAX;
                return;
            };
            let t = units(unsafe { sample.presentation_time_stamp() });
            let data = bytes(&sample);
            let floats: Vec<f32> = data.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            let frames = floats.len() as i64 / 2;
            let skip = ((self.from - t) * self.rate as i64 / SECOND).clamp(0, frames);
            stream.push_slice(&floats[(skip * 2) as usize..]);
            self.pushed = t + frames * SECOND / self.rate as i64;
        }
    }
}

/// How far the sound is pushed ahead of the picture.
const SOUND_AHEAD: i64 = SECOND / 8;
/// What a step or a click plays while paused, to hear where it is.
const SOUND_SNIPPET: i64 = SECOND / 12;

enum Cmd {
    Seek(i64),
    /// Plays from the frame shown, over and over from `start` to `end` (excluded).
    Play(i64, i64),
    Pause,
}

/// Plays a video into a slot the preview draws from, on its own thread. Dropping it stops it.
pub struct Player {
    tx: Sender<Cmd>,
    frame: Arc<Mutex<Option<Frame>>>,
    shown: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
}

impl Player {
    /// Opens `path` with pictures fitted into `fit` pixels; `on_frame` runs on the player's thread
    /// for every new picture and when playing stops.
    pub fn open(path: &Path, fit: (u32, u32), on_frame: impl Fn() + Send + 'static) -> Result<(Player, VideoInfo), String> {
        let (tx, rx) = channel();
        let (ready_tx, ready_rx) = channel();
        let frame = Arc::new(Mutex::new(None));
        let shown = Arc::new(AtomicI64::new(0));
        let playing = Arc::new(AtomicBool::new(false));
        let (f, s, p, path) = (frame.clone(), shown.clone(), playing.clone(), path.to_path_buf());
        std::thread::Builder::new()
            .name("player".into())
            .spawn(move || {
                let opened = av::catching(|| Reader::open(&path, fit));
                match opened {
                    Ok(reader) => {
                        let _ = ready_tx.send(Ok(reader.info));
                        let sound = Sound::open(&path);
                        let _ = av::catching(|| {
                            play_loop(reader, sound, rx, f, s, p, on_frame);
                            Ok(())
                        });
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let info = ready_rx.recv().map_err(|e| e.to_string())??;
        Ok((Player { tx, frame, shown, playing }, info))
    }

    pub fn seek(&self, time: i64) {
        let _ = self.tx.send(Cmd::Seek(time));
    }

    /// Plays the part from `start` to `end` (excluded) in a loop, from the frame shown when it is
    /// inside, else from `start`.
    pub fn play(&self, start: i64, end: i64) {
        self.playing.store(true, Relaxed);
        let _ = self.tx.send(Cmd::Play(start, end));
    }

    pub fn pause(&self) {
        self.playing.store(false, Relaxed);
        let _ = self.tx.send(Cmd::Pause);
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Relaxed)
    }

    /// Time of the newest picture.
    pub fn shown(&self) -> i64 {
        self.shown.load(Relaxed)
    }

    /// Where the preview takes the newest picture from.
    pub fn slot(&self) -> Arc<Mutex<Option<Frame>>> {
        self.frame.clone()
    }
}

fn play_loop(
    mut reader: Reader,
    mut sound: Option<Sound>,
    rx: Receiver<Cmd>,
    frame: Arc<Mutex<Option<Frame>>>,
    shown: Arc<AtomicI64>,
    playing: Arc<AtomicBool>,
    on_frame: impl Fn(),
) {
    let publish = |f: Frame| {
        shown.store(f.time, Relaxed);
        *frame.lock().unwrap() = Some(f);
        on_frame();
    };
    // Playing: the clock's start and the video time it matches.
    let mut clock: Option<(Instant, i64)> = None;
    // The part played in a loop.
    let mut range = (0i64, i64::MAX);
    loop {
        let cmd = if clock.is_some() {
            match rx.try_recv() {
                Ok(c) => Some(c),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => return,
            }
        } else {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        };
        match cmd {
            Some(Cmd::Seek(mut t)) => {
                // A drag sends many: only the newest counts.
                let mut play = None;
                while let Ok(next) = rx.try_recv() {
                    match next {
                        Cmd::Seek(n) => t = n,
                        Cmd::Play(s, e) => play = Some((s, e)),
                        Cmd::Pause => play = None,
                    }
                }
                clock = None;
                if let Ok(Some(f)) = reader.frame_at(t) {
                    publish(f);
                }
                let at = shown.load(Relaxed);
                if let Some(s) = &mut sound {
                    s.start(at);
                    s.fill(at + if play.is_some() { SOUND_AHEAD } else { SOUND_SNIPPET });
                }
                if let Some(r) = play {
                    range = r;
                    clock = Some((Instant::now(), at));
                }
            }
            Some(Cmd::Play(s, e)) => {
                range = (s, e);
                let shown_now = shown.load(Relaxed);
                let from = if shown_now >= s && shown_now + reader.info.frame / 2 < e { shown_now } else { s };
                if reader.last != Some(from) {
                    if let Ok(Some(f)) = reader.frame_at(from) {
                        publish(f);
                    }
                }
                if let Some(s) = &mut sound {
                    s.start(from);
                    s.fill(from + SOUND_AHEAD);
                }
                clock = Some((Instant::now(), from));
            }
            Some(Cmd::Pause) => {
                clock = None;
                if let Some(s) = &mut sound {
                    s.stop();
                }
            }
            None => {}
        }
        if let Some((start, from)) = clock {
            match reader.next_sample() {
                // Past the part's end, or the video's: again from its start.
                Some((_, t)) if t + reader.info.frame / 2 >= range.1 => loop_back(&mut reader, &mut clock, &mut sound, range.0, &publish),
                None => loop_back(&mut reader, &mut clock, &mut sound, range.0, &publish),
                Some((buffer, t)) => {
                    if let Some(s) = &mut sound {
                        s.fill((t + SOUND_AHEAD).min(range.1));
                    }
                    let due = start + Duration::from_nanos(((t - from).max(0) * 100) as u64);
                    let late = Instant::now().saturating_duration_since(due);
                    // Behind by more than two frames: skip the copy, the next one catches up.
                    if late.as_nanos() as i64 > reader.info.frame * 200 {
                        continue;
                    }
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    publish(reader.picture(&buffer, t));
                }
            }
            if clock.is_none() {
                playing.store(false, Relaxed);
                on_frame();
            }
        }
    }
}

fn loop_back(reader: &mut Reader, clock: &mut Option<(Instant, i64)>, sound: &mut Option<Sound>, start: i64, publish: &impl Fn(Frame)) {
    match reader.frame_at(start) {
        Ok(Some(f)) => {
            let t = f.time;
            publish(f);
            if let Some(s) = sound {
                s.start(t);
                s.fill(t + SOUND_AHEAD);
            }
            *clock = Some((Instant::now(), t));
        }
        _ => *clock = None,
    }
}

/// Small pictures at `times` with `height` pixels, on a thread; `done` gets them in order.
pub fn thumbnails(path: &Path, times: Vec<i64>, height: u32, done: impl FnOnce(Vec<Frame>) + Send + 'static) {
    let path = path.to_path_buf();
    let _ = std::thread::Builder::new().name("thumbnails".into()).spawn(move || {
        let frames = av::catching(|| {
            // Any width: the height decides the size.
            let Ok(mut reader) = Reader::open(&path, (100_000, height)) else { return Ok(Vec::new()) };
            Ok(times.iter().filter_map(|&t| reader.frame_at(t).ok().flatten()).collect())
        })
        .unwrap_or_default();
        done(frames);
    });
}

/// `dst` gets the part of `src` from `start` to `end` (100 ns units, `end` excluded), its video
/// encoded again so it starts and ends on those exact frames, its sound cut to the same times.
/// `progress` gets 0..1; a set `cancel` stops it. A failed or cancelled cut leaves no file.
pub fn cut_video(src: &Path, dst: &Path, start: i64, end: i64, progress: impl Fn(f32), cancel: &AtomicBool) -> Result<PathBuf, String> {
    match av::catching(|| cut(src, dst, start, end, &progress, cancel)) {
        Ok(true) => Ok(dst.to_path_buf()),
        Ok(false) => {
            let _ = std::fs::remove_file(dst);
            Err("cancelled".into())
        }
        Err(e) => {
            let _ = std::fs::remove_file(dst);
            Err(e)
        }
    }
}

/// The sound of the cut: 16-bit stereo at 48 kHz, whatever the source has.
const CUT_RATE: u32 = 48_000;

fn cut(src: &Path, dst: &Path, start: i64, end: i64, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<bool, String> {
    let source = open_source(src)?;
    let info = source.info;
    let size = (info.width & !1, info.height & !1);
    unsafe {
        let reader = AVAssetReader::assetReaderWithAsset_error(&source.asset).map_err(|e| e.localizedDescription().to_string())?;
        // From a frame before: the frame shown at `start` may begin a little before it.
        reader.setTimeRange(range(start - info.frame, end + info.frame));
        let video = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(&source.video, Some(&pixel_settings(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)));
        video.setAlwaysCopiesSampleData(false);
        reader.addOutput(&video);
        let audio = source.audio.as_ref().map(|track| {
            let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(track, Some(&pcm(CUT_RATE, 2, 16)));
            reader.addOutput(&output);
            output
        });
        if !reader.startReading() {
            return Err(reader.error().map_or("the video cannot be read".into(), |e| e.localizedDescription().to_string()));
        }
        let fps = SECOND as f64 / info.frame as f64;
        let writer = Writer::new(dst, size.0, size.1, fps, audio.as_ref().map(|_| (CUT_RATE, 2)), false)?;
        let (mut video_done, mut audio_done) = (false, writer.audio.is_none());
        while !(video_done && audio_done) {
            if cancel.load(Relaxed) {
                writer.cancel();
                return Ok(false);
            }
            let mut moved = false;
            if !video_done && writer.video.isReadyForMoreMediaData() {
                moved = true;
                match video.copyNextSampleBuffer() {
                    None => video_done = true,
                    Some(sample) => {
                        let t = units(sample.presentation_time_stamp());
                        if t + info.frame / 2 >= end {
                            video_done = true;
                        } else if t + info.frame / 2 >= start
                            && let Some(buffer) = sample.image_buffer()
                        {
                            if !writer.adaptor.appendPixelBuffer_withPresentationTime(&buffer, cm(t - start)) {
                                return Err(av::error(&writer.writer));
                            }
                            progress(((t - start) as f32 / (end - start).max(1) as f32).clamp(0.0, 1.0));
                        }
                    }
                }
            }
            if !audio_done
                && let (Some(output), Some(input)) = (&audio, &writer.audio)
                && input.isReadyForMoreMediaData()
            {
                moved = true;
                match output.copyNextSampleBuffer() {
                    None => audio_done = true,
                    Some(sample) => {
                        let t = units(sample.presentation_time_stamp());
                        let frames = sample.num_samples() as i64;
                        let at = |i: i64| t + i * SECOND / CUT_RATE as i64;
                        // The sample frames inside [start, end).
                        let first = ((start - t) * CUT_RATE as i64 / SECOND).clamp(0, frames);
                        let last = ((end - t) * CUT_RATE as i64 / SECOND).clamp(0, frames);
                        if at(frames) >= end {
                            audio_done = true;
                        }
                        if last > first {
                            let mut part: *mut CMSampleBuffer = std::ptr::null_mut();
                            let r = CFRange { location: first as isize, length: (last - first) as isize };
                            if CMSampleBuffer::copy_sample_buffer_for_range(None, &sample, r, std::ptr::NonNull::from(&mut part)) == 0 && !part.is_null() {
                                let part = CFRetained::from_raw(std::ptr::NonNull::new_unchecked(part));
                                let timing = CMSampleTimingInfo {
                                    duration: CMTime::new(1, CUT_RATE as i32),
                                    presentationTimeStamp: CMTime::new((at(first) - start) * CUT_RATE as i64 / SECOND, CUT_RATE as i32),
                                    decodeTimeStamp: CMTime::new(0, 0),
                                };
                                let mut out: *mut CMSampleBuffer = std::ptr::null_mut();
                                if CMSampleBuffer::create_copy_with_new_timing(None, &part, 1, &timing, std::ptr::NonNull::from(&mut out)) == 0 && !out.is_null() {
                                    let out = CFRetained::from_raw(std::ptr::NonNull::new_unchecked(out));
                                    if !input.appendSampleBuffer(&out) {
                                        return Err(av::error(&writer.writer));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !moved {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        reader.cancelReading();
        writer.finish()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cuts 0.5 s to 2 s out of DRAWNCUT_TEST_IN (default: the recorder test's output) and
    /// reads frames back. Real decoder and encoder: `cargo test cuts_a_video -- --ignored`.
    #[test]
    #[ignore]
    fn cuts_a_video() {
        let src = std::env::var_os("DRAWNCUT_TEST_IN")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("drawncut-test.mp4"));
        let dst = std::env::temp_dir().join("drawncut-cut.mp4");
        let (player, info) = Player::open(&src, (1600, 900), || {}).expect("open");
        if let Some(mut sound) = Sound::open(&src) {
            sound.start(SECOND);
            sound.fill(SECOND + SECOND / 2);
            let queued = sound.stream.as_ref().unwrap().queued_ms();
            println!("sound queued {queued} ms");
            assert!(queued > 400.0, "queued {queued}");
        }
        println!("{info:?}");
        player.seek(0);
        std::thread::sleep(Duration::from_millis(500));
        let f = player.slot().lock().unwrap().take().expect("a frame at 0");
        let mean = f.bgra.iter().map(|&b| b as u64).sum::<u64>() / f.bgra.len().max(1) as u64;
        println!("frame at 0: mean byte {mean}");
        assert!(mean > 0, "a black first picture");
        player.seek(SECOND);
        std::thread::sleep(Duration::from_millis(500));
        let f = player.slot().lock().unwrap().take().expect("a frame at 1 s");
        let mean = f.bgra.iter().map(|&b| b as u64).sum::<u64>() / f.bgra.len().max(1) as u64;
        println!("frame at {} ({}x{}), mean byte {mean}", f.time, f.width, f.height);
        assert!(mean > 0, "a black picture");
        assert!((f.time - SECOND).abs() <= info.frame);
        let t = Instant::now();
        let out = cut_video(&src, &dst, SECOND / 2, 2 * SECOND, |_| {}, &AtomicBool::new(false)).expect("cut");
        println!("cut in {} ms: {}", t.elapsed().as_millis(), out.display());
        let (_p, cut) = Player::open(&out, (640, 360), || {}).expect("open cut");
        println!("cut {cut:?}");
        assert!((cut.duration - 3 * SECOND / 2).abs() <= 2 * info.frame, "duration {}", cut.duration);
        let (tx, rx) = channel();
        thumbnails(&out, vec![0, SECOND / 2, SECOND], 56, move |v| tx.send(v.len()).unwrap());
        assert_eq!(rx.recv().unwrap(), 3);
    }
}

