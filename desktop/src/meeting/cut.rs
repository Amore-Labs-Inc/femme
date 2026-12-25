//! From two tracks of sound to the pieces that are transcribed, and from their texts to lines. Pure:
//! no files, no clock. Times are unix ms, sound is 16 kHz mono.
//!
//! The speech model names one language per request, translates or drops the other one when a
//! request holds several speakers, and invents words over silence. So a piece is one stretch of
//! speech of one speaker, never the whole track (measured: `docs/meetings.md`).

/// Samples per ms.
pub const RATE_MS: i64 = 16;
/// Length of one loudness frame, ms.
const FRAME: i64 = 20;
/// Silence that ends a stretch of speech.
const GAP: i64 = 700;
/// A stretch longer than this is cut at its quietest moment: the model hears 30 s at a time.
const LONG: i64 = 25_000;
/// A long stretch is not cut before this.
const LONG_FROM: i64 = 12_000;
/// Speech shorter than this is a click.
const SHORT: i64 = 160;
/// Two turns of one person closer than this are one.
const SAME_TURN: i64 = 1_000;
/// Sound that nobody's turn covers is a piece of its own ("unknown") from this length.
const UNCLAIMED: i64 = 500;

/// Someone speaks from `start` to `end`. `who` is the names source's own key for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub who: String,
    pub start: i64,
    pub end: i64,
}

/// Something to transcribe: `who` is `None` when it is not known who speaks.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Piece {
    /// The microphone (the user) rather than the computer's sound (everyone else).
    pub me: bool,
    pub start: i64,
    pub end: i64,
    pub who: Option<String>,
}

fn loudness(frame: &[i16]) -> f32 {
    let sum: f32 = frame.iter().map(|&s| (f32::from(s) / 32768.).powi(2)).sum();
    10. * (sum / frame.len().max(1) as f32 + 1e-12).log10()
}

/// The stretches of speech in `sound`, which starts at `at`, and the time up to which it is dealt
/// with: the next call starts there. A stretch still going on at the end is left for later unless
/// `last`; `before` is the time nothing may be decided past (names arrive a little late).
pub fn stretches(sound: &[i16], at: i64, before: i64, last: bool) -> (Vec<(i64, i64)>, i64) {
    let frames: Vec<f32> = sound
        .chunks((FRAME * RATE_MS) as usize)
        .map(loudness)
        .collect();
    let mut sorted = frames.clone();
    sorted.sort_by(f32::total_cmp);
    // speech is above the room's own noise, wherever that is; a laptop's microphone can put soft
    // speech only a little above it, and a stretch too many costs less than a word lost
    let floor = sorted.get(sorted.len() / 10).copied().unwrap_or(-90.);
    let limit = (floor + 6.).clamp(-58., -32.);
    let time = |i: usize| at + i as i64 * FRAME;
    let end = at + sound.len() as i64 / RATE_MS;

    let mut out: Vec<(i64, i64)> = Vec::new();
    let mut done = at;
    let mut open: Option<(usize, usize)> = None;
    let mut keep = |a: usize, b: usize| {
        let loud = frames[a..=b].iter().filter(|&&f| f > limit).count() as i64;
        if loud * FRAME >= SHORT {
            out.push((time(a), time(b + 1).min(end)));
        }
    };
    for (i, &f) in frames.iter().enumerate() {
        if time(i + 1) > before && !last {
            break;
        }
        if f > limit {
            open = Some(open.map_or((i, i), |(a, _)| (a, i)));
        }
        let Some((a, b)) = open else {
            // a little silence is kept: the next word may have started in it
            done = done.max(time(i) - 300);
            continue;
        };
        if time(i) - time(b) >= GAP {
            keep(a, b);
            done = time(b + 1);
            open = None;
        } else if time(i) - time(a) >= LONG {
            let from = a + (LONG_FROM / FRAME) as usize;
            let cut = (from..=i)
                .min_by(|&x, &y| frames[x].total_cmp(&frames[y]))
                .unwrap_or(i);
            keep(a, cut);
            done = time(cut + 1);
            open = Some((cut + 1, i.max(cut + 1)));
        }
    }
    if last {
        if let Some((a, b)) = open {
            keep(a, b.min(frames.len() - 1));
        }
        done = end;
    }
    (out, done)
}

