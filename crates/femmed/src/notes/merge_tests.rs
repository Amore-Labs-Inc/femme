use std::time::{Duration, Instant};

use super::*;

/// The merge of three texts written as lines with ` / ` between them.
fn of(base: &str, mine: &str, theirs: &str) -> String {
    let text = |s: &str| s.replace(" / ", "\n");
    merge(&text(base), &text(mine), &text(theirs)).replace('\n', " / ")
}

#[test]
fn what_one_side_changed_is_taken() {
    assert_eq!(of("a / b / c", "a / B / c", "a / b / c"), "a / B / c");
    assert_eq!(of("a / b / c", "a / b / c", "a / B / c"), "a / B / c");
    assert_eq!(of("a / b / c", "A / b / c", "a / b / C"), "A / b / C");
    assert_eq!(of("a / b / c", "b / c", "a / b / c / d"), "b / c / d");
    assert_eq!(of("a / b", "a / x / b", "a / b / y"), "a / x / b / y");
}

#[test]
fn the_same_change_is_taken_once() {
    assert_eq!(of("a / b", "a / x / b", "a / x / b"), "a / x / b");
    assert_eq!(of("a / b / c", "a / c", "a / c"), "a / c");
    let ticked = of("[ ] a / [ ] b", "[x] a / [ ] b", "[x] a / [x] b");
    assert_eq!(ticked, "[x] a / [x] b");
}

#[test]
fn ticks_next_to_each_other_on_two_devices_are_two_changes() {
    let base = "list / [ ] a / [ ] b / [ ] c";
    let mine = "list / [ ] a / [x] b / [ ] c";
    let theirs = "list / [x] a / [ ] b / [x] c";
    assert_eq!(of(base, mine, theirs), "list / [x] a / [x] b / [x] c");
    // and a line put in between them on one side
    let mine = "list / [ ] a / new / [ ] b / [ ] c";
    let both = "list / [x] a / new / [ ] b / [x] c";
    assert_eq!(of(base, mine, theirs), both);
}

#[test]
fn where_both_wrote_both_stay_theirs_first() {
    assert_eq!(
        of("a / b / c", "a / me / c", "a / it / c"),
        "a / it / me / c"
    );
    assert_eq!(of("a", "a / me", "a / it"), "a / it / me");
    assert_eq!(of("a", "a / me / 2", "a / it / 1"), "a / it / 1 / me / 2");
    // what both wrote there is there once
    let both = of("a", "a / x / me / y", "a / x / it / y");
    assert_eq!(both, "a / x / it / me / y");
    // two texts from nothing
    assert_eq!(of("", "me / same", "it / same"), "it / me / same");
}

#[test]
fn a_line_the_other_side_took_away_does_not_come_back_with_a_change_beside_it() {
    // they took a and b away, I changed b
    assert_eq!(of("a / b / c", "a / B / c", "c"), "B / c");
    // they made a and b three lines, I changed b
    let both = of("a / b / c", "a / me / c", "p / q / r / c");
    assert_eq!(both, "p / q / r / me / c");
}

#[test]
fn typing_on_after_a_save_whose_answer_was_lost_is_not_doubled() {
    assert_eq!(of("a", "a / hello / more", "a / hel"), "a / hello / more");
    assert_eq!(of("a", "a / hel", "a / hello / more"), "a / hello / more");
    // put in inside the line, and at its start
    assert_eq!(
        of("a / z", "one two three / z", "one three / z"),
        "one two three / z"
    );
    assert_eq!(of("a", "a / so: this", "a / this"), "a / so: this");
    // a letter of its own on each side is not that
    assert_eq!(of("a", "a / hello", "a / help"), "a / help / hello");
    // from nothing: the first save of a new note
    assert_eq!(of("", "Launch / - one", "Laun"), "Launch / - one");
}

#[test]
fn the_end_of_the_text_stays_as_it_was() {
    assert_eq!(merge("a\n", "a\nme\n", "a\nit\n"), "a\nit\nme\n");
    assert_eq!(merge("a\n", "A\n", "a\nit\n"), "A\nit\n");
    assert_eq!(merge("a", "A", "a\n"), "A\n");
    assert_eq!(merge("a", "a\nme", "a\n"), "a\nme");
    assert_eq!(merge("a\n\n", "b\n\n", "a\n\n"), "b\n\n");
    assert_eq!(merge("a\n", "", "a\n"), "");
}

