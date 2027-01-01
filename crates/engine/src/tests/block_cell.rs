//! `map.exportBlock`'s `"cell"` (#3895): the ground laid out at a spacing in metres, each vertex the
//! mean of the elevation over its cell, read at the file's full size.

use rustgis_data::loss::LossCode;
use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster};
use serde_json::{Value, json};

use super::block_model::{exported, mesh, out};
use super::tiled_files::HeldWhole;
use super::world;
use crate::Session;

/// The cells a side of [`dem`]'s rasters, and their size in metres.
const N: u32 = 150;
const CELL: f64 = 30.0;
/// A box 3 km a side with its corners on the centres of [`dem`]'s cells: columns and rows 20 to 120.
const BOX: [f64; 4] = [615.0, 885.0, 3615.0, 3885.0];

/// A 30 m DEM at the equator, where a Web Mercator unit is a metre: `height` of each column and row.
fn dem(name: &str, height: impl Fn(u32, u32) -> f32) -> String {
    let gt = GeoTransform { origin_x: 0.0, origin_y: f64::from(N) * CELL, pixel_width: CELL, pixel_height: -CELL };
    written(name, (N, N), gt, Crs::WebMercator, height)
}

fn written(name: &str, (w, h): (u32, u32), gt: GeoTransform, crs: Crs, height: impl Fn(u32, u32) -> f32) -> String {
    let values = (0..w * h).map(|i| height(i % w, i / w)).collect();
    let r = Raster::new("dem", w, h, vec![values], gt, crs, Some(-9999.0), ColorHint::Gray, "Float32").unwrap();
    let dir = std::path::PathBuf::from(out(&format!("{name}-{}", std::process::id())));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("dem.tif");
    rustgis_data::raster::cogwrite::write_file(&r, 0, &path).unwrap();
    path.display().to_string()
}

/// A map with the DEM at `path` as its terrain, not exaggerated, and a block over `extent` based
/// `depth` metres down.
fn block_over(path: &str, extent: [f64; 4], depth: f64) -> Session {
    let mut s = world();
    s.run("layer.addData", &json!({"path": path})).unwrap();
    s.run("map.terrain", &json!({"layer": "dem", "exaggeration": 1, "block": {"extent": extent, "depth": depth}})).unwrap();
    s
}

/// The ground's vertices of the block exported with `params`, and what the command answered.
fn ground(s: &mut Session, name: &str, mut params: Value) -> (Vec<[f32; 3]>, Value) {
    params["path"] = json!(out(name));
    params["texture"] = json!(256);
    let answer = s.run("map.exportBlock", &params).unwrap();
    let (doc, bin) = exported(s, name, params);
    (mesh(&doc, &bin, 0).0, answer)
}

/// The notices given since `mark` that hold `text`.
fn said(s: &Session, mark: u64, text: &str) -> usize {
    s.notices_since(mark).iter().filter(|n| n.text.contains(text)).count()
}

/// How many notices since `mark` report the loss `code`.
fn lost(s: &Session, mark: u64, code: LossCode) -> usize {
    s.notices_since(mark).iter().filter(|n| n.loss() == Some(code)).count()
}

#[test]
fn the_ground_is_laid_out_at_the_spacing_asked_at_the_dems_heights() {
    let height = |c: u32, r: u32| (c * 7 % 31) as f32 * 10.0 + (r * 5 % 17) as f32;
    let mut s = block_over(&dem("spacing", height), BOX, 500.0);
    let (at, answer) = ground(&mut s, "spacing.glb", json!({"cell": CELL}));
    assert_eq!(answer["grid"], json!([100, 100]));
    assert!((answer["cell"].as_f64().unwrap() - CELL).abs() < 0.01, "{answer}");
    assert_eq!(at.len(), 101 * 101);
    for (i, p) in at.iter().enumerate() {
        let (c, r) = (20 + i as u32 % 101, 20 + i as u32 / 101);
        assert!((p[1] - height(c, r)).abs() < 0.01, "column {c}, row {r}: {} vs {}", p[1], height(c, r));
    }
    // A spacing that doesn't divide the box is fitted to it, and the answer says to what.
    let (at, answer) = ground(&mut s, "fitted.glb", json!({"cell": 70}));
    assert_eq!((answer["grid"].clone(), at.len()), (json!([43, 43]), 44 * 44));
    assert!((answer["cell"].as_f64().unwrap() - 3000.0 / 43.0).abs() < 0.01, "{answer}");
}

