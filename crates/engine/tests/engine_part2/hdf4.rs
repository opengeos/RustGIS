//! HDF4 files (`.hdf`, MODIS) added by path and as bytes, without GDAL (#396).
use super::*;

const GRIDS: &[u8] = include_bytes!("../../../data/tests/data/hdf4/grids.hdf");

fn upload(s: &mut Session, more: Value) -> Result<Value, String> {
    use base64::Engine;
    let mut p = json!({"fileName": "grids.hdf", "data": base64::engine::general_purpose::STANDARD.encode(GRIDS)});
    p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    s.run("layer.addDataBytes", &p)
}

/// The one raster layer: its name, the subdataset it keeps, and its first cells.
fn only(s: &Session) -> (String, Option<String>, Vec<f32>) {
    let [layer] = s.map().layers.as_slice() else { panic!("{} layers", s.map().layers.len()) };
    let r = layer.raster.as_ref().unwrap();
    (layer.name.clone(), r.subdataset.clone(), r.preview_ok("test fixture").unwrap().bands[0].data[..13].to_vec())
}

fn others_named(s: &Session) -> usize {
    s.notices.iter().filter(|n| n.text.contains("it has 11 more variables (xy, byx,")).count()
}

fn reopened(s: &Session) -> Session {
    let saved = serde_json::to_string(&s.project).unwrap();
    let mut t = crate::common::new_session(Project::default());
    t.run("project.openText", &json!({"text": saved})).unwrap();
    t
}

/// An upload keeps its file, so the project opens again with the raster it was added with and
/// doesn't name the others twice; undone, the layer is gone.
#[test]
fn an_uploaded_hdf4_file_is_added_reopened_and_undone() {
    let mut s = crate::common::new_session(Project::default());
    upload(&mut s, json!({})).unwrap();
    let first = only(&s);
    // Its cells count from 0, times the 0.1 the field gives as its scale.
    assert_eq!((first.0.as_str(), first.1.as_deref(), first.2[12]), ("grids yx", Some("yx"), 1.2));
    assert_eq!(others_named(&s), 1, "{:?}", s.notices);
    // This grid names Clarke 1866, with no shift to WGS 84: the one loss, said once.
    let losses = |s: &Session| s.notices.iter().filter_map(|n| n.loss()).collect::<Vec<_>>();
    assert_eq!(losses(&s), [rustgis_data::loss::LossCode::ApproximatedDatum], "{:?}", s.notices);
    let t = reopened(&s);
    assert_eq!(only(&t), first);
    assert_eq!(others_named(&t), 0, "{:?}", t.notices);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.map().layers.is_empty());

    upload(&mut s, json!({"layer": "\"Zone 18\":u", "name": "Zone"})).unwrap();
    let picked = only(&s);
    assert_eq!((picked.0.as_str(), only(&reopened(&s))), ("Zone", picked.clone()));
    assert_eq!(others_named(&s), 1, "only the first add named them");
    assert_eq!(losses(&s).len(), 1, "a field in UTM loses nothing: {:?}", s.notices);
}

/// A field that isn't there, an HDF5 file and a cut one are refused, and nothing is added.
#[test]
fn an_hdf4_upload_that_cannot_be_read_is_refused() {
    use base64::Engine;
    let mut s = crate::common::new_session(Project::default());
    let e = upload(&mut s, json!({"layer": "ndvi"})).unwrap_err();
    assert!(e.contains("grids.hdf") && e.contains("no subdataset 'ndvi'"), "{e}");
    for (bytes, said) in [(&b"\x89HDF\r\n\x1a\n"[..], "HDF5"), (&GRIDS[..200], "HDF4")] {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let e = s.run("layer.addDataBytes", &json!({"fileName": "a.hdf", "data": data})).unwrap_err();
        assert!(e.contains(said), "{e}");
    }
    assert!(s.map().layers.is_empty());
}

/// By path the layer is the one an upload gives, linked to its file.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_hdf4_file_added_by_path_is_as_its_upload() {
    let dir = std::env::temp_dir().join(format!("rustgis-hdf4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("grids.hdf");
    std::fs::write(&path, GRIDS).unwrap();
    for layer in [Value::Null, json!("ybx")] {
        let mut s = crate::common::new_session(Project::default());
        s.run("layer.addData", &json!({"path": path, "layer": layer})).unwrap();
        let mut held = crate::common::new_session(Project::default());
        upload(&mut held, json!({"layer": layer})).unwrap();
        assert_eq!(only(&s), only(&held));
        assert_eq!((others_named(&s), others_named(&held)), if layer.is_null() { (1, 1) } else { (0, 0) });
        let linked = s.map().layers[0].raster.as_ref().unwrap();
        assert!(linked.path.is_some() && linked.embedded.is_none());
        let t = reopened(&s);
        assert_eq!((only(&t), others_named(&t)), (only(&s), 0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A download is read off the frame: by its name, or by its first bytes when the address has none.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_hdf4_download_is_read_off_the_frame() {
    use rustgis_engine::cmd::raster::download_page;
    let found = download_page("https://example.org/MOD13.hdf", &json!({"layer": " ybx "}), GRIDS);
    assert_eq!(found, Some(("MOD13.hdf".to_string(), Some("ybx".to_string()), true, false)));
    let (sniffed, ..) = download_page("https://example.org/granule?id=7", &json!({}), GRIDS).unwrap();
    assert!(rustgis_data::raster::hdf4::is_hdf_name(&sniffed), "{sniffed}");
}
