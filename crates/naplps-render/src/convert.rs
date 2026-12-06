//! `naplps-render convert`: converts a NAPLPS picture authored on the unit screen as PP3 shows
//! it to NeoTeletext's 960 by 540 raster with [`naplps::widen`] (DEC-7716 items 14 and 15), and
//! verifies the result by drawing both.
//!
//! ```text
//! naplps-render convert [--font FILE] [--teletext ENGINE] [--report FILE] [--compare OUT.ppm] [--crop | --crop-entry N] IN OUT
//! ```
//!
//! `--crop` crops the result to the old screen with [`naplps::widen::crop_bands`]: the side
//! bands are painted in the page's background after everything the picture draws, for a
//! picture whose composition ends at the old screen's edge. `--crop-entry N` crops in the
//! colour-map entry N instead, for a picture whose cleared background PP3 never showed.
//!
//! **Verification by drawing** (DEC-7716 item 15). The original is drawn in PP3's view on a
//! canvas of 1,382 by 1,080, which shows the old visible unit screen at the converted picture's
//! scale, and the result in NeoTeletext's view on 1,920 by 1,080, the raster doubled; the
//! result's columns 269 to 1,650, where the old screen lands (7/50 and 43/50 of 1,920 are
//! 268.8 and 1,651.2), are compared with the original's 1,382, pixel by pixel in colour. The
//! report gives the share of pixels that differ, the mean square error over the three primaries
//! (0 to 65,025), and the pixels of the side bands, columns 0 to 263 and 1,656 to 1,919 (two
//! dots beyond each edge of the old screen), that are not the page's background (with
//! `--crop-entry`, that entry's colour): drawing the old screen never showed. `--compare` writes the
//! two drawings side by side at half size, for looking at.
//!
//! The exit status is 0 when the picture was converted, 1 when [`naplps::widen`] refused it
//! or `--crop` could not crop it (the report says why) and 2 when the conversion could not run.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use naplps::widen::{self, Widened};
use naplps::{Canvas, Rgb, StrokeFont, Terminal, UnitScreenView};

use crate::DEFAULT_PALETTE_BITS;

/// The usage line.
pub const USAGE: &str = "usage: naplps-render convert [--font FILE] [--teletext ENGINE] [--report FILE] [--compare OUT.ppm] [--crop | --crop-entry N] IN OUT";

/// The converted picture's canvas: the raster doubled (RAS-11), 1,920 by 1,080.
const WIDE_WIDTH: u32 = 2 * naplps::limits::RASTER_WIDTH;
/// See [`WIDE_WIDTH`].
const WIDE_HEIGHT: u32 = 2 * naplps::limits::RASTER_HEIGHT;
/// The first column of the converted canvas compared: 7/50 of 1,920 is 268.8, so 269 is the
/// first column wholly inside the old screen.
const COMPARED_FIRST: u32 = 269;
/// The original's canvas width, and the columns compared: 18/25 of 1,920 is 1,382.4.
const ORIGINAL_WIDTH: u32 = 1382;
/// The last column of the left band. The old screen's edges land on dots 134.4 and 825.6; a
/// shape that reaches an edge (x = 1 included, which PP3's screen does not show) rounds to the
/// dot beside it and a one-dot line on it is a dot wide: on the 226 samples' first run (6
/// December 2026) 30 drew only there, all on dots 826 and 827. The bands are what lies two
/// dots beyond: dots 0 to 131 and 828 to 959, columns 0 to 263 and 1,656 to 1,919 at twice
/// the raster's size.
const LEFT_BAND_END: u32 = 263;
/// The first column of the right band: see [`LEFT_BAND_END`].
const RIGHT_BAND_START: u32 = 1656;
/// The side-by-side picture is drawn at half the size of the drawings.
const COMPARE_STEP: u32 = 2;

// The compared columns fit both canvases, and the bands lie outside them.
const _: () = assert!(COMPARED_FIRST + ORIGINAL_WIDTH <= RIGHT_BAND_START);
const _: () = assert!(LEFT_BAND_END < COMPARED_FIRST && RIGHT_BAND_START < WIDE_WIDTH);
// The original's canvas shows PP3's 25/32 at the scale of the converted picture: 1,382 by
// 1,080 is within half a pixel of 1,382.4 by 1,080.
const _: () = assert!(WIDE_HEIGHT == 1080);

/// What the conversion found: the report's text, and whether the picture was refused.
pub struct Outcome {
    /// The report, one finding a line.
    pub report: String,
    /// Whether [`naplps::widen`] refused the picture.
    pub refused: bool,
}

