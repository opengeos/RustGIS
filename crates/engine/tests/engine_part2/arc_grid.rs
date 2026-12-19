//! Arc/Info binary grids (a folder of `.adf` files), added by path (#4633).
use super::*;

/// A 4 × 2 grid of one 4 × 2 block (half-degree cells from 10°E, 40°N), the block a run-length
/// one (type 0xDF, minimum 9): three 9s, three no-data cells, two 9s.
#[cfg(not(target_arch = "wasm32"))]
fn write_grid(dir: &std::path::Path) {
    let mut hdr = vec![0u8; 308];
    hdr[..8].copy_from_slice(b"GRID1.2\0");
    hdr[16..20].copy_from_slice(&1i32.to_be_bytes());
    hdr[256..264].copy_from_slice(&0.5f64.to_be_bytes());
    hdr[264..272].copy_from_slice(&0.5f64.to_be_bytes());
    for (at, v) in [(288, 1i32), (292, 1), (296, 4), (304, 2)] {
        hdr[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }
    std::fs::write(dir.join("hdr.adf"), hdr).unwrap();
    let bounds: Vec<u8> = [10.0f64, 40.0, 12.0, 41.0].iter().flat_map(|v| v.to_be_bytes()).collect();
    std::fs::write(dir.join("dblbnd.adf"), bounds).unwrap();
    // The block: its length in 16-bit words, then the type (0xDF), the minimum's length (1) and the
    // minimum (9), then the runs, padded to whole words.
    let payload = [0xDFu8, 1, 9, 3, 253, 2, 0, 0];
    let mut block = ((payload.len() / 2) as u16).to_be_bytes().to_vec();
    block.extend_from_slice(&payload);
    let mut data = vec![0u8; 100];
    data.extend_from_slice(&block);
    std::fs::write(dir.join("w001001.adf"), data).unwrap();
    let mut index = vec![0u8; 100];
    index[..6].copy_from_slice(&[0, 0, 0x27, 0x0A, 0xFF, 0xFF]);
    index[24..28].copy_from_slice(&(108i32 / 2).to_be_bytes());
    index.extend_from_slice(&50u32.to_be_bytes());
    index.extend_from_slice(&((payload.len() / 2) as u32).to_be_bytes());
    std::fs::write(dir.join("w001001x.adf"), index).unwrap();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_arc_info_grid_folder_is_added_by_path_and_reopens() {
    /// The test's folder, removed when the test ends, passing or not.
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!("rustgis-aig-add-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _cleanup = Root(root.clone());
    let dir = root.join("koppen");
    std::fs::create_dir_all(&dir).unwrap();
    write_grid(&dir);

    let mut s = crate::common::new_session(Project::default());
    for path in [dir.clone(), dir.join("hdr.adf")] {
        let result = s.run("layer.addData", &json!({"path": path})).unwrap();
        let layer = s.map().layer(result["layer"].as_u64().unwrap() as u32).unwrap();
        assert!(layer.name.starts_with("koppen"), "{}", layer.name);
        let r = layer.raster.as_ref().unwrap().data.as_ref().unwrap();
        assert_eq!((r.width, r.height), (4, 2));
        assert_eq!((r.value(0, 0, 0), r.value(0, 3, 0), r.value(0, 0, 1), r.value(0, 3, 1)), (Some(9.0), None, None, Some(9.0)));
        let e = r.extent();
        assert!((e.min_x - 10.0).abs() < 1e-9 && (e.max_x - 12.0).abs() < 1e-9 && (e.max_y - 41.0).abs() < 1e-9, "{e:?}");
    }
    let assumed = s.notices.iter().filter(|n| n.text.contains("prj.adf") && n.text.contains("read as WGS 84")).count();
    assert_eq!(assumed, 2, "{:?}", s.notices);

    // Saved and opened again, it is read from its folder again.
    let saved = serde_json::to_string(&s.project).unwrap();
    let mut t = crate::common::new_session(Project::default());
    t.run("project.openText", &json!({"text": saved})).unwrap();
    // Both layers, the one added by its folder and the one by its `hdr.adf`, are read from the folder again.
    let rasters: Vec<_> = t.map().layers.iter().filter_map(|l| l.raster.as_ref().map(|r| (l.name.clone(), r))).collect();
    assert_eq!(rasters.len(), 2, "{:?}", rasters.iter().map(|(n, _)| n).collect::<Vec<_>>());
    for (name, raster) in rasters {
        let again = raster.data.as_ref().unwrap_or_else(|| panic!("{name} has no pixels after reopening"));
        assert_eq!(again.value(0, 2, 1), Some(9.0), "{name}");
    }
    let sources: Vec<_> = s.map().layers.iter().filter_map(|l| l.raster.as_ref().map(|r| r.path.clone().unwrap_or_default())).collect();
    assert!(sources.iter().all(|src| src.ends_with("koppen")), "{sources:?}");

    // A grid folder called like a photo or a PDF is still a grid, with a "layer" given too (ignored, and said).
    for name in ["scene.jpg", "scene.pdf"] {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        write_grid(&dir);
        let result = s.run("layer.addData", &json!({"path": dir, "layer": "1"})).unwrap_or_else(|e| panic!("{name}: {e}"));
        let layer = s.map().layer(result["layer"].as_u64().unwrap() as u32).unwrap();
        let r = layer.raster.as_ref().and_then(|r| r.data.as_ref()).unwrap_or_else(|| panic!("{name} is not a raster"));
        assert_eq!((r.width, r.height, r.value(0, 0, 0)), (4, 2, Some(9.0)), "{name}");
    }

    // A folder without a header stays what it was: no reader.
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let e = s.run("layer.addData", &json!({"path": empty})).unwrap_err();
    assert!(e.contains("unsupported file type"), "{e}");
}
