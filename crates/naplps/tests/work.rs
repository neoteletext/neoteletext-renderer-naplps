//! The pixel work allowance (TODO-6844, DEC-6851; renderer parity section 19, threats 2 and 6):
//! a stream whose drawing would visit more pixels than [`WORK_CAP`] and [`WORK_PER_BYTE`] allow stops
//! drawing there, reports it, and passes over the rest of the stream; a validator stops where the
//! receiver's terminal stops; one composing of objects is bounded by [`MAX_COMPOSE_WORK`]; and
//! no ordinary page comes near the allowance. The timed tests print their numbers.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use naplps::limits::{
    MACRO_OBJECT_WORK, MAX_COMPOSE_WORK, RASTER_HEIGHT, RASTER_WIDTH, RECEIVER_CANVAS_HEIGHT, RECEIVER_CANVAS_PIXELS,
    RECEIVER_CANVAS_WIDTH, WORK_CAP, WORK_PER_BYTE,
};
use naplps::{
    Animation, BitmapSet, Canvas, Event, Object, ObjectKind, Refusal, StrokeFont, TELETEXT_SET_COUNT, Terminal,
    UnitScreenView, Validator,
};

/// The colour map's bits: 16 entries, as the sample pages use.
const PALETTE_BITS: u32 = 4;
/// SO: the PDI set into use (section 4.3).
const SO: u8 = 0x0E;
/// SI: the text set into use (section 4.3).
const SI: u8 = 0x0F;
/// POINT SET, absolute (ANSI X3.110-1983 section 5.3.3.1).
const POINT_SET: u8 = 0x24;
/// RECTANGLE (FILLED) from the drawing point (section 5.3.3.4).
const RECT_FILLED: u8 = 0x31;
/// ESC, and the sequence that designates the macro set as G2 (section 4.3.1).
const DESIGNATE_MACROS_AS_G2: [u8; 4] = [0x1B, 0x2E, 0x20, 0x7A];
/// SINGLE SHIFT 2 in the 7-bit code: the next code is G2's, here a macro call.
const SS2: u8 = 0x19;
/// DEF MACRO and END (section 6.2.2).
const DEF_MACRO: u8 = 0x80;
const END: u8 = 0x85;
/// The macro the tests define.
const MACRO: u8 = 0x20;
/// The stream of whole-screen fills: 1 MiB, the most a program may send in one stream.
const MEGABYTE: usize = 1 << 20;
/// The time a release build of the old renderer took for one fill of [`fill`] on the
/// receiver's canvas, measured by the server on 19 November 2026 (DEC-6842): 2.36 ms. A
/// megabyte of them took about five minutes.
const OLD_FILL: Duration = Duration::from_micros(2360);
/// The most one drawing of the costliest stream may take: three seconds in a release build. On
/// the 960 by 540 canvas it measured 2.33 seconds on oldvga, the low-end reference machine, and
/// 1.28 seconds on foundintelquiet4060 (6 December 2026, `limits::WORK_CAP`), so the test holds
/// on every machine NeoTeletext runs it on with room for load; a debug build draws more slowly,
/// about 15 times.
const DRAWING_BUDGET: Duration = if cfg!(debug_assertions) { Duration::from_secs(45) } else { Duration::from_secs(3) };

/// A coordinate pair of three bytes in the default domain: (`x`/256, `y`/256) of the unit
/// screen (section 5.3.2.2.3).
fn pair(x: u8, y: u8) -> [u8; 3] {
    let (x, y) = (u16::from(x), u16::from(y));
    let byte = |shift: u16| 0x40 | ((((x >> shift) & 7) as u8) << 3) | (((y >> shift) & 7) as u8);
    [byte(6), byte(3), byte(0)]
}

/// POINT SET at the origin, then RECTANGLE (FILLED) over the whole unit screen: the eight
/// bytes the server measured (DEC-6842).
fn fill() -> Vec<u8> {
    let mut bytes = vec![POINT_SET];
    bytes.extend(pair(0, 0));
    bytes.push(RECT_FILLED);
    bytes.extend(pair(255, 255));
    bytes
}

/// SO, then whole-screen fills to [`MEGABYTE`].
fn fills() -> Vec<u8> {
    let mut bytes = vec![SO];
    while bytes.len() + fill().len() <= MEGABYTE {
        bytes.extend(fill());
    }
    bytes
}

