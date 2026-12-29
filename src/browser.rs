//! The media browser: a window to go through a folder's videos, sounds and pictures quickly. Toolbar with
//! the address, the files as rows with columns, tiles or big pictures, and a preview that plays
//! the file chosen: click one, or step on with the arrow keys, and it plays.
//!
//! Nothing here waits on the UI thread: a folder is read, a file's facts and picture are fetched
//! and a file is opened on other threads, and what comes back too late is dropped (`generation`).
//! Changes made outside come in by themselves (`changed`).

use crate::app::{self, App, Event, MUTED, Mode, TEXT, post};
use crate::cutter::{self, VideoView, time_text};
use crate::i18n::{tr, trf};
use crate::platform::{self, Frame, Meta, Player, VideoInfo};
use crate::settings::{COLUMN_MIN, COLUMNS, Column, SoundLook, View};
use crate::spectrum;
use drawnui::{Detached, FrameTick};
use drawnui::prelude::*;
use drawnui::skia;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The window's size, points.
pub const SIZE: (f32, f32) = (1180.0, 740.0);
const PADDING: f32 = 12.0;
const ROW: f32 = 30.0;
/// A row's inner edge, and the icon before the name.
const EDGE: f32 = 8.0;
const ICON: f32 = 32.0;
const SPLITTER: f32 = 12.0;
const TILE: (f32, f32) = (272.0, 76.0);
const BIG_MIN: f32 = 190.0;
const GAP: f32 = 6.0;
/// The pictures' longest side, pixels: enough for a big one on a dense screen.
const PICTURE: i32 = 480;
/// Pictures kept; past it the ones farthest from the file just shown go.
const PICTURES_KEPT: usize = 600;
const SECOND: i64 = 10_000_000;
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// Parts of a sound's drawn shape.
const PEAKS: usize = 480;
/// The album cover's longest side, pixels; the visualizer's bars.
const COVER: i32 = 1024;
/// A picture's longest side in the preview, pixels.
const PHOTO: i32 = 1920;
const BARS: usize = 40;

const PANE: Color = Color::from_rgb(22, 24, 30);
const FIELD: Color = Color::from_rgb(18, 20, 25);
const LINE: Color = Color::from_rgb(52, 57, 68);
const CHIP: Color = Color::from_argb(20, 255, 255, 255);
const CHIP_HOVER: Color = Color::from_argb(46, 255, 255, 255);
const CLEAR: Color = Color::from_argb(0, 255, 255, 255);
const HOVER: Color = Color::from_argb(16, 255, 255, 255);
const PICKED: Color = Color::from_rgb(38, 62, 112);
const PICKED_HOVER: Color = Color::from_rgb(46, 74, 130);
const ACCENT: Color = Color::from_rgb(245, 184, 61);
const FOLDER: Color = Color::from_rgb(240, 192, 92);
const VIDEO: Color = Color::from_rgb(122, 172, 255);
const SOUND: Color = Color::from_rgb(188, 150, 255);
const IMAGE: Color = Color::from_rgb(120, 206, 156);

// ---------------------------------------------------------------- the files

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Drive,
    Folder,
    Video,
    Sound,
    Image,
}

impl Kind {
    /// None: a file the browser does not show.
    fn of(path: &Path) -> Option<Kind> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "mp4" | "m4v" | "mov" | "wmv" | "avi" | "mkv" | "webm" | "mpg" | "mpeg" | "ts" | "mts" | "m2ts" | "3gp" => Kind::Video,
            "mp3" | "m4a" | "wav" | "wma" | "flac" | "aac" | "ogg" | "opus" => Kind::Sound,
            "jpg" | "jpeg" | "jfif" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" => Kind::Image,
            // Straight from the camera.
            "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "pef" | "srw" => Kind::Image,
            _ => return None,
        })
    }

    fn plays(self) -> bool {
        matches!(self, Kind::Video | Kind::Sound)
    }

    /// A file, not a place to go into.
    fn media(self) -> bool {
        self.plays() || self == Kind::Image
    }

    fn color(self) -> Color {
        match self {
            Kind::Drive => MUTED,
            Kind::Folder => FOLDER,
            Kind::Video => VIDEO,
            Kind::Sound => SOUND,
            Kind::Image => IMAGE,
        }
    }

    fn glyph(self) -> Shape {
        match self {
            Kind::Drive => Shape::Drive,
            Kind::Folder => Shape::Folder,
            Kind::Video => Shape::Film,
            Kind::Sound => Shape::Note,
            Kind::Image => Shape::Image,
        }
    }
}

/// A folder's entry as the disk gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    path: PathBuf,
    name: String,
    kind: Kind,
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

#[derive(Clone)]
struct File {
    found: Found,
    meta: Option<Meta>,
    picture: Option<skia::Image>,
    asked_meta: Cell<bool>,
    asked_picture: Cell<bool>,
    /// It left the folder. It stays here, so the others keep their ids.
    gone: bool,
}

impl File {
    fn new(found: Found) -> File {
        File {
            found,
            meta: None,
            picture: None,
            asked_meta: Cell::new(false),
            asked_picture: Cell::new(false),
            gone: false,
        }
    }
}

/// How the browser got to a folder: it decides what Back and Forward hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    New,
    Back,
    Forward,
}

pub enum Msg {
    /// A folder, or a file to show in its folder; None = the folder shown last.
    Open(Option<PathBuf>),
    /// The folder picker closed.
    Folder(Option<PathBuf>),
    /// A folder was read: the folder, the file to choose in it, its files.
    Read(u32, Step, Result<(PathBuf, Option<PathBuf>, Vec<Found>), String>),
    /// A file's facts and picture, each when it was asked for.
    Learned(u32, usize, Option<Meta>, Option<Option<skia::Image>>),
    /// This folder's files as they are now.
    Changed(PathBuf, Vec<Found>),
    /// This folder is no more; the nearest one above that is.
    Gone(PathBuf, PathBuf),
    /// This picture for the preview, None = it cannot be shown.
    Photo(PathBuf, Option<skia::Image>),
    /// The preview opened this file.
    Opened(PathBuf, Result<(Player, VideoInfo), String>),
    /// The preview has a new picture, moved on or stopped.
    Frame,
    /// The shape of this file's sound.
    Wave(PathBuf, Vec<f32>),
    /// This file's facts, for one that plays on from a folder left.
    Facts(PathBuf, Meta),
    /// This sound's album cover, None = it has none.
    Cover(PathBuf, Option<Frame>),
}

#[derive(Default)]
struct Preview {
    path: Option<PathBuf>,
    player: Option<Player>,
    info: Option<VideoInfo>,
    position: i64,
    error: String,
    /// What the opener thread is to open next, and whether it then plays: only the newest counts.
    wanted: Option<(PathBuf, bool)>,
    opening: bool,
    /// It played when a drag along it began.
    resume: bool,
    /// Playing, until paused: when the player stops by itself, the file is over.
    running: bool,
    /// Chosen by the preview going on by itself: one that cannot play is passed over.
    advancing: bool,
    /// The sound has no album cover, said once it was looked for.
    bare: bool,
}

impl Preview {
    fn play(&mut self) {
        if let (Some(player), Some(info)) = (&self.player, self.info) {
            player.play_once(info.duration);
            self.running = true;
        }
    }

    fn pause(&mut self) {
        self.running = false;
        if let Some(player) = &self.player {
            player.pause();
        }
    }
}

#[derive(Default)]
pub struct Browser {
    /// The folder shown; empty = the drives.
    folder: Option<PathBuf>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    /// Tells of changes in it.
    watch: Option<platform::Watch>,
    /// As the disk gave them; `order` is how they show.
    files: Vec<File>,
    order: Vec<usize>,
    /// Index in `files`.
    selected: Option<usize>,
    /// The file in the preview when it is not the one selected: its folder was left, or a folder
    /// is selected. It stays until another file is chosen.
    kept: Option<File>,
    /// What plays after it: the rest of the folder it came from.
    queue: VecDeque<Found>,
    reading: bool,
    error: String,
    generation: u32,
    /// The generation of the folder shown.
    shown: u32,
    /// Files whose facts are still being fetched.
    missing: usize,
    /// Files that came or changed since, with facts still to come.
    late: HashSet<usize>,
    /// The picture chosen and its neighbours, for the preview.
    photos: Vec<(PathBuf, Option<skia::Image>)>,
    photo_loading: bool,
    preview: Preview,
    volume: Arc<AtomicU32>,
    muted: bool,
    last_tap: Option<(usize, Instant)>,
    /// What a drag of a column's or the preview's edge started from; a column being moved, with
    /// where its left edge was and where the mouse has it now.
    drag_from: f32,
    moving: Option<(Column, f32, f32)>,
    popup: Option<PopupId>,
    /// What was dragged out.
    #[cfg(test)]
    pub dragged: Vec<PathBuf>,
    /// A column was picked to sort by: it goes for the recordings too.
    sort_picked: bool,
    /// The address just lost the keyboard: the Escape that did it does no more.
    address_left: bool,
    /// A video is open in the trim window under the browser: closing goes back to it.
    pub(crate) over_cutter: bool,
    /// The trim window was opened from here: closing it comes back.
    pub(crate) under_cutter: bool,
    host: Handle<SkiaLayout>,
    scroll: Handle<SkiaScroll>,
    list: Handle<SkiaLayout>,
    address: Handle<SkiaEditor>,
    view: Handle<VideoView>,
    seek: Handle<Track>,
    wave: Handle<Track>,
    cover: Handle<Picture>,
    photo: Handle<Picture>,
    bars: Handle<Bars>,
    level: Handle<Track>,
    sort_button: Handle<SkiaShape>,
    columns_button: Handle<SkiaShape>,
}

impl Browser {
    fn at(&self, row: usize) -> Option<&File> {
        self.files.get(*self.order.get(row)?)
    }

    fn chosen(&self) -> Option<&File> {
        self.files.get(self.selected?)
    }

    /// The file in the preview; a folder when nothing else is.
    fn previewed(&self) -> Option<&File> {
        let chosen = self.chosen();
        chosen.filter(|f| f.found.kind.media()).or(self.kept.as_ref()).or(chosen)
    }

    fn row_of(&self, path: &Path) -> Option<usize> {
        self.order.iter().position(|i| self.files[*i].found.path == path)
    }

    /// What plays below `row`.
    fn after(&self, row: usize) -> impl Iterator<Item = &Found> {
        self.order.iter().skip(row + 1).map(|i| &self.files[*i].found).filter(|f| f.kind.plays())
    }

    fn selected_row(&self) -> Option<usize> {
        self.order.iter().position(|i| Some(*i) == self.selected)
    }

    /// `folder` was read and shows.
    #[cfg(test)]
    pub fn showing(&self, folder: &Path) -> bool {
        !self.reading && self.folder.as_deref() == Some(folder)
    }

    #[cfg(test)]
    pub fn names(&self) -> Vec<&str> {
        self.order.iter().map(|i| self.files[*i].found.name.as_str()).collect()
    }

    /// The preview's picture, once it is the sharp one: its size.
    #[cfg(test)]
    pub fn photo_size(&self) -> Option<(i32, i32)> {
        let path = &self.chosen()?.found.path;
        let (_, image) = self.photos.iter().find(|(p, _)| p == path)?;
        image.as_ref().map(|i| (i.width(), i.height()))
    }

    #[cfg(test)]
    pub fn fact(&self, name: &str, column: Column) -> String {
        self.files.iter().find(|f| !f.gone && f.found.name == name).map_or(String::new(), |f| cell_text(f, column))
    }

    #[cfg(test)]
    pub fn chosen_name(&self) -> &str {
        self.chosen().map_or("", |f| &f.found.name)
    }

    #[cfg(test)]
    pub fn previewed_name(&self) -> &str {
        self.previewed().map_or("", |f| &f.found.name)
    }

    #[cfg(test)]
    pub fn address(&self) -> Handle<SkiaEditor> {
        self.address
    }

    #[cfg(test)]
    pub fn position(&self) -> i64 {
        self.preview.position
    }

    pub(crate) fn playing(&self) -> bool {
        self.preview.player.as_ref().is_some_and(Player::playing)
    }
}

// ---------------------------------------------------------------- the background work

struct Job {
    id: usize,
    path: PathBuf,
    picture: bool,
}

/// What the workers do next: files on screen first, the newest asked before the rest.
#[derive(Default)]
struct Jobs {
    generation: u32,
    urgent: Vec<Job>,
    rest: VecDeque<Job>,
    learned: HashSet<usize>,
}

static JOBS: Mutex<Option<Jobs>> = Mutex::new(None);
static WORK: Condvar = Condvar::new();

/// The threads fetching facts and pictures; they sleep while there is nothing to fetch.
fn start_workers() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        for _ in 0..3 {
            let _ = std::thread::Builder::new().name("media facts".into()).spawn(|| platform::with_shell(work));
        }
    });
}

fn work() {
    loop {
        let (generation, job) = {
            let mut jobs = JOBS.lock().unwrap();
            loop {
                if let Some(j) = jobs.as_mut()
                    && let Some(job) = j.urgent.pop().or_else(|| j.rest.pop_front())
                {
                    // The facts of a file on screen were fetched before its turn came.
                    if !job.picture && !j.learned.insert(job.id) {
                        continue;
                    }
                    break (j.generation, job);
                }
                jobs = WORK.wait(jobs).unwrap();
            }
        };
        let msg = if job.picture {
            Msg::Learned(generation, job.id, None, Some(picture_of(&job.path, PICTURE)))
        } else {
            Msg::Learned(generation, job.id, Some(platform::meta(&job.path)), None)
        };
        post(Event::Browse(msg));
    }
}

/// The file's picture at most `size` pixels wide and high.
fn picture_of(path: &Path, size: i32) -> Option<skia::Image> {
    let frame = platform::thumbnail(path, size)?;
    let alpha = || frame.bgra.iter().skip(3).step_by(4);
    // Only a picture of its own may be see-through; without any alpha it is one that says nothing of it.
    if Kind::of(path) == Some(Kind::Image) && alpha().any(|a| *a < 255) && alpha().any(|a| *a > 0) {
        let info = skia::ImageInfo::new((frame.width, frame.height), skia::ColorType::BGRA8888, skia::AlphaType::Unpremul, None);
        return skia::images::raster_from_data(&info, skia::Data::new_copy(&frame.bgra), frame.width as usize * 4);
    }
    cutter::image(&frame)
}

/// A file came on screen: its facts, and its picture where the view shows one, are next.
fn ask(app: &App, id: usize) {
    let file = &app.browser.files[id];
    if !file.found.kind.media() {
        return;
    }
    let picture = app.settings.browsing.view != View::Details;
    let mut wanted = Vec::new();
    // The last asked is fetched first: the picture, then the facts.
    if !file.asked_meta.replace(true) {
        wanted.push(false);
    }
    if picture && !file.asked_picture.replace(true) {
        wanted.push(true);
    }
    if wanted.is_empty() {
        return;
    }
    if let Some(jobs) = JOBS.lock().unwrap().as_mut() {
        jobs.urgent.extend(wanted.into_iter().map(|picture| Job { id, path: file.found.path.clone(), picture }));
    }
    WORK.notify_all();
}

/// Reads `target` on a thread: a folder, a file's folder, or the drives for an empty path.
fn read(app: &mut App, target: PathBuf, select: Option<PathBuf>, step: Step) {
    let b = &mut app.browser;
    b.generation += 1;
    b.reading = true;
    let generation = b.generation;
    let _ = std::thread::Builder::new().name("folder".into()).spawn(move || {
        post(Event::Browse(Msg::Read(generation, step, list_folder(target, select))));
    });
}

