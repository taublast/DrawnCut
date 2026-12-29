//! The app: its state, what each event does, and the faces of its one window: the picker over a
//! monitor, the recording bar beside the area, the Settings and About panels. Platform-neutral; the
//! OS work goes through `platform`.

use crate::cutter;
use crate::picker::Picker;
use crate::platform::{self, Monitor, RecordOptions, Recorder, WindowMode};
use crate::selection::{self, RectI};
use crate::i18n::{self, tr, trf};
use crate::settings::{self, Settings};
use crate::tray;
use drawnui::prelude::*;
use std::path::PathBuf;
use std::sync::Mutex;

pub const TITLE: &str = "DrawnCut";

// Palette: dark surface, light text, the record red.
pub(crate) const SURFACE: Color = Color::from_rgb(28, 31, 38);
pub(crate) const TEXT: Color = Color::from_rgb(236, 238, 242);
pub(crate) const MUTED: Color = Color::from_rgb(154, 161, 173);
const RED: Color = Color::from_rgb(229, 72, 77);
const RED_HOVER: Color = Color::from_rgb(240, 102, 106);
const ORANGE: Color = Color::from_rgb(242, 133, 40);
const ORANGE_HOVER: Color = Color::from_rgb(250, 156, 74);
/// drawncut.com's brand yellow (#f5b93a).
pub(crate) const YELLOW: Color = Color::from_rgb(245, 185, 58);
pub(crate) const YELLOW_HOVER: Color = Color::from_rgb(250, 202, 98);
/// Text on the yellow.
pub(crate) const ON_YELLOW: Color = Color::from_rgb(26, 22, 12);
const CHIP: Color = Color::from_argb(20, 255, 255, 255);
const MUTED_DOTS: Color = Color::from_rgb(120, 126, 140);
const CHIP_HOVER: Color = Color::from_argb(46, 255, 255, 255);
const ROW: Color = Color::from_argb(0, 255, 255, 255);
const ROW_HOVER: Color = Color::from_argb(14, 255, 255, 255);
const LINK: Color = Color::from_rgb(120, 170, 255);
/// Status that went well ("Saved as …", "Saved!") and status that failed.
pub(crate) const GREEN: Color = Color::from_rgb(98, 212, 132);
pub(crate) const ERROR: Color = Color::from_rgb(255, 128, 120);
/// A chosen option: the checkboxes' blue.
pub(crate) const CHOSEN: Color = Color::from_rgb(64, 120, 230);
pub(crate) const CHOSEN_HOVER: Color = Color::from_rgb(88, 140, 240);
const FRAME_RECORDING: (u8, u8, u8) = (229, 72, 77);
const FRAME_WAITING: (u8, u8, u8) = (140, 146, 158);

/// Recording bar and About panel sizes, points.
const BAR: (f32, f32) = (340.0, 44.0);
const PANEL: (f32, f32) = (420.0, 420.0);
const WELCOME_PANEL: (f32, f32) = (520.0, 310.0);
const SETTINGS_PANEL: (f32, f32) = (540.0, 640.0);
/// The language menu's width, points.
const LANGUAGE_MENU_WIDTH: f32 = 200.0;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    #[default]
    Idle,
    Picking,
    /// 3, 2, 1 before the recording starts (Settings: countdown).
    Countdown,
    Recording,
    Saving,
    Saved,
    Failed,
    Settings,
    About,
    /// The first start ever: how to record.
    Welcome,
    /// The cutter window: a video and its timeline.
    Cutter,
    /// The media browser window.
    #[cfg(windows)]
    Browser,
}

/// What reaches the app from the tray, the hotkey and the recording thread.
pub enum Event {
    Record,
    OpenFolder,
    Settings,
    Welcome,
    /// The bar says something else now: its window gets that width.
    BarFits,
    /// The folder picker closed: the folder chosen, None when cancelled.
    Folder(Option<PathBuf>),
    /// Another app took the keyboard from Settings or About: they close.
    PanelLost,
    /// The window's close button or Alt+F4.
    CloseAsked,
    About,
    Exit,
    /// A take's worker ended: its `round`, then the file or why not.
    Finished(u32, Result<PathBuf, String>),
    /// The tray's "Trim video…": the file picker opens.
    CutVideo,
    /// The browser could not open the file it was given.
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    CutError(String),
    /// The tray: the bar back on the last area recorded.
    LastArea,
    /// The file picker closed: the video chosen, None when cancelled.
    VideoChosen(Option<PathBuf>),
    /// Opens this video in the cutter (the bar's Trim).
    Cut(PathBuf),
    /// The cutter's player has a new picture or stopped.
    CutFrame,
    /// A cutter button doing what its key does ("Space", "KeyI").
    CutKey(&'static str),
    /// The timeline's pictures of this video are ready.
    Thumbs(PathBuf, Vec<platform::Frame>),
    CutProgress(f32),
    /// The browser was given a video while a trim is being saved.
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    CutBusy,
    CutSaved(Result<PathBuf, String>),
    /// GitHub's list of releases ("" when it could not be read).
    Releases(String),
    /// From the waiting bar: pick another area for the next take.
    NewArea,
    /// The tray's or About's download of the newer version.
    GetUpdate,
    /// The media browser's.
    #[cfg(windows)]
    Browse(crate::browser::Msg),
}

static INBOX: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<(Waker, ControlId)>> = Mutex::new(None);

/// From any thread: queues the event and wakes the UI thread.
pub fn post(event: Event) {
    INBOX.lock().unwrap().push(event);
    if let Some((waker, mailbox)) = &*WAKE.lock().unwrap() {
        waker.invalidate(*mailbox, Dirty::APPLY);
    }
}

#[derive(Default)]
pub struct App {
    pub mode: Mode,
    /// The timer that stands in for frames while the window is minimized.
    #[cfg(windows)]
    minimized: Option<AnimationId>,
    /// A newer version on GitHub, None while there is none (or the checks are off).
    pub(crate) update: Option<crate::update::Update>,
    /// Help > Check for updates asked: the answer shows in the trim window.
    pub(crate) update_asked: bool,
    /// The canvas is short (a phone held sideways): the empty trim window keeps only its title and button.
    pub(crate) short: bool,
    pub(crate) menu: crate::menu::MenuState,
    mailbox: Handle<Mailbox>,
    placer: Handle<Placer>,
    /// The ring that ripples out of the record dot when the bar appears.
    halo: Handle<SkiaShape>,
    picker: Handle<Picker>,
    monitor: Option<Monitor>,
    /// The window that had the keyboard before the picker took it.
    previous: isize,
    recorder: Option<Recorder>,
    saved: Option<PathBuf>,
    /// Size of the area under the mouse while picking ("1280 × 720").
    pub size_info: String,
    elapsed: String,
    /// How long the take under way is.
    message: String,
    /// What the waiting bar says: "Saved", "Cancelled".
    note: &'static str,
    pub settings: Settings,
    starts_with_os: bool,
    /// Settings is waiting for the new hotkey to be pressed.
    capturing: bool,
    /// A trim window key waiting for its new key (Settings, Keys).
    pub(crate) capturing_key: Option<CutKey>,
    /// About or Settings over the trim window, which stays open under it.
    pub(crate) overlay: Option<Mode>,
    /// Settings' page: 0 General, 1 Keys; the page tab under the mouse.
    settings_tab: u8,
    hovered_tab: Option<u8>,
    /// Why the last change in Settings did not take.
    settings_error: String,
    /// The area picked, kept through the countdown.
    area: Option<RectI>,
    /// The bar waited on its area when the cutter opened: closing the cutter brings it back.
    pub(crate) bar_before_cutter: bool,
    /// The bar's area frame stays up for the next take (Settings: Keep last selection, the tray's Last area).
    area_kept: bool,
    /// Seconds left in the countdown.
    count: u32,
    /// Bumps with every recording, so an old timer or worker never acts on a newer one.
    round: u32,
    /// The area of the take under way, desktop pixels: it becomes Last area once the take is saved.
    take_area: Option<RectI>,
    /// Holds the faces; a language change builds them again in it.
    pub(crate) faces: Handle<SkiaLayout>,
    /// The Language row's chip, where its menu opens.
    language_chip: Handle<SkiaShape>,
    popup: Option<PopupId>,
    pub cutter: cutter::Cutter,
    #[cfg(windows)]
    pub(crate) browser: crate::browser::Browser,
    /// The picker was opened from the browser: Esc there goes back to it.
    #[cfg(windows)]
    browser_after_pick: bool,
    /// The window's content size, points.
    #[cfg(windows)]
    pub(crate) canvas: Size,
}

fn handle(app: &mut App, cx: &mut Cx, event: Event) {
    match event {
        // The current hotkey pressed while Settings waits for a new one: nothing changes.
        Event::Record if app.capturing => {
            app.capturing = false;
            clear_error(app);
        }
        Event::NewArea => {
            begin_pick(app, cx);
        }
        Event::Record => match app.mode {
            Mode::Picking => cancel_pick(app, cx),
            Mode::Countdown => cancel(app),
            Mode::Recording => stop(app),
            Mode::Saving => {}
            // The bar waits for the next take: the hotkey records the kept area again, or picks one.
            Mode::Saved if app.area_kept => record_area(app, cx),
            Mode::Saved => {
                begin_pick(app, cx);
            }
            // The picker first: the video stays open when no screenshot could be taken.
            Mode::Cutter => {
                if begin_pick(app, cx) {
                    drop_windows(app, cx);
                }
            }
            #[cfg(windows)]
            Mode::Browser => {
                if begin_pick(app, cx) {
                    drop_windows(app, cx);
                    app.browser_after_pick = true;
                }
            }
            _ => {
                begin_pick(app, cx);
            }
        },
        #[cfg(windows)]
        Event::Browse(msg) => crate::browser::handle(app, cx, msg),
        #[cfg(windows)]
        Event::OpenFolder => crate::browser::handle(app, cx, crate::browser::Msg::Open(None)),
        #[cfg(not(windows))]
        Event::OpenFolder => {
            let _ = std::fs::create_dir_all(&app.settings.folder);
            platform::open_path(&app.settings.folder);
        }
        Event::Settings => show_panel(app, cx, Mode::Settings, SETTINGS_PANEL),
        Event::Welcome => show_panel(app, cx, Mode::Welcome, WELCOME_PANEL),
        Event::BarFits => fit_bar(app, cx),
        Event::Folder(Some(folder)) => {
            app.settings.folder = folder;
            app.settings.save();
        }
        Event::Folder(None) => {}
        // Settings and About stay open when another window takes the keyboard: they close only
        // by their own buttons, Escape or the title bar.
        Event::PanelLost => {}
        Event::CloseAsked => match app.mode {
            Mode::About | Mode::Settings | Mode::Welcome => dismiss(app),
            Mode::Cutter if app.overlay.is_some() => dismiss(app),
            Mode::Cutter => close_cutter(app, cx),
            #[cfg(windows)]
            Mode::Browser if app.overlay.is_some() => dismiss(app),
            #[cfg(windows)]
            Mode::Browser => close_browser(app, cx),
            Mode::Picking => cancel_pick(app, cx),
            _ => {}
        },
        Event::About => show_panel(app, cx, Mode::About, PANEL),
        Event::Releases(json) => {
            // A failed check keeps what the last one found.
            if !json.is_empty() {
                app.update = crate::update::newer(&json, env!("CARGO_PKG_VERSION"), crate::update::ASSET);
                tray::show_update(app.update.as_ref().map(|u| u.version.as_str()));
            }
            if std::mem::take(&mut app.update_asked) {
                app.cutter.note_tone = if json.is_empty() { crate::cutter::Tone::Bad } else { crate::cutter::Tone::Plain };
                app.cutter.note = match &app.update {
                    _ if json.is_empty() => tr("Could not reach GitHub").to_string(),
                    Some(update) => trf("DrawnCut {version} is out: Help, Download", &[("version", &update.version)]),
                    None => tr("DrawnCut is up to date").to_string(),
                };
            }
        }
        Event::GetUpdate => {
            if let Some(update) = &app.update {
                cx.open_url(&update.url);
            }
        }
        Event::LastArea if !busy(app) => {
            #[cfg(windows)]
            let open = matches!(app.mode, Mode::Cutter | Mode::Browser);
            #[cfg(not(windows))]
            let open = app.mode == Mode::Cutter;
            if open {
                drop_windows(app, cx);
            }
            bar_again(app, cx);
        }
        Event::LastArea => {}
        Event::Exit => {
            platform::hide_area_frame();
            if let Some(recorder) = app.recorder.take() {
                // A countdown never started the take: nothing of it is kept.
                if app.mode == Mode::Countdown {
                    recorder.cancel();
                }
                recorder.finish();
            }
            cutter::wait_for_writer(app);
            cx.close_app();
        }
        Event::Finished(round, result) => finished(app, cx, round, result),
        Event::CutVideo if !busy(app) => cutter::choose(app),
        Event::CutVideo => {}
        Event::VideoChosen(Some(path)) | Event::Cut(path) => cutter::open(app, cx, &path),
        Event::VideoChosen(None) => {}
        Event::CutFrame => cutter::frame(app, cx),
        Event::CutError(e) => cutter::failed(app, &e),
        Event::CutKey(key) => {
            if app.mode == Mode::Cutter {
                cutter::act(app, cx, key, false);
            }
        }
        Event::Thumbs(path, frames) => cutter::thumbs(app, cx, path, frames),
        Event::CutProgress(done) => cutter::progress(app, done),
        Event::CutBusy => cutter::busy(app),
        Event::CutSaved(result) => cutter::saved(app, result),
    }
}

/// The picker over the monitor under the mouse; false when no screenshot of it could be taken.
fn begin_pick(app: &mut App, cx: &mut Cx) -> bool {
    let monitor = platform::monitor_at_cursor();
    let Some(shot) = platform::screenshot(&monitor) else { return false };
    // A new area replaces the one the bar waited on: its frame goes.
    platform::hide_area_frame();
    if !matches!(app.mode, Mode::About | Mode::Settings | Mode::Welcome) {
        app.previous = platform::foreground();
    }
    // Nothing of a card or a key being set stays over the picker.
    app.overlay = None;
    app.capturing = false;
    app.capturing_key = None;
    if let Some(mut picker) = cx.get_mut(app.picker) {
        let (x, y) = platform::cursor_position();
        picker.control_mut().start(
            shot,
            monitor.scale,
            platform::window_rects(&monitor),
            (x - monitor.rect.x, y - monitor.rect.y),
            app.settings.aspect,
        );
        picker.mark(Dirty::DRAW);
    }
    #[cfg(windows)]
    {
        app.browser_after_pick = false;
    }
    app.monitor = Some(monitor);
    app.size_info.clear();
    app.mode = Mode::Picking;
    show(app, cx, monitor.rect, WindowMode::Picker);
    true
}

pub fn cancel_pick(app: &mut App, cx: &mut Cx) {
    end_pick(app, cx);
    app.mode = Mode::Idle;
    platform::park_window();
    #[cfg(windows)]
    if std::mem::take(&mut app.browser_after_pick) {
        return crate::browser::handle(app, cx, crate::browser::Msg::Open(None));
    }
    platform::set_foreground(app.previous);
}

fn end_pick(app: &mut App, cx: &mut Cx) {
    if let Some(mut picker) = cx.get_mut(app.picker) {
        picker.control_mut().clear();
        picker.mark(Dirty::DRAW);
    }
}

/// A drag in the picker whose mouse events stopped, as another window took the keyboard: the mouse
/// itself is read until the button is let go, so the area drawn is always recorded.
#[cfg(windows)]
pub fn follow_drag(app: &mut App, cx: &mut Cx) {
    let (Mode::Picking, Some(m)) = (app.mode, app.monitor) else { return };
    let (x, y) = platform::cursor_position();
    let held = platform::mouse_held();
    let Some(mut picker) = cx.get_mut(app.picker) else { return };
    picker.control_mut().drag_to((x - m.rect.x, y - m.rect.y));
    let done = if held { None } else { picker.control_mut().release() };
    picker.mark(Dirty::DRAW);
    drop(picker);
    if let Some((area, monitor)) = done {
        picked(app, cx, area, monitor);
    } else if held {
        cx.after(app.mailbox, 16.0, follow_drag);
    }
}

/// The picker let go over `area` (monitor pixels): record it, or say why not.
pub fn picked(app: &mut App, cx: &mut Cx, area: RectI, monitor_area: RectI) {
    if app.monitor.is_none() || app.mode != Mode::Picking {
        return;
    }
    let Some(area) = selection::finish(area, monitor_area) else {
        app.size_info = trf("Too small: at least {size} × {size} pixels", &[("size", &selection::MIN_SIDE.to_string())]);
        return;
    };
    end_pick(app, cx);
    platform::park_window();
    platform::set_foreground(app.previous);
    app.area = Some(area);
    record_area(app, cx);
}

/// Records `app.area`: the area just picked, or the same one again from the waiting bar.
fn record_area(app: &mut App, cx: &mut Cx) {
    let Some(area) = app.area else { return };
    if let Some(m) = app.monitor {
        app.take_area = Some(RectI::new(m.rect.x + area.x, m.rect.y + area.y, area.w, area.h));
    }
    app.round += 1;
    app.count = 3;
    app.mode = if app.settings.countdown { Mode::Countdown } else { Mode::Recording };
    show_bar(app, cx, area);
    // With the countdown the encoder starts now and is ready when it ends.
    app.recorder = start_recorder(app, app.settings.countdown);
    if app.recorder.is_none() {
        return;
    }
    if app.settings.countdown {
        count_down(app, cx, app.round);
    } else {
        recording(app, cx);
    }
}

/// One second per number, then the recording starts.
fn count_down(app: &mut App, cx: &mut Cx, round: u32) {
    cx.after(app.mailbox, 1000.0, move |app: &mut App, cx| {
        if app.mode != Mode::Countdown || app.round != round {
            return;
        }
        app.count -= 1;
        if app.count == 0 {
            if let Some(recorder) = &app.recorder {
                recorder.go();
            }
            recording(app, cx);
        } else {
            count_down(app, cx, round);
        }
    });
}

fn start_recorder(app: &App, armed: bool) -> Option<Recorder> {
    let (Some(monitor), Some(area)) = (app.monitor, app.area) else { return None };
    let folder = app.settings.folder.clone();
    let _ = std::fs::create_dir_all(&folder);
    // A file of its own for every take, also two started in the same second.
    let stamp = platform::file_stamp();
    let path = (1..)
        .map(|n| folder.join(if n == 1 { format!("{TITLE} {stamp}.mp4") } else { format!("{TITLE} {stamp} {n}.mp4") }))
        .find(|p| !p.exists())
        .unwrap();
    let round = app.round;
    let options = RecordOptions {
        sound: app.settings.sound,
        cursor: app.settings.cursor,
    };
    Some(Recorder::start(&monitor, area, options, armed, path, move |result| post(Event::Finished(round, result))))
}

/// The bar turns to the recording clock.
fn recording(app: &mut App, cx: &mut Cx) {
    app.elapsed = "00:00".into();
    app.mode = Mode::Recording;
    pulse(app, cx);
    tick(app, cx, app.round);
}

/// The red frame around the area, and the bar on the side of it with room (`selection::bar_position`).
fn show_bar(app: &App, cx: &mut Cx, area: RectI) {
    let Some(m) = app.monitor else { return };
    let local = RectI::new(0, 0, m.rect.w, m.rect.h);
    let (_, line) = selection::frame(area, local, m.scale);
    frame_color(app, FRAME_RECORDING);
    let size = ((bar_width(app) * m.scale).round() as i32, (BAR.1 * m.scale).round() as i32);
    let work = RectI::new(m.work.x - m.rect.x, m.work.y - m.rect.y, m.work.w, m.work.h);
    let (x, y) = selection::bar_position(area, size, work, (8.0 * m.scale) as i32 + line);
    show(app, cx, RectI::new(m.rect.x + x, m.rect.y + y, size.0, size.1), WindowMode::Bar);
}

/// The bar as wide as what it says now: its left end stays where it is while the screen has room.
fn fit_bar(app: &App, cx: &mut Cx) {
    #[cfg(windows)]
    if let (true, Some(m), Some(at)) = (on_bar(app.mode), app.monitor, platform::bar_rect()) {
        let width = (bar_width(app) * m.scale).round() as i32;
        if width != at.w {
            let work = platform::monitor_at(at.x + at.w / 2, at.y + at.h / 2).work;
            show(app, cx, RectI::new(at.x.min(work.right() - width).max(work.x), at.y, width, at.h), WindowMode::Bar);
        }
    }
    // ponytail: other systems keep one width for all it can say; give them `bar_rect` to follow it too.
    #[cfg(not(windows))]
    let _ = (app, cx);
}

#[cfg(windows)]
fn on_bar(mode: Mode) -> bool {
    matches!(mode, Mode::Countdown | Mode::Recording | Mode::Saving | Mode::Saved | Mode::Failed)
}

/// The frame around the area in `rgb`: red while recording, gray while the bar waits.
fn frame_color(app: &App, rgb: (u8, u8, u8)) {
    let (Some(m), Some(area)) = (app.monitor, app.area) else { return };
    let (outer, line) = selection::frame(area, RectI::new(0, 0, m.rect.w, m.rect.h), m.scale);
    platform::show_area_frame(RectI::new(m.rect.x + outer.x, m.rect.y + outer.y, outer.w, outer.h), line, rgb);
}

/// Three ripples out of the record dot as the bar appears, so the eye finds it; then still.
fn pulse(app: &App, cx: &mut Cx) {
    let halo = app.halo;
    cx.animate(halo, 2400.0, easing::linear, move |t, cx| {
        let phase = (t * 3.0).fract();
        let (scale, opacity) = if t >= 1.0 {
            (1.0, 0.0)
        } else {
            (1.0 + 1.6 * (1.0 - (1.0 - phase) * (1.0 - phase)), 0.75 * (1.0 - phase))
        };
        if let Some(mut ring) = cx.get_mut(halo) {
            ring.set_scale(scale);
            ring.set_opacity(opacity);
        }
    });
}

/// The recording clock, twice a second while recording.
fn tick(app: &mut App, cx: &mut Cx, round: u32) {
    if app.mode != Mode::Recording || app.round != round {
        return;
    }
    if let Some(recorder) = &app.recorder {
        let s = recorder.elapsed().as_secs();
        app.elapsed = if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{:02}:{:02}", s / 60, s % 60)
        };
    }
    cx.after(app.mailbox, 500.0, move |app: &mut App, cx| tick(app, cx, round));
}