/// The bytes of whole-screen fills [`macro_of_fills`] defines: as many as one macro held until
/// 4 December 2026, which the tests' figures were measured with.
const MACRO_OF_FILLS_BYTES: usize = 4096;

/// DEF MACRO [`MACRO`] holding [`MACRO_OF_FILLS_BYTES`] of whole-screen fills.
fn macro_of_fills() -> Vec<u8> {
    let mut bytes = vec![DEF_MACRO, MACRO];
    for _ in 0..MACRO_OF_FILLS_BYTES / fill().len() {
        bytes.extend(fill());
    }
    bytes.push(END);
    bytes
}

/// SO, the macro set as G2, the macro of fills, then calls of it to [`MEGABYTE`]: the
/// processing limit would let some 500,000 fills run (DEC-6842).
fn macro_calls() -> Vec<u8> {
    let mut bytes = vec![SO];
    bytes.extend(DESIGNATE_MACROS_AS_G2);
    bytes.extend(macro_of_fills());
    while bytes.len() + 2 <= MEGABYTE {
        bytes.extend([SS2, MACRO]);
    }
    bytes
}

/// A receiver's canvas: the teletext raster's display area.
fn receiver_canvas() -> Canvas {
    Canvas::new(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT, UnitScreenView::NEOTELETEXT).unwrap()
}

/// The most a stream of `bytes` may spend.
fn allowance(bytes: usize) -> u64 {
    WORK_CAP + WORK_PER_BYTE * bytes as u64
}

/// Draws `stream` in one call on the receiver's canvas, then reads it with a validator, and
/// checks both stopped at the allowance, at the same place, within the time budget.
fn stops_at_the_allowance(name: &str, stream: &[u8], old_fills: u32) {
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    let start = Instant::now();
    let mut events = terminal.feed(&mut canvas, stream);
    events.extend(terminal.finish(&mut canvas));
    let drawn = start.elapsed();
    let mut validator = Validator::new();
    let start = Instant::now();
    let mut read = validator.feed(stream);
    read.extend(validator.finish());
    let validated = start.elapsed();
    let spent = terminal.work_spent();
    println!(
        "{name}: {} bytes drawn in {drawn:?} and validated in {validated:?}; {spent} work units spent of {} allowed \
         ({:.1} screens); {} bytes passed over at the limit; the old renderer drew {old_fills} fills, about {:?}",
        stream.len(),
        allowance(stream.len()),
        spent as f64 / RECEIVER_CANVAS_PIXELS as f64,
        terminal.diagnostics().count(Refusal::WorkLimit),
        OLD_FILL * old_fills,
    );
    assert!(events.contains(&Event::WorkLimitReached), "{name}: the work limit is reported");
    assert!(terminal.diagnostics().count(Refusal::WorkLimit) > 0, "{name}: the bytes passed over are counted");
    assert!(spent <= allowance(stream.len()), "{name}: no more is spent than the allowance");
    assert!(drawn < DRAWING_BUDGET, "{name}: drawn in {drawn:?}, over the budget of {DRAWING_BUDGET:?}");
    assert!(validated < DRAWING_BUDGET, "{name}: validated in {validated:?}, over the budget of {DRAWING_BUDGET:?}");
    assert_eq!(read, events, "{name}: the validator's events are the receiver's");
    assert_eq!(*validator.diagnostics(), terminal.diagnostics(), "{name}: the validator stops where the receiver does");
    assert_eq!(validator.work_spent(), spent, "{name}: the validator counts the receiver's work");
}

/// TODO-6844: a megabyte of whole-screen fills, which took the old renderer about five minutes
/// in a release build, stops at the allowance within the budget.
#[test]
fn a_megabyte_of_whole_screen_fills_stops_at_the_allowance() {
    let stream = fills();
    let old_fills = u32::try_from(stream.len() / fill().len()).unwrap();
    stops_at_the_allowance("whole-screen fills", &stream, old_fills);
}

/// TODO-6844: a macro of 512 whole-screen fills called until the stream is a megabyte, which
/// the processing limit alone would let draw some 500,000 fills, stops at the allowance.
#[test]
fn a_macro_repeating_fills_stops_at_the_allowance() {
    let stream = macro_calls();
    // The old processing limit, 4,000,000 bytes a call, counted every byte the macros ran: a
    // fill is eight of them.
    let old_fills = u32::try_from(4_000_000 / fill().len()).unwrap();
    stops_at_the_allowance("a macro of fills called again and again", &stream, old_fills);
}

