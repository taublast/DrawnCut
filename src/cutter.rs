//! The cutter: a video in a window with its timeline. Two handles on the timeline (or I and O)
//! choose the part to keep; Save cut writes it as a new file next to the original, encoded again
//! so it starts and ends on the exact frames chosen. The original is never changed.

use crate::app::{self, App, Event, Mode, post};
use crate::i18n::{tr, trf};
use crate::platform::{self, Frame, Player, VideoInfo};
use drawnui::prelude::*;
use drawnui::skia;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// The cutter window's size, points.
pub const SIZE: (f32, f32) = (960.0, 660.0);
/// Below this canvas height (points) the empty trim window shows only its title and button.
pub const SHORT: f32 = 420.0;
const PADDING: f32 = 16.0;
const SPACING: f32 = 12.0;
const ROW: f32 = 36.0;
const TIMELINE: f32 = 64.0;
/// The selection's frame and handles: amber, clear on any picture.
const ACCENT: skia::Color = skia::Color::from_argb(255, 245, 184, 61);
const ACCENT_HOVER: skia::Color = skia::Color::from_argb(255, 255, 210, 120);
/// Pictures along the timeline, points high.
const THUMB: f32 = 48.0;
const SECOND: i64 = 10_000_000;

#[derive(Default)]
pub struct Cutter {
    pub(crate) cut: Option<Cut>,
    view: Handle<VideoView>,
    timeline: Handle<Timeline>,
    /// What the status line says: progress, the saved file, an error; empty = the key hints.
    pub(crate) note: String,
    /// The status line's color: green when it went well, red when it failed.
    pub(crate) note_tone: Tone,
    pub(crate) saving: bool,
    /// The marks before the change under way, and whether Undo got an entry for it.
    before: Option<((i64, i64), bool)>,
    /// The thread writing a cut: Exit waits for it, so a cut is never left half written.
    #[cfg(not(target_os = "emscripten"))]
    pub(crate) writer: Option<std::thread::JoinHandle<()>>,
    pub(crate) saved: Option<PathBuf>,
    /// The start and end before each change, newest last.
    pub(crate) undo: Vec<(i64, i64)>,
    /// What Undo took back, newest last; a new change empties it.
    pub(crate) redo: Vec<(i64, i64)>,
}

/// The video open in the cutter. Times in 100 ns units; `end` is the time after the last frame kept.
pub(crate) struct Cut {
    path: PathBuf,
    info: VideoInfo,
    player: Player,
    position: i64,
    start: i64,
    end: i64,
}

impl Cut {
    /// `t` on a frame's start, inside the video.
    fn snap(&self, t: i64) -> i64 {
        let f = self.info.frame.max(1);
        ((t as f64 / f as f64).round() as i64 * f).clamp(0, self.last())
    }

    /// The last frame's start.
    fn last(&self) -> i64 {
        (self.info.duration - self.info.frame).max(0)
    }
}

/// "01:05.32", with hours past an hour.
pub fn time_text(t: i64) -> String {
    let cs = t.max(0) / 100_000;
    let s = cs / 100;
    if s >= 3600 {
        format!("{}:{:02}:{:02}.{:02}", s / 3600, s / 60 % 60, s % 60, cs % 100)
    } else {
        format!("{:02}:{:02}.{:02}", s / 60, s % 60, cs % 100)
    }
}

#[cfg(test)]
impl Cutter {
    /// The kept part's start and end, and one frame's duration.
    pub fn kept(&self) -> (i64, i64, i64) {
        self.cut.as_ref().map_or((0, 0, 1), |c| (c.start, c.end, c.info.frame))
    }

    pub fn duration(&self) -> i64 {
        self.cut.as_ref().map_or(1, |c| c.info.duration)
    }

    pub fn timeline_id(&self) -> ControlId {
        self.timeline.into()
    }
}

// ---------------------------------------------------------------- what the events do

/// The file picker for a video to cut, at the recordings folder.
pub fn choose(app: &App) {
    platform::pick_file(&app.settings.folder, tr("Choose a video to cut"), tr("Videos"), |p| post(Event::VideoChosen(p)));
}

/// Opens `path` in the cutter window, in place of the video open there.
pub fn open(app: &mut App, cx: &mut Cx, path: &Path) {
    if matches!(app.mode, Mode::Picking | Mode::Countdown | Mode::Recording | Mode::Saving) {
        return;
    }
    let c = &mut app.cutter;
    // A cut being written belongs to the video open now: the next one waits for it.
    if c.saving {
        busy(app);
        if app.mode != Mode::Cutter {
            app::show_cutter(app, cx);
        }
        return;
    }
    // The video open now stays, with its marks and history, until the new one opens.
    match Player::open(path, (1600, 900), || post(Event::CutFrame)) {
        Ok((player, info)) => {
            c.undo.clear();
            c.redo.clear();
            c.saved = None;
            c.note.clear();
            c.note_tone = Tone::Plain;
            #[cfg(not(target_os = "emscripten"))]
            if let Some(mut view) = cx.get_mut(c.view) {
                view.control_mut().show(player.slot());
            }
            #[cfg(target_os = "emscripten")]
            if let Some(mut view) = cx.get_mut(c.view) {
                view.control_mut().shown = true;
            }
            player.seek(0);
            c.cut = Some(Cut {
                path: path.to_path_buf(),
                info,
                player,
                position: 0,
                start: 0,
                end: info.duration,
            });
            ask_thumbs(path, info);
        }
        Err(e) => {
            c.note = trf("Could not open the video: {error}", &[("error", &e)]);
            c.note_tone = Tone::Bad;
            sync(app, cx);
            if app.mode != Mode::Cutter {
                app::show_cutter(app, cx);
            }
            return;
        }
    }
    if let Some(mut t) = cx.get_mut(c.timeline) {
        t.control_mut().thumbs.clear();
    }
    sync(app, cx);
    if app.mode != Mode::Cutter {
        app::show_cutter(app, cx);
    }
}