fn stop(app: &mut App) {
    app.area_kept = app.settings.keep_area;
    if app.area_kept {
        frame_color(app, FRAME_WAITING);
    } else {
        platform::hide_area_frame();
    }
    if let Some(recorder) = &app.recorder {
        recorder.stop();
        app.mode = Mode::Saving;
    }
}

/// Drops the take: the bar waits for the next one when it stays after recordings, else all goes.
fn cancel(app: &mut App) {
    if let Some(recorder) = &app.recorder {
        recorder.cancel();
    }
    if app.settings.keep_area {
        app.area_kept = true;
        // The take is gone: the bar must not offer the previous recording's Trim, Share, Folder.
        app.saved = None;
        app.note = tr("Cancelled");
        app.mode = Mode::Saved;
        post(Event::BarFits);
        frame_color(app, FRAME_WAITING);
    } else {
        platform::hide_area_frame();
        app.mode = Mode::Idle;
        platform::park_window();
    }
}

fn finished(app: &mut App, cx: &mut Cx, round: u32, result: Result<PathBuf, String>) {
    // An older take ending (cancelled, then a new one started at once): it owns nothing here.
    if round != app.round {
        return;
    }
    app.recorder = None;
    match (app.mode, &result) {
        (Mode::Saving, _) => {}
        // The worker failed before Stop (encoder, disk, permission): say so, never a frozen clock.
        (Mode::Countdown | Mode::Recording, Err(_)) => {}
        // Cancelled from the bar: already handled.
        _ => return,
    }
    match result {
        // The bar always stays after a take, with Trim, until it is closed or a new take starts.
        Ok(path) => {
            if let Some(area) = app.take_area
                && app.settings.last_area != Some(area)
            {
                app.settings.last_area = Some(area);
                app.settings.save();
            }
            tray::set_last_area(app.settings.last_area.is_some());
            app.saved = Some(path);
            app.note = tr("Saved!");
            app.mode = Mode::Saved;
            fit_bar(app, cx);
            return;
        }
        Err(e) => {
            platform::hide_area_frame();
            app.message = trf("Not recorded: {error}", &[("error", &e)]);
            app.mode = Mode::Failed;
            fit_bar(app, cx);
        }
    }
    let round = app.round;
    cx.after(app.mailbox, 10_000.0, move |app: &mut App, _cx| {
        if app.round == round && app.mode == Mode::Failed {
            dismiss(app);
        }
    });
}

/// The bar waiting on the last area recorded, as after a take: the tray's "Last area" and the
/// cutter closing when it was opened from the bar. Without a last area: pick one.
fn bar_again(app: &mut App, cx: &mut Cx) {
    let Some(r) = app.settings.last_area else {
        begin_pick(app, cx);
        return;
    };
    let m = platform::monitor_at(r.x + r.w / 2, r.y + r.h / 2);
    let area = RectI::new(r.x - m.rect.x, r.y - m.rect.y, r.w, r.h);
    // The monitor it was on is gone or smaller now: pick a new area.
    if area.x < 0 || area.y < 0 || area.x + area.w > m.rect.w || area.y + area.h > m.rect.h {
        begin_pick(app, cx);
        return;
    }
    app.overlay = None;
    app.capturing = false;
    app.capturing_key = None;
    app.monitor = Some(m);
    app.area = Some(area);
    app.note = "";
    app.saved = None;
    app.mode = Mode::Saved;
    app.area_kept = true;
    show_bar(app, cx, area);
    frame_color(app, FRAME_WAITING);
}

/// A take uses the window next: the trim window and the browser close, and none of them comes back.
fn drop_windows(app: &mut App, cx: &mut Cx) {
    cutter::close(app, cx);
    app.bar_before_cutter = false;
    #[cfg(windows)]
    {
        crate::browser::close(app, cx);
        app.browser.over_cutter = false;
        app.browser.under_cutter = false;
    }
}

/// Closes the cutter; the browser or the bar comes back when the cutter was opened from it.
pub(crate) fn close_cutter(app: &mut App, cx: &mut Cx) {
    app.overlay = None;
    cutter::close(app, cx);
    #[cfg(windows)]
    if std::mem::take(&mut app.browser.under_cutter) {
        show_browser(app, cx);
        return;
    }
    back_to_bar(app, cx);
}

/// The browser window over everything else; false while a take is under way.
#[cfg(windows)]
pub(crate) fn show_browser(app: &mut App, cx: &mut Cx) -> bool {
    if busy(app) {
        return false;
    }
    app.overlay = None;
    app.capturing = false;
    app.capturing_key = None;
    if app.mode == Mode::Browser {
        platform::bring_to_front();
        return true;
    }
    if app.mode == Mode::Cutter {
        // Its video waits under the browser with its marks.
        cutter::pause(app, cx);
        app.browser.over_cutter = app.cutter.cut.is_some();
        app.browser.under_cutter = false;
    } else if app.mode == Mode::Saved {
        app.bar_before_cutter = true;
    }
    platform::hide_area_frame();
    let m = platform::monitor_at_cursor();
    // Never larger than the screen it opens on.
    let size = crate::browser::SIZE;
    let (w, h) = (((size.0 * m.scale).round() as i32).min(m.work.w - 40), ((size.1 * m.scale).round() as i32).min(m.work.h - 80));
    app.monitor = Some(m);
    app.mode = Mode::Browser;
    show(app, cx, RectI::new(m.work.x + (m.work.w - w) / 2, m.work.y + (m.work.h - h) / 2, w, h), WindowMode::Window(tr("DrawnCut Media Browser")));
    true
}

/// Closes the browser: back to the trim window or the bar it was opened from.
#[cfg(windows)]
pub(crate) fn close_browser(app: &mut App, cx: &mut Cx) {
    app.overlay = None;
    crate::browser::close(app, cx);
    if std::mem::take(&mut app.browser.over_cutter) && app.cutter.cut.is_some() {
        show_cutter(app, cx);
    } else {
        back_to_bar(app, cx);
    }
}

/// The file in its folder: the media browser on Windows, the system's own elsewhere.
pub(crate) fn show_file(path: &std::path::Path) {
    #[cfg(windows)]
    post(Event::Browse(crate::browser::Msg::Open(Some(path.to_path_buf()))));
    #[cfg(not(windows))]
    platform::reveal(path);
}

/// The bar when the window closed was opened from it, else nothing stays on screen.
fn back_to_bar(app: &mut App, cx: &mut Cx) {
    if std::mem::take(&mut app.bar_before_cutter) {
        // The bar as it was: its recording's Trim, Share and Folder, and Keep last selection's way.
        let (saved, note) = (app.saved.take(), std::mem::take(&mut app.note));
        bar_again(app, cx);
        if app.mode == Mode::Saved {
            app.saved = saved;
            app.note = note;
            app.area_kept = app.settings.keep_area;
            if !app.area_kept {
                platform::hide_area_frame();
            }
            fit_bar(app, cx);
        }
    } else {
        dismiss(app);
    }
}

pub(crate) fn dismiss(app: &mut App) {
    app.capturing = false;
    app.capturing_key = None;
    clear_error(app);
    // Over the trim window: only the card goes.
    if app.overlay.take().is_some() {
        return;
    }
    platform::hide_area_frame();
    app.mode = Mode::Idle;
    platform::park_window();
}

/// A take is under way: nothing else may take the window.
/// Settings' warning line goes, except the one that still holds: the hotkey no app gave us.
fn clear_error(app: &mut App) {
    app.settings_error.clear();
    #[cfg(not(target_os = "emscripten"))]
    if tray::hotkey().is_none() {
        app.settings_error = trf("{key} is used by another app: choose another hotkey", &[("key", &settings::shown(&app.settings.hotkey))]);
    }
}

fn busy(app: &App) -> bool {
    matches!(app.mode, Mode::Picking | Mode::Countdown | Mode::Recording | Mode::Saving)
}

/// The cutter window, centered on the monitor under the mouse.
pub(crate) fn show_cutter(app: &mut App, cx: &mut Cx) {
    #[cfg(windows)]
    let from_browser = app.mode == Mode::Browser;
    // A video from the tray, not from the browser: the browser is done.
    #[cfg(windows)]
    if from_browser && !app.browser.under_cutter {
        crate::browser::close(app, cx);
        app.browser.over_cutter = false;
    }
    #[cfg(not(windows))]
    let from_browser = false;
    // From the browser: the bar waits for both.
    if app.mode != Mode::Cutter && !from_browser {
        app.bar_before_cutter = app.mode == Mode::Saved;
    }
    platform::hide_area_frame();
    let m = platform::monitor_at_cursor();
    let size = cutter::SIZE;
    let (w, h) = ((size.0 * m.scale).round() as i32, (size.1 * m.scale).round() as i32);
    app.monitor = Some(m);
    app.mode = Mode::Cutter;
    show(
        app,
        cx,
        RectI::new(m.rect.x + (m.rect.w - w) / 2, m.rect.y + (m.rect.h - h) / 2, w, h),
        WindowMode::Window(tr("DrawnCut Trim")),
    );
}

/// Settings or About, centered on the monitor under the mouse; never over a recording.
pub(crate) fn show_panel(app: &mut App, cx: &mut Cx, mode: Mode, size: (f32, f32)) {
    if busy(app) {
        return;
    }
    // Over the trim window or the browser, which keep their videos.
    #[cfg(windows)]
    let over = matches!(app.mode, Mode::Cutter | Mode::Browser);
    #[cfg(not(windows))]
    let over = app.mode == Mode::Cutter;
    if over {
        #[cfg(windows)]
        crate::browser::pause(app, cx);
        crate::menu::leave_bar(app, cx);
        app.overlay = Some(mode);
        // The browser has only the trimmer's keys to set.
        if cfg!(target_os = "emscripten") {
            app.settings_tab = 1;
        }
        app.capturing = false;
        clear_error(app);
        if mode == Mode::Settings {
            app.starts_with_os = platform::starts_with_os();
        }
        // The trim window may be under others (the tray asked): the card comes up with it.
        platform::bring_to_front();
        return;
    }
    if app.mode == Mode::Cutter {
        cutter::close(app, cx);
        app.bar_before_cutter = false;
    }
    let m = platform::monitor_at_cursor();
    let (w, h) = ((size.0 * m.scale).round() as i32, (size.1 * m.scale).round() as i32);
    app.monitor = Some(m);
    app.capturing = false;
    app.capturing_key = None;
    clear_error(app);
    // The bar waiting on its area gives way to the panel: its frame goes with it.
    if app.mode == Mode::Saved {
        platform::hide_area_frame();
        app.area_kept = false;
    }
    if mode == Mode::Settings {
        app.starts_with_os = platform::starts_with_os();
    }
    app.mode = mode;
    show(
        app,
        cx,
        RectI::new(m.rect.x + (m.rect.w - w) / 2, m.rect.y + (m.rect.h - h) / 2, w, h),
        WindowMode::Panel(match mode {
            Mode::Settings => tr("DrawnCut Settings"),
            Mode::About => tr("DrawnCut About"),
            _ => TITLE,
        }),
    );
}

// ---------------------------------------------------------------- the window's content