fn list_folder(target: PathBuf, select: Option<PathBuf>) -> Result<(PathBuf, Option<PathBuf>, Vec<Found>), String> {
    // The shell, which knows lengths and pictures, takes only Windows' own separators.
    let target = PathBuf::from(target.to_string_lossy().replace('/', "\\"));
    if target.as_os_str().is_empty() {
        let drives = platform::drives()
            .into_iter()
            .map(|(path, name)| Found {
                path,
                name,
                kind: Kind::Drive,
                size: 0,
                modified: None,
                created: None,
            })
            .collect();
        return Ok((target, select, drives));
    }
    let about = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    let (folder, select) = match target.parent() {
        Some(parent) if about.is_file() => (parent.to_path_buf(), Some(target.clone())),
        _ => (target, select),
    };
    let found = std::fs::read_dir(&folder)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            // A link: what it points at.
            let mut about = entry.metadata().ok()?;
            if about.is_symlink() {
                about = std::fs::metadata(&path).ok()?;
            }
            let kind = if about.is_dir() { Kind::Folder } else { Kind::of(&path)? };
            (!platform::hidden(&about)).then(|| Found {
                name: entry.file_name().to_string_lossy().into_owned(),
                path,
                kind,
                size: about.len(),
                modified: about.modified().ok(),
                created: about.created().ok(),
            })
        })
        .collect();
    Ok((folder, select, found))
}

// ---------------------------------------------------------------- what the events do

pub fn handle(app: &mut App, cx: &mut Cx, msg: Msg) {
    match msg {
        Msg::Open(target) => open(app, cx, target),
        Msg::Folder(Some(folder)) => read(app, folder, None, Step::New),
        Msg::Folder(None) => {}
        Msg::Read(generation, step, result) if generation == app.browser.generation => folder_read(app, cx, step, result),
        Msg::Learned(generation, id, meta, picture) if generation == app.browser.shown => learned(app, cx, id, meta, picture),
        // Of a folder left since.
        Msg::Read(..) | Msg::Learned(..) => {}
        Msg::Changed(folder, found) => changed(app, cx, &folder, found),
        Msg::Gone(folder, above) => {
            if app.browser.folder.as_ref() == Some(&folder) {
                read(app, above, None, Step::New);
            }
        }
        Msg::Photo(path, image) => {
            app.browser.photo_loading = false;
            app.browser.photos.push((path, image));
            show_photo(app, cx);
            load_photos(app);
        }
        Msg::Opened(path, result) => opened(app, cx, path, result),
        Msg::Frame => frame(app, cx),
        Msg::Facts(path, meta) => {
            if let Some(kept) = app.browser.kept.as_mut().filter(|f| f.found.path == path) {
                kept.meta = Some(meta);
            }
        }
        Msg::Cover(path, picture) => {
            if app.browser.preview.path.as_ref() == Some(&path) {
                let image = picture.as_ref().and_then(cutter::image);
                app.browser.preview.bare = image.is_none();
                if let Some(mut cover) = cx.get_mut(app.browser.cover) {
                    cover.control_mut().image = image;
                    cover.mark(Dirty::DRAW);
                }
            }
        }
        Msg::Wave(path, peaks) => {
            if app.browser.preview.path.as_ref() == Some(&path)
                && let Some(mut wave) = cx.get_mut(app.browser.wave)
            {
                wave.control_mut().peaks = peaks;
                wave.mark(Dirty::DRAW);
            }
        }
    }
}

/// The browser window at `target`: a folder, or a file chosen in its folder; None = the folder
/// shown last, at first the recordings folder.
fn open(app: &mut App, cx: &mut Cx, target: Option<PathBuf>) {
    if !app::show_browser(app, cx) {
        return;
    }
    start_workers();
    app.browser.volume.store(volume(app).to_bits(), Relaxed);
    let recordings = app.settings.folder.clone();
    let _ = std::fs::create_dir_all(&recordings);
    let (target, step) = match target {
        Some(target) => (target, Step::New),
        None => match app.browser.folder.clone().or(app.settings.browsing.folder.clone()) {
            Some(last) if last.as_os_str().is_empty() || last.is_dir() => (last, Step::New),
            _ => (recordings, Step::New),
        },
    };
    read(app, target, None, step);
    sync(app, cx);
}

fn folder_read(app: &mut App, cx: &mut Cx, step: Step, result: Result<(PathBuf, Option<PathBuf>, Vec<Found>), String>) {
    let b = &mut app.browser;
    b.reading = false;
    let (folder, select, found) = match result {
        Ok(read) => read,
        // The folder shown stays.
        Err(e) => {
            b.error = trf("Could not open the folder: {error}", &[("error", &e)]);
            return address_text(app, cx);
        }
    };
    b.error.clear();
    let here = b.folder.replace(folder.clone());
    let moved = here.as_ref() != Some(&folder);
    // The file in the preview stays there and plays on.
    keep(b);
    if let Some(here) = here.filter(|_| moved) {
        match step {
            Step::New => {
                b.back.push(here);
                b.forward.clear();
            }
            Step::Back => {
                b.back.pop();
                b.forward.push(here);
            }
            Step::Forward => {
                b.forward.pop();
                b.back.push(here);
            }
        }
    }
    b.shown = b.generation;
    b.late.clear();
    b.files = found.into_iter().map(File::new).collect();
    b.selected = None;
    b.last_tap = None;
    let media: VecDeque<Job> = b
        .files
        .iter()
        .enumerate()
        .filter(|(_, f)| f.found.kind.media())
        .map(|(id, f)| Job {
            id,
            path: f.found.path.clone(),
            picture: false,
        })
        .collect();
    b.missing = media.len();
    *JOBS.lock().unwrap() = Some(Jobs {
        generation: b.generation,
        rest: media,
        ..Default::default()
    });
    WORK.notify_all();
    follow(app, &folder);
    arrange(app);
    let b = &mut app.browser;
    cx.items_reset(b.list);
    cx.set_viewport_offset_y(b.scroll, 0.0);
    address_text(app, cx);
    if app.settings.browsing.folder.as_ref() != Some(&folder) {
        app.settings.browsing.folder = Some(folder);
        app.settings.save();
    }
    let b = &mut app.browser;
    let kept = b.kept.as_ref().map(|f| f.found.path.clone());
    let row = select.as_ref().and_then(|path| b.row_of(path)).or_else(|| b.row_of(kept.as_ref()?));
    if let Some(row) = row {
        let id = b.order[row];
        if Some(&b.files[id].found.path) == kept.as_ref()
            && let Some(file) = b.kept.take()
        {
            // Back in its folder.
            (b.files[id].meta, b.files[id].picture) = (file.meta, file.picture);
            b.selected = Some(id);
            b.queue.clear();
        } else {
            choose(app, cx, row, false);
        }
        // The rows have no places before they are laid out.
        cx.scroll_to_index(app.browser.scroll, row, RelativePositionType::Center, 0.0);
    }
}

/// The file in the preview will not be the one selected any more: it stays there, with what plays
/// after it.
fn keep(b: &mut Browser) {
    let Some(file) = b.previewed().filter(|f| f.found.kind.media()).cloned() else { return };
    if let Some(row) = b.row_of(&file.found.path) {
        b.queue = b.after(row).cloned().collect();
    }
    b.kept = Some(file);
}

fn learned(app: &mut App, cx: &mut Cx, id: usize, meta: Option<Meta>, picture: Option<Option<skia::Image>>) {
    let b = &mut app.browser;
    let Some(file) = b.files.get_mut(id) else { return };
    if let Some(picture) = picture {
        file.picture = picture;
        forget_pictures(b, id);
    }
    if let Some(meta) = meta {
        b.files[id].meta = Some(meta);
        b.missing = b.missing.saturating_sub(1);
        // Sorted by what the files say of themselves: in order once all have said it.
        if b.missing == 0 {
            let late = std::mem::take(&mut b.late);
            if matches!(sorted(app).0, Column::Length | Column::Dimensions | Column::FrameRate | Column::BitRate) {
                if late.is_empty() {
                    return sort_again(app, cx);
                }
                rearrange(app, cx, &late);
            }
        }
    }
    let b = &app.browser;
    if let Some(row) = b.order.iter().position(|i| *i == id)
        && cx.find::<SkiaLayout>(b.list).is_some_and(|l| l.cell_in_use(row).is_some())
    {
        cx.items_changed(b.list, row);
    }
}

/// The folder as it is now, read on a thread.
fn look(folder: &Path) -> Option<Msg> {
    match list_folder(folder.to_path_buf(), None) {
        Ok((_, _, found)) => Some(Msg::Changed(folder.to_path_buf(), found)),
        Err(_) if folder.is_dir() => None,
        Err(_) => {
            let above = folder.ancestors().skip(1).find(|f| f.is_dir()).unwrap_or(Path::new(""));
            Some(Msg::Gone(folder.to_path_buf(), above.to_path_buf()))
        }
    }
}

/// The list follows `folder` from now on.
fn follow(app: &mut App, folder: &Path) {
    let mut last = None;
    let here = folder.to_path_buf();
    app.browser.watch = platform::watch(folder, move || {
        let Some(now) = look(&here) else { return };
        if let Msg::Changed(_, found) = &now {
            if last.as_ref() == Some(found) {
                return;
            }
            last = Some(found.clone());
        }
        post(Event::Browse(now));
    });
}

/// The folder's files as they are now: they come, go, change and get other names in the list; the
/// rest of it, the file chosen and what plays stay as they are.
fn changed(app: &mut App, cx: &mut Cx, folder: &Path, found: Vec<Found>) {
    let b = &mut app.browser;
    if b.folder.as_deref() != Some(folder) {
        return;
    }
    let mut new: HashMap<PathBuf, Found> = found.into_iter().map(|f| (f.path.clone(), f)).collect();
    // To fetch the facts and the picture of, and all whose place may be another one now.
    let (mut fresh, mut touched, mut lost) = (Vec::new(), HashSet::new(), Vec::new());
    let mut kept_gone = false;
    for (id, file) in b.files.iter_mut().enumerate().filter(|(_, f)| !f.gone) {
        match new.remove(&file.found.path) {
            Some(now) if now == file.found => {}
            Some(now) => {
                file.found = now;
                fresh.push(id);
            }
            None => lost.push(id),
        }
    }
    for id in lost {
        let file = &mut b.files[id];
        touched.insert(id);
        let was = &file.found;
        let same = |f: &Found| f.created.is_some() && (f.kind, f.size, f.created, f.modified) == (was.kind, was.size, was.created, was.modified);
        let Some(path) = new.values().find(|f| same(f)).map(|f| f.path.clone()) else {
            kept_gone |= b.kept.as_ref().is_some_and(|k| k.found.path == was.path);
            file.gone = true;
            file.picture = None;
            continue;
        };
        // Another name for the same file.
        let old = std::mem::replace(&mut file.found, new.remove(&path).unwrap()).path;
        if let Some(kept) = b.kept.as_mut().filter(|k| k.found.path == old) {
            kept.found = file.found.clone();
        }
        let p = &mut b.preview;
        for at in p.path.iter_mut().chain(p.wanted.as_mut().map(|(at, _)| at)).chain(b.photos.iter_mut().map(|(at, _)| at)) {
            if *at == old {
                at.clone_from(&path);
            }
        }
    }
    for (_, found) in new {
        fresh.push(b.files.len());
        b.files.push(File::new(found));
    }
    touched.extend(&fresh);
    if touched.is_empty() {
        return;
    }
    if let Some(jobs) = JOBS.lock().unwrap().as_mut() {
        for &id in &fresh {
            let file = &b.files[id];
            if !file.found.kind.media() {
                continue;
            }
            file.asked_meta.set(false);
            file.asked_picture.set(false);
            b.photos.retain(|(path, _)| *path != file.found.path);
            jobs.learned.remove(&id);
            jobs.rest.push_front(Job {
                id,
                path: file.found.path.clone(),
                picture: false,
            });
            b.missing += 1;
            b.late.insert(id);
        }
    }
    WORK.notify_all();
    let row = b.selected_row();
    rearrange(app, cx, &touched);
    if kept_gone {
        app.browser.kept = None;
        stop(app, cx);
    }
    let b = &mut app.browser;
    let (Some(row), Some(id)) = (row, b.selected) else { return load_photos(app) };
    if b.files[id].gone {
        b.selected = None;
        if b.files[id].found.kind.media() {
            // The one that took its place is next, silent.
            stop(app, cx);
            let last = app.browser.order.len().saturating_sub(1);
            pick(app, cx, row.min(last), false);
        }
    } else if fresh.contains(&id) && !b.preview.error.is_empty() && b.files[id].found.kind.plays() {
        // It could not play: it may be whole now.
        let row = b.selected_row().unwrap_or(row);
        pick(app, cx, row, false);
    } else {
        load_photos(app);
        sync(app, cx);
    }
}

/// The files in order again after those `touched` came, went or changed: only their rows move, so
/// what is on screen stays in its place.
fn rearrange(app: &mut App, cx: &mut Cx, touched: &HashSet<usize>) {
    let old = app.browser.order.clone();
    arrange(app);
    app.browser.last_tap = None;
    let (list, new) = (app.browser.list, &app.browser.order);
    let part = |all: &[usize], keep: &dyn Fn(usize) -> bool| all.iter().copied().filter(|id| keep(*id)).collect::<Vec<_>>();
    let (before, after): (HashSet<usize>, HashSet<usize>) = (old.iter().copied().collect(), new.iter().copied().collect());
    let both = |id: usize| before.contains(&id) && after.contains(&id);
    let others = |id: usize| both(id) && !touched.contains(&id);
    let stay = if part(&old, &both) == part(new, &both) {
        part(new, &both)
    } else if part(&old, &others) == part(new, &others) {
        part(new, &others)
    } else {
        return cx.items_reset(list);
    };
    let stay: HashSet<usize> = stay.into_iter().collect();
    for row in (0..old.len()).rev().filter(|row| !stay.contains(&old[*row])) {
        cx.items_removed(list, row, 1);
    }
    for (row, id) in new.iter().enumerate() {
        if !stay.contains(id) {
            cx.items_inserted(list, row, 1);
        } else if touched.contains(id) {
            cx.items_changed(list, row);
        }
    }
}

fn forget_pictures(b: &mut Browser, near: usize) {
    if b.files.iter().filter(|f| f.picture.is_some()).count() <= PICTURES_KEPT {
        return;
    }
    let row_of = |b: &Browser, id: usize| b.order.iter().position(|i| *i == id).unwrap_or(0);
    let here = row_of(b, near);
    for (row, id) in b.order.iter().enumerate() {
        if row.abs_diff(here) > PICTURES_KEPT / 3 {
            b.files[*id].picture = None;
            b.files[*id].asked_picture.set(false);
        }
    }
}

/// The column the files go by, and whether from the greatest: the recordings from the newest until
/// another order is picked, other folders as picked last.
fn sorted(app: &App) -> (Column, bool) {
    let s = &app.settings.browsing;
    let recordings = app.browser.folder.as_ref() == Some(&app.settings.folder);
    if recordings && !app.browser.sort_picked { (Column::Modified, true) } else { (s.sort, s.descending) }
}

/// Folders first, then by the column chosen; equal ones by name.
fn arrange(app: &mut App) {
    let (sort, descending) = sorted(app);
    let b = &mut app.browser;
    let files = &b.files;
    b.order = (0..files.len()).filter(|i| !files[*i].gone).collect();
    b.order.sort_by(|x, y| compare(&files[*x], &files[*y], sort, descending));
}

fn compare(a: &File, b: &File, sort: Column, descending: bool) -> Ordering {
    let folder = |f: &File| !f.found.kind.media();
    let meta = |f: &File| f.meta.unwrap_or_default();
    let names = || match a.found.kind {
        Kind::Drive => a.found.path.cmp(&b.found.path),
        _ => platform::compare_names(&a.found.name, &b.found.name),
    };
    folder(b).cmp(&folder(a)).then_with(|| {
        let by = match sort {
            Column::Name => names(),
            Column::Length => meta(a).duration.cmp(&meta(b).duration),
            Column::Modified => a.found.modified.cmp(&b.found.modified),
            Column::Size => a.found.size.cmp(&b.found.size),
            Column::Dimensions => (meta(a).width * meta(a).height).cmp(&(meta(b).width * meta(b).height)),
            Column::Type => type_text(&a.found).cmp(&type_text(&b.found)),
            Column::Created => a.found.created.cmp(&b.found.created),
            Column::FrameRate => meta(a).fps.total_cmp(&meta(b).fps),
            Column::BitRate => meta(a).bitrate.cmp(&meta(b).bitrate),
        };
        if descending { by.reverse() } else { by }.then_with(names)
    })
}

