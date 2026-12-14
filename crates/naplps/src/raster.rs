//! Drawing primitives: the logical pel as a brush, line textures, fills and arcs (ANSI
//! X3.110-1983 sections 5.3.2.2.6, 5.3.2.4 and 5.3.3).

use alloc::vec::Vec;

use crate::fixed::{Point, to_pixels_up_at};
use crate::limits::MAX_VERTICES;
use crate::surface::{Mask, SUBPIXELS, Surface, pixel_of, subpixel_of};
use crate::work::span;

/// Line textures (section 5.3.2.4.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineTexture {
    /// Solid, the default.
    #[default]
    Solid,
    /// One pel on, one off.
    Dotted,
    /// Three pels on, three off (section 5.3.2.4.2: the dash and the inter-dash spacing are
    /// three pels).
    Dashed,
    /// Three on, one off, one on, one off.
    DotDash,
}

/// Fill patterns (section 5.3.2.4.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FillPattern {
    /// Solid, the default.
    #[default]
    Solid,
    /// Vertical lines one pel wide, one pel apart.
    Vertical,
    /// Horizontal lines one pel high, one pel apart.
    Horizontal,
    /// Both.
    Cross,
    /// Programmable mask A to D (0 to 3).
    Mask(u8),
}

/// The attributes drawing uses.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Style {
    /// The drawing colour's address.
    pub(crate) colour: u8,
    /// The background colour's address in colour mode 2.
    pub(crate) background: Option<u8>,
    /// Nominal black's address.
    pub(crate) black: u8,
    /// The logical pel, signed (section 5.3.2.2.6).
    pub(crate) pel: Point,
    pub(crate) line: LineTexture,
    pub(crate) fill: FillPattern,
    /// Whether filled objects are outlined (highlight, section 5.3.2.4.3).
    pub(crate) highlight: bool,
    /// The programmable mask size (section 5.3.2.4.5).
    pub(crate) mask_size: Point,
}

/// The four programmable masks.
pub(crate) type Masks = [Option<Mask>; crate::limits::TEXTURE_MASKS];

/// Pel width and height in pixels: rounded up, at least one (section 5.3.2.2.6).
fn pel_pixels(surface: &dyn Surface, pel: Point) -> (i32, i32) {
    let (xn, xd) = surface.scale_x();
    let (yn, yd) = surface.scale_y();
    let width = to_pixels_up_at(pel.x, xn, xd).max(1);
    let height = to_pixels_up_at(pel.y, yn, yd).max(1);
    (width, height)
}

/// Hatch band width and height in pixels: the pel rounded to the nearest pixel, at least one.
/// PP3's cross-hatching with a 1/256 pel on a 640 x 480 screen has bands 3 pixels wide (2.5
/// rounded) and 2 high (2.4 rounded), registered from the left edge and the bottom line, matching
/// its every pixel; the brush itself rounds up.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn hatch_pixels(surface: &dyn Surface, pel: Point) -> (i32, i32) {
    let (xn, xd) = surface.scale_x();
    let (yn, yd) = surface.scale_y();
    let one = i64::from(crate::fixed::ONE);
    let round = |length: i64, numerator: i64, denominator: i64| {
        let whole = denominator.saturating_mul(one).max(1);
        let pixels = length.saturating_abs().saturating_mul(numerator).saturating_add(whole / 2) / whole;
        i32::try_from(pixels.max(1)).unwrap_or(1)
    };
    (round(i64::from(pel.x), xn, xd), round(i64::from(pel.y), yn, yd))
}

/// Stamps the logical pel whose drawing point is at pixel (`x`, `y`): it extends right for a
/// positive width and left for a negative one, up for a positive height and down for a negative
/// one, so the drawing point is the pel's corner named by the signs. False when the work it
/// visits, one for the stamp and one for each pixel on the surface, could not be paid for.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
pub(crate) fn stamp(surface: &mut dyn Surface, style: &Style, x: i32, y: i32, entry: u8) -> bool {
    let (width, height) = pel_pixels(surface, style.pel);
    let (x0, x1) = if style.pel.x >= 0 { (x, x.saturating_add(width - 1)) } else { (x.saturating_sub(width - 1), x) };
    let (y0, y1) = if style.pel.y >= 0 { (y.saturating_sub(height - 1), y) } else { (y, y.saturating_add(height - 1)) };
    let clip = surface.clip();
    let (x0, x1) = (x0.max(clip.left), x1.min(clip.right));
    let (y0, y1) = (y0.max(clip.top), y1.min(clip.bottom));
    let pixels = span(x0.into(), x1.into()).saturating_mul(span(y0.into(), y1.into()));
    if !surface.spend(pixels.saturating_add(1)) {
        return false;
    }
    if surface.keeps_pixels() {
        for row in y0..=y1 {
            for column in x0..=x1 {
                surface.put(column, row, entry);
            }
        }
    }
    true
}

