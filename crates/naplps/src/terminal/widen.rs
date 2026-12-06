//! Converting a NAPLPS picture authored on the unit screen as PP3 shows it, 1 wide by 25/32 high,
//! to NeoTeletext's 960 by 540 raster, which shows 9/16 of the unit screen's height (DEC-7715,
//! DEC-7716 items 14 and 15; neoteletext-browser `tmp/naplps-960x540-2026-12/DESIGN.md` section
//! 5.2).
//!
//! **The mapping.** The old visible unit screen is scaled uniformly by 18/25 (0.72), which makes
//! its height exactly the new 9/16, and moved right by 7/50 (0.14) to centre it: an absolute
//! point (x, y) becomes (7/50 + 18/25 x, 18/25 y), and every displacement, size and step is
//! multiplied by 18/25. A uniform scale keeps every arc a circle. The picture covers dots 134.4
//! to 825.6 of the 960; RESET and CLEAR SCREEN fill the whole canvas, so the side bands take the
//! picture's own background.
//!
//! **How.** [`widen`] reads the stream with two terminals in step: the old one, showing PP3's
//! view, reads the stream's own bytes one at a time through the terminal's own reading (so
//! every byte is classed exactly as a receiver classes it: a PDI's opcode or data, a character,
//! a control, a definition's byte); the new one, showing NeoTeletext's view, reads what is
//! written. Each PDI is written again with its operands mapped exactly from the stream's own
//! domain to six-byte operands (DEC-6849), rounded to the nearest step: points, displacements,
//! the text field, the logical pel, mask sizes and FIELD; colours are written again at six
//! bytes with the same intensities; everything else is copied. Where the terminal places
//! something from the display's own geometry rather than from the stream's operands (the power-up
//! state, the home position, carriage return, automatic new line, the rows of NSR, the
//! standard's C1 text sizes, the defaults a RESET restores, INCREMENTAL POINT without a field),
//! the two terminals' states are compared before the next byte that reads them, and a POINT
//! SET, TEXT, TEXTURE, DOMAIN or FIELD is written so that the new terminal's state is the old
//! one's, mapped. Inside a DRCS or texture definition the unit screen is the character's or the
//! mask's own, so points and the pel are written unscaled there and the bitmaps are unchanged.
//!
//! **Macros.** A macro whose every call writes the same bytes, starting and ending at whole
//! instructions, is written in place: its definition carries the converted body and its calls
//! stay calls. Any other macro is expanded at each call and its definition dropped; a macro
//! defined and never called is converted as if called where it is defined, for an object that
//! may call it. DEFP is written as the bytes it executes, its later calls expanded.
//!
//! **Refused**, for re-authoring by hand ([`Refused`]): three-dimensional domains, scrolling of
//! the display, a stream the renderer stops at the work limit, and a result over
//! [`MAX_PICTURE_STREAM_BYTES`] or with a PDI over [`MAX_PDI_BYTES`].

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use super::{CharSet, Motion, Pending, Recording, Terminal};
use crate::fixed::{FRACTION_BITS, ONE, Point, Unit};
use crate::limits::{
    DEFINABLE_CODES, MAX_MACRO_DEPTH, MAX_PDI_BYTES, MAX_PICTURE_STREAM_BYTES, RASTER_WIDTH, RECEIVER_CANVAS_HEIGHT,
    RECEIVER_CANVAS_WIDTH, WORK_CAP, WORK_PER_BYTE,
};
use crate::operand::{DATA_BITS, DATA_MASK, Domain, Reader};
use crate::raster::{FillPattern, LineTexture};
use crate::surface::{Surface, UnitScreenView, view_scale_y};
use crate::work::Work;
use crate::{Event, StrokeFont, Validator};

/// The scale of the old visible unit screen, 18/25 = 0.72 = (9/16) / (25/32): its height becomes
/// exactly NeoTeletext's (DEC-7716 item 14).
pub const SCALE_NUMERATOR: i64 = 18;
/// See [`SCALE_NUMERATOR`].
pub const SCALE_DENOMINATOR: i64 = 25;
/// The shift across that centres the scaled picture, 7/50 = 0.14 = (1 − 18/25) / 2.
pub const SHIFT_NUMERATOR: i64 = 7;
/// See [`SHIFT_NUMERATOR`].
pub const SHIFT_DENOMINATOR: i64 = 50;
/// The bytes of every multi-value operand written: six (DEC-6849, DEC-7716 item 6).
pub const OPERAND_BYTES: u8 = 6;

// The shift centres the scaled width: 2 × 7/50 = 1 − 18/25.
const _: () =
    assert!(2 * SHIFT_NUMERATOR * SCALE_DENOMINATOR == (SCALE_DENOMINATOR - SCALE_NUMERATOR) * SHIFT_DENOMINATOR);
// The scaled PP3 height is NeoTeletext's: 18/25 × 25/32 = 9/16.
const _: () = assert!(SCALE_NUMERATOR * 25 * 16 == 9 * SCALE_DENOMINATOR * 32);

/// The magnitude bits of one axis of a six-byte operand: 3 × 6 − 1 = 17 (section 5.3.2.2.3).
const OPERAND_FRACTION_BITS: u32 = 3 * OPERAND_BYTES as u32 - 1;
/// A [`Unit`] holds a six-byte step exactly: one step is 2^(24 − 17) units.
const STEP_SHIFT: u32 = FRACTION_BITS - OPERAND_FRACTION_BITS;
/// How far the new terminal's drawing point or cursor may lie from the old one's, mapped, before
/// a POINT SET puts it back: a quarter of a dot of the raster. Relative operands are each
/// rounded to the nearest step, a 2,048th of a dot; their sum drifts by less than this over
/// hundreds of them, and a POINT SET resets it.
const TOLERANCE: i64 = (ONE as i64) / (4 * RASTER_WIDTH as i64);

/// The opcodes the converter writes or reads by name (section 5.3, Figure 9): DOMAIN.
const DOMAIN: u8 = 0x21;
/// TEXT.
const TEXT: u8 = 0x22;
/// TEXTURE.
const TEXTURE: u8 = 0x23;
/// POINT SET (ABSOLUTE).
const POINT_SET: u8 = 0x24;
/// FIELD.
const FIELD: u8 = 0x38;
/// INCREMENTAL POINT.
const INCREMENTAL_POINT: u8 = 0x39;
/// SELECT COLOR (section 5.3.2.6).
const SELECT_COLOUR: u8 = 0x3E;
/// SET & RECTANGLE (FILLED) (section 5.3.3.4): a point, then the rectangle's size.
const SET_RECTANGLE_FILLED: u8 = 0x33;
/// SET COLOR.
const SET_COLOUR: u8 = 0x3C;
/// The escape character.
const ESC: u8 = 0x1B;
/// Shift out: G1 into GL.
const SO: u8 = 0x0E;
/// Shift in: G0 into GL.
const SI: u8 = 0x0F;
/// Single shift 2.
const SS2: u8 = 0x19;
/// Single shift 3.
const SS3: u8 = 0x1D;
/// END, the C1 control that ends a definition (section 6.2).
const END: u8 = 0x85;
/// The first macro name, 2/0.
const FIRST_CODE: u8 = 0x20;
/// The bits of a colour operand's primary at six bytes: two a byte.
const COLOUR_BITS: u32 = 2 * OPERAND_BYTES as u32;
/// The bit that puts an operand byte in columns 4 to 7 (section 5.3.1).
const DATA_BIT: u8 = 0x40;
/// How many of the bytes still to come are looked at to know whether a PDI ends at a macro
/// call's start or end: past a few shifts.
const LOOKAHEAD: usize = 8;
/// The bit that puts a byte in the right half of the code table.
const RIGHT_HALF: u8 = 0x80;

/// What [`widen`] did, for its report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Multi-value coordinate operands written again by the mapping.
    pub operands: usize,
    /// Colour operands written again at six bytes.
    pub colours: usize,
    /// POINT SETs written where the terminal moved the drawing point or the cursor by the
    /// display's geometry.
    pub positions: usize,
    /// TEXT commands written to scale a text field the terminal set by itself.
    pub text_fields: usize,
    /// DOMAIN commands written (power-up, RESET, NSR, INCREMENTAL POINT's zero pel).
    pub domains: usize,
    /// TEXTURE commands written to scale a mask size the terminal set by itself.
    pub textures: usize,
    /// FIELD commands written (INCREMENTAL POINT without a field).
    pub fields: usize,
    /// Places where the cursor could not be made the old one's: under a cursor motion that a
    /// POINT SET does not carry, or with no G-set holding the PDI set.
    pub inexact: usize,
    /// Macro definitions written in place with their bodies converted.
    pub macros_in_place: usize,
    /// Macro definitions dropped, their calls expanded.
    pub macros_expanded: usize,
    /// Calls written as the converted bytes of the macro they call.
    pub calls_expanded: usize,
    /// DEFP definitions written as the bytes they execute.
    pub defp_unwrapped: usize,
}

