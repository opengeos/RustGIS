//! A vector layer's drop shadow (#3734): cast from what the layer drew, offset, blurred and
//! tinted, and drawn just beneath it, so the layer's opacity, blend and mask apply to the two
//! together. Labels are drawn apart from the layer, and cast none.
//!
//! On pixels the shadow goes under the layer's pixels. On a recording (a vector PDF or SVG) the
//! layer's drawing is drawn back onto the canvas's own pixels (empty once placed) to cast it, and
//! the shadow is kept as one picture beneath the layer's vectors, which stay vectors.
//!
//! Memory: the shadow is worked out over what the layer drew, moved and grown by the blur, as far
//! as the blur reaches past the canvas: an `f32` alpha grid (4 bytes a pixel) and the shadow's
//! picture, cut to the canvas (4 more). For a layer covering the whole frame that is about two
//! frame-sized pictures, held while the layer is drawn; each is reserved without aborting.

use rustgis_map::effects::DropShadow;
use tiny_skia::{BlendMode, IntSize, Pixmap, PixmapPaint, PremultipliedColorU8, Transform};

use crate::canvas::Canvas;

/// Draws `s`'s shadow under what `target` holds, `ppp` pixels to a point. False when the
/// pictures it needs can't be allocated (the layer is then left without it); true otherwise,
/// a shadow that wouldn't show (nothing drawn, no opacity, all of it off the canvas) included.
pub(crate) fn under(target: &mut Canvas, s: &DropShadow, ppp: f32) -> bool {
    let cast = if target.is_recording() {
        // `None`: a picture the replay needs couldn't be allocated.
        target.with_replayed(|drawn| cast(drawn, s, ppp)).unwrap_or(Cast::NoMemory)
    } else {
        cast(target.pixels(), s, ppp)
    };
    let (shadow, x, y) = match cast {
        Cast::Shadow { pixmap, x, y } => (pixmap, x, y),
        Cast::Nothing => return true,
        Cast::NoMemory => return false,
    };
    if target.is_recording() {
        target.keep_beneath(shadow.as_ref(), x, y);
    } else {
        let beneath = PixmapPaint { blend_mode: BlendMode::DestinationOver, ..PixmapPaint::default() };
        target.pixels().draw_pixmap(x, y, shadow.as_ref(), &beneath, Transform::identity(), None);
    }
    true
}

/// What [`cast`] makes.
pub(crate) enum Cast {
    /// The shadow's picture, to be drawn with its top left at (`x`, `y`) on the canvas.
    Shadow {
        pixmap: Pixmap,
        x: i32,
        y: i32,
    },
    /// Nothing drawn, a shadow with no opacity, or one wholly off the canvas.
    Nothing,
    NoMemory,
}

