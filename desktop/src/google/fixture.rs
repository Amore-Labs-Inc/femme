//! A fake Google over built-in sample data (`FEMME_GOOGLE_FIXTURE`): three accounts, a few mails
//! each, a week of events. Every op works against the in-memory copy, so each action of the panels
//! can be tried and photographed; nothing is stored or sent. Its sign-in page is the redirect
//! itself, so the loopback listener's whole flow runs with no Google account.

use femme_proto::rpc::{CalEvent, GoogleOp, GoogleResp, MailAct, MailHead, Rsvp};

use super::when;

/// The accounts a sign-in adds, in order.
const POOL: [&str; 3] = [
    "sam.rivers@gmail.example",
    "sam@studio.example",
    "ops@studio.example",
];
/// Mails per page.
const PAGE: usize = 6;

struct Mail {
    account: String,
    head: MailHead,
    to: String,
    text: String,
    labels: Vec<&'static str>,
}

/// The fake's accounts, mails and events.
pub struct Fixture {
    configured: bool,
    accounts: Vec<String>,
    mails: Vec<Mail>,
    events: Vec<CalEvent>,
    sent: usize,
}

impl Fixture {
    /// `in`: every account signed in; `out`: none; `unset`: the Google app is not set up.
    pub fn new(mode: &str) -> Self {
        let now = when::now_ms();
        let offset = when::offset_at(now);
        Self::at(mode, now, offset)
    }

    fn at(mode: &str, now: i64, offset: i64) -> Self {
        let accounts = if mode == "in" {
            POOL.iter().map(|a| a.to_string()).collect()
        } else {
            Vec::new()
        };
        Fixture {
            configured: mode != "unset",
            accounts,
            mails: mails(now),
            events: events(when::day_start(when::day_of(now, offset), offset)),
            sent: 0,
        }
    }

    fn status(&self) -> GoogleResp {
        GoogleResp::Status {
            configured: self.configured,
            accounts: self.accounts.clone(),
        }
    }

    fn signed_in(&self, account: &str) -> Result<(), String> {
        if self.accounts.iter().any(|a| a == account) {
            Ok(())
        } else {
            Err(format!("{account} is not signed in"))
        }
    }

    /// Answers `op` as the daemon would.
    /// The Google app's id and secret were saved.
    pub fn configure(&mut self) {
        self.configured = true;
    }