/// Why a stream is refused, for re-authoring by hand (DEC-7716 item 15).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// DOMAIN chose three dimensions.
    ThreeDimensions {
        /// The offset of the DOMAIN opcode in the stream.
        offset: usize,
    },
    /// Text scrolled the display at this offset: it moves the whole display, side bands too.
    Scroll {
        /// The offset of the stream's byte.
        offset: usize,
    },
    /// The renderer stops the stream, or its conversion, at the work limit.
    WorkLimit,
    /// The result is larger than [`MAX_PICTURE_STREAM_BYTES`].
    TooLarge {
        /// The result's length, or the length it had reached when the conversion stopped.
        bytes: usize,
    },
    /// A PDI written at six-byte operands is longer than [`MAX_PDI_BYTES`].
    PdiTooLong {
        /// The offset of the PDI's opcode in the stream.
        offset: usize,
    },
}

impl core::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::ThreeDimensions { offset } => write!(formatter, "a three-dimensional DOMAIN at byte {offset}"),
            Self::Scroll { offset } => write!(formatter, "text scrolls the display at byte {offset}"),
            Self::WorkLimit => write!(formatter, "the renderer stops the stream at the work limit"),
            Self::TooLarge { bytes } => {
                write!(formatter, "the result is {bytes} bytes, over {MAX_PICTURE_STREAM_BYTES}")
            }
            Self::PdiTooLong { offset } => {
                write!(formatter, "the PDI at byte {offset} is over {MAX_PDI_BYTES} bytes at six-byte operands")
            }
        }
    }
}

impl core::error::Error for Refused {}

/// A converted stream and what was done to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Widened {
    /// The stream for the 960 by 540 raster.
    pub stream: Vec<u8>,
    /// What was done.
    pub report: Report,
}

/// Converts `stream`, a NAPLPS picture authored on PP3's view of the unit screen, to
/// NeoTeletext's 960 by 540 raster (DEC-7716 item 15). `font` is the stroke font the receiver
/// draws with (NeoTeletext's is `naplps-fonts`' `NEOTELETEXT`): a proportionally spaced
/// character advances by its strokes' width, so the cursor is followed exactly only with the
/// receiver's font.
///
/// # Errors
///
/// [`Refused`] for a stream that needs re-authoring by hand.
pub fn widen(stream: &[u8], font: Option<&Arc<StrokeFont>>) -> Result<Widened, Refused> {
    // A stream the renderer stops at the work limit would not reach the end the conversion
    // writes for it: refused (DEC-7716 item 15).
    if stops_at_work(stream, UnitScreenView::PP3, font) {
        return Err(Refused::WorkLimit);
    }
    let first = Plan::default();
    let mut reading = Converter::new(font, &first, Pass::First);
    reading.run(stream)?;
    let plan = reading.plan();
    let mut writing = Converter::new(font, &plan, Pass::Second);
    writing.run(stream)?;
    let Converter { out, report, .. } = writing;
    if out.len() > MAX_PICTURE_STREAM_BYTES {
        return Err(Refused::TooLarge { bytes: out.len() });
    }
    if stops_at_work(&out, UnitScreenView::NEOTELETEXT, font) {
        return Err(Refused::WorkLimit);
    }
    Ok(Widened { stream: out, report })
}

/// Whether a receiver's canvas of 960 by 540 showing `view` stops `stream` at the work limit.
fn stops_at_work(stream: &[u8], view: UnitScreenView, font: Option<&Arc<StrokeFont>>) -> bool {
    let Ok(mut validator) = Validator::with_canvas(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT, view) else {
        return true;
    };
    if let Some(font) = font {
        validator.set_font(Arc::clone(font));
    }
    let mut events = validator.feed(stream);
    events.extend(validator.finish());
    events.contains(&Event::WorkLimitReached)
}

/// A surface of a canvas's size that keeps nothing and pays for nothing: the converter's
/// terminals follow the stream's state, not its pixels.
struct Geometry {
    width: i32,
    height: i32,
    view: UnitScreenView,
}

impl Surface for Geometry {
    fn width(&self) -> i32 {
        self.width
    }
    fn height(&self) -> i32 {
        self.height
    }
    fn scale_x(&self) -> (i64, i64) {
        (i64::from(self.width), 1)
    }
    fn scale_y(&self) -> (i64, i64) {
        view_scale_y(self.height, self.view)
    }
    fn view(&self) -> UnitScreenView {
        self.view
    }
    fn put(&mut self, _x: i32, _y: i32, _entry: u8) {}
    fn get(&self, _x: i32, _y: i32) -> Option<u8> {
        None
    }
    fn fill_all(&mut self, _entry: u8) {}
    fn keeps_pixels(&self) -> bool {
        false
    }
}

/// How one axis's value is mapped.
#[derive(Clone, Copy)]
enum Map {
    /// An absolute position across: 7/50 + 18/25 x.
    Across,
    /// A position up, a displacement or a size: 18/25 of it.
    Scaled,
    /// Unchanged: inside a definition, whose unit screen is the character's or the mask's.
    Same,
}

/// `numerator / denominator` for a positive denominator, rounded to the nearest, a tie up, as
/// [`crate::dots`] rounds an operand (RAS-2).
fn nearest(numerator: i128, denominator: i128) -> i64 {
    let value = numerator.saturating_mul(2).saturating_add(denominator).div_euclid(denominator.saturating_mul(2));
    i64::try_from(value).unwrap_or(if value < 0 { i64::MIN } else { i64::MAX })
}

/// `value`, a [`Unit`], mapped by `map`, as the steps of a six-byte operand.
fn steps(value: Unit, map: Map) -> i64 {
    let unit = i128::from(value);
    // One unit screen is 2^24 units and 2^17 steps.
    let per_step = 1i128 << STEP_SHIFT;
    match map {
        Map::Same => nearest(unit, per_step),
        Map::Scaled => nearest(
            unit.saturating_mul(i128::from(SCALE_NUMERATOR)),
            per_step.saturating_mul(i128::from(SCALE_DENOMINATOR)),
        ),
        Map::Across => {
            // (7/50 · 2^24 + 18/25 · x) / 2^7, over the common denominator 50 · 2^7.
            let shift = i128::from(ONE).saturating_mul(i128::from(SHIFT_NUMERATOR));
            let scaled = unit.saturating_mul(i128::from(SCALE_NUMERATOR * SHIFT_DENOMINATOR / SCALE_DENOMINATOR));
            nearest(shift.saturating_add(scaled), per_step.saturating_mul(i128::from(SHIFT_DENOMINATOR)))
        }
    }
}

/// The [`Unit`] a six-byte operand of `steps` is read as.
fn units(steps: i64) -> Unit {
    let value = i128::from(steps).saturating_mul(1i128 << STEP_SHIFT);
    Unit::try_from(value).unwrap_or(if value < 0 { Unit::MIN } else { Unit::MAX })
}

/// A point mapped by `across` and `up`, as steps.
fn point_steps(point: Point, across: Map, up: Map) -> (i64, i64) {
    (steps(point.x, across), steps(point.y, up))
}

/// The point a six-byte operand of `steps` is read as.
fn point_units((x, y): (i64, i64)) -> Point {
    Point::new(units(x), units(y))
}

/// Appends a six-byte operand of `steps` as data values (six bits each, without the column bit).
fn push_operand(out: &mut Vec<u8>, (across, up): (i64, i64)) {
    let mut bytes = Vec::with_capacity(usize::from(OPERAND_BYTES));
    crate::dots::multi_value_operand(across, up, OPERAND_BYTES, &mut bytes);
    out.extend(bytes.iter().map(|byte| byte & DATA_MASK));
}

