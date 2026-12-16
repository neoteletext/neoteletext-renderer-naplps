//! The object layer over a NAPLPS picture, and the damage both leave (neoteletext-common
//! `docs/animation.md`, ANIM-4, ANIM-6 and ANIM-11 to ANIM-14).
//!
//! ANSI X3.110-1983 keeps no scene: a stream draws on the picture and is forgotten. The one
//! thing it names and retains is the macro (section 6.2.2), so an object's content is a macro,
//! placed by a record outside the stream; no opcode is added and every stream stays conforming.
//! The stream draws on the caller's canvas as before, which is layer 0, the background.
//! [`Terminal::compose`] copies the damaged part of it into a second canvas and draws the
//! objects of layers 1 to 3 over the copy, so a moving object never redraws the stream.

use alloc::string::String;
use alloc::vec::Vec;

use super::object_cache::{Key, ObjectCache};
use super::{FIRST_CODE, Terminal};
use crate::limits::{
    DAMAGE_AREAS, LAYERS, MACRO_OBJECT_WORK, MAX_COMPOSE_WORK, MAX_LABEL_BYTES, MAX_OBJECT_FRAMES,
    MAX_OBJECT_STATE_BYTES, RASTER_HEIGHT, RASTER_WIDTH, object_parts_bytes, object_state_bytes, objects_held_bytes,
};
use crate::surface::{Canvas, Rect, UnitScreenView, Window, join, raster_dot, raster_shift};
use crate::work::Work;
use crate::{Error, Rgb};

/// The last macro code, 7/15 (section 6.2.2: the 96 macro names are 2/0 to 7/15).
const LAST_CODE: u8 = 0x7F;
/// The lowest layer an object's definition may name: layer 0 is the stream's picture (ANIM-11).
const FIRST_OBJECT_LAYER: u8 = 1;

/// Damage as at most [`DAMAGE_AREAS`] rectangles, no two of which overlap.
#[derive(Clone, Copy, Default)]
pub(super) struct Damage {
    areas: [Option<Rect>; DAMAGE_AREAS],
}

impl Damage {
    /// Adds `rect`, joined with every area it overlaps; with no room left, joined to the area
    /// it grows least.
    pub(super) fn add(&mut self, rect: Option<Rect>) {
        let Some(mut rect) = rect else { return };
        loop {
            // Every area the rectangle overlaps becomes part of it, until it overlaps none.
            let mut grew = false;
            for slot in &mut self.areas {
                if let Some(area) = *slot
                    && area.intersection(&rect).is_some()
                {
                    rect = rect.union(&area);
                    *slot = None;
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }
        if let Some(free) = self.areas.iter_mut().find(|slot| slot.is_none()) {
            *free = Some(rect);
            return;
        }
        let growth = |area: &Rect| area.union(&rect).area().saturating_sub(area.area());
        let nearest = self
            .areas
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.map(|area| (growth(&area), index)))
            .min()
            .map(|(_, index)| index);
        if let Some(slot) = nearest.and_then(|index| self.areas.get_mut(index))
            && let Some(area) = slot.take()
        {
            self.add(Some(area.union(&rect)));
        }
    }

    /// The rectangle holding every area.
    pub(super) fn bounds(&self) -> Option<Rect> {
        self.areas.iter().fold(None, |all, area| join(all, *area))
    }

    /// The areas.
    pub(super) fn areas(&self) -> impl Iterator<Item = Rect> + '_ {
        self.areas.iter().flatten().copied()
    }
}

/// What an object is (ANIM-11, the record's kind byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    /// Drawn by executing a macro of the stream (kind 1).
    Macro,
    /// A rectangle of the stream's own picture, filled with its cover while hidden (kind 2).
    Region,
}

/// Which look of an object is drawn in place of its frame (ANIM-6: 0 none, 1 hover, 2 pressed,
/// 3 alternative).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// No look: the frame in force.
    #[default]
    Normal,
    /// The hover look.
    Hover,
    /// The pressed look.
    Pressed,
    /// The alternative look.
    Alternative,
}

impl Look {
    /// The look an operation's look byte names (ANIM-6); `None` above 3.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Normal),
            1 => Some(Self::Hover),
            2 => Some(Self::Pressed),
            3 => Some(Self::Alternative),
            _ => None,
        }
    }
}

