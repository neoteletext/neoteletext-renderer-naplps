//! The pixel-equivalence guard of the renderer's performance work (TODO-8186, DEC-8094): every
//! picture here is compared with a 64-bit hash of the picture the renderer drew at commit
//! 76cb6ac, the head of the DEC-8094 series, before any of the changes that make drawing cheaper
//! without changing a pixel. The other tests do not exercise what those changes touch: mask and
//! hatch registration, DRCS and teletext glyphs at every rotation and mirrored, and objects
//! repainted in several damage areas at once; a mistake in any of them that the other tests
//! passed changed the Reef Minute page's pictures (14 December 2026).
//!
//! A hash that differs fails the test, which prints every hash it computed in this file's own
//! form. Replace the expected table with that print only when a decision changes pixels on
//! purpose, and name the decision in the commit.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unwrap_used,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};

use naplps::teletext::designation_of;
use naplps::{Animation, BitmapSet, Canvas, Object, ObjectKind, StrokeFont, Terminal, UnitScreenView};

const ESC: u8 = 0x1B;
const SO: u8 = 0x0E;
const SI: u8 = 0x0F;
const SS2: u8 = 0x19;
const SS3: u8 = 0x1D;
const DEF_MACRO: u8 = 0x80;
const DEF_DRCS: u8 = 0x83;
const DEF_TEXTURE: u8 = 0x84;
const END: u8 = 0x85;
/// The PDI opcodes used (ANSI X3.110-1983 section 5.3, Table 5).
const DOMAIN: u8 = 0x21;
const TEXT: u8 = 0x22;
const TEXTURE: u8 = 0x23;
const POINT_SET: u8 = 0x24;
const POINT: u8 = 0x26;
const LINE: u8 = 0x28;
const ARC_OUTLINED: u8 = 0x2C;
const ARC_FILLED: u8 = 0x2D;
const RECT_OUTLINED: u8 = 0x30;
const RECT_FILLED: u8 = 0x31;
const POLYGON_FILLED: u8 = 0x35;
const SELECT_COLOUR: u8 = 0x3E;
/// DOMAIN's first byte for one-byte single values and three-byte pairs in two dimensions, the
/// default (section 5.3.2.1).
const DEFAULT_DOMAIN: u8 = 0x48;
/// The C1 controls in their 7-bit form, ESC then the code less 4/0 (section 6.2): REVERSE
/// VIDEO (8/8, 8/9) and UNDERLINE (9/9, 9/10), which in the mosaic set separates.
const REVERSE_ON: [u8; 2] = [ESC, 0x48];
const REVERSE_OFF: [u8; 2] = [ESC, 0x49];
const UNDERLINE_ON: [u8; 2] = [ESC, 0x59];
const UNDERLINE_OFF: [u8; 2] = [ESC, 0x5A];
/// The DRCS set designated into G3 (section 6.2.3: ESC 2/11 2/0 7/11).
const DRCS_INTO_G3: [u8; 4] = [ESC, 0x2B, 0x20, 0x7B];
/// The mosaic set designated into G3 again (ESC 2/11 7/13).
const MOSAIC_INTO_G3: [u8; 3] = [ESC, 0x2B, 0x7D];
/// The canvases each picture is drawn on: the receiver's canvas, which is the raster; a whole
/// multiple of it, drawn in dots of two by two pixels; and PP3's 640 by 480 with its view, which
/// shows more of the unit screen than the raster (DEC-7716).
const CANVASES: [(u32, u32, UnitScreenView, &str); 3] = [
    (960, 540, UnitScreenView::NEOTELETEXT, "960"),
    (1920, 1080, UnitScreenView::NEOTELETEXT, "1920"),
    (640, 480, UnitScreenView::PP3, "pp3"),
];

/// A three-byte coordinate pair in the default domain, (`x`/256, `y`/256) of the unit screen,
/// either signed (section 5.3.2.2.3: three bits of x and three of y a byte, the sign first, two's
/// complement in nine bits).
fn pair(x: i16, y: i16) -> [u8; 3] {
    let (x, y) = ((x as u16) & 0x1FF, (y as u16) & 0x1FF);
    let byte = |shift: u16| 0x40 | ((((x >> shift) & 7) as u8) << 3) | (((y >> shift) & 7) as u8);
    [byte(6), byte(3), byte(0)]
}

/// SELECT COLOR of entry `entry` in colour mode 1.
fn select(entry: u8) -> [u8; 2] {
    [SELECT_COLOUR, 0x40 | (entry << 2)]
}

/// SELECT COLOR in colour mode 2: entry 7 drawn on entry 12 (two-byte operands).
const MODE_TWO: [u8; 3] = [SELECT_COLOUR, 0x5C, 0x70];

/// TEXT with a rightward path, rotation `rotation` and a field of (`width`, `height`) 256ths.
fn text(rotation: u8, width: i16, height: i16) -> Vec<u8> {
    let mut bytes = vec![TEXT, 0x40 | rotation, 0x40];
    bytes.extend(pair(width, height));
    bytes
}

