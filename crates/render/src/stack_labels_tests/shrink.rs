//! A point's label that fits nowhere at its size tries smaller ones (#3898): every place on one
//! line, then on two where it stacks, at each size before the next one down.

use super::*;

const SIZE: f32 = 12.0;
const LEAST: f32 = 6.0;
/// The sizes tried between `SIZE` and `LEAST`.
const SMALLER: [f32; 3] = [10.0, 8.0, LEAST];

/// A map with one town of size `SIZE` whose label shrinks down to `LEAST`.
fn shrinking(name: &str, stack: bool) -> (Map, u32) {
    let (mut m, id) = town(name);
    let c = class(&mut m, id);
    c.size = SIZE;
    c.min_size = Some(LEAST);
    c.stack = stack;
    (m, id)
}

/// The label a town named `text` at size `size` gets with the obstacles of `m`, unshrunk.
fn as_set(m: &Map, v: &View, id: u32, text: &str, size: f32) -> Option<PlacedLabel> {
    let mut m = m.clone();
    let layer = m.layer_mut(id).unwrap();
    layer.dataset.features.set_value(0, 0, Value::Text(text.into()));
    let c = &mut layer.labels.default;
    (c.size, c.min_size, c.stack) = (size, None, false);
    placed(&mut m, v, NAME)
}

/// What should show: the first size and line count that fits on its own.
fn expected(m: &Map, v: &View, id: u32, stack: bool) -> Option<(PlacedLabel, f32)> {
    std::iter::once(SIZE).chain(SMALLER).find_map(|size| {
        let texts = if stack { &[NAME, TWO][..] } else { &[NAME][..] };
        texts.iter().find_map(|t| as_set(m, v, id, t, size)).map(|l| (l, size))
    })
}

/// Markers at many places round the town's label: whichever is in the way, the label that shows is
/// the first size and line count that fits there. Returns the forms that showed.
fn swept(stack: bool) -> std::collections::BTreeSet<(u32, bool)> {
    let v = view();
    let (free, id) = shrinking(NAME, stack);
    let here = placed(&mut free.clone(), &v, NAME).unwrap();
    let (w, h) = (text::label_width(&here), text::block_height(NAME, here.size));
    let mut seen = std::collections::BTreeSet::new();
    // From the label's middle to past its end.
    for step in 0..=16 {
        let dx = w * 0.75 * step as f32 / 16.0;
        for tall in [false, true] {
            let mut m = free.clone();
            obstacle(&mut m, at(&v, (here.x + dx, here.y)), 4.0);
            if tall {
                obstacle(&mut m, at(&v, (here.x, here.y - 1.4 * h)), 4.0);
            }
            let shown = placed(&mut m, &v, NAME);
            match (expected(&m, &v, id, stack), shown) {
                (Some((want, size)), Some(got)) => {
                    assert_eq!(got.text, want.text, "dx {dx}, tall {tall}");
                    assert!((got.size - want.size).abs() < 0.01, "dx {dx}, tall {tall}: {} {}", got.size, want.size);
                    assert!((got.x - want.x).abs() < 0.5 && (got.y - want.y).abs() < 0.5, "dx {dx}: {got:?} {want:?}");
                    seen.insert((size as u32, got.text.contains('\n')));
                }
                (None, None) => {}
                (want, got) => panic!("dx {dx}, tall {tall}: wanted {want:?}, got {got:?}"),
            }
        }
    }
    seen
}

#[test]
fn a_label_shrinks_to_the_first_size_that_fits() {
    let seen = swept(false);
    assert!(seen.contains(&(SIZE as u32, false)), "{seen:?}");
    assert!(seen.iter().any(|&(s, _)| s < SIZE as u32), "{seen:?}");
}

#[test]
fn at_each_size_one_line_comes_before_two() {
    let seen = swept(true);
    assert!(seen.contains(&(SIZE as u32, true)), "two lines before smaller: {seen:?}");
    assert!(seen.iter().any(|&(s, _)| s < SIZE as u32), "{seen:?}");
}

#[test]
fn a_label_that_fits_keeps_its_size() {
    let (mut m, id) = shrinking(NAME, false);
    let v = view();
    let shrinking = placed(&mut m, &v, NAME).unwrap();
    class(&mut m, id).min_size = None;
    assert_eq!(Some(shrinking), placed(&mut m, &v, NAME));
}

#[test]
fn a_minimum_at_or_above_the_size_changes_nothing() {
    let v = view();
    for least in [SIZE, 20.0] {
        let (mut m, id) = shrinking(NAME, false);
        class(&mut m, id).min_size = Some(least);
        block_the_end(&mut m, &v, NAME);
        assert_eq!(placed(&mut m, &v, NAME), None, "{least}");
    }
}

