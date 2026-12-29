//! The area picker: the frozen picture of the monitor, dimmed outside the area under the mouse.
//! Hovering lights the window under the mouse, a click takes it, a drag draws an area whose edges
//! stick to window edges. Right click cancels. The result goes to `app::picked`.

use crate::app::{self, App};
use crate::platform::Shot;
use crate::selection::{self, RectI};
use drawnui::prelude::*;
use drawnui::skia;

const ACCENT: skia::Color = skia::Color::from_argb(255, 229, 72, 77);

#[derive(Default)]
pub struct Picker {
    image: Option<skia::Image>,
    /// Windows to snap to, topmost first, monitor pixels.
    windows: Vec<RectI>,
    monitor: RectI,
    /// The monitor's scale: the line around the area is as wide as the recording's.
    scale: f32,
    pointer: Option<(i32, i32)>,
    /// The shape the area is held to; None = free.
    ratio: Option<selection::Ratio>,
    press: Option<(i32, i32)>,
    drag: Option<RectI>,
}

impl Picker {
    pub fn build() -> Build<Picker> {
        Build::new(Picker::default())
    }

    /// A new picking round over `shot` with `windows` to snap to; `pointer` = where the mouse is
    /// now (monitor pixels), so the window under it lights up before the first move.
    pub fn start(&mut self, shot: Shot, scale: f32, windows: Vec<RectI>, pointer: (i32, i32), ratio: Option<selection::Ratio>) {
        self.ratio = ratio;
        self.scale = scale;
        let info = skia::ImageInfo::new((shot.width, shot.height), skia::ColorType::BGRA8888, skia::AlphaType::Opaque, None);
        let row = shot.width as usize * 4;
        self.image = skia::images::raster_from_data(&info, skia::Data::new_copy(&shot.bgra), row);
        self.monitor = RectI::new(0, 0, shot.width, shot.height);
        self.windows = windows;
        self.pointer = Some(pointer);
        self.press = None;
        self.drag = None;
    }

    /// Lets go of the picture once the round ends.
    pub fn clear(&mut self) {
        self.image = None;
        self.windows.clear();
    }

    /// The pointer moved onto window edges near it: where a press starts the drag.
    fn snapped(&self, p: (i32, i32)) -> ((i32, bool), (i32, bool)) {
        let (x, y) = selection::snapped_point(&self.windows, self.monitor, p);
        ((x.unwrap_or(p.0), x.is_some()), (y.unwrap_or(p.1), y.is_some()))
    }

    /// The mouse at `p` with the button held: the area reaches to it.
    pub(crate) fn drag_to(&mut self, p: (i32, i32)) {
        self.pointer = Some(p);
        if let Some(start) = self.press
            && (self.drag.is_some() || (p.0 - start.0).abs().max((p.1 - start.1).abs()) > selection::CLICK_PX)
        {
            let drag = match self.ratio {
                // Held to the shape: the mouse still sticks to edges near it.
                Some(r) => {
                    let ((x, _), (y, _)) = self.snapped(p);
                    selection::ratio_drag(self.monitor, start, (x, y), r)
                }
                None => selection::snapped_drag(&self.windows, self.monitor, start, p),
            };
            self.drag = Some(selection::even(drag, p.0 < start.0, p.1 < start.1));
        }
    }

    /// The button let go: the area to record, and its monitor.
    pub(crate) fn release(&mut self) -> Option<(RectI, RectI)> {
        self.press?;
        let area = self.area();
        self.press = None;
        self.drag = None;
        area.map(|area| (area, self.monitor))
    }

    /// What a release now would record, to the pixel: the drawn area, else the window under the mouse.
    pub(crate) fn area(&self) -> Option<RectI> {
        self.drag.or_else(|| {
            self.pointer.map(|(x, y)| {
                let window = selection::window_at(&self.windows, self.monitor, x, y);
                selection::even(self.ratio.map_or(window, |r| selection::fit_ratio(window, r)), false, false)
            })
        })
    }

