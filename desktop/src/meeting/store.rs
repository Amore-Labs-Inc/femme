//! One meeting's folder on this computer, `$XDG_DATA_HOME/femme/meetings/<id>`: the recorded sound
//! (`rec.rs`), `names.jsonl` (`names.rs`), `meeting.json` (what is known of the meeting) and
//! `work.jsonl` (each piece to transcribe, then its text). FEMME can end at any moment and goes on
//! from these files. The sound is never deleted.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::cut::{self, Line, Piece};
use super::{names, rec};
use crate::accounts::clock::civil_from_days;

/// Names come up to this late: nothing younger is cut while recording.
const NAMES_LATE: i64 = 4_000;
/// Sound kept around a piece, so no word is clipped, ms before and after.
const PAD: (i64, i64) = (250, 350);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub id: String,
    pub title: String,
    pub started: i64,
    /// How far the computer's time zone was east of UTC then, seconds.
    pub zone: i64,
    /// When the user stopped it; `None` while it records, or when FEMME ended before that.
    pub ended: Option<i64>,
    /// The user's word on sending this one's sound to be transcribed; `None` until they say.
    pub send: Option<bool>,
    /// The chat that has the report.
    pub sid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Said {
    pub start: i64,
    pub end: i64,
    pub text: String,
}

/// A line of `work.jsonl`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Work {
    /// Both sides are cut up to `upto` (mine, theirs), which gave these pieces.
    Cut {
        upto: (i64, i64),
        pieces: Vec<Piece>,
    },
    /// Piece `n` says this; `more` is speech in it the model passed over, to be asked for again.
    Said {
        n: usize,
        said: Vec<Said>,
        more: Option<Piece>,
    },
    /// Piece `n` cannot be transcribed.
    Failed { n: usize, why: String },
}

/// What is known of the work.
#[derive(Default)]
pub struct State {
    upto: (i64, i64),
    pub pieces: Vec<Piece>,
    said: BTreeMap<usize, Vec<Said>>,
    failed: BTreeSet<usize>,
}

impl State {
    fn take(&mut self, w: Work) {
        match w {
            Work::Cut { upto, pieces } => {
                self.upto = upto;
                self.pieces.extend(pieces);
            }
            Work::Said { n, said, more } => {
                self.said.insert(n, said);
                self.pieces.extend(more);
            }
            Work::Failed { n, .. } => {
                self.failed.insert(n);
            }
        }
    }

    pub fn done(&self) -> usize {
        self.said.len() + self.failed.len()
    }

    /// The next piece without an answer.
    pub fn next(&self) -> Option<(usize, Piece)> {
        let n = (0..self.pieces.len())
            .find(|n| !self.said.contains_key(n) && !self.failed.contains(n))?;
        Some((n, self.pieces[n].clone()))
    }
}

impl Meta {
    /// When it was, on the user's own clock: `2026-12-25 11:03 to 11:45, UTC+03:00`.
    pub fn when(&self) -> String {
        let local = |ms: i64| {
            let secs = ms.div_euclid(1000) + self.zone;
            let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
            let of_day = secs.rem_euclid(86_400);
            (
                format!("{y}-{m:02}-{d:02}"),
                format!("{:02}:{:02}", of_day / 3600, of_day % 3600 / 60),
            )
        };
        let (day, from) = local(self.started);
        let (last, to) = local(self.ended.unwrap_or(self.started));
        let to = if last == day {
            to
        } else {
            format!("{last} {to}")
        };
        let (sign, off) = (if self.zone < 0 { '-' } else { '+' }, self.zone.abs() / 60);
        format!(
            "{day} {from} to {to}, UTC{sign}{:02}:{:02}",
            off / 60,
            off % 60
        )
    }
}

pub fn root() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
    Some(data.join("femme/meetings"))
}

/// Makes the folder, readable by the user only.
pub fn create(root: &Path, meta: &Meta) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = root.join(&meta.id);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    save(&dir, meta)?;
    Ok(dir)
}

