use std::time::{Duration, Instant};

use super::*;

/// A note with `|` where the caret is, or two around what is selected.
fn doc(marked: &str) -> Doc {
    let first = marked.find('|').expect("a caret");
    let last = marked.rfind('|').unwrap();
    let mut d = Doc::new(&marked.replace('|', ""));
    if first == last {
        d.go(first, false);
    } else {
        d.select(first..last - 1);
    }
    d
}

fn told(d: &Doc) -> String {
    let mut s = d.text().to_owned();
    let sel = d.selection();
    s.insert(sel.end, '|');
    if !sel.is_empty() {
        s.insert(sel.start, '|');
    }
    s
}

/// `from`, after `f`.
fn after(from: &str, f: impl FnOnce(&mut Doc)) -> String {
    let mut d = doc(from);
    f(&mut d);
    told(&d)
}

fn typed(d: &mut Doc, words: &str) {
    let now = Instant::now();
    for c in words.chars() {
        d.type_text(None, &c.to_string(), now);
    }
}

#[test]
fn enter_goes_on_with_a_list_and_ends_it_on_an_empty_line() {
    let enter = |s: &str| after(s, Doc::enter);
    assert_eq!(enter("T|"), "T\n|");
    assert_eq!(enter("- [x] milk|"), "- [x] milk\n- [ ] |");
    assert_eq!(enter("  - a|b"), "  - a\n  - |b");
    assert_eq!(enter("- [ ] milk\n- [ ] |"), "- [ ] milk\n|");
    assert_eq!(enter("- a\n  - |"), "- a\n- |");
    assert_eq!(enter("# H|"), "# H\n|");
    assert_eq!(
        enter("1. a|\n2. b\n  - x\n3. c\n\n4. d"),
        "1. a\n2. |\n3. b\n  - x\n4. c\n\n4. d"
    );
    // before the words: a new line above them
    assert_eq!(enter("- |a"), "- \n- |a");
    // above a done one the new line is open, and what is done stays done
    assert_eq!(
        enter("T\n  - [x] |milk\n- b"),
        "T\n  - [ ] \n  - [x] |milk\n- b"
    );
    assert_eq!(enter("- [ ] |milk"), "- [ ] \n- [ ] |milk");
}

#[test]
fn backspace_takes_the_mark_before_it_joins_the_lines() {
    let back = |s: &str| after(s, |d| d.erase(Step::Left, Instant::now()));
    assert_eq!(back("T\n- [ ] |milk"), "T\n|milk");
    assert_eq!(back("T\n|milk"), "T|milk");
    assert_eq!(back("- a\n  - |b"), "- a\n- |b");
    assert_eq!(back("T\n# |H"), "T\n|H");
    assert_eq!(back("ağ|"), "a|");
    assert_eq!(back("|a"), "|a");
    assert_eq!(back("a|bc|d"), "a|d");
    // Delete at a line's end brings the next line's words, not its mark
    let del = |s: &str| after(s, |d| d.erase(Step::Right, Instant::now()));
    assert_eq!(del("- [ ] a|\n- [ ] b"), "- [ ] a|b");
    let word = |s: &str| after(s, |d| d.erase(Step::WordLeft, Instant::now()));
    assert_eq!(word("one two|"), "one |");
}

#[test]
fn the_caret_is_never_in_a_mark() {
    let mut d = doc("T\n- [ ] |milk");
    d.walk(Step::Left, false);
    assert_eq!(told(&d), "T|\n- [ ] milk");
    d.walk(Step::Right, false);
    assert_eq!(told(&d), "T\n- [ ] |milk");
    d.walk(Step::End, false);
    d.walk(Step::Home, false);
    assert_eq!(told(&d), "T\n- [ ] |milk");
    d.go(3, false);
    assert_eq!(told(&d), "T\n- [ ] |milk");
    assert_eq!(after("- |a", |d| d.walk(Step::Left, false)), "- |a");
}

