//! The object layer and damage (neoteletext-common `docs/animation.md`, ANIM-4, ANIM-6 and
//! ANIM-11 to ANIM-14; REQ-6531). Each test names the ANIM-n it verifies.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

use naplps::limits::{
    CELL_HEIGHT, CELL_WIDTH, MAX_OBJECT_CACHE_BYTES, MAX_OBJECT_FRAMES, MAX_OBJECT_STATE_BYTES, MOST_HELD_OBJECTS,
    OBJECT_CACHE_PIXELS, OBJECTS_RECORD_MOST_FRAMES, OBJECTS_RECORD_STATE_BYTES, RASTER_HEIGHT, RASTER_WIDTH,
    RECEIVER_CANVAS_HEIGHT, RECEIVER_CANVAS_WIDTH, TEXT_COLUMNS, TEXT_ROWS, object_state_bytes,
};
use naplps::{
    Animation, Canvas, Error, Look, Object, ObjectKind, Rect, Terminal, UnitScreenView, dot_scale, raster_dot,
};

const SO: u8 = 0x0E;
const ESC: u8 = 0x1B;
const SS2: u8 = 0x19;
const DEF_MACRO: u8 = 0x80;
const DEFP_MACRO: u8 = 0x81;
const DEF_DRCS: u8 = 0x83;
const DEF_TEXTURE: u8 = 0x84;
const END: u8 = 0x85;
/// SELECT COLOR (section 5.3.2.6).
const SELECT_COLOUR: u8 = 0x3E;
/// RECTANGLE, filled, from the drawing point (section 5.3.3.4).
const RECT_FILLED: u8 = 0x31;
/// POINT SET, absolute (section 5.3.3.1).
const POINT_SET: u8 = 0x24;
/// WAIT and its fixed-format byte (section 5.3.2.8).
const WAIT: [u8; 2] = [0x3D, 0x5C];
/// The receiver's canvas, 960 by 540, which is the raster (DEC-7716 item 1): an object's dot
/// (x, y) is its pixel (x, y).
const WIDTH: u32 = RECEIVER_CANVAS_WIDTH;
/// See [`WIDTH`].
const HEIGHT: u32 = RECEIVER_CANVAS_HEIGHT;
/// The raster line of the receiver's canvas's first row.
const TOP: u32 = 0;
/// The raster line after the raster's last.
const FOOT: u32 = RASTER_HEIGHT;

/// The view a test canvas of `width` by `height` shows: NeoTeletext's on a whole multiple of the
/// raster, PP3's on any other size, so that the tests on other sizes also cover a view that
/// shows more than the raster (DEC-7716 item 3).
fn view_for(width: u32, height: u32) -> UnitScreenView {
    let multiple = width.is_multiple_of(RASTER_WIDTH) && height * RASTER_WIDTH == width * RASTER_HEIGHT;
    if multiple { UnitScreenView::NEOTELETEXT } else { UnitScreenView::PP3 }
}

/// A three-byte coordinate pair in the default domain: (`x`/256, `y`/256) of the unit screen
/// (section 5.3.2.2.3: three bits of x and three of y a byte, the sign first).
fn pair(x: u8, y: u8) -> [u8; 3] {
    let (x, y) = (u16::from(x), u16::from(y));
    let byte = |shift: u16| 0x40 | ((((x >> shift) & 7) as u8) << 3) | (((y >> shift) & 7) as u8);
    [byte(6), byte(3), byte(0)]
}

/// SELECT COLOR of colour-map entry `entry` of 16.
fn select(entry: u8) -> [u8; 2] {
    [SELECT_COLOUR, 0x40 | (entry << 2)]
}

/// PDI bytes drawing a filled rectangle of `entry` from (`x`, `y`) of size (`width`, `height`),
/// all in 256ths of the unit screen.
fn rectangle(entry: u8, x: u8, y: u8, width: u8, height: u8) -> Vec<u8> {
    let mut bytes = vec![SO];
    bytes.extend(select(entry));
    bytes.push(POINT_SET);
    bytes.extend(pair(x, y));
    bytes.push(RECT_FILLED);
    bytes.extend(pair(width, height));
    bytes
}

/// DEF MACRO `code` holding `body`.
fn define(code: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![DEF_MACRO, code];
    bytes.extend_from_slice(body);
    bytes.push(END);
    bytes
}

/// A macro object of one frame, macro `code`, whose rectangle is the bottom left 128 by 96
/// dots of the macro's own drawing, the display area's foot being raster line 479, placed at
/// raster dot (`x`, `y`) on layer 2.
fn macro_object(number: u16, code: u8, x: i16, y: i16) -> Object {
    Object {
        number,
        kind: ObjectKind::Macro,
        shown: true,
        detectable: true,
        layer: 2,
        order: 0,
        x,
        y,
        width: 128,
        height: 96,
        origin_x: 0,
        origin_y: (FOOT - 96) as i16,
        cover: 0,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: vec![code],
        label: String::new(),
    }
}

fn region(number: u16, x: i16, y: i16, width: u16, height: u16, cover: u8) -> Object {
    Object {
        number,
        kind: ObjectKind::Region,
        shown: true,
        detectable: true,
        layer: 1,
        order: 0,
        x,
        y,
        width,
        height,
        origin_x: 0,
        origin_y: 0,
        cover,
        hover: 0,
        pressed: 0,
        alternative: 0,
        frames: Vec::new(),
        label: String::new(),
    }
}

/// A terminal whose stream has drawn `stream`, with its background and a composed picture.
struct Page {
    terminal: Terminal,
    background: Canvas,
    presented: Canvas,
}

impl Page {
    fn new(stream: &[u8]) -> Self {
        Self::sized(stream, WIDTH, HEIGHT)
    }

    /// A page on a canvas of `width` by `height`.
    fn sized(stream: &[u8], width: u32, height: u32) -> Self {
        let mut page = Self {
            terminal: Terminal::new(4),
            background: Canvas::new(width, height, view_for(width, height)).unwrap(),
            presented: Canvas::new(width, height, view_for(width, height)).unwrap(),
        };
        page.feed(stream);
        page.compose();
        let _ = page.terminal.take_damage();
        page
    }

    fn feed(&mut self, stream: &[u8]) {
        let _ = self.terminal.feed(&mut self.background, stream);
        let _ = self.terminal.finish(&mut self.background);
    }

    fn compose(&mut self) -> Option<Rect> {
        self.terminal.compose(&self.background, &mut self.presented).unwrap()
    }

    /// The picture composed whole, from nothing.
    fn whole(&mut self) -> Canvas {
        let mut whole = Canvas::new(WIDTH, HEIGHT, view_for(WIDTH, HEIGHT)).unwrap();
        self.terminal.invalidate();
        let _ = self.terminal.compose(&self.background, &mut whole).unwrap();
        self.terminal.invalidate();
        whole
    }
}

/// The smallest rectangle holding every pixel of `canvas` equal to `entry`.
fn extent(canvas: &Canvas, entry: u8) -> Option<Rect> {
    let mut found: Option<Rect> = None;
    for y in 0..canvas.height() {
        for x in 0..canvas.width() {
            if canvas.pixel(x, y) == Some(entry) {
                let one = Rect { x, y, width: 1, height: 1 };
                found = Some(found.map_or(one, |all| all.union(&one)));
            }
        }
    }
    found
}

/// Whether two pictures are the same; a failure then prints its message and not 307,200 pixels.
fn same(a: &Canvas, b: &Canvas) -> bool {
    a == b
}

fn count(canvas: &Canvas, entry: u8) -> usize {
    canvas.pixels().iter().fold(0, |count, &pixel| count + usize::from(pixel == entry))
}

/// The pixels at which two pictures differ.
fn differing(a: &Canvas, b: &Canvas, width: u32, height: u32) -> Vec<(u32, u32)> {
    let mut differing = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if a.pixel(x, y) != b.pixel(x, y) {
                differing.push((x, y));
            }
        }
    }
    differing
}

/// Macro 2/0: a rectangle of entry 3, 32/256 by 16/256 of the unit screen, from (0, 0): 121 by
/// 61 pixels at the bottom left of the receiver's canvas (120 dots and 60 lines, units being
/// square, and the pixel of the far edge).
fn small_macro() -> Vec<u8> {
    define(0x20, &rectangle(3, 0, 0, 32, 16))
}

// ----- ANIM-4: damage ------------------------------------------------------------------------

#[test]
fn stream_drawing_reports_the_rectangle_it_changed() {
    // ANIM-4: the rectangle of pixels written since the caller last took it.
    let mut canvas = Canvas::new(WIDTH, HEIGHT, view_for(WIDTH, HEIGHT)).unwrap();
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.take_damage(), None);
    let _ = terminal.feed(&mut canvas, &rectangle(5, 64, 32, 32, 16));
    let _ = terminal.finish(&mut canvas);
    let damage = terminal.take_damage().expect("a rectangle was drawn");
    assert_eq!(Some(damage), extent(&canvas, 5), "the damage is exactly the pixels that changed");
    assert_eq!(terminal.take_damage(), None, "taking it forgets it");
    // Drawing the same pixels again changes nothing, so nothing is reported.
    let _ = terminal.feed(&mut canvas, &rectangle(5, 64, 32, 32, 16));
    let _ = terminal.finish(&mut canvas);
    assert_eq!(terminal.take_damage(), None);
}

#[test]
fn no_pixel_outside_the_damage_changes_for_random_streams() {
    // ANIM-4's property for the stream's own drawing.
    let mut state = 0x0D4A_A6E5u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut canvas = Canvas::new(160, 120, view_for(160, 120)).unwrap();
    let mut terminal = Terminal::new(4);
    for _ in 0..40 {
        let before = canvas.clone();
        let length = next() % 40;
        let mut bytes = vec![SO];
        bytes.extend((0..length).map(|_| {
            let value = next();
            let byte = value.to_le_bytes()[1];
            if value % 4 == 0 { 0x20 | (byte & 0x1F) } else { 0x40 | (byte & 0x3F) }
        }));
        let _ = terminal.feed(&mut canvas, &bytes);
        let damage = terminal.take_damage();
        for (x, y) in differing(&before, &canvas, 160, 120) {
            assert!(damage.is_some_and(|rect| rect.contains(x, y)), "({x}, {y}) changed outside {damage:?}");
        }
    }
}

