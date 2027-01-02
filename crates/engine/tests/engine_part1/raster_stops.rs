//! Colours at fixed values of a raster (#4002): `raster.symbology`'s `stops` and `stepped`.

use crate::layer_ids::with_dem;
use rustgis_data::loss::LossCode;
use rustgis_data::raster::{ColorHint, Crs, GeoTransform, Raster};
use rustgis_engine::Session;
use rustgis_engine::map::raster::{RasterLayer, RasterRenderer, RasterStyle, Stretch};
use rustgis_engine::map::{
    Ramp,
    layout::{ColorScale, color_scale},
};
use serde_json::{Value, json};

fn style(s: &Session, id: u32) -> &RasterStyle {
    &s.map().layer(id).unwrap().raster.as_ref().unwrap().style
}

/// The values the layer is coloured at, and whether stepped.
fn stops(s: &Session, id: u32) -> Option<(Vec<f64>, bool)> {
    style(s, id).renderer.stops().map(|own| (own.at().iter().map(|(v, _)| *v).collect(), own.stepped()))
}

/// How many notices of stops removed there are since the last look.
fn said(s: &mut Session) -> usize {
    std::mem::take(&mut s.notices).iter().filter(|n| n.loss() == Some(LossCode::DroppedColorStops)).count()
}

/// Whether the interface can say each of a preset's notices in its own language: as a template, not
/// a finished text.
fn translatable(s: &Session) -> bool {
    s.notices.iter().all(|n| n.translated(|key, _| key.to_string()).is_some_and(|t| t.contains("{label}")))
}

fn two() -> Value {
    json!([[200, "#4E7A52"], [900.5, "#C9C7A0"]])
}

/// Set on a Stretch or a relief, kept by a change of anything else, and taken off by `null`, which
/// draws the layer as it was before them.
#[test]
fn stops_are_kept_until_taken_off_and_null_draws_as_before() {
    for before in [
        json!({"type": "stretch", "ramp": "Viridis", "invert": true}),
        json!({"type": "stretch", "ramp": "Harbour"}),
        json!({"type": "shadedRelief", "ramp": "Viridis"}),
        json!({"type": "shadedRelief", "grey": true}),
    ] {
        let (mut s, id) = with_dem();
        let run = |s: &mut Session, mut p: Value| {
            p["layer"] = json!(id);
            p["type"] = p.get("type").or(before.get("type")).cloned().unwrap();
            s.run("raster.symbology", &p).unwrap();
        };
        run(&mut s, before.clone());
        let was = style(&s, id).clone();
        s.notices.clear();
        run(&mut s, json!({"stops": two()}));
        assert_eq!(stops(&s, id), Some((vec![200.0, 900.5], false)));
        run(&mut s, json!({"stepped": true, "zFactor": 1}));
        s.run("raster.stretch", &json!({"layer": id, "type": "minMax"})).unwrap();
        assert_eq!(stops(&s, id), Some((vec![200.0, 900.5], true)), "{before}");
        let info = s.run("raster.info", &json!({"layer": id})).unwrap();
        assert_eq!((&info["stops"][1], &info["stepped"]), (&json!([900.5, "#C9C7A0"]), &json!(true)));
        assert_eq!(info["drawnBounds"]["bands"], json!([]), "the stretch doesn't set the colours");
        run(&mut s, json!({"stops": null}));
        assert_eq!(style(&s, id).renderer, was.renderer, "{before}");
        assert_eq!(said(&mut s), 0);
    }
}

/// Stops set again with a ramp to wait under them stay stepped, `stepped` left out.
#[test]
fn stops_given_with_a_ramp_stay_stepped() {
    let (mut s, id) = with_dem();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two(), "stepped": true})).unwrap();
    let more = json!([[1, "#000000"], [2, "#FFFFFF"]]);
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "Viridis", "stops": more})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![1.0, 2.0], true)));
    assert_eq!((style(&s, id).renderer.ramp(), said(&mut s)), (Some(Ramp::Viridis), 0));
}

