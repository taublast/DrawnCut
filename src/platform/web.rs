//! The browser (wasm32-unknown-emscripten): the trimmer alone. The page's `web/trim.js` opens the
//! file, plays it in a `<video>` (the browser decodes, with sound), uploads each picture into a
//! WebGL texture the preview draws, makes the timeline's pictures and saves the trim with
//! Mediabunny (WebCodecs), all on the visitor's computer. Rust asks it through `Trim.*` calls and
//! it answers through the `trim_*` exports below. The desktop-only parts (capture, tray, window
//! placement) are no-ops here.

use super::{Monitor, RecordOptions, Shot, WindowMode};
use crate::app::{Event, post};
use crate::selection::RectI;
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Duration;

unsafe extern "C" {
    fn emscripten_run_script(script: *const c_char);
    fn emscripten_run_script_string(script: *const c_char) -> *const c_char;
}

/// Runs a line of the page's JavaScript.
fn js(script: &str) {
    let script = CString::new(script).unwrap();
    unsafe { emscripten_run_script(script.as_ptr()) }
}

/// A JavaScript expression's value, as text.
fn js_text(script: &str) -> String {
    let script = CString::new(script).unwrap();
    unsafe { CStr::from_ptr(emscripten_run_script_string(script.as_ptr())) }.to_string_lossy().into_owned()
}

/// Seconds for the page, from 100 ns units.
fn seconds(t: i64) -> f64 {
    t as f64 / 1e7
}

/// The browser's language ("de").
pub fn system_language() -> String {
    // The page's own language first: drawncut.com/de/ shows the trimmer in German.
    js_text("document.documentElement.lang || navigator.language || 'en'")
}

// ---------------------------------------------------------------- the video

/// A picture: on the web the timeline's pictures, RGBA (the field keeps the desktop's name).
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

/// The `<video>`'s newest picture: a WebGL texture of the canvas' context, its id and size.
#[derive(Clone, Copy, Default)]
pub struct Texture {
    pub id: u32,
    pub width: i32,
    pub height: i32,
}

