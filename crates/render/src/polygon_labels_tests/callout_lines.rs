//! The line back from a moved label to its feature (#4825): where it starts and ends, and when there
//! is none.

use super::*;
use rustgis_map::symbology::MovedLabel;

/// Half a millimetre on the screen, in points.
const HALF_MM: f32 = 0.5 / 25.4 * 96.0;

/// A map with one polygon named `name`, its label put at `to` by hand, in a class with callouts.
fn moved(geometry: Geometry, name: &str, to: (f64, f64)) -> Map {
    let (mut m, id) = named(geometry, false, name);
    let l = m.layer_mut(id).unwrap();
    let fid = l.dataset.features.first().unwrap().id;
    l.labels.default.moved = vec![MovedLabel { id: fid, at: [to.0, to.1] }];
    l.labels.default.callout = Some(20.0);
    m
}

/// A small square polygon at the middle of [`view`].
fn small() -> Geometry {
    Geometry::Polygon(vec![vec![square(0.0, 0.0, 0.02)]])
}

/// The placed label of a name, and its line where the map draws it.
fn placed(m: &mut Map, name: &str) -> (PlacedLabel, Option<[f32; 4]>) {
    let l = render(m, &view()).unwrap().labels.into_iter().find(|l| l.text == name).expect("placed");
    let line = l.collide.callout.map(|[x0, y0, x1, y1]| [l.x + x0, l.y + y0, l.x + x1, l.y + y1]);
    (l, line)
}

/// How far a place is from the nearest ink of a label's text, as an export draws it.
fn from_ink(l: &PlacedLabel, [x, y]: [f32; 2]) -> f32 {
    const PPP: f32 = 4.0;
    let mut pm = Canvas::new(800 * 4, 600 * 4).unwrap();
    let collide = rustgis_tiles::Collide { callout: None, ..l.collide };
    text::draw(&mut pm, &PlacedLabel { halo: None, collide, ..l.clone() }, PPP);
    let pixels = pm.pixels();
    let inked = pixels.pixels().iter().enumerate().filter(|(_, p)| p.alpha() > 127);
    let at = |i: usize| ((i as u32 % pixels.width()) as f32 + 0.5, (i as u32 / pixels.width()) as f32 + 0.5);
    inked.map(|(i, _)| at(i)).map(|(px, py)| (px / PPP - x).hypot(py / PPP - y)).fold(f32::INFINITY, f32::min)
}

/// How far the middle of a label's text is off the line, drawn on.
fn off_middle(l: &PlacedLabel, [x0, y0, x1, y1]: [f32; 4]) -> f32 {
    let e = label_extent(l).unwrap();
    let (mx, my) = ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0);
    ((x1 - x0) * (my - y0) - (y1 - y0) * (mx - x0)).abs() / (x1 - x0).hypot(y1 - y0)
}

#[test]
fn a_line_aims_at_the_middle_of_the_name_and_ends_by_its_letters() {
    for to in [(0.0, -0.1), (0.12, -0.08), (-0.2, 0.01)] {
        let (l, line) = placed(&mut moved(small(), "Lagoinha", to), "Lagoinha");
        let line = line.expect("a line");
        assert!((line[0] - 400.0).abs() < 0.5 && (line[1] - 300.0).abs() < 0.5, "{to:?}: from the label point: {line:?}");
        assert!(off_middle(&l, line) < 1.0, "{to:?}: {} points off the middle", off_middle(&l, line));
        let gap = from_ink(&l, [line[2], line[3]]);
        assert!((HALF_MM - 0.6..HALF_MM + 0.6).contains(&gap), "{to:?}: {gap} points from the letters");
        assert_eq!(callout_to(&l), l.collide.callout, "{to:?}: as a drag shows it");
        // Longer than its callout may be: to the nearest letter, all the way.
        let edge = callout_line(&text_edges(&l), [line[0], line[1]]).expect("past the text");
        let near = label_line::Letters::of(&l).line(edge, Some(1.0), |_| true).expect("a line");
        let gap = from_ink(&l, [near[2], near[3]]);
        assert!((HALF_MM - 0.6..HALF_MM + 0.6).contains(&gap), "{to:?}: {gap} points from the nearest letter");
    }
}

