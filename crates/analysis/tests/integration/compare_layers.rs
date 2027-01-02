//! Compare Layers (#6395) through the public tool dispatch: what was added, removed or changed
//! between two versions of a layer or table, paired by key.
use rustgis_analysis::{Inputs, Output, ToolResult};
use rustgis_data::loss::LossCode;
use rustgis_data::raster::Crs;
use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Shape, Value, Zm};
use serde_json::{Value as Json, json};

struct Versions {
    new: Dataset,
    old: Dataset,
}
impl Inputs for Versions {
    fn dataset(&self, name: &str) -> Option<&Dataset> {
        match name {
            "new" => Some(&self.new),
            "old" => Some(&self.old),
            _ => None,
        }
    }
    fn selection(&self, _: &str) -> &[usize] {
        &[]
    }
}

fn pts(r: &[(f64, f64)]) -> Vec<Coord> {
    r.iter().map(|&(x, y)| Coord::new(x, y)).collect()
}
fn polygon(parts: &[&[(f64, f64)]]) -> Geometry {
    Geometry::Polygon(parts.iter().map(|ring| vec![pts(ring)]).collect())
}
fn point(x: f64, y: f64) -> Geometry {
    Geometry::Point(Coord::new(x, y))
}
fn text(t: &str) -> Value {
    Value::Text(t.into())
}

/// A layer of `id` (Integer) and `name` (Text); a table when `ty` is `None`.
fn layer(name: &str, ty: GeometryType, rows: Vec<(Value, &str, Option<Geometry>)>) -> Dataset {
    let fields = vec![Field::new("id", FieldType::Integer), Field::new("name", FieldType::Text)];
    let mut ds = Dataset::new(name, ty, fields);
    for (id, value, g) in rows {
        ds.push_next(g, vec![id, text(value)]);
    }
    ds
}

fn run(v: &Versions, extra: Json) -> Result<ToolResult, String> {
    let mut p = json!({"input": "new", "base": "old", "key": "id"});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    rustgis_analysis::run("compareLayers", v, &p)
}
fn output(r: &ToolResult) -> &Dataset {
    match &r.output {
        Output::Layer(ds) | Output::Table(ds) => ds,
        o => panic!("{o:?}"),
    }
}
/// `(id, change, changed_fields)` of every output record.
fn changes(r: &ToolResult) -> Vec<(String, String, String)> {
    let ds = output(r);
    let at = |name: &str| ds.field_index(name).unwrap_or_else(|| panic!("no field {name}"));
    (0..ds.features.len())
        .map(|row| {
            let show = |name: &str| ds.value(row, at(name)).to_string();
            (show("id"), show("change"), show("changed_fields"))
        })
        .collect()
}
fn row(id: &str, change: &str, fields: &str) -> (String, String, String) {
    (id.into(), change.into(), fields.into())
}
fn said(r: &ToolResult) -> String {
    r.messages.iter().cloned().chain(r.losses.iter().map(|l| l.text.clone())).collect::<Vec<_>>().join("\n")
}

#[test]
fn each_record_is_added_removed_changed_or_unchanged() {
    let points = |name, rows: &[(i64, &str, f64)]| {
        layer(name, GeometryType::Point, rows.iter().map(|&(id, v, x)| (Value::Int(id), v, Some(point(x, 0.0)))).collect())
    };
    let v = Versions {
        old: points("old", &[(1, "gone", 1.0), (2, "a", 2.0), (3, "b", 3.0), (4, "c", 4.0)]),
        new: points("new", &[(2, "a2", 2.0), (3, "b", 3.5), (4, "c", 4.0), (5, "d", 5.0)]),
    };
    let r = run(&v, json!({"keepUnchanged": "Yes"})).unwrap();
    assert_eq!(
        changes(&r),
        [
            row("2", "changed", "name"),
            row("3", "changed", "geometry"),
            row("4", "unchanged", ""),
            row("5", "added", ""),
            row("1", "removed", ""),
        ]
    );
    // The removed record keeps the old values and geometry.
    let ds = output(&r);
    assert_eq!(ds.value(4, 1).to_string(), "gone");
    assert_eq!(ds.features.row(4).and_then(|f| f.geometry().map(|g| g.into_owned())), Some(point(1.0, 0.0)));
    assert!(said(&r).contains("1 added, 1 removed, 2 changed, 1 unchanged"), "{}", said(&r));
    assert!(r.losses.is_empty(), "{:?}", r.losses);
    assert_eq!(r.messages.len(), 1, "{:?}", r.messages);
    assert_eq!(changes(&run(&v, json!({})).unwrap()).len(), 4, "unchanged records are left out by default");
}

