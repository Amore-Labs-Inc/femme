//! Files that a chat links to, read where a picture of it opens.
//!
//! | file | holds |
//! |---|---|
//! | `address.rs` | which file a link names, and the place in it |
//! | `load.rs` | the file read from the chat's machine, and what is said when it cannot be |
//! | `place.rs` | the headings and lines of a document, and where it stays when it changes |

pub(crate) mod address;
mod load;
mod place;