pub fn save(dir: &Path, meta: &Meta) -> std::io::Result<()> {
    let tmp = dir.join("meeting.json.part");
    std::fs::write(&tmp, serde_json::to_vec_pretty(meta)?)?;
    std::fs::rename(tmp, dir.join("meeting.json"))
}

pub fn meta(dir: &Path) -> Option<Meta> {
    serde_json::from_slice(&std::fs::read(dir.join("meeting.json")).ok()?).ok()
}

/// The meetings without a chat yet, oldest first; not those the user keeps to this computer.
pub fn unfinished(root: &Path) -> Vec<(PathBuf, Meta)> {
    let mut out: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path(), meta(&e.path())?)))
        .filter(|(_, m)| m.sid.is_none() && m.send != Some(false))
        .collect();
    out.sort_by_key(|(_, m)| m.started);
    out
}

/// When the last sound of a meeting that was cut off was heard.
pub fn last_sound(dir: &Path) -> Option<i64> {
    let ends = |me| rec::parts(dir, me).into_iter().map(|p| p.end).max();
    ends(true).max(ends(false))
}

pub fn load(dir: &Path) -> State {
    let mut st = State::default();
    let text = std::fs::read_to_string(dir.join("work.jsonl")).unwrap_or_default();
    // a line cut short by a crash is not taken: that step is done again
    for w in text.lines().filter_map(|l| serde_json::from_str(l).ok()) {
        st.take(w);
    }
    st
}

fn note(dir: &Path, st: &mut State, w: Work) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("work.jsonl"))?;
    // the newline first: it closes a line a crash left open
    f.write_all(format!("\n{}", serde_json::to_string(&w)?).as_bytes())?;
    st.take(w);
    Ok(())
}

/// Cuts what was recorded since the last time into pieces; `last` once the recording is over.
pub fn cut(dir: &Path, st: &mut State, last: bool) -> std::io::Result<()> {
    let spans = names::read(dir).spans;
    let (mut upto, mut pieces) = (st.upto, Vec::new());
    for me in [true, false] {
        let parts = rec::parts(dir, me);
        let from = if me { &mut upto.0 } else { &mut upto.1 };
        for (i, p) in parts.iter().enumerate() {
            if p.end <= *from {
                continue;
            }
            let at = p.start.max(*from);
            // a part with another after it is over
            let over = last || i + 1 < parts.len();
            let sound = rec::sound(p, at, p.end)?;
            let (found, done) = cut::stretches(&sound, at, rec::now() - NAMES_LATE, over);
            for (start, end) in found {
                if me {
                    pieces.push(Piece {
                        me,
                        start,
                        end,
                        who: None,
                    });
                } else {
                    pieces.extend(cut::turns((start, end), &spans, |a, b| {
                        cut::quietest(&sound, at, a, b)
                    }));
                }
            }
            *from = done;
            if !over {
                break;
            }
        }
    }
    pieces.sort_by_key(|p| p.start);
    if upto == st.upto && pieces.is_empty() {
        return Ok(());
    }
    note(dir, st, Work::Cut { upto, pieces })
}

/// A piece's sound as a WAV file.
pub fn wav(dir: &Path, p: &Piece) -> std::io::Result<Vec<u8>> {
    let mut sound = Vec::new();
    for part in rec::parts(dir, p.me) {
        sound.extend(rec::sound(&part, p.start - PAD.0, p.end + PAD.1)?);
    }
    Ok(rec::wav(&sound))
}

/// What the model is told: that both languages stay, and how the people's names are written.
pub fn hint(dir: &Path) -> String {
    let mut h =
        "Toplantıda Türkçe ve English karışık konuşuyoruz, so keep both languages as spoken."
            .to_owned();
    let names = names::read(dir);
    let people = names.speakers_first();
    if !people.is_empty() {
        // the model reads the last 224 tokens of a hint: in a big call, those who speak
        let some: Vec<&str> = people.into_iter().take(12).collect();
        h.push_str(&format!(" Katılanlar: {}.", some.join(", ")));
    }
    h
}