/// One numbered object: the fields of one entry of the `NAPLPS_OBJECTS` record (ANIM-11), which
/// the caller has read. Positions and sizes are in the picture's pixels, the origin at the top
/// left and y down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    /// 1 to 65,535, distinct among a sub-page's objects.
    pub number: u16,
    /// A macro object or a region.
    pub kind: ObjectKind,
    /// Flags bit 0.
    pub shown: bool,
    /// Flags bit 1: pointer triggers see it.
    pub detectable: bool,
    /// 1 to 3.
    pub layer: u8,
    /// The order within the layer, lowest drawn first.
    pub order: i8,
    /// The raster dot of the rectangle's left (DEC-7716 item 1, `docs/naplps-raster.md` RAS-4:
    /// the 960 by 540 raster, the origin at its top left).
    pub x: i16,
    /// The raster line of the rectangle's top.
    pub y: i16,
    /// Dots across, 1 to 960 ([`crate::limits::RASTER_WIDTH`]): the rectangle is dots `x` to
    /// `x` + `width` − 1.
    pub width: u16,
    /// Lines down, 1 to 540 ([`crate::limits::RASTER_HEIGHT`]): the rectangle is lines `y` to
    /// `y` + `height` − 1.
    pub height: u16,
    /// The raster dot at which the macro, drawn where the stream would draw it, puts what is to
    /// be the rectangle's left; 0 for a region.
    pub origin_x: i16,
    /// The raster line at which the macro puts what is to be the rectangle's top; 0 for a
    /// region.
    pub origin_y: i16,
    /// A region: the colour-map entry that fills it while hidden. A macro object: 0.
    pub cover: u8,
    /// The hover look's macro code, 2/0 to 7/15, or 0 for none.
    pub hover: u8,
    /// The pressed look's macro code, or 0 for none.
    pub pressed: u8,
    /// The alternative look's macro code, or 0 for none.
    pub alternative: u8,
    /// A macro object: 1 to [`MAX_OBJECT_FRAMES`] macro codes, one a frame. A region: none.
    pub frames: Vec<u8>,
    /// What a screen reader says for the object (DEC-6638 item 6, row 6.1): plain text of at
    /// most [`MAX_LABEL_BYTES`] bytes, or empty for none. The renderer never draws it; the
    /// caller reads it with [`Terminal::object`] and gives it to the screen-reader tree. It is
    /// not yet in the `NAPLPS_OBJECTS` record, whose engine side carries it later.
    pub label: String,
}

/// The animation state of one object (ANIM-6): each part that is set is used in place of the
/// object's own. It is the receiver's alone; nothing in a stream reads or sets it. A cycle is
/// not here because the renderer has no clock: the caller sets `frame` at each tick a cycle's
/// frame changes (ANIM-14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Animation {
    /// Shown or hidden.
    pub shown: Option<bool>,
    /// The left and top of the object's rectangle.
    pub position: Option<(i16, i16)>,
    /// The layer, 0 to 3. In layer 0 an object is still drawn over the stream's picture, before
    /// every object of layers 1 to 3.
    pub layer: Option<u8>,
    /// The order within the layer.
    pub order: Option<i8>,
    /// The frame, 0 to [`MAX_FRAME_NUMBER`](crate::limits::MAX_FRAME_NUMBER); one beyond the
    /// object's frames shows its last.
    pub frame: Option<u16>,
    /// The forced look; [`Look::Normal`] leaves the look to the pointer.
    pub look: Look,
}

/// What the receiver holds for one object beside its definition: its animation state and the
/// look the pointer gives it (ANIM-6), with where its definition is. The scene keeps one for each
/// object, in order of number, so that an object, its state and its look are found by a binary
/// search of these alone (DEC-8009): a lookup takes the same few steps among a page's most
/// objects as among a few, whatever numbers a page chooses, and allocates nothing.
#[derive(Clone, Copy)]
pub(crate) struct Slot {
    /// The object's number.
    number: u16,
    /// The object's place in [`Scene::objects`]. Numbers are distinct and not 0, so there are at
    /// most 65,535 objects and every place fits.
    index: u16,
    /// Its animation state, if the receiver gave it one.
    animation: Option<Animation>,
    /// The look the pointer gives it, which a forced look overrides.
    pointer: Look,
}

