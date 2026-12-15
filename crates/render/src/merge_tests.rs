//! A layer drawn with its features merged (#882 piece 8d): neighbours of one class without the
//! outline between them, of two classes with it, and the features themselves still selected.

use super::*;
use rustgis_data::{Dataset, Field, FieldType, Value};

/// Degrees of longitude (or latitude, near the equator) for `px` pixels at 10 m a pixel.
fn deg(px: f64) -> f64 {
    px * 10.0 / 111_319.49
}

/// A square `px` pixels across with its lower left corner at (`x`, `y`) pixels from the centre.
fn square(x: f64, y: f64, px: f64) -> Geometry {
    let c = |a: f64, b: f64| Coord::new(deg(a), deg(b));
    Geometry::Polygon(vec![vec![vec![c(x, y), c(x + px, y), c(x + px, y + px), c(x, y + px), c(x, y)]]])
}

/// Two squares 40 px across meeting at the centre's column, of classes `a` and `b`, filled light
/// blue with a black outline 3 points wide.
pub(super) fn parcels(a: &str, b: &str, merged: bool) -> Map {
    let mut m = Map::new("Map");
    m.basemap = rustgis_map::Basemap::Blank;
    let fields = vec![Field::new("k", FieldType::Text), Field::new("n", FieldType::Text)];
    let mut d = Dataset::new("parcels", GeometryType::Polygon, fields);
    d.push(Some(square(-40.0, -20.0, 40.0)), vec![Value::Text(a.into()), Value::Text("west".into())]);
    d.push(Some(square(0.0, -20.0, 40.0)), vec![Value::Text(b.into()), Value::Text("east".into())]);
    let id = m.add_dataset(d);
    if let Some(l) = m.layer_mut(id) {
        let base = Symbol { fill: Rgba::rgb(150, 190, 230), stroke: Rgba::rgb(0, 0, 0), stroke_width: 3.0, ..l.symbol(0) };
        let all = vec![true; 2];
        let mut r = rustgis_map::Renderer::unique(&l.dataset, &all, "k", rustgis_map::Ramp::Ember, base).unwrap();
        r.map_symbols(|s| *s = Symbol { fill: base.fill, stroke: base.stroke, stroke_width: base.stroke_width, ..*s });
        l.renderer = r;
        l.merged = merged;
    }
    m
}

fn view() -> View {
    View { width: 200.0, height: 200.0, pixels_per_point: 1.0, camera: Camera::new(Coord::new(0.0, 0.0), 10.0), sky: false }
}

/// The colour at `x` pixels right of the centre, on the centre's row.
fn at(r: &Rendered, x: i32) -> tiny_skia::PremultipliedColorU8 {
    r.pixmap.pixels()[(100 * 200 + 100 + x) as usize]
}

fn dark(c: tiny_skia::PremultipliedColorU8) -> bool {
    c.alpha() > 200 && c.red() < 80 && c.green() < 80 && c.blue() < 80
}

#[test]
fn neighbours_of_one_class_merge_without_the_outline_between_them() {
    let mut plain = parcels("a", "a", false);
    let r = render(&mut plain, &view()).unwrap();
    assert!(dark(at(&r, 0)), "unmerged, the shared edge is outlined: {:?}", at(&r, 0));
    let mut merged = parcels("a", "a", true);
    assert!(merged.layers[0].merges());
    let r = render(&mut merged, &view()).unwrap();
    let mid = at(&r, 0);
    assert!(!dark(mid) && mid.blue() > 200, "merged, the shared edge is filled: {mid:?}");
    // The outer edges keep their outline.
    assert!(dark(at(&r, -40)) && dark(at(&r, 39)), "{:?} {:?}", at(&r, -40), at(&r, 39));
    // Drawn again, as panning does, the merge kept with the layer draws the same.
    let again = render(&mut merged, &view()).unwrap();
    assert_eq!(again.pixmap.data(), r.pixmap.data());
    // Held in memory, it merges as set: nothing to say.
    let notes = approximations::take();
    assert!(!notes.iter().any(|n| n.loss == Some(rustgis_data::loss::LossCode::ApproximatedMergedFeatures)), "{notes:?}");
}

#[test]
fn merged_features_keep_their_own_labels() {
    let mut m = parcels("a", "a", true);
    m.layers[0].labels.enabled = true;
    m.layers[0].labels.default.field = "n".into();
    let r = render(&mut m, &view()).unwrap();
    let mut texts: Vec<&str> = r.labels.iter().map(|l| l.text.as_str()).collect();
    texts.sort_unstable();
    assert_eq!(texts, ["east", "west"], "{:?}", r.unplaced.iter().map(|l| &l.text).collect::<Vec<_>>());
}

#[test]
fn an_edit_merges_again() {
    let mut m = parcels("a", "a", true);
    let before = render(&mut m, &view()).unwrap();
    // The east square moved 20 px up: the merge kept from before no longer fits.
    let l = &mut m.layers[0];
    l.dataset.features.set_geometry(1, Some(square(0.0, 0.0, 40.0)));
    l.touch_geometry();
    let after = render(&mut m, &view()).unwrap();
    assert_ne!(after.pixmap.data(), before.pixmap.data());
    // 10 px below the centre, where the east square no longer reaches, the west square's
    // right edge is an outer edge now and outlined.
    let edge = after.pixmap.pixels()[(110 * 200 + 100) as usize];
    assert!(dark(edge), "{edge:?}");
}

#[test]
fn neighbours_of_two_classes_keep_the_outline_between_them() {
    let mut m = parcels("a", "b", true);
    let r = render(&mut m, &view()).unwrap();
    assert!(dark(at(&r, 0)), "{:?}", at(&r, 0));
}

#[test]
fn a_layer_styled_feature_by_feature_draws_its_features_unmerged() {
    let mut m = parcels("a", "a", true);
    m.layers[0].symbol_by.fill = Some("'#96bee6'".into());
    assert!(!m.layers[0].merges());
    let r = render(&mut m, &view()).unwrap();
    assert!(dark(at(&r, 0)), "{:?}", at(&r, 0));
}