#[test]
fn shift_holds_the_other_end_and_an_arrow_leaves_by_its_side() {
    let mut d = doc("one two| three");
    d.walk(Step::WordLeft, true);
    assert_eq!((told(&d).as_str(), d.reversed()), ("one |two| three", true));
    d.walk(Step::WordRight, true);
    d.walk(Step::WordRight, true);
    assert_eq!(told(&d), "one two| three|");
    d.walk(Step::Left, false);
    assert_eq!(told(&d), "one two| three");
}

#[test]
fn a_double_press_takes_the_word() {
    let word = |s: &str, at| after(s, |d| d.select_word(at));
    assert_eq!(word("|bir değişik gün", 6), "bir |değişik| gün");
    assert_eq!(word("|one two", 7), "one |two|");
    assert_eq!(after("- [ ] |a b", |d| d.select_line(7)), "- [ ] |a b|");
}

#[test]
fn typed_ticks_become_ticks() {
    let mut d = doc("T\n|");
    typed(&mut d, "[] milk");
    assert_eq!(told(&d), "T\n- [ ] milk|");
    // On a line that has its mark from the line before, typing one again changes nothing.
    let mut d = doc("T\n- [ ] a|");
    d.enter();
    typed(&mut d, "[] b");
    d.enter();
    typed(&mut d, "- [ ] c");
    assert_eq!(told(&d), "T\n- [ ] a\n- [ ] b\n- [ ] c|");
    let mut d = doc("T\n  - a|");
    d.enter();
    typed(&mut d, "[] b");
    assert_eq!(told(&d), "T\n  - a\n  - [ ] b|");
    let mut d = doc("T\n|");
    typed(&mut d, "- eggs");
    assert_eq!(d.line().kind, Kind::Bullet);
}

#[test]
fn a_tick_changes_one_character_and_leaves_the_caret() {
    let mut d = doc("T|\n- [ ] milk\n  * [X] eggs");
    assert!(d.tick(1) && d.tick(2) && !d.tick(0) && !d.tick(9));
    assert_eq!(told(&d), "T|\n- [x] milk\n  * [ ] eggs");
}

#[test]
fn the_buttons_turn_lines_and_back() {
    let turn = |s: &str, t| after(s, |d| d.turn(t));
    assert_eq!(turn("T\nmi|lk", Turn::Check), "T\n- [ ] mi|lk");
    assert_eq!(turn("T\n- [x] mi|lk", Turn::Check), "T\nmi|lk");
    assert_eq!(turn("T\n|a\n\nb|", Turn::Number), "T\n1. |a\n\n3. b|");
    assert_eq!(turn("T\n|a\n- b|", Turn::Bullet), "T\n- |a\n- b|");
    assert_eq!(turn("T\n  - a|", Turn::Check), "T\n  - [ ] a|");
    assert_eq!(turn("T\n|", Turn::Check), "T\n- [ ] |");
    assert_eq!(turn("T\nH|", Turn::Heading), "T\n# H|");
    assert_eq!(turn("T\n# H|", Turn::Heading), "T\n## H|");
    assert_eq!(turn("T\n## H|", Turn::Heading), "T\nH|");
}

#[test]
fn tab_moves_list_lines_only() {
    let tab = |s: &str, inward| after(s, |d| d.shift(inward));
    assert_eq!(tab("- a|", true), "  - a|");
    assert_eq!(tab("  - a|", false), "- a|");
    assert_eq!(tab("- a|", false), "- a|");
    assert_eq!(tab("T|", true), "T|");
}

#[test]
fn styles_wrap_the_words_and_come_off_again() {
    let bold = |s: &str| after(s, |d| d.wrap("**"));
    assert_eq!(bold("a |b| c"), "a **|b|** c");
    assert_eq!(bold("a **|b|** c"), "a |b| c");
    assert_eq!(bold("a |**b**| c"), "a |b| c");
    assert_eq!(bold("one t|wo"), "one **t|wo**");
    assert_eq!(bold("one **t|wo**"), "one t|wo");
    assert_eq!(bold("a |"), "a **|**");
    assert_eq!(bold("a **|**"), "a |");
    assert_eq!(bold("- |a\n- b|"), "- **|a**\n- **b|**");
    let italic = |s: &str| after(s, |d| d.wrap("*"));
    assert_eq!(italic("**|b|**"), "***|b|***");
    assert_eq!(italic("***|b|***"), "**|b|**");
}

