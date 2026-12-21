//! A colorbar of a vector layer drawn by Graduated Colors (#5197).

use super::*;
use rustgis_data::{Dataset, Field, FieldType, Geometry, Value};
use rustgis_map::Renderer;
use rustgis_map::layout::{color_scale, colorbar_classes_off, colorbar_refusal, colorbar_scale};
use rustgis_map::symbology::{OPEN_ABOVE, OPEN_BELOW, fmt_num};

/// Five far-apart colours, the classes' fills, and five others, their strokes.
const FILLS: [Rgba; 5] =
    [Rgba::rgb(230, 30, 30), Rgba::rgb(30, 160, 30), Rgba::rgb(30, 30, 230), Rgba::rgb(230, 200, 20), Rgba::rgb(150, 30, 180)];
const STROKES: [Rgba; 5] =
    [Rgba::rgb(20, 200, 200), Rgba::rgb(240, 120, 0), Rgba::rgb(90, 90, 90), Rgba::rgb(160, 100, 40), Rgba::rgb(0, 90, 60)];

/// A map of one `g` layer, "classes", of 20 values from 0.25 to 19.25 in `v`, drawn by Graduated
/// Colors in five quantile classes, their fills [`FILLS`] and their strokes [`STROKES`].
fn graduated(g: GeometryType) -> Map {
    let mut d = Dataset::new("classes", g, vec![Field::new("v", FieldType::Double)]);
    for i in 0..20 {
        let (a, b) = (Coord::new(f64::from(i), 0.0), Coord::new(f64::from(i) + 0.5, 1.0));
        let shape = match g {
            GeometryType::Point => Geometry::Point(a),
            GeometryType::Polyline => Geometry::Line(vec![vec![a, b]]),
            _ => Geometry::Polygon(vec![vec![vec![a, Coord::new(b.x, a.y), b, a]]]),
        };
        d.push(Some(shape), vec![Value::Float(f64::from(i) + 0.25)]);
    }
    let mut map = Map::new("m");
    let id = map.add_dataset(d);
    let l = map.layers.iter_mut().find(|l| l.id == id).unwrap();
    let base = rustgis_map::Symbol::default_for(g, 0);
    let mut r = Renderer::graduated(&l.dataset, &[], "v", 5, rustgis_map::ClassMethod::Quantile, rustgis_map::Ramp::Ember, base).unwrap();
    let Renderer::Graduated { symbols, .. } = &mut r else { panic!("{r:?}") };
    for (s, (fill, stroke)) in symbols.iter_mut().zip(FILLS.into_iter().zip(STROKES)) {
        (s.fill, s.stroke) = (fill, stroke);
    }
    l.renderer = r;
    map
}

fn renderer(map: &mut Map) -> &mut Renderer {
    &mut map.layers[0].renderer
}

fn breaks(map: &Map) -> (f64, Vec<f64>) {
    let Renderer::Graduated { breaks, min, .. } = &map.layers[0].renderer else { panic!() };
    (*min, breaks.clone())
}

/// The colours along a row through the bar of [`colorbar_page`], each with how many pixels it
/// runs, seams (runs of 2 pixels or fewer) left out.
fn runs(pm: &Pixmap) -> Vec<((u8, u8, u8), u32)> {
    let k = PT_PER_MM;
    let y = (12.0 * k) as u32;
    let mut runs: Vec<((u8, u8, u8), u32)> = Vec::new();
    for x in (10.0 * k) as u32..(90.0 * k) as u32 {
        match runs.last_mut() {
            Some((c, n)) if *c == rgb(pm, x, y) => *n += 1,
            _ => runs.push((rgb(pm, x, y), 1)),
        }
    }
    runs.retain(|(c, n)| *n > 2 && *c != (255, 255, 255));
    runs
}

