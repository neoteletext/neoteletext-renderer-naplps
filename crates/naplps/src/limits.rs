//! Every bound on what a page may make the renderer hold or do (the security analysis of NAPLPS
//! input; ANSI X3.110-1983 section 5.5 warns that the application must guard against infinite
//! macro loops).

/// Macros that may be expanding inside one another at once.
/// REQ-7743 items 4 and 2: section 5.5 leaves infinite loops to the application ("It is
/// essential that the application layer assume responsibility for infinite loops"), and this
/// is that guard. A level holds a reference and a position, 16 bytes ([`MAX_MACRO_CALL_BYTES`]),
/// and what expansion costs is paid from the work allowance ([`MACRO_BYTE_WORK`]).
///
/// [`DEFINABLE_CODES`], 96 (DEC-8338; it was 16, the VT340 manual's macrograph nesting, never
/// measured): every chain of distinct macros the standard can define (section 5.5, "Up to 96
/// macros") nests whole. A macro has no condition, so a stack of more than 96 holds one macro
/// inside itself and loops for ever; only such loops are cut, which is what section 5.5 asks
/// the application to guard. Measured on 16 December 2026 on foundintelquiet4060 (`x86_64`,
/// release build), with a stream calling 1,000 times a macro that calls itself: at 16, 96, 256
/// and 1,000 levels the terminal took 0.34, 1.8, 4.8 and 19 milliseconds and held 4,146, 5,938,
/// 7,986 and 20,274 bytes; a macro calling itself twice reaches [`WORK_CAP`] from 23 levels and
/// stopped there in 1.2 seconds at each of 96, 256 and 1,000, so the work allowance, not the
/// depth, bounds its time. The converter ([`crate::widen`]) looks ahead through nested calls once
/// a level at each call, so the same stream took it 0.04, 1.6, 12 and 170 seconds: 96 keeps that
/// authoring tool usable on a hostile stream (TODO-8355), where 256 and 1,000 do not.
pub const MAX_MACRO_DEPTH: usize = DEFINABLE_CODES;
/// Bytes all macro definitions together may hold.
/// REQ-7743 item 2: the memory of every definition, counted in [`MAX_DEFINITION_BYTES`].
///
/// [`MAX_PICTURE_STREAM_BYTES`], 1 MiB (DEC-8338; it was 65,536, 21 times Table D1 item 11's
/// reference total of 3 kilobytes for macros and DRCS characters together, never measured
/// against pages): no picture a NeoTeletext page carries can define more, so a carried
/// picture's definitions are always held whole, and only a stream that goes on past a picture's
/// length (a script's, or a channel's stream that is never ended) can meet it. Measured on 16
/// December 2026: the neoteletext-channel-naplpsdemo pages' peak is 24,194 bytes (Reef Minute,
/// page 108, a whole game in the script runner; its capture's stream 17,783), its other script
/// pages at most 471 (page 104), and its 182 pictures at most 75; so 1 MiB is 43 times the most
/// any page defines. Defining all of it took 5.3 milliseconds on foundintelquiet4060, and it
/// adds about 3 MiB to [`MAX_HELD_BYTES`] (the definitions, and one being defined grown up to
/// this size), for machines the owner rules have gigabytes of memory.
pub const MAX_ALL_MACRO_BYTES: usize = MAX_PICTURE_STREAM_BYTES;
/// Data bytes one PDI may carry; more are dropped (section 5.3.1: the standard sets no limit,
/// but a polygon of 4096 vertices at 8 bytes each fits).
/// REQ-7743 item 2: the operand buffer, derived from [`MAX_VERTICES`].
pub const MAX_PDI_BYTES: usize = 32_768;
/// Vertices of one polygon, scribble or arc spline (the standard asks for at least 256).
/// REQ-7743 item 2: vertex memory within [`MAX_PDI_BYTES`]. Table D1 item 4: "The limit on
/// the number of vertices in a polygon and in a spline shall be 256"; this is above the
/// format's.
pub const MAX_VERTICES: usize = 4096;
/// Pixels on the longer side of the one-bit bitmap a DRCS character or fill mask is drawn into
/// (section 5.6 leaves the resolution to the implementation).
/// REQ-7743 item 2: 16 KiB a bitmap, [`MASK_BYTES`], for each of 101 in
/// [`MAX_DEFINITION_BYTES`]; Table D1 item 8 asks only for the resolution under the field.
pub const MASK_SIDE: u32 = 128;
/// Pixels across one glyph of a bitmap character set (REQ-6668): room for the engine's 12-pixel
/// cell with margin, and the width of a `u16` row.
/// REQ-7743 item 2: the caller's glyph data, one `u16` a row (asserted below).
pub const MAX_BITMAP_WIDTH: u8 = 16;
/// Pixel rows of one glyph of a bitmap character set (REQ-6668): room for the engine's 20-line
/// cell with margin.
/// REQ-7743 item 2: the caller's glyph data.
pub const MAX_BITMAP_HEIGHT: u8 = 32;
/// Codes held back for joining (renderer parity PAR-14): one letter of a joined set waiting for
/// the letter after it, and the transparent codes (combining marks) after it. 31: a letter and
/// the 30 marks the Unicode Stream-Safe Text Format allows after it (Unicode Standard Annex 15,
/// section 13: no more than 30 consecutive non-starters; REQ-7743 item 4); past this many the
/// run ends and the letter is drawn as the last of it. It replaced a guess of 16 (DEC-7745).
pub const MAX_JOINING_HELD: usize = 31;
/// Bytes of a stroke font's text form that `StrokeFont::parse` reads; longer text is refused
/// (renderer parity PAR-35: the browser's user-loadable fonts are bounded by this name). The
/// bound the crate already had, 256 KiB, is kept: the repository's one font,
/// `fonts/neoteletext.strokes`, is 8,971 bytes, and the specification gives 1,048,576 only for
/// a crate that had no bound.
/// REQ-7743 item 2: a file the viewer loads, 29 times the one font.
pub const MAX_STROKE_FONT_BYTES: usize = 262_144;
/// The width of a NAPLPS page's raster, every coordinate NeoTeletext defines on a NAPLPS page
/// being one of its dots: x from 0 to 959 across, origin at the top left (DEC-7715 item 1,
/// DEC-7716 item 1). It is the page's own raster, no longer a band of the teletext raster.
/// REQ-7743 item 4: NeoTeletext's own NAPLPS raster (DEC-7715); X3.110 leaves the physical
/// resolution to the receiver (Table D1 item 10).
pub const RASTER_WIDTH: u32 = 960;
/// The height of a NAPLPS page's raster: y from 0 to 539 down, a 16:9 shape with
/// [`RASTER_WIDTH`] (DEC-7715 item 1). The unit screen's visible height on it is
/// `RASTER_HEIGHT / RASTER_WIDTH`, 9/16 ([`crate::UnitScreenView::NEOTELETEXT`], DEC-7716 items 2
/// and 3).
/// REQ-7743 item 4, as [`RASTER_WIDTH`].
pub const RASTER_HEIGHT: u32 = 540;
/// The dots across one text cell: one Noto Teletext glyph, teletext's own cell (DEC-7715 item 3,
/// DEC-7716 item 4).
/// REQ-7743 item 4: the engine's teletext cell, the same glyphs.
pub const CELL_WIDTH: u32 = 12;
/// The lines of one text cell (DEC-7716 item 4).
/// REQ-7743 item 4, as [`CELL_WIDTH`].
pub const CELL_HEIGHT: u32 = 20;
/// The columns of text cells across the raster: 80 (DEC-7716 item 4).
/// REQ-7743 item 4, derived from the raster and the cell.
pub const TEXT_COLUMNS: u32 = RASTER_WIDTH / CELL_WIDTH;
/// The rows of text cells down the raster, rows 0 to 26 (DEC-7716 item 4).
/// REQ-7743 item 4, derived from the raster and the cell.
pub const TEXT_ROWS: u32 = RASTER_HEIGHT / CELL_HEIGHT;
const _: () = assert!(RASTER_WIDTH.is_multiple_of(CELL_WIDTH) && RASTER_HEIGHT.is_multiple_of(CELL_HEIGHT));
const _: () = assert!(TEXT_COLUMNS == 80 && TEXT_ROWS == 27);
/// The width of the canvas a receiver draws a NAPLPS picture on: the raster's (DEC-7716 item 7).
/// A [`crate::Validator`] counts drawing work on a canvas of this size, so that it stops where
/// the receiver's terminal stops (PAR-15).
/// REQ-7743 item 4, derived from the raster.
pub const RECEIVER_CANVAS_WIDTH: u32 = RASTER_WIDTH;
/// The height of the receiver's canvas: the raster's, the whole page (DEC-7716 item 7).
/// REQ-7743 item 4, derived from the raster.
pub const RECEIVER_CANVAS_HEIGHT: u32 = RASTER_HEIGHT;
/// The pixels of [`RECEIVER_CANVAS_WIDTH`] by [`RECEIVER_CANVAS_HEIGHT`]: one whole-screen
/// fill's work on the receiver's canvas.
/// Not a bound: the unit the work figures are stated in.
pub const RECEIVER_CANVAS_PIXELS: u64 = RECEIVER_CANVAS_WIDTH as u64 * RECEIVER_CANVAS_HEIGHT as u64;
/// Work units a stream earns with each of its bytes (TODO-6844, DEC-6851). A work unit is one
/// pixel a drawing routine visits on the canvas drawn on, or one pel stamped, one edge crossed
/// by a fill's row, one step of a line: see [`crate::Terminal::work_spent`]. Earning lets a stream
/// that is appended to for a long time, a page typed on or clicked on, go on drawing; it is
/// kept small so that the allowance, not a stream's length, bounds what one drawing costs.
/// Measured on 19 November 2026 on the receiver's canvas of the time, 480 by 462, whole pages of
/// the NAPLPS corpus average at most 553 units a byte, so their drawing is paid for mostly from
/// [`WORK_CAP`].
/// REQ-7743 item 2: the processor time a stream may ask for, linear in its bytes.
pub const WORK_PER_BYTE: u64 = 16;
/// Work units a stream may save up, and its allowance at the start (TODO-6844, DEC-6851): 128
/// whole-screen fills of the receiver's canvas, 66,355,200 units on 960 by 540 (DEC-7716 item 7
/// keeps the formula; it was 28,262,400 on the former 480 by 460).
///
/// Measured again on 960 by 540 on 6 December 2026 (TODO-7718 step 8; the ignored test
/// `the_corpus_draws_within_the_work_allowance` of `tests/work.rs`, release build, on
/// foundintelquiet4060, an Intel Core i9-10900KF, `x86_64` Linux) over 934 pages: the NAPLPS
/// corpus of `~/devel/teletext-reference/NAPLPS` converted to 960 by 540 by [`crate::widen`]
/// (482 pages; Telidon's `girl.nap`, in its two copies, scrolls and is refused), the
/// repository's 226 sample pages as authored and their 226 converted copies. The heaviest,
/// sample 188 unconverted, needs an allowance of 10,721,730 units at this earning, 20.7 screens:
/// the bound is 6.19 times it. The heaviest converted page of the corpus, `lily`, needs
/// 10,184,199 units (19.6 screens, 6.52 times under), `tako` 7,989,884 (15.4 screens, 8.30
/// times), and the heaviest converted sample, 188, 6,164,818 (11.9 screens, 10.76 times): every
/// page is well within a third of the bound, the point at which DEC-6851 reconsiders it.
///
/// A stream of 1 MiB may spend this and 16,777,216 units more; the costliest the tests know,
/// whole-screen fills and a macro of them called again and again, stop at this allowance after
/// 1.28 and 1.29 seconds on 960 by 540 (6 December 2026, release build, foundintelquiet4060 at a
/// load of about 2.5 on its 20 threads, wall-clock time from `tests/work.rs`; the validator
/// reads either in 13 milliseconds), where the renderer before this bound drew for about five
/// and twenty minutes. On the former 480 by 460 it was 345 milliseconds on chunko; the time
/// grows with the screen because the bound is a number of screens (DEC-7716 item 7 and its
/// design, section 2.6, keep the formula all the same, since a smaller cap would come near real
/// pages). On oldvga (Intel
/// Core i3-4130, the low-end reference machine, release build, 6 December 2026 at a load of
/// 0.01 to 0.35 on its 4 threads) the same tests stop at this allowance after 2.33 seconds, for
/// the fills, the macro of them and the fills sent in pieces of 4,096 bytes alike, three runs
/// each within 0.03 seconds; on 480 by 460 it was 1.0 second there (5 December 2026), so the
/// growth is the 2.35 times DEC-7716 item 7 accepted. The validator reads either in 23
/// milliseconds there. A whole multiple of the receiver's canvas, such
/// as the 1,920 by 1,080 `naplps-render --double` draws on, is drawn on the receiver's dots and
/// spends exactly what the receiver's canvas spends ([`crate::dot_scale`]); a canvas of another
/// size larger than the receiver's spends more for the same figures and reaches the allowance
/// sooner.
/// REQ-7743 item 2, measured against the corpus (above).
pub const WORK_CAP: u64 = 128 * RECEIVER_CANVAS_PIXELS;
/// Work units one [`crate::Terminal::compose`] may spend drawing its objects' macros and
/// covers, all together (TODO-6844, DEC-6851): 16 whole-screen fills of the receiver's
/// canvas, 8,294,400 units on 960 by 540 (DEC-7716 item 7 keeps the formula; 3,532,800 on the
/// former 480 by 460). A whole repaint of the picture is one screen; this leaves each of 64
/// objects a quarter of a screen besides, while objects whose macros each fill the screen many
/// times over cannot make one composing take seconds.
///
/// What it protects is the time of one composing, and so the browser's frame. Measured again
/// on 14 December 2026 with the object cache (DEC-8196), on oldvga (Intel Core i3-4130, the
/// low-end reference machine, release build, one processor): the costliest streams the tests
/// know stop here after 83 milliseconds, the 299 quarter-screen objects that change at every
/// composing to defeat the cache (65 without the cache: the difference is the cache recording
/// what it may of drawings it never uses); the 300
/// objects of `composing_objects_that_fill_the_screen_is_bounded` (which draw text, TODO-8097)
/// after 42.5, where they took 195 before the speed-ups of TODO-8187 to TODO-8191. Real pages
/// stay far inside it, which DEC-8220 asks to be weighed: Reef Minute
/// (neoteletext-channel-naplpsdemo page 108), the heaviest page of objects, peaked at 779,027
/// units in a minute's game, 9.4 % of the bound, its composings taking 2.2 milliseconds on
/// average and 7.1 at worst; the channel's other script pages at most 1.3 % (page 107). The
/// balance kept: a hostile page can hold one composing for about a twelfth of a second on the
/// slowest machine, and the most demanding real page uses a tenth of what it may.
/// REQ-7743 item 2, measured (above).
pub const MAX_COMPOSE_WORK: u64 = 16 * RECEIVER_CANVAS_PIXELS;
/// The rectangles of damage composing keeps apart (ANIM-4). Damage was one rectangle, the
/// union of every change: on the Reef Minute page (neoteletext-channel-naplpsdemo page 108,
/// December 2026) some 21 objects change at each composing, spread over the picture, and their
/// union averaged 282,196 pixels of the 518,400 while the rectangles they changed held 55,945,
/// so every object of the picture was drawn again at every composing. Kept apart, only what
/// reaches a changed rectangle is drawn there. More rectangles than these are joined, each to
/// the one it grows least, so damage still holds every change; the figure was chosen by
/// replaying that page's composings (`tests/replay.rs`) on oldvga, 13 December 2026: with 1 rectangle, the single one damage had been, 13.0 ms and 424,751 units a composing; with 4, 11.7 ms and 386,675; with 16, 11.3 ms and 360,617; with 32, 11.2 ms and 355,347.
pub const DAMAGE_AREAS: usize = 16;
/// Work units each byte a macro expands to costs, paid from the stream's allowance (or, in an
/// object's macro, from [`MAX_COMPOSE_WORK`]) before the byte is processed: what bounds macro
/// expansion, which 16 levels of nesting would otherwise make exponential in the stream's
/// length, the same whatever calls the stream comes in (REQ-7743 item 2: processor time,
/// measured as work; DEC-7745). It replaced a cap of 4,000,000 bytes processed in each call,
/// which a stream fed in more calls multiplied. Measured on 5 December 2026 on oldvga (Intel
/// Core i3-4130, `x86_64` Linux, a release build): a byte of expansion that draws nothing takes
/// 9.9 nanoseconds, a unit of drawing 23 (text) to 36 (whole-screen fills), so a byte costs
/// less than one unit and is charged one.
pub const MACRO_BYTE_WORK: u64 = 1;
/// Work units each object a composing draws by its macro costs besides its drawing, paid from
/// [`MAX_COMPOSE_WORK`] before the macro runs (DEC-8338): what running a macro in a fresh
/// presentation state and keeping what it drew cost however little it draws, so that a
/// composing of many small objects stops at the same time as one of a few heavy ones. Measured
/// on 16 December 2026 on foundintelquiet4060 (`x86_64`, release build): 4,096 sprites of 16 by
/// 16 dots, all moving, so that each was drawn by its macro, took 2,486 nanoseconds each for 73
/// units of drawing, where a unit of whole-screen fills, the costliest drawing
/// [`MAX_COMPOSE_WORK`] is measured by, took 7.48 nanoseconds; the 1,940 nanoseconds beyond the
/// drawing are 259 such units. Before it, 65,535 such sprites composed in 168 milliseconds for
/// 4,784,055 units, under the bound, where the bound's own fills stop at 62. A region's cover is
/// a plain fill (224 nanoseconds for 255 units) and an object copied from the object cache costs
/// a unit a pixel: neither pays more than its pixels.
/// REQ-7743 item 2: processor time, measured as work (above).
pub const MACRO_OBJECT_WORK: u64 = 260;
/// The blink processes a colour map of `bits` address bits can run at once: one for each
/// (blink-from, blink-to) pair of its entries, since defining a process on a pair ends any
/// earlier one on the same pair (ANSI X3.110-1983 section 5.3.2.7.4; REQ-7743 item 4). 256 for
/// the 16 entries of 4 bits, 65,536 for the 256 of 8. Table D1 item 5 asks a receiver for
/// sixteen blink processes at least. It replaced a count of 32, past which a process was dropped
/// (DEC-7745).
#[must_use]
pub const fn blink_pairs(bits: u32) -> usize {
    let entries = match 1usize.checked_shl(bits) {
        Some(entries) => entries,
        None => usize::MAX,
    };
    entries.saturating_mul(entries)
}
/// Width or height of a canvas.
/// REQ-7743 item 2: the caller's canvas memory; it binds no author.
pub const MAX_CANVAS_SIDE: u32 = 4096;