fn sort_again(app: &mut App, cx: &mut Cx) {
    arrange(app);
    cx.items_reset(app.browser.list);
    if let Some(row) = app.browser.selected_row() {
        bring_into_view(app, cx, row);
    }
}

/// A click on a column's name: by it, or the other way round when it is by it already. Names go
/// from A on, sizes, times and dates from the greatest.
fn sort_by(app: &mut App, cx: &mut Cx, column: Column) {
    let (sort, descending) = sorted(app);
    app.browser.sort_picked = true;
    let s = &mut app.settings.browsing;
    s.descending = if sort == column { !descending } else { !matches!(column, Column::Name | Column::Type) };
    s.sort = column;
    app.settings.save();
    sort_again(app, cx);
}

fn address_text(app: &App, cx: &mut Cx) {
    let text = match &app.browser.folder {
        Some(folder) if folder.as_os_str().is_empty() => tr("This PC").to_string(),
        Some(folder) => folder.display().to_string(),
        None => String::new(),
    };
    if let Some(mut address) = cx.get_mut(app.browser.address) {
        // A long address shows its end: the folder you are in.
        let end = text.chars().count();
        address.set_text(text);
        address.set_cursor_position(end);
    }
}

/// What was typed: a folder, or a file to show in its folder.
fn go_to(app: &mut App, cx: &mut Cx, text: &str) {
    cx.focus(None::<ControlId>);
    let text = text.trim().trim_matches('"');
    if text.is_empty() || text == tr("This PC") {
        return read(app, PathBuf::new(), None, Step::New);
    }
    // "C:" alone means the folder last used on C.
    let text = if text.len() == 2 && text.ends_with(':') { format!("{text}\\") } else { text.to_string() };
    read(app, PathBuf::from(text), None, Step::New);
}

/// The folder above, None at the drives.
fn above(app: &App) -> Option<PathBuf> {
    let folder = app.browser.folder.as_ref().filter(|f| !f.as_os_str().is_empty())?;
    Some(folder.parent().map(Path::to_path_buf).unwrap_or_default())
}

fn go_up(app: &mut App) {
    if let Some(above) = above(app) {
        // The folder left is the one chosen there.
        let from = app.browser.folder.clone();
        read(app, above, from, Step::New);
    }
}

fn go_back(app: &mut App) {
    if let Some(folder) = app.browser.back.last().cloned() {
        read(app, folder, app.browser.folder.clone(), Step::Back);
    }
}

fn go_forward(app: &mut App) {
    if let Some(folder) = app.browser.forward.last().cloned() {
        read(app, folder, None, Step::Forward);
    }
}

/// For the folders Windows gives no word of.
fn refresh(app: &mut App) {
    let Some(folder) = app.browser.folder.clone() else { return };
    let _ = std::thread::Builder::new().name("folder".into()).spawn(move || {
        if let Some(now) = look(&folder) {
            post(Event::Browse(now));
        }
    });
}

fn pick_folder(app: &App) {
    let start = app.browser.folder.clone().filter(|f| !f.as_os_str().is_empty()).unwrap_or(app.settings.folder.clone());
    platform::pick_folder(&start, tr("Choose a folder to browse"), |p| post(Event::Browse(Msg::Folder(p))));
}

/// The file in `row` is the one chosen: it shows in the preview, and plays with `play`.
fn choose(app: &mut App, cx: &mut Cx, row: usize, play: bool) {
    pick(app, cx, row, play);
    bring_into_view(app, cx, row);
}

/// `choose` with the list left where it is.
fn pick(app: &mut App, cx: &mut Cx, row: usize, play: bool) {
    let Some(&id) = app.browser.order.get(row) else { return };
    let found = app.browser.files[id].found.clone();
    // A folder is only on the way to another file: the preview goes on.
    if !found.kind.media() {
        keep(&mut app.browser);
        app.browser.selected = Some(id);
        return sync(app, cx);
    }
    // The last picture stays until the next one is there, after another picture only.
    if app.browser.previewed().is_none_or(|f| f.found.kind != Kind::Image) {
        set_photo(app, cx, None);
    }
    app.browser.selected = Some(id);
    app.browser.kept = None;
    app.browser.queue.clear();
    show(app, cx, found, play);
}

/// A click beside the files: nothing is selected, and the preview is empty.
fn clear(app: &mut App, cx: &mut Cx) {
    let b = &mut app.browser;
    (b.selected, b.kept, b.last_tap) = (None, None, None);
    b.queue.clear();
    b.photos.clear();
    stop(app, cx);
}

/// The preview opens this file, and plays it with `play`.
fn show(app: &mut App, cx: &mut Cx, found: Found, play: bool) {
    stop(app, cx);
    let p = &mut app.browser.preview;
    p.path = Some(found.path.clone());
    if found.kind.plays() {
        p.wanted = Some((found.path, play));
        open_next(app);
    }
    show_photo(app, cx);
    load_photos(app);
    sync(app, cx);
}

/// The chosen file was opened (a double click, Enter): a folder is gone into, a video goes to the
/// trim window, a sound plays from its start.
fn activate(app: &mut App, cx: &mut Cx, row: usize) {
    let Some(file) = app.browser.at(row) else { return };
    let (path, kind) = (file.found.path.clone(), file.found.kind);
    match kind {
        Kind::Drive | Kind::Folder => read(app, path, None, Step::New),
        Kind::Video => trim(app, cx, &path),
        Kind::Sound => choose(app, cx, row, true),
        Kind::Image => {}
    }
}

fn trim(app: &mut App, cx: &mut Cx, path: &Path) {
    pause(app, cx);
    app.browser.over_cutter = false;
    app.browser.under_cutter = true;
    cutter::open(app, cx, path);
}

fn tapped(app: &mut App, cx: &mut Cx, row: usize) {
    if cx.gesture().is_some_and(|g| g.button != MouseButton::Left) {
        return;
    }
    // Tab brought the keyboard to the files: it goes on from the one clicked.
    if cx.accessibility_focused().is_some() {
        focus_row(app, cx, row);
    }
    cx.focus(None::<ControlId>);
    let now = Instant::now();
    if app.browser.last_tap.take().is_some_and(|(r, at)| r == row && now - at < DOUBLE_CLICK) {
        return activate(app, cx, row);
    }
    app.browser.last_tap = Some((row, now));
    choose(app, cx, row, true);
}

/// The keyboard moved onto a file with Tab or the arrows: it is chosen, as with a click.
pub fn focus_moved(app: &mut App, cx: &mut Cx, to: Option<ControlId>) {
    if app.mode != Mode::Browser {
        return;
    }
    let Some(row) = to.and_then(|id| cx.any_mut(id).and_then(|c| c.base().context_index)) else { return };
    let ours = cx.find::<SkiaLayout>(app.browser.list).is_some_and(|l| l.cell_in_use(row) == to);
    if ours && app.browser.selected_row() != Some(row) {
        choose(app, cx, row, true);
    }
}

/// Scrolls just enough to show `row`.
fn bring_into_view(app: &App, cx: &mut Cx, row: usize) {
    let b = &app.browser;
    let Some(list) = cx.find::<SkiaLayout>(b.list) else { return };
    let (top, height) = (list.item_offset_pixels(row), list.item_height_pixels(row));
    if height <= 0.0 {
        return;
    }
    let Some(scroll) = cx.get_mut(b.scroll) else { return };
    let (scale, view, at) = (scroll.base().scale.max(0.1), scroll.base().rect.height(), -scroll.viewport_offset_y());
    let (top, height, view) = (top / scale, height / scale, view / scale);
    let to = if top < at {
        top
    } else if top + height > at + view {
        top + height - view
    } else {
        return;
    };
    drop(scroll);
    cx.set_viewport_offset_y(b.scroll, -to);
}

// ---------------------------------------------------------------- the preview

/// Reads the picture chosen for the preview on a thread, then the ones beside it, so the next key
/// finds them ready. One at a time: held arrow keys skip the ones passed.
fn load_photos(app: &mut App) {
    let b = &mut app.browser;
    let mut wanted = Vec::new();
    if let Some(kept) = b.previewed().filter(|f| f.found.kind == Kind::Image) {
        wanted.push(kept.found.path.clone());
    }
    if let Some(row) = b.selected_row().filter(|row| b.at(*row).is_some_and(|f| f.found.kind == Kind::Image)) {
        let beside = [Some(row + 1), row.checked_sub(1)];
        wanted.extend(beside.into_iter().flatten().filter_map(|row| b.at(row)).filter(|f| f.found.kind == Kind::Image).map(|f| f.found.path.clone()));
    }
    b.photos.retain(|(path, _)| wanted.contains(path));
    if b.photo_loading {
        return;
    }
    let Some(path) = wanted.into_iter().find(|path| b.photos.iter().all(|(p, _)| p != path)) else { return };
    b.photo_loading = true;
    let _ = std::thread::Builder::new().name("open picture".into()).spawn(move || {
        let image = platform::with_shell(|| picture_of(&path, PHOTO));
        post(Event::Browse(Msg::Photo(path, image)));
    });
}

/// The picture chosen, or its small one until it is read.
fn show_photo(app: &mut App, cx: &mut Cx) {
    let b = &mut app.browser;
    let Some(file) = b.previewed().filter(|f| f.found.kind == Kind::Image) else { return };
    let sharp = b.photos.iter().find(|(path, _)| *path == file.found.path).map(|(_, image)| image.clone());
    let failed = matches!(sharp, Some(None));
    let image = sharp.flatten().or(file.picture.clone());
    b.preview.error = if failed { tr("Could not show this picture").into() } else { String::new() };
    if image.is_some() {
        set_photo(app, cx, image);
    }
}

fn set_photo(app: &App, cx: &mut Cx, image: Option<skia::Image>) {
    if let Some(mut photo) = cx.get_mut(app.browser.photo) {
        photo.control_mut().image = image;
        photo.mark(Dirty::DRAW);
    }
}

/// Opens the file wanted on a thread, one at a time: held arrow keys skip the ones passed.
fn open_next(app: &mut App) {
    let p = &mut app.browser.preview;
    if p.opening {
        return;
    }
    let Some((path, _)) = p.wanted.clone() else { return };
    p.opening = true;
    let volume = app.browser.volume.clone();
    // One in the list gets its facts there.
    let ask = app.browser.kept.as_ref().is_some_and(|f| f.meta.is_none());
    let _ = std::thread::Builder::new().name("open preview".into()).spawn(move || {
        let result = Player::open_media(&path, (1600, 900), volume, || post(Event::Browse(Msg::Frame)));
        post(Event::Browse(Msg::Opened(path.clone(), result)));
        if ask {
            post(Event::Browse(Msg::Facts(path.clone(), platform::with_shell(|| platform::meta(&path)))));
        }
    });
}

fn opened(app: &mut App, cx: &mut Cx, path: PathBuf, result: Result<(Player, VideoInfo), String>) {
    let p = &mut app.browser.preview;
    p.opening = false;
    let Some((wanted, play)) = p.wanted.clone() else { return };
    // Another file was chosen meanwhile.
    if wanted != path {
        return open_next(app);
    }
    p.wanted = None;
    match result {
        Ok((player, info)) => {
            if info.width > 0 {
                if let Some(mut view) = cx.get_mut(app.browser.view) {
                    view.control_mut().follow(player.slot());
                }
            } else {
                let _ = std::thread::Builder::new().name("waveform".into()).spawn(move || {
                    let picture = platform::with_shell(|| platform::thumbnail(&path, COVER));
                    post(Event::Browse(Msg::Cover(path.clone(), picture)));
                    if let Some(peaks) = platform::waveform(&path, PEAKS, || true) {
                        post(Event::Browse(Msg::Wave(path, peaks)));
                    }
                });
            }
            player.seek(0);
            p.info = Some(info);
            p.player = Some(player);
            if play {
                p.play();
            }
        }
        Err(e) => {
            p.error = trf("Could not play it: {error}", &[("error", &e)]);
            if p.advancing && app.settings.browsing.auto_next {
                return play_next(app, cx);
            }
        }
    }
    sync(app, cx);
}

/// The file is over: the next one with "play next" on, else the same one again.
fn over(app: &mut App, cx: &mut Cx) {
    let p = &mut app.browser.preview;
    p.running = false;
    if app.settings.browsing.auto_next {
        return play_next(app, cx);
    }
    // Nothing of it played (a single picture, a broken file): again would only spin.
    if p.position > 0
        && let Some(player) = &p.player
    {
        player.seek(0);
        p.position = 0;
        p.play();
    }
}

/// The next video or sound below plays; after the last one it stays there. The one of a folder
/// left goes on through that folder.
fn play_next(app: &mut App, cx: &mut Cx) {
    let b = &mut app.browser;
    if let Some(kept) = &b.kept {
        let next = match b.row_of(&kept.found.path) {
            Some(row) => b.after(row).next().cloned(),
            None => b.queue.pop_front(),
        };
        let Some(next) = next else { return sync(app, cx) };
        b.kept = Some(File::new(next.clone()));
        show(app, cx, next, true);
        app.browser.preview.advancing = true;
        return;
    }
    let from = b.selected_row().map_or(0, |row| row + 1);
    let Some(row) = (from..b.order.len()).find(|row| b.at(*row).is_some_and(|f| f.found.kind.plays())) else { return sync(app, cx) };
    let on_files = b.selected_row().is_some_and(|row| on_row(app, cx, row));
    choose(app, cx, row, true);
    app.browser.preview.advancing = true;
    if on_files {
        focus_row(app, cx, row);
    }
}

/// The keyboard is on the file in `row`.
fn on_row(app: &App, cx: &Cx, row: usize) -> bool {
    cx.accessibility_focused().is_some_and(|at| cx.find::<SkiaLayout>(app.browser.list).and_then(|l| l.cell_in_use(row)) == Some(at))
}

fn focus_row(app: &App, cx: &mut Cx, row: usize) {
    if let Some(cell) = cx.find::<SkiaLayout>(app.browser.list).and_then(|l| l.cell_in_use(row)) {
        cx.set_accessibility_focus(cell);
    }
}

/// The preview lets go of its file. The last picture stays until the next one comes, so going
/// through videos never flashes black.
fn stop(app: &mut App, cx: &mut Cx) {
    let opening = app.browser.preview.opening;
    app.browser.preview = Preview { opening, ..Default::default() };
    if let Some(mut wave) = cx.get_mut(app.browser.wave) {
        wave.control_mut().peaks.clear();
    }
    if let Some(mut cover) = cx.get_mut(app.browser.cover) {
        cover.control_mut().image = None;
        cover.mark(Dirty::DRAW);
    }
    sync(app, cx);
}

/// The window goes: nothing plays on, no file stays open.
pub fn close(app: &mut App, cx: &mut Cx) {
    clear(app, cx);
    app.browser.watch = None;
    set_photo(app, cx, None);
    if let Some(mut view) = cx.get_mut(app.browser.view) {
        view.control_mut().clear();
    }
    if let Some(popup) = app.browser.popup.take() {
        cx.close_popup_window(popup);
    }
}

pub fn pause(app: &mut App, cx: &mut Cx) {
    app.browser.preview.pause();
    sync(app, cx);
}

fn toggle_play(app: &mut App, cx: &mut Cx) {
    let p = &mut app.browser.preview;
    if let (Some(player), Some(info)) = (&p.player, p.info) {
        if player.playing() {
            p.pause();
        } else {
            // At the end: from the start again.
            if p.position + 2 * info.frame >= info.duration {
                player.seek(0);
                p.position = 0;
            }
            p.play();
        }
    }
    sync(app, cx);
}

fn seek_to(app: &mut App, cx: &mut Cx, time: i64) {
    let p = &mut app.browser.preview;
    let (Some(player), Some(info)) = (&p.player, p.info) else { return };
    let playing = player.playing();
    let t = time.clamp(0, (info.duration - info.frame).max(0));
    p.position = t;
    player.seek(t);
    if playing {
        p.play();
    }
    sync(app, cx);
}

