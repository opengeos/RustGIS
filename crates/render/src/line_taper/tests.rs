use crate::View;
use crate::line_gradient::Along;
use crate::vector::Item;
use rustgis_data::{Dataset, Geometry, GeometryType};
use rustgis_geom::{Coord, merc_to_lonlat};
use rustgis_map::{Basemap, Camera, LineGradient, LineStroke, LineTaper, Map, Rgba};
use tiny_skia::{LineCap, LineJoin, Pixmap, Stroke, Transform};

const RED: Rgba = Rgba::rgb(255, 0, 0);
const BLUE: Rgba = Rgba::rgb(0, 0, 255);

fn stroke(from: f32, to: f32) -> LineStroke {
    LineStroke { color: Some(RED), taper: Some(LineTaper { from, to }), ..LineStroke::default() }
}

/// One line of `parts`, in metres on the default map, drawn with `st`.
fn line(parts: &[&[(f64, f64)]], st: LineStroke) -> Map {
    let parts = parts.iter().map(|p| p.iter().map(|&(x, y)| merc_to_lonlat(Coord::new(x, y))).collect()).collect();
    let mut d = Dataset::new("line", GeometryType::Polyline, Vec::new());
    d.push(Some(Geometry::Line(parts)), Vec::new());
    let mut map = Map::new("Map");
    (map.basemap, map.graticule) = (Basemap::Blank, false);
    let id = map.add_dataset(d);
    map.layer_mut(id).unwrap().line_strokes = vec![st];
    map
}

fn view((x, y): (f64, f64), res: f64) -> View {
    let camera = Camera { center: Coord::new(x, y), res, bearing: 0.0, pitch: 0.0 };
    View { width: 400.0, height: 200.0, pixels_per_point: 1.0, camera, sky: false }
}

/// The map drawn 400 by 200 pixels, `res` metres a pixel round `at`.
fn drawn(map: &mut Map, at: (f64, f64), res: f64) -> Pixmap {
    crate::render(map, &view(at, res)).unwrap().pixmap
}

/// How many pixels of column `x` hold ink, those its edge is blended in by their share.
fn wide(pm: &Pixmap, x: u32) -> f32 {
    (0..pm.height()).map(|y| 1.0 - f32::from(pm.pixel(x, y).unwrap().green()) / 255.0).sum()
}

/// The width round column `x`, over the 29 about it: edges are blended in quarters of a pixel, so
/// one column alone may be a quarter off.
fn assert_wide(pm: &Pixmap, x: u32, want: f32) {
    let got = (x - 14..=x + 14).map(|x| wide(pm, x)).sum::<f32>() / 29.0;
    assert!((got - want).abs() < 0.15, "{x}: {got} pixels, not {want}");
}

/// The width follows the distance along the line, not its vertices, from its first to its last: 3.5
/// points halfway from 1 to 6 (#5199). Its own width isn't drawn, and the other way round the ends
/// swap.
#[test]
fn the_width_follows_the_distance_not_the_vertices() {
    // 300 pixels, 60 vertices in the first tenth.
    let mut pts: Vec<(f64, f64)> = (0..60).map(|i| (-150.0 + f64::from(i) * 0.5, 0.0)).collect();
    pts.push((150.0, 0.0));
    let st = LineStroke { width: Some(20.0), ..stroke(1.0, 6.0) };
    let pm = drawn(&mut line(&[&pts], st), (0.0, 0.0), 1.0);
    for (x, want) in [(65, 1.25), (125, 2.25), (200, 3.5), (275, 4.75), (335, 5.75)] {
        assert_wide(&pm, x, want);
    }
    pts.reverse();
    let pm = drawn(&mut line(&[&pts], st), (0.0, 0.0), 1.0);
    assert_wide(&pm, 125, 4.75);
}

/// A line past the view's edge, farther than the symbol's own width reaches, still shows the part
/// of its taper that is inside.
#[test]
fn a_wide_taper_off_the_view_shows_its_inner_edge() {
    let pm = drawn(&mut line(&[&[(-150.0, 124.0), (150.0, 124.0)]], stroke(64.0, 54.0)), (0.0, 0.0), 1.0);
    // 24 pixels above the top edge, and 32 to 27 wide to each side.
    for (x, want) in [(65, 7.75), (200, 5.5), (335, 3.25)] {
        assert_wide(&pm, x, want);
    }
}