/// The middle of the quietest moment of `sound` (which starts at `at`) between `from` and `to`.
pub fn quietest(sound: &[i16], at: i64, from: i64, to: i64) -> i64 {
    let index = |t: i64| (((t - at) * RATE_MS).max(0) as usize).min(sound.len());
    sound[index(from)..index(to).max(index(from))]
        .chunks((FRAME * RATE_MS) as usize)
        .map(loudness)
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(from, |(i, _)| (from + i as i64 * FRAME + FRAME / 2).min(to))
}

/// Splits one stretch of the computer's sound at the changes of speaker. `quiet` gives the quietest
/// moment between two times.
pub fn turns(
    (start, end): (i64, i64),
    spans: &[Span],
    quiet: impl Fn(i64, i64) -> i64,
) -> Vec<Piece> {
    let mut turns: Vec<Span> = Vec::new();
    let mut inside: Vec<&Span> = spans
        .iter()
        .filter(|s| s.start < end && s.end > start && s.end > s.start)
        .collect();
    inside.sort_by_key(|s| s.start);
    for s in inside {
        let (a, b) = (s.start.max(start), s.end.min(end));
        match turns.iter_mut().rev().find(|t| t.who == s.who) {
            Some(t) if a - t.end < SAME_TURN => t.end = t.end.max(b),
            _ => turns.push(Span {
                who: s.who.clone(),
                start: a,
                end: b,
            }),
        }
    }
    // a name is noticed up to a second after the voice starts, and let go a little before it ends
    if let Some(first) = turns.first_mut() {
        if first.start - start <= SAME_TURN {
            first.start = start;
        }
    }
    if let Some(t) = turns.iter_mut().max_by_key(|t| t.end) {
        if end - t.end <= SAME_TURN {
            t.end = end;
        }
    }
    // the same between two speakers: the end of a word alone would be heard as another word. A voice
    // without a name has a turn of its own, so this never gives it a neighbour's name
    let mut last = 0;
    for i in 1..turns.len() {
        let (a, b) = (turns[last].end, turns[i].start);
        if a < b && b - a <= SAME_TURN {
            let q = quiet(a, b);
            (turns[last].end, turns[i].start) = (q, q);
        }
        if turns[i].end > turns[last].end {
            last = i;
        }
    }
    let mut out: Vec<Piece> = Vec::new();
    let mut covered = start;
    let nobody = |a: i64, b: i64| Piece {
        me: false,
        start: a,
        end: b,
        who: None,
    };
    for t in &turns {
        if t.start - covered >= UNCLAIMED {
            out.push(nobody(covered, t.start));
        }
        covered = covered.max(t.end);
        // someone else speaks through most of it: whose words come out is a guess
        let shared: i64 = turns
            .iter()
            .filter(|o| o.who != t.who)
            .map(|o| (o.end.min(t.end) - o.start.max(t.start)).max(0))
            .sum();
        let sure = shared * 10 <= (t.end - t.start) * 6;
        out.push(Piece {
            me: false,
            start: t.start,
            end: t.end,
            who: sure.then(|| t.who.clone()),
        });
    }
    if end - covered >= UNCLAIMED || out.is_empty() {
        out.push(nobody(covered, end));
    }
    out
}

/// One transcribed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub start: i64,
    pub end: i64,
    pub me: bool,
    pub who: Option<String>,
    pub text: String,
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether the model only repeated the hint it was given, as it does over noise.
pub fn is_hint(text: &str, hint: &str) -> bool {
    let (t, h) = (words(text), words(hint));
    t.len() >= 4 && h.windows(t.len()).any(|w| w == t)
}