/// The objects, what is known of them, and what has changed.
pub(super) struct Scene {
    /// The objects in the order they were given ([`Terminal::objects`]).
    objects: Vec<Object>,
    /// One [`Slot`] for each object, in order of number.
    slots: Vec<Slot>,
    /// The bytes the objects' frames and labels hold ([`object_parts_bytes`]), kept as they
    /// change so that replacing one object is checked against [`MAX_OBJECT_STATE_BYTES`]
    /// without going through the others.
    parts_bytes: usize,
    /// Pixels of the stream's canvas changed since the damage was last taken or composed.
    stream_damage: Option<Rect>,
    /// Pixels of the composed picture changed since the damage was last taken.
    composed_damage: Option<Rect>,
    /// The part of the composed picture that no longer shows what it should, in the canvas's
    /// pixels: what the stream changed.
    pending: Option<Rect>,
    /// The same for what objects changed, in raster dots (ANIM-11, RAS-4), which only
    /// [`Terminal::compose`]'s canvas turns into its own pixels ([`Rect::on_canvas`]).
    object_pending: Damage,
    /// Nothing has been composed yet, or the caller asked for everything again.
    whole: bool,
    /// A macro, a DRCS character, a texture or the font changed, so every macro object may
    /// look different.
    pub(super) definitions_changed: bool,
    /// The colour map's colours when the picture was last composed. An object's macro in
    /// colour mode 0 draws with the entry whose colour is nearest (ANIM-11), so a change to the
    /// colour map, by SET COLOR, colour mode 0's own entries, BLINK START or RESET, may change
    /// what every macro object draws, as a changed definition does (TODO-8184).
    composed_colours: Vec<Rgb>,
    /// Some object of the picture was drawn by a macro looking up the nearest colour, so a
    /// change to the colour map must repaint the macro objects. Without it, a page that changes
    /// its colour map at every composing, as the Reef Minute page lights its reef, repainted
    /// every object each time for nothing: 4.44 milliseconds a composing became 6.34 on oldvga.
    /// It is worked out again whenever every object is drawn (whole, or after a definition
    /// changed), and is kept set when a composing stops at its allowance.
    colour_dependent: bool,
    /// What the last [`Terminal::compose`] spent of [`MAX_COMPOSE_WORK`] (TODO-6844).
    compose_work: Work,
    /// What objects' macros drew when last drawn whole (DEC-8196).
    pub(super) cache: ObjectCache,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            objects: Vec::new(),
            slots: Vec::new(),
            parts_bytes: 0,
            stream_damage: None,
            composed_damage: None,
            pending: None,
            compose_work: Work::with(MAX_COMPOSE_WORK),
            object_pending: Damage::default(),
            whole: true,
            definitions_changed: false,
            composed_colours: Vec::new(),
            colour_dependent: false,
            cache: ObjectCache::default(),
        }
    }
}

impl Scene {
    /// The memory the objects, their frames and labels, animation states and pointer looks hold
    /// beyond the structure (TODO-6854).
    pub(super) fn heap_bytes(&self) -> usize {
        let objects = self
            .objects
            .iter()
            .map(|object| {
                crate::limits::vector_bytes(&object.frames).saturating_add(match object.label.capacity() {
                    0 => 0,
                    bytes => crate::limits::held_allocation(bytes),
                })
            })
            .fold(0, usize::saturating_add);
        crate::limits::vector_bytes(&self.objects)
            .saturating_add(objects)
            .saturating_add(crate::limits::vector_bytes(&self.slots))
            .saturating_add(crate::limits::vector_bytes(&self.composed_colours))
            .saturating_add(self.cache.heap_bytes())
    }

    /// The place in [`Scene::slots`] of object `number`'s slot, or where it would go.
    fn slot_of(&self, number: u16) -> Result<usize, usize> {
        self.slots.binary_search_by_key(&number, |slot| slot.number)
    }

    /// Object `number` and its slot.
    fn find(&self, number: u16) -> Option<(&Object, &Slot)> {
        let slot = self.slots.get(self.slot_of(number).ok()?)?;
        Some((self.objects.get(usize::from(slot.index))?, slot))
    }

    /// The stream changed these pixels of its canvas.
    pub(super) fn wrote(&mut self, rect: Option<Rect>) {
        self.stream_damage = join(self.stream_damage, rect);
        self.pending = join(self.pending, rect);
    }
}

/// What an object draws as its state stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Nothing,
    Cover(u8),
    Macro(u8),
}

/// An object as it is to be drawn: its own values with the animation state's in their place.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Placed {
    shown: bool,
    x: i16,
    y: i16,
    /// The raster dot its drawing is moved from (ANIM-11): with `x` and `y`, the drawing's
    /// move. An object replaced by one differing only here draws elsewhere in the same
    /// rectangle, so it must compare unequal for the change to be repainted.
    origin: (i16, i16),
    layer: u8,
    order: i8,
    content: Content,
    /// Its rectangle, cut to the picture; `None` when none of it is on the picture.
    rect: Option<Rect>,
}

impl Placed {
    /// The pixels it writes.
    fn drawn(&self) -> Option<Rect> {
        if self.content == Content::Nothing { None } else { self.rect }
    }
}