/// TEXTURE: fill `pattern` (0 solid, 1 vertical, 2 horizontal, 3 cross, 4 to 7 masks A to D),
/// highlight, line texture `line` (0 to 3), and a mask size of (`width`, `height`) 256ths.
fn texture(pattern: u8, highlight: bool, line: u8, width: i16, height: i16) -> Vec<u8> {
    let mut bytes = vec![TEXTURE, 0x40 | (pattern << 3) | (u8::from(highlight) << 2) | line];
    bytes.extend(pair(width, height));
    bytes
}

/// POINT SET to (`x`, `y`) 256ths.
fn at(x: i16, y: i16) -> Vec<u8> {
    let mut bytes = vec![POINT_SET];
    bytes.extend(pair(x, y));
    bytes
}

/// An opcode and its pair operands.
fn op(opcode: u8, points: &[(i16, i16)]) -> Vec<u8> {
    let mut bytes = vec![opcode];
    for (x, y) in points {
        bytes.extend(pair(*x, *y));
    }
    bytes
}

/// DEF DRCS 2/1 and 2/2, and DEF TEXTURE A to C (D stays undefined): asymmetric shapes, so
/// that a mirror, a rotation or a tile out of register shows. Each is drawn in the unit square
/// of its bitmap (section 6.2.3).
/// A figure: an opcode and its operands.
type Figure<'a> = (u8, &'a [(i16, i16)]);

