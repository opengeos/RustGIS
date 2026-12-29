//! A legend's line rows drawn straight rather than as a zigzag (#3736).

use super::*;
use rustgis_map::LineStroke;
use rustgis_map::layout::{LayerPatches, LegendLinePatch, LegendPatch, LegendPatches, PatchForm};

const RED: Rgba = Rgba::rgb(255, 0, 0);
const BLUE: Rgba = Rgba::rgb(0, 0, 255);

/// A line layer in one blue line 2 points wide, stacked `strokes` over it.
fn blue_line(strokes: &[LineStroke]) -> Map {
    let s = rustgis_map::Symbol { stroke: BLUE, stroke_width: 2.0, ..rustgis_map::Symbol::default_for(GeometryType::Polyline, 0) };
    shape_legend_map(GeometryType::Polyline, |l| {
        l.renderer = rustgis_map::Renderer::Single(s);
        l.line_strokes = strokes.to_vec();
    })
}

/// The legend of `map` with `patches` at 4 pixels a point on white, its patches 40 by 9 points and
/// its line rows drawn as `line`: its row is 60 pixels tall from the top, its patch's column 160 wide.
fn drawn(map: &Map, line: LegendLinePatch, patches: &LegendPatches) -> Pixmap {
    let mut pm = Pixmap::new(1200, 1200).unwrap();
    pm.fill(tiny_skia::Color::WHITE);
    let opts = LegendOptions { patches, patch: Patch { line, ..Patch::new(40.0, 9.0) }, ..opts(false) };
    crate::canvas::with_canvas(&mut pm, |c| legend(c, Rect::from_xywh(0.0, 0.0, 1200.0, 1200.0).unwrap(), map, ("", 1), None, opts, 4.0));
    pm
}

/// `patch` for the line layer.
fn of_line(patch: LegendPatch) -> LegendPatches {
    let mut p = LegendPatches::default();
    p.by_layer.insert("shapes".into(), LayerPatches::Layer(patch));
    p
}

/// The rows, and the columns, of pixels with ink near `c`, as runs from their first to their last.
fn runs(pm: &Pixmap, c: Rgba) -> (Vec<(u32, u32)>, Vec<(u32, u32)>) {
    let of = |on: &dyn Fn(u32) -> bool| {
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for i in (0..160).filter(|&i| on(i)) {
            match runs.last_mut() {
                Some(run) if run.1 + 1 == i => run.1 = i,
                _ => runs.push((i, i)),
            }
        }
        runs
    };
    (of(&|y| inked(pm, 0..160, y..y + 1, c) > 0), of(&|x| inked(pm, x..x + 1, 0..60, c) > 0))
}

#[test]
fn a_straight_line_row_is_one_band_across_the_patch_at_its_middle() {
    let map = blue_line(&[]);
    // 2 points wide (8 px) at the middle of the row, as wide as the patch.
    let straight = drawn(&map, LegendLinePatch::Straight, &LegendPatches::NONE);
    assert_eq!(runs(&straight, BLUE), (vec![(26, 33)], vec![(0, 159)]));
    // The zigzag, the default, bends over most of the patch's 36 pixels.
    let zigzag = drawn(&map, LegendLinePatch::default(), &LegendPatches::NONE);
    let (rows, _) = runs(&zigzag, BLUE);
    assert!(rows.len() == 1 && rows[0].1 - rows[0].0 > 20, "{rows:?}");
}

