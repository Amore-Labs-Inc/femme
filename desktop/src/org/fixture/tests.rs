use super::*;
use crate::org::model::Entry;

fn at(secs: u64, from: Instant) -> Instant {
    from + Duration::from_secs(secs)
}

fn last(org: &Org) -> &Round {
    org.rounds_of("femme").last().expect("a round")
}

#[test]
fn a_blind_round_shows_neither_side_until_both_are_ready() {
    let now = Instant::now();
    let mut fake = Fixture::new("blind", now);
    let early = fake.look(at(3, now));
    let round = last(&early);
    assert_eq!(round.stage, Stage::Blind);
    assert_eq!(round.sides["astra"].state, SideState::Ready);
    assert!(
        round.sides["astra"].pitch.is_empty(),
        "ready, and held back"
    );
    let both = fake.look(at(6, now));
    assert_eq!(last(&both).stage, Stage::Open);
    assert!(last(&both).sides.values().all(|s| !s.pitch.is_empty()));
    assert!(both.rev > early.rev);
}

#[test]
fn a_message_a_kept_line_a_fight_and_a_run() {
    let now = Instant::now();
    let mut fake = Fixture::new("start", now);
    assert!(fake.look(now).rounds_of("femme").is_empty());
    let answer = fake
        .post("say", &json!({"person": "femme", "text": "hello"}), now)
        .unwrap();
    let id = answer["round"].as_str().unwrap().to_owned();
    assert!(fake.post("fight", &json!({"round": id}), now).is_err());
    fake.post("peek", &json!({"round": id}), now).unwrap();
    assert!(last(&fake.look(now)).is_open());
    let keep = json!({"round": id, "line": "astra:pitch:0", "on": true});
    fake.post("keep", &keep, now).unwrap();
    fake.post("fight", &json!({"round": id}), at(10, now))
        .unwrap();
    assert!(last(&fake.look(at(13, now))).shots_pending());
    let shots = fake.look(at(16, now));
    assert!(last(&shots).sides.values().all(|s| !s.shot.is_empty()));
    fake.post("run", &json!({"round": id}), at(20, now))
        .unwrap();
    let done = fake.look(at(60, now));
    assert_eq!(last(&done).winner.as_deref(), Some("astra"));
    assert_eq!(last(&done).notes.len(), 1);
    assert_eq!(
        done.person("femme").unwrap().to,
        "astra",
        "who runs it is who hears the next one"
    );
}

#[test]
fn one_lead_alone_until_the_switch_moves() {
    let now = Instant::now();
    let mut fake = Fixture::new("open", now);
    let rounds = fake.look(now).rounds_of("femme").len();
    let to = |to: &str| json!({"person": "femme", "to": to});
    // the keys go by place: left lead, both, right lead, and nowhere for a manager who is alone
    let org = fake.look(now);
    let pair = org.person("femme").unwrap();
    let seat = |n: usize| Some(pair.seats[n].key.as_str());
    assert_eq!(pair.places(), [seat(0), Some(FIGHT), seat(1)]);
    assert_eq!(org.person("cola").unwrap().places(), [None; 3]);
    fake.post("talk", &to("opus"), now).unwrap();
    let say = json!({"person": "femme", "text": "only you"});
    fake.post("say", &say, now).unwrap();
    let org = fake.look(at(3, now));
    assert_eq!(org.rounds_of("femme").len(), rounds, "no round");
    let Some(Entry::Talk(t)) = org.history("femme").last().copied() else {
        panic!("the message stands at the end of the history");
    };
    assert_eq!(
        (t.seat.as_str(), t.said.len(), t.is_on()),
        ("opus", 1, true)
    );
    assert!(!fake.look(at(6, now)).talks["femme"][0].is_on());
    fake.post("talk", &to(FIGHT), at(6, now)).unwrap();
    fake.post("say", &say, at(6, now)).unwrap();
    assert_eq!(fake.look(at(6, now)).rounds_of("femme").len(), rounds + 1);
}

#[test]
fn filing_moves_a_chat_and_the_people_sit_in_a_daemons_chats() {
    let now = Instant::now();
    let mut fake = Fixture::new("start", now);
    let live: Vec<Sid> = (10..24).map(Id).collect();
    fake.sit(&live);
    let org = fake.look(now);
    assert_eq!(org.people[0].seats[0].sid, Some(Id(10)));
    assert_eq!(org.place(Id(23)), None, "the last two stay unfiled");
    let (offer, to) = org.offer_from(&[Id(16)]).expect("the academy's offer");
    assert_eq!(to.id, "cola");
    let body = json!({"sid": Id(23).to_string(), "person": "cola"});
    fake.post("file", &body, now).unwrap();
    assert_eq!(fake.look(now).place(Id(23)).unwrap().person().id, "cola");
    let body = json!({"id": offer.id, "go": true});
    fake.post("offer", &body, now).unwrap();
    assert!(fake.look(now).offers.is_empty());
}
