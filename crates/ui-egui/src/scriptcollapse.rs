//! Long lines of the Script editor shown as one row (#3863): only how they are drawn. The text
//! keeps every byte, so the box's cursor, selection, undo and find count as before.

use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};

use egui::text::{ByteIndex, CharIndex, LayoutJob, LayoutSection, TextFormat};
use egui::text_edit::TextEditOutput;
use egui::{Color32, FontId};

/// The lines drawn as one row.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Collapsed {
    /// The bytes of the script drawn with no width, in order.
    pub ranges: Vec<Range<usize>>,
    /// Each collapsed line (from 0) and how many of its characters still show.
    pub lines: Vec<(usize, usize)>,
}

/// The size a hidden byte is drawn at: so small that a megabyte of them is under a point wide, so
/// egui never wraps in them. (At a hundredth of a point a long tail still wraps, and may take the
/// line's beginning down with it, as egui breaks at the last space.)
const HIDDEN: f32 = 1e-6;

/// What stands for the rest of a collapsed line.
const MORE: char = '…';

/// The lines of `script` wider than `wrap`, but for the `open` ones; `width` is a character's.
/// A line is read only as far as one row, however long it is.
pub(crate) fn collapse(script: &str, wrap: f32, open: &[RangeInclusive<usize>], mut width: impl FnMut(char) -> f32) -> Collapsed {
    let mut out = Collapsed::default();
    let more = width(MORE);
    let mut at = 0;
    for (n, line) in script.split_inclusive('\n').enumerate() {
        let start = at;
        at += line.len();
        if open.iter().any(|o| o.contains(&n)) {
            continue;
        }
        let text = line.trim_end_matches(['\n', '\r']);
        // The byte and the count of the characters that show beside the `…`.
        let (mut wide, mut shown) = (0.0, (0, 0));
        for (count, (byte, c)) in text.char_indices().enumerate() {
            wide += width(c);
            if wide + more <= wrap {
                shown = (byte + c.len_utf8(), count + 1);
            }
            if wide > wrap {
                out.ranges.push(start + shown.0..start + text.len());
                out.lines.push((n, shown.1));
                break;
            }
        }
    }
    out
}

/// [`collapse`] by the widths of the box's font.
pub(crate) fn measure(ui: &egui::Ui, script: &str, wrap: f32, open: &[RangeInclusive<usize>]) -> Collapsed {
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    // Past ASCII a character is measured laid out: `glyph_width` is 0 for one the fonts lack,
    // which is still drawn (a stand-in, or the browser's own glyph).
    let mut others = HashMap::new();
    ui.fonts_mut(|f| {
        collapse(script, wrap, open, |c| {
            if c.is_ascii() {
                return f.glyph_width(&font, c);
            }
            *others.entry(c).or_insert_with(|| f.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).size().x)
        })
    })
}

/// `job` with the bytes of `hidden` (in order) taking no room. A hidden range is one section, which
/// may stand for several of the job's: those it covers are dropped, and one it ends inside starts
/// where it ends. The text is left as it is.
pub(crate) fn hide(job: &mut LayoutJob, hidden: &[Range<usize>]) {
    if hidden.is_empty() {
        return;
    }
    let mut next = 0;
    let mut sections = Vec::with_capacity(job.sections.len());
    // Where the last hidden range put in ends: sections up to there are covered by it.
    let mut done = 0;
    for section in std::mem::take(&mut job.sections) {
        let (start, end) = (section.byte_range.start.0, section.byte_range.end.0);
        let mut from = start.max(done);
        let piece = |a: usize, b: usize, format: TextFormat| LayoutSection {
            leading_space: if a == start { section.leading_space } else { 0.0 },
            wrap_indent: section.wrap_indent,
            byte_range: ByteIndex(a)..ByteIndex(b),
            format,
        };
        while let Some(r) = hidden.get(next).filter(|r| r.start < end) {
            if from < r.start {
                sections.push(piece(from, r.start, section.format.clone()));
            }
            let font = FontId::new(HIDDEN, section.format.font_id.family.clone());
            let format = TextFormat { font_id: font, color: Color32::TRANSPARENT, line_height: Some(0.0), ..Default::default() };
            sections.push(piece(r.start, r.end, format));
            (done, from) = (r.end, r.end);
            next += 1;
        }
        if from < end {
            sections.push(piece(from, end, section.format.clone()));
        }
    }
    job.sections = sections;
}

