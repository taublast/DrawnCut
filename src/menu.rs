//! The trim window's menus (copied from DrawnCPC, see the drawnui-rust-menu skill): File, Edit,
//! Play and Help as titles on a wide window, each opening a dropdown; on a narrow one a hamburger
//! opens a drawer holding them all. Mouse, keyboard (Alt alone or F10 onto the bar, Alt + a
//! title's letter, arrows, Enter, Escape) and screen readers.

use crate::i18n::tr;
use drawnui::Detached;
use drawnui::prelude::*;

use crate::app::App;

// DrawnCut's palette (app.rs): SURFACE 28,31,38, TEXT, MUTED, CHOSEN 64,120,230.
const BUTTON_HOVER: u32 = 0xFF343945;
const TEXT: u32 = 0xFFECEEF2;
const MUTED: u32 = 0xFF9AA1AD;
const ACCENT: u32 = 0xFF4078E6;
const PANEL: u32 = 0xFF252932;
const EDGE: u32 = 0xFF3A3F4B;
const HIGHLIGHT: u32 = 0xFF323844;
const SELECTED: u32 = 0xFF1E3566;
/// The bar key besides Alt alone (macOS: F10 only; Option alone is no key there).
const MENU_KEY: &str = "F10";

/// The shortcuts as this system writes them: macOS takes Cmd and shows the menu symbols.
#[cfg(target_os = "macos")]
const KEYS: [&str; 4] = ["⌘O", "⌘S", "⌘Z", "⌘⇧Z"];
#[cfg(not(target_os = "macos"))]
const KEYS: [&str; 4] = ["Ctrl+O", "Ctrl+S", "Ctrl+Z", "Ctrl+Y"];
const OPEN_KEYS: &str = KEYS[0];
const SAVE_KEYS: &str = KEYS[1];
const UNDO_KEYS: &str = KEYS[2];
const REDO_KEYS: &str = KEYS[3];
/// The trim window's Close: Cmd+W on macOS (Esc closes it too), Esc elsewhere.
#[cfg(target_os = "macos")]
const CLOSE_KEYS: &str = "⌘W";
#[cfg(not(target_os = "macos"))]
const CLOSE_KEYS: &str = "Esc";

/// Below this width (points) the bar shows the hamburger instead of the titles.
pub const NARROW: f32 = 640.0;

/// What a menu line does.
#[derive(Clone)]
pub enum Action {
    OpenVideo,
    /// The media browser.
    #[cfg(windows)]
    Browse,
    Save,
    #[cfg(not(target_os = "emscripten"))]
    ShowInFolder,
    #[cfg(not(target_os = "emscripten"))]
    Close,
    Undo,
    Redo,
    SetStart,
    SetEnd,
    PlayPause,
    PreviousFrame,
    NextFrame,
    GoToStart,
    GoToEnd,
    #[cfg(not(target_os = "emscripten"))]
    CheckForUpdates,
    /// Opens the newer version's download.
    #[cfg(not(target_os = "emscripten"))]
    Download,
    Settings,
    About,
    /// The web page: the app for Windows and macOS.
    #[cfg(target_os = "emscripten")]
    GetTheApp,
}