fn definitions() -> Vec<u8> {
    let mut bytes = Vec::new();
    let shapes: [&[Figure<'_>]; 5] = [
        // An L: a full-height bar at the left and a foot along the bottom.
        &[(RECT_FILLED, &[(64, 255)]), (RECT_FILLED, &[(255, 48)])],
        // A triangle in the top right and a dot at the bottom left.
        &[(POLYGON_FILLED, &[(255, 255), (0, -128), (-128, 128)]), (RECT_FILLED, &[(40, 40)])],
        // A diagonal band.
        &[(POLYGON_FILLED, &[(0, 0), (96, 0), (159, 255), (-96, 0)])],
        // Two squares out of line.
        &[(RECT_FILLED, &[(100, 100)]), (POLYGON_FILLED, &[(150, 120), (100, 0), (0, 100), (-100, 0)])],
        // A wedge from the bottom left corner.
        &[(POLYGON_FILLED, &[(0, 0), (255, 64), (-200, 191)])],
    ];
    for (index, shape) in shapes.iter().enumerate() {
        if index < 2 {
            bytes.extend([DEF_DRCS, 0x21 + index as u8]);
        } else {
            bytes.extend([DEF_TEXTURE, 0x41 + (index - 2) as u8]);
        }
        bytes.push(SO);
        bytes.extend(at(0, 0));
        for (opcode, points) in *shape {
            bytes.extend(op(*opcode, points));
            bytes.extend(at(0, 0));
        }
        bytes.push(END);
    }
    bytes
}

/// A teletext set whose glyphs are asymmetric bit patterns, one for each code.
fn teletext_set() -> BitmapSet {
    let mut set = BitmapSet::new(12, 20).unwrap();
    for code in 0x20..=0x7Fu8 {
        let glyph: Vec<u16> = (0..20u32)
            .map(|row| {
                let seed = u32::from(code) * 104_729 + row * 13;
                (seed.wrapping_mul(2_654_435_761) >> 13 & 0x0FFF) as u16 | if row < 3 { 0x0800 } else { 0 }
            })
            .collect();
        set.set_glyph(code, &glyph).unwrap();
    }
    set
}

/// A terminal with the stroke font and the teletext set, each made once for every picture.
fn terminal() -> Terminal {
    static FONT: OnceLock<Arc<StrokeFont>> = OnceLock::new();
    static SET: OnceLock<Arc<BitmapSet>> = OnceLock::new();
    let mut terminal = Terminal::new(4);
    terminal.set_font(Arc::clone(
        FONT.get_or_init(|| Arc::new(StrokeFont::parse(include_str!("../../../fonts/neoteletext.strokes")).unwrap())),
    ));
    terminal.set_teletext_set(0, Arc::clone(SET.get_or_init(|| Arc::new(teletext_set())))).unwrap();
    terminal
}

/// Teletext set 0 designated into G2.
fn teletext_into_g2() -> Vec<u8> {
    let (supplement, final_byte) = designation_of(0).unwrap();
    let mut bytes = vec![ESC, 0x2A];
    bytes.extend(supplement);
    bytes.push(final_byte);
    bytes
}

/// What a text picture draws its characters from.
#[derive(Clone, Copy)]
enum Glyphs {
    Strokes,
    Drcs,
    Teletext,
    Mosaic,
    SeparatedMosaic,
}

/// How a text picture colours its characters.
#[derive(Clone, Copy)]
enum Ink {
    Plain,
    Underlined,
    Reversed,
    ModeTwo,
}

/// Characters of `glyphs` drawn at every rotation with each sign of the field's width and
/// height, in a grid over the picture, inked as `ink` says.
fn text_picture(glyphs: Glyphs, ink: Ink) -> Vec<u8> {
    let mut bytes = definitions();
    bytes.extend(teletext_into_g2());
    bytes.extend(DRCS_INTO_G3);
    let characters: Vec<u8> = match glyphs {
        Glyphs::Strokes => b"Rg".to_vec(),
        Glyphs::Drcs => vec![SS3, 0x21, SS3, 0x22],
        Glyphs::Teletext => vec![SS2, 0x41, SS2, 0x23],
        Glyphs::Mosaic | Glyphs::SeparatedMosaic => vec![SS3, 0x35, SS3, 0x6A],
    };
    if matches!(glyphs, Glyphs::Mosaic | Glyphs::SeparatedMosaic) {
        bytes.extend(MOSAIC_INTO_G3);
    }
    if matches!(glyphs, Glyphs::SeparatedMosaic) {
        bytes.extend(UNDERLINE_ON);
    }
    bytes.push(SO);
    match ink {
        Ink::ModeTwo => bytes.extend(MODE_TWO),
        _ => bytes.extend(select(5)),
    }
    bytes.push(SI);
    match ink {
        Ink::Underlined => bytes.extend(UNDERLINE_ON),
        Ink::Reversed => bytes.extend(REVERSE_ON),
        Ink::Plain | Ink::ModeTwo => {}
    }
    for rotation in 0..4u8 {
        for (sign, (width, height)) in (0i16..).zip([(17, 27), (-17, 27), (17, -27), (-17, -27)]) {
            let x = 30 + 60 * i16::from(rotation);
            let y = 30 + 28 * sign;
            bytes.push(SO);
            bytes.extend(text(rotation, width, height));
            bytes.extend(at(x, y));
            bytes.push(SI);
            bytes.extend(&characters);
        }
    }
    match ink {
        Ink::Underlined => bytes.extend(UNDERLINE_OFF),
        Ink::Reversed => bytes.extend(REVERSE_OFF),
        Ink::Plain | Ink::ModeTwo => {}
    }
    bytes
}

/// Fills, outlines and lines in fill pattern `pattern`, each shape drawn four times with the
/// mask size's four signs, highlighted or not, in colour mode 1 or 2.
fn fill_picture(pattern: u8, highlight: bool, mode_two: bool) -> Vec<u8> {
    let mut bytes = definitions();
    bytes.push(SO);
    // A logical pel of 2/256 by 1/256: hatch bands of several pixels, and a brush of several.
    bytes.extend([DOMAIN, DEFAULT_DOMAIN]);
    bytes.extend(pair(2, 1));
    if mode_two {
        bytes.extend(MODE_TWO);
    } else {
        bytes.extend(select(6));
    }
    for (quarter, (width, height)) in (0i16..).zip([(12, 7), (-12, 7), (12, -7), (-12, -7)]) {
        let left = 2 + 31 * quarter;
        bytes.extend(texture(pattern, highlight, 0, width, height));
        bytes.extend(at(left, 3));
        bytes.extend(op(RECT_FILLED, &[(25, 15)]));
        bytes.extend(at(left, 21));
        bytes.extend(op(POLYGON_FILLED, &[(27, 5), (-10, 15)]));
        // A filled circle (one operand: the diameter's other end) and a filled arc.
        bytes.extend(at(left + 1, 50));
        bytes.extend(op(ARC_FILLED, &[(20, 0)]));
        bytes.extend(at(left + 2, 60));
        bytes.extend(op(ARC_FILLED, &[(10, 8), (13, -5)]));
        // Outlines: a circle, an arc and a rectangle, which highlight draws filled shapes'
        // edges as too.
        bytes.extend(at(left + 3, 41));
        bytes.extend(op(ARC_OUTLINED, &[(15, 0)]));
        bytes.extend(at(left + 1, 68));
        bytes.extend(op(ARC_OUTLINED, &[(9, 3), (11, -2)]));
        bytes.extend(at(left + 20, 40));
        bytes.extend(op(RECT_OUTLINED, &[(7, 10)]));
        // Lines of each line texture, and points, stamped with the pel.
        for line in 0..4u8 {
            bytes.extend(texture(pattern, highlight, line, width, height));
            let y = 32 + 2 * i16::from(line);
            bytes.extend(at(left, y));
            bytes.extend(op(LINE, &[(left + 27, y + 2)]));
        }
        bytes.extend(op(POINT, &[(left + 26, 70), (left + 28, 68)]));
    }
    bytes
}

/// A 64-bit FNV-1a hash of the canvas's size and pixels, a word at a time.
fn hash(canvas: &Canvas) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    let mut mix = |word: u64| hash = (hash ^ word).wrapping_mul(PRIME);
    mix(u64::from(canvas.width()) << 32 | u64::from(canvas.height()));
    let (words, rest) = canvas.pixels().as_chunks::<8>();
    for word in words {
        mix(u64::from_le_bytes(*word));
    }
    for byte in rest {
        mix(u64::from(*byte));
    }
    hash
}

