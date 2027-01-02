//! A stroke whose width changes along its line ([`LineStroke::taper`]), by the distance along it:
//! tiny-skia strokes at one width, so the stroke's shape is made here and filled, one path however
//! many bends it has. Where it crosses itself it covers once, and a PDF or SVG keeps it a vector.
//!
//! [`LineStroke::taper`]: rustgis_map::LineStroke::taper

use crate::line_gradient::{Along, At};
use crate::{Canvas, MIN_STROKE_PX, paint};
use rustgis_map::{LineTaper, Rgba};
use tiny_skia::{FillRule, LineCap, LineJoin, Path, PathBuilder, Stroke, Transform};

/// How far, in pixels, the sides of a round join or cap may stray from its circle.
const ROUND_WITHIN: f32 = 0.1;

/// The widths a taper is drawn with at a line's start and end, in pixels: as any line's, no
/// thinner than [`MIN_STROKE_PX`].
pub(crate) fn widths(t: LineTaper, ppp: f32) -> (f32, f32) {
    let px = |w: f32| (w * ppp).max(MIN_STROKE_PX);
    (px(t.from), px(t.to))
}

/// Draws `along` in `c`, its width going from `widths`' first to its second, with `stroke`'s caps
/// and joins, `shift` pixels to the right of its direction, dashed in `dash` pixels.
pub(crate) fn draw(pm: &mut Canvas, along: &Along, c: Rgba, widths: (f32, f32), stroke: &Stroke, dash: Option<&[f32]>, shift: f32) {
    if let Some(shape) = outline(&along.ink(dash, shift), widths, stroke) {
        pm.fill_path(&shape, &paint(c, 1.0), FillRule::Winding, Transform::identity(), None);
    }
}

/// The shape of `lines` stroked from `widths`' first to its second: every piece of it runs the
/// same way round, so filled by winding, pieces that overlap are one.
pub(crate) fn outline(lines: &[Vec<At>], widths: (f32, f32), stroke: &Stroke) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let half = |p: &At| (widths.0 + (widths.1 - widths.0) * p.2) / 2.0;
    for line in lines {
        // Each stretch with a direction, and the unit one it goes in.
        let stretches = line.windows(2).filter_map(|w| {
            let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
            let long = dx.hypot(dy);
            (long > 0.0 && long.is_finite()).then(|| (&w[0], &w[1], (dx / long, dy / long)))
        });
        let mut last: Option<(&At, (f32, f32))> = None;
        for (a, b, d) in stretches {
            match last {
                Some((_, was)) => join(&mut pb, a, half(a), was, d, stroke),
                None => cap(&mut pb, a, half(a), (-d.0, -d.1), stroke.line_cap),
            }
            let (n, r, s) = ((-d.1, d.0), half(a), half(b));
            polygon(
                &mut pb,
                [
                    (a.0 + n.0 * r, a.1 + n.1 * r),
                    (b.0 + n.0 * s, b.1 + n.1 * s),
                    (b.0 - n.0 * s, b.1 - n.1 * s),
                    (a.0 - n.0 * r, a.1 - n.1 * r),
                ],
            );
            last = Some((b, d));
        }
        match (last, line.first()) {
            (Some((z, d)), _) => cap(&mut pb, z, half(z), d, stroke.line_cap),
            // A dash of no length is its caps.
            (None, Some(p)) if line.len() > 1 => {
                [(-1.0, 0.0), (1.0, 0.0)].into_iter().for_each(|d| cap(&mut pb, p, half(p), d, stroke.line_cap));
            }
            _ => {}
        }
    }
    pb.finish()
}

fn polygon(pb: &mut PathBuilder, points: impl IntoIterator<Item = (f32, f32)>) {
    for (i, (x, y)) in points.into_iter().enumerate() {
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    pb.close();
}

/// The end of a line at `p`, going the way `d` and `r` pixels wide to each side.
fn cap(pb: &mut PathBuilder, p: &At, r: f32, d: (f32, f32), kind: LineCap) {
    let side = (-d.1 * r, d.0 * r);
    match kind {
        LineCap::Butt => {}
        LineCap::Square => {
            let on = (p.0 + d.0 * r, p.1 + d.1 * r);
            polygon(
                pb,
                [
                    (p.0 + side.0, p.1 + side.1),
                    (on.0 + side.0, on.1 + side.1),
                    (on.0 - side.0, on.1 - side.1),
                    (p.0 - side.0, p.1 - side.1),
                ],
            );
        }
        LineCap::Round => polygon(pb, round(side, -std::f32::consts::PI, r).map(|(x, y)| (p.0 + x, p.1 + y))),
    }
}

/// What a bend at `p`, from the way `was` to the way `d`, leaves open on its outer side.
fn join(pb: &mut PathBuilder, p: &At, r: f32, was: (f32, f32), d: (f32, f32), stroke: &Stroke) {
    let (cross, dot) = (was.0 * d.1 - was.1 * d.0, was.0 * d.0 + was.1 * d.1);
    let turn = cross.atan2(dot);
    // Nothing that shows.
    if turn.abs() * r < 0.01 {
        return;
    }
    // The outer side: the left of a turn to the right (y grows downwards).
    let out = if turn > 0.0 { -r } else { r };
    let (a, b) = ((-was.1 * out, was.0 * out), (-d.1 * out, d.0 * out));
    let mut points = vec![(0.0, 0.0)];
    match stroke.line_join {
        LineJoin::Round => points.extend(round(a, turn, r)),
        // As far as the limit, as a stroke of one width; past it, cut off.
        LineJoin::Miter | LineJoin::MiterClip if 2.0 <= stroke.miter_limit * stroke.miter_limit * (1.0 + dot) => {
            points.extend([a, ((a.0 + b.0) / (1.0 + dot), (a.1 + b.1) / (1.0 + dot)), b]);
        }
        _ => points.extend([a, b]),
    }
    // Round the way the stretches go.
    if turn > 0.0 {
        points.reverse();
    }
    polygon(pb, points.into_iter().map(|(x, y)| (p.0 + x, p.1 + y)));
}

/// The places from `from`, `r` from the middle, `turn` radians on round it.
fn round(from: (f32, f32), turn: f32, r: f32) -> impl Iterator<Item = (f32, f32)> {
    let step = 2.0 * (1.0 - ROUND_WITHIN / r.max(ROUND_WITHIN)).acos();
    let steps = (turn.abs() / step).ceil().clamp(1.0, 256.0);
    (0..=steps as u32).map(move |k| {
        let (sin, cos) = (turn * k as f32 / steps).sin_cos();
        (from.0 * cos - from.1 * sin, from.0 * sin + from.1 * cos)
    })
}

#[cfg(test)]
mod tests;