/// Takes out what the microphone heard from the speakers: a line of mine that says what someone
/// else said at that moment. The echo canceller does this already; this is for when it could not
/// run. Returns how many went.
pub fn drop_echo(lines: &mut Vec<Line>) -> usize {
    let others: Vec<(i64, i64, Vec<String>)> = lines
        .iter()
        .filter(|l| !l.me)
        .map(|l| (l.start, l.end, words(&l.text)))
        .collect();
    let before = lines.len();
    lines.retain(|l| {
        let mine = words(&l.text);
        if !l.me || mine.len() < 3 {
            return true;
        }
        let heard: Vec<&String> = others
            .iter()
            .filter(|(a, b, _)| *a < l.end + 1_000 && *b > l.start - 1_000)
            .flat_map(|(_, _, w)| w)
            .collect();
        let same = mine.iter().filter(|w| heard.contains(w)).count();
        same * 10 < mine.len() * 8
    });
    before - lines.len()
}

/// Takes out the end of a sentence heard twice: pieces overlap a little so that no word is clipped,
/// and a piece that holds only that overlap says the last words again. `lines` are in order.
pub fn drop_repeats(lines: &mut Vec<Line>) {
    let mut last: [Option<(i64, Vec<String>)>; 2] = [None, None];
    lines.retain(|l| {
        let (said, side) = (words(&l.text), &mut last[usize::from(l.me)]);
        let again = side.as_ref().is_some_and(|(end, before)| {
            !said.is_empty() && said.len() <= 4 && l.start - end < 500 && before.ends_with(&said)
        });
        if !again {
            *side = Some((l.end, said));
        }
        !again
    });
}