/// TODO-6844: a stream fed in many calls stops too, and each later call earns only what its
/// bytes bring: the whole stream spends no more than its allowance.
#[test]
fn a_stream_in_pieces_spends_no_more_than_its_allowance() {
    let stream = fills();
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    let mut validator = Validator::new();
    let start = Instant::now();
    for piece in stream.chunks(4096) {
        let drawn = terminal.feed(&mut canvas, piece);
        assert_eq!(validator.feed(piece), drawn, "the validator's events are the receiver's");
    }
    let elapsed = start.elapsed();
    println!("whole-screen fills in pieces of 4,096 bytes: {elapsed:?}, {} units", terminal.work_spent());
    assert!(terminal.work_spent() <= allowance(stream.len()));
    assert!(terminal.diagnostics().count(Refusal::WorkLimit) > 0);
    assert_eq!(*validator.diagnostics(), terminal.diagnostics());
    assert!(elapsed < DRAWING_BUDGET * 2, "drawn and validated in {elapsed:?}");
}

/// DEC-7745: the bytes a macro expands to are paid from the work allowance, so a stream whose
/// macros expand far past what it can pay stops at the same work, the same picture and the same
/// refusals whether it is fed in one call or in a thousand. Each call of macro 2/1 expands,
/// through fifteen levels of sixty calls, to a hundred bytes that draw nothing and a character,
/// and the stream calls it a thousand times. The old cap of 4,000,000 bytes a call stopped the
/// one call early and let each of a thousand calls run as far again.
#[test]
fn a_self_expanding_stream_stops_at_the_same_work_in_one_call_or_a_thousand() {
    let mut stream = vec![SI];
    stream.extend(DESIGNATE_MACROS_AS_G2);
    for number in 0x21..0x30u8 {
        stream.extend([DEF_MACRO, number]);
        for _ in 0..60 {
            stream.extend([SS2, number + 1]);
        }
        stream.push(END);
    }
    stream.extend([DEF_MACRO, 0x30]);
    stream.extend([0x00; 100]);
    stream.extend([b'A', END]);
    for _ in 0..1000 {
        stream.extend([SS2, 0x21]);
    }
    let whole = {
        let mut canvas = receiver_canvas();
        let mut terminal = receiver();
        let mut events = terminal.feed(&mut canvas, &stream);
        events.extend(terminal.finish(&mut canvas));
        (terminal.work_spent(), terminal.diagnostics(), canvas, events.contains(&Event::WorkLimitReached))
    };
    let pieces = {
        let mut canvas = receiver_canvas();
        let mut terminal = receiver();
        let mut stopped = false;
        for piece in stream.chunks(stream.len().div_ceil(1000)) {
            stopped |= terminal.feed(&mut canvas, piece).contains(&Event::WorkLimitReached);
        }
        stopped |= terminal.finish(&mut canvas).contains(&Event::WorkLimitReached);
        (terminal.work_spent(), terminal.diagnostics(), canvas, stopped)
    };
    println!("a self-expanding stream: {} units spent in one call, {} in a thousand", whole.0, pieces.0);
    assert!(whole.3, "the work limit is reached");
    assert_eq!(whole.0, pieces.0, "the same work spent");
    assert_eq!(whole.1, pieces.1, "the same refusals");
    assert!(whole.2 == pieces.2, "the same picture");
}

