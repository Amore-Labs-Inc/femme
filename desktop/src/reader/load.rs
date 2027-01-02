//! A file read from the machine its chat runs on, and the sentence for one that cannot be.

use std::sync::Arc;

use femme_proto::Sid;
use gpui::{App, AsyncApp, Image, Task};
use serde::Deserialize;

use super::address::{name_of, Kind};
use crate::code::model::{answer, escaped, Found, TOO_OLD};
use crate::code::Wire;
use crate::transcript::attach::image_format;
use crate::transcript::markdown::{parse_page, Doc};
use crate::video::Clip;

/// The longest markdown that is rendered: all of a page is laid out when it opens, which takes about a
/// millisecond a kilobyte. A longer one shows as text, which is never built whole.
const PAGE_MAX: usize = 300 << 10;

/// A file named by a word of a message rather than by where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Word {
    /// What to look for in the repositories of the chat.
    pub text: String,
    /// Looked for before the path is tried: the path is a guess.
    pub first: bool,
}

/// What a file turned out to be.
pub(super) enum Loaded {
    Doc(Arc<str>, Doc),
    File(Arc<Vec<u8>>),
    Picture(Arc<Image>),
    Video(Arc<Clip>),
}

/// A file that came: where it was found, what it is, and its stamp when the box can say one.
pub(super) struct Came {
    pub path: String,
    pub stamp: Option<String>,
    pub what: Loaded,
}

#[derive(Deserialize)]
struct Stamp {
    stamp: String,
}

/// What a file's stamp says.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stamped {
    Is(String),
    Gone,
    /// The box's FEMME cannot say.
    Never,
    /// No answer now.
    Later,
}

/// Asks whether the file changed.
pub(super) fn stamp(wire: &Wire, sid: Sid, path: &str, cx: &mut App) -> Task<Stamped> {
    let query = format!("/api/code/stamp?sid={sid}&path={}", escaped(path));
    let said = wire.get(sid, query, cx);
    cx.spawn(async move |_| match answer::<Stamp>(said.await) {
        Ok(s) => Stamped::Is(s.stamp),
        Err(why) if why == TOO_OLD || why == "not a code route" => Stamped::Never,
        Err(why) if why.contains("no such file") => Stamped::Gone,
        Err(_) => Stamped::Later,
    })
}

/// Where the repositories of the chat have `text`.
async fn find(wire: &Wire, sid: Sid, text: &str, cx: &mut AsyncApp) -> Option<String> {
    let query = format!("/api/code/find?sid={sid}&text={}", escaped(text));
    let said = cx.update(|cx| wire.get(sid, query, cx));
    match answer::<Found>(said.await) {
        Ok(Found::File { root, path, .. }) => Some(format!("{root}/{path}")),
        _ => None,
    }
}

/// Reads the file at `path`, or the one `word` names.
pub(super) async fn load(
    wire: Wire,
    sid: Sid,
    path: String,
    word: Option<Word>,
    cx: &mut AsyncApp,
) -> Result<Came, String> {
    let first = word.as_ref().filter(|w| w.first);
    let found = match first {
        Some(w) => find(&wire, sid, &w.text, cx).await,
        None => None,
    };
    let at = found.unwrap_or_else(|| path.clone());
    let why = match read(&wire, sid, at, cx).await {
        Ok(came) => return Ok(came),
        Err(why) => why,
    };
    // Agents write paths from the top of a repository too, wherever the chat's folder is.
    if let Some(w) = word.filter(|w| !w.first && is_missing(&why)) {
        if let Some(at) = find(&wire, sid, &w.text, cx).await.filter(|at| *at != path) {
            return read(&wire, sid, at, cx).await;
        }
    }
    Err(why)
}

async fn read(wire: &Wire, sid: Sid, path: String, cx: &mut AsyncApp) -> Result<Came, String> {
    // The stamp first: a file written between the two is read once more, and never missed.
    let stamp = cx.update(|cx| stamp(wire, sid, &path, cx)).await;
    let data = cx.update(|cx| wire.read(sid, path.clone(), cx)).await?;
    let name = name_of(&path).to_owned();
    let what = cx
        .background_executor()
        .spawn(async move { made(&name, data) });
    Ok(Came {
        what: what.await,
        path,
        stamp: match stamp {
            Stamped::Is(s) => Some(s),
            _ => None,
        },
    })
}

/// What the file `name` of `data` is shown as.
pub(super) fn made(name: &str, data: Vec<u8>) -> Loaded {
    if let Some(format) = image_format(name, &data) {
        return Loaded::Picture(Arc::new(Image::from_bytes(format, data)));
    }
    match Kind::of(name) {
        Kind::Video => match Clip::from_bytes(name, &data) {
            Ok(clip) => Loaded::Video(clip),
            Err(_) => Loaded::File(Arc::new(data)),
        },
        Kind::Markdown if data.len() <= PAGE_MAX => {
            let text = String::from_utf8_lossy(&data);
            Loaded::Doc(text.as_ref().into(), parse_page(&text))
        }
        _ => Loaded::File(Arc::new(data)),
    }
}

/// Whether the daemon said that there is no such file.
pub(super) fn is_missing(why: &str) -> bool {
    why.contains("no such file")
}

/// The sentence for the file `name` that could not be read, as the daemon said `why`, and whether
/// trying again may help.
pub(super) fn sentence(name: &str, why: &str) -> (String, bool) {
    let has = |part: &str| why.contains(part);
    let said = if is_missing(why) {
        format!("{name} is not there. It may have been moved or deleted.")
    } else if has("a folder, not a file") {
        format!("{name} is a folder, not a file.")
    } else if has("outside the home folder") || has("`..`") {
        format!("{name} lies outside the home folder, where FEMME reads nothing.")
    } else if has("permission denied") {
        format!("{name} cannot be read: permission denied.")
    } else if has("no such session") {
        // The daemon reads for open chats only.
        format!("{name} cannot be read from here: this chat is closed.")
    } else if has("are not sent") {
        format!("{name} is too big to open here.")
    } else {
        return (format!("{name} could not be read: {why}."), true);
    };
    (said, false)
}
