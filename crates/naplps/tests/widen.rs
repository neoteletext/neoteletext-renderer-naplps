//! Converting a picture authored for PP3's screen to NeoTeletext's 960 by 540 raster
//! (`naplps::widen`; DEC-7716 items 14 and 15, TODO-7718 step 6): what the original draws in
//! PP3's view, the result draws scaled by 18/25 and centred, the refusals refuse, and macros are
//! written in place or expanded as the design says.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

use std::sync::Arc;

use naplps::limits::{MAX_PDI_BYTES, MAX_PICTURE_STREAM_BYTES};
use naplps::widen::{Refused, crop_bands, widen};
use naplps::{Canvas, Event, StrokeFont, Terminal, UnitScreenView, Validator, multi_value_operand};

/// NeoTeletext's own stroke font, the receiver's.
const FONT: &str = include_str!("../../../fonts/neoteletext.strokes");
/// The colour map's bits: 16 entries, as the sample pages use.
const PALETTE_BITS: u32 = 4;
/// The original's canvas: PP3's view at the scale of the result's 1,920 by 1,080, 18/25 of
/// 1,920 wide (the verification of DEC-7716 item 15).
const ORIGINAL: (u32, u32) = (1382, 1080);
/// The result's canvas, the raster doubled.
const CONVERTED: (u32, u32) = (1920, 1080);
/// The result's first column inside the old screen: 7/50 of 1,920 is 268.8.
const FIRST_COLUMN: u32 = 269;
/// The side bands: two dots beyond each edge of the old screen (dots 134.4 and 825.6), as
/// `naplps-render convert` counts them.
const BAND_LEFT_END: u32 = 264;
/// See [`BAND_LEFT_END`].
const BAND_RIGHT_START: u32 = 1656;
/// SO: the PDI set into use.
const SO: u8 = 0x0E;
/// SI: the primary set into use.
const SI: u8 = 0x0F;
/// The opcodes used (ANSI X3.110-1983 section 5.3, Figure 9).
const DOMAIN: u8 = 0x21;
/// POINT SET (ABSOLUTE).
const POINT_SET: u8 = 0x24;
/// POINT SET (RELATIVE).
const POINT_SET_RELATIVE: u8 = 0x25;
/// LINE (RELATIVE).
const LINE_RELATIVE: u8 = 0x29;
/// SET ARC (FILLED).
const SET_ARC_FILLED: u8 = 0x2F;
/// SET RECTANGLE (FILLED).
const SET_RECTANGLE_FILLED: u8 = 0x33;
/// SET POLYGON (FILLED).
const SET_POLYGON_FILLED: u8 = 0x37;
/// TEXTURE.
const TEXTURE: u8 = 0x23;
/// INCREMENTAL POINT.
const INCREMENTAL_POINT: u8 = 0x39;
/// SET COLOR.
const SET_COLOUR: u8 = 0x3C;
/// ESC, and the locking shift of G3 into the left half (section 4.3.2).
const ESC: u8 = 0x1B;
/// The DEF MACRO, DEFP and END controls in their 8-bit form (section 6.2).
const DEF_MACRO: u8 = 0x80;
/// DEFP.
const DEFP: u8 = 0x81;
/// END.
const END: u8 = 0x85;
/// The sequence that designates the macro set as G2, and SS2, which calls a macro from it.
const DESIGNATE_MACROS_AS_G2: [u8; 4] = [0x1B, 0x2E, 0x20, 0x7A];
/// SINGLE SHIFT 2.
const SS2: u8 = 0x19;
/// SCROLL ON (section 6.2.7.10).
const SCROLL_ON: u8 = 0x97;
/// The data bit of an operand byte.
const DATA: u8 = 0x40;

/// A three-byte operand (the default domain) of a point in 256ths of the unit screen.
fn operand(x: i64, y: i64) -> Vec<u8> {
    let mut out = Vec::new();
    multi_value_operand(x, y, 3, &mut out);
    out
}

/// A PDI of `opcode` with `operands`.
fn pdi(opcode: u8, operands: &[(i64, i64)]) -> Vec<u8> {
    let mut out = vec![opcode];
    for &(x, y) in operands {
        out.extend(operand(x, y));
    }
    out
}

fn font() -> Arc<StrokeFont> {
    Arc::new(StrokeFont::parse(FONT).expect("the font parses"))
}

