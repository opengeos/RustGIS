//! A point's label on two lines where it doesn't fit on one (#3779): every place is tried on one
//! line first, then the same places with the text stacked.

use super::*;
use crate::tests::label;
use rustgis_data::{Dataset, Field, FieldType, Value};
use rustgis_map::layout::TextAlign;
use rustgis_map::{Camera, LabelPlacement};

const NAME: &str = "San Marino";
const TWO: &str = "San\nMarino";

fn view() -> View {
    let camera = Camera { center: lonlat_to_merc(Coord::new(0.0, 0.0)), res: 100.0, bearing: 0.0, pitch: 0.0 };
    View { width: 800.0, height: 600.0, pixels_per_point: 1.0, camera, sky: false }
}

/// The longitude and latitude under a place on the screen.
fn at(v: &View, (x, y): (f32, f32)) -> Coord {
    rustgis_geom::merc_to_lonlat(v.camera.to_map(f64::from(x), f64::from(y), v.width, v.height))
}

fn points(m: &mut Map, layer: &str, at: Coord, name: Option<&str>) -> u32 {
    let mut d = Dataset::new(layer, GeometryType::Point, vec![Field::new("name", FieldType::Text)]);
    d.push(Some(Geometry::Point(at)), vec![name.map_or(Value::Null, |n| Value::Text(n.into()))]);
    m.add_dataset(d)
}

/// A map with one town named `name` at the view's centre, its labels stacking.
fn town(name: &str) -> (Map, u32) {
    let mut m = Map::new("Map");
    let id = points(&mut m, "towns", Coord::new(0.0, 0.0), Some(name));
    let l = m.layer_mut(id).unwrap();
    l.labels.enabled = true;
    l.labels.default.field = "name".into();
    l.labels.default.stack = true;
    (m, id)
}

fn class(m: &mut Map, id: u32) -> &mut rustgis_map::symbology::LabelClass {
    &mut m.layer_mut(id).unwrap().labels.default
}

/// A layer, its labels off, with one marker of `size` points at `p` that labels keep off.
fn obstacle(m: &mut Map, p: Coord, size: f32) {
    let id = points(m, "hospitals", p, None);
    let l = m.layer_mut(id).unwrap();
    l.renderer = rustgis_map::Renderer::Single(rustgis_map::Symbol { size, stroke_width: 0.0, ..l.symbol(0) });
    l.labels.enabled = false;
    l.labels.obstacle_weight = 10;
}

/// The town's label, on one line or two.
fn label_of(labels: &[PlacedLabel], name: &str) -> Option<PlacedLabel> {
    labels.iter().find(|l| l.text.replace('\n', " ") == name).cloned()
}

fn placed(m: &mut Map, v: &View, name: &str) -> Option<PlacedLabel> {
    label_of(&render(m, v).unwrap().labels, name)
}

/// The right end of the town's label as it goes on one line with nothing in its way.
fn right_end(m: &Map, v: &View, name: &str) -> (f32, f32) {
    let mut m = m.clone();
    for l in &mut m.layers {
        l.labels.default.stack = false;
    }
    let l = placed(&mut m, v, name).unwrap();
    (l.center_x() + text::label_width(&l) / 2.0 - 3.0, l.y)
}

/// A small marker where only the end of the one-line label reaches.
fn block_the_end(m: &mut Map, v: &View, name: &str) {
    let end = right_end(m, v, name);
    obstacle(m, at(v, end), 4.0);
}

#[test]
fn a_label_that_fits_stays_on_one_line() {
    let (mut m, id) = town(NAME);
    let v = view();
    let stacking = placed(&mut m, &v, NAME).unwrap();
    class(&mut m, id).stack = false;
    assert_eq!(Some(stacking.clone()), placed(&mut m, &v, NAME));
    assert_eq!(stacking.text, NAME);
}

#[test]
fn one_that_does_not_fit_goes_on_two_lines_aligned_as_its_class_says() {
    let (mut m, id) = town(NAME);
    class(&mut m, id).line_align = TextAlign::Center;
    let v = view();
    block_the_end(&mut m, &v, NAME);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert_eq!(l.text, TWO);
    assert_eq!(l.line_align, TextAlign::Center);
    // Not asked to stack, it is left out as before.
    class(&mut m, id).stack = false;
    assert_eq!(placed(&mut m, &v, NAME), None);
}