/// Merged, lines that meet head to head stay two, each widening the way it runs.
#[test]
fn merged_lines_each_taper_on_their_own() {
    let mut map = line(&[&[(-150.0, 0.0), (0.0, 0.0)]], stroke(1.0, 6.0));
    let other = [(150.0, 0.0), (0.0, 0.0)].map(|(x, y)| merc_to_lonlat(Coord::new(x, y))).to_vec();
    map.layers[0].dataset.push(Some(Geometry::Line(vec![other])), Vec::new());
    map.layers[0].merged = true;
    let pm = drawn(&mut map, (0.0, 0.0), 1.0);
    for (x, want) in [(80, 2.0), (125, 3.5), (275, 3.5), (320, 2.0)] {
        assert_wide(&pm, x, want);
    }
}

/// Zoomed in until both ends are far off the view, and out until the line would draw from its
/// thinned copy, a place on the line keeps its width; a layer past memory says it may not.
#[test]
fn a_place_keeps_its_width_at_every_zoom() {
    // Half its length in zigzags far smaller than a pixel when seen whole, half straight.
    let n = rustgis_map::lod::THIN_ABOVE as u32 + 2_000;
    let zigzag = f64::hypot(0.005, 2.0);
    let mut pts: Vec<(f64, f64)> = (0..=n).map(|i| (-1000.0 + f64::from(i) * 0.005, if i % 2 == 0 { 0.0 } else { 2.0 })).collect();
    let bend = pts[n as usize];
    pts.push((bend.0 + f64::from(n) * zigzag, bend.1));
    let mut map = line(&[&pts], stroke(2.0, 10.0));
    let quarter = (bend.0 + f64::from(n) * zigzag / 2.0, bend.1);
    for res in [10.0, 2_000.0] {
        assert_wide(&drawn(&mut map, quarter, res), 200, 8.0);
    }
    crate::approximations::take();
    rustgis_map::merge::ROOM_AT_MOST.with(|a| a.set(Some(pts.len() - 1)));
    drawn(&mut line(&[&pts], stroke(2.0, 10.0)), quarter, 2_000.0);
    rustgis_map::merge::ROOM_AT_MOST.with(|a| a.set(None));
    let said = crate::approximations::take();
    assert!(said.iter().any(|n| n.text.starts_with("line: the widths along its lines may shift a little as you zoom")), "{said:?}");
}

/// A line of several parts has one taper, through its parts in turn.
#[test]
fn parts_share_one_taper() {
    let pm = drawn(&mut line(&[&[(-150.0, 0.0), (-50.0, 0.0)], &[(50.0, 0.0), (150.0, 0.0)]], stroke(2.0, 10.0)), (0.0, 0.0), 1.0);
    for (x, want) in [(100, 4.0), (300, 8.0)] {
        assert_wide(&pm, x, want);
    }
}

/// Between two widths nearly alike, it covers what a stroke of one width does: bends to each side
/// and back on itself, with each join and cap, dashed, and translucent where it crosses itself.
#[test]
fn nearly_one_width_is_a_stroke_of_it() {
    let pts =
        [(20.0, 30.0), (150.0, 30.0), (150.0, 90.0), (90.0, 90.0), (60.0, 15.0), (100.0, 60.0), (20.0, 75.0), (45.0, 75.0), (30.0, 75.0)];
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    pts[1..].iter().for_each(|p| pb.line_to(p.0, p.1));
    let path = pb.finish().unwrap();
    let c = Rgba::new(0, 0, 0, 128);
    for (line_join, line_cap) in [(LineJoin::Round, LineCap::Round), (LineJoin::Miter, LineCap::Square), (LineJoin::Bevel, LineCap::Butt)] {
        for dash in [None, Some(vec![13.0, 11.0])] {
            let stroke = Stroke { width: 12.0, line_join, line_cap, ..Stroke::default() };
            let [mut tapered, mut plain] = [(); 2].map(|()| crate::Canvas::new(180, 120).unwrap());
            super::draw(&mut tapered, &Along::of_path(&path), c, (12.0, 12.001), &stroke, dash.as_deref(), 0.0);
            let one = Stroke { dash: dash.clone().and_then(|d| tiny_skia::StrokeDash::new(d, 0.0)), ..stroke };
            plain.stroke_path(&path, &crate::paint(c, 1.0), &one, Transform::identity(), None);
            let (tapered, plain) = (tapered.into_pixmap(), plain.into_pixmap());
            let apart = tapered.pixels().iter().zip(plain.pixels()).filter(|(a, b)| a.alpha().abs_diff(b.alpha()) > 32).count();
            assert_eq!(apart, 0, "{line_join:?} {line_cap:?} {dash:?}");
            assert!(plain.pixels().iter().any(|p| p.alpha() > 100));
        }
    }
}