/// Runs the conversion on the command line's arguments after `convert`.
///
/// # Errors
///
/// A message when the conversion cannot run: an unknown option, a missing operand, or a file
/// that cannot be read or written.
pub fn run(arguments: impl Iterator<Item = String>) -> Result<Outcome, String> {
    let mut font_path = None;
    let mut teletext_path = None;
    let mut report_path = None;
    let mut compare_path = None;
    let mut crop = None;
    let mut operands = Vec::new();
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        let mut value = |name: &str| arguments.next().ok_or_else(|| format!("{name} needs a value"));
        match argument.as_str() {
            "--font" => font_path = Some(value("--font")?),
            "--teletext" => teletext_path = Some(value("--teletext")?),
            "--report" => report_path = Some(value("--report")?),
            "--compare" => compare_path = Some(value("--compare")?),
            "--crop" => crop = Some(None),
            "--crop-entry" => {
                let text = value("--crop-entry")?;
                let entry = text.parse::<u8>().map_err(|error| format!("--crop-entry {text}: {error}"))?;
                crop = Some(Some(entry));
            }
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other => operands.push(other.to_owned()),
        }
    }
    let [in_path, out_path] = operands.as_slice() else {
        return Err(USAGE.to_owned());
    };
    let page = crate::read_page(in_path)?;
    let font = match &font_path {
        Some(path) => {
            let text = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
            Some(Arc::new(StrokeFont::parse(&text).map_err(|error| format!("{path}: {error}"))?))
        }
        None => None,
    };
    let sets = match &teletext_path {
        Some(path) => crate::teletext_sets::load(Path::new(path))?.into_iter().map(Arc::new).collect(),
        None => Vec::new(),
    };
    let mut report = format!("{in_path}: {} bytes\n", page.len());
    let widened =
        widen::widen(&page, font.as_ref()).map_err(|refused| format!("refused: {refused}")).and_then(|mut widened| {
            if let Some(entry) = crop {
                widened.stream = widen::crop_bands(&widened.stream, font.as_ref(), entry)
                    .ok_or("refused: the side bands cannot be cropped where the stream ends, or in that entry")?;
            }
            Ok(widened)
        });
    let outcome = match widened {
        Ok(widened) => {
            fs::write(out_path, &widened.stream).map_err(|error| format!("{out_path}: {error}"))?;
            describe(&mut report, &widened);
            match crop {
                Some(None) => report.push_str("cropped: the side bands painted in the page's background at the end\n"),
                Some(Some(entry)) => {
                    let _ = writeln!(report, "cropped: the side bands painted in colour-map entry {entry} at the end");
                }
                None => {}
            }
            let drawings = Drawings::new(&page, &widened.stream, font.as_ref(), &sets, crop.flatten())?;
            drawings.verify(&mut report);
            if let Some(path) = &compare_path {
                drawings.write_side_by_side(path)?;
            }
            Outcome { report, refused: false }
        }
        Err(refused) => {
            let _ = writeln!(report, "{refused}");
            Outcome { report, refused: true }
        }
    };
    if let Some(path) = &report_path {
        fs::write(path, &outcome.report).map_err(|error| format!("{path}: {error}"))?;
    }
    Ok(outcome)
}

/// The report's lines on what was converted.
fn describe(report: &mut String, widened: &Widened) {
    let done = &widened.report;
    let _ = writeln!(report, "converted: {} bytes", widened.stream.len());
    let _ = writeln!(report, "operands mapped: {}; colours written again: {}", done.operands, done.colours);
    let _ = writeln!(
        report,
        "made explicit: {} positions, {} text fields, {} domains, {} textures, {} fields; inexact: {}",
        done.positions, done.text_fields, done.domains, done.textures, done.fields, done.inexact
    );
    let _ = writeln!(
        report,
        "macros: {} in place, {} expanded at {} calls, {} DEFP unwrapped",
        done.macros_in_place, done.macros_expanded, done.calls_expanded, done.defp_unwrapped
    );
}

/// The mean colour of the [`COMPARE_STEP`] by [`COMPARE_STEP`] pixels `at` gives from (0, 0).
fn mean(at: impl Fn(u32, u32) -> Rgb) -> Rgb {
    let mut sums = [0u32; 3];
    for dy in 0..COMPARE_STEP {
        for dx in 0..COMPARE_STEP {
            for (sum, value) in sums.iter_mut().zip(at(dx, dy)) {
                *sum = sum.saturating_add(u32::from(value));
            }
        }
    }
    let count = COMPARE_STEP.saturating_mul(COMPARE_STEP);
    sums.map(|sum| u8::try_from(sum.checked_div(count).unwrap_or(0)).unwrap_or(u8::MAX))
}

/// The original and the converted picture, each drawn as its verification asks.
struct Drawings {
    original: Canvas,
    original_colours: Vec<Rgb>,
    converted: Canvas,
    converted_colours: Vec<Rgb>,
    background: Rgb,
}

