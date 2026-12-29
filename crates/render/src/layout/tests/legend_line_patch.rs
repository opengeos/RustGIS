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
