//! Several chats on screen at once. A chat dragged from the sidebar onto the centre opens beside
//! the one shown, in a tile of its own (its transcript over its composer); every tile but the first
//! has a `×` in its top left corner that closes it. The first tile is the session the sidebar has
//! selected, as before. Tiles sit in rows of up to three.

use femme_proto::state::Session;
use femme_proto::Sid;
use gpui::{
    div, px, AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Subscription,
};

use super::FemmeApp;
use crate::composer::watches::OpenWatched;
use crate::composer::Composer;
use crate::net;
use crate::theme::{accent_soft, muted, neon, surface, BODY_SIZE, GUTTER};
use crate::transcript::Transcript;
use crate::ui::{brand_tile, icon_button, ruled, Brand, Glyph};

/// The most chats beside the selected one: six tiles in all, two rows of three.
const MAX_SPLITS: usize = 5;
/// Every tile on screen at once: the chat shown, the chats beside it and a picture (`dock.rs`).
pub(super) const MAX_TILES: usize = MAX_SPLITS + 1;
/// How many tiles share a row.
const PER_ROW: usize = 3;

/// A chat shown beside the selected one.
pub(super) struct Split {
    pub(super) sid: Sid,
    transcript: Entity<Transcript>,
    composer: Entity<Composer>,
    /// A click on a chat it watches.
    _opens: Subscription,
}

/// The chats beside the selected one after `add` is asked for: unchanged when it is the selected
/// chat, already there, or there is no room. A picture beside the chats takes none: it steps aside
/// for the sixth chat (`dock.rs`).
fn may_add(current: Option<Sid>, have: &[Sid], add: Sid) -> bool {
    current != Some(add) && !have.contains(&add) && have.len() < MAX_SPLITS
}

/// How many tiles each row holds for `n` tiles: rows of [`PER_ROW`], the last one what is left.
fn rows_of(n: usize) -> Vec<usize> {
    let mut rows = vec![PER_ROW; n / PER_ROW];
    if !n.is_multiple_of(PER_ROW) {
        rows.push(n % PER_ROW);
    }
    rows
}

impl Split {
    /// Whether the view with this id is its transcript.
    pub(super) fn shows(&self, view: gpui::EntityId) -> bool {
        self.view() == view
    }

    pub(super) fn view(&self) -> gpui::EntityId {
        self.transcript.entity_id()
    }

    pub(super) fn composer(&self) -> &Entity<Composer> {
        &self.composer
    }
}

impl FemmeApp {
    /// A chat was dropped on the centre: it opens beside what is shown.
    pub(super) fn add_split(&mut self, sid: Sid, cx: &mut Context<Self>) {
        if !may_add(self.shown.sid, &self.split_sids(), sid) {
            return;
        }
        crate::usage::used("split view", cx);
        let net = self.net.clone();
        let dictation = self.dictation.clone();
        let transcript = cx.new(|cx| {
            let mut t = Transcript::new(net.clone(), cx);
            t.set_session(Some(sid), cx);
            t
        });
        let composer = cx.new(|cx| {
            let mut c = Composer::new(net, cx);
            c.set_transcript(transcript.clone());
            c.set_dictation(dictation.clone());
            c.set_org(self.org.clone(), cx);
            c.set_session(Some(sid), cx);
            c
        });
        let open = |t: &mut Self, _, ev: &OpenWatched, cx: &mut Context<Self>| {
            t.open_session(ev.0, cx);
        };
        self.splits.push(Split {
            sid,
            transcript,
            _opens: cx.subscribe(&composer, open),
            composer,
        });
        self.tell_splits(cx);
        cx.notify();
    }

    /// The sidebar keeps the chats on screen where they are in its list.
    fn tell_splits(&self, cx: &mut Context<Self>) {
        let sids = self.split_sids();
        self.sidebar.update(cx, |s, cx| s.set_beside(sids, cx));
    }

    /// The chats beside the selected one, in tile order.
    pub(super) fn split_sids(&self) -> Vec<Sid> {
        self.splits.iter().map(|s| s.sid).collect()
    }