/// Appends a colour as a six-byte operand of data values (section 5.3.2.5.1: G R B G R B from
/// b6 to b1, two bits of each primary a byte). An intensity of 255 is written all ones, which
/// reads as 255; any other `c` as `c` followed by four zero bits, which reads as `c`: the
/// colour map gets the same colour as from the stream's own operand.
fn push_colour(out: &mut Vec<u8>, [red, green, blue]: [u8; 3]) {
    let widen =
        |value: u8| if value == u8::MAX { (1u32 << COLOUR_BITS) - 1 } else { u32::from(value) << (COLOUR_BITS - 8) };
    let (red, green, blue) = (widen(red), widen(green), widen(blue));
    for index in (0..u32::from(OPERAND_BYTES)).rev() {
        let shift = index.saturating_mul(2);
        let bits = |value: u32| (value >> shift) & 0b11;
        let (g, r, b) = (bits(green), bits(red), bits(blue));
        let byte = ((g >> 1) << 5) | ((r >> 1) << 4) | ((b >> 1) << 3) | ((g & 1) << 2) | ((r & 1) << 1) | (b & 1);
        out.push(u8::try_from(byte).unwrap_or(0));
    }
}

/// DOMAIN's fixed-format byte for `single_bytes` single-value bytes, six-byte multi-value
/// operands and two dimensions (section 5.3.2.2.2 to 5.3.2.2.4).
fn domain_byte(single_bytes: usize) -> u8 {
    let single = u8::try_from(single_bytes.saturating_sub(1)).unwrap_or(0) & 0b11;
    single | ((OPERAND_BYTES - 1) << 2)
}

/// The domain the converted stream reads in while the old one reads in `old`.
fn domain_for(old: Domain) -> Domain {
    Domain { single_bytes: old.single_bytes, multi_bytes: usize::from(OPERAND_BYTES), three_d: false }
}

/// Whether operand `index` of `total` of `opcode` is an absolute point (else a displacement or a
/// size), as the terminal reads them (section 5.3.3).
fn absolute(opcode: u8, index: usize, total: usize) -> bool {
    match opcode {
        0x24 | 0x26 | 0x28 | 0x2A => true,
        0x2B => index.is_multiple_of(2),
        0x2E | 0x2F | 0x32 | 0x33 | 0x36 | 0x37 => index == 0,
        FIELD => total >= 2 && index == 0,
        _ => false,
    }
}

/// Whether drawing by `opcode` starts from the drawing point, so that the point must be the old
/// one's, mapped, before it.
fn uses_point(opcode: u8) -> bool {
    matches!(
        opcode,
        0x25 | 0x27 | 0x28 | 0x29 | 0x2C | 0x2D | 0x30 | 0x31 | 0x34 | 0x35 | FIELD | INCREMENTAL_POINT | 0x3A | 0x3B
    )
}

/// A PDI's data written again: `data` are its data values as the terminal holds them, `domain`
/// the domain it is read in, `inside` whether it draws inside a DRCS or texture definition.
/// Returns the new data values, and counts what it wrote in `report`.
fn convert_pdi(
    opcode: u8,
    data: &[u8],
    domain: Domain,
    inside: bool,
    report: &mut Report,
    offset: usize,
) -> Result<Vec<u8>, Refused> {
    let mut out = Vec::with_capacity(data.len().saturating_mul(2));
    let mut reader = Reader::new(data);
    let (across, up) = if inside { (Map::Same, Map::Same) } else { (Map::Across, Map::Scaled) };
    let size = if inside { Map::Same } else { Map::Scaled };
    match opcode {
        DOMAIN => {
            let Some(byte) = reader.byte() else { return Ok(out) };
            let chosen = Domain::from_byte(byte);
            if chosen.three_d {
                return Err(Refused::ThreeDimensions { offset });
            }
            out.push(domain_byte(chosen.single_bytes));
            // The pel is read in the domain DOMAIN has just chosen (section 5.3.2.2.5).
            if let Some(pel) = reader.point(chosen) {
                push_operand(&mut out, point_steps(pel, size, size));
                report.operands = report.operands.saturating_add(1);
            }
        }
        TEXT => {
            for _ in 0..2 {
                let Some(byte) = reader.byte() else { return Ok(out) };
                out.push(byte);
            }
            // The character field is the display's, whatever is being defined.
            if let Some(field) = reader.point(domain) {
                push_operand(&mut out, point_steps(field, Map::Scaled, Map::Scaled));
                report.operands = report.operands.saturating_add(1);
            }
        }
        TEXTURE => {
            let Some(byte) = reader.byte() else { return Ok(out) };
            out.push(byte);
            if let Some(mask) = reader.point(domain) {
                push_operand(&mut out, point_steps(mask, Map::Scaled, Map::Scaled));
                report.operands = report.operands.saturating_add(1);
            }
        }
        0x24..=FIELD => {
            let mut points = Vec::new();
            while let Some(point) = reader.point(domain) {
                points.push(point);
            }
            // FIELD reads two operands at most.
            let total = if opcode == FIELD { points.len().min(2) } else { points.len() };
            for (index, point) in points.iter().take(total).enumerate() {
                let operand = if absolute(opcode, index, total) {
                    point_steps(*point, across, up)
                } else {
                    point_steps(*point, size, size)
                };
                push_operand(&mut out, operand);
                report.operands = report.operands.saturating_add(1);
            }
        }
        0x3A | 0x3B => {
            let consumed = domain.multi_bytes.min(data.len());
            if let Some(step) = reader.point(domain) {
                push_operand(&mut out, point_steps(step, size, size));
                report.operands = report.operands.saturating_add(1);
            }
            out.extend_from_slice(data.get(consumed..).unwrap_or(&[]));
        }
        SET_COLOUR => {
            while let Some(colour) = reader.colour(domain) {
                push_colour(&mut out, colour);
                report.colours = report.colours.saturating_add(1);
            }
        }
        // RESET, INCREMENTAL POINT, WAIT, SELECT COLOR and BLINK carry fixed-format bytes and
        // single-value operands, whose length the converted domain keeps.
        _ => out.extend_from_slice(data),
    }
    if out.len() > MAX_PDI_BYTES {
        return Err(Refused::PdiTooLong { offset });
    }
    Ok(out)
}

/// How a byte is read, in the old terminal's state before it (the terminal's `dispatch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// A byte of a macro definition being recorded without executing, or its terminator.
    Recorded,
    /// The escape character, starting a sequence.
    EscapeStart,
    /// A byte of an escape sequence that is not a C1 control.
    Escape,
    /// The final byte of a C1 control in its 7-bit form, with the control's 8-bit code.
    EscapeControl(u8),
    /// The byte that names a definition.
    DefinitionNumber,
    /// A byte an active position, NSR or REPEAT sequence takes.
    Taken,
    /// A C0 control of another layer, passed over (section 6.1).
    Ignored,
    /// SO, SI, SS2 or SS3.
    Shift,
    /// Any other C0 control.
    Control0(u8),
    /// A C1 control in its 8-bit form.
    Control1(u8),
    /// A PDI's opcode.
    Opcode(u8),
    /// A PDI's data byte.
    Data,
    /// A byte the terminal passes over: a null set's, or PDI data with no PDI.
    PassOver,
    /// A macro call.
    Macro,
    /// A character drawn.
    Character,
}

impl Route {
    /// Whether the byte runs a PDI that is collecting its data: an opcode, a character, and any
    /// control but the shifts and those of other layers, ESC included (the terminal's
    /// `control0`).
    fn ends_pdi(self) -> bool {
        matches!(
            self,
            Self::Opcode(_)
                | Self::Character
                | Self::Control0(_)
                | Self::Control1(_)
                | Self::EscapeStart
                | Self::EscapeControl(_)
        )
    }
}

/// What the state must be right for: the PDI of this opcode, or text (characters and the C0
/// controls that move the cursor).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Pdi(u8),
    Text,
}

/// The two readings of the stream.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    /// Every call expanded, recording what each writes, to find the macros written in place.
    First,
    /// Writing, with the plan the first made.
    Second,
}

/// The macro definitions written in place, by the order they begin in the stream: the converted
/// body for each, or `None` for a definition dropped and expanded at its calls.
#[derive(Default)]
struct Plan {
    bodies: Vec<Option<Vec<u8>>>,
}

