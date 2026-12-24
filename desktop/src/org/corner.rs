//! The head in the top left corner of a chat: the manager the user is talking with. Large when the
//! chat is that person's own seat, small over a branch of theirs. In a window with no room beside the
//! text it stands in a strip of its own above it. A click opens the org.

use femme_proto::Sid;
use gpui::{div, px, Div, FontWeight, ParentElement as _, SharedString, Styled as _};

use super::head::GRID;
use super::model::{Org, Place};
use super::portrait::{self, Motion};
use crate::theme::{bar, bar_text, muted, FONT_PIXEL, META_SIZE};
use crate::ui::{meta, ruled};

/// The transcript's text column: what is left beside it is the head's.
const COLUMN: f32 = 860.;
/// Height of the strip: a head at one pixel a cell, with what pokes out of its box.
const STRIP: f32 = 42.;

/// What to draw for a chat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// Side of a head's cell.
    pub cell: f32,
    /// No room beside the text: the head gets a strip above it, its name next to it.
    pub strip: bool,
}

/// The picture for a chat.
pub struct Corner {
    /// Whose chat it is.
    pub person: String,
    /// As [`Fit::strip`]: it goes above the transcript, not over it.
    pub strip: bool,
    /// The head and what is said about it.
    pub picture: Div,
}

/// How large the head is over a transcript `wide` px across, so that it never covers its text.
pub fn fit(wide: f32, seat: bool) -> Fit {
    let margin = ((wide - COLUMN) / 2.).max(0.);
    let room = |cell: f32| GRID as f32 * cell + 22. <= margin;
    let cell = if seat { [4., 3., 2.] } else { [2., 2., 2.] };
    let cell = cell.into_iter().find(|c| room(*c));
    Fit {
        cell: cell.unwrap_or(1.),
        strip: cell.is_none(),
    }
}

/// The corner of chat `sid`'s transcript, `wide` px across; `None` for an unfiled chat.
pub fn corner(org: &Org, sid: Sid, wide: f32, beat: bool) -> Option<Corner> {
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
    let faces = portrait::faces(seats, fit.cell, motion);
    let done = |picture| {
        Some(Corner {
            person: person.id.clone(),
            strip: fit.strip,
            picture,
        })
    };
    if fit.strip {
        let name = div()
            .font_family(FONT_PIXEL)
            .text_size(px(22.))
            .line_height(px(22.))
            .child(person.title.clone());
        let row = div().flex().items_end().gap(px(8.)).h(px(STRIP)).pb(px(4.));
        return done(row.child(faces).child(name).child(meta(line).mb(px(3.))));
    }
    let side = GRID as f32 * fit.cell * seats.len() as f32;
    let body = div()
        .flex()
        .flex_col()
        .items_start()
        // What pokes out needs the room under the transcript's edge.
        .pt(px(portrait::poke(seats, fit.cell) + 12.))
        .child(faces);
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
    done(
        body.child(name).child(
            div()
                .w(px(side.max(64.)))
                .mt(px(3.))
                .text_size(META_SIZE)
                .line_height(px(14.))
                .text_center()
                .font_weight(FontWeight::NORMAL)
                .text_color(muted())
                .child(line),
        ),
    )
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
        assert!(!fit(1040., true).strip);
        let narrow = fit(900., true);
        assert_eq!((narrow.cell, narrow.strip), (1., true));
        assert_eq!(fit(2240., false).cell, 2., "a branch's is small");
    }

    #[test]
    fn only_a_chat_of_the_org_has_a_head() {
        use crate::org::fixture::Fixture;
        let now = std::time::Instant::now();
        let org = Fixture::new("start", now).look(now);
        let seat = org.people[1].seats[0].sid.unwrap();
        assert_eq!(corner(&org, seat, 1150., false).unwrap().person, "femme");
        let branch = org.people[3].branches[0];
        assert_eq!(
            corner(&org, branch, 1150., false).unwrap().person,
            "academy"
        );
        assert!(corner(&org, femme_proto::Id(7), 1150., false).is_none());
        assert!(tip(&org, branch).starts_with("A branch of Academy"));
    }
}