/// `stream` drawn on each canvas, hashed and named `name` and the canvas.
fn drawn(name: &str, stream: &[u8], hashes: &mut Vec<(String, u64)>) {
    for (width, height, view, label) in CANVASES {
        let mut canvas = Canvas::new(width, height, view).unwrap();
        let mut terminal = terminal();
        let _ = terminal.feed(&mut canvas, stream);
        let _ = terminal.finish(&mut canvas);
        hashes.push((format!("{name}/{label}"), hash(&canvas)));
    }
}

/// Fails, printing every hash computed as the expected table's source, when any differs from
/// `expected`.
fn check(hashes: &[(String, u64)], expected: &[(&str, u64)]) {
    let differs = hashes.len() != expected.len()
        || hashes.iter().zip(expected).any(|((name, hash), (want_name, want))| name != want_name || hash != want);
    if differs {
        let mut table = String::new();
        for (name, hash) in hashes {
            let want = expected.iter().find(|(want_name, _)| want_name == name).map(|(_, want)| *want);
            let mark = if want == Some(*hash) { "" } else { " // differs" };
            let words = [hash >> 48, hash >> 32 & 0xFFFF, hash >> 16 & 0xFFFF, hash & 0xFFFF];
            let [first, second, third, fourth] = words;
            writeln!(table, "    (\"{name}\", 0x{first:04x}_{second:04x}_{third:04x}_{fourth:04x}),{mark}").unwrap();
        }
        panic!("pictures differ from 76cb6ac's (TODO-8186); computed:\n{table}");
    }
}

/// TODO-8186: stroke, DRCS, teletext and mosaic characters at rotations 0 to 3, mirrored each
/// way, plain, underlined, reversed and in colour mode 2, on each canvas.
#[test]
fn text_draws_the_pictures_of_76cb6ac() {
    let mut hashes = Vec::new();
    let glyphs = [
        (Glyphs::Strokes, "strokes"),
        (Glyphs::Drcs, "drcs"),
        (Glyphs::Teletext, "teletext"),
        (Glyphs::Mosaic, "mosaic"),
        (Glyphs::SeparatedMosaic, "separated"),
    ];
    let inks =
        [(Ink::Plain, "plain"), (Ink::Underlined, "underlined"), (Ink::Reversed, "reversed"), (Ink::ModeTwo, "mode2")];
    for (glyph, glyph_name) in glyphs {
        for (ink, ink_name) in inks {
            drawn(&format!("{glyph_name}/{ink_name}"), &text_picture(glyph, ink), &mut hashes);
        }
    }
    check(&hashes, TEXT_EXPECTED);
}

/// `fill_picture` of each pattern in `patterns`, highlighted and not, in colour modes 1 and 2.
fn fills(patterns: core::ops::Range<u8>) -> Vec<(String, u64)> {
    let mut hashes = Vec::new();
    for pattern in patterns {
        for highlight in [false, true] {
            for mode_two in [false, true] {
                let name = format!("pattern{pattern}/highlight{}/mode{}", u8::from(highlight), 1 + u8::from(mode_two));
                drawn(&name, &fill_picture(pattern, highlight, mode_two), &mut hashes);
            }
        }
    }
    hashes
}

/// TODO-8186: solid fill and the three hatchings, highlighted and not, in colour modes 1 and 2,
/// filling rectangles, polygons, circles and arcs, outlining, and stroking lines of each line
/// texture.
#[test]
fn hatched_fills_draw_the_pictures_of_76cb6ac() {
    check(&fills(0..4), HATCH_EXPECTED);
}

/// TODO-8186: masks A to C at each sign of the mask size, and the undefined mask D, as
/// [`hatched_fills_draw_the_pictures_of_76cb6ac`] draws them.
#[test]
fn masked_fills_draw_the_pictures_of_76cb6ac() {
    check(&fills(4..8), MASK_EXPECTED);
}

/// A macro object of macro `code` whose rectangle, `width` by `height` dots at (`x`, `y`) on
/// layer `layer`, shows the bottom left of the macro's drawing.
fn object(number: u16, code: u8, x: i16, y: i16, width: u16, height: u16, layer: u8) -> Object {
    Object {
        number,
        kind: ObjectKind::Macro,
        shown: true,
        detectable: true,
        layer,
        order: 0,
        x,
        y,
        width,
        height,
        origin_x: 0,
        origin_y: i16::try_from(540 - height).unwrap(),
        cover: 0,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: vec![code],
        label: String::new(),
    }
}