#[derive(Clone)]
enum Entry {
    /// `action` `None`: shown dimmed, does nothing. `checked` `Some`: a switch, read On / Off.
    Line { text: String, shortcut: String, action: Option<Action>, checked: Option<bool> },
    Separator,
    /// A section's name in the hamburger menu.
    Header(&'static str),
    /// A submenu's name in the drawer, its lines indented under it.
    Caption(String),
    /// A line that opens a menu of its own to its right; `empty`: the drawer's line while it has
    /// nothing (the dropdown's line then keeps its "›" and opens nothing).
    // No submenu in DrawnCut yet (a Recent list would be one); the code stays as DrawnCPC has it.
    #[allow(dead_code)]
    Sub { text: String, entries: Vec<Entry>, empty: &'static str },
}

/// A menu's sizes, in points.
const ROW: f32 = 32.0;
const HEADER: f32 = 24.0;
const PANEL_PADDING: f32 = 4.0;
const PANEL_WIDTH: f32 = 260.0;
const PANEL_MAX_WIDTH: f32 = 480.0;

/// What a line that acts does: runs its action, or opens its submenu (the entry's index).
#[derive(Clone)]
enum Use {
    Run(Action),
    Open,
}

fn line(text: &str, shortcut: &str, action: Action) -> Entry {
    Entry::Line { text: text.to_owned(), shortcut: shortcut.to_owned(), action: Some(action), checked: None }
}

/// The bar's titles, as desktop apps order them: File first, then Edit, then what the video does,
/// Help last.
const TITLES: usize = 4;

/// Title `index` in the current language.
fn title_text(index: usize) -> &'static str {
    match index {
        FILE_MENU => tr("File"),
        EDIT_MENU => tr("Edit"),
        PLAY_MENU => tr("Playback"),
        _ => tr("Help"),
    }
}

/// The key of title `index`'s access letter ("KeyF").
pub(crate) fn title_key(index: usize) -> String {
    format!("Key{}", letter_key(title_letter(index).1).unwrap_or('?'))
}

/// The key a letter sits on: Latin letters on their own, Russian ones where the Russian layout
/// (ЙЦУКЕН) has them, so Alt + Ф opens Файл as on Windows.
fn letter_key(c: char) -> Option<char> {
    if c.is_ascii_alphabetic() {
        return Some(c.to_ascii_uppercase());
    }
    const RU: &str = "ЙQЦWУEКRЕTНYГUШIЩOЗPФAЫSВDАFПGРHОJЛKДLЯZЧXСCМVИBТNЬM";
    let upper = c.to_uppercase().next()?;
    let mut pairs = RU.chars();
    while let (Some(ru), Some(key)) = (pairs.next(), pairs.next()) {
        if ru == upper {
            return Some(key);
        }
    }
    None
}

/// Where title `index`'s access letter sits in its text (a byte index) and the letter: the first
/// letter on a key no title before it took, so every language gets one letter per title.
fn title_letter(index: usize) -> (usize, char) {
    let mut taken: Vec<char> = Vec::new();
    let mut found = (0, '?');
    for i in 0..=index {
        found = title_text(i).char_indices().find(|(_, c)| letter_key(*c).is_some_and(|k| !taken.contains(&k))).unwrap_or((0, '?'));
        taken.extend(letter_key(found.1));
    }
    found
}
pub const FILE_MENU: usize = 0;
pub const EDIT_MENU: usize = 1;
pub const PLAY_MENU: usize = 2;
pub const HELP_MENU: usize = 3;
/// `open` for the hamburger menu.
pub(crate) const HAMBURGER: usize = usize::MAX;

/// A line that acts only while `on`; dimmed otherwise.
fn when(on: bool, text: &str, shortcut: &str, action: Action) -> Entry {
    Entry::Line { text: text.to_owned(), shortcut: shortcut.to_owned(), action: on.then_some(action), checked: None }
}

/// A line with a key Settings can change, shown as people read it.
fn when_key(on: bool, text: &str, key: &str, action: Action) -> Entry {
    Entry::Line { text: text.to_owned(), shortcut: crate::settings::key_label(key), action: on.then_some(action), checked: None }
}

/// The lines of menu `index`, as the app is now.
fn entries(app: &App, index: usize) -> Vec<Entry> {
    let c = &app.cutter;
    let video = c.cut.is_some();
    match index {
        // The workflow: open, save, find the saved cut; close last.
        FILE_MENU => {
            let mut file = vec![line(tr("Open video…"), OPEN_KEYS, Action::OpenVideo)];
            #[cfg(windows)]
            file.push(line(tr("Browse media…"), "Ctrl+B", Action::Browse));
            file.push(when(video && !c.saving, tr("Save cut"), SAVE_KEYS, Action::Save));
            #[cfg(not(target_os = "emscripten"))]
            {
                file.push(when(c.saved.is_some(), crate::app::show_in_folder(), "", Action::ShowInFolder));
                file.extend([Entry::Separator, line(tr("Settings…"), "", Action::Settings), Entry::Separator, line(tr("Close"), CLOSE_KEYS, Action::Close)]);
            }
            // The web page: the trimmer's keys.
            #[cfg(target_os = "emscripten")]
            file.extend([Entry::Separator, line(tr("Settings…"), "", Action::Settings)]);
            file
        }
        // Undo and Redo first, as every Edit menu; then the two edges of the kept part.
        EDIT_MENU => vec![
            when(!c.undo.is_empty(), tr("Undo"), UNDO_KEYS, Action::Undo),
            when(!c.redo.is_empty(), tr("Redo"), REDO_KEYS, Action::Redo),
            Entry::Separator,
            when(video, tr("Set start"), "I", Action::SetStart),
            when(video, tr("Set end"), "O", Action::SetEnd),
        ],
        // Play, then moving by a frame, then the ends of the kept part.
        PLAY_MENU => vec![
            when_key(video, tr("Play / Pause"), &app.settings.key_play, Action::PlayPause),
            Entry::Separator,
            when_key(video, tr("Previous frame"), &app.settings.key_previous, Action::PreviousFrame),
            when_key(video, tr("Next frame"), &app.settings.key_next, Action::NextFrame),
            Entry::Separator,
            when(video, tr("Go to start"), "Home", Action::GoToStart),
            when(video, tr("Go to end"), "End", Action::GoToEnd),
        ],
        #[cfg(not(target_os = "emscripten"))]
        HELP_MENU => {
            let mut help = Vec::new();
            if let Some(update) = &app.update {
                help.push(Entry::Line { text: crate::i18n::trf("Download DrawnCut {version}…", &[("version", &update.version)]), shortcut: String::new(), action: Some(Action::Download), checked: None });
            }
            help.extend([line(tr("Check for updates"), "", Action::CheckForUpdates), Entry::Separator, line(tr("About"), "", Action::About)]);
            help
        }
        #[cfg(target_os = "emscripten")]
        HELP_MENU => vec![line(tr("DrawnCut for Mac and Windows"), "", Action::GetTheApp), Entry::Separator, line(tr("About"), "", Action::About)],
        _ => Vec::new(),
    }
}

/// The narrow window's drawer: every menu one after the other under its name, a submenu's lines
/// under its caption (indented), and where each menu's first usable line is.
fn drawer_entries(app: &App) -> (Vec<Entry>, [usize; TITLES]) {
    let mut all = Vec::new();
    let mut sections = [0; TITLES];
    for index in 0..TITLES {
        let title = title_text(index);
        if index > 0 {
            all.push(Entry::Separator);
        }
        sections[index] = MenuState::usable_in(&all).len();
        all.push(Entry::Header(title));
        for entry in entries(app, index) {
            match entry {
                Entry::Sub { text, entries, empty } => {
                    all.push(Entry::Caption(text));
                    if MenuState::usable_in(&entries).is_empty() {
                        all.push(Entry::Line { text: empty.into(), shortcut: String::new(), action: None, checked: None });
                    }
                    all.extend(entries);
                }
                entry => all.push(entry),
            }
        }
    }
    (all, sections)
}

#[derive(Default)]
pub struct MenuState {
    pub titles: [Handle<SkiaShape>; 4],
    pub hamburger: Handle<SkiaShape>,
    /// The row of titles: it or the hamburger shows, by the window's width.
    pub bar: Handle<SkiaLayout>,
    /// Alt went down with nothing else: its key up takes the keyboard onto the bar.
    alt_alone: bool,
    pub narrow: Option<bool>,
    /// The title under the mouse.
    hovered: Option<usize>,
    /// The open menu (`HAMBURGER` for the hamburger one), its popup and lines.
    pub(crate) open: Option<usize>,
    popup: Option<PopupId>,
    entries: Vec<Entry>,
    /// The lit line, as an index among the lines that act.
    pub(crate) highlighted: Option<usize>,
    /// The lines that act, for the screen readers' focus.
    pub(crate) items: Vec<Handle<SkiaShape>>,
    /// Enter or Space on a title: its menu opens with the first line lit.
    keyboard_open: bool,
    /// The title the keyboard is on with no menu open.
    pub(crate) bar_title: Option<usize>,
    /// The keyboard drives the menus: its place reads selected, a resting mouse moves nothing.
    pub(crate) keys: bool,
    pointer_at: Option<(f32, f32)>,
    pointer_moves: u32,
    keys_moves: u32,
    /// Where the keyboard was before the bar or a menu took it.
    bar_return: Option<Option<ControlId>>,
    /// The narrow window's drawer: its layer (hidden while closed), dim, drawer, the stack its
    /// lines go in, and where each menu's first usable line is in it.
    pub drawer_layer: Handle<SkiaLayout>,
    dim: Handle<SkiaShape>,
    pub drawer: Handle<SkiaDrawer>,
    drawer_lines: Handle<SkiaLayout>,
    dim_fade: Option<AnimationId>,
    sections: [usize; TITLES],
    /// The open submenu: the menu line that opened it, its popup, its lines, its lit line, and
    /// whether the keyboard is in it.
    /// The marks of the open menu's lines that open submenus (`panel`).
    marks: Vec<Handle<SkiaShape>>,
    sub_line: Option<usize>,
    sub_popup: Option<PopupId>,
    sub_entries: Vec<Entry>,
    pub(crate) sub_items: Vec<Handle<SkiaShape>>,
    pub(crate) sub_highlighted: Option<usize>,
    in_sub: bool,
    /// Escape closed the submenu only: the menu stays.
    sub_escaped: bool,
    /// The mouse is over the open menu, over its submenu.
    over_menu: bool,
    over_sub: bool,
}

impl MenuState {
    fn mouse_takes_over(&self) -> bool {
        !self.keys || self.pointer_moves != self.keys_moves
    }