    /// The `×` of a tile.
    fn close_split(&mut self, sid: Sid, cx: &mut Context<Self>) {
        self.splits.retain(|s| s.sid != sid);
        self.tell_splits(cx);
        cx.notify();
    }

    /// Drops the tiles whose chat is `selected` now (it is the first tile) or is closed.
    pub(super) fn prune_splits(&mut self, cx: &mut Context<Self>) {
        let selected = self.shown.sid;
        let live: Vec<Sid> = match &self.net {
            Some(net) => net.read(cx).model.live().iter().map(|s| s.id).collect(),
            None => Vec::new(),
        };
        self.splits
            .retain(|s| Some(s.sid) != selected && live.contains(&s.sid));
        self.tell_splits(cx);
        self.dock.update(cx, |d, cx| d.keep_live(&live, cx));
        self.code.update(cx, |d, cx| d.keep_live(&live, cx));
    }

    /// One tile beside the first: the `×`, the chat's name and its model's tile, then its
    /// transcript over its composer.
    fn split_tile(&self, s: &Split, cx: &mut Context<Self>) -> AnyElement {
        let sid = s.sid;
        let session: Option<Session> = self
            .net
            .as_ref()
            .and_then(|n| n.read(cx).model.sessions.get(&sid).cloned());
        let title = session.as_ref().map(net::title).unwrap_or_default();
        let brand = session
            .as_ref()
            .map(|s| Brand::of(s.agent, s.model.as_deref()));
        let full = StyleRefinement::default().size_full();
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .child(
                icon_button(("split-x", sid.0 as u64), Glyph::Close)
                    .size(px(18.))
                    .on_click(cx.listener(move |this, _, _, cx| this.close_split(sid, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(BODY_SIZE)
                    .text_color(muted())
                    .child(title),
            )
            .children(brand.map(brand_tile));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(head)
            .child(
                ruled(div().flex_1().min_h_0().bg(surface()).overflow_hidden())
                    .child(s.transcript.clone().cached(full)),
            )
            .child(div().flex_none().child(s.composer.clone()))
            .into_any_element()
    }

    /// The centre with its tiles: `first` (the selected session's centre) alone, or with the chats
    /// opened beside it, in rows. A chat dragged over it tints it: letting go opens it here.
    pub(super) fn tiled(&self, first: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let mut tiles = vec![div()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(first)
            .into_any_element()];
        for s in &self.splits {
            tiles.push(self.split_tile(s, cx));
        }
        let mut tiles = tiles.into_iter();
        let rows = rows_of(self.splits.len() + 1).into_iter().map(|n| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .gap(GUTTER)
                .children(tiles.by_ref().take(n))
        });
        div()
            .id("centre-tiles")
            .size_full()
            .flex()
            .flex_col()
            .gap(GUTTER)
            .children(rows.collect::<Vec<_>>())
            .drag_over::<crate::sidebar::DraggedChat>(|d, _, _, _| {
                d.bg(accent_soft()).border_1().border_color(neon())
            })
            .on_drop(
                cx.listener(|this, chat: &crate::sidebar::DraggedChat, _, cx| {
                    this.add_split(chat.sid, cx)
                }),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use femme_proto::Id;

    #[test]
    fn a_chat_opens_beside_once_and_never_beside_itself() {
        let have = [Id(2), Id(3)];
        assert!(may_add(Some(Id(1)), &have, Id(4)));
        assert!(!may_add(Some(Id(1)), &have, Id(1)), "it is the first tile");
        assert!(!may_add(Some(Id(1)), &have, Id(3)), "it is open already");
        let full: Vec<Sid> = (2..2 + MAX_SPLITS as u128).map(Id).collect();
        assert!(!may_add(Some(Id(1)), &full, Id(99)), "no room");
    }

    #[test]
    fn tiles_sit_in_rows_of_three() {
        assert_eq!(rows_of(1), [1]);
        assert_eq!(rows_of(2), [2]);
        assert_eq!(rows_of(3), [3]);
        assert_eq!(rows_of(4), [3, 1]);
        assert_eq!(rows_of(6), [3, 3]);
    }
}