    fn report(&self, cx: &mut GestureCx) {
        let info = match self.area() {
            Some(a) if self.ratio.is_some() => format!("{} × {}  {}", a.w, a.h, selection::ratio_name(self.ratio)),
            Some(a) => format!("{} × {}", a.w, a.h),
            None => String::new(),
        };
        cx.cx().postpone_before_draw(move |app: &mut App, _cx| app.size_info = info);
    }
}

impl Control for Picker {
    fn measure(&mut self, _cx: &mut LayoutCx, width: f32, height: f32) -> Size {
        Size::new(width, height)
    }

    fn receives_hover(&self) -> bool {
        true
    }

    fn paint(&self, cx: &mut PaintCx) {
        let canvas = cx.canvas;
        let full = cx.rect;
        if let Some(image) = &self.image {
            canvas.draw_image_rect(image, None, full, &skia::Paint::default());
        }
        let mut dim = skia::Paint::default();
        dim.set_color(skia::Color::from_argb(115, 0, 0, 0));
        let Some(a) = self.area() else {
            canvas.draw_rect(full, &dim);
            return;
        };
        let on_screen = |r: RectI| skia::Rect::from_xywh(full.left + r.x as f32, full.top + r.y as f32, r.w as f32, r.h as f32);
        let area = on_screen(a);
        canvas.save();
        canvas.clip_rect(area, skia::ClipOp::Difference, false);
        canvas.draw_rect(full, &dim);
        canvas.restore();
        // The same ring the recording shows: nothing moves when it starts.
        let (outer, line) = selection::frame(a, self.monitor, self.scale);
        let mut red = skia::Paint::default();
        red.set_anti_alias(false);
        red.set_color(ACCENT);
        let hole = RectI::new(outer.x + line, outer.y + line, outer.w - 2 * line, outer.h - 2 * line);
        canvas.save();
        canvas.clip_rect(on_screen(hole), skia::ClipOp::Difference, false);
        canvas.draw_rect(on_screen(outer), &red);
        canvas.restore();
        // Guides through the mouse while nothing is pressed; one that sits on a window edge (where
        // a press would start, snapped) turns red.
        if let (Some(p), None) = (self.pointer, self.press) {
            let ((x, on_x), (y, on_y)) = self.snapped(p);
            let guide = |snapped: bool| {
                let mut paint = skia::Paint::default();
                paint.set_color(if snapped { ACCENT } else { skia::Color::from_argb(110, 255, 255, 255) });
                paint.set_stroke_width(if snapped { 2.0 * cx.scale } else { 1.0 });
                paint
            };
            let (x, y) = (full.left + x as f32 + 0.5, full.top + y as f32 + 0.5);
            canvas.draw_line((full.left, y), (full.right, y), &guide(on_y));
            canvas.draw_line((x, full.top), (x, full.bottom), &guide(on_x));
        }
    }

    fn on_gesture(&mut self, cx: &mut GestureCx, g: &Gesture) -> Handled {
        let p = (g.location.x.round() as i32, g.location.y.round() as i32);
        match g.kind {
            GestureKind::Pointer | GestureKind::PointerEnter => self.pointer = Some(p),
            GestureKind::Down if g.button == MouseButton::Right => {
                cx.cx().postpone_before_draw(|app: &mut App, cx| app::cancel_pick(app, cx));
                return Handled::Yes;
            }
            GestureKind::Down => {
                let ((x, _), (y, _)) = self.snapped(p);
                self.pointer = Some(p);
                self.press = Some((x, y));
                self.drag = None;
            }
            GestureKind::Panning => self.drag_to(p),
            // Another window took the keyboard while the button is held: the drag goes on.
            #[cfg(windows)]
            GestureKind::Up if g.cancelled && self.press.is_some() => {
                cx.cx().postpone_before_draw(|app: &mut App, cx| app::follow_drag(app, cx));
            }
            GestureKind::Up => {
                let done = self.release().filter(|_| !g.cancelled);
                if let Some((area, monitor)) = done {
                    cx.cx().postpone_before_draw(move |app: &mut App, cx| app::picked(app, cx, area, monitor));
                }
            }
            _ => return Handled::No,
        }
        self.report(cx);
        cx.invalidate(Dirty::DRAW);
        Handled::Yes
    }
}