    fn keys_on(&mut self) {
        (self.keys, self.keys_moves) = (true, self.pointer_moves);
    }

    /// The lines that act in `entries`: (entry index, what it does).
    fn usable_in(entries: &[Entry]) -> Vec<(usize, Use)> {
        entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Entry::Line { action: Some(action), .. } => Some((i, Use::Run(action.clone()))),
                Entry::Sub { .. } => Some((i, Use::Open)),
                _ => None,
            })
            .collect()
    }

    fn usable(&self) -> Vec<(usize, Use)> {
        Self::usable_in(&self.entries)
    }
}

/// Every mouse button taps; menus act on the primary one. Keyboard and touch are primary.
fn primary(cx: &Cx) -> bool {
    cx.gesture().is_none_or(|gesture| gesture.button == MouseButton::Left)
}

/// Menus drawn on the CPU: on Windows their window has per-pixel alpha (round corners).
fn menu_window() -> PopupWindowOptions {
    PopupWindowOptions { cpu: true, ..Default::default() }
}

/// Counts real mouse moves: a real move takes the menus back from the keyboard.
pub fn note_pointer(app: &mut App, g: &Gesture) -> bool {
    let state = &mut app.menu;
    if g.kind == GestureKind::Pointer && state.pointer_at != Some((g.location.x, g.location.y)) {
        state.pointer_at = Some((g.location.x, g.location.y));
        state.pointer_moves = state.pointer_moves.wrapping_add(1);
    }
    false
}

/// A press while the keyboard is on the bar with no menu open (F10, Alt): the bar lets go, as
/// desktop menu bars do, and the press goes on to what is under it (a title then opens its menu).
pub fn note_press(app: &mut App, cx: &mut Cx, g: &Gesture) -> bool {
    if g.kind == GestureKind::Down && app.menu.bar_title.is_some() && app.menu.open.is_none() {
        let back = app.menu.bar_return.take().flatten();
        (app.menu.keys, app.menu.bar_title) = (false, None);
        if cx.focused().is_some_and(|f| app.menu.titles.iter().any(|t| ControlId::from(*t) == f)) {
            cx.focus(back);
        }
    }
    false
}

/// The app's window lost the keyboard: a bar the keyboard was on lets go.
pub fn window_unfocused(app: &mut App, cx: &mut Cx) {
    if app.menu.bar_title.is_some() && app.menu.open.is_none() {
        leave_bar(app, cx);
    }
}

/// The titles of a wide bar.
pub fn titles(app: &mut App) -> Build<SkiaLayout> {
    SkiaRow::new()
        .spacing(2)
        .vertical_options(LayoutOptions::Center)
        .accessibility_role(Aria::MENU_BAR)
        .accessibility_label(tr("Menu bar"))
        .assign(&mut app.menu.bar)
        .children((0..TITLES).map(|i| title(i, &mut app.menu.titles[i])).collect::<Vec<_>>())
}

const HAMBURGER_ICON: &str = "<svg viewBox='0 0 24 24'><path fill='#fff' d='M3 6h18v2H3zm0 5h18v2H3zm0 5h18v2H3z'/></svg>";

/// The hamburger button of a narrow bar.
pub fn hamburger(app: &mut App) -> Build<SkiaShape> {
    SkiaShape::new()
        .width_request(36)
        .height_request(36)
        .corner_radius(6)
        .stroke_width(1)
        .vertical_options(LayoutOptions::Center)
        .is_visible(false)
        .accessibility_role(Aria::BUTTON)
        .accessibility_can_interact(Some(true))
        .accessibility_label(tr("Menu"))
        .tooltip(tr("Menu"))
        .observe(|me, app: &App| {
            let open = app.menu.open == Some(HAMBURGER);
            me.set_background_color(match () {
                _ if open => Color::new(SELECTED),
                _ if app.menu.hovered == Some(HAMBURGER) => Color::new(BUTTON_HOVER),
                _ => Color::TRANSPARENT,
            });
            me.set_stroke_color(if open { Color::new(ACCENT) } else { Color::TRANSPARENT });
            me.set_accessibility_is_expanded(Some(open));
        })
        .on_hovered(|_me, app: &mut App, _cx, on| {
            app.menu.hovered = if on { Some(HAMBURGER) } else { None };
        })
        .on_tapped(|_me, app: &mut App, cx| {
            if !primary(cx) {
                return;
            }
            let keyboard = std::mem::take(&mut app.menu.keyboard_open) || cx.gesture().is_none();
            app.menu.keys = keyboard;
            if app.menu.open == Some(HAMBURGER) {
                leave_bar(app, cx);
            } else {
                open_menu(app, cx, HAMBURGER, keyboard);
            }
        })
        .on_key_down(|_me, app: &mut App, _cx, event| {
            app.menu.keyboard_open = matches!(event.key, "Enter" | "NumpadEnter" | "Space");
            false
        })
        .assign(&mut app.menu.hamburger)
        .children(
            SkiaSvg::from_string(HAMBURGER_ICON)
                .width_request(20)
                .height_request(20)
                .tint_color(Color::new(MUTED))
                .observe(|me, app: &App| {
                    let active = app.menu.open == Some(HAMBURGER) || app.menu.hovered == Some(HAMBURGER);
                    me.set_tint_color(Color::new(if active { TEXT } else { MUTED }));
                })
                .horizontal_options(LayoutOptions::Center)
                .vertical_options(LayoutOptions::Center),
        )
}

/// The window crossed `NARROW`: the titles or the hamburger show; an open menu closes.
pub fn set_narrow(app: &mut App, cx: &mut Cx, narrow: bool) {
    if app.menu.narrow == Some(narrow) {
        return;
    }
    let first = app.menu.narrow.is_none();
    app.menu.narrow = Some(narrow);
    if !first {
        leave_bar(app, cx);
    }
    if let Some(mut bar) = cx.get_mut(app.menu.bar) {
        bar.set_is_visible(!narrow);
    }
    if let Some(mut button) = cx.get_mut(app.menu.hamburger) {
        button.set_is_visible(narrow);
    }
}