/// The large object's macro: text at each rotation, mirrored, and fills of every pattern, all
/// within its 640 by 360 dots (170 by 96 256ths at the bottom left of the unit screen).
fn large_macro() -> Vec<u8> {
    let mut body = vec![SO];
    body.extend([DOMAIN, DEFAULT_DOMAIN]);
    body.extend(pair(2, 2));
    for pattern in 0..8u8 {
        body.extend(select(1 + pattern));
        body.extend(texture(pattern, pattern % 2 == 1, 0, if pattern % 3 == 0 { -19 } else { 19 }, 11));
        body.extend(at(4 + 20 * i16::from(pattern), 4));
        body.extend(op(RECT_FILLED, &[(18, 40)]));
        body.extend(at(6 + 20 * i16::from(pattern), 50));
        body.extend(op(ARC_FILLED, &[(14, 0)]));
    }
    body.extend(select(15));
    for rotation in 0..4u8 {
        let (width, height) = if rotation % 2 == 0 { (12, 18) } else { (-12, 18) };
        body.extend(text(rotation, width, height));
        body.extend(at(20 + 36 * i16::from(rotation), 78));
        body.push(SI);
        body.extend(b"Qa");
        body.extend([SS3, 0x21]);
        body.push(SO);
    }
    body
}

/// A small object's macro: a filled rectangle in a hatch and a character, within 128 by 96
/// dots (34 by 25 256ths).
fn small_macro() -> Vec<u8> {
    let mut body = vec![SO];
    body.extend(select(14));
    body.extend(texture(3, false, 0, 8, 8));
    body.extend(at(2, 2));
    body.extend(op(RECT_FILLED, &[(28, 20)]));
    body.extend(select(9));
    body.extend(text(1, 10, 14));
    body.extend(at(20, 4));
    body.push(SI);
    body.extend(b"K");
    body
}

/// TODO-8186: a large object holding text and every fill, composed by damage while four small
/// objects move over its corners, so that it is repainted in four areas at once; each picture
/// is also the picture composed whole.
#[test]
fn objects_composed_by_damage_show_the_pictures_of_76cb6ac() {
    let mut hashes = Vec::new();
    for (width, height, view, label) in CANVASES {
        let mut stream = definitions();
        stream.extend(DRCS_INTO_G3);
        stream.extend([DEF_MACRO, 0x30]);
        stream.extend(large_macro());
        stream.extend([END, DEF_MACRO, 0x31]);
        stream.extend(small_macro());
        stream.push(END);
        let mut terminal = terminal();
        let mut background = Canvas::new(width, height, view).unwrap();
        let mut presented = Canvas::new(width, height, view).unwrap();
        let _ = terminal.feed(&mut background, &stream);
        let _ = terminal.finish(&mut background);
        let corners = [(1, 140, 70, 6, 3), (2, 720, 380, -6, 3), (3, 150, 400, 5, -4), (4, 700, 80, -5, -2)];
        let mut objects = vec![object(10, 0x30, 160, 90, 640, 360, 1)];
        for (number, x, y, _, _) in corners {
            objects.push(object(number, 0x31, x, y, 128, 96, 2));
        }
        terminal.set_objects(&objects).unwrap();
        for step in 0..4i16 {
            for (number, x, y, across, down) in corners {
                let position = Some((x + across * step, y + down * step));
                assert!(terminal.set_animation(number, Animation { position, ..Animation::default() }));
            }
            let _ = terminal.compose(&background, &mut presented).unwrap();
            let mut whole = Canvas::new(width, height, view).unwrap();
            terminal.invalidate();
            let _ = terminal.compose(&background, &mut whole).unwrap();
            assert!(whole == presented, "step {step} on {label}: composed by damage differs from composed whole");
            hashes.push((format!("objects/{label}/step{step}"), hash(&presented)));
        }
    }
    check(&hashes, OBJECTS_EXPECTED);
}

