//! A GeoParquet of several geometry columns: each a layer of its own, as `info.fileLayers` lists
//! them and `"layer"` picks one.

use serde_json::json;

use crate::{Project, Session};

/// Two buildings, each with its outline's point (`geometry`, the main column) and a `centroid`
/// elsewhere, both declared in the `geo` metadata, and a number `n`. With `one`, the centroid
/// column is left out.
fn buildings(one: bool) -> Vec<u8> {
    use parquet::data_type::{ByteArray, ByteArrayType, Int32Type};
    let message = if one {
        "message schema { required binary geometry; optional int32 n; }"
    } else {
        "message schema { required binary geometry; required binary centroid; optional int32 n; }"
    };
    let schema = std::sync::Arc::new(parquet::schema::parser::parse_message_type(message).unwrap());
    let column = json!({"encoding": "WKB", "geometry_types": ["Point"]});
    let columns = if one { json!({"geometry": column}) } else { json!({"geometry": column, "centroid": column}) };
    let geo = json!({"version": "1.1.0", "primary_column": "geometry", "columns": columns}).to_string();
    let props = parquet::file::properties::WriterProperties::builder()
        .set_key_value_metadata(Some(vec![parquet::file::metadata::KeyValue::new("geo".to_string(), geo)]))
        .build();
    let mut out = Vec::new();
    let mut w = parquet::file::writer::SerializedFileWriter::new(&mut out, schema, std::sync::Arc::new(props)).unwrap();
    let mut rg = w.next_row_group().unwrap();
    let wkb = |(x, y): (f64, f64)| {
        let mut b = vec![1_u8, 1, 0, 0, 0];
        b.extend(x.to_le_bytes());
        b.extend(y.to_le_bytes());
        ByteArray::from(b)
    };
    let mut points = vec![[(1.0, 2.0), (3.0, 4.0)]];
    if !one {
        points.push([(10.0, 20.0), (30.0, 40.0)]);
    }
    for p in points {
        let mut col = rg.next_column().unwrap().unwrap();
        col.typed::<ByteArrayType>().write_batch(&p.map(wkb), None, None).unwrap();
        col.close().unwrap();
    }
    let mut col = rg.next_column().unwrap().unwrap();
    col.typed::<Int32Type>().write_batch(&[7, 8], Some(&[1, 1]), None).unwrap();
    col.close().unwrap();
    rg.close().unwrap();
    w.close().unwrap();
    out
}

/// The first feature's point of a layer's features.
fn first_point(ds: &rustgis_data::Dataset) -> (f64, f64) {
    match ds.features.row(0).and_then(|f| f.geometry().cloned()) {
        Some(rustgis_data::Geometry::Point(c)) => (c.x, c.y),
        other => panic!("{other:?}"),
    }
}

/// Listed one layer for each geometry column; each added by name, linked or copied, read from its
/// column with the other left out and said; a linked one reopens at the same column.
#[test]
fn each_geometry_column_of_a_geoparquet_is_a_layer() {
    let dir = std::env::temp_dir().join(format!("rustgis-parquet-geometries-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("buildings.parquet");
    std::fs::write(&path, buildings(false)).unwrap();
    let mut s = Session::new(Project::default());
    let listed = s.run("info.fileLayers", &json!({"path": path})).unwrap();
    assert_eq!(listed["layers"], json!(["geometry", "centroid"]), "{listed}");
    let mark = s.notice_mark();
    s.run("layer.addData", &json!({"path": path, "layer": "centroid", "stream": true})).unwrap();
    let said: Vec<String> = s.notices_since(mark).iter().map(|n| n.text.clone()).collect();
    assert!(said.iter().any(|t| t.contains("geometry (geometry)")), "{said:?}");
    let layer = s.map().layers.iter().find(|l| l.is_streamed()).unwrap();
    assert_eq!(layer.name, "buildings (centroid)");
    assert_eq!(first_point(&layer.load_all().unwrap()), (10.0, 20.0));
    let saved = serde_json::to_value(&s.project).unwrap();
    assert_eq!(saved["requires"], json!([crate::project::PARQUET_GEOMETRY_COLUMN]));
    assert_eq!(saved["maps"][0]["layers"][0]["source"]["table"], json!("centroid"));
    let mut t = Session::new(Project::default());
    t.run("project.openText", &json!({"text": saved.to_string()})).unwrap();
    assert_eq!(first_point(&t.map().layers.iter().find(|l| l.is_streamed()).unwrap().load_all().unwrap()), (10.0, 20.0));
    // Copied, and without a name: the main column, as before.
    let mut c = Session::new(Project::default());
    c.run("layer.addData", &json!({"path": path, "layer": "centroid", "stream": false})).unwrap();
    c.run("layer.addData", &json!({"path": path, "stream": false})).unwrap();
    let named = |name: &str| first_point(&c.map().layers.iter().find(|l| l.name == name).unwrap().dataset);
    assert_eq!(named("buildings (centroid)"), (10.0, 20.0));
    assert_eq!(named("buildings"), (1.0, 2.0));
    // A name that is no geometry column is refused with those there are.
    let e = c.run("layer.addData", &json!({"path": path, "layer": "nope"})).unwrap_err();
    assert!(e.contains("its geometry columns are 'geometry', 'centroid'"), "{e}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Uploaded, a geometry column is picked by name too, and kept with the file.
#[test]
fn an_uploaded_geoparquets_geometry_column_is_picked() {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(buildings(false));
    let mut s = Session::new(Project::default());
    s.run("layer.addDataBytes", &json!({"fileName": "buildings.parquet", "data": data, "layer": "centroid", "stream": false})).unwrap();
    assert_eq!(first_point(&s.map().layers[0].dataset), (10.0, 20.0));
    assert_eq!(s.map().layers[0].name, "buildings (centroid)");
}

/// A file of one geometry column lists and adds as it did: its file name the one layer, which
/// `"layer"` may name.
#[test]
fn a_geoparquet_of_one_geometry_column_is_as_it_was() {
    let dir = std::env::temp_dir().join(format!("rustgis-parquet-geometry-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("buildings.parquet");
    std::fs::write(&path, buildings(true)).unwrap();
    let mut s = Session::new(Project::default());
    let listed = s.run("info.fileLayers", &json!({"path": path})).unwrap();
    assert_eq!(listed["layers"], json!(["buildings"]), "{listed}");
    s.run("layer.addData", &json!({"path": path, "layer": "buildings", "stream": false})).unwrap();
    assert_eq!(s.map().layers[0].name, "buildings");
    assert_eq!(first_point(&s.map().layers[0].dataset), (1.0, 2.0));
    std::fs::remove_dir_all(&dir).ok();
}