/// `stream` drawn on a canvas of `size` showing `view`: each pixel's colour.
fn drawn(stream: &[u8], (width, height): (u32, u32), view: UnitScreenView) -> (Vec<[u8; 3]>, [u8; 3]) {
    let mut canvas = Canvas::new(width, height, view).expect("a canvas");
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.set_font(font());
    terminal.feed(&mut canvas, stream);
    terminal.finish(&mut canvas);
    let colours = terminal.palette().at(0);
    let background = colours[usize::from(terminal.screen_colour())];
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.push(colours[usize::from(canvas.pixel(x, y).expect("inside"))]);
        }
    }
    (pixels, background)
}

/// What the verification by drawing finds: the share of the old screen's pixels that differ, in
/// parts per ten thousand, and the side bands' pixels that are not the background.
struct Comparison {
    differing: u64,
    band: u64,
}

fn compare(original: &[u8], converted: &[u8]) -> Comparison {
    let (old, _) = drawn(original, ORIGINAL, UnitScreenView::PP3);
    let (new, background) = drawn(converted, CONVERTED, UnitScreenView::NEOTELETEXT);
    let mut differing = 0;
    for y in 0..ORIGINAL.1 {
        for x in 0..ORIGINAL.0 {
            if old[(y * ORIGINAL.0 + x) as usize] != new[(y * CONVERTED.0 + x + FIRST_COLUMN) as usize] {
                differing += 1;
            }
        }
    }
    let mut band = 0;
    for y in 0..CONVERTED.1 {
        for x in (0..BAND_LEFT_END).chain(BAND_RIGHT_START..CONVERTED.0) {
            if new[(y * CONVERTED.0 + x) as usize] != background {
                band += 1;
            }
        }
    }
    Comparison { differing: differing * 10_000 / u64::from(ORIGINAL.0 * ORIGINAL.1), band }
}

/// The result of converting `stream`, which must not be refused.
fn converted(stream: &[u8]) -> naplps::widen::Widened {
    widen(stream, Some(&font())).expect("the stream converts")
}

/// Whether the receiver's validator refuses nothing in `stream`.
fn draws_clean(stream: &[u8]) -> bool {
    let mut validator = Validator::new();
    validator.set_font(font());
    let mut events = validator.feed(stream);
    events.extend(validator.finish());
    !events.contains(&Event::WorkLimitReached) && validator.diagnostics().refused() == 0
}

/// A picture of the shapes whose operands the conversion maps: points, a line, a rectangle, an
/// arc and a polygon, in colour.
fn shapes() -> Vec<u8> {
    let mut stream = vec![SO];
    stream.extend([SET_COLOUR, DATA | 0b11_1111, DATA, DATA]);
    stream.extend(pdi(SET_RECTANGLE_FILLED, &[(16, 16), (100, 60)]));
    stream.extend(pdi(POINT_SET, &[(140, 20)]));
    stream.extend(pdi(LINE_RELATIVE, &[(80, 100), (-40, 20)]));
    stream.extend(pdi(SET_ARC_FILLED, &[(60, 120), (30, 30), (30, -30)]));
    stream.extend(pdi(SET_POLYGON_FILLED, &[(150, 150), (60, 0), (-30, 40)]));
    stream
}

#[test]
fn shapes_land_where_the_old_screen_lands() {
    let original = shapes();
    let widened = converted(&original);
    let found = compare(&original, &widened.stream);
    // Edges move by at most a pixel where the two rasters round a dot differently.
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
    assert_eq!(found.band, 0, "nothing is drawn in the side bands");
    assert!(widened.report.operands >= 10, "{:?}", widened.report);
    assert!(draws_clean(&widened.stream));
}

#[test]
fn a_pdi_ended_by_an_escape_sequence_keeps_its_operands() {
    // ESC ends a PDI's data in the terminal: the rectangle is drawn before the locking shift.
    let mut original = vec![SO];
    original.extend(pdi(SET_RECTANGLE_FILLED, &[(16, 16), (100, 60)]));
    original.extend([ESC, 0x6F]);
    let widened = converted(&original);
    let found = compare(&original, &widened.stream);
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
    assert_eq!(widened.report.operands, 2, "{:?}", widened.report);
}