/// Keeps the daemon's answer for piece `n`.
pub fn answered(
    dir: &Path,
    st: &mut State,
    n: usize,
    body: &str,
    hint: &str,
) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    let p = st.pieces.get(n).cloned().ok_or("no such piece")?;
    let from = p.start - PAD.0;
    let whole = v["text"].as_str().ok_or("an answer without a text")?.trim();
    let segments = v["segments"].as_array().map_or(&[][..], Vec::as_slice);
    let mut said: Vec<Said> = Vec::new();
    for s in segments {
        let at = |k: &str| from + (s[k].as_f64().unwrap_or(0.) * 1000.) as i64;
        let text = s["text"].as_str().unwrap_or("").trim();
        let noise = s["no_speech_prob"].as_f64().unwrap_or(0.) > 0.6
            && s["avg_logprob"].as_f64().unwrap_or(0.) < -0.7;
        if !text.is_empty() && !noise && !cut::is_hint(text, hint) {
            said.push(Said {
                start: at("start"),
                end: at("end"),
                text: text.to_owned(),
            });
        }
    }
    // a model that gives the text only: the piece is one line
    if segments.is_empty() && !whole.is_empty() && !cut::is_hint(whole, hint) {
        said.push(Said {
            start: p.start,
            end: p.end,
            text: whole.to_owned(),
        });
    }
    // the model sometimes stops where the language or the speaker changes: the rest is asked for
    // on its own, when there is speech in it
    let heard = said.last().map_or(p.start, |s| s.end.clamp(p.start, p.end));
    let more = (heard > p.start && p.end - heard > 1_200)
        .then(|| Piece {
            start: heard,
            ..p.clone()
        })
        .filter(|rest| {
            let sound: Vec<i16> = rec::parts(dir, rest.me)
                .iter()
                .flat_map(|x| rec::sound(x, rest.start, rest.end).unwrap_or_default())
                .collect();
            let (found, _) = cut::stretches(&sound, rest.start, i64::MAX, true);
            found.iter().map(|(a, b)| b - a).sum::<i64>() > 800
        });
    note(dir, st, Work::Said { n, said, more }).map_err(|e| e.to_string())
}

pub fn failed(dir: &Path, st: &mut State, n: usize, why: &str) -> std::io::Result<()> {
    note(
        dir,
        st,
        Work::Failed {
            n,
            why: why.to_owned(),
        },
    )
}

/// The finished transcript, the names in it, and what the reader should know went wrong.
pub fn transcript(dir: &Path, st: &State, meta: &Meta) -> (String, Vec<String>, String) {
    let names = names::read(dir);
    let mut lines = Vec::new();
    for (n, said) in &st.said {
        let Some(p) = st.pieces.get(*n) else { continue };
        let who = p.who.as_ref().and_then(|w| names.name(w, p.start, p.end));
        let who = who.map(str::to_owned);
        lines.extend(said.iter().map(|s| Line {
            start: s.start,
            end: s.end,
            me: p.me,
            who: who.clone(),
            text: s.text.clone(),
        }));
    }
    for n in &st.failed {
        if let Some(p) = st.pieces.get(*n) {
            lines.push(Line {
                start: p.start,
                end: p.end,
                me: p.me,
                who: None,
                text: "[speech that could not be transcribed; it is in the audio]".into(),
            });
        }
    }
    let echo = cut::drop_echo(&mut lines);
    lines.sort_by_key(|l| l.start);
    cut::drop_repeats(&mut lines);
    let mut notes = Vec::new();
    if names.spans.is_empty() {
        notes.push(
            "No names came from the call, so everyone but the user is \"unknown\".".to_owned(),
        );
    } else if lines.iter().any(|l| !l.me && l.who.is_none()) {
        notes.push("Some lines have no sure speaker and say \"unknown\".".to_owned());
    }
    if !st.failed.is_empty() {
        notes.push(format!(
            "{} pieces could not be transcribed.",
            st.failed.len()
        ));
    }
    if echo > 0 {
        notes.push(format!(
            "{echo} lines the microphone picked up from the speakers were left out."
        ));
    }
    for (a, b) in holes(dir) {
        notes.push(format!(
            "Nothing was recorded from {} to {} (the computer slept, or FEMME was closed).",
            cut::clock(a - meta.started),
            cut::clock(b - meta.started)
        ));
    }
    let mut text = String::new();
    let mut seen = HashSet::new();
    for l in &lines {
        let who = if l.me {
            "me"
        } else {
            l.who.as_deref().unwrap_or("unknown")
        };
        seen.insert(who.to_owned());
        text.push_str(&format!(
            "[{}] {who}: {}\n",
            cut::clock(l.start - meta.started),
            l.text
        ));
    }
    let mut people = names.people;
    people.extend(seen.into_iter().filter(|w| w != "me" && w != "unknown"));
    people.sort();
    people.dedup();
    (text, people, notes.join("\n"))
}