/// xorshift: the same cases every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// `base` with some lines put in, changed and taken away; every new line is unlike any other.
fn edited(base: &[String], who: char, dice: &mut Dice) -> Vec<String> {
    let mut out = base.to_vec();
    for n in 0..1 + dice.roll(6) {
        let at = dice.roll(out.len() + 1);
        let new = format!("{who}{n}{who}");
        match dice.roll(3) {
            0 => out.insert(at, new),
            1 if at < out.len() => out[at] = new,
            _ if at < out.len() => drop(out.remove(at)),
            _ => {}
        }
    }
    out
}

#[test]
fn no_line_either_side_typed_is_ever_lost_and_none_comes_from_nowhere() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    for case in 0..20_000 {
        // few different lines, so that they repeat
        let base: Vec<String> = (0..dice.roll(9))
            .map(|_| ["", "a", "b", "c"][dice.roll(4)].to_owned())
            .collect();
        let (mine, theirs) = (edited(&base, 'm', &mut dice), edited(&base, 't', &mut dice));
        let texts = [&base, &mine, &theirs].map(|l| l.join("\n"));
        let merged = merge(&texts[0], &texts[1], &texts[2]);
        let got: Vec<&str> = merged.split('\n').collect();
        let of = format!("case {case}: {texts:?} -> {merged:?}");
        for line in mine.iter().chain(&theirs).filter(|l| l.len() > 1) {
            let times = got.iter().filter(|g| *g == line).count();
            assert_eq!(times, 1, "{line} in {of}");
        }
        let known = |g: &&str| {
            g.is_empty()
                || [&base, &mine, &theirs]
                    .iter()
                    .any(|t| t.iter().any(|l| l == g))
        };
        assert!(got.iter().all(known), "{of}");
        // one side alone, and both alike
        assert_eq!(merge(&texts[0], &texts[1], &texts[0]), texts[1]);
        assert_eq!(merge(&texts[0], &texts[1], &texts[1]), texts[1]);
    }
}

#[test]
fn a_change_found_line_by_line_makes_the_other_text() {
    let mut dice = Dice(7);
    for _ in 0..5_000 {
        let base: Vec<String> = (0..dice.roll(12))
            .map(|_| ["", "a", "b", "c"][dice.roll(4)].to_owned())
            .collect();
        let new = edited(&base, 'x', &mut dice);
        let (a, b): (Vec<&str>, Vec<&str>) = (
            base.iter().map(String::as_str).collect(),
            new.iter().map(String::as_str).collect(),
        );
        let (mut out, mut at) = (Vec::<&str>::new(), 0);
        for h in hunks(&a, &b) {
            out.extend(&a[at..h.base.start]);
            out.extend(&b[h.new.clone()]);
            at = h.base.end;
        }
        out.extend(&a[at..]);
        assert_eq!(out, b);
    }
}

#[test]
fn the_longest_notes_merge_quickly() {
    // 256 KiB of lines, most of them alike, and changes all over
    let base: Vec<String> = (0..60_000).map(|i| format!("{}", i % 700)).collect();
    let every = |n: usize, word: &str| -> String {
        let line = |(i, l): (usize, &String)| match i % n {
            0 => word.to_owned(),
            _ => l.clone(),
        };
        let lines: Vec<String> = base.iter().enumerate().map(line).collect();
        lines.join("\n")
    };
    let text = base.join("\n");
    let started = Instant::now();
    let few = merge(&text, &every(500, "me"), &every(499, "it"));
    assert_eq!(few.matches("me").count(), 120);
    assert_eq!(few.matches("it").count(), 121);
    // more than is looked at line by line
    let many = merge(&text, &every(7, "me"), &every(5, "it"));
    assert!(many.matches("me").count() >= 8_571 && many.matches("it").count() >= 12_000);
    // nothing alike
    let (a, b) = ("a\n".repeat(120_000), "b\n".repeat(120_000));
    let apart = merge("", &a, &b);
    assert!(apart.len() >= a.len() + b.len());
    let took = started.elapsed();
    assert!(took < Duration::from_secs(20), "{took:?}");
}
