//! A vector layer's drop shadow (#3734): cast from what the layer drew, offset, blurred and
//! tinted, and drawn just beneath it, so the layer's opacity, blend and mask apply to the two
//! together. Labels are drawn apart from the layer, and cast none.
//!
//! On pixels the shadow goes under the layer's pixels. On a recording (a vector PDF or SVG) the
//! layer's drawing is drawn back onto pixels to cast it, and the shadow is kept as a picture
//! beneath the layer's vectors, which stay vectors, at the canvas's resolution.
//!
//! Memory: the shadow is a picture the size of the frame, and the blur works on the alpha of the
//! part of it the shadow reaches (4 bytes a pixel); a recording adds the picture its drawing is
//! drawn back onto. So a layer with a shadow holds up to about three frame-sized pictures more
//! while it is drawn, freed once it is placed.

use rustgis_map::effects::{Blend, DropShadow};
use tiny_skia::{BlendMode, FilterQuality, Pixmap, PixmapPaint, PremultipliedColorU8, Transform};

use crate::canvas::Canvas;

/// Draws `s`'s shadow under what `target` holds, `ppp` pixels to a point. False when the
/// pictures it needs can't be allocated (the layer is then left without it); true otherwise,
/// a shadow that wouldn't show (nothing drawn, no opacity) included.
pub(crate) fn under(target: &mut Canvas, s: &DropShadow, ppp: f32) -> bool {
    if !target.is_recording() {
        let shadow = match cast(target.pixels(), s, ppp) {
            Cast::Shadow(p) => p,
            Cast::Nothing => return true,
            Cast::NoMemory => return false,
        };
        let beneath = PixmapPaint { blend_mode: BlendMode::DestinationOver, ..PixmapPaint::default() };
        target.pixels().draw_pixmap(0, 0, shadow.as_ref(), &beneath, Transform::identity(), None);
        return true;
    }
    let Some(drawn) = target.replayed() else { return false };
    let shadow = match cast(&drawn, s, ppp) {
        Cast::Shadow(p) => p,
        Cast::Nothing => return true,
        Cast::NoMemory => return false,
    };
    drop(drawn);
    let Some(mut both) = Canvas::recording(target.width(), target.height()) else { return false };
    // Kept as a picture cropped to the shadow, before the layer's vectors.
    *both.pixels() = shadow;
    let layer = std::mem::replace(target, both);
    target.place(layer, Transform::identity(), 1.0, Blend::Normal, None);
    true
}

/// What [`cast`] makes.
pub(crate) enum Cast {
    Shadow(Pixmap),
    /// Nothing drawn, or a shadow with no opacity.
    Nothing,
    NoMemory,
}

