//! Labeling > Lock and pictures of the live map at a size of their own (#5115): they draw with the
//! lock the map has and take none.

use super::*;

/// [`world`] with labels on Cities and Lock on, no lock taken yet.
fn locked() -> Session {
    let mut s = world();
    s.run("labels.enable", &json!({"layer": "Cities", "on": true})).unwrap();
    s.run("labels.lock", &json!({"on": true})).unwrap();
    assert!(s.map().label_lock.is_none());
    s
}

#[test]
fn a_sized_picture_takes_no_lock() {
    for (width, height) in [(Some(200.0), Some(150.0)), (Some(200.0), None), (None, Some(150.0))] {
        let mut s = locked();
        crate::cmd::share::map_png(&mut s, width, height, None).unwrap();
        assert!(s.map().label_lock.is_none(), "{width:?} x {height:?} took the lock");
        assert!(s.map().label_lock_line_anchors.is_empty());
    }
}

#[test]
fn a_sized_picture_keeps_the_lock_held() {
    let mut s = locked();
    let id = s.map().layer_by_name("Cities").unwrap().id;
    let key = (id, 0, 0, 0);
    s.map_mut().label_lock = Some(vec![(key, rustgis_map::LockedPlace::default())]);
    s.map_mut().label_lock_line_anchors.insert(key, rustgis_geom::Coord::new(1.0, 2.0));
    let (lock, anchors) = (s.map().label_lock.clone(), s.map().label_lock_line_anchors.clone());
    crate::cmd::share::map_png(&mut s, Some(200.0), Some(150.0), None).unwrap();
    assert_eq!((&s.map().label_lock, &s.map().label_lock_line_anchors), (&lock, &anchors));
}

#[test]
fn a_sized_picture_that_fails_takes_no_lock() {
    let mut s = locked();
    // Cancelled, so refused once drawn.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let drawn = {
        let _cancelled = rustgis_data::progress::also_stop_when(stop);
        crate::cmd::share::map_png(&mut s, Some(200.0), Some(150.0), None)
    };
    assert!(drawn.is_err(), "the cancelled picture was made");
    assert!(s.map().label_lock.is_none(), "a picture that failed took the lock");
}

/// The view's own picture still takes it: it is what the user sees.
#[test]
fn a_picture_of_the_view_takes_the_lock() {
    let mut s = locked();
    crate::cmd::share::map_png(&mut s, None, None, None).unwrap();
    assert!(s.map().label_lock.is_some());
}

