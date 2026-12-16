//! Replays a capture of what a receiver gave a terminal for one sub-page, and times each
//! composing: the stream's bytes, the objects, and the objects' animation states before each
//! composing, as the browser's decoder gave them. A capture is lines of text:
//!
//! - `N`: a new terminal;
//! - `S <hex>`: bytes of the stream (`-` for none), fed at once;
//! - `O <count>`, then that many `o` lines: the sub-page's objects;
//! - `r <object>`: one object redefined;
//! - `o <number> <kind> <shown> <detectable> <layer> <order> <x> <y> <width> <height> <origin x>
//!   <origin y> <cover> <hover> <pressed> <alternative> <frames in hex>`;
//! - `C [<number>=<state>]...`: the states that changed since the last `C`, then a composing.
//!   A state is `-` for none, or `<shown 0, 1 or 2 for none>,<x>:<y> or _,<layer or 255>,<order
//!   or _>,<frame or _>,0,<look>`.
//!
//! It is the instrument of the Reef Minute measurements (neoteletext-channel-naplpsdemo page
//! 108, December 2026); the capture is not kept in the repository, since it is a page's data.
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::unwrap_used,
    reason = "a test: a capture that does not parse is a failure, and the figures are printed"
)]

use std::time::{Duration, Instant};

use naplps::limits::{
    MAX_COMPOSE_WORK, MAX_HELD_BYTES, RECEIVER_CANVAS_HEIGHT, RECEIVER_CANVAS_WIDTH, WORK_CAP, WORK_PER_BYTE,
};
use naplps::{Animation, Canvas, Look, Object, ObjectKind, StrokeFont, Terminal, UnitScreenView};

/// The colour map's bits the browser's decoder gives a terminal: 16 entries.
const PALETTE_BITS: u32 = 4;

fn canvas() -> Canvas {
    Canvas::new(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT, UnitScreenView::NEOTELETEXT).unwrap()
}

fn font() -> StrokeFont {
    StrokeFont::parse(include_str!("../../../fonts/neoteletext.strokes")).unwrap()
}

fn terminal() -> Terminal {
    let mut terminal = Terminal::new(PALETTE_BITS);
    terminal.set_font(font());
    terminal
}

fn bytes(hex: &str) -> Vec<u8> {
    if hex == "-" {
        return Vec::new();
    }
    (0..hex.len()).step_by(2).map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap()).collect()
}

fn object(fields: &[&str]) -> Object {
    let number = |at: usize| fields[at].parse::<i64>().unwrap();
    Object {
        number: u16::try_from(number(0)).unwrap(),
        kind: if fields[1] == "Region" { ObjectKind::Region } else { ObjectKind::Macro },
        shown: fields[2] == "1",
        detectable: fields[3] == "1",
        layer: u8::try_from(number(4)).unwrap(),
        order: i8::try_from(number(5)).unwrap(),
        x: i16::try_from(number(6)).unwrap(),
        y: i16::try_from(number(7)).unwrap(),
        width: u16::try_from(number(8)).unwrap(),
        height: u16::try_from(number(9)).unwrap(),
        origin_x: i16::try_from(number(10)).unwrap(),
        origin_y: i16::try_from(number(11)).unwrap(),
        cover: u8::try_from(number(12)).unwrap(),
        hover: u8::try_from(number(13)).unwrap(),
        pressed: u8::try_from(number(14)).unwrap(),
        alternative: u8::try_from(number(15)).unwrap(),
        frames: bytes(fields[16]),
        label: String::new(),
    }
}

fn state(text: &str) -> Option<Animation> {
    if text == "-" {
        return None;
    }
    let parts: Vec<&str> = text.split(',').collect();
    let optional = |part: &str| (part != "_").then(|| part.parse::<i64>().unwrap());
    Some(Animation {
        shown: match parts[0] {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        },
        position: (parts[1] != "_").then(|| {
            let (x, y) = parts[1].split_once(':').unwrap();
            (x.parse().unwrap(), y.parse().unwrap())
        }),
        layer: Some(parts[2].parse::<u8>().unwrap()).filter(|layer| *layer != u8::MAX),
        order: optional(parts[3]).map(|order| i8::try_from(order).unwrap()),
        frame: optional(parts[4]).map(|frame| u16::try_from(frame).unwrap()),
        look: match parts[6] {
            "Hover" => Look::Hover,
            "Pressed" => Look::Pressed,
            "Alternative" => Look::Alternative,
            _ => Look::Normal,
        },
    })
}

