//! Reads the eyes in a frame: where the face is, and whether its eyes are open.

use crate::track::Look;

/// The reader of frames. It keeps what it needs from one frame to the next.
pub(crate) struct Eyes;

impl Eyes {
    pub(crate) fn new() -> Eyes {
        Eyes
    }

    /// What `frame` (640x480 BGR) shows.
    pub(crate) fn see(&mut self, _frame: &[u8]) -> Look {
        // Filled in by the next commits: until then nobody is ever seen.
        Look::Away
    }
}