/// A stretch of none waits under the stops as the ramp does, and is there once they are taken off.
#[test]
fn a_stretch_of_none_is_there_after_the_stops() {
    for kind in ["stretch", "shadedRelief"] {
        let (mut s, id) = with_dem();
        s.run("raster.symbology", &json!({"layer": id, "type": kind})).unwrap();
        s.run("raster.stretch", &json!({"layer": id, "type": "none"})).unwrap();
        for own in [two(), Value::Null] {
            s.run("raster.symbology", &json!({"layer": id, "type": kind, "stops": own})).unwrap();
            assert_eq!(style(&s, id).stretch, Stretch::None, "{kind} {own}");
        }
    }
}

/// Another way of colouring the raster takes them off, and says so once.
#[test]
fn another_colouring_takes_the_stops_off_and_says_so() {
    for (command, p) in [
        ("raster.symbology", json!({"type": "stretch", "ramp": "Viridis"})),
        ("raster.symbology", json!({"type": "classify"})),
        ("raster.symbology", json!({"type": "shadedRelief", "grey": true})),
        ("raster.symbology", json!({"type": "shadedRelief", "tones": {"flat": "#E8E0D0"}})),
        ("layer.ramp", json!({"ramp": "Viridis"})),
    ] {
        let (mut s, id) = with_dem();
        s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two()})).unwrap();
        // The relief's elevations are the stretch's: they are kept from one to the other.
        s.run("raster.symbology", &json!({"layer": id, "type": "shadedRelief"})).unwrap();
        assert!(stops(&s, id).is_some() && said(&mut s) == 0);
        let mut p = p;
        p["layer"] = json!(id);
        s.run(command, &p).unwrap();
        assert_eq!((stops(&s, id), said(&mut s)), (None, 1), "{p}");
    }
}

/// A layout's colorbar runs from the first stop to the last, whatever the stretch, each value along
/// it in the colour the map gives it, on a grey relief as on a Stretch; stepped, a box for each stop.
#[test]
fn a_colorbar_draws_the_stops_colours_at_its_values() {
    for (kind, stepped) in [("stretch", false), ("stretch", true), ("shadedRelief", false)] {
        let (mut s, id) = with_dem();
        if kind == "shadedRelief" {
            s.run("raster.symbology", &json!({"layer": id, "type": kind, "grey": true})).unwrap();
        }
        let own = json!([[250, "#4E7A52"], [333.5, "#C9C7A0"]]);
        s.run("raster.symbology", &json!({"layer": id, "type": kind, "stops": own, "stepped": stepped})).unwrap();
        s.run("raster.stretch", &json!({"layer": id, "type": "minMax"})).unwrap();
        let scale = color_scale(s.map().layer(id).unwrap().raster.as_ref().unwrap());
        let Some(ColorScale::Stops { stops, colors, stepped: boxes }) = scale else { panic!("{scale:?} for {kind}") };
        assert_eq!((&stops[..], boxes), (&[250.0, 333.5][..], stepped));
        let own = style(&s, id).renderer.stops().unwrap();
        assert!(colors.iter().all(|(v, c)| *c == own.color(*v as f32)), "{colors:?} on a {kind}, stepped {stepped}");
        assert!(own.at().iter().all(|stop| colors.contains(stop)), "every stop at its value: {colors:?}");
        if stepped {
            assert_eq!(colors, own.at());
        } else {
            assert!(colors.is_sorted_by(|a, b| a.0 < b.0) && colors.len() > 200, "{colors:?}");
        }
    }
}