/// The lines shown whole whatever their width: those of the cursor or the selection while the box
/// or its find bar has the focus, and the find bar's current match. While the mouse button is down
/// they stay as they were, so a selection being dragged doesn't move under it.
pub(crate) fn open_lines(
    ctx: &egui::Context,
    box_id: egui::Id,
    script: &str,
    find: &mut crate::scriptfind::Bar,
) -> Vec<RangeInclusive<usize>> {
    let key = box_id.with("open_lines");
    if ctx.input(|i| i.pointer.primary_down())
        && let Some(kept) = ctx.data(|d| d.get_temp::<Vec<RangeInclusive<usize>>>(key))
    {
        return kept;
    }
    let cursor = crate::widgets::cursor_range(ctx, box_id);
    let mut open = Vec::new();
    if let Some(c) = cursor.filter(|_| crate::scriptfind::here(ctx, box_id, find)) {
        let (a, b) = (c.primary.index.0, c.secondary.index.0);
        open.push(lines_of(script, a.min(b)..a.max(b)));
    }
    let typing = cursor.filter(|_| ctx.memory(|m| m.has_focus(box_id))).map(|c| c.primary.index.0);
    if let Some(found) = find.current_match(script, typing) {
        open.push(lines_of(script, found));
    }
    ctx.data_mut(|d| d.insert_temp(key, open.clone()));
    open
}

/// The lines (from 0) the characters `chars` of `script` start and end on.
fn lines_of(script: &str, chars: Range<usize>) -> RangeInclusive<usize> {
    let breaks = |n: usize| script.chars().take(n).filter(|&c| c == '\n').count();
    breaks(chars.start)..=breaks(chars.end)
}

/// After the box and its bar: another frame when this frame's keys and clicks changed the lines
/// `laid` out open. An edit (`edited`) that did, such as a paste ending on a long line, put the
/// cursor in a line then drawn collapsed: [`follow`] brings it into view once it is open.
pub(crate) fn settle(
    ctx: &egui::Context,
    box_id: egui::Id,
    script: &str,
    find: &mut crate::scriptfind::Bar,
    laid: &[RangeInclusive<usize>],
    edited: bool,
) {
    if open_lines(ctx, box_id, script, find) != laid {
        if edited {
            ctx.data_mut(|d| d.insert_temp(follow_key(box_id), true));
        }
        ctx.request_repaint();
    }
}

/// Inside the box's scroll: the cursor brought into view, once asked ([`settle`]).
pub(crate) fn follow(ui: &egui::Ui, box_id: egui::Id, out: &TextEditOutput) {
    if ui.data_mut(|d| d.remove_temp::<bool>(follow_key(box_id))).is_some()
        && let Some(range) = out.cursor_range
    {
        let at = out.galley.pos_from_cursor(range.primary).translate(crate::widgets::text_origin(out));
        ui.scroll_to_rect(at, None);
    }
}

fn follow_key(box_id: egui::Id) -> egui::Id {
    box_id.with("follow_cursor")
}

/// A `…` after what each collapsed line still shows.
pub(crate) fn paint(ui: &egui::Ui, out: &TextEditOutput, collapsed: &Collapsed) {
    if collapsed.lines.is_empty() {
        return;
    }
    let origin = crate::widgets::text_origin(out);
    // To the box's right edge: egui's clip for the text ends at its widest row, which here may be
    // where a beginning ends, short of its `…`.
    let mut clip = out.text_clip_rect;
    clip.max.x = out.response.rect.right();
    let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
    let seen = painter.clip_rect();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().weak_text_color();
    let mut line = 0;
    for row in &out.galley.rows {
        let at = row.rect().translate(origin);
        if at.top() > seen.bottom() {
            break;
        }
        // A collapsed line is one row.
        if at.bottom() >= seen.top()
            && let Ok(i) = collapsed.lines.binary_search_by_key(&line, |l| l.0)
        {
            let x = row.pos.x + row.x_offset(CharIndex(collapsed.lines[i].1)) + origin.x;
            painter.text(egui::pos2(x, at.top()), egui::Align2::LEFT_TOP, MORE, font.clone(), color);
        }
        line += usize::from(row.ends_with_newline);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
