//! Animation keyframes keep the view's bearing and pitch, and the animation turns and tilts
//! between them (#4497); a keyframe saved before they were kept follows the camera, as it did.

use super::*;
use crate::map::view::Keyframe;

/// The frames `animation.export` writes, decoded, for keyframes already added.
fn frames(s: &mut Session, name: &str, fps: u32) -> Vec<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("rustgis-keyframe-turn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let zip = dir.join(format!("{name}.zip"));
    s.run("animation.export", &json!({"path": zip, "fps": fps, "width": 160, "height": 100})).unwrap();
    let read = rustgis_data::zip::read(&std::fs::read(&zip).unwrap()).unwrap();
    std::fs::remove_file(&zip).unwrap();
    read.iter().map(|(_, png)| crate::render::decode_png(png).unwrap().data().to_vec()).collect()
}

/// A still map export of the frames' size, at the view as it is.
fn still(s: &mut Session, name: &str) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("rustgis-keyframe-turn-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join(format!("{name}.png"));
    s.run("share.exportMap", &json!({"path": png, "width": 160, "height": 100})).unwrap();
    let image = crate::render::decode_png(&std::fs::read(&png).unwrap()).unwrap().data().to_vec();
    std::fs::remove_file(&png).unwrap();
    image
}

fn distinct(frames: &[Vec<u8>]) -> usize {
    let mut seen: Vec<&Vec<u8>> = Vec::new();
    for f in frames {
        if !seen.contains(&f) {
            seen.push(f);
        }
    }
    seen.len()
}

/// Two keyframes at bearings 0° and 60°, exported at 3 fps over 2 s, give 7 frames, each turned
/// further than the last; the middle one is the still export at 30°. The camera is as it was
/// after the export.
#[test]
fn keyframes_at_two_bearings_export_a_turn() {
    let mut s = world();
    s.view_size = (640.0, 400.0);
    s.run("map.goToXY", &json!({"lon": 10.0, "lat": 45.0, "scale": 20_000_000})).unwrap();
    s.run("animation.add", &Value::Null).unwrap();
    s.run("map.setBearing", &json!({"bearing": 60})).unwrap();
    s.run("animation.add", &json!({"seconds": 2})).unwrap();
    assert_eq!(
        s.map().animation.iter().map(|k| (k.bearing, k.pitch)).collect::<Vec<_>>(),
        [(Some(0.0), Some(0.0)), (Some(60.0), Some(0.0))]
    );
    let before = s.map().camera;
    let turn = frames(&mut s, "turn", 3);
    assert_eq!(turn.len(), 7);
    assert_eq!(distinct(&turn), 7, "every frame of the turn is drawn at a bearing of its own");
    assert_eq!(s.map().camera, before, "the export leaves the camera as it was");
    s.run("map.setBearing", &json!({"bearing": 30})).unwrap();
    assert!(turn[3] == still(&mut s, "turn-30"), "the middle frame is the view at 30°");
    s.run("map.setBearing", &json!({"bearing": 60})).unwrap();
    assert!(turn[6] == still(&mut s, "turn-60"), "the last frame is the view at 60°");
}

/// A tilt between two keyframes is exported too: the frames lean further back each step.
#[test]
fn keyframes_at_two_pitches_export_a_tilt() {
    let mut s = world();
    s.view_size = (640.0, 400.0);
    s.run("map.goToXY", &json!({"lon": 10.0, "lat": 45.0, "scale": 20_000_000})).unwrap();
    s.run("animation.add", &Value::Null).unwrap();
    s.run("map.setPitch", &json!({"pitch": 50})).unwrap();
    s.run("animation.add", &json!({"seconds": 1})).unwrap();
    s.run("map.setPitch", &json!({"pitch": 0})).unwrap();
    let tilt = frames(&mut s, "tilt", 3);
    assert_eq!(tilt.len(), 4);
    assert_eq!(distinct(&tilt), 4);
    assert_eq!(s.map().camera.pitch, 0.0, "the export leaves the camera as it was");
    s.run("map.setPitch", &json!({"pitch": 50})).unwrap();
    assert!(tilt[3] == still(&mut s, "tilt-50"), "the last frame is the view tilted 50°");
}