/// Another band's values are in other units: the stops go with theirs, and it is said.
#[test]
fn stops_go_with_their_band() {
    let more = json!([[1, "#000000"], [2, "#FFFFFF"]]);
    for (command, p, left) in [
        ("raster.symbology", json!({"type": "stretch", "band": 2}), None),
        // Those given for the other band replace the layer's, which are lost all the same.
        ("raster.symbology", json!({"type": "stretch", "band": 2, "stops": more}), Some((vec![1.0, 2.0], false))),
        ("raster.bands", json!({"red": 3, "green": 2, "blue": 1}), None),
    ] {
        let gt = GeoTransform { origin_x: 0.0, origin_y: 1.0, pixel_width: 1.0, pixel_height: -1.0 };
        let bands = vec![vec![1.0, 2.0], vec![3.0, 4.0], vec![5.0, 6.0]];
        let r = Raster::new("three", 2, 1, bands, gt, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
        let mut s = crate::common::new_session(rustgis_engine::Project::default());
        let id = s.map_mut().add_raster("three", RasterLayer::from_path(r, "three.tif"));
        s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "band": 1, "stops": two()})).unwrap();
        let mut p = p;
        p["layer"] = json!(id);
        s.run(command, &p).unwrap();
        assert_eq!((stops(&s, id), said(&mut s)), (left, 1), "{command}");
    }
}

/// Pasted on another layer, the stops' values are in the units of the one copied: said.
#[test]
fn pasted_stops_are_said_to_be_in_the_copied_units() {
    let (mut s, id) = with_dem();
    let more = s.run("layer.addDataBytes", &json!({"fileName": "b.tif", "data": crate::common::raster_fixture::dem_b64()})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two()})).unwrap();
    s.run("layer.copySymbology", &json!({"layer": id})).unwrap();
    s.run("layer.pasteSymbology", &json!({"layers": [more["layer"]]})).unwrap();
    assert!(s.notices.iter().any(|n| n.text.contains("the copied color stops are in the units of")));
    assert!(stops(&s, more["layer"].as_u64().unwrap() as u32).is_some());
}

#[test]
fn stops_that_cant_be_read_are_refused_and_change_nothing() {
    let (mut s, id) = with_dem();
    let was = style(&s, id).clone();
    for (p, why) in [
        (json!({"stops": [[1, "#000000"]]}), "2 to 64 stops, not 1"),
        (json!({"stops": (0..100).map(|i| json!([i, "#000000"])).collect::<Vec<_>>()}), "2 to 64 stops, not 100"),
        (json!({"stops": [[2, "#000000"], [1, "#FFFFFF"]]}), "ascending"),
        (json!({"stops": [[1, "#000000"], [2, "#FFFFFF80"]]}), "[value, \"#RRGGBB\"]"),
        (json!({"stops": [[1, "#000000"], ["2", "#FFFFFF"]]}), "[value, \"#RRGGBB\"]"),
        (json!({"stops": "Viridis"}), "or null for none"),
        (json!({"stepped": true}), "goes with"),
        (json!({"stops": two(), "stepped": "yes"}), "true or false"),
        (json!({"type": "classify", "stops": two()}), "Stretch or a Shaded Relief"),
        (json!({"type": "shadedRelief", "stops": two(), "grey": true}), "leave \"grey\" out"),
        (json!({"type": "shadedRelief", "stops": two(), "tones": {}}), "\"tones\": null"),
    ] {
        let mut p = p;
        p["layer"] = json!(id);
        let e = s.run("raster.symbology", &p).unwrap_err();
        assert!(e.contains(why), "{p}: {e}");
        assert_eq!(style(&s, id), &was, "{p}");
    }
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two()})).unwrap();
    let e = s.run("raster.setDefaultStyle", &json!({"layer": id, "fromLayer": true})).unwrap_err();
    assert!(e.contains("this raster's own units"), "{e}");
    let e = s.run("layer.invertRamp", &json!({"layer": id})).unwrap_err();
    assert!(e.contains("set at fixed values"), "{e}");
}