#[test]
fn a_coarser_spacing_averages_the_dem_over_each_cell() {
    // Column and row 60 are the eleventh vertex's each way, 120 m apart.
    let spike = |c: u32, r: u32| if (c, r) == (60, 60) { 260.0 } else { 100.0 };
    let mut s = block_over(&dem("spike", spike), BOX, 50.0);
    let (at, answer) = ground(&mut s, "spike.glb", json!({"cell": 4.0 * CELL}));
    assert_eq!(answer["grid"], json!([25, 25]));
    for (i, p) in at.iter().enumerate() {
        // The spike is one cell of the vertex's sixteen.
        let want = if i == 10 * 26 + 10 { 110.0 } else { 100.0 };
        assert!((p[1] - want).abs() < 0.01, "vertex {i}: {} vs {want}", p[1]);
    }
}

#[test]
fn cells_with_no_height_are_left_out_of_the_mean() {
    // No height in columns 40 to 59: a vertex 120 m wide at their edge has some cells with one.
    let gap = |c: u32, _: u32| if (40..60).contains(&c) { -9999.0 } else { 100.0 };
    let mut s = block_over(&dem("gap", gap), BOX, 50.0);
    let mark = s.notice_mark();
    let (at, _) = ground(&mut s, "gap.glb", json!({"cell": 4.0 * CELL}));
    for (i, p) in at.iter().enumerate() {
        let column = 20 + 4 * (i % 26);
        let want = if (43..57).contains(&column) { 0.0 } else { 100.0 };
        assert_eq!(p[1], want, "column {column}");
    }
    assert!(said(&s, mark, "have no height and stand at 0") > 0, "{:?}", s.notices_since(mark));
}

#[test]
fn the_walls_still_meet_the_ground_and_the_base_stays_below_it() {
    // A pit one cell wide, between the 64 points a side the base is read at.
    let pit = |c: u32, r: u32| if (c, r) == (41, 41) { 100.0 } else { 300.0 + (c % 5) as f32 };
    let mut s = block_over(&dem("pit", pit), BOX, 10.0);
    let (doc, bin) = exported(&mut s, "pit.glb", json!({"cell": CELL}));
    let (ground, _) = mesh(&doc, &bin, 0);
    let (walls, tris) = mesh(&doc, &bin, 1);
    let floor = mesh(&doc, &bin, 2).0[0][1];
    let lowest = ground.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    assert!((lowest - 100.0).abs() < 0.01 && (lowest - floor - 10.0).abs() < 0.01, "lowest {lowest}, base {floor}");
    assert_eq!(tris, 2 * 400);
    let edge: std::collections::HashSet<[u32; 3]> = ground.iter().map(|p| p.map(f32::to_bits)).collect();
    assert!(walls.iter().filter(|p| p[1] != floor).all(|p| edge.contains(&p.map(f32::to_bits))));
}

#[test]
fn a_lake_keeps_its_level_at_any_spacing() {
    let mut s = block_over(&dem("lake", |c, _| 100.0 + c as f32), BOX, 50.0);
    // A lake over columns 50 to 80 of the DEM, its level given.
    let lonlat = |x: f64, y: f64| {
        let at = rustgis_geom::merc_to_lonlat(rustgis_geom::Coord::new(x, y));
        [at.x, at.y]
    };
    let (x0, x1) = (50.0 * CELL, 80.0 * CELL);
    let ring = [lonlat(x0, 1500.0), lonlat(x1, 1500.0), lonlat(x1, 3000.0), lonlat(x0, 3000.0), lonlat(x0, 1500.0)];
    let gj = json!({"type": "FeatureCollection", "features": [
        {"type": "Feature", "properties": {"level": 90}, "geometry": {"type": "Polygon", "coordinates": [ring]}}]});
    let path = std::path::PathBuf::from(out(&format!("lake-{}.geojson", std::process::id())));
    std::fs::write(&path, gj.to_string()).unwrap();
    s.run("layer.addData", &json!({"path": path.display().to_string()})).unwrap();
    let lake = path.file_stem().unwrap().to_string_lossy().into_owned();
    s.run(
        "map.terrain",
        &json!({"layer": "dem", "exaggeration": 1, "water": {"layer": lake, "level": "level"},
        "block": {"extent": BOX, "depth": 50}}),
    )
    .unwrap();
    let (at, answer) = ground(&mut s, "cell-lake.glb", json!({"cell": 2.0 * CELL}));
    assert_eq!(answer["grid"], json!([50, 50]));
    let (mut wet, mut dry) = (0, 0);
    for p in &at {
        let (x, y) = (f64::from(p[0]) + BOX[0], BOX[1] - f64::from(p[2]));
        if x > x0 + 1.0 && x < x1 - 1.0 && y > 1501.0 && y < 2999.0 {
            assert_eq!(p[1], 90.0, "in the lake at {x}, {y}");
            wet += 1;
        } else if x < x0 - 1.0 || x > x1 + 1.0 {
            assert!((f64::from(p[1]) - (100.0 + x / CELL - 0.5)).abs() < 0.01, "on the ground at {x}, {y}: {}", p[1]);
            dry += 1;
        }
    }
    assert!(wet > 100 && dry > 100, "{wet} wet, {dry} dry");
}