/// A point: one logical pel in the drawing colour (section 5.3.3.1).
pub(crate) fn point(surface: &mut dyn Surface, style: &Style, at: Point) {
    let (x, y) = pixel_of(surface, at);
    let _ = stamp(surface, style, x, y, style.colour);
}

/// Whether the pel is stamped at step `index` of a textured line; `unit` is the pel's length
/// along the line in pixels. Each stamp covers `unit` pixels, so a run of n pels is stamped at
/// its first n x unit - (unit - 1) steps: a dot and the space after it are one pel each, a dash
/// and the space after it three pels each, and dot-dash is a dash, a space, a dot and a space
/// (section 5.3.2.4.2, Table 12).
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn texture_on(texture: LineTexture, index: i64, unit: i64) -> bool {
    let unit = unit.max(1);
    let run = |pels: i64| pels * unit - (unit - 1);
    match texture {
        LineTexture::Solid => true,
        LineTexture::Dotted => index % (2 * unit) < run(1),
        LineTexture::Dashed => index % (6 * unit) < run(3),
        LineTexture::DotDash => {
            let at = index % (6 * unit);
            at < run(3) || (4 * unit..4 * unit + run(1)).contains(&at)
        }
    }
}

/// A line from `from` to `to` with the pel as brush and the line texture; gaps take the
/// background colour in colour mode 2 and are left alone otherwise; both ends are always drawn
/// (section 5.3.2.4.2). `solid` forces a solid line (outlines of filled objects). False when its
/// work could not all be paid for, and it stopped there.
pub(crate) fn line(surface: &mut dyn Surface, style: &Style, from: Point, to: Point, entry: u8, solid: bool) -> bool {
    let (x0, y0) = pixel_of(surface, from);
    let (x1, y1) = pixel_of(surface, to);
    let dx = i64::from(x1).saturating_sub(i64::from(x0));
    let dy = i64::from(y1).saturating_sub(i64::from(y0));
    let steps = dx.abs().max(dy.abs());
    let (pel_w, pel_h) = pel_pixels(surface, style.pel);
    // Section 5.3.2.4.2: "If logical pel size dx = 0, all nonvertical lines are solid. If logical
    // pel size dy = 0, all nonhorizontal lines are solid."
    let x_major = dx.abs() >= dy.abs();
    let textured =
        !solid && style.line != LineTexture::Solid && if x_major { style.pel.x != 0 } else { style.pel.y != 0 };
    let unit = i64::from(if x_major { pel_w } else { pel_h });
    for index in 0..=steps {
        let x = i64::from(x0).saturating_add(super_div(dx.saturating_mul(index), steps));
        let y = i64::from(y0).saturating_add(super_div(dy.saturating_mul(index), steps));
        let (x, y) = (clamp_i32(x), clamp_i32(y));
        let end = index == 0 || index == steps;
        let paid = if !textured || end || texture_on(style.line, index, unit) {
            stamp(surface, style, x, y, entry)
        } else if let Some(background) = style.background {
            stamp(surface, style, x, y, background)
        } else {
            // A gap left alone is still a step walked.
            surface.spend(1)
        };
        if !paid {
            return false;
        }
    }
    true
}

/// `numerator / denominator` rounded to nearest, zero for a zero denominator.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn super_div(numerator: i64, denominator: i64) -> i64 {
    if denominator == 0 {
        return 0;
    }
    let half = denominator.abs() / 2;
    let adjusted = if numerator >= 0 { numerator.saturating_add(half) } else { numerator.saturating_sub(half) };
    adjusted / denominator
}

fn clamp_i32(value: i64) -> i32 {
    i32::try_from(value.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0)
}

/// Lines through the points in order; `closed` joins the last to the first.
pub(crate) fn polyline(
    surface: &mut dyn Surface,
    style: &Style,
    points: &[Point],
    closed: bool,
    entry: u8,
    solid: bool,
) {
    for pair in points.windows(2) {
        if let [a, b] = pair
            && !line(surface, style, *a, *b, entry, solid)
        {
            return;
        }
    }
    if closed
        && points.len() > 2
        && let (Some(first), Some(last)) = (points.first(), points.last())
    {
        let _ = line(surface, style, *last, *first, entry, solid);
    }
}