// ----- ANIM-11: objects ----------------------------------------------------------------------

#[test]
fn an_object_at_two_positions_gives_the_same_pixels_moved() {
    // ANIM-11: every pixel moved by (x - origin x, y - origin y).
    let mut page = Page::new(&small_macro());
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    let first = extent(&page.presented, 3).expect("the object is drawn");
    assert_eq!((first.x, first.width), (100, 121), "the macro's left edge is at the object's x");
    assert_eq!(first.bottom() + TOP, 50 + 96, "the macro's bottom row is the object's bottom line");
    let pixels = count(&page.presented, 3);
    assert!(page.terminal.set_animation(1, Animation { position: Some((300, 200)), ..Animation::default() }));
    page.compose();
    let second = extent(&page.presented, 3).unwrap();
    assert_eq!((second.x, second.y), (first.x + 200, first.y + 150));
    assert_eq!((second.width, second.height), (first.width, first.height));
    assert_eq!(count(&page.presented, 3), pixels, "the same pixels, nothing left behind");
    assert_eq!(
        page.background.pixels().iter().filter(|&&pixel| pixel != 0).count(),
        0,
        "the stream's picture is untouched"
    );
}

#[test]
fn an_object_is_written_only_inside_its_rectangle() {
    // ANIM-11 and ANIM-13: a macro drawing far more than the rectangle is clipped to it.
    let mut page = Page::new(&define(0x20, &rectangle(3, 0, 0, 255, 199)));
    let mut object = macro_object(1, 0x20, 200, 100);
    object.width = 40;
    object.height = 30;
    page.terminal.set_objects(&[object]).unwrap();
    page.compose();
    let bounds = page.terminal.bounds(1).unwrap();
    assert_eq!(bounds, Rect { x: 200, y: 100, width: 40, height: 30 }, "in raster dots");
    assert_eq!(
        extent(&page.presented, 3),
        Some(Rect { y: 100 - TOP, ..bounds }),
        "every written pixel lies inside the bounds, which it fills, at the same place on the canvas"
    );
}

#[test]
fn a_hidden_region_is_its_cover_and_a_shown_one_changes_nothing() {
    // ANIM-11: a region.
    let mut page = Page::new(&rectangle(5, 0, 0, 255, 199));
    let stream_picture = page.presented.clone();
    page.terminal.set_objects(&[region(2, 40, 60, 100, 50, 9)]).unwrap();
    page.compose();
    assert!(same(&page.presented, &stream_picture), "shown, a region changes nothing");
    assert!(page.terminal.set_animation(2, Animation { shown: Some(false), ..Animation::default() }));
    let damage = page.compose();
    assert_eq!(damage, Some(Rect { x: 40, y: 60 - TOP, width: 100, height: 50 }));
    assert_eq!(extent(&page.presented, 9), damage, "hidden, its rectangle is its cover");
    assert_eq!(page.terminal.bounds(2), None, "an object that is not shown has no bounds (ANIM-13)");
    assert!(page.terminal.clear_animation(2));
    page.compose();
    assert!(same(&page.presented, &stream_picture), "shown again, the stream's picture is back");
}

#[test]
fn the_ignored_commands_change_nothing_of_the_streams_state() {
    // ANIM-11: SET COLOR's redefinition of the colour map, BLINK, WAIT, RESET and the five
    // definitions have no effect inside an object's macro.
    let mut body = vec![SO];
    body.extend([0x20, 0x7F, 0x7F]); // RESET of everything, clearing the screen
    body.extend(WAIT);
    body.push(0x45);
    body.extend(select(1));
    body.extend([0x3C, 0x7F, 0x7F, 0x7F]); // SET COLOR: entry 1 to white
    body.extend([0x3F, 0x5C, 0x45, 0x45, 0x40]); // BLINK entry 1 to entry 7
    body.extend([0x8E, 0x07]); // BLINK START, BEL
    body.extend([DEF_MACRO, 0x21, SO, RECT_FILLED, 0x7F, 0x7F, 0x7F, END]);
    body.extend([DEFP_MACRO, 0x22, END]);
    body.extend([DEF_DRCS, 0x21, SO, RECT_FILLED, 0x7F, 0x7F, 0x7F, END]);
    body.extend([DEF_TEXTURE, 0x41, SO, RECT_FILLED, 0x7F, 0x7F, 0x7F, END]);
    body.extend(rectangle(3, 0, 0, 32, 16));
    // The stream: the macro, a second macro 2/1 that must survive, and a picture.
    let mut stream = define(0x20, &body);
    stream.extend(define(0x21, &rectangle(6, 0, 0, 8, 8)));
    stream.extend(rectangle(5, 128, 100, 32, 16));
    let mut page = Page::new(&stream);
    let colours = page.terminal.palette().clone();
    let background = page.background.clone();
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50), macro_object(2, 0x21, 300, 50)]).unwrap();
    page.compose();
    assert!(count(&page.presented, 3) > 0, "the macro's own drawing appears");
    assert!(count(&page.presented, 6) > 0, "macro 2/1 is still the stream's definition");
    assert!(same(&page.background, &background), "RESET inside an object clears nothing of the stream's picture");
    assert!(*page.terminal.palette() == colours, "the colour map and its blinks are the stream's");
    assert_eq!(page.terminal.palette().blinks(), []);
    // The stream goes on in its own state: no event came from the object, and its drawing
    // colour is still entry 5.
    let mut more = vec![POINT_SET];
    more.extend(pair(0, 100));
    more.push(RECT_FILLED);
    more.extend(pair(8, 8));
    let events = page.terminal.feed(&mut page.background, &more);
    let finished = page.terminal.finish(&mut page.background);
    assert_eq!((events, finished), (Vec::new(), Vec::new()));
    assert!(count(&page.background, 5) > count(&background, 5));
}

#[test]
fn an_objects_macro_calls_other_macros_and_an_undefined_macro_draws_nothing() {
    // ANIM-11: calling another macro works as in the stream; a macro not defined draws nothing.
    let mut stream = small_macro();
    stream.extend(define(0x21, &[ESC, 0x2E, 0x20, 0x7A, SS2, 0x20]));
    let mut page = Page::new(&stream);
    page.terminal.set_objects(&[macro_object(1, 0x21, 10, 10), macro_object(2, 0x30, 300, 300)]).unwrap();
    page.compose();
    let drawn = extent(&page.presented, 3).unwrap();
    assert_eq!(drawn.x, 10);
    assert!(drawn.right() < 300, "object 2's macro is not defined");
}

#[test]
fn an_objects_drawing_stops_at_its_compose_work() {
    // ANIM-11, TODO-6844, DEC-7745: every byte an object's macro expands to is paid from the
    // compose work, MAX_COMPOSE_WORK. Macro 2/1 calls 2/2 sixty times, 2/2 calls 2/3 sixty times,
    // 2/3 calls 2/4 sixty times and 2/4 calls 2/5 sixty times: 12,960,000 calls, far past what
    // a composing pays for; the rectangle follows the calls.
    let mut stream = vec![];
    for code in 0x21..0x25u8 {
        let mut body = vec![ESC, 0x2E, 0x20, 0x7A];
        for _ in 0..60 {
            body.extend([SS2, code + 1]);
        }
        if code == 0x21 {
            body.extend(rectangle(3, 0, 0, 32, 16));
        }
        stream.extend(define(code, &body));
    }
    stream.extend(define(0x25, &[0x00]));
    let mut page = Page::new(&stream);
    page.terminal.set_objects(&[macro_object(1, 0x21, 10, 10)]).unwrap();
    page.compose();
    assert_eq!(count(&page.presented, 3), 0, "the object's drawing stopped before the rectangle");
    assert!(page.terminal.compose_work().1, "stopped at the compose work");
}

#[test]
fn an_object_whose_macro_runs_20000_bytes_is_drawn_whole() {
    // DEC-7745: no count of an object's bytes, only its compose work. Macro 2/1 calls 2/2 sixty
    // times, each call running 340 bytes that draw nothing: 20,400 bytes expanded before the
    // rectangle, past the 16,384 an object once processed, and well within MAX_COMPOSE_WORK.
    let mut body = vec![ESC, 0x2E, 0x20, 0x7A];
    for _ in 0..60 {
        body.extend([SS2, 0x22]);
    }
    body.extend(rectangle(3, 0, 0, 32, 16));
    let mut stream = define(0x21, &body);
    stream.extend(define(0x22, &[0x00; 340]));
    let mut page = Page::new(&stream);
    page.terminal.set_objects(&[macro_object(1, 0x21, 10, 10)]).unwrap();
    page.compose();
    assert!(count(&page.presented, 3) > 0, "the rectangle after the calls is drawn");
    assert!(!page.terminal.compose_work().1, "within the compose work");
}

/// The most objects of [`macro_object`]'s size that [`MAX_OBJECT_STATE_BYTES`] holds.
fn most_objects_that_fit() -> usize {
    let objects: Vec<Object> =
        (1..=u16::try_from(MOST_HELD_OBJECTS).unwrap()).map(|number| macro_object(number, 0x20, 0, 0)).collect();
    most_that_fit(&objects)
}

/// How many of the first of `objects` [`MAX_OBJECT_STATE_BYTES`] holds, found by halving, since
/// what a prefix holds grows with it; `objects` must be more than fit.
fn most_that_fit(objects: &[Object]) -> usize {
    let counts: Vec<usize> = (0..=objects.len()).collect();
    let fitting =
        counts.partition_point(|count| object_state_bytes(objects[..*count].iter()) <= MAX_OBJECT_STATE_BYTES) - 1;
    assert!(fitting < objects.len(), "more objects than fit are given");
    fitting
}

