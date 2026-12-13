//! `cube.reduce` and `cube.trend` on a STAC collection asked for directly in the web app (#3883),
//! taken natively as the browser takes them (`Session::set_cubes_with_callbacks`): the call answers
//! pending, the read runs with callbacks with its progress and Cancel, and once it lands the app
//! adds its layers with `{"ran"}`, the same cells as the desktop's call waited for.
use super::*;
use std::sync::{Arc, Mutex};

/// The summaries asked for directly that have landed, waited for (their reads answer on threads).
fn landed(s: &mut Session) -> Vec<crate::cmd::plugins::summary::CubeSummaryLanded> {
    let started = web_time::Instant::now();
    loop {
        let landed = s.cube_summaries_landed();
        if !landed.is_empty() || started.elapsed() > web_time::Duration::from_secs(60) {
            return landed;
        }
        std::thread::sleep(std::time::Duration::from_millis(10)); // test-wait: the reads land on their threads, polled as the frame loop polls them
    }
}

/// Layer `id`'s raster.
fn raster_of(s: &Session, id: &Value) -> rustgis_data::raster::Raster {
    let l = s.map().layer(u32::try_from(id.as_u64().unwrap()).unwrap()).unwrap();
    (**l.raster.as_ref().unwrap().data.as_ref().unwrap()).clone()
}

/// The rasters of the layers `answer` added.
fn rasters_of(s: &Session, answer: &Value) -> Vec<rustgis_data::raster::Raster> {
    answer["layers"].as_array().unwrap().iter().map(|id| raster_of(s, id)).collect()
}

/// `command` with `p` asked for directly in the browser, then added as the app adds it: its call's
/// answer, and what adding it with `"ran"` answered.
fn in_the_browser(s: &mut Session, command: &str, p: &Value) -> (Value, crate::CmdResult) {
    s.set_cubes_with_callbacks(true);
    let answer = s.run(command, p).unwrap();
    let landed = landed(s);
    s.set_cubes_with_callbacks(false);
    assert_eq!(landed.len(), 1, "{landed:?}");
    let l = &landed[0];
    assert_eq!((l.id, l.command, &l.params), (answer["summary"].as_u64().unwrap(), command, p));
    let added = l.ran.clone().and_then(|ran| {
        let mut with = l.params.clone();
        with["ran"] = json!(ran);
        s.run(command, &with)
    });
    (answer, added)
}

/// Asked for directly in the browser, a summary of a collection answers pending, adding nothing and
/// no undo step, and is under way with its command's name; once it lands, its command with `"ran"`
/// adds its layer as one undo step, the same cells, bit for bit, as the desktop's call waited for:
/// the mean, and first by clear share with a mask. A trend too, its four layers. What was added
/// isn't kept to add again, and a summary's number isn't a trend's.
#[test]
fn a_direct_summary_in_the_browser_is_the_one_waited_for() {
    let (api, _) = super::cube_mask::collection();
    let mut s = Session::new(Project::default());
    let base = json!({"url": api, "collection": "s2", "asset": "B04", "bbox": [10, 45, 11, 46], "start": "2023-12-01",
        "end": "2024-02-29"});
    let with = |extra: Value| {
        let mut p = base.clone();
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        p
    };
    let mask = json!({"asset": "SCL", "keep": [4, 5, 6]});
    for (command, p, what) in [
        ("cube.reduce", with(json!({"stat": "mean"})), "mean"),
        ("cube.reduce", with(json!({"stat": "first", "mask": mask})), "masked first"),
        ("cube.trend", with(json!({"test": "original"})), "trend"),
    ] {
        let (undo, layers) = (s.undo.len(), s.map().layers.len());
        s.set_cubes_with_callbacks(true);
        let answer = s.run(command, &p).unwrap();
        assert_eq!(answer["pending"], true, "{what}: {answer}");
        assert_eq!((s.undo.len(), s.map().layers.len()), (undo, layers), "{what}: nothing added, and no undo step");
        let under_way = s.plugin_summaries();
        assert_eq!(under_way.len(), 1, "{what}");
        assert_eq!((under_way[0].id, under_way[0].command.as_str()), (answer["summary"].as_u64().unwrap(), command), "{what}");
        s.set_cubes_with_callbacks(false);
        // Landed, added with "ran", as the app adds it.
        let landed = landed(&mut s);
        assert_eq!(landed.len(), 1, "{what}: {landed:?}");
        assert!(!landed[0].cancelled, "{what}");
        let ran = landed[0].ran.clone().unwrap_or_else(|e| panic!("{what}: {e}"));
        let mut again = landed[0].params.clone();
        again["ran"] = json!(ran);
        let added = s.run(command, &again).unwrap();
        let outputs = if command == "cube.trend" { 4 } else { 1 };
        assert_eq!(added["layers"].as_array().map(Vec::len), Some(outputs), "{what}: {added}");
        assert_eq!((s.undo.len(), s.map().layers.len()), (undo + 1, layers + outputs), "{what}: one undo step");
        assert!(s.plugin_summaries().is_empty(), "{what}");
        // Waited for, as the desktop runs it: the same cells.
        let waited = s.run(command, &p).unwrap();
        super::cube_mask::same_outputs(&rasters_of(&s, &waited), &rasters_of(&s, &added), what);
        // Added once; and a summary's number is no trend's.
        assert!(s.run(command, &again).unwrap_err().contains("no longer kept"), "{what}");
    }
    let (answer, added) = in_the_browser(&mut s, "cube.reduce", &with(json!({"stat": "max"})));
    assert!(added.is_ok(), "{added:?}");
    let mut kept = with(json!({"stat": "max"}));
    s.set_cubes_with_callbacks(true);
    let n = s.run("cube.reduce", &kept).unwrap()["summary"].as_u64().unwrap();
    s.set_cubes_with_callbacks(false);
    assert!(n > answer["summary"].as_u64().unwrap());
    let ran = landed(&mut s)[0].ran.clone().unwrap();
    kept["ran"] = json!(ran);
    let e = s.run("cube.trend", &json!({"ran": ran})).unwrap_err();
    assert!(e.contains("no longer kept"), "{e}");
    assert!(s.run("cube.reduce", &kept).is_ok(), "still kept for its own command");
}