#[test]
fn a_ring_started_elsewhere_and_parts_reordered_are_unchanged() {
    let a: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)];
    let turned: &[(f64, f64)] = &[(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
    let b: &[(f64, f64)] = &[(5.0, 5.0), (6.0, 5.0), (6.0, 6.0), (5.0, 5.0)];
    let v = Versions {
        old: layer("old", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[a, b])))]),
        new: layer("new", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[b, turned])))]),
    };
    for tolerance in [0.0, 1.0] {
        assert_eq!(changes(&run(&v, json!({"tolerance": tolerance})).unwrap()), []);
    }
}

#[test]
fn a_vertex_moved_half_a_metre_is_within_a_tolerance_of_one() {
    // 0.5 m of latitude is about 4.52e-6 degrees.
    let old: &[(f64, f64)] = &[(0.0, 0.0), (0.001, 0.0), (0.001, 0.001), (0.0, 0.0)];
    let moved: &[(f64, f64)] = &[(0.0, 0.0), (0.001, 0.0), (0.001, 0.001_004_52), (0.0, 0.0)];
    let v = Versions {
        old: layer("old", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[old])))]),
        new: layer("new", GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[moved])))]),
    };
    assert_eq!(changes(&run(&v, json!({})).unwrap()), [row("1", "changed", "geometry")]);
    assert_eq!(changes(&run(&v, json!({"tolerance": 1})).unwrap()), []);
    for bad in [json!(-1), json!("1e400"), json!("near")] {
        assert!(run(&v, json!({"tolerance": bad})).is_err(), "{bad}");
    }
}

#[test]
fn repeated_keys_are_refused_and_null_keys_counted() {
    let table = |name, ids: &[Value]| layer(name, GeometryType::None, ids.iter().map(|id| (id.clone(), "x", None)).collect());
    let repeated = Versions { old: table("old", &[Value::Int(7), Value::Int(7), Value::Int(8)]), new: table("new", &[Value::Int(7)]) };
    let err = run(&repeated, json!({})).unwrap_err();
    assert!(err.contains("'old'") && err.contains("1 key on more than one record") && err.contains('7'), "{err}");

    let nulls =
        Versions { old: table("old", &[Value::Null, Value::Int(1)]), new: table("new", &[Value::Int(1), Value::Null, Value::Null]) };
    let r = run(&nulls, json!({})).unwrap();
    assert!(matches!(r.output, Output::Table(_)), "two tables give a table");
    assert_eq!(changes(&r), [], "a table against itself has no changes");
    let text = said(&r);
    assert!(text.contains("2 records of 'new' have a null key"), "{text}");
    assert!(text.contains("1 record of 'old' has a null key"), "{text}");
    let left_out = r.losses.iter().filter(|l| l.code == LossCode::DroppedFeature).count();
    assert_eq!(left_out, 2, "{:?}", r.losses);
}

#[test]
fn a_changed_type_and_a_field_of_one_version_only_are_said() {
    let old = {
        let fields = vec![Field::new("id", FieldType::Integer), Field::new("code", FieldType::Text), Field::new("note", FieldType::Text)];
        let mut ds = Dataset::new("old", GeometryType::None, fields);
        ds.push_next(None, vec![Value::Int(1), text("5"), text("n")]);
        ds.push_next(None, vec![Value::Int(2), text("A"), text("kept")]);
        ds
    };
    let new = {
        let fields = vec![Field::new("ID", FieldType::Integer), Field::new("code", FieldType::Integer)];
        let mut ds = Dataset::new("new", GeometryType::None, fields);
        ds.push_next(None, vec![Value::Int(1), Value::Int(5)]);
        ds
    };
    let r = run(&Versions { old, new }, json!({})).unwrap();
    let ds = output(&r);
    // 5 and "5" differ, and the removed record's "A" widens the column to hold it.
    assert_eq!(ds.fields.get(1).map(|f| f.ty), Some(FieldType::Text));
    assert_eq!((ds.value(0, 1).to_string(), ds.value(1, 1).to_string()), ("5".into(), "A".into()));
    let said = said(&r);
    assert!(said.contains("Field 'code' changed type from Text to Long"), "{said}");
    assert!(said.contains("'code' was made Text"), "{said}");
    assert!(r.losses.iter().any(|l| l.code == LossCode::DroppedColumn && l.text.contains("'note'")), "{:?}", r.losses);
}