    /// The fake's answer to `op`.
    pub fn answer(&mut self, op: GoogleOp) -> Result<GoogleResp, String> {
        if !self.configured && op != GoogleOp::Status {
            return Err("the Google app is not set up (docs/google.md)".into());
        }
        match op {
            GoogleOp::Status => Ok(self.status()),
            GoogleOp::SignInUrl { redirect } => Ok(GoogleResp::SignInUrl {
                url: format!("{redirect}/?state=fixture&code=fixture-code"),
            }),
            GoogleOp::SignIn { code, state } => {
                if code != "fixture-code" || state != "fixture" {
                    return Err("the sign-in code is not the fixture's".into());
                }
                if let Some(next) = POOL.iter().find(|a| !self.accounts.iter().any(|b| b == *a)) {
                    self.accounts.push(next.to_string());
                }
                Ok(self.status())
            }
            GoogleOp::SignOut { account } => {
                self.accounts.retain(|a| *a != account);
                Ok(self.status())
            }
            GoogleOp::Mails {
                account,
                query,
                page,
            } => {
                self.signed_in(&account)?;
                let mut words: Vec<String> =
                    query.split_whitespace().map(str::to_lowercase).collect();
                if words.is_empty() {
                    words.push("in:inbox".into());
                }
                let mut found: Vec<&Mail> = self
                    .mails
                    .iter()
                    .filter(|m| m.account == account)
                    .filter(|m| words.iter().all(|w| matches(m, w)))
                    .collect();
                found.sort_by_key(|m| -m.head.date);
                let from: usize = page.and_then(|p| p.parse().ok()).unwrap_or(0);
                let mails: Vec<MailHead> = found
                    .iter()
                    .skip(from)
                    .take(PAGE)
                    .map(|m| m.head.clone())
                    .collect();
                let next = (found.len() > from + PAGE).then(|| (from + PAGE).to_string());
                Ok(GoogleResp::Mails { mails, next })
            }
            GoogleOp::Mail { account, id } => {
                self.signed_in(&account)?;
                let m = self.find(&account, &id)?;
                Ok(GoogleResp::Mail {
                    head: m.head.clone(),
                    to: m.to.clone(),
                    cc: String::new(),
                    text: m.text.clone(),
                })
            }
            GoogleOp::MailAct { account, id, act } => {
                self.signed_in(&account)?;
                let m = self.find_mut(&account, &id)?;
                match act {
                    MailAct::Archive => m.labels.retain(|l| *l != "inbox"),
                    MailAct::Trash => m.labels = vec!["trash"],
                    MailAct::Read => m.head.unread = false,
                    MailAct::Unread => m.head.unread = true,
                    MailAct::Star => m.head.starred = true,
                    MailAct::Unstar => m.head.starred = false,
                }
                Ok(GoogleResp::Done)
            }
            GoogleOp::Send { account, to, .. } => {
                self.signed_in(&account)?;
                if !to.contains('@') {
                    return Err(format!("{to:?} is not an address"));
                }
                self.sent += 1;
                Ok(GoogleResp::Done)
            }
            GoogleOp::Events { from, to } => Ok(GoogleResp::Events(
                self.events
                    .iter()
                    .filter(|e| self.accounts.contains(&e.account))
                    .filter(|e| e.start < to && e.end > from)
                    .cloned()
                    .collect(),
            )),
            GoogleOp::Rsvp {
                account,
                calendar,
                event,
                answer,
            } => {
                self.signed_in(&account)?;
                let ev = self
                    .events
                    .iter_mut()
                    .find(|e| e.account == account && e.calendar == calendar && e.id == event)
                    .ok_or("no such event")?;
                ev.rsvp = Some(answer);
                Ok(GoogleResp::Done)
            }
        }
    }

    fn find(&self, account: &str, id: &str) -> Result<&Mail, String> {
        self.mails
            .iter()
            .find(|m| m.account == account && m.head.id == id)
            .ok_or_else(|| "no such mail".into())
    }

    fn find_mut(&mut self, account: &str, id: &str) -> Result<&mut Mail, String> {
        self.mails
            .iter_mut()
            .find(|m| m.account == account && m.head.id == id)
            .ok_or_else(|| "no such mail".into())
    }
}

/// A small part of Gmail's search: `in:inbox`, `is:unread`, `is:starred`, `in:trash`, else words of
/// the sender, subject or text. A mail is in the inbox unless the query names another place.
fn matches(m: &Mail, word: &str) -> bool {
    match word {
        "in:inbox" => m.labels.contains(&"inbox"),
        "in:trash" => m.labels.contains(&"trash"),
        "is:unread" => m.head.unread,
        "is:starred" => m.head.starred,
        "in:anywhere" | "in:all" => true,
        w => [&m.head.from, &m.head.subject, &m.text]
            .iter()
            .any(|f| f.to_lowercase().contains(w)),
    }
}