/// What one replay measured.
struct Replayed {
    /// Each composing's time and work.
    composings: Vec<(Duration, u64)>,
    /// The most the stream's drawing spent beyond what its bytes had earned, against
    /// [`WORK_CAP`]: the share of its allowance it came nearest to using.
    stream_peak: u64,
    /// The most memory the terminal held, without the font it was given, against
    /// [`MAX_HELD_BYTES`].
    held_peak: usize,
    /// A hash of the composed picture at the end (FNV-1a over its pixels), to compare
    /// renderers by.
    picture: u64,
    /// The objects at the end, with their last states.
    objects: Vec<(Object, Option<Animation>)>,
}

/// Replays `capture` from its last `N`.
fn replay(capture: &str) -> Replayed {
    let lines: Vec<&str> = capture.lines().map(|line| line.strip_prefix("naplps-cap ").unwrap_or(line)).collect();
    let first = lines.iter().rposition(|line| *line == "N").unwrap_or(0);
    let mut terminal = terminal();
    let mut background = canvas();
    let mut presented = canvas();
    let mut objects: Vec<Object> = Vec::new();
    let mut states: std::collections::BTreeMap<u16, Option<Animation>> = std::collections::BTreeMap::new();
    let mut composings = Vec::new();
    let (mut stream_bytes, mut stream_peak, mut held_peak) = (0u64, 0u64, 0usize);
    let font_bytes = font().held_bytes();
    for line in &lines[first..] {
        let fields: Vec<&str> = line.split(' ').collect();
        match fields[0] {
            "S" => {
                let fed = bytes(fields[1]);
                let _ = terminal.feed(&mut background, &fed);
                stream_bytes += fed.len() as u64;
                stream_peak = stream_peak.max(terminal.work_spent().saturating_sub(stream_bytes * WORK_PER_BYTE));
                held_peak = held_peak.max(terminal.held_bytes() - font_bytes);
            }
            "O" => objects.clear(),
            "o" => {
                objects.push(object(&fields[1..]));
                terminal.set_objects(&objects).unwrap();
            }
            "r" => {
                let replaced = object(&fields[1..]);
                if let Some(place) = objects.iter().position(|held| held.number == replaced.number) {
                    objects[place] = replaced.clone();
                } else {
                    objects.push(replaced.clone());
                }
                terminal.replace_object(replaced).unwrap();
            }
            "C" => {
                for change in &fields[1..] {
                    let (number, text) = change.split_once('=').unwrap();
                    let number: u16 = number.parse().unwrap();
                    let given = state(text);
                    match given {
                        Some(animation) => assert!(terminal.set_animation(number, animation), "object {number} exists"),
                        None => {
                            let _ = terminal.clear_animation(number);
                        }
                    }
                    states.insert(number, given);
                }
                let start = Instant::now();
                terminal.compose(&background, &mut presented).unwrap();
                composings.push((start.elapsed(), terminal.compose_work().0));
                held_peak = held_peak.max(terminal.held_bytes() - font_bytes);
                let _ = terminal.take_damage();
            }
            _ => {}
        }
    }
    let objects =
        objects.into_iter().map(|object| (object.clone(), states.get(&object.number).copied().flatten())).collect();
    let picture = presented
        .pixels()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, pixel| (hash ^ u64::from(*pixel)).wrapping_mul(0x0100_0000_01b3));
    Replayed { composings, stream_peak, held_peak, picture, objects }
}