/// The timeline's pictures of `path`, made in the background.
fn ask_thumbs(path: &Path, info: VideoInfo) {
    let m = platform::monitor_at_cursor();
    let height = (THUMB * m.scale).round() as u32;
    // As many pictures as fill the widest timeline this screen can show at the video's shape:
    // the window can be resized, and the timeline draws only as many as its own size holds.
    let width = THUMB * info.width as f32 / info.height.max(1) as f32;
    let widest = SIZE.0.max(m.rect.w as f32 / m.scale.max(1.0));
    let count = ((widest - 2.0 * PADDING) / width.max(8.0)).ceil().clamp(1.0, 60.0) as i64;
    let times = (0..count).map(|i| (2 * i + 1) * info.duration / (2 * count)).collect();
    let path = path.to_path_buf();
    platform::thumbnails(&path.clone(), times, height, move |frames| post(Event::Thumbs(path, frames)));
}

/// A narrow window (a phone upright): the menu is a hamburger and the rows keep what fits.
fn narrow(app: &App) -> bool {
    app.menu.narrow == Some(true)
}

/// Where the player is, of the whole video.
fn position_text(app: &App) -> String {
    app.cutter.cut.as_ref().map_or(String::new(), |c| format!("{} / {}", time_text(c.position), time_text(c.info.duration)))
}

/// The faces were built again (a language change): the open video shows in the new ones.
pub fn rebuilt(app: &mut App, cx: &mut Cx) {
    let c = &app.cutter;
    let Some(cut) = &c.cut else { return };
    #[cfg(not(target_os = "emscripten"))]
    if let Some(mut view) = cx.get_mut(c.view) {
        view.control_mut().show(cut.player.slot());
    }
    #[cfg(target_os = "emscripten")]
    if let Some(mut view) = cx.get_mut(c.view) {
        view.control_mut().shown = true;
    }
    ask_thumbs(&cut.path.clone(), cut.info);
    sync(app, cx);
}

/// The player has a new picture, or stopped.
pub fn frame(app: &mut App, cx: &mut Cx) {
    let c = &mut app.cutter;
    let Some(cut) = &mut c.cut else { return };
    // Only playing moves the position; a picture for a seek may come after newer seeks.
    if cut.player.playing() {
        cut.position = cut.player.shown();
    }
    if let Some(mut view) = cx.get_mut(c.view) {
        view.mark(Dirty::DRAW);
    }
    sync(app, cx);
}

/// How the status line reads: as it is, a success, a failure.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Tone {
    #[default]
    Plain,
    Good,
    Bad,
}

/// The video could not be opened.
pub fn failed(app: &mut App, error: &str) {
    app.cutter.note = trf("Could not open the video: {error}", &[("error", error)]);
    app.cutter.note_tone = Tone::Bad;
}

pub fn thumbs(app: &mut App, cx: &mut Cx, path: PathBuf, frames: Vec<Frame>) {
    let c = &app.cutter;
    if c.cut.as_ref().is_none_or(|cut| cut.path != path) {
        return;
    }
    if let Some(mut t) = cx.get_mut(c.timeline) {
        t.control_mut().thumbs = frames.iter().filter_map(image).collect();
        t.mark(Dirty::DRAW);
    }
}

pub fn progress(app: &mut App, done: f32) {
    if app.cutter.saving {
        app.cutter.note = trf("Saving… {percent}%", &[("percent", &((done * 100.0) as u32).to_string())]);
    }
}

pub fn saved(app: &mut App, result: Result<PathBuf, String>) {
    let c = &mut app.cutter;
    c.saving = false;
    match result {
        Ok(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            c.note = trf("Saved as {name}", &[("name", &name)]);
            c.note_tone = Tone::Good;
            c.saved = Some(path);
        }
        Err(e) => {
            c.note = trf("Not saved: {error}", &[("error", &e)]);
            c.note_tone = Tone::Bad;
        }
    }
}

/// Closes the cutter; a cut being saved still finishes.
pub fn close(app: &mut App, cx: &mut Cx) {
    app.update_asked = false;
    let c = &mut app.cutter;
    c.cut = None;
    c.undo.clear();
    c.redo.clear();
    c.note.clear();
    c.saved = None;
    c.saving = false;
    if let Some(mut view) = cx.get_mut(c.view) {
        view.control_mut().clear();
    }
    if let Some(mut t) = cx.get_mut(c.timeline) {
        t.control_mut().thumbs.clear();
    }
}

fn seek(app: &mut App, cx: &mut Cx, t: i64) {
    let Some(cut) = &mut app.cutter.cut else { return };
    if cut.player.playing() {
        cut.player.pause();
    }
    let t = cut.snap(t);
    cut.position = t;
    cut.player.seek(t);
    sync(app, cx);
}

/// `frames` frames on, or with `second` that many seconds (Shift: a second whatever the frame rate).
fn step(app: &mut App, cx: &mut Cx, frames: i64, second: bool) {
    let Some(cut) = &app.cutter.cut else { return };
    if cut.player.playing() {
        cut.player.pause();
    }
    let t = cut.position + if second { frames * SECOND } else { frames * cut.info.frame };
    seek(app, cx, t);
}

/// Keeps the start and end as they are now for Undo, before a change (a drag remembers at its
/// press); `commit` after it keeps the entry only when something moved.
fn remember(app: &mut App) {
    let c = &mut app.cutter;
    let Some(cut) = &c.cut else { return };
    let now = (cut.start, cut.end);
    let pushed = c.undo.last() != Some(&now);
    if pushed {
        c.undo.push(now);
    }
    c.before = Some((now, pushed));
}

/// The change `remember` was for is done: nothing moved, nothing to undo; something moved, Redo
/// goes and the cut saved before no longer is what the marks say.
fn commit(app: &mut App) {
    let c = &mut app.cutter;
    let (Some(cut), Some((before, pushed))) = (&c.cut, c.before.take()) else { return };
    if (cut.start, cut.end) == before {
        if pushed {
            c.undo.pop();
        }
        return;
    }
    c.redo.clear();
    if c.saved.take().is_some() {
        c.note.clear();
        c.note_tone = Tone::Plain;
    }
}

