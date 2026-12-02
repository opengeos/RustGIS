//! Feature and table exports refuse to write over the file a layer or table was read from (#3567),
//! as tool outputs already do: a row limit or a definition query would cut the source itself.

use crate::{Project, Session};
use serde_json::json;

/// A folder removed however the test ends.
struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("rustgis-export-own-source-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

const ROWS: &str = "code,name,value\n1,Alpha,10\n2,Beta,20\n3,Gamma,30\n";
const POINTS: &str = r#"{"type":"FeatureCollection","features":[
{"type":"Feature","properties":{"n":1},"geometry":{"type":"Point","coordinates":[1,1]}},
{"type":"Feature","properties":{"n":2},"geometry":{"type":"Point","coordinates":[2,2]}}]}"#;

#[test]
fn export_table_refuses_its_own_csv_and_writes_another() {
    let d = dir("table");
    let source = d.0.join("origem.csv");
    std::fs::write(&source, ROWS).unwrap();
    let mut s = Session::new(Project::default());
    s.run("layer.addData", &json!({"path": source})).unwrap();
    assert!(s.project.tables.iter().any(|t| t.dataset.name == "origem"));

    let error = s.run("share.exportTable", &json!({"table": "origem", "path": source, "limit": 1})).unwrap_err();
    assert!(error.contains("destination is the source of table 'origem'; choose a different output file"), "{error}");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), ROWS);

    let other = d.0.join("first.csv");
    s.run("share.exportTable", &json!({"table": "origem", "path": other, "limit": 1})).unwrap();
    assert_eq!(std::fs::read_to_string(&other).unwrap().lines().count(), 2);
    assert_eq!(std::fs::read_to_string(&source).unwrap(), ROWS);
}

#[test]
fn export_layer_refuses_its_own_geojson_and_writes_another() {
    let d = dir("layer");
    let source = d.0.join("pontos.geojson");
    std::fs::write(&source, POINTS).unwrap();
    let mut s = Session::new(Project::default());
    s.run("layer.addData", &json!({"path": source})).unwrap();
    s.run("layer.definitionQuery", &json!({"layer": "pontos", "where": "n = 1"})).unwrap();

    let error = s.run("share.exportLayer", &json!({"layer": "pontos", "path": source})).unwrap_err();
    assert!(error.contains("destination is the source of layer 'pontos'; choose a different output file"), "{error}");
    assert_eq!(std::fs::read_to_string(&source).unwrap(), POINTS);

    let other = d.0.join("one.geojson");
    s.run("share.exportLayer", &json!({"layer": "pontos", "path": other})).unwrap();
    let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&other).unwrap()).unwrap();
    assert_eq!(written["features"].as_array().unwrap().len(), 1);
}

/// A table added to the GeoPackage a layer was read from leaves that layer's table alone.
#[test]
fn export_layer_adds_a_table_to_its_own_geopackage() {
    let d = dir("gpkg");
    let geojson = d.0.join("pontos.geojson");
    std::fs::write(&geojson, POINTS).unwrap();
    let source = d.0.join("pontos.gpkg");
    let mut s = Session::new(Project::default());
    s.run("layer.addData", &json!({"path": geojson})).unwrap();
    s.run("share.exportLayer", &json!({"layer": "pontos", "path": source})).unwrap();
    s.run("layer.addData", &json!({"path": source, "name": "Stored"})).unwrap();

    let error = s.run("share.exportLayer", &json!({"layer": "pontos", "path": source})).unwrap_err();
    assert!(error.contains("destination is the source of layer 'Stored'"), "{error}");
    s.run("share.exportLayer", &json!({"layer": "pontos", "path": source, "mode": "addTable", "tableName": "copia"})).unwrap();
}
