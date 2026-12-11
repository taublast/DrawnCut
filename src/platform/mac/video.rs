//! Videos for the cutter on macOS (AVFoundation). Placeholder until the port lands.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub bgra: Vec<u8>,
    pub time: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration: i64,
    pub frame: i64,
}

pub struct Player {
    frame: Arc<Mutex<Option<Frame>>>,
}

impl Player {
    pub fn open(_path: &Path, _fit: (u32, u32), _on_frame: impl Fn() + Send + 'static) -> Result<(Player, VideoInfo), String> {
        Err("not yet on macOS".into())
    }
    pub fn seek(&self, _time: i64) {}
    pub fn play(&self, _start: i64, _end: i64) {}
    pub fn pause(&self) {}
    pub fn playing(&self) -> bool {
        false
    }
    pub fn shown(&self) -> i64 {
        0
    }
    pub fn slot(&self) -> Arc<Mutex<Option<Frame>>> {
        self.frame.clone()
    }
}

pub fn thumbnails(_path: &Path, _times: Vec<i64>, _height: u32, done: impl FnOnce(Vec<Frame>) + Send + 'static) {
    done(Vec::new());
}

pub fn cut_video(_src: &Path, _dst: &Path, _start: i64, _end: i64, _progress: impl Fn(f32), _cancel: &AtomicBool) -> Result<PathBuf, String> {
    Err("not yet on macOS".into())
}