// ----- Animation (neoteletext-common docs/animation.md, ANIM-16 and ANIM-20) ---------------------

/// Layers of a page, drawn in this order: 0 the background (the stream's picture), 1 the scene,
/// 2 the sprites, 3 the overlay (ANIM-12).
/// REQ-7743 item 4: NeoTeletext's own picture format, ANIM-12.
pub const LAYERS: u8 = 4;
/// Frames of one object (ANIM-14): as many as the two-byte frame number of the animation state
/// can name, [`MAX_FRAME_NUMBER`] + 1, 65,536, so that no frame is held that can never be shown
/// (REQ-7743 item 4: the format's frame number; DEC-8346 item 5, which raised it from 256). The
/// frames are held, and charged to [`MAX_OBJECT_STATE_BYTES`], at their length, so this count
/// costs no memory of its own: the byte bound is the bound. It replaced 16 (DEC-7745).
pub const MAX_OBJECT_FRAMES: usize = MAX_FRAME_NUMBER as usize + 1;
/// The highest frame number the animation state holds: every value of the two bytes the
/// engine's ANIMATE operations carry it in, its rule-table `MAX_FRAME` (DEC-8346 item 1; ANIM-6).
/// REQ-7743 item 4. It was 255, one byte (TODO-7749), and before that 15 (DEC-7745).
pub const MAX_FRAME_NUMBER: u16 = u16::MAX;
/// Ticks of the presentation clock in a tenth of a second, the unit of WAIT and BLINK intervals
/// (ANSI X3.110-1983 sections 5.3.2.8 and 5.3.2.7; ANIM-1: 60 ticks a second).
/// Not a bound: the unit of WAIT and BLINK intervals in ticks.
pub const TENTH_TICKS: u32 = 6;
/// Bytes held while a WAIT is played or a pace holds a stream back; when more arrive the wait
/// and the pace end at once (ANIM-20; DEC-7031 item 3, which gives the pace no bound of its own).
/// REQ-7743 item 2: memory held while a WAIT or a pace holds a stream back; past it the wait
/// ends and nothing is refused. The figure of the other picture renderer's `MAX_REPLAY_HELD_BYTES`, which
/// a receiver linking both asserts equal.
///
/// 8 MiB, eight times [`MAX_PICTURE_STREAM_BYTES`] (DEC-8338; it was 256 KiB, a quarter of the
/// largest page `naplps-render` reads, never measured, so that a carried picture of more than
/// 256 KiB ended its WAITs at once): every WAIT of every carried picture plays whole, and a
/// stream that goes on (a script's, or a channel's) may hold eight pictures' bytes behind one.
/// Measured on 16 December 2026 on foundintelquiet4060: four sub-pages (the browser's
/// `MAX_NAPLPS_PAGES`) each holding 8,384,515 bytes behind a WAIT, fed in pieces of 4 KiB as a
/// stream arrives, grew the process's resident memory by 34,800 KiB, about 8.5 MiB each: a tab's
/// worst is about 34 MiB, for machines the owner rules have gigabytes of memory. A held byte
/// spends no processor until it is drawn, and its drawing is paid from the work allowance.
pub const MAX_WAIT_HELD_BYTES: usize = 8 * MAX_PICTURE_STREAM_BYTES;
/// The longest NAPLPS stream a NeoTeletext picture carries, which [`crate::widen`] holds its
/// result to: 1 MiB, the engine's `MAX_PICTURE_STREAM_BYTES` (neoteletext-renderer-teletext,
/// `neoteletext-formats/src/picture_text.rs`), which the browser's fetcher repeats; a converted
/// picture over it could not be carried (DEC-7716 item 15).
/// REQ-7743 item 2: the converter's output, the bound of the records it is written into.
pub const MAX_PICTURE_STREAM_BYTES: usize = 1_048_576;