/// TODO-6844: as many objects as a sub-page's objects may hold, each a macro of 512 whole-screen fills
/// over the whole picture, compose within [`MAX_COMPOSE_WORK`] and the time it allows.
#[test]
fn composing_objects_that_fill_the_screen_is_bounded() {
    let mut stream = vec![SO];
    stream.extend(macro_of_fills());
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.feed(&mut canvas, &stream);
    terminal.finish(&mut canvas);
    let all: Vec<Object> = (1..=u16::try_from(naplps::limits::MOST_HELD_OBJECTS).unwrap())
        .map(|number| Object {
            number,
            kind: ObjectKind::Macro,
            shown: true,
            detectable: false,
            layer: 1,
            order: 0,
            x: 0,
            y: 0,
            width: u16::try_from(RASTER_WIDTH).unwrap(),
            height: u16::try_from(RASTER_HEIGHT).unwrap(),
            origin_x: 0,
            origin_y: 0,
            cover: 0,
            hover: 0,
            pressed: 0,
            alternative: 0,
            frames: vec![MACRO],
            label: String::new(),
        })
        .collect();
    // As many as the bytes objects may hold allow (DEC-7745): more than the 64 a count allowed.
    let fitting = most_that_fit(&all);
    assert!(fitting > 64, "{fitting}");
    let objects = &all[..fitting];
    terminal.set_objects(objects).unwrap();
    let mut presented = receiver_canvas();
    let start = Instant::now();
    terminal.compose(&canvas, &mut presented).unwrap();
    let elapsed = start.elapsed();
    // The work allowed at about 10 nanoseconds a unit, ten times over for a slow machine, and
    // 15 times that in a debug build.
    let budget = Duration::from_nanos(MAX_COMPOSE_WORK * 100) * if cfg!(debug_assertions) { 15 } else { 1 };
    println!("{fitting} objects of 512 whole-screen fills each composed in {elapsed:?} (budget {budget:?})");
    assert!(elapsed < budget, "composed in {elapsed:?}, over {budget:?}");
}

/// DEC-8196 item 3 and TODO-6844: a stream built to defeat the object cache. As many objects
/// as a sub-page may hold, each a quarter of the screen, change frame at every composing, between
/// two macros of whole-screen fills, so that every one is drawn again, the cache recording the
/// most a composing may and dropping it the next. Every composing stays within
/// [`MAX_COMPOSE_WORK`] and the time it allows, and the terminal within its memory bound.
#[test]
fn objects_changing_at_every_composing_defeat_the_cache_within_the_bounds() {
    /// The fills each macro holds.
    const FILLS: usize = 4;
    /// The composings measured.
    const COMPOSINGS: u16 = 6;
    let mut stream = vec![SO];
    for name in [MACRO, SECOND_MACRO] {
        stream.extend([DEF_MACRO, name, SO]);
        for _ in 0..FILLS {
            stream.extend(fill());
        }
        stream.push(END);
    }
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.feed(&mut canvas, &stream);
    terminal.finish(&mut canvas);
    let quarter = (u16::try_from(RASTER_WIDTH / 2).unwrap(), u16::try_from(RASTER_HEIGHT / 2).unwrap());
    let corner = |number: u16| {
        let (column, row) = (i16::try_from(number % 2).unwrap(), i16::try_from(number / 2 % 2).unwrap());
        (column * i16::try_from(quarter.0).unwrap(), row * i16::try_from(quarter.1).unwrap())
    };
    // Both macros are each object's frames, so that a frame change is a new drawing.
    let all: Vec<Object> = (1..=u16::try_from(naplps::limits::MOST_HELD_OBJECTS).unwrap())
        .map(|number| Object {
            frames: vec![MACRO, SECOND_MACRO],
            ..macro_object(number, MACRO, 1, corner(number), quarter)
        })
        .collect();
    let fitting = most_that_fit(&all);
    let objects = &all[..fitting];
    terminal.set_objects(objects).unwrap();
    let budget = Duration::from_nanos(MAX_COMPOSE_WORK * 100) * if cfg!(debug_assertions) { 15 } else { 1 };
    let mut presented = receiver_canvas();
    let mut slowest = Duration::ZERO;
    for composing in 0..COMPOSINGS {
        for object in objects {
            let frame = Animation { frame: Some(composing % 2), ..Animation::default() };
            assert!(terminal.set_animation(object.number, frame));
        }
        let start = Instant::now();
        terminal.compose(&canvas, &mut presented).unwrap();
        let elapsed = start.elapsed();
        slowest = slowest.max(elapsed);
        let (work, stopped) = terminal.compose_work();
        assert!(work <= MAX_COMPOSE_WORK && stopped, "composing {composing}: {work} units, stopped {stopped}");
        assert!(elapsed < budget, "composing {composing} took {elapsed:?}, over {budget:?}");
        let held = terminal.held_bytes();
        assert!(held <= naplps::limits::MAX_HELD_BYTES, "composing {composing}: {held} bytes held");
    }
    println!("{fitting} objects changing at every composing: the slowest composing {slowest:?} (budget {budget:?})");
}