#[test]
fn a_key_that_changed_type_is_said() {
    let table = |name, ty, id: Value| {
        let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", ty)]);
        ds.push_next(None, vec![id]);
        ds
    };
    let v = Versions { old: table("old", FieldType::Text, text("5")), new: table("new", FieldType::Integer, Value::Int(5)) };
    let said = said(&run(&v, json!({})).unwrap());
    assert!(said.contains("Field 'id' changed type from Text to Long"), "{said}");
}

#[test]
fn a_whole_number_past_2_to_the_53_equals_the_same_double() {
    let table = |name, ty, v: Value| {
        let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", FieldType::Integer), Field::new("n", ty)]);
        ds.push_next(None, vec![Value::Int(1), v]);
        ds
    };
    let v = Versions {
        old: table("old", FieldType::Double, Value::Float(18_014_398_509_481_984.0)),
        new: table("new", FieldType::Integer, Value::Int(1 << 54)),
    };
    assert_eq!(changes(&run(&v, json!({})).unwrap()), []);
}

/// A ring around the north pole, westward: under the left-hand rule its interior is the larger side.
fn polar() -> Geometry {
    polygon(&[&[(0.0, 80.0), (-90.0, 80.0), (180.0, 80.0), (90.0, 80.0), (0.0, 80.0)]])
}

#[test]
fn which_side_of_a_ring_round_a_pole_is_inside_is_compared_and_kept() {
    let caps = |name, left: bool| {
        let mut ds = layer(name, GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polar()))]);
        ds.polygon_on_left = left;
        ds
    };
    let r = run(&Versions { old: caps("old", true), new: caps("new", false) }, json!({})).unwrap();
    assert_eq!(changes(&r), [row("1", "changed", "geometry")]);
    assert!(r.losses.is_empty(), "only new records are written: {:?}", r.losses);

    let same = run(&Versions { old: caps("old", true), new: caps("new", true) }, json!({"keepUnchanged": "Yes"})).unwrap();
    assert_eq!(changes(&same), [row("1", "unchanged", "")]);
    assert!(output(&same).polygon_on_left, "the sources' rule is kept");

    // A removed record from a flagged source beside records from an unflagged one.
    let mut new = caps("new", false);
    new.features = Default::default();
    new.push_next(Some(polar()), vec![Value::Int(2), text("y")]);
    let mixed = run(&Versions { old: caps("old", true), new }, json!({})).unwrap();
    assert!(!output(&mixed).polygon_on_left);
    assert!(mixed.losses.iter().any(|l| l.code == LossCode::DroppedRingSide && l.text.contains("1 ring")), "{:?}", mixed.losses);
}

#[test]
fn a_removed_date_time_keeps_its_moment_in_the_new_fields_zone() {
    let seen = |name, zone: &str, rows: &[i64]| {
        let field = Field { zone: rustgis_data::Zone::find(zone), ..Field::new("seen", FieldType::DateTime) };
        let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", FieldType::Integer), field]);
        for &id in rows {
            let noon = rustgis_data::DateTime::parse("2026-01-01T12:00:00").unwrap();
            ds.push_next(None, vec![Value::Int(id), Value::DateTime(noon)]);
        }
        ds
    };
    let v = Versions { old: seen("old", "America/New_York", &[1]), new: seen("new", "UTC", &[]) };
    let r = run(&v, json!({})).unwrap();
    let ds = output(&r);
    let moment = ds.value(0, 1).moment_key(ds.zone_of(1));
    assert_eq!(moment, v.old.value(0, 1).moment_key(v.old.zone_of(1)), "17:00 UTC, not {}", ds.value(0, 1));
}

/// The old version as the run gives it (converted) and as it is held (`held`).
struct Held {
    versions: Versions,
    held: Dataset,
}
impl Inputs for Held {
    fn dataset(&self, name: &str) -> Option<&Dataset> {
        self.versions.dataset(name)
    }
    fn own_dataset(&self, name: &str) -> Option<Result<&Dataset, String>> {
        if name == "old" { Some(Ok(&self.held)) } else { self.dataset(name).map(Ok) }
    }
    fn selection(&self, _: &str) -> &[usize] {
        &[]
    }
}