fn build(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        // Real mouse moves and presses reach the menus before anything else sees them.
        .consume_gestures(|_me, app: &mut App, cx, g| crate::menu::note_pointer(app, g) || crate::menu::note_press(app, cx, g))
        .children((
        Build::new(Mailbox).assign(&mut app.mailbox),
        // Under the faces: it draws nothing, so it must never be the control under the mouse
        // (the tooltips and the hover of the buttons above it).
        Build::new(Placer).fill().assign(&mut app.placer),
        SkiaLayer::new()
            .fill()
            .assign(&mut app.faces)
            .observe(|_me, app: &App| tray::set_busy(busy(app)))
            .children(faces(app)),
    ))
}

/// Everything with text in it, built in the current language.
fn faces(app: &mut App) -> Build<SkiaLayout> {
    #[cfg(windows)]
    let browser = crate::browser::face(app);
    #[cfg(not(windows))]
    let browser: Option<Build<SkiaLayout>> = None;
    SkiaLayer::new()
        .fill()
        .children((picker_face(app), bar_face(app), cutter::face(app), browser, settings_face(app), about_face(), welcome_face(), crate::menu::drawer_layer(app)))
}

/// What a line of the trim window's menus does.
pub(crate) fn run_action(app: &mut App, cx: &mut Cx, action: crate::menu::Action) {
    use crate::menu::Action;
    let key = match action {
        Action::OpenVideo => return cutter::choose(app),
        Action::Save => return cutter::save(app),
        #[cfg(not(target_os = "emscripten"))]
        Action::ShowInFolder => {
            if let Some(p) = &app.cutter.saved {
                show_file(p);
            }
            return;
        }
        #[cfg(not(target_os = "emscripten"))]
        Action::Close => return close_cutter(app, cx),
        #[cfg(windows)]
        Action::Browse => return crate::browser::handle(app, cx, crate::browser::Msg::Open(None)),
        Action::Undo => "Undo",
        Action::Redo => "Redo",
        Action::SetStart => "KeyI",
        Action::SetEnd => "KeyO",
        Action::PlayPause => "Space",
        Action::PreviousFrame => "ArrowLeft",
        Action::NextFrame => "ArrowRight",
        Action::GoToStart => "Home",
        Action::GoToEnd => "End",
        #[cfg(not(target_os = "emscripten"))]
        Action::CheckForUpdates => {
            app.update_asked = true;
            app.cutter.note = tr("Checking for updates…").to_string();
            app.cutter.note_tone = crate::cutter::Tone::Plain;
            crate::update::check_now();
            return;
        }
        #[cfg(not(target_os = "emscripten"))]
        Action::Download => {
            if let Some(update) = &app.update {
                cx.open_url(&update.url);
            }
            return;
        }
        Action::About => return show_panel(app, cx, Mode::About, PANEL),
        Action::Settings => return show_panel(app, cx, Mode::Settings, SETTINGS_PANEL),
        #[cfg(target_os = "emscripten")]
        Action::GetTheApp => return cx.open_url("download"),
    };
    cutter::act(app, cx, key, false);
}

fn shown_in(modes: &'static [Mode]) -> impl Fn(&mut Mut<'_, SkiaLayout>, &App) + 'static {
    move |me, app| me.set_is_visible(modes.contains(&app.mode))
}

fn picker_face(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new().fill().observe(shown_in(&[Mode::Picking])).children((
        Picker::build().fill().assign(&mut app.picker),
        // What a release records, and how: top center, out of the way.
        SkiaShape::new()
            .corner_radius(10)
            .background_color(Color::from_argb(220, 28, 31, 38))
            .padding((14, 8))
            .margin((0, 24, 0, 0))
            .horizontal_options(LayoutOptions::Center)
            .vertical_options(LayoutOptions::Start)
            .children(
                SkiaLabel::new("")
                    .font_size(14)
                    .text_color(TEXT)
                    .accessibility_live(Aria::LIVE_POLITE)
                    .observe(|me, app: &App| {
                        let hint = tr("Click a window or drag an area · Esc to cancel");
                        me.set_text(if app.size_info.is_empty() {
                            hint.to_string()
                        } else {
                            format!("{}  ·  {hint}", app.size_info)
                        });
                    }),
            ),
    ))
}

fn bar_face(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        .background_color(SURFACE)
        .observe(shown_in(&[Mode::Countdown, Mode::Recording, Mode::Saving, Mode::Saved, Mode::Failed]))
        .accessibility_role(Aria::TOOLBAR)
        .accessibility_label(tr("Recording"))
        .children((
            grip(),
            // Recording: the red dot and the clock, Stop, Cancel.
            bar_row(&[Mode::Recording]).children((
                SkiaLayer::new()
                    .width_request(14)
                    .height_request(30)
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_label(tr("Recording"))
                    .children((
                        SkiaShape::new()
                            .shape_type(ShapeType::Circle)
                            .width_request(10)
                            .height_request(10)
                            .background_color(RED)
                            .opacity(0.0)
                            .center()
                            .assign(&mut app.halo),
                        SkiaShape::new()
                            .shape_type(ShapeType::Circle)
                            .width_request(10)
                            .height_request(10)
                            .background_color(RED)
                            .center(),
                    )),
                SkiaLabel::new("00:00")
                    .font_size(15)
                    // Open Sans centers its line box 0.5 pt below the middle of digits and capitals.
                    .translation_y(-0.5)
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_text(app.elapsed.clone())),
                tinted(
                    icon_button(
                        SkiaShape::new()
                            .width_request(12)
                            .height_request(12)
                            .corner_radius(2)
                            .background_color(Color::WHITE)
                            .center(),
                        tr("Stop and save"),
                        |app| stop(app),
                    ),
                    ORANGE,
                    ORANGE_HOVER,
                ),
                red_cross(tr("Cancel recording"), cancel),
            )),
            // Countdown: the seconds left, cancel.
            bar_row(&[Mode::Countdown]).children((
                SkiaLabel::new("")
                    .font_size(15)
                    // Open Sans centers its line box 0.5 pt below the middle of digits and capitals.
                    .translation_y(-0.5)
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_live(Aria::LIVE_POLITE)
                    .observe(|me, app: &App| me.set_text(trf("Recording in {count}…", &[("count", &app.count.to_string())]))),
                red_cross(tr("Cancel recording"), cancel),
            )),
            bar_row(&[Mode::Saving]).children(
                SkiaLabel::new(tr("Saving…"))
                    .font_size(15)
                    // Open Sans centers its line box 0.5 pt below the middle of digits and capitals.
                    .translation_y(-0.5)
                    .text_color(MUTED)
                    .vertical_options(LayoutOptions::Center),
            ),
            // What to do with this take, the main thing first; after the line the next take; close.
            bar_row(&[Mode::Saved]).children((
                SkiaLabel::new("")
                    .font_size(15)
                    // Open Sans centers its line box 0.5 pt below the middle of digits and capitals.
                    .translation_y(-0.5)
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| {
                        me.set_text_color(if app.note == tr("Saved!") { GREEN } else { TEXT });
                        me.set_text(app.note);
                        me.set_max_lines(1)
                    }),
                // Trim, Share and Folder act on a recording: hidden while the bar waits on the last
                // area with nothing recorded since.
                yellow_button(tr("Trim"), tr("Trim the recording"), |app, _cx| {
                    if let Some(p) = &app.saved {
                        post(Event::Cut(p.clone()));
                    }
                })
                .observe(|me, app: &App| me.set_is_visible(app.saved.is_some())),
                text_button(tr("Share"), tr("Share the recording"), |app| {
                    if let Some(p) = &app.saved {
                        platform::share(p);
                    }
                })
                .observe(|me, app: &App| me.set_is_visible(app.saved.is_some() && platform::can_share())),
                text_button(show_in_folder(), tr("Show the recording in its folder"), |app| {
                    if let Some(p) = &app.saved {
                        show_file(p);
                    }
                })
                .observe(|me, app: &App| me.set_is_visible(app.saved.is_some())),
                SkiaLayer::new()
                    .width_request(1)
                    .height_request(20)
                    .margin((4, 0))
                    .vertical_options(LayoutOptions::Center)
                    .background_color(CHIP_HOVER)
                    .observe(|me, app: &App| me.set_is_visible(app.saved.is_some())),
                record_button(tr("Record again"), tr("Record the same area again")).observe(|me, app: &App| me.set_is_visible(app.area_kept)),
                text_button(tr("New"), tr("Pick another area for the next recording"), |_| post(Event::NewArea)).tooltip(tr("Pick another area for the next recording")),
                red_cross(tr("Close"), dismiss),
            )),
            bar_row(&[Mode::Failed]).children((
                SkiaLabel::new("")
                    .font_size(13)
                    .text_color(TEXT)
                    .fill_x()
                    .max_lines(2)
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_text(app.message.clone())),
                icon_button(cross(), tr("Close"), dismiss),
            )),
        ))
}

/// The bar's width, points, for what it says now in the current language. While a take is under way
/// one width holds the clock and the countdown.
// ponytail: widths estimated from character counts (OpenSans averages about 0.55 em); measure the
// texts with the font if a language ever overflows.
fn bar_width(app: &App) -> f32 {
    let chars = |t: &str| t.chars().count() as f32;
    let pill = |t: &str| chars(t) * 7.2 + 20.0;
    let text = |t: &str| if t.is_empty() { 0.0 } else { chars(t) * 9.0 + 14.0 };
    let icon = 32.0;
    // The row's padding, and 8 between its items.
    let row = |items: &[f32]| 20.0 + GRIP + items.iter().sum::<f32>() + 8.0 * (items.len() - 1) as f32;
    // Only on Windows the bar changes its width (`fit_bar`).
    let changes = cfg!(windows);
    match app.mode {
        Mode::Failed if changes => 480.0,
        mode if mode == Mode::Saved || !changes => {
            let mut items = vec![if changes { text(app.note) } else { text(tr("Saved!")).max(text(tr("Cancelled"))) }];
            if app.saved.is_some() || !changes {
                items.extend([pill(tr("Trim")), if platform::can_share() { pill(tr("Share")) } else { 0.0 }, pill(show_in_folder()), 9.0]);
            }
            if app.area_kept || !changes {
                items.push(pill(tr("Record again")) + 18.0);
            }
            items.extend([pill(tr("New")), icon]);
            row(&items).max(if changes { 0.0 } else { BAR.0 })
        }
        _ => row(&[text(tr("Recording in {count}…")) - 48.0, icon]).max(BAR.0),
    }
}

fn bar_row(modes: &'static [Mode]) -> Build<SkiaLayout> {
    SkiaRow::new().fill().spacing(8).padding((14 + GRIP as i32, 0, 6, 0)).observe(shown_in(modes))
}

/// The red dot and what it records: picks an area, or takes the one the bar waits on again.
pub(crate) fn record_button(text: &'static str, label: &'static str) -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(6)
        .background_color(CHIP)
        .padding((10, 6))
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(label)
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CHIP }))
        .on_tapped(|_me, _app: &mut App, _cx| post(Event::Record))
        .children(SkiaRow::new().spacing(7).children((
            SkiaShape::new().shape_type(ShapeType::Circle).width_request(11).height_request(11).background_color(RED).vertical_options(LayoutOptions::Center),
            SkiaLabel::new(text).font_size(13).text_color(TEXT).vertical_options(LayoutOptions::Center),
        )))
}

/// Width of the grip at the bar's left end.
const GRIP: f32 = 14.0;

/// Six dots at the bar's left end: press and drag to move the bar where you like.
fn grip() -> Build<SkiaLayout> {
    let dot = || SkiaShape::new().shape_type(ShapeType::Circle).width_request(3).height_request(3).background_color(MUTED_DOTS);
    let pair = move || SkiaRow::new().spacing(3).children((dot(), dot()));
    SkiaLayer::new()
        .width_request(GRIP + 8.0)
        .vertical_options(LayoutOptions::Fill)
        .background_color(Color::TRANSPARENT)
        .tooltip(tr("Drag to move the bar"))
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP } else { Color::TRANSPARENT }))
        .on_down(|_me, _app: &mut App, _cx, _at| platform::drag_window())
        .children(SkiaStack::new().spacing(3).margin((6, 0, 0, 0)).vertical_options(LayoutOptions::Center).children((pair(), pair(), pair())))
}

fn cross() -> Build<SkiaLabel> {
    SkiaLabel::new("×").font_size(22).text_color(TEXT).center()
}

/// The bar's Close and Cancel: a white cross on red, easy to find.
fn red_cross(label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
    tinted(icon_button(SkiaLabel::new("×").font_size(22).text_color(Color::WHITE).center(), label, run), RED, RED_HOVER)
}

/// A bar button in its own color, lighter under the mouse.
fn tinted(button: Build<SkiaShape>, color: Color, hover: Color) -> Build<SkiaShape> {
    button
        .background_color(color)
        .on_hovered(move |me, _app: &mut App, _cx, on| me.set_background_color(if on { hover } else { color }))
}

/// A square button around an icon, lit under the mouse.
pub(crate) fn icon_button<C: Control>(icon: Build<C>, label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
    SkiaShape::new()
        .width_request(32)
        .height_request(32)
        .corner_radius(6)
        .background_color(CHIP)
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(label)
        .tooltip(label)
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CHIP }))
        .on_tapped(move |_me, app: &mut App, _cx| run(app))
        .children(icon)
}

/// The main action's pill in the brand yellow, dark text on it.
pub(crate) fn yellow_button(text: &'static str, label: &'static str, run: impl Fn(&mut App, &mut Cx) + 'static) -> Build<SkiaShape> {
    tinted(text_button_in(text, Color::from_rgb(26, 22, 12), label, |_| {}), YELLOW, YELLOW_HOVER).on_tapped(move |_me, app: &mut App, cx| run(app, cx))
}

/// A pill with a word, lit under the mouse; `label` is what a screen reader says.
pub(crate) fn text_button(text: &'static str, label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
    text_button_in(text, TEXT, label, run)
}

/// A pill with a word in the given color, lit under the mouse.
fn text_button_in(text: &'static str, color: Color, label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(6)
        .background_color(CHIP)
        .padding((10, 6))
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(label)
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CHIP }))
        .on_tapped(move |_me, app: &mut App, _cx| run(app))
        .children(SkiaLabel::new(text).font_size(13).text_color(color))
}

/// Where the About box's Contacts link leads.
pub(crate) const HIRE_ME: &str = "https://taublast.github.io/about/";

fn about_face() -> Build<SkiaLayout> {
    panel_host(Mode::About, PANEL, tr("About DrawnCut"), SkiaLayer::new().fill().children(
            SkiaStack::new().fill().spacing(10).padding(28).children((
                SkiaRow::new().spacing(16).children((
                    // The web trimmer's icon on the web, the recorder's on the desktop.
                    SkiaSvg::from_string(if cfg!(target_os = "emscripten") { include_str!("../brand/icon-web.svg") } else { include_str!("../brand/icon-desktop.svg") })
                        .width_request(64)
                        .height_request(64)
                        .accessibility_role(Aria::PRESENTATION),
                    SkiaStack::new().spacing(4).vertical_options(LayoutOptions::Center).children((
                        SkiaLabel::new(TITLE).font_size(24).text_color(TEXT).accessibility_role(Aria::HEADING),
                        SkiaLabel::new(trf("Version {version}", &[("version", env!("CARGO_PKG_VERSION"))])).font_size(13).text_color(MUTED),
                    )),
                )),
                SkiaLabel::new(if cfg!(target_os = "emscripten") {
                    tr("Trims a video to the exact frame. On the web, your video never leaves your computer.")
                } else {
                    tr("Records part of the screen at 60 fps with sound, as an MP4 ready to share.")
                })
                    .font_size(15)
                    .text_color(TEXT)
                    .fill_x(),
                // Hotkeys may show symbols Open Sans lacks (macOS: ⌘⌥⇧⌃): the system's fonts have them.
                SkiaLabel::new("").font_size(13).text_color(MUTED).fill_x().system_font_fallback(true).observe(|me, app: &App| {
                    #[cfg(target_os = "emscripten")]
                    return me.set_text(tr("Trim videos right in your browser"));
                    #[allow(unreachable_code)]
                    let key = settings::shown(&app.settings.hotkey);
                    // The Mac has no tray: its icon sits in the menu bar.
                    me.set_text(if cfg!(target_os = "macos") {
                        trf("{key} starts a recording, {key} again stops it. Settings in the menu bar icon's menu.", &[("key", &key)])
                    } else {
                        trf("{key} starts a recording, {key} again stops it. Settings in the tray menu.", &[("key", &key)])
                    })
                }),
                SkiaLabel::new("github.com/taublast/DrawnCut")
                    .font_size(13)
                    .text_color(LINK)
                    .accessibility_role(Aria::LINK)
                    .on_hovered(|me, _app: &mut App, _cx, on| me.set_text_color(if on { Color::from_rgb(160, 195, 255) } else { LINK }))
                    .on_tapped(|_me, _app: &mut App, cx| cx.open_url("https://github.com/taublast/DrawnCut/releases")),
                // Who builds apps like this one, styled as the lines above.
                SkiaLabel::new(tr("Need an app?")).font_size(15).text_color(TEXT).fill_x().margin((0, 8, 0, 0)),
                SkiaLabel::new(tr("Hire me to build cross-platform apps for desktop, mobile and web.")).font_size(13).text_color(MUTED).fill_x(),
                SkiaLabel::new(tr("Contacts"))
                    .font_size(13)
                    .text_color(LINK)
                    .accessibility_role(Aria::LINK)
                    .on_hovered(|me, _app: &mut App, _cx, on| me.set_text_color(if on { Color::from_rgb(160, 195, 255) } else { LINK }))
                    .on_tapped(|_me, _app: &mut App, cx| cx.open_url(HIRE_ME)),
                // A newer version: what it is and its download.
                SkiaRow::new()
                    .fill_x()
                    .spacing(12)
                    .margin((0, 6, 0, 0))
                    .observe(|me, app: &App| me.set_is_visible(app.update.is_some()))
                    .children((
                        SkiaLabel::new("")
                            .font_size(14)
                            .text_color(TEXT)
                            .fill_x()
                            .vertical_options(LayoutOptions::Center)
                            .accessibility_live(Aria::LIVE_POLITE)
                            .observe(|me, app: &App| {
                                if let Some(update) = &app.update {
                                    me.set_text(trf("DrawnCut {version} is out", &[("version", &update.version)]))
                                }
                            }),
                        yellow_button(tr("Download"), tr("Download the new version"), |_app, _cx| post(Event::GetUpdate)),
                    )),
                // The rest of the panel's height, the button in its bottom right corner.
                SkiaLayer::new().fill_x().fill_y().children(
                    text_button(tr("Close"), tr("Close"), dismiss)
                        .horizontal_options(LayoutOptions::End)
                        .vertical_options(LayoutOptions::End),
                ),
            )),
    ))
}