/// The shadow `drawn` (a layer's picture) casts, on a transparent picture of its size: its alpha
/// moved by the offset, blurred over the blur and painted in the shadow's colour at its opacity,
/// `ppp` pixels to a point. Settings out of range (a file edited by hand) are drawn held to it
/// ([`DropShadow::drawn`]).
pub(crate) fn cast(drawn: &Pixmap, s: &DropShadow, ppp: f32) -> Cast {
    let s = s.drawn();
    let [r, g, b, a] = s.color.0;
    let strength = s.opacity as f32 * f32::from(a) / 255.0;
    if strength <= 0.0 {
        return Cast::Nothing;
    }
    let Some(mut out) = Pixmap::new(drawn.width(), drawn.height()) else { return Cast::NoMemory };
    let moved = Transform::from_translate(s.dx as f32 * ppp, s.dy as f32 * ppp);
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    out.draw_pixmap(0, 0, drawn.as_ref(), &paint, moved, None);
    let Some((x0, y0, x1, y1)) = drawn_bounds(&out) else { return Cast::Nothing };
    // The blur's three box passes spread 3 × (radius / 3, at least 1) cells each way (see
    // `gradient_fill::blur`): the alpha is worked on that far past what was drawn, the rest
    // staying clear.
    let radius = (s.blur as f32 * ppp).round().max(0.0) as usize;
    let spread = if radius > 0 { 3 * (radius / 3).max(1) + 1 } else { 0 };
    let w = out.width() as usize;
    let (x0, y0) = (x0.saturating_sub(spread), y0.saturating_sub(spread));
    let x1 = x1.saturating_add(spread).min(w - 1);
    let y1 = y1.saturating_add(spread).min(out.height() as usize - 1);
    let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
    let mut alpha: Vec<f32> = Vec::new();
    if bw.checked_mul(bh).is_none_or(|n| alpha.try_reserve_exact(n).is_err()) {
        return Cast::NoMemory;
    }
    for row in out.pixels().chunks_exact(w).skip(y0).take(bh) {
        alpha.extend(row.get(x0..=x1).unwrap_or_default().iter().map(|p| f32::from(p.alpha()) / 255.0));
    }
    // A frame stopped meanwhile is no frame (see `cancel`): the blur isn't worth working out.
    if crate::cancel::requested() {
        return Cast::Nothing;
    }
    if radius > 0 {
        crate::gradient_fill::blur(&mut alpha, bw, bh, radius);
    }
    for (row, line) in out.pixels_mut().chunks_exact_mut(w).skip(y0).zip(alpha.chunks_exact(bw)) {
        for (p, v) in row.get_mut(x0..=x1).unwrap_or_default().iter_mut().zip(line) {
            let k = (v * strength).clamp(0.0, 1.0);
            let c = |ch: u8| (f32::from(ch) * k).round() as u8;
            *p = PremultipliedColorU8::from_rgba(c(r), c(g), c(b), (k * 255.0).round() as u8).unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
    Cast::Shadow(out)
}

/// The first and last column and row where `pm` isn't transparent; `None` if it is all clear.
fn drawn_bounds(pm: &Pixmap) -> Option<(usize, usize, usize, usize)> {
    let w = pm.width() as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (y, row) in pm.pixels().chunks_exact(w).enumerate() {
        let Some(first) = row.iter().position(|p| p.alpha() > 0) else { continue };
        let last = row.iter().rposition(|p| p.alpha() > 0).unwrap_or(first);
        (x0, x1) = (x0.min(first), x1.max(last));
        (y0, y1) = (y0.min(y), y);
    }
    (x0 <= x1).then_some((x0, y0, x1, y1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::{Color, Paint, PathBuilder, Rect};

    /// A 60 × 60 canvas with a black 20 × 20 square at (20, 20).
    fn square_on(mut c: Canvas) -> Canvas {
        let mut paint = Paint::default();
        paint.set_color(Color::BLACK);
        c.fill_path(
            &PathBuilder::from_rect(Rect::from_xywh(20.0, 20.0, 20.0, 20.0).unwrap()),
            &paint,
            tiny_skia::FillRule::Winding,
            Transform::identity(),
            None,
        );
        c
    }

    fn alpha(pm: &Pixmap, x: u32, y: u32) -> u8 {
        pm.pixel(x, y).map_or(0, |p| p.alpha())
    }

    /// A shadow of 4 × 4 px down and right, 50% black.
    fn hard() -> DropShadow {
        DropShadow { dx: 4.0, dy: 4.0, blur: 0.0, opacity: 0.5, ..DropShadow::default() }
    }

    #[test]
    fn the_shadow_falls_only_on_the_side_of_its_offset() {
        let mut c = square_on(Canvas::new(60, 60).unwrap());
        assert!(under(&mut c, &hard(), 1.0));
        let pm = c.into_pixmap();
        // The square itself is unchanged, black and opaque.
        assert_eq!(pm.pixel(30, 30).map(|p| (p.red(), p.alpha())), Some((0, 255)));
        // Below and to the right of it: the shadow, half opaque.
        assert_eq!(alpha(&pm, 42, 30), 128);
        assert_eq!(alpha(&pm, 30, 42), 128);
        assert_eq!(alpha(&pm, 42, 42), 128);
        // Above and to its left: nothing.
        for (x, y) in [(18, 30), (30, 18), (18, 18), (42, 22), (22, 42)] {
            assert_eq!(alpha(&pm, x, y), 0, "at ({x}, {y})");
        }
    }

    #[test]
    fn a_blurred_shadow_has_a_soft_edge() {
        let s = DropShadow { blur: 6.0, ..hard() };
        let mut c = square_on(Canvas::new(60, 60).unwrap());
        assert!(under(&mut c, &s, 1.0));
        let pm = c.into_pixmap();
        // Across the shadow's right edge (x = 44 unblurred), on a row through its middle: falling
        // step by step from inside to outside, over several pixels, not at once.
        let across: Vec<u8> = (38..52).map(|x| alpha(&pm, x, 34)).collect();
        assert!(across.windows(2).all(|w| w[0] >= w[1]), "{across:?}");
        let between = across.iter().filter(|a| (1..127).contains(*a)).count();
        assert!(between >= 4, "a soft edge, {across:?}");
        assert!(across[0] > 100 && across[13] == 0, "{across:?}");
    }

    #[test]
    fn the_offset_is_in_points() {
        // At 2 pixels a point (a 144 dpi export), 4 points are 8 pixels.
        let mut c = square_on(Canvas::new(60, 60).unwrap());
        assert!(under(&mut c, &hard(), 2.0));
        let pm = c.into_pixmap();
        assert_eq!(alpha(&pm, 46, 30), 128);
        assert_eq!(alpha(&pm, 30, 46), 128);
        assert_eq!(alpha(&pm, 49, 30), 0);
    }

    #[test]
    fn no_shadow_without_opacity_and_none_from_nothing() {
        let mut c = square_on(Canvas::new(60, 60).unwrap());
        let before = c.pixmap().clone();
        assert!(under(&mut c, &DropShadow { opacity: 0.0, ..hard() }, 1.0));
        assert_eq!(c.pixmap().data(), before.data());
        let mut empty = Canvas::new(60, 60).unwrap();
        assert!(under(&mut empty, &hard(), 1.0));
        assert!(empty.pixmap().pixels().iter().all(|p| p.alpha() == 0));
    }

    #[test]
    fn a_recording_keeps_the_layer_as_vectors_over_one_picture() {
        let mut c = square_on(Canvas::recording(60, 60).unwrap());
        assert!(under(&mut c, &hard(), 1.0));
        let (_, _, items) = c.into_drawing().unwrap().finish();
        use crate::vector::Item;
        let [Item::Image(pic), Item::Group(layer)] = items.as_slice() else { panic!("a picture, then the layer") };
        assert!(matches!(layer.items.as_slice(), [Item::Fill { .. }]), "the square stays a path");
        // Cropped to the shadow: the square moved by 4 px, 20 px across.
        assert_eq!((pic.pixels.width, pic.pixels.height), (20, 20));
    }
}
