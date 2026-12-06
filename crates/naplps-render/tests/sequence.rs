//! `naplps-render --frames`: a page played into a sequence of pictures (neoteletext-common
//! `docs/animation.md`, ANIM-18; REQ-6531). The fixture is played twice and the two runs are
//! compared, and the pictures are checked against what ANIM-14 (a cycle), ANIM-6 (a move) and
//! ANIM-20 (WAIT and BLINK on ticks) say each tick shows.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{DEF_MACRO, END, HEADER, HEIGHT, WIDTH, colour, rectangle};

/// The sequence's format: raised, with the reason, when a change alters any picture
/// (DEVELOPMENT.md section 8). 1: the first sequence, 18 November 2026. 2: the objects in
/// raster dots on a 640 by 480 canvas (DEC-6853, RAS-4), 19 November 2026. 3: the objects in
/// dots of the 960 by 540 raster, shown on the 640 by 480 canvas in PP3's view (DEC-7716 items
/// 1 and 3), and placed again in its dots, 6 December 2026.
const SEQUENCE_FORMAT: u32 = 3;
/// The page: macros 2/0 to 2/3, a rectangle of entries 3 to 6 each; a rectangle of entry 1
/// that blinks to entry 7, 5 tenths on and 5 off; a WAIT of 2 tenths; a rectangle of entry 2.
fn page() -> Vec<u8> {
    let mut page = Vec::new();
    for frame in 0..4u8 {
        page.extend([DEF_MACRO, 0x20 + frame]);
        page.extend(rectangle(3 + frame, 0, 0, 16, 16));
        page.push(END);
    }
    page.extend(rectangle(1, 0, 0, 64, 32));
    page.extend([0x3F, 0x40 | (7 << 2), 0x45, 0x45, 0x40]);
    page.extend([0x3D, 0x5C, 0x42]);
    page.extend(rectangle(2, 128, 0, 64, 32));
    page
}

/// In raster dots (RAS-4): the macros' rectangle of 16/256 each way at the raster's bottom
/// left is the 61 dots by 61 lines from (0, 479) (DEC-7716 items 1 and 2: square units, 60 dots
/// and the dot of the far edge), drawn on PP3's 640 by 480 canvas in PP3's view.
const OBJECTS: &str = "# one four-frame sprite and a region that covers part of the page\n\
                       macro 1 2 0 450 95 61 61 0 479 20,21,22,23\n\
                       region 2 1 0 0 479 60 61 9\n";

const SCRIPT: &str = "0 cycle 1 0 3 2\n\
                      10 move 1 20 0 relative\n\
                      12 hide 2\n\
                      14 stop_cycle 1\n\
                      14 frame 1 3\n\
                      99 show 7\n";