/// The start and end as they were before the last change (`back`), or again after it (Redo).
fn undo(app: &mut App, cx: &mut Cx, back: bool) {
    let c = &mut app.cutter;
    let (from, to) = if back { (&mut c.undo, &mut c.redo) } else { (&mut c.redo, &mut c.undo) };
    let (Some(cut), Some((start, end))) = (&mut c.cut, from.pop()) else { return };
    to.push((cut.start, cut.end));
    if c.saved.take().is_some() {
        c.note.clear();
        c.note_tone = Tone::Plain;
    }
    // Show the edge that moves back.
    let at = if start != cut.start { start } else { end - cut.info.frame };
    cut.start = start;
    cut.end = end;
    seek(app, cx, at);
}

fn set_start(app: &mut App, cx: &mut Cx, t: i64) {
    let Some(cut) = &mut app.cutter.cut else { return };
    cut.start = cut.snap(t).min(cut.end - cut.info.frame).max(0);
    let t = cut.start;
    seek(app, cx, t);
}

/// `t` = the last frame kept.
fn set_end(app: &mut App, cx: &mut Cx, t: i64) {
    let Some(cut) = &mut app.cutter.cut else { return };
    let last = cut.snap(t).max(cut.start);
    cut.end = (last + cut.info.frame).min(cut.info.duration.max(cut.info.frame));
    seek(app, cx, last);
}

/// The video stops where it is.
#[cfg(windows)]
pub(crate) fn pause(app: &mut App, cx: &mut Cx) {
    if let Some(cut) = &app.cutter.cut
        && cut.player.playing()
    {
        cut.player.pause();
    }
    sync(app, cx);
}

fn toggle_play(app: &mut App, cx: &mut Cx) {
    let Some(cut) = &mut app.cutter.cut else { return };
    if cut.player.playing() {
        cut.player.pause();
    } else {
        // The kept part, in a loop.
        cut.player.play(cut.start, cut.end);
    }
    sync(app, cx);
}

/// Writes the kept part as "<name> cut.mp4" (or "cut 2", ...) next to the original.
pub fn save(app: &mut App) {
    let c = &mut app.cutter;
    let Some(cut) = &c.cut else { return };
    if c.saving {
        return;
    }
    if cut.player.playing() {
        cut.player.pause();
    }
    // The browser: the page encodes it and hands it over as a download.
    #[cfg(target_os = "emscripten")]
    {
        platform::save_trim(cut.start, cut.end);
        c.saving = true;
        c.saved = None;
        c.note = trf("Saving… {percent}%", &[("percent", "0")]);
        c.note_tone = Tone::Plain;
        return;
    }
    #[allow(unreachable_code)]
    let stem = cut.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = cut.path.parent().map(Path::to_path_buf).unwrap_or_default();
    let dst = (1..)
        .map(|n| folder.join(if n == 1 { format!("{stem} cut.mp4") } else { format!("{stem} cut {n}.mp4") }))
        .find(|p| !p.exists())
        .unwrap();
    let (src, start, end) = (cut.path.clone(), cut.start, cut.end);
    c.saving = true;
    c.saved = None;
    c.note = trf("Saving… {percent}%", &[("percent", "0")]);
    c.note_tone = Tone::Plain;
    let writer = std::thread::Builder::new().name("cut".into()).spawn(move || {
        let last = Cell::new(0u32);
        let result = platform::cut_video(
            &src,
            &dst,
            start,
            end,
            |done| {
                let percent = (done * 100.0) as u32;
                if percent != last.replace(percent) {
                    post(Event::CutProgress(done));
                }
            },
            &AtomicBool::new(false),
        );
        post(Event::CutSaved(result));
    });
    #[cfg(not(target_os = "emscripten"))]
    {
        c.writer = writer.ok();
    }
}

/// Another video asked for while a cut is being written.
pub fn busy(app: &mut App) {
    app.cutter.note = tr("Wait until the cut is saved").to_string();
    app.cutter.note_tone = Tone::Bad;
}

/// Waits for a cut being written (app exit).
pub fn wait_for_writer(app: &mut App) {
    #[cfg(not(target_os = "emscripten"))]
    if let Some(writer) = app.cutter.writer.take() {
        let _ = writer.join();
    }
    #[cfg(target_os = "emscripten")]
    let _ = app;
}

/// The cutter's keys; true when one was used.
pub fn key(app: &mut App, cx: &mut Cx, e: &KeyEvent) -> bool {
    let m = e.keyboard.modifiers;
    if m.ctrl || m.meta {
        match e.key {
            "KeyO" => choose(app),
            #[cfg(windows)]
            "KeyB" => post(Event::OpenFolder),
            "KeyS" => save(app),
            "KeyZ" => undo(app, cx, !m.shift),
            "KeyY" => undo(app, cx, false),
            _ => return false,
        }
        return true;
    }
    // Play and the frame steps are on the keys Settings gives them; their default keys do
    // nothing once moved elsewhere.
    let s = &app.settings;
    let key = match e.key {
        k if k == s.key_play => "Space",
        k if k == s.key_previous => "ArrowLeft",
        k if k == s.key_next => "ArrowRight",
        "Space" | "ArrowLeft" | "ArrowRight" => return false,
        k => k,
    };
    act(app, cx, key, m.shift)
}

/// What a key does, also for the buttons that do the same; Shift steps a second.
pub fn act(app: &mut App, cx: &mut Cx, key: &str, shift: bool) -> bool {
    match key {
        "Space" => toggle_play(app, cx),
        "ArrowLeft" => step(app, cx, -1, shift),
        "ArrowRight" => step(app, cx, 1, shift),
        "KeyI" => here(app, cx, true),
        "Undo" => undo(app, cx, true),
        "Redo" => undo(app, cx, false),
        "KeyO" => here(app, cx, false),
        "Home" => {
            let t = app.cutter.cut.as_ref().map_or(0, |c| c.start);
            seek(app, cx, t);
        }
        "End" => {
            let t = app.cutter.cut.as_ref().map_or(0, |c| c.end - c.info.frame);
            seek(app, cx, t);
        }
        // The browser page is the trimmer: nothing to close.
        #[cfg(not(target_os = "emscripten"))]
        "Escape" => app::close_cutter(app, cx),
        _ => return false,
    }
    true
}