#[test]
fn five_quantile_classes_on_a_polygon_layer_give_five_equal_boxes_and_six_breaks_with_the_decimal_comma() {
    let map = graduated(GeometryType::Polygon);
    let (min, breaks) = breaks(&map);
    assert_eq!(breaks.len(), 5, "{breaks:?}");
    // Five boxes on the page, in the classes' fills, low to high, all as wide.
    let boxes = runs(&colorbar_page(&map, Orientation::Horizontal, false, ""));
    let colours: Vec<(u8, u8, u8)> = boxes.iter().map(|b| b.0).collect();
    assert_eq!(colours, FILLS.map(|c| (c.r(), c.g(), c.b())).to_vec(), "{boxes:?}");
    let (narrowest, widest) = boxes.iter().fold((u32::MAX, 0), |(a, b), (_, n)| (a.min(*n), b.max(*n)));
    assert!(widest - narrowest <= 2, "equal boxes: {boxes:?}");
    // Six breaks, written with the page's decimal comma.
    let scale = colorbar_scale(&map.layers[0]).unwrap();
    let written = colorbar_written(&scale, 5, None, true);
    let expected: Vec<String> = std::iter::once(min).chain(breaks).map(|v| fmt_num(v).replace('.', ",")).collect();
    assert_eq!(written, expected);
    assert!(written.iter().all(|s| s.contains(',') && !s.contains('.')), "{written:?}");
    // A point layer takes its fills too.
    let ColorScale::Classes { colors, .. } = colorbar_scale(&graduated(GeometryType::Point).layers[0]).unwrap() else { panic!() };
    assert_eq!(colors, FILLS.to_vec());
}

#[test]
fn an_open_end_has_no_number() {
    let mut map = graduated(GeometryType::Polygon);
    let (_, mut breaks) = breaks(&map);
    if let Some(last) = breaks.last_mut() {
        *last = OPEN_ABOVE;
    }
    let shown: Vec<String> = breaks.iter().take(4).map(|v| fmt_num(*v)).collect();
    if let Renderer::Graduated { breaks: b, min, .. } = renderer(&mut map) {
        (*b, *min) = (breaks, OPEN_BELOW);
    }
    let scale = colorbar_scale(&map.layers[0]).unwrap();
    let ColorScale::Classes { edges, colors } = &scale else { panic!("{scale:?}") };
    assert_eq!((edges.len(), colors.len()), (6, 5));
    assert!(edges[0].is_empty() && edges[5].is_empty(), "{edges:?}");
    // Its four inner breaks are written, at the edges between the boxes.
    assert_eq!(colorbar_written(&scale, 5, None, false), shown);
}

#[test]
fn a_line_layer_takes_its_stroke_colours_and_a_class_its_own_strokes() {
    let mut map = graduated(GeometryType::Polyline);
    let ColorScale::Classes { colors, .. } = colorbar_scale(&map.layers[0]).unwrap() else { panic!() };
    assert_eq!(colors, STROKES.to_vec());
    // A class's own stack: its top stroke's colour, or the class's where it has none.
    let own = Rgba::rgb(1, 2, 3);
    let stroke = |color| rustgis_map::symbology::LineStroke { color, ..Default::default() };
    let (casing, core) = (stroke(Some(Rgba::rgb(0, 0, 0))), stroke(Some(own)));
    let followed = stroke(None);
    if let Renderer::Graduated { class_strokes, .. } = renderer(&mut map) {
        class_strokes.insert(1, vec![casing, core]);
        class_strokes.insert(3, vec![casing, followed]);
    }
    let ColorScale::Classes { colors, .. } = colorbar_scale(&map.layers[0]).unwrap() else { panic!() };
    assert_eq!(colors, vec![STROKES[0], own, STROKES[2], STROKES[3], STROKES[4]]);
    // A polygon class's own fills, as the map draws them.
    let mut areas = graduated(GeometryType::Polygon);
    let fill = rustgis_map::fills::FillLayer { color: Some(own), ..Default::default() };
    if let Renderer::Graduated { class_fills, .. } = renderer(&mut areas) {
        class_fills.insert(4, vec![fill]);
    }
    let ColorScale::Classes { colors, .. } = colorbar_scale(&areas.layers[0]).unwrap() else { panic!() };
    assert_eq!(colors, vec![FILLS[0], FILLS[1], FILLS[2], FILLS[3], own]);
}