fn frame(app: &mut App, cx: &mut Cx) {
    let p = &mut app.browser.preview;
    if let Some(player) = &p.player
        && (player.playing() || !p.resume)
    {
        p.position = player.shown();
    }
    let ended = p.running && p.player.as_ref().is_some_and(|player| !player.playing());
    if let Some(mut view) = cx.get_mut(app.browser.view) {
        view.mark(Dirty::DRAW);
    }
    if ended {
        over(app, cx);
    }
    sync(app, cx);
}

/// The tracks show the state.
fn sync(app: &mut App, cx: &mut Cx) {
    let p = &app.browser.preview;
    let duration = p.info.map_or(0, |i| i.duration);
    let at = if duration > 0 { (p.position as f64 / duration as f64) as f32 } else { 0.0 };
    let volume = volume(app);
    for (track, value, on, text) in [
        (app.browser.seek, at, duration > 0, time_text(p.position)),
        (app.browser.wave, at, duration > 0, time_text(p.position)),
        (app.browser.level, volume, true, format!("{}%", (volume * 100.0).round())),
    ] {
        if let Some(mut t) = cx.get_mut(track) {
            let c = t.control_mut();
            if c.value != value || c.on != on {
                (c.value, c.on, c.text) = (value, on, text);
                t.mark(Dirty::DRAW);
            }
        }
    }
    // The bars move by themselves while a sound plays, and until they have come to rest.
    let shown = app.settings.browsing.sound == SoundLook::Bars && app.browser.previewed().is_some_and(|f| f.found.kind == Kind::Sound);
    let Some(mut bars) = cx.get_mut(app.browser.bars) else { return };
    let b = bars.control_mut();
    if shown && app.browser.playing() && !b.moving {
        b.moving = true;
        drop(bars);
        cx.start_frame_loop(app.browser.bars, move_bars);
    } else if !shown && b.moving {
        *b = Bars::default();
        drop(bars);
        cx.stop_frame_loop(app.browser.bars);
    }
}

fn move_bars(_id: ControlId, now: f64, app: &mut dyn std::any::Any, cx: &mut Cx<'_>) -> FrameTick {
    let mut heard = [0f32; spectrum::WINDOW];
    let mut now_loud = [0f32; BARS];
    let app = app.downcast_ref::<App>().expect("the app's state");
    let rate = app.browser.preview.player.as_ref().map_or(0, |p| p.heard(&mut heard));
    if rate > 0 {
        spectrum::bands(&heard, rate, &mut now_loud);
    }
    let keep = cx.get_mut(app.browser.bars).is_some_and(|mut bars| {
        let b = bars.control_mut();
        b.step(&now_loud, now);
        b.moving = app.browser.playing() || b.caps.iter().any(|c| c.0 > 0.0);
        let moving = b.moving;
        bars.mark(Dirty::DRAW);
        moving
    });
    FrameTick { keep, state_touched: false }
}

fn set_look(app: &mut App, cx: &mut Cx, look: SoundLook) {
    app.settings.browsing.sound = look;
    app.settings.save();
    sync(app, cx);
}

/// A track was pressed, dragged or let go at `value`.
fn tracked(app: &mut App, cx: &mut Cx, role: Role, value: f32, phase: GestureKind) {
    if role == Role::Volume {
        set_volume(app, cx, value);
        if phase == GestureKind::Up {
            app.settings.save();
        }
        return;
    }
    let p = &mut app.browser.preview;
    let (Some(player), Some(info)) = (&p.player, p.info) else { return };
    match phase {
        GestureKind::Up => {
            if std::mem::take(&mut p.resume) {
                p.play();
            }
        }
        _ => {
            p.position = ((value as f64 * info.duration as f64) as i64).min((info.duration - info.frame).max(0));
            let playing = player.playing();
            if playing {
                p.pause();
                p.resume = true;
            }
            if let Some(player) = &p.player {
                player.seek(p.position);
            }
        }
    }
    sync(app, cx);
}

/// The volume heard, 0 while muted.
fn volume(app: &App) -> f32 {
    if app.browser.muted { 0.0 } else { app.settings.browsing.volume }
}

/// All the way down mutes; the volume it then comes back to can be heard.
fn set_volume(app: &mut App, cx: &mut Cx, value: f32) {
    app.browser.muted = value <= 0.0;
    let s = &mut app.settings.browsing;
    s.volume = if value > 0.0 { value.min(1.0) } else { s.volume.max(0.25) };
    app.browser.volume.store(volume(app).to_bits(), Relaxed);
    sync(app, cx);
}

fn toggle_next(app: &mut App) {
    app.settings.browsing.auto_next = !app.settings.browsing.auto_next;
    app.settings.save();
}

fn mute(app: &mut App, cx: &mut Cx) {
    let to = if volume(app) > 0.0 { 0.0 } else { app.settings.browsing.volume.max(0.25) };
    set_volume(app, cx, to);
}

// ---------------------------------------------------------------- the keys

/// The browser's keys; true when one was used.
pub fn key(app: &mut App, cx: &mut Cx, e: &KeyEvent) -> bool {
    // A file is being dragged out: Esc is for that one.
    if platform::dragging() {
        if e.key == "Escape" {
            platform::cancel_drag();
        }
        return true;
    }
    let m = e.keyboard.modifiers;
    let typing = cx.find::<SkiaEditor>(app.browser.address).is_some_and(|a| a.is_focused());
    if typing {
        return false;
    }
    if e.handled || app.browser.address_left {
        return false;
    }
    if (m.ctrl || m.meta) && e.key == "KeyL" || m.alt && e.key == "KeyD" || e.key == "F4" {
        cx.focus(Some(app.browser.address));
        if let Some(mut address) = cx.get_mut(app.browser.address) {
            address.select_all();
        }
        return true;
    }
    if m.alt {
        match e.key {
            "ArrowLeft" => go_back(app),
            "ArrowRight" => go_forward(app),
            "ArrowUp" => go_up(app),
            _ => return false,
        }
        return true;
    }
    if m.ctrl || m.meta {
        match e.key {
            "KeyO" => pick_folder(app),
            "KeyR" => refresh(app),
            _ => return false,
        }
        return true;
    }
    if m.shift {
        match e.key {
            "ArrowLeft" => seek_to(app, cx, app.browser.preview.position - 5 * SECOND),
            "ArrowRight" => seek_to(app, cx, app.browser.preview.position + 5 * SECOND),
            _ => return false,
        }
        return true;
    }
    let rows = app.browser.order.len();
    let step = |app: &mut App, cx: &mut Cx, by: isize| {
        if rows == 0 {
            return;
        }
        let to = match app.browser.selected_row() {
            Some(row) => row.saturating_add_signed(by).min(rows - 1),
            // End goes to the last file with nothing chosen yet too.
            None if by >= rows as isize => rows - 1,
            None => 0,
        };
        if app.browser.selected_row() != Some(to) {
            choose(app, cx, to, true);
        }
    };
    // An open menu has the arrows.
    if app.browser.popup.is_some() {
        return false;
    }
    let columns = columns_across(app, cx) as isize;
    match e.key {
        "ArrowDown" => step(app, cx, columns),
        "ArrowUp" => step(app, cx, -columns),
        "ArrowRight" => step(app, cx, 1),
        "ArrowLeft" => step(app, cx, -1),
        "PageDown" | "PageUp" => {
            let by = page(app, cx, columns);
            step(app, cx, if e.key == "PageUp" { -by } else { by })
        }
        "Home" => step(app, cx, -(rows as isize)),
        "End" => step(app, cx, rows as isize),
        "Enter" | "NumpadEnter" => {
            if let Some(row) = app.browser.selected_row() {
                activate(app, cx, row);
            }
        }
        k if k == "Space" || k == app.settings.key_play => {
            if !e.repeat {
                toggle_play(app, cx);
            }
        }
        "Backspace" => go_up(app),
        "KeyN" => toggle_next(app),
        "KeyM" => mute(app, cx),
        "KeyV" => {
            let next = match app.settings.browsing.sound {
                SoundLook::Cover => SoundLook::Wave,
                SoundLook::Wave => SoundLook::Bars,
                SoundLook::Bars => SoundLook::Cover,
            };
            set_look(app, cx, next);
        }
        "F5" => refresh(app),
        "Escape" => app::close_browser(app, cx),
        _ => return false,
    }
    true
}

/// Files side by side: 1 in the details, else as many as the masonry fits.
fn columns_across(app: &App, cx: &mut Cx) -> usize {
    let least = match app.settings.browsing.view {
        View::Details => return 1,
        View::Tiles => TILE.0,
        View::Big => BIG_MIN,
    };
    let Some(list) = cx.get_mut(app.browser.list) else { return 1 };
    let width = list.base().rect.width() / list.base().scale.max(0.1);
    (((width + GAP) / (least + GAP)).floor() as usize).max(1)
}

/// How many files a page down passes.
fn page(app: &App, cx: &mut Cx, columns: isize) -> isize {
    let row = app.browser.selected_row().unwrap_or(0);
    let height = cx.find::<SkiaLayout>(app.browser.list).map_or(0.0, |l| l.item_height_pixels(row)).max(1.0);
    let view = cx.get_mut(app.browser.scroll).map_or(0.0, |s| s.base().rect.height());
    ((view / height).floor() as isize - 1).max(1) * columns
}

// ---------------------------------------------------------------- texts

fn type_text(found: &Found) -> String {
    match found.kind {
        Kind::Drive => tr("Drive").into(),
        Kind::Folder => tr("Folder").into(),
        _ => found.path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default(),
    }
}

/// "12.4 MB".
fn size_text(bytes: u64) -> String {
    let mut value = bytes as f64 / 1024.0;
    let mut unit = "KB";
    for next in ["MB", "GB", "TB"] {
        if value < 1000.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if value < 10.0 && unit != "KB" { format!("{value:.1} {unit}") } else { format!("{value:.0} {unit}") }
}

/// "1:05", with hours past an hour.
fn length_text(time: i64) -> String {
    let s = (time + SECOND / 2) / SECOND;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn column_title(column: Column) -> &'static str {
    match column {
        Column::Name => tr("Name"),
        Column::Length => tr("Length"),
        Column::Modified => tr("Date modified"),
        Column::Size => tr("Size"),
        Column::Dimensions => tr("Dimensions"),
        Column::Type => tr("Type"),
        Column::Created => tr("Date created"),
        Column::FrameRate => tr("Frame rate"),
        Column::BitRate => tr("Bit rate"),
    }
}

/// Numbers line up at the right, as in Explorer.
fn at_right(column: Column) -> bool {
    matches!(column, Column::Length | Column::Size | Column::FrameRate | Column::BitRate)
}

fn cell_text(file: &File, column: Column) -> String {
    let f = &file.found;
    let date = |t: Option<SystemTime>| t.map_or(String::new(), platform::date_text);
    let m = file.meta.unwrap_or_default();
    match column {
        Column::Name => f.name.clone(),
        Column::Modified => date(f.modified),
        Column::Created => date(f.created),
        Column::Type => type_text(f),
        _ if !f.kind.media() => String::new(),
        Column::Size => size_text(f.size),
        Column::Length if m.duration > 0 => length_text(m.duration),
        Column::Dimensions if m.width > 0 => format!("{} × {}", m.width, m.height),
        Column::FrameRate if m.fps > 0.0 => format!("{} fps", (m.fps * 100.0).round() / 100.0),
        Column::BitRate if m.bitrate > 0 => format!("{} kbps", m.bitrate / 1000),
        _ => String::new(),
    }
}

fn joined(parts: [String; 3]) -> String {
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// The two lines under a tile's name.
fn facts(file: &File, line: usize) -> String {
    let c = |column| cell_text(file, column);
    if !file.found.kind.media() {
        return if line == 0 { type_text(&file.found) } else { String::new() };
    }
    match line {
        0 => joined([c(Column::Length), c(Column::Dimensions), c(Column::Type)]),
        _ => joined([c(Column::Size), c(Column::Modified), String::new()]),
    }
}

/// What a screen reader says of a file.
fn spoken(file: &File) -> String {
    let kind = match file.found.kind {
        Kind::Drive => tr("Drive"),
        Kind::Folder => tr("Folder"),
        Kind::Video => tr("Video"),
        Kind::Sound => tr("Audio"),
        Kind::Image => tr("Image"),
    };
    let length = cell_text(file, Column::Length);
    if length.is_empty() { format!("{}, {kind}", file.found.name) } else { format!("{}, {kind}, {length}", file.found.name) }
}

// ---------------------------------------------------------------- the face

pub fn face(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        .observe(|me, app: &App| me.set_is_visible(app.mode == Mode::Browser))
        .children((content(app), cutter::size_grip(Mode::Browser)))
}

fn content(app: &mut App) -> Build<SkiaLayout> {
    let toolbar = toolbar(app);
    let files = SkiaShape::new()
        .fill()
        .corner_radius(8)
        .background_color(PANE)
        .is_clipped_to_bounds(true)
        .on_tapped(|_me, app: &mut App, cx| {
            if cx.gesture().is_none_or(|g| g.button == MouseButton::Left) {
                cx.focus(None::<ControlId>);
                clear(app, cx)
            }
        })
        .on_context_menu(|_me, app: &mut App, cx, at| {
            menu(app, cx, at.location.into(), folder_menu);
            true
        })
        .children((SkiaLayer::new().fill().assign(&mut app.browser.host).children(files_view(app)), empty_note()));
    let preview = preview(app);
    SkiaGrid::new()
        .row_definitions(vec![GridLength::Absolute(34.0), GridLength::STAR, GridLength::Absolute(20.0)])
        .column_definitions(vec![GridLength::STAR])
        .fill()
        .padding(PADDING)
        .row_spacing(10)
        .background_color(app::SURFACE)
        // The mouse's own Back and Forward buttons.
        .consume_gestures(|_me, app: &mut App, _cx, g| {
            if g.kind == GestureKind::Down && matches!(g.button, MouseButton::Back | MouseButton::Forward) {
                if g.button == MouseButton::Back { go_back(app) } else { go_forward(app) }
                return true;
            }
            false
        })
        .children((
            toolbar,
            SkiaGrid::new()
                .row(1)
                .fill()
                .row_definitions(vec![GridLength::STAR])
                .column_spacing(0)
                .observe(|me, app: &App| {
                    let share = app.settings.browsing.preview;
                    me.set_column_definitions(vec![GridLength::Star(1.0 - share), GridLength::Absolute(SPLITTER), GridLength::Star(share)]);
                })
                .children((files, Build::new(Edge::new(Dragged::Preview)).fill().column(1), preview.column(2))),
            status(),
        ))
}

/// An icon button; dimmed while `on` says no.
fn tool(shape: Shape, label: &'static str, on: impl Fn(&App) -> bool + 'static, run: impl Fn(&mut App, &mut Cx) + 'static) -> Build<SkiaShape> {
    tool_button(label, on, run).children(glyph(shape, 18.0, TEXT).center())
}

fn tool_button(label: &'static str, on: impl Fn(&App) -> bool + 'static, run: impl Fn(&mut App, &mut Cx) + 'static) -> Build<SkiaShape> {
    SkiaShape::new()
        .width_request(32)
        .height_request(32)
        .corner_radius(6)
        .background_color(CHIP)
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .accessibility_label(label)
        .tooltip(label)
        .observe(move |me, app: &App| {
            let on = on(app);
            me.set_opacity(if on { 1.0 } else { 0.4 });
            me.set_accessibility_can_interact(Some(on));
        })
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CHIP }))
        .on_tapped(move |_me, app: &mut App, cx| run(app, cx))
}