/// A title of the bar: a click opens its menu; while one is open, the mouse over another title
/// opens that one. Its first letter is underlined (Alt + it opens the menu).
fn title(index: usize, handle: &mut Handle<SkiaShape>) -> Build<SkiaShape> {
    let text = title_text(index);
    SkiaShape::new()
        .corner_radius(6)
        .padding((12, 6))
        .stroke_width(1)
        .accessibility_role(Aria::MENU_ITEM)
        .accessibility_can_interact(Some(true))
        .accessibility_label(text)
        .observe(move |me, app: &App| {
            let state = &app.menu;
            let open = state.open == Some(index);
            let selected = open || state.bar_title == Some(index);
            let hover = !selected && !state.keys && state.hovered == Some(index);
            me.set_background_color(match () {
                _ if selected => Color::new(SELECTED),
                _ if hover => Color::new(BUTTON_HOVER),
                _ => Color::TRANSPARENT,
            });
            me.set_stroke_color(if selected { Color::new(ACCENT) } else { Color::TRANSPARENT });
            me.set_accessibility_is_expanded(Some(open));
        })
        .on_hovered(move |_me, app: &mut App, cx, on| {
            if on {
                app.menu.hovered = Some(index);
                if app.menu.mouse_takes_over() && app.menu.open.is_some_and(|open| open != index && open != HAMBURGER) {
                    app.menu.keys = false;
                    open_menu(app, cx, index, false);
                }
            } else if app.menu.hovered == Some(index) {
                app.menu.hovered = None;
                close_when_left(app, cx);
            }
        })
        .on_tapped(move |_me, app: &mut App, cx| {
            if !primary(cx) {
                return;
            }
            let keyboard = std::mem::take(&mut app.menu.keyboard_open) || cx.gesture().is_none();
            app.menu.keys = keyboard;
            if app.menu.open == Some(index) {
                leave_bar(app, cx);
            } else {
                open_menu(app, cx, index, keyboard);
            }
        })
        .on_key_down(|_me, app: &mut App, _cx, event| {
            app.menu.keyboard_open = matches!(event.key, "Enter" | "NumpadEnter" | "Space");
            false
        })
        .assign(handle)
        .children(
            SkiaLabel::new("")
                .font_size(14)
                .text_color(Color::new(MUTED))
                // At rest the color of the bar's icons; bright while its menu is open or lit.
                .observe(move |me, app: &App| {
                    let state = &app.menu;
                    let selected = state.open == Some(index) || state.bar_title == Some(index);
                    let active = selected || (!state.keys && state.hovered == Some(index));
                    me.set_text_color(Color::new(if active { TEXT } else { MUTED }));
                })
                .accessibility_role(Aria::PRESENTATION)
                .spans({
                    // The access letter underlined, wherever it sits in the title.
                    let (at, letter) = title_letter(index);
                    // A title with no ASCII letter (Russian) has none: nothing underlined. macOS
                    // underlines none (its menus have no access letters).
                    let end = if letter == '?' || cfg!(target_os = "macos") { at } else { at + letter.len_utf8() };
                    (TextSpan::new(&text[..at]), TextSpan::new(&text[at..end]).underline(true), TextSpan::new(&text[end..]))
                }),
        )
}

/// Opens menu `index` (or the hamburger one) under its button; `keyboard`: its first line is lit.
fn open_menu(app: &mut App, cx: &mut Cx, index: usize, keyboard: bool) {
    if let Some(popup) = app.menu.popup.take() {
        cx.close_popup_window(popup);
    }
    if index == HAMBURGER {
        open_drawer(app, cx, keyboard.then_some(0));
        return;
    }
    let (entries, label, anchor) = (entries(app, index), title_text(index), app.menu.titles[index]);
    close_sub(app, cx);
    let (content, items, marks) = panel(&entries, label, 0);
    app.menu.marks = marks;
    app.menu.over_menu = false;
    app.menu.popup = Some(cx.open_popup_window(content, anchor, menu_window()));
    // The keys leave what had them while a menu is open; closing gives them back (`leave_bar`).
    take_keys(app, cx);
    (app.menu.open, app.menu.bar_title, app.menu.entries, app.menu.items) = (Some(index), None, entries, items);
    (app.menu.highlighted, app.menu.keyboard_open) = (None, false);
    if keyboard {
        light(app, cx, Some(0));
    }
}

/// Remembers where the keyboard is and takes it, unless the bar already did.
fn take_keys(app: &mut App, cx: &mut Cx) {
    if app.menu.bar_return.is_none() {
        app.menu.bar_return = Some(cx.focused());
        cx.focus(None::<ControlId>);
    }
}

/// The narrow window's menu: a drawer from the left, the window's height, over a dim layer; every
/// menu in it under its name, scrolling when taller than the window. A tap on the dim or on the
/// drawer's empty space closes it, as a picked line and Escape do; a finger can push it closed.
pub fn drawer_layer(app: &mut App) -> Build<SkiaLayout> {
    SkiaLayer::new()
        .fill()
        .z_index(100)
        .is_visible(false)
        .assign(&mut app.menu.drawer_layer)
        .children((
            SkiaShape::new()
                .fill()
                .background_color(Color::from_argb(0x99, 0, 0, 0))
                .opacity(0.0)
                .accessibility_role(Aria::PRESENTATION)
                .on_tapped(|_me, app: &mut App, cx| leave_bar(app, cx))
                .assign(&mut app.menu.dim),
            SkiaDrawer::new()
                .direction(DrawerDirection::FromLeft)
                .header_size(0)
                .width_request(320)
                .vertical_options(LayoutOptions::Fill)
                .horizontal_options(LayoutOptions::Start)
                .on_is_open_changed(|_me, app: &mut App, cx, open| {
                    // Pushed closed by a finger.
                    if !open && app.menu.open == Some(HAMBURGER) {
                        leave_bar(app, cx);
                    }
                })
                .assign(&mut app.menu.drawer)
                .children(
                    SkiaShape::new()
                        .fill()
                        .background_color(Color::new(PANEL))
                        .stroke_color(Color::new(EDGE))
                        .stroke_width(1)
                        .accessibility_role(Aria::MENU)
                        .accessibility_label(tr("Menu"))
                        .keyboard_wrap(true)
                        .consume_gestures(|_me, app: &mut App, _cx, g| note_pointer(app, g))
                        // Its empty space closes it; the lines take their own taps first.
                        .on_tapped(|_me, app: &mut App, cx| leave_bar(app, cx))
                        .children((
                            SkiaLabel::new("DrawnCut")
                                .font_size(16)
                                .font_attributes(FontAttributes::Bold)
                                .text_color(Color::new(TEXT))
                                .height_request(DRAWER_HEADER)
                                .padding((16, 18, 16, 0))
                                .accessibility_role(Aria::HEADING),
                            SkiaShape::new().height_request(1).fill_x().margin((0.0, DRAWER_HEADER, 0.0, 0.0)).background_color(Color::new(EDGE)),
                            SkiaScroll::new()
                                .fill()
                                .margin((0.0, DRAWER_HEADER + 1.0, 0.0, 0.0))
                                .content(SkiaStack::new().spacing(0).fill_x().padding((0, 4)).assign(&mut app.menu.drawer_lines)),
                        )),
                ),
        ))
}

