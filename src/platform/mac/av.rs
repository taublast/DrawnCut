//! The MP4 writer the recorder and the cutter share: H.264 (VideoToolbox, on the media engine)
//! and AAC, through AVAssetWriter.

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_avf_audio::{AVEncoderBitRateKey, AVFormatIDKey, AVNumberOfChannelsKey, AVSampleRateKey};
use objc2_foundation::{NSCopying, NSDictionary, NSNumber, NSString, NSURL};
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::Duration;

/// A framework constant (present on every macOS this app runs on).
pub fn key(k: Option<&'static NSString>) -> &'static NSString {
    k.expect("AVFoundation constant")
}

pub fn dict(pairs: &[(&NSString, Retained<AnyObject>)]) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<&NSString> = pairs.iter().map(|(k, _)| *k).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|(_, v)| &**v).collect();
    NSDictionary::from_slices(&keys, &values)
}

pub fn num(n: f64) -> Retained<AnyObject> {
    if n.fract() == 0.0 && n.abs() < i64::MAX as f64 {
        NSNumber::new_i64(n as i64).into()
    } else {
        NSNumber::new_f64(n).into()
    }
}

pub fn text(s: &NSString) -> Retained<AnyObject> {
    s.copy().into()
}

/// An MP4 file's writer with its video input (and sound input when there is sound).
pub struct Writer {
    pub writer: Retained<AVAssetWriter>,
    pub video: Retained<AVAssetWriterInput>,
    /// Takes pixel buffers at a time of our choosing (made before writing starts, as it must be).
    pub adaptor: Retained<AVAssetWriterInputPixelBufferAdaptor>,
    pub audio: Option<Retained<AVAssetWriterInput>>,
}

impl Writer {
    /// H.264 at `fps` frames a second, `w` × `h`; AAC from `sound` (rate, channels) when there is
    /// sound. `live`: the media comes as it happens (the recorder), not as fast as it can.
    pub fn new(path: &Path, w: u32, h: u32, fps: f64, sound: Option<(u32, u32)>, live: bool) -> Result<Writer, String> {
        let _ = std::fs::remove_file(path);
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        unsafe {
            let writer = AVAssetWriter::initWithURL_fileType_error(AVAssetWriter::alloc(), &url, key(AVFileTypeMPEG4)).map_err(|e| e.localizedDescription().to_string())?;
            // About 0.2 bits per pixel per frame: 25 Mbps at 1080p60, sharp enough for UI and games.
            let bitrate = (w as f64 * h as f64 * fps * 0.2).clamp(4_000_000.0, 120_000_000.0);
            let compression = dict(&[
                (key(AVVideoAverageBitRateKey), num(bitrate.round())),
                (key(AVVideoProfileLevelKey), text(key(AVVideoProfileLevelH264HighAutoLevel))),
                (key(AVVideoExpectedSourceFrameRateKey), num(fps.round())),
                // A key frame every second: the cutter seeks fast in its own recordings.
                (key(AVVideoMaxKeyFrameIntervalKey), num(fps.round())),
            ]);
            let color = dict(&[
                (key(AVVideoColorPrimariesKey), text(key(AVVideoColorPrimaries_ITU_R_709_2))),
                (key(AVVideoTransferFunctionKey), text(key(AVVideoTransferFunction_ITU_R_709_2))),
                (key(AVVideoYCbCrMatrixKey), text(key(AVVideoYCbCrMatrix_ITU_R_709_2))),
            ]);
            let settings = dict(&[
                (key(AVVideoCodecKey), text(key(AVVideoCodecTypeH264))),
                (key(AVVideoWidthKey), num(w as f64)),
                (key(AVVideoHeightKey), num(h as f64)),
                (key(AVVideoCompressionPropertiesKey), compression.into()),
                (key(AVVideoColorPropertiesKey), color.into()),
            ]);
            let video = AVAssetWriterInput::initWithMediaType_outputSettings(AVAssetWriterInput::alloc(), key(AVMediaTypeVideo), Some(&settings));
            video.setExpectsMediaDataInRealTime(live);
            if !writer.canAddInput(&video) {
                return Err("the H.264 encoder refused these settings".into());
            }
            writer.addInput(&video);
            let adaptor = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&video, None);
            let audio = match sound {
                Some((rate, channels)) => {
                    let settings = dict(&[
                        (key(AVFormatIDKey), num(u32::from_be_bytes(*b"aac ") as f64)),
                        (key(AVSampleRateKey), num(rate as f64)),
                        (key(AVNumberOfChannelsKey), num(channels.min(2) as f64)),
                        (key(AVEncoderBitRateKey), num(if channels >= 2 { 192_000.0 } else { 96_000.0 })),
                    ]);
                    let audio = AVAssetWriterInput::initWithMediaType_outputSettings(AVAssetWriterInput::alloc(), key(AVMediaTypeAudio), Some(&settings));
                    audio.setExpectsMediaDataInRealTime(live);
                    if writer.canAddInput(&audio) {
                        writer.addInput(&audio);
                        Some(audio)
                    } else {
                        None
                    }
                }
                None => None,
            };
            if !writer.startWriting() {
                return Err(error(&writer));
            }
            writer.startSessionAtSourceTime(objc2_core_media::CMTime::new(0, 600));
            Ok(Writer { writer, video, adaptor, audio })
        }
    }

    /// Ends the inputs and writes the file out; waits for it.
    pub fn finish(&self) -> Result<(), String> {
        unsafe {
            self.video.markAsFinished();
            if let Some(a) = &self.audio {
                a.markAsFinished();
            }
            let (tx, rx) = channel();
            let block = block2::RcBlock::new(move || {
                let _ = tx.send(());
            });
            self.writer.finishWritingWithCompletionHandler(&block);
            rx.recv_timeout(Duration::from_secs(60)).map_err(|_| "the file was not finished".to_string())?;
            if self.writer.status() == AVAssetWriterStatus::Completed { Ok(()) } else { Err(error(&self.writer)) }
        }
    }

    /// Stops writing; the file is left to be deleted.
    pub fn cancel(&self) {
        unsafe { self.writer.cancelWriting() };
    }
}

pub fn error(writer: &AVAssetWriter) -> String {
    unsafe { writer.error() }.map_or_else(|| "the file could not be written".to_string(), |e| e.localizedDescription().to_string())
}

/// Waits a little for an input that is busy (at most `ms`), true when it takes more.
pub fn ready(input: &AVAssetWriterInput, ms: u64) -> bool {
    for _ in 0..ms {
        if unsafe { input.isReadyForMoreMediaData() } {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    unsafe { input.isReadyForMoreMediaData() }
}

/// Runs `f`, turning an Objective-C exception (a framework refusing an argument) into an error
/// instead of an abort.
pub fn catching<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match objc2::exception::catch(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(exception) => Err(exception.map_or_else(|| "a system framework failed".to_string(), |e| format!("{e:?}"))),
    }
}