/// Nor does a time animation, drawn on the live map a frame at a time.
#[test]
fn a_time_animation_takes_no_lock() {
    let mut s = locked();
    s.run("time.set", &json!({"dates": ["2001-01-01", "2001-02-01"], "date": "2001-01-01"})).unwrap();
    let dir = std::env::temp_dir().join(format!("rustgis-lock-animation-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let zip = dir.join("time.zip");
    s.run("time.export", &json!({"path": zip, "width": 200, "height": 150})).unwrap();
    assert!(zip.exists());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(s.map().label_lock.is_none(), "the animation took the lock");
    assert!(s.map().label_lock_line_anchors.is_empty());
}

fn export(s: &mut Session, path: &std::path::Path) {
    s.run("share.exportMap", &json!({"path": path})).unwrap();
    assert!(path.exists());
}

/// With no live view, the first export's lock is the one later exports draw with.
#[test]
fn exports_without_a_live_view_keep_the_first_ones_labels() {
    for name in ["map.png", "map.tif"] {
        let mut s = locked();
        let dir = scratch(line!());
        export(&mut s, &dir.join(name));
        let first = (s.map().label_lock.clone(), s.map().label_lock_line_anchors.clone());
        assert!(first.0.as_ref().is_some_and(|l| !l.is_empty()), "{name}: no lock kept");
        s.run("map.zoomOut", &json!({})).unwrap();
        export(&mut s, &dir.join(format!("again-{name}")));
        assert_eq!((s.map().label_lock.clone(), s.map().label_lock_line_anchors.clone()), first, "{name}");
    }
}

#[test]
fn an_export_with_a_live_view_leaves_its_lock_alone() {
    let mut s = locked();
    s.live_view = true;
    let dir = scratch(line!());
    export(&mut s, &dir.join("map.png"));
    assert!(s.map().label_lock.is_none() && s.map().label_lock_line_anchors.is_empty());
}

/// An export written on a worker keeps its lock only if nothing changed while it was drawn.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_export_the_map_changed_under_keeps_no_lock() {
    use crate::cmd::exports::{export_land, export_start};
    let dir = scratch(line!());
    for changed in [false, true] {
        let mut s = locked();
        let path = dir.join(format!("map-{changed}.png"));
        let run = export_start(&mut s, "share.exportMap", &json!({"path": path})).unwrap();
        let (started, control) = (run.started(), std::sync::Arc::new(rustgis_analysis::control::Control::new()));
        let done = run.run(&control);
        if changed {
            s.run("map.zoomOut", &json!({})).unwrap();
        }
        export_land(&mut s, started, done).unwrap();
        assert_eq!(s.map().label_lock.is_some(), !changed, "changed: {changed}");
    }
}

/// A failed first headless locked export still reports its error and keeps no lock.
#[test]
fn a_failed_headless_locked_export_keeps_no_lock() {
    let dir = scratch(line!());
    let blocker = dir.join("not-a-folder");
    std::fs::write(&blocker, b"x").unwrap();
    for name in ["map.png", "map.tif"] {
        let mut s = locked();
        let path = blocker.join(name);
        let res = s.run("share.exportMap", &json!({"path": path}));
        assert!(res.is_err(), "{name}: write under a file succeeded");
        assert!(s.map().label_lock.is_none(), "{name}: a failed export kept a lock");
        assert!(s.map().label_lock_line_anchors.is_empty(), "{name}: a failed export kept anchors");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder of its own for one test's files.
fn scratch(test: u32) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rustgis-lock-export-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// #5115: a headless first export that keeps a label lock reports `DroppedLockedLabel` naming
/// labelled streamed layers whose rows failed, were still pending, or were sampled; a clean
/// streamed layer emits none.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn headless_first_export_lock_names_incomplete_streamed_layers() {
    use rustgis_data::loss::LossCode;
    use rustgis_data::source::{Batch, FeatureSource, Request, SourceInfo};
    use rustgis_data::{Dataset, Field, FieldType, Geometry, GeometryType, Value as Attr};
    use rustgis_geom::{Coord, Extent};
    use rustgis_map::source::{PostgisOrigin, SourceLayer};

    #[derive(Clone, Copy)]
    enum Mode {
        Clean,
        Failed,
        Sampled,
    }

    struct MockSource {
        info: SourceInfo,
        rows: Vec<rustgis_data::Feature>,
        mode: Mode,
    }

    impl FeatureSource for MockSource {
        fn info(&self) -> &SourceInfo {
            &self.info
        }
        fn walks_views(&self) -> bool {
            true
        }
        fn read(&self, _req: &Request) -> rustgis_data::Result<Batch> {
            match self.mode {
                Mode::Failed => Err(rustgis_data::DataError::Format("the server went away".into())),
                Mode::Clean | Mode::Sampled => Ok(Batch {
                    matched: if matches!(self.mode, Mode::Sampled) { 100 } else { self.rows.len() as u64 },
                    features: self.rows.clone(),
                    complete: matches!(self.mode, Mode::Clean),
                    skipped: 0,
                    unread_dates: Vec::new(),
                    rounded_dates: Vec::new(),
                    null_text: Vec::new(),
                    notes: Default::default(),
                    not_utf8: Vec::new(),
                    every_row: None,
                }),
            }
        }
    }

    let make_session = |source: SourceLayer| {
        let mut s = Session::new(Project::default());
        s.map_mut().basemap = rustgis_map::Basemap::Blank;
        s.map_mut().add_streamed("Sites", source);
        s.view_size = (300.0, 200.0);
        assert!(s.zoom_to(&Extent::new(-35.0, -15.0, 35.0, 15.0)));
        s.run("labels.enable", &json!({"layer": "Sites", "on": true})).unwrap();
        s.run("labels.lock", &json!({"on": true})).unwrap();
        assert!(s.map().label_lock.is_none());
        s
    };

    let mock_source = |mode: Mode| {
        let mut ds = Dataset::new("Sites", GeometryType::Point, vec![Field::new("name", FieldType::Text)]);
        ds.push(Some(Geometry::Point(Coord::new(-10.0, 0.0))), vec![Attr::Text("Alpha".into())]);
        ds.push(Some(Geometry::Point(Coord::new(10.0, 0.0))), vec![Attr::Text("Beta".into())]);
        let info = SourceInfo {
            name: "Sites".into(),
            geometry_type: GeometryType::Point,
            fields: ds.fields.clone(),
            crs: "EPSG:4326".into(),
            extent: Extent::new(-30.0, -10.0, 30.0, 10.0),
            count: Some(2),
            format: "Mock",
            indexed: false,
            notes: Default::default(),
            zm_dropped: false,
        };
        SourceLayer::from_path("sites.gpkg", None, Box::new(MockSource { info, rows: ds.features.to_vec(), mode }))
    };

    let dropped_notices = |s: &Session, mark: u64| -> Vec<String> {
        s.notices_since(mark).iter().filter(|n| n.loss() == Some(LossCode::DroppedLockedLabel)).map(|n| n.text.clone()).collect()
    };

    let dir = scratch(line!());

    // Failed and sampled streamed layers emit DroppedLockedLabel naming the layer (PNG and GeoTIFF).
    for (tag, mode, file) in [
        ("failed-png", Mode::Failed, "failed.png"),
        ("failed-tif", Mode::Failed, "failed.tif"),
        ("sampled-png", Mode::Sampled, "sampled.png"),
    ] {
        let mut s = make_session(mock_source(mode));
        let mark = s.notice_mark();
        export(&mut s, &dir.join(file));
        assert!(s.map().label_lock.is_some(), "{tag}: lock kept");
        let said = dropped_notices(&s, mark);
        assert_eq!(said.len(), 1, "{tag}: expected one DroppedLockedLabel notice: {said:?}");
        assert!(said[0].contains("Sites"), "{tag}: notice names layer: {said:?}");
    }

    // Pending streamed layer (still opening, reads left untouched on the drawn copy): emits DroppedLockedLabel naming it.
    {
        let mut src = SourceLayer::default();
        src.postgis = Some(PostgisOrigin {
            database: "postgres://127.0.0.1:1/test".into(),
            table: "public.sites".into(),
            crs: None,
            family: Some(rustgis_data::source::Family::Points),
        });
        let _open = src.defer_database_open().expect("deferred open");
        assert!(src.is_pending(), "source is pending while opening");
        let mut s = make_session(src);
        s.map_mut().leave_reads();
        let mark = s.notice_mark();
        export(&mut s, &dir.join("pending.png"));
        assert!(s.map().label_lock.is_some(), "pending: lock kept");
        let said = dropped_notices(&s, mark);
        assert_eq!(said.len(), 1, "pending: expected one DroppedLockedLabel notice: {said:?}");
        assert!(said[0].contains("Sites"), "pending: notice names layer: {said:?}");
    }

    // Clean streamed layer emits no DroppedLockedLabel notice (PNG and GeoTIFF).
    for file in ["clean.png", "clean.tif"] {
        let mut s = make_session(mock_source(Mode::Clean));
        let mark = s.notice_mark();
        export(&mut s, &dir.join(file));
        assert!(s.map().label_lock.is_some(), "{file}: lock kept");
        let said = dropped_notices(&s, mark);
        assert!(said.is_empty(), "{file}: clean export must emit no DroppedLockedLabel notice: {said:?}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}