/// Record; then where you are, as every file window: back, forward, up, refresh; your folder,
/// another folder; the address; how the files show; settings at the end.
fn toolbar(app: &mut App) -> Build<SkiaLayout> {
    SkiaRow::new().fill().spacing(6).accessibility_role(Aria::GROUP).accessibility_label(tr("Folder")).children((
        app::record_button(tr("Record"), tr("Record the screen")).height_request(32),
        gap(),
        SkiaRow::new().spacing(6).vertical_options(LayoutOptions::Center).children((
            tool(Shape::Back, tr("Back (Alt+Left)"), |app| !app.browser.back.is_empty(), |app, _| go_back(app)),
            tool(Shape::Forward, tr("Forward (Alt+Right)"), |app| !app.browser.forward.is_empty(), |app, _| go_forward(app)),
            tool(Shape::Up, tr("Up one folder (Backspace)"), |app| above(app).is_some(), |app, _| go_up(app)),
            tool(Shape::Refresh, tr("Refresh (F5)"), |_| true, |app, _| refresh(app)),
        )),
        // Videos, Music, Pictures and the rest.
        tool(Shape::Home, tr("User folder"), |_| true, |app, _| {
            if let Some(home) = std::env::home_dir() {
                read(app, home, None, Step::New)
            }
        }),
        app::text_button(tr("Select folder…"), tr("Select folder…"), |app| pick_folder(app)),
        SkiaEditor::new()
            .fill_x()
            .vertical_options(LayoutOptions::Center)
            .padding((12, 7))
            .font_size(14)
            .text_color(TEXT)
            .placeholder_text(tr("Folder address"))
            .placeholder_color(MUTED)
            .background_color(FIELD)
            .corner_radius(6)
            .stroke_color(LINE)
            .stroke_width(1)
            .cursor_color(ACCENT)
            .accessibility_label(tr("Folder address"))
            .assign(&mut app.browser.address)
            .on_focus_changed(|me, app: &mut App, cx, on| {
                // A click after the text, or Tab: all of it, ready to type over or copy. A click
                // inside it keeps its place.
                if on {
                    if me.cursor_position() >= me.p.text.chars().count() {
                        me.select_all();
                    }
                } else {
                    address_text(app, cx);
                    app.browser.address_left = true;
                    cx.postpone_before_draw(|app: &mut App, _cx| app.browser.address_left = false);
                }
            })
            .on_text_submitted(|_me, app: &mut App, cx, text| {
                let text = text.to_string();
                go_to(app, cx, &text)
            }),
        gap(),
        tool(Shape::Sort, tr("Sort"), |_| true, |app, cx| {
            let at = app.browser.sort_button;
            menu(app, cx, at.into(), sort_menu)
        })
        .assign(&mut app.browser.sort_button),
        tool(Shape::Columns, tr("Choose columns"), |_| true, |app, cx| {
            let at = app.browser.columns_button;
            menu(app, cx, at.into(), columns_menu)
        })
        .assign(&mut app.browser.columns_button)
        .observe(|me, app: &App| me.set_is_visible(app.settings.browsing.view == View::Details)),
        // From most facts to the biggest picture.
        SkiaShape::new().corner_radius(6).background_color(CHIP).padding(2).vertical_options(LayoutOptions::Center).children(
            SkiaRow::new().spacing(2).accessibility_role(Aria::RADIO_GROUP).accessibility_label(tr("View")).children((
                view_button(Shape::Rows, tr("Details"), View::Details),
                view_button(Shape::Tiles, tr("Thumbnails with details"), View::Tiles),
                view_button(Shape::Grid, tr("Big thumbnails"), View::Big),
            )),
        ),
        gap(),
        tool(Shape::Gear, tr("Settings…"), |_| true, |_, _| post(Event::Settings)),
    ))
}

/// A line between two groups of the toolbar.
fn gap() -> Build<SkiaLayout> {
    SkiaLayer::new().width_request(1).height_request(20).margin((4, 0)).vertical_options(LayoutOptions::Center).background_color(LINE)
}

fn view_button(shape: Shape, label: &'static str, view: View) -> Build<SkiaShape> {
    radio_button(
        shape,
        label,
        move |app| app.settings.browsing.view == view,
        move |app, cx| {
            app.settings.browsing.view = view;
            app.settings.save();
            show_files(app, cx);
        },
    )
}

/// One of a few icons side by side, blue while it is the one in use.
fn radio_button(shape: Shape, label: &'static str, chosen: impl Fn(&App) -> bool + Copy + 'static, choose: impl Fn(&mut App, &mut Cx) + 'static) -> Build<SkiaShape> {
    let look = move |me: &mut Mut<'_, SkiaShape>, app: &App, hover: bool| {
        let on = chosen(app);
        me.set_background_color(match (on, hover) {
            (true, false) => app::CHOSEN,
            (true, true) => app::CHOSEN_HOVER,
            (false, true) => CHIP_HOVER,
            _ => CLEAR,
        });
        me.set_accessibility_is_pressed(Some(on));
    };
    let hovered = Rc::new(Cell::new(false));
    let over = hovered.clone();
    SkiaShape::new()
        .width_request(32)
        .height_request(28)
        .corner_radius(5)
        .accessibility_role(Aria::RADIO)
        .accessibility_label(label)
        .tooltip(label)
        .observe(move |me, app: &App| look(me, app, hovered.get()))
        .on_hovered(move |me, app: &mut App, _cx, on| {
            over.set(on);
            look(me, app, on)
        })
        .on_tapped(move |_me, app: &mut App, cx| {
            if !chosen(app) {
                choose(app, cx);
            }
        })
        .children(glyph(shape, 18.0, TEXT).center())
}

/// What is wrong, or that there is nothing here, in the middle of the files.
fn empty_note() -> Build<SkiaLabel> {
    SkiaLabel::new("")
        .font_size(14)
        .text_color(MUTED)
        .center()
        .margin(24)
        .horizontal_text_alignment(TextAlignment::Center)
        .accessibility_live(Aria::LIVE_POLITE)
        .observe(|me, app: &App| {
            let b = &app.browser;
            me.set_is_visible(b.order.is_empty());
            me.set_text(if b.reading { "" } else { tr("No videos, audio files or images in this folder") });
        })
}

/// How many files, what went wrong, and the keys.
fn status() -> Build<SkiaLayout> {
    // Room for the size grip in the corner.
    SkiaRow::new().row(2).fill().margin((0, 0, 14, 0)).spacing(16).children((
        SkiaLabel::new("")
            .font_size(12)
            .text_color(MUTED)
            .max_lines(1)
            .fill_x()
            .vertical_options(LayoutOptions::Center)
            .accessibility_live(Aria::LIVE_POLITE)
            .observe(|me, app: &App| {
                let b = &app.browser;
                me.set_text_color(if b.error.is_empty() { MUTED } else { app::ERROR });
                me.set_text(if !b.error.is_empty() {
                    b.error.clone()
                } else {
                    let count = |k: Kind| b.files.iter().filter(|f| !f.gone && f.found.kind == k).count().to_string();
                    let counts = [("videos", &*count(Kind::Video)), ("audio", &*count(Kind::Sound)), ("images", &*count(Kind::Image)), ("folders", &*count(Kind::Folder))];
                    trf("Videos: {videos}  ·  Audio: {audio}  ·  Images: {images}  ·  Folders: {folders}", &counts)
                });
            }),
        SkiaLabel::new("")
            .observe(|me, app: &App| me.set_text(key_hints(app)))
            .font_size(12)
            .text_color(MUTED)
            .max_lines(1)
            .font_family_fallback("Arrows")
            .system_font_fallback(true)
            .vertical_options(LayoutOptions::Center),
    ))
}

/// The keys that do something now.
fn key_hints(app: &App) -> String {
    let b = &app.browser;
    let mut hints = Vec::new();
    if !b.order.is_empty() {
        hints.push(tr("↑ ↓ next file"));
    }
    if b.previewed().is_some_and(|f| f.found.kind.plays()) {
        hints.extend([tr("Space play / pause"), tr("Shift ← → 5 seconds")]);
    }
    match b.chosen().map(|f| f.found.kind) {
        Some(Kind::Video) => hints.push(tr("Enter trim")),
        Some(Kind::Folder | Kind::Drive) => hints.push(tr("Enter open")),
        _ => {}
    }
    hints.join("  ·  ")
}

// ---------------------------------------------------------------- the files' views

/// The files area made again: another view, other columns, another language.
fn show_files(app: &mut App, cx: &mut Cx) {
    cx.clear_children(app.browser.host);
    let view = files_view(app);
    cx.add_child(app.browser.host, view);
    if let Some(row) = app.browser.selected_row() {
        cx.scroll_to_index(app.browser.scroll, row, RelativePositionType::Center, 0.0);
    }
}

fn shown_columns(app: &App) -> impl Iterator<Item = (Column, f32)> + '_ {
    app.settings.browsing.columns.iter().filter(|(.., shown)| *shown).map(|(c, width, _)| (*c, *width))
}

/// Where a column starts in a row and how wide it is, points.
fn place(app: &App, column: Column) -> (f32, f32) {
    let mut left = 0.0;
    for (c, width) in shown_columns(app) {
        if c == column {
            return (left, width);
        }
        left += width;
    }
    (left, 0.0)
}

fn files_view(app: &mut App) -> Detached {
    let bar = || {
        SkiaScrollBar::new()
            .thickness(8)
            .is_draggable(true)
            .thumb_color(Color::from_argb(90, 200, 206, 220))
    };
    let view = app.settings.browsing.view;
    if view != View::Details {
        let (least, template) = if view == View::Tiles { (TILE.0, tile as fn() -> _) } else { (BIG_MIN, big as fn() -> _) };
        return SkiaScroll::new()
            .fill()
            .padding((8, 8, 8, 8))
            .scroll_bar(bar())
            .assign(&mut app.browser.scroll)
            .content(
                SkiaMasonry::new()
                    .split(0)
                    .minimum_column_width(least)
                    .spacing(GAP)
                    .measure_items_strategy(MeasuringStrategy::MeasureFirst)
                    .accessibility_role(Aria::GRID)
                    .accessibility_label(tr("Files"))
                    .assign(&mut app.browser.list)
                    .items(|app: &App| app.browser.order.len(), template, bind),
            )
            .into();
    }
    let columns: Vec<Column> = shown_columns(app).map(|(c, _)| c).collect();
    // The rows go down in their own scroll; when the columns are wider than the window, header and
    // rows go sideways together.
    let list = SkiaScroll::new().row(1).fill().scroll_bar(bar()).assign(&mut app.browser.scroll).content(
        SkiaLayout::column()
            .fill_x()
            .spacing(0)
            .recycling_template(RecyclingTemplate::Enabled)
            .measure_items_strategy(MeasuringStrategy::MeasureFirst)
            .accessibility_role(Aria::LIST_BOX)
            .accessibility_label(tr("Files"))
            .assign(&mut app.browser.list)
            .items(|app: &App| app.browser.order.len(), {
                let columns = columns.clone();
                move || details_row(&columns)
            }, bind),
    );
    SkiaScroll::new()
        .orientation(ScrollOrientation::Horizontal)
        .fill()
        .bounces(false)
        .scroll_bar(bar())
        .content(
            SkiaGrid::new()
                .fill_y()
                .padding((4, 0, 4, 4))
                .row_spacing(0)
                .row_definitions(vec![GridLength::Absolute(ROW), GridLength::STAR])
                .column_definitions(vec![GridLength::STAR])
                .observe(|me, app: &App| {
                    let columns: f32 = shown_columns(app).map(|(_, w)| w).sum();
                    me.set_width_request((columns + 2.0 * EDGE + 8.0).max(files_width(app)));
                })
                .children((header(&columns), list)),
        )
        .into()
}

/// The files area's width, points.
fn files_width(app: &App) -> f32 {
    ((app.canvas.width - 2.0 * PADDING - SPLITTER) * (1.0 - app.settings.browsing.preview)).floor()
}

/// A row, tile or picture showing one file; made once, used again for others.
struct FileCell {
    row: Rc<Cell<usize>>,
    root: Handle<SkiaShape>,
    glyph: Handle<Glyph>,
    picture: Handle<Picture>,
    /// The label over its column, or a tile's two lines of facts.
    labels: Vec<(Fact, Handle<SkiaLabel>)>,
}

#[derive(Clone, Copy)]
enum Fact {
    Column(Column),
    Line(usize),
}

fn bind(cell: &FileCell, app: &App, row: usize, cx: &mut Cx) {
    cell.row.set(row);
    let Some(&id) = app.browser.order.get(row) else { return };
    let file = &app.browser.files[id];
    ask(app, id);
    if let Some(mut root) = cx.get_mut(cell.root) {
        root.set_accessibility_label(spoken(file));
    }
    if let Some(mut glyph) = cx.get_mut(cell.glyph) {
        let g = glyph.control_mut();
        (g.shape, g.color) = (file.found.kind.glyph(), file.found.kind.color());
        // A folder's or drive's icon is all it has to show: it fills the picture's place.
        let whole = !file.found.kind.media();
        let size = match app.settings.browsing.view {
            View::Details => None,
            View::Tiles => Some(if whole { 63.0 } else { 26.0 }),
            View::Big => Some(if whole { 100.0 } else { 40.0 }),
        };
        if let Some(size) = size {
            glyph.set_width_request(size);
            glyph.set_height_request(size);
        }
        glyph.set_is_visible(file.picture.is_none() || app.settings.browsing.view == View::Details);
        glyph.mark(Dirty::DRAW);
    }
    if let Some(mut picture) = cx.get_mut(cell.picture) {
        picture.control_mut().image = file.picture.clone();
        picture.mark(Dirty::DRAW);
    }
    for (fact, label) in &cell.labels {
        if let Some(mut label) = cx.get_mut(*label) {
            label.set_text(match fact {
                Fact::Column(column) => cell_text(file, *column),
                Fact::Line(line) => facts(file, *line),
            });
        }
    }
}

/// The mouse moved this far with the button down: a drag, points.
const DRAG_AFTER: f32 = 6.0;

/// The file (or folder) in `row` goes with the mouse, to be dropped in another app. What is chosen
/// and what plays stay as they are.
fn drag_out(app: &mut App, cx: &mut Cx, row: usize) {
    let Some(found) = app.browser.at(row).map(|f| &f.found).filter(|f| f.kind != Kind::Drive) else { return };
    let path = found.path.clone();
    // Not a double click's first half any more.
    app.browser.last_tap = None;
    #[cfg(test)]
    app.browser.dragged.push(path.clone());
    // After this gesture: the system takes the mouse over.
    if !cfg!(test) {
        cx.postpone_before_draw(move |_app: &mut App, _cx| platform::drag_file(path));
    }
}

/// What every file's cell does: lit under the mouse, blue while chosen; a click plays, a double
/// click opens, a drag takes it to another app, the right button has the rest.
fn file_shape(row: &Rc<Cell<usize>>) -> Build<SkiaShape> {
    let look = |me: &mut Mut<'_, SkiaShape>, app: &App, row: usize, hover: bool| {
        let on = app.browser.selected.is_some() && app.browser.order.get(row).copied() == app.browser.selected;
        me.set_background_color(match (on, hover) {
            (true, false) => PICKED,
            (true, true) => PICKED_HOVER,
            (false, true) => HOVER,
            _ => CLEAR,
        });
        me.set_accessibility_is_pressed(Some(on));
    };
    let hovered = Rc::new(Cell::new(false));
    let (over, r1, r2, r3, r4, r5, r6) = (hovered.clone(), row.clone(), row.clone(), row.clone(), row.clone(), row.clone(), row.clone());
    let dragging = Cell::new(false);
    SkiaShape::new()
        .fill_x()
        .corner_radius(5)
        .background_color(CLEAR)
        .accessibility_role(Aria::OPTION)
        .observe(move |me, app: &App| look(me, app, r1.get(), hovered.get()))
        .on_hovered(move |me, app: &mut App, _cx, on| {
            over.set(on);
            look(me, app, r2.get(), on)
        })
        .on_tapped(move |_me, app: &mut App, cx| tapped(app, cx, r3.get()))
        // The mouse drags the file out, into any other app; a finger scrolls.
        .consume_gestures(move |me, app: &mut App, cx, g| match g.kind {
            GestureKind::Down => {
                dragging.set(false);
                false
            }
            GestureKind::Panning if g.button == MouseButton::Left && !g.touch => {
                let far = DRAG_AFTER * me.base().scale.max(0.1);
                if !dragging.get() && g.total.x.abs().max(g.total.y.abs()) > far {
                    dragging.set(true);
                    drag_out(app, cx, r6.get());
                }
                true
            }
            _ => false,
        })
        .on_context_menu(move |_me, app: &mut App, cx, at| {
            let row = r4.get();
            if app.browser.selected_row() != Some(row) {
                choose(app, cx, row, false);
            }
            menu(app, cx, at.location.into(), file_menu);
            true
        })
        // With the keyboard on the file (Tab), Enter opens and Space plays, as without.
        .on_key_down(move |_me, app: &mut App, cx, e| match e.key {
            "Enter" | "NumpadEnter" => {
                activate(app, cx, r5.get());
                true
            }
            "Space" => {
                toggle_play(app, cx);
                true
            }
            _ => false,
        })
}

