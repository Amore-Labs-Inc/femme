//! Takes every known secret out of a stream of output: `femmed keys run`, and the apps' `exec`,
//! `logs` and `env run`.
//!
//! Each value of `MIN` bytes or more is looked for as it is and in the forms a program prints a
//! value in without meaning to: base64 (both alphabets, at each of the three byte alignments),
//! hex (both cases), percent-encoded and JSON-escaped. Every occurrence becomes `[label]`.
//!
//! What it does not catch is written down in a test (`a_transformation_it_does_not_know_gets_through`):
//! a value reversed, split by other bytes, compressed or encoded any other way. It guards against
//! accidents, not against a command that sets out to print a value.

use std::io::{self, Read, Write};
use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};
use base64::Engine;

/// Values shorter than this are not scrubbed: they would match everywhere.
const MIN: usize = 6;
/// A base64 form shorter than this is dropped: too short to be anyone's in particular.
const MIN_B64: usize = 8;

/// The automaton and what each of its patterns is replaced by: built once, shared by clones.
struct Patterns {
    search: AhoCorasick,
    /// `[label]` for each pattern, by pattern index.
    marks: Vec<Vec<u8>>,
    /// The longest pattern's length.
    longest: usize,
}

/// A scrub over one stream. Clone it for a second stream: the patterns are shared, the held-back
/// bytes are each stream's own.
#[derive(Clone)]
pub(crate) struct Scrubber {
    /// `None` when there is nothing to scrub.
    patterns: Option<Arc<Patterns>>,
    /// Bytes seen but not yet given out: they may be the start of a secret.
    tail: Vec<u8>,
}

/// The characters of `encoded` (base64 of `pad` zero bytes and then `n` bytes of a value) that
/// depend on the value alone.
fn stable(encoded: &str, pad: usize, n: usize) -> &str {
    let from = (8 * pad).div_ceil(6);
    let to = (8 * (pad + n) / 6).min(encoded.len());
    encoded.get(from..to).unwrap_or("")
}

/// Every form `value` is looked for in, without repeats.
pub(crate) fn forms(value: &str) -> Vec<Vec<u8>> {
    let raw = value.as_bytes();
    let mut out: Vec<Vec<u8>> = vec![raw.to_vec()];
    for engine in [
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ] {
        for pad in 0..3 {
            let mut bytes = vec![0u8; pad];
            bytes.extend_from_slice(raw);
            let encoded = engine.encode(&bytes);
            let part = stable(&encoded, pad, raw.len());
            if part.len() >= MIN_B64 {
                out.push(part.as_bytes().to_vec());
            }
        }
    }
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    out.push(hex.to_uppercase().into_bytes());
    out.push(hex.into_bytes());
    let percent: String = raw
        .iter()
        .map(|&b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    out.push(percent.into_bytes());
    let json = serde_json::to_string(value).unwrap_or_default();
    if let Some(inner) = json.strip_prefix('"').and_then(|j| j.strip_suffix('"')) {
        out.push(inner.as_bytes().to_vec());
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|f| seen.insert(f.clone()));
    out
}

impl Scrubber {
    /// `secrets`: (label, value). A value shorter than `MIN` (6 bytes) is not scrubbed.
    pub(crate) fn new(secrets: &[(String, String)]) -> Scrubber {
        // A form two secrets share is marked with the first one's label.
        let mut by_form: std::collections::BTreeMap<Vec<u8>, usize> = Default::default();
        for (i, (_, value)) in secrets.iter().enumerate() {
            if value.len() < MIN {
                continue;
            }
            for f in forms(value) {
                by_form.entry(f).or_insert(i);
            }
        }
        if by_form.is_empty() {
            return Scrubber {
                patterns: None,
                tail: Vec::new(),
            };
        }
        let longest = by_form.keys().map(Vec::len).max().unwrap_or(0);
        let (forms, marks): (Vec<Vec<u8>>, Vec<Vec<u8>>) = by_form
            .into_iter()
            .map(|(f, i)| (f, format!("[{}]", secrets[i].0).into_bytes()))
            .unzip();
        // Patterns of a few kilobytes in all: the build cannot fail on size.
        let search = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(&forms)
            .expect("scrub patterns build");
        Scrubber {
            patterns: Some(Arc::new(Patterns {
                search,
                marks,
                longest,
            })),
            tail: Vec::new(),
        }
    }

    /// Whether it scrubs anything.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.patterns.is_none()
    }

    /// Feeds a chunk; answers what is safe to print now. The last bytes that could be the start
    /// of a secret split across chunks are held back until the next chunk or `finish`.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<u8> {
        let Some(p) = self.patterns.clone() else {
            return chunk.to_vec();
        };
        self.tail.extend_from_slice(chunk);
        let buf = std::mem::take(&mut self.tail);
        // A match that starts before `safe` is whole: every pattern starting there ends inside `buf`.
        let safe = buf.len().saturating_sub(p.longest - 1);
        let (mut out, mut at) = (Vec::with_capacity(buf.len()), 0);
        for m in p.search.find_iter(&buf) {
            if m.start() >= safe {
                break;
            }
            out.extend_from_slice(&buf[at..m.start()]);
            out.extend_from_slice(&p.marks[m.pattern().as_usize()]);
            at = m.end();
        }
        if at < safe {
            out.extend_from_slice(&buf[at..safe]);
            at = safe;
        }
        self.tail = buf[at..].to_vec();
        out
    }

    /// The held-back rest, scrubbed.
    pub(crate) fn finish(&mut self) -> Vec<u8> {
        let rest = std::mem::take(&mut self.tail);
        match &self.patterns {
            Some(p) => replace(p, &rest),
            None => rest,
        }
    }

    /// All at once.
    #[cfg(test)]
    pub(crate) fn all(secrets: &[(String, String)], text: &[u8]) -> Vec<u8> {
        let mut s = Scrubber::new(secrets);
        let mut out = s.feed(text);
        out.extend(s.finish());
        out
    }
}

