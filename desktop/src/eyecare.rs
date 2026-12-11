//! Eye care: two opt-in helpers, each a switch in the `femme` menu, both off until turned on.
//!
//! - The blink reminder ([`blink`]): while FEMME is the active window the webcam is watched
//!   (`femme-blink`); when the eyes stay open past the limit with no blink, a small winged heart
//!   ([`heart`]) flies in, and it leaves the moment the person blinks. A pixel eye at the right
//!   end of the top bar says the camera is on.
//! - Screen warmth ([`warmth`]): the whole screen's colour temperature follows the clock, white by
//!   day and warm in the evening.
//!
//! The choices are kept between runs by [`prefs`].

pub mod blink;
pub mod eye;
pub mod heart;
pub mod prefs;
mod sprite;
pub mod warmth;