/// What the first reading found about one macro definition.
#[derive(Default)]
struct Instance {
    calls: usize,
    /// Every call so far started and ended at whole instructions and wrote the same bytes.
    whole: bool,
    /// What the first call wrote.
    body: Option<Vec<u8>>,
    /// The body converted where the definition ends, for a macro never called.
    alone: Option<Vec<u8>>,
}

/// A call being expanded in the first reading.
struct Call {
    instance: Option<usize>,
    start: usize,
    whole: bool,
}

/// A PDI being collected: its opcode's byte as it came, whether its data came from the right
/// half of the code table, and the bytes that came among them and do not end it (the shifts
/// SO, SI, SS2 and SS3, and the C0 controls of other layers), before its first data byte and
/// after it.
struct Collecting {
    opcode: u8,
    /// The offset of the opcode's byte in the stream, or of the call that wrote it.
    offset: usize,
    right_half: Option<bool>,
    before: Vec<u8>,
    after: Vec<u8>,
}

/// A macro definition being recorded without executing: its control and name, its body.
struct Definition {
    control: Vec<u8>,
    number: u8,
    body: Vec<u8>,
    instance: usize,
    transmit: bool,
}

/// One reading of the stream with the two terminals in step.
struct Converter<'plan> {
    old: Terminal,
    new: Terminal,
    old_surface: Geometry,
    new_surface: Geometry,
    out: Vec<u8>,
    /// Nonzero while a macro written in place is expanded: the new terminal expands it itself.
    silent: usize,
    pdi: Option<Collecting>,
    escape: Vec<u8>,
    /// SS2 or SS3 before the byte it shifts: dropped when that byte is a call expanded.
    single_shift: Vec<u8>,
    definition_control: Vec<u8>,
    definition: Option<Definition>,
    report: Report,
    plan: &'plan Plan,
    pass: Pass,
    instances: Vec<Instance>,
    /// The definition each macro name now holds.
    instance_of: Vec<Option<usize>>,
    calls: Vec<Call>,
    cancelled: bool,
    offset: usize,
    processed: u64,
    budget: u64,
}

/// A terminal for the converter: the receiver's font, and an allowance it cannot spend.
fn terminal(font: Option<&Arc<StrokeFont>>) -> Terminal {
    let mut terminal = Terminal::new(4);
    if let Some(font) = font {
        terminal.set_font(Arc::clone(font));
    }
    terminal.work = Work::with(u64::MAX / 2);
    terminal
}

/// A terminal in `seed`'s reading state: for converting a macro body where it is defined.
fn seeded(seed: &Terminal) -> Terminal {
    let mut terminal = terminal(seed.font.as_ref());
    terminal.g_sets = seed.g_sets;
    terminal.gl = seed.gl;
    terminal.gr = seed.gr;
    terminal.domain = seed.domain;
    terminal.point = seed.point;
    terminal.cursor = seed.cursor;
    terminal.mode = seed.mode;
    terminal.pel = seed.pel;
    terminal.line = seed.line;
    terminal.fill = seed.fill;
    terminal.highlight = seed.highlight;
    terminal.mask_size = seed.mask_size;
    terminal.text = seed.text;
    terminal.field = seed.field;
    terminal.macros.clone_from(&seed.macros);
    terminal.display_top = seed.display_top;
    terminal.started = true;
    terminal
}

impl<'plan> Converter<'plan> {
    fn new(font: Option<&Arc<StrokeFont>>, plan: &'plan Plan, pass: Pass) -> Self {
        let mut converter = Self::with(terminal(font), terminal(font), plan, pass);
        // Power-up: the display's top and the cursor at its home position, as a first call does.
        converter.old.run(&mut converter.old_surface, &[], false);
        converter.new.run(&mut converter.new_surface, &[], false);
        converter
    }

    fn with(old: Terminal, new: Terminal, plan: &'plan Plan, pass: Pass) -> Self {
        let size = |width: u32, height: u32| {
            (i32::try_from(width).unwrap_or(i32::MAX), i32::try_from(height).unwrap_or(i32::MAX))
        };
        let (width, height) = size(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT);
        Self {
            old,
            new,
            old_surface: Geometry { width, height, view: UnitScreenView::PP3 },
            new_surface: Geometry { width, height, view: UnitScreenView::NEOTELETEXT },
            out: Vec::new(),
            silent: 0,
            pdi: None,
            escape: Vec::new(),
            single_shift: Vec::new(),
            definition_control: Vec::new(),
            definition: None,
            report: Report::default(),
            plan,
            pass,
            instances: Vec::new(),
            instance_of: vec![None; DEFINABLE_CODES],
            calls: Vec::new(),
            cancelled: false,
            offset: 0,
            processed: 0,
            budget: 0,
        }
    }

    /// Reads the whole stream.
    fn run(&mut self, stream: &[u8]) -> Result<(), Refused> {
        // Every byte processed, the stream's own and those its macros expand to, is paid for by
        // the work allowance in the renderer (DEC-7745); the stream is known not to stop there.
        let length = u64::try_from(stream.len()).unwrap_or(u64::MAX);
        self.budget = WORK_CAP.saturating_add(WORK_PER_BYTE.saturating_add(1).saturating_mul(length));
        for (index, &byte) in stream.iter().enumerate() {
            self.offset = index;
            let following = index.saturating_add(1);
            let ahead = stream.get(following..following.saturating_add(LOOKAHEAD).min(stream.len())).unwrap_or(&[]);
            self.step(byte, 0, ahead)?;
            self.cancelled = false;
        }
        self.finish()
    }

    /// Ends the stream: what is held is written, a PDI still collecting is run.
    fn finish(&mut self) -> Result<(), Refused> {
        let shift = core::mem::take(&mut self.single_shift);
        self.write_or_hold(&shift)?;
        let held = core::mem::take(&mut self.escape);
        self.write_or_hold(&held)?;
        if self.pdi.is_some() {
            self.end_pdi()?;
        }
        let control = core::mem::take(&mut self.definition_control);
        self.write_or_hold(&control)
    }

    /// The plan the first reading makes.
    fn plan(&self) -> Plan {
        let bodies = self
            .instances
            .iter()
            .map(|instance| match instance.calls {
                0 => instance.alone.clone(),
                _ if instance.whole => instance.body.clone(),
                _ => None,
            })
            .collect();
        Plan { bodies }
    }

    /// How `byte` is read in the old terminal's state now.
    fn route(&self, byte: u8) -> Route {
        if matches!(self.old.recording, Some(Recording::Macro { execute: false, .. })) {
            return Route::Recorded;
        }
        let control = byte < 0x20 || (0x80..0xA0).contains(&byte);
        match &self.old.pending {
            Pending::None => {}
            Pending::Escape(collected) => {
                if (0x20..0x80).contains(&byte) {
                    return if collected.is_empty() && (0x40..=0x5F).contains(&byte) {
                        Route::EscapeControl(byte.wrapping_add(0x40))
                    } else {
                        Route::Escape
                    };
                }
            }
            Pending::Aps(_) => {
                if (0x20..0x80).contains(&(byte & 0x7F)) && !(0x80..0xA0).contains(&byte) {
                    return Route::Taken;
                }
            }
            Pending::Nsr(_) => {
                if !control {
                    return Route::Taken;
                }
            }
            Pending::Repeat => {
                if (0x40..=0x7F).contains(&(byte & 0x7F)) {
                    return Route::Taken;
                }
            }
            Pending::DefNumber(_) => return Route::DefinitionNumber,
        }
        match byte {
            0x00..=0x06 | 0x10..=0x17 => Route::Ignored,
            SO | SI | SS2 | SS3 => Route::Shift,
            ESC => Route::EscapeStart,
            0x00..=0x1F => Route::Control0(byte),
            0x80..=0x9F => Route::Control1(byte),
            _ => {
                let slot = self.old.single_shift.unwrap_or(if byte >= 0xA0 { self.old.gr } else { self.old.gl });
                let code = byte & 0x7F;
                match self.old.g_sets.get(slot).copied().unwrap_or(CharSet::Primary) {
                    CharSet::Macro if code != 0x7F => Route::Macro,
                    CharSet::Pdi if code < 0x40 => Route::Opcode(code),
                    CharSet::Pdi if self.old.pdi.is_some() => Route::Data,
                    CharSet::Null | CharSet::Macro | CharSet::Pdi => Route::PassOver,
                    _ => Route::Character,
                }
            }
        }
    }