#[test]
fn a_line_goes_to_the_nearest_letter_where_another_name_is_in_its_way() {
    let mut m = moved(small(), "Lagoa Grande de Cima", (0.1, -0.04));
    let free = placed(&mut m, "Lagoa Grande de Cima").1.expect("a line");
    // A name by the line to the middle, near its end.
    let mut d = Dataset::new("spots", GeometryType::Point, vec![Field::new("name", FieldType::Text)]);
    let by = |t: f32| (free[0] + (free[2] - free[0]) * t, free[1] + (free[3] - free[1]) * t - 8.0);
    d.push(Some(Geometry::Point(at(&view(), by(0.85)))), vec![Value::Text("Vau".into())]);
    let id = m.add_dataset(d);
    let spots = m.layer_mut(id).unwrap();
    spots.labels.enabled = true;
    spots.labels.default.placement = LabelPlacement::Center;
    let other = label_extent(&placed(&mut m, "Vau").0).unwrap();
    assert!(repel::runs_through(&free, &other), "in the way of {free:?}: {other:?}");
    let (l, line) = placed(&mut m, "Lagoa Grande de Cima");
    let line = line.expect("a line");
    assert!(!repel::runs_through(&line, &other), "{line:?} through {other:?}");
    let left = label_extent(&l).unwrap()[0];
    assert!((line[2] - left).abs() < 5.0, "to the near end of the name at {left}: {line:?}");
    let gap = from_ink(&l, [line[2], line[3]]);
    assert!((HALF_MM - 0.6..HALF_MM + 0.6).contains(&gap), "{gap} points from the letters");
}

/// The line of a C's label starts inside the C, at a dot; a point's has none, its marker being there.
#[test]
fn a_polygons_line_starts_at_a_dot_inside_it() {
    let c_shape =
        vec![ring(&[(-0.2, -0.2), (0.2, -0.2), (0.2, -0.12), (-0.12, -0.12), (-0.12, 0.12), (0.2, 0.12), (0.2, 0.2), (-0.2, 0.2)])];
    let (l, line) = placed(&mut moved(Geometry::Polygon(vec![c_shape.clone()]), "Lake", (0.15, 0.0)), "Lake");
    let line = line.expect("a line");
    assert!(l.collide.callout_dot);
    let start = at(&view(), (line[0], line[1]));
    assert!(depth(&c_shape, start) > 0.0, "{start:?} inside the C");
    // Drawn: ink as far to the side of the start as the line alone doesn't reach.
    let ink = |l: &PlacedLabel| {
        let mut pm = Canvas::new(800, 600).unwrap();
        text::draw(&mut pm, &PlacedLabel { halo: None, ..l.clone() }, 1.0);
        let (x, y) = (line[0].round() as i32, line[1].round() as i32);
        let near = (-3..3).flat_map(|dy| (-3..3).map(move |dx| (x + dx, y + dy)));
        near.filter_map(|(x, y)| pm.pixels().pixel(x as u32, y as u32)).map(|p| u32::from(p.alpha())).sum::<u32>()
    };
    let plain = PlacedLabel { collide: rustgis_tiles::Collide { callout_dot: false, ..l.collide }, ..l.clone() };
    assert!(ink(&l) > 2 * ink(&plain), "{} with the dot, {} without", ink(&l), ink(&plain));
    let (l, line) = placed(&mut moved(Geometry::Point(c(0.0, 0.0)), "Lake", (0.1, -0.1)), "Lake");
    assert!(line.is_some() && !l.collide.callout_dot, "a point has its marker");
}