#[test]
fn classes_switched_off_are_left_out_and_said() {
    let mut map = graduated(GeometryType::Polygon);
    let (min, breaks) = breaks(&map);
    assert_eq!(colorbar_classes_off(&map.layers[0]), None);
    if let Renderer::Graduated { off, .. } = renderer(&mut map) {
        off.extend([0, 2]);
    }
    let scale = colorbar_scale(&map.layers[0]).unwrap();
    let ColorScale::Classes { edges, colors } = &scale else { panic!() };
    assert_eq!(colors, &vec![FILLS[1], FILLS[3], FILLS[4]]);
    // The edge where class 2 is left out has both its neighbours' bounds.
    assert_eq!(edges, &vec![vec![breaks[0]], vec![breaks[1], breaks[2]], vec![breaks[3]], vec![breaks[4]]]);
    let written = colorbar_written(&scale, 5, None, false);
    assert_eq!(written[1], format!("{} / {}", fmt_num(breaks[1]), fmt_num(breaks[2])));
    let said = colorbar_classes_off(&map.layers[0]).unwrap();
    assert!(said.starts_with("the colorbar leaves out 2 classes of 'classes' switched off"), "{said}");
    assert!(said.contains(&rustgis_map::symbology::range_label(min, breaks[0])), "{said}");
    // Every class off: nothing to show, and said.
    if let Renderer::Graduated { off, .. } = renderer(&mut map) {
        off.extend(0..5);
    }
    assert_eq!(colorbar_scale(&map.layers[0]), None);
    assert_eq!(
        colorbar_classes_off(&map.layers[0]).as_deref(),
        Some("the colorbar draws an empty placeholder: every class of 'classes' is switched off")
    );
}

#[test]
fn another_renderer_or_no_classes_is_refused_saying_what_a_colorbar_shows() {
    let mut map = graduated(GeometryType::Polygon);
    assert_eq!(colorbar_refusal(&map.layers[0]), None);
    assert!(rustgis_map::layout::colorbar_layer(&map, Some("classes")).is_some());
    // None named, a vector layer is never the colorbar's.
    assert!(rustgis_map::layout::colorbar_layer(&map, None).is_none());
    let symbol = rustgis_map::Symbol::default_for(GeometryType::Polygon, 0);
    *renderer(&mut map) = Renderer::Single(symbol);
    let said = colorbar_refusal(&map.layers[0]).unwrap();
    assert_eq!(
        said,
        "'classes' is drawn by a single symbol: a colorbar shows a raster layer's colour scale or the classes of a vector layer drawn by Graduated Colors"
    );
    assert!(rustgis_map::layout::colorbar_layer(&map, Some("classes")).is_none());
    *renderer(&mut map) = Renderer::Proportional { field: "v".into(), base: symbol, min_size: 2.0, max_size: 9.0, min: 0.0, max: 1.0 };
    assert!(colorbar_refusal(&map.layers[0]).unwrap().starts_with("'classes' is drawn by Proportional Symbols: "));
    let mut empty = graduated(GeometryType::Polygon);
    if let Renderer::Graduated { breaks, .. } = renderer(&mut empty) {
        breaks.clear();
    }
    assert!(colorbar_refusal(&empty.layers[0]).unwrap().starts_with("'classes' is drawn by Graduated Colors with no classes: "));
    assert_eq!(colorbar_scale(&empty.layers[0]), None);
}