/// A preset holds the stops of the relief it is saved from and gives them to another layer; one
/// without leaves the layer its own.
#[test]
fn relief_presets_save_and_restore_stops() {
    let (mut s, id) = with_dem();
    let relief = json!({"layer": id, "type": "shadedRelief", "ramp": "Viridis", "altitude": 30, "stops": two(), "stepped": true});
    s.run("raster.symbology", &relief).unwrap();
    s.run("raster.saveReliefPreset", &json!({"layer": id, "save": "Tinted"})).unwrap();
    s.notices.clear();
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "alpine"})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![200.0, 900.5], true)), "the layer's own stay under a preset without");
    assert_eq!(style(&s, id).renderer.ramp(), Some(Ramp::Viridis));
    assert!(s.notices.is_empty(), "{:?}", s.notices.iter().map(|n| &n.text).collect::<Vec<_>>());

    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "Magma"})).unwrap();
    s.notices.clear();
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "Tinted"})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![200.0, 900.5], true)));
    assert!(matches!(style(&s, id).renderer, RasterRenderer::ShadedRelief { altitude: 30.0, ramp: Some(Ramp::Magma), .. }));
    assert!(s.notices.is_empty(), "{:?}", s.notices.iter().map(|n| &n.text).collect::<Vec<_>>());

    // Applied again it takes nothing; over other stops of the layer's, it says they were replaced.
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "Tinted"})).unwrap();
    assert_eq!(said(&mut s), 0);
    s.run("raster.symbology", &json!({"layer": id, "type": "shadedRelief", "stops": [[1, "#000000"], [2, "#FFFFFF"]]})).unwrap();
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "Tinted"})).unwrap();
    assert!(translatable(&s));
    assert_eq!((stops(&s, id), said(&mut s)), (Some((vec![200.0, 900.5], true)), 1));

    // On a toned relief, the tones the stops take the place of are said once.
    s.run("raster.symbology", &json!({"layer": id, "type": "shadedRelief", "tones": {"flat": "#E8E0D0"}})).unwrap();
    s.notices.clear();
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "Tinted"})).unwrap();
    assert!(stops(&s, id).is_some());
    assert_eq!(s.notices.iter().map(|n| n.loss()).collect::<Vec<_>>(), [Some(LossCode::DroppedReliefColor)]);

    // A preset's tones are left out on a layer with stops, and that is said.
    s.run("raster.symbology", &json!({"layer": id, "type": "shadedRelief", "tones": {"flat": "#E8E0D0"}})).unwrap();
    s.run("raster.saveReliefPreset", &json!({"layer": id, "save": "Toned"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two()})).unwrap();
    s.notices.clear();
    s.run("raster.reliefPreset", &json!({"layer": id, "preset": "Toned"})).unwrap();
    assert!(s.notices.iter().any(|n| n.text.contains("has color stops")) && translatable(&s));

    // Over a qualitative ramp, the relief is in the stops' colours, not said to be grey.
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "Harbour", "stops": two()})).unwrap();
    s.notices.clear();
    let answer = s.run("raster.reliefPreset", &json!({"layer": id, "preset": "alpine"})).unwrap();
    assert_eq!((&answer["warnings"], s.notices.len()), (&json!([]), 0));
}