/// SET & ARC (OUTLINED) or (FILLED) (ANSI X3.110-1983 section 5.3.3.3), with one step: the
/// whole circle whose diameter runs from the start by the step.
const SET_ARC_OUTLINED: u8 = 0x2E;
/// See [`SET_ARC_OUTLINED`].
const SET_ARC_FILLED: u8 = 0x2F;
/// The second macro the tests define.
const SECOND_MACRO: u8 = 0x21;

/// DEF MACRO `name` holding SO (an object's macro starts in a fresh state, with the text set in
/// use), a whole-screen fill, then circles drawn outlined and filled, each a
/// twentieth of the unit screen across (48 pixels on 960 by 540, the size of the Reef Minute
/// page's bubbles and pearls), in a grid over the screen: the picture behind that page's
/// moving objects.
fn macro_of_a_reef(name: u8) -> Vec<u8> {
    /// The circles' diameter in 1/256 of the unit screen.
    const DIAMETER: u8 = 13;
    let mut bytes = vec![DEF_MACRO, name, SO];
    bytes.extend(fill());
    for opcode in [SET_ARC_OUTLINED, SET_ARC_FILLED] {
        for row in 0..8_u8 {
            for column in 0..16_u8 {
                bytes.push(opcode);
                bytes.extend(pair(column * 16, row * 16));
                bytes.extend(pair(DIAMETER, 0));
            }
        }
    }
    bytes.push(END);
    bytes
}

/// An object of macro `frame`, `width` by `height` raster dots at (`x`, `y`) on `layer`.
fn macro_object(number: u16, frame: u8, layer: u8, (x, y): (i16, i16), (width, height): (u16, u16)) -> Object {
    Object {
        number,
        kind: ObjectKind::Macro,
        shown: true,
        detectable: false,
        layer,
        order: 0,
        x,
        y,
        width,
        height,
        origin_x: 0,
        origin_y: 0,
        cover: 0,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: vec![frame],
        label: String::new(),
    }
}

/// ANIM-4, and the Reef Minute page (neoteletext-channel-naplpsdemo page 108, December 2026),
/// which held the browser's decoder at a whole processor: two small objects moving at opposite
/// corners of the picture, over an object of the whole raster, cost what their corners changed,
/// not the whole object again. Damage was one rectangle, the union of every change, so two
/// corners made it the whole picture and every object was drawn again whole; and a primitive
/// was paid for whole however little of it the repaint reached. The composing after the move
/// must cost well under the first, whole one, and show what composing whole shows.
#[test]
fn small_objects_moving_far_apart_cost_what_they_changed() {
    /// The moving objects' side, in raster dots, and how far each moves.
    const SIDE: u16 = 16;
    const STEP: i16 = 4;
    /// The move may cost at most a quarter of composing whole. Measured on 13 December 2026:
    /// 162,471 units against 979,371, a sixth, the rest being the circles' outlines, walked
    /// within the rectangle holding both corners; before damage was kept as rectangles apart
    /// and drawing was clipped early, 1,511,724 against 1,510,968, all of it. With the object
    /// cache (DEC-8196, 14 December 2026) the reef is copied, 9,146 units.
    const MOST_SHARE: u64 = 4;
    let far_corner = |side: u16| {
        (
            i16::try_from(RASTER_WIDTH).unwrap() - i16::try_from(side).unwrap(),
            i16::try_from(RASTER_HEIGHT).unwrap() - i16::try_from(side).unwrap(),
        )
    };
    let mut stream = vec![SO];
    stream.extend(macro_of_a_reef(MACRO));
    stream.extend([DEF_MACRO, SECOND_MACRO, SO]);
    stream.extend(fill());
    stream.push(END);
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.feed(&mut canvas, &stream);
    terminal.finish(&mut canvas);
    let raster = (u16::try_from(RASTER_WIDTH).unwrap(), u16::try_from(RASTER_HEIGHT).unwrap());
    terminal
        .set_objects(&[
            macro_object(1, MACRO, 1, (0, 0), raster),
            macro_object(2, SECOND_MACRO, 2, (0, 0), (SIDE, SIDE)),
            macro_object(3, SECOND_MACRO, 2, far_corner(SIDE), (SIDE, SIDE)),
        ])
        .unwrap();
    let mut presented = receiver_canvas();
    terminal.compose(&canvas, &mut presented).unwrap();
    let (whole, stopped) = terminal.compose_work();
    assert!(!stopped, "the whole picture was composed within the allowance");
    let (corner_x, corner_y) = far_corner(SIDE);
    for (number, position) in [(2, (STEP, STEP)), (3, (corner_x - STEP, corner_y - STEP))] {
        assert!(terminal.set_animation(number, Animation { position: Some(position), ..Animation::default() }));
    }
    terminal.compose(&canvas, &mut presented).unwrap();
    let (moved, _) = terminal.compose_work();
    println!("composing whole: {whole} units; after the two corners moved: {moved} units");
    assert!(moved * MOST_SHARE < whole, "the move cost {moved} units, not under 1/{MOST_SHARE} of {whole}");
    let mut recomposed = receiver_canvas();
    terminal.invalidate();
    terminal.compose(&canvas, &mut recomposed).unwrap();
    assert!(presented == recomposed, "composing by damage shows what composing whole shows");
}