// ----- Text a picture carries and never draws (DEC-6638 items 3 and 6) ---------------------------

/// Bytes of an object's label, UTF-8: the text a screen reader speaks for it (DEC-6638 item 6,
/// row 6.1). 255: the most the `NAPLPS_OBJECTS` record's one-byte label length can say
/// (animation.md ANIM-11's record table; REQ-7743 item 4). Held at its length and charged to
/// [`MAX_OBJECT_STATE_BYTES`]. It replaced 64, borrowed from a sound's label (DEC-7745).
pub const MAX_LABEL_BYTES: usize = u8::MAX as usize;
/// Bytes of a picture's title, UTF-8: the name a page list shows for the picture when the
/// program's index gives none (DEC-6638 item 3, row 2.8). 255: the record's one-byte title
/// length, as [`MAX_LABEL_BYTES`] (REQ-7743 item 4; DEC-7745).
pub const MAX_TITLE_BYTES: usize = u8::MAX as usize;

// ----- What a terminal or a validator holds (TODO-6854) ---------------------------------------

/// What the allocator adds to one allocation, at most, beyond the bytes asked for: glibc's
/// malloc keeps an 8-byte header and rounds a chunk up to 16 bytes (up to 23 more), and macOS's
/// rounds to 16; 32 covers both. The figure the `regis` renderer counts by (DEC-6850).
/// REQ-7743 item 2, part of the memory derivations.
pub const ALLOCATION_OVERHEAD_BYTES: usize = 32;
/// The fewest elements a vector makes room for when it first grows: the standard library's
/// least non-zero capacity is 8 for one-byte elements, 4 up to 1 KiB and 1 beyond.
/// Not a bound: a fact of the standard library, used by the derivations.
const LEAST_VECTOR_CAPACITY: usize = 8;

