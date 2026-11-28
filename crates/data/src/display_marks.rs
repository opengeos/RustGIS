//! The marks right-to-left display text carries. An interface that lays a line out back to
//! front rewrites it for painting (`ui-egui`'s `i18n::rtl`) and marks what it rewrote, so that
//! text leaving the screen (a command's parameters, a notice, a file name) can be put back in
//! logical order.

/// Around a rewritten line. Invisible, of no width and no direction.
pub const LINE: char = '\u{2063}';
/// Around each run of characters reversed within a rewritten line.
pub const RUN: char = '\u{2064}';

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
/// `None` when nothing in it carries a mark. Text around a marked line stays as it is.
#[must_use]
pub fn logical(shown: &str) -> Option<String> {
    if !shown.contains([LINE, RUN]) {
        return None;
    }
    let mut out = String::with_capacity(shown.len());
    let mut run: Vec<char> = Vec::new();
    let (mut in_line, mut in_run) = (false, false);
    for c in shown.chars() {
        match c {
            LINE => {
                out.extend(run.drain(..).rev());
                in_line = !in_line;
                in_run = false;
            }
            RUN => {
                out.extend(run.drain(..).rev());
                in_run = !in_run;
            }
            '\n' => {
                out.extend(run.drain(..).rev());
                (in_line, in_run) = (false, false);
                out.push(c);
            }
            c if in_run => run.push(mirror(c)),
            c if in_line => out.push(mirror(c)),
            c => out.push(c),
        }
    }
    // A mark cut off the end leaves its run open.
    out.extend(run.drain(..).rev());
    Some(out)
}
