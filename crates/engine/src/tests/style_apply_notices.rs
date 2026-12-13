//! What `style.apply` says of the labels and areas a saved style brings (#4381, #4382).

use rustgis_data::loss::LossCode;
use rustgis_data::{Coord, Dataset, Geometry, GeometryType};
use serde_json::json;

use crate::Session;

fn coded(s: &Session, mark: u64, code: LossCode) -> Vec<String> {
    s.notices_since(mark).iter().filter(|n| n.loss() == Some(code)).map(|n| n.text.clone()).collect()
}

fn said(s: &Session, mark: u64) -> Vec<String> {
    s.notices_since(mark).iter().map(|n| n.text.clone()).collect()
}

/// A style whose label classes name fields the layer doesn't have labels other fields, and says
/// which classes moved and to what, with a code; one put back on its own layer says nothing.
#[test]
fn a_style_whose_label_fields_are_missing_says_which_classes_label_another() {
    let mut s = super::world();
    s.run("style.new", &json!({"layer": "Countries", "name": "own"})).unwrap();
    // Applied to the layer it was made from: every field is there.
    let mark = s.notice_mark();
    s.run("style.apply", &json!({"layer": "Countries", "name": "own"})).unwrap();
    assert!(coded(&s, mark, LossCode::ChangedLabelField).is_empty(), "{:?}", said(&s, mark));

    let field = s.map().layer_by_name("Countries").unwrap().labels.default.field.clone();
    assert!(!field.is_empty());
    let mut style = s.project.styles[0].clone();
    style.name = "foreign".into();
    style.labels.default.field = "NAME_EN".into();
    let class = |name: &str, field: &str| {
        let mut c = style.labels.default.clone();
        (c.name, c.field) = (name.into(), field.into());
        c
    };
    let mut by_text = class("Shouted", "gone");
    by_text.by.text = Some(format!("upper({field})"));
    style.labels.classes = vec![class("Big", "POP_RANK"), class("Kept", &field), by_text];
    s.project.styles.push(style);

    let mark = s.notice_mark();
    s.run("style.apply", &json!({"layer": "Countries", "name": "foreign"})).unwrap();
    let l = s.map().layer_by_name("Countries").unwrap();
    assert_eq!(l.labels.default.field, field, "Default keeps the layer's own field");
    assert_eq!(l.labels.classes[0].field, field, "Big labels Default's field");
    let notes = coded(&s, mark, LossCode::ChangedLabelField);
    assert_eq!(notes.len(), 1, "{:?}", said(&s, mark));
    let note = &notes[0];
    assert!(note.contains("style foreign"), "{note}");
    assert!(note.contains(&format!("Default labels '{field}' in place of 'NAME_EN'")), "{note}");
    assert!(note.contains(&format!("Big labels '{field}' in place of 'POP_RANK'")), "{note}");
    // A class on a field the layer has, or labelling by an expression that reads, shows the
    // style's text.
    assert!(note.starts_with("2 label class(es)") && !note.contains("Kept") && !note.contains("Shouted"), "{note}");
}

/// A layer with a ring through both poles, its area ambiguous.
fn polar() -> Dataset {
    let ring = [(-180.0, 90.0), (180.0, 90.0), (-90.0, -90.0), (90.0, -80.0), (-180.0, 90.0)];
    let mut ds = Dataset::new("Polar", GeometryType::Polygon, vec![]);
    ds.push(Some(Geometry::Polygon(vec![vec![ring.iter().map(|&(x, y)| Coord::new(x, y)).collect()]])), vec![]);
    ds
}

/// A style labelling by `$area` still says when the layer has a ring whose area is ambiguous, from
/// its counts kept, and says nothing of a layer that has none (#4381).
#[test]
fn a_style_reading_area_says_ambiguous_areas_from_the_kept_counts() {
    let mut s = super::world();
    s.run("style.new", &json!({"layer": "Countries", "name": "by area"})).unwrap();
    s.project.styles[0].labels.default.by.text = Some("$area".into());
    let mark = s.notice_mark();
    s.run("style.apply", &json!({"layer": "Countries", "name": "by area"})).unwrap();
    assert!(!said(&s, mark).iter().any(|t| t.contains("area is ambiguous")), "{:?}", said(&s, mark));

    s.map_mut().add_dataset(polar());
    for _ in 0..2 {
        let mark = s.notice_mark();
        s.run("style.apply", &json!({"layer": "Polar", "name": "by area"})).unwrap();
        let notes: Vec<String> = said(&s, mark).into_iter().filter(|t| t.contains("area is ambiguous")).collect();
        assert_eq!(notes.len(), 1, "{:?}", said(&s, mark));
        assert!(notes[0].contains("for 1 ring(s) in 1 feature(s)"), "{notes:?}");
    }
}