fn text(size: f32, color: Color) -> Build<SkiaLabel> {
    SkiaLabel::new("").font_size(size).text_color(color).max_lines(1).line_break_mode(LineBreakMode::TailTruncation)
}

fn details_row(columns: &[Column]) -> (Build<SkiaShape>, FileCell) {
    let row = Rc::new(Cell::new(0));
    let (mut root, mut mark) = (Handle::default(), Handle::default());
    let mut labels = Vec::new();
    let mut cells: Vec<Detached> = vec![
        glyph(Shape::Film, 22.0, VIDEO)
            .assign(&mut mark)
            .vertical_options(LayoutOptions::Center)
            .observe(|me, app: &App| me.set_margin((EDGE + place(app, Column::Name).0, 0.0, 0.0, 0.0)))
            .into(),
    ];
    for &column in columns {
        let mut label = Handle::default();
        cells.push(
            text(13.0, if column == Column::Name { TEXT } else { MUTED })
                .vertical_options(LayoutOptions::Center)
                .horizontal_text_alignment(if at_right(column) { TextAlignment::End } else { TextAlignment::Start })
                .assign(&mut label)
                .observe(move |me, app: &App| {
                    let (left, width) = place(app, column);
                    let icon = if column == Column::Name { ICON } else { 0.0 };
                    me.set_margin((EDGE + left + icon, 0.0, 0.0, 0.0));
                    me.set_width_request((width - icon - 14.0).max(1.0));
                })
                .into(),
        );
        labels.push((Fact::Column(column), label));
    }
    let shape = file_shape(&row).height_request(ROW).assign(&mut root).children(SkiaLayer::new().fill().children(cells));
    (
        shape,
        FileCell {
            row,
            root,
            glyph: mark,
            picture: Handle::default(),
            labels,
        },
    )
}

/// The file's picture on black, its icon while it has none.
fn picture(mark: &mut Handle<Glyph>, image: &mut Handle<Picture>, icon: f32) -> Build<SkiaShape> {
    SkiaShape::new()
        .corner_radius(5)
        .background_color(FIELD)
        .is_clipped_to_bounds(true)
        .children((Build::new(Picture::default()).fill_x().assign(image), glyph(Shape::Film, icon, VIDEO).center().assign(mark)))
}

fn tile() -> (Build<SkiaShape>, FileCell) {
    let row = Rc::new(Cell::new(0));
    let (mut root, mut mark, mut image) = (Handle::default(), Handle::default(), Handle::default());
    let (mut name, mut first, mut second) = (Handle::default(), Handle::default(), Handle::default());
    let shape = file_shape(&row).height_request(TILE.1).padding(6).assign(&mut root).children(
        SkiaRow::new().fill().spacing(10).children((
            picture(&mut mark, &mut image, 26.0).width_request(112).height_request(63).vertical_options(LayoutOptions::Center),
            SkiaStack::new().fill_x().spacing(3).vertical_options(LayoutOptions::Center).children((
                text(13.0, TEXT).fill_x().assign(&mut name),
                text(12.0, MUTED).fill_x().assign(&mut first),
                text(12.0, MUTED).fill_x().assign(&mut second),
            )),
        )),
    );
    let labels = vec![(Fact::Column(Column::Name), name), (Fact::Line(0), first), (Fact::Line(1), second)];
    (
        shape,
        FileCell {
            row,
            root,
            glyph: mark,
            picture: image,
            labels,
        },
    )
}

fn big() -> (Build<SkiaShape>, FileCell) {
    let row = Rc::new(Cell::new(0));
    let (mut root, mut mark, mut image, mut name) = (Handle::default(), Handle::default(), Handle::default(), Handle::default());
    let shape = file_shape(&row).padding(6).assign(&mut root).children(SkiaStack::new().fill_x().spacing(6).children((
        picture(&mut mark, &mut image, 40.0).fill_x(),
        text(13.0, TEXT).fill_x().horizontal_text_alignment(TextAlignment::Center).assign(&mut name),
    )));
    (
        shape,
        FileCell {
            row,
            root,
            glyph: mark,
            picture: image,
            labels: vec![(Fact::Column(Column::Name), name)],
        },
    )
}

// ---------------------------------------------------------------- the columns

/// The columns' names: a click sorts, a drag moves the column, its right edge makes it wider or
/// narrower, the right button chooses which ones show.
fn header(columns: &[Column]) -> Build<SkiaLayout> {
    let mut cells: Vec<Detached> = columns.iter().map(|c| header_cell(*c).into()).collect();
    cells.extend(columns.iter().map(|&column| {
        Build::new(Edge::new(Dragged::Column(column)))
            .width_request(10)
            .fill_y()
            .observe(move |me, app: &App| {
                let (left, width) = place(app, column);
                me.set_margin((EDGE + left + width - 11.0, 0.0, 0.0, 0.0));
            })
            .into()
    }));
    SkiaLayer::new()
        .fill()
        .accessibility_role(Aria::TOOLBAR)
        .accessibility_label(tr("Columns"))
        .on_context_menu(|_me, app: &mut App, cx, at| {
            menu(app, cx, at.location.into(), columns_menu);
            true
        })
        .children(cells)
}

fn header_cell(column: Column) -> Build<SkiaShape> {
    let title = column_title(column);
    SkiaShape::new()
        .corner_radius(5)
        .background_color(CLEAR)
        .height_request(ROW - 4.0)
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::BUTTON)
        .observe(move |me, app: &App| {
            let (left, width) = place(app, column);
            me.set_margin((left + if column == Column::Name { 0.0 } else { EDGE - 6.0 }, 0.0, 0.0, 0.0));
            me.set_width_request((width - 6.0 + if column == Column::Name { EDGE - 2.0 } else { 0.0 }).max(1.0));
            // The one being moved follows the mouse over the others.
            let moved = app.browser.moving.filter(|(c, ..)| *c == column);
            me.set_translation_x(moved.map_or(0.0, |(_, _, at)| at - left));
            me.set_z_index(if moved.is_some() { 1 } else { 0 });
            if moved.is_some() {
                me.set_background_color(LINE);
            }
            let (sort, descending) = sorted(app);
            me.set_accessibility_label(if sort != column {
                title.to_string()
            } else if descending {
                format!("{title}, {}", tr("Descending"))
            } else {
                format!("{title}, {}", tr("Ascending"))
            });
        })
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP } else { CLEAR }))
        .on_tapped(move |_me, app: &mut App, cx| {
            if cx.gesture().is_none_or(|g| g.button == MouseButton::Left) {
                sort_by(app, cx, column)
            }
        })
        .consume_gestures(move |me, app: &mut App, _cx, g| {
            let scale = me.base().scale.max(0.1);
            match g.kind {
                GestureKind::Panning if g.button == MouseButton::Left && (app.browser.moving.is_some() || g.total.x.abs() > 6.0 * scale) => {
                    let start = app.browser.moving.map_or_else(|| place(app, column).0, |(_, start, _)| start);
                    app.browser.moving = Some((column, start, start + g.total.x / scale));
                    move_column(app, column);
                    true
                }
                GestureKind::Up if app.browser.moving.take().is_some() => {
                    me.set_background_color(CLEAR);
                    app.settings.save();
                    true
                }
                _ => false,
            }
        })
        .children(
            SkiaRow::new().fill_x().spacing(4).padding((6, 0, 2, 0)).vertical_options(LayoutOptions::Center).children((
                text(12.0, MUTED)
                    .fill_x()
                    .vertical_options(LayoutOptions::Center)
                    .horizontal_text_alignment(if at_right(column) { TextAlignment::End } else { TextAlignment::Start })
                    .observe(move |me, app: &App| {
                        me.set_text(title);
                        me.set_text_color(if sorted(app).0 == column { TEXT } else { MUTED });
                    }),
                glyph(Shape::Less, 10.0, ACCENT).vertical_options(LayoutOptions::Center).observe(move |me, app: &App| {
                    let (sort, descending) = sorted(app);
                    me.set_is_visible(sort == column);
                    let shape = if descending { Shape::More } else { Shape::Less };
                    if me.shape != shape {
                        me.control_mut().shape = shape;
                        me.mark(Dirty::DRAW);
                    }
                }),
            )),
        )
}

/// The column under the mouse takes the place its middle is over.
fn move_column(app: &mut App, column: Column) {
    let Some((_, _, at)) = app.browser.moving else { return };
    let (_, width) = place(app, column);
    let middle = at + width / 2.0;
    let mut left = 0.0;
    let mut before = None;
    for (c, w) in shown_columns(app).filter(|(c, _)| *c != column) {
        if middle < left + w / 2.0 {
            before = Some(c);
            break;
        }
        left += w;
    }
    let columns = &mut app.settings.browsing.columns;
    let Some(from) = columns.iter().position(|(c, ..)| *c == column) else { return };
    let moved = columns.remove(from);
    let to = match before {
        Some(next) => columns.iter().position(|(c, ..)| *c == next).unwrap_or(columns.len()),
        // After the last one that shows.
        None => columns.iter().rposition(|(.., shown)| *shown).map_or(0, |i| i + 1),
    };
    columns.insert(to, moved);
}

fn toggle_column(app: &mut App, cx: &mut Cx, column: Column) {
    if let Some(c) = app.settings.browsing.columns.iter_mut().find(|(c, ..)| *c == column) {
        c.2 = !c.2;
    }
    app.settings.save();
    show_files(app, cx);
}

// ---------------------------------------------------------------- the menus

fn menu(app: &mut App, cx: &mut Cx, at: PopupAnchor, lines: fn(&App) -> Vec<Detached>) {
    if let Some(popup) = app.browser.popup.take() {
        cx.close_popup_window(popup);
    }
    let panel = SkiaShape::new()
        .corner_radius(8)
        .background_color(app::SURFACE)
        .stroke_color(Color::from_rgb(68, 74, 86))
        .stroke_width(1)
        .padding(4)
        .width_request(236)
        .children(SkiaStack::new().fill_x().spacing(0).accessibility_role(Aria::MENU).children(lines(app)));
    app.browser.popup = Some(cx.open_popup_window(
        panel,
        at,
        PopupWindowOptions {
            cpu: true,
            ..Default::default()
        },
    ));
}

/// A menu's line; `checked`: whether it is the one in use (a radio line) or on (a switch).
fn menu_line(title: impl Into<String>, role: &'static str, checked: Option<bool>, run: impl Fn(&mut App, &mut Cx) + 'static) -> Detached {
    let title = title.into();
    SkiaShape::new()
        .fill_x()
        .corner_radius(6)
        .background_color(CLEAR)
        .padding((8, 6))
        .accessibility_role(role)
        .accessibility_label(title.clone())
        .accessibility_is_pressed(checked)
        .on_hovered(|me, _app: &mut App, _cx, on| me.set_background_color(if on { CHIP_HOVER } else { CLEAR }))
        .on_tapped(move |_me, app: &mut App, cx| {
            if let Some(popup) = app.browser.popup.take() {
                cx.close_popup_window(popup);
            }
            run(app, cx)
        })
        .children(SkiaRow::new().fill_x().spacing(8).children((
            glyph(Shape::Check, 14.0, ACCENT)
                .vertical_options(LayoutOptions::Center)
                .opacity(if checked == Some(true) { 1.0 } else { 0.0 })
                .is_visible(checked.is_some()),
            SkiaLabel::new(title).font_size(13).text_color(TEXT).fill_x().vertical_options(LayoutOptions::Center),
        )))
        .into()
}

fn menu_gap() -> Detached {
    SkiaLayer::new().fill_x().height_request(1).margin((8, 4)).background_color(LINE).into()
}

fn sort_menu(app: &App) -> Vec<Detached> {
    let (sort, now) = sorted(app);
    let mut lines: Vec<Detached> = COLUMNS
        .iter()
        .map(|&(column, ..)| menu_line(column_title(column), Aria::MENU_ITEM_RADIO, Some(sort == column), move |app, cx| {
            if sorted(app).0 != column {
                sort_by(app, cx, column)
            }
        }))
        .collect();
    lines.push(menu_gap());
    for (title, descending) in [(tr("Ascending"), false), (tr("Descending"), true)] {
        lines.push(menu_line(title, Aria::MENU_ITEM_RADIO, Some(now == descending), move |app, cx| {
            app.settings.browsing.sort = sorted(app).0;
            app.browser.sort_picked = true;
            app.settings.browsing.descending = descending;
            app.settings.save();
            sort_again(app, cx);
        }));
    }
    lines
}

/// Every column but the name, which always shows; then all as they were at first.
fn columns_menu(app: &App) -> Vec<Detached> {
    let shown = |column| shown_columns(app).any(|(c, _)| c == column);
    let mut lines: Vec<Detached> = COLUMNS
        .iter()
        .skip(1)
        .map(|&(column, ..)| menu_line(column_title(column), Aria::MENU_ITEM_CHECKBOX, Some(shown(column)), move |app, cx| toggle_column(app, cx, column)))
        .collect();
    lines.push(menu_gap());
    lines.push(menu_line(tr("Reset columns"), Aria::MENU_ITEM, None, |app, cx| {
        app.settings.browsing.columns = crate::settings::Browsing::default().columns;
        app.settings.save();
        show_files(app, cx);
    }));
    lines
}

fn file_menu(app: &App) -> Vec<Detached> {
    let Some(file) = app.browser.chosen() else { return Vec::new() };
    let path = file.found.path.clone();
    let mut lines = Vec::new();
    let opens = match file.found.kind {
        Kind::Drive | Kind::Folder => Some(tr("Open")),
        Kind::Video => Some(tr("Trim video…")),
        Kind::Sound | Kind::Image => None,
    };
    if let Some(title) = opens {
        // The preview may have gone on to another file since the menu opened.
        let this = path.clone();
        lines.push(menu_line(title, Aria::MENU_ITEM, None, move |app, cx| {
            let row = app.browser.order.iter().position(|i| app.browser.files[*i].found.path == this);
            if let Some(row) = row {
                activate(app, cx, row);
            }
        }));
        lines.push(menu_gap());
    }
    let copied = path.clone();
    lines.push(menu_line(tr("Copy path"), Aria::MENU_ITEM, None, move |_app, cx| cx.set_clipboard(copied.display().to_string())));
    lines.push(menu_line(tr("Show in Explorer"), Aria::MENU_ITEM, None, move |_app, _cx| platform::reveal(&path)));
    lines.push(menu_gap());
    lines.extend(folder_menu(app));
    lines
}

/// Beside the files.
fn folder_menu(_app: &App) -> Vec<Detached> {
    vec![menu_line(tr("Refresh (F5)"), Aria::MENU_ITEM, None, |app, _cx| refresh(app))]
}

pub fn popup_closed(app: &mut App, id: PopupId) {
    if app.browser.popup == Some(id) {
        app.browser.popup = None;
    }
}

/// The faces were built again (a language change): the files, the address and the video show in
/// the new ones.
pub fn rebuilt(app: &mut App, cx: &mut Cx) {
    address_text(app, cx);
    if let (Some(player), Some(mut view)) = (&app.browser.preview.player, cx.get_mut(app.browser.view)) {
        view.control_mut().follow(player.slot());
    }
    // The picture and the sound's shape come again with the file.
    if let Some(file) = app.browser.previewed().filter(|f| f.found.kind.media()) {
        let found = file.found.clone();
        show(app, cx, found, false);
    }
    if let Some(row) = app.browser.selected_row() {
        cx.scroll_to_index(app.browser.scroll, row, RelativePositionType::Center, 0.0);
    }
    sync(app, cx);
}