/// The start or the end of the kept part at the frame shown.
fn here(app: &mut App, cx: &mut Cx, start: bool) {
    let Some(cut) = &app.cutter.cut else { return };
    if cut.player.playing() {
        cut.player.pause();
    }
    let t = cut.position;
    remember(app);
    if start {
        set_start(app, cx, t);
    } else {
        set_end(app, cx, t);
    }
    commit(app);
}

/// The timeline shows the state.
fn sync(app: &mut App, cx: &mut Cx) {
    let c = &app.cutter;
    if let Some(mut t) = cx.get_mut(c.timeline) {
        match &c.cut {
            Some(cut) => {
                let t = t.control_mut();
                t.duration = cut.info.duration;
                t.frame = cut.info.frame;
                t.start = cut.start;
                t.end = cut.end;
                t.position = cut.position;
            }
            None => t.control_mut().duration = 0,
        }
        t.mark(Dirty::DRAW);
    }
}

pub(crate) fn image(f: &Frame) -> Option<skia::Image> {
    // Windows decodes BGRA, the browser's canvas gives RGBA.
    let color = if cfg!(target_os = "emscripten") { skia::ColorType::RGBA8888 } else { skia::ColorType::BGRA8888 };
    let info = skia::ImageInfo::new((f.width, f.height), color, skia::AlphaType::Opaque, None);
    skia::images::raster_from_data(&info, skia::Data::new_copy(&f.bgra), f.width as usize * 4)
}

// ---------------------------------------------------------------- the face

const PLAY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M7 4.5v15a1 1 0 0 0 1.5.86l12.5-7.5a1 1 0 0 0 0-1.72L8.5 3.64A1 1 0 0 0 7 4.5z" fill="#000"/></svg>"##;
const STEP_BACK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="4" y="5" width="2.5" height="14" rx="1" fill="#000"/><path d="M20 6v12a1 1 0 0 1-1.5.86L9 13a1.15 1.15 0 0 1 0-2l9.5-5.86A1 1 0 0 1 20 6z" fill="#000"/></svg>"##;
const STEP_ON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="17.5" y="5" width="2.5" height="14" rx="1" fill="#000"/><path d="M4 6v12a1 1 0 0 0 1.5.86L15 13a1.15 1.15 0 0 0 0-2L5.5 5.14A1 1 0 0 0 4 6z" fill="#000"/></svg>"##;
/// One frame back / on: a narrow chevron.
const FRAME_BACK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M15 5l-7 7 7 7" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const FRAME_ON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M9 5l7 7-7 7" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
/// Four corners: fill the screen.
const FULL_SCREEN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
/// A 16 pt icon for the playback row.
fn icon(svg: &str) -> Build<SkiaSvg> {
    SkiaSvg::from_string(svg).width_request(16).height_request(16).center().tint_color(app::TEXT)
}
const UNDO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
const REDO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M15 14l5-5-5-5M20 9H9.5a5.5 5.5 0 0 0 0 11H13" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
/// Start here: a bracket opening to the right, end here: one closing.
const MARK_START: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M11 4H6v16h5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M13 9l4 3-4 3z" fill="#000"/></svg>"##;
const MARK_END: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="M13 4h5v16h-5" fill="none" stroke="#000" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M11 9l-4 3 4 3z" fill="#000"/></svg>"##;
const PAUSE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="6" y="4" width="4" height="16" rx="1" fill="#000"/><rect x="14" y="4" width="4" height="16" rx="1" fill="#000"/></svg>"##;

/// The Undo and Redo buttons' hints, with the keys of this system.
fn undo_hint() -> &'static str {
    if cfg!(target_os = "macos") { tr("Undo the last change of the start or end (Cmd+Z)") } else { tr("Undo the last change of the start or end (Ctrl+Z)") }
}

fn redo_hint() -> &'static str {
    if cfg!(target_os = "macos") { tr("Redo what Undo took back (Cmd+Shift+Z)") } else { tr("Redo what Undo took back (Ctrl+Y)") }
}

fn playing(app: &App) -> bool {
    app.cutter.cut.as_ref().is_some_and(|c| c.player.playing())
}

pub fn face(app: &mut App) -> Build<SkiaLayout> {
    let editor = editor(app);
    // On the web the HTML page around the canvas says what it is.
    SkiaLayer::new().fill().children((editor, size_grip(Mode::Cutter)))
}

/// The size grip in the bottom right corner: dots that drag the window bigger or smaller. In the
/// browser it marks the corner; the browser window resizes from its own edge.
/// macOS shows none: its windows resize from every edge and corner.
#[cfg(not(target_os = "macos"))]
pub(crate) fn size_grip(mode: Mode) -> Build<SkiaShape> {
    const GRIP: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="#000"><circle cx="10" cy="2" r="1.1"/><circle cx="10" cy="6" r="1.1"/><circle cx="6" cy="6" r="1.1"/><circle cx="10" cy="10" r="1.1"/><circle cx="6" cy="10" r="1.1"/><circle cx="2" cy="10" r="1.1"/></svg>"##;
    SkiaShape::new()
        .width_request(18)
        .height_request(18)
        .margin((0, 0, 2, 2))
        .horizontal_options(LayoutOptions::End)
        .vertical_options(LayoutOptions::End)
        .accessibility_role(Aria::PRESENTATION)
        .tooltip(if cfg!(target_os = "emscripten") { "" } else { tr("Drag to resize") })
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_opacity(if on { 1.0 } else { 0.6 }))
        .opacity(0.6)
        .observe(move |me, app: &App| me.set_is_visible(app.mode == mode && app.overlay.is_none()))
        .on_down(|_me, _app: &mut App, _cx, _g| {
            crate::platform::start_resize();
        })
        .children(SkiaSvg::from_string(GRIP).width_request(12).height_request(12).tint_color(app::MUTED).center())
}
#[cfg(target_os = "macos")]
fn size_grip(_mode: Mode) -> Build<SkiaShape> {
    SkiaShape::new()
}

