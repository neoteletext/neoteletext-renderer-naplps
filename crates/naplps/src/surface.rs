//! What drawing lands on: the caller's canvas of colour-map addresses, and the one-bit masks
//! DRCS characters and fill patterns are drawn into (ANSI X3.110-1983 sections 5.6 and 6.2).

use alloc::vec;
use alloc::vec::Vec;

use crate::Error;
use crate::fixed::{Point, scale};
use crate::limits::{MAX_CANVAS_SIDE, RASTER_HEIGHT, RASTER_WIDTH};

/// Sub-pixels per pixel used for fills and arcs.
pub(crate) const SUBPIXELS: i64 = 256;

/// How much of the unit screen's height a canvas shows (DEC-7716 item 3): the unit screen's
/// width always spans the canvas's width, and this fraction of its height, from the foot up,
/// spans the canvas's height. Every canvas and validator is made with one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitScreenView {
    /// The fraction's numerator, in lowest terms.
    numerator: i64,
    /// The fraction's denominator, in lowest terms.
    denominator: i64,
    /// The raster lines the view spans at the raster's dot pitch: [`RASTER_WIDTH`] times the
    /// fraction, a whole number for each view (asserted below).
    lines: i64,
}

/// NeoTeletext's view in lowest terms: 540/960 = 9/16 (asserted below against the raster).
const NEOTELETEXT_NUMERATOR: i64 = 9;
/// See [`NEOTELETEXT_NUMERATOR`].
const NEOTELETEXT_DENOMINATOR: i64 = 16;
/// PP3's view: 25/32 (DEC-5766).
const PP3_NUMERATOR: i64 = 25;
/// See [`PP3_NUMERATOR`].
const PP3_DENOMINATOR: i64 = 32;

impl UnitScreenView {
    /// NeoTeletext's own view: [`RASTER_HEIGHT`] / [`RASTER_WIDTH`] = 540/960 = 9/16 = 0.5625, so
    /// that the unit screen's logical units are square on the 960 by 540 raster (DEC-7715 item 4,
    /// DEC-7716 items 2 and 3). The receiver's canvas, the validator and everything NeoTeletext
    /// draws take it.
    pub const NEOTELETEXT: Self = Self {
        numerator: NEOTELETEXT_NUMERATOR,
        denominator: NEOTELETEXT_DENOMINATOR,
        lines: RASTER_WIDTH as i64 * NEOTELETEXT_NUMERATOR / NEOTELETEXT_DENOMINATOR,
    };
    /// PP3's view: 25/32 = 0.78125, the 256 by 200 display of ANSI X3.110-1983 Table D1 and what
    /// PP3 shows (its 5/128 text rows are exactly 24 of its 480 lines: 480 x 32/25 x 5/128 = 24;
    /// DEC-5766). The oracle's comparisons against PP3 at 640 by 480, `naplps-render --width
    /// --height` and the sample pages' design checks take it (DEC-7716 item 3).
    pub const PP3: Self = Self {
        numerator: PP3_NUMERATOR,
        denominator: PP3_DENOMINATOR,
        lines: RASTER_WIDTH as i64 * PP3_NUMERATOR / PP3_DENOMINATOR,
    };

    /// The share of the unit screen's height shown, as (numerator, denominator) in lowest terms.
    #[must_use]
    pub const fn height(self) -> (i64, i64) {
        (self.numerator, self.denominator)
    }

    /// The unit-screen height at the top of the display: the terminal's display top, from which
    /// the home position, the text area and the rows of a reset are reckoned.
    pub(crate) fn top(self) -> crate::fixed::Unit {
        crate::fixed::fraction(self.numerator, self.denominator)
    }

    /// The raster lines a canvas with this view spans from top to foot, at the raster's own dot
    /// pitch ([`RASTER_WIDTH`] dots to the unit screen's width): [`RASTER_HEIGHT`], 540, for
    /// [`Self::NEOTELETEXT`]; 750 for [`Self::PP3`], the raster being its lowest 540.
    #[must_use]
    pub const fn lines(self) -> i64 {
        self.lines
    }

    /// The raster line at the top of a canvas with this view: 0 for [`Self::NEOTELETEXT`], whose
    /// canvas is the raster; −210 for [`Self::PP3`], whose canvas shows 210 lines' height of the
    /// unit screen above the raster.
    #[must_use]
    pub const fn top_line(self) -> i64 {
        (RASTER_HEIGHT as i64).saturating_sub(self.lines)
    }
}

// NeoTeletext's view is the raster's own shape, so its lines are the raster's height; PP3's
// 25/32 of 960 is a whole number of lines, so neither view's lines are rounded.
const _: () = assert!(NEOTELETEXT_NUMERATOR * RASTER_WIDTH as i64 == NEOTELETEXT_DENOMINATOR * RASTER_HEIGHT as i64);
const _: () = assert!(UnitScreenView::NEOTELETEXT.lines == RASTER_HEIGHT as i64);
const _: () = assert!((RASTER_WIDTH as i64 * PP3_NUMERATOR) % PP3_DENOMINATOR == 0 && UnitScreenView::PP3.lines == 750);