/// Saved with its own requirement, so an older version refuses the project rather than draw the
/// ramp, and read back as it was; a bad list refuses the file.
#[test]
fn a_project_with_stops_says_what_it_requires_and_opens_alike() {
    let (mut s, id) = with_dem();
    let plain = serde_json::to_string(&s.project).unwrap();
    assert!(!plain.contains("raster-color-stops") && !plain.contains("\"stops\""), "none saves nothing new");
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stops": two()})).unwrap();
    let text = serde_json::to_string(&s.project).unwrap();
    assert!(serde_json::from_str::<Value>(&text).unwrap()["requires"].as_array().unwrap().contains(&json!("raster-color-stops")));
    let again = crate::common::new_session(rustgis_engine::Project::from_json(&text).unwrap());
    assert_eq!(style(&again, id).renderer, style(&s, id).renderer);
    assert!(rustgis_engine::Project::from_json(&text.replace("[900.5,", "[100.5,")).unwrap_err().contains("ascending"));
    // A file with tones beside stops, which color the relief too, loses the tones.
    let mut toned: Value = serde_json::from_str(include_str!("../../../../schema/fixtures/raster_color_stops.rgis")).unwrap();
    let layers = toned["maps"][0]["layers"].as_array_mut().unwrap();
    let relief = layers.iter_mut().find_map(|l| l.pointer_mut("/raster/style/renderer/ShadedRelief")).unwrap();
    (relief["ramp"], relief["tones"]) = (Value::Null, json!({"flat": [1, 2, 3, 255]}));
    toned["requires"].as_array_mut().unwrap().push(json!("shaded-relief-tones"));
    let mut repaired = crate::common::new_session(rustgis_engine::Project::default());
    repaired.run("project.openText", &json!({"text": toned.to_string()})).unwrap();
    assert!(repaired.notices.iter().any(|n| n.loss() == Some(LossCode::ChangedRepaired) && n.text.contains("color stops")));
    let renderer = &repaired.map().layers.iter().find_map(|l| l.raster.as_ref()).unwrap().style.renderer;
    assert!(matches!(renderer, RasterRenderer::ShadedRelief { tones: None, stops: Some(_), .. }), "{renderer:?}");

    let fixture = include_str!("../../../../schema/fixtures/raster_color_stops.rgis");
    let opened = crate::common::new_session(rustgis_engine::Project::from_json(fixture).unwrap());
    let layer = opened.map().layers.iter().find(|l| l.raster.is_some()).unwrap();
    assert_eq!(stops(&opened, layer.id), Some((vec![200.0, 1000.0, 2700.0], true)));
}

/// A hypsometric palette as GDAL writes one: its colours blend between its own elevations.
const RELIEF: &str = "200 78 122 82\n756 201 199 160\n900.5 250 248 242\nnv 0 0 0 0\n";

fn with_relief() -> (Session, u32) {
    let (mut s, id) = with_dem();
    s.run("ramp.add", &json!({"text": RELIEF, "file": "relief.txt"})).unwrap();
    (s, id)
}

/// `stopsFromRamp` draws a palette file's colours at the file's own values, whatever the stretch,
/// with the ramp given or the layer's own; a file whose colours change at once gives stepped stops.
#[test]
fn a_palette_files_values_colour_a_raster() {
    for kind in ["stretch", "shadedRelief"] {
        let (mut s, id) = with_relief();
        s.run("raster.symbology", &json!({"layer": id, "type": kind, "ramp": "relief", "stopsFromRamp": true})).unwrap();
        s.run("raster.stretch", &json!({"layer": id, "type": "minMax"})).unwrap();
        assert_eq!(stops(&s, id), Some((vec![200.0, 756.0, 900.5], false)), "{kind}");
        let own = style(&s, id).renderer.stops().unwrap().clone();
        assert_eq!(own.color(756.0).hex(), "#C9C7A0");
        // The ramp itself waits under them, in a copy without the values, so a layer saves as before.
        let ramp = style(&s, id).renderer.ramp().unwrap();
        assert_eq!(ramp, s.ramp("relief").unwrap());
        assert!(!serde_json::to_string(&ramp).unwrap().contains("value"), "{ramp:?}");
        // Chosen as a ramp alone it is spread over the stretch, as ever, until its values are asked for.
        s.run("raster.symbology", &json!({"layer": id, "type": kind, "ramp": "relief", "stopsFromRamp": false})).unwrap();
        assert_eq!(stops(&s, id), None);
        s.run("raster.symbology", &json!({"layer": id, "type": kind, "stopsFromRamp": true, "stepped": true})).unwrap();
        assert_eq!(stops(&s, id), Some((vec![200.0, 756.0, 900.5], true)));
    }
    let (mut s, id) = with_dem();
    let steps = "200 78/122/82 756 78/122/82\n756 201/199/160 900 201/199/160\n";
    s.run("ramp.add", &json!({"text": steps, "file": "steps.cpt"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "ramp": "steps", "stopsFromRamp": true})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![200.0, 756.0], true)));
}