#[test]
fn text_follows_the_display_geometry() {
    // Text at the power-up home position, a carriage return and line feed, an automatic new
    // line at the right edge, and a home: each a place the terminal sets by the display's size.
    let mut original = b"FIRST LINE\r\nSECOND".to_vec();
    original.extend(std::iter::repeat_n(b'W', 50));
    original.extend([0x1E]);
    original.extend(b"HOME");
    let widened = converted(&original);
    let found = compare(&original, &widened.stream);
    // Strokes drawn at another size round to other pixels: 0.77 % differ, all of it inside
    // the letters (looked at, 6 December 2026).
    assert!(found.differing < 100, "{} parts in 10,000 differ", found.differing);
    assert_eq!(found.band, 0);
    assert!(widened.report.positions >= 3, "{:?}", widened.report);
    assert_eq!(widened.report.inexact, 0);
}

#[test]
fn incremental_point_takes_the_old_display_as_its_field() {
    // INCREMENTAL POINT without a field paints the display area (section 5.3.3.6): the result
    // carries a FIELD of the old screen's place.
    let mut original = vec![SO, DOMAIN, DATA | 0b00_1000, SET_COLOUR, DATA | 0b11_1111, DATA, DATA];
    original.extend([INCREMENTAL_POINT, DATA | 0b0100]);
    original.extend(std::iter::repeat_n(DATA | 0b10_1010, 400));
    let widened = converted(&original);
    assert_eq!(widened.report.fields, 1, "{:?}", widened.report);
    let found = compare(&original, &widened.stream);
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
    assert_eq!(found.band, 0);
}

#[test]
fn a_three_dimensional_domain_is_refused() {
    let original = [SO, DOMAIN, DATA | 0b10_0000];
    assert_eq!(widen(&original, None), Err(Refused::ThreeDimensions { offset: 1 }));
}

#[test]
fn scrolling_the_display_is_refused() {
    let mut original = vec![SCROLL_ON];
    for _ in 0..30 {
        original.extend(b"LINE\r\n");
    }
    assert!(matches!(widen(&original, None), Err(Refused::Scroll { .. })));
    // Without scrolling the cursor wraps to the top, which the result does too.
    let quiet: Vec<u8> = original[1..].to_vec();
    assert!(widen(&quiet, None).is_ok());
}

#[test]
fn a_pdi_too_long_at_six_byte_operands_is_refused() {
    let mut original = vec![SO, POINT_SET_RELATIVE];
    let count = MAX_PDI_BYTES / 3 - 1;
    for _ in 0..count {
        original.extend(operand(0, 0));
    }
    assert!(draws_clean(&original), "the original is within the bound");
    assert!(matches!(widen(&original, None), Err(Refused::PdiTooLong { .. })));
}

#[test]
fn a_result_over_the_picture_bound_is_refused() {
    // Each relative POINT SET of four bytes becomes seven.
    let mut original = vec![SO];
    while original.len() < MAX_PICTURE_STREAM_BYTES * 4 / 7 + 64 {
        original.extend(pdi(POINT_SET_RELATIVE, &[(0, 0)]));
    }
    assert!(matches!(widen(&original, None), Err(Refused::TooLarge { .. })));
}

/// DEF MACRO `name` with `body`, terminated by END.
fn define(name: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![DEF_MACRO, name];
    out.extend(body);
    out.push(END);
    out
}

#[test]
fn a_macro_called_alike_is_written_in_place() {
    // The body starts with an opcode, so each call ends the PDI before it at a whole
    // instruction.
    let mut original = vec![SO];
    original.extend(define(0x21, &pdi(LINE_RELATIVE, &[(10, 10)])));
    original.extend(DESIGNATE_MACROS_AS_G2);
    original.extend(pdi(POINT_SET, &[(20, 20)]));
    for _ in 0..3 {
        original.extend([SS2, 0x21]);
    }
    let widened = converted(&original);
    assert_eq!((widened.report.macros_in_place, widened.report.macros_expanded), (1, 0), "{:?}", widened.report);
    let calls = widened.stream.windows(2).filter(|pair| *pair == [SS2, 0x21]).count();
    assert_eq!(calls, 3, "the calls stay calls");
    let found = compare(&original, &widened.stream);
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
}

#[test]
fn a_macro_that_reads_the_display_geometry_is_expanded() {
    // A carriage return in the body: its first call starts at the power-up position, its second
    // after text, so the two calls are written differently.
    let mut original = define(0x21, b"\rAB");
    original.extend(DESIGNATE_MACROS_AS_G2);
    original.extend([SS2, 0x21]);
    original.extend(b"\n\nXYZ");
    original.extend([SS2, 0x21]);
    let widened = converted(&original);
    assert_eq!(widened.report.macros_in_place, 0, "{:?}", widened.report);
    assert_eq!(widened.report.macros_expanded, 1);
    assert_eq!(widened.report.calls_expanded, 2);
    let found = compare(&original, &widened.stream);
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
}