/// `h:mm:ss` into the meeting.
pub fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sound with speech (a loud tone) in the given stretches, over a quiet noise.
    fn sound(ms: i64, speech: &[(i64, i64)]) -> Vec<i16> {
        (0..ms * RATE_MS)
            .map(|i| {
                let t = i / RATE_MS;
                let loud = speech.iter().any(|&(a, b)| t >= a && t < b);
                let amp = if loud { 6000. } else { 20. };
                ((i as f32 * 0.2).sin() * amp) as i16
            })
            .collect()
    }

    fn span(who: &str, start: i64, end: i64) -> Span {
        Span {
            who: who.into(),
            start,
            end,
        }
    }

    fn piece(start: i64, end: i64, who: Option<&str>) -> Piece {
        Piece {
            me: false,
            start,
            end,
            who: who.map(str::to_owned),
        }
    }

    #[test]
    fn speech_is_cut_at_pauses_and_silence_is_nobodys() {
        let s = sound(10_000, &[(1000, 2000), (2400, 3000), (6000, 7000)]);
        let (got, done) = stretches(&s, 50_000, i64::MAX, true);
        assert_eq!(got, [(51_000, 53_000), (56_000, 57_000)]);
        assert_eq!(done, 60_000);
        assert_eq!(stretches(&sound(5000, &[]), 0, i64::MAX, true).0, []);
    }

    #[test]
    fn going_on_from_where_it_stopped_finds_the_same_speech() {
        let s = sound(20_000, &[(1000, 2000), (4000, 9000), (12_000, 13_000)]);
        let (mut got, mut at) = (Vec::new(), 0);
        for upto in (1500..=20_000).step_by(1500) {
            let part = &s[(at * RATE_MS) as usize..(upto * RATE_MS) as usize];
            let (more, done) = stretches(part, at, upto - 500, false);
            assert!(done >= at && done <= upto);
            got.extend(more);
            at = done;
        }
        assert_eq!(got, [(1000, 2000), (4000, 9000), (12_000, 13_000)]);
    }

    #[test]
    fn a_long_speech_loses_nothing_where_it_is_cut() {
        let s = sound(70_000, &[(1000, 69_000)]);
        let (got, _) = stretches(&s, 0, i64::MAX, true);
        assert!(got.len() >= 3);
        assert!(got.iter().all(|(a, b)| b - a <= LONG + FRAME));
        assert!(got.windows(2).all(|w| w[0].1 == w[1].0), "{got:?}");
        assert_eq!((got[0].0, got.last().unwrap().1), (1000, 69_000));
    }

    fn never(a: i64, b: i64) -> i64 {
        panic!("no gap to split, yet asked for {a} to {b}")
    }

    #[test]
    fn a_word_s_end_stays_with_its_speaker_though_the_name_let_go_early() {
        // a speaks until 1400, but is named until 1000; b is named from 1700
        let mut sound = vec![3000i16; 3000 * RATE_MS as usize];
        sound[1400 * RATE_MS as usize..1600 * RATE_MS as usize].fill(0);
        let spans = [span("a", 0, 1000), span("b", 1700, 3000)];
        let got = turns((0, 3000), &spans, |a, b| quietest(&sound, 0, a, b));
        assert_eq!(got.len(), 2, "{got:?}");
        assert!((1400..=1600).contains(&got[0].end), "{got:?}");
        assert_eq!(got[0].end, got[1].start);
        // a longer time that nobody claims stays unknown
        let spans = [span("a", 0, 500), span("b", 2000, 3000)];
        assert_eq!(turns((0, 3000), &spans, never)[1], piece(500, 2000, None));
    }

    #[test]
    fn a_stretch_is_split_at_speaker_changes_and_an_overlap_keeps_both() {
        let spans = [
            span("a", 1300, 4000),
            span("b", 3500, 6000),
            span("a", 9000, 9500),
        ];
        assert_eq!(
            turns((1000, 6200), &spans, never),
            [piece(1000, 4000, Some("a")), piece(3500, 6200, Some("b"))]
        );
    }

    #[test]
    fn what_no_name_covers_is_unknown_never_a_guess() {
        assert_eq!(turns((0, 3000), &[], never), [piece(0, 3000, None)]);
        assert_eq!(
            turns((0, 9000), &[span("a", 3000, 5000)], never),
            [
                piece(0, 3000, None),
                piece(3000, 5000, Some("a")),
                piece(5000, 9000, None)
            ]
        );
        // "yes" inside someone else's sentence: the words heard there may be either's
        let got = turns(
            (0, 9000),
            &[span("a", 0, 9000), span("b", 4000, 4400)],
            never,
        );
        assert_eq!(got, [piece(0, 9000, Some("a")), piece(4000, 4400, None)]);
    }

    #[test]
    fn the_speakers_heard_by_the_microphone_are_not_me() {
        let line = |me, start, text: &str| Line {
            start,
            end: start + 2000,
            me,
            who: None,
            text: text.into(),
        };
        let mut l = vec![
            line(false, 0, "The payment page still fails on mobile."),
            line(true, 100, "the payment page still fails on mobile"),
            line(true, 1500, "Which payment page do you mean?"),
            line(true, 60_000, "The payment page still fails on mobile."),
        ];
        assert_eq!(drop_echo(&mut l), 1);
        assert_eq!(l.len(), 3);
    }

    #[test]
    fn the_end_of_a_sentence_heard_twice_is_said_once() {
        let line = |me, start, end, text: &str| Line {
            start,
            end,
            me,
            who: None,
            text: text.into(),
        };
        let mut l = vec![
            line(false, 0, 4000, "Roadmap'te görünmüyor."),
            line(false, 3900, 4600, "Görünmüyor."),
            line(true, 4000, 4500, "Görünmüyor."),
            line(false, 9000, 9500, "Görünmüyor."),
        ];
        drop_repeats(&mut l);
        assert_eq!(
            l.iter().map(|l| l.start).collect::<Vec<_>>(),
            [0, 4000, 9000]
        );
    }

    #[test]
    fn a_repeated_hint_is_not_speech() {
        let hint =
            "Toplantıda Türkçe ve English karışık konuşuyoruz, so keep both languages as spoken.";
        assert!(is_hint("Keep both languages as spoken.", hint));
        assert!(!is_hint("Evet, Türkçe konuşuyoruz.", hint));
        assert_eq!(clock(3_725_900), "1:02:05");
    }
}
