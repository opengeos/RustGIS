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
        for (p, s) in pairs {
            if text.contains(&p) {
                text = text.replace(&p, &s);
            }
        }
    });
    text
}