/// The first start ever: the one thing to know, where the video goes, and a way to try it now.
fn welcome_face() -> Build<SkiaLayout> {
    let small = |t: &'static str| SkiaLabel::new(t).font_size(14).text_color(MUTED).fill_x();
    panel_host(Mode::Welcome, WELCOME_PANEL, tr("Welcome to DrawnCut"), SkiaLayer::new().fill().children(
        SkiaStack::new().fill().spacing(12).padding(28).children((
            SkiaRow::new().fill_x().spacing(18).children((
                SkiaSvg::from_string(include_str!("../brand/icon-desktop.svg")).width_request(64).height_request(64).accessibility_role(Aria::PRESENTATION),
                SkiaLabel::new("")
                    .font_size(22)
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .system_font_fallback(true)
                    .accessibility_role(Aria::HEADING)
                    .observe(|me, app: &App| me.set_text(trf("Press {key}, then click a window", &[("key", &settings::shown(&app.settings.hotkey))]))),
            )),
            SkiaLabel::new("")
                .font_size(15)
                .text_color(TEXT)
                .fill_x()
                .margin((0, 6, 0, 0))
                .system_font_fallback(true)
                .observe(|me, app: &App| me.set_text(trf("Or drag over any part of your screen. {key} again stops and saves.", &[("key", &settings::shown(&app.settings.hotkey))]))),
            SkiaLabel::new("").font_size(14).text_color(MUTED).fill_x().observe(|me, app: &App| {
                me.set_text(trf("Videos go to {folder}", &[("folder", &app.settings.folder.display().to_string())]))
            }),
            // The Mac has no tray: its icon sits in the menu bar.
            small(if cfg!(target_os = "macos") { tr("DrawnCut waits in the menu bar.") } else { tr("DrawnCut waits in the tray, next to the clock.") }),
            // The hotkey no app gave us.
            SkiaLabel::new("").font_size(13).text_color(ERROR).fill_x().system_font_fallback(true).accessibility_live(Aria::LIVE_POLITE).observe(|me, app: &App| {
                me.set_is_visible(!app.settings_error.is_empty());
                me.set_text(app.settings_error.clone())
            }),
            SkiaLayer::new().fill_x().fill_y().children(
                SkiaRow::new().spacing(8).horizontal_options(LayoutOptions::End).vertical_options(LayoutOptions::End).children((
                    text_button(tr("Settings…"), tr("Settings…"), |_| post(Event::Settings)),
                    yellow_button(tr("Try now"), tr("Try now"), |_app, _cx| post(Event::Record)),
                )),
            ),
        )),
    ))
}

/// Settings, in the order they come into play: how a recording starts, what goes into it, where
/// it goes, then the app itself.
fn settings_face(app: &mut App) -> Build<SkiaLayout> {
    panel_host(Mode::Settings, SETTINGS_PANEL, tr("Settings"), {
        let _ = app;
        // Two pages: General, then the trim window's keys; the error line below both.
        SkiaGrid::new()
            .row_definitions(vec![GridLength::Auto, GridLength::STAR, GridLength::Auto])
            .column_definitions(vec![GridLength::STAR])
            .fill()
            .padding(24)
            .row_spacing(10)
            .children((
                // In line with the rows' texts.
                SkiaRow::new().fill_x().margin((12, 0, 0, 0)).children((
                    SkiaRow::new()
                        .spacing(6)
                        .is_visible(cfg!(not(target_os = "emscripten")))
                        .accessibility_role(Aria::TAB_LIST)
                        .children((settings_tab(tr("General"), 0), settings_tab(tr("Keys"), 1))),
                    SkiaLayer::new().fill_x(),
                    // A card over another window has no title bar to close it.
                    icon_button(cross(), tr("Close"), dismiss).observe(|me, app: &App| me.set_is_visible(app.overlay.is_some())),
                )),
                SkiaScroll::new().row(1).fill().content(
                    SkiaLayer::new().fill_x().children((
                        SkiaStack::new().fill_x().spacing(4).observe(|me, app: &App| me.set_is_visible(app.settings_tab == 0)).children((
                setting_row()
                    .accessibility_role(Aria::BUTTON)
                    .accessibility_label(tr("Record hotkey"))
                    .on_tapped(|_me, app: &mut App, _cx| {
                        app.capturing = !app.capturing;
                        app.capturing_key = None;
                        clear_error(app);
                    })
                    .observe(|me, app: &App| {
                        let key = settings::shown(&app.settings.hotkey);
                        me.set_accessibility_hint(if app.capturing {
                            tr("Press the new key combination, Esc to keep the current one").into()
                        } else {
                            trf("{key}. Press to change it", &[("key", &key)])
                        });
                    })
                    .children(
                        setting_text(tr("Record hotkey"), tr("Press once to start, again to stop")).children(
                            SkiaShape::new()
                                .corner_radius(6)
                                .background_color(CHIP)
                                .padding((10, 6))
                                .vertical_options(LayoutOptions::Center)
                                .accessibility_role(Aria::PRESENTATION)
                                .children(SkiaLabel::new("").font_size(13).text_color(TEXT).system_font_fallback(true).observe(|me, app: &App| {
                                    me.set_text(if app.capturing {
                                        tr("Press keys…").to_string()
                                    } else {
                                        settings::shown(&app.settings.hotkey)
                                    })
                                })),
                        ),
                    ),
                shape_row(),
                check_row(
                    tr("Keep last selection"),
                    tr("Record the same area again right away"),
                    |a| a.settings.keep_area,
                    |a| a.settings.keep_area = !a.settings.keep_area,
                ),
                check_row(
                    tr("3-2-1 countdown"),
                    "",
                    |a| a.settings.countdown,
                    |a| a.settings.countdown = !a.settings.countdown,
                ),
                check_row(
                    tr("Record sound"),
                    tr("Include what your speakers play"),
                    |a| a.settings.sound,
                    |a| a.settings.sound = !a.settings.sound,
                ),
                check_row(tr("Record mouse cursor"), "", |a| a.settings.cursor, |a| a.settings.cursor = !a.settings.cursor),
                setting_row()
                    .accessibility_role(Aria::BUTTON)
                    .accessibility_label(tr("Save recordings to"))
                    .observe(|me, app: &App| {
                        let folder = app.settings.folder.display().to_string();
                        me.set_accessibility_hint(trf("{folder}. Press to choose another folder", &[("folder", &folder)]))
                    })
                    .on_tapped(|_me, app: &mut App, _cx| platform::pick_folder(&app.settings.folder, tr("Save recordings to"), |f| post(Event::Folder(f))))
                    .children(
                        SkiaRow::new().fill_x().spacing(12).children((
                            SkiaStack::new().fill_x().spacing(2).vertical_options(LayoutOptions::Center).children((
                                SkiaLabel::new(tr("Save recordings to")).font_size(14).text_color(TEXT),
                                SkiaLabel::new("")
                                    .font_size(12)
                                    .text_color(MUTED)
                                    .max_lines(1)
                                    .line_break_mode(LineBreakMode::MiddleTruncation)
                                    .observe(|me, app: &App| me.set_text(app.settings.folder.display().to_string())),
                            )),
                            SkiaShape::new()
                                .corner_radius(6)
                                .background_color(CHIP)
                                .padding((10, 6))
                                .vertical_options(LayoutOptions::Center)
                                .accessibility_role(Aria::PRESENTATION)
                                .children(SkiaLabel::new(tr("Change…")).font_size(13).text_color(TEXT)),
                        )),
                    ),
                SkiaLayer::new().fill_x().height_request(1).margin((12, 8)).background_color(CHIP),
                language_row(app),
                check_row(
                    if cfg!(target_os = "macos") { tr("Open at login") } else { tr("Start with Windows") },
                    "",
                    |a| a.starts_with_os,
                    |a| match platform::set_starts_with_os(!a.starts_with_os) {
                        Ok(()) => a.starts_with_os = !a.starts_with_os,
                        Err(e) if cfg!(target_os = "macos") => a.settings_error = trf("Open at login not changed: {error}", &[("error", &e)]),
                        Err(e) => a.settings_error = trf("Start with Windows not changed: {error}", &[("error", &e)]),
                    },
                ),
                check_row(tr("Check for updates"), tr("Once a day, on GitHub"), |a| a.settings.updates, |a| {
                    a.settings.updates = !a.settings.updates;
                    #[cfg(not(target_os = "emscripten"))]
                    crate::update::check(a.settings.updates);
                    if !a.settings.updates {
                        a.update = None;
                        tray::show_update(None);
                    }
                }),
                        )),
                        SkiaStack::new().fill_x().spacing(4).observe(|me, app: &App| me.set_is_visible(app.settings_tab == 1)).children((
                            cut_key_row(tr("Play / Pause"), CutKey::Play),
                            cut_key_row(tr("Previous frame"), CutKey::Previous),
                            cut_key_row(tr("Next frame"), CutKey::Next),
                            SkiaLabel::new(tr("Shift with the frame keys steps a second."))
                                .font_size(12)
                                .text_color(MUTED)
                                .margin((12, 8, 12, 0)),
                        )),
                    )),
                ),
                SkiaLabel::new("")
                    .row(2)
                    .font_size(13)
                    .text_color(ERROR)
                    .fill_x()
                    .margin((12, 0))
                    .system_font_fallback(true)
                    .accessibility_live(Aria::LIVE_POLITE)
                    .observe(|me, app: &App| {
                        me.set_is_visible(!app.settings_error.is_empty());
                        me.set_text(app.settings_error.clone())
                    }),
            ))
    })
}

/// A page tab of Settings.
fn settings_tab(text: &'static str, index: u8) -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(6)
        .padding((14, 6))
        .accessibility_role(Aria::TAB)
        .accessibility_label(text)
        .observe(move |me, app: &App| {
            let on = app.settings_tab == index;
            me.set_background_color(if on { CHOSEN } else if app.hovered_tab == Some(index) { CHIP_HOVER } else { CHIP });
            me.set_accessibility_is_pressed(Some(on));
        })
        .on_hovered(move |_me, app: &mut App, _cx, on| app.hovered_tab = if on { Some(index) } else { None })
        .on_tapped(move |_me, app: &mut App, _cx| {
            app.settings_tab = index;
            app.capturing = false;
            app.capturing_key = None;
        })
        .children(SkiaLabel::new(text).font_size(13).text_color(TEXT))
}

/// One of the trim window's keys: press the chip, then the key.
fn cut_key_row(title: &'static str, which: CutKey) -> Build<SkiaShape> {
    setting_row()
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(title)
        .observe(move |me, app: &App| {
            let key = settings::key_label(which.get(&app.settings));
            me.set_accessibility_hint(if app.capturing_key == Some(which) {
                tr("Press the new key, Esc to keep the current one").into()
            } else {
                trf("{key}. Press to change it", &[("key", &key)])
            });
        })
        .on_tapped(move |_me, app: &mut App, _cx| {
            app.capturing = false;
            app.capturing_key = if app.capturing_key == Some(which) { None } else { Some(which) };
            clear_error(app);
        })
        .children(
            setting_text(title, "").children(
                SkiaShape::new()
                    .corner_radius(6)
                    .padding((10, 6))
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_role(Aria::PRESENTATION)
                    .observe(move |me, app: &App| me.set_background_color(if app.capturing_key == Some(which) { CHOSEN } else { CHIP }))
                    .children(SkiaLabel::new("").font_size(13).text_color(TEXT).font_family_fallback("Arrows").observe(move |me, app: &App| {
                        me.set_text(if app.capturing_key == Some(which) { tr("Press a key…").to_string() } else { settings::key_label(which.get(&app.settings)) })
                    })),
            ),
        )
}

/// A trim window key that Settings can change.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum CutKey {
    Play,
    Previous,
    Next,
}

impl CutKey {
    pub(crate) fn get(self, s: &Settings) -> &str {
        match self {
            CutKey::Play => &s.key_play,
            CutKey::Previous => &s.key_previous,
            CutKey::Next => &s.key_next,
        }
    }
    fn slot(self, s: &mut Settings) -> &mut String {
        match self {
            CutKey::Play => &mut s.key_play,
            CutKey::Previous => &mut s.key_previous,
            CutKey::Next => &mut s.key_next,
        }
    }
}

/// The key pressed for a trim window key: it takes it; a key another one had swaps with it.
fn capture_cut_key(app: &mut App, which: CutKey, e: &KeyEvent) {
    let key = e.key;
    let m = e.keyboard.modifiers;
    // These keys work alone (Shift steps a second): a key held with Ctrl, Alt, Shift or Win waits.
    if m.ctrl || m.alt || m.shift || m.meta {
        return;
    }
    if e.repeat || matches!(key, "ShiftLeft" | "ShiftRight" | "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight") {
        return;
    }
    app.capturing_key = None;
    // Keys the trim window already uses for something else stay theirs.
    if key == "Escape" || matches!(key, "KeyI" | "KeyO" | "Home" | "End" | "Tab" | "Enter" | "F10") {
        return;
    }
    let old = which.get(&app.settings).to_string();
    for other in [CutKey::Play, CutKey::Previous, CutKey::Next] {
        if other != which && other.get(&app.settings) == key {
            *other.slot(&mut app.settings) = old.clone();
        }
    }
    *which.slot(&mut app.settings) = key.to_string();
    app.settings.save();
}

/// The About or Settings panel: the whole window when it is the panel, a card over the trim
/// window when opened from there.
fn panel_host(mode: Mode, size: (f32, f32), label: &'static str, content: Build<SkiaLayout>) -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        .observe(move |me, app: &App| {
            me.set_is_visible(app.mode == mode || app.overlay == Some(mode));
            me.set_background_color(if app.overlay.is_some() { Color::TRANSPARENT } else { SURFACE });
        })
        .accessibility_modal(true)
        .accessibility_label(label)
        // Clicks on the card never reach the trimmer under it.
        .block_gestures_below(true)
        .children((
            // Over the trim window: what is under the card goes frosted.
            SkiaBackdrop::new()
                .blur(14)
                .background_color(Color::from_argb(110, 0, 0, 0))
                .observe(|me, app: &App| me.set_is_visible(app.overlay.is_some())),
            SkiaShape::new()
                .width_request(size.0)
                .height_request(size.1)
                .center()
                .background_color(SURFACE)
                .observe(|me, app: &App| me.set_corner_radius(if app.overlay.is_some() { 12.0 } else { 0.0 }))
                .children(content),
        ))
}

/// A setting's row: lit under the mouse, the whole row is the control.
fn setting_row() -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(8)
        .background_color(ROW)
        .fill_x()
        .padding((12, 8))
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { ROW_HOVER } else { ROW }))
}

/// The title, and the grey line under it when there is one, on the left of a row; the row's
/// control goes on the right.
fn setting_text(title: &'static str, hint: &'static str) -> Build<SkiaLayout> {
    let text = SkiaStack::new().fill_x().spacing(2).vertical_options(LayoutOptions::Center);
    let text = if hint.is_empty() {
        text.children(SkiaLabel::new(title).font_size(14).text_color(TEXT))
    } else {
        text.children((
            SkiaLabel::new(title).font_size(14).text_color(TEXT),
            SkiaLabel::new(hint).font_size(12).text_color(MUTED),
        ))
    };
    SkiaRow::new().fill_x().spacing(12).children(text)
}