const FILM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 4v16M17 4v16M3 8h4M3 12h4M3 16h4M17 8h4M17 12h4M17 16h4"/></svg>"##;
/// What shows before a video is open: a place to drop one and a button to choose one.
fn empty_state() -> Build<SkiaShape> {
    SkiaShape::new()
        .fill()
        .corner_radius(12)
        .background_color(Color::from_argb(6, 255, 255, 255))
        .stroke_color(Color::from_argb(60, 255, 255, 255))
        .stroke_width(2)
        .stroke_path(vec![10.0, 8.0])
        .padding(32)
        .observe(|me, app: &App| me.set_is_visible(app.cutter.cut.is_none()))
        .children(
            SkiaStack::new().spacing(14).center().children((
                SkiaSvg::from_string(FILM).width_request(56).height_request(56).horizontal_options(LayoutOptions::Center).tint_color(ACCENT)
                    .observe(|me, app: &App| me.set_is_visible(!app.short)),
                // Dropping a file is the browser page's; the desktop window opens videos by its button.
                SkiaLabel::new(tr("Drop a video here")).font_size(24).text_color(app::TEXT).horizontal_options(LayoutOptions::Center).is_visible(cfg!(target_os = "emscripten")),
                SkiaLabel::new(tr("or")).font_size(14).text_color(app::MUTED).horizontal_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_is_visible(cfg!(target_os = "emscripten") && !app.short)),
                SkiaShape::new()
                    .corner_radius(8)
                    .background_color(app::CHOSEN)
                    .padding((22, 11))
                    .horizontal_options(LayoutOptions::Center)
                    .accessibility_role(Aria::BUTTON)
                    .accessibility_label(tr("Choose a video"))
                    .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { app::CHOSEN_HOVER } else { app::CHOSEN }))
                    .on_tapped(|_me, app: &mut App, _cx| choose(app))
                    .children(SkiaLabel::new(tr("Choose a video")).font_size(15).text_color(Color::WHITE)),
                // The desktop players read no WebM.
                SkiaLabel::new(if cfg!(target_os = "emscripten") {
                    tr("MP4, MOV or WebM. Cut it frame exact, save it as MP4.")
                } else {
                    tr("MP4 or MOV. Cut it frame exact, save it as MP4.")
                })
                    .font_size(13)
                    .text_color(app::MUTED)
                    .horizontal_options(LayoutOptions::Center)
                    .horizontal_text_alignment(TextAlignment::Center)
                    .margin((0, 6, 0, 0))
                    .observe(|me, app: &App| me.set_is_visible(!app.short)),
                // Why the last video did not open: the editor's note row is hidden without a video.
                SkiaLabel::new("")
                    .font_size(13)
                    .text_color(Color::from_rgb(255, 140, 130))
                    .max_lines(3)
                    .horizontal_text_alignment(TextAlignment::Center)
                    .horizontal_options(LayoutOptions::Center)
                    .accessibility_live(Aria::LIVE_POLITE)
                    .observe(|me, app: &App| {
                        me.set_is_visible(!app.cutter.note.is_empty());
                        me.set_text(app.cutter.note.clone());
                    }),
            )),
        )
}