#[test]
fn an_object_of_seventeen_frames_shows_its_seventeenth() {
    // DEC-7745, DEC-8346 item 5: the frames are as many as the two-byte frame number names,
    // 65,536, not 16; the animation state's frame 16 is taken.
    let mut object = macro_object(1, 0x20, 0, 0);
    object.frames = (0x20..0x31).collect();
    assert_eq!(object.frames.len(), 17);
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.set_objects(&[object.clone()]), Ok(()));
    assert!(terminal.set_animation(1, Animation { frame: Some(16), ..Animation::default() }));
    assert_eq!(terminal.animation(1).and_then(|state| state.frame), Some(16));
    // The longest list one record carries is taken; a list longer than a frame number can name
    // is refused as an object, whatever the memory.
    object.frames = vec![0x20; OBJECTS_RECORD_MOST_FRAMES];
    assert_eq!(terminal.set_objects(&[object.clone()]), Ok(()));
    object.frames = vec![0x20; MAX_OBJECT_FRAMES + 1];
    assert_eq!(terminal.set_objects(&[object]), Err(Error::Object(0)));
}

#[test]
fn sixty_five_small_objects_are_accepted() {
    // One past the 64 a count once allowed (DEC-7745): 65 objects of one frame fit the bytes.
    let objects: Vec<Object> = (1..=65).map(|number| macro_object(number, 0x20, 0, 0)).collect();
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.set_objects(&objects), Ok(()));
    assert_eq!(terminal.objects().len(), 65);
    for number in 1..=65 {
        assert!(terminal.set_animation(number, Animation { shown: Some(false), ..Animation::default() }), "{number}");
    }
}

#[test]
fn set_objects_refuses_what_the_record_does_not_allow() {
    // ANIM-11's table and ANIM-16: a set is refused whole.
    let mut terminal = Terminal::new(4);
    let good = macro_object(1, 0x20, 0, 0);
    let refused = |change: &dyn Fn(&mut Object)| {
        let mut object = good.clone();
        change(&mut object);
        Terminal::new(4).set_objects(&[good.clone(), object])
    };
    assert_eq!(refused(&|object| object.number = 0), Err(Error::Object(1)));
    assert_eq!(refused(&|_| {}), Err(Error::Object(1)), "a repeated number");
    let other = |change: &dyn Fn(&mut Object)| {
        refused(&|object| {
            object.number = 2;
            change(object);
        })
    };
    assert_eq!(other(&|_| {}), Ok(()));
    assert_eq!(other(&|object| object.layer = 0), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.layer = 4), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.width = 0), Err(Error::Object(1)));
    // RAS-4: 1 to 960 dots across and 1 to 540 lines down, the raster's own size.
    assert_eq!(other(&|object| object.width = RASTER_WIDTH as u16 + 1), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.height = RASTER_HEIGHT as u16 + 1), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.width = RASTER_WIDTH as u16), Ok(()));
    assert_eq!(other(&|object| object.height = RASTER_HEIGHT as u16), Ok(()));
    assert_eq!(other(&|object| object.frames.clear()), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.frames = vec![0x20; MAX_OBJECT_FRAMES + 1]), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.frames = vec![0x1F]), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.cover = 1), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.hover = 0x80), Err(Error::Object(1)));
    assert_eq!(other(&|object| object.kind = ObjectKind::Region), Err(Error::Object(1)), "a region has no frames");
    // DEC-7745: objects are bounded by the bytes they hold, MAX_OBJECT_STATE_BYTES, not by a
    // count; a set past it is refused whole, and a refused set changes nothing.
    let fitting = most_objects_that_fit();
    let many: Vec<Object> = (1..=fitting as u16 + 1).map(|number| macro_object(number, 0x20, 0, 0)).collect();
    assert_eq!(terminal.set_objects(&many), Err(Error::ObjectsTooLarge));
    assert_eq!(terminal.set_objects(&many[..fitting]), Ok(()));
    assert_eq!(terminal.set_objects(&many), Err(Error::ObjectsTooLarge));
    assert_eq!(terminal.objects().len(), fitting, "a refused set changes nothing");
}

#[test]
fn replacing_the_objects_forgets_their_animation_state() {
    // ANIM-6: a NAPLPS_OBJECTS record forgets the state of what it replaces.
    let mut page = Page::new(&small_macro());
    let objects = [macro_object(1, 0x20, 100, 50)];
    page.terminal.set_objects(&objects).unwrap();
    let moved = Animation { position: Some((300, 200)), ..Animation::default() };
    assert!(page.terminal.set_animation(1, moved));
    assert_eq!(page.terminal.animation(1), Some(moved));
    assert!(!page.terminal.set_animation(7, moved), "a target that does not exist");
    assert!(!page.terminal.set_animation(1, Animation { layer: Some(4), ..moved }));
    assert!(page.terminal.set_animation(1, Animation { frame: Some(255), ..moved }), "every frame the byte holds");
    page.terminal.set_objects(&objects).unwrap();
    assert_eq!(page.terminal.animation(1), None);
    page.compose();
    assert_eq!(extent(&page.presented, 3).unwrap().x, 100);
    assert!(!page.terminal.clear_animation(1));
}

// ----- DEC-8009: the largest record, and lookups by number -----------------------------------

/// The bytes of the largest body of the engine's `NAPLPS_OBJECTS` record: the record frame's
/// largest body, `neoteletext_audio::MAX_FRAMED_BODY` (neoteletext-renderer-teletext,
/// `crates/neoteletext-web/src/records/naplps_objects.rs`, `MAX_BYTES`; TODO-7749 step 9).
/// Stated here from the engine's format, not from the renderer's figures, so that the test
/// checks the renderer against the record.
const RECORD_BODY_BYTES: usize = 8_184;
/// The record's bytes before its first object: page, sub-code, generation and count, two bytes
/// each, then the flags (ANIM-11's table, DEC-8346 item 4).
const RECORD_HEADER_BYTES: usize = 9;
/// An object's bytes in the record before its frames and label (ANIM-11's table: bytes 0 to 24).
const RECORD_OBJECT_BYTES: usize = 25;
/// The objects of the record that holds the most (DEC-8346 item 4): each object costs the
/// renderer more than the 25 bytes it takes in the record, and each frame list or label more
/// than its byte, so the most is held by as many objects as leave room for a one-byte
/// allocation in every byte left: 303 objects take 7,575 bytes, and the 600 left are 297
/// objects' one-frame list and one-byte label and 6 objects' one frame. One object more leaves
/// 575 bytes for 304 objects, 25 allocations fewer, each costing more than an object.
const RECORD_MOST_HELD_OBJECTS: u16 = 303;
/// Of them, those with a one-byte label as well as their frame.
const RECORD_LABELLED_OBJECTS: u16 = 297;

/// The objects of the `NAPLPS_OBJECTS` record whose objects hold the most, the unlabelled ones
/// first: every frame list and every label an allocation of its own, and every byte of the
/// body carried.
fn largest_record() -> Vec<Object> {
    let unlabelled = RECORD_MOST_HELD_OBJECTS - RECORD_LABELLED_OBJECTS;
    let objects: Vec<Object> = (1..=RECORD_MOST_HELD_OBJECTS)
        .map(|number| Object {
            label: if number > unlabelled { "l".into() } else { String::new() },
            ..macro_object(number, 0x20, 0, 0)
        })
        .collect();
    let used: usize = objects.iter().map(|object| RECORD_OBJECT_BYTES + object.frames.len() + object.label.len()).sum();
    assert_eq!(RECORD_BODY_BYTES - RECORD_HEADER_BYTES, used, "every byte of the body is carried");
    objects
}

#[test]
fn the_object_bytes_admit_the_largest_record() {
    // DEC-8009, REQ-6531: OBJECTS_RECORD_STATE_BYTES is what the largest NAPLPS_OBJECTS record
    // makes the renderer hold, states and looks included, and MAX_OBJECT_STATE_BYTES admits it.
    let largest = largest_record();
    // The largest where an object has its 64-bit size; on a 32-bit target it is within the bound.
    if cfg!(target_pointer_width = "64") {
        assert_eq!(object_state_bytes(largest.iter()), OBJECTS_RECORD_STATE_BYTES);
    } else {
        assert!(object_state_bytes(largest.iter()) <= OBJECTS_RECORD_STATE_BYTES);
    }
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.set_objects(&largest), Ok(()));
    for number in 1..=RECORD_MOST_HELD_OBJECTS {
        assert!(terminal.set_animation(number, Animation { position: Some((1, 1)), ..Animation::default() }));
        assert!(terminal.set_pointer_look(number, Look::Hover));
    }
    assert_eq!(terminal.objects().len(), usize::from(RECORD_MOST_HELD_OBJECTS));
}

#[test]
fn a_scripts_page_holds_many_thousands_of_objects_and_refuses_one_byte_more() {
    // DEC-8338: a page's objects are bounded by the bytes they hold, sized by what thousands of
    // objects cost a composing, not by the 255 a NAPLPS_OBJECTS record carries. The bound holds
    // MOST_HELD_OBJECTS regions of no frame and no label, each with a state and a look.
    let most = u16::try_from(MOST_HELD_OBJECTS).unwrap();
    let regions = bare_regions(most);
    assert_eq!(object_state_bytes(regions.iter()), MAX_OBJECT_STATE_BYTES);
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.set_objects(&regions), Ok(()));
    for number in [1, most / 2, most] {
        assert!(terminal.set_animation(number, Animation { position: Some((1, 1)), ..Animation::default() }));
        assert!(terminal.set_pointer_look(number, Look::Hover));
    }
    assert_eq!(terminal.objects().len(), MOST_HELD_OBJECTS);
    // Sprites of one frame, 13 times the largest record's objects, are taken.
    let sprites: Vec<Object> = (1..=most).map(|number| macro_object(number, 0x20, 0, 0)).collect();
    let fitting = most_that_fit(&sprites);
    assert!(fitting > 13 * usize::from(RECORD_MOST_HELD_OBJECTS), "{fitting}");
    assert_eq!(Terminal::new(4).set_objects(&sprites[..fitting]), Ok(()));
    // One more byte of label on the last region: one more byte of state, refused, and a
    // refused object changes nothing.
    let mut longer = regions.last().unwrap().clone();
    longer.label.push('l');
    let mut more = regions.clone();
    *more.last_mut().unwrap() = longer.clone();
    assert!(object_state_bytes(more.iter()) > MAX_OBJECT_STATE_BYTES);
    assert_eq!(Terminal::new(4).set_objects(&more), Err(Error::ObjectsTooLarge));
    assert_eq!(terminal.replace_object(longer), Err(Error::ObjectsTooLarge));
    assert_eq!(terminal.objects(), &regions[..], "a refused object changes nothing");
    let mut one_more = regions;
    one_more.push(region(most + 1, 0, 0, 16, 16, 1));
    assert_eq!(Terminal::new(4).set_objects(&one_more), Err(Error::ObjectsTooLarge));
}