/// An object with the animation state and looks of its slot applied.
fn placed(object: &Object, slot: &Slot) -> Placed {
    let animation = slot.animation.unwrap_or_default();
    let shown = animation.shown.unwrap_or(object.shown);
    let (x, y) = animation.position.unwrap_or((object.x, object.y));
    let look = if animation.look == Look::Normal { slot.pointer } else { animation.look };
    let look_code = match look {
        Look::Normal => 0,
        Look::Hover => object.hover,
        Look::Pressed => object.pressed,
        Look::Alternative => object.alternative,
    };
    let content = match object.kind {
        // A hidden region is its cover; a shown one is the stream's picture, or its look.
        ObjectKind::Region if !shown => Content::Cover(object.cover),
        _ if !shown => Content::Nothing,
        _ if look_code != 0 => Content::Macro(look_code),
        ObjectKind::Region => Content::Nothing,
        ObjectKind::Macro => {
            // ANIM-14: a frame number beyond an object's frames shows its last.
            let frame = usize::from(animation.frame.unwrap_or(0)).min(object.frames.len().saturating_sub(1));
            object.frames.get(frame).map_or(Content::Nothing, |code| Content::Macro(*code))
        }
    };
    let (left, top) = (i64::from(x), i64::from(y));
    let rect = Rect::cut(
        left,
        top,
        left.saturating_add(i64::from(object.width)),
        top.saturating_add(i64::from(object.height)),
        RASTER_WIDTH,
        RASTER_HEIGHT,
    );
    Placed {
        shown,
        x,
        y,
        origin: (object.origin_x, object.origin_y),
        layer: animation.layer.unwrap_or(object.layer),
        order: animation.order.unwrap_or(object.order),
        content,
        rect,
    }
}

/// Whether `code` is 0 or a macro's code.
fn is_look(code: u8) -> bool {
    code == 0 || (FIRST_CODE..=LAST_CODE).contains(&code)
}

/// Whether an object is one the `NAPLPS_OBJECTS` record can carry (ANIM-11's table).
fn is_valid(object: &Object) -> bool {
    let common = object.number != 0
        && (FIRST_OBJECT_LAYER..LAYERS).contains(&object.layer)
        && (1..=RASTER_WIDTH).contains(&u32::from(object.width))
        && (1..=RASTER_HEIGHT).contains(&u32::from(object.height))
        && is_look(object.hover)
        && is_look(object.pressed)
        && is_look(object.alternative)
        && crate::is_plain_text(&object.label, MAX_LABEL_BYTES);
    let kind = match object.kind {
        ObjectKind::Macro => {
            object.cover == 0
                && (1..=MAX_OBJECT_FRAMES).contains(&object.frames.len())
                && object.frames.iter().all(|code| (FIRST_CODE..=LAST_CODE).contains(code))
        }
        ObjectKind::Region => object.frames.is_empty() && object.origin_x == 0 && object.origin_y == 0,
    };
    common && kind
}

impl Terminal {
    /// Gives the sub-page all its objects, replacing any it had and forgetting every animation
    /// state and pointer look (ANIM-6: a `NAPLPS_OBJECTS` record forgets the state of what it
    /// replaces). An empty slice removes the objects.
    ///
    /// # Errors
    ///
    /// [`Error::ObjectsTooLarge`] when the set would hold more than [`MAX_OBJECT_STATE_BYTES`];
    /// [`Error::Object`] with the index of the
    /// first object the record's format does not allow, or that repeats a number. Nothing is
    /// changed then: a set is taken whole or refused whole (ANIM-16).
    pub fn set_objects(&mut self, objects: &[Object]) -> Result<(), Error> {
        if object_state_bytes(objects.iter()) > MAX_OBJECT_STATE_BYTES {
            return Err(Error::ObjectsTooLarge);
        }
        // The set's bytes were checked above, so this room is within the bound.
        let mut slots = Vec::with_capacity(objects.len());
        for (index, object) in objects.iter().enumerate() {
            let Ok(place) = u16::try_from(index) else { return Err(Error::Object(index)) };
            slots.push(Slot { number: object.number, index: place, animation: None, pointer: Look::Normal });
        }
        // Sorted by number, then by place: of two objects that share a number, the later one
        // follows the earlier and is the one that repeats it. Sorting in place allocates nothing.
        slots.sort_unstable_by_key(|slot| (slot.number, slot.index));
        let repeated = slots
            .windows(2)
            .filter_map(|pair| match pair {
                [earlier, later] if earlier.number == later.number => Some(usize::from(later.index)),
                _ => None,
            })
            .min();
        let invalid = objects.iter().position(|object| !is_valid(object));
        if let Some(index) = [repeated, invalid].into_iter().flatten().min() {
            return Err(Error::Object(index));
        }
        self.damage_every_object();
        self.scene.cache.clear();
        self.scene.objects = objects.to_vec();
        // Made anew, not cleared, so that no room kept from a larger set is held beyond what
        // the new set's bytes were checked against; every state and look is forgotten with it.
        self.scene.slots = slots;
        self.scene.parts_bytes = objects.iter().map(object_parts_bytes).fold(0, usize::saturating_add);
        self.damage_every_object();
        Ok(())
    }