fn editor(app: &mut App) -> Build<SkiaLayout> {
    let ready = |me: &mut Mut<SkiaLayout>, app: &App| me.set_is_visible(app.cutter.cut.is_some());
    // The video takes what the rows below leave: the window can be resized.
    SkiaGrid::new()
        .row_definitions(vec![GridLength::Auto, GridLength::STAR, GridLength::Absolute(ROW), GridLength::Absolute(TIMELINE), GridLength::Absolute(ROW)])
        .column_definitions(vec![GridLength::STAR])
        .fill()
        .padding(PADDING)
        .row_spacing(SPACING)
        .background_color(app::SURFACE)
        .observe(|me, app: &App| {
            me.set_is_visible(app.mode == Mode::Cutter);
            // A short window (a phone held sideways): a thinner timeline and no bottom row, so the
            // picture keeps its room; Save cut and Share move up into the player's row.
            let (timeline, bottom) = if app.short { (40.0, 0.0) } else { (TIMELINE, ROW) };
            me.set_row_definitions(vec![GridLength::Auto, GridLength::STAR, GridLength::Absolute(ROW), GridLength::Absolute(timeline), GridLength::Absolute(bottom)]);
        })
        .children((
            // The menus: titles when the window is wide, the hamburger when narrow.
            SkiaRow::new()
                .fill_x()
                .spacing(4)
                .margin((-6, -6, 0, 0))
                .children((
                    crate::menu::hamburger(app),
                    crate::menu::titles(app),
                    SkiaLayer::new().fill_x(),
                    // The browser only, at the menu bar's right end: the cutter fills the screen, and again back.
                    app::icon_button(icon(FULL_SCREEN), tr("Full screen"), |_| platform::toggle_full_screen())
                        .margin((0, 6, 0, 0))
                        .observe(|me, _app: &App| me.set_is_visible(platform::can_full_screen())),
                )),
            SkiaShape::new()
                .row(1)
                .fill()
                .corner_radius(8)
                .background_color(Color::BLACK)
                .accessibility_role(Aria::IMG)
                .accessibility_label(tr("Preview"))
                .observe(|me, app: &App| me.set_is_visible(app.cutter.cut.is_some()))
                .children(Build::new(VideoView::default()).fill().assign(&mut app.cutter.view)),
            // Before a video is open it takes the whole editor.
            empty_state().row(1).row_span(4),
            // Where it is at the left, play in the middle, what is kept at the right.
            SkiaLayer::new().row(2).fill_x().height_request(ROW).observe(ready).children((
                SkiaLabel::new("")
                    .font_size(14)
                    .text_color(app::TEXT)
                    .vertical_options(LayoutOptions::Center)
                    .horizontal_options(LayoutOptions::Start)
                    .observe(|me, app: &App| {
                        me.set_is_visible(!narrow(app));
                        me.set_text(position_text(app));
                    }),
                SkiaRow::new().spacing(6).center().children((
                    // Undo, redo; then the kept part's start and end here; then playback.
                    // A narrow window (a phone) keeps the marks and the player; Undo and Redo stay in its menu.
                    app::icon_button(icon(UNDO), undo_hint(), |_| post(Event::CutKey("Undo")))
                        .observe(|me, app: &App| {
                            me.set_is_visible(!narrow(app));
                            me.set_opacity(if app.cutter.undo.is_empty() { 0.5 } else { 1.0 })
                        }),
                    app::icon_button(icon(REDO), redo_hint(), |_| post(Event::CutKey("Redo")))
                        .observe(|me, app: &App| {
                            me.set_is_visible(!narrow(app));
                            me.set_opacity(if app.cutter.redo.is_empty() { 0.5 } else { 1.0 })
                        }),
                    app::icon_button(icon(MARK_START), tr("Start the cut at this frame (I)"), |_| post(Event::CutKey("KeyI")))
                        .observe(|me, app: &App| me.set_margin(if narrow(app) { (0.0, 0.0, 0.0, 0.0) } else { (16.0, 0.0, 0.0, 0.0) })),
                    app::icon_button(icon(MARK_END), tr("End the cut at this frame (O)"), |_| post(Event::CutKey("KeyO"))),
                    app::icon_button(
                        SkiaSvg::from_string(STEP_BACK).width_request(16).height_request(16).center().tint_color(app::TEXT),
                        tr("Go to the start of the cut (Home)"),
                        |_| post(Event::CutKey("Home")),
                    )
                    .observe(|me, app: &App| me.set_margin(if narrow(app) { (0.0, 0.0, 0.0, 0.0) } else { (10.0, 0.0, 0.0, 0.0) })),
                    app::icon_button(
                        SkiaSvg::from_string(FRAME_BACK).width_request(16).height_request(16).center().tint_color(app::TEXT),
                        tr("Previous frame"),
                        |_| post(Event::CutKey("ArrowLeft")),
                    ),
                    app::icon_button(
                        SkiaLayer::new().width_request(16).height_request(16).center().children((
                            SkiaSvg::from_string(PLAY).fill().tint_color(app::TEXT).observe(|me, app: &App| me.set_is_visible(!playing(app))),
                            SkiaSvg::from_string(PAUSE).fill().tint_color(app::TEXT).observe(|me, app: &App| me.set_is_visible(playing(app))),
                        )),
                        tr("Play or pause"),
                        |_| post(Event::CutKey("Space")),
                    )
                    .observe(|me, app: &App| me.set_accessibility_label(if playing(app) { tr("Pause") } else { tr("Play") })),
                    app::icon_button(
                        SkiaSvg::from_string(FRAME_ON).width_request(16).height_request(16).center().tint_color(app::TEXT),
                        tr("Next frame"),
                        |_| post(Event::CutKey("ArrowRight")),
                    ),
                    app::icon_button(
                        SkiaSvg::from_string(STEP_ON).width_request(16).height_request(16).center().tint_color(app::TEXT),
                        tr("Go to the end of the cut (End)"),
                        |_| post(Event::CutKey("End")),
                    ),
               
                )),
                SkiaRow::new()
                    .spacing(8)
                    .horizontal_options(LayoutOptions::End)
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_is_visible(app.short))
                    .children((share_button(), save_button())),
            )),
            Build::new(Timeline::default()).row(3).fill_x().height_request(TIMELINE).assign(&mut app.cutter.timeline).observe(|me, app: &App| me.set_is_visible(app.cutter.cut.is_some())),
            // Open, mark, what happens, save.
            SkiaRow::new().row(4).fill_x().height_request(ROW).spacing(8).observe(|me, app: &App| me.set_is_visible(app.cutter.cut.is_some() && !app.short)).children((
                app::text_button(tr("Open video…"), tr("Open another video"), |app| choose(app))
                    .observe(|me, app: &App| me.set_is_visible(!narrow(app))),
                SkiaLabel::new("")
                    .font_size(13)
                    .text_color(app::MUTED)
                                        .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| {
                        // A narrow window shows here where the player is instead.
                        if narrow(app) {
                            return me.set_text(if app.cutter.note.is_empty() { position_text(app) } else { String::new() });
                        }
                        me.set_text(app.cutter.cut.as_ref().map_or(String::new(), |c| {
                            let (start, end, length) = (time_text(c.start), time_text(c.end), time_text(c.end - c.start));
                            trf("Start {start} · End {end} · Length {length}", &[("start", &start), ("end", &end), ("length", &length)])
                        }))
                    }),
                SkiaLabel::new("")
                    .font_size(12)
                    .text_color(app::MUTED)
                    .fill_x()
                    .max_lines(2)
                    .font_family_fallback("Arrows")
                    .system_font_fallback(true)
                    .horizontal_text_alignment(TextAlignment::Center)
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_live(Aria::LIVE_POLITE)
                    .observe(|me, app: &App| {
                        me.set_text_color(match app.cutter.note_tone {
                            _ if app.cutter.note.is_empty() => app::MUTED,
                            Tone::Plain => app::MUTED,
                            Tone::Good => app::GREEN,
                            Tone::Bad => app::ERROR,
                        });
                        let s = &app.settings;
                        let key = |k: &str| crate::settings::key_label(k);
                        me.set_text(if app.cutter.note.is_empty() && narrow(app) {
                            // No keyboard on a phone: no key hints.
                            String::new()
                        } else if app.cutter.note.is_empty() {
                            let keys = [("play", key(&s.key_play)), ("previous", key(&s.key_previous)), ("next", key(&s.key_next))];
                            let keys: Vec<(&str, &str)> = keys.iter().map(|(n, k)| (*n, k.as_str())).collect();
                            trf("{play} plays · {previous} {next} step a frame · I start · O end", &keys)
                        } else {
                            app.cutter.note.clone()
                        })
                    }),
                app::text_button(app::show_in_folder(), tr("Show the cut in its folder"), |app| {
                    if let Some(p) = &app.cutter.saved {
                        app::show_file(p);
                    }
                })
                .observe(|me, app: &App| me.set_is_visible(app.cutter.saved.is_some() && cfg!(not(target_os = "emscripten")))),
                share_button(),
                save_button(),
            )),
        ))
}