/// A fill's colours over one shape (section 5.3.2.4.4): hatching is one pel wide and one pel
/// apart, registered to the screen origin; a mask is scaled to the mask size and tiled from the
/// origin; mask bits that are clear, and hatching gaps, take the background colour in mode 2 and
/// are left alone otherwise.
///
/// What depends only on the surface and the attributes (the hatch bands, the mask's size in
/// pixels, the pel brush) is worked out once for the shape: worked out again for every pixel,
/// with its divisions and the surface's scale, it was a third of the time the Reef Minute
/// page's objects took to draw (December 2026).
pub(crate) struct Fill<'a> {
    style: &'a Style,
    /// The pattern in force, with the mask it names when it names one.
    pattern: Pattern<'a>,
    /// The surface's last line, from which hatching is registered.
    last_line: i32,
    /// The pel brush's width and height in pixels ([`pel_pixels`]), with which edges are stroked.
    brush: (i32, i32),
    /// For a mask pattern, the mask's column for each pixel column of one tile, mirrored when the
    /// mask is, so that a row is coloured without dividing for each pixel (TODO-8188).
    mask_columns: Vec<u32>,
}

/// What a fill draws each pixel by.
enum Pattern<'a> {
    /// Every pixel in the drawing colour: solid, or a hatch with a zero pel.
    Solid,
    /// Hatching in bands of these pixels across and down.
    Vertical(i32),
    Horizontal(i32),
    Cross(i32, i32),
    /// A programmable mask scaled to this many pixels across and down, mirrored when the mask
    /// size's sign is negative.
    Mask {
        mask: &'a Mask,
        width: i64,
        height: i64,
        mirror_x: bool,
        mirror_y: bool,
    },
    /// A mask that is not defined: the background colour, or nothing.
    Undefined,
}

impl<'a> Fill<'a> {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; no operation here can overflow"
    )]
    pub(crate) fn new(surface: &dyn Surface, style: &'a Style, masks: &'a Masks) -> Self {
        let (pel_w, pel_h) = hatch_pixels(surface, style.pel);
        // Section 5.3.2.4.4: "if the logical pel size is (0,0), solid texture patterns will
        // always be drawn" for the predefined patterns.
        let zero_pel = style.pel.x == 0 && style.pel.y == 0;
        let pattern = match style.fill {
            FillPattern::Solid => Pattern::Solid,
            FillPattern::Vertical | FillPattern::Horizontal | FillPattern::Cross if zero_pel => Pattern::Solid,
            FillPattern::Vertical => Pattern::Vertical(pel_w),
            FillPattern::Horizontal => Pattern::Horizontal(pel_h),
            FillPattern::Cross => Pattern::Cross(pel_w, pel_h),
            FillPattern::Mask(index) => match masks.get(usize::from(index)) {
                Some(Some(mask)) => {
                    let (xn, xd) = surface.scale_x();
                    let (yn, yd) = surface.scale_y();
                    Pattern::Mask {
                        mask,
                        width: i64::from(to_pixels_up_at(style.mask_size.x, xn, xd).max(1)),
                        height: i64::from(to_pixels_up_at(style.mask_size.y, yn, yd).max(1)),
                        mirror_x: style.mask_size.x < 0,
                        mirror_y: style.mask_size.y < 0,
                    }
                }
                _ => Pattern::Undefined,
            },
        };
        let mask_columns = match pattern {
            Pattern::Mask { mask, width, mirror_x, .. } => (0..width)
                .map(|mx| {
                    let mx = if mirror_x { width - 1 - mx } else { mx };
                    u32::try_from(mx.saturating_mul(i64::from(mask.width())) / width).unwrap_or(u32::MAX)
                })
                .collect(),
            _ => Vec::new(),
        };
        Self {
            style,
            pattern,
            last_line: surface.height().saturating_sub(1),
            brush: pel_pixels(surface, style.pel),
            mask_columns,
        }
    }

    /// Gives `put` the colour of each pixel from `x0` to `x1` of row `y` that [`Fill::colour`]
    /// gives one, the same colours, with what depends on the row worked out once and the bands
    /// and mask columns stepped along it rather than divided for each pixel: the divisions of
    /// `colour` were a sixth of the Reef Minute page's composing time (TODO-8188, December 2026).
    /// Hatching registered from a column left of the surface takes `colour` itself, since its
    /// bands are counted from column 0 by truncating division.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: columns and rows are within 2^27, band and mask sizes at least one, and a band or tile counter never passes its size"
    )]
    pub(crate) fn row(&self, y: i32, x0: i32, x1: i32, mut put: impl FnMut(i32, u8)) {
        if x0 > x1 {
            return;
        }
        let from_bottom = self.last_line.saturating_sub(y);
        let pick = |on: bool| if on { Some(self.style.colour) } else { self.style.background };
        match self.pattern {
            Pattern::Solid => {
                for x in x0..=x1 {
                    put(x, self.style.colour);
                }
            }
            Pattern::Undefined => {
                if let Some(entry) = self.style.background {
                    for x in x0..=x1 {
                        put(x, entry);
                    }
                }
            }
            Pattern::Horizontal(pel_h) => {
                if let Some(entry) = pick((from_bottom / pel_h) % 2 == 0) {
                    for x in x0..=x1 {
                        put(x, entry);
                    }
                }
            }
            Pattern::Vertical(_) | Pattern::Cross(..) if x0 < 0 => {
                for x in x0..=x1 {
                    if let Some(entry) = self.colour(x, y) {
                        put(x, entry);
                    }
                }
            }
            Pattern::Vertical(pel_w) | Pattern::Cross(pel_w, _) => {
                let row_on = match self.pattern {
                    Pattern::Cross(_, pel_h) => (from_bottom / pel_h) % 2 == 0,
                    _ => false,
                };
                let (mut band, mut within) = (x0 / pel_w, x0 % pel_w);
                for x in x0..=x1 {
                    if let Some(entry) = pick(row_on || band % 2 == 0) {
                        put(x, entry);
                    }
                    within += 1;
                    if within == pel_w {
                        within = 0;
                        band += 1;
                    }
                }
            }
            Pattern::Mask { mask, width, height, mirror_y, .. } => {
                let mut my = i64::from(from_bottom).rem_euclid(height);
                if mirror_y {
                    my = height - 1 - my;
                }
                let by = i64::from(mask.height()) - 1 - my.saturating_mul(i64::from(mask.height())) / height;
                let mut mx = usize::try_from(i64::from(x0).rem_euclid(width)).unwrap_or(0);
                for x in x0..=x1 {
                    let bx = self.mask_columns.get(mx).copied().unwrap_or(u32::MAX);
                    if let Some(entry) = pick(mask.bit(i64::from(bx), by)) {
                        put(x, entry);
                    }
                    mx += 1;
                    if mx == self.mask_columns.len() {
                        mx = 0;
                    }
                }
            }
        }
    }

    /// The colour the fill gives the pixel at (`x`, `y`), if any.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; band and mask sizes are at least one; no operation here can overflow"
    )]
    pub(crate) fn colour(&self, x: i32, y: i32) -> Option<u8> {
        let from_bottom = self.last_line.saturating_sub(y);
        let on = match self.pattern {
            Pattern::Solid => true,
            Pattern::Vertical(pel_w) => (x / pel_w) % 2 == 0,
            Pattern::Horizontal(pel_h) => (from_bottom / pel_h) % 2 == 0,
            Pattern::Cross(pel_w, pel_h) => (x / pel_w) % 2 == 0 || (from_bottom / pel_h) % 2 == 0,
            Pattern::Undefined => return self.style.background,
            Pattern::Mask { mask, width, height, mirror_x, mirror_y } => {
                let mut mx = i64::from(x).rem_euclid(width);
                let mut my = i64::from(from_bottom).rem_euclid(height);
                if mirror_x {
                    mx = width - 1 - mx;
                }
                if mirror_y {
                    my = height - 1 - my;
                }
                let bx = mx.saturating_mul(i64::from(mask.width())) / width;
                let by = i64::from(mask.height()) - 1 - my.saturating_mul(i64::from(mask.height())) / height;
                mask.bit(bx, by)
            }
        };
        if on { Some(self.style.colour) } else { self.style.background }
    }
}

