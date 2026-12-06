//! `naplps-render convert`, the conversion of a picture authored for PP3's screen to
//! NeoTeletext's 960 by 540 raster with its verification by drawing (DEC-7716 items 14 and 15,
//! TODO-7718 step 6), and the thresholds fixed from its first full run over the samples and
//! the corpus (6 December 2026).
#![allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    reason = "a test: fixed inputs within range, and failure is a panic"
)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::rectangle;

/// SO: the PDI set into use.
const SO: u8 = 0x0E;
/// DOMAIN with three dimensions (section 5.3.2.2.4).
const THREE_DIMENSIONAL_DOMAIN: [u8; 2] = [0x21, 0x40 | 0b10_0000];

/// The folder a test writes its files in.
fn folder(name: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("convert-{name}"));
    fs::create_dir_all(&base).unwrap();
    base
}

/// Converts `page`, writing the result and the report in `base`.
fn convert(base: &Path, page: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_naplps-render"))
        .arg("convert")
        .arg("--font")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fonts/neoteletext.strokes"))
        .arg("--report")
        .arg(base.join("report.txt"))
        .arg(page)
        .arg(base.join("converted.nap"))
        .output()
        .unwrap()
}

/// Converts `bytes` as a page of the test's own.
fn convert_bytes(name: &str, bytes: &[u8]) -> (Output, String, PathBuf) {
    let base = folder(name);
    let page = base.join("page.nap");
    fs::write(&page, bytes).unwrap();
    let output = convert(&base, &page);
    let report = String::from_utf8(output.stdout.clone()).unwrap();
    (output, report, base)
}

#[test]
fn a_page_is_converted_verified_and_reported() {
    let mut page = vec![SO];
    page.extend(rectangle(1, 32, 32, 64, 32));
    let (output, report, base) = convert_bytes("clean", &page);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.contains("operands mapped: "), "{report}");
    assert!(report.contains("band pixels not the background: 0"), "{report}");
    assert!(report.contains("differing: "), "{report}");
    assert_eq!(fs::read_to_string(base.join("report.txt")).unwrap(), report);
    assert!(fs::read(base.join("converted.nap")).unwrap().len() > page.len());
}

#[test]
fn a_refused_page_exits_one_and_says_why() {
    let mut page = vec![SO];
    page.extend(THREE_DIMENSIONAL_DOMAIN);
    let (output, report, base) = convert_bytes("refused", &page);
    assert_eq!(output.status.code(), Some(1), "{report}");
    assert!(report.contains("refused: a three-dimensional DOMAIN at byte 1"), "{report}");
    assert!(!base.join("converted.nap").exists() || fs::read(base.join("converted.nap")).unwrap().is_empty());
}

#[test]
fn drawing_beyond_the_old_screen_shows_in_the_bands() {
    // A rectangle from x = 0.75 to 1.25: PP3 shows a quarter of it, the bands the rest.
    let mut page = vec![SO];
    page.extend(rectangle(1, 192, 32, 128, 32));
    let (output, report, _) = convert_bytes("bands", &page);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(!report.contains("band pixels not the background: 0"), "{report}");
}

/// Converts the rectangle of the test above, drawn into the right band, with `crop`.
fn convert_cropped(name: &str, crop: &[&str]) -> (Output, String) {
    let base = folder(name);
    let page = base.join("page.nap");
    let mut bytes = vec![SO];
    bytes.extend(rectangle(1, 192, 32, 128, 32));
    fs::write(&page, &bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_naplps-render"))
        .arg("convert")
        .args(crop)
        .arg(&page)
        .arg(base.join("converted.nap"))
        .output()
        .unwrap();
    let report = String::from_utf8(output.stdout.clone()).unwrap();
    (output, report)
}

#[test]
fn crop_paints_the_bands_in_the_background() {
    let (output, report) = convert_cropped("crop", &["--crop"]);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.contains("cropped: the side bands painted in the page's background at the end"), "{report}");
    assert!(report.contains("band pixels not the background: 0"), "{report}");
}

#[test]
fn crop_entry_paints_the_bands_in_that_entry() {
    let (output, report) = convert_cropped("crop-entry", &["--crop-entry", "2"]);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report.contains("cropped: the side bands painted in colour-map entry 2 at the end"), "{report}");
    // Counted against entry 2's colour, which the bands are wholly.
    assert!(report.contains("band pixels not the background: 0"), "{report}");
    let (output, report) = convert_cropped("crop-entry-outside", &["--crop-entry", "16"]);
    assert_eq!(output.status.code(), Some(1), "a 16-entry map has no entry 16: {report}");
}

/// What one conversion's report says.
struct Found {
    differing: f64,
    error: f64,
    band: u64,
    refused: Option<String>,
}