#[test]
fn a_spacing_too_fine_for_a_model_is_coarsened_and_said() {
    let mut s = block_over(&dem("cap", |c, _| c as f32), BOX, 50.0);
    let mark = s.notice_mark();
    let (at, answer) = ground(&mut s, "cap.glb", json!({"cell": 0.5}));
    let most = crate::cmd::block_ground::MAX_VERTICES;
    assert!(at.len() <= most && at.len() * 10 > most * 9, "{} vertices of {most}", at.len());
    let cell = answer["cell"].as_f64().unwrap();
    assert!(cell > 0.5, "{answer}");
    assert!(said(&s, mark, "finer than a model's") > 0, "{:?}", s.notices_since(mark));
    assert!(lost(&s, mark, LossCode::ApproximatedResolution) > 0);
    // A spacing within the limit says nothing of it.
    let mark = s.notice_mark();
    ground(&mut s, "within.glb", json!({"cell": CELL}));
    assert_eq!(said(&s, mark, "finer than a model's"), 0);
    assert_eq!(lost(&s, mark, LossCode::ApproximatedResolution), 0);
}

#[test]
fn a_wrong_spacing_is_refused() {
    let mut s = block_over(&dem("wrong", |_, _| 1.0), BOX, 50.0);
    for bad in [json!(0), json!(-30), json!("fine"), json!([30])] {
        let e = s.run("map.exportBlock", &json!({"path": out("wrong.glb"), "cell": bad})).unwrap_err();
        assert!(e.contains("cell is the ground's spacing in metres"), "{bad}: {e}");
    }
}

/// Alternating cells an overview averages away.
fn checks(c: u32, r: u32) -> f32 {
    if (c + r).is_multiple_of(2) { 200.0 } else { 100.0 }
}

/// The heights of the block over `extent` of the DEM at `path`, held whole or read in place.
#[cfg(not(target_arch = "wasm32"))]
fn heights(path: &str, extent: [f64; 4], cell: f64, in_place: bool, name: &str) -> (Vec<f32>, usize, (usize, usize)) {
    let _held = in_place.then(|| HeldWhole::at(1000));
    let mut s = block_over(path, extent, 50.0);
    let held = s.map().layer_by_name("dem").unwrap().raster.as_ref().unwrap();
    assert_eq!((held.tiled, held.preview_ok("its size").unwrap().overview.is_some()), (in_place, in_place), "{name}");
    let mark = s.notice_mark();
    let (at, answer) = ground(&mut s, name, json!({"cell": cell}));
    let side = |i: usize| answer["grid"][i].as_u64().unwrap() as usize;
    let lost = lost(&s, mark, LossCode::ApproximatedOverview);
    (at.iter().map(|p| p[1]).collect(), lost, (side(0), side(1)))
}