/// The outline colour of a filled object: black in modes 0 and 1, the background in mode 2
/// (Dillon, TEXTURE).
pub(crate) fn outline_colour(style: &Style) -> u8 {
    style.background.unwrap_or(style.black)
}

/// A filled polygon by the even-odd rule at pixel centres, then its outline if highlighting.
pub(crate) fn polygon_filled(surface: &mut dyn Surface, style: &Style, masks: &Masks, points: &[Point]) {
    let points = points.get(..points.len().min(MAX_VERTICES)).unwrap_or(&[]);
    let vertices: Vec<(i64, i64)> = points.iter().map(|point| subpixel_of(surface, *point)).collect();
    let fill = Fill::new(surface, style, masks);
    if !fill_scanlines(surface, &fill, &vertices, &|_, _| true) {
        return;
    }
    // PP3 strokes a filled object's edge with the logical pel in the fill's own colours, so a
    // fill reaches pel - 1 pixels further right and up (a 3-pixel pel: filled rectangles end 3
    // pixels right of and above the corner's pixel, measured against the oracle's captures).
    if fill_edge(surface, &fill, points, true) && style.highlight {
        polyline(surface, style, points, true, outline_colour(style), true);
    }
}

/// Strokes the edge through `points` with the pel, each pixel in the fill's colour there. False
/// when its work could not all be paid for.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn fill_edge(surface: &mut dyn Surface, fill: &Fill<'_>, points: &[Point], closed: bool) -> bool {
    let count = points.len();
    let segments = if closed { count } else { count.saturating_sub(1) };
    for index in 0..segments {
        let (Some(from), Some(to)) = (points.get(index), points.get((index + 1) % count.max(1))) else { continue };
        let (x0, y0) = pixel_of(surface, *from);
        let (x1, y1) = pixel_of(surface, *to);
        let dx = i64::from(x1) - i64::from(x0);
        let dy = i64::from(y1) - i64::from(y0);
        let steps = dx.abs().max(dy.abs());
        for step in 0..=steps {
            let x = clamp_i32(i64::from(x0) + super_div(dx * step, steps));
            let y = clamp_i32(i64::from(y0) + super_div(dy * step, steps));
            if !stamp_fill(surface, fill, x, y) {
                return false;
            }
        }
    }
    true
}