thread_local! {
    static OPENED: RefCell<Option<VideoInfo>> = const { RefCell::new(None) };
    static THUMBS: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

static TEXTURE: Mutex<Option<Texture>> = Mutex::new(None);

/// The picture the preview draws now.
pub fn texture() -> Option<Texture> {
    *TEXTURE.lock().unwrap()
}

/// The video the page opened; `open` answers at once from what it measured.
pub struct Player {
    frame: i64,
}

impl Player {
    pub fn open(_path: &Path, _fit: (u32, u32), _on_frame: impl Fn() + Send + 'static) -> Result<(Player, VideoInfo), String> {
        let info = OPENED.with_borrow(|o| *o).ok_or("no video")?;
        Ok((Player { frame: info.frame }, info))
    }

    /// Shows the frame starting at `time`: the middle of it, so the browser lands on that frame.
    pub fn seek(&self, time: i64) {
        js(&format!("Trim.seek({})", seconds(time + self.frame / 2)));
    }

    /// Plays from the frame shown to `end`, then again from `start`, until paused.
    pub fn play(&self, start: i64, end: i64) {
        js(&format!("Trim.play({}, {})", seconds(start + self.frame / 2), seconds(end)));
    }

    pub fn pause(&self) {
        js("Trim.pause()");
    }

    pub fn playing(&self) -> bool {
        js_text("Trim.playing() ? '1' : ''") == "1"
    }

    /// The time of the frame shown, 100 ns units.
    pub fn shown(&self) -> i64 {
        let s: f64 = js_text("String(Trim.time())").parse().unwrap_or(0.0);
        ((s * 1e7) as i64 / self.frame.max(1)) * self.frame
    }
}

/// The timeline's pictures, `height` pixels high, at `times`; `done` gets them all at once.
pub fn thumbnails(_path: &Path, times: Vec<i64>, height: u32, done: impl FnOnce(Vec<Frame>) + Send + 'static) {
    THUMBS.with_borrow_mut(|t| t.clear());
    let list = times.iter().map(|t| seconds(*t).to_string()).collect::<Vec<_>>().join(",");
    js(&format!("Trim.thumbnails([{list}], {height})"));
    // trim_thumbs_done posts the event; `done` is the desktop's way.
    let _ = done;
}

/// Saves the part from `start` to `end` as a download; progress and the end come as events.
pub fn save_trim(start: i64, end: i64) {
    js(&format!("Trim.save({}, {})", seconds(start), seconds(end)));
}

/// The desktop's cut: never called on the web (`save_trim` instead).
pub fn cut_video(_src: &Path, _dst: &Path, _start: i64, _end: i64, _progress: impl Fn(f32), _cancel: &AtomicBool) -> Result<PathBuf, String> {
    Err("not on the web".into())
}

/// The file picker: the page's own.
pub fn pick_file(_start: &Path, _title: &str, _kind: &str, _done: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    js("Trim.pick()");
}

// ---------------------------------------------------------------- what the page calls

/// The page opened a video and measured it: sizes in pixels, times in seconds.
#[unsafe(no_mangle)]
pub extern "C" fn trim_opened(width: u32, height: u32, duration: f64, fps: f64) {
    let frame = (1e7 / if fps > 1.0 { fps } else { 30.0 }) as i64;
    OPENED.set(Some(VideoInfo { width, height, duration: (duration * 1e7) as i64, frame }));
    post(Event::Cut(PathBuf::from("video")));
}

/// The page could not open the file.
#[unsafe(no_mangle)]
pub extern "C" fn trim_failed() {
    post(Event::CutError(js_text("Trim.error()")));
}

/// A video was dropped or picked while a trim is being saved: it waits.
#[unsafe(no_mangle)]
pub extern "C" fn trim_busy() {
    post(Event::CutBusy);
}

/// A new picture is in texture `id`.
#[unsafe(no_mangle)]
pub extern "C" fn trim_frame(id: u32, width: i32, height: i32) {
    *TEXTURE.lock().unwrap() = Some(Texture { id, width, height });
    post(Event::CutFrame);
}

/// Room for `len` bytes the page fills; `trim_thumb` takes it back.
#[unsafe(no_mangle)]
pub extern "C" fn trim_alloc(len: usize) -> *mut u8 {
    let mut v = vec![0u8; len];
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// One timeline picture, RGBA in memory from `trim_alloc`.
#[unsafe(no_mangle)]
pub extern "C" fn trim_thumb(data: *mut u8, width: i32, height: i32) {
    let len = (width * height * 4) as usize;
    let rgba = unsafe { Vec::from_raw_parts(data, len, len) };
    THUMBS.with_borrow_mut(|t| t.push(Frame { width, height, bgra: rgba, time: 0 }));
}

/// All the timeline's pictures are in.
#[unsafe(no_mangle)]
pub extern "C" fn trim_thumbs_done() {
    let frames = THUMBS.with_borrow_mut(std::mem::take);
    post(Event::Thumbs(PathBuf::from("video"), frames));
}

#[unsafe(no_mangle)]
pub extern "C" fn trim_progress(done: f32) {
    post(Event::CutProgress(done));
}

/// The trim was saved (downloaded); `ok` 0 = it failed.
#[unsafe(no_mangle)]
pub extern "C" fn trim_saved(ok: i32) {
    let name = js_text("Trim.savedName()");
    post(Event::CutSaved(if ok != 0 { Ok(PathBuf::from(name)) } else { Err(js_text("Trim.error()")) }));
}

// ---------------------------------------------------------------- the desktop's parts: none here

pub struct Recorder;

impl Recorder {
    pub fn start(
        _monitor: &Monitor,
        _area: RectI,
        _options: RecordOptions,
        _armed: bool,
        _path: PathBuf,
        _done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) -> Recorder {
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

fn monitor() -> Monitor {
    let scale: f32 = js_text("String(window.devicePixelRatio || 1)").parse().unwrap_or(1.0);
    let r = RectI::new(0, 0, 1920, 1080);
    Monitor { handle: 0, rect: r, work: r, scale }
}

pub fn monitor_at_cursor() -> Monitor {
    monitor()
}
pub fn monitor_at(_x: i32, _y: i32) -> Monitor {
    monitor()
}
pub fn cursor_position() -> (i32, i32) {
    (0, 0)
}
pub fn screenshot(_monitor: &Monitor) -> Option<Shot> {
    None
}
pub fn window_rects(_monitor: &Monitor) -> Vec<RectI> {
    Vec::new()
}
pub fn foreground() -> isize {
    0
}
pub fn set_foreground(_window: isize) {}
pub fn hide_area_frame() {}
pub fn show_area_frame(_outer: RectI, _thickness: i32, _rgb: (u8, u8, u8)) {}
pub fn after_frame(_drawn: (i32, i32)) {}
pub fn install_create_hook(_title: &str) {}
pub fn on_close_asked(_f: fn()) {}
pub fn on_panel_lost(_f: fn()) {}
pub fn park_window() {}
pub fn start_resize() {}
pub fn drag_window() {}
pub fn bring_to_front() {}
pub fn set_title(_title: &str) {}
pub fn show_window(_rect: RectI, _mode: WindowMode) {}
pub fn open_path(_path: &Path) {}
pub fn reveal(_path: &Path) {}
/// The browser can hand a video file to the system's share sheet.
pub fn can_share() -> bool {
    js_text("(window.Trim && Trim.canShare ? Trim.canShare() : \"0\")") == "1"
}
pub fn share(_path: &Path) {
    js("Trim.share()");
}
pub fn pick_folder(_start: &Path, _title: &str, _done: impl FnOnce(Option<PathBuf>) + Send + 'static) {}
pub fn set_starts_with_os(_on: bool) -> Result<(), String> {
    Ok(())
}
pub fn starts_with_os() -> bool {
    false
}
/// The settings the browser kept for this site ("" the first time).
pub fn stored_settings() -> String {
    js_text("(function(){try{return localStorage.getItem('drawncut-settings')||''}catch(e){return ''}})()")
}
pub fn store_settings(text: &str) {
    let text = serde_json::to_string(text).unwrap_or_default();
    js(&format!("try{{localStorage.setItem('drawncut-settings',{text})}}catch(e){{}}"));
}
pub fn settings_file() -> PathBuf {
    PathBuf::from("/settings.txt")
}
pub fn videos_folder() -> PathBuf {
    PathBuf::from("/")
}
pub fn move_old_name() {}
pub fn file_stamp() -> String {
    String::new()
}

/// Every browser: where the page cannot go full screen (iPhone Safari) the stage fills the page.
pub fn can_full_screen() -> bool {
    true
}

/// The cutter's stage fills the screen, or leaves it again (Esc leaves too). Without the
/// Fullscreen API (iPhone Safari) it fills the visible page instead.
pub fn toggle_full_screen() {
    js("(function(){var d=document,s=d.querySelector('.stage');if(!s)return;\
        if(d.fullscreenElement||d.webkitFullscreenElement){(d.exitFullscreen||d.webkitExitFullscreen).call(d);}\
        else if(s.classList.contains('filled')){s.classList.remove('filled');d.documentElement.classList.remove('filled');\
        var eat=function(e){e.preventDefault();e.stopPropagation();};d.addEventListener('click',eat,true);setTimeout(function(){d.removeEventListener('click',eat,true);},600);\
        s.scrollIntoView({block:'start'});}\
        else if(d.fullscreenEnabled||d.webkitFullscreenEnabled){(s.requestFullscreen||s.webkitRequestFullscreen).call(s);}\
        else{s.classList.add('filled');d.documentElement.classList.add('filled');}})()");
}