/// The aspect ratio: one chip per ratio, the chosen one lit; picked areas are held to it.
fn shape_row() -> Build<SkiaShape> {
    // Only the chips are clickable: the row itself does not light up.
    SkiaShape::new().corner_radius(8).background_color(ROW).fill_x().padding((12, 8)).children(
        setting_text(tr("Aspect ratio"), "").children(
            SkiaRow::new()
                .spacing(4)
                .vertical_options(LayoutOptions::Center)
                .accessibility_role(Aria::RADIO_GROUP)
                .accessibility_label(tr("Aspect ratio"))
                .children(selection::RATIOS.iter().map(|&ratio| shape_chip(ratio)).collect::<Vec<_>>()),
        ),
    )
}

fn shape_chip(ratio: Option<selection::Ratio>) -> Build<SkiaShape> {
    let name = if ratio.is_none() { tr("Free").to_string() } else { selection::ratio_name(ratio) };
    let look = move |me: &mut Mut<'_, SkiaShape>, app: &App, hover: bool| {
        let on = app.settings.aspect == ratio;
        me.set_background_color(match (on, hover) {
            (true, false) => CHOSEN,
            (true, true) => CHOSEN_HOVER,
            (false, false) => CHIP,
            (false, true) => CHIP_HOVER,
        });
        me.set_accessibility_is_pressed(Some(on));
    };
    SkiaShape::new()
        .corner_radius(6)
        .padding((7, 5))
        .background_color(CHIP)
        .accessibility_role(Aria::RADIO)
        .accessibility_label(name.clone())
        .observe(move |me, app: &App| look(me, app, false))
        .on_hovered(move |me, app: &mut App, _cx, on| look(me, app, on))
        .on_tapped(move |_me, app: &mut App, _cx| {
            app.settings.aspect = ratio;
            app.settings.save();
        })
        .children(SkiaLabel::new(name).font_size(12).text_color(TEXT))
}

/// A language by its own name, so anyone finds theirs whatever the app shows now; "System" says
/// which one the system's is. `code` empty = the system's.
fn language_name(code: &str) -> String {
    if code.is_empty() {
        trf("System ({language})", &[("language", i18n::native_name(i18n::system()))])
    } else {
        i18n::native_name(code).to_string()
    }
}

/// The language: the row opens a list under its chip.
fn language_row(app: &mut App) -> Build<SkiaShape> {
    setting_row()
        .accessibility_role(Aria::BUTTON)
        .observe(|me, app: &App| me.set_accessibility_label(format!("{}: {}", tr("Language"), language_name(&app.settings.language))))
        .on_tapped(|_me, app: &mut App, cx| {
            if let Some(popup) = app.popup.take() {
                cx.close_popup_window(popup);
            }
            // Under the chip, right edges together.
            let Some(anchor) = cx.get_mut(app.language_chip).map(|chip| {
                let (r, s) = (chip.base().rect, chip.base().scale.max(0.1));
                drawnui::skia::Rect::new(r.right / s - LANGUAGE_MENU_WIDTH, r.top / s, r.right / s, r.bottom / s)
            }) else {
                return;
            };
            let options = PopupWindowOptions { cpu: true, ..Default::default() };
            app.popup = Some(cx.open_popup_window(language_menu(), anchor, options));
        })
        .children(
            setting_text(tr("Language"), "").children(
                SkiaShape::new()
                    .corner_radius(6)
                    .background_color(CHIP)
                    .padding((10, 6, 8, 6))
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_role(Aria::PRESENTATION)
                    .assign(&mut app.language_chip)
                    .children(SkiaRow::new().spacing(6).children((
                        SkiaLabel::new("")
                            .font_size(13)
                            .text_color(TEXT)
                            .vertical_options(LayoutOptions::Center)
                            .observe(|me, app: &App| me.set_text(language_name(&app.settings.language))),
                        SkiaSvg::from_string(CHEVRON_DOWN)
                            .width_request(12)
                            .height_request(12)
                            .tint_color(MUTED)
                            .vertical_options(LayoutOptions::Center),
                    ))),
            ),
        )
}

const CHEVRON_DOWN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"##;

/// The language list: System first, then every language; the current one carries a check.
fn language_menu() -> Build<SkiaShape> {
    let codes = std::iter::once("").chain(i18n::LANGUAGES.iter().map(|&(code, _)| code));
    let items: Vec<_> = codes
        .map(|code| {
            SkiaShape::new()
                .corner_radius(6)
                .fill_x()
                .padding((10, 7, 12, 7))
                .background_color(ROW)
                .accessibility_role(Aria::MENU_ITEM_RADIO)
                .accessibility_label(language_name(code))
                .observe(move |me, app: &App| me.set_accessibility_is_pressed(Some(app.settings.language == code)))
                .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { ROW }))
                .on_tapped(move |_me, app: &mut App, cx| pick_language(app, cx, code))
                .children(SkiaRow::new().spacing(8).children((
                    // The check's place stays when it is not there, so the names line up.
                    SkiaLabel::new("")
                        .font_size(13)
                        .text_color(TEXT)
                        .width_request(14)
                        .system_font_fallback(true)
                        .observe(move |me, app: &App| me.set_text(if app.settings.language == code { "✓" } else { "" })),
                    SkiaLabel::new(language_name(code)).font_size(13).text_color(TEXT),
                )))
        })
        .collect();
    SkiaShape::new()
        .corner_radius(8)
        .background_color(SURFACE)
        .stroke_color(Color::from_rgb(68, 74, 86))
        .stroke_width(1)
        .width_request(LANGUAGE_MENU_WIDTH)
        .padding(4)
        .children(SkiaStack::new().accessibility_role(Aria::MENU).accessibility_label(tr("Language")).children(items))
}

/// A pick in the language list: it closes; another language rebuilds the faces in it (Settings
/// stays open), and the tray menu and the window title follow.
fn pick_language(app: &mut App, cx: &mut Cx, code: &'static str) {
    if let Some(popup) = app.popup.take() {
        cx.close_popup_window(popup);
    }
    if app.settings.language == code {
        return;
    }
    app.settings.language = code.to_string();
    app.settings.save();
    i18n::set(code);
    cx.clear_children(app.faces);
    let faces = faces(app);
    cx.add_child(app.faces, faces);
    tray::show_texts();
    match app.mode {
        Mode::Settings => platform::set_title(tr("DrawnCut Settings")),
        Mode::Cutter => platform::set_title(tr("DrawnCut Trim")),
        #[cfg(windows)]
        Mode::Browser => platform::set_title(tr("DrawnCut Media Browser")),
        _ => {}
    }
    // The new faces show the open video again: its picture, its timeline, its marks.
    cutter::rebuilt(app, cx);
    #[cfg(windows)]
    crate::browser::rebuilt(app, cx);
}

/// An on / off setting: a click anywhere on the row flips it and saves.
fn check_row(title: &'static str, hint: &'static str, get: fn(&App) -> bool, flip: fn(&mut App)) -> Build<SkiaShape> {
    setting_row()
        .accessibility_role(Aria::CHECKBOX)
        .accessibility_label(title)
        .accessibility_hint(hint)
        .on_tapped(move |_me, app: &mut App, _cx| {
            clear_error(app);
            flip(app);
            app.settings.save();
        })
        .observe(move |me, app: &App| me.set_accessibility_is_pressed(Some(get(app))))
        .children(
            setting_text(title, hint).children(
                // A click on the box itself toggles it; the row then follows it.
                SkiaCheckbox::new()
                    .on_toggled(move |_me, app: &mut App, _cx, on| {
                        if on != get(app) {
                            clear_error(app);
                            flip(app);
                            app.settings.save();
                        }
                    })
                    .control_style(PrebuiltControlStyle::Platform)
                    .color_frame_on(CHOSEN)
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_role(Aria::PRESENTATION)
                    .observe(move |me, app: &App| me.set_default_value(get(app))),
            ),
        )
}

/// Draws nothing; its paint tells the platform a frame was drawn at that size, so a window
/// waiting to show moves into place only once its new content is there.
struct Placer;

impl Control for Placer {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx) {
        platform::after_frame((cx.rect.width().round() as i32, cx.rect.height().round() as i32));
    }
}

/// "Show in folder" as this system says it (macOS: the Finder).
pub(crate) fn show_in_folder() -> &'static str {
    if cfg!(target_os = "macos") { tr("Show in Finder") } else { tr("Show in folder") }
}

/// Shows the window and makes sure a frame comes to place it.
fn show(app: &App, cx: &mut Cx, rect: RectI, mode: WindowMode) {
    platform::show_window(rect, mode);
    if let Some(mut placer) = cx.get_mut(app.placer) {
        placer.mark(Dirty::DRAW);
    }
}

/// The events posted since the last look.
fn waiting() -> Vec<Event> {
    // Tests run side by side: the workers' events go to the one that started them.
    #[cfg(test)]
    if !tests::REAL_EVENTS.get() {
        return Vec::new();
    }
    std::mem::take(&mut *INBOX.lock().unwrap())
}

/// Minimized the window draws no frames, and the mailbox is read in one: a timer reads it, so the
/// browser plays on from file to file and the tray and the hotkey answer.
#[cfg(windows)]
fn minimized(app: &mut App, cx: &mut Cx) {
    for event in waiting() {
        handle(app, cx, event);
    }
    app.minimized = Some(cx.after(app.mailbox, 100.0, minimized));
}

/// Where the tray, the hotkey and the recording thread reach the UI thread.
struct Mailbox;

impl Control for Mailbox {
    fn measure(&mut self, _cx: &mut LayoutCx, _width: f32, _height: f32) -> Size {
        Size::default()
    }

    fn on_props_changed(&mut self, cx: &mut Cx) {
        for event in waiting() {
            cx.postpone_before_draw(move |app: &mut App, cx| handle(app, cx, event));
        }
        #[cfg(test)]
        for event in tests::TEST_INBOX.take() {
            cx.postpone_before_draw(move |app: &mut App, cx| handle(app, cx, event));
        }
    }
}