/// A picture of colour-map addresses, row by row from the top left. The unit screen's width
/// spans the canvas's width and the share of its height its [`UnitScreenView`] gives spans the
/// canvas's height (decision D3, DEC-7716 item 3).
#[derive(Clone, Debug)]
pub struct Canvas {
    width: u32,
    height: u32,
    /// How much of the unit screen's height the canvas shows.
    view: UnitScreenView,
    /// Canvas pixels across and down one raster dot: [`dot_scale`] of the canvas's size.
    dot: u32,
    pixels: Vec<u8>,
    /// The rectangle holding every pixel whose value changed since [`Canvas::take_written`]
    /// (animation.md ANIM-4): what `Terminal::take_damage` reports.
    written: Option<Rect>,
}

/// Two canvases are equal when they show the same picture; what has been reported of their
/// changes is not part of the picture.
impl PartialEq for Canvas {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.view == other.view
            && self.pixels == other.pixels
    }
}

impl Eq for Canvas {}

/// A rectangle of a picture's pixels, counted from the top left; never empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// The leftmost column.
    pub x: u32,
    /// The topmost row.
    pub y: u32,
    /// Columns, at least one.
    pub width: u32,
    /// Rows, at least one.
    pub height: u32,
}

impl Rect {
    /// The rectangle from (`left`, `top`) up to but not including (`right`, `bottom`), cut to a
    /// picture of `width` by `height` pixels; `None` when nothing of it is on the picture.
    #[must_use]
    pub fn cut(left: i64, top: i64, right: i64, bottom: i64, width: u32, height: u32) -> Option<Self> {
        let left = left.max(0);
        let top = top.max(0);
        let right = right.min(i64::from(width));
        let bottom = bottom.min(i64::from(height));
        if left >= right || top >= bottom {
            return None;
        }
        Some(Self {
            x: u32::try_from(left).ok()?,
            y: u32::try_from(top).ok()?,
            width: u32::try_from(right.saturating_sub(left)).ok()?,
            height: u32::try_from(bottom.saturating_sub(top)).ok()?,
        })
    }

    /// The column after the rightmost.
    #[must_use]
    pub fn right(&self) -> u32 {
        self.x.saturating_add(self.width)
    }

    /// The row after the lowest.
    #[must_use]
    pub fn bottom(&self) -> u32 {
        self.y.saturating_add(self.height)
    }

    /// Pixels inside.
    #[must_use]
    pub fn area(&self) -> u64 {
        u64::from(self.width).saturating_mul(u64::from(self.height))
    }

    /// Whether the pixel (`x`, `y`) is inside.
    #[must_use]
    pub fn contains(&self, x: u32, y: u32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The smallest rectangle holding both.
    #[must_use]
    pub fn union(&self, other: &Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: self.right().max(other.right()).saturating_sub(x),
            height: self.bottom().max(other.bottom()).saturating_sub(y),
        }
    }

    /// What both hold; `None` when they do not meet.
    #[must_use]
    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (x < right && y < bottom).then(|| Self {
            x,
            y,
            width: right.saturating_sub(x),
            height: bottom.saturating_sub(y),
        })
    }
}

impl Rect {
    /// This rectangle of raster dots (DEC-7716 item 1: the 960 by 540 raster, the origin at its
    /// top left, y down) on a canvas of `width` by `height` showing `view` of the unit screen
    /// (`docs/naplps-raster.md` RAS-3): every canvas pixel whose [`raster_dot`] is one of its
    /// dots, cut to the canvas; on a whole multiple k of the raster ([`dot_scale`]), the k by k
    /// pixels of each dot. The unit screen spans the raster and the canvas alike, so the canvas
    /// pixels of adjacent rectangles neither overlap nor leave a gap: an object's clip never
    /// reaches a canvas pixel that belongs to the next row's or column's cells (TODO-6826), and
    /// every canvas pixel whose centre lies inside the rectangle is kept, so nothing the object
    /// draws there is cut. A filled RECTANGLE covers the pixel its far edge lies in (ANSI
    /// X3.110-1983 sections 5.3.3.4.1 and 5.3.2.2.6: the outline's region traced by the logical
    /// pel is filled, and a drawing lights every pixel its locus lies under), so a fill reaching
    /// the next cell's first line lights a canvas pixel whose centre is in that cell; the clip
    /// cuts it. On the receiver's canvas of 960 by 540 it is the rectangle itself, cut to the
    /// raster; `None` when no canvas pixel's centre lies in it.
    #[must_use]
    pub fn on_canvas(&self, width: u32, height: u32, view: UnitScreenView) -> Option<Self> {
        let first_line = view.top_line();
        let dot = i64::from(dot_scale(width, height, view));
        if dot > 1 {
            // A whole multiple of the raster: each dot is its k by k pixels.
            let (left, top) = (i64::from(self.x), i64::from(self.y).saturating_sub(first_line));
            let (right, bottom) = (i64::from(self.right()), i64::from(self.bottom()).saturating_sub(first_line));
            return Self::cut(
                left.saturating_mul(dot),
                top.saturating_mul(dot),
                right.saturating_mul(dot),
                bottom.saturating_mul(dot),
                width,
                height,
            );
        }
        let (raster_width, view_lines) = (i64::from(RASTER_WIDTH), view.lines());
        let (canvas_width, canvas_height) = (i64::from(width), i64::from(height));
        let (left, top) = (i64::from(self.x), i64::from(self.y));
        let (right, bottom) = (i64::from(self.right()), i64::from(self.bottom()));
        // Across: raster_dot puts column c in dot floor((2 c 960 + W) / 2 W), which is at least
        // `edge` exactly when c >= (2 edge - 1) W / (2 960); the first column is that rounded
        // up, for the left edge and for the right one after the last.
        let twice_raster_width = raster_width.saturating_mul(2);
        let column_from = |edge: i64| {
            ceiling(edge.saturating_mul(2).saturating_sub(1).saturating_mul(canvas_width), twice_raster_width)
        };
        // Down: raster_dot puts row r on line T + floor((2 L (r + 1) - H) / 2 H), T the view's
        // top line and L its lines, which is at least `edge` exactly when
        // r + 1 >= (2 (edge - T) + 1) H / 2 L.
        let twice_view_lines = view_lines.saturating_mul(2);
        let row_from = |edge: i64| {
            let below_top = edge.saturating_sub(first_line);
            ceiling(below_top.saturating_mul(2).saturating_add(1).saturating_mul(canvas_height), twice_view_lines)
                .saturating_sub(1)
        };
        Self::cut(column_from(left), row_from(top), column_from(right), row_from(bottom), width, height)
    }
}