/// A name with at least half of itself over its own polygon is known by that: no line.
#[test]
fn a_name_mostly_over_its_own_polygon_has_no_line() {
    // The square's right edge is 111 points right of its label point, at 0.1 degrees.
    let big = || Geometry::Polygon(vec![vec![square(0.0, 0.0, 0.1)]]);
    let has = |g: Geometry, x: f64| {
        let (l, line) = placed(&mut moved(g, "Lagoa", (x, 0.05)), "Lagoa");
        assert_eq!(line.is_some(), l.collide.callout.is_some());
        line.is_some()
    };
    assert!(!has(big(), 0.05), "all of it inside");
    assert!(!has(big(), 0.095), "a little more than half inside");
    assert!(has(big(), 0.105), "a little less than half");
    assert!(has(big(), 0.2), "outside");
    // In a hole of it, or between two parts, it is over none of it.
    let hole = Geometry::Polygon(vec![vec![square(0.0, 0.0, 0.2), square(0.1, 0.05, 0.05)]]);
    assert!(has(hole, 0.1), "in a hole");
    let parts = Geometry::Polygon(vec![vec![square(0.0, 0.0, 0.05)], vec![square(0.2, 0.0, 0.02)]]);
    assert!(has(parts, 0.1), "between two parts");
    // So too with the map turned and tilted, the polygon with it, and on the globe.
    for (bearing, pitch, globe) in [(90.0, 0.0, false), (200.0, 0.0, false), (0.0, 40.0, false), (0.0, 0.0, true)] {
        for (x, line) in [(0.05, false), (0.2, true)] {
            let mut v = view();
            (v.camera.bearing, v.camera.pitch) = (bearing, pitch);
            let mut m = moved(big(), "Lagoa", (x, 0.05));
            if globe {
                m.projection = rustgis_map::Projection::Globe;
            }
            let labels = render(&mut m, &v).unwrap().labels;
            let drawn = labels.iter().map(|l| l.collide.callout.is_some()).collect::<Vec<_>>();
            assert_eq!(drawn, [line], "{bearing}, {pitch}, {globe}, {x}");
        }
    }
}

/// Repel draws no line from a name it leaves mostly over its own polygon either.
#[test]
fn repel_draws_no_line_over_a_names_own_polygon() {
    let lines = |half: f64| {
        let (mut m, id) = named(Geometry::Polygon(vec![vec![square(0.0, 0.0, half)]]), false, "Lagoa");
        let l = m.layer_mut(id).unwrap();
        let more = l.dataset.features.first().unwrap().clone();
        for _ in 0..6 {
            l.dataset.push(more.geometry.clone(), vec![Value::Text("Lagoa".into())]);
        }
        l.touch_geometry();
        l.labels.default.repel = Some(rustgis_map::LabelRepel::default());
        let labels = render(&mut m, &view()).unwrap().labels;
        (labels.len(), labels.iter().filter(|l| l.collide.callout.is_some()).count())
    };
    let (shown, lined) = lines(0.006);
    assert!(shown == 7 && lined > 1, "past a small polygon: {shown}, {lined} with a line");
    assert_eq!(lines(0.15), (7, 0), "all within a large one");
}

/// Repel keeps the names off the dot another's line starts at, as off a point.
#[test]
fn repel_keeps_names_off_the_dots() {
    // Small polygons crowded together, each name wider than its polygon.
    let mut m = Map::new("Map");
    let mut d = Dataset::new("areas", GeometryType::Polygon, vec![Field::new("name", FieldType::Text)]);
    for i in 0..12u8 {
        let (x, y) = (f64::from(i % 4) * 0.013, f64::from(i / 4) * 0.012);
        d.push(Some(Geometry::Polygon(vec![vec![square(x, y, 0.004)]])), vec![Value::Text(format!("Lagoa {i}"))]);
    }
    let id = m.add_dataset(d);
    let l = m.layer_mut(id).unwrap();
    l.labels.enabled = true;
    l.labels.default.repel = Some(rustgis_map::LabelRepel { max_overlaps: None, ..Default::default() });
    let labels = render(&mut m, &view()).unwrap().labels;
    assert!(labels.len() > 8, "{}", labels.len());
    let lined: Vec<_> = labels.iter().filter_map(|l| Some((l, l.collide.callout?))).collect();
    assert!(lined.len() > 4, "some moved away with a line: {}", lined.len());
    for (l, [x0, y0, ..]) in &lined {
        assert!(l.collide.callout_dot, "{}", l.text);
        let (x, y) = (l.x + x0, l.y + y0);
        for other in labels.iter().filter(|o| o.text != l.text) {
            let b = label_extent(other).unwrap();
            let covers = b[0] - CALLOUT_DOT < x && x < b[2] + CALLOUT_DOT && b[1] - CALLOUT_DOT < y && y < b[3] + CALLOUT_DOT;
            assert!(!covers, "{} over the dot of {}", other.text, l.text);
        }
    }
}
