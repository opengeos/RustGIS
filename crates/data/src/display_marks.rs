//! The marks right-to-left display text carries. An interface that lays a line out back to
//! front rewrites it for painting (`ui-egui`'s `i18n::rtl`) and marks what it rewrote, so that
//! text leaving the screen (a command's parameters, a notice, a file name) can be put back in
//! logical order.

// Invisible, of no width and no direction. A start and an end differ, so that a mark whose
// partner was cut off is told apart and reorders nothing.

/// Before a rewritten line.
pub const LINE_START: char = '\u{2063}';
/// After a rewritten line.
pub const LINE_END: char = '\u{2062}';
/// Before a run of characters reversed within a rewritten line.
pub const RUN_START: char = '\u{2064}';
/// After such a run.
pub const RUN_END: char = '\u{2061}';
/// Every mark.
pub const MARKS: [char; 4] = [LINE_START, LINE_END, RUN_START, RUN_END];

/// The mirrored glyph of a bracket, which the shaper mirrors back on a back-to-front line.
#[must_use]
pub fn mirror(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '«' => '»',
        '»' => '«',
        '‹' => '›',
        '›' => '‹',
        c => c,
    }
}

/// `shown` with what was rewritten for display put back in logical order, and its marks gone;
/// `None` when nothing in it carries a mark. Only what stands between a start mark and its end
/// on the same line is reordered; text around it, and what a cut left without a partner, stays
/// as it is.
#[must_use]
pub fn logical(shown: &str) -> Option<String> {
    if !shown.contains(MARKS) {
        return None;
    }
    Some(shown.split('\n').map(logical_line).collect::<Vec<_>>().join("\n"))
}

/// One line of [`logical`].
fn logical_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let in_line = between(&chars, LINE_START, LINE_END);
    let in_run = between(&chars, RUN_START, RUN_END);
    let mut out = String::with_capacity(line.len());
    let mut run: Vec<char> = Vec::new();
    for ((c, in_line), in_run) in chars.into_iter().zip(in_line).zip(in_run) {
        if in_run && !MARKS.contains(&c) {
            run.push(mirror(c));
            continue;
        }
        out.extend(run.drain(..).rev());
        if !MARKS.contains(&c) {
            out.push(if in_line { mirror(c) } else { c });
        }
    }
    out.extend(run.drain(..).rev());
    out
}

/// For each character, whether it stands between a `start` and the `end` that closes it.
fn between(chars: &[char], start: char, end: char) -> Vec<bool> {
    let mut inside = vec![false; chars.len()];
    let mut open = None;
    for (i, c) in chars.iter().enumerate() {
        if *c == start {
            open = Some(i);
        } else if *c == end
            && let Some(from) = open.take()
            && let Some(span) = inside.get_mut(from..=i)
        {
            span.fill(true);
        }
    }
    inside
}