    /// Replaces the definition of one object, the one numbered `object.number`, with `object`,
    /// or adds it when the sub-page has no object of that number, without a new stream and
    /// without touching any other object (DEC-6638 item 3, row 3.2: a whole object redefined by
    /// a record). The object's animation state and pointer look are forgotten, as a set of
    /// objects forgets those of what it replaces (ANIM-6); every other object keeps its own.
    /// What it drew before and what it draws now are repainted by the next
    /// [`Terminal::compose`].
    ///
    /// # Errors
    ///
    /// [`Error::Object`] with index 0 when `object` is not one the `NAPLPS_OBJECTS` record
    /// allows; [`Error::ObjectsTooLarge`] when the objects would then hold more than
    /// [`MAX_OBJECT_STATE_BYTES`].
    /// Nothing is changed then.
    pub fn replace_object(&mut self, mut object: Object) -> Result<(), Error> {
        if !is_valid(&object) {
            return Err(Error::Object(0));
        }
        // The caller's frames and label may have room past their bounds; what is kept holds
        // only their bytes (`MAX_OBJECT_STATE_BYTES`, TODO-6854).
        object.frames.shrink_to_fit();
        object.label.shrink_to_fit();
        let number = object.number;
        let found = self.scene.slot_of(number);
        let (count, replaced_parts) = match found {
            Ok(_) => (self.scene.objects.len(), self.object(number).map_or(0, object_parts_bytes)),
            Err(_) => (self.scene.objects.len().saturating_add(1), 0),
        };
        let parts = self.scene.parts_bytes.saturating_sub(replaced_parts).saturating_add(object_parts_bytes(&object));
        if objects_held_bytes(count, parts) > MAX_OBJECT_STATE_BYTES {
            return Err(Error::ObjectsTooLarge);
        }
        let before = self.placed_by_number(number);
        match found {
            Ok(at) => {
                let Some(slot) = self.scene.slots.get_mut(at) else { return Err(Error::Object(0)) };
                slot.animation = None;
                slot.pointer = Look::Normal;
                let Some(existing) = self.scene.objects.get_mut(usize::from(slot.index)) else {
                    return Err(Error::Object(0));
                };
                *existing = object;
            }
            Err(at) => {
                // Distinct numbers other than 0 are at most 65,535, so every place fits.
                let Ok(index) = u16::try_from(self.scene.objects.len()) else { return Err(Error::ObjectsTooLarge) };
                self.scene.objects.push(object);
                self.scene.slots.insert(at, Slot { number, index, animation: None, pointer: Look::Normal });
            }
        }
        self.scene.parts_bytes = parts;
        let _ = self.scene.cache.remove(number);
        self.damage_change(before, number);
        Ok(())
    }

    /// The objects, as [`Terminal::set_objects`] took them.
    #[must_use]
    pub fn objects(&self) -> &[Object] {
        &self.scene.objects
    }

    /// Sets the whole animation state of object `number` (ANIM-6). Returns false, changing
    /// nothing, when there is no such object or the state names a layer above 3.
    pub fn set_animation(&mut self, number: u16, animation: Animation) -> bool {
        // Every frame number the state's two bytes hold is one (MAX_FRAME_NUMBER); a frame past an
        // object's last shows its last (ANIM-14).
        if animation.layer.is_some_and(|layer| layer >= LAYERS) {
            return false;
        }
        // States are only of objects that exist, one in each object's slot, so their memory is
        // counted in the objects' (`MAX_OBJECT_STATE_BYTES`).
        self.change_slot(number, |slot| slot.animation = Some(animation)).is_some()
    }

    /// Forgets the animation state of object `number`, which is then drawn as its definition
    /// says (ANIM-6, `reset`). Returns false when it had none.
    pub fn clear_animation(&mut self, number: u16) -> bool {
        self.change_slot(number, |slot| slot.animation.take().is_some()).unwrap_or(false)
    }

    /// The animation state of object `number`, if it has any.
    #[must_use]
    pub fn animation(&self, number: u16) -> Option<Animation> {
        self.scene.find(number).and_then(|(_, slot)| slot.animation)
    }

    /// Sets the look the pointer gives object `number`: hover while the pointer is in it,
    /// pressed while a button is held on it. A forced look of the animation state is drawn
    /// instead while there is one (ANIM-6). Returns false when there is no such object.
    pub fn set_pointer_look(&mut self, number: u16, look: Look) -> bool {
        self.change_slot(number, |slot| slot.pointer = look).is_some()
    }

    /// Changes object `number`'s slot by `change` and notes what that changed for repainting;
    /// `None`, changing nothing, when there is no such object.
    fn change_slot<T>(&mut self, number: u16, change: impl FnOnce(&mut Slot) -> T) -> Option<T> {
        let at = self.scene.slot_of(number).ok()?;
        let before = self.placed_at(at);
        let changed = change(self.scene.slots.get_mut(at)?);
        let after = self.placed_at(at);
        self.damage_between(before, after);
        Some(changed)
    }

