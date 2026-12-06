//! A NAPLPS renderer: ANSI X3.110-1983 / CSA T500-1983 / CCITT T.101 Annex D.
//!
//! [`Terminal`] is the presentation process. Feed it a page's bytes, in one call or many, then
//! call [`Terminal::finish`]; it draws colour-map addresses onto a [`Canvas`] the caller owns,
//! and [`Terminal::palette`] turns them into colours. The library does no input or output, keeps
//! no clock (WAIT and BEL come back as [`Event`]s, and [`Palette::at`] gives the colour map at a
//! time for BLINK), contains no font ([`Terminal::set_font`] takes a [`StrokeFont`] the caller
//! supplies, and [`Terminal::set_teletext_set`] a [`BitmapSet`] of one of NeoTeletext's character
//! sets, which a page designates by the private designations of [`teletext`]), and bounds
//! everything a page can make it hold or do ([`limits`]).
//!
//! A picture may carry a title for page lists ([`Terminal::set_title`]) and each object a label
//! for a screen reader ([`Object::label`]); neither is ever drawn (DEC-6638 items 3 and 6).
//! [`Terminal::replace_object`] redefines one object without a new stream (item 3, row 3.2), and
//! [`Terminal::diagnostics`] says which bytes the renderer passed over or refused (item 7, row
//! 9.3). [`Validator`] reads a stream as a terminal does without a canvas and draws nothing, for
//! a server that checks every stream it sends (renderer parity PAR-15).
//!
//! For animation (neoteletext-common `docs/animation.md`): [`Terminal::take_damage`] gives the
//! rectangle of pixels that changed; [`Terminal::set_objects`], [`Terminal::set_animation`] and
//! [`Terminal::compose`] draw numbered objects over the stream's picture into a second canvas,
//! repainting only what changed; and [`Player`] plays WAIT and BLINK on ticks of one sixtieth of
//! a second that its caller says have passed, and with a [`Pace`] gives the stream to the
//! terminal at a serial line's speed (DEC-7031 item 3).
//!
//! Every place NeoTeletext defines on a NAPLPS page is a dot of the page's 960 by 540 raster
//! ([`limits::RASTER_WIDTH`] by [`limits::RASTER_HEIGHT`], DEC-7715, DEC-7716), and the receiver
//! draws the whole raster on a canvas of [`limits::RECEIVER_CANVAS_WIDTH`] by
//! [`limits::RECEIVER_CANVAS_HEIGHT`] showing [`UnitScreenView::NEOTELETEXT`], 9/16 of the unit
//! screen's height: [`dot_steps`] writes a dot as an operand, [`dot_of_point`] reads one back,
//! [`raster_dot`] and [`Rect::on_canvas`] go between dots and any canvas's pixels.
//!
//! ```
//! use naplps::limits::{RECEIVER_CANVAS_HEIGHT, RECEIVER_CANVAS_WIDTH};
//! use naplps::{Canvas, Terminal, UnitScreenView};
//! let mut canvas = Canvas::new(RECEIVER_CANVAS_WIDTH, RECEIVER_CANVAS_HEIGHT, UnitScreenView::NEOTELETEXT).unwrap();
//! let mut terminal = Terminal::new(4);
//! // SO, then RECT FILLED from the drawing point (0, 0): half the screen wide, a quarter high.
//! terminal.feed(&mut canvas, &[0x0E, 0x31, 0x51, 0x40, 0x40]);
//! terminal.finish(&mut canvas);
//! assert_eq!(canvas.pixel(10, 450), Some(terminal.palette().white()));
//! ```
#![no_std]
#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

extern crate alloc;

pub mod bitmap;
mod dots;
pub mod fixed;
pub mod font;
pub mod limits;
pub mod operand;
pub mod palette;
mod play;
mod raster;
mod surface;
pub mod teletext;
mod terminal;
mod text;
mod work;

pub use bitmap::{BitmapSet, JoinForm, JoiningType};
pub use dots::{Rounding, dot_of_point, dot_steps, multi_value_operand, unit_steps};
pub use font::{FontSet, Glyph, StrokeFont};
pub use palette::{Blink, Palette, Rgb};
pub use play::{Pace, Player};
pub use raster::{FillPattern, LineTexture};
pub use surface::{Canvas, Rect, UnitScreenView, dot_scale, raster_dot, raster_shift};
pub use teletext::{TELETEXT_SET_COUNT, TELETEXT_SETS};
pub use terminal::widen;
pub use terminal::{
    Act, Animation, CharSet, Diagnostics, Event, Look, Object, ObjectKind, REFUSAL_KINDS, Refusal, Terminal, Validator,
};

/// What can go wrong outside drawing itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A canvas side is zero or above [`limits::MAX_CANVAS_SIDE`].
    CanvasSize,
    /// A font's text is malformed at this line (0: the text is too long).
    Font(usize),
    /// The objects given, with their frames, labels and state, would hold more than
    /// [`limits::MAX_OBJECT_STATE_BYTES`].
    ObjectsTooLarge,
    /// The object at this index of the set given is not one the `NAPLPS_OBJECTS` record allows,
    /// or repeats an earlier object's number.
    Object(usize),
    /// A bitmap character set's glyph size is outside [`limits::MAX_BITMAP_WIDTH`] by
    /// [`limits::MAX_BITMAP_HEIGHT`], a glyph is not that size or its code is outside 2/0 to
    /// 7/15, or a set's number is not below [`TELETEXT_SET_COUNT`].
    Bitmap,
    /// A picture's title is longer than [`limits::MAX_TITLE_BYTES`] or is not plain text.
    Title,
}

/// Whether `text` is plain text of at most `max_bytes` bytes: UTF-8 (as every `str` is) with no
/// control character, so that it can be shown or spoken as it stands and can carry no command.
/// A label (DEC-6638 item 6) and a title (item 3) must be; the empty text is.
#[must_use]
pub fn is_plain_text(text: &str, max_bytes: usize) -> bool {
    text.len() <= max_bytes && !text.chars().any(char::is_control)
}

impl core::fmt::Display for Error {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::CanvasSize => write!(formatter, "a canvas side must be 1 to {} pixels", limits::MAX_CANVAS_SIDE),
            Self::Font(0) => write!(formatter, "the font is longer than {} bytes", limits::MAX_STROKE_FONT_BYTES),
            Self::Font(line) => write!(formatter, "the font is malformed at line {line}"),
            Self::ObjectsTooLarge => {
                write!(formatter, "a sub-page's objects may hold at most {} bytes", limits::MAX_OBJECT_STATE_BYTES)
            }
            Self::Object(index) => write!(formatter, "object {index} of the set is not a valid object"),
            Self::Bitmap => write!(
                formatter,
                "a bitmap set has glyphs of at most {} by {} pixels for the codes 2/0 to 7/15, and one of {} numbers",
                limits::MAX_BITMAP_WIDTH,
                limits::MAX_BITMAP_HEIGHT,
                TELETEXT_SET_COUNT
            ),
            Self::Title => {
                write!(formatter, "a title is plain text of at most {} bytes", limits::MAX_TITLE_BYTES)
            }
        }
    }
}

impl core::error::Error for Error {}