// ---------------------------------------------------------------- the preview's face

fn preview(app: &mut App) -> Build<SkiaLayout> {
    let is = |app: &App, kind: Kind| app.browser.previewed().is_some_and(|f| f.found.kind == kind);
    let sounds = move |app: &App, look: SoundLook| is(app, Kind::Sound) && app.browser.preview.error.is_empty() && app.settings.browsing.sound == look;
    let media = |app: &App| app.browser.previewed().is_some_and(|f| f.found.kind.media());
    SkiaGrid::new()
        .fill()
        .row_spacing(8)
        .row_definitions(vec![GridLength::STAR, GridLength::Absolute(42.0), GridLength::Absolute(20.0), GridLength::Absolute(34.0)])
        .column_definitions(vec![GridLength::STAR])
        .children((
            SkiaShape::new()
                .fill()
                .corner_radius(8)
                .background_color(Color::BLACK)
                .is_clipped_to_bounds(true)
                .accessibility_role(Aria::IMG)
                .accessibility_label(tr("Preview"))
                .children((
                    Build::new(VideoView::default())
                        .fill()
                        .assign(&mut app.browser.view)
                        .on_tapped(|_me, app: &mut App, cx| toggle_play(app, cx))
                        .observe(move |me, app: &App| me.set_is_visible(is(app, Kind::Video) && app.browser.preview.error.is_empty())),
                    Build::new(Picture { whole: true, natural: true, ..Default::default() })
                        .fill()
                        .assign(&mut app.browser.photo)
                        .observe(move |me, app: &App| me.set_is_visible(is(app, Kind::Image) && app.browser.preview.error.is_empty())),
                    Build::new(Track::new(Role::Wave))
                        .fill_x()
                        .height_request(180)
                        .margin((20, 0))
                        .vertical_options(LayoutOptions::Center)
                        .assign(&mut app.browser.wave)
                        .observe(move |me, app: &App| me.set_is_visible(sounds(app, SoundLook::Wave))),
                    SkiaLayer::new()
                        .fill()
                        .on_tapped(|_me, app: &mut App, cx| toggle_play(app, cx))
                        .observe(move |me, app: &App| me.set_is_visible(sounds(app, SoundLook::Cover)))
                        .children((
                            Build::new(Picture { whole: true, ..Default::default() }).fill().margin((24, 48, 24, 24)).assign(&mut app.browser.cover),
                            // No album cover.
                            SkiaShape::new()
                                .width_request(200)
                                .height_request(200)
                                .corner_radius(14)
                                .center()
                                .background_color(Color::from_rgb(38, 33, 54))
                                .observe(|me, app: &App| me.set_is_visible(app.browser.preview.bare))
                                .children(glyph(Shape::Note, 104.0, SOUND).center()),
                        )),
                    Build::new(Bars::default())
                        .fill()
                        .margin((24, 48, 24, 24))
                        .assign(&mut app.browser.bars)
                        .on_tapped(|_me, app: &mut App, cx| toggle_play(app, cx))
                        .observe(move |me, app: &App| me.set_is_visible(sounds(app, SoundLook::Bars))),
                    SkiaShape::new()
                        .corner_radius(6)
                        .background_color(CHIP)
                        .padding(2)
                        .margin(8)
                        .horizontal_options(LayoutOptions::End)
                        .vertical_options(LayoutOptions::Start)
                        .observe(move |me, app: &App| me.set_is_visible(is(app, Kind::Sound) && app.browser.preview.error.is_empty()))
                        .children(SkiaRow::new().spacing(2).accessibility_role(Aria::RADIO_GROUP).accessibility_label(tr("Sound preview")).children((
                            look_button(Shape::Cover, tr("Album cover"), SoundLook::Cover),
                            look_button(Shape::Wave, tr("Waveform"), SoundLook::Wave),
                            look_button(Shape::Bars, tr("Visualizer"), SoundLook::Bars),
                        ))),
                    // Nothing chosen, a folder, or why it does not show.
                    SkiaStack::new()
                        .center()
                        .spacing(12)
                        .margin(24)
                        .observe(move |me, app: &App| me.set_is_visible(!media(app) || !app.browser.preview.error.is_empty()))
                        .children((
                            glyph(Shape::Folder, 72.0, FOLDER).horizontal_options(LayoutOptions::Center).observe(|me, app: &App| {
                                let file = app.browser.previewed();
                                me.set_is_visible(file.is_some());
                                let (shape, color) = file.map_or((Shape::Folder, FOLDER), |f| (f.found.kind.glyph(), f.found.kind.color()));
                                if me.shape != shape {
                                    (me.control_mut().shape, me.control_mut().color) = (shape, color);
                                    me.mark(Dirty::DRAW);
                                }
                            }),
                            SkiaLabel::new("")
                                .font_size(14)
                                .text_color(MUTED)
                                .horizontal_options(LayoutOptions::Center)
                                .horizontal_text_alignment(TextAlignment::Center)
                                .observe(|me, app: &App| {
                                    let b = &app.browser;
                                    me.set_text(match b.previewed() {
                                        _ if !b.preview.error.is_empty() => b.preview.error.clone(),
                                        Some(f) => trf("Press Enter to open {name}", &[("name", &f.found.name)]),
                                        None => tr("Choose a file").to_string(),
                                    });
                                }),
                        )),
                )),
            SkiaStack::new().row(1).fill_x().spacing(2).children((
                text(15.0, TEXT).fill_x().accessibility_live(Aria::LIVE_POLITE).observe(|me, app: &App| me.set_text(app.browser.previewed().map_or(String::new(), |f| f.found.name.clone()))),
                text(12.0, MUTED).fill_x().observe(|me, app: &App| {
                    me.set_text(app.browser.previewed().map_or(String::new(), |f| {
                        let c = |column| cell_text(f, column);
                        if f.found.kind.media() {
                            joined([c(Column::Dimensions), joined([c(Column::FrameRate), c(Column::BitRate), c(Column::Size)]), c(Column::Modified)])
                        } else {
                            type_text(&f.found)
                        }
                    }))
                }),
            )),
            Build::new(Track::new(Role::Seek)).row(2).fill().assign(&mut app.browser.seek).observe(for_sound),
            controls(app).row(3),
        ))
}

/// What the preview shows of a sound (V goes through them).
fn look_button(shape: Shape, label: &'static str, look: SoundLook) -> Build<SkiaShape> {
    radio_button(shape, label, move |app| app.settings.browsing.sound == look, move |app, cx| set_look(app, cx, look))
}

/// The switch for going on with the next file by itself, blue while on.
fn next_button() -> Build<SkiaShape> {
    let look = |me: &mut Mut<'_, SkiaShape>, app: &App, hover: bool| {
        let on = app.settings.browsing.auto_next;
        me.set_background_color(match (on, hover) {
            (true, false) => app::CHOSEN,
            (true, true) => app::CHOSEN_HOVER,
            (false, true) => CHIP_HOVER,
            (false, false) => CHIP,
        });
        me.set_accessibility_is_pressed(Some(on));
    };
    let hovered = Rc::new(Cell::new(false));
    let over = hovered.clone();
    let label = tr("Play next file automatically (N)");
    SkiaShape::new()
        .width_request(32)
        .height_request(32)
        .corner_radius(6)
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::CHECKBOX)
        .accessibility_label(label)
        .tooltip(label)
        .observe(move |me, app: &App| look(me, app, hovered.get()))
        .on_hovered(move |me, app: &mut App, _cx, on| {
            over.set(on);
            look(me, app, on)
        })
        .on_tapped(|_me, app: &mut App, _cx| toggle_next(app))
        .children(glyph(Shape::Next, 18.0, TEXT).center())
}

/// A picture has nothing to play.
fn for_sound<T: Control>(me: &mut Mut<'_, T>, app: &App) {
    me.set_is_visible(app.browser.previewed().is_none_or(|f| f.found.kind != Kind::Image));
}

/// Play, going on, and the time, the volume; then what to do with the file, the main thing last.
fn controls(app: &mut App) -> Build<SkiaLayout> {
    let ready = |app: &App| app.browser.preview.player.is_some();
    SkiaRow::new().fill().spacing(8).children((
        tool_button(tr("Play or pause (Space)"), ready, toggle_play)
            .observe(|me, app: &App| me.set_accessibility_label(if app.browser.playing() { tr("Pause") } else { tr("Play") }))
            .observe(for_sound)
            .children((
                glyph(Shape::Play, 18.0, TEXT).center().observe(|me, app: &App| me.set_is_visible(!app.browser.playing())),
                glyph(Shape::Pause, 18.0, TEXT).center().observe(|me, app: &App| me.set_is_visible(app.browser.playing())),
            )),
        next_button().observe(for_sound),
        text(13.0, TEXT).vertical_options(LayoutOptions::Center).fill_x().observe(|me, app: &App| {
            let p = &app.browser.preview;
            me.set_text(p.info.map_or(String::new(), |i| format!("{} / {}", length_text(p.position), length_text(i.duration))));
        }),
        tool_button(tr("Sound on or off (M)"), |_| true, mute).observe(for_sound).children((
            glyph(Shape::Loud, 18.0, TEXT).center().observe(|me, app: &App| me.set_is_visible(volume(app) > 0.0)),
            glyph(Shape::Mute, 18.0, TEXT).center().observe(|me, app: &App| me.set_is_visible(volume(app) <= 0.0)),
        )),
        Build::new(Track::new(Role::Volume)).width_request(84).height_request(20).vertical_options(LayoutOptions::Center).assign(&mut app.browser.level).observe(|me, app: &App| {
            for_sound(me, app);
            // A narrow preview keeps its room for the time; the sound button stays.
            if (app.canvas.width - 2.0 * PADDING - SPLITTER) * app.settings.browsing.preview < 360.0 {
                me.set_is_visible(false);
            }
        }),
        tool(Shape::Reveal, tr("Show in Explorer"), |_| true, |app, _| {
            if let Some(f) = app.browser.previewed() {
                platform::reveal(&f.found.path);
            }
        })
        .margin((4, 0, 0, 0))
        .observe(|me, app: &App| me.set_is_visible(app.browser.previewed().is_some())),
        app::yellow_button(tr("Trim"), tr("Open the video in the trim window (Enter)"), |app, cx| {
            if let Some(f) = app.browser.previewed() {
                let path = f.found.path.clone();
                trim(app, cx, &path);
            }
        })
        .observe(|me, app: &App| me.set_is_visible(app.browser.previewed().is_some_and(|f| f.found.kind == Kind::Video))),
    ))
}

// ---------------------------------------------------------------- the drawn parts

/// The icons, as outlines in a box of 24.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Shape {
    #[default]
    Film,
    Note,
    Image,
    Folder,
    /// Its front, over the back in a darker shade.
    FolderFront,
    Drive,
    Reveal,
    Back,
    Forward,
    Up,
    Refresh,
    Home,
    Sort,
    Columns,
    Rows,
    Tiles,
    Grid,
    Less,
    More,
    Check,
    Play,
    Pause,
    Next,
    Loud,
    Gear,
    Mute,
    Cover,
    Wave,
    Bars,
}

impl Shape {
    /// The outline, and whether it is filled.
    fn path(self) -> (&'static str, bool) {
        match self {
            Shape::Film => ("M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM10 9l5 3-5 3z", false),
            Shape::Note => ("M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0a2.5 2.5 0 0 1 5 0zM19 16a2.5 2.5 0 1 1-5 0a2.5 2.5 0 0 1 5 0z", false),
            Shape::Image => ("M5 5h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM3.5 17l5-5 4 4 3-3 5 4.5M17 9.2a1.2 1.2 0 1 1-2.4 0a1.2 1.2 0 0 1 2.4 0z", false),
            Shape::Folder => ("M1.5 6.2a2.2 2.2 0 0 1 2.2-2.2h5.1a2 2 0 0 1 1.5.7l1.6 1.9h8.4a2.2 2.2 0 0 1 2.2 2.2v9.5a2.2 2.2 0 0 1-2.2 2.2H3.7a2.2 2.2 0 0 1-2.2-2.2z", true),
            Shape::FolderFront => ("M1.5 10.6a1.6 1.6 0 0 1 1.6-1.6h17.8a1.6 1.6 0 0 1 1.6 1.6v7.7a2.2 2.2 0 0 1-2.2 2.2H3.7a2.2 2.2 0 0 1-2.2-2.2z", true),
            Shape::Drive => ("M5 6h14l2 7v4a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17v-4zM3 13h18M17 16h.5", false),
            Shape::Reveal => ("M10 19H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h4.2l2 2.4H19a2 2 0 0 1 2 2v1.6M13 20l7-7M15 13h5v5", false),
            Shape::Back => ("M19 12H5M11 6l-6 6 6 6", false),
            Shape::Forward => ("M5 12h14M13 6l6 6-6 6", false),
            Shape::Up => ("M12 19V5M6 11l6-6 6 6", false),
            Shape::Refresh => ("M20 12a8 8 0 1 1-2.35-5.65L20 8.7M20 4v4.7h-4.7", false),
            Shape::Home => ("M4 11l8-7 8 7M6 9.5V20h12V9.5M10 20v-5.5h4V20", false),
            Shape::Sort => ("M7 5v14M3.5 15.5L7 19l3.5-3.5M13 6h8M13 12h6M13 18h4", false),
            Shape::Columns => ("M4 5h16v14H4zM9.5 5v14M15 5v14", false),
            Shape::Rows => ("M4 6h16M4 12h16M4 18h16", false),
            Shape::Tiles => ("M4 5h6v6H4zM4 14h6v5H4zM14 7h6M14 10h4M14 15h6M14 18h4", false),
            Shape::Grid => ("M4 4h7v7H4zM13.5 4h7v7h-7zM4 13.5h7v7H4zM13.5 13.5h7v7h-7z", false),
            Shape::Less => ("M5 15l7-7 7 7", false),
            Shape::More => ("M5 9l7 7 7-7", false),
            Shape::Check => ("M5 12.5l4.5 4.5L19 7.5", false),
            Shape::Play => ("M7 4.5v15a1 1 0 0 0 1.5.86l12.5-7.5a1 1 0 0 0 0-1.72L8.5 3.64A1 1 0 0 0 7 4.5z", true),
            Shape::Pause => ("M6 5h4v14H6zM14 5h4v14h-4z", true),
            Shape::Next => ("M4 6h15M4 12h7M4 18h7M15 11.5l5.5 3.5-5.5 3.5z", false),
            Shape::Loud => ("M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM15.5 9a4.2 4.2 0 0 1 0 6M18 6.5a7.8 7.8 0 0 1 0 11", false),
            Shape::Cover => ("M5.5 4h13A1.5 1.5 0 0 1 20 5.5v13a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 18.5v-13A1.5 1.5 0 0 1 5.5 4zM16.5 12a4.5 4.5 0 1 1-9 0a4.5 4.5 0 0 1 9 0zM12.4 12a.4.4 0 1 1-.8 0a.4.4 0 0 1 .8 0z", false),
            Shape::Wave => ("M4 10.5v3M8 7v10M12 4v16M16 8.5v7M20 10.5v3", false),
            Shape::Bars => ("M4 20v-6M8 20V8M12 20v-9M16 20V4M20 20v-8", false),
            Shape::Gear => ("M10.3 3h3.4l.5 2.6 1.6.9 2.5-.9 1.7 2.9-2 1.8v1.9l2 1.8-1.7 2.9-2.5-.9-1.6.9-.5 2.6h-3.4l-.5-2.6-1.6-.9-2.5.9L4 14l2-1.8v-1.9L4 8.5l1.7-2.9 2.5.9 1.6-.9zM15 11.2a3 3 0 1 1-6 0a3 3 0 0 1 6 0z", false),
            Shape::Mute => ("M4 9.5v5h3.5L12 18.5v-13L7.5 9.5zM16 9.5l5 5M21 9.5l-5 5", false),
        }
    }
}