/// The memory one allocation of `bytes` holds, at most.
pub(crate) const fn held_allocation(bytes: usize) -> usize {
    bytes.saturating_add(ALLOCATION_OVERHEAD_BYTES)
}

/// The memory a vector's allocation holds, from its capacity: none until it has room.
pub(crate) fn vector_bytes<T>(vector: &alloc::vec::Vec<T>) -> usize {
    match vector.capacity().saturating_mul(size_of::<T>()) {
        0 => 0,
        bytes => held_allocation(bytes),
    }
}

/// The memory a vector of `element`-byte elements holds, at most, when it is pushed to at most
/// `limit` elements: growing by doubling leaves it room for less than twice its length, and
/// never less than [`LEAST_VECTOR_CAPACITY`].
const fn grown_vector_bytes(limit: usize, element: usize) -> usize {
    let room =
        if limit.saturating_mul(2) > LEAST_VECTOR_CAPACITY { limit.saturating_mul(2) } else { LEAST_VECTOR_CAPACITY };
    held_allocation(room.saturating_mul(element))
}

/// Macro names and DRCS characters a stream can define: 2/0 to 7/15 (ANSI X3.110-1983 sections
/// 6.2.2 and 6.2.3).
/// REQ-7743 item 4: section 5.5, "Up to 96 macros", and section 5.6, 96 DRCS characters
/// (Table D1 item 8).
pub const DEFINABLE_CODES: usize = 96;
/// Texture masks a stream can define: patterns A to D (section 6.2.4).
/// REQ-7743 item 4: section 6.2.4.
pub const TEXTURE_MASKS: usize = 4;
/// The memory one DRCS character or texture mask holds, at most: a one-byte element for each
/// pixel of a bitmap of [`MASK_SIDE`] on its longer side.
/// REQ-7743 item 2, derived from [`MASK_SIDE`].
pub const MASK_BYTES: usize = held_allocation((MASK_SIDE as usize).saturating_mul(MASK_SIDE as usize));
/// The memory a stream's definitions hold, at most: every macro byte [`MAX_ALL_MACRO_BYTES`]
/// allows, each macro's body kept at its length; a macro being defined, grown up to
/// [`MAX_ALL_MACRO_BYTES`], since no one definition may hold more; the [`DEFINABLE_CODES`] DRCS characters and [`TEXTURE_MASKS`] textures and
/// one bitmap being defined, each [`MASK_BYTES`]; and the slots that name them.
/// REQ-7743 item 2, part of the derivation of [`MAX_HELD_BYTES`].
pub const MAX_DEFINITION_BYTES: usize = MAX_ALL_MACRO_BYTES
    .saturating_add(DEFINABLE_CODES * ALLOCATION_OVERHEAD_BYTES)
    .saturating_add(grown_vector_bytes(MAX_ALL_MACRO_BYTES, 1))
    .saturating_add((DEFINABLE_CODES + TEXTURE_MASKS + 1) * MASK_BYTES)
    .saturating_add(held_allocation(DEFINABLE_CODES * size_of::<Option<alloc::vec::Vec<u8>>>()))
    .saturating_add(held_allocation(DEFINABLE_CODES * size_of::<Option<crate::surface::Mask>>()));