/// The drawer's header, in points.
const DRAWER_HEADER: f32 = 52.0;

/// Opens the drawer with every menu as the app is now; `line`: the usable line the keyboard
/// lights (a menu's first line, from its letter).
fn open_drawer(app: &mut App, cx: &mut Cx, line: Option<usize>) {
    close_sub(app, cx);
    let (entries, sections) = drawer_entries(app);
    let (lines, items, _) = lines_of(&entries, 0);
    cx.clear_children(app.menu.drawer_lines);
    for line in lines {
        cx.add_child(app.menu.drawer_lines, line);
    }
    let width = (cx.canvas_size().width * 0.85).min(320.0);
    if let Some(mut drawer) = cx.get_mut(app.menu.drawer) {
        drawer.set_width_request(width);
        drawer.set_is_open(true);
    }
    if let Some(mut layer) = cx.get_mut(app.menu.drawer_layer) {
        layer.set_is_visible(true);
    }
    fade_dim(app, cx, true);
    take_keys(app, cx);
    (app.menu.open, app.menu.bar_title, app.menu.entries, app.menu.items, app.menu.sections) = (Some(HAMBURGER), None, entries, items, sections);
    app.menu.marks.clear();
    (app.menu.highlighted, app.menu.keyboard_open) = (None, false);
    if line.is_some() {
        light(app, cx, line);
    }
}

/// The dim fades in or out over 200 ms; faded out, the drawer's layer hides. A new fade replaces
/// the one running (opened again while it closed).
fn fade_dim(app: &mut App, cx: &mut Cx, show: bool) {
    if let Some(running) = app.menu.dim_fade.take() {
        cx.stop_animation(running);
    }
    let (dim, layer) = (app.menu.dim, app.menu.drawer_layer);
    app.menu.dim_fade = Some(cx.animate(layer, 200.0, easing::linear, move |v, cx| {
        if let Some(mut dim) = cx.get_mut(dim) {
            dim.set_opacity(if show { v } else { 1.0 - v });
        }
        if !show && v >= 1.0
            && let Some(mut layer) = cx.get_mut(layer)
        {
            layer.set_is_visible(false);
        }
    }));
}

fn close_drawer(app: &mut App, cx: &mut Cx) {
    if let Some(mut drawer) = cx.get_mut(app.menu.drawer) {
        drawer.set_is_open(false);
    }
    fade_dim(app, cx, false);
}

/// A menu's panel (`level` 0) or a submenu's (1), the handles of its lines that act, and of the
/// marks submenus open from (one per line that acts, unset on the others).
fn panel(entries: &[Entry], label: &str, level: u8) -> (Build<SkiaShape>, Vec<Handle<SkiaShape>>, Vec<Handle<SkiaShape>>) {
    let (lines, items, marks) = lines_of(entries, level);
    let content = SkiaShape::new()
        .background_color(Color::new(PANEL))
        .stroke_color(Color::new(EDGE))
        .stroke_width(1)
        .width_request(panel_width(entries))
        .padding((0.0, PANEL_PADDING))
        .accessibility_role(Aria::MENU)
        .accessibility_label(label)
        .keyboard_wrap(true)
        .consume_gestures(|_me, app: &mut App, _cx, g| note_pointer(app, g))
        .on_hovered(move |_me, app: &mut App, cx, on| {
            if level == 0 { app.menu.over_menu = on } else { app.menu.over_sub = on }
            close_when_left(app, cx);
        })
        // Taller than the window: the popup is cut to the window and its lines scroll.
        .children(SkiaScroll::new().content(SkiaStack::new().spacing(0).children(lines)));
    (content, items, marks)
}

/// A menu as wide as its longest line (other languages run longer than English), at least
/// `PANEL_WIDTH`.
// ponytail: estimated from the character count (Cx has no font to measure with); widen
// AVERAGE_CHAR if a language's lines come out cut.
fn panel_width(entries: &[Entry]) -> f32 {
    const AVERAGE_CHAR: f32 = 8.4;
    let longest = entries
        .iter()
        .map(|entry| match entry {
            Entry::Line { text, shortcut, checked, .. } => text.chars().count() + shortcut.chars().count() + if checked.is_some() { 6 } else { 0 },
            Entry::Sub { text, .. } => text.chars().count(),
            _ => 0,
        })
        .max()
        .unwrap_or(0);
    (longest as f32 * AVERAGE_CHAR + 24.0 + 56.0).clamp(PANEL_WIDTH, PANEL_MAX_WIDTH)
}