#[test]
fn undo_takes_back_a_burst_of_typing_and_redo_brings_it() {
    let mut d = doc("|");
    let now = Instant::now();
    for (i, c) in "abc".chars().enumerate() {
        let at = now + Duration::from_millis(100 * i as u64);
        d.type_text(None, &c.to_string(), at);
    }
    d.type_text(None, "d", now + Duration::from_secs(9));
    assert_eq!(d.text(), "abcd");
    d.undo();
    assert_eq!(d.text(), "abc");
    d.undo();
    assert_eq!(d.text(), "");
    d.undo();
    d.redo();
    d.redo();
    assert_eq!(told(&d), "abcd|");
    d.undo();
    typed(&mut d, "x");
    d.redo();
    assert_eq!(d.text(), "abcx");
}

#[test]
fn pasting_an_address_over_words_links_them() {
    let paste = |s: &str, p: &str| after(s, |d| d.paste(p));
    assert_eq!(
        paste("see |this|", "https://a.example "),
        "see [this](https://a.example)|"
    );
    assert_eq!(paste("a |", "x\r\ny"), "a x\ny|");
    assert_eq!(paste("- [ ] |", "- [x] a\n- [ ] b"), "- [x] a\n- [ ] b|");
}

#[test]
fn a_text_from_elsewhere_keeps_the_caret_among_its_words() {
    let take = |s: &str, new: &str| after(s, |d| d.take(new));
    assert_eq!(take("T\nmi|lk", "T\nbread\nmilk"), "T\nbread\nmi|lk");
    assert_eq!(take("T\nmi|lk", "T\nmilk\neggs"), "T\nmi|lk\neggs");
    assert_eq!(take("T\nmilk|", "T\n"), "T\n|");
    assert_eq!(take("ağ|b", "aşğb"), "aşğ|b");
    let mut d = doc("a|");
    typed(&mut d, "b");
    d.take("abc");
    d.undo();
    assert_eq!(d.text(), "abc", "it goes on with the word typed here");
    // two places at once, the caret between them
    let two = take("T\nmilk\neg|gs\ntea", "T\noat milk\neggs\ngreen tea");
    assert_eq!(two, "T\noat milk\neg|gs\ngreen tea");
}

#[test]
fn the_steps_back_go_on_over_what_somebody_else_wrote() {
    let mut d = doc("T|");
    for word in ["\none", "\ntwo", "\nthree"] {
        let at = d.text().len();
        d.replace(at..at, word);
    }
    d.take("T!\none\ntwo\nthree");
    d.undo();
    assert_eq!(told(&d), "T!\none\ntwo|");
    // in words that came with a step: it and those before it are not there any more
    d.take("T!\none\ntwo and a half");
    d.undo();
    assert_eq!(d.text(), "T!\none\ntwo and a half");
}

#[test]
fn an_accent_is_no_step_of_its_own() {
    let now = Instant::now();
    let mut d = doc("caf|");
    d.type_text(Some(3..3), "´", now);
    d.compose(3..5, "é", now);
    assert_eq!(d.text(), "café");
    d.undo();
    assert_eq!(d.text(), "caf");
    d.redo();
    assert_eq!(d.text(), "café");
    // over a selection, and given up
    let mut d = doc("a |word|");
    d.type_text(None, "´", now);
    d.compose(2..4, "", now);
    assert_eq!(d.text(), "a ");
    d.undo();
    assert_eq!(told(&d), "a |word|");
    // given up with nothing under it: no step at all
    let mut d = doc("a|");
    d.type_text(None, "´", now);
    d.compose(1..3, "", now);
    typed(&mut d, "b");
    d.undo();
    assert_eq!(d.text(), "a");
}

