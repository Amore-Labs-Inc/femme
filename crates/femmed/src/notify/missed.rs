//! The questions a used-up day took no push of. When ntfy starts a new day, one push says how many
//! chats still wait, instead of one for each of them.

use super::*;
use femme_proto::state::SessionStatus;
use serde::{Deserialize, Serialize};

/// The file the missed questions are kept in, next to [`LATE_FILE`].
const FILE: &str = "push-missed.json";

/// Its priority: the questions are hours old, and the day may start at night.
const PRIORITY: u8 = 3;

/// How long the push waits.
#[derive(Clone, Copy)]
pub(super) struct Pause {
    /// After ntfy's start of the day, for the two clocks to agree.
    pub(super) start: Duration,
    /// When ntfy does not say when its day starts, or did not take the push.
    pub(super) unknown: Duration,
    /// Between two looks whether the quiet hours are over.
    pub(super) quiet: Duration,
}

pub(super) const PAUSE: Pause = Pause {
    start: Duration::from_secs(20),
    unknown: Duration::from_secs(30 * 60),
    quiet: Duration::from_secs(60),
};

/// A question that got no push.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Question {
    label: String,
    /// How the store had the chat when it asked. `None`: the user had seen it and not answered.
    attention: Attention,
    /// What tells it from the chat's next one.
    #[serde(skip)]
    n: u64,
}

/// The questions that got no push, by chat: each stands until the user looks at the chat or answers,
/// whatever others make it do meanwhile.
#[derive(Default)]
pub(super) struct Missed {
    pub(super) chats: BTreeMap<Sid, Question>,
    count: u64,
    /// A task waits for the day to start.
    awaited: bool,
    /// Kept here, so that a restart loses none.
    pub(super) file: Option<PathBuf>,
}

impl Missed {
    fn save(&self) {
        let Some(file) = &self.file else { return };
        let chats = self.chats.iter().map(|(sid, q)| (sid.to_string(), q));
        keep(file, &chats.collect::<BTreeMap<_, _>>());
    }

    pub(super) fn forget(&mut self, sid: Sid) {
        if self.chats.remove(&sid).is_some() {
            self.save();
        }
    }
}

impl Notifier {
    /// Where the missed questions are kept, given where the late ones are.
    pub(super) fn missed_file(late: &std::path::Path) -> PathBuf {
        late.with_file_name(FILE)
    }

    /// Takes up the questions the last daemon had no push for: those of chats that still wait.
    pub(super) fn load_missed(&self) {
        let file = self.missed.lock().unwrap().file.clone();
        let Some(text) = file.and_then(|f| std::fs::read(f).ok()) else {
            return;
        };
        let kept: BTreeMap<String, Question> = serde_json::from_slice(&text).unwrap_or_default();
        for (sid, q) in kept {
            if let Ok(sid) = sid.parse() {
                self.missed(sid, &q.label, q.attention);
            }
        }
    }

    /// ntfy's day is used up, and the push of the question of chat `sid` was refused.
    pub(super) fn missed(&self, sid: Sid, label: &str, attention: Attention) {
        let mut missed = self.missed.lock().unwrap();
        missed.count += 1;
        let question = Question {
            label: label.to_owned(),
            attention,
            n: missed.count,
        };
        // one push goes to several topics
        missed.chats.insert(sid, question);
        missed.save();
        if !std::mem::replace(&mut missed.awaited, true) {
            let me = self.clone();
            tokio::spawn(async move { me.tell_missed().await });
        }
    }

    fn works(&self, sid: Sid) -> bool {
        let row = self.store.as_ref().map(|s| s.read(|c| get_session(c, sid)));
        matches!(row, Some(Ok(Some(s))) if s.status == SessionStatus::Working)
    }

