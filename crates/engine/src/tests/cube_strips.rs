//! `cube.reduce` over a STAC collection of GeoTIFFs in strips (#2592), as the Brazil Data Cube
//! serves its CBERS and Amazonia scenes: each date's window read strip by strip, at the full
//! cells or averaged in blocks, over a small collection served here.
use super::*;

/// Two dates of a 300 × 200 file of 0.01° cells from 10° E, 46° N, a row a strip, cell (x, y)
/// 7 x − 3 y: the API's address.
fn collection() -> String {
    let file = rustgis_data::raster::cog::example_strips(300, 200, 1);
    let (files, _) = serve_ranged_files(vec![("/a.tif".into(), file.clone()), ("/b.tif".into(), file)]);
    let features: Vec<String> = [("a", "2026-04-02"), ("b", "2026-05-04")]
        .iter()
        .map(|(id, d)| {
            format!(
                r#"{{"type": "Feature", "id": "{id}", "collection": "wpm", "bbox": [10, 44, 13, 46], "geometry": null,
                   "properties": {{"datetime": "{d}T00:00:00Z", "bdc:tiles": ["t1"]}},
                   "assets": {{"BAND0": {{"href": "{files}/{id}.tif"}}}}}}"#
            )
        })
        .collect();
    let search = format!(r#"{{"type": "FeatureCollection", "features": [{}]}}"#, features.join(","));
    format!("{}/v1", serve_routes(vec![("/v1/search", search)], 64))
}

/// The first raster `cube.reduce` adds for `p`.
fn reduce(s: &mut Session, p: &Value) -> std::sync::Arc<rustgis_data::raster::Raster> {
    let r = s.run("cube.reduce", p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let l = s.map().layer(r["layers"][0].as_u64().unwrap() as u32).unwrap();
    l.raster.as_ref().unwrap().data.clone().unwrap()
}

/// The mean of a collection in strips: its full cells, and with `"resampling": "average"` and a
/// cellSize of three cells each the mean of a block of 3 × 3. Nearest at that size would read
/// every strip to keep one cell in nine, with no overview to take it from: refused, saying what to
/// take.
#[test]
fn a_cube_of_geotiffs_in_strips_is_reduced_from_their_windows() {
    let api = collection();
    let mut s = Session::new(Project::default());
    let p = json!({"url": api, "collection": "wpm", "asset": "BAND0", "bbox": [10.5, 45.0, 10.8, 45.3], "start": "2026-04-01",
        "end": "2026-05-31", "stat": "mean"});
    let full = reduce(&mut s, &p);
    assert!(
        (full.transform.pixel_width - 0.01).abs() < 1e-9 && (30..=31).contains(&full.width) && (30..=31).contains(&full.height),
        "{} × {}",
        full.width,
        full.height
    );
    let (c0, r0) = ((full.transform.origin_x - 10.0) / 0.01, (46.0 - full.transform.origin_y) / 0.01);
    let (c0, r0) = (c0.round() as i64, r0.round() as i64);
    assert_eq!((c0, r0), (50, 70));
    for (x, y) in [(0, 0), (7, 3), (29, 29)] {
        assert_eq!(full.value(0, x, y), Some((7 * (c0 + x) - 3 * (r0 + y)) as f32), "cell ({x}, {y})");
    }
    let mut averaged = p.clone();
    averaged["cellSize"] = json!(0.03);
    averaged["resampling"] = json!("average");
    let blocks = reduce(&mut s, &averaged);
    assert!(
        (blocks.transform.pixel_width - 0.03).abs() < 1e-9 && (10..=11).contains(&blocks.width) && (10..=11).contains(&blocks.height),
        "{} × {}",
        blocks.width,
        blocks.height
    );
    let (b0, q0) = ((blocks.transform.origin_x - 10.0) / 0.03, (46.0 - blocks.transform.origin_y) / 0.03);
    let (b0, q0) = (b0.round() as i64, q0.round() as i64);
    // A block's mean is its middle cell's value, the values being linear.
    for (x, y) in [(0, 0), (4, 6), (9, 9)] {
        let (cx, cy) = (3 * (b0 + x) + 1, 3 * (q0 + y) + 1);
        assert_eq!(blocks.value(0, x, y), Some((7 * cx - 3 * cy) as f32), "block ({x}, {y})");
    }
    let mut nearest = p.clone();
    nearest["cellSize"] = json!(0.03);
    let e = s.run("cube.reduce", &nearest).unwrap_err();
    assert!(e.contains(r#"take "resampling": "average""#), "{e}");
}