/// Stamps the pel at a pixel with the fill's colour at each covered pixel; paid for as
/// [`stamp`] is.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn stamp_fill(surface: &mut dyn Surface, fill: &Fill<'_>, x: i32, y: i32) -> bool {
    let (width, height) = fill.brush;
    let pel = fill.style.pel;
    let (x0, x1) = if pel.x >= 0 { (x, x.saturating_add(width - 1)) } else { (x.saturating_sub(width - 1), x) };
    let (y0, y1) = if pel.y >= 0 { (y.saturating_sub(height - 1), y) } else { (y, y.saturating_add(height - 1)) };
    let clip = surface.clip();
    let (x0, x1) = (x0.max(clip.left), x1.min(clip.right));
    let (y0, y1) = (y0.max(clip.top), y1.min(clip.bottom));
    let pixels = span(x0.into(), x1.into()).saturating_mul(span(y0.into(), y1.into()));
    if !surface.spend(pixels.saturating_add(1)) {
        return false;
    }
    if surface.keeps_pixels() {
        for row in y0..=y1 {
            fill.row(row, x0, x1, |column, entry| surface.put(column, row, entry));
        }
    }
    true
}

/// Fills the even-odd interior of `vertices` (sub-pixels), restricted by `keep`. Each row pays
/// for its crossings, one for each edge, and each span for its pixels; false when that could
/// not be paid for.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn fill_scanlines(
    surface: &mut dyn Surface,
    fill: &Fill<'_>,
    vertices: &[(i64, i64)],
    keep: &dyn Fn(i64, i64) -> bool,
) -> bool {
    if vertices.len() < 3 {
        return true;
    }
    let edges = u64::try_from(vertices.len()).unwrap_or(u64::MAX);
    let top = vertices.iter().map(|v| v.1).min().unwrap_or(0).div_euclid(SUBPIXELS);
    let bottom = vertices.iter().map(|v| v.1).max().unwrap_or(0).div_euclid(SUBPIXELS).saturating_add(1);
    // Only the rows and columns the surface may write are visited and paid for.
    let clip = surface.clip();
    let top = i32::try_from(top.max(i64::from(clip.top))).unwrap_or(0);
    let bottom = i32::try_from(bottom.min(i64::from(clip.bottom))).unwrap_or(0);
    let half = 0; // pixel centres sit on whole multiples of SUBPIXELS
    let mut crossings: Vec<i64> = Vec::new();
    for row in top..=bottom {
        let Some(open) = surface.row_span(row) else { continue };
        let centre = i64::from(row) * SUBPIXELS + half;
        if !surface.spend(edges) {
            return false;
        }
        crossings.clear();
        for (index, start) in vertices.iter().enumerate() {
            let end = vertices.get((index + 1) % vertices.len()).unwrap_or(start);
            let (x0, y0) = *start;
            let (x1, y1) = *end;
            if (y0 <= centre && centre < y1) || (y1 <= centre && centre < y0) {
                let x = x0 + (x1 - x0).saturating_mul(centre - y0) / (y1 - y0);
                crossings.push(x);
            }
        }
        crossings.sort_unstable();
        for pair in crossings.chunks(2) {
            if let [left, right] = pair {
                let first = (left + SUBPIXELS - 1).div_euclid(SUBPIXELS).max(i64::from(open.0));
                let last = (right - 1).div_euclid(SUBPIXELS).min(i64::from(open.1));
                if !surface.spend(span(first, last)) {
                    return false;
                }
                if !surface.keeps_pixels() {
                    continue;
                }
                let (first, last) = (i32::try_from(first).unwrap_or(0), i32::try_from(last).unwrap_or(-1));
                fill.row(row, first, last, |x, entry| {
                    if keep(i64::from(x) * SUBPIXELS + half, centre) {
                        surface.put(x, row, entry);
                    }
                });
            }
        }
    }
    true
}

/// The circle through three unit-screen points: centre and radius in units; `None` if collinear.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn circle(a: Point, b: Point, c: Point) -> Option<(Point, i64)> {
    let (ax, ay) = (i128::from(a.x), i128::from(a.y));
    let (bx, by) = (i128::from(b.x), i128::from(b.y));
    let (cx, cy) = (i128::from(c.x), i128::from(c.y));
    let d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d == 0 {
        return None;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    let radius = isqrt((ax - ux) * (ax - ux) + (ay - uy) * (ay - uy));
    Some((Point::new(i32::try_from(ux).ok()?, i32::try_from(uy).ok()?), i64::try_from(radius).ok()?))
}