/// The memory the macros being expanded hold between calls, at most (a stream stopped at a WAIT
/// inside a macro): a reference to a definition and a position for each of [`MAX_MACRO_DEPTH`]
/// levels; the bodies are the definitions', counted once in [`MAX_DEFINITION_BYTES`].
/// REQ-7743 item 2, part of the derivation of [`MAX_HELD_BYTES`].
pub const MAX_MACRO_CALL_BYTES: usize = grown_vector_bytes(MAX_MACRO_DEPTH, size_of::<(u8, usize)>());

// ----- The `NAPLPS_OBJECTS` record, which sizes the objects' memory (DEC-8009) ----------------
// The engine's reader (neoteletext-renderer-teletext, `crates/neoteletext-web/src/records/
// naplps_objects.rs`, type 39; ANIM-11's table) gives the renderer its objects. This crate has
// no dependency (it is `no_std` and depends on nothing), so it states the record's figures, and
// a program linking both asserts them equal to the engine's.

/// The most bytes of a `NAPLPS_OBJECTS` record's body: the engine's record frame's largest body,
/// `neoteletext_audio::MAX_FRAMED_BODY`, which the engine's reader names
/// `naplps_objects::MAX_BYTES` (DEC-8009; TODO-7749 step 9, which raised it from 6,729).
/// REQ-7743 item 4: imposed by the record frame.
pub const OBJECTS_RECORD_MAX_BODY_BYTES: usize = 8_184;
/// The bytes of a `NAPLPS_OBJECTS` record's body before its first object: the page, the
/// sub-code, the generation and the count, two bytes each, then the flags (ANIM-11's table,
/// DEC-8346 item 4).
/// REQ-7743 item 4: the record's format.
pub const OBJECTS_RECORD_HEADER_BYTES: usize = 2 + 2 + 2 + 2 + 1;
/// The bytes of one object of a `NAPLPS_OBJECTS` record before its frames and label: the number
/// (2); the kind, flags, layer and order (4); x, y, width, height and the origin's x and y (12);
/// the frame count (2); the cover, the three looks and the label length (5) (ANIM-11's table,
/// DEC-8346 item 4).
/// REQ-7743 item 4: the record's format.
pub const OBJECTS_RECORD_OBJECT_BYTES: usize = 2 + 4 + 12 + 2 + 5;
/// The most objects one `NAPLPS_OBJECTS` record gives: as many regions, the smallest objects, as
/// its body holds, (8,184 − 9) ÷ 25 = 327 (the engine's `naplps_objects::MOST_IN_A_RECORD`;
/// DEC-8346 item 4, which made the count two bytes; it was 255, a one-byte count). A set of more
/// objects is sent in several records, and [`MAX_OBJECT_STATE_BYTES`] bounds it.
/// REQ-7743 item 4: the record's format.
pub const OBJECTS_RECORD_MOST_OBJECTS: usize =
    (OBJECTS_RECORD_MAX_BODY_BYTES - OBJECTS_RECORD_HEADER_BYTES) / OBJECTS_RECORD_OBJECT_BYTES;
