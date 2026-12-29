//! Picking the area to record, the same on every platform: snapping to the windows on screen, the
//! checks before recording starts, and where the recording bar goes. Pixels of one monitor, from
//! its top left corner.

/// A rectangle in whole pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The part inside `other`; empty (w or h 0) when they do not meet.
    pub fn intersect(&self, other: &RectI) -> RectI {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (r, b) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        RectI::new(x, y, (r - x).max(0), (b - y).max(0))
    }

    /// The rectangle with corners `a` and `b`, whichever way the drag went.
    pub fn from_corners(a: (i32, i32), b: (i32, i32)) -> RectI {
        let (x, y) = (a.0.min(b.0), a.1.min(b.1));
        RectI::new(x, y, (a.0 - b.0).abs(), (a.1 - b.1).abs())
    }
}

/// Smallest area worth recording, each side.
pub const MIN_SIDE: i32 = 32;
/// How close an edge of the drag has to come to a window's edge to stick to it.
pub const SNAP_PX: i32 = 10;
/// A press that moved less than this is a click: it takes the window under it.
pub const CLICK_PX: i32 = 4;

/// The window under the point (`windows` topmost first), cut to the monitor; the whole monitor
/// when no window is there.
pub fn window_at(windows: &[RectI], monitor: RectI, x: i32, y: i32) -> RectI {
    windows
        .iter()
        .map(|w| w.intersect(&monitor))
        .find(|w| w.w > 0 && w.h > 0 && w.contains(x, y))
        .unwrap_or(monitor)
}

/// The vertical (x) and horizontal (y) edges of the monitor and of every window on it.
fn edges(windows: &[RectI], monitor: RectI) -> (Vec<i32>, Vec<i32>) {
    let mut xs = vec![monitor.x, monitor.right()];
    let mut ys = vec![monitor.y, monitor.bottom()];
    for w in windows.iter().map(|w| w.intersect(&monitor)).filter(|w| w.w > 0 && w.h > 0) {
        xs.extend([w.x, w.right()]);
        ys.extend([w.y, w.bottom()]);
    }
    (xs, ys)
}

/// The edge nearest to `v` within `SNAP_PX`.
fn snap(v: i32, edges: &[i32]) -> Option<i32> {
    edges.iter().copied().filter(|e| (e - v).abs() <= SNAP_PX).min_by_key(|e| (e - v).abs())
}

/// The point a press would start from: each coordinate moved onto the nearest edge within
/// `SNAP_PX`, `None` where no edge is that close (the picker draws snapped guides in red).
pub fn snapped_point(windows: &[RectI], monitor: RectI, (x, y): (i32, i32)) -> (Option<i32>, Option<i32>) {
    let (xs, ys) = edges(windows, monitor);
    (snap(x, &xs), snap(y, &ys))
}

/// The drag from `start` to `now`, each of its edges moved onto the nearest window or monitor
/// edge within `SNAP_PX`.
pub fn snapped_drag(windows: &[RectI], monitor: RectI, start: (i32, i32), now: (i32, i32)) -> RectI {
    let (xs, ys) = edges(windows, monitor);
    let r = RectI::from_corners(start, now);
    let along = |v: i32, edges: &[i32]| snap(v, edges).unwrap_or(v);
    let (left, top) = (along(r.x, &xs), along(r.y, &ys));
    let (right, bottom) = (along(r.right(), &xs), along(r.bottom(), &ys));
    RectI::new(left, top, right - left, bottom - top)
}

/// A video aspect ratio, width : height.
pub type Ratio = (u32, u32);

/// The shapes offered, most used first: free, YouTube, Shorts / Reels / TikTok, square,
/// Instagram feed, classic 4:3.
pub const RATIOS: [Option<Ratio>; 6] = [None, Some((16, 9)), Some((9, 16)), Some((1, 1)), Some((4, 5)), Some((4, 3))];

pub fn ratio_name(ratio: Option<Ratio>) -> String {
    ratio.map_or("Free".into(), |(w, h)| format!("{w}:{h}"))
}

/// The biggest area of `ratio` centered in `r` (a window clicked with a shape set).
pub fn fit_ratio(r: RectI, (rw, rh): Ratio) -> RectI {
    let (rw, rh) = (rw as i64, rh as i64);
    let (w, h) = if r.w as i64 * rh > r.h as i64 * rw {
        ((r.h as i64 * rw / rh) as i32, r.h)
    } else {
        (r.w, (r.w as i64 * rh / rw) as i32)
    };
    RectI::new(r.x + (r.w - w) / 2, r.y + (r.h - h) / 2, w, h)
}