/// The lines of `entries`: the controls, the handles of the lines that act, and of the marks
/// submenus open from (one per line that acts, unset on the others). Lines under a drawer's
/// caption are indented.
fn lines_of(entries: &[Entry], level: u8) -> (Vec<Detached>, Vec<Handle<SkiaShape>>, Vec<Handle<SkiaShape>>) {
    let mut items: Vec<Handle<SkiaShape>> = Vec::new();
    let mut marks: Vec<Handle<SkiaShape>> = Vec::new();
    let mut lines: Vec<Detached> = Vec::new();
    let mut indent = false;
    for entry in entries {
        if matches!(entry, Entry::Separator | Entry::Header(_)) {
            indent = false;
        }
        lines.push(match entry {
            Entry::Separator => Detached::from(SkiaShape::new().height_request(1).fill_x().background_color(Color::new(EDGE)).margin((8, 4))),
            Entry::Caption(text) => {
                indent = true;
                Detached::from(
                    SkiaLabel::new(text.as_str())
                        .font_size(12)
                        .text_color(Color::new(MUTED))
                        .height_request(HEADER)
                        .padding((12, 6, 12, 0))
                        .accessibility_role(Aria::HEADING),
                )
            }
            Entry::Header(text) => Detached::from(
                SkiaLabel::new(*text)
                    .font_size(11)
                    .font_attributes(FontAttributes::Bold)
                    .text_transform(TextTransform::Uppercase)
                    .text_color(Color::new(ACCENT))
                    .height_request(HEADER)
                    .padding((12, 8, 12, 0))
                    .accessibility_role(Aria::HEADING),
            ),
            Entry::Line { text, shortcut, action: Some(_), checked } => {
                let mut handle = Handle::default();
                let line = menu_line(text, shortcut, *checked, items.len(), level, None).margin((if indent { 16 } else { 0 }, 0, 0, 0)).assign(&mut handle);
                items.push(handle);
                marks.push(Handle::default());
                Detached::from(line)
            }
            Entry::Sub { text, .. } => {
                let (mut handle, mut mark) = (Handle::default(), Handle::default());
                let line = menu_line(text, "", None, items.len(), level, Some(&mut mark)).assign(&mut handle);
                items.push(handle);
                marks.push(mark);
                Detached::from(line)
            }
            Entry::Line { text, action: None, .. } => Detached::from(dimmed_line(text).margin((if indent { 16 } else { 0 }, 0, 0, 0))),
        });
    }
    (lines, items, marks)
}

/// Opens the submenu of line `line` (among the lines that act) to the right of that line.
/// `keyboard`: the keyboard goes into it, on its first line.
fn open_sub(app: &mut App, cx: &mut Cx, line: usize, keyboard: bool) {
    let Some((index, Use::Open)) = app.menu.usable().get(line).cloned() else { return };
    if app.menu.sub_line == Some(line) && app.menu.sub_popup.is_some() {
        if keyboard {
            enter_sub(app, cx);
        }
        return;
    }
    close_sub(app, cx);
    let Some(Entry::Sub { text, entries, .. }) = app.menu.entries.get(index).cloned() else { return };
    // Nothing in it to pick: it opens nothing.
    if MenuState::usable_in(&entries).is_empty() {
        return;
    }
    // Beside its line, wherever the menu is (moved up where it is taller than the screen).
    let Some(&mark) = app.menu.marks.get(line) else { return };
    let (content, items, _) = panel(&entries, &text, 1);
    app.menu.sub_popup = Some(cx.open_popup_window(content, mark, menu_window()));
    (app.menu.sub_line, app.menu.sub_entries, app.menu.sub_items, app.menu.sub_highlighted) = (Some(line), entries, items, None);
    if keyboard {
        enter_sub(app, cx);
    }
}

/// The keyboard goes into the open submenu, on its first line.
fn enter_sub(app: &mut App, cx: &mut Cx) {
    app.menu.in_sub = true;
    app.menu.keys_on();
    let first = (!app.menu.sub_items.is_empty()).then_some(0);
    app.menu.sub_highlighted = first;
    if let Some(item) = first.and_then(|l| app.menu.sub_items.get(l).copied()) {
        cx.set_accessibility_focus(item);
    }
}

/// A menu opened with the mouse closes once the mouse has left its title, the menu and its
/// submenu for `LEAVE_CLOSE_MS` (time to cross the gap between them). One the keyboard drives stays.
fn close_when_left(app: &mut App, cx: &mut Cx) {
    let left = |state: &MenuState| {
        state.open.is_some_and(|open| open != HAMBURGER) && !state.keys && state.hovered.is_none() && !state.over_menu && !state.over_sub
    };
    if left(&app.menu) {
        cx.after(app.faces, LEAVE_CLOSE_MS, move |app: &mut App, cx| {
            if left(&app.menu) {
                leave_bar(app, cx);
            }
        });
    }
}

const LEAVE_CLOSE_MS: f32 = 400.0;

fn close_sub(app: &mut App, cx: &mut Cx) {
    if let Some(popup) = app.menu.sub_popup.take() {
        cx.close_popup_window(popup);
    }
    (app.menu.sub_line, app.menu.sub_highlighted, app.menu.in_sub, app.menu.over_sub) = (None, None, false, false);
    app.menu.sub_items.clear();
    app.menu.sub_entries.clear();
}

/// The keyboard lights line `line` of the open menu; screen readers follow it.
fn light(app: &mut App, cx: &mut Cx, line: Option<usize>) {
    app.menu.highlighted = line;
    if let Some(item) = line.and_then(|l| app.menu.items.get(l).copied()) {
        cx.set_accessibility_focus(item);
    }
}

/// The line the arrow `key` moves to from `from`, round past either end; Home and End the ends.
fn step(count: usize, from: Option<usize>, key: &str) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match (key, from) {
        ("Home", _) | ("ArrowDown", None) => 0,
        ("End", _) | ("ArrowUp", None) => last,
        ("ArrowDown", Some(f)) => if f >= last { 0 } else { f + 1 },
        (_, Some(f)) => if f == 0 { last } else { f - 1 },
        _ => 0,
    })
}