/// Integer square root, rounded down; 0 for a value below zero.
///
/// The ellipse outline takes one for each column and row it walks, so its cost sets what a
/// circle costs. Newton's iteration from the value itself took about half the value's bit length
/// in 128-bit divisions, some forty for a circle of a hundred pixels, which made a circle's
/// outline cost tens of times the work it is paid for (the Reef Minute page of December 2026);
/// the library's root gives the same floor without dividing, in 64 bits when the value fits.
fn isqrt(value: i128) -> i128 {
    if value <= 0 {
        return 0;
    }
    match u64::try_from(value) {
        Ok(narrow) => i128::from(narrow.isqrt()),
        Err(_) => value.isqrt(),
    }
}

/// Which side of the line from `a` to `c` a point lies on: the sign of the cross product.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn side(a: (i64, i64), c: (i64, i64), q: (i64, i64)) -> i128 {
    let cross = i128::from(c.0 - a.0) * i128::from(q.1 - a.1) - i128::from(c.1 - a.1) * i128::from(q.0 - a.0);
    cross.signum()
}

/// A circle on the unit screen as an ellipse in sub-pixels: the two axes scale differently
/// (the unit screen's width spans the canvas, 25/32 of its height spans the canvas's height), so
/// a circle on the unit screen is wider than tall in pixels, as PP3 draws it (a circle of
/// diameter 0.35 is 225 pixels wide and 217 high on its 640 x 480 screen).
struct Ellipse {
    centre: (i64, i64),
    rx: i64,
    ry: i64,
}

impl Ellipse {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
    )]
    fn new(surface: &dyn Surface, centre: Point, radius: i64) -> Self {
        let (xn, xd) = surface.scale_x();
        let (yn, yd) = surface.scale_y();
        let one = i64::from(crate::fixed::ONE);
        let rx = crate::fixed::scale(radius, xn * SUBPIXELS, xd * one);
        let ry = crate::fixed::scale(radius, yn * SUBPIXELS, yd * one);
        // Whole pixels, as PP3 draws: the centre rounded to the nearest pixel and each radius
        // truncated (a radius of 111.9 pixels draws 111; measured against the oracle's circles).
        let (x, y) = subpixel_of(surface, centre);
        let round = |value: i64| value.saturating_add(SUBPIXELS / 2).div_euclid(SUBPIXELS).saturating_mul(SUBPIXELS);
        let whole = |value: i64| value.div_euclid(SUBPIXELS).max(1).saturating_mul(SUBPIXELS);
        Self { centre: (round(x), round(y)), rx: whole(rx), ry: whole(ry) }
    }

    /// Whether a sub-pixel position is inside or on the ellipse.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
    )]
    fn contains(&self, q: (i64, i64)) -> bool {
        let dx = i128::from(q.0 - self.centre.0) * i128::from(self.ry);
        let dy = i128::from(q.1 - self.centre.1) * i128::from(self.rx);
        let r = i128::from(self.rx) * i128::from(self.ry);
        dx * dx + dy * dy <= r * r
    }

    /// [`Ellipse::pixels`], paid for first by the columns and rows it walks, two pixels each:
    /// a circle far larger than the screen has as many, and none of them on it. With `reach`, a
    /// brush's width and height in pixels, only the columns and rows whose pixels' brush can
    /// reach the surface's clip are walked and paid for, so a curve repainted in a small
    /// rectangle costs that rectangle; without it (a textured outline, whose pattern runs from
    /// one end of the arc) every one. `None` when they could not be paid for.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
    )]
    fn paid_pixels(&self, surface: &mut dyn Surface, reach: Option<(i32, i32)>) -> Option<Vec<(i64, i64)>> {
        let (cx, cy) = self.centre;
        let mut columns = ((cx - self.rx).div_euclid(SUBPIXELS), (cx + self.rx).div_euclid(SUBPIXELS) + 1);
        let mut rows = ((cy - self.ry).div_euclid(SUBPIXELS), (cy + self.ry).div_euclid(SUBPIXELS) + 1);
        if let Some((width, height)) = reach {
            let clip = surface.clip();
            let (across, down) = (i64::from(width.max(1)) - 1, i64::from(height.max(1)) - 1);
            columns = (columns.0.max(i64::from(clip.left) - across), columns.1.min(i64::from(clip.right) + across));
            rows = (rows.0.max(i64::from(clip.top) - down), rows.1.min(i64::from(clip.bottom) + down));
        }
        let walked = span(columns.0, columns.1).saturating_add(span(rows.0, rows.1));
        surface.spend(walked.saturating_mul(2)).then(|| self.pixels(columns, rows))
    }

    /// The outline's pixels in the columns and rows given, first to last: for each column the
    /// top and bottom rows, and for each row the left and right columns, so the outline is
    /// connected at every slope.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
    )]
    fn pixels(&self, columns: (i64, i64), rows: (i64, i64)) -> Vec<(i64, i64)> {
        let mut pixels = Vec::new();
        let (cx, cy) = self.centre;
        let rx2 = i128::from(self.rx) * i128::from(self.rx);
        let ry2 = i128::from(self.ry) * i128::from(self.ry);
        let round = |value: i64| value.saturating_add(SUBPIXELS / 2).div_euclid(SUBPIXELS);
        for column in columns.0..=columns.1 {
            let dx = i128::from(column * SUBPIXELS - cx);
            if dx * dx > rx2 {
                continue;
            }
            let dy = isqrt(ry2 - dx * dx * ry2 / rx2.max(1));
            let dy = i64::try_from(dy).unwrap_or(0);
            pixels.push((column, round(cy - dy)));
            pixels.push((column, round(cy + dy)));
        }
        for row in rows.0..=rows.1 {
            let dy = i128::from(row * SUBPIXELS - cy);
            if dy * dy > ry2 {
                continue;
            }
            let dx = isqrt(rx2 - dy * dy * rx2 / ry2.max(1));
            let dx = i64::try_from(dx).unwrap_or(0);
            pixels.push((round(cx - dx), row));
            pixels.push((round(cx + dx), row));
        }
        pixels
    }
}

