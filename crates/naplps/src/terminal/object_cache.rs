//! A bounded cache of what each object's macro drew (DEC-8196, TODO-8185): an object that has
//! not changed, but lies under damage made by others, is copied from the pixels it drew when it
//! was last drawn whole, rather than having its macro run again.
//!
//! An object's drawing reads nothing of the canvas (its window's `get` gives nothing), and a
//! picture composed by damage is the picture composed whole (ANIM-4), so what a macro writes
//! inside a rectangle depends on nothing but the definitions and the colour map it borrows,
//! which [`ObjectCache::clear`] answers for, and on what [`Key`] holds. An entry whose key
//! matches therefore holds exactly the pixels the macro would write.

use alloc::vec;
use alloc::vec::Vec;

use crate::limits::{MAX_CACHED_OBJECTS, OBJECT_CACHE_PIXELS, vector_bytes};
use crate::surface::{Canvas, Rect, UnitScreenView};
use crate::work::Work;

/// Everything an object's drawing depends on besides the definitions and the colour map.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    /// The macro drawn: the frame or the look.
    pub(crate) code: u8,
    /// The drawing's move in the canvas's sub-pixels ([`crate::raster_shift`]).
    pub(crate) shift: (i64, i64),
    /// The object's rectangle on the canvas, which is all it may write.
    pub(crate) rect: Rect,
    /// The canvas's width, height and view.
    pub(crate) canvas: (u32, u32, UnitScreenView),
}

/// What one object drew, the last time it was drawn whole.
pub(crate) struct Entry {
    number: u16,
    key: Key,
    /// The composing that last filled or copied it, for dropping the least recently used.
    used: u64,
    /// The colour-map address of each pixel of the key's rectangle, row by row from its top
    /// left, then one bit for each, set where the macro wrote the pixel.
    pixels: Vec<u8>,
}

/// The bytes an entry of `pixels` pixels holds: an address each, then a bit each.
pub(crate) const fn entry_bytes(pixels: usize) -> usize {
    pixels.saturating_add(pixels.div_ceil(u8::BITS as usize))
}

/// The cache: at most one entry for each object, at most [`MAX_CACHED_OBJECTS`] entries, and
/// at most [`OBJECT_CACHE_PIXELS`] pixels between them (DEC-8196 item 1).
#[derive(Default)]
pub(crate) struct ObjectCache {
    entries: Vec<Entry>,
    /// The pixels the entries hold.
    pixels: usize,
    /// Pixels made room for in this composing, at most [`OBJECT_CACHE_PIXELS`] (DEC-8196 item
    /// 3): a stream whose large objects all change at every composing cannot make the cache
    /// clear and fill more than one bound's memory a composing.
    filled: usize,
    /// Composings so far.
    clock: u64,
}

impl ObjectCache {
    /// The memory the entries hold beyond the structure.
    pub(crate) fn heap_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| vector_bytes(&entry.pixels))
            .fold(vector_bytes(&self.entries), usize::saturating_add)
    }

    /// Forgets every entry: the definitions or the colour map changed, the objects were
    /// replaced, or the caller composes anew.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.pixels = 0;
    }

    /// Forgets object `number`'s entry, giving back its memory.
    pub(crate) fn remove(&mut self, number: u16) -> Option<Vec<u8>> {
        let at = self.entries.iter().position(|entry| entry.number == number)?;
        let entry = self.entries.swap_remove(at);
        self.pixels = self.pixels.saturating_sub(area_pixels(entry.key.rect));
        Some(entry.pixels)
    }

    /// A new composing begins.
    pub(crate) fn start_composing(&mut self) {
        self.clock = self.clock.wrapping_add(1);
        self.filled = 0;
    }

    /// Copies object `number`'s pixels inside `areas` onto `canvas` when its entry's key is
    /// `key`, each area paid for first from `work` at one unit a pixel (DEC-8196 item 4), as a
    /// cover is; false, copying nothing, when it has no such entry.
    pub(crate) fn copy(
        &mut self,
        number: u16,
        key: &Key,
        canvas: &mut Canvas,
        areas: &[Rect],
        work: &mut Work,
    ) -> bool {
        let clock = self.clock;
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.number == number && entry.key == *key) else {
            return false;
        };
        entry.used = clock;
        let (pixels, written) = entry.pixels.split_at(area_pixels(key.rect).min(entry.pixels.len()));
        for area in areas {
            if !work.spend(area.area()) {
                break;
            }
            canvas.paste(key.rect, pixels, written, *area);
        }
        true
    }

    /// Room, cleared, to record object `number`'s drawing of `key`'s rectangle in while it is
    /// drawn whole: `None` when the rectangle is larger than the cache, or this composing has
    /// made room for all it may. The object's entry is forgotten, its memory serving again
    /// when it is the same size.
    pub(crate) fn room(&mut self, number: u16, key: &Key) -> Option<Vec<u8>> {
        let count = area_pixels(key.rect);
        let filled = self.filled.saturating_add(count);
        if filled > OBJECT_CACHE_PIXELS {
            return None;
        }
        self.filled = filled;
        let bytes = entry_bytes(count);
        match self.remove(number) {
            Some(mut pixels) if pixels.len() == bytes => {
                // Only the bits need clearing: an address is read only where its bit is set.
                if let Some(written) = pixels.get_mut(count..) {
                    written.fill(0);
                }
                Some(pixels)
            }
            _ => Some(vec![0; bytes]),
        }
    }

    /// Keeps `pixels`, recorded from object `number`'s drawing of `key`, first dropping the
    /// least recently used entries until it fits.
    pub(crate) fn keep(&mut self, number: u16, key: Key, pixels: Vec<u8>) {
        let count = area_pixels(key.rect);
        let _ = self.remove(number);
        while self.entries.len() >= MAX_CACHED_OBJECTS || self.pixels.saturating_add(count) > OBJECT_CACHE_PIXELS {
            let oldest = self.entries.iter().enumerate().min_by_key(|(_, entry)| entry.used).map(|(at, _)| at);
            let Some(oldest) = oldest else { return };
            let entry = self.entries.swap_remove(oldest);
            self.pixels = self.pixels.saturating_sub(area_pixels(entry.key.rect));
        }
        self.pixels = self.pixels.saturating_add(count);
        self.entries.push(Entry { number, key, used: self.clock, pixels });
    }
}

/// The pixels of `rect`.
fn area_pixels(rect: Rect) -> usize {
    usize::try_from(rect.area()).unwrap_or(usize::MAX)
}