/// `text` with every match replaced by its mark.
fn replace(p: &Patterns, text: &[u8]) -> Vec<u8> {
    let (mut out, mut at) = (Vec::with_capacity(text.len()), 0);
    for m in p.search.find_iter(text) {
        out.extend_from_slice(&text[at..m.start()]);
        out.extend_from_slice(&p.marks[m.pattern().as_usize()]);
        at = m.end();
    }
    out.extend_from_slice(&text[at..]);
    out
}

/// Copies `from` to `to` through `scrubber`, writing each piece as soon as it is safe.
pub(crate) fn pump(
    mut from: impl Read,
    mut to: impl Write,
    mut scrubber: Scrubber,
) -> io::Result<()> {
    let mut buf = vec![0u8; 8192];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&scrubber.feed(&buf[..n]))?;
        to.flush()?;
    }
    to.write_all(&scrubber.finish())?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(label: &str, value: &str) -> Vec<(String, String)> {
        vec![(label.to_owned(), value.to_owned())]
    }

    /// The output of feeding `text` in pieces of the given sizes, cycling.
    fn chunked(secrets: &[(String, String)], text: &[u8], sizes: &[usize]) -> Vec<u8> {
        let mut s = Scrubber::new(secrets);
        let (mut out, mut at, mut i) = (Vec::new(), 0, 0);
        while at < text.len() {
            let n = sizes[i % sizes.len()].min(text.len() - at);
            out.extend(s.feed(&text[at..at + n]));
            at += n;
            i += 1;
        }
        out.extend(s.finish());
        out
    }

    #[test]
    fn every_form_of_a_value_is_replaced_by_its_label() {
        let value = "s3cr3t-value/with+odd=chars \"quoted\"";
        let secrets = one("app/DB_PASS", value);
        let b64 = base64::engine::general_purpose::STANDARD;
        let url = base64::engine::general_purpose::URL_SAFE;
        let mut samples = vec![
            value.to_owned(),
            value.bytes().map(|b| format!("{b:02x}")).collect(),
            value.bytes().map(|b| format!("{b:02X}")).collect(),
            serde_json::to_string(value).unwrap(),
        ];
        let percent: String = value
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        samples.push(percent);
        // Base64 of the value behind 0, 1 and 2 other bytes, in both alphabets.
        for lead in ["", "x", "xy"] {
            let whole = format!("{lead}{value}");
            samples.push(b64.encode(&whole));
            samples.push(url.encode(&whole));
        }
        for sample in samples {
            let text = format!("before {sample} after");
            let out = Scrubber::all(&secrets, text.as_bytes());
            let out = String::from_utf8(out).unwrap();
            assert!(out.contains("[app/DB_PASS]"), "{out}");
            assert!(out.starts_with("before "), "{out}");
            assert!(!out.contains("s3cr3t"), "{out}");
        }
    }

    #[test]
    fn a_secret_split_across_two_chunks_is_caught_wherever_it_splits() {
        let value = "hunter2-and-more";
        let secrets = one("K", value);
        for form in forms(value) {
            let text = [b"<<".as_slice(), &form, b">>"].concat();
            for cut in 0..=text.len() {
                let mut s = Scrubber::new(&secrets);
                let mut out = s.feed(&text[..cut]);
                out.extend(s.feed(&text[cut..]));
                out.extend(s.finish());
                assert_eq!(out, b"<<[K]>>", "cut at {cut}");
            }
        }
    }

    #[test]
    fn byte_by_byte_uneven_chunks_and_all_at_once_give_the_same_output() {
        let secrets = vec![
            ("A".to_owned(), "hunter2-hunter2".to_owned()),
            ("B".to_owned(), "hunter2-hunter2-longer".to_owned()),
            ("C".to_owned(), "correct horse battery".to_owned()),
        ];
        let text = b"x hunter2-hunter2-longer y hunter2-hunter2 z hunter2-hunter2-longe \
            Y29ycmVjdCBob3JzZSBiYXR0ZXJ5 correct horse battery hunter2-hunte";
        let whole = Scrubber::all(&secrets, text);
        for sizes in [&[1][..], &[2], &[3, 7, 1], &[5, 13], &[64]] {
            assert_eq!(chunked(&secrets, text, sizes), whole, "{sizes:?}");
        }
        let whole = String::from_utf8(whole).unwrap();
        assert!(
            whole.starts_with("x [B] y [A] z [A]-longe [C] [C] hunter2-hunte"),
            "{whole}"
        );
    }

    #[test]
    fn of_two_secrets_where_one_starts_the_other_the_longest_wins() {
        let secrets = vec![
            ("SHORT".to_owned(), "s3cr3t-value".to_owned()),
            ("LONG".to_owned(), "s3cr3t-value-2".to_owned()),
        ];
        let out = Scrubber::all(&secrets, b"a s3cr3t-value-2 b s3cr3t-value c");
        assert_eq!(out, b"a [LONG] b [SHORT] c");
    }

    #[test]
    fn a_value_under_six_bytes_is_left_alone() {
        let s = Scrubber::new(&one("K", "abcde"));
        assert!(s.is_empty());
        assert_eq!(Scrubber::all(&one("K", "abcde"), b"abcde"), b"abcde");
        assert_eq!(Scrubber::all(&one("K", "abcdef"), b"abcdef"), b"[K]");
    }

    #[test]
    fn five_hundred_secrets_are_all_caught() {
        let secrets: Vec<(String, String)> = (0..500)
            .map(|i| (format!("app/V{i}"), format!("made-up-value-{i:04}-x")))
            .collect();
        let text: String = (0..500)
            .map(|i| format!("made-up-value-{i:04}-x\n"))
            .collect();
        let out = String::from_utf8(chunked(&secrets, text.as_bytes(), &[100, 3])).unwrap();
        let want: String = (0..500).map(|i| format!("[app/V{i}]\n")).collect();
        assert_eq!(out, want);
    }

    #[test]
    fn binary_input_passes_through_untouched() {
        let text: Vec<u8> = (0..=255u8).chain([0xff, 0xfe, 0x00, 0xc3]).collect();
        let secrets = one("K", "hunter2-hunter2");
        assert_eq!(chunked(&secrets, &text, &[7]), text);
        let mut with = text.clone();
        with.extend_from_slice(b"hunter2-hunter2");
        with.push(0x80);
        let mut want = text.clone();
        want.extend_from_slice(b"[K]\x80");
        assert_eq!(Scrubber::all(&secrets, &with), want);
    }

    #[test]
    fn a_scrubber_with_nothing_to_scrub_gives_input_back_at_once() {
        let mut s = Scrubber::new(&[]);
        assert!(s.is_empty());
        assert_eq!(s.feed(b"hello"), b"hello");
        assert!(s.finish().is_empty());
    }

    #[test]
    fn a_transformation_it_does_not_know_gets_through() {
        let secrets = one("K", "hunter2-hunter2");
        let reversed: String = "hunter2-hunter2".chars().rev().collect();
        assert_eq!(
            Scrubber::all(&secrets, reversed.as_bytes()),
            reversed.as_bytes()
        );
        // Split by other bytes: one character per line.
        let spread: String = "hunter2-hunter2"
            .chars()
            .map(|c| format!("{c}\n"))
            .collect();
        assert_eq!(
            Scrubber::all(&secrets, spread.as_bytes()),
            spread.as_bytes()
        );
    }

    #[test]
    fn pump_copies_a_reader_through_the_scrub() {
        let secrets = one("K", "hunter2-hunter2");
        let mut out = Vec::new();
        let from: &[u8] = b"a hunter2-hunter2 b";
        pump(from, &mut out, Scrubber::new(&secrets)).unwrap();
        assert_eq!(out, b"a [K] b");
    }
}