fn share_button() -> Build<SkiaShape> {
    app::text_button(tr("Share"), tr("Share the cut"), |app| {
        if let Some(p) = &app.cutter.saved {
            platform::share(p);
        }
    })
    .observe(|me, app: &App| me.set_is_visible(app.cutter.saved.is_some() && platform::can_share()))
}

fn save_button() -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(6)
        .background_color(app::CHOSEN)
        .padding((14, 6))
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(tr("Save cut"))
        .accessibility_hint(tr("Saves the kept part as a new video next to the original"))
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { app::CHOSEN_HOVER } else { app::CHOSEN }))
        .on_tapped(|_me, app: &mut App, _cx| save(app))
        .observe(|me, app: &App| {
            let ready = app.cutter.cut.is_some() && !app.cutter.saving;
            me.set_opacity(if ready { 1.0 } else { 0.5 });
        })
        .children(SkiaLabel::new(tr("Save cut")).font_size(13).text_color(Color::WHITE))
}

// ---------------------------------------------------------------- the preview

/// The newest picture of the player, fitted into the control.
#[derive(Default)]
pub struct VideoView {
    slot: Option<Arc<Mutex<Option<Frame>>>>,
    image: RefCell<Option<skia::Image>>,
    /// The browser: a video is open, its texture is drawn.
    #[cfg(target_os = "emscripten")]
    shown: bool,
}

impl VideoView {
    #[cfg_attr(target_os = "emscripten", allow(dead_code))]
    fn show(&mut self, slot: Arc<Mutex<Option<Frame>>>) {
        self.slot = Some(slot);
        self.image.replace(None);
    }

    /// As `show`, with the last picture kept until the first of the new ones.
    #[cfg(windows)]
    pub(crate) fn follow(&mut self, slot: Arc<Mutex<Option<Frame>>>) {
        self.slot = Some(slot);
    }

    pub(crate) fn clear(&mut self) {
        self.slot = None;
        self.image.replace(None);
        #[cfg(target_os = "emscripten")]
        {
            self.shown = false;
        }
    }
}

impl Control for VideoView {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx) {
        if let Some(frame) = self.slot.as_ref().and_then(|s| s.lock().unwrap().take()) {
            self.image.replace(image(&frame));
        }
        // The browser: the `<video>`'s picture is a WebGL texture, drawn without a copy.
        #[cfg(target_os = "emscripten")]
        if let Some(t) = platform::texture().filter(|_| self.shown)
            && let Some(gpu) = cx.gpu()
        {
            gpu.reset_gl_state();
            // GL_RGBA8: the page uploads the picture as RGBA bytes.
            let imported = unsafe {
                gpu.import_gl_texture(t.id, drawnui::GlTarget::Texture2D, 0x8058, skia::ISize::new(t.width, t.height), skia::gpu::SurfaceOrigin::TopLeft, skia::ColorType::RGBA8888)
            };
            self.image.replace(imported);
        }
        let image = self.image.borrow();
        let Some(image) = image.as_ref() else { return };
        let r = cx.rect;
        let k = (r.width() / image.width() as f32).min(r.height() / image.height() as f32);
        let (w, h) = (image.width() as f32 * k, image.height() as f32 * k);
        let dst = skia::Rect::from_xywh(r.left + (r.width() - w) / 2.0, r.top + (r.height() - h) / 2.0, w, h);
        let sampling = skia::SamplingOptions::new(skia::FilterMode::Linear, skia::MipmapMode::None);
        cx.canvas.draw_image_rect_with_sampling_options(image, None, dst, sampling, &skia::Paint::default());
    }
}

// ---------------------------------------------------------------- the timeline

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grip {
    Start,
    End,
    Head,
}

/// Pictures along the video, the kept part framed between two handles, the frame shown as a line.
/// Drag a handle to move the start or the end, click or drag elsewhere to move through the video.
#[derive(Default)]
pub struct Timeline {
    duration: i64,
    frame: i64,
    start: i64,
    end: i64,
    position: i64,
    thumbs: Vec<skia::Image>,
    /// The size last painted, pixels, and pixels per point.
    size: Cell<(f32, f32, f32)>,
    /// The painted rect's left edge: gesture and cursor points come in the space of `PaintCx::rect`,
    /// so this is subtracted to get x from the control's own left.
    left: Cell<f32>,
    drag: Option<Grip>,
    /// Where on the handle it was taken: pixels from the edge it moves, so it never jumps.
    grab: f32,
    hover: Option<Grip>,
}

impl Timeline {
    /// The handle's width and the track's left and right, pixels.
    fn track(&self) -> (f32, f32, f32) {
        let (w, _, s) = self.size.get();
        let grip = 12.0 * s;
        (grip, grip, (w - grip).max(grip + 1.0))
    }

    fn x(&self, t: i64) -> f32 {
        let (_, x0, x1) = self.track();
        x0 + (x1 - x0) * (t as f64 / self.duration.max(1) as f64) as f32
    }

    fn time(&self, x: f32) -> i64 {
        let (_, x0, x1) = self.track();
        (((x - x0) / (x1 - x0)).clamp(0.0, 1.0) as f64 * self.duration as f64) as i64
    }

    fn grip_at(&self, x: f32) -> Grip {
        let (grip, _, _) = self.track();
        let (xs, xe) = (self.x(self.start), self.x(self.end));
        if x >= xs - grip * 1.5 && x <= xs + grip * 0.5 {
            Grip::Start
        } else if x >= xe - grip * 0.5 && x <= xe + grip * 1.5 {
            Grip::End
        } else {
            Grip::Head
        }
    }
}

impl Control for Timeline {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn receives_hover(&self) -> bool {
        true
    }

    fn cursor(&self, local: skia::Point) -> Option<Cursor> {
        if self.duration == 0 {
            return None;
        }
        Some(match self.grip_at(local.x - self.left.get()) {
            Grip::Head => Cursor::Pointer,
            _ => Cursor::ResizeLeftRight,
        })
    }