    /// One byte the old terminal processes, at macro depth `depth`; `ahead` are the bytes it
    /// processes after this one, [`LOOKAHEAD`] of them unless the stream ends sooner.
    fn step(&mut self, byte: u8, depth: usize, ahead: &[u8]) -> Result<(), Refused> {
        self.processed = self.processed.saturating_add(1);
        if self.processed > self.budget {
            return Err(Refused::WorkLimit);
        }
        let route = self.route(byte);
        if !self.escape.is_empty() && !matches!(route, Route::Escape | Route::EscapeControl(_)) {
            // A control dropped the escape sequence; the new terminal drops it too.
            let held = core::mem::take(&mut self.escape);
            self.write_or_hold(&held)?;
        }
        if route != Route::Macro && !self.single_shift.is_empty() {
            let shift = core::mem::take(&mut self.single_shift);
            self.write_or_hold(&shift)?;
        }
        if route == Route::Recorded {
            self.old.byte(&mut self.old_surface, byte, depth);
            return self.record(byte);
        }
        if route.ends_pdi() && self.pdi.is_some() {
            self.end_pdi()?;
        }
        match route {
            Route::Opcode(opcode) => self.reconcile(Need::Pdi(opcode))?,
            Route::Character | Route::Control0(0x08..=0x0B | 0x0D) => self.reconcile(Need::Text)?,
            _ => {}
        }
        if let Route::Control0(0x0A | 0x0B) = route {
            self.check_line_feed(byte)?;
        }
        let cursor = self.old.cursor;
        let executing = match self.old.recording {
            Some(Recording::Macro { execute: true, number, .. }) => Some(number),
            _ => None,
        };
        let call = self.old.byte(&mut self.old_surface, byte, depth);
        if core::mem::take(&mut self.old.cancel) {
            self.cancelled = true;
        }
        if route == Route::Character {
            self.check_wrap(cursor)?;
        }
        if let Some(number) = executing
            && !matches!(self.old.recording, Some(Recording::Macro { execute: true, .. }))
        {
            // DEFP ended here: its macro is not written in place.
            self.forget(number);
        }
        match route {
            Route::Data => {
                if let Some(pdi) = &mut self.pdi {
                    pdi.right_half.get_or_insert(byte >= RIGHT_HALF);
                }
                Ok(())
            }
            Route::Opcode(_) => {
                self.pdi = Some(Collecting {
                    opcode: byte,
                    offset: self.offset,
                    right_half: None,
                    before: Vec::new(),
                    after: Vec::new(),
                });
                Ok(())
            }
            Route::EscapeStart => {
                self.escape.push(byte);
                Ok(())
            }
            Route::Escape => {
                self.escape.push(byte);
                if matches!(self.old.pending, Pending::Escape(_)) {
                    return Ok(());
                }
                let sequence = core::mem::take(&mut self.escape);
                self.write_or_hold(&sequence)
            }
            Route::EscapeControl(code) => {
                let mut sequence = core::mem::take(&mut self.escape);
                sequence.push(byte);
                self.control1(code, sequence, executing)
            }
            Route::Control1(code) => self.control1(code, vec![byte], executing),
            Route::DefinitionNumber => self.definition_number(byte),
            Route::Macro => {
                if let Some(number) = call {
                    return self.call(byte, number, depth, ahead);
                }
                let mut bytes = core::mem::take(&mut self.single_shift);
                bytes.push(byte);
                self.write_or_hold(&bytes)
            }
            Route::Shift if matches!(byte, SS2 | SS3) => {
                self.single_shift.push(byte);
                Ok(())
            }
            _ => self.write_or_hold(&[byte]),
        }
    }

    /// Whether the PDI being collected ends before any of `ahead`, the bytes still to come, adds
    /// data to it: a control or ESC, an opcode or a character comes first, past the shifts, the
    /// controls of other layers and into the macros called, or the stream ends. False when that
    /// is not known: a byte of a null set, or more than [`LOOKAHEAD`] bytes looked past.
    fn ends_before_data(&self, ahead: &[u8]) -> bool {
        matches!(self.old.pending, Pending::None) && self.ends_before(ahead, self.old.gl, self.old.single_shift, 0)
    }

    /// [`Self::ends_before_data`] with the left half's set and the single shift as `ahead` has
    /// changed them, inside `depth` macro calls.
    fn ends_before(&self, ahead: &[u8], gl: usize, single: Option<usize>, depth: usize) -> bool {
        let (mut gl, mut single) = (gl, single);
        for (index, &byte) in ahead.iter().enumerate() {
            match byte {
                SO => gl = 1,
                SI => gl = 0,
                SS2 => single = Some(2),
                SS3 => single = Some(3),
                0x00..=0x06 | 0x10..=0x17 => {}
                0x00..=0x1F | 0x80..=0x9F => return true,
                _ => {
                    let slot = single.unwrap_or(if byte >= 0xA0 { self.old.gr } else { gl });
                    let code = byte & 0x7F;
                    match self.old.g_sets.get(slot).copied().unwrap_or(CharSet::Primary) {
                        CharSet::Pdi => return code < 0x40,
                        CharSet::Null => return false,
                        CharSet::Macro if code == 0x7F => single = None,
                        CharSet::Macro => {
                            let body =
                                self.old.macros.get(usize::from(code.wrapping_sub(FIRST_CODE))).cloned().flatten();
                            let rest = ahead.get(index.saturating_add(1)..).unwrap_or(&[]);
                            if depth >= MAX_MACRO_DEPTH {
                                return false;
                            }
                            // An undefined macro calls nothing.
                            let Some(body) = body else {
                                single = None;
                                continue;
                            };
                            return self.ends_before(&joined(&body, rest), gl, None, depth.saturating_add(1));
                        }
                        _ => return true,
                    }
                }
            }
        }
        ahead.len() < LOOKAHEAD
    }

    /// The macro named `number` is no longer one written in place.
    fn forget(&mut self, number: u8) {
        if let Some(slot) = self.instance_of.get_mut(usize::from(number.wrapping_sub(FIRST_CODE))) {
            *slot = None;
        }
    }

    /// A C1 control, as `bytes` came; `executing` names the DEFP being recorded before it.
    fn control1(&mut self, code: u8, bytes: Vec<u8>, executing: Option<u8>) -> Result<(), Refused> {
        let naming = matches!(self.old.pending, Pending::DefNumber(_));
        match code {
            // DEF MACRO, DEFP, DEFT, DEF DRCS, DEF TEXTURE: held until the name shows what is
            // defined. DEF DRCS after DEF DRCS defines the next code at once.
            0x80..=0x84 if naming => {
                self.definition_control = bytes;
                Ok(())
            }
            // The END of a DEFP, which is written as the bytes it executed.
            END if executing.is_some() => Ok(()),
            _ => self.write_or_hold(&bytes),
        }
    }

    /// The name after a DEF control.
    fn definition_number(&mut self, number: u8) -> Result<(), Refused> {
        let mut control = core::mem::take(&mut self.definition_control);
        match &self.old.recording {
            Some(Recording::Macro { execute: false, transmit, .. }) => {
                let transmit = *transmit;
                let instance = self.instances.len();
                self.instances.push(Instance { whole: true, ..Instance::default() });
                for call in &mut self.calls {
                    // A definition inside a call is not in the body the call writes.
                    call.whole = false;
                }
                self.definition = Some(Definition { control, number, body: Vec::new(), instance, transmit });
                Ok(())
            }
            Some(Recording::Macro { execute: true, .. }) => {
                self.report.defp_unwrapped = self.report.defp_unwrapped.saturating_add(1);
                Ok(())
            }
            _ => {
                control.push(number);
                self.write_or_hold(&control)
            }
        }
    }