/// DEC-8338: every object a composing draws by its macro pays for running the macro, however
/// little it draws, so that many small objects stop where the compose work stops a few heavy
/// ones. A thousand sprites of 16 by 16 dots, each a small filled rectangle, composed whole:
/// the composing's work holds a [`MACRO_OBJECT_WORK`] for each beside its pixels. Before, it held
/// only the pixels, 73 units a sprite, and a page of many thousands of them took several times
/// longer than the work bound's own fills.
#[test]
fn every_object_drawn_by_its_macro_pays_for_running_it() {
    /// The sprites composed.
    const SPRITES: u16 = 1000;
    let mut stream = vec![SO, DEF_MACRO, MACRO, SO, POINT_SET];
    stream.extend(pair(0, 0));
    stream.push(RECT_FILLED);
    stream.extend(pair(4, 4));
    stream.push(END);
    let mut canvas = receiver_canvas();
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.feed(&mut canvas, &stream);
    terminal.finish(&mut canvas);
    let sprites: Vec<Object> = (1..=SPRITES)
        .map(|number| {
            let place = i16::try_from(number).unwrap();
            macro_object(number, MACRO, 2, (place * 17 % 944, place * 17 / 944 * 7), (16, 16))
        })
        .collect();
    terminal.set_objects(&sprites).unwrap();
    let mut presented = receiver_canvas();
    terminal.compose(&canvas, &mut presented).unwrap();
    let (work, stopped) = terminal.compose_work();
    assert!(!stopped, "a thousand sprites are within the compose work");
    println!("{SPRITES} sprites composed for {work} units");
    assert!(work >= u64::from(SPRITES) * MACRO_OBJECT_WORK, "{work} units for {SPRITES} sprites");
}

/// A receiver's terminal: the repository's stroke font and a stand-in for each provided set, of
/// the engine's 12 by 20 cell. A provided set's character costs the pixels of its field
/// whatever its glyph, so the stand-ins cost what the real sets do.
fn receiver() -> Terminal {
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.set_font(StrokeFont::parse(include_str!("../../../fonts/neoteletext.strokes")).unwrap());
    for number in 0..TELETEXT_SET_COUNT {
        let mut set = BitmapSet::new(12, 20).unwrap();
        for code in 0x20..=0x7F_u8 {
            set.set_glyph(code, &[0x0FFF_u16; 20]).unwrap();
        }
        terminal.set_teletext_set(u8::try_from(number).unwrap(), set).unwrap();
    }
    terminal
}

/// The least allowance at the start that draws a page whose bytes cost `costs` (the work each
/// byte spent, fed one at a time) and its end `last` without stopping, at [`WORK_PER_BYTE`].
fn allowance_needed(costs: &[u64], last: u64) -> u64 {
    let draws = |cap: u64| {
        let mut left = cap;
        for &cost in costs {
            left = (left + WORK_PER_BYTE).min(cap);
            let Some(after) = left.checked_sub(cost) else { return false };
            left = after;
        }
        left >= last
    };
    let (mut low, mut high) = (0, costs.iter().sum::<u64>() + last);
    while low < high {
        let middle = u64::midpoint(low, high);
        if draws(middle) { high = middle } else { low = middle + 1 }
    }
    low
}