/// `value / divisor` rounded up, for a positive divisor.
fn ceiling(value: i64, divisor: i64) -> i64 {
    scale(value.saturating_neg(), 1, divisor).saturating_neg()
}

/// The raster dot (DEC-7716 item 1) pixel (`x`, `y`) of a canvas of `width` by `height`
/// showing `view` of the unit screen belongs to (`docs/naplps-raster.md` RAS-3). On a whole
/// multiple k of the raster's 960 by 540 ([`dot_scale`]) with NeoTeletext's view it is
/// (floor(`x` / k), floor(`y` / k)), so every pixel belongs to exactly one dot: (`x`, `y`) on the
/// receiver's canvas. On any other canvas it is the dot the pixel's centre lies in, rounded half
/// up as the drawing routines round a point to a canvas pixel. A pixel above the raster, as the
/// top of a canvas with PP3's view is, belongs to no dot and gives a line of `u32::MAX`.
/// [`Rect::on_canvas`] is exactly the canvas pixels whose dot this gives lies in the rectangle,
/// so picking at this dot ([`crate::Terminal::objects_at`]) and at the canvas pixel
/// ([`crate::Terminal::objects_on_canvas`]) agree.
#[must_use]
pub fn raster_dot(x: u32, y: u32, width: u32, height: u32, view: UnitScreenView) -> (u32, u32) {
    let first_line = view.top_line();
    let narrow = |value: i64| u32::try_from(value).unwrap_or(u32::MAX);
    let dot = dot_scale(width, height, view);
    if dot > 1 {
        // A whole multiple of the raster: dot (X, Y) is the k by k pixels from (k X, k (Y - T)).
        let down = i64::from(y.checked_div(dot).unwrap_or(y)).saturating_add(first_line);
        return (x.checked_div(dot).unwrap_or(x), narrow(down));
    }
    let (raster_width, view_lines) = (i64::from(RASTER_WIDTH), view.lines());
    let (width, height) = (i64::from(width.max(1)), i64::from(height.max(1)));
    // Across: x 960 / W rounded half up, floor((2 x 960 + W) / 2W).
    let across = scale(
        i64::from(x).saturating_mul(2).saturating_mul(raster_width).saturating_add(width),
        1,
        width.saturating_mul(2),
    );
    // Down: canvas row r is view line d with (H - 1 - r) / H = (L - 1 - d) / L, rounded half up,
    // floor((2 L (r + 1) - H) / 2H), then moved to the raster's lines by the view's top line.
    let down = scale(
        i64::from(y).saturating_add(1).saturating_mul(2).saturating_mul(view_lines).saturating_sub(height),
        1,
        height.saturating_mul(2),
    )
    .saturating_add(first_line);
    (narrow(across.max(0)), narrow(down))
}

/// A move of (`across`, `down`) raster dots in sub-pixels of a canvas of `width` by `height`
/// showing `view` of the unit screen, rounded down (`docs/naplps-raster.md` RAS-3): what moves
/// an object's drawing. On the receiver's canvas it is exact, 256 sub-pixels a dot. Moving in
/// sub-pixels before the drawing rounds a point to a pixel, rather than in whole canvas pixels
/// after, lands every point where it would land were the macro drawn at the place moved to, so
/// the drawing lies inside the object's rectangle ([`Rect::on_canvas`]) on every canvas.
#[must_use]
pub fn raster_shift(across: i64, down: i64, width: u32, height: u32, view: UnitScreenView) -> (i64, i64) {
    // On a whole multiple of the raster the drawing is made on the raster's own geometry and
    // each of its pixels written as a dot of k by k (`dot_scale`).
    let dot = dot_scale(width, height, view);
    let (width, height) = (width.checked_div(dot).unwrap_or(width), height.checked_div(dot).unwrap_or(height));
    (
        scale(across, i64::from(width).saturating_mul(SUBPIXELS), i64::from(RASTER_WIDTH)),
        scale(down, i64::from(height).saturating_mul(SUBPIXELS), view.lines()),
    )
}

