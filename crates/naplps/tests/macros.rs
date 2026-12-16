//! How much a stream's macros may hold (ANSI X3.110-1983 section 6.2.2; REQ-5910, REQ-5996):
//! one bound, on the bytes of every definition together, and no bound on one definition
//! besides it (REQ-7743, DEC-7745). Each test names what it verifies.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

use naplps::limits::{MAX_ALL_MACRO_BYTES, MAX_PICTURE_STREAM_BYTES};
use naplps::{Canvas, Refusal, Terminal, UnitScreenView};

const ESC: u8 = 0x1B;
const SO: u8 = 0x0E;
const SI: u8 = 0x0F;
const SS2: u8 = 0x19;
const NUL: u8 = 0x00;
const DEF_MACRO: u8 = 0x80;
const END: u8 = 0x85;
/// The macro set designated into G2 (Table 1), so that SS2 and a code call the macro.
const DESIGNATE_MACROS_AS_G2: [u8; 4] = [ESC, 0x2E, 0x20, 0x7A];
/// SELECT COLOR (section 5.3.2.6).
const SELECT_COLOUR: u8 = 0x3E;
/// RECTANGLE, filled, from the drawing point (section 5.3.3.4).
const RECT_FILLED: u8 = 0x31;
/// POINT SET, absolute (section 5.3.3.1).
const POINT_SET: u8 = 0x24;
/// A canvas of the former display area's size in PP3's view, as these tests were written for.
const WIDTH: u32 = 480;
/// See [`WIDTH`].
const HEIGHT: u32 = 460;

/// SELECT COLOR of colour-map entry `entry` of 16.
fn select(entry: u8) -> [u8; 2] {
    [SELECT_COLOUR, 0x40 | (entry << 2)]
}

/// DEF MACRO `code` holding `body`.
fn define(code: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![DEF_MACRO, code];
    bytes.extend_from_slice(body);
    bytes.push(END);
    bytes
}

fn count(canvas: &Canvas, entry: u8) -> usize {
    canvas.pixels().iter().fold(0, |count, &pixel| count + usize::from(pixel == entry))
}

#[test]
fn a_macro_of_5000_bytes_is_defined_whole_and_runs() {
    // 4,800 bytes of colour selections, then a filled rectangle in colour 6 at the end: past
    // the 4,096 bytes one definition once held.
    let mut body = vec![SO];
    for _ in 0..2400 {
        body.extend(select(3));
    }
    body.extend(select(6));
    body.extend([POINT_SET, 0x40, 0x40, 0x40, RECT_FILLED, 0x48, 0x48, 0x40, SI]);
    assert!(body.len() > 4800, "{}", body.len());
    let mut stream = DESIGNATE_MACROS_AS_G2.to_vec();
    stream.extend(define(0x21, &body));
    stream.extend([SS2, 0x21]);
    let mut terminal = Terminal::new(4);
    let mut canvas = Canvas::new(WIDTH, HEIGHT, UnitScreenView::PP3).unwrap();
    let _ = terminal.feed(&mut canvas, &stream);
    let _ = terminal.finish(&mut canvas);
    assert_eq!(terminal.diagnostics().refused(), 0);
    assert!(count(&canvas, 6) > 0, "the rectangle at the macro's end is drawn");
}

#[test]
fn the_byte_past_what_all_macros_may_hold_is_still_refused() {
    // 60,000 bytes in one macro and the rest in another fill the macros exactly; one byte more
    // in the second is refused whole.
    let first = define(0x21, &vec![NUL; 60_000]);
    let fits = define(0x22, &vec![NUL; MAX_ALL_MACRO_BYTES - 60_000]);
    let over = define(0x22, &vec![NUL; MAX_ALL_MACRO_BYTES - 60_000 + 1]);
    let mut terminal = Terminal::new(4);
    let mut canvas = Canvas::new(WIDTH, HEIGHT, UnitScreenView::PP3).unwrap();
    let _ = terminal.feed(&mut canvas, &[first.as_slice(), &fits].concat());
    assert_eq!(&terminal.defined_macros()[1..3], [true, true]);
    assert_eq!(terminal.diagnostics().refused(), 0);
    let mut terminal = Terminal::new(4);
    let _ = terminal.feed(&mut canvas, &[first.as_slice(), &over].concat());
    assert_eq!(&terminal.defined_macros()[1..3], [true, false]);
    // A refusal of a whole definition counts its bytes.
    assert_eq!(
        terminal.diagnostics().count(Refusal::MacrosFull),
        u32::try_from(MAX_ALL_MACRO_BYTES - 60_000 + 1).unwrap()
    );
    // One definition longer than all macros may hold keeps what they may hold.
    let mut terminal = Terminal::new(4);
    let _ = terminal.feed(&mut canvas, &define(0x23, &vec![NUL; MAX_ALL_MACRO_BYTES + 10]));
    assert!(terminal.defined_macros()[3]);
    assert_eq!(terminal.diagnostics().count(Refusal::MacroTooLong), 10);
}

#[test]
fn a_chain_of_95_macros_each_calling_the_next_nests_whole() {
    // DEC-8338, section 5.5 ("Up to 96 macros"): macros 2/0 to 7/14 each call the next, and the
    // last draws a rectangle in colour 6. No chain of distinct macros is cut; at the 16 levels
    // the depth once allowed, the rectangle was never reached.
    let codes: Vec<u8> = (0x20..=0x7E).collect();
    let mut stream = DESIGNATE_MACROS_AS_G2.to_vec();
    for pair in codes.windows(2) {
        stream.extend(define(pair[0], &[SS2, pair[1]]));
    }
    let mut last = vec![SO];
    last.extend(select(6));
    last.extend([POINT_SET, 0x40, 0x40, 0x40, RECT_FILLED, 0x48, 0x48, 0x40, SI]);
    stream.extend(define(0x7E, &last));
    stream.extend([SS2, 0x20]);
    let mut terminal = Terminal::new(4);
    let mut canvas = Canvas::new(WIDTH, HEIGHT, UnitScreenView::PP3).unwrap();
    let _ = terminal.feed(&mut canvas, &stream);
    let _ = terminal.finish(&mut canvas);
    assert_eq!(terminal.diagnostics().count(Refusal::MacroTooDeep), 0, "no call of the chain is cut");
    assert!(count(&canvas, 6) > 0, "the rectangle at the chain's end is drawn");
}

#[test]
fn a_carried_pictures_definitions_are_held_whole() {
    // DEC-8338: no picture a NeoTeletext page carries (MAX_PICTURE_STREAM_BYTES) can define more
    // than the macros may hold. Every one of the 96 macros at a 96th of a carried picture's
    // length, less its own definition's framing, is defined; at the 65,536 bytes the macros
    // once held together, the seventh was refused.
    let each = MAX_PICTURE_STREAM_BYTES / 96 - 3;
    let mut stream = Vec::new();
    for code in 0x20..=0x7F {
        stream.extend(define(code, &vec![NUL; each]));
    }
    assert!(stream.len() <= MAX_PICTURE_STREAM_BYTES);
    let mut terminal = Terminal::new(4);
    let mut canvas = Canvas::new(WIDTH, HEIGHT, UnitScreenView::PP3).unwrap();
    let _ = terminal.feed(&mut canvas, &stream);
    assert_eq!(terminal.diagnostics().refused(), 0);
    assert!(terminal.defined_macros().iter().all(|defined| *defined), "every macro is defined whole");
}