/// An arc from `start` through `middle` to `end` (section 5.3.3.3): the points of the circle
/// on `middle`'s side of the chord. `end` equal to `start` draws the whole circle with `start`
/// and `middle` as a diameter; collinear points draw a line from `start` to `end`. Filled, the
/// area between arc and chord is filled and the edge stroked; highlighting outlines the curve.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
pub(crate) fn arc(
    surface: &mut dyn Surface,
    style: &Style,
    masks: &Masks,
    start: Point,
    middle: Point,
    end: Point,
    filled: bool,
) {
    let full = start == end;
    let geometry = if full {
        let centre = Point::new(
            i32::try_from(i64::midpoint(i64::from(start.x), i64::from(middle.x))).unwrap_or(0),
            i32::try_from(i64::midpoint(i64::from(start.y), i64::from(middle.y))).unwrap_or(0),
        );
        let dx = i128::from(start.x) - i128::from(centre.x);
        let dy = i128::from(start.y) - i128::from(centre.y);
        i64::try_from(isqrt(dx * dx + dy * dy)).ok().map(|radius| (centre, radius))
    } else {
        circle(start, middle, end)
    };
    let Some((centre, radius)) = geometry else {
        let _ = line(surface, style, start, end, style.colour, false);
        return;
    };
    let ellipse = Ellipse::new(surface, centre, radius);
    let first = subpixel_of(surface, start);
    let through = subpixel_of(surface, middle);
    let last = subpixel_of(surface, end);
    let wanted = side(first, last, through);
    let on_arc = |point: (i64, i64)| full || side(first, last, point) == wanted;
    if filled {
        let colours = Fill::new(surface, style, masks);
        let clip = surface.clip();
        let top = ((ellipse.centre.1 - ellipse.ry).div_euclid(SUBPIXELS)).max(i64::from(clip.top));
        let bottom = ((ellipse.centre.1 + ellipse.ry).div_euclid(SUBPIXELS) + 1).min(i64::from(clip.bottom));
        let left = ((ellipse.centre.0 - ellipse.rx).div_euclid(SUBPIXELS)).max(i64::from(clip.left));
        let right = ((ellipse.centre.0 + ellipse.rx).div_euclid(SUBPIXELS) + 1).min(i64::from(clip.right));
        for row in top..=bottom {
            let Some(open) = surface.row_span(clamp_i32(row)) else { continue };
            let (left, right) = (left.max(i64::from(open.0)), right.min(i64::from(open.1)));
            if !surface.spend(span(left, right)) {
                return;
            }
            if !surface.keeps_pixels() {
                continue;
            }
            let y = clamp_i32(row);
            colours.row(y, clamp_i32(left), clamp_i32(right), |x, entry| {
                let centre = (i64::from(x) * SUBPIXELS, row * SUBPIXELS);
                if ellipse.contains(centre) && on_arc(centre) {
                    surface.put(x, y, entry);
                }
            });
        }
        let Some(pixels) = ellipse.paid_pixels(surface, Some(colours.brush)) else { return };
        for (x, y) in pixels {
            if on_arc((x * SUBPIXELS, y * SUBPIXELS)) && !stamp_fill(surface, &colours, clamp_i32(x), clamp_i32(y)) {
                return;
            }
        }
        if !full && !fill_edge(surface, &colours, &[start, end], false) {
            return;
        }
        if style.highlight {
            let brush = pel_pixels(surface, style.pel);
            let Some(pixels) = ellipse.paid_pixels(surface, Some(brush)) else { return };
            for (x, y) in pixels {
                if on_arc((x * SUBPIXELS, y * SUBPIXELS))
                    && !stamp(surface, style, clamp_i32(x), clamp_i32(y), outline_colour(style))
                {
                    return;
                }
            }
        }
    } else if style.line != LineTexture::Solid && style.pel.x != 0 && style.pel.y != 0 {
        textured_arc(surface, style, &ellipse, on_arc);
    } else {
        let brush = pel_pixels(surface, style.pel);
        let Some(pixels) = ellipse.paid_pixels(surface, Some(brush)) else { return };
        for (x, y) in pixels {
            if on_arc((x * SUBPIXELS, y * SUBPIXELS))
                && !stamp(surface, style, clamp_i32(x), clamp_i32(y), style.colour)
            {
                return;
            }
        }
    }
}