/// Canvas pixels across and down one raster dot on a canvas of `width` by `height` showing
/// `view`: k when the canvas is k times the view's lines of the raster each way (k = 1, 2, 3 and
/// so on: 960k by 540k for NeoTeletext's view), and 1 for a canvas of any other size, such as
/// PP3's 640 by 480 (`docs/naplps-raster.md` RAS-3). On a whole multiple the renderer draws the
/// receiver's picture, raster dot by raster dot, and writes each dot as k by k pixels, as a
/// teletext page is shown at a whole multiple: so every canvas pixel belongs to exactly one
/// dot, and whatever covers a dot covers all its pixels. ANSI X3.110-1983 section 5.3.2.2.6
/// leaves the display's resolution to the implementation and maps the logical pel to at least
/// one physical picture element; NeoTeletext's picture element is the raster dot (DEC-7716 item
/// 6), which a magnified display shows as k by k pixels.
#[must_use]
pub fn dot_scale(width: u32, height: u32, view: UnitScreenView) -> u32 {
    let across = width.checked_div(RASTER_WIDTH).unwrap_or(0);
    let multiple = across >= 1
        && across.checked_mul(RASTER_WIDTH) == Some(width)
        && i64::from(across).checked_mul(view.lines()) == Some(i64::from(height));
    if multiple { across } else { 1 }
}

/// The union of two rectangles either of which may be absent.
pub(crate) fn join(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(&b)),
        (a, b) => a.or(b),
    }
}

impl Canvas {
    /// A canvas filled with colour-map address 0, nominal black, showing `view` of the unit
    /// screen: [`UnitScreenView::NEOTELETEXT`] for everything NeoTeletext draws,
    /// [`UnitScreenView::PP3`] for comparisons with PP3 (DEC-7716 item 3).
    ///
    /// # Errors
    ///
    /// [`Error::CanvasSize`] if a side is zero or larger than the limit.
    pub fn new(width: u32, height: u32, view: UnitScreenView) -> Result<Self, Error> {
        if width == 0 || height == 0 || width > MAX_CANVAS_SIDE || height > MAX_CANVAS_SIDE {
            return Err(Error::CanvasSize);
        }
        let count =
            usize::try_from(u64::from(width).saturating_mul(u64::from(height))).map_err(|_| Error::CanvasSize)?;
        Ok(Self { width, height, view, dot: dot_scale(width, height, view), pixels: vec![0; count], written: None })
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// How much of the unit screen's height the canvas shows.
    #[must_use]
    pub fn view(&self) -> UnitScreenView {
        self.view
    }

    /// The colour-map addresses, row by row from the top left.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The address at (`x`, `y`), counted from the top left.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<u8> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index =
            usize::try_from(u64::from(y).saturating_mul(u64::from(self.width)).saturating_add(u64::from(x))).ok()?;
        self.pixels.get(index).copied()
    }

    /// Fills the whole canvas with one address.
    pub fn clear(&mut self, entry: u8) {
        self.pixels.fill(entry);
        self.written = Some(self.whole());
    }

    /// The whole picture as a rectangle.
    #[must_use]
    pub fn whole(&self) -> Rect {
        Rect { x: 0, y: 0, width: self.width, height: self.height }
    }

    /// The rectangle holding every pixel changed since this was last called, and forgets it.
    pub(crate) fn take_written(&mut self) -> Option<Rect> {
        self.written.take()
    }

    /// Copies `rect` of `source`, a canvas of the same size, onto this one (animation.md
    /// ANIM-12: the damaged rectangle is filled by copying the background's pixels).
    pub(crate) fn copy_from(&mut self, source: &Self, rect: Rect) {
        if self.width != source.width || self.height != source.height {
            return;
        }
        let Some(columns) = self.columns_of(rect) else { return };
        for y in rect.y..rect.bottom().min(self.height) {
            let row = row_of(y, self.width, &columns);
            let (Some(from), Some(to)) = (source.pixels.get(row.clone()), self.pixels.get_mut(row)) else { continue };
            let differs = |(new, old): (&u8, &u8)| new != old;
            let Some(first) = from.iter().zip(to.iter()).position(differs) else { continue };
            let last = from.iter().zip(to.iter()).rposition(differs).unwrap_or(first);
            to.copy_from_slice(from);
            self.note_row(rect.x, y, first, last);
        }
    }

    /// Sets every pixel of `rect` to `entry` (a hidden region's cover, an object's clear screen).
    pub(crate) fn fill_rect(&mut self, rect: Rect, entry: u8) {
        let Some(columns) = self.columns_of(rect) else { return };
        for y in rect.y..rect.bottom().min(self.height) {
            let Some(to) = self.pixels.get_mut(row_of(y, self.width, &columns)) else { continue };
            let Some(first) = to.iter().position(|old| *old != entry) else { continue };
            let last = to.iter().rposition(|old| *old != entry).unwrap_or(first);
            to.fill(entry);
            self.note_row(rect.x, y, first, last);
        }
    }

