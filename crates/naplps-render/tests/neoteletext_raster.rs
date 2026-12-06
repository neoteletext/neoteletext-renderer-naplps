//! DEC-7715, DEC-7716 item 1 and `docs/naplps-raster.md` RAS-11 in `naplps-render`: by default
//! the page is drawn on its own 960 by 540 raster, with nothing around it; `--double` at twice
//! the size, 1,920 by 1,080; `--width`, `--height` and `--border` a bare canvas in PP3's view.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::{SO, rectangle};

/// Renders `bytes` with `options` and returns the picture's bytes.
fn render(name: &str, bytes: &[u8], options: &[&str]) -> Vec<u8> {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("raster-{name}"));
    fs::create_dir_all(&base).unwrap();
    let page = base.join("page.nap");
    let out = base.join("page.ppm");
    fs::write(&page, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naplps-render")).args(options).arg(&page).arg(&out).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    fs::read(out).unwrap()
}

#[test]
fn the_raster_is_the_whole_picture_960_by_540_and_twice_that_doubled() {
    // RESET (opcode 2/0) with 010 in bits 4 to 6 (Table 15) clears the display to the drawing
    // colour, then a rectangle in another entry from the display's bottom left corner. A
    // rectangle of 64/256 by 16/256 of the unit screen is 240 by 60 dots, units being square
    // (DEC-7716 item 2), and the dot of its far edge.
    let mut bytes = vec![SO, 0x20, 0x50, 0x40];
    bytes.extend(rectangle(2, 0, 0, 64, 16));
    for (options, scale) in [(&[][..], 1), (&["--double"][..], 2)] {
        let (width, height) = (960 * scale, 540 * scale);
        let picture = render(&format!("raster-{width}"), &bytes, options);
        let header = format!("P6\n{width} {height}\n255\n");
        assert!(picture.starts_with(header.as_bytes()), "{options:?}: a picture of {width} by {height}");
        let at =
            |x: usize, y: usize| -> [u8; 3] { picture[header.len() + (y * width + x) * 3..][..3].try_into().unwrap() };
        let background = at(width - 1, 0);
        assert_ne!(at(0, height - 1), background, "{options:?}: the rectangle reaches the raster's bottom");
        assert_ne!(at(240 * scale, height - 1), background, "{options:?}: and its far edge's dot");
        assert_eq!(at(241 * scale, height - 1), background, "{options:?}: and no further across");
        assert_ne!(at(0, height - 61 * scale), background, "{options:?}: up to its far edge's line");
        assert_eq!(at(0, height - 62 * scale), background, "{options:?}: and no further up");
        assert_eq!(picture.len(), header.len() + width * height * 3);
    }
}

#[test]
fn a_size_or_a_border_draws_a_bare_canvas() {
    // RAS-11: --width and --height draw a bare canvas, the oracle's 640 by 480 among them; a
    // border alone surrounds the receiver's canvas (DEC-7716 item 3).
    let bytes = [SO];
    for (options, header) in [
        (&["--width", "640", "--height", "480"][..], "P6\n640 480\n255\n"),
        (&["--width", "320"][..], "P6\n320 540\n255\n"),
        (&["--border", "4"][..], "P6\n968 548\n255\n"),
    ] {
        let picture = render("bare", &bytes, options);
        assert!(picture.starts_with(header.as_bytes()), "{options:?}: {header:?}");
    }
}

#[test]
fn double_takes_no_size_or_border_and_neoteletext_is_gone() {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("raster-refused");
    fs::create_dir_all(&base).unwrap();
    let page = base.join("page.nap");
    fs::write(&page, [SO]).unwrap();
    for options in [&["--double", "--width", "640"][..], &["--double", "--border", "4"], &["--neoteletext"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_naplps-render"))
            .args(options)
            .arg(&page)
            .arg(base.join("out.ppm"))
            .output()
            .unwrap();
        assert!(!output.status.success(), "{options:?} is refused");
    }
}
