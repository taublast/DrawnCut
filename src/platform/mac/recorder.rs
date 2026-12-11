//! Recording on macOS (ScreenCaptureKit + AVAssetWriter). Placeholder until the port lands.

use super::super::{Monitor, RecordOptions};
use crate::selection::RectI;
use std::path::PathBuf;
use std::time::Duration;

pub struct Recorder;

impl Recorder {
    pub fn start(
        _monitor: &Monitor,
        _area: RectI,
        _options: RecordOptions,
        _armed: bool,
        _path: PathBuf,
        done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) -> Recorder {
        done(Err("not yet on macOS".into()));
        Recorder
    }
    pub fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
    pub fn go(&self) {}
    pub fn stop(&self) {}
    pub fn cancel(&self) {}
    pub fn finish(self) {}
    pub fn warm_up() {}
}