/// A file read in place is read at its full size, a part at a time: the same ground as of the
/// file held whole, whatever its system and where the box lies on it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_read_in_place_gives_its_full_heights() {
    const W: u32 = 1100;
    let metres = |crs: Crs, x: f64, y: f64| {
        let gt = GeoTransform { origin_x: x, origin_y: y, pixel_width: CELL, pixel_height: -CELL };
        written(&format!("full-{crs:?}"), (W, W), gt, crs, checks)
    };
    // Web Mercator, each vertex on a cell's centre: the checks themselves.
    let plane = metres(Crs::WebMercator, 0.0, f64::from(W) * CELL);
    let (at, lost, _) = heights(&plane, [9015.0, 9015.0, 14415.0, 14415.0], CELL, true, "full.glb");
    assert_eq!(lost, 0);
    for (i, h) in at.iter().enumerate() {
        let (c, r) = (300 + i as u32 % 181, 619 + i as u32 / 181);
        assert!((h - checks(c, r)).abs() < 0.5, "column {c}, row {r}: {h}");
    }
    // UTM 32 N, whose grid is turned from the box's, and a DEM round the Earth from 0 to 360°, its
    // seam inside the box: a part starts within half a cell east of it, 96 samples along.
    let utm = metres(Crs::Epsg(32632), 600_000.0, 5_000_000.0);
    let turn = GeoTransform { origin_x: 0.0, origin_y: 60.0, pixel_width: 0.125, pixel_height: -0.125 };
    let world = written("full-world", (2880, 960), turn, Crs::LonLat, |c, r| (c * 7 % 31) as f32 * 10.0 + (r % 5) as f32);
    for (path, extent, cell, name, most) in [
        (&utm, [1_160_000.0, 5_600_000.0, 1_170_000.0, 5_606_000.0], 25.0, "utm.glb", 4000),
        (&world, [2000.0 - 96.0 * 13_900.0, -700_000.0, 2000.0 + 24.0 * 13_900.0, 700_000.0], 13_900.0, "seam.glb", 100_000),
    ] {
        let (whole, _, grid) = heights(path, extent, cell, false, name);
        let (exported, lost, _) = heights(path, extent, cell, true, name);
        assert_eq!((exported.len(), lost), (whole.len(), 0), "{name}");
        assert!(exported.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 0.05), "{name}");
        // By its parts alone, few enough samples each that they are read in halves of halves.
        let _held = HeldWhole::at(1000);
        let s = block_over(path, extent, 50.0);
        let map = s.map();
        let block = crate::render::terrain::Ground::of(map, &map.camera).unwrap().block(map).unwrap();
        crate::cmd::gp::PART_SAMPLES.with(|c| c.set(Some(most)));
        let parts = crate::cmd::block_ground::by_parts(map, "dem", &block, grid);
        crate::cmd::gp::PART_SAMPLES.with(|c| c.set(None));
        let parts = parts.unwrap();
        assert_eq!(parts.len(), whole.len(), "{name}");
        assert!(whole.iter().any(|h| *h > 1.0), "{name}: the box is on the DEM");
        for (i, (a, b)) in parts.iter().map(|h| if h.is_nan() { 0.0 } else { *h }).zip(&whole).enumerate() {
            assert!((a - b).abs() < 0.05, "{name}, vertex {i}: {a} in parts, {b} whole");
        }
    }
}

/// With the file gone, the model is made from the overview the layer holds, and says so.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_file_that_cant_be_read_again_leaves_the_overviews_heights_said() {
    let gt = GeoTransform { origin_x: 0.0, origin_y: 33_000.0, pixel_width: CELL, pixel_height: -CELL };
    let path = written("gone", (1100, 1100), gt, Crs::WebMercator, checks);
    let _held = HeldWhole::at(1000);
    let mut s = block_over(&path, [9015.0, 9015.0, 14415.0, 14415.0], 50.0);
    std::fs::remove_file(&path).unwrap();
    let mark = s.notice_mark();
    s.run("map.exportBlock", &json!({"path": out("gone.glb"), "texture": 256, "cell": CELL, "layers": []})).unwrap();
    let lost: Vec<_> =
        s.notices_since(mark).iter().filter(|n| n.loss() == Some(LossCode::ApproximatedOverview)).map(|n| n.text.clone()).collect();
    assert_eq!(lost.len(), 1, "{:?}", s.notices_since(mark));
    assert!(lost[0].contains("dem") && lost[0].contains("1100 × 1100"), "{lost:?}");
}

/// A box much larger than its DEM: the vertices over it are its means, the others have no height.
#[test]
fn a_dem_smaller_than_the_box_gives_its_own_ground_only() {
    let mut s = block_over(&dem("small", |_, _| 100.0), [-150_000.0, -150_000.0, 150_000.0, 150_000.0], 50.0);
    let (at, answer) = ground(&mut s, "small.glb", json!({"cell": 3000}));
    assert_eq!(answer["grid"], json!([100, 100]));
    // The DEM is 4.5 km a side, its south-west corner at the box's middle: only the vertices 0 and
    // 3000 m east and north of it have any of the DEM within half a cell.
    for p in &at {
        let (x, y) = (f64::from(p[0]) - 150_000.0, -f64::from(p[2]) - 150_000.0);
        let over = |v: f64| (-1.0..3001.0).contains(&v);
        assert_eq!(p[1], if over(x) && over(y) { 100.0 } else { 0.0 }, "at {x}, {y}");
    }
}