    /// The bounding rectangle of object `number` as its state stands, in raster dots, cut to the
    /// raster of 960 by 540 (ANIM-13, RAS-4); `None` while it does not exist, is not shown, or
    /// lies wholly outside. Collision and pointer tests are made on these rectangles, never on
    /// pixels.
    #[must_use]
    pub fn bounds(&self, number: u16) -> Option<Rect> {
        let placed = self.placed_by_number(number)?;
        if placed.shown { placed.rect } else { None }
    }

    /// The numbers of the objects a pointer at raster dot (`x`, `y`) is inside, in the order
    /// they are drawn: each object that is shown, detectable and whose bounds hold the dot
    /// (ANIM-11, picking; RAS-4). Nothing else of a NAPLPS picture can be picked.
    #[must_use]
    pub fn objects_at(&self, x: u32, y: u32) -> Vec<u16> {
        self.drawing_order()
            .into_iter()
            .filter(|(object, placed)| {
                object.detectable && placed.shown && placed.rect.is_some_and(|rect| rect.contains(x, y))
            })
            .map(|(object, _)| object.number)
            .collect()
    }

    /// The numbers of the objects a pointer at pixel (`x`, `y`) of a canvas of `width` by
    /// `height` showing `view` is inside, in the order they are drawn: [`Terminal::objects_at`]
    /// of the raster dot the canvas pixel's centre lies in ([`crate::raster_dot`]), so a pointer
    /// picks an object exactly where [`Terminal::compose`] can draw it ([`Rect::on_canvas`]). On
    /// the receiver's canvas it is the dot (`x`, `y`).
    #[must_use]
    pub fn objects_on_canvas(&self, x: u32, y: u32, width: u32, height: u32, view: UnitScreenView) -> Vec<u16> {
        let (across, down) = raster_dot(x, y, width, height, view);
        self.objects_at(across, down)
    }

    /// The rectangle of pixels changed since this was last called: on the stream's canvas by
    /// [`Terminal::feed`], [`Terminal::feed_until_wait`] and [`Terminal::finish`], and on the
    /// composed picture by [`Terminal::compose`] (ANIM-4). No pixel outside it differs from
    /// what the caller last had. A caller that composes takes the damage after composing.
    pub fn take_damage(&mut self) -> Option<Rect> {
        join(self.scene.stream_damage.take(), self.scene.composed_damage.take())
    }

    /// Makes the next [`Terminal::compose`] repaint the whole picture: for a caller that
    /// composes into another canvas than before, or that changed either canvas itself.
    pub fn invalidate(&mut self) {
        self.scene.whole = true;
        self.scene.cache.clear();
    }

    /// The rectangle holding all [`Terminal::compose`] would repaint on `presented` now, or
    /// `None` when the composed picture is up to date. A caller pacing its repaints (the
    /// browser's repaint meter, REQ-7617) reads it before composing; damage left for a later tick
    /// is kept with the rest (ANIM-16).
    #[must_use]
    pub fn pending(&self, presented: &Canvas) -> Option<Rect> {
        self.pending_areas(presented).bounds()
    }

    /// Whether the colour map changed since the picture was last composed.
    fn colours_changed(&self) -> bool {
        self.palette.colours() != self.scene.composed_colours.as_slice()
    }

    /// What [`Terminal::compose`] would repaint on `presented` now, in its pixels.
    fn pending_areas(&self, presented: &Canvas) -> Damage {
        let whole = presented.whole();
        let mut areas = Damage::default();
        if self.scene.whole {
            areas.add(Some(whole));
            return areas;
        }
        let on_canvas = |rect: Rect| {
            rect.on_canvas(presented.width(), presented.height(), presented.view())
                .and_then(|rect| rect.intersection(&whole))
        };
        areas.add(self.scene.pending.and_then(|rect| rect.intersection(&whole)));
        for area in self.scene.object_pending.areas() {
            areas.add(on_canvas(area));
        }
        if self.scene.definitions_changed || (self.scene.colour_dependent && self.colours_changed()) {
            for (object, placed) in self.drawing_order() {
                if object.kind == ObjectKind::Macro || matches!(placed.content, Content::Macro(_)) {
                    areas.add(placed.drawn().and_then(on_canvas));
                }
            }
        }
        areas
    }