/// The shadow `drawn` (a layer's picture) casts: its alpha moved by the offset, blurred over the
/// blur and painted in the shadow's colour at its opacity, `ppp` pixels to a point, on a picture
/// cut to where it falls on the canvas. It is blurred before being cut, so a shadow moved off the
/// canvas still spreads back onto it. Settings out of range (a file edited by hand) are drawn held
/// to it ([`DropShadow::drawn`]).
pub(crate) fn cast(drawn: &Pixmap, s: &DropShadow, ppp: f32) -> Cast {
    let s = s.drawn();
    let [r, g, b, a] = s.color.0;
    let strength = s.opacity as f32 * f32::from(a) / 255.0;
    if strength <= 0.0 {
        return Cast::Nothing;
    }
    let Some((x0, y0, x1, y1)) = drawn_bounds(drawn) else { return Cast::Nothing };
    let (dx, dy) = (s.dx as f32 * ppp, s.dy as f32 * ppp);
    // The blur's three box passes spread 3 × (radius / 3, at least 1) cells each way (see
    // `gradient_fill::blur`).
    let radius = (s.blur as f32 * ppp).round().max(0.0) as usize;
    let spread = if radius > 0 { 3 * (radius / 3).max(1) + 1 } else { 0 } as i64;
    let (w, h) = (i64::from(drawn.width()), i64::from(drawn.height()));
    // The grid it is worked out on: what was drawn, moved (a pixel more each way for the step
    // between pixels) and grown by the spread, and no further past the canvas than the spread,
    // beyond which nothing blurs back onto it.
    let lo = |v: usize, d: f32| (v as f32 + d).floor() as i64 - 1 - spread;
    let hi = |v: usize, d: f32| (v as f32 + d).ceil() as i64 + 1 + spread;
    let (gx0, gy0) = (lo(x0, dx).max(-spread), lo(y0, dy).max(-spread));
    let (gx1, gy1) = (hi(x1, dx).min(w - 1 + spread), hi(y1, dy).min(h - 1 + spread));
    // Where it falls on the canvas.
    let (ox0, oy0, ox1, oy1) = (gx0.max(0), gy0.max(0), gx1.min(w - 1), gy1.min(h - 1));
    if ox0 > ox1 || oy0 > oy1 {
        return Cast::Nothing;
    }
    let (bw, bh) = ((gx1 - gx0 + 1) as usize, (gy1 - gy0 + 1) as usize);
    let mut alpha: Vec<f32> = Vec::new();
    // Past what memory allows (a large picture with a wide blur), it isn't worked out: the layer
    // is drawn without it, and that is said.
    if bw.checked_mul(bh).is_none_or(|n| n > grid_limit() || alpha.try_reserve_exact(n).is_err()) {
        return Cast::NoMemory;
    }
    // Each cell takes the drawn alpha the offset brings there, between the four pixels nearest.
    let px = drawn.pixels();
    let at = |x: i64, y: i64| {
        if (0..w).contains(&x) && (0..h).contains(&y) {
            px.get((y * w + x) as usize).map_or(0.0, |p| f32::from(p.alpha()) / 255.0)
        } else {
            0.0
        }
    };
    for gy in gy0..=gy1 {
        let sy = gy as f32 - dy;
        let (iy, fy) = (sy.floor() as i64, sy - sy.floor());
        for gx in gx0..=gx1 {
            let sx = gx as f32 - dx;
            let (ix, fx) = (sx.floor() as i64, sx - sx.floor());
            let top = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
            let bottom = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
            alpha.push(top * (1.0 - fy) + bottom * fy);
        }
    }
    // A frame stopped meanwhile is no frame (see `cancel`): the blur isn't worth working out.
    if crate::cancel::requested() {
        return Cast::Nothing;
    }
    if radius > 0 {
        crate::gradient_fill::blur(&mut alpha, bw, bh, radius);
    }
    // Cut further to the cells that show (an alpha that rounds above 0).
    let shows = |gx: i64, gy: i64| alpha.get(((gy - gy0) as usize) * bw + (gx - gx0) as usize).is_some_and(|v| v * strength * 255.0 >= 0.5);
    let rows: Vec<i64> = (oy0..=oy1).filter(|&y| (ox0..=ox1).any(|x| shows(x, y))).collect();
    let (Some(&oy0), Some(&oy1)) = (rows.first(), rows.last()) else { return Cast::Nothing };
    let cols = |x: i64| (oy0..=oy1).any(|y| shows(x, y));
    let (Some(ox0), Some(ox1)) = ((ox0..=ox1).find(|&x| cols(x)), (ox0..=ox1).rev().find(|&x| cols(x))) else { return Cast::Nothing };
    let (ow, oh) = ((ox1 - ox0 + 1) as u32, (oy1 - oy0 + 1) as u32);
    let Some(mut out) = try_pixmap(ow, oh) else { return Cast::NoMemory };
    let (skip_x, skip_y) = ((ox0 - gx0) as usize, (oy0 - gy0) as usize);
    for (row, line) in out.pixels_mut().chunks_exact_mut(ow as usize).zip(alpha.chunks_exact(bw).skip(skip_y)) {
        for (p, v) in row.iter_mut().zip(line.iter().skip(skip_x)) {
            let k = (v * strength).clamp(0.0, 1.0);
            let c = |ch: u8| (f32::from(ch) * k).round() as u8;
            *p = PremultipliedColorU8::from_rgba(c(r), c(g), c(b), (k * 255.0).round() as u8).unwrap_or(PremultipliedColorU8::TRANSPARENT);
        }
    }
    Cast::Shadow { pixmap: out, x: ox0 as i32, y: oy0 as i32 }
}

/// The cells of the grid a shadow is worked out on when the memory isn't known.
const GRID_FLOOR: usize = 1 << 24;

/// The cells a shadow's grid may hold, each an `f32` and a pixel of its picture (8 bytes), as the
/// memory left allows ([`rustgis_data::memory::planned`]).
fn grid_limit() -> usize {
    #[cfg(test)]
    if let Some(n) = GRID_LIMIT.with(std::cell::Cell::get) {
        return n;
    }
    rustgis_data::memory::planned(GRID_FLOOR, usize::MAX, 8)
}

