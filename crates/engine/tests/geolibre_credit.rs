//! What a GeoLibre tool makes keeps the credit of the layers it reads (#5081), one given for an input
//! its manifest lists as a file among them. Its own process: the tool list given here is
//! process-wide.
#![cfg(feature = "geolibre")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test")]

use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster, geotiff};
use rustgis_engine::Session;
use rustgis_engine::cmd::gp::{external_complete, external_start};
use rustgis_engine::project::Project;
use serde_json::json;

fn grid(name: &str, credit: Option<&str>) -> Vec<u8> {
    let gt = GeoTransform { origin_x: 10.0, origin_y: 42.0, pixel_width: 1.0, pixel_height: -1.0 };
    let mut r = Raster::new(name, 2, 2, vec![vec![1.0; 4]], gt, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    r.copyright = credit.map(str::to_string);
    geotiff::write(&r, 0).unwrap()
}

#[test]
fn a_layer_given_for_a_file_input_passes_its_credit_on() {
    use base64::Engine;
    let mut s = Session::new(Project::default());
    let manifests = json!([{"id": "blend", "display_name": "Blend", "category": "Raster", "params": [
        {"name": "input", "io_role": "input", "data_kind": "raster", "required": true},
        {"name": "mask", "io_role": "input", "data_kind": "file", "required": true},
        {"name": "output", "io_role": "output", "data_kind": "raster", "schema": {"kind": "output"}},
    ]}]);
    rustgis_geolibre::set_manifests(&manifests.to_string()).unwrap();
    for (name, credit) in [("scene", "Agency A"), ("clouds", "Agency B"), ("other", "Agency C")] {
        let data = base64::engine::general_purpose::STANDARD.encode(grid(name, Some(credit)));
        s.run("layer.addDataBytes", &json!({"fileName": format!("{name}.tif"), "data": data})).unwrap();
    }
    let run = external_start(&mut s, "geolibre:blend", &json!({"input": "scene", "mask": "clouds"})).unwrap();
    external_complete(&mut s, run.id, Ok((vec![("output.tif".into(), grid("made", None))], Vec::new()))).unwrap();
    let out = s.run("gp.finish", &json!({"id": run.id})).unwrap();
    let id = u32::try_from(out["layers"][0].as_u64().unwrap()).unwrap();
    assert_eq!(s.map().layer(id).unwrap().credit_shown(), Some("Agency A | Agency B"));
}