    /// A byte of a macro definition being recorded, already given to the old terminal.
    fn record(&mut self, byte: u8) -> Result<(), Refused> {
        if matches!(self.old.recording, Some(Recording::Macro { execute: false, .. })) {
            if let Some(definition) = &mut self.definition {
                definition.body.push(byte);
            }
            return Ok(());
        }
        let Some(mut definition) = self.definition.take() else { return Ok(()) };
        // The terminator: END, or a DEF control that begins another definition; in its 7-bit
        // form its ESC was recorded first.
        let seven_bit = byte < RIGHT_HALF;
        if seven_bit && definition.body.last() == Some(&ESC) {
            definition.body.pop();
        }
        let terminator = if seven_bit { vec![ESC, byte] } else { vec![byte] };
        let end = if seven_bit { vec![ESC, END.wrapping_sub(0x40)] } else { vec![END] };
        let code = if seven_bit { byte.wrapping_add(0x40) } else { byte };
        let index = usize::from(definition.number.wrapping_sub(FIRST_CODE) & 0x7F);
        let kept = self.old.macros.get(index).is_some_and(Option::is_some);
        if let Some(slot) = self.instance_of.get_mut(index) {
            *slot = (kept && !definition.transmit).then_some(definition.instance);
        }
        if definition.transmit {
            // DEFT keeps nothing and deletes the name's macro: written as it came.
            let mut bytes = definition.control;
            bytes.push(definition.number);
            bytes.extend_from_slice(&definition.body);
            bytes.extend_from_slice(&end);
            self.write(&bytes)?;
        } else if self.pass == Pass::First {
            let alone = self.alone(&definition.body);
            if let Some(instance) = self.instances.get_mut(definition.instance) {
                instance.alone = alone;
            }
        } else if let Some(Some(body)) = self.plan.bodies.get(definition.instance) {
            let mut bytes = definition.control;
            bytes.push(definition.number);
            bytes.extend_from_slice(body);
            bytes.extend_from_slice(&end);
            self.write(&bytes)?;
            self.report.macros_in_place = self.report.macros_in_place.saturating_add(1);
        } else {
            self.report.macros_expanded = self.report.macros_expanded.saturating_add(1);
        }
        if code == END {
            return Ok(());
        }
        // The terminator begins another definition.
        if matches!(self.old.pending, Pending::DefNumber(_)) {
            self.definition_control = terminator;
            Ok(())
        } else {
            self.write_or_hold(&terminator)
        }
    }

    /// `body` converted as if called where it is defined, for a macro never called.
    fn alone(&self, body: &[u8]) -> Option<Vec<u8>> {
        let empty = Plan::default();
        let mut converter = Converter::with(seeded(&self.old), seeded(&self.new), &empty, Pass::First);
        converter.run(body).ok()?;
        Some(converter.out)
    }

    /// A call of macro `number`, whose byte `byte` the old terminal has read.
    fn call(&mut self, byte: u8, number: u8, depth: usize, ahead: &[u8]) -> Result<(), Refused> {
        let index = usize::from(number.wrapping_sub(FIRST_CODE));
        let shift = core::mem::take(&mut self.single_shift);
        let Some(Some(body)) = self.old.macros.get(index).cloned() else {
            let mut bytes = shift;
            bytes.push(byte);
            return self.write_or_hold(&bytes);
        };
        if depth >= MAX_MACRO_DEPTH {
            // The renderer refuses to nest it: nothing is called.
            return Ok(());
        }
        let instance = self.instance_of.get(index).copied().flatten();
        let whole_start = self.pdi.is_none() || self.ends_before_data(&joined(&body, ahead));
        if whole_start && self.pdi.is_some() {
            self.end_pdi()?;
        }
        let in_place = self.pass == Pass::Second
            && self.silent == 0
            && instance.is_some_and(|instance| matches!(self.plan.bodies.get(instance), Some(Some(_))));
        if in_place {
            let mut bytes = shift;
            bytes.push(byte);
            self.write(&bytes)?;
            self.silent = self.silent.saturating_add(1);
        } else if self.silent == 0 && self.pass == Pass::Second {
            self.report.calls_expanded = self.report.calls_expanded.saturating_add(1);
        }
        if self.pass == Pass::First {
            self.calls.push(Call { instance, start: self.out.len(), whole: whole_start });
        }
        for (position, &inner) in body.iter().enumerate() {
            let rest = body.get(position.saturating_add(1)..).unwrap_or(&[]);
            if rest.len() >= LOOKAHEAD {
                self.step(inner, depth.saturating_add(1), rest)?;
            } else {
                self.step(inner, depth.saturating_add(1), &joined(rest, ahead))?;
            }
            if self.cancelled {
                break;
            }
        }
        let whole_end = !self.cancelled && self.ends_before_data(ahead);
        if whole_end && self.pdi.is_some() {
            self.end_pdi()?;
        }
        if in_place {
            self.silent = self.silent.saturating_sub(1);
        }
        if self.pass == Pass::First
            && let Some(call) = self.calls.pop()
            && let Some(record) = call.instance.and_then(|instance| self.instances.get_mut(instance))
        {
            record.calls = record.calls.saturating_add(1);
            let written = self.out.get(call.start..).unwrap_or(&[]);
            let same = record.body.as_deref().is_none_or(|body| body == written);
            record.whole = record.whole && call.whole && whole_end && same;
            if record.body.is_none() {
                record.body = Some(written.to_vec());
            }
        }
        Ok(())
    }

    /// Ends the PDI being collected: the old terminal runs it, and it is written with its
    /// operands mapped.
    fn end_pdi(&mut self) -> Result<(), Refused> {
        let Some(collecting) = self.pdi.take() else { return Ok(()) };
        let inside = matches!(self.old.recording, Some(Recording::Drcs { .. } | Recording::Texture { .. }));
        let mut bytes = vec![collecting.opcode];
        bytes.extend_from_slice(&collecting.before);
        if let Some((opcode, data)) = self.old.pdi.clone() {
            let values = convert_pdi(opcode, &data, self.old.domain, inside, &mut self.report, collecting.offset)?;
            let column = if collecting.right_half.unwrap_or(collecting.opcode >= RIGHT_HALF) {
                RIGHT_HALF | DATA_BIT
            } else {
                DATA_BIT
            };
            bytes.extend(values.iter().map(|value| column | (value & DATA_MASK)));
        }
        bytes.extend_from_slice(&collecting.after);
        self.old.flush(&mut self.old_surface);
        self.write(&bytes)?;
        if self.silent == 0 {
            self.new.flush(&mut self.new_surface);
        }
        Ok(())
    }

    /// Writes `bytes` among a PDI's data if one is collecting (they do not end it), else to the
    /// result.
    fn write_or_hold(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(pdi) = &mut self.pdi {
            if pdi.right_half.is_none() {
                pdi.before.extend_from_slice(bytes);
            } else {
                pdi.after.extend_from_slice(bytes);
            }
            return Ok(());
        }
        self.write(bytes)
    }

    /// Writes `bytes` to the result, and gives them to the new terminal.
    fn write(&mut self, bytes: &[u8]) -> Result<(), Refused> {
        if self.silent > 0 || bytes.is_empty() {
            return Ok(());
        }
        self.out.extend_from_slice(bytes);
        if self.out.len() > MAX_PICTURE_STREAM_BYTES {
            return Err(Refused::TooLarge { bytes: self.out.len() });
        }
        self.new.run(&mut self.new_surface, bytes, false);
        Ok(())
    }

    /// Refuses a line feed that scrolls the display (DEC-7716 item 15).
    fn check_line_feed(&self, byte: u8) -> Result<(), Refused> {
        let old = &self.old;
        if !old.text.scroll || old.auto_wrapped != 0 || old.area() != (0, 0, ONE, old.display_top) {
            return Ok(());
        }
        let step = old.row_step();
        let step = if byte == 0x0A { step } else { step.negated() };
        if old.fits(old.cursor.plus(step), old.area()) { Ok(()) } else { Err(Refused::Scroll { offset: self.offset }) }
    }

    /// Refuses a character whose automatic new line scrolled the display.
    fn check_wrap(&self, before: Point) -> Result<(), Refused> {
        let old = &self.old;
        if !old.text.scroll || old.auto_wrapped != 2 || old.area() != (0, 0, ONE, old.display_top) {
            return Ok(());
        }
        let across = matches!(old.text.path, super::Path::Right | super::Path::Left);
        let stayed = if across { old.cursor.y == before.y } else { old.cursor.x == before.x };
        if stayed { Err(Refused::Scroll { offset: self.offset }) } else { Ok(()) }
    }

    /// How a PDI is written in the old terminal's state now: see [`pdi_invocation`].
    fn invocation(&self) -> Option<(Vec<u8>, bool, Vec<u8>)> {
        pdi_invocation(&self.old)
    }