#[test]
fn with_nowhere_to_fit_it_is_unplaced_on_one_line() {
    let (mut m, _) = town(NAME);
    let v = view();
    let here = placed(&mut m, &v, NAME).unwrap();
    // (Centred on the label, not on the town: its own point's marker keeps nothing off.)
    obstacle(&mut m, at(&v, (here.x, here.y)), 200.0);
    m.label_display.show_unplaced = true;
    let r = render(&mut m, &v).unwrap();
    assert_eq!(label_of(&r.labels, NAME), None);
    let unplaced = label_of(&r.unplaced, NAME).unwrap();
    assert_eq!((unplaced.text.as_str(), unplaced.x, unplaced.y), (NAME, here.x, here.y));
}

#[test]
fn a_callout_takes_the_text_on_one_line() {
    let (mut m, id) = town(NAME);
    class(&mut m, id).callout = Some(200.0);
    let v = view();
    let here = placed(&mut m, &v, NAME).unwrap();
    obstacle(&mut m, at(&v, (here.x, here.y)), 80.0);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert_eq!(l.text, NAME);
    assert!(l.collide.callout.is_some());
}

#[test]
fn one_word_and_text_already_on_lines_are_not_stacked() {
    let v = view();
    for (name, wrap) in [("Santiagodelestero", 0), ("Alpha Beta Gamma", 10), ("Alpha Beta\nGamma", 0)] {
        let (mut m, id) = town(name);
        class(&mut m, id).wrap_length = wrap;
        let shown = class(&mut m, id).wrap(name);
        let flat = shown.replace('\n', " ");
        block_the_end(&mut m, &v, &flat);
        let r = render(&mut m, &v).unwrap();
        assert!(r.labels.iter().all(|l| l.text.is_empty() || l.text == shown), "{name}: {:?}", r.labels);
        assert_eq!(label_of(&r.labels, &flat), None, "{name}");
    }
}

#[test]
fn a_label_moved_by_hand_or_shown_over_others_is_not_stacked() {
    let v = view();
    let (mut m, id) = town(NAME);
    let end = right_end(&m, &v, NAME);
    let here = {
        let l = placed(&mut m, &v, NAME).unwrap();
        at(&v, (l.x, l.y))
    };
    obstacle(&mut m, at(&v, end), 4.0);
    let layer = m.layer_mut(id).unwrap();
    let feature = layer.dataset.features.first().unwrap().id;
    layer.labels.default.moved = vec![rustgis_map::symbology::MovedLabel { id: feature, at: [here.x, here.y] }];
    assert_eq!(placed(&mut m, &v, NAME).unwrap().text, NAME, "moved by hand");
    class(&mut m, id).moved.clear();
    class(&mut m, id).show_all = true;
    assert_eq!(placed(&mut m, &v, NAME).unwrap().text, NAME, "shown over the others");
}

#[test]
fn a_label_square_to_a_line_is_not_stacked() {
    let v = view();
    let (mut m, id) = town(NAME);
    let mut d = Dataset::new("river", GeometryType::Polyline, vec![Field::new("name", FieldType::Text)]);
    let below = |x: f32| at(&v, (x, 306.0));
    d.push(Some(Geometry::Line(vec![vec![below(200.0), below(600.0)]])), vec![Value::Null]);
    m.add_dataset(d);
    let c = class(&mut m, id);
    c.placement = LabelPlacement::Perpendicular;
    c.square_to = Some(rustgis_map::symbology::SquareTo { layer: "river".into(), within: 20.0, side: Default::default() });
    let square = placed(&mut m, &v, NAME).unwrap();
    assert!(square.angle.is_some(), "square to the line: {square:?}");
    obstacle(&mut m, at(&v, (square.center_x(), square.y)), 4.0);
    let r = render(&mut m, &v).unwrap();
    assert!(r.labels.iter().all(|l| !l.text.contains('\n')), "{:?}", r.labels);
}

#[test]
fn a_locked_stacked_label_comes_back_stacked_where_it_was() {
    let (mut m, _) = town(NAME);
    let v = view();
    block_the_end(&mut m, &v, NAME);
    m.label_display.locked = true;
    let first = placed(&mut m, &v, NAME).unwrap();
    assert_eq!(first.text, TWO);
    assert_eq!(m.label_lock.as_ref().unwrap().iter().map(|(_, w)| w.place).collect::<Vec<_>>(), [1]);
    // The obstacle gone, it stays as locked.
    m.layers.retain(|l| l.name != "hospitals");
    let again = placed(&mut m, &v, NAME).unwrap();
    assert_eq!((again.text.as_str(), again.x, again.y), (TWO, first.x, first.y));
}

