//! The questions a used-up day took no push of. When ntfy starts a new day, one push says how many
//! chats still wait, instead of one for each of them.

use super::*;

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

/// Each chat whose question got no push, with its label.
#[derive(Default)]
pub(super) struct Missed {
    chats: BTreeMap<Sid, (String, Standing)>,
    /// A task waits for the day to start.
    awaited: bool,
    /// Kept here, so that a restart loses none.
    pub(super) file: Option<PathBuf>,
}

impl Missed {
    fn save(&self) {
        let Some(file) = &self.file else { return };
        let all = self.chats.iter().map(|(sid, (label, _))| (*sid, label));
        keep(file, all);
    }

    pub(super) fn forget(&mut self, sid: Sid) {
        if self.chats.remove(&sid).is_some() {
            self.save();
        }
    }

    /// Chat `sid` asks again without a push: it still waits, now with `question`.
    pub(super) fn renew(&mut self, sid: Sid, question: Standing) {
        if let Some((_, old)) = self.chats.get_mut(&sid) {
            *old = question;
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
        let kept: BTreeMap<String, String> = serde_json::from_slice(&text).unwrap_or_default();
        for (sid, label) in kept {
            let Ok(sid) = sid.parse() else { continue };
            let row = self.store.as_ref().map(|s| s.read(|c| get_session(c, sid)));
            let marked = match row {
                None => Attention::Done,
                Some(Ok(Some(s))) if s.closed.is_none() => s.attention,
                Some(_) => continue,
            };
            if marked != Attention::None {
                self.missed(&label, self.standing(sid, marked));
            }
        }
        self.missed.lock().unwrap().save();
    }

    /// ntfy's day is used up, and the push of `question` was refused.
    pub(super) fn missed(&self, label: &str, question: Standing) {
        let mut missed = self.missed.lock().unwrap();
        // one push goes to several topics
        missed
            .chats
            .insert(question.sid, (label.to_owned(), question));
        missed.save();
        if !std::mem::replace(&mut missed.awaited, true) {
            let me = self.clone();
            tokio::spawn(async move { me.tell_missed().await });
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

            let there: Vec<(String, Standing)> = {
                let missed = self.missed.lock().unwrap();
                missed.chats.values().cloned().collect()
            };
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
                let old = |q: &Standing| there.iter().any(|(_, t)| t.is(q));
                missed.chats.retain(|_, (_, q)| !old(q));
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
    fn count(&self, missed: &[(String, Standing)]) -> Vec<Out> {
        self.reload();
        let phones: Vec<String> = {
            let regs = self.regs.lock().unwrap();
            let ntfy = regs.iter().filter(|r| r.platform == PushPlatform::Ntfy);
            ntfy.map(|r| r.token.clone()).collect()
        };
        let own = self.topic.iter().map(|t| (t.clone(), false));
        let topics = own.chain(phones.into_iter().map(|t| (t, true)));
        let out = |(topic, phone): (String, bool)| {
            let wants = |(_, q): &&(String, Standing)| q.holds(phone.then_some(topic.as_str()));
            let wait: Vec<&(String, Standing)> = missed.iter().filter(wants).collect();
            let title = match wait.len() {
                0 => return None,
                1 => "1 chat waits for you".to_owned(),
                n => format!("{n} chats wait for you"),
            };
            let labels: Vec<&str> = wait.iter().map(|(label, _)| label.as_str()).collect();
            let click = (phone && wait.len() == 1).then(|| session_link(wait[0].1.sid));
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