#[test]
fn defp_is_written_as_what_it_executes() {
    let mut original = vec![DEFP, 0x22, SO];
    original.extend(pdi(SET_RECTANGLE_FILLED, &[(16, 16), (100, 60)]));
    original.extend([SI, END]);
    let widened = converted(&original);
    assert_eq!(widened.report.defp_unwrapped, 1);
    assert!(!widened.stream.contains(&DEFP), "no DEFP is written");
    let found = compare(&original, &widened.stream);
    assert!(found.differing < 50, "{} parts in 10,000 differ", found.differing);
}

#[test]
fn a_converted_stream_converts_again_without_refusal() {
    // Idempotent in kind, not in bytes: the result is itself a valid stream.
    let widened = converted(&shapes());
    assert!(draws_clean(&widened.stream));
    assert!(widen(&widened.stream, None).is_ok());
}

/// A picture drawing beyond both edges of the old screen, which ends with vertical hatching in
/// force and the primary set in the left half.
fn into_the_bands() -> Vec<u8> {
    let mut stream = vec![SO];
    stream.extend([SET_COLOUR, DATA | 0b11_1111, DATA, DATA]);
    // From x = −40/256 to 215/256, and from 40/256 to 295/256.
    stream.extend(pdi(SET_RECTANGLE_FILLED, &[(-40, 10), (255, 100)]));
    stream.extend(pdi(SET_RECTANGLE_FILLED, &[(40, 120), (255, 60)]));
    stream.extend([TEXTURE, DATA | 0b00_1000, SI]);
    stream
}

#[test]
fn cropping_paints_the_bands_and_keeps_the_old_screen() {
    let original = into_the_bands();
    let widened = converted(&original);
    assert!(compare(&original, &widened.stream).band > 0, "the picture draws into the bands");
    let cropped = crop_bands(&widened.stream, Some(&font()), None).expect("the stream can be cropped");
    assert!(cropped.starts_with(&widened.stream), "the crop follows the stream");
    assert!(draws_clean(&cropped));
    let uncropped_found = compare(&original, &widened.stream);
    let cropped_found = compare(&original, &cropped);
    assert_eq!(cropped_found.band, 0, "the bands are the background");
    assert_eq!(cropped_found.differing, uncropped_found.differing, "the old screen is unchanged");
    // On the receiver's own canvas: the dots wholly outside the old screen (0 to 133 and 827 to
    // 959) are the background, every other dot is as the stream drew it.
    let receiver = (960, 540);
    let (before, _) = drawn(&widened.stream, receiver, UnitScreenView::NEOTELETEXT);
    let (after, background) = drawn(&cropped, receiver, UnitScreenView::NEOTELETEXT);
    let mut painted = 0;
    for y in 0..receiver.1 {
        for x in 0..receiver.0 {
            let index = (y * receiver.0 + x) as usize;
            if x <= 133 || x >= 827 {
                assert_eq!(after[index], background, "dot ({x}, {y}) of a band");
                painted += usize::from(before[index] != background);
            } else {
                assert_eq!(after[index], before[index], "dot ({x}, {y}) of the old screen");
            }
        }
    }
    assert!(painted > 0, "the crop painted over what the stream drew in the bands");
}

#[test]
fn a_stream_ending_inside_a_definition_is_not_cropped() {
    let mut stream = converted(&shapes()).stream;
    stream.extend([DEF_MACRO, 0x21, SO]);
    assert_eq!(crop_bands(&stream, Some(&font()), None), None);
}

#[test]
fn cropping_in_an_entry_paints_the_bands_in_its_colour() {
    let widened = converted(&into_the_bands());
    // Entry 6 is not the background's: its colour is the power-up map's, which no command here changes.
    let cropped = crop_bands(&widened.stream, Some(&font()), Some(6)).expect("the stream can be cropped in entry 6");
    let receiver = (960, 540);
    let (after, background) = drawn(&cropped, receiver, UnitScreenView::NEOTELETEXT);
    let band = after[(270 * receiver.0) as usize];
    assert_ne!(band, background, "the band is not the background");
    for y in 0..receiver.1 {
        for x in (0..=133).chain(827..960) {
            assert_eq!(after[(y * receiver.0 + x) as usize], band, "dot ({x}, {y}) of a band");
        }
    }
    assert_eq!(crop_bands(&widened.stream, Some(&font()), Some(16)), None, "a 16-entry map has no entry 16");
}