fn read_report(report: &str) -> Found {
    let after = |prefix: &str| report.lines().find_map(|line| line.strip_prefix(prefix)).map(str::to_owned);
    let refused = after("refused: ");
    let differing = after("differing: ")
        .map_or(0.0, |line| line.rsplit(", ").next().unwrap().trim_end_matches(" %").parse().unwrap());
    let error = after("mean square error: ").map_or(0.0, |value| value.parse().unwrap());
    let band = after("band pixels not the background: ").map_or(0, |value| value.parse().unwrap());
    Found { differing, error, band, refused }
}

/// The pages under `folder` at any depth, except converted copies.
fn pages(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        let converted = path.file_name().unwrap().to_string_lossy().to_lowercase().ends_with(".960x540.nap");
        if path.is_dir() {
            found.extend(pages(&path));
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("nap")) && !converted {
            found.push(path);
        }
    }
    found.sort();
    found
}

/// Converts every page, eight at once, and returns each page's name (its path under `root`,
/// without the extension) with its report.
fn convert_all(root: &Path, name: &str) -> Vec<(String, Found)> {
    let all = pages(root);
    let base = folder(name);
    let chunks: Vec<Vec<(usize, PathBuf)>> =
        (0..8).map(|shard| all.iter().cloned().enumerate().filter(|(index, _)| index % 8 == shard).collect()).collect();
    let mut found: Vec<(usize, String, Found)> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                let base = &base;
                scope.spawn(move || {
                    chunk
                        .into_iter()
                        .map(|(index, page)| {
                            let own = base.join(index.to_string());
                            fs::create_dir_all(&own).unwrap();
                            let output = convert(&own, &page);
                            assert!(
                                matches!(output.status.code(), Some(0 | 1)),
                                "{} failed to convert",
                                page.display()
                            );
                            let report = String::from_utf8(output.stdout).unwrap();
                            let relative = page.strip_prefix(root).unwrap().with_extension("");
                            (index, relative.to_string_lossy().into_owned(), read_report(&report))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect()
    });
    found.sort_by_key(|(index, ..)| *index);
    found.into_iter().map(|(_, name, found)| (name, found)).collect()
}

/// The thresholds fixed from the first full run (6 December 2026; DEC-7716 item 15): the share
/// of differing pixels, which is mostly hatching and mask fills tiled from the canvas's origin,
/// which the shift of 134.4 dots moves to another phase, and stroke text drawn at another size.
/// Measured: the samples' median 2.22 %, 90th percentile 4.48 %, most 28.99 % (077, scanline
/// hatching); the corpus's median 1.20 %, 90th percentile 4.92 %, most 26.42 % (momiji, mask
/// fills). Mean square error at most 2,193 (samples) and 5,193 (corpus, lion's mask fills).
struct Thresholds {
    median: f64,
    ninetieth: f64,
    most: f64,
    error: f64,
}

/// The thresholds both sets are held to: the first run's figures rounded up.
const THRESHOLDS: Thresholds = Thresholds { median: 2.5, ninetieth: 5.0, most: 30.0, error: 5_500.0 };

/// Holds `found` to [`THRESHOLDS`], and checks that exactly `refused` are refused and exactly
/// `bands` draw in the side bands.
fn hold(found: &[(String, Found)], refused: &[(&str, &str)], bands: &[&str]) {
    let converted: Vec<&(String, Found)> = found.iter().filter(|(_, found)| found.refused.is_none()).collect();
    let mut shares: Vec<f64> = converted.iter().map(|(_, found)| found.differing).collect();
    shares.sort_by(f64::total_cmp);
    let at = |percent: usize| shares[(shares.len() - 1) * percent / 100];
    println!("{} converted: median {} %, 90th percentile {} %, most {} %", shares.len(), at(50), at(90), at(100));
    assert!(at(50) <= THRESHOLDS.median, "median {} %", at(50));
    assert!(at(90) <= THRESHOLDS.ninetieth, "90th percentile {} %", at(90));
    for (name, found) in &converted {
        assert!(found.differing <= THRESHOLDS.most, "{name}: {} % differ", found.differing);
        assert!(found.error <= THRESHOLDS.error, "{name}: mean square error {}", found.error);
    }
    let refusals: BTreeSet<(String, String)> =
        found.iter().filter_map(|(name, found)| found.refused.clone().map(|reason| (name.clone(), reason))).collect();
    let expected: BTreeSet<(String, String)> =
        refused.iter().map(|(name, reason)| ((*name).to_owned(), (*reason).to_owned())).collect();
    assert_eq!(refusals, expected, "the pages refused, and why");
    let drawn: BTreeSet<&str> =
        converted.iter().filter(|(_, found)| found.band > 0).map(|(name, _)| name.as_str()).collect();
    let expected: BTreeSet<&str> = bands.iter().copied().collect();
    assert_eq!(drawn, expected, "the pages that draw beyond the old screen, for re-authoring by hand");
}

/// The samples that draw beyond PP3's visible unit screen: shapes and arcs the designers let
/// run off the edge, which PP3 cut and NeoTeletext's bands show. Each is for re-authoring by
/// hand (DEC-7716 item 15).
const SAMPLES_IN_THE_BANDS: [&str; 41] = [
    "set-1/out/023-maze",
    "set-11/out/166-keelward",
    "set-11/out/167-cinder-mail",
    "set-11/out/168-prism-grazer",
    "set-11/out/169-the-second-floor",
    "set-11/out/170-umbra-loom",
    "set-11/out/171-rainworks",
    "set-11/out/172-choir-of-ice",
    "set-11/out/173-orchard-in-transit",
    "set-11/out/174-borrowed-dawn",
    "set-11/out/175-the-truce-line",
    "set-13/out/179-the-family-message-board",
    "set-13/out/186-school-bus-is-late",
    "set-14/out/188-your-balance-mrs-okafor",
    "set-14/out/196-todays-special",
    "set-15/out/199-storm-warning",
    "set-15/out/204-city-directory-hotels",
    "set-16/out/207-grain-prices-at-the-elevator",
    "set-16/out/208-spraying-weather",
    "set-16/out/209-the-farm-kitchen",
    "set-16/out/212-the-classroom-terminal",
    "set-16/out/213-book-your-holiday",
    "set-16/out/216-the-community-health-page",
    "set-17/out/220-harbour-at-dusk",
    "set-17/out/221-the-lace-picture",
    "set-17/out/222-story-time-the-garden",
    "set-17/out/226-new-years-eve-1990",
    "set-2/out/044-leave-by-stairs",
    "set-2/out/048-night-orchard",
    "set-2/out/055-solar-order",
    "set-3/out/061-glenbrae",
    "set-3/out/074-orbit-diner",
    "set-3/out/076-salt-afternoon",
    "set-4/out/099-car-advert",
    "set-5/out/118-isle-air",
    "set-6/out/123-fault-line",
    "set-7/out/135-keel-of-thunder",
    "set-9/out/149-rabbit-in-the-wall",
    "set-9/out/150-wind-organ",
    "set-9/out/154-two-on-the-ice",
    "set-9/out/155-updraft-of-umbrellas",
];

/// The repository's samples convert within the thresholds, none refused.
#[test]
#[ignore = "converts and draws all 226 samples at 1,920 by 1,080; run in release with --ignored"]
fn the_samples_convert_within_the_thresholds() {
    let root = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples"));
    let found = convert_all(&root, "samples");
    assert_eq!(found.len(), 226, "the samples");
    hold(&found, &[], &SAMPLES_IN_THE_BANDS);
}

/// The corpus's pages that draw beyond PP3's visible unit screen.
const CORPUS_IN_THE_BANDS: [&str; 20] = [
    "Telidon-master/archives/prodigy-slack/turshow6/TGC",
    "Telidon-master/archives/prodigy-slack/turshow6/WAST",
    "Telidon-master/images/more/elephnts",
    "Telidon-master/images/more/madmaze",
    "Telidon-master/images/naplps04",
    "Telidon-master/images/tgc",
    "Telidon-master/images/wast",
    "Telidon-master/tools/processing/TelidonP5/data/nap/_more/ELEPHNTS",
    "Telidon-master/tools/processing/TelidonP5/data/nap/_more/NAPLPS.004",
    "Telidon-master/tools/processing/TelidonP5/data/nap/wast",
    "Telidon-master/tools/processing/Viewer/data/im09",
    "Telidon-master/tools/processing/ViewerHybrid/data/nap/wast",
    "Telidon-master/tools/rosetta_stone/cover/nap/wast",
    "fonts-extracted/evidence/pages/g2-supplementary",
    "fonts-extracted/evidence/pages/g3-mosaic",
    "github/naplps-server/naplps-server-main/images/more/elephnts",
    "github/naplps-server/naplps-server-main/images/more/madmaze",
    "github/naplps-server/naplps-server-main/images/naplps04",
    "github/naplps-server/naplps-server-main/images/tgc",
    "github/naplps-server/naplps-server-main/images/wast",
];

/// The corpus converts within the thresholds; the one picture refused (the same file in two
/// copies) scrolls the display.
#[test]
#[ignore = "needs the NAPLPS pages of ~/devel/teletext-reference/NAPLPS (or NAPLPS_REFERENCE_DIR); converts and draws all 484"]
fn the_corpus_converts_within_the_thresholds() {
    let root = std::env::var_os("NAPLPS_REFERENCE_DIR").map_or_else(
        || PathBuf::from(std::env::var_os("HOME").unwrap()).join("devel/teletext-reference/NAPLPS"),
        PathBuf::from,
    );
    assert!(root.is_dir(), "{} holds the NAPLPS corpus", root.display());
    let found = convert_all(&root, "corpus");
    assert_eq!(found.len(), 484, "the corpus");
    let scrolls = "text scrolls the display at byte 6502";
    hold(
        &found,
        &[("Telidon-master/images/girl", scrolls), ("github/naplps-server/naplps-server-main/images/girl", scrolls)],
        &CORPUS_IN_THE_BANDS,
    );
}