/// What a page needs: the allowance it needs at the start, fed byte by byte, and whether
/// drawing it in one call stopped.
fn measure(page: &[u8]) -> (u64, bool) {
    let mut canvas = receiver_canvas();
    let mut terminal = receiver();
    let mut costs = Vec::with_capacity(page.len());
    for byte in page {
        let before = terminal.work_spent();
        terminal.feed(&mut canvas, &[*byte]);
        costs.push(terminal.work_spent() - before);
    }
    let before = terminal.work_spent();
    terminal.finish(&mut canvas);
    let needed = allowance_needed(&costs, terminal.work_spent() - before);
    let mut whole = receiver();
    whole.feed(&mut canvas, page);
    whole.finish(&mut canvas);
    (needed, whole.diagnostics().count(Refusal::WorkLimit) > 0)
}

/// The `.nap` files under `folder`, at any depth, in order.
fn pages(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else { return found };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(pages(&path));
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("nap")) {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// Measures every page under `folders` and checks none stops and none needs more than
/// `share` of [`WORK_CAP`]; prints the heaviest.
fn within_the_allowance(folders: &[PathBuf], share: u64) {
    let mut measured: Vec<(u64, PathBuf)> = Vec::new();
    for path in folders.iter().flat_map(|folder| pages(folder)) {
        let page = std::fs::read(&path).unwrap();
        let (needed, stopped) = measure(&page);
        assert!(!stopped, "{} stops at the work limit", path.display());
        measured.push((needed, path));
    }
    assert!(!measured.is_empty(), "pages were found");
    measured.sort();
    for (needed, path) in measured.iter().rev().take(5) {
        println!(
            "{} needs {needed} units ({:.1} screens): {:.2} times under WORK_CAP",
            path.display(),
            *needed as f64 / RECEIVER_CANVAS_PIXELS as f64,
            WORK_CAP as f64 / *needed as f64
        );
    }
    println!("{} pages", measured.len());
    let (heaviest, path) = measured.last().unwrap();
    assert!(heaviest * share <= WORK_CAP, "{} needs more than 1/{share} of WORK_CAP", path.display());
}

/// TODO-6844: the repository's sample pages draw within the allowance, each needing less than a
/// third of it, the same margin the corpus is held to (DEC-6851). The samples have no size limit of
/// their own (the owner, 21 November 2026), so they are held to the renderer's real margin, not a
/// stricter one; the heaviest prints, so a page nearing it is seen.
#[test]
fn the_sample_pages_draw_within_the_work_allowance() {
    within_the_allowance(&[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples"))], 3);
}

/// The measurement [`WORK_CAP`] was chosen by (TODO-6844, DEC-6851): every page of the NAPLPS
/// corpus (`~/devel/teletext-reference/NAPLPS`, or `NAPLPS_REFERENCE_DIR`), of the repository's
/// samples and, when `NAPLPS_EXTRA_PAGES_DIR` names one, of another folder (the naplpsdemo
/// channel's `pictures` were measured so) draws without stopping and needs less than a third
/// of the allowance.
#[test]
#[ignore = "needs the NAPLPS pages of ~/devel/teletext-reference/NAPLPS (or NAPLPS_REFERENCE_DIR); measures every page byte by byte"]
fn the_corpus_draws_within_the_work_allowance() {
    let reference = std::env::var_os("NAPLPS_REFERENCE_DIR").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").expect("HOME")).join("devel/teletext-reference/NAPLPS"),
        PathBuf::from,
    );
    assert!(reference.is_dir(), "{} holds the NAPLPS corpus", reference.display());
    let mut folders = vec![reference, PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples"))];
    folders.extend(std::env::var_os("NAPLPS_EXTRA_PAGES_DIR").map(PathBuf::from));
    within_the_allowance(&folders, 3);
}

/// How many of the first of `objects` [`MAX_OBJECT_STATE_BYTES`] holds, found by halving, since
/// what a prefix holds grows with it; `objects` must be more than fit.
fn most_that_fit(objects: &[Object]) -> usize {
    let counts: Vec<usize> = (0..=objects.len()).collect();
    let fitting = counts.partition_point(|count| {
        naplps::limits::object_state_bytes(objects[..*count].iter()) <= naplps::limits::MAX_OBJECT_STATE_BYTES
    }) - 1;
    assert!(fitting < objects.len(), "more objects than fit are given");
    fitting
}