/// The most frames one object of a `NAPLPS_OBJECTS` record has: as many as the body holds
/// beside one object's fields, 8,184 − 9 − 25 = 8,150 (the engine's
/// `naplps_objects::MAX_OBJECT_FRAMES`; DEC-8346 item 4; it was 255, a one-byte count). The
/// renderer holds up to [`MAX_OBJECT_FRAMES`], as many as a frame number names.
/// REQ-7743 item 4: the record's format.
pub const OBJECTS_RECORD_MOST_FRAMES: usize =
    OBJECTS_RECORD_MAX_BODY_BYTES - OBJECTS_RECORD_HEADER_BYTES - OBJECTS_RECORD_OBJECT_BYTES;

/// The memory one object's frames and label hold, each at its length: what
/// [`object_state_bytes`] adds for an object beyond its place in the objects' lists.
#[must_use]
pub fn object_parts_bytes(object: &crate::Object) -> usize {
    let held = |length: usize| match length {
        0 => 0,
        length => held_allocation(length),
    };
    held(object.frames.len()).saturating_add(held(object.label.len()))
}

/// The memory `count` objects hold, at most, as a terminal holds them, when their frames and
/// labels hold `parts` bytes ([`object_parts_bytes`]): the list of the objects and the list of
/// their slots (each object's animation state and pointer look, kept in order of number), each
/// grown by doubling, and the parts.
#[must_use]
pub const fn objects_held_bytes(count: usize, parts: usize) -> usize {
    grown_vector_bytes(count, size_of::<crate::Object>())
        .saturating_add(grown_vector_bytes(count, size_of::<crate::terminal::objects::Slot>()))
        .saturating_add(parts)
}

/// The most memory the objects of one `NAPLPS_OBJECTS` record can make a terminal hold, as
/// [`objects_held_bytes`] counts it, with every object holding an animation state and a pointer
/// look. For each count of objects the record can give, the body's bytes left after the header
/// and the objects' fixed bytes are carried in frames and labels, at most
/// [`OBJECTS_RECORD_MOST_FRAMES`] and [`MAX_LABEL_BYTES`] an object; each carried byte is held
/// once, and each frame list and label that is not empty is an allocation of its own
/// ([`ALLOCATION_OVERHEAD_BYTES`]), two an object at most and one a byte at most. The largest
/// over every count is the bound.
const fn largest_objects_record_bytes() -> usize {
    let room = OBJECTS_RECORD_MAX_BODY_BYTES.saturating_sub(OBJECTS_RECORD_HEADER_BYTES);
    let most_parts_an_object = OBJECTS_RECORD_MOST_FRAMES.saturating_add(MAX_LABEL_BYTES);
    let mut largest = 0;
    let mut count = 0;
    while count <= OBJECTS_RECORD_MOST_OBJECTS {
        let fixed = count.saturating_mul(OBJECTS_RECORD_OBJECT_BYTES);
        if fixed > room {
            break;
        }
        let carried = min(room.saturating_sub(fixed), count.saturating_mul(most_parts_an_object));
        let allocations = min(carried, count.saturating_mul(2));
        let held =
            objects_held_bytes(count, carried.saturating_add(allocations.saturating_mul(ALLOCATION_OVERHEAD_BYTES)));
        if held > largest {
            largest = held;
        }
        count = count.saturating_add(1);
    }
    largest
}

/// The lesser of two counts, in a constant expression.
const fn min(first: usize, second: usize) -> usize {
    if first < second { first } else { second }
}

/// The memory a terminal's objects and their state may hold (ANIM-6, ANIM-11): the objects,
/// each with its frames and label at their length, and their animation states and pointer
/// looks, one of each for each object, as [`object_state_bytes`] counts them. A set of objects
/// or an object that would take them past it is refused whole ([`crate::Error::ObjectsTooLarge`]).
/// A validator has none.
///
/// REQ-7743 item 2: memory, measured as itself, on hostile input, sized by the time the objects
/// cost beyond their drawing. It is what [`MOST_HELD_OBJECTS`] objects of the fewest bytes
/// (regions of no frame and no label) hold: 3,080,256 bytes on a 64-bit target (3,014,720 before
/// DEC-8346 widened the frame numbers), which holds 13,937 objects of one frame and no label,
/// 9,716 with a 64-byte label as well, or 6,063 with a label of [`MAX_LABEL_BYTES`]. Every `NAPLPS_OBJECTS` record the format allows
/// fits ([`OBJECTS_RECORD_STATE_BYTES`], asserted below); a channel's page is held to the record's
/// 255 objects by the record itself, and a script's page, whose objects do not come in that
/// record, to this.
///
/// DEC-8338: it was [`OBJECTS_RECORD_STATE_BYTES`], 65,360 bytes, which held about 300 objects
/// on every page, scripts' included. Memory does not set it (a few MiB a terminal on machines the
/// owner rules have gigabytes); time does. Composing pays for drawing from [`MAX_COMPOSE_WORK`],
/// and each macro object it draws by its macro pays [`MACRO_OBJECT_WORK`] besides, so a
/// composing of many moving objects stops where one of a few heavy ones does; but every
/// composing also puts every object in drawing order and tests it against the damage, a
/// pointer's hit test and a set of objects go through every one, and none of that is paid from
/// any allowance. Measured on 16 December 2026 on foundintelquiet4060 (`x86_64`, release build),
/// with sprites of 16 by 16 dots spread over the raster, composing after one of them moved
/// took 0.22, 0.47, 0.91, 1.9 and 4.6 milliseconds among 4,096, 8,192, 16,384, 32,768 and 65,535
/// objects, a hit test 0.06, 0.12, 0.24, 0.51 and 1.4, and a set of objects 0.5, 1.0, 2.1, 4.7 and
/// 9.6. At 16,384 a page of still objects with one moving costs under a millisecond a composing
/// on that machine, about 5 % of a processor at 60 composings a second (the low-end reference
/// machine, oldvga, was unreachable that day; it fills about 4.8 times slower, 36 nanoseconds
/// a unit of whole-screen fills against 7.5, so about a quarter there). Twice as many would
/// double it for objects no page has asked for: Reef Minute, the heaviest page of objects, has 79.
pub const MAX_OBJECT_STATE_BYTES: usize = objects_held_bytes(MOST_HELD_OBJECTS, 0);