/// Regions of no frame and no label, numbered 1 to `count`: the objects of fewest bytes.
fn bare_regions(count: u16) -> Vec<Object> {
    (1..=count).map(|number| region(number, 0, 0, 16, 16, 1)).collect()
}

/// The least time, of [`LOOKUP_RUNS`] runs, that [`LOOKUP_OPERATIONS`] operations on objects
/// found by number take among `count` objects that each hold an animation state and a pointer
/// look: each operation sets one object's state and reads its state and bounds back.
fn time_lookups(count: u16) -> std::time::Duration {
    let mut terminal = Terminal::new(4);
    assert_eq!(terminal.set_objects(&bare_regions(count)), Ok(()));
    for number in 1..=count {
        assert!(terminal.set_animation(number, Animation { position: Some((1, 1)), ..Animation::default() }));
        assert!(terminal.set_pointer_look(number, Look::Hover));
    }
    (0..LOOKUP_RUNS)
        .map(|_| {
            let start = std::time::Instant::now();
            for operation in 0..LOOKUP_OPERATIONS {
                // A stride prime to every count spreads the numbers over the whole set.
                let number = (operation * LOOKUP_STRIDE % usize::from(count)) as u16 + 1;
                let position = Some(((operation % 100) as i16, 1));
                assert!(terminal.set_animation(number, Animation { position, ..Animation::default() }));
                std::hint::black_box(terminal.animation(number));
                std::hint::black_box(terminal.bounds(number));
            }
            start.elapsed()
        })
        .min()
        .unwrap()
}

/// Operations a run of [`time_lookups`] makes.
const LOOKUP_OPERATIONS: usize = 4_096;
/// Runs of [`time_lookups`], of which the quickest is taken, so that another process taking the
/// processor does not decide the comparison.
const LOOKUP_RUNS: usize = 7;
/// The step between the object numbers [`time_lookups`] takes: a prime that divides neither count.
const LOOKUP_STRIDE: usize = 7_919;
/// The fewest objects [`time_lookups`] is timed on.
const FEW_OBJECTS: u16 = 16;
/// How much longer an operation may take among the most objects than among
/// [`FEW_OBJECTS`]: a lookup by number may grow no faster than a binary search's halvings,
/// 4 among 16 and 14 among the 16,384 the objects' bytes hold since DEC-8338, 3.5 times, and the
/// rest of an operation does not grow at all; a walk through every object would grow about a
/// thousand times. It was 2 while the bytes held about 350 (under 9 halvings); measured on 16
/// December 2026 on foundintelquiet4060, a debug build: 2.7 times among 16,384.
const MOST_LOOKUP_GROWTH: u32 = 4;

#[test]
fn an_operation_on_an_object_costs_the_same_however_many_objects_there_are() {
    // DEC-8009: the renderer finds an object, its animation state and its pointer look by its
    // number without going through the others.
    let most = u16::try_from(MOST_HELD_OBJECTS).unwrap();
    let few = time_lookups(FEW_OBJECTS);
    let many = time_lookups(most);
    println!("{LOOKUP_OPERATIONS} operations: {few:?} among {FEW_OBJECTS} objects, {many:?} among {most}");
    assert!(many <= few * MOST_LOOKUP_GROWTH, "{many:?} among {most} objects against {few:?} among {FEW_OBJECTS}");
}

// ----- ANIM-12: layers and order -------------------------------------------------------------

#[test]
fn objects_are_drawn_by_layer_then_order_then_number() {
    // ANIM-12. Two objects in the same place: the later drawn is seen.
    let mut stream = small_macro();
    stream.extend(define(0x21, &rectangle(6, 0, 0, 32, 16)));
    let mut page = Page::new(&stream);
    let (mut low, mut high) = (macro_object(1, 0x20, 100, 100), macro_object(2, 0x21, 100, 100));
    low.layer = 2;
    high.layer = 2;
    page.terminal.set_objects(&[high.clone(), low.clone()]).unwrap();
    page.compose();
    assert_eq!(count(&page.presented, 3), 0, "equal layer and order: the higher number is drawn last");
    assert!(page.terminal.set_animation(1, Animation { order: Some(1), ..Animation::default() }));
    page.compose();
    assert_eq!(count(&page.presented, 6), 0, "the higher order is drawn last");
    assert!(page.terminal.set_animation(2, Animation { layer: Some(3), ..Animation::default() }));
    page.compose();
    assert_eq!(count(&page.presented, 3), 0, "the higher layer is drawn last, whatever the order");
    assert_eq!(page.terminal.objects_at(110, 190), vec![1, 2], "picking gives each object, in drawing order");
    assert!(same(&page.whole(), &page.presented));
}

#[test]
fn a_moving_object_does_not_draw_the_stream_again() {
    // ANIM-12: the damaged rectangle is filled by copying the background's pixels.
    let mut page = Page::new(&[small_macro(), rectangle(5, 0, 0, 255, 199)].concat());
    let background = page.background.clone();
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    let _ = page.terminal.take_damage();
    assert!(page.terminal.set_animation(1, Animation { position: Some((120, 60)), ..Animation::default() }));
    let pending = page.terminal.pending(&page.presented).unwrap();
    assert_eq!(pending, Rect { x: 100, y: 50 - TOP, width: 148, height: 106 }, "what it left and what it reaches");
    let changed = page.compose().unwrap();
    assert_eq!(page.terminal.take_damage(), Some(changed));
    assert!(pending.intersection(&changed) == Some(changed), "only pixels inside the pending rectangle changed");
    assert!(same(&page.background, &background));
    assert_eq!(page.terminal.pending(&page.presented), None);
    assert!(same(&page.whole(), &page.presented));
}

// ----- ANIM-13: bounds -----------------------------------------------------------------------

#[test]
fn bounds_are_the_objects_rectangle_cut_to_the_raster() {
    // ANIM-13, RAS-4: cut to the raster of 960 by 540.
    let mut page = Page::new(&small_macro());
    page.terminal.set_objects(&[macro_object(1, 0x20, -28, 460)]).unwrap();
    assert_eq!(page.terminal.bounds(1), Some(Rect { x: 0, y: 460, width: 100, height: 80 }));
    assert_eq!(page.terminal.objects_at(10, 539), vec![1], "the raster's last line picks an object reaching it");
    page.compose();
    let drawn = extent(&page.presented, 3).unwrap();
    assert_eq!(drawn.bottom(), HEIGHT, "drawn to the canvas's last row and no further");
    assert_eq!(page.terminal.bounds(9), None, "no such object");
    assert!(page.terminal.set_animation(1, Animation { position: Some((0, 540)), ..Animation::default() }));
    assert_eq!(page.terminal.bounds(1), None, "wholly below the raster");
    assert!(page.terminal.set_animation(1, Animation { position: Some((960, 0)), ..Animation::default() }));
    assert_eq!(page.terminal.bounds(1), None, "wholly outside the raster");
    assert!(page.terminal.set_animation(1, Animation { position: Some((i16::MIN, i16::MAX)), ..Animation::default() }));
    assert_eq!(page.terminal.bounds(1), None);
    page.compose();
    assert_eq!(count(&page.presented, 3), 0);
}

// ----- ANIM-14 and ANIM-6: frames and looks --------------------------------------------------

#[test]
fn the_frame_in_force_is_drawn_and_a_frame_beyond_the_last_shows_the_last() {
    // ANIM-14.
    let mut stream = Vec::new();
    for (code, entry) in [(0x20u8, 3u8), (0x21, 4), (0x22, 5), (0x23, 6)] {
        stream.extend(define(code, &rectangle(entry, 0, 0, 32, 16)));
    }
    let mut page = Page::new(&stream);
    let mut object = macro_object(1, 0x20, 100, 50);
    object.frames = vec![0x20, 0x21, 0x22, 0x23];
    page.terminal.set_objects(&[object]).unwrap();
    page.compose();
    assert!(count(&page.presented, 3) > 0, "frame 0 without animation state");
    for (frame, entry) in [(1u16, 4u8), (2, 5), (3, 6), (15, 6), (0, 3)] {
        assert!(page.terminal.set_animation(1, Animation { frame: Some(frame), ..Animation::default() }));
        page.compose();
        let lit: Vec<u8> = (3..=6).filter(|&entry| count(&page.presented, entry) > 0).collect();
        assert_eq!(lit, vec![entry], "frame {frame}");
    }
}

#[test]
fn a_forced_look_is_drawn_before_the_pointers_look_and_the_frame() {
    // ANIM-6: the forced look; without one the pointer decides the look.
    let mut stream = Vec::new();
    for (code, entry) in [(0x20u8, 3u8), (0x21, 4), (0x22, 5), (0x23, 6)] {
        stream.extend(define(code, &rectangle(entry, 0, 0, 32, 16)));
    }
    let mut page = Page::new(&stream);
    let mut object = macro_object(1, 0x20, 100, 50);
    object.hover = 0x21;
    object.pressed = 0x22;
    page.terminal.set_objects(&[object]).unwrap();
    let shows = |page: &mut Page| {
        page.compose();
        (3..=6u8).filter(|&entry| count(&page.presented, entry) > 0).collect::<Vec<u8>>()
    };
    assert_eq!(shows(&mut page), vec![3]);
    assert!(page.terminal.set_pointer_look(1, Look::Hover));
    assert_eq!(shows(&mut page), vec![4]);
    assert!(page.terminal.set_animation(1, Animation { look: Look::Pressed, ..Animation::default() }));
    assert_eq!(shows(&mut page), vec![5], "the forced look, whatever the pointer does");
    assert!(page.terminal.set_animation(1, Animation { look: Look::Alternative, ..Animation::default() }));
    assert_eq!(shows(&mut page), vec![3], "a look the object does not have leaves the frame");
    assert!(page.terminal.clear_animation(1));
    assert_eq!(shows(&mut page), vec![4], "the pointer's look again");
    assert!(page.terminal.set_pointer_look(1, Look::Normal));
    assert_eq!(shows(&mut page), vec![3]);
    assert!(!page.terminal.set_pointer_look(5, Look::Hover));
}

