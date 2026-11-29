//! A point layer's rows of sizes drawn as one block (#3347): its markers one inside another on a
//! common base, each led to its value.

use super::*;

/// The width in points, at the default size, of the line that edges a bare marker and of the
/// leaders.
const EDGE: f32 = 0.5;
/// The least two labels' middles are apart in a block, in points at the default size: a line of
/// their text, closer than rows are.
pub(super) const LINE: f32 = 12.0;

/// The row of the sizes `entries` of the point layer `l` at 1:`scale`: the largest marker first,
/// each with its side.
pub(super) fn block<'a>(l: &'a rustgis_map::Layer, entries: Vec<LegendEntry>, scale: f64) -> LegendRow<'a> {
    let mut block: Vec<(LegendEntry, f32)> = entries
        .into_iter()
        .map(|en| {
            let side = point_side(l, &en.symbol, row_strokes(l, &en), scale);
            (en, side)
        })
        .collect();
    // The entries list the smallest value first. The sort is stable, so reversed before it, markers
    // of one size are labelled from the largest value down, as the others are.
    block.reverse();
    block.sort_by(|a, b| b.1.total_cmp(&a.1));
    LegendRow::Sizes(l, block)
}

/// Where a block's parts go, in points from its top, its labels' lines `line` high, its
/// markers `sides` across, the largest first: the base they stand on, each label's middle, and the
/// block's height. A label is level with the top of its marker, or a line under the label above
/// where the tops are closer than that.
pub(super) fn places(sides: &[f32], line: f32) -> (f32, Vec<f32>, f32) {
    let base = line / 2.0 + sides.first().copied().unwrap_or(0.0);
    let mut above = f32::NEG_INFINITY;
    let middles: Vec<f32> = sides
        .iter()
        .map(|&side| {
            above = (base - side).max(above + line);
            above
        })
        .collect();
    let height = middles.last().map_or(base, |&m| (m + line / 2.0).max(base));
    (base, middles, height)
}

/// Draws a block ([`block`]) of the layer `l` from `y` down: its markers in the column of swatches
/// `column` pixels wide from `x`, over one another from the largest, composited as one when the
/// layer is see-through (`opacity`); then each one's leader, from its top to its label at
/// `text_x`. A marker with no edge of its own gets one in the legend's `ink`, or nested ones of
/// one fill couldn't be told apart. `size` times the default, `ppp` pixels a point.
pub(super) fn draw(
    pm: &mut Canvas,
    (x, y, column): (f32, f32, f32),
    (l, block): (&rustgis_map::Layer, &[(LegendEntry, f32)]),
    (opacity, scale): (f32, f64),
    (size, ppp): (f32, f32),
    (text_x, ink): (f32, Rgba),
) {
    let sides: Vec<f32> = block.iter().map(|(_, side)| *side).collect();
    let (base, middles, height) = places(&sides, LINE * size);
    let (cx, base) = (x + column / 2.0, y + base * ppp);
    let k = l.size_factor(scale);
    // Room round each marker's box for an edge it didn't have.
    let room = EDGE * ppp;
    let widest = sides.first().map_or(0.0, |side| side * ppp) + 2.0 * room;
    let markers = |c: &mut Canvas, (left, top): (f32, f32)| {
        for (en, side) in block {
            // A marker sized zero has no ink to edge or to draw.
            if *side <= 0.0 {
                continue;
            }
            let strokes = row_strokes(l, en);
            let mut symbol = en.symbol;
            if point_marks::plain(strokes, 0.0) && (symbol.stroke.a() == 0 || symbol.stroke_width <= 0.0) && k > 0.0 {
                (symbol.stroke, symbol.stroke_width) = (ink, EDGE / k);
            }
            let across = side * ppp + 2.0 * room;
            let cell = (cx - across / 2.0 - left, base - side * ppp - room - top, across, across);
            point_swatch(c, cell, (&symbol, strokes), 1.0, ppp * k);
        }
    };
    if opacity >= 0.999 {
        markers(pm, (0.0, 0.0));
    } else {
        composited(pm, (cx - widest / 2.0, y, widest, height * ppp), opacity, markers);
    }
    let stroke = Stroke { width: EDGE * size * ppp, ..Stroke::default() };
    for ((en, side), middle) in block.iter().zip(middles) {
        let (top, middle) = (base - side * ppp, y + middle * ppp);
        let mut leader = PathBuilder::new();
        leader.move_to(cx, top);
        // Level to the column's edge, then to a label pushed down.
        if middle - top > 0.01 {
            leader.line_to(x + column, top);
        }
        leader.line_to(text_x - 2.0 * size * ppp, middle);
        if let Some(path) = leader.finish() {
            pm.stroke_path(&path, &paint(ink, 1.0), &stroke, Transform::identity(), None);
        }
        text::text_at(pm, &en.label, text_x, middle, LEGEND_LABEL_PT * size * 1.33 * ppp, ink, false, text::Align::Left, false);
    }
}

#[cfg(test)]
mod tests;