    /// Writes the pixels of `area` that an object's recorded drawing of `rect` wrote
    /// (`pixels`, an address for each pixel of `rect`, and `written`, a bit for each), as
    /// [`Canvas::copy_from`] writes a row at a time (the object cache, DEC-8196).
    pub(crate) fn paste(&mut self, rect: Rect, pixels: &[u8], written: &[u8], area: Rect) {
        let Some(area) = area.intersection(&rect) else { return };
        let Some(columns) = self.columns_of(area) else { return };
        let (Ok(width), Ok(across)) = (usize::try_from(rect.width), usize::try_from(area.x.saturating_sub(rect.x)))
        else {
            return;
        };
        for y in area.y..area.bottom().min(self.height) {
            let Some(to) = self.pixels.get_mut(row_of(y, self.width, &columns)) else { continue };
            let down = usize::try_from(y.saturating_sub(rect.y)).unwrap_or(usize::MAX);
            let start = down.saturating_mul(width).saturating_add(across);
            let mut changed: Option<(usize, usize)> = None;
            for (offset, pixel) in to.iter_mut().enumerate() {
                let index = start.saturating_add(offset);
                let Some(bits) = written.get(index / BYTE_BITS) else { break };
                if bits & bit_of(index) == 0 {
                    continue;
                }
                let Some(entry) = pixels.get(index) else { break };
                if pixel != entry {
                    *pixel = *entry;
                    changed = Some(changed.map_or((offset, offset), |(first, _)| (first, offset)));
                }
            }
            if let Some((first, last)) = changed {
                self.note_row(area.x, y, first, last);
            }
        }
    }

    /// The columns of `rect` on the canvas, `None` for none. [`Canvas::copy_from`] and
    /// [`Canvas::fill_rect`] write a row at a time, noting only the columns they changed as
    /// written, as [`Canvas::set`] notes each pixel: pixel by pixel, with a rectangle union for
    /// each pixel changed, a whole composing that drew nothing took 2.64 milliseconds on the Reef
    /// Minute page, and a row at a time 0.375 (TODO-8191, December 2026).
    fn columns_of(&self, rect: Rect) -> Option<core::ops::Range<usize>> {
        let right = rect.right().min(self.width);
        if rect.x >= right {
            return None;
        }
        Some(usize::try_from(rect.x).ok()?..usize::try_from(right).ok()?)
    }

    /// Notes as written the pixels `first` to `last` of a row's columns from `left`, row `y`.
    fn note_row(&mut self, left: u32, y: u32, first: usize, last: usize) {
        let (Ok(first), Ok(width)) =
            (u32::try_from(first), u32::try_from(last.saturating_sub(first).saturating_add(1)))
        else {
            return;
        };
        let changed = Rect { x: left.saturating_add(first), y, width, height: 1 };
        self.written = Some(self.written.map_or(changed, |written| written.union(&changed)));
    }

    /// Sets the pixel (`x`, `y`) and notes the change; outside is ignored.
    pub(crate) fn set(&mut self, x: u32, y: u32, entry: u8) {
        if x >= self.width || y >= self.height {
            return;
        }
        let index = u64::from(y).saturating_mul(u64::from(self.width)).saturating_add(u64::from(x));
        if let Some(pixel) = usize::try_from(index).ok().and_then(|index| self.pixels.get_mut(index))
            && *pixel != entry
        {
            *pixel = entry;
            let one = Rect { x, y, width: 1, height: 1 };
            self.written = Some(self.written.map_or(one, |written| written.union(&one)));
        }
    }
}

/// The indices in a canvas's pixels of `columns` of row `y`, for a canvas `width` pixels wide.
fn row_of(y: u32, width: u32, columns: &core::ops::Range<usize>) -> core::ops::Range<usize> {
    let start = usize::try_from(u64::from(y).saturating_mul(u64::from(width))).unwrap_or(usize::MAX);
    start.saturating_add(columns.start)..start.saturating_add(columns.end)
}

/// A one-bit picture: a DRCS character's or a fill mask's shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mask {
    width: u32,
    height: u32,
    bits: Vec<bool>,
}

impl Mask {
    /// The memory the bitmap holds beyond the structure (TODO-6854).
    pub(crate) fn heap_bytes(&self) -> usize {
        crate::limits::vector_bytes(&self.bits)
    }

    /// An empty mask; sides are at least one pixel.
    pub(crate) fn new(width: u32, height: u32) -> Self {
        let width = width.clamp(1, MAX_CANVAS_SIDE);
        let height = height.clamp(1, MAX_CANVAS_SIDE);
        let count = usize::try_from(u64::from(width).saturating_mul(u64::from(height))).unwrap_or(0);
        Self { width, height, bits: vec![false; count] }
    }

    /// Whether (`x`, `y`) from the top left is set; false outside.
    pub(crate) fn bit(&self, x: i64, y: i64) -> bool {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else { return false };
        if x >= self.width || y >= self.height {
            return false;
        }
        let index = u64::from(y).saturating_mul(u64::from(self.width)).saturating_add(u64::from(x));
        usize::try_from(index).ok().and_then(|index| self.bits.get(index)).copied().unwrap_or(false)
    }

    /// Width in pixels.
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    /// Clears every bit.
    pub(crate) fn clear(&mut self) {
        self.bits.fill(false);
    }
}

/// The pixels drawing may write on a surface, in its own pixels, both corners included: the
/// whole surface, or the rectangle an object is being repainted in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Clip {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

