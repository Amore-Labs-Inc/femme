//! What an app may ask the host to do.
//!
//! An intent is one small JSON object, handed over by `femme_app_intent`:
//!
//! ```json
//! {"v":1,"kind":"open_app","app":"exposure-ai"}
//! {"v":1,"kind":"close","reason":"no GPU adapter"}
//! ```
//!
//! | `kind` | Other fields | The host |
//! | --- | --- | --- |
//! | `open_app` | `app`: an id from the feed | shows that app's own card |
//! | `close` | `reason`: plain words, may be empty | calls `femme_app_stop` and closes the screen |
//!
//! That is all of version 1: an app reads the feed and can point at an app. It cannot
//! deploy, stop or delete anything. A host ignores a `kind` it does not know and any extra
//! field, so kinds can be added without a new interface version.

/// The `v` of every intent this version writes.
pub const VERSION: u32 = 1;

/// `kind`: show the card of the app named in `app`.
pub const OPEN_APP: &str = "open_app";

/// `kind`: the app is done or cannot go on; `reason` says why.
pub const CLOSE: &str = "close";

/// No intent is longer than this many bytes, so a host buffer of this size always fits one.
pub const MAX_LEN: usize = 1024;