    /// Composes the stream's picture, `background`, and the objects into `presented`, a canvas
    /// of the same size, repainting only what changed since the last call (ANIM-11, ANIM-12):
    /// the damaged rectangle is filled from the background, then every object reaching into it
    /// is drawn, clipped to it, in order of layer, order and number. The stream is not drawn
    /// again. An object's rectangle and move are in raster dots (ANIM-11, RAS-4), so it is
    /// clipped to [`Rect::on_canvas`] of its rectangle and its
    /// drawing moved by the same distance in the canvas's sub-pixels ([`crate::raster_shift`]). Returns the rectangle of `presented` whose pixels changed, which
    /// [`Terminal::take_damage`] then also reports.
    ///
    /// # Errors
    ///
    /// [`Error::CanvasSize`] when the two canvases differ in size or view.
    pub fn compose(&mut self, background: &Canvas, presented: &mut Canvas) -> Result<Option<Rect>, Error> {
        if background.width() != presented.width()
            || background.height() != presented.height()
            || background.view() != presented.view()
        {
            return Err(Error::CanvasSize);
        }
        let areas = self.pending_areas(presented);
        let Some(bounds) = areas.bounds() else { return Ok(None) };
        let whole = core::mem::take(&mut self.scene.whole);
        // What an object drew depends on the definitions it borrows, and on the colour map when
        // it looked up a colour.
        if self.scene.definitions_changed || (self.scene.colour_dependent && self.colours_changed()) {
            self.scene.cache.clear();
        }
        self.scene.cache.start_composing();
        // Every object on the picture is drawn now, so whether any depends on the colour map is
        // found again.
        if whole || self.scene.definitions_changed {
            self.scene.colour_dependent = false;
        }
        self.scene.pending = None;
        self.scene.object_pending = Damage::default();
        self.scene.definitions_changed = false;
        // The map has the same entries for as long as the terminal lives, so the room is kept.
        self.scene.composed_colours.clear();
        self.scene.composed_colours.extend_from_slice(self.palette.colours());
        // What the stream changed is inside the area and reaches the picture by this copy.
        self.scene.stream_damage = None;
        let _ = presented.take_written();
        let order: Vec<(Placed, u16)> =
            self.drawing_order().into_iter().map(|(object, placed)| (placed, object.number)).collect();
        let (width, height, view) = (presented.width(), presented.height(), presented.view());
        // TODO-6844: every object's drawing in this composing is paid for from one allowance,
        // so that a page of many objects whose macros fill the screen costs a bounded time.
        let mut work = Work::with(MAX_COMPOSE_WORK);
        // Every area is filled from the background, then each object reaching into any of them
        // is drawn once, writing only inside the areas it reaches: an object far from every
        // change is not drawn at all, and one reaching several areas costs the rectangle that
        // holds them, not its whole drawing again for each.
        let areas: Vec<Rect> = areas.areas().collect();
        for area in &areas {
            presented.copy_from(background, *area);
        }
        let mut reached: Vec<Rect> = Vec::with_capacity(areas.len());
        for (placed, number) in order {
            let Some(on_canvas) = placed.rect.and_then(|rect| rect.on_canvas(width, height, view)) else { continue };
            reached.clear();
            reached.extend(areas.iter().filter_map(|area| on_canvas.intersection(area)));
            let Some(clip) = reached.iter().fold(None, |all, area| join(all, Some(*area))) else { continue };
            match placed.content {
                Content::Nothing => {}
                Content::Cover(entry) => {
                    for area in &reached {
                        if !work.spend(area.area()) {
                            break;
                        }
                        presented.fill_rect(*area, entry);
                    }
                }
                Content::Macro(code) => {
                    // ANIM-11, RAS-4: every point moved by (x - origin x, y - origin y) dots.
                    let across = i64::from(placed.x).saturating_sub(i64::from(placed.origin.0));
                    let down = i64::from(placed.y).saturating_sub(i64::from(placed.origin.1));
                    let shift = raster_shift(across, down, width, height, view);
                    let key = Key { code, shift, rect: on_canvas, canvas: (width, height, view) };
                    self.draw_cached(presented, (number, key), (clip, &reached), &mut work);
                }
            }
        }
        // An object left undrawn may depend on the colour map.
        self.scene.colour_dependent |= work.stopped();
        self.scene.compose_work = work;
        // A canvas composed into for the first time holds nothing the caller has seen.
        let changed = if whole { Some(bounds) } else { presented.take_written() };
        let _ = presented.take_written();
        self.scene.composed_damage = join(self.scene.composed_damage, changed);
        Ok(changed)
    }

    /// The pixel work the last [`Terminal::compose`] spent drawing objects, at most
    /// [`MAX_COMPOSE_WORK`], and whether it stopped there with objects left undrawn (TODO-6844).
    /// While a composing stays within its allowance, a picture composed by damage is the
    /// picture composed whole (ANIM-4); one that stopped shows only what was paid for.
    #[must_use]
    pub fn compose_work(&self) -> (u64, bool) {
        (self.scene.compose_work.spent(), self.scene.compose_work.stopped())
    }