#[test]
fn a_straight_line_row_keeps_its_strokes_dashes_and_offsets() {
    // Two lines a point (4 px) wide, 3 points to either side of the middle (30).
    let beside = [LineStroke { offset: -3.0, ..plain_stroke(RED, 1.0) }, LineStroke { offset: 3.0, ..plain_stroke(RED, 1.0) }];
    let (rows, columns) = runs(&drawn(&blue_line(&beside), LegendLinePatch::Straight, &LegendPatches::NONE), RED);
    assert_eq!((rows, columns), (vec![(16, 19), (40, 43)], vec![(0, 159)]));
    // Dashes of 8 points and gaps of 4, from the left: 32 pixels every 48, all the same, and round
    // ends half the line's width (4 pixels) past each.
    let dash = rustgis_map::symbology::Dash::new(&[8.0, 4.0]);
    let dashed = [plain_stroke(BLUE, 4.0), LineStroke { dash, ..plain_stroke(RED, 2.0) }];
    let pm = drawn(&blue_line(&dashed), LegendLinePatch::Straight, &LegendPatches::NONE);
    assert_eq!(runs(&pm, RED), (vec![(26, 33)], vec![(0, 35), (44, 83), (92, 131), (140, 159)]));
    // Its casing under it, whole.
    assert_eq!(runs(&pm, BLUE), (vec![(22, 37)], vec![(0, 159)]));
}

/// A line marked at its vertices alone shows its marks on a straight row as on a zigzag.
#[test]
fn a_straight_line_row_keeps_the_marks_at_its_vertices() {
    // Squares 4 points across, clear of the row's left edge or not.
    let columns = |at: rustgis_map::Placements| {
        let markers = Some(rustgis_map::LineMarkers {
            mark: rustgis_map::LineMark::Marker(rustgis_map::Marker::Square),
            size: 4.0,
            at,
            ..Default::default()
        });
        let map = blue_line(&[LineStroke { markers, ..plain_stroke(RED, 0.0) }]);
        [LegendLinePatch::Straight, LegendLinePatch::Zigzag].map(|line| runs(&drawn(&map, line, &LegendPatches::NONE), RED).1.len())
    };
    assert_eq!(columns(rustgis_map::Placements::VERTICES), [3, 3]);
    assert_eq!(columns(rustgis_map::Placements::INNER_VERTICES), [1, 1]);
}

#[test]
fn a_patch_drawn_as_a_line_is_straight_too_and_boxes_and_areas_do_not_change() {
    let patch = |shape: PatchForm| {
        let mut p = LegendPatches::default();
        p.by_layer
            .insert("shapes".into(), LayerPatches::Layer(LegendPatch { shape: Some(shape), outline: Some(RED), ..Default::default() }));
        p
    };
    let area = shape_legend_map(GeometryType::Polygon, |_| {});
    let line = blue_line(&[plain_stroke(BLUE, 2.0)]);
    for map in [&area, &line] {
        let (rows, columns) = runs(&drawn(map, LegendLinePatch::Straight, &patch(PatchForm::Line)), RED);
        assert_eq!((rows.len(), columns), (1, vec![(0, 159)]));
        assert!(rows[0].1 - rows[0].0 < 10, "{rows:?}");
        let boxed = |line| drawn(map, line, &patch(PatchForm::Box));
        assert!(boxed(LegendLinePatch::Straight).data() == boxed(LegendLinePatch::Zigzag).data(), "a box");
    }
    let own = |line| drawn(&area, line, &LegendPatches::NONE);
    assert!(own(LegendLinePatch::Straight).data() == own(LegendLinePatch::Zigzag).data(), "an area");
}

/// See-through, or with a drop shadow, a row is drawn in a picture of its own: straight there too,
/// its row still cutting what reaches past it.
#[test]
fn a_straight_line_row_drawn_in_a_picture_stays_in_its_row() {
    for (strokes, colour) in [(vec![], BLUE), (vec![plain_stroke(RED, 2.0)], RED)] {
        let mut map = blue_line(&strokes);
        map.layers[0].shadow =
            Some(rustgis_map::effects::DropShadow { dx: 0.0, dy: 4.0, blur: 0.0, color: Rgba::rgb(0, 160, 0), opacity: 1.0 });
        let pm = drawn(&map, LegendLinePatch::Straight, &LegendPatches::NONE);
        assert_eq!(runs(&pm, colour), (vec![(26, 33)], vec![(0, 159)]));
        assert_eq!(runs(&pm, Rgba::rgb(0, 160, 0)).0, vec![(42, 49)], "its shadow");
        // 20 points wide in a row of 15: cut at the row, 60 pixels tall.
        let wide = blue_line(&[plain_stroke(RED, 20.0)]);
        assert_eq!(runs(&drawn(&wide, LegendLinePatch::Straight, &LegendPatches::NONE), RED).0, vec![(0, 59)]);
    }
}