/// Anything drawing can land on.
pub(crate) trait Surface {
    /// Width in pixels.
    fn width(&self) -> i32;
    /// Height in pixels.
    fn height(&self) -> i32;
    /// Pixels per unit along x, as a fraction.
    fn scale_x(&self) -> (i64, i64);
    /// Pixels per unit along y, as a fraction.
    fn scale_y(&self) -> (i64, i64);
    /// How much of the unit screen's height the surface shows: where the display's top is for
    /// the terminal's home position, text area and resets (DEC-7716 item 3).
    fn view(&self) -> UnitScreenView;
    /// Sub-pixels every unit-screen point is moved by before it is rounded to a pixel, across
    /// and down: an object's move (ANIM-11), nothing elsewhere.
    fn subpixel_shift(&self) -> (i64, i64) {
        (0, 0)
    }
    /// Sets a pixel, counted from the top left; outside is ignored.
    fn put(&mut self, x: i32, y: i32, entry: u8);
    /// A pixel's value.
    fn get(&self, x: i32, y: i32) -> Option<u8>;
    /// Pays for `units` of drawing work, the pixels about to be visited, before they are
    /// visited; false when the allowance is spent, and the work is then not done (TODO-6844).
    /// Drawing straight onto a surface is free: a terminal draws through a
    /// [`crate::work::Metered`] one.
    fn spend(&mut self, _units: u64) -> bool {
        true
    }
    /// Whether pixels written are kept. A surface that keeps none (a validator's) is paid for
    /// every pixel a drawing would visit, the same as a canvas of its size, but the drawing
    /// routines pass over the visiting itself.
    fn keeps_pixels(&self) -> bool {
        true
    }
    /// The pixels a drawing may write: the whole surface unless only part of it is being
    /// repainted. A pixel outside it is never written, so the drawing routines visit and pay
    /// for only the pixels inside (ANIM-4: an object repainted in a small rectangle of damage
    /// costs that rectangle, not its whole drawing again).
    fn clip(&self) -> Clip {
        Clip { left: 0, top: 0, right: self.width().saturating_sub(1), bottom: self.height().saturating_sub(1) }
    }
    /// The first and last columns of row `row` a drawing may write, or `None` for none: within
    /// [`Surface::clip`], and narrower where only parts of it are being repainted.
    fn row_span(&self, row: i32) -> Option<(i32, i32)> {
        let clip = self.clip();
        (clip.top..=clip.bottom).contains(&row).then_some((clip.left, clip.right))
    }
    /// Sets every pixel (clear screen, and RESET's clearing of the display).
    fn fill_all(&mut self, entry: u8) {
        for y in 0..self.height() {
            for x in 0..self.width() {
                self.put(x, y, entry);
            }
        }
    }
}

/// An object's view of the picture it is composed into (animation.md ANIM-11): the whole
/// picture's geometry, every point moved by a translation in sub-pixels and every pixel written
/// only inside a rectangle.
/// It reads nothing back, so that what an object draws never depends on what lies outside the
/// rectangle being repainted, and a damage repaint equals a whole one (ANIM-4).
pub(crate) struct Window<'a> {
    canvas: &'a mut Canvas,
    /// The move across and down, in sub-pixels of the canvas ([`raster_shift`]).
    shift: (i64, i64),
    /// The rectangle holding every area.
    clip: Rect,
    /// The rectangles of the canvas being repainted, inside `clip`, which do not overlap: only
    /// their pixels are written.
    areas: &'a [Rect],
    /// The area the last pixel written fell in, tried first: a drawing writes runs of pixels,
    /// and finding a pixel's area among them all for each pixel was a fifth of the Reef Minute
    /// page's composing time (TODO-8190, December 2026).
    last: usize,
    /// [`Surface::clip`], which every primitive asks for, worked out once.
    drawing_clip: Clip,
    /// Where the pixels written are recorded for the object cache, if they are (DEC-8196).
    recording: Option<Recording<'a>>,
}

/// The pixels a window writes inside `rect`, recorded into `pixels`: the colour-map address of
/// each pixel of the rectangle, row by row from its top left, then a bit for each, set where a
/// pixel was written (the object cache's entry, DEC-8196).
struct Recording<'a> {
    rect: Rect,
    /// An address for each pixel of `rect`.
    addresses: &'a mut [u8],
    /// A bit for each pixel of `rect`.
    written: &'a mut [u8],
}

impl Recording<'_> {
    /// Notes that (`x`, `y`) was set to `entry`.
    fn note(&mut self, x: u32, y: u32, entry: u8) {
        if !self.rect.contains(x, y) {
            return;
        }
        let (across, down) = (x.saturating_sub(self.rect.x), y.saturating_sub(self.rect.y));
        let index = u64::from(down).saturating_mul(u64::from(self.rect.width)).saturating_add(u64::from(across));
        let Ok(index) = usize::try_from(index) else { return };
        if let Some(address) = self.addresses.get_mut(index) {
            *address = entry;
        }
        if let Some(bits) = self.written.get_mut(index / BYTE_BITS) {
            *bits |= bit_of(index);
        }
    }

    /// Notes that every pixel of `area` was set to `entry`.
    fn note_area(&mut self, area: Rect, entry: u8) {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                self.note(x, y, entry);
            }
        }
    }
}

/// The bits of a byte, for the object cache's bit for each pixel.
const BYTE_BITS: usize = u8::BITS as usize;

/// The bit of its byte that pixel `index` of a recording has.
fn bit_of(index: usize) -> u8 {
    1u8.wrapping_shl(u32::try_from(index % BYTE_BITS).unwrap_or(0))
}

