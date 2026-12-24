//! The head in the top left corner of a chat: the manager the user is talking with. Large when the
//! chat is that person's own seat, small over a branch of theirs. A click opens the org.

use femme_proto::Sid;
use gpui::{div, px, Div, FontWeight, ParentElement as _, SharedString, Styled as _};

use super::head::GRID;
use super::model::{Org, Place};
use super::portrait::{self, Motion};
use crate::theme::{bar, bar_text, muted, FONT_PIXEL, META_SIZE};
use crate::ui::ruled;

/// The transcript's text column: what is left beside it is the head's.
const COLUMN: f32 = 860.;

/// What to draw for a chat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// Side of a head's cell.
    pub cell: f32,
    /// There is room for words under or beside the head.
    pub words: bool,
}

/// How large the head is over a transcript `wide` px across, so that it never covers its text.
pub fn fit(wide: f32, seat: bool) -> Fit {
    let margin = ((wide - COLUMN) / 2.).max(0.);
    let room = |cell: f32| GRID as f32 * cell + 22. <= margin;
    let cell = if seat { [4., 3., 2.] } else { [2., 2., 2.] };
    let cell = cell.into_iter().find(|c| room(*c)).unwrap_or(1.);
    Fit {
        cell,
        words: room(cell) && cell > 1.,
    }
}

/// The corner's picture for chat `sid`, and the person it belongs to; `None` for an unfiled chat.
pub fn corner(org: &Org, sid: Sid, wide: f32, beat: bool) -> Option<(String, Div)> {
    let place = org.place(sid)?;
    let person = place.person();
    let (seats, line) = match place {
        Place::Seat(_, seat) => (std::slice::from_ref(seat), seat_line(place)),
        Place::Branch(_) => (&person.seats[..], "a branch".to_owned()),
    };
    let is_seat = matches!(place, Place::Seat(..));
    // A branch of a pair has both of them over it, each half as large.
    let mut fit = fit(wide, is_seat);
    if !is_seat && seats.len() > 1 {
        fit.cell = 1.;
    }
    let motion = Motion {
        beat,
        lively: false,
    };
    let side = GRID as f32 * fit.cell * seats.len() as f32;
    let mut body = div()
        .flex()
        .flex_col()
        .items_start()
        // What pokes out needs the room under the transcript's edge.
        .pt(px(portrait::poke(seats, fit.cell) + 12.))
        .child(portrait::faces(seats, fit.cell, motion));
    if fit.words {
        let name = ruled(
            div()
                .w(px(side.max(64.)))
                .px(px(4.))
                .bg(bar())
                .text_color(bar_text()),
        )
        .font_family(FONT_PIXEL)
        .text_size(px(if fit.cell >= 3. { 22. } else { 18. }))
        .line_height(px(if fit.cell >= 3. { 22. } else { 18. }))
        .text_center()
        .child(div().truncate().child(person.title.clone()));
        body = body.child(name).child(
            div()
                .w(px(side.max(64.)))
                .mt(px(3.))
                .text_size(META_SIZE)
                .line_height(px(14.))
                .text_center()
                .font_weight(FontWeight::NORMAL)
                .text_color(muted())
                .child(line),
        );
    }
    Some((person.id.clone(), body))
}

fn seat_line(place: Place<'_>) -> String {
    match place {
        Place::Seat(p, seat) if p.is_pair() => format!("{}'s own chat", seat.title()),
        Place::Seat(_, seat) => seat.state.word().to_owned(),
        Place::Branch(_) => String::new(),
    }
}

/// The tooltip over the corner.
pub fn tip(org: &Org, sid: Sid) -> SharedString {
    match org.place(sid) {
        Some(Place::Seat(p, _)) => format!("You are talking with {}. Click: everyone", p.title),
        Some(Place::Branch(p)) => format!("A branch of {}. Click: everyone", p.title),
        None => String::new(),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_head_fits_beside_the_text_or_shrinks() {
        assert_eq!(fit(2240., true).cell, 4.);
        assert_eq!(fit(1150., true).cell, 3.);
        assert_eq!(fit(1040., true).cell, 2.);
        let narrow = fit(700., true);
        assert_eq!((narrow.cell, narrow.words), (1., false));
        assert_eq!(fit(2240., false).cell, 2., "a branch's is small");
    }

    #[test]
    fn only_a_chat_of_the_org_has_a_head() {
        use crate::org::fixture::Fixture;
        let now = std::time::Instant::now();
        let org = Fixture::new("start", now).look(now);
        let seat = org.people[1].seats[0].sid.unwrap();
        assert_eq!(corner(&org, seat, 1150., false).unwrap().0, "femme");
        let branch = org.people[3].branches[0];
        assert_eq!(corner(&org, branch, 1150., false).unwrap().0, "academy");
        assert!(corner(&org, femme_proto::Id(7), 1150., false).is_none());
        assert!(tip(&org, branch).starts_with("A branch of Academy"));
    }
}
