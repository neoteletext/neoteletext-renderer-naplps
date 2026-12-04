//! A validator's reading of a stream (`Validator::feed_reading`): what the stream's own bytes
//! made the terminal do, which a sender checks a fragment of NAPLPS by before placing it in its
//! own stream (neoteletext-common `docs/script-api.md` section 7.3).

use naplps::{Act, CharSet, Validator};

const SO: u8 = 0x0E;
const SI: u8 = 0x0F;
const ESC: u8 = 0x1B;
const SS3: u8 = 0x1D;

fn read(bytes: &[u8]) -> Vec<Act> {
    Validator::new().feed_reading(bytes).1
}

#[test]
fn opcodes_are_read_with_their_operands_passed_over() {
    // SO, RECT FILLED with four operand bytes, then SI and text.
    assert_eq!(
        read(&[SO, 0x31, 0x51, 0x40, 0x40, 0x40, SI, b'H', b'i']),
        [
            Act::Control0(SO),
            Act::Opcode(0x31),
            Act::Control0(SI),
            Act::Character { set: CharSet::Primary, code: b'H' },
            Act::Character { set: CharSet::Primary, code: b'i' },
        ]
    );
}

#[test]
fn a_definition_and_its_end_are_c1_controls_in_either_form() {
    // DEF MACRO 2/1 in the 7-bit form, a body, END in the 8-bit form.
    let acts = read(&[ESC, 0x40, 0x21, SO, 0x24, 0x85]);
    assert_eq!(acts, [Act::Control0(ESC), Act::Control1(0x80), Act::Control1(0x85)]);
}

#[test]
fn designations_shifts_and_macro_calls_are_named() {
    // The macro set into G3, a single shift to it, a call; an unknown designation into G2.
    let acts = read(&[ESC, 0x2B, 0x7A, SS3, 0x41, ESC, 0x2A, 0x41, ESC, 0x6E]);
    assert_eq!(
        acts,
        [
            Act::Control0(ESC),
            Act::Designation { slot: 3, set: CharSet::Macro },
            Act::Control0(SS3),
            Act::MacroCall(0x41),
            Act::Control0(ESC),
            Act::Designation { slot: 2, set: CharSet::Null },
            Act::Control0(ESC),
            Act::LockingShift { left: true, slot: 2 },
        ]
    );
}

#[test]
fn a_macro_s_own_bytes_are_not_the_stream_s() {
    // DEF MACRO 2/1 holding RESET, END, then the call: only the call is the stream's act.
    let mut stream = vec![0x80, 0x21, SO, 0x20, 0x40, SI, 0x85, ESC, 0x2B, 0x7A, SS3, 0x21];
    let acts = read(&stream);
    assert_eq!(acts.last(), Some(&Act::MacroCall(0x21)));
    assert!(!acts.contains(&Act::Opcode(0x20)), "{acts:?}");
    // The same RESET in the stream itself is read.
    stream.extend_from_slice(&[SO, 0x20, 0x40]);
    assert_eq!(read(&stream).last(), Some(&Act::Opcode(0x20)));
}

#[test]
fn feeding_without_a_reading_records_nothing_and_reads_alike() {
    let stream = [SO, 0x3D, 0x5C, 0x45, SI, b'x'];
    let mut plain = Validator::new();
    let mut reading = Validator::new();
    let (events, acts) = reading.feed_reading(&stream);
    assert_eq!(plain.feed(&stream), events);
    assert_eq!(acts.len(), 4);
    // A later plain feed records nothing.
    assert_eq!(reading.feed_reading(&[]).1, []);
}
