//! The app: its state, what each event does, and the three faces of its one window: the picker
//! over a monitor, the recording bar beside the area, and the About panel. Platform-neutral; the
//! OS work goes through `platform`.

use crate::picker::Picker;
use crate::platform::{self, Monitor, Recorder, WindowMode};
use crate::selection::{self, RectI};
use drawnui::prelude::*;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const TITLE: &str = "DrawnRecorder";

// Palette: dark surface, light text, the record red.
const SURFACE: Color = Color::from_rgb(28, 31, 38);
const TEXT: Color = Color::from_rgb(236, 238, 242);
const MUTED: Color = Color::from_rgb(154, 161, 173);
const RED: Color = Color::from_rgb(229, 72, 77);
const CHIP: Color = Color::from_argb(20, 255, 255, 255);
const CHIP_HOVER: Color = Color::from_argb(46, 255, 255, 255);

/// Recording bar and About panel sizes, points.
const BAR: (f32, f32) = (300.0, 44.0);
const PANEL: (f32, f32) = (420.0, 260.0);

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mode {
    #[default]
    Idle,
    Picking,
    Recording,
    Saving,
    Saved,
    Failed,
    About,
}

/// What reaches the app from the tray, the hotkey and the recording thread.
pub enum Event {
    Record,
    OpenFolder,
    About,
    Exit,
    Finished(Result<PathBuf, String>),
}

static INBOX: Mutex<Vec<Event>> = Mutex::new(Vec::new());
static WAKE: OnceLock<(Waker, ControlId)> = OnceLock::new();

/// From any thread: queues the event and wakes the UI thread.
pub fn post(event: Event) {
    INBOX.lock().unwrap().push(event);
    if let Some((waker, mailbox)) = WAKE.get() {
        waker.invalidate(*mailbox, Dirty::APPLY);
    }
}

#[derive(Default)]
pub struct App {
    pub mode: Mode,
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
    message: String,
    /// Bumps with every recording, so an old timer never acts on a newer one.
    round: u32,
}

fn handle(app: &mut App, cx: &mut Cx, event: Event) {
    match event {
        Event::Record => match app.mode {
            Mode::Picking => cancel_pick(app, cx),
            Mode::Recording => stop(app),
            Mode::Saving => {}
            _ => begin_pick(app, cx),
        },
        Event::OpenFolder => platform::open_path(&platform::videos_folder()),
        Event::About => show_about(app, cx),
        Event::Exit => {
            platform::hide_area_frame();
            if let Some(recorder) = app.recorder.take() {
                recorder.finish();
            }
            cx.close_app();
        }
        Event::Finished(result) => finished(app, cx, result),
    }
}

fn begin_pick(app: &mut App, cx: &mut Cx) {
    let monitor = platform::monitor_at_cursor();
    let Some(shot) = platform::screenshot(&monitor) else { return };
    if app.mode != Mode::About {
        app.previous = platform::foreground();
    }
    if let Some(mut picker) = cx.get_mut(app.picker) {
        let (x, y) = platform::cursor_position();
        picker
            .control_mut()
            .start(shot, platform::window_rects(&monitor), (x - monitor.rect.x, y - monitor.rect.y));
        picker.mark(Dirty::DRAW);
    }
    app.monitor = Some(monitor);
    app.size_info.clear();
    app.mode = Mode::Picking;
    show(app, cx, monitor.rect, WindowMode::Picker);
}

pub fn cancel_pick(app: &mut App, cx: &mut Cx) {
    end_pick(app, cx);
    app.mode = Mode::Idle;
    platform::park_window();
    platform::set_foreground(app.previous);
}

fn end_pick(app: &mut App, cx: &mut Cx) {
    if let Some(mut picker) = cx.get_mut(app.picker) {
        picker.control_mut().clear();
        picker.mark(Dirty::DRAW);
    }
}

/// The picker let go over `area` (monitor pixels): record it, or say why not.
pub fn picked(app: &mut App, cx: &mut Cx, area: RectI, monitor_area: RectI) {
    let Some(monitor) = app.monitor else { return };
    let Some(area) = selection::finish(area, monitor_area) else {
        app.size_info = format!("Too small: at least {0} × {0} pixels", selection::MIN_SIDE);
        return;
    };
    end_pick(app, cx);
    platform::park_window();
    platform::set_foreground(app.previous);
    let folder = platform::videos_folder();
    let path = folder.join(format!("{TITLE} {}.mp4", platform::file_stamp()));
    app.recorder = Some(Recorder::start(&monitor, area, path, |result| post(Event::Finished(result))));
    app.round += 1;
    app.elapsed = "00:00".into();
    app.mode = Mode::Recording;
    show_bar(app, cx, area);
    tick(app, cx, app.round);
}

