//! ArcGIS Pro and ArcMap packages, recognised by name and refused with how to get at their data
//! (#4159), wherever a file is opened: Add Data by path or by its bytes, and Open Project.
use super::*;

/// Each package's extension and the words its refusal names it with.
const PACKAGES: &[(&str, &str)] = &[
    ("ppkx", "an ArcGIS Pro project package"),
    ("mpkx", "an ArcGIS Pro map package"),
    ("lpkx", "an ArcGIS Pro layer package"),
    ("mpk", "an ArcMap map package"),
    ("lpk", "an ArcMap layer package"),
];

/// The start of a 7z archive, as a package begins.
const SEVEN_ZIP: &[u8] = b"7z\xBC\xAF\x27\x1C\x00\x04";

const HOW: &str = "(a 7z archive): unpack it, with 7-Zip for one, and add the data inside, such as its .gdb folder";

#[test]
fn esri_packages_are_refused_by_name_with_how_to_get_at_their_data() {
    struct Dir(std::path::PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = Dir(std::env::temp_dir().join(format!("rustgis-esri-packages-{}-{nanos}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let mut s = Session::new(sample::world_project());
    let layers = s.map().layers.len();
    let (opened, undo) = (s.path.clone(), s.can_undo());
    for (ext, what) in PACKAGES {
        // Upper case too, as Windows names them.
        for name in [format!("Chile.{ext}"), format!("Chile.{}", ext.to_ascii_uppercase())] {
            let path = dir.0.join(&name);
            std::fs::write(&path, SEVEN_ZIP).unwrap();
            let path = path.display().to_string();
            let refusal = format!("{path}: unsupported file type: {what} {HOW}");
            assert_eq!(s.run("layer.addData", &json!({"path": path})).unwrap_err(), refusal);
            assert_eq!(s.run("project.open", &json!({"path": path})).unwrap_err(), refusal);
            // The browser's upload, refused before its bytes are decoded.
            let bytes = json!({"fileName": name, "data": "N3q8ryccAAQ="});
            assert_eq!(s.run("layer.addDataBytes", &bytes).unwrap_err(), format!("{name}: unsupported file type: {what} {HOW}"));
        }
    }
    // Nothing was added, and the project is the one that was open.
    assert_eq!(s.map().layers.len(), layers);
    assert_eq!((s.path.clone(), s.can_undo()), (opened, undo));
}