/// A line that acts: its text, its shortcut at the right. Lit by the keyboard: the selected look;
/// under the mouse: the hover look.
fn menu_line(text: &str, shortcut: &str, checked: Option<bool>, line: usize, level: u8, opens: Option<&mut Handle<SkiaShape>>) -> Build<SkiaShape> {
    // A submenu's line holds a 1 pt mark at its top-right corner, 4 pt above it: the submenu
    // opens below the mark, so beside its line wherever the menu ended up on the screen.
    let mark = opens.map(|handle| {
        SkiaShape::new()
            .width_request(1)
            .height_request(1)
            .background_color(Color::TRANSPARENT)
            .horizontal_options(LayoutOptions::End)
            .vertical_options(LayoutOptions::Start)
            .margin((0, -(PANEL_PADDING as i32) - 1, -12, 0))
            .accessibility_role(Aria::PRESENTATION)
            .assign(handle)
    });
    let opens = mark.is_some();
    let right = match (checked, shortcut) {
        _ if opens => "›".to_owned(),
        (Some(on), "") => (if on { tr("On") } else { tr("Off") }).to_owned(),
        (Some(on), key) => format!("{}  ·  {key}", if on { tr("On") } else { tr("Off") }),
        (None, key) => key.to_owned(),
    };
    SkiaShape::new()
        .fill_x()
        .height_request(ROW)
        .padding((12, 0))
        .stroke_width(1)
        .accessibility_role(if checked.is_some() { Aria::MENU_ITEM_CHECKBOX } else { Aria::MENU_ITEM })
        .accessibility_is_pressed(checked)
        .accessibility_can_interact(Some(true))
        .accessibility_label(text)
        .observe(move |me, app: &App| {
            let state = &app.menu;
            let lit = if level == 0 { state.highlighted == Some(line) || (opens && state.sub_line == Some(line)) } else { state.sub_highlighted == Some(line) };
            let keys_here = state.keys && (level == 1) == state.in_sub;
            let selected = lit && keys_here;
            if opens {
                me.set_accessibility_is_expanded(Some(state.sub_line == Some(line)));
            }
            me.set_background_color(match () {
                _ if selected => Color::new(SELECTED),
                _ if lit => Color::new(HIGHLIGHT),
                _ => Color::TRANSPARENT,
            });
            me.set_stroke_color(if selected { Color::new(ACCENT) } else { Color::TRANSPARENT });
        })
        .on_hovered(move |_me, app: &mut App, cx, on| {
            if on && app.menu.mouse_takes_over() {
                app.menu.keys = false;
                if level == 0 {
                    app.menu.highlighted = Some(line);
                    app.menu.in_sub = false;
                    // The mouse on a submenu's line opens it; on another line, the one open closes.
                    if opens {
                        open_sub(app, cx, line, false);
                    } else {
                        close_sub(app, cx);
                    }
                } else {
                    app.menu.in_sub = true;
                    app.menu.sub_highlighted = Some(line);
                }
            } else if !on && !app.menu.keys {
                // The mouse left: its light goes (a line the keyboard lit stays lit).
                if level == 0 && app.menu.highlighted == Some(line) && app.menu.sub_line != Some(line) {
                    app.menu.highlighted = None;
                } else if level == 1 && app.menu.sub_highlighted == Some(line) {
                    app.menu.sub_highlighted = None;
                }
            }
        })
        .on_tapped(move |_me, app: &mut App, cx| {
            if !primary(cx) {
                return;
            }
            if level == 0 {
                run_line(app, cx, line);
            } else {
                run_sub_line(app, cx, line);
            }
        })
        .children({
            let mut children: Vec<Detached> = vec![
                SkiaLabel::new(text).font_size(14).text_color(Color::new(TEXT)).max_lines(1).margin((0, 0, 56, 0)).vertical_options(LayoutOptions::Center).accessibility_role(Aria::PRESENTATION).into(),
                SkiaLabel::new(right)
                    .font_size(if opens { 16 } else { 13 })
                    // Symbols Open Sans lacks: the arrows from the app's own Arrows font (the
                    // browser has no system fonts), the rest (⌘) from the system's fonts.
                    .font_family_fallback("Arrows")
                    .system_font_fallback(true)
                    .text_color(Color::new(MUTED))
                    .horizontal_options(LayoutOptions::End)
                    .vertical_options(LayoutOptions::Center)
                    .accessibility_role(Aria::PRESENTATION)
                    .into(),
            ];
            children.extend(mark.map(Detached::from));
            children
        })
}

/// A line that does nothing now, read as unavailable.
fn dimmed_line(text: &str) -> Build<SkiaShape> {
    SkiaShape::new()
        .fill_x()
        .height_request(ROW)
        .padding((12, 0))
        .accessibility_role(Aria::MENU_ITEM)
        .accessibility_can_interact(Some(false))
        .accessibility_label(text)
        .children(SkiaLabel::new(text).font_size(14).text_color(Color::new(MUTED)).opacity(0.6).vertical_options(LayoutOptions::Center).accessibility_role(Aria::PRESENTATION))
}

fn close_menu(app: &mut App, cx: &mut Cx) {
    close_sub(app, cx);
    if let Some(popup) = app.menu.popup.take() {
        cx.close_popup_window(popup);
    }
    if app.menu.open == Some(HAMBURGER) {
        close_drawer(app, cx);
    }
    (app.menu.open, app.menu.highlighted) = (None, None);
    app.menu.items.clear();
}

/// The keyboard comes to the bar (the first title, or the hamburger), remembering where it was.
fn enter_bar(app: &mut App, cx: &mut Cx) {
    if app.menu.bar_return.is_none() {
        app.menu.bar_return = Some(cx.focused());
        let first = if app.menu.narrow == Some(true) { app.menu.hamburger } else { app.menu.titles[0] };
        cx.focus(Some(first));
    }
    app.menu.keys_on();
}

/// Alt alone or F10: the keyboard goes to the bar, on its first title (on a narrow window, the
/// hamburger's menu opens with its first line lit).
fn keys_to_bar(app: &mut App, cx: &mut Cx) {
    if app.menu.narrow == Some(true) {
        enter_bar(app, cx);
        open_menu(app, cx, HAMBURGER, true);
    } else {
        enter_bar(app, cx);
        light_title(app, cx, 0);
    }
}

/// The bar lets go: the menu closed, the keyboard back where it was.
pub fn leave_bar(app: &mut App, cx: &mut Cx) {
    close_menu(app, cx);
    (app.menu.bar_title, app.menu.keys, app.menu.keyboard_open) = (None, false, false);
    if let Some(back) = app.menu.bar_return.take() {
        cx.focus(back);
    }
    // A menu bar keeps no focus once it lets go (desktop menu bars never do): without this the
    // library hands the keyboard back to the closed popup's opener, the title, and Space or Enter
    // then open its menu again instead of reaching the player.
    cx.keep_accessibility_focus();
}

fn light_title(app: &mut App, cx: &mut Cx, index: usize) {
    app.menu.bar_title = Some(index);
    cx.set_accessibility_focus(app.menu.titles[index]);
}

/// Runs usable line `line` of the open menu, or opens its submenu with the keyboard in it.
fn run_line(app: &mut App, cx: &mut Cx, line: usize) {
    match app.menu.usable().get(line).cloned() {
        Some((_, Use::Run(action))) => {
            leave_bar(app, cx);
            crate::app::run_action(app, cx, action);
        }
        Some((_, Use::Open)) => open_sub(app, cx, line, true),
        None => {}
    }
}

/// Runs usable line `line` of the open submenu.
fn run_sub_line(app: &mut App, cx: &mut Cx, line: usize) {
    if let Some((_, Use::Run(action))) = MenuState::usable_in(&app.menu.sub_entries).get(line).cloned() {
        leave_bar(app, cx);
        crate::app::run_action(app, cx, action);
    }
}

/// A popup closed for any reason (a click outside, Escape, the window losing the keyboard).
pub fn popup_closed(app: &mut App, id: PopupId, cx: &mut Cx) {
    // The submenu alone closed (Escape, a click on its menu): the menu stays, the keyboard on it.
    if app.menu.sub_popup == Some(id) {
        app.menu.sub_popup = None;
        app.menu.sub_escaped = true;
        close_sub(app, cx);
        return;
    }
    if app.menu.popup == Some(id) {
        app.menu.popup = None;
        leave_bar(app, cx);
    }
}