    /// Draws object `number`'s macro as `key` gives it onto `presented`, inside `areas`, which
    /// `clip` holds: copied from the object cache when it holds that drawing, and otherwise
    /// drawn, and recorded when it is drawn whole (DEC-8196 items 2 to 4).
    fn draw_cached(
        &mut self,
        presented: &mut Canvas,
        (number, key): (u16, Key),
        (clip, areas): (Rect, &[Rect]),
        work: &mut Work,
    ) {
        if self.scene.cache.copy(number, &key, presented, areas, work) {
            return;
        }
        // The areas do not overlap, so they cover the rectangle when their pixels are its own.
        let covered = areas.iter().map(Rect::area).fold(0, u64::saturating_add) == key.rect.area();
        let room = if covered { self.scene.cache.room(number, &key) } else { None };
        let Some(mut pixels) = room else {
            self.draw_macro(&mut Window::new(presented, key.shift, clip, areas), key.code, work);
            return;
        };
        let window = Window::new(presented, key.shift, clip, areas).recording(key.rect, &mut pixels);
        self.draw_macro(&mut { window }, key.code, work);
        // A drawing cut short by the allowance is not what the macro draws.
        if !work.stopped() {
            self.scene.cache.keep(number, key, pixels);
        }
    }

    /// Executes macro `code`, as the stream last defined it, onto `window` in a fresh
    /// presentation state (ANIM-11): the state a terminal powers up in, which is the state
    /// after a RESET of every attribute (section 5.3.2.9), sharing the stream's macros, DRCS
    /// characters, textures, font and colour map and changing none of them. Its drawing is
    /// paid for from `work`, with [`MACRO_OBJECT_WORK`] besides.
    fn draw_macro(&mut self, window: &mut Window<'_>, code: u8, work: &mut Work) {
        let index = code.wrapping_sub(FIRST_CODE);
        let Some(Some(_)) = self.macros.get(usize::from(index)) else { return };
        // What running a macro costs however little it draws (DEC-8338).
        if !work.spend(MACRO_OBJECT_WORK) {
            return;
        }
        let mut state = Self::new(self.palette.bits());
        state.in_object = true;
        self.exchange_definitions(&mut state);
        state.frames.push((index, 0));
        state.work = *work;
        // Every byte the macro expands to is paid from `work` with its drawing
        // (`MACRO_BYTE_WORK`), so the compose work bounds it (DEC-7745).
        state.run(window, &[], false);
        state.end(window);
        *work = state.work;
        self.scene.colour_dependent |= state.drew_nearest_colour;
        self.exchange_definitions(&mut state);
    }

    /// Lends what a stream defines to the state an object's macro runs in, or takes it back.
    fn exchange_definitions(&mut self, other: &mut Self) {
        core::mem::swap(&mut self.palette, &mut other.palette);
        core::mem::swap(&mut self.font, &mut other.font);
        core::mem::swap(&mut self.teletext_sets, &mut other.teletext_sets);
        core::mem::swap(&mut self.macros, &mut other.macros);
        core::mem::swap(&mut self.drcs, &mut other.drcs);
        core::mem::swap(&mut self.masks, &mut other.masks);
    }

    /// The object numbered `number`.
    #[must_use]
    pub fn object(&self, number: u16) -> Option<&Object> {
        self.scene.find(number).map(|(object, _)| object)
    }

    fn placed_by_number(&self, number: u16) -> Option<Placed> {
        self.scene.find(number).map(|(object, slot)| placed(object, slot))
    }

    /// The object of the slot at `at` of [`Scene::slots`], placed.
    fn placed_at(&self, at: usize) -> Option<Placed> {
        let slot = self.scene.slots.get(at)?;
        self.scene.objects.get(usize::from(slot.index)).map(|object| placed(object, slot))
    }

    /// Every object with its state applied, in drawing order: layer, then order, then number
    /// (ANIM-12).
    fn drawing_order(&self) -> Vec<(&Object, Placed)> {
        let mut order: Vec<(&Object, Placed)> = self
            .scene
            .slots
            .iter()
            .filter_map(|slot| {
                let object = self.scene.objects.get(usize::from(slot.index))?;
                Some((object, placed(object, slot)))
            })
            .collect();
        // Numbers are distinct, so no two keys are equal and an unstable sort, which allocates
        // nothing, gives the one order.
        order.sort_unstable_by_key(|(object, placed)| (placed.layer, placed.order, object.number));
        order
    }

    /// Notes for repainting what object `number` wrote before a change and what it writes now.
    fn damage_change(&mut self, before: Option<Placed>, number: u16) {
        let after = self.placed_by_number(number);
        self.damage_between(before, after);
    }

    /// Notes for repainting what an object wrote before a change and what it writes after.
    fn damage_between(&mut self, before: Option<Placed>, after: Option<Placed>) {
        if before == after {
            return;
        }
        for placed in [before, after].into_iter().flatten() {
            self.scene.object_pending.add(placed.drawn());
        }
    }

    fn damage_every_object(&mut self) {
        let drawn: Vec<Option<Rect>> = self.drawing_order().into_iter().map(|(_, placed)| placed.drawn()).collect();
        for rect in drawn {
            self.scene.object_pending.add(rect);
        }
    }
}