#[cfg(test)]
thread_local! {
    /// The cells a shadow's grid may hold, set for a test.
    pub(crate) static GRID_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// A transparent `w` × `h` picture, reserved without aborting; `None` when it can't be.
pub(crate) fn try_pixmap(w: u32, h: u32) -> Option<Pixmap> {
    let size = IntSize::from_wh(w, h)?;
    let n = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let mut data = Vec::new();
    data.try_reserve_exact(n).ok()?;
    data.resize(n, 0);
    Pixmap::from_vec(data, size)
}

/// An empty `w` × `h` mask, reserved without aborting; `None` when it can't be.
pub(crate) fn try_mask(w: u32, h: u32) -> Option<tiny_skia::Mask> {
    let size = IntSize::from_wh(w, h)?;
    let n = (w as usize).checked_mul(h as usize)?;
    let mut data = Vec::new();
    data.try_reserve_exact(n).ok()?;
    data.resize(n, 0);
    tiny_skia::Mask::from_vec(data, size)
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

    /// A drop shadow that shows nothing (no opacity, or a colour with no alpha) draws the layer as
    /// one without a shadow: the same pixels, the same items in a recording, and nothing said.
    #[test]
    fn an_invisible_shadow_draws_as_none() {
        use rustgis_data::{Coord, Dataset, Geometry, GeometryType};
        use rustgis_map::{Basemap, Camera, Map, Rgba};
        let mut map = Map::new("Map");
        map.basemap = Basemap::Blank;
        map.graticule = false;
        let mut squares = Dataset::new("squares", GeometryType::Polygon, Vec::new());
        let ring = [(0.0, 0.0), (0.01, 0.0), (0.01, 0.01), (0.0, 0.01), (0.0, 0.0)];
        let ring: Vec<Coord> = ring.iter().map(|&(x, y)| rustgis_geom::lonlat_to_merc(Coord::new(x, y))).collect();
        squares.push(Some(Geometry::Polygon(vec![vec![ring]])), Vec::new());
        let id = map.add_dataset(squares);
        let camera = Camera { center: rustgis_geom::lonlat_to_merc(Coord::new(0.005, 0.005)), res: 20.0, bearing: 0.0, pitch: 0.0 };
        let view = crate::View { width: 120.0, height: 100.0, pixels_per_point: 1.0, camera, sky: false };
        // The kinds of what a recording holds, groups with what is in them.
        fn shape(items: &[crate::vector::Item]) -> String {
            use crate::vector::Item;
            items
                .iter()
                .map(|i| match i {
                    Item::Fill { .. } => "fill".to_string(),
                    Item::Stroke { .. } => "stroke".to_string(),
                    Item::Glyphs(_) => "glyphs".to_string(),
                    Item::Image(_) => "image".to_string(),
                    Item::Group(g) => format!("group({})", shape(&g.items)),
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        let mut draw = |shadow: Option<DropShadow>| {
            map.layer_mut(id).unwrap().shadow = shadow;
            let pixels = crate::render_pixmap(&mut map, &view).unwrap();
            let recorded = shape(&crate::render_drawing(&mut map, &view).unwrap().finish().2);
            (pixels.data().to_vec(), recorded)
        };
        let plain = draw(None);
        crate::approximations::take();
        for invisible in
            [DropShadow { opacity: 0.0, ..DropShadow::default() }, DropShadow { color: Rgba([0, 0, 0, 0]), ..DropShadow::default() }]
        {
            let (pixels, recorded) = draw(Some(invisible));
            assert_eq!(recorded, plain.1, "{invisible:?}");
            assert!(pixels == plain.0, "{invisible:?}");
            assert!(crate::approximations::take().is_empty());
        }
        // A shadow that shows does change both.
        let shown = draw(Some(DropShadow::default()));
        assert!(shown.0 != plain.0 && shown.1 != plain.1, "{} / {}", shown.1, plain.1);
    }

    /// A shadow moved wholly off the canvas still blurs back onto it; a hard one moved off draws
    /// nothing.
    #[test]
    fn a_shadow_moved_off_the_canvas_blurs_back_onto_it() {
        let mut c = Canvas::new(60, 60).unwrap();
        let mut paint = Paint::default();
        paint.set_color(Color::BLACK);
        let edge = PathBuilder::from_rect(Rect::from_xywh(58.0, 20.0, 2.0, 20.0).unwrap());
        c.fill_path(&edge, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        let soft = DropShadow { dx: 4.0, dy: 0.0, blur: 6.0, opacity: 1.0, ..DropShadow::default() };
        let pm = cast(c.pixels(), &soft, 1.0);
        let Cast::Shadow { pixmap, x, y } = pm else { panic!("a shadow spread back onto the canvas") };
        assert!(x > 40 && y >= 0 && x + pixmap.width() as i32 == 60, "cut to the canvas: {x}, {y}");
        let on_canvas_left_of_the_bar = pixmap.pixel(57 - x as u32, 30 - y as u32).map_or(0, |p| p.alpha());
        assert!(on_canvas_left_of_the_bar > 0, "the blur spreads it back");
        let hard = DropShadow { blur: 0.0, ..soft };
        assert!(matches!(cast(c.pixels(), &hard, 1.0), Cast::Nothing));
    }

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

    /// A grid past the memory planned for it isn't worked out: the layer is left as drawn, and
    /// `under` says the shadow is left out.
    #[test]
    fn a_grid_past_the_memory_planned_casts_no_shadow() {
        let mut c = square_on(Canvas::new(60, 60).unwrap());
        let before = c.pixmap().clone();
        GRID_LIMIT.with(|l| l.set(Some(100)));
        let left_out = !under(&mut c, &hard(), 1.0);
        GRID_LIMIT.with(|l| l.set(None));
        assert!(left_out);
        assert_eq!(c.pixmap().data(), before.data());
        assert!(under(&mut c, &hard(), 1.0), "within it, it is cast");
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
        let [Item::Image(pic), Item::Fill { .. }] = items.as_slice() else { panic!("a picture, then the square as a path") };
        // Cropped to the shadow: the square moved by 4 px, 20 px across.
        assert_eq!((pic.pixels.width, pic.pixels.height), (20, 20));
    }
}