/// The menus' keys: Alt alone or F10 onto the bar, Alt + a title's letter opens its menu; in a
/// menu Up, Down, Home and End move round its lines, Left and Right open the menu before or after,
/// Enter or Space run the line, Escape closes. True = used; with no menu open and the keyboard not
/// on the bar every other key is the app's.
pub fn key(app: &mut App, event: &KeyEvent, cx: &mut Cx) -> bool {
    let alt = matches!(event.key, "AltLeft" | "AltRight");
    if event.kind == KeyKind::Up {
        // Alt let go with nothing pressed with it: onto the bar, or back from it.
        if !alt || !std::mem::take(&mut app.menu.alt_alone) {
            return false;
        }
        if app.menu.open.is_some() || app.menu.bar_title.is_some() {
            leave_bar(app, cx);
        } else {
            keys_to_bar(app, cx);
        }
        return true;
    }
    if event.kind != KeyKind::Down {
        return false;
    }
    let m = event.keyboard.modifiers;
    app.menu.alt_alone = alt && !m.ctrl && !m.shift && !m.meta && !cfg!(target_os = "macos");
    if alt {
        return false;
    }
    // Alt + a title's letter, from anywhere: that menu, its first line lit (narrow: the drawer there).
    // Not on macOS: Option + a letter types a character there.
    if m.alt
        && !cfg!(target_os = "macos")
        && !m.ctrl
        && let Some(index) = (0..TITLES).position(|i| title_key(i) == event.key)
    {
        enter_bar(app, cx);
        if app.menu.narrow == Some(true) {
            if app.menu.open != Some(HAMBURGER) {
                open_drawer(app, cx, None);
            }
            let first = app.menu.sections[index];
            light(app, cx, Some(first));
        } else {
            open_menu(app, cx, index, true);
        }
        return true;
    }
    if event.key == MENU_KEY && app.menu.open.is_none() && app.menu.bar_title.is_none() {
        keys_to_bar(app, cx);
        return true;
    }
    if event.handled && matches!(event.key, "Enter" | "NumpadEnter" | "Space") {
        return false;
    }
    // Tab off the bar (keyboard on it, no menu open): the bar lets go and the keyboard goes where
    // Tab takes it, with nothing handed back.
    if matches!(event.key, "Tab") && app.menu.bar_title.is_some() && app.menu.open.is_none() {
        (app.menu.keys, app.menu.bar_title, app.menu.bar_return) = (false, None, None);
        return false;
    }
    if event.key == "Escape" && std::mem::take(&mut app.menu.sub_escaped) && app.menu.open.is_some() {
        return true;
    }
    if event.key == "Escape" && event.handled && app.menu.open.is_some() {
        leave_bar(app, cx);
        return true;
    }
    // The menu key again: back.
    if event.key == MENU_KEY && (app.menu.open.is_some() || app.menu.bar_title.is_some()) {
        leave_bar(app, cx);
        return true;
    }
    let n = TITLES;
    let open = app.menu.open.filter(|&o| o == HAMBURGER || app.menu.popup.is_some_and(|p| cx.is_popup_window_open(p)));
    // On the bar, a title's letter opens its menu (on a narrow window, the drawer on that menu).
    if (open.is_some() || app.menu.bar_title.is_some())
        && let Some(index) = (0..TITLES).position(|i| title_key(i) == event.key)
    {
        enter_bar(app, cx);
        if app.menu.narrow == Some(true) {
            if app.menu.open != Some(HAMBURGER) {
                open_drawer(app, cx, None);
            }
            let first = app.menu.sections[index];
            light(app, cx, Some(first));
        } else {
            open_menu(app, cx, index, true);
        }
        return true;
    }
    let Some(open) = open else {
        let Some(t) = app.menu.bar_title else { return false };
        match event.key {
            "ArrowLeft" => light_title(app, cx, (t + n - 1) % n),
            "ArrowRight" => light_title(app, cx, (t + 1) % n),
            "ArrowDown" | "Enter" | "NumpadEnter" | "Space" => open_menu(app, cx, t, true),
            "Escape" => leave_bar(app, cx),
            _ => return false,
        }
        return true;
    };
    if !matches!(event.key, "ArrowDown" | "ArrowUp" | "Home" | "End" | "ArrowLeft" | "ArrowRight" | "Enter" | "NumpadEnter" | "Space" | "Escape") {
        return false;
    }
    enter_bar(app, cx);
    // In the submenu: its lines; Left or Escape back to the menu.
    if app.menu.in_sub && app.menu.sub_popup.is_some() {
        match event.key {
            "ArrowLeft" | "Escape" => {
                close_sub(app, cx);
                if let Some(item) = app.menu.highlighted.and_then(|l| app.menu.items.get(l).copied()) {
                    cx.set_accessibility_focus(item);
                }
            }
            "Enter" | "NumpadEnter" | "Space" => {
                if let Some(line) = app.menu.sub_highlighted {
                    run_sub_line(app, cx, line);
                }
            }
            "ArrowRight" => {}
            key => {
                let to = step(app.menu.sub_items.len(), app.menu.sub_highlighted, key);
                app.menu.sub_highlighted = to;
                if let Some(item) = to.and_then(|l| app.menu.sub_items.get(l).copied()) {
                    cx.set_accessibility_focus(item);
                }
            }
        }
        return true;
    }
    // Right on a submenu's line opens it.
    if event.key == "ArrowRight"
        && let Some(line) = app.menu.highlighted
        && matches!(app.menu.usable().get(line), Some((_, Use::Open)))
    {
        open_sub(app, cx, line, true);
        return true;
    }
    match event.key {
        "ArrowRight" if open != HAMBURGER => open_menu(app, cx, (open + 1) % n, true),
        "ArrowLeft" if open != HAMBURGER => open_menu(app, cx, (open + n - 1) % n, true),
        "ArrowRight" | "ArrowLeft" => {}
        "Enter" | "NumpadEnter" | "Space" => {
            if let Some(line) = app.menu.highlighted {
                run_line(app, cx, line);
            }
        }
        "Escape" => leave_bar(app, cx),
        key => {
            // A submenu the mouse opened closes: the keyboard moves in its menu now.
            close_sub(app, cx);
            let to = step(app.menu.items.len(), app.menu.highlighted, key);
            light(app, cx, to);
        }
    }
    true
}