#[test]
fn with_no_size_that_fits_it_is_unplaced_or_called_out_at_its_own() {
    let (mut m, id) = shrinking(NAME, false);
    let v = view();
    let here = placed(&mut m, &v, NAME).unwrap();
    obstacle(&mut m, at(&v, (here.x, here.y)), 200.0);
    m.label_display.show_unplaced = true;
    let r = render(&mut m, &v).unwrap();
    assert_eq!(label_of(&r.labels, NAME), None);
    let unplaced = label_of(&r.unplaced, NAME).unwrap();
    assert_eq!((unplaced.size, unplaced.x, unplaced.y), (here.size, here.x, here.y));
    let (mut m, _) = shrinking(NAME, false);
    class(&mut m, id).callout = Some(200.0);
    obstacle(&mut m, at(&v, (here.x, here.y)), 80.0);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert!(l.collide.callout.is_some());
    assert_eq!(l.size, here.size);
}

#[test]
fn a_label_moved_by_hand_shown_over_others_or_square_to_a_line_is_not_shrunk() {
    let v = view();
    let (mut m, id) = shrinking(NAME, false);
    let end = right_end(&m, &v, NAME);
    let here = placed(&mut m, &v, NAME).unwrap();
    obstacle(&mut m, at(&v, end), 4.0);
    let layer = m.layer_mut(id).unwrap();
    let feature = layer.dataset.features.first().unwrap().id;
    let to = at(&v, (here.x, here.y));
    layer.labels.default.moved = vec![rustgis_map::symbology::MovedLabel { id: feature, at: [to.x, to.y] }];
    assert_eq!(placed(&mut m, &v, NAME).unwrap().size, here.size, "moved by hand");
    class(&mut m, id).moved.clear();
    class(&mut m, id).show_all = true;
    assert_eq!(placed(&mut m, &v, NAME).unwrap().size, here.size, "shown over the others");

    let (mut m, id) = shrinking(NAME, false);
    let mut d = Dataset::new("river", GeometryType::Polyline, vec![Field::new("name", FieldType::Text)]);
    let below = |x: f32| at(&v, (x, 306.0));
    d.push(Some(Geometry::Line(vec![vec![below(200.0), below(600.0)]])), vec![Value::Null]);
    m.add_dataset(d);
    let c = class(&mut m, id);
    c.placement = LabelPlacement::Perpendicular;
    c.square_to = Some(rustgis_map::symbology::SquareTo { layer: "river".into(), within: 20.0, side: Default::default() });
    let square = placed(&mut m, &v, NAME).unwrap();
    let a = square.angle.expect("square to the line");
    let reach = text::label_width(&square) / 2.0 - 3.0;
    let far = if a.sin() > 0.0 { reach } else { -reach };
    obstacle(&mut m, at(&v, (square.center_x() + a.cos() * far, square.y + a.sin() * far)), 4.0);
    assert_eq!(placed(&mut m, &v, NAME), None);
}

#[test]
fn a_size_by_expression_shrinks_from_that_size() {
    let (mut m, id) = shrinking(NAME, false);
    class(&mut m, id).by.size = Some("20".into());
    class(&mut m, id).min_size = Some(8.0);
    let v = view();
    block_the_end(&mut m, &v, NAME);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert!([16.0, 12.0, 8.0].iter().any(|s: &f32| (l.size - s).abs() < 0.01), "{}", l.size);
}

#[test]
fn the_minimum_scales_with_the_labels() {
    let v = view();
    let (mut m, id) = shrinking(NAME, false);
    let plain = placed(&mut m.clone(), &v, NAME).unwrap().size;
    // Closer in than the reference scale: sizes grow with the map.
    m.layer_mut(id).unwrap().reference_scale = Some(750_000.0);
    let full = placed(&mut m.clone(), &v, NAME).unwrap().size;
    assert!(full > plain * 1.5, "{full} {plain}");
    block_the_end(&mut m, &v, NAME);
    let l = placed(&mut m, &v, NAME).unwrap();
    assert!(SMALLER.iter().any(|s| (l.size - full * s / SIZE).abs() < 0.01), "{} {full}", l.size);
}

#[test]
fn a_locked_shrunk_label_comes_back_at_its_size() {
    for stack in [false, true] {
        let (mut m, _) = shrinking(NAME, stack);
        let v = view();
        let here = placed(&mut m, &v, NAME).unwrap();
        // Over the whole one-line label at its size and its two lines, clear of a small one.
        block_the_end(&mut m, &v, NAME);
        obstacle(&mut m, at(&v, (here.x, here.y - 1.4 * text::block_height(NAME, here.size))), 4.0);
        m.label_display.locked = true;
        let first = placed(&mut m, &v, NAME).unwrap();
        assert!(first.size < here.size, "stack {stack}: {first:?}");
        m.layers.retain(|l| l.name != "hospitals");
        let again = placed(&mut m, &v, NAME).unwrap();
        assert_eq!((again.text, again.size, again.x, again.y), (first.text, first.size, first.x, first.y));
    }
}

#[test]
fn turned_and_tilted_views_shrink_alike() {
    for (bearing, pitch) in [(30.0, 0.0), (0.0, 30.0)] {
        let flat = view();
        let v = View { camera: Camera { bearing, pitch, ..flat.camera }, ..flat };
        let (mut m, _) = shrinking(NAME, false);
        let full = placed(&mut m.clone(), &v, NAME).unwrap().size;
        block_the_end(&mut m, &v, NAME);
        let l = placed(&mut m, &v, NAME).unwrap();
        assert!(l.size < full, "bearing {bearing}, pitch {pitch}: {l:?}");
    }
}