/// The most objects [`MAX_OBJECT_STATE_BYTES`] holds: those of fewest bytes, regions of no frame
/// and no label; objects that hold frames and labels are fewer. What the bound is sized by (its
/// measurement is there), and the most things of a NAPLPS page whose animation cycle can end at
/// once, which a receiver reporting those ends must have room for.
/// REQ-7743 item 2: derived with [`MAX_OBJECT_STATE_BYTES`], asserted below.
pub const MOST_HELD_OBJECTS: usize = 16_384;

/// The most memory the largest `NAPLPS_OBJECTS` record can make a terminal hold
/// (`largest_objects_record_bytes`): with the record's two-byte counts (DEC-8346 item 4) 303
/// macro objects, 297 of them with a one-byte label, 76,828 bytes on a 64-bit target (65,360,
/// 255 objects of one frame and a label, when the count was one byte). It was the bound on every
/// page's objects until DEC-8338 ([`MAX_OBJECT_STATE_BYTES`]); before it (DEC-8009) 21,088 bytes,
/// what 64 objects of 16 frames and 64-byte labels held (DEC-7745).
/// REQ-7743 item 4: the record's format, which every bound on objects must admit.
pub const OBJECTS_RECORD_STATE_BYTES: usize = largest_objects_record_bytes();

/// The memory `objects` hold as a terminal holds them, at most ([`objects_held_bytes`]): the
/// lists grown by doubling, each object's frames and label at their length, and an animation
/// state and a pointer look for each.
#[must_use]
pub fn object_state_bytes<'a>(objects: impl Iterator<Item = &'a crate::Object>) -> usize {
    let (count, parts) = objects.fold((0usize, 0usize), |(count, parts), object| {
        (count.saturating_add(1), parts.saturating_add(object_parts_bytes(object)))
    });
    objects_held_bytes(count, parts)
}

/// The memory the reading of a stream holds between calls besides its definitions, at most: a
/// PDI's operands up to [`MAX_PDI_BYTES`], an escape sequence's bytes, word wrap's word,
/// the joined letters held back up to [`MAX_JOINING_HELD`], a call's events, the title, the
/// colour map at its largest with every pair of its entries blinking ([`blink_pairs`]), and the
/// slots of the provided sets.
/// REQ-7743 item 2, part of the derivation of [`MAX_HELD_BYTES`].
pub const MAX_READING_STATE_BYTES: usize = grown_vector_bytes(MAX_PDI_BYTES, 1)
    .saturating_add(grown_vector_bytes(crate::terminal::MAX_ESCAPE_BYTES, 1))
    .saturating_add(grown_vector_bytes(crate::terminal::MAX_WORD, size_of::<crate::terminal::WordEntry>()))
    .saturating_add(grown_vector_bytes(MAX_JOINING_HELD, 1))
    .saturating_add(grown_vector_bytes(crate::terminal::MAX_EVENTS, size_of::<crate::Event>()))
    .saturating_add(held_allocation(MAX_TITLE_BYTES))
    .saturating_add(held_allocation((1 << crate::palette::MAX_BITS) * size_of::<crate::Rgb>()))
    .saturating_add(held_allocation((1 << crate::palette::MAX_BITS) * size_of::<bool>()))
    .saturating_add(grown_vector_bytes(blink_pairs(crate::palette::MAX_BITS), size_of::<crate::Blink>()))
    .saturating_add(held_allocation(crate::TELETEXT_SET_COUNT * size_of::<Option<crate::BitmapSet>>()));
/// The memory a terminal keeps of the colour map it last composed with, at most: the largest
/// map's colours (TODO-8184).
/// REQ-7743 item 2, part of the derivation of [`MAX_HELD_BYTES`].
pub const MAX_COMPOSED_COLOURS_BYTES: usize =
    held_allocation((1 << crate::palette::MAX_BITS) * size_of::<crate::Rgb>());
/// The pixels the object cache holds between all its entries, at most: one receiver canvas,
/// 518,400 (DEC-8196 item 1). An object larger than this, or than what one composing may still
/// record (DEC-8196 item 3), is drawn by its macro each time, as before the cache; a page
/// whose objects hold more meets misses, never a refusal.
///
/// The balance (DEC-8220), measured on 14 December 2026 replaying a minute of Reef Minute's game
/// on oldvga: with one canvas its composings took 2.2 milliseconds on average, against 2.6
/// without the cache, and the cache held 591,000 bytes, 91 % of its bound; with two canvases
/// 2.05 milliseconds for 1.17 MB, with four 1.89 for 1.40 MB. One canvas is kept: the larger
/// bounds buy 8 and 15 % for twice and four times the memory every terminal may hold.
/// REQ-7743 item 2: memory, sized so that every object of a page whose objects together cover
/// the receiver's screen once is copied rather than drawn again.
pub const OBJECT_CACHE_PIXELS: usize = (RECEIVER_CANVAS_WIDTH as usize).saturating_mul(RECEIVER_CANVAS_HEIGHT as usize);
/// The entries the object cache holds, at most: one for each object of the largest
/// `NAPLPS_OBJECTS` record. Past it, the least recently used entry is dropped (DEC-8196).
/// REQ-7743 item 2: bounds the entries' list and the allocations' overhead.
pub const MAX_CACHED_OBJECTS: usize = OBJECTS_RECORD_MOST_OBJECTS;
/// The memory the object cache holds, at most (DEC-8196 item 1): an address and a bit for
/// each of [`OBJECT_CACHE_PIXELS`], each of [`MAX_CACHED_OBJECTS`] entries' allocation and the
/// byte its bits may round up to, and the entries' list.
/// REQ-7743 item 2, part of the derivation of [`MAX_HELD_BYTES`].
pub const MAX_OBJECT_CACHE_BYTES: usize = crate::terminal::object_cache::entry_bytes(OBJECT_CACHE_PIXELS)
    .saturating_add(MAX_CACHED_OBJECTS.saturating_mul(held_allocation(1)))
    .saturating_add(grown_vector_bytes(MAX_CACHED_OBJECTS, size_of::<crate::terminal::object_cache::Entry>()));