/// Replays the capture `NAPLPS_CAPTURE` names, printing each composing's time and work in
/// summary, then each object's cost alone, the costliest first.
#[test]
#[ignore = "needs a capture of a page (NAPLPS_CAPTURE), made by the browser's decoder"]
fn a_captured_page_composes() {
    let path = std::env::var("NAPLPS_CAPTURE").expect("NAPLPS_CAPTURE names a capture");
    let capture = std::fs::read_to_string(&path).unwrap();
    // Each `N` begins a new terminal: every one is replayed, the figures over them all, and
    // the objects of the last.
    let mut replayed = replay(&capture);
    let lines: Vec<&str> = capture.lines().collect();
    let starts: Vec<usize> =
        (0..lines.len()).filter(|&at| lines[at].strip_prefix("naplps-cap ").unwrap_or(lines[at]) == "N").collect();
    for pair in starts.windows(2) {
        let earlier = replay(&lines[pair[0]..pair[1]].join("\n"));
        replayed.composings.extend(earlier.composings);
        replayed.stream_peak = replayed.stream_peak.max(earlier.stream_peak);
        replayed.held_peak = replayed.held_peak.max(earlier.held_peak);
    }
    let mut times: Vec<f64> = replayed.composings.iter().map(|(time, _)| time.as_secs_f64() * 1000.0).collect();
    let total: f64 = times.iter().sum();
    let work: u64 = replayed.composings.iter().map(|(_, work)| work).sum();
    times.sort_by(f64::total_cmp);
    let count = times.len().max(1);
    println!(
        "{} composings: mean {:.2} ms, median {:.2} ms, worst {:.2} ms; work mean {} units, {:.2} ns a unit",
        times.len(),
        total / count as f64,
        times[times.len() / 2],
        times.last().copied().unwrap_or(0.0),
        work / count as u64,
        total * 1e6 / work.max(1) as f64
    );
    println!("the composed picture at the end hashes to {:016x}", replayed.picture);
    let percent = |used: f64, bound: f64| used * 100.0 / bound;
    let worst_work = replayed.composings.iter().map(|(_, work)| *work).max().unwrap_or(0);
    println!(
        "peaks against the bounds: composing work {worst_work} units, {:.2} % of MAX_COMPOSE_WORK; \
         stream work beyond its bytes' earning {} units, {:.2} % of WORK_CAP; memory held {} bytes, {:.2} % of \
         MAX_HELD_BYTES",
        percent(worst_work as f64, MAX_COMPOSE_WORK as f64),
        replayed.stream_peak,
        percent(replayed.stream_peak as f64, WORK_CAP as f64),
        replayed.held_peak,
        percent(replayed.held_peak as f64, MAX_HELD_BYTES as f64)
    );
    // Each object alone, in its last state, composed whole over the same stream.
    let mut alone = Vec::new();
    for (object, animation) in &replayed.objects {
        let mut terminal = terminal();
        let mut background = canvas();
        for line in capture.lines().map(|line| line.strip_prefix("naplps-cap ").unwrap_or(line)) {
            if let Some(hex) = line.strip_prefix("S ") {
                let _ = terminal.feed(&mut background, &bytes(hex));
            }
        }
        terminal.set_objects(core::slice::from_ref(object)).unwrap();
        if let Some(animation) = animation {
            assert!(terminal.set_animation(object.number, *animation));
        }
        let mut presented = canvas();
        terminal.compose(&background, &mut presented).unwrap();
        let mut presented = canvas();
        terminal.invalidate();
        let start = Instant::now();
        terminal.compose(&background, &mut presented).unwrap();
        alone.push((
            start.elapsed(),
            terminal.compose_work().0,
            object.number,
            object.frames.clone(),
            object.width,
            object.height,
        ));
    }
    alone.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    for (time, work, number, frames, width, height) in alone.iter().take(15) {
        println!(
            "object {number} ({width} by {height}, frames {frames:02x?}): {:.3} ms, {work} units, {:.1} ns a unit",
            time.as_secs_f64() * 1000.0,
            time.as_secs_f64() * 1e9 / (*work).max(1) as f64
        );
    }
}