/// The hashes of the pictures drawn at 76cb6ac (TODO-8186), made by this file on oldvga on 14
/// December 2026 from the failure it prints with empty tables.
const TEXT_EXPECTED: &[(&str, u64)] = &[
    ("strokes/plain/960", 0x43cc_c68a_2936_0252),
    ("strokes/plain/1920", 0xd5d0_0970_5fe5_f43f),
    ("strokes/plain/pp3", 0x570b_2eb1_ec6d_d6ab),
    ("strokes/underlined/960", 0x5981_acb3_957c_4de4),
    ("strokes/underlined/1920", 0x3507_a2e6_73d7_0d0b),
    ("strokes/underlined/pp3", 0x59bb_7399_9105_e05d),
    ("strokes/reversed/960", 0x5f85_2382_41d3_1886),
    ("strokes/reversed/1920", 0x4739_7a28_4d18_d9df),
    ("strokes/reversed/pp3", 0x42d8_c0f5_bef4_03e0),
    ("strokes/mode2/960", 0x23c8_8488_58e5_91ac),
    ("strokes/mode2/1920", 0xa6ce_75f7_aac8_18df),
    ("strokes/mode2/pp3", 0xa734_df83_11b2_91d7),
    ("drcs/plain/960", 0xe102_5c99_caf9_5fcd),
    ("drcs/plain/1920", 0x0595_7733_e610_e12b),
    ("drcs/plain/pp3", 0x1eec_d798_b465_fb3b),
    ("drcs/underlined/960", 0xaff4_b4ba_5248_5846),
    ("drcs/underlined/1920", 0xd3fc_42c9_a0d4_d557),
    ("drcs/underlined/pp3", 0x521b_1c30_2726_d9e5),
    ("drcs/reversed/960", 0x51ba_32d5_58b4_8919),
    ("drcs/reversed/1920", 0xf84b_529a_3514_a41f),
    ("drcs/reversed/pp3", 0xd0c6_9113_6fe2_1028),
    ("drcs/mode2/960", 0xb3d1_6d3c_4d2a_0c99),
    ("drcs/mode2/1920", 0x77cd_34a4_1a36_a5fb),
    ("drcs/mode2/pp3", 0x0d87_e4fe_acd4_0a9f),
    ("teletext/plain/960", 0xea40_6c21_1161_c420),
    ("teletext/plain/1920", 0x4aba_102e_b207_e77b),
    ("teletext/plain/pp3", 0x5d63_3215_7dac_ac54),
    ("teletext/underlined/960", 0x7ea9_66f5_f793_206f),
    ("teletext/underlined/1920", 0xcbd6_b2ff_d417_521f),
    ("teletext/underlined/pp3", 0xe182_0327_8bba_c833),
    ("teletext/reversed/960", 0x4c9a_127a_dca5_2f18),
    ("teletext/reversed/1920", 0xbcc1_22e4_3c16_5c13),
    ("teletext/reversed/pp3", 0x313f_1ce6_aa26_59a7),
    ("teletext/mode2/960", 0x4c76_945c_dd58_dd72),
    ("teletext/mode2/1920", 0x0900_80f2_d9b8_e363),
    ("teletext/mode2/pp3", 0x8dbd_c437_b8fc_e662),
    ("mosaic/plain/960", 0x5384_99e4_3d95_b102),
    ("mosaic/plain/1920", 0xc313_151d_aeec_c10b),
    ("mosaic/plain/pp3", 0x463f_83b3_5435_8155),
    ("mosaic/underlined/960", 0xd027_7e34_7648_909b),
    ("mosaic/underlined/1920", 0xa462_449e_6786_d8a7),
    ("mosaic/underlined/pp3", 0xded3_c545_e52c_28ab),
    ("mosaic/reversed/960", 0xfe89_a289_1127_2342),
    ("mosaic/reversed/1920", 0x94f5_c896_cc48_13ef),
    ("mosaic/reversed/pp3", 0x837a_3c25_5e4f_7632),
    ("mosaic/mode2/960", 0x6ea9_8455_85f8_ef54),
    ("mosaic/mode2/1920", 0x55ae_f66a_0d77_5bc3),
    ("mosaic/mode2/pp3", 0xeda4_c121_c1e3_8fdd),
    ("separated/plain/960", 0xd027_7e34_7648_909b),
    ("separated/plain/1920", 0xa462_449e_6786_d8a7),
    ("separated/plain/pp3", 0xded3_c545_e52c_28ab),
    ("separated/underlined/960", 0xd027_7e34_7648_909b),
    ("separated/underlined/1920", 0xa462_449e_6786_d8a7),
    ("separated/underlined/pp3", 0xded3_c545_e52c_28ab),
    ("separated/reversed/960", 0x9e51_8c43_31df_3cdf),
    ("separated/reversed/1920", 0x2ac6_eed7_910a_f233),
    ("separated/reversed/pp3", 0x33a8_114f_f5c9_d414),
    ("separated/mode2/960", 0xa734_3437_9059_5e9b),
    ("separated/mode2/1920", 0xd987_31a0_682b_b037),
    ("separated/mode2/pp3", 0xc5be_da30_f7f6_14b7),
];
/// See [`TEXT_EXPECTED`].
const HATCH_EXPECTED: &[(&str, u64)] = &[
    ("pattern0/highlight0/mode1/960", 0x13d5_f80b_29ca_f86b),
    ("pattern0/highlight0/mode1/1920", 0x7206_9987_0361_07e7),
    ("pattern0/highlight0/mode1/pp3", 0xb254_3799_a4ce_a5c9),
    ("pattern0/highlight0/mode2/960", 0xe8c0_f31d_2bff_326f),
    ("pattern0/highlight0/mode2/1920", 0x2148_d39a_c39c_34a3),
    ("pattern0/highlight0/mode2/pp3", 0xc185_5f19_93b4_046f),
    ("pattern0/highlight1/mode1/960", 0x96fa_1997_43f7_a9cd),
    ("pattern0/highlight1/mode1/1920", 0xadfa_2286_6a7b_48c7),
    ("pattern0/highlight1/mode1/pp3", 0x76dc_78c7_6974_a9ef),
    ("pattern0/highlight1/mode2/960", 0x0218_6eb8_cdfe_8f01),
    ("pattern0/highlight1/mode2/1920", 0x3ae7_2b89_6497_2c87),
    ("pattern0/highlight1/mode2/pp3", 0x5cd5_0ccf_e7b6_d0cf),
    ("pattern1/highlight0/mode1/960", 0x657e_bb3b_82de_788d),
    ("pattern1/highlight0/mode1/1920", 0x4f27_deb4_028c_ece7),
    ("pattern1/highlight0/mode1/pp3", 0x36af_b229_915e_b1df),
    ("pattern1/highlight0/mode2/960", 0xe4b3_c92f_adbe_3936),
    ("pattern1/highlight0/mode2/1920", 0x4338_f92f_c36d_e6ab),
    ("pattern1/highlight0/mode2/pp3", 0x0fba_9ea8_f8c5_be9d),
    ("pattern1/highlight1/mode1/960", 0x167c_e6fe_9805_af5b),
    ("pattern1/highlight1/mode1/1920", 0x70e1_bfdd_2f9c_6d87),
    ("pattern1/highlight1/mode1/pp3", 0x6299_f8d8_0830_9809),
    ("pattern1/highlight1/mode2/960", 0xa687_45ea_6212_9b0d),
    ("pattern1/highlight1/mode2/1920", 0x4db8_e8a7_5dbf_4477),
    ("pattern1/highlight1/mode2/pp3", 0xc7cf_1a72_d94a_cd5b),
    ("pattern2/highlight0/mode1/960", 0x7bf2_a117_73f8_079b),
    ("pattern2/highlight0/mode1/1920", 0x9154_92d2_ad35_7ba7),
    ("pattern2/highlight0/mode1/pp3", 0x8508_08f9_60e0_9849),
    ("pattern2/highlight0/mode2/960", 0x43b2_a830_c4d0_548c),
    ("pattern2/highlight0/mode2/1920", 0x365a_c386_4a0c_c953),
    ("pattern2/highlight0/mode2/pp3", 0x2324_088a_6408_bb1c),
    ("pattern2/highlight1/mode1/960", 0x4042_1234_2343_1e1d),
    ("pattern2/highlight1/mode1/1920", 0xf61a_efd8_5053_6bc7),
    ("pattern2/highlight1/mode1/pp3", 0x06bf_39d3_557b_69e9),
    ("pattern2/highlight1/mode2/960", 0xd9ba_185c_00ed_3c63),
    ("pattern2/highlight1/mode2/1920", 0xa867_4879_aa4a_cf3f),
    ("pattern2/highlight1/mode2/pp3", 0xcf4a_d688_0525_5ef3),
    ("pattern3/highlight0/mode1/960", 0x4019_0a36_246a_106b),
    ("pattern3/highlight0/mode1/1920", 0x4ef0_f4cf_5671_6f47),
    ("pattern3/highlight0/mode1/pp3", 0xefbd_f0e0_5140_d58f),
    ("pattern3/highlight0/mode2/960", 0xf512_8310_6404_f1df),
    ("pattern3/highlight0/mode2/1920", 0xc87d_c4d5_a81b_068b),
    ("pattern3/highlight0/mode2/pp3", 0x0e45_b301_c418_a3ef),
    ("pattern3/highlight1/mode1/960", 0xa742_03c3_8743_517b),
    ("pattern3/highlight1/mode1/1920", 0xc6dc_9e5d_82bc_f627),
    ("pattern3/highlight1/mode1/pp3", 0xa333_eb1b_08b6_6fdf),
    ("pattern3/highlight1/mode2/960", 0x689e_eabe_abe9_0cbc),
    ("pattern3/highlight1/mode2/1920", 0x993c_e962_6c26_07d7),
    ("pattern3/highlight1/mode2/pp3", 0x823a_a8f4_2635_88a4),
];
/// See [`TEXT_EXPECTED`].
const MASK_EXPECTED: &[(&str, u64)] = &[
    ("pattern4/highlight0/mode1/960", 0xc01c_391a_2caa_3d9d),
    ("pattern4/highlight0/mode1/1920", 0x79dd_08c3_a965_7fe7),
    ("pattern4/highlight0/mode1/pp3", 0x2798_36ab_ea2e_f8f9),
    ("pattern4/highlight0/mode2/960", 0xaca1_87bc_bd48_9446),
    ("pattern4/highlight0/mode2/1920", 0xc4ff_a9f1_329e_cbb3),
    ("pattern4/highlight0/mode2/pp3", 0xd352_6303_036e_b3e1),
    ("pattern4/highlight1/mode1/960", 0xb1c1_4d71_6a32_608b),
    ("pattern4/highlight1/mode1/1920", 0x9a5f_3baf_19f3_f0a7),
    ("pattern4/highlight1/mode1/pp3", 0x453b_7230_2f74_d529),
    ("pattern4/highlight1/mode2/960", 0xf339_3dbb_aa0b_b221),
    ("pattern4/highlight1/mode2/1920", 0x7f8a_b6c5_98e6_e3f7),
    ("pattern4/highlight1/mode2/pp3", 0x54b9_4079_3374_d00b),
    ("pattern5/highlight0/mode1/960", 0x9be9_487f_d8aa_649b),
    ("pattern5/highlight0/mode1/1920", 0xc53c_6ff6_50c8_9467),
    ("pattern5/highlight0/mode1/pp3", 0x844a_87a1_55dc_ac79),
    ("pattern5/highlight0/mode2/960", 0xb43f_a351_9d96_a401),
    ("pattern5/highlight0/mode2/1920", 0x54a4_22b3_ca16_050f),
    ("pattern5/highlight0/mode2/pp3", 0x5926_2fd6_4319_c617),
    ("pattern5/highlight1/mode1/960", 0xfd04_27e9_4809_1dfd),
    ("pattern5/highlight1/mode1/1920", 0x5097_c631_92e5_7cc7),
    ("pattern5/highlight1/mode1/pp3", 0x9559_f2e1_5ca0_f43f),
    ("pattern5/highlight1/mode2/960", 0xbff7_8784_5bb9_0aad),
    ("pattern5/highlight1/mode2/1920", 0x9226_6a00_a20c_e313),
    ("pattern5/highlight1/mode2/pp3", 0x5524_fcb4_5972_dbc1),
    ("pattern6/highlight0/mode1/960", 0x8427_1a46_d70b_4f7b),
    ("pattern6/highlight0/mode1/1920", 0xc704_a4f1_9a59_f6c7),
    ("pattern6/highlight0/mode1/pp3", 0xa038_dee0_b56a_5069),
    ("pattern6/highlight0/mode2/960", 0xa030_96a5_5608_0485),
    ("pattern6/highlight0/mode2/1920", 0x14ee_1f01_9ecd_b587),
    ("pattern6/highlight0/mode2/pp3", 0xb1dc_9185_a48b_c797),
    ("pattern6/highlight1/mode1/960", 0x229b_1529_d805_45eb),
    ("pattern6/highlight1/mode1/1920", 0x6b1c_6c4c_86a1_a827),
    ("pattern6/highlight1/mode1/pp3", 0x09b4_e326_2856_1adf),
    ("pattern6/highlight1/mode2/960", 0x9bfe_2503_fb55_ecb1),
    ("pattern6/highlight1/mode2/1920", 0x3879_2c5b_46d4_9a63),
    ("pattern6/highlight1/mode2/pp3", 0xe1c9_c50f_747d_9d82),
    ("pattern7/highlight0/mode1/960", 0x2a4e_b9e6_4f5d_79db),
    ("pattern7/highlight0/mode1/1920", 0x23d3_de94_efe9_ba67),
    ("pattern7/highlight0/mode1/pp3", 0x898e_3e40_3470_a769),
    ("pattern7/highlight0/mode2/960", 0x399f_7140_c55f_2746),
    ("pattern7/highlight0/mode2/1920", 0x9afb_a8f7_2336_3463),
    ("pattern7/highlight0/mode2/pp3", 0x7c1c_4add_18b4_1013),
    ("pattern7/highlight1/mode1/960", 0x2a4e_b9e6_4f5d_79db),
    ("pattern7/highlight1/mode1/1920", 0x23d3_de94_efe9_ba67),
    ("pattern7/highlight1/mode1/pp3", 0x898e_3e40_3470_a769),
    ("pattern7/highlight1/mode2/960", 0x399f_7140_c55f_2746),
    ("pattern7/highlight1/mode2/1920", 0x9afb_a8f7_2336_3463),
    ("pattern7/highlight1/mode2/pp3", 0x7c1c_4add_18b4_1013),
];
/// See [`TEXT_EXPECTED`].
const OBJECTS_EXPECTED: &[(&str, u64)] = &[
    ("objects/960/step0", 0xde68_674d_b033_bfc6),
    ("objects/960/step1", 0x0e31_7ea5_3dba_ce38),
    ("objects/960/step2", 0x1457_bebc_5351_b1f5),
    ("objects/960/step3", 0xc15e_cc47_b1c4_e5ab),
    ("objects/1920/step0", 0x2400_abe0_355b_32e3),
    ("objects/1920/step1", 0xeb46_d562_2e37_1c27),
    ("objects/1920/step2", 0x9a83_681a_c53a_2337),
    ("objects/1920/step3", 0x31ba_1207_328f_992b),
    ("objects/pp3/step0", 0x8f38_3b76_3263_3668),
    ("objects/pp3/step1", 0x4393_da18_f5ab_2205),
    ("objects/pp3/step2", 0xc211_751e_f1da_2ed4),
    ("objects/pp3/step3", 0xdd46_37b1_4980_545a),
];