/// Plays the fixture into `directory` and returns each picture's tick and bytes.
fn play(directory: &Path) -> Vec<(u32, Vec<u8>)> {
    let _ = fs::remove_dir_all(directory);
    fs::create_dir_all(directory).unwrap();
    let file = |name: &str, content: &[u8]| {
        let path = directory.join(name);
        fs::write(&path, content).unwrap();
        path
    };
    let page = file("page.nap", &page());
    let objects = file("objects.txt", OBJECTS.as_bytes());
    let script = file("script.txt", SCRIPT.as_bytes());
    let output = Command::new(env!("CARGO_BIN_EXE_naplps-render"))
        .args(["--width", "640", "--height", "480", "--frames", "40", "--frame-step", "3", "--objects"])
        .arg(&objects)
        .arg("--script")
        .arg(&script)
        .arg(&page)
        .arg(directory.join("frame.ppm"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mut pictures = Vec::new();
    for tick in 0..40u32 {
        let path = directory.join(format!("frame-{tick:05}.ppm"));
        if let Ok(bytes) = fs::read(path) {
            pictures.push((tick, bytes));
        }
    }
    pictures
}

#[test]
fn a_page_played_twice_gives_the_same_pictures_and_they_are_the_animation() {
    assert_eq!(SEQUENCE_FORMAT, 3);
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let first = play(&base.join("sequence-first"));
    let second = play(&base.join("sequence-second"));
    // ANIM-18: a picture every 3 ticks, and always the last.
    let ticks: Vec<u32> = first.iter().map(|(tick, _)| *tick).collect();
    assert_eq!(ticks, vec![0, 3, 6, 9, 12, 15, 18, 21, 24, 27, 30, 33, 36, 39]);
    assert!(first == second, "the pictures of a run are the same on every run");
    let picture = |tick: u32| &first.iter().find(|(of, _)| *of == tick).unwrap().1;
    assert!(first.iter().all(|(_, bytes)| bytes.len() == HEADER + WIDTH * HEIGHT * 3));
    // The default colour map's entries, read from where nothing else draws.
    let black = colour(picture(0), 639, 0);
    let entry = |number: u8| {
        // The stream's rectangle of entry 1 and, after the WAIT, of entry 2; the sprite's
        // frames are entries 3 to 6 and the region's cover is entry 9.
        match number {
            2 => colour(picture(39), 330, 470),
            other => panic!("entry {other} is not read by this test"),
        }
    };
    // ANIM-20, WAIT: 2 tenths are 12 ticks, so the second rectangle appears at tick 12.
    assert_eq!(colour(picture(9), 330, 470), black, "tick 9: the WAIT is still played");
    assert_ne!(colour(picture(12), 330, 470), black, "tick 12: what follows the WAIT is drawn");
    assert_eq!(colour(picture(12), 330, 470), entry(2));
    // ANIM-20, BLINK: 5 tenths on and 5 off from tick 0, so the colour changes at tick 30.
    let blinking = |tick: u32| colour(picture(tick), 100, 470);
    assert_eq!(blinking(0), blinking(27));
    assert_ne!(blinking(27), blinking(30));
    assert_eq!(blinking(30), blinking(39));
    // ANIM-14: the cycle starts at tick 1 with a period of 2: frame ((t - 1) / 2) mod 4. Row
    // 208 of the 640 by 480 canvas in PP3's view, whose top is 210 lines above the raster and
    // whose rows are 750/480 lines each, is raster line 115, inside the sprite's lines 95 to
    // 155.
    let sprite = |tick: u32, x: usize| colour(picture(tick), x, 208);
    let frames: Vec<[u8; 3]> = [0, 3, 6, 9].iter().map(|&tick| sprite(tick, 310)).collect();
    assert_eq!(frames[0], frames[3], "ticks 0 and 9 both show frame 0");
    assert_ne!(frames[0], frames[1], "tick 3 shows frame 1");
    assert_ne!(frames[1], frames[2], "tick 6 shows frame 2");
    // ANIM-6: the relative move at tick 10 takes the sprite 20 dots right, leaving nothing:
    // columns 305 and 350 of the canvas, 3/2 dots each, are dots 458 and 525, the sprite's
    // dots 450 to 510 before and 470 to 530 after.
    assert_eq!(sprite(12, 305), black, "the sprite has left its old place");
    assert_ne!(sprite(12, 350), black, "and is drawn 20 dots to the right");
    assert_eq!(sprite(9, 350), black);
    // `frame` at tick 14 stops the cycle on frame 3.
    assert_eq!(sprite(15, 350), sprite(39, 350));
    assert_ne!(sprite(15, 350), frames[0]);
    // ANIM-11: the region hidden at tick 12 is its cover over the stream's rectangle.
    assert_eq!(colour(picture(9), 20, 460), blinking(9), "shown, the region is the stream's picture");
    assert_ne!(colour(picture(12), 20, 460), blinking(12), "hidden, it is its cover");
}

#[test]
fn options_that_do_not_go_together_are_refused() {
    let run = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_naplps-render")).args(arguments).output().unwrap();
        (output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
    };
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    let out = concat!(env!("CARGO_TARGET_TMPDIR"), "/refused.ppm");
    for arguments in [
        ["--frames", "0", manifest, out].as_slice(),
        ["--frames", "36001", manifest, out].as_slice(),
        ["--frames", "5", "--frame-step", "0", manifest, out].as_slice(),
        ["--frames", "5", "--tenths", "3", manifest, out].as_slice(),
        ["--frames", "5", "--stage", "1", manifest, out].as_slice(),
        ["--script", manifest, manifest, out].as_slice(),
        ["--frame-step", "2", manifest, out].as_slice(),
    ] {
        let (code, message) = run(arguments);
        assert_eq!(code, Some(2), "{arguments:?}: {message}");
    }
}

/// `--pace` (DEC-7031 item 3): without `--frames`, and any value but two whole numbers of at
/// least 1 about a slash, is refused with exit status 2 and draws nothing.
#[test]
fn a_pace_without_frames_or_not_two_whole_numbers_of_at_least_1_is_refused() {
    let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/examples/pages/02-shapes.nap");
    let out = concat!(env!("CARGO_TARGET_TMPDIR"), "/pace-refused.ppm");
    let shown = concat!(env!("CARGO_TARGET_TMPDIR"), "/pace-refused-00000.ppm");
    let run = |arguments: &[&str]| {
        let _ = fs::remove_file(out);
        let _ = fs::remove_file(shown);
        let output = Command::new(env!("CARGO_BIN_EXE_naplps-render")).args(arguments).output().unwrap();
        let wrote = Path::new(out).exists() || Path::new(shown).exists();
        (output.status.code(), wrote, String::from_utf8_lossy(&output.stderr).into_owned())
    };
    let (code, wrote, message) = run(&["--pace", "1200/600", page, out]);
    assert_eq!((code, wrote), (Some(2), false), "{message}");
    assert_eq!(message, "naplps-render: --script, --frame-step and --pace need --frames\n");
    for value in ["5", "0/5", "5/0", "a/b", "0/0", "/5", "5/", "-1/5", "5/6/7", "4294967296/1", ""] {
        let (code, wrote, message) = run(&["--frames", "5", "--pace", value, page, out]);
        assert_eq!((code, wrote), (Some(2), false), "--pace {value:?}: {message}");
        assert_eq!(
            message,
            format!("naplps-render: --pace is BYTES/TICKS, each at least 1, such as 1200/600; {value:?} is not\n"),
            "--pace {value:?}"
        );
    }
    let (code, _, message) = run(&["--frames", "5", "--pace", page, out]);
    assert_eq!(code, Some(2), "a missing value: {message}");
    // The largest whole number is taken: the whole page on the first tick.
    let (code, wrote, message) = run(&["--frames", "2", "--pace", "4294967295/1", page, out]);
    let wrote = wrote || Path::new(concat!(env!("CARGO_TARGET_TMPDIR"), "/pace-refused-00001.ppm")).exists();
    assert_eq!((code, wrote, message.as_str()), (Some(0), true, ""));
}

/// `--pace` too slow for the ticks asked for says so on standard error, with the bytes still
/// held, and still writes its pictures; fast enough, it says nothing.
#[test]
fn a_page_not_painted_whole_in_the_frames_asked_for_is_reported() {
    let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/examples/pages/02-shapes.nap");
    let length = fs::metadata(page).unwrap().len();
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pace-short");
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let out = directory.join("frame.ppm");
    let run = |frames: &str, pace: &str| {
        Command::new(env!("CARGO_BIN_EXE_naplps-render"))
            .args(["--frames", frames, "--pace", pace, page])
            .arg(&out)
            .output()
            .unwrap()
    };
    // Five frames are ticks 0 to 4: four ticks of 3 bytes in 2, 6 bytes given.
    let output = run("5", "3/2");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "naplps-render: the page is not painted whole in 5 ticks at --pace: {} bytes are still held\n",
            length - 6
        )
    );
    assert!(directory.join("frame-00004.ppm").exists());
    // Two bytes in a tick: painted whole on tick ceil(length / 2).
    let enough = length.div_ceil(2) + 1;
    let output = run(&enough.to_string(), "2/1");
    assert_eq!((output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned()), (Some(0), String::new()));
    let output = run(&(enough - 1).to_string(), "2/1");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "naplps-render: the page is not painted whole in {} ticks at --pace: {} bytes are still held\n",
            enough - 1,
            length - 2 * (enough - 2)
        )
    );
}