    /// Writes the PDIs `commands` (each an opcode and its data values) in the state now, and
    /// runs them in the new terminal. False when no G-set holds the PDI set.
    fn command(&mut self, commands: &[(u8, Vec<u8>)]) -> Result<bool, Refused> {
        if commands.is_empty() {
            return Ok(true);
        }
        let Some((before, right, after)) = self.invocation() else { return Ok(false) };
        let half = if right { RIGHT_HALF } else { 0 };
        let mut bytes = before;
        for (opcode, data) in commands {
            bytes.push(half | opcode);
            bytes.extend(data.iter().map(|value| half | DATA_BIT | (value & DATA_MASK)));
        }
        bytes.extend_from_slice(&after);
        self.write(&bytes)?;
        self.new.flush(&mut self.new_surface);
        Ok(true)
    }

    /// Before a byte that reads the state for `need`, writes what makes the new terminal's state
    /// the old one's, mapped.
    fn reconcile(&mut self, need: Need) -> Result<(), Refused> {
        let old = &self.old;
        if self.silent > 0
            || old.single_shift.is_some()
            || !old.word.is_empty()
            || !old.joining.held.is_empty()
            || old.pending_accent.is_some()
            || !matches!(old.pending, Pending::None)
            || !self.escape.is_empty()
            || self.pdi.is_some()
        {
            return Ok(());
        }
        let inside = matches!(old.recording, Some(Recording::Drcs { .. } | Recording::Texture { .. }));
        let (across, up, size) =
            if inside { (Map::Same, Map::Same, Map::Same) } else { (Map::Across, Map::Scaled, Map::Scaled) };
        let mut commands: Vec<(u8, Vec<u8>)> = Vec::new();
        // DOMAIN and the pel. INCREMENTAL POINT steps a zero pel by the smallest value of the
        // domain (section 5.3.3.6.3), which the converted domain makes smaller: it is written.
        let mut pel = old.pel;
        if need == Need::Pdi(INCREMENTAL_POINT) {
            let bits = u32::try_from(old.domain.multi_bytes).unwrap_or(3).saturating_mul(3);
            let smallest = (ONE >> bits.saturating_sub(1).min(FRACTION_BITS)).max(1);
            if pel.x == 0 {
                pel.x = smallest;
            }
            if pel.y == 0 {
                pel.y = smallest;
            }
        }
        let pel = point_steps(pel, size, size);
        if self.new.domain != domain_for(old.domain) || self.new.pel != point_units(pel) {
            let mut data = vec![domain_byte(old.domain.single_bytes)];
            push_operand(&mut data, pel);
            commands.push((DOMAIN, data));
            self.report.domains = self.report.domains.saturating_add(1);
        }
        let mask = point_steps(old.mask_size, Map::Scaled, Map::Scaled);
        if self.new.mask_size != point_units(mask) {
            let mut data = vec![texture_byte(old.fill, old.highlight, old.line)];
            push_operand(&mut data, mask);
            commands.push((TEXTURE, data));
            self.report.textures = self.report.textures.saturating_add(1);
        }
        let field = point_steps(old.text.size, Map::Scaled, Map::Scaled);
        if field.0 != 0 && field.1 != 0 && self.new.text.size != point_units(field) {
            let text = old.text;
            let path = match text.path {
                super::Path::Right => 0,
                super::Path::Left => 1,
                super::Path::Up => 2,
                super::Path::Down => 3,
            };
            let motion = match text.motion {
                Motion::Together => 0,
                Motion::CursorLeads => 1,
                Motion::PointLeads => 2,
                Motion::Independent => 3,
            };
            let mut data = vec![
                ((text.spacing & 0b11) << 4) | (path << 2) | (text.rotation & 0b11),
                ((text.cursor_style & 0b11) << 4) | (motion << 2) | (text.rows & 0b11),
            ];
            push_operand(&mut data, field);
            commands.push((TEXT, data));
            self.report.text_fields = self.report.text_fields.saturating_add(1);
        }
        let display = (Point::default(), Point::new(ONE, old.display_top));
        let wanted = match old.field {
            None if need == Need::Pdi(INCREMENTAL_POINT) && !inside => Some(display),
            other => other,
        };
        let wanted = wanted.map(|(origin, extent)| (point_steps(origin, across, up), point_steps(extent, size, size)));
        if self.new.field != wanted.map(|(origin, extent)| (point_units(origin), point_units(extent))) {
            let mut data = Vec::new();
            if let Some((origin, extent)) = wanted {
                push_operand(&mut data, origin);
                push_operand(&mut data, extent);
            }
            commands.push((FIELD, data));
            self.report.fields = self.report.fields.saturating_add(1);
        }
        if !self.command(&commands)? {
            self.report.inexact = self.report.inexact.saturating_add(1);
            return Ok(());
        }
        match need {
            Need::Pdi(TEXT) => self.place_cursor(across, up),
            Need::Pdi(opcode) if uses_point(opcode) => {
                let point = point_steps(self.old.point, across, up);
                if far(self.new.point, point_units(point)) {
                    let mut data = Vec::new();
                    push_operand(&mut data, point);
                    self.command(&[(POINT_SET, data)])?;
                    self.report.positions = self.report.positions.saturating_add(1);
                }
                Ok(())
            }
            Need::Text if !inside => self.place_cursor(across, up),
            _ => Ok(()),
        }
    }

    /// Puts the new terminal's cursor where the old one's is, mapped, by a POINT SET that the
    /// cursor follows (section 5.3.2.3.7).
    fn place_cursor(&mut self, across: Map, up: Map) -> Result<(), Refused> {
        let wanted = point_units(point_steps(self.old.cursor, across, up));
        if !far(self.new.cursor, wanted) {
            return Ok(());
        }
        if !matches!(self.new.text.motion, Motion::Together | Motion::PointLeads) {
            self.report.inexact = self.report.inexact.saturating_add(1);
            return Ok(());
        }
        let at = wanted.plus(self.new.alignment());
        let mut data = Vec::new();
        push_operand(&mut data, point_steps(at, Map::Same, Map::Same));
        if !self.command(&[(POINT_SET, data)])? || far(self.new.cursor, wanted) {
            self.report.inexact = self.report.inexact.saturating_add(1);
        }
        self.report.positions = self.report.positions.saturating_add(1);
        Ok(())
    }
}

/// How a PDI is written in `terminal`'s state: the bytes that invoke the PDI set into the left
/// half before it and restore the left half after it, and whether it is written in the right
/// half; `None` when no G-set holds the PDI set.
fn pdi_invocation(terminal: &Terminal) -> Option<(Vec<u8>, bool, Vec<u8>)> {
    let holds = |slot: usize| terminal.g_sets.get(slot) == Some(&CharSet::Pdi);
    if holds(terminal.gl) {
        return Some((Vec::new(), false, Vec::new()));
    }
    if holds(terminal.gr) {
        return Some((Vec::new(), true, Vec::new()));
    }
    let shift = |slot: usize| match slot {
        0 => vec![SI],
        1 => vec![SO],
        2 => vec![ESC, 0x6E],
        _ => vec![ESC, 0x6F],
    };
    let slot = (0..4).find(|slot| holds(*slot))?;
    Some((shift(slot), false, shift(terminal.gl)))
}

/// The last dot of the left band: the dots of the raster wholly outside the old screen, whose
/// edges lie on 960 × 7/50 = 134.4 and 960 × 43/50 = 825.6 dots (each dot is its centre ± 1/2),
/// ⌊W · 7/50 − 1/2⌋ and ⌈W · 43/50 + 1/2⌉ over the common denominator 2 · 50. A dot partly
/// inside, 134 or 826, keeps what the picture draws there, as the converted picture's own edge
/// pixels land on it.
const LEFT_BAND_LAST_DOT: i64 =
    (2 * RASTER_WIDTH as i64 * SHIFT_NUMERATOR - SHIFT_DENOMINATOR).div_euclid(2 * SHIFT_DENOMINATOR);
/// The first dot of the right band: see [`LEFT_BAND_LAST_DOT`].
const RIGHT_BAND_FIRST_DOT: i64 =
    (2 * RASTER_WIDTH as i64 * (SHIFT_DENOMINATOR - SHIFT_NUMERATOR) + SHIFT_DENOMINATOR + 2 * SHIFT_DENOMINATOR - 1)
        .div_euclid(2 * SHIFT_DENOMINATOR);