/// The red frame around the area, and the bar on the side of it with room (`selection::bar_position`).
fn show_bar(app: &App, cx: &mut Cx, area: RectI) {
    let Some(m) = app.monitor else { return };
    let local = RectI::new(0, 0, m.rect.w, m.rect.h);
    let line = ((2.0 * m.scale).round() as i32).max(2);
    let outer = selection::frame_outer(area, local, line);
    platform::show_area_frame(RectI::new(m.rect.x + outer.x, m.rect.y + outer.y, outer.w, outer.h), line);
    let size = ((BAR.0 * m.scale).round() as i32, (BAR.1 * m.scale).round() as i32);
    let work = RectI::new(m.work.x - m.rect.x, m.work.y - m.rect.y, m.work.w, m.work.h);
    let (x, y) = selection::bar_position(area, size, work, (8.0 * m.scale) as i32 + line);
    show(app, cx, RectI::new(m.rect.x + x, m.rect.y + y, size.0, size.1), WindowMode::Bar);
    pulse(app, cx);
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
    platform::hide_area_frame();
    if let Some(recorder) = &app.recorder {
        recorder.stop();
        app.mode = Mode::Saving;
    }
}

fn cancel(app: &mut App) {
    platform::hide_area_frame();
    if let Some(recorder) = &app.recorder {
        recorder.cancel();
    }
    app.mode = Mode::Idle;
    platform::park_window();
}

fn finished(app: &mut App, cx: &mut Cx, result: Result<PathBuf, String>) {
    app.recorder = None;
    platform::hide_area_frame();
    // Cancelled from the bar: already gone.
    if app.mode == Mode::Idle || app.mode == Mode::Picking {
        return;
    }
    match result {
        Ok(path) => {
            app.saved = Some(path);
            app.mode = Mode::Saved;
        }
        Err(e) => {
            app.message = format!("Not recorded: {e}");
            app.mode = Mode::Failed;
        }
    }
    let round = app.round;
    cx.after(app.mailbox, 10_000.0, move |app: &mut App, _cx| {
        if app.round == round && matches!(app.mode, Mode::Saved | Mode::Failed) {
            dismiss(app);
        }
    });
}

fn dismiss(app: &mut App) {
    app.mode = Mode::Idle;
    platform::park_window();
}

fn show_about(app: &mut App, cx: &mut Cx) {
    if matches!(app.mode, Mode::Picking | Mode::Recording | Mode::Saving) {
        return;
    }
    let m = platform::monitor_at_cursor();
    let (w, h) = ((PANEL.0 * m.scale).round() as i32, (PANEL.1 * m.scale).round() as i32);
    app.monitor = Some(m);
    app.mode = Mode::About;
    show(
        app,
        cx,
        RectI::new(m.rect.x + (m.rect.w - w) / 2, m.rect.y + (m.rect.h - h) / 2, w, h),
        WindowMode::Panel,
    );
}

// ---------------------------------------------------------------- the window's content

fn build(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new().fill().children((
        Build::new(Mailbox).assign(&mut app.mailbox),
        picker_face(app),
        bar_face(app),
        about_face(),
        Build::new(Placer).fill().assign(&mut app.placer),
    ))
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
                        let hint = "Click a window or drag an area · Esc to cancel";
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
        .observe(shown_in(&[Mode::Recording, Mode::Saving, Mode::Saved, Mode::Failed]))
        .accessibility_role(Aria::TOOLBAR)
        .accessibility_label("Recording")
        .children((
            // Recording: red dot, clock, stop, cancel.
            bar_row(&[Mode::Recording]).children((
                SkiaLayer::new()
                    .width_request(14)
                    .height_request(30)
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_label("Recording")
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
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_text(app.elapsed.clone())),
                icon_button(
                    SkiaShape::new()
                        .width_request(12)
                        .height_request(12)
                        .corner_radius(2)
                        .background_color(TEXT)
                        .center(),
                    "Stop and save",
                    |app| stop(app),
                ),
                icon_button(cross(), "Cancel recording", |app| cancel(app)),
            )),
            bar_row(&[Mode::Saving]).children(
                SkiaLabel::new("Saving…")
                    .font_size(15)
                    .text_color(MUTED)
                    .vertical_options(LayoutOptions::Center),
            ),
            // Saved: open it, show it, close.
            bar_row(&[Mode::Saved]).children((
                SkiaLabel::new("Saved")
                    .font_size(15)
                    .text_color(TEXT)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center),
                text_button("Play", "Play the recording", |app| {
                    if let Some(p) = &app.saved {
                        platform::open_path(p);
                    }
                }),
                text_button("Show in folder", "Show the recording in its folder", |app| {
                    if let Some(p) = &app.saved {
                        platform::reveal(p);
                    }
                    dismiss(app);
                }),
                icon_button(cross(), "Close", dismiss),
            )),
            bar_row(&[Mode::Failed]).children((
                SkiaLabel::new("")
                    .font_size(13)
                    .text_color(TEXT)
                    .fill_x()
                    .max_lines(2)
                    .vertical_options(LayoutOptions::Center)
                    .observe(|me, app: &App| me.set_text(app.message.clone())),
                icon_button(cross(), "Close", dismiss),
            )),
        ))
}

