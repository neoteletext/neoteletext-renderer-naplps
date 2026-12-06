//! The fuzz target `naplps_widen` (DEC-7716 item 15, TODO-7718 step 6): any bytes, converted from
//! PP3's view of the unit screen to NeoTeletext's 960 by 540 raster by `naplps::widen`. The
//! conversion never panics and always finishes; it either refuses, for one of the reasons it
//! names, or gives a stream that a receiver draws without refusal whenever the original draws
//! without refusal on PP3's view, and that stays within `MAX_PICTURE_STREAM_BYTES`. Cropping
//! that stream to the old screen (`naplps::widen::crop_bands`) holds the same: it either
//! declines or gives a stream within the bound that draws without refusal whenever the result
//! does.
//!
//! This file holds the target's body, `naplps_widen`, which takes the fuzzer's bytes as the
//! stream. `crates/naplps-fuzz` runs it.

use std::sync::{Arc, OnceLock};

use naplps::limits::{MAX_PICTURE_STREAM_BYTES, RECEIVER_CANVAS_HEIGHT, RECEIVER_CANVAS_WIDTH};
use naplps::{Event, StrokeFont, UnitScreenView, Validator};

/// The receiver's stroke font, made once.
fn stroke_font() -> Option<Arc<StrokeFont>> {
    static FONT: OnceLock<Option<Arc<StrokeFont>>> = OnceLock::new();
    FONT.get_or_init(|| StrokeFont::parse(naplps_fonts::NEOTELETEXT).ok().map(Arc::new)).clone()
}

/// Whether `stream` draws without a refusal or the work limit on a receiver's canvas of 960 by
/// 540 showing `view`.
fn draws_clean(stream: &[u8], view: UnitScreenView) -> bool {
    let Ok(mut validator) = Validator::with_canvas(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT, view) else {
        return false;
    };
    if let Some(font) = stroke_font() {
        validator.set_font(font);
    }
    let mut events = validator.feed(stream);
    events.extend(validator.finish());
    !events.contains(&Event::WorkLimitReached) && validator.diagnostics().refused() == 0
}

/// Runs one input of the fuzzer's bytes. Panics when a property fails, as a fuzzing engine
/// expects.
///
/// # Panics
///
/// When a converted or cropped stream is longer than `MAX_PICTURE_STREAM_BYTES`, or a receiver
/// refuses part of it although it drew the original without refusal.
pub fn naplps_widen(data: &[u8]) {
    let font = stroke_font();
    let Ok(widened) = naplps::widen::widen(data, font.as_ref()) else { return };
    assert!(widened.stream.len() <= MAX_PICTURE_STREAM_BYTES, "the result is {} bytes", widened.stream.len());
    let cropped = naplps::widen::crop_bands(&widened.stream, font.as_ref(), None);
    if let Some(cropped) = &cropped {
        assert!(cropped.len() <= MAX_PICTURE_STREAM_BYTES, "the cropped result is {} bytes", cropped.len());
    }
    if draws_clean(data, UnitScreenView::PP3) {
        assert!(
            draws_clean(&widened.stream, UnitScreenView::NEOTELETEXT),
            "the original draws without refusal and the result does not: {:02x?}",
            widened.stream
        );
        if let Some(cropped) = cropped {
            assert!(
                draws_clean(&cropped, UnitScreenView::NEOTELETEXT),
                "the result draws without refusal and its crop does not: {cropped:02x?}"
            );
        }
    }
}