impl<'a> Window<'a> {
    /// An object's window onto `canvas`, its drawing moved by `shift`, writing only inside
    /// `areas`, which `clip` holds.
    pub(crate) fn new(canvas: &'a mut Canvas, shift: (i64, i64), clip: Rect, areas: &'a [Rect]) -> Self {
        let drawing_clip = drawing_clip(canvas, clip);
        Self { canvas, shift, clip, areas, last: 0, drawing_clip, recording: None }
    }

    /// The same window, recording into `pixels` what it writes inside `rect`
    /// ([`crate::terminal::object_cache`]): `pixels` holds an address for each pixel of `rect`,
    /// then a bit for each, cleared.
    pub(crate) fn recording(mut self, rect: Rect, pixels: &'a mut [u8]) -> Self {
        let count = usize::try_from(rect.area()).unwrap_or(usize::MAX);
        let (addresses, written) = pixels.split_at_mut(count.min(pixels.len()));
        self.recording = Some(Recording { rect, addresses, written });
        self
    }
}

/// The drawing's pixels holding a canvas pixel of `clip`: a drawing pixel is a dot of `dot` by
/// `dot` canvas pixels ([`Canvas::dot_pixels`]).
fn drawing_clip(canvas: &Canvas, clip: Rect) -> Clip {
    let dot = canvas.dot;
    let within = |value: u32| i32::try_from(value.checked_div(dot).unwrap_or(value)).unwrap_or(i32::MAX);
    let whole = Clip {
        left: 0,
        top: 0,
        right: Surface::width(canvas).saturating_sub(1),
        bottom: Surface::height(canvas).saturating_sub(1),
    };
    Clip {
        left: within(clip.x).max(whole.left),
        top: within(clip.y).max(whole.top),
        right: within(clip.right().saturating_sub(1)).min(whole.right),
        bottom: within(clip.bottom().saturating_sub(1)).min(whole.bottom),
    }
}

impl Surface for Window<'_> {
    fn width(&self) -> i32 {
        Surface::width(self.canvas)
    }
    fn height(&self) -> i32 {
        Surface::height(self.canvas)
    }
    fn scale_x(&self) -> (i64, i64) {
        self.canvas.scale_x()
    }
    fn scale_y(&self) -> (i64, i64) {
        self.canvas.scale_y()
    }
    fn view(&self) -> UnitScreenView {
        self.canvas.view
    }
    fn subpixel_shift(&self) -> (i64, i64) {
        self.shift
    }
    fn put(&mut self, x: i32, y: i32, entry: u8) {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else { return };
        if self.canvas.dot == 1 {
            // A drawing pixel is a canvas pixel.
            if !self.clip.contains(x, y) {
                return;
            }
            if !self.areas.get(self.last).is_some_and(|area| area.contains(x, y)) {
                let Some(index) = self.areas.iter().position(|area| area.contains(x, y)) else { return };
                self.last = index;
            }
            self.canvas.set(x, y, entry);
            if let Some(recording) = &mut self.recording {
                recording.note(x, y, entry);
            }
            return;
        }
        for (column, row) in self.canvas.dot_pixels(x, y) {
            if self.clip.contains(column, row) && self.areas.iter().any(|area| area.contains(column, row)) {
                self.canvas.set(column, row, entry);
                if let Some(recording) = &mut self.recording {
                    recording.note(column, row, entry);
                }
            }
        }
    }
    fn get(&self, _x: i32, _y: i32) -> Option<u8> {
        None
    }
    /// The drawing's pixels holding a canvas pixel of the rectangle ([`drawing_clip`]).
    fn clip(&self) -> Clip {
        self.drawing_clip
    }
    /// The columns of the areas row `row` crosses, from the leftmost to the rightmost.
    fn row_span(&self, row: i32) -> Option<(i32, i32)> {
        let clip = Surface::clip(self);
        if !(clip.top..=clip.bottom).contains(&row) {
            return None;
        }
        let dot = self.canvas.dot;
        let to_canvas = |value: i32| u32::try_from(value).unwrap_or(0).saturating_mul(dot.max(1));
        let within = |value: u32| i32::try_from(value.checked_div(dot).unwrap_or(value)).unwrap_or(i32::MAX);
        // The drawing's row covers canvas rows from `first` for one dot.
        let first = to_canvas(row);
        let last = first.saturating_add(dot.max(1)).saturating_sub(1);
        let crossed = self.areas.iter().filter(|area| area.y <= last && first < area.bottom());
        let (left, right) = crossed.fold(None, |span: Option<(u32, u32)>, area| {
            let (left, right) = (area.x, area.right().saturating_sub(1));
            Some(span.map_or((left, right), |(from, to)| (from.min(left), to.max(right))))
        })?;
        Some((within(left).max(clip.left), within(right).min(clip.right)))
    }
    fn fill_all(&mut self, entry: u8) {
        // Only the rectangle can be written, so only it is visited: an object's clear screen
        // costs its rectangle and not the picture.
        for area in self.areas {
            self.canvas.fill_rect(*area, entry);
            if let Some(recording) = &mut self.recording {
                recording.note_area(*area, entry);
            }
        }
    }
}

impl Canvas {
    /// The canvas pixels of the drawing's pixel (`x`, `y`): itself, or on a whole multiple of
    /// the receiver's canvas the k by k pixels of that raster dot ([`dot_scale`]).
    fn dot_pixels(&self, x: u32, y: u32) -> impl Iterator<Item = (u32, u32)> + use<> {
        let dot = self.dot;
        let (left, top) = (x.saturating_mul(dot), y.saturating_mul(dot));
        (0..dot)
            .flat_map(move |down| (0..dot).map(move |across| (left.saturating_add(across), top.saturating_add(down))))
    }
}