fn bar_row(modes: &'static [Mode]) -> Build<SkiaLayout> {
    SkiaRow::new().fill().spacing(8).padding((14, 0, 6, 0)).observe(shown_in(modes))
}

fn cross() -> Build<SkiaLabel> {
    SkiaLabel::new("×").font_size(22).text_color(TEXT).center()
}

/// A square button around an icon, lit under the mouse.
fn icon_button<C: Control>(icon: Build<C>, label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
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

/// A pill with a word, lit under the mouse.
fn text_button(text: &'static str, label: &'static str, run: impl Fn(&mut App) + 'static) -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(6)
        .background_color(CHIP)
        .padding((10, 6))
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(label)
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CHIP }))
        .on_tapped(move |_me, app: &mut App, _cx| run(app))
        .children(SkiaLabel::new(text).font_size(13).text_color(TEXT))
}

fn about_face() -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        .background_color(SURFACE)
        .observe(shown_in(&[Mode::About]))
        .accessibility_modal(true)
        .accessibility_label("About DrawnRecorder")
        .children(
            SkiaStack::new().fill().spacing(10).padding(28).children((
                SkiaLabel::new(TITLE).font_size(24).text_color(TEXT).accessibility_role(Aria::HEADING),
                SkiaLabel::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).font_size(13).text_color(MUTED),
                SkiaLabel::new("Records part of the screen at 60 fps with sound, as an MP4 ready to share.")
                    .font_size(15)
                    .text_color(TEXT)
                    .fill_x(),
                SkiaLabel::new("Alt+4 starts a recording, Alt+4 again stops it. Recordings go to your Videos folder.")
                    .font_size(13)
                    .text_color(MUTED)
                    .fill_x(),
                SkiaLabel::new("github.com/taublast/DrawnRecorder")
                    .font_size(13)
                    .text_color(Color::from_rgb(120, 170, 255))
                    .accessibility_role(Aria::LINK)
                    .on_hovered(|me, _app: &mut App, _cx, on| {
                        me.set_text_color(if on { Color::from_rgb(160, 195, 255) } else { Color::from_rgb(120, 170, 255) })
                    })
                    .on_tapped(|_me, _app: &mut App, cx| cx.open_url("https://github.com/taublast/DrawnRecorder")),
                text_button("Close", "Close", dismiss)
                    .horizontal_options(LayoutOptions::End)
                    .vertical_options(LayoutOptions::End)
                    .fill_y(),
            )),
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

/// Shows the window and makes sure a frame comes to place it.
fn show(app: &App, cx: &mut Cx, rect: RectI, mode: WindowMode) {
    platform::show_window(rect, mode);
    if let Some(mut placer) = cx.get_mut(app.placer) {
        placer.mark(Dirty::DRAW);
    }
}

/// Where the tray, the hotkey and the recording thread reach the UI thread.
struct Mailbox;

impl Control for Mailbox {
    fn measure(&mut self, _cx: &mut LayoutCx, _width: f32, _height: f32) -> Size {
        Size::default()
    }

    fn on_props_changed(&mut self, cx: &mut Cx) {
        for event in std::mem::take(&mut *INBOX.lock().unwrap()) {
            cx.postpone_before_draw(move |app: &mut App, cx| handle(app, cx, event));
        }
    }
}

pub fn run() {
    platform::install_create_hook(TITLE);
    drawnui::run_sized(TITLE, BAR.0 as f64, BAR.1 as f64, || {
        let mut mailbox = None;
        let ui = Ui::new(App::default(), |app| {
            let root = build(app);
            mailbox = Some(ControlId::from(app.mailbox));
            root
        })
        .font("Default", "assets/OpenSans-Regular.ttf")
        .background(SURFACE)
        .on_key_down(|app: &mut App, e, cx| {
            if e.key != "Escape" {
                return false;
            }
            match app.mode {
                Mode::Picking => cancel_pick(app, cx),
                Mode::About => dismiss(app),
                _ => return false,
            }
            true
        });
        let mailbox = mailbox.expect("built");
        let _ = WAKE.set((ui.waker(), mailbox));
        crate::tray::install();
        // Events that came before the mailbox existed.
        if !INBOX.lock().unwrap().is_empty() {
            ui.waker().invalidate(mailbox, Dirty::APPLY);
        }
        Box::new(ui)
    });
}