#[test]
fn redefining_a_macro_repaints_the_objects_that_draw_it() {
    // ANIM-11: an object's macro is executed "as the stream last defined it".
    let mut page = Page::new(&small_macro());
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    page.feed(&define(0x20, &rectangle(6, 0, 0, 32, 16)));
    page.compose();
    assert_eq!((count(&page.presented, 3) > 0, count(&page.presented, 6) > 0), (false, true));
    assert!(same(&page.whole(), &page.presented));
}

#[test]
fn replacing_an_object_by_one_of_another_origin_repaints_it() {
    // ANIM-11, ANIM-4: an object's drawing is moved by its place less its origin, so an object
    // replaced by one that differs only in its origin draws elsewhere in the same rectangle,
    // and the picture composed by damage is still the picture composed whole.
    let mut page = Page::new(&small_macro());
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    let mut replaced = page.terminal.object(1).unwrap().clone();
    replaced.origin_x += 20;
    page.terminal.replace_object(replaced).unwrap();
    page.compose();
    assert!(same(&page.whole(), &page.presented), "the object still shows the drawing of its old origin");
}

#[test]
fn redefining_the_colour_map_repaints_objects_drawn_in_direct_colour() {
    // ANIM-11, ANIM-4 (TODO-8184): an object's macro in colour mode 0 draws with the entry whose
    // colour is nearest, so it depends on the colour map; when the stream redefines an entry, the
    // picture composed by damage is still the picture composed whole.
    // SELECT COLOR with no operand (colour mode 0), SET COLOR white, then a filled rectangle.
    let mut body = vec![SO, SELECT_COLOUR, SET_COLOUR, 0x7F, POINT_SET];
    body.extend(pair(0, 0));
    body.push(RECT_FILLED);
    body.extend(pair(32, 16));
    let mut page = Page::new(&define(0x20, &body));
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    // The stream makes entry 7 black and entry 3 white, so that white is nearest entry 3.
    let mut stream = vec![SO];
    stream.extend(select(7));
    stream.extend([SET_COLOUR, 0x40]);
    stream.extend(select(3));
    stream.extend([SET_COLOUR, 0x7F]);
    page.feed(&stream);
    page.compose();
    assert!(same(&page.whole(), &page.presented), "the object still shows the colour map it was drawn with");
}

#[test]
fn redefining_the_colour_map_repaints_nothing_when_no_object_draws_in_direct_colour() {
    // ANIM-4, ANIM-11 (TODO-8184): an object's macro that selects colour-map entries draws the
    // same addresses whatever their colours, so a change to the colour map, which presentation
    // shows by itself, repaints no object. The Reef Minute page lights its reef by its colour
    // map at every composing; repainting every object each time cost it 43 % more.
    let mut page = Page::new(&small_macro());
    page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
    page.compose();
    let _ = page.terminal.take_damage();
    let mut stream = vec![SO];
    stream.extend(select(3));
    stream.extend([SET_COLOUR, 0x40]);
    page.feed(&stream);
    assert_eq!(page.terminal.pending(&page.presented), None, "nothing is to be repainted");
    assert_eq!(page.compose(), None, "composing repaints nothing");
    assert!(same(&page.whole(), &page.presented));
}

// ----- ANIM-4 and DEC-8196: the object cache ---------------------------------------------------

/// SET COLOR (section 5.3.2.6), in colour mode 0 the colour itself.
const SET_COLOUR: u8 = 0x3C;

/// A macro `code` drawing in colour mode 0 (SELECT COLOR with no operand), so that what it
/// draws depends on the colour map (ANIM-11): the whole screen white, `fills` times over, then
/// a rectangle of red at (`x`, 40) of the unit screen, 60 by 40 256ths, so that the picture
/// differs where the drawing is moved.
fn direct_colour_macro(code: u8, fills: usize, x: u8) -> Vec<u8> {
    let mut body = vec![SO, SELECT_COLOUR];
    for _ in 0..fills {
        body.extend([SET_COLOUR, 0x7F, POINT_SET]);
        body.extend(pair(0, 0));
        body.push(RECT_FILLED);
        body.extend(pair(255, 255));
    }
    body.extend([SET_COLOUR, 0x70, POINT_SET]);
    body.extend(pair(x, 40));
    body.push(RECT_FILLED);
    body.extend(pair(60, 40));
    define(code, &body)
}

/// The fills of the cached object's macro: enough that drawing it costs several times what
/// copying it does.
const CACHED_FILLS: usize = 8;

/// A page whose object 1, of the whole raster on layer 2, draws macro 2/0 (eight whole-screen
/// fills and a rectangle, in direct colour), and whose object 2, a hidden region of 40 by 30
/// dots on layer 3, covers it at (300, 200); composed once, so that object 1 was drawn whole.
fn cached_page() -> Page {
    let mut stream = direct_colour_macro(0x20, CACHED_FILLS, 40);
    stream.extend(direct_colour_macro(0x21, CACHED_FILLS, 120));
    let mut page = Page::new(&stream);
    let raster = Rect { x: 0, y: 0, width: RASTER_WIDTH, height: RASTER_HEIGHT };
    let object = object_at(1, 0x20, raster, (0, 0));
    let mut cover = region(2, 300, 200, 40, 30, 9);
    cover.shown = false;
    cover.layer = 3;
    page.terminal.set_objects(&[object, cover]).unwrap();
    page.compose();
    let _ = page.terminal.take_damage();
    page
}

/// Moves the hidden region of [`cached_page`] to (`x`, `y`) and composes, returning the work.
fn move_cover(page: &mut Page, x: i16, y: i16) -> u64 {
    assert!(page.terminal.set_animation(2, Animation { position: Some((x, y)), ..Animation::default() }));
    page.compose();
    let _ = page.terminal.take_damage();
    page.terminal.compose_work().0
}

#[test]
fn an_unchanged_object_under_anothers_damage_is_copied_at_a_unit_a_pixel() {
    // DEC-8196 items 2 and 4, ANIM-4: the cover moves off 40 by 30 dots of object 1 and onto as
    // many again. Object 1, unchanged, is copied from what it drew, a unit for each pixel of the
    // two rectangles, and the cover fills its new one: three times its area, where drawing
    // object 1's macro again cost eight fills of each rectangle and more.
    let mut page = cached_page();
    let cover = 40 * 30;
    assert_eq!(move_cover(&mut page, 360, 240), 3 * cover, "object 1 was copied, not drawn by its macro again");
    assert!(same(&page.whole(), &page.presented), "the copy shows what drawing the macro shows");
}

#[test]
fn an_object_the_cache_dropped_is_drawn_into_every_damage_area_it_reaches() {
    // DEC-8196 item 1, ANIM-4: object 3, 30 by 30 dots on layer 3, moves and is recorded; with
    // object 1's whole raster already held, the cache is past its bound and drops object 1, the
    // least recently used. Two covers far apart, the hidden regions 2 and 4, are then shown, so
    // that object 1 shows through two damage areas apart: its macro draws again into each, and
    // the picture is what composing whole shows.
    let mut page = cached_page();
    let mut small = object_at(3, 0x21, Rect { x: 100, y: 100, width: 30, height: 30 }, (0, 0));
    small.layer = 3;
    let mut second = page.terminal.object(2).unwrap().clone();
    (second.number, second.x, second.y) = (4, 700, 400);
    let objects = [page.terminal.object(1).unwrap().clone(), page.terminal.object(2).unwrap().clone(), small, second];
    page.terminal.set_objects(&objects).unwrap();
    page.compose();
    let _ = page.terminal.take_damage();
    assert!(page.terminal.set_animation(3, Animation { position: Some((140, 100)), ..Animation::default() }));
    page.compose();
    let _ = page.terminal.take_damage();
    for cover in [2, 4] {
        assert!(page.terminal.set_animation(cover, Animation { shown: Some(true), ..Animation::default() }));
    }
    page.compose();
    let (work, _) = page.terminal.compose_work();
    let cover = 40 * 30;
    assert!(work > 2 * cover, "object 1 was drawn by its macro, not copied: {work} units");
    assert!(same(&page.whole(), &page.presented), "both damage areas show object 1 as composing whole does");
}

#[test]
fn the_object_cache_is_forgotten_whenever_what_an_object_draws_may_change() {
    // DEC-8196: after each change, the picture composed by damage, partly copied from the
    // cache, is the picture composed whole by drawing every macro again (ANIM-4). Each change
    // follows a composing that drew object 1 whole, so that its drawing is cached.
    let mut page = cached_page();
    let step = |page: &mut Page, what: &str, change: &dyn Fn(&mut Page)| {
        change(page);
        page.compose();
        let _ = page.terminal.take_damage();
        let _ = move_cover(page, 300, 200);
        let _ = move_cover(page, 360, 240);
        assert!(same(&page.whole(), &page.presented), "after {what}, the picture is what composing whole shows");
        // Composing whole forgets the cache; this composing draws object 1 whole again.
        page.compose();
        let _ = page.terminal.take_damage();
        let mut entries: Vec<u8> = page.presented.pixels().iter().copied().filter(|entry| *entry != 9).collect();
        entries.sort_unstable();
        entries.dedup();
        assert!(entries.len() > 1, "after {what}, the macro's figure shows beside its fills: {entries:?}");
    };
    step(&mut page, "damage from another object", &|_| {});
    step(&mut page, "a change to the colour map", &|page| {
        // Entry 7, white, made black, and entry 3 made white: the white is drawn with entry 3.
        let mut stream = vec![SO];
        stream.extend(select(7));
        stream.extend([SET_COLOUR, 0x40]);
        stream.extend(select(3));
        stream.extend([SET_COLOUR, 0x7F]);
        page.feed(&stream);
    });
    step(&mut page, "the object's frame changing", &|page| {
        let frame = Animation { frame: Some(0), ..Animation::default() };
        assert!(page.terminal.set_animation(1, frame));
    });
    step(&mut page, "the object replaced", &|page| {
        let mut replaced = page.terminal.object(1).unwrap().clone();
        replaced.frames = vec![0x21];
        page.terminal.replace_object(replaced).unwrap();
    });
    // The replaced object has no animation state, so its rectangle is its own: only the
    // drawing's move changes.
    step(&mut page, "the object's origin changed, its rectangle the same", &|page| {
        let mut replaced = page.terminal.object(1).unwrap().clone();
        (replaced.origin_x, replaced.origin_y) = (24, -16);
        page.terminal.replace_object(replaced).unwrap();
    });
    step(&mut page, "the object moved", &|page| {
        let moved = Animation { position: Some((-30, 12)), ..Animation::default() };
        assert!(page.terminal.set_animation(1, moved));
    });
    step(&mut page, "its macro redefined", &|page| page.feed(&direct_colour_macro(0x21, 1, 200)));
}