#[test]
fn turned_and_tilted_views_stack_alike() {
    for (bearing, pitch) in [(30.0, 0.0), (0.0, 30.0)] {
        let flat = view();
        let v = View { camera: Camera { bearing, pitch, ..flat.camera }, ..flat };
        let (mut m, _) = town(NAME);
        block_the_end(&mut m, &v, NAME);
        assert_eq!(placed(&mut m, &v, NAME).unwrap().text, TWO, "bearing {bearing}, pitch {pitch}");
    }
}

#[test]
fn a_size_by_expression_stacks_at_that_size() {
    let (mut m, id) = town(NAME);
    class(&mut m, id).by.size = Some("20".into());
    let v = view();
    block_the_end(&mut m, &v, NAME);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert_eq!(l.text, TWO);
    assert!((l.size - 20.0).abs() < 0.1, "{}", l.size);
}

/// A label of weight 5 with places at `places` (x, stacked), its text on one line and on two.
fn offer(places: &[(f32, bool)]) -> Candidate {
    let mut l = label(NAME, 100.0, None, 0.0);
    l.y = 100.0;
    let alternatives = places.iter().map(|&(x, stacked)| LabelPlace { stacked, ..LabelPlace::from((x, 100.0)) }).collect();
    Candidate { alternatives, stacked: Some(TWO.into()), ..(l, 1.0, (1, 0, 0, 0)).into() }
}

fn blocker(x: f32) -> PlacedLabel {
    PlacedLabel { x, y: 100.0, ..label("Blocker", x, None, 0.0) }
}

#[test]
fn every_place_on_one_line_comes_before_any_on_two() {
    let places = [(300.0, false), (100.0, true), (300.0, true)];
    let run = |taken: &[f32]| {
        let p = place_labels(vec![offer(&places)], taken.iter().map(|&x| blocker(x)).collect(), 400.0, 200.0, false);
        let l = p.labels.get(taken.len()).map(|l| (l.text.clone(), l.x));
        (l, p.keys.first().map(|k| k.1.place))
    };
    assert_eq!(run(&[]), (Some((NAME.into(), 100.0)), Some(0)));
    assert_eq!(run(&[100.0]), (Some((NAME.into(), 300.0)), Some(1)), "another place on one line first");
    // (Blockers narrower than the one-line name's reach but clear of the stacked one's.)
    let w = text::measure(NAME, 10.0, false);
    let beside = |x: f32| x + w / 2.0 + text::measure("Blocker", 10.0, false) / 2.0 - 4.0;
    assert_eq!(run(&[beside(100.0), beside(300.0)]), (Some((TWO.into(), 100.0)), Some(2)));
    assert_eq!(run(&[100.0, beside(300.0)]), (Some((TWO.into(), 300.0)), Some(3)));
}

#[test]
fn a_stacked_twin_is_still_a_duplicate() {
    let first = || Candidate { priority: 2.0, key: (1, 1, 0, 0), remove_duplicates: Some(500.0), ..offer(&[(100.0, true)]) };
    let second = Candidate {
        remove_duplicates: Some(500.0),
        stacked: None,
        label: PlacedLabel { x: 300.0, y: 100.0, ..label(NAME, 300.0, None, 0.0) },
        ..offer(&[])
    };
    let w = text::measure(NAME, 10.0, false);
    let beside = 100.0 + w / 2.0 + text::measure("Blocker", 10.0, false) / 2.0 - 4.0;
    let p = place_labels(vec![first(), second], vec![blocker(beside)], 400.0, 200.0, false);
    let texts: Vec<_> = p.labels.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Blocker", TWO], "the one on one line is its duplicate");
}

#[test]
fn a_place_only_in_sight_stacked_shows_its_text_on_two_lines() {
    let c = tilt_candidate(offer(&[(300.0, true), (350.0, true)]), &|x, y| (x > 200.0).then_some((x, y))).unwrap();
    assert_eq!((c.label.text.as_str(), c.label.x), (TWO, 300.0));
    assert!(c.alternatives.iter().all(|p| !p.stacked));
}

#[test]
fn the_stacked_text_counts_against_the_label_budget() {
    let c = offer(&[]);
    let without = Candidate { stacked: None, ..c.clone() };
    assert_eq!(Candidate::bytes(&[c]) - Candidate::bytes(&[without]), TWO.len());
}