fn mails(now: i64) -> Vec<Mail> {
    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    #[rustfmt::skip]
    let rows: [(usize, &str, &str, &str, i64, bool, bool); 14] = [
        (0, "Ada Park <ada@example.org>", "Saturday hike?", "Thinking of the ridge trail, leaving at 8. Bring water and the good boots.", 12 * MIN, true, false),
        (0, "Bank Notices <no-reply@bank.example>", "Your statement is ready", "Your December statement is ready to view in online banking.", 3 * HOUR, false, false),
        (0, "Leo <leo@example.net>", "Photos from the weekend", "Uploaded them to the shared album, the one by the lake is the best.", DAY + 2 * HOUR, false, true),
        (0, "Train Tickets <tickets@rail.example>", "Your trip on Friday", "Coach 7, seat 42. Departure 09:14 from platform 3.", 3 * DAY, false, false),
        (0, "Mum <mum@example.org>", "Sunday lunch", "Lunch at one? Your aunt is coming too.", 9 * DAY, false, false),
        (0, "Newsletter <news@reading.example>", "Five books for winter", "Our picks for the long evenings.", 20 * DAY, false, false),
        (0, "Ada Park <ada@example.org>", "Re: the map", "Found it, it was in the car.", 40 * DAY, false, false),
        (0, "Gym <hello@gym.example>", "Holiday hours", "We close at 18:00 on the 24th.", 50 * DAY, false, false),
        (1, "Mira Chen <mira@client.example>", "Contract draft v3", "Attached the third draft. Main change is the payment schedule in section 4.", 40 * MIN, true, true),
        (1, "Jonas <jonas@studio.example>", "Standup notes", "Shipped: pricing page. Next: onboarding emails. Blocked: none.", 5 * HOUR, true, false),
        (1, "Calendar <calendar@studio.example>", "Invitation: Design review", "Design review, Thursday 14:00–15:00, room 2 or the call link.", DAY + 5 * HOUR, false, false),
        (1, "Invoices <billing@hosting.example>", "Invoice December", "Your invoice for December is 48.00 EUR.", 4 * DAY, false, false),
        (2, "Monitor <alerts@uptime.example>", "Site is back up", "studio.example is up again after 3 minutes of downtime.", 2 * HOUR, true, false),
        (2, "Support <help@hosting.example>", "Ticket #4821 closed", "Your ticket about the DNS change has been closed.", 2 * DAY, false, false),
    ];
    rows.iter()
        .enumerate()
        .map(
            |(i, &(acct, from, subject, text, age, unread, starred))| Mail {
                account: POOL[acct].to_owned(),
                head: MailHead {
                    account: POOL[acct].to_owned(),
                    id: format!("m{i}"),
                    thread: format!("t{i}"),
                    from: from.into(),
                    subject: subject.into(),
                    snippet: text.chars().take(90).collect(),
                    date: now - age,
                    unread,
                    starred,
                },
                to: POOL[acct].to_owned(),
                text: format!("{text}\n\n— {}", from.split(" <").next().unwrap_or(from)),
                labels: vec!["inbox"],
            },
        )
        .collect()
}