    /// Whether chat `sid` still waits with `question`: it is open, and nobody saw it since.
    fn waits(&self, sid: Sid, question: &Question) -> bool {
        let Some(store) = &self.store else {
            return true;
        };
        match store.read(|c| get_session(c, sid)) {
            Ok(Some(s)) => {
                let marked = s.attention != Attention::None;
                s.closed.is_none() && (marked || question.attention == Attention::None)
            }
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Waits for ntfy's next day and says how many chats wait, until ntfy took it or none does.
    async fn tell_missed(&self) {
        let (mut refused, mut first) = (true, true);
        loop {
            let again = match refused {
                true => day(&self.client, &self.base, &self.left).await,
                false => None,
            };
            // the last daemon's questions may be read when the new day has begun
            let begun = std::mem::take(&mut first) && again.is_some_and(|d| d.left > 0);
            let until = again.and_then(|d| d.again).map(|at| {
                let secs = at - chrono::Utc::now().timestamp();
                Duration::from_secs(secs.try_into().unwrap_or(0))
            });
            // a start that is over is an old word of ntfy's
            let wait = match until.filter(|d| !d.is_zero()) {
                _ if begun => self.pause.start,
                Some(d) => d + self.pause.start,
                None => self.pause.unknown,
            };
            tokio::time::sleep(wait).await;
            while self.quiet_now(chrono::Local::now().hour() as u8) {
                tokio::time::sleep(self.pause.quiet).await;
            }

            let mut there = self.missed.lock().unwrap().chats.clone();
            // one at work is not marked, seen or not: it is asked again when it is through
            there.retain(|sid, _| !self.works(*sid));
            let mut took = Vec::new();
            for out in self.count(&there) {
                took.push(post(&self.client, &self.base, out.body()).await);
            }
            refused = took.contains(&Outcome::DayOver);
            let told = took.is_empty()
                || took.contains(&Outcome::Taken)
                || took.contains(&Outcome::Refused);
            let mut missed = self.missed.lock().unwrap();
            if told {
                // one that was missed since then is another question
                missed
                    .chats
                    .retain(|sid, q| there.get(sid).is_none_or(|t| t.n != q.n));
                missed.save();
            }
            if missed.chats.is_empty() {
                missed.awaited = false;
                return;
            }
        }
    }

    /// Whether a phone has its quiet hours at `hour`, and there is an hour without any.
    pub(super) fn quiet_now(&self, hour: u8) -> bool {
        self.reload();
        let regs = self.regs.lock().unwrap();
        let ntfy = regs.iter().filter(|r| r.platform == PushPlatform::Ntfy);
        let hours: Vec<(u8, u8)> = ntfy.filter_map(|r| r.rules.quiet).collect();
        let any = |hour| hours.iter().any(|q| quiet(*q, hour));
        any(hour) && !(0..24).all(any)
    }

    /// The one push for each topic, about those of `missed` that still wait and that it wants.
    pub(super) fn count(&self, missed: &BTreeMap<Sid, Question>) -> Vec<Out> {
        self.reload();
        let hour = chrono::Local::now().hour() as u8;
        let waits: Vec<(Sid, &Question)> = missed
            .iter()
            .filter(|(sid, q)| self.waits(**sid, q))
            .map(|(sid, q)| (*sid, q))
            .collect();
        let phones: Vec<Push> = {
            let regs = self.regs.lock().unwrap();
            let ntfy = regs.iter().filter(|r| r.platform == PushPlatform::Ntfy);
            ntfy.cloned().collect()
        };
        let own = self.topic.iter().map(|t| (t.clone(), None));
        let topics = own.chain(phones.into_iter().map(|r| (r.token, Some(r.rules))));
        let out = |(topic, rules): (String, Option<PushRules>)| {
            let wants = |(sid, q): &&(Sid, &Question)| {
                let rules = rules.as_ref();
                // seen and not answered is as much a question of a turn that ended
                let asks = match q.attention {
                    Attention::Blocked => Attention::Blocked,
                    _ => Attention::Done,
                };
                rules.is_none_or(|r| wants_push(r, *sid, asks, true, hour))
            };
            let wait: Vec<&(Sid, &Question)> = waits.iter().filter(wants).collect();
            let title = match wait.len() {
                0 => return None,
                1 => "1 chat waits for you".to_owned(),
                n => format!("{n} chats wait for you"),
            };
            let mut labels: Vec<&str> = wait.iter().map(|(_, q)| q.label.as_str()).collect();
            labels.sort_unstable();
            let click = (rules.is_some() && wait.len() == 1).then(|| session_link(wait[0].0));
            Some(Out {
                topic,
                title,
                message: labels.join(", "),
                priority: PRIORITY,
                click,
            })
        };
        let outs: Vec<Out> = topics.filter_map(out).collect();
        if !outs.is_empty() {
            tracing::info!(kind = "missed", topics = outs.len(), "push");
        }
        outs
    }
}