/// An outlined arc in a line texture (section 5.3.2.4.2 applies textures to ARC): its pixels
/// walked in order round the centre, from one end of the arc to the other, with the pattern of
/// [`texture_on`] measured in the pel's width; the two ends are always drawn.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "pixel geometry: unit coordinates are at most 2^31 in Q8.24, so pixels and sub-pixels stay within 2^27 and their products within i64; circle construction uses i128; no operation here can overflow"
)]
fn textured_arc(surface: &mut dyn Surface, style: &Style, ellipse: &Ellipse, on_arc: impl Fn((i64, i64)) -> bool) {
    let centre = ellipse.centre;
    let Some(pixels) = ellipse.paid_pixels(surface, None) else { return };
    let mut pixels: Vec<(i64, i64)> =
        pixels.into_iter().filter(|&(x, y)| on_arc((x * SUBPIXELS, y * SUBPIXELS))).collect();
    if pixels.is_empty() {
        return;
    }
    // The sort below compares its pixels about log2 of their count times each; that is paid for
    // as one more visit of each pixel for every doubling.
    let to_sort = u64::try_from(pixels.len()).unwrap_or(u64::MAX);
    if !surface.spend(to_sort.saturating_mul(u64::from(to_sort.ilog2()))) {
        return;
    }
    // Order by angle about the centre: the half-plane first, then the cross product.
    let offset = |&(x, y): &(i64, i64)| (i128::from(x * SUBPIXELS - centre.0), i128::from(y * SUBPIXELS - centre.1));
    let half = |(dx, dy): (i128, i128)| i32::from(dy < 0 || (dy == 0 && dx < 0));
    pixels.sort_by(|a, b| {
        let (da, db) = (offset(a), offset(b));
        half(da).cmp(&half(db)).then_with(|| (db.0 * da.1).cmp(&(da.0 * db.1)))
    });
    // Start the walk after the widest step between neighbours: the gap between a partial arc's
    // ends (for a full circle any start does).
    let count = pixels.len();
    let distance = |a: (i64, i64), b: (i64, i64)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let widest = (0..count)
        .max_by_key(|&index| match (pixels.get(index), pixels.get((index + 1) % count)) {
            (Some(&a), Some(&b)) => distance(a, b),
            _ => 0,
        })
        .map_or(0, |index| (index + 1) % count);
    pixels.rotate_left(widest);
    let (pel_w, _) = pel_pixels(surface, style.pel);
    let unit = i64::from(pel_w);
    let mut walked = 0i64;
    let Some(&first) = pixels.first() else { return };
    let mut previous = first;
    for (index, &pixel) in pixels.iter().enumerate() {
        walked += distance(previous, pixel);
        previous = pixel;
        let end = index == 0 || index + 1 == count;
        let paid = if end || texture_on(style.line, walked, unit) {
            stamp(surface, style, clamp_i32(pixel.0), clamp_i32(pixel.1), style.colour)
        } else if let Some(background) = style.background {
            stamp(surface, style, clamp_i32(pixel.0), clamp_i32(pixel.1), background)
        } else {
            surface.spend(1)
        };
        if !paid {
            return;
        }
    }
}

/// A rectangle with its drawing-point corner at `at` and signed size (section 5.3.3.4).
pub(crate) fn rectangle(surface: &mut dyn Surface, style: &Style, masks: &Masks, at: Point, size: Point, filled: bool) {
    let corners = [
        at,
        Point::new(at.x.saturating_add(size.x), at.y),
        at.plus(size),
        Point::new(at.x, at.y.saturating_add(size.y)),
    ];
    if filled {
        polygon_filled(surface, style, masks, &corners);
    } else {
        polyline(surface, style, &corners, true, style.colour, false);
    }
}