thread_local! {
    /// Each icon's outline, read once.
    static PATHS: RefCell<Vec<(Shape, skia::Path)>> = const { RefCell::new(Vec::new()) };
}

#[derive(Default)]
pub struct Glyph {
    shape: Shape,
    color: Color,
}

fn glyph(shape: Shape, size: f32, color: Color) -> Build<Glyph> {
    Build::new(Glyph { shape, color }).width_request(size).height_request(size)
}

impl Control for Glyph {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx) {
        if self.shape == Shape::Folder {
            let part = |c: u8| (c as f32 * 0.76) as u8;
            let back = Color::from_rgb(part(self.color.r()), part(self.color.g()), part(self.color.b()));
            draw_shape(cx, Shape::Folder, back);
            return draw_shape(cx, Shape::FolderFront, self.color);
        }
        draw_shape(cx, self.shape, self.color);
    }
}

fn draw_shape(cx: &mut PaintCx, shape: Shape, color: Color) {
    let (text, filled) = shape.path();
    let path = PATHS.with_borrow_mut(|paths| match paths.iter().find(|(s, _)| *s == shape) {
        Some((_, path)) => path.clone(),
        None => {
            let path = skia::utils::parse_path::from_svg(text).unwrap_or_default();
            paths.push((shape, path.clone()));
            path
        }
    });
    let r = cx.rect;
    let k = r.width().min(r.height()) / 24.0;
    let mut paint = skia::Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(color);
    if !filled {
        paint.set_style(skia::PaintStyle::Stroke);
        // The same weight at every size.
        paint.set_stroke_width((1.6 * cx.scale / k).clamp(1.2, 3.2));
        paint.set_stroke_cap(skia::PaintCap::Round);
        paint.set_stroke_join(skia::PaintJoin::Round);
    }
    cx.canvas.save();
    cx.canvas.translate((r.center_x() - 12.0 * k, r.center_y() - 12.0 * k));
    cx.canvas.scale((k, k));
    cx.canvas.draw_path(&path, &paint);
    cx.canvas.restore();
}

/// A file's picture, whole, in a box of 16:9 unless its height is given.
#[derive(Default)]
pub struct Picture {
    image: Option<skia::Image>,
    /// Takes all the room it gets instead.
    whole: bool,
    /// One smaller than what was asked for shows no bigger than it is.
    natural: bool,
}

impl Control for Picture {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        if self.whole {
            return Size::new(width, height);
        }
        let own = (width * 9.0 / 16.0).round();
        Size::new(width, if height.is_finite() { height.min(own) } else { own })
    }

    fn paint(&self, cx: &mut PaintCx) {
        let Some(image) = &self.image else { return };
        let r = cx.rect;
        let mut k = (r.width() / image.width() as f32).min(r.height() / image.height() as f32);
        let longest = image.width().max(image.height());
        if self.natural && longest != PICTURE && longest != PHOTO {
            k = k.min(1.0);
        }
        let (w, h) = (image.width() as f32 * k, image.height() as f32 * k);
        let dst = skia::Rect::from_xywh(r.center_x() - w / 2.0, r.center_y() - h / 2.0, w, h);
        if !image.is_opaque() {
            // Dark and light drawings both stand out on it.
            cx.canvas.draw_rect(dst, skia::Paint::default().set_color(skia::Color::from_rgb(132, 137, 148)));
        }
        let sampling = skia::SamplingOptions::new(skia::FilterMode::Linear, skia::MipmapMode::Linear);
        cx.canvas.draw_image_rect_with_sampling_options(image, None, dst, sampling, &skia::Paint::default());
    }
}

/// The visualizer: a bar per band of the sound with a cap that lingers at its top, over their own
/// reflection.
pub struct Bars {
    levels: [f32; BARS],
    /// Where each cap is, and how fast it falls.
    caps: [(f32, f32); BARS],
    at: f64,
    /// Its frame loop runs.
    moving: bool,
}

impl Default for Bars {
    fn default() -> Self {
        Self {
            levels: [0.0; BARS],
            caps: [(0.0, 0.0); BARS],
            at: 0.0,
            moving: false,
        }
    }
}

impl Bars {
    /// Up at once, down slowly, by the time since the last frame.
    fn step(&mut self, loud: &[f32; BARS], now: f64) {
        let dt = ((now - self.at) / 1000.0).clamp(0.0, 0.05) as f32;
        self.at = now;
        for ((level, (cap, speed)), loud) in self.levels.iter_mut().zip(&mut self.caps).zip(loud) {
            *level = if loud > level { *level + (loud - *level) * (1.0 - (-dt * 45.0).exp()) } else { (*level - 1.5 * dt).max(*loud) };
            // Below zero: it waits before it falls.
            *speed += 2.4 * dt;
            *cap = (*cap - speed.max(0.0) * dt).max(0.0);
            if *level >= *cap {
                (*cap, *speed) = (*level, -0.6);
            }
        }
    }
}

impl Control for Bars {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn paint(&self, cx: &mut PaintCx) {
        let (r, s) = (cx.rect, cx.scale);
        // Never taller than looks like a row of bars in a tall preview.
        let height = r.height().min(r.width() * 0.8);
        let top = r.center_y() - height / 2.0;
        let floor = top + height * 0.76;
        let full = floor - top;
        let step = r.width() / BARS as f32;
        let wide = (step * 0.68).max(s);
        let colors = |alpha: f32| {
            [SOUND, Color::from_rgb(240, 132, 190), ACCENT].map(|c| {
                let mut c = skia::Color4f::from(c);
                c.a = alpha;
                c
            })
        };
        let shade = |from: f32, to: f32, colors: &[skia::Color4f]| {
            use skia::gradient::{Colors, Gradient, Interpolation, shaders};
            shaders::linear_gradient(
                ((r.left, from), (r.left, to)),
                &Gradient::new(Colors::new_evenly_spaced(colors, skia::TileMode::Clamp, None), Interpolation::default()),
                None,
            )
        };
        let mut bar = skia::Paint::default();
        bar.set_anti_alias(true);
        let mut mirror = bar.clone();
        let mut cap = bar.clone();
        bar.set_shader(shade(floor, top, &colors(1.0)));
        let faded = {
            let mut c = colors(0.28);
            c[1].a = 0.06;
            c[2].a = 0.0;
            c
        };
        mirror.set_shader(shade(floor, floor + height * 0.24, &faded));
        cap.set_color(Color::from_argb(220, 255, 255, 255));
        for (i, (level, (at, _))) in self.levels.iter().zip(&self.caps).enumerate() {
            let x = r.left + i as f32 * step + (step - wide) / 2.0;
            let tall = (level * full).max(2.0 * s);
            let radius = (wide / 2.0).min(3.0 * s);
            cx.canvas.draw_round_rect(skia::Rect::new(x, floor - tall, x + wide, floor), radius, radius, &bar);
            cx.canvas.draw_rect(skia::Rect::new(x, floor + 2.0 * s, x + wide, floor + 2.0 * s + tall * 0.3), &mirror);
            if *at > 0.01 {
                let y = floor - at * full - 4.0 * s;
                cx.canvas.draw_rect(skia::Rect::new(x, y, x + wide, y + 2.0 * s), &cap);
            }
        }
    }
}

/// What an edge changes when it is dragged.
#[derive(Clone, Copy, PartialEq)]
enum Dragged {
    Column(Column),
    Preview,
}

/// An edge to drag: a column's right one, or the one between the files and the preview.
pub struct Edge {
    what: Dragged,
    lit: bool,
    down: bool,
}

impl Edge {
    fn new(what: Dragged) -> Self {
        Self { what, lit: false, down: false }
    }
}

impl Control for Edge {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn receives_hover(&self) -> bool {
        true
    }

    fn cursor(&self, _local: skia::Point) -> Option<Cursor> {
        Some(Cursor::ResizeLeftRight)
    }

    fn paint(&self, cx: &mut PaintCx) {
        let (r, s) = (cx.rect, cx.scale);
        let lit = self.lit || self.down;
        let mut paint = skia::Paint::default();
        paint.set_color(if lit { ACCENT } else { LINE });
        let half = if lit { s } else { s / 2.0 };
        let inset = match self.what {
            Dragged::Column(_) => 7.0 * s,
            Dragged::Preview if lit => 0.0,
            // A short grip in the middle of the empty strip.
            Dragged::Preview => (r.height() / 2.0 - 16.0 * s).max(0.0),
        };
        cx.canvas.draw_rect(skia::Rect::new(r.center_x() - half, r.top + inset, r.center_x() + half, r.bottom - inset), &paint);
    }

    fn on_gesture(&mut self, cx: &mut GestureCx, g: &Gesture) -> Handled {
        let what = self.what;
        let dx = g.total.x / cx.base().scale.max(0.1);
        match g.kind {
            GestureKind::PointerEnter | GestureKind::PointerExit => {
                self.lit = g.kind == GestureKind::PointerEnter;
                cx.invalidate(Dirty::DRAW);
                return Handled::No;
            }
            GestureKind::Down if g.button == MouseButton::Left => {
                self.down = true;
                cx.cx().postpone_before_draw(move |app: &mut App, _cx| {
                    app.browser.drag_from = match what {
                        Dragged::Column(column) => place(app, column).1,
                        Dragged::Preview => app.settings.browsing.preview,
                    }
                });
            }
            GestureKind::Panning if self.down => cx.cx().postpone_before_draw(move |app: &mut App, _cx| {
                let from = app.browser.drag_from;
                match what {
                    Dragged::Column(column) => {
                        if let Some(c) = app.settings.browsing.columns.iter_mut().find(|(c, ..)| *c == column) {
                            c.1 = (from + dx).clamp(COLUMN_MIN, 2000.0);
                        }
                    }
                    Dragged::Preview => {
                        let width = (app.canvas.width - 2.0 * PADDING - SPLITTER).max(1.0);
                        app.settings.browsing.preview = (from - dx / width).clamp(0.2, 0.8);
                    }
                }
            }),
            GestureKind::Up if self.down => {
                self.down = false;
                cx.cx().postpone_before_draw(|app: &mut App, _cx| app.settings.save());
            }
            // A press on the edge is never a click on what is under it.
            GestureKind::Tapped => {}
            _ => return Handled::No,
        }
        cx.invalidate(Dirty::DRAW);
        Handled::Yes
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    /// Where the preview is, under it.
    Seek,
    /// The same over the shape of a sound.
    Wave,
    Volume,
}

/// A line to press or drag along: the preview's position, or the volume.
pub struct Track {
    role: Role,
    /// 0..1.
    value: f32,
    on: bool,
    text: String,
    peaks: Vec<f32>,
    lit: bool,
    down: bool,
    /// The painted rect's left edge and width, pixels: gesture points come in its space.
    span: Cell<(f32, f32)>,
}

impl Track {
    fn new(role: Role) -> Self {
        Self {
            role,
            value: 0.0,
            on: false,
            text: String::new(),
            peaks: Vec::new(),
            lit: false,
            down: false,
            span: Cell::default(),
        }
    }
}

impl Control for Track {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn receives_hover(&self) -> bool {
        true
    }

    fn cursor(&self, _local: skia::Point) -> Option<Cursor> {
        self.on.then_some(Cursor::Pointer)
    }

    fn accessibility_role(&self) -> Option<&'static str> {
        // The wave is the seek line once more: a reader needs one of them.
        (self.role != Role::Wave).then_some(Aria::SLIDER)
    }

    fn accessibility_can_interact(&self) -> Option<bool> {
        Some(self.on && self.role != Role::Wave)
    }

    fn accessibility_label(&self) -> Option<std::borrow::Cow<'_, str>> {
        (self.role != Role::Wave).then(|| if self.role == Role::Volume { tr("Volume") } else { tr("Position") }.into())
    }

    fn accessibility_value(&self) -> Option<drawnui::AccessibilityValue> {
        (self.role != Role::Wave).then(|| drawnui::AccessibilityValue {
            now: self.value as f64,
            min: 0.0,
            max: 1.0,
            step: 0.05,
            text: self.text.clone(),
        })
    }

    fn on_key(&mut self, cx: &mut GestureCx, e: &KeyEvent) -> bool {
        if e.kind != KeyKind::Down || !self.on {
            return false;
        }
        let by = match e.key {
            "ArrowRight" | "ArrowUp" => 0.05,
            "ArrowLeft" | "ArrowDown" => -0.05,
            _ => return false,
        };
        let (role, value) = (self.role, (self.value + by).clamp(0.0, 1.0));
        cx.cx().postpone_before_draw(move |app: &mut App, cx| {
            tracked(app, cx, role, value, GestureKind::Down);
            tracked(app, cx, role, value, GestureKind::Up);
        });
        true
    }

    fn paint(&self, cx: &mut PaintCx) {
        let (r, s) = (cx.rect, cx.scale);
        let mut paint = skia::Paint::default();
        paint.set_anti_alias(true);
        let lit = self.on && (self.lit || self.down);
        let done = if self.role == Role::Volume { TEXT } else { ACCENT };
        let rest = Color::from_rgb(66, 72, 86);
        if self.role == Role::Wave {
            self.span.set((r.left, r.width()));
            let head = r.left + r.width() * self.value;
            let step = 4.0 * s;
            let bars = (r.width() / step).floor().max(1.0) as usize;
            for i in 0..bars {
                let x = r.left + i as f32 * step;
                let range = i * self.peaks.len() / bars..((i + 1) * self.peaks.len()).div_ceil(bars);
                let peak = self.peaks[range].iter().copied().fold(0.0, f32::max);
                let half = (peak * r.height() / 2.0).max(1.2 * s);
                paint.set_color(if x < head { SOUND } else { rest });
                canvas_bar(cx, skia::Rect::new(x, r.center_y() - half, x + 2.6 * s, r.center_y() + half), &paint);
            }
            if self.on {
                paint.set_color(Color::WHITE);
                canvas_bar(cx, skia::Rect::new(head - s, r.top, head + s, r.bottom), &paint);
            }
            return;
        }
        // Room for the knob at both ends.
        let knob = 6.0 * s;
        let (left, width) = (r.left + knob, (r.width() - 2.0 * knob).max(1.0));
        self.span.set((left, width));
        let half = if lit { 2.5 * s } else { 2.0 * s };
        let x = left + width * self.value;
        paint.set_color(rest);
        canvas_bar(cx, skia::Rect::new(left, r.center_y() - half, left + width, r.center_y() + half), &paint);
        if self.on {
            paint.set_color(done);
            canvas_bar(cx, skia::Rect::new(left, r.center_y() - half, x, r.center_y() + half), &paint);
            paint.set_color(if lit { Color::WHITE } else { done });
            cx.canvas.draw_circle((x, r.center_y()), if lit { knob } else { 5.0 * s }, &paint);
        }
    }

    fn on_gesture(&mut self, cx: &mut GestureCx, g: &Gesture) -> Handled {
        match g.kind {
            GestureKind::PointerEnter | GestureKind::PointerExit => {
                self.lit = g.kind == GestureKind::PointerEnter;
                cx.invalidate(Dirty::DRAW);
                return Handled::No;
            }
            GestureKind::Down if self.on && g.button == MouseButton::Left => self.down = true,
            GestureKind::Panning | GestureKind::Up if self.down => {}
            GestureKind::Tapped => return Handled::Yes,
            _ => return Handled::No,
        }
        let (left, width) = self.span.get();
        let (role, kind, value) = (self.role, g.kind, ((cx.point.x - left) / width.max(1.0)).clamp(0.0, 1.0));
        if kind == GestureKind::Up {
            self.down = false;
        }
        cx.cx().postpone_before_draw(move |app: &mut App, cx| tracked(app, cx, role, value, kind));
        cx.invalidate(Dirty::DRAW);
        Handled::Yes
    }
}

fn canvas_bar(cx: &mut PaintCx, r: skia::Rect, paint: &skia::Paint) {
    let radius = r.width().min(r.height()) / 2.0;
    cx.canvas.draw_round_rect(r, radius, radius, paint);
}