#[test]
fn the_object_cache_holds_no_more_than_its_bound() {
    // DEC-8196 item 1: 255 objects of 60 by 60 dots, 918,000 pixels between them, more than the
    // cache's 518,400, a quarter of them moving at each composing, so that entries are made,
    // copied and dropped. The memory the terminal holds grows by at most the cache's bound, and
    // the picture is what composing whole shows.
    let mut page = Page::new(&define(0x20, &rectangle(5, 0, 0, 255, 255)));
    let objects: Vec<Object> = (1..=255u16)
        .map(|number| {
            let rect =
                Rect { x: u32::from(number % 15) * 60, y: u32::from(number / 15 % 8) * 60, width: 60, height: 60 };
            object_at(number, 0x20, rect, (0, 0))
        })
        .collect();
    page.terminal.set_objects(&objects).unwrap();
    let before = page.terminal.held_bytes();
    let mut most = 0;
    for step in 0..8u16 {
        for number in (1..=255u16).filter(|number| number % 4 == step % 4) {
            let across = i16::try_from(number % 15 * 60 + step).unwrap();
            let position = (across, i16::try_from(number / 15 % 8 * 60).unwrap());
            let moved = Animation { position: Some(position), ..Animation::default() };
            assert!(page.terminal.set_animation(number, moved));
        }
        page.compose();
        let _ = page.terminal.take_damage();
        most = most.max(page.terminal.held_bytes() - before);
    }
    println!("the cache held at most {most} bytes; its bound is {MAX_OBJECT_CACHE_BYTES}");
    assert!(most <= MAX_OBJECT_CACHE_BYTES, "{most} bytes over the bound {MAX_OBJECT_CACHE_BYTES}");
    assert!(most >= OBJECT_CACHE_PIXELS, "{most} bytes: the cache was filled to its bound");
    assert!(same(&page.whole(), &page.presented));
}

// ----- ANIM-4 for objects: the damage property -----------------------------------------------

#[test]
fn composing_by_damage_equals_composing_whole_for_random_changes() {
    // ANIM-4: for random sequences of changes, the damaged rendering equals the whole
    // rendering, and no pixel outside the reported rectangle differs.
    let mut state = 0x0B1E_C75Du64;
    let mut next = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let mut stream = Vec::new();
    for (code, entry) in [(0x20u8, 3u8), (0x21, 4), (0x22, 5), (0x23, 6)] {
        stream.extend(define(code, &rectangle(entry, 0, 0, 24 + 8 * (code - 0x20), 20)));
    }
    stream.extend(rectangle(1, 10, 10, 200, 150));
    let mut page = Page::new(&stream);
    let mut objects = Vec::new();
    for number in 1..=6u16 {
        let mut object = macro_object(number, 0x20 + (number % 4) as u8, (number * 80) as i16, (number * 50) as i16);
        object.frames = vec![0x20, 0x21, 0x22, 0x23];
        object.hover = 0x23;
        object.layer = 1 + (number % 3) as u8;
        objects.push(object);
    }
    objects.push(region(7, 200, 100, 150, 120, 9));
    objects.push(region(8, 250, 150, 150, 120, 10));
    page.terminal.set_objects(&objects).unwrap();
    page.compose();
    let _ = page.terminal.take_damage();
    for step in 0..120 {
        let before = page.presented.clone();
        for _ in 0..=next(3) {
            let number = 1 + next(8) as u16;
            match next(8) {
                0 => {
                    let _ = page.terminal.clear_animation(number);
                }
                1 => {
                    let look = Look::from_code(next(4) as u8).unwrap();
                    let _ = page.terminal.set_pointer_look(number, look);
                }
                2 => page.feed(&rectangle(next(16) as u8, next(200) as u8, next(150) as u8, 30, 30)),
                3 => page.feed(&define(0x20 + next(4) as u8, &rectangle(next(16) as u8, 0, 0, 30, 24))),
                _ => {
                    let animation = Animation {
                        shown: (next(3) == 0).then(|| next(2) == 0),
                        position: (next(2) == 0).then(|| (next(540) as i16 - 40, next(560) as i16 - 30)),
                        layer: (next(3) == 0).then(|| next(4) as u8),
                        order: (next(3) == 0).then(|| next(5) as i8 - 2),
                        frame: (next(2) == 0).then(|| next(6) as u16),
                        look: Look::from_code(next(4) as u8).unwrap(),
                    };
                    assert!(page.terminal.set_animation(number, animation));
                }
            }
        }
        let pending = page.terminal.pending(&page.presented);
        let changed = page.compose();
        let damage = page.terminal.take_damage();
        assert_eq!(damage, changed, "step {step}");
        for (x, y) in differing(&before, &page.presented, WIDTH, HEIGHT) {
            assert!(damage.is_some_and(|rect| rect.contains(x, y)), "step {step}: ({x}, {y}) outside {damage:?}");
            assert!(pending.is_some_and(|rect| rect.contains(x, y)), "step {step}: ({x}, {y}) outside {pending:?}");
        }
        if step % 10 == 9 {
            assert!(same(&page.whole(), &page.presented), "step {step}: damage and whole composition differ");
            let _ = page.compose();
            let _ = page.terminal.take_damage();
        }
    }
}

#[test]
fn compose_refuses_canvases_of_different_sizes() {
    let mut terminal = Terminal::new(4);
    let background = Canvas::new(WIDTH, HEIGHT, view_for(WIDTH, HEIGHT)).unwrap();
    let mut presented = Canvas::new(320, 240, view_for(320, 240)).unwrap();
    assert_eq!(terminal.compose(&background, &mut presented), Err(Error::CanvasSize));
}

// ----- ANIM-11 and RAS-3 on every canvas (DEC-7716 items 1 and 3) -------------------------------

/// The canvases an object is checked on: the receiver's 960 by 540, `naplps-render --double`'s
/// 1,920 by 1,080, and PP3's 640 by 480 in PP3's view, which shows the raster scaled below 210
/// lines' height of the unit screen above it (RAS-3, DEC-7716 item 3).
const CANVASES: [(u32, u32); 3] = [(WIDTH, HEIGHT), (2 * WIDTH, 2 * HEIGHT), (640, 480)];

/// Every pixel of `canvas` equal to `entry`.
fn pixels_of(canvas: &Canvas, entry: u8) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    for y in 0..canvas.height() {
        for x in 0..canvas.width() {
            if canvas.pixel(x, y) == Some(entry) {
                found.push((x, y));
            }
        }
    }
    found
}

/// Every pixel of `rect`.
fn pixels_in(rect: Rect) -> Vec<(u32, u32)> {
    (rect.y..rect.bottom()).flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y))).collect()
}

/// A macro object of macro `code` whose rectangle is `rect` of raster dots, its drawing moved
/// there from the raster dot `origin`.
fn object_at(number: u16, code: u8, rect: Rect, origin: (i16, i16)) -> Object {
    let mut object = macro_object(number, code, rect.x as i16, rect.y as i16);
    object.width = rect.width as u16;
    object.height = rect.height as u16;
    (object.origin_x, object.origin_y) = origin;
    object
}

/// The text cells of row `row`, columns `column` onwards for `columns`, in raster dots: 12
/// dots by 20 lines a cell (DEC-7716 item 4).
fn cells(row: u32, column: u32, columns: u32) -> Rect {
    Rect { x: CELL_WIDTH * column, y: CELL_HEIGHT * row, width: CELL_WIDTH * columns, height: CELL_HEIGHT }
}

/// `rect` of raster dots on the receiver's canvas, which is the raster: cut to it (RAS-3).
fn on_receiver(rect: Rect) -> Option<Rect> {
    Rect::cut(
        i64::from(rect.x),
        i64::from(rect.y) - i64::from(TOP),
        i64::from(rect.right()),
        i64::from(rect.bottom()) - i64::from(TOP),
        WIDTH,
        HEIGHT,
    )
}

#[test]
fn an_object_is_clipped_to_its_rectangle_on_every_canvas() {
    // ANIM-11, RAS-3: a macro drawing far more than its object is cut to the object's rectangle
    // of dots as it lies on the canvas. The rectangle is the cells of row 7, columns 12 to 15:
    // on the receiver's canvas exactly those dots; on twice it, each dot its 2 by 2 pixels
    // (RAS-3); on 640 by 480 in PP3's view, scaled by 2/3 across and 480/750 down below the
    // view's 210 lines above the raster (DEC-7716 item 3).
    let dots = cells(7, 12, 4);
    let expected = [
        Rect { x: 144, y: 140, width: 48, height: 20 },
        Rect { x: 288, y: 280, width: 96, height: 40 },
        Rect { x: 96, y: 224, width: 32, height: 13 },
    ];
    for ((width, height), expected) in CANVASES.into_iter().zip(expected) {
        assert_eq!(dots.on_canvas(width, height, view_for(width, height)), Some(expected), "{width} by {height}");
        let mut page = Page::sized(&define(0x20, &rectangle(3, 0, 0, 255, 199)), width, height);
        page.terminal.set_objects(&[object_at(1, 0x20, dots, (144, 140))]).unwrap();
        page.compose();
        assert_eq!(page.terminal.bounds(1), Some(dots), "bounds stay in raster dots (ANIM-13)");
        assert_eq!(pixels_of(&page.presented, 3), pixels_in(expected), "{width} by {height}: exactly its cells");
    }
}