/// An event of the sample week: (account, calendar, colour), title, start after midnight, length,
/// all day, place, call, the user's answer.
type Row = (
    (&'static str, String, String),
    &'static str,
    i64,
    i64,
    bool,
    &'static str,
    Option<&'static str>,
    Option<Rsvp>,
);

/// A week of events from local midnight `today`.
fn events(today: i64) -> Vec<CalEvent> {
    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;
    let cal =
        |acct: usize, name: &str, color: &str| (POOL[acct], name.to_owned(), color.to_owned());
    let personal = cal(0, "Sam", "#7986cb");
    let birthdays = cal(0, "Birthdays", "#33b679");
    let work = cal(1, "Studio", "#f4511e");
    let ops = cal(2, "On call", "#8e24aa");
    #[rustfmt::skip]
    let rows: Vec<Row> = vec![
        (work.clone(), "Standup", 9 * HOUR + 30 * 60_000, 15 * 60_000, false, "", Some("https://meet.example/abc-defg-hij"), None),
        (work.clone(), "Design review", DAY + 14 * HOUR, HOUR, false, "Room 2", Some("https://meet.example/xyz-uvwx-rst"), Some(Rsvp::Maybe)),
        (personal.clone(), "Dentist", 16 * HOUR, HOUR, false, "12 High St", None, None),
        (birthdays.clone(), "Leo's birthday", 2 * DAY, DAY, true, "", None, None),
        (personal.clone(), "Hike with Ada", 4 * DAY + 8 * HOUR, 5 * HOUR, false, "Ridge trail car park", None, Some(Rsvp::Yes)),
        (work.clone(), "Client call: contract", DAY + 10 * HOUR, 45 * 60_000, false, "", Some("https://meet.example/cli-ent0-cal"), Some(Rsvp::No)),
        (work.clone(), "Planning", 3 * DAY + 11 * HOUR, 90 * 60_000, false, "", None, Some(Rsvp::Yes)),
        (ops.clone(), "On call", 5 * DAY, 2 * DAY, true, "", None, None),
        (personal.clone(), "Sunday lunch", 6 * DAY + 13 * HOUR, 2 * HOUR, false, "Mum's", None, Some(Rsvp::Yes)),
        (work.clone(), "Release party", 7 * DAY + 18 * HOUR, 3 * HOUR, false, "The Lantern", None, None),
        (ops, "Maintenance window", 2 * DAY + 22 * HOUR, 4 * HOUR, false, "", None, None),
    ];
    rows.into_iter()
        .enumerate()
        .map(
            |(i, ((account, name, color), title, at, len, all_day, place, call, rsvp))| {
                let start = today + at;
                CalEvent {
                    account: account.to_owned(),
                    calendar: format!("{account}/{name}"),
                    calendar_name: name,
                    color,
                    id: format!("e{i}"),
                    title: title.into(),
                    start,
                    end: start + len,
                    all_day,
                    location: place.into(),
                    call: call.map(str::to_owned),
                    rsvp,
                    organizer: account.to_owned(),
                }
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(f: &mut Fixture, account: &str, query: &str) -> Vec<String> {
        match f.answer(GoogleOp::Mails {
            account: account.into(),
            query: query.into(),
            page: None,
        }) {
            Ok(GoogleResp::Mails { mails, .. }) => mails.into_iter().map(|m| m.id).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn signing_in_adds_the_next_account_and_mail_is_per_account() {
        let mut f = Fixture::at("out", 1_000_000_000_000, 0);
        assert!(f
            .answer(GoogleOp::Mails {
                account: POOL[0].into(),
                query: String::new(),
                page: None
            })
            .is_err());
        f.answer(GoogleOp::SignIn {
            code: "fixture-code".into(),
            state: "fixture".into(),
        })
        .unwrap();
        let st = f.answer(GoogleOp::SignIn {
            code: "fixture-code".into(),
            state: "fixture".into(),
        });
        assert_eq!(
            st,
            Ok(GoogleResp::Status {
                configured: true,
                accounts: vec![POOL[0].into(), POOL[1].into()]
            })
        );
        assert_eq!(heads(&mut f, POOL[1], "in:inbox").len(), 4);
        assert_eq!(heads(&mut f, POOL[0], "").len(), PAGE);
    }

    #[test]
    fn archive_takes_a_mail_out_of_the_inbox() {
        let mut f = Fixture::at("in", 1_000_000_000_000, 0);
        let before = heads(&mut f, POOL[2], "in:inbox");
        f.answer(GoogleOp::MailAct {
            account: POOL[2].into(),
            id: before[0].clone(),
            act: MailAct::Archive,
        })
        .unwrap();
        assert_eq!(heads(&mut f, POOL[2], "in:inbox").len(), before.len() - 1);
        assert_eq!(heads(&mut f, POOL[2], "ticket"), vec!["m13".to_owned()]);
    }

    #[test]
    fn an_unset_app_answers_only_its_status() {
        let mut f = Fixture::at("unset", 0, 0);
        assert_eq!(
            f.answer(GoogleOp::Status),
            Ok(GoogleResp::Status {
                configured: false,
                accounts: vec![]
            })
        );
        assert!(f.answer(GoogleOp::Events { from: 0, to: 1 }).is_err());
    }
}
