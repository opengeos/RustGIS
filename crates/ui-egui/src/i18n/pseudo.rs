//! A stand-in for a long language: English with each line about 40% longer. Layout tests draw the
//! interface in it, so a label that only fits in English fails them without a translation or a
//! font of its own.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// The padded text of each string drawn. Leaked, so a label can keep borrowing it.
    static PADDED: RefCell<HashMap<String, &'static str>> = RefCell::default();
}

/// Whether this thread draws English padded.
pub(crate) fn on() -> bool {
    ON.get()
}

/// Turns padding on or off for this thread.
pub(crate) fn set(on: bool) {
    ON.set(on);
}

/// `s` padded: each line grows by 40% of its length. A line with a placeholder is left alone,
/// since what fills it isn't translated.
pub(crate) fn pad(s: &str) -> &'static str {
    PADDED.with_borrow_mut(|seen| {
        if let Some(done) = seen.get(s) {
            return *done;
        }
        let line = |l: &str| match l.trim().is_empty() || l.contains('{') {
            true => l.to_string(),
            false => format!("{l}{}", "o".repeat((l.chars().count() * 2).div_ceil(5))),
        };
        let padded: &'static str = Box::leak(s.split('\n').map(line).collect::<Vec<_>>().join("\n").into_boxed_str());
        seen.insert(s.to_string(), padded);
        padded
    })
}

/// `padded` with each padded string in it put back as it was: a whole label, or one built around
/// padded words, such as `▶ Run`.
pub(crate) fn unpadded(padded: &str) -> String {
    // An accessible name joins a label's lines with a space.
    let mut text = padded.replace('\n', " ");
    PADDED.with_borrow(|seen| {
        let mut pairs: Vec<(String, String)> =
            seen.iter().filter(|(s, p)| s.as_str() != **p).map(|(s, p)| (p.replace('\n', " "), s.replace('\n', " "))).collect();
        // The longest first, so a padded phrase isn't undone a word at a time.
        pairs.sort_by_key(|(p, _)| std::cmp::Reverse(p.len()));
        // A whole label first; else the padded words in it, where they aren't part of a longer word
        // (so `Goo` isn't undone inside `Goodbye`).
        if let Some((_, s)) = pairs.iter().find(|(p, _)| *p == text) {
            text = s.clone();
            return;
        }
        for (p, s) in pairs {
            text = replace_words(&text, &p, &s);
        }
    });
    text
}

/// `text` with each `from` that isn't next to a letter or digit replaced by `to`.
fn replace_words(text: &str, from: &str, to: &str) -> String {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(from) {
        let (before, after) = (rest[..at].chars().next_back(), rest[at + from.len()..].chars().next());
        out.push_str(&rest[..at]);
        out.push_str(if word(before) || word(after) { from } else { to });
        rest = &rest[at + from.len()..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    /// A padded word isn't undone inside a longer one.
    #[test]
    fn unpadding_keeps_to_whole_words() {
        let (long, short) = (super::pad("Goodbye"), super::pad("Go"));
        assert_eq!(super::unpadded(long), "Goodbye");
        assert_eq!(super::unpadded(&format!("{short} {long}")), "Go Goodbye");
    }
}
