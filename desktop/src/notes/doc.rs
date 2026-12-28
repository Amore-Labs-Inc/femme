//! A note while it is written in: the text, the selection, what each key does to them, and undo. Pure.
//!
//! A list's mark counts as one thing with its line: the caret is never inside it, Enter goes on with the
//! list (or ends it, on an empty line), and Backspace at the start of the words takes the mark away.

use std::ops::Range;
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation as _;

use super::change::{self, Change};
use super::text::{self, Kind, Line};

/// Typing within this long of the last letter is undone with it.
const ONE_GO: Duration = Duration::from_millis(1200);
/// The longest a text from elsewhere is compared with the one here.
const TAKE: Duration = Duration::from_millis(100);
/// The most text the undo steps hold together.
const KEPT: usize = 8 << 20;

/// Which way a caret goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Top,
    Bottom,
}

/// What a line is made with the buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Check,
    Bullet,
    Number,
    /// Plain, `# `, `## `, plain again.
    Heading,
}

#[derive(Clone, Debug)]
struct Kept {
    text: String,
    sel: Range<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Doc {
    text: String,
    lines: Vec<Line>,
    sel: Range<usize>,
    /// The caret is at the selection's start.
    reversed: bool,
    /// Grows with every change of the text.
    version: u64,
    undo: Vec<Kept>,
    redo: Vec<Kept>,
    /// When a letter was last typed, and where the caret was then.
    typed: Option<(Instant, usize)>,
    /// The text that one edit put something else (or nothing) in place of, all of it.
    over: Option<String>,
}

impl Doc {
    pub fn new(text: &str) -> Self {
        let text = tidy(text);
        let mut doc = Doc {
            lines: text::lines(&text),
            text,
            ..Doc::default()
        };
        doc.go(doc.text.len(), false);
        doc
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn selection(&self) -> Range<usize> {
        self.sel.clone()
    }

    pub fn reversed(&self) -> bool {
        self.reversed
    }

    pub fn caret(&self) -> usize {
        if self.reversed {
            self.sel.start
        } else {
            self.sel.end
        }
    }

    pub fn selected(&self) -> &str {
        &self.text[self.sel.clone()]
    }

    /// The line the caret is in.
    pub fn line(&self) -> &Line {
        &self.lines[text::line_at(&self.lines, self.caret())]
    }

    /// `at` where a caret may be: on a letter's edge and not in a mark.
    fn snap(&self, at: usize) -> usize {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        at.max(self.lines[text::line_at(&self.lines, at)].words)
    }

    /// Puts the caret at `at`; `hold` keeps the selection's other end.
    pub fn go(&mut self, at: usize, hold: bool) {
        let at = self.snap(at);
        let other = match (hold, self.reversed) {
            (false, _) => at,
            (true, true) => self.sel.end,
            (true, false) => self.sel.start,
        };
        self.reversed = at < other;
        self.sel = at.min(other)..at.max(other);
    }

    pub fn select(&mut self, range: Range<usize>) {
        let end = self.snap(range.end);
        let mut start = range.start.min(end);
        while !self.text.is_char_boundary(start) {
            start -= 1;
        }
        self.sel = start..end;
        self.reversed = false;
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    /// The word around `at`.
    pub fn select_word(&mut self, at: usize) {
        let at = self.snap(at);
        let l = &self.lines[text::line_at(&self.lines, at)];
        let words = l.words..l.range.end;
        let word = self.text[words.clone()]
            .split_word_bound_indices()
            .map(|(i, w)| words.start + i..words.start + i + w.len())
            .find(|w| w.contains(&at) || w.end == words.end && at == w.end);
        self.select(word.unwrap_or(at..at));
    }

    pub fn select_line(&mut self, at: usize) {
        let l = &self.lines[text::line_at(&self.lines, self.snap(at))];
        self.select(l.words..l.range.end);
    }

    /// Where a step from `at` ends.
    fn step(&self, at: usize, step: Step) -> usize {
        let i = text::line_at(&self.lines, at);
        let l = &self.lines[i];
        let before = || match i {
            0 => l.words,
            _ => self.lines[i - 1].range.end,
        };
        let after = || self.lines.get(i + 1).map_or(l.range.end, |n| n.words);
        let left = &self.text[l.words..at.max(l.words)];
        let right = &self.text[at..l.range.end];
        match step {
            Step::Left if left.is_empty() => before(),
            Step::Left => at - left.graphemes(true).next_back().map_or(0, str::len),
            Step::Right if right.is_empty() => after(),
            Step::Right => at + right.graphemes(true).next().map_or(0, str::len),
            Step::WordLeft if left.is_empty() => before(),
            Step::WordLeft => left
                .unicode_word_indices()
                .next_back()
                .map_or(l.words, |(w, _)| l.words + w),
            Step::WordRight if right.is_empty() => after(),
            Step::WordRight => right
                .unicode_word_indices()
                .next()
                .map_or(l.range.end, |(w, word)| at + w + word.len()),
            Step::Home => l.words,
            Step::End => l.range.end,
            Step::Top => 0,
            Step::Bottom => self.text.len(),
        }
    }

    pub fn walk(&mut self, step: Step, hold: bool) {
        // An arrow without shift leaves a selection at its edge.
        let to = match step {
            Step::Left if !hold && !self.sel.is_empty() => self.sel.start,
            Step::Right if !hold && !self.sel.is_empty() => self.sel.end,
            _ => self.step(self.caret(), step),
        };
        self.typed = None;
        self.go(to, hold);
    }

    /// Keeps the text as it is for undo.
    fn keep(&mut self) {
        self.redo.clear();
        self.undo.push(Kept {
            text: self.text.clone(),
            sel: self.sel.clone(),
        });
        let mut held: usize = self.undo.iter().map(|k| k.text.len()).sum();
        while held > KEPT && self.undo.len() > 1 {
            held -= self.undo.remove(0).text.len();
        }
    }

    /// What was typed over whole since this was last asked, the first of it.
    pub fn typed_over(&mut self) -> Option<String> {
        self.over.take()
    }

    fn put(&mut self, range: Range<usize>, new: &str) {
        let rest = [&self.text[..range.start], &self.text[range.end..]];
        let all = rest.iter().all(|t| t.trim().is_empty()) && !self.text.trim().is_empty();
        if all && self.over.is_none() {
            self.over = Some(self.text.clone());
        }
        self.text.replace_range(range, new);
        self.changed();
    }

    fn changed(&mut self) {
        self.lines = text::lines(&self.text);
        self.version += 1;
    }

    fn set(&mut self, text: String, sel: Range<usize>) {
        self.text = text;
        self.changed();
        self.select(sel);
    }

    /// Puts `new` in place of `range`, the caret after it. One undo step.
    pub fn replace(&mut self, range: Range<usize>, new: &str) {
        self.keep();
        self.typed = None;
        self.put(range.clone(), new);
        self.go(range.start + new.len(), false);
    }

    /// `new` typed over the selection, or over `range` (what an input method was composing).
    pub fn type_text(&mut self, range: Option<Range<usize>>, new: &str, now: Instant) {
        let range = range.unwrap_or(self.sel.clone());
        let going_on = range.is_empty()
            && self
                .typed
                .is_some_and(|(at, was)| was == range.start && now.duration_since(at) < ONE_GO);
        if !going_on {
            self.keep();
        }
        self.write(range, new, now);
    }

    /// `new` in place of `range`, what an input method has been composing: with it one step, so that the
    /// way back does not lead over a bare accent.
    pub fn compose(&mut self, range: Range<usize>, new: &str, now: Instant) {
        self.write(range, new, now);
        // Given up again: nothing was done.
        if self.undo.last().is_some_and(|k| k.text == self.text) {
            self.undo.pop();
            self.typed = None;
        }
    }

    fn write(&mut self, range: Range<usize>, new: &str, now: Instant) {
        let new = tidy(new);
        self.redo.clear();
        self.put(range.clone(), &new);
        let mut at = range.start + new.len();
        if new == " " {
            at = self.marked(at);
        }
        self.go(at, false);
        self.typed = Some((now, self.caret()));
    }

    /// A mark typed up to `at` at the start of a line's words: `[] ` makes a tick of any line, and the mark
    /// a list line has already is not there twice (the line before may have brought it). Where the caret
    /// is then.
    fn marked(&mut self, at: usize) -> usize {
        let l = self.lines[text::line_at(&self.lines, at)].clone();
        let start = l.range.start;
        // `[ ] ` after a dot is a tick by itself: its words start where the caret is
        let typed = &self.text[l.words.min(at)..at];
        if matches!(typed, "[] " | "[ ] ") {
            let mark = format!("{}- [ ] ", "  ".repeat(l.depth));
            self.put(start..at, &mark);
            return start + mark.len();
        }
        if l.kind.is_list() && matches!(typed, "- " | "* ") {
            self.put(l.words..at, "");
            return l.words;
        }
        at
    }

    /// Text from the clipboard. An address over words makes them a link.
    pub fn paste(&mut self, new: &str) {
        let new = tidy(new);
        let words = self.selected();
        let over = !words.is_empty() && !words.contains(['\n', '[', ']']);
        if over && text::opens(new.trim()) && !text::opens(words) {
            let link = format!("[{words}]({})", new.trim());
            return self.replace(self.sel.clone(), &link);
        }
        // Whole list lines pasted into an empty list line replace its mark.
        let l = self.line().clone();
        let own_mark = text::lines(&new)[0].kind.is_list();
        let range = if self.sel.is_empty() && l.words == l.range.end && own_mark {
            l.range
        } else {
            self.sel.clone()
        };
        self.replace(range, &new);
    }

    pub fn enter(&mut self) {
        if !self.sel.is_empty() {
            return self.replace(self.sel.clone(), "\n");
        }
        let l = self.line().clone();
        if !l.kind.is_list() {
            return self.replace(self.sel.clone(), "\n");
        }
        if l.words == l.range.end {
            // An empty line of a list: one step out, then out of the list.
            return self.unlist();
        }
        if l.kind == Kind::Check(true) && self.caret() == l.words {
            // Before the words of a done one: an open line above, and it stays done.
            let new = format!("{}- [ ] \n", "  ".repeat(l.depth));
            let at = self.caret() + new.len();
            self.replace(l.range.start..l.range.start, &new);
            return self.go(at, false);
        }
        let next = match l.kind {
            Kind::Check(_) => "- [ ] ".to_owned(),
            Kind::Number(n) => format!("{}. ", n + 1),
            _ => "- ".to_owned(),
        };
        let new = format!("\n{}{next}", "  ".repeat(l.depth));
        self.replace(self.sel.clone(), &new);
        self.renumber(self.caret());
    }

    /// The numbers after the line of `at` go on from its own, as long as the list does.
    fn renumber(&mut self, at: usize) {
        let i = text::line_at(&self.lines, at);
        let Kind::Number(mut n) = self.lines[i].kind else {
            return;
        };
        let depth = self.lines[i].depth;
        let (caret, mut i) = (self.caret(), i + 1);
        while let Some(l) = self.lines.get(i) {
            match l.kind {
                k if k.is_list() && l.depth > depth => {}
                Kind::Number(was) if l.depth == depth => {
                    n += 1;
                    if was != n {
                        let digits = l.words - 2 - was.to_string().len();
                        // `007.` is somebody's own way of counting
                        if self.text[digits..l.words] != format!("{was}. ") {
                            break;
                        }
                        self.put(digits..l.words - 2, &n.to_string());
                    }
                }
                _ => break,
            }
            i += 1;
        }
        self.go(caret, false);
    }

    /// The caret's line one step out, or no list line any more.
    fn unlist(&mut self) {
        let l = self.line().clone();
        let at = self.caret();
        if l.depth > 0 {
            return self.shift(false);
        }
        self.keep();
        self.typed = None;
        self.put(l.range.start..l.words, "");
        self.go(at - (l.words - l.range.start), false);
    }

    /// Backspace (`Left`, `WordLeft`, `Home`) and Delete (`Right`, `WordRight`, `End`).
    pub fn erase(&mut self, step: Step, now: Instant) {
        if !self.sel.is_empty() {
            return self.replace(self.sel.clone(), "");
        }
        let at = self.caret();
        let l = self.line().clone();
        let back = matches!(step, Step::Left | Step::WordLeft | Step::Home);
        let marked = l.kind != Kind::Title && l.words > l.range.start;
        if back && at == l.words && marked {
            return self.unlist();
        }
        let to = self.step(at, step);
        let range = at.min(to)..at.max(to);
        if range.is_empty() {
            return;
        }
        // Letters taken one after the other come back together.
        let going_on = step == Step::Left
            && self
                .typed
                .is_some_and(|(then, was)| was == at && now.duration_since(then) < ONE_GO);
        if !going_on {
            self.keep();
        }
        self.redo.clear();
        self.put(range.clone(), "");
        self.go(range.start, false);
        self.typed = Some((now, self.caret()));
    }

    /// The indexes of the lines the selection touches.
    fn touched(&self) -> Range<usize> {
        let first = text::line_at(&self.lines, self.sel.start);
        first..text::line_at(&self.lines, self.sel.end) + 1
    }

    /// Changes the touched lines with `f` (a line and its text as they are, to the text it shall have),
    /// the selection staying on the same words.
    fn each(&mut self, f: impl Fn(usize, &Line, &str) -> Option<String>) {
        let touched = self.touched();
        let first = touched.start;
        let mut sel = self.sel.clone();
        let mut out = String::with_capacity(self.text.len() + 16);
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let was = &self.text[l.range.clone()];
            let now = touched.contains(&i).then(|| f(i - first, l, was)).flatten();
            let now = now.as_deref().unwrap_or(was);
            // Only a line's start changes, so its end is the fixed point.
            let moved = |at: usize| (out.len() + now.len()).saturating_sub(l.range.end - at);
            for (end, was) in [
                (&mut sel.start, self.sel.start),
                (&mut sel.end, self.sel.end),
            ] {
                if l.range.start <= was && was <= l.range.end {
                    *end = moved(was).max(out.len());
                }
            }
            out.push_str(now);
        }
        if out == self.text {
            return;
        }
        self.keep();
        self.typed = None;
        let one = self.sel.is_empty();
        self.set(out, if one { sel.end..sel.end } else { sel });
    }

    /// Tab and shift+tab: list lines go a step in or out.
    pub fn shift(&mut self, inward: bool) {
        self.each(|_, l, was| {
            if !l.kind.is_list() {
                return None;
            }
            if inward {
                return Some(format!("  {was}"));
            }
            let out = was
                .strip_prefix("  ")
                .or(was.strip_prefix('\t'))
                .or(was.strip_prefix(' '));
            out.map(str::to_owned)
        });
    }

    /// Makes the touched lines what `turn` says, or plain when they all are that already.
    pub fn turn(&mut self, turn: Turn) {
        let is = |k: Kind| match turn {
            Turn::Check => matches!(k, Kind::Check(_)),
            Turn::Bullet => k == Kind::Bullet,
            Turn::Number => matches!(k, Kind::Number(_)),
            Turn::Heading => false,
        };
        let touched = self.touched();
        let several = touched.len() > 1;
        let empty = |l: &Line| l.words == l.range.end;
        let mut meant = self.lines[touched]
            .iter()
            .filter(|l| !(several && empty(l)))
            .peekable();
        let off = meant.peek().is_some() && meant.all(|l| is(l.kind));
        self.each(|i, l, was| {
            let blank = was.trim().is_empty();
            if several && blank {
                return None;
            }
            let words = &was[l.words - l.range.start..];
            let lead = "  ".repeat(l.depth);
            Some(match turn {
                Turn::Heading => match l.kind {
                    Kind::Title | Kind::Heading(3..) => words.to_owned(),
                    Kind::Heading(1) => format!("## {words}"),
                    Kind::Heading(_) => words.to_owned(),
                    _ => format!("# {words}"),
                },
                _ if off => words.to_owned(),
                Turn::Check => format!("{lead}- [ ] {words}"),
                Turn::Bullet => format!("{lead}- {words}"),
                Turn::Number => format!("{lead}{}. {words}", i + 1),
            })
        });
    }

    /// Changes the tick of line `i`; the caret stays where it is.
    pub fn tick(&mut self, i: usize) -> bool {
        let Some(l) = self.lines.get(i).cloned() else {
            return false;
        };
        let Kind::Check(done) = l.kind else {
            return false;
        };
        let Some(open) = self.text[l.range.clone()].find('[') else {
            return false;
        };
        self.keep();
        self.typed = None;
        let at = l.range.start + open + 1;
        self.put(at..at + 1, if done { " " } else { "x" });
        true
    }

    /// The caret from inside a style to outside of it or back, when only a mark is between: what is typed
    /// next has the style or not. Blanks typed last go out with it, where a style cannot end on one.
    fn cross(&mut self, mark: &str) -> bool {
        let (at, m) = (self.caret(), mark.len());
        let (before, after) = (
            &self.text[self.line().words..at],
            &self.text[at..self.line().range.end],
        );
        let sign = &mark[..1];
        let behind = before.len() - before.trim_end_matches(sign).len();
        let ahead = after.len() - after.trim_start_matches(sign).len();
        let words = before.trim_end();
        let was_open = is_open(&before[..before.len() - behind], mark);
        let to = if is_open(before, mark) {
            if has(ahead, mark) && is_open(words.trim_end_matches(sign), mark) {
                let blanks = before[words.len()..].to_owned();
                if !blanks.is_empty() {
                    self.replace(at - blanks.len()..at + m, &format!("{mark}{blanks}"));
                    return true;
                }
                at + m
            } else if has(behind, mark) && !was_open && ahead == 0 && after.contains(mark) {
                at - m
            } else {
                return false;
            }
        } else if has(behind, mark) && was_open {
            at - m
        } else if has(ahead, mark) && after[ahead..].contains(mark) {
            at + m
        } else {
            return false;
        };
        self.go(to, false);
        true
    }

    /// Puts `mark` around the selection (or the word the caret is in), or takes it away again.
    pub fn wrap(&mut self, mark: &str) {
        let mut caret = None;
        if self.sel.is_empty() {
            let at = self.caret();
            if self.cross(mark) {
                return;
            }
            self.select_word(at);
            let inside = self.sel.start < at && at < self.sel.end;
            caret = Some(at);
            if !inside || !self.selected().contains(char::is_alphanumeric) {
                // In no word: between two marks is where the next letters go.
                self.go(at, false);
                let empty_pair =
                    self.text[..at].ends_with(mark) && self.text[at..].starts_with(mark);
                if empty_pair {
                    self.replace(at - mark.len()..at + mark.len(), "");
                } else {
                    self.replace(at..at, &mark.repeat(2));
                    self.go(at + mark.len(), false);
                }
                return;
            }
        }
        let sel = self.sel.clone();
        // Each line on its own: a style does not run over a line's end.
        let mut parts: Vec<Range<usize>> = Vec::new();
        for l in &self.lines[self.touched()] {
            let part = sel.start.max(l.words)..sel.end.min(l.range.end);
            if part.start >= part.end {
                continue;
            }
            let words = &self.text[part.clone()];
            let start = part.start + (words.len() - words.trim_start().len());
            let end = part.end - (words.len() - words.trim_end().len());
            if start < end {
                parts.push(start..end);
            }
        }
        if parts.is_empty() {
            return;
        }
        let m = mark.len();
        let around = |p: &Range<usize>| wears(&self.text, p, mark);
        let within = |p: &Range<usize>| {
            let words = &self.text[p.clone()];
            words.len() > 2 * m && wears(&self.text, &(p.start + m..p.end - m), mark)
        };
        let (off_around, off_within) = (parts.iter().all(around), parts.iter().all(within));
        self.keep();
        self.typed = None;
        let mut text = self.text.clone();
        let (first, last) = (parts[0].start, parts[parts.len() - 1].end);
        let n = parts.len();
        for p in parts.iter().rev() {
            if off_around {
                text.replace_range(p.end..p.end + m, "");
                text.replace_range(p.start - m..p.start, "");
            } else if off_within {
                text.replace_range(p.end - m..p.end, "");
                text.replace_range(p.start..p.start + m, "");
            } else {
                text.insert_str(p.end, mark);
                text.insert_str(p.start, mark);
            }
        }
        let (inner, outer) = (m, (2 * n - 1) * m);
        let sel = if off_around {
            first - inner..last - outer
        } else if off_within {
            first..last - 2 * n * m
        } else {
            first + inner..last + outer
        };
        // Without a selection the caret stays where it is in its word: the next letter replaces nothing.
        let sel = match caret {
            Some(at) if off_around || off_within => at - m..at - m,
            Some(at) => at + m..at + m,
            None => sel,
        };
        self.set(text, sel);
    }

    /// Whether there is a step to take back.
    pub fn undo(&mut self) {
        self.back(false);
    }

    pub fn redo(&mut self) {
        self.back(true);
    }

    fn back(&mut self, forward: bool) {
        let from = if forward {
            &mut self.redo
        } else {
            &mut self.undo
        };
        let Some(kept) = from.pop() else { return };
        let now = Kept {
            text: self.text.clone(),
            sel: self.sel.clone(),
        };
        if forward {
            self.undo.push(now);
        } else {
            self.redo.push(now);
        }
        self.typed = None;
        self.set(kept.text, kept.sel);
    }

    /// The text as it came from elsewhere, the caret staying among the same words.
    pub fn take(&mut self, new: &str) {
        let new = tidy(new);
        if new == self.text {
            return;
        }
        let until = Instant::now() + TAKE;
        let changes = change::between(&self.text, &new, until);
        let place = |sel: &Range<usize>, changes: &[Change]| {
            let start = change::moved(sel.start, changes);
            start..change::moved(sel.end, changes).max(start)
        };
        let sel = place(&self.sel, &changes);
        // A step back takes back what was done here and leaves what somebody else wrote. Where that is in
        // the same words the steps end.
        for steps in [&mut self.undo, &mut self.redo] {
            let mut good = steps.len();
            for kept in steps.iter_mut().rev() {
                let carried = change::carry(&kept.text, &self.text, &new, &changes, until);
                let Some((text, made)) = carried.filter(|_| Instant::now() < until) else {
                    break;
                };
                kept.sel = place(&kept.sel, &made);
                kept.text = text;
                good -= 1;
            }
            steps.drain(..good);
        }
        self.typed = None;
        self.set(new, sel);
    }
}

/// Whether so many of its signs in a row have `mark` in them: `***` is bold and italic.
fn has(signs: usize, mark: &str) -> bool {
    signs == mark.len() || signs == 3 && mark != "`"
}

/// Whether a `mark` in `words` waits for its other one.
fn is_open(words: &str, mark: &str) -> bool {
    let sign = mark.as_bytes()[0];
    let rows = words.as_bytes().chunk_by(|a, b| a == b);
    let marks = rows.filter(|row| row[0] == sign && has(row.len(), mark));
    marks.count() % 2 == 1
}

/// Whether `mark` stands right around `p`, and is not half of a longer one.
fn wears(text: &str, p: &Range<usize>, mark: &str) -> bool {
    // a mark's length into the words may be the middle of a letter
    let (Some(before), Some(after)) = (text.get(..p.start), text.get(p.end..)) else {
        return false;
    };
    if !before.ends_with(mark) || !after.starts_with(mark) {
        return false;
    }
    if mark != "*" {
        return true;
    }
    // `**b**` is bold, `***b***` is both
    let stars = before.len() - before.trim_end_matches('*').len();
    stars != 2
}

/// Newlines one way, and no characters that draw nothing.
fn tidy(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.contains('\0') {
        return text.replace('\0', "");
    }
    text
}

#[cfg(test)]
#[path = "doc_tests.rs"]
mod tests;
