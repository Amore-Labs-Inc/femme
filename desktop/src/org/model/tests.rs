use super::*;
use femme_proto::Id;

fn sid(n: u128) -> Sid {
    Id(n)
}

fn sample() -> Org {
    let (a, b, c, d) = (sid(1), sid(2), sid(3), sid(9));
    let body = format!(
        r##"{{ "v": 1, "rev": 12, "new_field": true,
        "people": [
          {{ "id": "desk", "title": "Desk", "top": true,
             "seats": [{{ "key": "opus", "color": "#d97757", "effort": null, "state": "asleep", "sid": null }}] }},
          {{ "id": "femme", "title": "FEMME", "area": "the app itself",
             "seats": [
               {{ "key": "opus", "name": "Opus", "effort": "medium", "sid": "{a}", "state": "working" }},
               {{ "key": "astra", "sid": "{b}", "state": "a word from the future" }} ],
             "branches": ["{c}", "not a sid", "{d}"] }} ],
        "filed": {{ "{c}": "femme" }},
        "offers": [{{ "id": "o1", "from": "{c}", "to": "desk", "why": "mail", "at": 1 }},
                   {{ "id": "o2", "from": "{c}", "to": "nobody" }}],
        "rounds": {{ "femme": [{{ "id": "r1", "person": "femme", "stage": "open",
            "sides": {{ "opus": {{ "state": "ready", "roast": ["slow"], "pitch": ["cache it", "ship it"] }},
                        "astra": {{ "state": "ready", "roast": [], "pitch": ["measure first"] }} }},
            "same": [["opus:pitch:0", "astra:pitch:0"]],
            "kept": ["opus:pitch:1", "astra:pitch:0", "astra:pitch:9", "junk"], "winner": null }}] }} }}"##
    );
    parse(&body).expect("the sample parses")
}

#[test]
fn an_answer_with_nulls_unknown_words_and_bad_ids_still_reads() {
    let org = sample();
    let femme = org.person("femme").unwrap();
    assert_eq!(femme.branches, [sid(9), sid(3)], "the newest first");
    assert_eq!(femme.seats[1].state, SeatState::Idle);
    assert_eq!(org.people[0].seats[0].sid, None);
    assert!(org.people[0].seats[0].state.is_out());
    assert_eq!(org.people[0].seats[0].engine(), "");
    assert!(org.is_busy());
    let (top, row) = org.ranks();
    assert_eq!((top.len(), row.len()), (1, 1));
    assert!(parse("3").is_err() && parse("").is_err());
    assert_eq!(parse("{}").unwrap(), Org::default());
}

#[test]
fn a_chat_is_placed_by_its_seat_first_then_its_filing() {
    let org = sample();
    let seat = org.place(sid(2)).unwrap();
    assert!(matches!(seat, Place::Seat(p, s) if p.id == "femme" && s.key == "astra"));
    assert!(matches!(org.place(sid(3)), Some(Place::Branch(p)) if p.id == "femme"));
    assert_eq!(org.place(sid(4)), None);
}

#[test]
fn an_offer_to_somebody_unknown_is_passed_over() {
    let org = sample();
    let (offer, to) = org.offer_from(&[sid(1), sid(3)]).unwrap();
    assert_eq!((offer.id.as_str(), to.id.as_str()), ("o1", "desk"));
    assert!(org.offer_from(&[sid(1)]).is_none());
}

#[test]
fn line_ids_go_both_ways() {
    for text in ["opus:roast:0", "astra:pitch:12", "a:b:shot:3"] {
        let id: LineId = text.parse().unwrap();
        assert_eq!(id.to_string(), text);
    }
    for bad in [
        "",
        "opus",
        "opus:roast",
        "opus:joke:1",
        ":roast:1",
        "opus:roast:x",
    ] {
        assert!(bad.parse::<LineId>().is_err(), "{bad}");
    }
}

#[test]
fn the_plan_is_the_kept_lines_that_exist_and_the_score_counts_them() {
    let org = sample();
    let round = &org.rounds_of("femme")[0];
    let plan: Vec<&str> = round.plan().into_iter().map(|(_, text)| text).collect();
    assert_eq!(plan, ["ship it", "measure first"]);
    let seats = &org.person("femme").unwrap().seats;
    assert_eq!(round.leader(seats), None, "one each is a tie");
    let mut ahead = round.clone();
    ahead.kept.push("opus:roast:0".into());
    assert_eq!(ahead.leader(seats).unwrap().key, "opus");
    assert!(round.is_same(&"astra:pitch:0".parse().unwrap()));
    assert!(!round.is_same(&"opus:pitch:1".parse().unwrap()));
}

#[test]
fn no_counterpoint_from_either_side_means_the_idea_holds() {
    let mut round = sample().rounds_of("femme")[0].clone();
    assert!(!round.holds(), "opus had one");
    round.sides.get_mut("opus").unwrap().roast.clear();
    assert!(round.holds());
    round.sides.get_mut("astra").unwrap().state = SideState::Failed;
    assert!(!round.holds(), "a side that failed agreed to nothing");
    round.stage = Stage::Blind;
    assert!(!round.holds() && !round.is_open());
}

#[test]
fn shots_wait_until_neither_side_is_writing() {
    let mut round = sample().rounds_of("femme")[0].clone();
    round.stage = Stage::Fight;
    assert!(!round.shots_pending());
    round.sides.get_mut("astra").unwrap().state = SideState::Thinking;
    assert!(round.shots_pending());
}

#[test]
fn colours_and_effort_pips() {
    assert!(color("#d97757").is_some());
    assert!(color("d97757").is_none() && color("#d977").is_none() && color("#zzzzzz").is_none());
    let seat = |effort: &str| Seat {
        effort: effort.into(),
        ..Seat::default()
    };
    assert_eq!(seat("medium").power(), 2);
    assert_eq!(seat("max").power(), 5);
    assert_eq!(seat("").power(), 0);
}

#[test]
fn a_talk_answered_together_is_read_with_where_its_answer_is() {
    let body = r#"{ "talks": { "femme": [
        { "id": "t1", "seat": "opus", "text": "red", "files": [], "at": 1, "state": "done", "said": [],
          "why": "it answered this together with a later message", "with": "t2" },
        { "id": "t2", "seat": "opus", "text": "blue", "files": [], "at": 2, "state": "done",
          "said": [{ "text": "both", "at": 3 }], "why": null, "with": null } ] } }"#;
    let org = parse(body).unwrap();
    let all = &org.talks["femme"];
    assert_eq!(all[0].with.as_deref(), Some("t2"));
    assert!(all[0].why.is_some() && all[0].said.is_empty());
    assert_eq!(
        (&all[1].with, all[1].said[0].text.as_str()),
        (&None, "both")
    );
}

#[test]
fn the_effort_is_said_once() {
    let engine = |model: &str, effort: &str| {
        let (model, effort) = (model.into(), effort.into());
        let seat = Seat {
            model,
            effort,
            ..Seat::default()
        };
        seat.engine()
    };
    for (model, effort, says) in [
        ("gemini-4-neon-xhigh", "xhigh", "gemini-4-neon-xhigh"),
        ("gemini-4-neon-high", "high", "gemini-4-neon-high"),
        // the end of another word is not it
        ("gemini-4-neon-xhigh", "high", "gemini-4-neon-xhigh high"),
        ("claude-opus-5-6", "medium", "claude-opus-5-6 medium"),
        ("qwen4-35b-a3b", "", "qwen4-35b-a3b"),
        ("", "high", "high"),
    ] {
        assert_eq!(engine(model, effort), says);
    }
}