#[test]
fn an_object_at_two_positions_is_moved_by_the_same_dots_and_twice_on_the_double_canvas() {
    // RAS-4's verification: the same pixels moved by the same dots on 960 by 540, by twice that
    // on 1,920 by 1,080.
    for (scale, (width, height)) in [(1, CANVASES[0]), (2, CANVASES[1])] {
        let mut page = Page::sized(&small_macro(), width, height);
        page.terminal.set_objects(&[macro_object(1, 0x20, 100, 50)]).unwrap();
        page.compose();
        let first = pixels_of(&page.presented, 3);
        assert!(page.terminal.set_animation(1, Animation { position: Some((137, 211)), ..Animation::default() }));
        page.compose();
        let moved: Vec<(u32, u32)> = first.iter().map(|&(x, y)| (x + 37 * scale, y + 161 * scale)).collect();
        assert_eq!(pixels_of(&page.presented, 3), moved, "{width} by {height}");
    }
}

#[test]
fn a_hidden_region_of_the_whole_raster_covers_the_whole_canvas() {
    // RAS-4's verification: a region of (0, 0, 960, 540) hidden covers every pixel of the
    // receiver's canvas, and of every whole multiple of it, its last column and line included
    // (TODO-6873); shown, its bounds are the whole raster and dot (0, 0) picks it. A hidden
    // object has no bounds (ANIM-13), so the bounds are read shown.
    let mut whole = region(1, 0, 0, RASTER_WIDTH as u16, RASTER_HEIGHT as u16, 9);
    whole.shown = false;
    for scale in 2..=3 {
        let mut page = Page::sized(&[], scale * WIDTH, scale * HEIGHT);
        page.terminal.set_objects(&[whole.clone()]).unwrap();
        page.compose();
        assert_eq!(count(&page.presented, 9), (scale * scale * WIDTH * HEIGHT) as usize, "{scale} times: every pixel");
    }
    let mut page = Page::new(&[]);
    page.terminal.set_objects(&[whole]).unwrap();
    page.compose();
    assert_eq!(count(&page.presented, 9), (WIDTH * HEIGHT) as usize, "every pixel is the cover");
    assert_eq!(page.terminal.bounds(1), None);
    assert!(page.terminal.set_animation(1, Animation { shown: Some(true), ..Animation::default() }));
    assert_eq!(page.terminal.bounds(1), Some(Rect { x: 0, y: 0, width: RASTER_WIDTH, height: RASTER_HEIGHT }));
    assert_eq!(page.terminal.objects_at(0, 0), vec![1]);
    assert_eq!(page.terminal.objects_at(RASTER_WIDTH - 1, RASTER_HEIGHT - 1), vec![1]);
    assert_eq!(page.terminal.objects_at(RASTER_WIDTH, 0), Vec::<u16>::new());
}

#[test]
fn an_object_wholly_below_the_raster_is_never_drawn() {
    // RAS-3, RAS-4: the row of cells after the raster's last, row 27, is on no canvas, and an
    // object there has no bounds, being cut to the raster (DEC-7716 items 1 and 4).
    let row = TEXT_ROWS;
    for (width, height) in CANVASES {
        let below = cells(row, 0, TEXT_COLUMNS);
        assert_eq!(below.on_canvas(width, height, view_for(width, height)), None, "{width} by {height}");
        let mut page = Page::sized(&define(0x20, &rectangle(3, 0, 0, 255, 199)), width, height);
        page.terminal.set_objects(&[object_at(1, 0x20, below, (0, 0))]).unwrap();
        page.compose();
        assert_eq!(count(&page.presented, 3), 0, "{width} by {height}");
        assert_eq!(page.terminal.bounds(1), None, "wholly outside the raster");
    }
}

#[test]
fn an_object_draws_on_every_canvas_whatever_its_macro_draws_inside_its_rectangle() {
    // ANIM-11: a macro that fills its object's rectangle is drawn on the canvas at every pixel
    // whose centre lies in the rectangle, nothing of those cut, and at no other, wherever the
    // object is moved. On a canvas coarser or finer than the raster the fill lights pixels
    // straddling its edge whose centre is outside (a drawing lights every pixel its locus lies
    // under, ANSI X3.110-1983 section 5.3.2.2.6); those are the neighbouring rectangle's and
    // are cut, and are never more than one pixel out (TODO-6826).
    let body = rectangle(3, 64, 40, 31, 23);
    let fill = define(0x20, &body);
    // What the macro draws on the receiver's canvas, in raster dots: its pixels.
    let drawn = extent(&Page::new(&body).background, 3).expect("the macro draws");
    let drawn = Rect { y: drawn.y + TOP, ..drawn };
    let origin = (drawn.x as i16, drawn.y as i16);
    for (width, height) in CANVASES {
        let as_stream = pixels_of(&Page::sized(&body, width, height).background, 3);
        for (x, y) in [
            (drawn.x, drawn.y),
            (0, 1),
            (1, 0),
            (144, 140),
            (17, 301),
            (RASTER_WIDTH - drawn.width, FOOT - drawn.height),
            (5, FOOT - drawn.height / 2),
        ] {
            let rect = Rect { x, y, ..drawn };
            let object_pixels = |rect: Rect| {
                let mut page = Page::sized(&fill, width, height);
                page.terminal.set_objects(&[object_at(1, 0x20, rect, origin)]).unwrap();
                page.compose();
                pixels_of(&page.presented, 3)
            };
            let object = object_pixels(rect);
            let on_canvas = rect.on_canvas(width, height, view_for(width, height)).unwrap();
            let inside = |pixels: &[(u32, u32)]| -> Vec<(u32, u32)> {
                pixels.iter().copied().filter(|&(x, y)| on_canvas.contains(x, y)).collect()
            };
            // The same move with a rectangle reaching to the raster's right and bottom edges.
            let unclipped = object_pixels(Rect { x, y, width: RASTER_WIDTH - x, height: RASTER_HEIGHT - y });
            assert_eq!(object, inside(&unclipped), "{width} by {height} at ({x}, {y}): nothing inside cut");
            // The whole rectangle, every pixel of every dot, on the receiver's canvas and on a
            // whole multiple of it (TODO-6873: twice it, where each dot is drawn as its 2 by 2
            // pixels). On PP3's 640 by 480, which is no multiple and shows the display area
            // scaled, a dot is a pixel and a third, and a fill from the rectangle's first dot
            // starts at that dot's centre, so the pixels of the first dot column and first line
            // before it may be left undrawn, as the stream's own drawing leaves them: those and
            // no others.
            let all = pixels_in(on_canvas);
            assert!(object.iter().all(|pixel| all.contains(pixel)), "{width} by {height} at ({x}, {y}): inside it");
            let undrawn: Vec<(u32, u32)> = all.iter().copied().filter(|pixel| !object.contains(pixel)).collect();
            if (width, height) == (WIDTH, HEIGHT) || dot_scale(width, height, view_for(width, height)) > 1 {
                assert_eq!(undrawn, [], "{width} by {height} at ({x}, {y}): the whole rectangle");
            }
            for &(column, row) in &undrawn {
                let (across, down) = raster_dot(column, row, width, height, view_for(width, height));
                assert!(
                    across == x || down == y,
                    "{width} by {height} at ({x}, {y}): ({column}, {row}) undrawn, of dot ({across}, {down})"
                );
            }
            let ring = Rect::cut(
                i64::from(on_canvas.x) - 1,
                i64::from(on_canvas.y) - 1,
                i64::from(on_canvas.right()) + 1,
                i64::from(on_canvas.bottom()) + 1,
                width,
                height,
            )
            .unwrap();
            assert!(
                unclipped.iter().all(|&(x, y)| ring.contains(x, y)),
                "{width} by {height} at ({x}, {y}): what is cut is one pixel out at most"
            );
            if (x, y) == (drawn.x, drawn.y) {
                assert_eq!(object, inside(&as_stream), "{width} by {height}: unmoved, as the stream draws it");
            }
            if (width, height) == (WIDTH, HEIGHT) {
                assert_eq!(Some(on_canvas), on_receiver(rect), "the receiver's canvas: the dots themselves");
                assert_eq!(
                    object,
                    unclipped
                        .iter()
                        .copied()
                        .filter(|&(_, y)| y < on_canvas.bottom())
                        .collect::<Vec<_>>()
                        .into_iter()
                        .filter(|&(x, _)| x < on_canvas.right())
                        .collect::<Vec<_>>(),
                    "the receiver's canvas: nothing cut but what lies past the rectangle"
                );
            }
        }
    }
}

#[test]
fn a_pointer_picks_an_object_exactly_where_it_is_drawn() {
    // ANIM-11, picking, RAS-3: objects_on_canvas picks an object exactly at the canvas pixels
    // compose clips it to, and a canvas pixel's raster dot lies in the object only where it is
    // drawn.
    let dots = cells(7, 12, 4);
    for (width, height) in CANVASES {
        let mut page = Page::sized(&define(0x20, &rectangle(3, 0, 0, 255, 199)), width, height);
        page.terminal.set_objects(&[object_at(1, 0x20, dots, (144, 140))]).unwrap();
        page.compose();
        for y in 0..height {
            for x in 0..width {
                let drawn = page.presented.pixel(x, y) == Some(3);
                let picked = page.terminal.objects_on_canvas(x, y, width, height, view_for(width, height)) == [1];
                assert_eq!(picked, drawn, "{width} by {height}: ({x}, {y})");
                let (across, down) = raster_dot(x, y, width, height, view_for(width, height));
                assert_eq!(
                    page.terminal.objects_at(across, down) == [1],
                    drawn,
                    "{width} by {height}: ({x}, {y}) is drawn exactly when its centre is in the object's dots"
                );
                if (width, height) == (WIDTH, HEIGHT) {
                    assert_eq!(
                        page.terminal.objects_at(x, y + TOP),
                        page.terminal.objects_on_canvas(x, y, width, height, view_for(width, height))
                    );
                }
            }
        }
    }
}