#[test]
fn an_old_version_in_another_system_is_said_to_be_reprojected() {
    let points = |name| layer(name, GeometryType::Point, vec![(Value::Int(1), "x", Some(point(1.0, 2.0)))]);
    for (crs, reprojected) in [(Crs::WebMercator, true), (Crs::LonLat, false)] {
        let mut held = points("old");
        held.held_in = crs;
        let inputs = Held { versions: Versions { old: points("old"), new: points("new") }, held };
        let r = rustgis_analysis::run("compareLayers", &inputs, &json!({"input": "new", "base": "old", "key": "id"})).unwrap();
        assert_eq!(said(&r).contains("was reprojected; set a tolerance"), reprojected, "{}", said(&r));
    }
}

#[test]
fn one_reversed_ring_of_two_round_the_poles_is_a_change() {
    let north: &[(f64, f64)] = &[(0.0, 80.0), (-90.0, 80.0), (180.0, 80.0), (90.0, 80.0), (0.0, 80.0)];
    let south: &[(f64, f64)] = &[(0.0, -80.0), (-90.0, -80.0), (180.0, -80.0), (90.0, -80.0), (0.0, -80.0)];
    let turned: Vec<(f64, f64)> = south.iter().rev().copied().collect();
    let caps = |name, second: &[(f64, f64)]| {
        let mut ds = layer(name, GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[north, second])))]);
        ds.polygon_on_left = true;
        ds
    };
    let v = Versions { old: caps("old", south), new: caps("new", &turned) };
    for tolerance in [0, 1] {
        assert_eq!(changes(&run(&v, json!({"tolerance": tolerance})).unwrap()), [row("1", "changed", "geometry")], "{tolerance}");
    }
    let same = Versions { old: caps("old", south), new: caps("new", south) };
    assert_eq!(changes(&run(&same, json!({})).unwrap()), []);
}

#[test]
fn a_removed_date_time_with_no_moment_in_range_is_refused() {
    let seen = |name, zone: &str, rows: usize| {
        let field = Field { zone: rustgis_data::Zone::find(zone), ..Field::new("seen", FieldType::DateTime) };
        let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", FieldType::Integer), field]);
        for _ in 0..rows {
            let last = rustgis_data::DateTime::parse("9999-12-31T23:59:59").unwrap();
            ds.push_next(None, vec![Value::Int(1), Value::DateTime(last)]);
        }
        ds
    };
    // Midnight at the end of 9999 in Chicago is in year 10000 in UTC, which no date-time holds.
    let v = Versions { old: seen("old", "America/Chicago", 1), new: seen("new", "UTC", 0) };
    let err = run(&v, json!({})).unwrap_err();
    assert!(err.contains("9999-12-31T23:59:59") && err.contains("'seen'") && err.contains("time zone"), "{err}");
}

#[test]
fn a_change_of_heights_or_measures_only_is_a_loss_with_its_count() {
    let lines = |name, heights: [f64; 2]| {
        let mut ds = layer(name, GeometryType::Polyline, vec![]);
        for (id, z) in [(1, heights[0]), (2, heights[1])] {
            let line = Geometry::Line(vec![pts(&[(0.0, 0.0), (1.0, 0.0)])]);
            let zm = Zm::new(Some(vec![z, 5.0]), None).unwrap();
            ds.push_next_shape(Some(Shape::with_zm(line, zm).unwrap()), vec![Value::Int(id), text("x")]);
        }
        ds
    };
    let r = run(&Versions { old: lines("old", [1.0, 2.0]), new: lines("new", [1.0, 3.0]) }, json!({})).unwrap();
    assert_eq!(changes(&r), [], "heights and measures aren't compared");
    assert!(r.losses.iter().any(|l| l.code == LossCode::DroppedZm && l.text.contains("1 record")), "{:?}", r.losses);
    let same = run(&Versions { old: lines("old", [1.0, 2.0]), new: lines("new", [1.0, 2.0]) }, json!({})).unwrap();
    assert!(same.losses.is_empty(), "{:?}", same.losses);
    assert_eq!(same.messages.len(), 1, "{:?}", same.messages);
}