impl Drawings {
    fn new(
        page: &[u8],
        widened: &[u8],
        font: Option<&Arc<StrokeFont>>,
        sets: &[Arc<naplps::BitmapSet>],
        band_entry: Option<u8>,
    ) -> Result<Self, String> {
        let draw =
            |stream: &[u8], width: u32, height: u32, view: UnitScreenView| -> Result<(Canvas, Vec<Rgb>, Rgb), String> {
                let mut canvas = Canvas::new(width, height, view).map_err(|error| error.to_string())?;
                let mut terminal = Terminal::new(DEFAULT_PALETTE_BITS);
                if let Some(font) = font {
                    terminal.set_font(Arc::clone(font));
                }
                for (number, set) in sets.iter().enumerate() {
                    let number = u8::try_from(number).map_err(|error| error.to_string())?;
                    terminal.set_teletext_set(number, Arc::clone(set)).map_err(|error| error.to_string())?;
                }
                terminal.feed(&mut canvas, stream);
                terminal.finish(&mut canvas);
                let colours = terminal.palette().at(0);
                // The bands' colour: the background, or the entry they were cropped in.
                let entry = band_entry.unwrap_or_else(|| terminal.screen_colour());
                let background = colours.get(usize::from(entry)).copied().unwrap_or([0, 0, 0]);
                Ok((canvas, colours, background))
            };
        let (original, original_colours, _) = draw(page, ORIGINAL_WIDTH, WIDE_HEIGHT, UnitScreenView::PP3)?;
        let (converted, converted_colours, background) =
            draw(widened, WIDE_WIDTH, WIDE_HEIGHT, UnitScreenView::NEOTELETEXT)?;
        Ok(Self { original, original_colours, converted, converted_colours, background })
    }

    fn original_at(&self, x: u32, y: u32) -> Rgb {
        self.original
            .pixel(x, y)
            .and_then(|entry| self.original_colours.get(usize::from(entry)).copied())
            .unwrap_or([0, 0, 0])
    }

    fn converted_at(&self, x: u32, y: u32) -> Rgb {
        self.converted
            .pixel(x, y)
            .and_then(|entry| self.converted_colours.get(usize::from(entry)).copied())
            .unwrap_or([0, 0, 0])
    }

    /// The report's lines on the comparison.
    fn verify(&self, report: &mut String) {
        let mut differing: u64 = 0;
        let mut squares: u64 = 0;
        for y in 0..WIDE_HEIGHT {
            for x in 0..ORIGINAL_WIDTH {
                let (old, new) = (self.original_at(x, y), self.converted_at(x.saturating_add(COMPARED_FIRST), y));
                if old != new {
                    differing = differing.saturating_add(1);
                }
                for (a, b) in old.iter().zip(new) {
                    let difference = u64::from(a.abs_diff(b));
                    squares = squares.saturating_add(difference.saturating_mul(difference));
                }
            }
        }
        let mut band: u64 = 0;
        for y in 0..WIDE_HEIGHT {
            for x in (0..=LEFT_BAND_END).chain(RIGHT_BAND_START..WIDE_WIDTH) {
                if self.converted_at(x, y) != self.background {
                    band = band.saturating_add(1);
                }
            }
        }
        let compared = u64::from(ORIGINAL_WIDTH).saturating_mul(u64::from(WIDE_HEIGHT));
        // Hundredths of a per cent, and hundredths of the mean square error, in whole numbers.
        let share = differing.saturating_mul(10_000).checked_div(compared).unwrap_or(0);
        let error = squares.saturating_mul(100).checked_div(compared.saturating_mul(3)).unwrap_or(0);
        let _ = writeln!(report, "differing: {differing} of {compared} pixels, {}.{:02} %", share / 100, share % 100);
        let _ = writeln!(report, "mean square error: {}.{:02}", error / 100, error % 100);
        let _ = writeln!(report, "band pixels not the background: {band}");
    }

    /// Writes the original and the converted drawing side by side at half size, each pixel the
    /// mean of the four it stands for (a pattern of one-pixel hatching shows as its mean colour
    /// in both, where taking every other pixel would show whichever phase each happens to
    /// have), with a column of white between them, as a binary PPM.
    fn write_side_by_side(&self, path: &str) -> Result<(), String> {
        let left = ORIGINAL_WIDTH / COMPARE_STEP;
        // A white rule four pixels wide between the two.
        let gap = 4;
        let right = WIDE_WIDTH / COMPARE_STEP;
        let width = left.saturating_add(gap).saturating_add(right);
        let height = WIDE_HEIGHT / COMPARE_STEP;
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        for y in 0..height {
            let source_y = y.saturating_mul(COMPARE_STEP);
            for x in 0..width {
                let colour = if x < left {
                    mean(|dx, dy| {
                        self.original_at(x.saturating_mul(COMPARE_STEP).saturating_add(dx), source_y.saturating_add(dy))
                    })
                } else if x < left.saturating_add(gap) {
                    [u8::MAX; 3]
                } else {
                    let source_x = x.saturating_sub(left).saturating_sub(gap).saturating_mul(COMPARE_STEP);
                    mean(|dx, dy| self.converted_at(source_x.saturating_add(dx), source_y.saturating_add(dy)))
                };
                ppm.extend_from_slice(&colour);
            }
        }
        let mut file = fs::File::create(path).map_err(|error| format!("{path}: {error}"))?;
        file.write_all(&ppm).map_err(|error| format!("{path}: {error}"))
    }
}