/// A collection of 6 dates, each a 4 × 4 band (date k's cells all 10 (k + 1)), its band files'
/// requests said on `asked` as they come, and the third date's held until `go` is given.
fn held_collection() -> (String, std::sync::mpsc::Receiver<String>, std::sync::mpsc::Sender<()>) {
    use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster};
    let band = |k: usize| {
        let t = GeoTransform { origin_x: 10.0, origin_y: 46.0, pixel_width: 0.25, pixel_height: -0.25 };
        let r = Raster::new("r", 4, 4, vec![vec![10.0 * (k + 1) as f32; 16]], t, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
        rustgis_data::raster::cogwrite::write(&r, 0).unwrap()
    };
    let (asked_tx, asked) = std::sync::mpsc::channel::<String>();
    let (go_tx, go) = std::sync::mpsc::channel::<()>();
    let (asked_tx, go) = (Mutex::new(asked_tx), Mutex::new(go));
    let before: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(move |path: &str| {
        asked_tx.lock().unwrap().send(path.to_string()).unwrap_or_default();
        if path == "/b2.tif" {
            // test-wait: the third date's file held until the test has cancelled
            go.lock().unwrap().recv_timeout(std::time::Duration::from_secs(60)).unwrap_or_default();
        }
    });
    let (files, _) = serve_ranged_files_with((0..6).map(|k| (format!("/b{k}.tif"), band(k))).collect(), before);
    let features: Vec<String> = (0..6)
        .map(|k| {
            format!(
                r#"{{"type": "Feature", "id": "s{k}", "collection": "s2", "bbox": [10, 45, 11, 46], "geometry": null,
                   "properties": {{"datetime": "2024-{:02}-01T00:00:00Z", "bdc:tiles": ["t1"]}},
                   "assets": {{"B04": {{"href": "{files}/b{k}.tif"}}}}}}"#,
                k + 1
            )
        })
        .collect();
    let search = format!(r#"{{"type": "FeatureCollection", "features": [{}]}}"#, features.join(","));
    (format!("{}/v1", serve_routes(vec![("/v1/search", search)], 64)), asked, go_tx)
}

/// Cancelled between its slices (while the third date's file is read), a direct summary in the
/// browser asks for no later date's file, lands as cancelled with no layers to add, and adds
/// nothing. Its progress counted the slices read before.
#[test]
fn a_direct_summary_cancelled_between_slices_reads_no_more() {
    let (api, asked, go) = held_collection();
    let mut s = Session::new(Project::default());
    let p = json!({"url": api, "collection": "s2", "asset": "B04", "bbox": [10, 45, 11, 46], "start": "2024-01-01",
        "end": "2024-12-31", "stat": "mean"});
    let layers = s.map().layers.len();
    s.set_cubes_with_callbacks(true);
    let answer = s.run("cube.reduce", &p).unwrap();
    // test-wait: the reads come on the server's threads, up to the held third date's
    while asked.recv_timeout(std::time::Duration::from_secs(60)).expect("the third date read") != "/b2.tif" {}
    let under_way = s.plugin_summaries();
    assert_eq!(under_way[0].total, 6, "its steps known once its files are found");
    assert_eq!(under_way[0].done, 2, "two dates read");
    s.cancel_plugin_summary(answer["summary"].as_u64().unwrap());
    assert!(s.plugin_summaries()[0].cancelled);
    go.send(()).unwrap();
    let landed = landed(&mut s);
    assert_eq!(landed.len(), 1);
    assert!(landed[0].cancelled && landed[0].ran.as_ref().is_err_and(|e| e == "cube.reduce was cancelled"), "{landed:?}");
    let after: Vec<String> = asked.try_iter().collect();
    assert!(after.iter().all(|p| !matches!(p.as_str(), "/b3.tif" | "/b4.tif" | "/b5.tif")), "no later date read: {after:?}");
    assert_eq!(s.map().layers.len(), layers, "nothing added");
    assert!(s.plugin_summaries().is_empty());
}

/// Asked for directly with layers, or on the desktop, the call is worked out where it's made, as
/// before: no summary is left.
#[test]
fn only_a_collection_in_the_browser_is_left() {
    let (api, _) = super::cube_mask::collection();
    let mut s = Session::new(Project::default());
    let p = json!({"url": api, "collection": "s2", "asset": "B04", "bbox": [10, 45, 11, 46], "start": "2023-12-01",
        "end": "2024-02-29", "stat": "mean"});
    assert!(s.run("cube.reduce", &p).unwrap()["layers"].is_array(), "the desktop's waits");
    assert!(s.plugin_summaries().is_empty());
    // A parameter refused is refused at once, in the browser too.
    s.set_cubes_with_callbacks(true);
    let mut bad = p.clone();
    bad["stat"] = json!("nope");
    assert!(s.run("cube.reduce", &bad).is_err());
    assert!(s.plugin_summaries().is_empty());
    s.set_cubes_with_callbacks(false);
}