#[test]
fn a_date_time_in_a_text_column_is_written_as_it_reads() {
    let table = |name, field: Field, rows: Vec<(i64, Value)>| {
        let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", FieldType::Integer), field]);
        for (id, v) in rows {
            ds.push_next(None, vec![Value::Int(id), v]);
        }
        ds
    };
    let chicago = Field { zone: rustgis_data::Zone::find("America/Chicago"), ..Field::new("seen", FieldType::DateTime) };
    for written in ["2026-01-01T12:00:00", "9999-12-31T23:59:59"] {
        let moment = Value::DateTime(rustgis_data::DateTime::parse(written).unwrap());
        let v = Versions {
            old: table("old", chicago.clone(), vec![(1, moment.clone())]),
            new: table("new", Field::new("seen", FieldType::Text), vec![]),
        };
        let r = run(&v, json!({})).unwrap();
        assert_eq!(output(&r).value(0, 1).to_string(), moment.view().to_string());
    }
}

#[test]
fn a_flagged_layer_with_no_rings_needs_no_conversion() {
    let points = |name| {
        let mut ds = layer(name, GeometryType::Point, vec![(Value::Int(1), "x", Some(point(1.0, 2.0)))]);
        ds.polygon_on_left = true;
        ds.held_in = Crs::Epsg(65535);
        ds
    };
    let r = run(&Versions { old: points("old"), new: points("new") }, json!({})).unwrap();
    assert_eq!(changes(&r), []);
}

/// Whether a run against an old line with heights 1 and 5 says heights differ.
fn heights_lost(xy: &[(f64, f64)], z: [f64; 2], tolerance: i64) -> bool {
    let line = |name, xy: &[(f64, f64)], z: [f64; 2]| {
        let mut ds = layer(name, GeometryType::Polyline, vec![]);
        let shape = Shape::with_zm(Geometry::Line(vec![pts(xy)]), Zm::new(Some(z.to_vec()), None).unwrap()).unwrap();
        ds.push_next_shape(Some(shape), vec![Value::Int(1), text("x")]);
        ds
    };
    let v = Versions { old: line("old", &[(0.0, 0.0), (1.0, 0.0)], [1.0, 5.0]), new: line("new", xy, z) };
    run(&v, json!({"tolerance": tolerance})).unwrap().losses.iter().any(|l| l.code == LossCode::DroppedZm)
}

#[test]
fn heights_follow_their_vertices_within_a_tolerance() {
    // About 0.1 m north: within a tolerance of one metre.
    let near: &[(f64, f64)] = &[(0.0, 0.000_001), (1.0, 0.000_001)];
    assert!(heights_lost(near, [5.0, 1.0], 1), "heights swapped within the tolerance");
    assert!(!heights_lost(near, [1.0, 5.0], 1), "the same heights within the tolerance");
}

#[test]
fn heights_are_compared_where_the_shape_changed_too() {
    let moved: &[(f64, f64)] = &[(0.0, 0.0), (2.0, 0.0)];
    assert!(heights_lost(moved, [1.0, 7.0], 0), "a height changed with the shape");
    assert!(!heights_lost(moved, [1.0, 5.0], 0), "a vertex moved with its height");
    assert!(heights_lost(&[(1.0, 0.0), (0.0, 0.0)], [1.0, 5.0], 0), "heights left behind by a reversed line");
}

#[test]
fn a_ring_whose_side_of_a_pole_cannot_be_read_is_said() {
    let cap = [(0.0, 80.0), (f64::NAN, 80.0), (180.0, 80.0), (90.0, 80.0), (0.0, 80.0)];
    let caps = |name, left: bool| {
        let mut ds = layer(name, GeometryType::Polygon, vec![(Value::Int(1), "x", Some(polygon(&[&cap])))]);
        ds.polygon_on_left = left;
        ds
    };
    let said_of = |left| {
        let r = run(&Versions { old: caps("old", left), new: caps("new", left) }, json!({})).unwrap();
        assert_eq!(changes(&r), []);
        r.losses
    };
    let losses = said_of(true);
    assert!(losses.iter().any(|l| l.code == LossCode::DroppedRingSide && l.text.contains("1 record")), "{losses:?}");
    assert!(said_of(false).is_empty());
}