/// Whatever is done in whatever order, the selection stays on letters' edges and out of the marks.
#[test]
fn no_order_of_keys_breaks_it() {
    let mut rng = 7u64;
    let mut roll = |n: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % n as u64) as usize
    };
    let steps = [
        Step::Left,
        Step::Right,
        Step::WordLeft,
        Step::WordRight,
        Step::Home,
        Step::End,
        Step::Top,
        Step::Bottom,
    ];
    let words = [
        "a",
        "ğ",
        " ",
        "- ",
        "[] ",
        "**",
        "`",
        "1. ",
        "👩‍👧",
        "https://a.example",
        "\n",
        "# ",
    ];
    let mut d = Doc::new("");
    let now = Instant::now();
    for i in 0..20_000 {
        let step = steps[roll(steps.len())];
        match roll(18) {
            0..=5 => d.type_text(None, words[roll(words.len())], now),
            6 => d.enter(),
            7 => d.erase(step, now),
            8 | 9 => d.walk(step, roll(2) == 0),
            10 => d.wrap(["**", "*", "`"][roll(3)]),
            11 => d.turn([Turn::Check, Turn::Bullet, Turn::Number, Turn::Heading][roll(4)]),
            12 => d.shift(roll(2) == 0),
            13 => d.undo(),
            14 => d.redo(),
            15 => {
                // another device: a line more somewhere, or one gone
                let mut lines: Vec<&str> = d.text().split('\n').collect();
                let at = roll(lines.len());
                match roll(3) {
                    0 => drop(lines.remove(at)),
                    _ => lines.insert(at, words[roll(words.len())]),
                }
                let text = lines.join("\n");
                d.take(&text);
                assert_eq!(d.text(), text, "{i}");
            }
            16 => {
                let at = d.selection();
                d.type_text(None, "´", now);
                d.compose(at.start..at.start + 2, ["é", ""][roll(2)], now);
            }
            _ => {
                let lines = d.lines().len();
                d.tick(roll(lines));
            }
        }
        let sel = d.selection();
        assert!(sel.start <= sel.end && sel.end <= d.text().len(), "{i}");
        assert!(d.text().is_char_boundary(sel.start) && d.text().is_char_boundary(sel.end));
        assert!(d.caret() >= d.line().words, "{i}: {}", told(&d));
        if d.text().len() > 4000 {
            d = Doc::new("");
        }
    }
}

/// Bold on, a word, bold off, as one types it.
#[test]
fn a_style_ends_where_it_is_switched_off() {
    let run = |mark: &'static str, words: &[&str]| {
        let mut d = doc("a |");
        for w in words {
            match *w {
                "^" => d.wrap(mark),
                w => typed(&mut d, w),
            }
        }
        told(&d)
    };
    for mark in ["**", "*", "`"] {
        let m = mark;
        assert_eq!(run(m, &["^", "b", "^", " c"]), format!("a {m}b{m} c|"));
        // the blank before it is switched off does not stay inside
        assert_eq!(run(m, &["^", "b ", "^", "c"]), format!("a {m}b{m} c|"));
        // off and on again goes on with it; on and off again leaves nothing
        assert_eq!(run(m, &["^", "b", "^", "^", "c"]), format!("a {m}bc|{m}"));
        assert_eq!(run(m, &["^", "^", "c"]), "a c|");
        // at the end of a word the word is not touched, and not replaced
        assert_eq!(run(m, &["word", "^", "s"]), format!("a word{m}s|{m}"));
    }
    let both = |s: &str, mark| after(s, |d| d.wrap(mark));
    assert_eq!(both("***b|***", "*"), "***b*|**");
    assert_eq!(both("***b*|**", "**"), "***b***|");
    assert_eq!(both("***b|***", "**"), "***b**|*");
    assert_eq!(both("**|b**", "**"), "|**b**");
    assert_eq!(both("|**b**", "**"), "**|b**");
}