/// Bounds that aren't numbers, or past any a page can write, are no hazard: the box keeps its
/// colour and the edge its numbers that are.
#[test]
fn hostile_bounds_draw_their_boxes_without_their_numbers() {
    let mut map = graduated(GeometryType::Polygon);
    if let Renderer::Graduated { breaks, min, symbols, .. } = renderer(&mut map) {
        *breaks = vec![f64::NAN, 1e20, f64::INFINITY, 0.5, 5.0];
        *min = f64::NAN;
        symbols.truncate(4);
    }
    let scale = colorbar_scale(&map.layers[0]).unwrap();
    let ColorScale::Classes { edges, colors } = &scale else { panic!() };
    // A class without a symbol of its own is drawn, as on the map, in the first class's.
    assert_eq!(colors, &vec![FILLS[0], FILLS[1], FILLS[2], FILLS[3], FILLS[0]]);
    assert_eq!(edges, &vec![vec![], vec![], vec![1e20], vec![], vec![0.5], vec![5.0]]);
    let written = colorbar_written(&scale, 5, None, true);
    assert_eq!(written, ["100000000000,0B", "0,50", "5"].map(String::from).to_vec());
    // The three bounds that aren't numbers (the low NaN, the first break NaN, the infinite one)
    // are said; an open end is none of them.
    assert_eq!(
        rustgis_map::layout::colorbar_bounds_unwritten(&map.layers[0]).as_deref(),
        Some("the colorbar of 'classes' leaves 3 class bounds unwritten: they aren't a number (NaN or infinite)")
    );
    assert_eq!(rustgis_map::layout::colorbar_bounds_unwritten(&graduated(GeometryType::Polygon).layers[0]), None);
    // A class off whose range isn't numbers is named by its place, never "NaN – NaN".
    if let Renderer::Graduated { off, .. } = renderer(&mut map) {
        off.extend([0, 1]);
    }
    let said = colorbar_classes_off(&map.layers[0]).unwrap();
    assert!(said.ends_with(": class 1, class 2") && !said.contains("NaN"), "{said}");
    assert_eq!(
        rustgis_map::layout::colorbar_bounds_unwritten(&map.layers[0]).as_deref(),
        Some("the colorbar of 'classes' leaves 1 class bound unwritten: it isn't a number (NaN or infinite)")
    );
    let _ = colorbar_page(&map, Orientation::Vertical, true, "");
}

/// The colours of the layer's own stack of `g` drawn under every class, from `fills` (a
/// polygon's) or `strokes` (a line's).
fn stacked(g: GeometryType, fills: Vec<rustgis_map::fills::FillLayer>, strokes: Vec<rustgis_map::symbology::LineStroke>) -> Vec<Rgba> {
    let mut map = graduated(g);
    (map.layers[0].fill_layers, map.layers[0].line_strokes) = (fills, strokes);
    let ColorScale::Classes { colors, .. } = colorbar_scale(&map.layers[0]).unwrap() else { panic!() };
    colors
}

/// A layer's stack with a fill or stroke that follows the class shows the class's colour, though
/// a layer of a fixed colour (a black hatch, a casing) lies over it; one of fixed colours only
/// shows them for every class, as the map draws it.
#[test]
fn a_layer_stack_that_follows_the_class_shows_the_class_colours() {
    use rustgis_map::fills::{FillLayer, FillPattern};
    use rustgis_map::symbology::LineStroke;
    let black = Rgba::rgb(0, 0, 0);
    let hatch =
        FillLayer { color: Some(black), pattern: FillPattern::Hatch { angle: 45.0, spacing: 6.0, width: 1.0, offset: 0.0 }, level: None };
    let solid = FillLayer { color: None, ..Default::default() };
    assert_eq!(stacked(GeometryType::Polygon, vec![solid, hatch], Vec::new()), FILLS.to_vec());
    let grey = FillLayer { color: Some(Rgba::rgb(9, 9, 9)), ..Default::default() };
    assert_eq!(stacked(GeometryType::Polygon, vec![grey, hatch], Vec::new()), vec![Rgba::rgb(9, 9, 9); 5]);
    let core = LineStroke { color: None, ..Default::default() };
    let over = LineStroke { color: Some(black), ..Default::default() };
    assert_eq!(stacked(GeometryType::Polyline, Vec::new(), vec![core, over]), STROKES.to_vec());
    assert_eq!(stacked(GeometryType::Polyline, Vec::new(), vec![over]), vec![black; 5]);
}