/// Settings waits for a key combination: Esc keeps the current one, a key needs Ctrl, Alt,
/// Shift or Win with it (F1 to F24 may go alone).
fn capture_hotkey(app: &mut App, e: &KeyEvent) {
    let key = e.key;
    if e.repeat
        || matches!(
            key,
            "ShiftLeft" | "ShiftRight" | "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight"
        )
    {
        return;
    }
    if key == "Escape" {
        app.capturing = false;
        clear_error(app);
        return;
    }
    let m = e.keyboard.modifiers;
    let function_key = key.len() > 1 && key.starts_with('F') && key[1..].chars().all(|c| c.is_ascii_digit());
    if !(m.ctrl || m.alt || m.shift || m.meta) && !function_key {
        app.settings_error = if cfg!(target_os = "macos") {
            tr("Hold Cmd, Option, Control or Shift with the key")
        } else {
            tr("Hold Ctrl, Alt, Shift or Win with the key")
        }
        .into();
        return;
    }
    let name = key.strip_prefix("Key").or_else(|| key.strip_prefix("Digit")).unwrap_or(key);
    let held = [(m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift"), (m.meta, "Super")];
    let text = held.iter().filter(|(on, _)| *on).map(|(_, n)| *n).chain([name]).collect::<Vec<_>>().join("+");
    match tray::set_hotkey(&text) {
        Ok(()) => {
            app.settings.hotkey = text;
            app.settings.save();
            app.capturing = false;
            clear_error(app);
        }
        Err(e) => app.settings_error = settings::shown(&e),
    }
}

/// The UI with its keys; `font` = the font's bytes (tests), else the host loads the file.
fn make_ui(app: App, font: Option<&[u8]>) -> Ui<App> {
    let ui = Ui::new(app, build).background(SURFACE).on_key_down(|app: &mut App, e, cx| {
        if app.capturing {
            capture_hotkey(app, e);
            return true;
        }
        if let Some(which) = app.capturing_key {
            capture_cut_key(app, which, e);
            return true;
        }
        // macOS: Cmd+W closes what is up, as the close button does (an overlay first).
        if cfg!(target_os = "macos") && e.keyboard.modifiers.meta && e.key == "KeyW" && !e.repeat {
            if app.overlay.is_some() {
                dismiss(app);
            } else {
                handle(app, cx, Event::CloseAsked);
            }
            return true;
        }
        // About or Settings over the trim window: Esc closes it, the video gets no keys meanwhile.
        // An Esc the canvas used closes it all the same, unless it closed the language list: the
        // canvas also takes it to drop the keyboard focus a closed menu gave back to its title.
        if app.overlay.is_some() {
            if e.key == "Escape" && (!e.handled || app.popup.is_none()) {
                dismiss(app);
            }
            return e.key != "Tab";
        }
        if app.mode == Mode::Cutter {
            return crate::menu::key(app, e, cx) || (!e.handled && cutter::key(app, cx, e));
        }
        #[cfg(windows)]
        if app.mode == Mode::Browser {
            return crate::browser::key(app, cx, e);
        }
        // Escape the canvas used to close the open language list leaves the panel open.
        if e.key != "Escape" || (e.handled && app.popup.is_some()) {
            return false;
        }
        match app.mode {
            Mode::Picking => cancel_pick(app, cx),
            Mode::About | Mode::Settings | Mode::Welcome => dismiss(app),
            _ => return false,
        }
        true
    });
    let ui = ui
        .on_key_up(|app: &mut App, e, cx| app.mode == Mode::Cutter && app.overlay.is_none() && crate::menu::key(app, e, cx))
        .on_popup_window_closed(|app: &mut App, id, cx| {
            // The language list closed by itself (Esc, a click outside it).
            if app.popup == Some(id) {
                app.popup = None;
            }
            #[cfg(windows)]
            crate::browser::popup_closed(app, id);
            crate::menu::popup_closed(app, id, cx)
        })
        .on_window_focus(|app: &mut App, focused, cx| {
            if !focused {
                crate::menu::window_unfocused(app, cx);
            }
        })
        .on_canvas_resized(|app: &mut App, size, cx| {
            #[cfg(windows)]
            {
                app.canvas = size;
            }
            app.short = size.height < cutter::SHORT;
            crate::menu::set_narrow(app, cx, size.width < crate::menu::NARROW);
        });
    #[cfg(windows)]
    let ui = ui.on_visibility_changed(|app: &mut App, shown, cx| {
        if let Some(timer) = app.minimized.take() {
            cx.stop_animation(timer);
        }
        if !shown {
            minimized(app, cx);
        }
    });
    #[cfg(windows)]
    let ui = ui.on_accessibility_focus_changed(|app: &mut App, to, cx| crate::browser::focus_moved(app, cx, to));
    // Arrows for the key hints: Open Sans has none, and the browser has no system fonts.
    // A subset of Noto Sans Math (SIL Open Font License).
    let ui = ui.font_fallback("Arrows", "assets/Arrows.ttf");
    // Tooltips in the brand yellow with dark text, no border (as the DrawnUI 3D gallery).
    let ui = ui.tooltip_style(TooltipStyle {
        background_color: YELLOW,
        border_color: Color::TRANSPARENT,
        text_color: Color::from_rgb(40, 28, 6),
        ..TooltipStyle::default()
    });
    match font {
        Some(bytes) => ui.font_bytes("Default", bytes),
        None => ui.font("Default", "assets/OpenSans-Regular.ttf"),
    }
}

pub fn run() {
    platform::install_create_hook(TITLE);
    drawnui::run_sized(TITLE, BAR.0 as f64, BAR.1 as f64, || {
        platform::move_old_name();
        let settings = Settings::load();
        i18n::set(&settings.language);
        tray::install(&settings.hotkey);
        tray::set_last_area(settings.last_area.is_some());
        #[cfg(not(target_os = "emscripten"))]
        crate::update::check(settings.updates);
        platform::Recorder::warm_up();
        let mut app = App {
            starts_with_os: platform::starts_with_os(),
            ..App::default()
        };
        if tray::hotkey().is_none() {
            app.settings_error = trf("{key} is used by another app: choose another hotkey", &[("key", &settings::shown(&settings.hotkey))]);
        }
        // `DrawnCut --browse`: straight to the media browser, for a shortcut of its own.
        #[cfg(windows)]
        if std::env::args().any(|a| a == "--browse") {
            post(Event::OpenFolder);
        }
        // The first start ever says how to record: the app lives in the tray (the menu bar), and an
        // installer that closes leaves nothing on screen otherwise. An update opens nothing.
        // `DrawnCut --welcome` shows it again.
        #[cfg(not(target_os = "emscripten"))]
        if settings.welcomed.is_empty() || std::env::args().any(|a| a == "--welcome") {
            let mut s = settings.clone();
            s.welcomed = env!("CARGO_PKG_VERSION").into();
            s.save();
            post(Event::Welcome);
        }
        let mut settings = settings;
        settings.welcomed = env!("CARGO_PKG_VERSION").into();
        app.settings = settings;
        // The browser page is the trimmer alone.
        #[cfg(target_os = "emscripten")]
        {
            app.mode = Mode::Cutter;
        }
        let ui = make_ui(app, None);
        let mailbox = ControlId::from(ui.state.mailbox);
        *WAKE.lock().unwrap() = Some((ui.waker(), mailbox));
        platform::on_panel_lost(|| post(Event::PanelLost));
        platform::on_close_asked(|| post(Event::CloseAsked));
        // Events that came before the mailbox existed.
        if !INBOX.lock().unwrap().is_empty() {
            ui.waker().invalidate(mailbox, Dirty::APPLY);
        }
        Box::new(ui)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use drawnui::testing::Headless;

    fn host(mode: Mode, size: (f32, f32), scale: f32) -> Headless<App> {
        host_with(App { mode, ..App::default() }, size, scale)
    }

    fn host_with(app: App, size: (f32, f32), scale: f32) -> Headless<App> {
        let font = std::fs::read("assets/OpenSans-Regular.ttf").expect("font");
        let mut host = Headless::new(make_ui(app, Some(&font)), (size.0 * scale) as i32, (size.1 * scale) as i32, scale);
        host.settle();
        host
    }

    /// The trim window's menus from the keyboard: F10 onto the bar, Down opens File, Right Edit,
    /// Escape closes; Alt + E opens Edit; a narrow window shows the hamburger and a drawer.
    #[test]
    fn a_mouse_click_on_a_menu_line_runs_it() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        let r = h.rect(h.ui.state.menu.titles[crate::menu::HELP_MENU]);
        h.tap(r.center_x(), r.center_y());
        assert_eq!(h.ui.state.menu.open, Some(crate::menu::HELP_MENU));
        let about = *h.ui.state.menu.items.last().unwrap();
        let r = h.rect(about);
        h.tap(r.center_x(), r.center_y());
        assert_eq!(h.ui.state.overlay, Some(Mode::About), "a click on About opens it");
    }

    /// Help > About picked with the mouse, as the desktop host runs the canvas (screen-reader
    /// snapshot and keyboard navigation on): one Esc closes About.
    #[test]
    fn one_escape_closes_about_opened_from_the_menu() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        h.ui.set_accessibility_enabled(true);
        h.ui.set_keyboard_navigation(true);
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        let r = h.rect(h.ui.state.menu.titles[crate::menu::HELP_MENU]);
        h.tap(r.center_x(), r.center_y());
        let about = *h.ui.state.menu.items.last().unwrap();
        let r = h.rect(about);
        h.tap(r.center_x(), r.center_y());
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        assert_eq!(h.ui.state.overlay, Some(Mode::About));
        h.press_key("Escape");
        h.settle();
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Cutter, None), "one Esc closes About, the trim window stays");
    }

    /// A line picked with the mouse (Settings, a card over the trim window) and the card closed:
    /// Space is the player's again, never a menu title's.
    #[test]
    fn space_after_a_mouse_picked_line_plays_not_opens_a_menu() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        h.ui.set_accessibility_enabled(true);
        h.ui.set_keyboard_navigation(true);
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        let r = h.rect(h.ui.state.menu.titles[crate::menu::HELP_MENU]);
        h.tap(r.center_x(), r.center_y());
        let about = *h.ui.state.menu.items.last().unwrap();
        let r = h.rect(about);
        h.tap(r.center_x(), r.center_y());
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        h.press_key("Escape");
        h.settle();
        assert_eq!(h.ui.state.overlay, None);
        h.press_key("Space");
        h.settle();
        assert_eq!(h.ui.state.menu.open, None, "Space opened a menu: focused {:?}", h.ui.focused());
    }

    thread_local! {
        /// Events a test sends to its own host (the shared inbox would let parallel tests take them).
        /// This test's app takes what the real workers post.
        pub(super) static REAL_EVENTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        pub(super) static TEST_INBOX: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// `event` handled by the app of `h`, as if the tray, a worker or the window sent it.
    fn send(h: &mut Headless<App>, event: Event) {
        TEST_INBOX.with_borrow_mut(|v| v.push(event));
        h.ui.waker().invalidate(ControlId::from(h.ui.state.mailbox), Dirty::APPLY);
        h.frame_after(16.0);
        h.settle();
    }

    /// A worker's end that belongs to an older take (cancelled, then a new one started at once)
    /// leaves the take under way alone; a failure before Stop shows, never a frozen clock.
    #[test]
    fn a_take_ends_only_by_its_own_worker() {
        i18n::set("en");
        let app = App { mode: Mode::Recording, round: 2, ..App::default() };
        let size = (bar_width(&app), BAR.1);
        let mut h = host_with(app, size, 1.0);
        send(&mut h, Event::Finished(1, Err("cancelled".into())));
        assert_eq!(h.ui.state.mode, Mode::Recording, "an old take's end stops nothing");
        send(&mut h, Event::Finished(2, Err("disk full".into())));
        // Failed, or already dismissed: settle runs its 10 s timer.
        assert!(matches!(h.ui.state.mode, Mode::Failed | Mode::Idle), "the take's own failure ends it: {:?}", h.ui.state.mode);
        assert!(h.ui.state.recorder.is_none());
        assert!(h.ui.state.message.contains("disk full"), "{}", h.ui.state.message);
    }

    /// The title bar's close over a card on the trim window closes the card, never the video.
    #[test]
    fn the_close_button_over_a_card_closes_the_card() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        h.ui.state.overlay = Some(Mode::Settings);
        send(&mut h, Event::CloseAsked);
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Cutter, None));
    }

    /// Settings closes by the tray's Last area: no key it was waiting for stays armed.
    #[test]
    fn last_area_drops_cards_and_keys_being_set() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        h.ui.state.overlay = Some(Mode::Settings);
        h.ui.state.capturing = true;
        h.ui.state.capturing_key = Some(CutKey::Play);
        h.ui.state.settings.last_area = Some(RectI::new(10, 10, 200, 100));
        send(&mut h, Event::LastArea);
        let a = &h.ui.state;
        assert_eq!((a.mode, a.overlay, a.capturing, a.capturing_key), (Mode::Saved, None, false, None));
        assert!(a.saved.is_none());
    }

    /// The empty trim window keeps its "Choose a video" button on screen at every height a phone
    /// held sideways gives it, and in a window as tall as the desktop one.
    #[test]
    fn choose_a_video_stays_on_screen_when_short() {
        i18n::set("en");
        for h_pt in [660.0, 400.0, 280.0, 200.0] {
            let mut h = host(Mode::Cutter, (700.0, h_pt), 1.0);
            h.ui.set_accessibility_enabled(true);
            h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
            h.settle();
            let node = h.ui.accessibility_nodes().iter().find(|n| n.label == "Choose a video").map(|n| n.rect);
            let r = node.unwrap_or_else(|| panic!("no Choose a video at height {h_pt}"));
            assert!(r.top >= 0.0 && r.bottom <= h_pt, "Choose a video off screen at height {h_pt}: {r:?}");
        }
    }

    fn labels(h: &mut Headless<App>) -> Vec<String> {
        h.ui.set_accessibility_enabled(true);
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        h.ui.accessibility_nodes().iter().map(|n| n.label.clone()).collect()
    }

    /// The bar after a take offers what acts on the recording; the bar waiting on the last area
    /// (the tray's Last area again, nothing recorded since) offers none of it.
    #[test]
    fn the_bar_offers_recording_actions_only_with_a_recording() {
        i18n::set("en");
        let recorded = App { mode: Mode::Saved, note: tr("Saved!"), saved: Some("C:/v/a.mp4".into()), ..App::default() };
        let size = (bar_width(&recorded), BAR.1);
        let l = labels(&mut host_with(recorded, size, 1.0));
        for want in ["Trim the recording", "Show the recording in its folder"] {
            assert!(l.iter().any(|x| x == want), "missing {want}: {l:?}");
        }
        let waiting = App { mode: Mode::Saved, area_kept: true, ..App::default() };
        let size = (bar_width(&waiting), BAR.1);
        let l = labels(&mut host_with(waiting, size, 1.0));
        for gone in ["Trim the recording", "Show the recording in its folder", "Share the recording"] {
            assert!(!l.iter().any(|x| x == gone), "{gone} shown with nothing recorded: {l:?}");
        }
    }

    /// Taps the control a screen reader calls `label` (a window at 100 %).
    fn tap_label(h: &mut Headless<App>, label: &str) {
        let all = labels(h);
        let r = h.ui.accessibility_nodes().iter().find(|n| n.label == label).unwrap_or_else(|| panic!("no {label}: {all:?}")).rect;
        h.tap(r.center_x(), r.center_y());
        h.settle();
    }

    /// Another window takes the keyboard in the middle of a drag: the area drawn so far stays, for
    /// `follow_drag` to go on with, and a release gives it to the recording once.
    #[test]
    #[cfg(windows)]
    fn a_drag_survives_losing_the_keyboard() {
        use drawnui::PointerKind;
        let mut h = host_with(App { mode: Mode::Picking, ..App::default() }, (1000.0, 700.0), 1.0);
        let shot = platform::Shot { width: 1000, height: 700, bgra: vec![255; 1000 * 700 * 4] };
        let picker = h.ui.state.picker;
        h.ui.tree.get_mut(picker).unwrap().control_mut().start(shot, 1.0, Vec::new(), (200, 150), None);
        for (kind, x, y, at) in [
            (PointerKind::Down, 200.0, 150.0, 1000.0),
            (PointerKind::Move, 400.0, 300.0, 1016.0),
            (PointerKind::Cancel, 400.0, 300.0, 1032.0),
            (PointerKind::Hover, 500.0, 400.0, 1048.0),
        ] {
            h.ui.pointer(kind, x, y, at);
            h.frame_after(16.0);
        }
        let mut control = h.ui.tree.get_mut(picker).unwrap();
        assert_eq!(control.control_mut().area(), Some(RectI::new(200, 150, 200, 150)));
        control.control_mut().drag_to((600, 450));
        assert_eq!(control.control_mut().release().map(|r| r.0), Some(RectI::new(200, 150, 400, 300)));
        assert_eq!(control.control_mut().release(), None);
    }

    /// The red line of the picker is the recording's, to the pixel, at every scale and whichever way
    /// the area is drawn; the area starts at the mouse's press and is recorded as shown.
    #[test]
    fn the_picker_shows_what_is_recorded() {
        use drawnui::PointerKind;
        const RED_LINE: Color = Color::from_rgb(229, 72, 77);
        let monitor = RectI::new(0, 0, 1000, 700);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for (from, to) in [((201, 151), (602, 454)), ((602, 454), (201, 151)), ((602, 151), (201, 454)), ((201, 454), (602, 151))] {
                let mut h = host_with(App { mode: Mode::Picking, ..App::default() }, (1000.0 / scale, 700.0 / scale), scale);
                let shot = platform::Shot { width: 1000, height: 700, bgra: vec![255; 1000 * 700 * 4] };
                let picker = h.ui.state.picker;
                h.ui.tree.get_mut(picker).unwrap().control_mut().start(shot, scale, Vec::new(), from, None);
                h.ui.pointer(PointerKind::Down, from.0 as f32, from.1 as f32, 1000.0);
                h.ui.pointer(PointerKind::Move, (from.0 + to.0) as f32 / 2.0, (from.1 + to.1) as f32 / 2.0, 1016.0);
                h.ui.pointer(PointerKind::Move, to.0 as f32, to.1 as f32, 1032.0);
                h.settle();
                let area = h.ui.tree.get_mut(picker).unwrap().control_mut().area().unwrap();
                assert_eq!(selection::finish(area, monitor), Some(area), "recorded as shown");
                let corner = (if to.0 > from.0 { area.x } else { area.right() }, if to.1 > from.1 { area.y } else { area.bottom() });
                assert_eq!(corner, from, "the corner pressed stays");
                let (outer, line) = selection::frame(area, monitor, scale);
                let red: Vec<i32> = (0..1000).filter(|&x| h.pixel(x, 300) == RED_LINE).collect();
                let ring: Vec<i32> = (outer.x..area.x).chain(area.right()..outer.right()).collect();
                assert_eq!((red, line * 2), (ring.clone(), ring.len() as i32), "across, {scale}");
                let red: Vec<i32> = (0..700).filter(|&y| h.pixel(400, y) == RED_LINE).collect();
                assert_eq!(red, (outer.y..area.y).chain(area.bottom()..outer.bottom()).collect::<Vec<_>>(), "down, {scale}");
            }
        }
    }

    #[test]
    fn the_trim_windows_menus_work_from_the_keyboard() {
        i18n::set("en");
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        assert_eq!(h.ui.state.menu.narrow, Some(false));
        h.press_key("F10");
        assert_eq!(h.ui.state.menu.bar_title, Some(0), "F10 lights File");
        h.press_key("ArrowDown");
        h.settle();
        assert_eq!(h.ui.state.menu.open, Some(crate::menu::FILE_MENU));
        assert_eq!(h.ui.state.menu.highlighted, Some(0), "Open video… lit");
        h.press_key("ArrowRight");
        h.settle();
        assert_eq!(h.ui.state.menu.open, Some(crate::menu::EDIT_MENU));
        h.press_key("Escape");
        h.settle();
        assert_eq!(h.ui.state.menu.open, None);
        h.key_down("KeyE", Modifiers { alt: true, ..Default::default() });
        h.settle();
        // macOS: Option + a letter types a character, menus have no access letters.
        let by_letter = |menu| if cfg!(target_os = "macos") { None } else { Some(menu) };
        assert_eq!(h.ui.state.menu.open, by_letter(crate::menu::EDIT_MENU), "Alt+E opens Edit (not on macOS)");
        // Closes Edit; with no menu open (macOS) Esc would close the trim window.
        if !cfg!(target_os = "macos") {
            h.press_key("Escape");
            h.settle();
        }
        // Help > About opens over the trim window, which stays; Esc closes only the card.
        if cfg!(target_os = "macos") {
            // No Option + letter there: F10 onto the bar, then the title's letter.
            h.press_key("F10");
            h.press_key("KeyH");
        } else {
            h.key_down("KeyH", Modifiers { alt: true, ..Default::default() });
        }
        h.settle();
        h.press_key("End");
        h.press_key("Enter");
        h.settle();
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Cutter, Some(Mode::About)));
        h.press_key("Escape");
        h.settle();
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Cutter, None));
        // A title with no ASCII letter (Russian "Файл") builds.
        i18n::set("ru");
        let mut ru = host(Mode::Cutter, cutter::SIZE, 1.0);
        ru.key_down("KeyA", Modifiers { alt: true, ..Default::default() });
        ru.settle();
        assert_eq!(ru.ui.state.menu.open, by_letter(crate::menu::FILE_MENU), "Alt+Ф (the A key) opens Файл (not on macOS)");
        i18n::set("en");
        let mut h = host(Mode::Cutter, (500.0, 600.0), 1.0);
        assert_eq!(h.ui.state.menu.narrow, Some(true));
        h.press_key("F10");
        h.settle();
        assert_eq!(h.ui.state.menu.open, Some(crate::menu::HAMBURGER), "narrow: F10 opens the drawer");
    }

    /// Esc closes each panel, About's button too; Settings has one only as a card over a window,
    /// where no title bar closes it.
    #[test]
    fn panels_close_by_button_and_escape() {
        i18n::set("en");
        let mut h = host(Mode::About, PANEL, 1.0);
        tap_label(&mut h, "Close");
        assert_eq!(h.ui.state.mode, Mode::Idle);
        assert!(!labels(&mut host(Mode::Settings, SETTINGS_PANEL, 1.0)).iter().any(|l| l == "Close"));
        let mut h = host(Mode::Cutter, cutter::SIZE, 1.0);
        send(&mut h, Event::Settings);
        tap_label(&mut h, "Close");
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Cutter, None));
        for (mode, size) in [(Mode::About, PANEL), (Mode::Settings, SETTINGS_PANEL), (Mode::Welcome, WELCOME_PANEL)] {
            let mut h = host(mode, size, 1.0);
            h.press_key("Escape");
            h.settle();
            assert_eq!(h.ui.state.mode, Mode::Idle, "{mode:?}: Esc");
        }
    }

    /// A click on a checkbox's box and one anywhere else on its row both toggle it, once.
    #[test]
    fn checkboxes_toggle_from_the_box_and_the_row() {
        // Saves go to a scratch folder, never to the user's settings.
        unsafe { std::env::set_var("APPDATA", std::env::temp_dir().join("drawncut-tests")) };
        let mut h = host(Mode::Settings, SETTINGS_PANEL, 1.25);
        assert!(h.ui.state.settings.sound);
        labels(&mut h);
        let r = h.ui.accessibility_nodes().iter().find(|n| n.label == "Record sound").unwrap().rect;
        // Its box at the right, its title at the left.
        h.tap((r.right - 24.0) * 1.25, r.center_y() * 1.25);
        h.settle();
        assert!(!h.ui.state.settings.sound, "box");
        h.tap((r.left + 40.0) * 1.25, r.center_y() * 1.25);
        h.settle();
        assert!(h.ui.state.settings.sound, "row");
    }

    /// The Language row opens its list; a pick there saves the language and the window speaks it,
    /// still on Settings.
    #[test]
    fn the_language_menu_switches_the_window() {
        unsafe { std::env::set_var("APPDATA", std::env::temp_dir().join("drawncut-tests")) };
        let mut h = host(Mode::Settings, SETTINGS_PANEL, 1.0);
        let label = |h: &Headless<App>| h.ui.accessibility_nodes().iter().map(|n| n.label.clone()).collect::<Vec<_>>();
        h.ui.set_accessibility_enabled(true);
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        let row = h.ui.accessibility_nodes().iter().find(|n| n.label.starts_with("Language: ")).map(|n| n.id).expect("Language row");
        h.ui.accessibility_activate(row);
        h.settle();
        assert!(h.ui.state.popup.is_some(), "the row opens the list");
        h.press_key("Escape");
        h.settle();
        assert_eq!(h.ui.state.mode, Mode::Settings, "Esc closes only the list");
        h.ui.accessibility_activate(row);
        h.settle();
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        let deutsch = h.ui.accessibility_nodes().iter().find(|n| n.label == "Deutsch").map(|n| n.id).expect("Deutsch in the list");
        h.ui.accessibility_activate(deutsch);
        h.settle();
        assert_eq!(h.ui.state.settings.language, "de");
        assert_eq!(h.ui.state.mode, Mode::Settings);
        h.frame_after(drawnui::ACCESSIBILITY_INTERVAL_MS);
        h.settle();
        let names = label(&h);
        assert!(names.iter().any(|n| n == "Ton aufnehmen"), "the window speaks German: {names:?}");
        i18n::set("en");
    }

    /// Draws Settings, About and the bars at 125 % in every language into the folder
    /// DRAWNCUT_TEST_PNG, to look at them: `cargo test panel_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn panel_pictures() {
        let dir = std::env::var("DRAWNCUT_TEST_PNG").unwrap_or_else(|_| ".".into());
        for (lang, _) in i18n::LANGUAGES {
            i18n::set(lang);
            let saved = Some(PathBuf::from("C:/v/a.mp4"));
            for (name, app) in [
                ("settings", App { mode: Mode::Settings, ..App::default() }),
                ("about", App { mode: Mode::About, ..App::default() }),
                ("welcome", App { mode: Mode::Welcome, ..App::default() }),
                ("countdown", App { mode: Mode::Countdown, count: 3, ..App::default() }),
                ("recording", App { mode: Mode::Recording, elapsed: "01:05".into(), ..App::default() }),
                ("saved", App { mode: Mode::Saved, note: tr("Saved!"), saved: saved.clone(), area_kept: true, ..App::default() }),
                ("saved-new", App { mode: Mode::Saved, note: tr("Saved!"), saved, ..App::default() }),
                ("waiting", App { mode: Mode::Saved, area_kept: true, ..App::default() }),
                ("cancelled", App { mode: Mode::Saved, note: tr("Cancelled"), area_kept: true, ..App::default() }),
            ] {
                let size = match app.mode {
                    Mode::Settings => SETTINGS_PANEL,
                    Mode::About => PANEL,
                    Mode::Welcome => WELCOME_PANEL,
                    _ => (bar_width(&app), BAR.1),
                };
                let mut h = host_with(app, size, 1.25);
                h.hover(200.0, 150.0);
                h.settle();
                h.save_png(&format!("{dir}/{lang}-{name}.png"));
            }
        }
        i18n::set("en");
    }

    /// Settings as the README and the help page show it (every language, no hover, a neutral folder) into
    /// DRAWNCUT_TEST_PNG: `cargo test readme_picture -- --ignored`.
    #[test]
    #[ignore]
    fn readme_picture() {
        let dir = std::env::var("DRAWNCUT_TEST_PNG").unwrap_or_else(|_| ".".into());
        for (lang, _) in i18n::LANGUAGES {
            i18n::set(lang);
            let mut app = App { mode: Mode::Settings, ..App::default() };
            app.settings.folder = PathBuf::from(r"C:\Users\You\Videos");
            let mut h = host_with(app, SETTINGS_PANEL, 1.25);
            h.settle();
            h.save_png(&format!("{dir}/settings-{lang}.png"));
        }
        i18n::set("en");
    }

    /// Opens DRAWNCUT_TEST_IN in the cutter, moves through it with the keys, sets the kept
    /// part, and draws the window in English, German and Russian into DRAWNCUT_TEST_PNG.
    /// Real decoder: `cargo test cutter_pictures -- --ignored`.
    #[test]
    #[ignore]
    fn cutter_pictures() {
        let dir = std::env::var("DRAWNCUT_TEST_PNG").unwrap_or_else(|_| ".".into());
        let video = PathBuf::from(std::env::var("DRAWNCUT_TEST_IN").expect("DRAWNCUT_TEST_IN"));
        let wait = |h: &mut Headless<App>, ms: f64| {
            for _ in 0..(ms / 50.0) as u32 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                h.frame_after(50.0);
            }
        };
        for lang in ["en", "de", "ru"] {
            i18n::set(lang);
            let size = if lang == "ru" { (1400.0, 900.0) } else { cutter::SIZE };
            let mut h = host(Mode::Idle, size, 1.25);
            REAL_EVENTS.set(true);
            *WAKE.lock().unwrap() = Some((h.ui.waker(), ControlId::from(h.ui.state.mailbox)));
            post(Event::Cut(video.clone()));
            wait(&mut h, 2500.0);
            assert_eq!(h.ui.state.mode, Mode::Cutter);
            for _ in 0..30 {
                h.press_key("ArrowRight");
            }
            h.press_key("KeyI");
            h.press_key("End");
            h.key_down("ArrowLeft", Modifiers { shift: true, ..Default::default() });
            h.press_key("KeyO");
            wait(&mut h, 600.0);
            let (start, end, frame) = h.ui.state.cutter.kept();
            assert_eq!(start / frame, 30, "I at frame 30");
            assert!(end > start, "O after I");
            // Taking the end handle by its middle and dragging it 100 px left moves the end by 100 px.
            if lang == "en" {
                let r = h.rect(h.ui.state.cutter.timeline_id());
                let (_, end, _) = h.ui.state.cutter.kept();
                let duration = h.ui.state.cutter.duration();
                let grip = 12.0 * 1.25;
                let (x0, x1) = (r.left + grip, r.right - grip);
                let xe = x0 + (x1 - x0) * end as f32 / duration as f32;
                let y = r.center_y();
                eprintln!("timeline rect {r:?}, end handle middle at {}", xe + grip / 2.0);
                h.pan((xe + grip / 2.0, y), (xe + grip / 2.0 - 100.0, y), 200.0, 10);
                h.settle();
                let (_, moved, _) = h.ui.state.cutter.kept();
                let px = (end - moved) as f32 / duration as f32 * (x1 - x0);
                eprintln!("end moved {px} px");
                assert!((px - 100.0).abs() < 3.0, "end moved {px} px");
                // Undo: the drag, then O, then I, each in one step.
                let ctrl = Modifiers { ctrl: true, ..Default::default() };
                h.key_down("KeyZ", ctrl);
                assert_eq!(h.ui.state.cutter.kept().1, end, "undo the drag");
                h.key_down("KeyZ", ctrl);
                assert_eq!(h.ui.state.cutter.kept().1, duration, "undo O");
                h.key_down("KeyZ", ctrl);
                assert_eq!(h.ui.state.cutter.kept().0, 0, "undo I");
                h.key_down("KeyY", ctrl);
                assert_eq!(h.ui.state.cutter.kept().0 / frame, 30, "redo I");
                h.key_down("KeyZ", Modifiers { ctrl: true, shift: true, ..Default::default() });
                assert_eq!(h.ui.state.cutter.kept().1, end, "redo O with Ctrl+Shift+Z");
            }
            h.hover(300.0, 560.0);
            h.settle();
            h.save_png(&format!("{dir}/{lang}-cutter.png"));
        }
        *WAKE.lock().unwrap() = None;
        i18n::set("en");
    }

    /// A folder of made-up media for the browser: names with sizes, no real pictures or sound.
    #[cfg(windows)]
    fn media_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("drawncut-browser-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Older")).unwrap();
        for (i, file) in ["take 10.mp4", "take 2.mp4", "song.mp3", "notes.txt", "Take 1.mov"].iter().enumerate() {
            std::fs::write(folder.join(file), vec![0u8; 2048 * (i + 1)]).unwrap();
        }
        folder
    }

    /// Real time passes for the workers, frames for the app.
    #[cfg(windows)]
    fn wait_until(h: &mut Headless<App>, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..200 {
            h.frame_after(25.0);
            if done(&h.ui.state) {
                h.frame_after(25.0);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("never: {what}");
    }

    /// Tests that use real worker threads share the one waker: one at a time.
    #[cfg(windows)]
    static WORKERS: Mutex<()> = Mutex::new(());

    /// The browser on `folder`, as the menu opens it.
    #[cfg(windows)]
    fn browse(folder: &std::path::Path, size: (f32, f32), scale: f32) -> Headless<App> {
        browse_in(host(Mode::Idle, size, scale), folder)
    }

    #[cfg(windows)]
    fn browse_in(mut h: Headless<App>, folder: &std::path::Path) -> Headless<App> {
        *WAKE.lock().unwrap() = Some((h.ui.waker(), ControlId::from(h.ui.state.mailbox)));
        REAL_EVENTS.set(true);
        INBOX.lock().unwrap().clear();
        h.ui.state.settings.browsing.volume = 0.0;
        post(Event::Browse(crate::browser::Msg::Open(Some(folder.to_path_buf()))));
        let folder = folder.to_path_buf();
        wait_until(&mut h, "the folder", |app| app.browser.showing(&folder));
        h
    }

    /// Folders first, media only, Explorer's order; the arrows go through the files, Backspace up
    /// and back again; typing in the address moves nothing.
    #[test]
    #[cfg(windows)]
    fn the_browser_goes_through_a_folder_with_the_keys() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("keys");
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        assert_eq!(h.ui.state.mode, Mode::Browser);
        assert_eq!(h.ui.state.browser.names(), ["Older", "song.mp3", "Take 1.mov", "take 2.mp4", "take 10.mp4"]);
        h.ui.set_keyboard_navigation(true);
        for want in ["Older", "song.mp3", "Take 1.mov"] {
            h.press_key("ArrowDown");
            assert_eq!(h.ui.state.browser.chosen_name(), want);
        }
        h.press_key("End");
        assert_eq!(h.ui.state.browser.chosen_name(), "take 10.mp4");
        h.press_key("Home");
        h.press_key("Enter");
        let older = folder.join("Older");
        wait_until(&mut h, "into the folder", |app| app.browser.showing(&older));
        assert!(h.ui.state.browser.names().is_empty());
        h.press_key("Backspace");
        wait_until(&mut h, "up again", |app| app.browser.showing(&folder));
        assert_eq!(h.ui.state.browser.chosen_name(), "Older", "the folder left is the one chosen");
        h.key_down("ArrowLeft", Modifiers { alt: true, ..Default::default() });
        wait_until(&mut h, "back", |app| app.browser.showing(&older));
        // In the address the keys belong to the text; Escape gives them back.
        h.key_down("KeyL", Modifiers { ctrl: true, ..Default::default() });
        h.frame_after(16.0);
        h.press_key("Backspace");
        h.press_key("Escape");
        assert_eq!(h.ui.state.mode, Mode::Browser, "Escape left the address, not the window");
        assert!(h.ui.state.browser.showing(&older));
        h.press_key("Escape");
        assert_eq!(h.ui.state.mode, Mode::Idle);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A file dragged goes out once, with what is chosen left as it was; a short pull is a click, a
    /// finger scrolls.
    #[test]
    #[cfg(windows)]
    fn a_file_is_dragged_out_of_the_browser() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("dragged");
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        labels(&mut h);
        let row = |h: &Headless<App>, label: &str| {
            let id = h.ui.accessibility_nodes().iter().find(|n| n.label.starts_with(label)).unwrap().control;
            h.rect(id)
        };
        let r = row(&h, "song.mp3");
        h.tap(r.left + 60.0, r.center_y());
        assert_eq!(h.ui.state.browser.chosen_name(), "song.mp3");
        let r = row(&h, "take 2.mp4");
        let from = (r.left + 60.0, r.center_y());
        h.pan(from, (from.0 + 3.0, from.1), 60.0, 3);
        assert!(h.ui.state.browser.dragged.is_empty(), "too short");
        h.tap(row(&h, "song.mp3").left + 60.0, row(&h, "song.mp3").center_y());
        h.pan(from, (from.0 + 40.0, from.1 + 90.0), 200.0, 12);
        assert_eq!(h.ui.state.browser.dragged, [folder.join("take 2.mp4")]);
        assert_eq!(h.ui.state.browser.chosen_name(), "song.mp3");
    }

    /// A click chooses, a click on a column's name sorts by it, its edge makes it wider, dragging
    /// the name moves the column.
    #[test]
    #[cfg(windows)]
    fn the_browsers_columns_sort_resize_and_move() {
        use crate::settings::Column;
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("columns");
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        let node = |h: &mut Headless<App>, label: &str| {
            labels(h);
            let n = h.ui.accessibility_nodes().iter().find(|n| n.label.starts_with(label)).unwrap_or_else(|| panic!("no {label}"));
            let id = n.control;
            h.rect(id)
        };
        let r = node(&mut h, "song.mp3");
        h.tap(r.left + 60.0, r.center_y());
        assert_eq!(h.ui.state.browser.chosen_name(), "song.mp3");
        let r = node(&mut h, "Size");
        h.tap(r.center_x(), r.center_y());
        assert_eq!((h.ui.state.settings.browsing.sort, h.ui.state.settings.browsing.descending), (Column::Size, true));
        assert_eq!(h.ui.state.browser.names(), ["Older", "Take 1.mov", "song.mp3", "take 2.mp4", "take 10.mp4"]);
        let columns = |h: &Headless<App>| h.ui.state.settings.browsing.columns.clone();
        let before = columns(&h);
        let r = node(&mut h, "Name");
        h.pan((r.right + 1.0, r.center_y()), (r.right + 61.0, r.center_y()), 120.0, 6);
        assert!((columns(&h)[0].1 - before[0].1 - 60.0).abs() < 2.0, "{:?}", columns(&h)[0]);
        let r = node(&mut h, "Size");
        h.pan((r.center_x(), r.center_y()), (r.center_x() - 230.0, r.center_y()), 200.0, 8);
        let shown: Vec<Column> = columns(&h).iter().map(|c| c.0).collect();
        assert_eq!(shown[..4], [Column::Name, Column::Size, Column::Length, Column::Modified], "moved before Length");
        assert_eq!(h.ui.state.settings.browsing.sort, Column::Size, "a drag is no click");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// `seconds` of a quiet tone as a WAV file.
    #[cfg(windows)]
    fn tone(path: &std::path::Path, seconds: f32) {
        let samples: Vec<u8> = (0..(8000.0 * seconds) as i32).flat_map(|i| (((i as f32 * 0.35).sin() * 9000.0) as i16).to_le_bytes()).collect();
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + samples.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        // PCM, one channel, 8000 samples a second of 16 bits.
        wav.extend([1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend((samples.len() as u32).to_le_bytes());
        wav.extend(samples);
        std::fs::write(path, wav).unwrap();
    }

    /// At its end a file plays again; with "play next" on the next one that can play does, broken
    /// ones and folders passed over, and the last one stays.
    #[test]
    #[cfg(windows)]
    fn the_preview_loops_or_goes_on() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("next");
        for file in ["song.mp3", "take 10.mp4", "Take 1.mov", "take 2.mp4"] {
            std::fs::remove_file(folder.join(file)).unwrap();
        }
        for (file, broken) in [("a.wav", false), ("b.mp4", true), ("c.mp3", true), ("d.wav", false), ("e.mp4", true)] {
            if broken { std::fs::write(folder.join(file), [0u8; 4096]).unwrap() } else { tone(&folder.join(file), 0.6) }
        }
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        h.press_key("ArrowDown");
        h.press_key("ArrowDown");
        for _ in 0..2 {
            wait_until(&mut h, "near its end", |app| app.browser.position() > 4_000_000);
            wait_until(&mut h, "from the start again", |app| app.browser.playing() && app.browser.position() < 2_000_000);
        }
        assert_eq!(h.ui.state.browser.chosen_name(), "a.wav", "loops the one chosen");
        h.press_key("KeyN");
        assert!(h.ui.state.settings.browsing.auto_next);
        wait_until(&mut h, "the next one that plays", |app| app.browser.chosen_name() == "d.wav" && app.browser.playing());
        wait_until(&mut h, "the end of the list", |app| app.browser.chosen_name() == "e.mp4" && !app.browser.playing());
        // Minimized no frame is drawn, and it goes on all the same.
        h.press_key("Home");
        h.press_key("ArrowDown");
        drawnui::App::visibility(&mut h.ui, false);
        let mut now = h.time_ms();
        for _ in 0..200 {
            now += 20.0;
            h.ui.run_due(now);
            std::thread::sleep(std::time::Duration::from_millis(20));
            if h.ui.state.browser.chosen_name() == "d.wav" && h.ui.state.browser.playing() {
                break;
            }
        }
        assert_eq!(h.ui.state.browser.chosen_name(), "d.wav", "minimized");
        drawnui::App::visibility(&mut h.ui, true);
        assert!(h.ui.state.minimized.is_none(), "back to frames");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Files made, renamed, written on and deleted outside show in the list by themselves; the file
    /// chosen, its picture and the place in the list stay.
    #[test]
    #[cfg(windows)]
    fn the_browser_follows_the_folder() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("follow");
        for file in ["song.mp3", "take 10.mp4", "Take 1.mov", "take 2.mp4"] {
            std::fs::remove_file(folder.join(file)).unwrap();
        }
        let _ = std::fs::remove_dir(folder.join("Older"));
        for i in 10..90 {
            photo(&folder.join(format!("p{i}.bmp")), 60, 40);
        }
        for view in [crate::settings::View::Details, crate::settings::View::Tiles] {
            let mut h = host(Mode::Idle, crate::browser::SIZE, 1.0);
            h.ui.state.settings.browsing.view = view;
            let mut h = browse_in(h, &folder);
            for _ in 0..41 {
                h.press_key("ArrowRight");
            }
            wait_until(&mut h, "the picture", |app| app.browser.chosen_name() == "p50.bmp" && app.browser.photo_size() == Some((60, 40)));
            let place = |h: &mut Headless<App>, name: &str| {
                labels(h);
                h.ui.accessibility_nodes().iter().find(|n| n.label.starts_with(name)).expect("on screen").rect.top
            };
            let at = place(&mut h, "p50.bmp");
            // Eight above it, so that tiles keep their columns too.
            for i in 0..8 {
                photo(&folder.join(format!("a{i}.bmp")), 30, 20);
            }
            wait_until(&mut h, "new files", |app| app.browser.names().len() == 88);
            wait_until(&mut h, "their facts", |app| app.browser.fact("a7.bmp", crate::settings::Column::Dimensions) == "30 × 20");
            assert_eq!(h.ui.state.browser.chosen_name(), "p50.bmp");
            assert_eq!(place(&mut h, "p50.bmp"), at, "{view:?}: what is on screen stays in its place");
            for i in 0..8 {
                std::fs::remove_file(folder.join(format!("a{i}.bmp"))).unwrap();
            }
            wait_until(&mut h, "they are gone", |app| app.browser.names().len() == 80);
            assert_eq!(place(&mut h, "p50.bmp"), at, "{view:?}: after files went");
            std::fs::rename(folder.join("p50.bmp"), folder.join("p50 best.bmp")).unwrap();
            wait_until(&mut h, "the new name", |app| app.browser.chosen_name() == "p50 best.bmp");
            assert_eq!(h.ui.state.browser.photo_size(), Some((60, 40)));
            photo(&folder.join("p50 best.bmp"), 90, 50);
            wait_until(&mut h, "written on", |app| app.browser.photo_size() == Some((90, 50)));
            assert_eq!(h.ui.state.browser.fact("p50 best.bmp", crate::settings::Column::Name), "p50 best.bmp");
            std::fs::remove_file(folder.join("p50 best.bmp")).unwrap();
            wait_until(&mut h, "the next one", |app| app.browser.chosen_name() == "p51.bmp" && app.browser.photo_size().is_some());
            photo(&folder.join("p50.bmp"), 60, 40);
            wait_until(&mut h, "back", |app| app.browser.names().len() == 80);
        }
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        let above = folder.parent().unwrap().to_path_buf();
        std::fs::remove_dir_all(&folder).unwrap();
        wait_until(&mut h, "the folder above", |app| app.browser.showing(&above));
    }

    /// The file in the preview plays on while other folders are looked through, and after it the
    /// rest of its own folder; back there it is selected again. A click beside the files ends it.
    #[test]
    #[cfg(windows)]
    fn the_preview_stays_when_the_folder_is_left() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("stay");
        for file in ["song.mp3", "take 10.mp4", "Take 1.mov", "take 2.mp4"] {
            std::fs::remove_file(folder.join(file)).unwrap();
        }
        tone(&folder.join("a.wav"), 1.5);
        tone(&folder.join("b.wav"), 30.0);
        tone(&folder.join("Older").join("other.wav"), 5.0);
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        let names = |h: &Headless<App>| (h.ui.state.browser.chosen_name().to_string(), h.ui.state.browser.previewed_name().to_string());
        h.press_key("KeyN");
        h.press_key("Home");
        h.press_key("ArrowDown");
        wait_until(&mut h, "a plays", |app| app.browser.playing() && app.browser.position() > 1_000_000);
        h.press_key("ArrowUp");
        assert_eq!(names(&h), ("Older".into(), "a.wav".into()), "a folder selected leaves the preview alone");
        assert!(h.ui.state.browser.playing());
        let older = folder.join("Older");
        h.press_key("Enter");
        wait_until(&mut h, "the other folder", |app| app.browser.showing(&older));
        assert_eq!(names(&h), ("".into(), "a.wav".into()));
        assert!(h.ui.state.browser.playing(), "plays on");
        wait_until(&mut h, "the next one of its own folder", |app| app.browser.previewed_name() == "b.wav" && app.browser.playing());
        assert_eq!(names(&h).0, "");
        wait_until(&mut h, "b is heard", |app| app.browser.position() > 3_000_000);
        h.press_key("Backspace");
        wait_until(&mut h, "back", |app| app.browser.showing(&folder));
        assert_eq!(names(&h), ("Older".into(), "b.wav".into()));
        send(&mut h, Event::Browse(crate::browser::Msg::Open(Some(folder.clone()))));
        wait_until(&mut h, "read again", |app| app.browser.chosen_name() == "b.wav");
        assert!(h.ui.state.browser.playing() && h.ui.state.browser.position() > 3_000_000, "goes on where it was");
        labels(&mut h);
        let r = h.ui.accessibility_nodes().iter().find(|n| n.label.starts_with("Name")).unwrap().rect;
        h.tap(r.center_x(), r.center_y());
        assert_eq!(names(&h).0, "b.wav", "a column's name only sorts");
        // Muted lasts, and the volume saved stays one to be heard.
        h.ui.state.settings.browsing.volume = 0.5;
        h.press_key("KeyM");
        assert!(h.ui.state.settings.to_text().contains("browser_volume=0.5"));
        labels(&mut h);
        let r = h.ui.accessibility_nodes().iter().find(|n| n.label == "Files").unwrap().rect;
        h.tap(r.center_x(), r.top + 400.0);
        assert_eq!(names(&h), ("".into(), "".into()), "a click beside the files");
        assert!(!h.ui.state.browser.playing());
        send(&mut h, Event::Browse(crate::browser::Msg::Open(Some(older.clone()))));
        wait_until(&mut h, "the other one", |app| app.browser.showing(&older));
        h.press_key("ArrowDown");
        wait_until(&mut h, "another file", |app| app.browser.previewed_name() == "other.wav" && app.browser.playing());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A picture file of one color.
    #[cfg(windows)]
    fn photo(path: &std::path::Path, width: u32, height: u32) {
        let row = (width * 3).next_multiple_of(4);
        let mut file = b"BM".to_vec();
        for n in [54 + row * height, 0, 54, 40, width, height, 1 | 24 << 16, 0, row * height, 0, 0, 0, 0] {
            file.extend(n.to_le_bytes());
        }
        file.resize((54 + row * height) as usize, 120);
        std::fs::write(path, file).unwrap();
    }

    /// A new start opens the folder left last, the drives too; a click after the address selects
    /// all of it, a click inside keeps its place.
    #[test]
    #[cfg(windows)]
    fn the_browser_remembers_its_folder_and_selects_the_address() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("last");
        let h = browse(&folder, crate::browser::SIZE, 1.0);
        let text = h.ui.state.settings.to_text();
        drop(h);
        let start = |settings: Settings| {
            let mut h = host(Mode::Idle, crate::browser::SIZE, 1.0);
            h.ui.state.settings = settings;
            *WAKE.lock().unwrap() = Some((h.ui.waker(), ControlId::from(h.ui.state.mailbox)));
            post(Event::OpenFolder);
            h
        };
        let mut h = start(Settings::parse(&text));
        wait_until(&mut h, "the folder left last", |app| app.browser.showing(&folder));
        let address = h.ui.state.browser.address();
        let selected = |h: &mut Headless<App>| {
            h.key_down("KeyC", Modifiers { ctrl: true, ..Default::default() });
            h.take_clipboard()
        };
        let r = h.rect(address);
        h.tap(r.right - 12.0, r.center_y());
        assert_eq!(selected(&mut h), Some(folder.display().to_string()), "all of it");
        h.press_key("Escape");
        h.frame_after(1000.0);
        h.tap(r.left + 60.0, r.center_y());
        assert_eq!(selected(&mut h), None, "a click inside only places the caret");
        let mut drives = Settings::default();
        drives.browsing.folder = Some(PathBuf::new());
        let mut h = start(Settings::parse(&drives.to_text()));
        wait_until(&mut h, "the drives", |app| app.browser.showing(std::path::Path::new("")));
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The browser over an open video gives it back; opened from the bar, the bar; a take started
    /// from it closes everything for good.
    #[test]
    #[cfg(windows)]
    fn closing_the_browser_goes_back_to_where_it_was_opened() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        i18n::set("en");
        let folder = media_folder("windows");
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        // As Trim does; the file is no real video, so the trim window opens with an error.
        h.press_key("End");
        h.press_key("Enter");
        h.frame_after(16.0);
        assert_eq!(h.ui.state.mode, Mode::Cutter);
        send(&mut h, Event::CloseAsked);
        assert_eq!(h.ui.state.mode, Mode::Browser, "the trim window goes back to the browser");
        // A card over the browser closes first.
        send(&mut h, Event::Settings);
        assert_eq!(h.ui.state.overlay, Some(Mode::Settings));
        send(&mut h, Event::CloseAsked);
        assert_eq!((h.ui.state.mode, h.ui.state.overlay), (Mode::Browser, None));
        send(&mut h, Event::CloseAsked);
        assert_eq!(h.ui.state.mode, Mode::Idle);
        h.ui.state.mode = Mode::Saved;
        h.ui.state.settings.last_area = Some(RectI::new(10, 10, 200, 100));
        send(&mut h, Event::OpenFolder);
        assert_eq!(h.ui.state.mode, Mode::Browser);
        send(&mut h, Event::CloseAsked);
        assert_eq!(h.ui.state.mode, Mode::Saved, "the bar it was opened from is back");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A folder with thousands of files opens at once and steps on without waiting.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn browser_speed() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let folder = media_folder("speed");
        for i in 0..3000 {
            std::fs::write(folder.join(format!("clip {i}.mp4")), [0u8; 64]).unwrap();
        }
        let start = std::time::Instant::now();
        let mut h = browse(&folder, crate::browser::SIZE, 1.0);
        println!("open: {:?}", start.elapsed());
        let mut worst = std::time::Duration::ZERO;
        let start = std::time::Instant::now();
        for _ in 0..200 {
            let step = std::time::Instant::now();
            h.press_key("ArrowDown");
            h.frame_after(16.0);
            worst = worst.max(step.elapsed());
        }
        println!("200 steps: {:?}, the slowest {worst:?}", start.elapsed());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The browser as pictures, on a folder of real media (`DRAWNCUT_TEST_DIR`), into
    /// `DRAWNCUT_TEST_PNG`: every view, a video and a sound playing, German.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn browser_pictures() {
        let _one = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::var("DRAWNCUT_TEST_PNG").unwrap_or_else(|_| ".".into());
        let folder = PathBuf::from(std::env::var("DRAWNCUT_TEST_DIR").expect("DRAWNCUT_TEST_DIR"));
        let wait = |h: &mut Headless<App>, ms: u64| {
            for _ in 0..ms / 50 {
                std::thread::sleep(std::time::Duration::from_millis(50));
                h.frame_after(50.0);
            }
        };
        i18n::set("en");
        let mut h = browse(&folder, crate::browser::SIZE, 1.25);
        wait(&mut h, 1200);
        h.save_png(&format!("{dir}/browser-empty.png"));
        let count = h.ui.state.browser.names().len();
        // Down to the first video, then on to the first sound, as a user would.
        for (kind, file) in [(".mp4", "browser-video"), (".mp3", "browser-sound")] {
            h.press_key("Home");
            for _ in 0..count {
                if h.ui.state.browser.chosen_name().ends_with(kind) {
                    break;
                }
                h.press_key("ArrowDown");
            }
            wait(&mut h, 2000);
            assert!(h.ui.state.browser.position() > 0, "{kind} plays");
            h.save_png(&format!("{dir}/{file}.png"));
        }
        for (name, file) in [("Evening hills.jpg", "browser-photo"), ("Logo.png", "browser-logo"), ("Upright photo.jpg", "browser-upright")] {
            h.press_key("Home");
            while h.ui.state.browser.chosen_name() != name {
                h.press_key("ArrowDown");
            }
            wait(&mut h, 800);
            assert!(h.ui.state.browser.photo_size().is_some(), "{name}");
            h.save_png(&format!("{dir}/{file}.png"));
        }
        h.press_key("Home");
        while h.ui.state.browser.chosen_name() != "Intro music.mp3" {
            h.press_key("ArrowDown");
        }
        wait(&mut h, 1500);
        // The other two looks of a sound.
        labels(&mut h);
        let id = h.ui.accessibility_nodes().iter().find(|n| n.label == "Album cover").unwrap().control;
        let r = h.rect(id);
        h.tap(r.center_x(), r.center_y());
        for (keys, file) in [(0, "browser-cover"), (2, "browser-bars")] {
            // A tap waits for a still screen, which the bars never give.
            for _ in 0..keys {
                h.press_key("KeyV");
            }
            // At the pace of a screen, as the bars rise and fall by the clock.
            for _ in 0..60 {
                std::thread::sleep(std::time::Duration::from_millis(16));
                h.frame_after(16.0);
            }
            h.save_png(&format!("{dir}/{file}.png"));
        }
        // Back to the shape: the bars never hold still while it plays.
        h.press_key("KeyV");
        h.press_key("KeyV");
        assert_eq!(h.ui.state.settings.browsing.sound, crate::settings::SoundLook::Wave);
        // The seek line: a press in its middle goes there, and it plays on.
        labels(&mut h);
        let id = h.ui.accessibility_nodes().iter().find(|n| n.label == "Position").unwrap().control;
        let r = h.rect(id);
        h.tap(r.center_x(), r.center_y());
        wait(&mut h, 400);
        let at = h.ui.state.browser.position();
        assert!((230_000_000..290_000_000).contains(&at), "the middle of 48 s: {at}");
        // Arrows held through every file: the last one chosen is the one that plays.
        h.press_key("Home");
        for _ in 0..count {
            h.press_key("ArrowDown");
        }
        wait(&mut h, 1500);
        assert_eq!(h.ui.state.browser.chosen_name(), "Voice over.wav");
        let at = h.ui.state.browser.position();
        assert!(at > 0 && at < 30_000_000, "plays from its start: {at}");
        // Paused: a tap waits for a still screen, and on a busy computer the playing sound asks for
        // the next frame before this one is drawn.
        h.press_key("Space");
        assert!(!h.ui.state.browser.playing());
        for (view, file) in [("Thumbnails with details", "browser-tiles"), ("Big thumbnails", "browser-big")] {
            labels(&mut h);
            let id = h.ui.accessibility_nodes().iter().find(|n| n.label == view).unwrap().control;
            let r = h.rect(id);
            h.tap(r.center_x(), r.center_y());
            wait(&mut h, 1500);
            h.save_png(&format!("{dir}/{file}.png"));
        }
        labels(&mut h);
        for (button, file) in [("Details", ""), ("Choose columns", "browser-columns")] {
            let id = h.ui.accessibility_nodes().iter().find(|n| n.label == button).unwrap().control;
            let r = h.rect(id);
            h.tap(r.center_x(), r.center_y());
            wait(&mut h, 300);
            labels(&mut h);
            if !file.is_empty() {
                h.save_png(&format!("{dir}/{file}.png"));
            }
        }
        i18n::set("de");
        let mut h = browse(&folder, (900.0, 560.0), 1.5);
        h.press_key("End");
        wait(&mut h, 1500);
        h.save_png(&format!("{dir}/browser-de-small.png"));
        i18n::set("en");
    }
}