#[test]
fn heights_swapped_between_vertices_closer_than_the_tolerance_are_said() {
    let shaped = |name, g: Geometry, z: &[f64]| {
        let mut ds = layer(name, g.kind(), vec![]);
        let shape = Shape::with_zm(g, Zm::new(Some(z.to_vec()), None).unwrap()).unwrap();
        ds.push_next_shape(Some(shape), vec![Value::Int(1), text("x")]);
        ds
    };
    let lost = |old: Dataset, new: Dataset| {
        let r = run(&Versions { old, new }, json!({"tolerance": 1})).unwrap();
        assert_eq!(changes(&r), []);
        r.losses.iter().any(|l| l.code == LossCode::DroppedZm)
    };
    // Vertices about 0.1 m apart.
    let line = || Geometry::Line(vec![pts(&[(0.0, 0.0), (0.000_001, 0.0)])]);
    assert!(lost(shaped("old", line(), &[1.0, 5.0]), shaped("new", line(), &[5.0, 1.0])));
    // A ring started elsewhere and turned round takes its heights with it.
    let ring = polygon(&[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 0.0)]]);
    let turned = polygon(&[&[(1.0, 1.0), (1.0, 0.0), (0.0, 0.0), (1.0, 1.0)]]);
    let old = shaped("old", ring.clone(), &[1.0, 2.0, 3.0, 1.0]);
    assert!(!lost(old.clone(), shaped("new", turned.clone(), &[3.0, 2.0, 1.0, 3.0])));
    assert!(lost(old, shaped("new", turned, &[3.0, 1.0, 2.0, 3.0])));
}

/// Two standalone tables given by their ids, 1 the new version and 2 the old, with a selection in the new one.
struct ById {
    tables: [Dataset; 2],
    selected: Vec<usize>,
}
impl Inputs for ById {
    fn dataset(&self, _: &str) -> Option<&Dataset> {
        None
    }
    fn table(&self, id: u32) -> Option<&Dataset> {
        self.tables.get(usize::try_from(id).ok()?.checked_sub(1)?)
    }
    fn table_selection(&self, id: u32) -> &[usize] {
        if id == 1 { &self.selected } else { &[] }
    }
    fn selection(&self, _: &str) -> &[usize] {
        &[]
    }
}

#[test]
fn a_selection_in_one_version_only_is_said_of_tables_given_by_id_too() {
    let table = |name| layer(name, GeometryType::None, (1..=3).map(|id| (Value::Int(id), "x", None)).collect());
    for (selected, left_out) in [(vec![0], true), (vec![], false), (vec![0, 1, 2], false)] {
        let inputs = ById { tables: [table("new"), table("old")], selected };
        let r = rustgis_analysis::run("compareLayers", &inputs, &json!({"input": 1, "base": 2, "key": "id"})).unwrap();
        assert_eq!(changes(&r).len(), if left_out { 2 } else { 0 });
        assert_eq!(said(&r).contains("which leaves out 2 records; a record left out reads as removed"), left_out, "{}", said(&r));
    }
}

#[test]
fn a_field_already_called_change_is_compared_and_kept() {
    let table = |name, change: &str| {
        let fields = vec![Field::new("id", FieldType::Integer), Field::new("Change", FieldType::Text)];
        let mut ds = Dataset::new(name, GeometryType::None, fields);
        ds.push_next(None, vec![Value::Int(1), text(change)]);
        ds
    };
    let r = run(&Versions { old: table("old", "added"), new: table("new", "removed") }, json!({})).unwrap();
    let ds = output(&r);
    assert_eq!(ds.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["id", "Change", "change_2", "changed_fields"]);
    let row: Vec<_> = (1..4).map(|f| ds.value(0, f).to_string()).collect();
    assert_eq!(row, ["removed", "changed", "Change"]);
}

#[test]
fn an_empty_geometry_equals_none() {
    let of = |name, geometry| layer(name, GeometryType::Polygon, vec![(Value::Int(1), "x", geometry)]);
    let square = || Some(polygon(&[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 0.0)]]));
    for empty in [Geometry::Polygon(vec![]), Geometry::Polygon(vec![vec![]])] {
        let run = |new, old| changes(&run(&Versions { old: of("old", old), new: of("new", new) }, json!({})).unwrap());
        assert_eq!(run(Some(empty.clone()), None), []);
        assert_eq!(run(None, Some(empty.clone())), []);
        assert_eq!(run(square(), Some(empty)), [row("1", "changed", "geometry")]);
    }
}