/// A dash of no length is drawn by its caps, as wide as the line is there.
#[test]
fn a_dash_of_no_length_is_a_dot_as_wide_as_the_line_there() {
    let dash = rustgis_map::symbology::Dash::new(&[0.0, 50.0]);
    let pm = drawn(&mut line(&[&[(-150.0, 0.0), (150.0, 0.0)]], LineStroke { dash, ..stroke(4.0, 16.0) }), (0.0, 0.0), 1.0);
    let ink = |x0: u32, x1: u32| (x0..x1).map(|x| wide(&pm, x)).sum::<f32>();
    for (at, across) in [(100, 6.0_f32), (200, 10.0), (300, 14.0)] {
        let disc = std::f32::consts::PI * across * across / 4.0;
        assert!((ink(at - 20, at + 20) - disc).abs() < disc * 0.05, "{at}: {}, not {disc}", ink(at - 20, at + 20));
    }
    assert_eq!(ink(210, 240), 0.0, "between two dots");
}

/// With a gradient too, both follow the line: a thin stretch that crosses a wide one leaves the
/// wide one its colour beside it.
#[test]
fn it_tapers_and_fades_at_once() {
    let fading = LineStroke { gradient: Some(LineGradient { from: RED, to: BLUE }), ..stroke(2.0, 20.0) };
    let pm = drawn(&mut line(&[&[(-150.0, 0.0), (150.0, 0.0)]], fading), (0.0, 0.0), 1.0);
    for (x, want, blue) in [(125, 6.5, 0.25), (200, 11.0, 0.5), (275, 15.5, 0.75)] {
        assert_wide(&pm, x, want);
        let p = pm.pixel(x, 100).unwrap();
        let got = f32::from(p.blue()) / (f32::from(p.red()) + f32::from(p.blue()));
        assert!((got - blue).abs() < 0.02, "{x}: {got}, not {blue}");
    }
    // 30 wide at its start, crossed by its end a pixel wide.
    let back = LineStroke { taper: Some(LineTaper { from: 30.0, to: 1.0 }), ..fading };
    let pm = drawn(&mut line(&[&[(-150.0, 0.0), (150.0, 0.0), (150.0, 80.0), (-100.0, 80.0), (-100.0, -80.0)]], back), (0.0, 0.0), 1.0);
    let red = |x| pm.pixel(x, 105).unwrap();
    assert!(red(100).blue() > 200, "the thin end over it");
    assert!([96, 104].iter().all(|x| red(*x).red() > 200), "{:?} {:?}", red(96), red(104));
}

/// On a PDF or SVG it stays a vector, and nothing is said of it.
#[test]
fn a_recorded_taper_is_a_vector() {
    let mut map = line(&[&[(-150.0, 0.0), (0.0, 50.0), (150.0, 0.0)]], stroke(1.0, 6.0));
    crate::approximations::take();
    let drawing = crate::render_drawing(&mut map, &view((0.0, 0.0), 1.0)).unwrap();
    assert!(crate::approximations::take().is_empty());
    // How many fills of more than a rectangle, and how many pictures.
    fn count(items: &[Item]) -> (usize, usize) {
        items.iter().fold((0, 0), |(fills, pictures), item| match item {
            Item::Fill { path, .. } => (fills + usize::from(path.len() > 10), pictures),
            Item::Image(_) => (fills, pictures + 1),
            Item::Group(g) => {
                let (f, p) = count(&g.items);
                (fills + f, pictures + p)
            }
            _ => (fills, pictures),
        })
    }
    assert_eq!(count(&drawing.finish().2), (1, 0));
}

/// Selected, its halo is as far past it at each end.
#[test]
fn a_selected_taper_has_a_halo_that_tapers() {
    let mut map = line(&[&[(-150.0, 0.0), (150.0, 0.0)]], stroke(2.0, 20.0));
    map.layers[0].selection = vec![0];
    let pm = drawn(&mut map, (0.0, 0.0), 1.0);
    let rows = |x: u32| (0..200).filter(|y| pm.pixel(x, *y).unwrap() != pm.pixel(5, 5).unwrap()).count();
    // 2.6 and 19.4 wide there, and the halo's 3: every row they reach into, to each side of row 100.
    assert_eq!((rows(60), rows(340)), (6, 24));
}