/// The times nothing was recorded, between the first and the last sound.
fn holes(dir: &Path) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    let mut at = None;
    let mut all = rec::parts(dir, true);
    all.extend(rec::parts(dir, false));
    all.sort_by_key(|p| p.start);
    for p in all {
        match at {
            Some(end) if p.start - end > 3_000 => out.push((end, p.start)),
            _ => {}
        }
        at = at.max(Some(p.end));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::cut::RATE_MS;

    fn tone(ms: i64, speech: &[(i64, i64)]) -> Vec<u8> {
        (0..ms * RATE_MS)
            .flat_map(|i| {
                let t = i / RATE_MS;
                let amp = if speech.iter().any(|&(a, b)| t >= a && t < b) {
                    6000.
                } else {
                    15.
                };
                (((i as f32 * 0.2).sin() * amp) as i16).to_le_bytes()
            })
            .collect()
    }

    fn folder(name: &str) -> (PathBuf, Meta) {
        let root =
            std::env::temp_dir().join(format!("femme-meeting-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        let meta = Meta {
            id: "m1".into(),
            title: "t".into(),
            started: 100_000,
            ..Meta::default()
        };
        (create(&root, &meta).unwrap(), meta)
    }

    fn answer(text: &str, from: f64, to: f64) -> String {
        serde_json::json!({"text": text, "segments": [{"start": from, "end": to, "text": text}]})
            .to_string()
    }

    #[test]
    fn a_meeting_goes_on_from_its_files_after_a_crash() {
        let (dir, meta) = folder("crash");
        std::fs::write(dir.join("voice-100000.pcm"), tone(10_000, &[(1000, 3000)])).unwrap();
        std::fs::write(
            dir.join("sys-100000.pcm"),
            tone(10_000, &[(4000, 6000), (7000, 9000)]),
        )
        .unwrap();
        std::fs::write(
            dir.join("names.jsonl"),
            r#"{"call":"c","people":[{"id":"d","name":"Ayse Demo"}],"spans":[{"csrc":7,"id":"d","start":104100,"end":105900}]}"#,
        )
        .unwrap();
        let mut st = load(&dir);
        cut(&dir, &mut st, true).unwrap();
        assert_eq!(st.pieces.len(), 3);
        answered(&dir, &mut st, 0, &answer(" Merhaba.", 0.25, 2.2), "").unwrap();
        // the crash: half a line at the end of the file
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("work.jsonl"))
            .unwrap();
        f.write_all(b"\n{\"Said\":{\"n\":1,").unwrap();
        let mut st = load(&dir);
        assert_eq!((st.done(), st.next().unwrap().0), (1, 1));
        cut(&dir, &mut st, true).unwrap();
        assert_eq!(st.pieces.len(), 3, "nothing is cut twice");
        answered(&dir, &mut st, 1, &answer("Selam.", 0.2, 2.1), "").unwrap();
        failed(&dir, &mut st, 2, "bad").unwrap();
        let st = load(&dir);
        assert!(st.next().is_none());
        let (text, people, notes) = transcript(&dir, &st, &meta);
        assert_eq!(
            text,
            "[0:00:01] me: Merhaba.\n[0:00:03] Ayse Demo: Selam.\n[0:00:07] unknown: [speech that could not be transcribed; it is in the audio]\n"
        );
        assert_eq!(people, ["Ayse Demo"]);
        assert!(notes.contains("1 pieces could not"));
        std::fs::remove_dir_all(dir.parent().unwrap()).ok();
    }

    #[test]
    fn speech_the_model_passed_over_is_asked_for_again() {
        let (dir, _) = folder("rest");
        std::fs::write(dir.join("sys-100000.pcm"), tone(9000, &[(1000, 8000)])).unwrap();
        let mut st = load(&dir);
        cut(&dir, &mut st, true).unwrap();
        answered(&dir, &mut st, 0, &answer("half", 0.2, 3.25), "").unwrap();
        let (n, rest) = st.next().unwrap();
        assert_eq!((n, rest.start, rest.end), (1, 104_000, 108_000));
        // an answer with nothing in it asks nothing more
        answered(&dir, &mut st, 1, r#"{"text":"","segments":[]}"#, "").unwrap();
        assert!(st.next().is_none());
        std::fs::remove_dir_all(dir.parent().unwrap()).ok();
    }

    #[test]
    fn a_meeting_says_when_it_was_on_the_users_clock() {
        // 08:16 UTC
        let mut m = Meta {
            started: 1_798_186_598_865,
            zone: 3 * 3600,
            ..Meta::default()
        };
        m.ended = Some(m.started + 42 * 60_000);
        assert_eq!(m.when(), "2026-12-25 11:16 to 11:58, UTC+03:00");
        // over midnight, and west of UTC by a half hour more
        m.ended = Some(m.started + 13 * 3_600_000);
        assert_eq!(m.when(), "2026-12-25 11:16 to 2026-12-26 00:16, UTC+03:00");
        m.zone = -(3 * 3600 + 1800);
        assert!(m.when().ends_with("UTC-03:30"));
    }

    #[test]
    fn a_text_without_times_is_the_whole_piece() {
        let (dir, meta) = folder("text");
        std::fs::write(dir.join("me-100000.pcm"), tone(9000, &[(1000, 8000)])).unwrap();
        let mut st = load(&dir);
        cut(&dir, &mut st, true).unwrap();
        answered(
            &dir,
            &mut st,
            0,
            r#"{"text":"Merhaba, let's start.","segments":[]}"#,
            "",
        )
        .unwrap();
        assert!(st.next().is_none(), "nothing is asked for twice");
        let (text, _, _) = transcript(&dir, &st, &meta);
        assert_eq!(text, "[0:00:01] me: Merhaba, let's start.\n");
        std::fs::remove_dir_all(dir.parent().unwrap()).ok();
    }

    #[test]
    fn a_sleep_in_the_middle_is_said() {
        let (dir, meta) = folder("sleep");
        for (track, at) in [
            ("me", 100_000),
            ("sys", 100_000),
            ("me", 160_000),
            ("sys", 160_000),
        ] {
            std::fs::write(
                dir.join(format!("{track}-{at}.pcm")),
                tone(5000, &[(1000, 2000)]),
            )
            .unwrap();
        }
        let mut st = load(&dir);
        cut(&dir, &mut st, true).unwrap();
        assert_eq!(st.pieces.len(), 4);
        let (_, _, notes) = transcript(&dir, &st, &meta);
        assert!(
            notes.contains("Nothing was recorded from 0:00:05 to 0:01:00"),
            "{notes}"
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).ok();
    }
}