    fn accessibility_role(&self) -> Option<&'static str> {
        Some(Aria::SLIDER)
    }

    fn accessibility_label(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(tr("Timeline").into())
    }

    fn accessibility_value(&self) -> Option<drawnui::AccessibilityValue> {
        (self.duration > 0).then(|| drawnui::AccessibilityValue {
            now: self.position as f64 / SECOND as f64,
            min: 0.0,
            max: self.duration as f64 / SECOND as f64,
            step: self.frame as f64 / SECOND as f64,
            text: time_text(self.position),
        })
    }

    fn paint(&self, cx: &mut PaintCx) {
        let r = cx.rect;
        self.size.set((r.width(), r.height(), cx.scale));
        self.left.set(r.left);
        let canvas = cx.canvas;
        let s = cx.scale;
        let (grip, x0, x1) = self.track();
        let (top, bottom) = (r.top + 6.0 * s, r.bottom - 6.0 * s);
        let track = skia::Rect::new(r.left + x0, top, r.left + x1, bottom);
        let mut paint = skia::Paint::default();
        paint.set_anti_alias(true);
        paint.set_color(skia::Color::from_argb(255, 18, 20, 25));
        canvas.draw_round_rect(track, 4.0 * s, 4.0 * s, &paint);
        if self.duration == 0 {
            return;
        }
        // The pictures, whole and at the video's shape: as many slots as the track's size holds,
        // each showing the picture made nearest its middle. The track may be wider or narrower,
        // taller or thinner than the pictures were asked for (a resized window, a phone).
        if let Some(first) = self.thumbs.first() {
            canvas.save();
            canvas.clip_rrect(skia::RRect::new_rect_xy(track, 4.0 * s, 4.0 * s), None, true);
            let aspect = first.width() as f32 / first.height().max(1) as f32;
            let slot = (track.height() * aspect).max(1.0);
            let count = (track.width() / slot).ceil().max(1.0) as usize;
            let len = self.thumbs.len();
            for j in 0..count {
                let middle = ((j as f32 + 0.5) * slot / track.width()).clamp(0.0, 1.0);
                let image = &self.thumbs[((middle * len as f32) as usize).min(len - 1)];
                let dst = skia::Rect::from_xywh(track.left + j as f32 * slot, track.top, slot + 0.5, track.height());
                canvas.draw_image_rect(image, None, dst, &skia::Paint::default());
            }
            canvas.restore();
        }
        let (xs, xe) = (r.left + self.x(self.start), r.left + self.x(self.end));
        // What is left out, dimmed.
        paint.set_color(skia::Color::from_argb(165, 0, 0, 0));
        canvas.draw_rect(skia::Rect::new(track.left, top, xs, bottom), &paint);
        canvas.draw_rect(skia::Rect::new(xe, top, track.right, bottom), &paint);
        // The kept part's frame and its two handles.
        let color = |g: Grip| if self.hover == Some(g) || self.drag == Some(g) { ACCENT_HOVER } else { ACCENT };
        paint.set_style(skia::PaintStyle::Stroke);
        paint.set_stroke_width(2.0 * s);
        paint.set_color(ACCENT);
        canvas.draw_rect(skia::Rect::new(xs, top + s, xe, bottom - s), &paint);
        paint.set_style(skia::PaintStyle::Fill);
        for (g, rect) in [
            (Grip::Start, skia::Rect::new(xs - grip, top, xs, bottom)),
            (Grip::End, skia::Rect::new(xe, top, xe + grip, bottom)),
        ] {
            paint.set_color(color(g));
            canvas.draw_round_rect(rect, 3.0 * s, 3.0 * s, &paint);
            paint.set_color(skia::Color::from_argb(160, 40, 30, 10));
            let cx_ = rect.center_x();
            canvas.draw_round_rect(skia::Rect::new(cx_ - 1.0 * s, rect.center_y() - 8.0 * s, cx_ + 1.0 * s, rect.center_y() + 8.0 * s), s, s, &paint);
        }
        // The frame shown.
        let xp = r.left + self.x(self.position + self.frame / 2);
        paint.set_color(skia::Color::WHITE);
        canvas.draw_rect(skia::Rect::new(xp - s, r.top + 2.0 * s, xp + s, r.bottom - 2.0 * s), &paint);
        canvas.draw_circle((xp, r.top + 4.0 * s), 4.0 * s, &paint);
    }

    fn on_gesture(&mut self, cx: &mut GestureCx, g: &Gesture) -> Handled {
        if self.duration == 0 {
            return Handled::No;
        }
        let x = cx.point.x - self.left.get();
        match g.kind {
            GestureKind::Pointer | GestureKind::PointerEnter => {
                let hover = Some(self.grip_at(x)).filter(|g| *g != Grip::Head);
                if hover != self.hover {
                    self.hover = hover;
                    cx.invalidate(Dirty::DRAW);
                }
                return Handled::No;
            }
            GestureKind::Down => {
                let grip = self.grip_at(x);
                self.drag = Some(grip);
                self.grab = match grip {
                    Grip::Start => x - self.x(self.start),
                    Grip::End => x - self.x(self.end),
                    Grip::Head => 0.0,
                };
                if grip != Grip::Head {
                    cx.cx().postpone_before_draw(|app: &mut App, _cx| remember(app));
                }
            }
            GestureKind::Panning => {}
            GestureKind::Up => {
                if self.drag.take().is_some_and(|g| g != Grip::Head) {
                    cx.cx().postpone_before_draw(|app: &mut App, _cx| commit(app));
                }
                cx.invalidate(Dirty::DRAW);
                return Handled::Yes;
            }
            _ => return Handled::No,
        }
        let t = self.time(x - self.grab);
        match self.drag {
            Some(Grip::Start) => cx.cx().postpone_before_draw(move |app: &mut App, cx| set_start(app, cx, t)),
            // The end handle sits after the last frame kept.
            Some(Grip::End) => {
                let last = t - self.frame;
                cx.cx().postpone_before_draw(move |app: &mut App, cx| set_end(app, cx, last))
            }
            _ => cx.cx().postpone_before_draw(move |app: &mut App, cx| {
                if let Some(c) = &app.cutter.cut
                    && c.player.playing()
                {
                    c.player.pause();
                }
                seek(app, cx, t - app.cutter.cut.as_ref().map_or(0, |c| c.info.frame / 2));
            }),
        }
        cx.invalidate(Dirty::DRAW);
        Handled::Yes
    }
}