/// Crops a converted picture to the old screen, as PP3 cut it off: after everything `stream`
/// draws, the side bands (the dots wholly left of 7/50 and right of 43/50 of the unit screen, 0
/// to 133 and 827 to 959) are painted in the page's background, the colour-map entry the
/// display was last cleared to, which is what they show where nothing is drawn. `stream` is a
/// stream [`widen`] wrote and `font` the font it was converted with. A picture drawing into the
/// bands shows there what PP3 never showed; cropping is for the pictures whose composition
/// ends at the old screen's edge (the NAPLPS demonstration channel's band rule).
///
/// `entry` paints the bands in that colour-map entry instead: for a picture whose cleared
/// background PP3 never showed, because it covers the whole old screen with a ground of another
/// colour, so that the bands would stand out from the picture in a colour its author never
/// saw.
///
/// `None` when `entry` is not an entry of the colour map, when the stream ends where the
/// commands cannot follow it (inside a definition, an
/// escape sequence, a shift or a control waiting for its byte, or with no G-set holding the PDI
/// set), when they would not select the entry, or when the stream with them would
/// be over [`MAX_PICTURE_STREAM_BYTES`] or stop at the work limit.
#[must_use]
pub fn crop_bands(stream: &[u8], font: Option<&Arc<StrokeFont>>, entry: Option<u8>) -> Option<Vec<u8>> {
    let size = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    let mut surface = Geometry {
        width: size(RECEIVER_CANVAS_WIDTH),
        height: size(RECEIVER_CANVAS_HEIGHT),
        view: UnitScreenView::NEOTELETEXT,
    };
    let mut terminal = terminal(font);
    terminal.run(&mut surface, &[], false);
    terminal.run(&mut surface, stream, false);
    if terminal.recording.is_some() || terminal.single_shift.is_some() || !matches!(terminal.pending, Pending::None) {
        return None;
    }
    let (before, right, after) = pdi_invocation(&terminal)?;
    let half = if right { RIGHT_HALF } else { 0 };
    let bits = terminal.palette.bits();
    let entry = match entry {
        None => terminal.screen_colour(),
        Some(entry) if u32::from(entry) < 1u32.checked_shl(bits).unwrap_or(u32::MAX) => entry,
        Some(_) => return None,
    };
    // TEXTURE: solid fill, no highlight, solid line; the mask size is left as it is.
    let mut commands: Vec<(u8, Vec<u8>)> =
        vec![(TEXTURE, vec![texture_byte(FillPattern::Solid, false, LineTexture::Solid)])];
    // SELECT COLOR with the entry as one single-value operand of the stream's domain, its most
    // significant bits naming the entry (section 5.3.2.6.1).
    let single_bytes = terminal.domain.single_bytes.clamp(1, 4);
    let width = DATA_BITS.saturating_mul(u32::try_from(single_bytes).unwrap_or(4));
    let value = if width >= bits {
        u32::from(entry).wrapping_shl(width.saturating_sub(bits))
    } else {
        u32::from(entry).wrapping_shr(bits.saturating_sub(width))
    };
    let colour: Vec<u8> = (0..single_bytes)
        .rev()
        .map(|index| {
            let shift = DATA_BITS.saturating_mul(u32::try_from(index).unwrap_or(0));
            u8::try_from(value.wrapping_shr(shift) & u32::from(DATA_MASK)).unwrap_or(0)
        })
        .collect();
    commands.push((SELECT_COLOUR, colour));
    // DOMAIN at six-byte operands, keeping the single-value length, with the logical pel (0, 0),
    // one dot of the raster (DEC-7716 item 6): a filled rectangle's edge is drawn with the pel,
    // so a larger one would reach past the old screen's edge into the picture.
    let mut domain = vec![domain_byte(single_bytes)];
    push_operand(&mut domain, (0, 0));
    commands.insert(0, (DOMAIN, domain));
    // The bands, from a dot below the display to a dot above it and a dot beyond the canvas
    // outside; inside, each ends on the centre of its last dot (see [`LEFT_BAND_LAST_DOT`]),
    // where the rectangle's edge is drawn.
    let dot = nearest(1i128 << OPERAND_FRACTION_BITS, i128::from(RASTER_WIDTH));
    let centre = |dot: i64| nearest(i128::from(dot) << OPERAND_FRACTION_BITS, i128::from(RASTER_WIDTH));
    let whole = steps(ONE, Map::Same);
    let bottom = dot.saturating_neg();
    let height = steps(terminal.display_top, Map::Same).saturating_add(dot.saturating_mul(2));
    for (from, to) in
        [(dot.saturating_neg(), centre(LEFT_BAND_LAST_DOT)), (centre(RIGHT_BAND_FIRST_DOT), whole.saturating_add(dot))]
    {
        let mut data = Vec::new();
        push_operand(&mut data, (from, bottom));
        push_operand(&mut data, (to.saturating_sub(from), height));
        commands.push((SET_RECTANGLE_FILLED, data));
    }
    let mut bytes = before;
    for (opcode, data) in &commands {
        bytes.push(half | opcode);
        bytes.extend(data.iter().map(|value| half | DATA_BIT | (value & DATA_MASK)));
    }
    bytes.extend_from_slice(&after);
    terminal.run(&mut surface, &bytes, false);
    if terminal.colour != entry {
        return None;
    }
    let mut out = Vec::with_capacity(stream.len().saturating_add(bytes.len()));
    out.extend_from_slice(stream);
    out.extend_from_slice(&bytes);
    if out.len() > MAX_PICTURE_STREAM_BYTES || stops_at_work(&out, UnitScreenView::NEOTELETEXT, font) {
        return None;
    }
    Some(out)
}

/// `first` followed by `then`, [`LOOKAHEAD`] bytes at most.
fn joined(first: &[u8], then: &[u8]) -> Vec<u8> {
    first.iter().chain(then).copied().take(LOOKAHEAD).collect()
}

/// Whether two places are further apart than [`TOLERANCE`] on either axis.
fn far(a: Point, b: Point) -> bool {
    let apart = |a: Unit, b: Unit| i64::from(a).saturating_sub(i64::from(b)).saturating_abs() > TOLERANCE;
    apart(a.x, b.x) || apart(a.y, b.y)
}

/// TEXTURE's fixed-format byte for a fill pattern, highlighting and line texture (section
/// 5.3.2.4), as the terminal reads it.
fn texture_byte(fill: FillPattern, highlight: bool, line: LineTexture) -> u8 {
    let fill = match fill {
        FillPattern::Solid => 0,
        FillPattern::Vertical => 1,
        FillPattern::Horizontal => 2,
        FillPattern::Cross => 3,
        FillPattern::Mask(mask) => 4u8.saturating_add(mask & 0b11),
    };
    let line = match line {
        LineTexture::Solid => 0,
        LineTexture::Dotted => 1,
        LineTexture::Dashed => 2,
        LineTexture::DotDash => 3,
    };
    (fill << 3) | (u8::from(highlight) << 2) | line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_screen_lands_centred_on_the_new() {
        // The old left edge on 7/50, the right on 43/50, the top 25/32 on 9/16.
        assert_eq!(steps(0, Map::Across), 18_350);
        assert_eq!(steps(ONE, Map::Across), 112_722);
        assert_eq!(steps(crate::fixed::fraction(25, 32), Map::Scaled), 73_728);
        assert_eq!(units(73_728), crate::fixed::fraction(9, 16));
        assert_eq!(steps(-ONE, Map::Scaled), -94_372);
        assert_eq!(steps(ONE, Map::Same), 131_072);
    }

    #[test]
    fn a_colour_reads_back_the_same() {
        for colour in [[0, 0, 0], [255, 255, 255], [255, 0, 128], [17, 200, 3]] {
            let mut data = Vec::new();
            push_colour(&mut data, colour);
            let bytes: Vec<u8> = data.iter().map(|value| DATA_BIT | value).collect();
            let six = Domain { single_bytes: 1, multi_bytes: 6, three_d: false };
            assert_eq!(Reader::new(&bytes).colour(six), Some(colour));
        }
    }

    #[test]
    fn the_bands_are_the_dots_wholly_outside_the_old_screen() {
        assert_eq!((LEFT_BAND_LAST_DOT, RIGHT_BAND_FIRST_DOT), (133, 827));
    }

    #[test]
    fn the_domain_byte_keeps_the_single_value_length() {
        assert_eq!(Domain::from_byte(domain_byte(2)), Domain { single_bytes: 2, multi_bytes: 6, three_d: false });
        assert_eq!(texture_byte(FillPattern::Mask(2), true, LineTexture::Dashed), 0b11_0110);
    }
}
