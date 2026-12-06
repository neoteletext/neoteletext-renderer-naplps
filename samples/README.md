# Sample pages

226 designed NAPLPS pages, each different in visual style and application purpose: news, weather, timetables, lessons, games, maps, charts, advertisements, posters and more.

| Directory | Pages | What |
|---|---|---|
| `signal/` | 01 to 10 | The SIGNAL collection: ten studies with a shared house style. |
| `set-1/` | 011 to 035 | News, forecasts, timetables, lessons, games, listings, maps. |
| `set-2/` | 036 to 060 | Plans, calendars, music, stories, advertisements, service screens, charts, science. |
| `set-3/` | 061 to 085 | Patterns and art styles: tartan, De Stijl, woodcut, stained glass, posters. |
| `set-4/` | 086 to 110 | Tickets, cards, puzzles, reports, guides, results boards, signs. |
| `set-5/` | 111 to 120 | Text: every size, spacing, path, rotation, cursor mode, positioning control, accent and repeat, in ten real pages (CONCEPTS.md lists what each covers). |
| `set-6/` to `set-17/` | 121 to 226 | Later sets, five to ten pages each (one in `set-12/`): art studies, then videotex services of the period such as catalogues, front pages, prices and health pages; each set's `CONCEPTS.md` and `DESIGN.md` say what its pages cover. |

In each directory:

- `out/*.nap` (except `*.960x540.nap`, below) are the pages: 7-bit streams of 438 to 5,083 bytes that begin with a full RESET and use a 16-entry colour map.
- `out/manifest.json` (`manifest.tsv` in `signal/`) lists each page's title, purpose, style and size; `CONCEPTS.txt` (`CONCEPTS.md` in `set-5/`) is the list the set was designed from.
- `pages/*.py` generate the pages with the set's own `encoder/` (Python 3, standard library only). Each set was made independently and extended its own copy of the encoder, so the copies differ (DEC-5828). The helper scripts beside them (`render.py`, `validate.py`) name the renderer and font by the absolute paths of the machine they were written on.
- `DESIGN.md` has a paragraph on each page and what its designer noticed about the renderer.

`samples/pipeline.sh` renders every page at 256 x 200, 320 x 200, 512 x 400, 640 x 480, 480 x 500, 480 x 460 (the display area of the teletext raster before DEC-7715, DEC-6857) and 600 x 576, captures each in PP3 and compares the renderer with PP3; see its header. The results of 13 November 2026 are in `docs/verification.md`.

The pages stay pictures of PP3's screen, 1 wide by 25/32 high, so that the oracle can judge them against PP3. NeoTeletext draws NAPLPS on its 960 x 540 raster, which shows 9/16 of the unit screen's height (DEC-7715, DEC-7716), so `samples/pipeline.sh widen` converts each page with `naplps-render convert` (DEC-7716 item 15): the old screen scaled by 18/25 and centred, with side bands in the page's own background. It writes, beside each page and ignored by git:

- `out/NAME.960x540.nap`, the NeoTeletext copy, which the NAPLPS demonstration channel copies;
- `out/NAME-960x540.png`, its preview on the 960 x 540 raster. These replace the previews at 480 x 460 that `out/` and `rounds/` kept until 6 December 2026, which git's history holds.

and, under `tmp/samples/widen/`, each page's report and its verification by drawing: the original in PP3's view beside the copy, at half of 1,920 by 1,080. On the first run (6 December 2026) all 226 converted, none refused; the share of pixels that differ had a median of 2.2 % and was at most 29 %, nearly all of it hatching and mask fills, which are tiled from the canvas's origin and so take another phase when the picture moves 134.4 dots right, and stroke text drawn at another size. 41 pages draw beyond PP3's screen, into the bands, where PP3 cut them off; they are listed in `crates/naplps-render/tests/convert.rs` (`SAMPLES_IN_THE_BANDS`) for re-authoring by hand, and that test holds every page to the thresholds the first run set.

`samples/gallery/build_gallery.py` then builds one HTML page of every rendering and each page's PP3 comparison (REQ-5821).