/// The renderer draws on a canvas in the drawing's pixels: the canvas's own, or on a whole
/// multiple of the receiver's canvas the raster's dots, each written as k by k pixels
/// ([`dot_scale`], `docs/naplps-raster.md` RAS-3).
impl Surface for Canvas {
    fn width(&self) -> i32 {
        i32::try_from(self.width.checked_div(self.dot).unwrap_or(self.width)).unwrap_or(i32::MAX)
    }
    fn height(&self) -> i32 {
        i32::try_from(self.height.checked_div(self.dot).unwrap_or(self.height)).unwrap_or(i32::MAX)
    }
    fn scale_x(&self) -> (i64, i64) {
        (i64::from(Surface::width(self)), 1)
    }
    fn scale_y(&self) -> (i64, i64) {
        view_scale_y(Surface::height(self), self.view)
    }
    fn view(&self) -> UnitScreenView {
        self.view
    }
    fn put(&mut self, x: i32, y: i32, entry: u8) {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else { return };
        if self.dot == 1 {
            self.set(x, y, entry);
            return;
        }
        for (column, row) in self.dot_pixels(x, y) {
            self.set(column, row, entry);
        }
    }
    fn get(&self, x: i32, y: i32) -> Option<u8> {
        let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
        self.pixel(x.saturating_mul(self.dot), y.saturating_mul(self.dot))
    }
}

/// A mask as a drawing surface: the unit screen's larger extent fills its larger side; anything
/// drawn in nominal black (address 0) clears, anything else sets (section 5.6, Dillon, DEF DRCS).
pub(crate) struct MaskSurface<'a> {
    pub(crate) mask: &'a mut Mask,
    pub(crate) per_unit: u32,
}

impl Surface for MaskSurface<'_> {
    fn width(&self) -> i32 {
        i32::try_from(self.mask.width).unwrap_or(i32::MAX)
    }
    fn height(&self) -> i32 {
        i32::try_from(self.mask.height).unwrap_or(i32::MAX)
    }
    fn scale_x(&self) -> (i64, i64) {
        (i64::from(self.per_unit), 1)
    }
    fn scale_y(&self) -> (i64, i64) {
        (i64::from(self.per_unit), 1)
    }
    fn view(&self) -> UnitScreenView {
        // A mask's scale is square and no stream is read onto it; the view names nothing here.
        UnitScreenView::NEOTELETEXT
    }
    fn put(&mut self, x: i32, y: i32, entry: u8) {
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else { return };
        if x >= self.mask.width || y >= self.mask.height {
            return;
        }
        let index = u64::from(y).saturating_mul(u64::from(self.mask.width)).saturating_add(u64::from(x));
        if let Some(bit) = usize::try_from(index).ok().and_then(|index| self.mask.bits.get_mut(index)) {
            *bit = entry != 0;
        }
    }
    fn get(&self, x: i32, y: i32) -> Option<u8> {
        let x = u32::try_from(x).ok()?;
        let y = u32::try_from(y).ok()?;
        if x >= self.mask.width || y >= self.mask.height {
            return None;
        }
        Some(u8::from(self.mask.bit(i64::from(x), i64::from(y))))
    }
}

/// Pixels per unit along y of a surface `height` pixels high showing `view`: the shown share of
/// the unit screen's height spans the height.
pub(crate) fn view_scale_y(height: i32, view: UnitScreenView) -> (i64, i64) {
    let (numerator, denominator) = view.height();
    (i64::from(height).saturating_mul(denominator), numerator)
}

/// The pixel nearest a unit-screen point: PP3 rounds coordinates to the nearest pixel (a corner
/// at 0.40771, 0.33350 of a 640 x 480 screen lands on column 261 and line 274, measured against
/// the oracle's captures).
pub(crate) fn pixel_of(surface: &dyn Surface, point: Point) -> (i32, i32) {
    let (x, y) = subpixel_of(surface, point);
    let half = SUBPIXELS / 2;
    let column = x.saturating_add(half).div_euclid(SUBPIXELS);
    let row = y.saturating_add(half).div_euclid(SUBPIXELS);
    (i32::try_from(column).unwrap_or(i32::MAX), i32::try_from(row).unwrap_or(i32::MAX))
}

/// A unit-screen point in sub-pixels from the top left (x right, y down), with pixel (i, j)'s
/// centre at (i, j) x [`SUBPIXELS`].
pub(crate) fn subpixel_of(surface: &dyn Surface, point: Point) -> (i64, i64) {
    let (xn, xd) = surface.scale_x();
    let (yn, yd) = surface.scale_y();
    let one = i64::from(crate::fixed::ONE);
    let (shift_x, shift_y) = surface.subpixel_shift();
    let x = scale(i64::from(point.x), xn.saturating_mul(SUBPIXELS), xd.saturating_mul(one)).saturating_add(shift_x);
    let bottom = i64::from(surface.height()).saturating_sub(1).saturating_mul(SUBPIXELS);
    let y = bottom
        .saturating_sub(scale(i64::from(point.y), yn.saturating_mul(SUBPIXELS), yd.saturating_mul(one)))
        .saturating_add(shift_y);
    (x, y)
}