/// What can't be drawn at a ramp's own values is refused, saying why, with the layer as it was.
#[test]
fn stops_from_a_ramp_without_values_are_refused() {
    let (mut s, id) = with_relief();
    s.run("ramp.add", &json!({"text": "0% 0 0 0\n100% 255 255 255", "file": "percent.txt"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "Viridis"})).unwrap();
    let was = style(&s, id).clone();
    for (p, why) in [
        (json!({"ramp": "percent"}), "'percent' has no values of its own"),
        (json!({"ramp": "Terrain"}), "'Terrain' has no values of its own"),
        (json!({}), "'Viridis' has no values of its own"),
        (json!({"ramp": "nowhere"}), "'nowhere'"),
        (json!({"ramp": "relief", "stops": two()}), "not both"),
        (json!({"ramp": "relief", "type": "classify"}), "Stretch or a Shaded Relief"),
        (json!({"ramp": "relief", "stopsFromRamp": "yes"}), "true or false"),
        (json!({"ramp": "relief", "type": "shadedRelief", "grey": true}), "grey"),
    ] {
        let mut given = json!({"layer": id, "type": "stretch", "stopsFromRamp": true});
        given.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
        let refused = s.run("raster.symbology", &given).unwrap_err();
        assert!(refused.contains(why), "{p}: {refused}");
        assert_eq!(style(&s, id), &was, "{p}");
    }
    let unknown = s.run("raster.symbology", &json!({"layer": "nowhere", "stopsFromRamp": true})).unwrap_err();
    assert!(unknown.contains("nowhere"), "{unknown}");
    // The layer's own ramp, replaced in the project by another of its name, isn't taken for it.
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "relief"})).unwrap();
    s.run("ramp.add", &json!({"text": "0 0 0 0\n9 255 255 255\n", "file": "relief.txt"})).unwrap();
    let replaced = s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stopsFromRamp": true})).unwrap_err();
    assert!(replaced.contains("isn't the one the layer has"), "{replaced}");
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "relief", "stopsFromRamp": true})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![0.0, 9.0], false)));
    // One with the same colours and spacing is taken, at the values it has now.
    s.run("ramp.add", &json!({"text": "100 0 0 0\n109 255 255 255\n", "file": "relief.txt"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stopsFromRamp": true})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![100.0, 109.0], false)));
    // Gone from the project, it isn't said never to have had values.
    s.run("ramp.remove", &json!({"name": "relief"})).unwrap();
    let gone = s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stopsFromRamp": true})).unwrap_err();
    assert!(gone.contains("'relief' isn't in the project any more"), "{gone}");
}

/// The layer's own ramp is known again in a reopened project: its evenly spaced copy is saved without
/// positions, which come back a rounding away from the ones the project's list has.
#[test]
fn a_reopened_layers_own_ramp_still_gives_its_values() {
    let (mut s, id) = with_dem();
    s.run("ramp.add", &json!({"text": "0.1 0 0 0\n0.2 9 9 9\n0.3 99 99 99\n", "file": "index.txt"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "ramp": "index"})).unwrap();
    let text = serde_json::to_string(&s.project).unwrap();
    s.project = rustgis_engine::Project::from_json(&text).unwrap();
    assert_ne!(style(&s, id).renderer.ramp(), s.ramp("index").ok(), "the positions differ by a rounding");
    s.run("raster.symbology", &json!({"layer": id, "type": "stretch", "stopsFromRamp": true})).unwrap();
    assert_eq!(stops(&s, id), Some((vec![0.1, 0.2, 0.3], false)));
}

/// A palette file's values that a ramp can't keep are said when it is added, not only when they are
/// asked for.
#[test]
fn a_palette_added_without_its_values_says_so() {
    let (mut s, id) = with_relief();
    let said = |s: &Session| s.notices.iter().filter(|n| n.loss() == Some(rustgis_data::loss::LossCode::DroppedRampValues)).count();
    s.run("ramp.add", &json!({"text": "0% 0 0 0\n100% 255 255 255", "file": "percent.txt"})).unwrap();
    assert_eq!(said(&s), 0, "nothing lost");
    s.run("ramp.add", &json!({"text": "INTERPOLATION:DISCRETE\n100,255,0,0,255,a\n200,0,255,0,255,b\n", "file": "classes.txt"})).unwrap();
    assert_eq!(said(&s), 1);
    assert!(s.notices.last().unwrap().text.starts_with("classes: the file's colors were added, without the values"));
    let qgis = include_str!("../../../map/testdata/qgis/generated/qml/raster-singlebandpseudocolor-interpolated.qml");
    s.run("ramp.add", &json!({"text": qgis, "file": "dem.qml"})).unwrap();
    assert_eq!(said(&s), 2);
    // A cyclic palette would be drawn in its last colour past its end, where GMT starts it again.
    s.run("ramp.add", &json!({"text": "# CYCLIC\n0 red 300 blue\n300 blue 600 red\n", "file": "aspect.cpt"})).unwrap();
    assert_eq!(said(&s), 3);
    let refused = s.run("raster.symbology", &json!({"layer": id, "ramp": "aspect", "stopsFromRamp": true})).unwrap_err();
    assert!(refused.contains("'aspect' has no values of its own"), "{refused}");
}

/// A project requires `ramp-values` while a ramp of its list keeps a file's values, and no longer
/// once that ramp is removed, though a layer is still coloured at them. A ramp file has a header for
/// the same reason only.
#[test]
fn only_a_ramp_that_keeps_values_is_required_by_a_project_or_a_ramp_file() {
    let requires = |s: &Session| {
        let saved: Value = serde_json::from_str(&serde_json::to_string(&s.project).unwrap()).unwrap();
        saved["requires"].as_array().is_some_and(|r| r.contains(&json!("ramp-values")))
    };
    let (mut s, id) = with_dem();
    s.run("ramp.add", &json!({"text": "0% 0 0 0\n100% 255 255 255", "file": "percent.txt"})).unwrap();
    assert!(!requires(&s), "a ramp without values");
    let dir = std::env::temp_dir().join(format!("rustgis-ramp-values-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |n: &str| dir.join(n).display().to_string();
    s.run("ramp.save", &json!({"path": path("bare.rgisramp")})).unwrap();
    assert!(std::fs::read_to_string(path("bare.rgisramp")).unwrap().starts_with('['), "the bare list, as before");

    s.run("ramp.add", &json!({"text": RELIEF, "file": "relief.txt"})).unwrap();
    s.run("raster.symbology", &json!({"layer": id, "ramp": "relief", "stopsFromRamp": true})).unwrap();
    assert!(requires(&s));
    let text = serde_json::to_string(&s.project).unwrap();
    assert_eq!(rustgis_engine::Project::from_json(&text).unwrap().ramps, s.project.ramps);
    s.run("ramp.save", &json!({"path": path("valued.rgisramp")})).unwrap();
    let saved = std::fs::read_to_string(path("valued.rgisramp")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&saved).unwrap()["requires"], json!(["ramp-values"]));
    let (mut other, _) = with_dem();
    other.run("ramp.add", &json!({"path": path("valued.rgisramp")})).unwrap();
    assert_eq!(other.project.ramps, s.project.ramps);
    let newer = saved.replace("ramp-values", "from-the-future");
    assert!(other.run("ramp.add", &json!({"text": newer})).unwrap_err().contains("from-the-future"));
    let _ = std::fs::remove_dir_all(&dir);

    s.run("ramp.remove", &json!({"name": "relief"})).unwrap();
    assert!(!requires(&s), "nothing left that an older version would lose");
    assert_eq!(stops(&s, id), Some((vec![200.0, 756.0, 900.5], false)), "the layer keeps its stops");

    let fixture = include_str!("../../../../schema/fixtures/ramp_values.rgis");
    let opened = rustgis_engine::Project::from_json(fixture).unwrap();
    assert_eq!(opened.ramps[0].values(), [0.0, 756.0, 2700.0]);
}
