//! A map frame draws at the scale it has, past the map view's coarsest zoom (#3362).

use super::*;
use rustgis_geom::Coord;
use rustgis_map::camera::MAX_RES;
use rustgis_map::layout::{ElementKind, Layout, PAPER_M_PER_PT, PT_PER_MM, frame_camera};

/// The frame called `name` on the last layout: its camera, its size in points and its scale.
fn frame(s: &Session, name: &str) -> (rustgis_map::Camera, (f64, f64), f64) {
    let l: &Layout = s.project.layouts.last().unwrap();
    let e = l.elements.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name}"));
    let ElementKind::MapFrame { map, center, scale, .. } = &e.kind else { panic!("{name} isn't a map frame") };
    let m = s.project.maps.iter().find(|m| &m.name == map).unwrap();
    (frame_camera(m, *center, *scale, 0.0, 0.0), (e.w * PT_PER_MM, e.h * PT_PER_MM), *scale)
}

/// The x range of the map the frame called `name` shows, in map units.
fn shown_x(s: &Session, name: &str) -> (f64, f64) {
    let (cam, (w, h), _) = frame(s, name);
    (cam.to_map(0.0, h / 2.0, w, h).x, cam.to_map(w, h / 2.0, w, h).x)
}

/// A world map in a blank layout's 40 mm frame, zoomed to all its layers.
fn small_world_frame() -> Session {
    let mut s = world();
    s.run("layout.new", &json!({"name": "Small", "template": "blank"})).unwrap();
    s.run("layout.addFrame", &json!({"x": 20, "y": 20, "w": 40, "h": 40})).unwrap();
    s.run("layout.frameZoom", &json!({"to": "full"})).unwrap();
    s
}

#[test]
fn a_small_frame_zoomed_to_full_extent_holds_it() {
    let s = small_world_frame();
    let (cam, _, _) = frame(&s, "Map Frame");
    assert!(cam.res > MAX_RES, "this frame needs a coarser scale than the view's limit: {}", cam.res);
    let e = s.map().shown_extent();
    let flat = s.map().flat();
    let (west, east) =
        (flat.forward_checked(Coord::new(e.min_x, 0.0)).unwrap().x, flat.forward_checked(Coord::new(e.max_x, 0.0)).unwrap().x);
    let (left, right) = shown_x(&s, "Map Frame");
    assert!(left <= west && right >= east, "{left} to {right} doesn't hold {west} to {east}");
}

#[test]
fn a_small_frames_scale_text_reads_its_scale() {
    let s = small_world_frame();
    let (cam, _, scale) = frame(&s, "Map Frame");
    let drawn = s.map().ground_res_at(&cam) / PAPER_M_PER_PT;
    assert!((drawn / scale - 1.0).abs() < 1e-9, "drawn at 1:{drawn:.0}, set to 1:{scale:.0}");
}

#[test]
fn a_publication_holds_a_rectangle_wider_than_the_views_limit() {
    let mut s = world();
    let p = json!({"profile": "figure-1col", "grid": "none", "crs": "EPSG:3857", "extent": [-30_000_000, -1000, 30_000_000, 1000]});
    s.run("layout.publication", &p).unwrap();
    let (left, right) = shown_x(&s, "Map Frame");
    assert!(left <= -30_000_000.0 && right >= 30_000_000.0, "{left} to {right}");
}

/// The inset shows four times the frame's width, but no farther out than the map view goes: past
/// that the world is a small picture in an empty box. It never shows less than the frame.
#[test]
fn an_inset_locator_stops_at_the_views_coarsest_zoom() {
    let mut s = world();
    for (case, extent, stops) in [
        ("a continent", [-150.0, -20.0, -40.0, 60.0], true),
        ("a country", [-10.0, 40.0, 0.0, 45.0], false),
        ("more than the world", [-180.0, -85.0, 180.0, 85.0], false),
    ] {
        s.run("layout.publication", &json!({"profile": "a4-portrait", "extent": extent, "locator": "inset"})).unwrap();
        let (inset, _, inset_scale) = frame(&s, "Locator");
        let (_, _, main_scale) = frame(&s, "Map Frame");
        assert!(inset_scale >= main_scale, "{case}: the inset at 1:{inset_scale}, the frame at 1:{main_scale}");
        if stops {
            assert!((inset.res / MAX_RES - 1.0).abs() < 1e-6, "{case}: {}", inset.res);
        } else if case == "a country" {
            let times = (shown_x(&s, "Locator").1 - shown_x(&s, "Locator").0) / (shown_x(&s, "Map Frame").1 - shown_x(&s, "Map Frame").0);
            assert!((3.8..4.2).contains(&times), "{case}: the inset shows {times:.2} times the frame");
        }
    }
}
