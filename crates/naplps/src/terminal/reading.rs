//! What a stream's own bytes asked the presentation process to do, as the terminal read them:
//! for a sender that checks a fragment of NAPLPS before placing it inside its own stream (the
//! script API's raw escape, neoteletext-common `docs/script-api.md` section 7.3). It is the
//! terminal's own reading, recorded where the terminal acts, so that a sender's check and a
//! receiver's reading cannot differ. Bytes a macro runs are not recorded: they are the macro's,
//! defined earlier; the call is.

use super::CharSet;

/// One thing the terminal did on reading a byte of the stream, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Act {
    /// A C0 control, 0/0 to 1/15, as executed (section 6.1): the code-set shifts and ESC among
    /// them. A control that only ends or cancels a sequence in progress is recorded too.
    Control0(u8),
    /// A C1 control by its 8-bit code, 8/0 to 9/15, whichever form it came in (section 6.2):
    /// the definitions, REPEAT, the text controls, BLINK START and STOP.
    Control1(u8),
    /// A designation: G-set `slot`, 0 to 3, now holds `set` (section 4.3.2; a sequence the
    /// standard does not define designates [`CharSet::Null`]).
    Designation {
        /// G0 to G3.
        slot: u8,
        /// What it now holds.
        set: CharSet,
    },
    /// A locking shift by an escape sequence (section 4.3.3): G-set `slot` is now invoked into
    /// the left half (`left`) or the right half of the code table.
    LockingShift {
        /// Into the left half (GL), else the right (GR).
        left: bool,
        /// G0 to G3.
        slot: u8,
    },
    /// An escape sequence that designates and shifts nothing, which the terminal passes over.
    OtherEscape,
    /// A PDI's opcode, 2/0 to 3/15 (section 5.3.1.1, Figure 9); its operand bytes follow it and
    /// are not recorded one by one.
    Opcode(u8),
    /// A character of `set`, 2/0 to 7/15, drawn or passed over (a null set's).
    Character {
        /// The set it came from.
        set: CharSet,
        /// Its code.
        code: u8,
    },
    /// A macro called by its name, 2/0 to 7/14 (section 6.2.2), whether or not one is defined.
    MacroCall(u8),
}