/// A drag from `start` to `now` held to `ratio`: the side the mouse went further along leads,
/// so the area reaches the mouse; it stays on the monitor, growing from `start`.
pub fn ratio_drag(monitor: RectI, start: (i32, i32), now: (i32, i32), (rw, rh): Ratio) -> RectI {
    let (dx, dy) = (now.0 - start.0, now.1 - start.1);
    let (rw, rh) = (rw as i64, rh as i64);
    // Room from `start` towards the mouse, along each axis.
    let room_x = if dx < 0 { start.0 - monitor.x } else { monitor.right() - start.0 } as i64;
    let room_y = if dy < 0 { start.1 - monitor.y } else { monitor.bottom() - start.1 } as i64;
    let mut w = (dx.abs() as i64).max(dy.abs() as i64 * rw / rh);
    w = w.min(room_x).min(room_y * rw / rh);
    let h = w * rh / rw;
    let (w, h) = (w as i32, h as i32);
    let x = if dx < 0 { start.0 - w } else { start.0 };
    let y = if dy < 0 { start.1 - h } else { start.1 };
    RectI::new(x, y, w, h)
}

/// The area to record, or None when it is too small. Cut to the monitor, sides made even; one from
/// the picker is both already and stays as it was shown.
pub fn finish(area: RectI, monitor: RectI) -> Option<RectI> {
    let r = even(area.intersect(&monitor), false, false);
    (r.w >= MIN_SIDE && r.h >= MIN_SIDE).then_some(r)
}

/// Where the recording bar of `bar` size goes, in the pixels of `work` (the monitor without its
/// taskbar): on the first side of the area with room for it, below, above, right, left, centered
/// on that side. With no room outside (an area as big as the screen), inside along the area's top
/// edge: there it covers only the user's view, the bar is left out of the recording.
pub fn bar_position(area: RectI, bar: (i32, i32), work: RectI, gap: i32) -> (i32, i32) {
    let x = (area.x + area.w / 2 - bar.0 / 2).clamp(work.x, (work.right() - bar.0).max(work.x));
    let y = (area.y + area.h / 2 - bar.1 / 2).clamp(work.y, (work.bottom() - bar.1).max(work.y));
    let fits = |&(left, top): &(i32, i32)| left >= work.x && top >= work.y && left + bar.0 <= work.right() && top + bar.1 <= work.bottom();
    [
        (x, area.bottom() + gap),
        (x, area.y - gap - bar.1),
        (area.right() + gap, y),
        (area.x - gap - bar.0, y),
    ]
    .into_iter()
    .find(fits)
    .unwrap_or((x, area.y.max(work.y) + gap))
}

/// The red line around the area on a monitor of `scale`: its outer edge and its width. Just
/// outside the area, and inside it where the monitor ends (an area touching the screen's edge
/// keeps a visible line there). The picker and the recording draw the same one.
pub fn frame(area: RectI, monitor: RectI, scale: f32) -> (RectI, i32) {
    let line = ((2.0 * scale).round() as i32).max(2);
    (RectI::new(area.x - line, area.y - line, area.w + 2 * line, area.h + 2 * line).intersect(&monitor), line)
}