#[test]
fn raster_rectangles_share_out_every_canvas_and_are_the_dots_on_the_receivers() {
    // RAS-3: adjacent rectangles of dots share no canvas pixel and leave none out: every canvas
    // column whose centre is on the raster and every canvas row belongs to exactly one of them
    // (TODO-6826), on a whole multiple of the receiver's canvas every column, the last
    // included (TODO-6873), and on a canvas in PP3's view every row whose centre is on the
    // raster; and on the receiver's canvas every pixel is its dot and every rectangle its dots.
    // A rectangle narrower than a canvas pixel may hold no canvas pixel's centre and so have
    // none.
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(raster_dot(x, y, WIDTH, HEIGHT, view_for(WIDTH, HEIGHT)), (x, y + TOP));
        }
    }
    for y in 0..2 * HEIGHT {
        for x in 0..2 * WIDTH {
            assert_eq!(
                raster_dot(x, y, 2 * WIDTH, 2 * HEIGHT, view_for(2 * WIDTH, 2 * HEIGHT)),
                (x / 2, TOP + y / 2),
                "({x}, {y})"
            );
        }
    }
    for (width, height) in
        [CANVASES[0], CANVASES[1], CANVASES[2], (3 * WIDTH, 3 * HEIGHT), (320, 240), (800, 600), (1280, 960)]
    {
        if dot_scale(width, height, view_for(width, height)) > 1 {
            assert!(
                (0..width).all(|x| raster_dot(x, 0, width, height, view_for(width, height)).0 < RASTER_WIDTH),
                "{width}: every column a dot"
            );
        }
        for side in [1, 5, 12, 16, 20] {
            let columns: Vec<Rect> = (0..RASTER_WIDTH.div_ceil(side))
                .filter_map(|column| {
                    Rect::cut(
                        i64::from(column * side),
                        0,
                        i64::from(column * side + side),
                        i64::from(RASTER_HEIGHT),
                        RASTER_WIDTH,
                        RASTER_HEIGHT,
                    )
                })
                .filter_map(|rect| rect.on_canvas(width, height, view_for(width, height)))
                .collect();
            let mut owners = vec![0u32; width as usize];
            for rect in &columns {
                for x in rect.x..rect.right() {
                    owners[x as usize] += 1;
                }
            }
            for (x, &owners) in owners.iter().enumerate() {
                let on_raster = raster_dot(x as u32, 0, width, height, view_for(width, height)).0 < RASTER_WIDTH;
                assert_eq!(owners, u32::from(on_raster), "{width} by {height}, side {side}: column {x}");
            }
            let rows: Vec<Rect> = (0..RASTER_HEIGHT.div_ceil(side))
                .filter_map(|row| {
                    Rect::cut(
                        0,
                        i64::from(row * side),
                        i64::from(RASTER_WIDTH),
                        i64::from(row * side + side),
                        RASTER_WIDTH,
                        RASTER_HEIGHT,
                    )
                })
                .filter_map(|rect| rect.on_canvas(width, height, view_for(width, height)))
                .collect();
            let mut owners = vec![0u32; height as usize];
            for rect in &rows {
                for y in rect.y..rect.bottom() {
                    owners[y as usize] += 1;
                }
            }
            for (y, &owners) in owners.iter().enumerate() {
                let on_raster = raster_dot(0, y as u32, width, height, view_for(width, height)).1 < RASTER_HEIGHT;
                assert_eq!(owners, u32::from(on_raster), "{width} by {height}, side {side}: row {y}");
            }
            if (width, height) == (WIDTH, HEIGHT) {
                for rect in columns.iter().chain(&rows) {
                    let dots = Rect { y: rect.y + TOP, ..*rect };
                    assert_eq!(on_receiver(dots), Some(*rect));
                }
            }
        }
    }
}

#[test]
fn a_canvas_pixel_is_in_a_rectangle_exactly_when_its_centre_is() {
    // RAS-3: Rect::on_canvas is exactly the canvas pixels whose centre raster_dot places inside
    // the rectangle of dots, on canvases smaller and larger than the receiver's.
    let rects = [
        Rect { x: 0, y: 0, width: 1, height: 1 },
        Rect { x: 0, y: 20, width: 1, height: 1 },
        Rect { x: 0, y: 0, width: RASTER_WIDTH, height: RASTER_HEIGHT },
        Rect { x: 144, y: 140, width: 48, height: 20 },
        Rect { x: 1, y: 84, width: 15, height: 21 },
        Rect { x: 37, y: 101, width: 3, height: 7 },
        Rect { x: 450, y: 470, width: 30, height: 30 },
        Rect { x: 255, y: 105, width: 2, height: 2 },
        Rect { x: 0, y: 0, width: 480, height: 20 },
        Rect { x: 0, y: 479, width: 480, height: 21 },
    ];
    for (width, height) in [CANVASES[0], CANVASES[1], CANVASES[2], (320, 240), (800, 600), (1280, 960), (7, 5)] {
        for dots in rects {
            let on_canvas = dots.on_canvas(width, height, view_for(width, height));
            for y in 0..height {
                for x in 0..width {
                    let (across, down) = raster_dot(x, y, width, height, view_for(width, height));
                    assert_eq!(
                        on_canvas.is_some_and(|rect| rect.contains(x, y)),
                        dots.contains(across, down),
                        "{width} by {height}, {dots:?}: ({x}, {y}) has its centre in ({across}, {down})"
                    );
                }
            }
        }
    }
}

#[test]
fn every_cell_of_the_80_by_27_grid_is_exactly_its_dots_on_the_receivers_canvas() {
    // DEC-7716 item 4, RAS-3: each cell of rows 0 to 26 and columns 0 to 79 is on the 960 by
    // 540 canvas exactly its 12 dots and 20 lines; the row after the last is on no canvas.
    for row in 0..=TEXT_ROWS {
        for column in 0..TEXT_COLUMNS {
            let expected = (row < TEXT_ROWS).then(|| cells(row, column, 1));
            assert_eq!(
                cells(row, column, 1).on_canvas(WIDTH, HEIGHT, view_for(WIDTH, HEIGHT)),
                expected,
                "row {row}, column {column}"
            );
        }
    }
}

#[test]
fn a_row_of_objects_never_paints_the_first_line_of_the_row_below() {
    // TODO-6826, from the component library's audio player: the buttons on row 5 are objects
    // whose macro fills past their cells (a filled RECTANGLE covers the pixel its far edge lies
    // in, ANSI X3.110-1983 section 5.3.3.4.1). Row 6 is the stream's, its text in entry 2. The
    // clip keeps only the pixels whose centre is in the buttons' cells, so no button paints row
    // 6's top line or the first dot of the cell after it.
    let buttons = [(0, 4), (7, 4), (13, 5), (20, 4)];
    for (width, height) in CANVASES {
        let mut page = Page::sized(
            &[define(0x20, &rectangle(3, 0, 0, 255, 199)), rectangle(2, 0, 0, 255, 199)].concat(),
            width,
            height,
        );
        let objects: Vec<Object> = buttons
            .iter()
            .zip(1..)
            .map(|(&(column, columns), number)| {
                let dots = cells(5, column, columns);
                object_at(number, 0x20, dots, (dots.x as i16, dots.y as i16))
            })
            .collect();
        page.terminal.set_objects(&objects).unwrap();
        page.compose();
        let on_canvas = |dots: Rect| dots.on_canvas(width, height, view_for(width, height)).unwrap();
        let mut expected: Vec<(u32, u32)> =
            buttons.iter().flat_map(|&(column, columns)| pixels_in(on_canvas(cells(5, column, columns)))).collect();
        expected.sort_by_key(|&(x, y)| (y, x));
        assert_eq!(pixels_of(&page.presented, 3), expected, "{width} by {height}: exactly the buttons' cells");
        if (width, height) == (WIDTH, HEIGHT) {
            let first = buttons
                .iter()
                .flat_map(|&(column, columns)| pixels_in(on_receiver(cells(5, column, columns)).unwrap()));
            let mut first: Vec<(u32, u32)> = first.collect();
            first.sort_by_key(|&(x, y)| (y, x));
            assert_eq!(expected, first, "the receiver's canvas: the cells' own dots");
        }
        let below = on_canvas(cells(6, 0, 40));
        assert!(
            pixels_in(below).into_iter().all(|(x, y)| page.presented.pixel(x, y) == page.background.pixel(x, y)),
            "{width} by {height}: row 6 from its first line is the stream's"
        );
        assert_eq!(count(&page.background, 3), 0, "the stream draws no entry 3");
    }
}

#[test]
fn an_object_of_three_hundred_frames_shows_its_three_hundredth() {
    // DEC-8346 item 5 (REQ-6531): an object holds more than 256 frames, and the animation
    // state's two-byte frame number shows past the 256th: frame 299, macro 2/11, is drawn, where
    // frame 0, macro 2/0, which the stream never defines, draws nothing.
    let mut stream = define(0x2B, &rectangle(3, 0, 0, 255, 199));
    stream.extend(define(0x2C, &rectangle(6, 0, 0, 255, 199)));
    let mut page = Page::new(&stream);
    let mut object = macro_object(1, 0x20, 100, 50);
    object.frames = (0..300_u16).map(|frame| 0x20 + (frame % 96) as u8).collect();
    page.terminal.set_objects(&[object]).unwrap();
    page.compose();
    assert_eq!((count(&page.presented, 3), count(&page.presented, 6)), (0, 0), "frame 0 draws nothing");
    assert!(page.terminal.set_animation(1, Animation { frame: Some(299), ..Animation::default() }));
    page.compose();
    assert!(count(&page.presented, 3) > 0, "frame 299 draws macro 2/11");
    assert_eq!(count(&page.presented, 6), 0, "and not frame 300's macro 2/12");
}