/// The memory a [`crate::Terminal`] or a [`crate::Validator`] holds between calls, at most,
/// besides the stroke font and the provided sets its caller gives it, which
/// [`crate::Terminal::held_bytes`] counts as given, and the canvas, which is the caller's: its
/// own structure, [`MAX_DEFINITION_BYTES`], [`MAX_MACRO_CALL_BYTES`], [`MAX_OBJECT_STATE_BYTES`],
/// [`MAX_READING_STATE_BYTES`], [`MAX_COMPOSED_COLOURS_BYTES`] and [`MAX_OBJECT_CACHE_BYTES`]:
/// 10,803,284 bytes on a 64-bit target (4,818,204 before DEC-8338 raised the macros and the
/// objects and DEC-8346 widened the records), of which the cache is 667,271, the definitions
/// 4,812,288 and the objects 3,080,256.
/// A server counts each reader at [`crate::Validator::held_bytes`], or at this figure without
/// asking (TODO-6854).
/// REQ-7743 item 2: the memory bound itself, derived above.
pub const MAX_HELD_BYTES: usize = size_of::<crate::Validator>()
    .saturating_add(MAX_DEFINITION_BYTES)
    .saturating_add(MAX_MACRO_CALL_BYTES)
    .saturating_add(MAX_OBJECT_STATE_BYTES)
    .saturating_add(MAX_READING_STATE_BYTES)
    .saturating_add(MAX_COMPOSED_COLOURS_BYTES)
    .saturating_add(MAX_OBJECT_CACHE_BYTES);

const _: () = assert!(MAX_BITMAP_WIDTH as u32 == u16::BITS);
const _: () = assert!(MAX_FRAME_NUMBER as usize + 1 == MAX_OBJECT_FRAMES);
const _: () = assert!(RECEIVER_CANVAS_PIXELS == 518_400);
const _: () = assert!(size_of::<crate::Validator>() >= size_of::<crate::Terminal>());
/// The objects of the record that makes the renderer hold the most (the derivation's figure,
/// stated in [`OBJECTS_RECORD_STATE_BYTES`]'s documentation, DEC-8346 item 4): as many as leave a
/// one-byte allocation, a frame list or a label, for every byte the body has left after their
/// fixed fields.
const RECORD_MOST_HELD_OBJECTS: usize = 303;
/// The bytes those objects carry in frames and labels, each its own allocation: 600.
const RECORD_MOST_HELD_CARRIED: usize = OBJECTS_RECORD_MAX_BODY_BYTES
    - OBJECTS_RECORD_HEADER_BYTES
    - RECORD_MOST_HELD_OBJECTS * OBJECTS_RECORD_OBJECT_BYTES;
const _: () = assert!(
    RECORD_MOST_HELD_CARRIED <= 2 * RECORD_MOST_HELD_OBJECTS && RECORD_MOST_HELD_CARRIED >= RECORD_MOST_HELD_OBJECTS
);
// The record of 303 objects is the largest where an object has its 64-bit size; with the smaller
// objects of a 32-bit target (armv7) another count holds the most, which
// `largest_objects_record_bytes` finds there, still within MAX_OBJECT_STATE_BYTES (below).
#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    OBJECTS_RECORD_STATE_BYTES
        == objects_held_bytes(
            RECORD_MOST_HELD_OBJECTS,
            RECORD_MOST_HELD_CARRIED + RECORD_MOST_HELD_CARRIED * ALLOCATION_OVERHEAD_BYTES
        )
);
const _: () = assert!(MAX_LABEL_BYTES == u8::MAX as usize && OBJECTS_RECORD_MOST_FRAMES < MAX_OBJECT_FRAMES);
const _: () = assert!(OBJECTS_RECORD_MOST_OBJECTS == 327 && OBJECTS_RECORD_MOST_FRAMES == 8_150);
const _: () = assert!(OBJECT_CACHE_PIXELS as u64 == RECEIVER_CANVAS_PIXELS);
// Every record the format allows is taken; the bound holds exactly MOST_HELD_OBJECTS of the
// objects of fewest bytes, and their places fit an object's slot (`Slot::index`, a u16).
const _: () = assert!(OBJECTS_RECORD_STATE_BYTES <= MAX_OBJECT_STATE_BYTES);
const _: () = assert!(objects_held_bytes(MOST_HELD_OBJECTS + 1, 0) > MAX_OBJECT_STATE_BYTES);
const _: () = assert!(MOST_HELD_OBJECTS <= u16::MAX as usize);
// A carried picture's definitions and its bytes behind a WAIT are held whole (DEC-8338).
const _: () = assert!(MAX_PICTURE_STREAM_BYTES <= MAX_ALL_MACRO_BYTES);
const _: () = assert!(MAX_PICTURE_STREAM_BYTES <= MAX_WAIT_HELD_BYTES);
// Every chain of distinct macros nests whole (section 5.5's 96 macros).
const _: () = assert!(MAX_MACRO_DEPTH >= DEFINABLE_CODES);