/// The area with even sides, as it is recorded (video encoders work on pairs of pixels): an odd
/// pixel goes on the side the mouse is at, `left` / `up` when it drags that way.
pub fn even(r: RectI, left: bool, up: bool) -> RectI {
    let (dx, dy) = (r.w & 1, r.h & 1);
    RectI::new(if left { r.x + dx } else { r.x }, if up { r.y + dy } else { r.y }, r.w - dx, r.h - dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: RectI = RectI::new(0, 0, 1920, 1080);

    #[test]
    fn click_takes_the_topmost_window_or_the_monitor() {
        let windows = [RectI::new(100, 100, 400, 300), RectI::new(0, 0, 1000, 800)];
        assert_eq!(window_at(&windows, MON, 150, 150), windows[0]);
        assert_eq!(window_at(&windows, MON, 900, 700), windows[1]);
        assert_eq!(window_at(&windows, MON, 1500, 1000), MON);
        // A window hanging off the monitor is cut to it.
        assert_eq!(window_at(&[RectI::new(1800, -20, 400, 300)], MON, 1850, 10), RectI::new(1800, 0, 120, 280));
    }

    #[test]
    fn drag_edges_stick_to_window_edges() {
        let windows = [RectI::new(100, 100, 400, 300)];
        // Started 6 px left and 8 px above the window, ended 3 px short of its far corner.
        assert_eq!(snapped_drag(&windows, MON, (94, 92), (497, 397)), windows[0]);
        // Dragged backwards: same rectangle.
        assert_eq!(snapped_drag(&windows, MON, (497, 397), (94, 92)), windows[0]);
        // Far from every edge: as dragged.
        assert_eq!(snapped_drag(&windows, MON, (700, 600), (900, 750)), RectI::new(700, 600, 200, 150));
        // Monitor edges snap too.
        assert_eq!(snapped_drag(&[], MON, (5, 3), (1915, 1077)), MON);
    }

    #[test]
    fn hover_point_sticks_to_nearby_edges() {
        let windows = [RectI::new(100, 100, 400, 300)];
        assert_eq!(snapped_point(&windows, MON, (106, 250)), (Some(100), None));
        assert_eq!(snapped_point(&windows, MON, (300, 395)), (None, Some(400)));
        assert_eq!(snapped_point(&windows, MON, (497, 104)), (Some(500), Some(100)));
        assert_eq!(snapped_point(&windows, MON, (300, 250)), (None, None));
    }

    #[test]
    fn shapes_fit_windows_and_drags() {
        // A 1000 x 1000 window, 16:9: full width, centered.
        assert_eq!(fit_ratio(RectI::new(0, 0, 1000, 1000), (16, 9)), RectI::new(0, 219, 1000, 562));
        // A wide window, 9:16: full height, centered.
        assert_eq!(fit_ratio(RectI::new(100, 0, 1600, 900), (9, 16)), RectI::new(647, 0, 506, 900));
        // Dragged mostly right: width leads, height follows.
        assert_eq!(ratio_drag(MON, (100, 100), (900, 150), (16, 9)), RectI::new(100, 100, 800, 450));
        // Dragged mostly down and to the left: height leads.
        assert_eq!(ratio_drag(MON, (500, 100), (450, 500), (1, 1)), RectI::new(100, 100, 400, 400));
        // Past the bottom of the monitor: held at its edge.
        assert_eq!(ratio_drag(MON, (0, 880), (1000, 1000), (16, 9)), RectI::new(0, 880, 355, 199));
    }

    #[test]
    fn an_odd_pixel_goes_on_the_mouses_side() {
        assert_eq!(even(RectI::new(10, 10, 641, 361), false, false), RectI::new(10, 10, 640, 360));
        // Dragged left and up: the corner the drag started from stays.
        assert_eq!(even(RectI::new(10, 10, 641, 361), true, true), RectI::new(11, 11, 640, 360));
    }

    #[test]
    fn finish_makes_sides_even_and_refuses_tiny_areas() {
        assert_eq!(finish(RectI::new(10, 10, 641, 361), MON), Some(RectI::new(10, 10, 640, 360)));
        assert_eq!(finish(RectI::new(10, 10, 20, 400), MON), None);
        assert_eq!(finish(RectI::new(1900, 1000, 200, 200), MON), None);
    }

    #[test]
    fn frame_goes_outside_except_at_the_screen_edge() {
        assert_eq!(frame(RectI::new(100, 100, 400, 300), MON, 1.0), (RectI::new(98, 98, 404, 304), 2));
        assert_eq!(frame(RectI::new(100, 100, 400, 300), MON, 1.25), (RectI::new(97, 97, 406, 306), 3));
        assert_eq!(frame(MON, MON, 1.0), (MON, 2));
    }

    #[test]
    fn bar_takes_the_first_side_with_room() {
        // A 40 px taskbar at the bottom.
        let work = RectI::new(0, 0, 1920, 1040);
        let bar = (200, 40);
        // Room below: centered under the area.
        assert_eq!(bar_position(RectI::new(100, 100, 800, 600), bar, work, 8), (400, 708));
        // Area ending just above the taskbar: above it.
        assert_eq!(bar_position(RectI::new(100, 300, 800, 720), bar, work, 8), (400, 252));
        // Almost the screen's height: beside it, centered on its height.
        assert_eq!(bar_position(RectI::new(100, 20, 800, 1000), bar, work, 8), (908, 500));
        // Tall and against the right edge: on its left.
        assert_eq!(bar_position(RectI::new(1100, 0, 820, 1040), bar, work, 8), (892, 500));
        // The whole screen: inside, along the top.
        assert_eq!(bar_position(MON, bar, work, 8), (860, 8));
    }
}