/// A patch's width draws a dashed line larger as a whole, so the gaps its round ends close up stay
/// open; a width of 0, a hairline, keeps its dashes too.
#[test]
fn a_patchs_width_keeps_a_dashed_lines_gaps() {
    let dash = rustgis_map::symbology::Dash::new(&[4.0, 3.0]);
    let map = blue_line(&[LineStroke { dash, ..plain_stroke(RED, 2.0) }]);
    let columns = |width: f64| {
        let patch = of_line(LegendPatch { width: Some(width), ..Default::default() });
        runs(&drawn(&map, LegendLinePatch::Straight, &patch), RED)
    };
    // Dashes of 6 points and gaps of 4.5, a round end 1.5 points past each: 1.5 (6 pixels) left.
    assert_eq!(columns(3.0), (vec![(24, 35)], vec![(0, 29), (36, 71), (78, 113), (120, 155)]));
    // Smaller, 2 and 1.5, with ends of half a point: half a point (2 pixels) left.
    assert_eq!(columns(1.0).1.len(), 12);
    // Half a pixel wide over the two rows at its middle, each a quarter red where it is whole;
    // dashed, nearly a third of it is gaps, a pixel each.
    let patch = of_line(LegendPatch { width: Some(0.0), ..Default::default() });
    let whole = |map: &Map| {
        let pm = drawn(map, LegendLinePatch::Straight, &patch);
        let green = |x: u32| pm.pixel(x, 30).unwrap().green();
        ((8..152).filter(|&x| green(x) < 200).count(), (8..152).filter(|&x| green(x) < 255).count())
    };
    assert_eq!(whole(&blue_line(&[plain_stroke(RED, 2.0)])), (144, 144));
    let (dark, touched) = whole(&map);
    assert!(dark < 120 && touched > dark, "{dark} and {touched} of 144");
}

/// The strokes beside one another move apart as they grow, as far as the row's top and bottom.
#[test]
fn a_patchs_width_scales_the_strokes_offsets_within_the_row() {
    let beside = |offset: f32| blue_line(&[-offset, offset].map(|offset| LineStroke { offset, ..plain_stroke(RED, 1.0) }));
    let rows = |offset: f32, width: f64| {
        let patch = of_line(LegendPatch { width: Some(width), ..Default::default() });
        runs(&drawn(&beside(offset), LegendLinePatch::Straight, &patch), RED).0
    };
    // Each 2 points (8 pixels) wide, 2 points off the middle at 30: 2 points between them.
    assert_eq!(rows(1.0, 2.0), [(18, 25), (34, 41)]);
    // Three times as far would be out of the row, 60 pixels tall: they stop at its edges, whole.
    assert_eq!(rows(3.0, 3.0), [(0, 11), (48, 59)]);
    // One the layer itself draws past its row is no further in or out for it.
    assert_eq!(rows(7.0, 2.0), [(0, 5), (54, 59)]);
    // Within a zigzag's bends too.
    let patch = of_line(LegendPatch { width: Some(2.0), ..Default::default() });
    let pm = drawn(&beside(3.0), LegendLinePatch::Zigzag, &patch);
    let cut = |y: u32| inked(&pm, 0..160, y..y + 1, RED);
    assert!(cut(0) < 12 && cut(59) < 12, "{} and {}", cut(0), cut(59));
}