/// The bearing turns the short way round, through north: 350° to 10° turns 20°, not 340°, both
/// in the animation's maths and in its frames.
#[test]
fn a_turn_takes_the_short_way_round() {
    let k = |bearing: f64| Keyframe {
        center: rustgis_geom::Coord::new(0.0, 0.0),
        scale: 1e6,
        seconds: 1.0,
        bearing: Some(bearing),
        pitch: Some(0.0),
    };
    let (a, b) = (k(350.0), k(10.0));
    assert_eq!(Keyframe::turn_between(&a, &b, 0.5, (0.0, 0.0)).0, 0.0);
    assert_eq!(Keyframe::turn_between(&a, &b, 0.25, (0.0, 0.0)).0, -5.0);
    assert_eq!(Keyframe::turn_between(&b, &a, 0.25, (0.0, 0.0)).0, 5.0);
    let mut s = world();
    s.view_size = (640.0, 400.0);
    s.run("map.goToXY", &json!({"lon": 10.0, "lat": 45.0, "scale": 20_000_000})).unwrap();
    s.run("map.setBearing", &json!({"bearing": 350})).unwrap();
    s.run("animation.add", &Value::Null).unwrap();
    s.run("map.setBearing", &json!({"bearing": 10})).unwrap();
    s.run("animation.add", &json!({"seconds": 2})).unwrap();
    let turn = frames(&mut s, "short", 1);
    s.run("map.setBearing", &json!({"bearing": 0})).unwrap();
    assert!(turn[1] == still(&mut s, "north"), "half way, the view faces north");
}

/// A project's keyframes saved before keyframes kept a bearing and pitch open without a notice,
/// require nothing, save as they were read, and export at the camera's bearing as they did: two
/// keyframes of one view give identical frames, drawn turned as the camera is.
#[test]
fn keyframes_without_bearing_and_pitch_follow_the_camera() {
    let text = include_str!("../../../../schema/fixtures/animation_keyframes.rgis");
    let mut project = Project::from_json(text).unwrap();
    assert!(project.take_read_notices(&crate::project::ALL_PARTS).is_empty());
    assert!(project.maps[0].animation.iter().all(|k| k.bearing.is_none() && k.pitch.is_none()));
    let saved = serde_json::to_value(&project).unwrap();
    let read: Value = serde_json::from_str(text).unwrap();
    assert_eq!(saved["maps"][0]["animation"], read["maps"][0]["animation"], "the keyframes save as they were read");
    assert_eq!(saved["requires"], json!(null));
    isolate_plugins();
    let mut s = Session::new(project);
    s.view_size = (640.0, 400.0);
    s.run("map.setBearing", &json!({"bearing": 60})).unwrap();
    let old = frames(&mut s, "old", 2);
    assert_eq!(old.len(), 5);
    assert_eq!(distinct(&old), 1, "the frames keep the camera's bearing, as before");
    // The view of the keyframes, turned as the camera is.
    let k = s.map().animation[0].clone();
    s.run("map.goToXY", &json!({"lon": k.center.x, "lat": k.center.y, "scale": k.scale})).unwrap();
    assert_eq!(s.map().camera.bearing, 60.0);
    assert!(old[0] == still(&mut s, "old-60"));
}

/// A keyframe that turns or tilts the view requires `keyframe-turn`, so an older reader refuses
/// the project rather than exporting it unturned and saving it without; north-up, untilted ones
/// don't, as an older reader draws them the same.
#[test]
fn a_turning_keyframe_is_required() {
    let text = include_str!("../../../../schema/fixtures/keyframe_turn.rgis");
    let mut project = Project::from_json(text).unwrap();
    assert!(project.take_read_notices(&crate::project::ALL_PARTS).is_empty());
    let keys = &project.maps[0].animation;
    assert_eq!(keys.iter().map(|k| (k.bearing, k.pitch)).collect::<Vec<_>>(), [(Some(350.0), Some(0.0)), (Some(10.0), Some(50.0))]);
    assert_eq!(serde_json::to_value(&project).unwrap()["requires"], json!([crate::project::KEYFRAME_TURN]));
    for k in &mut project.maps[0].animation {
        (k.bearing, k.pitch) = (Some(0.0), Some(0.0));
    }
    assert_eq!(serde_json::to_value(&project).unwrap()["requires"], json!(null));
    project.maps[0].animation[1].pitch = Some(10.0);
    assert_eq!(serde_json::to_value(&project).unwrap()["requires"], json!([crate::project::KEYFRAME_TURN]));
}

/// `animation.add` is undone and redone with the bearing and pitch it kept.
#[test]
fn adding_a_keyframe_undoes_and_redoes_with_its_turn() {
    let mut s = world();
    s.run("map.setBearing", &json!({"bearing": -40})).unwrap();
    s.run("map.setPitch", &json!({"pitch": 30})).unwrap();
    s.run("animation.add", &Value::Null).unwrap();
    let added = s.map().animation.clone();
    assert_eq!(added.iter().map(|k| (k.bearing, k.pitch)).collect::<Vec<_>>(), [(Some(-40.0), Some(30.0))]);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.map().animation.is_empty());
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(s.map().animation, added);
}