/// A class's own fills show their topmost solid one, in the order they are drawn: by level when
/// the layer draws in levels.
#[test]
fn a_class_stack_shows_its_topmost_solid_fill_as_drawn() {
    use rustgis_map::fills::{FillLayer, FillPattern};
    let (a, b) = (Rgba::rgb(1, 2, 3), Rgba::rgb(4, 5, 6));
    let hatch = FillLayer {
        color: Some(Rgba::rgb(0, 0, 0)),
        pattern: FillPattern::Hatch { angle: 0.0, spacing: 4.0, width: 1.0, offset: 0.0 },
        level: None,
    };
    let mut map = graduated(GeometryType::Polygon);
    if let Renderer::Graduated { class_fills, .. } = renderer(&mut map) {
        class_fills.insert(0, vec![FillLayer { color: Some(a), ..Default::default() }, hatch]);
        class_fills.insert(
            1,
            vec![
                FillLayer { color: Some(a), level: Some(1), ..Default::default() },
                FillLayer { color: Some(b), level: Some(0), ..Default::default() },
            ],
        );
    }
    let first_two = |map: &Map| match colorbar_scale(&map.layers[0]) {
        Some(ColorScale::Classes { colors, .. }) => (colors[0], colors[1]),
        other => panic!("{other:?}"),
    };
    assert_eq!(first_two(&map), (a, b));
    map.layers[0].stroke_levels = true;
    assert_eq!(first_two(&map), (a, a), "level 1 is drawn over level 0");
}

/// A fill or stroke that draws nothing (clear, or a line of no width) is passed over, as the map
/// passes over it; with nothing left, the class's own colour.
#[test]
fn a_stack_layer_that_draws_nothing_is_passed_over() {
    use rustgis_map::fills::FillLayer;
    use rustgis_map::symbology::LineStroke;
    let (a, clear) = (Rgba::rgb(1, 2, 3), Rgba::new(9, 9, 9, 0));
    let mut areas = graduated(GeometryType::Polygon);
    if let Renderer::Graduated { class_fills, .. } = renderer(&mut areas) {
        class_fills
            .insert(0, vec![FillLayer { color: Some(a), ..Default::default() }, FillLayer { color: Some(clear), ..Default::default() }]);
        class_fills.insert(1, vec![FillLayer { color: Some(clear), ..Default::default() }]);
    }
    let ColorScale::Classes { colors, .. } = colorbar_scale(&areas.layers[0]).unwrap() else { panic!() };
    assert_eq!(colors[..2], [a, FILLS[1]]);
    let mut lines = graduated(GeometryType::Polyline);
    let stroke = |color, width| LineStroke { color: Some(color), width, ..Default::default() };
    if let Renderer::Graduated { class_strokes, .. } = renderer(&mut lines) {
        class_strokes.insert(0, vec![stroke(a, None), stroke(Rgba::rgb(0, 0, 0), Some(0.0))]);
        class_strokes.insert(1, vec![stroke(a, None), stroke(clear, Some(3.0))]);
    }
    let ColorScale::Classes { colors, .. } = colorbar_scale(&lines.layers[0]).unwrap() else { panic!() };
    assert_eq!(colors[..3], [a, a, STROKES[2]]);
}

/// A point class shows its marks' fill (#5197): its own stack's, else the layer's, else its
/// symbol's, as `point_marks` draws them; strokes without markers draw nothing on a point.
#[test]
fn a_point_layer_takes_its_marks_colours_from_the_class_then_the_layer() {
    use rustgis_map::symbology::{LineMarkers, LineStroke};
    let mark = |color| LineStroke { color, markers: Some(LineMarkers::default()), ..Default::default() };
    let (own, black) = (Rgba::rgb(1, 2, 3), Rgba::rgb(0, 0, 0));
    let mut map = graduated(GeometryType::Point);
    let colours = |map: &Map| match colorbar_scale(&map.layers[0]) {
        Some(ColorScale::Classes { colors, .. }) => colors,
        other => panic!("{other:?}"),
    };
    // The layer's marks follow the class: its fill; a stroke without markers draws nothing.
    map.layers[0].line_strokes = vec![mark(None), LineStroke { color: Some(black), ..Default::default() }];
    assert_eq!(colours(&map), FILLS.to_vec());
    // The layer's marks of a colour of their own; a class's own marks over them.
    map.layers[0].line_strokes = vec![mark(Some(black))];
    if let Renderer::Graduated { class_strokes, .. } = renderer(&mut map) {
        class_strokes.insert(2, vec![mark(Some(own))]);
        class_strokes.insert(3, vec![mark(None)]);
    }
    assert_eq!(colours(&map), vec![black, black, own, FILLS[3], black]);
}