/// A line drawn as a box keeps its strokes round it: a halo as wide as the row hides none of them.
#[test]
fn a_line_drawn_as_a_box_keeps_its_strokes_round_it() {
    let boxed = |fill: Option<Rgba>| of_line(LegendPatch { shape: Some(PatchForm::Box), fill, ..Default::default() });
    let white = Rgba::rgb(255, 255, 255);
    let halo = blue_line(&[plain_stroke(white, 4.0), plain_stroke(RED, 2.0)]);
    let green = Rgba::rgb(0, 160, 0);
    for fill in [None, Some(green)] {
        let pm = drawn(&halo, LegendLinePatch::Zigzag, &boxed(fill));
        // The patch is 36 pixels tall in the row's 60, its line 8 wide on its edge.
        assert_eq!(runs(&pm, RED), (vec![(8, 51)], vec![(0, 159)]), "{fill:?}");
        assert_eq!(inked(&pm, 80..81, 30..31, fill.unwrap_or(white)), 1, "{fill:?}");
        // Clear of its colour inside: its halo over the fill, half of it past the line.
        assert_eq!(inked(&pm, 20..140, 21..39, fill.unwrap_or(white)), 120 * 18, "{fill:?}");
        assert_eq!(inked(&pm, 20..140, 17..19, white), 240, "{fill:?}");
        assert_eq!(runs(&pm, BLUE).0, [], "{fill:?}");
    }
    // Its dashes go round it: gaps along its top, the 24 pixels its line covers there.
    let dash = rustgis_map::symbology::Dash::new(&[8.0, 6.0]);
    let map = blue_line(&[LineStroke { dash, ..plain_stroke(RED, 2.0) }]);
    let pm = drawn(&map, LegendLinePatch::Zigzag, &boxed(None));
    let along: Vec<bool> = (0..160).map(|x| inked(&pm, x..x + 1, 12..13, RED) == 1).collect();
    assert!(along.windows(2).filter(|w| w[0] != w[1]).count() >= 4, "{along:?}");
    // Each patch shape of the legend is drawn round, closed, inside the row.
    for shape in rustgis_map::layout::LegendPatchShape::ALL {
        let mut pm = Pixmap::new(400, 400).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let patches = boxed(None);
        let opts = LegendOptions { patches: &patches, patch: Patch { shape, ..Patch::new(40.0, 9.0) }, ..opts(false) };
        let map = blue_line(&[LineStroke { cap: rustgis_map::LineCap::Butt, ..plain_stroke(RED, 2.0) }]);
        crate::canvas::with_canvas(&mut pm, |c| {
            legend(c, Rect::from_xywh(0.0, 0.0, 400.0, 400.0).unwrap(), &map, ("", 1), None, opts, 4.0)
        });
        // Along its top, across the middle where its ends meet, no gap.
        assert_eq!(inked(&pm, 78..83, 10..14, RED), 20, "{shape:?}");
        assert_eq!(runs(&pm, RED).0, [(8, 51)], "{shape:?}");
    }
}

/// A stroke of no width, which the map doesn't draw, isn't drawn in the legend whatever the patch's
/// width, which goes to the hash marks beside it.
#[test]
fn a_stroke_of_no_width_stays_undrawn_beside_marks() {
    let hash = rustgis_map::LineMarkers { mark: rustgis_map::LineMark::Hash, size: 8.0, interval: 10.0, ..Default::default() };
    let marks = LineStroke { markers: Some(hash), ..plain_stroke(BLUE, 0.5) };
    let map = blue_line(&[plain_stroke(RED, 0.0), marks]);
    let pm = drawn(&map, LegendLinePatch::Straight, &of_line(LegendPatch { width: Some(2.0), ..Default::default() }));
    assert_eq!(runs(&pm, RED), (vec![], vec![]));
    let inner: Vec<u32> = runs(&pm, BLUE).1.iter().filter(|r| r.0 > 0 && r.1 < 159).map(|r| r.1 - r.0 + 1).collect();
    assert!(!inner.is_empty() && inner.iter().all(|w| *w == 8), "{inner:?}");
}