/// Elevation tiles are read at the zoom whose pixels are no larger than the spacing, whatever the
/// view's. The tiles' cache is process-wide, so this runs in an instance of its own.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn elevation_tiles_are_read_at_the_zoom_the_spacing_needs() {
    if super::isolate_process_test("tests::block_cell::elevation_tiles_are_read_at_the_zoom_the_spacing_needs") {
        return;
    }
    // Each tile as high as its zoom times 100.
    static ASKED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    crate::render::rustgis_tiles::cache::set_fetcher(|url, done| {
        ASKED.lock().unwrap().push(url.clone());
        // Zoom 14 has none.
        if url.contains("/14/") {
            return done(Err("http status: 404".into()));
        }
        let zoom: f64 = url.trim_start_matches("https://dem.test/").split('/').next().unwrap().parse().unwrap();
        let v = zoom * 100.0 + 32768.0;
        let mut pm = tiny_skia::Pixmap::new(256, 256).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8((v / 256.0) as u8, (v % 256.0) as u8, 0, 255));
        done(Ok(pm.encode_png().unwrap()));
    });
    let mut s = world();
    s.run(
        "map.terrain",
        &json!({"tiles": "https://dem.test/{z}/{x}/{y}.png", "encoding": "terrarium", "exaggeration": 1,
        "block": {"extent": [0, 0, 3000, 3000], "depth": 50}}),
    )
    .unwrap();
    s.run("map.zoomToExtent", &json!({"extent": [-10.0, -10.0, 10.0, 10.0]})).unwrap();
    // A pixel of zoom 11 is 76 m, of zoom 12 38 m, of zoom 13 19 m.
    let mark = s.notice_mark();
    for (cell, zoom) in [(80.0, 11.0), (40.0, 12.0), (30.0, 13.0)] {
        let (at, _) = ground(&mut s, "tiles.glb", json!({"cell": cell}));
        assert!(at.iter().all(|p| p[1] == zoom * 100.0), "{cell} m: {:?}", &at[..3]);
    }
    assert_eq!(lost(&s, mark, LossCode::ApproximatedTerrainTiles), 0, "{:?}", s.notices_since(mark));
    // A lake far off, with no level of its own: its shore is read at the view's zoom, not at the
    // spacing's, so no tile of that is asked for but the block's.
    let ring = json!([[20, 20], [24, 20], [24, 24], [20, 24], [20, 20]]);
    let gj = json!({"type": "FeatureCollection", "features": [
        {"type": "Feature", "properties": {}, "geometry": {"type": "Polygon", "coordinates": [ring]}}]});
    let path = std::path::PathBuf::from(out(&format!("far-{}.geojson", std::process::id())));
    std::fs::write(&path, gj.to_string()).unwrap();
    s.run("layer.addData", &json!({"path": path.display().to_string()})).unwrap();
    let lake = path.file_stem().unwrap().to_string_lossy().into_owned();
    s.run(
        "map.terrain",
        &json!({"tiles": "https://dem.test/{z}/{x}/{y}.png", "encoding": "terrarium", "exaggeration": 1,
        "water": {"layer": lake}, "block": {"extent": [0, 0, 3000, 3000], "depth": 50}}),
    )
    .unwrap();
    s.run("map.zoomToExtent", &json!({"extent": [-30.0, -30.0, 30.0, 30.0]})).unwrap();
    ASKED.lock().unwrap().clear();
    let mark = s.notice_mark();
    // Zoom 14, which fails: a coarser tile's heights, said.
    let (at, _) = ground(&mut s, "failed.glb", json!({"cell": 16}));
    assert!(at.iter().all(|p| p[1] > 0.0 && p[1] < 1400.0), "{:?}", &at[..3]);
    assert!(said(&s, mark, "elevation tiles at zoom 14 couldn't be read") > 0, "{:?}", s.notices_since(mark));
    assert!(lost(&s, mark, LossCode::ApproximatedTerrainTiles) > 0);
    assert_eq!(said(&s, mark, "still on their way"), 0, "{:?}", s.notices_since(mark));
    let fine = ASKED.lock().unwrap().iter().filter(|u| u.contains("/14/")).count();
    assert!((1..=16).contains(&fine), "{fine} tiles asked for at zoom 14");
}