/// Marks the map draws only by their outline show its colour, a mark of size 0 is drawn at its
/// smallest so it shows its colour, and a gradient whose first colour doesn't show gives its box
/// none (#5197).
#[test]
fn outlined_marks_small_marks_and_clear_gradients_show_as_drawn() {
    use rustgis_map::fills::{FillLayer, FillPattern};
    use rustgis_map::symbology::{LineArrow, LineMarkers, LineStroke};
    let (clear, ring, own) = (Rgba::new(9, 9, 9, 0), Rgba::rgb(7, 8, 9), Rgba::rgb(1, 2, 3));
    let colours = |map: &Map| match colorbar_scale(&map.layers[0]) {
        Some(ColorScale::Classes { colors, .. }) => colors,
        other => panic!("{other:?}"),
    };
    let ringed = LineMarkers { outline: Some(ring), ..Default::default() };
    let mut points = graduated(GeometryType::Point);
    if let Renderer::Graduated { class_strokes, .. } = renderer(&mut points) {
        let mark = |markers| LineStroke { color: Some(clear), width: Some(1.0), markers: Some(markers), ..Default::default() };
        class_strokes.insert(0, vec![mark(ringed)]);
        class_strokes.insert(
            1,
            vec![LineStroke { color: Some(own), markers: Some(LineMarkers { size: 0.0, ..Default::default() }), ..Default::default() }],
        );
    }
    assert_eq!(colours(&points)[..2], [ring, own]);
    let mut lines = graduated(GeometryType::Polyline);
    if let Renderer::Graduated { class_strokes, .. } = renderer(&mut lines) {
        let arrow = LineArrow { outline: Some(ring), ..Default::default() };
        class_strokes.insert(0, vec![LineStroke { color: Some(clear), width: Some(1.0), arrow: Some(arrow), ..Default::default() }]);
    }
    assert_eq!(colours(&lines)[0], ring);
    let mut areas = graduated(GeometryType::Polygon);
    let gradient: FillPattern = serde_json::from_value(serde_json::json!({"kind": "gradient"})).unwrap();
    if let Renderer::Graduated { class_fills, .. } = renderer(&mut areas) {
        class_fills.insert(0, vec![FillLayer { color: Some(clear), pattern: gradient, level: None }]);
    }
    assert_eq!(colours(&areas)[0], FILLS[0], "the class's own colour, not a clear box");
}

/// Points drawn as bins or a heat map show no class colours on the page: refused.
#[test]
fn a_graduated_layer_drawn_as_bins_or_a_heat_map_is_refused() {
    let mut map = graduated(GeometryType::Point);
    assert!(rustgis_map::layout::colorbar_shows(&map.layers[0]));
    map.layers[0].aggregation = Some(rustgis_map::effects::Aggregation::bins(true, 24.0));
    assert!(!rustgis_map::layout::colorbar_shows(&map.layers[0]));
    assert_eq!(
        colorbar_refusal(&map.layers[0]).as_deref(),
        Some(
            "'classes' is drawn as bins or a heat map: a colorbar shows a raster layer's colour scale or the classes of a vector layer drawn by Graduated Colors"
        )
    );
    assert!(rustgis_map::layout::colorbar_layer(&map, Some("classes")).is_none());
}

/// A raster's colorbar is drawn from its colour scale exactly as before.
#[test]
fn a_raster_colorbar_shows_its_colour_scale_as_before() {
    use rustgis_map::raster::{RasterRenderer, Stretch};
    let ramp = rustgis_map::Ramp::Thermal;
    let classify = RasterRenderer::Classify {
        band: 0,
        method: rustgis_map::ClassMethod::EqualInterval,
        ramp: ramp.clone(),
        breaks: vec![24.0, 49.0, 74.0, 99.0],
        classes: 4,
        class_labels: Default::default(),
        class_colors: Default::default(),
    };
    for renderer in [RasterRenderer::Stretch { band: 0, ramp: ramp.clone(), invert: false }, classify] {
        let map = ramp_map(renderer, Stretch::MinMax);
        let l = map.layers.iter().find(|l| l.is_raster()).unwrap();
        let scale = colorbar_scale(l).unwrap();
        assert!(!matches!(scale, ColorScale::Classes { .. }));
        assert_eq!(Some(scale), color_scale(l.raster.as_ref().unwrap()));
        assert_eq!(colorbar_refusal(l), None);
    }
}
