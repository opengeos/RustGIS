//! The type a new grid takes when none is given (#4530): a measured grid on a large-scale map in a
//! projected system, else a graticule; and a publication's two grids.

use super::*;
use rustgis_map::layout::{ElementKind, Grid, GridEdges, GridKind, GridStyle};

const SIRGAS_23S: &str = "EPSG:31983";

/// A map in `projection` with a layout of one frame at 1:`scale` over Belo Horizonte.
fn framed(projection: &str, scale: f64) -> (Session, u64) {
    let mut s = world();
    s.run("map.projection", &json!({"type": projection})).unwrap();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let id = s.project.layouts[0].elements.iter().find(|e| e.kind.code() == "mapFrame").unwrap().id.into();
    s.run("layout.update", &json!({"element": id, "center": [-44.0, -19.88], "scale": scale})).unwrap();
    (s, id)
}

fn grids(s: &Session) -> Vec<Grid> {
    let frame = s.project.layouts[0].elements.iter().find(|e| e.kind.code() == "mapFrame").unwrap();
    frame.kind.grid_list().cloned().collect()
}

/// A sheet of 6 × 4 km on a map in `projection`, with `parts` added to the call.
fn sheet(projection: &str, parts: Value) -> Result<(Session, Value), String> {
    let mut s = world();
    s.run("map.projection", &json!({"type": projection})).unwrap();
    let mut p = json!({"profile": "a4-portrait", "extent": [-44.03, -19.90, -43.97, -19.86]});
    p.as_object_mut().unwrap().extend(parts.as_object().unwrap().clone());
    let r = s.run("layout.publication", &p)?;
    Ok((s, r))
}

fn texts(s: &Session) -> String {
    let text = |k: &ElementKind| match k {
        ElementKind::Text { text, .. } => Some(text.clone()),
        _ => None,
    };
    // (A line wrapped to its box reads as one.)
    s.project.layouts[0].elements.iter().filter_map(|e| text(&e.kind)).collect::<Vec<_>>().join("\n").replace('\n', " ")
}

#[test]
fn a_new_grid_takes_the_type_its_frames_map_suits() {
    for (projection, scale, kind) in [
        (SIRGAS_23S, 25_000.0, GridKind::Measured),
        (SIRGAS_23S, 1_000_000.0, GridKind::Measured),
        (SIRGAS_23S, 1_000_001.0, GridKind::Graticule),
        ("ESRI:102033", 25_000.0, GridKind::Measured),
        ("mercator", 25_000.0, GridKind::Graticule),
        ("EPSG:3857", 25_000.0, GridKind::Graticule),
        ("globe", 1_000_000.0, GridKind::Graticule),
        // Projections of the whole world, by a preset and by codes, and a preset of a region.
        ("robinson", 25_000.0, GridKind::Graticule),
        ("ESRI:54030", 25_000.0, GridKind::Graticule),
        ("ESRI:54026", 25_000.0, GridKind::Graticule),
        ("EPSG:3395", 25_000.0, GridKind::Graticule),
        ("southPolar", 25_000.0, GridKind::Graticule),
        // A country's, whose method could draw the whole world, and a pole's, all the way round it.
        ("EPSG:27200", 25_000.0, GridKind::Measured),
        ("EPSG:3031", 25_000.0, GridKind::Measured),
    ] {
        for (command, extra) in [
            ("layout.addElement", json!({"kind": "grid"})),
            ("layout.addElement", json!({"kind": "grid", "type": "auto", "color": "#336699"})),
            ("layout.update", json!({"grid": true})),
            ("layout.update", json!({"grid": {"style": "ticks"}})),
        ] {
            let (mut s, id) = framed(projection, scale);
            let mut p = extra.clone();
            p[if command == "layout.update" { "element" } else { "frame" }] = json!(id);
            s.run(command, &p).unwrap();
            assert_eq!(grids(&s).iter().map(|g| g.kind).collect::<Vec<_>>(), [kind], "{projection} 1:{scale} {extra}");
        }
    }
}

#[test]
fn a_new_grid_goes_by_the_scale_and_map_the_same_update_gives_its_frame() {
    let (mut s, id) = framed(SIRGAS_23S, 5_000_000.0);
    s.run("layout.update", &json!({"element": id, "scale": 50_000, "grid": {}})).unwrap();
    assert_eq!(grids(&s)[0].kind, GridKind::Measured);
}

/// What was asked for before there was a choice stays what it was: a step is in degrees.
#[test]
fn a_new_grid_given_what_only_a_graticule_reads_is_one() {
    for options in [json!({"step": 0.02}), json!({"stepY": 0.01}), json!({"format": "dms"}), json!({"hemisphere": false})] {
        let (mut s, id) = framed(SIRGAS_23S, 25_000.0);
        s.run("layout.update", &json!({"element": id, "grid": options})).unwrap();
        let g = &grids(&s)[0];
        assert_eq!(g.kind, GridKind::Graticule, "{options}");
        assert_eq!(g.step, options["step"].as_f64().unwrap_or(0.0), "{options}");
    }
    // Metres, by the look of it: not cut to 90 degrees without a word.
    for (projection, key) in [(SIRGAS_23S, "step"), (SIRGAS_23S, "stepY"), ("mercator", "step"), ("equirectangular", "stepY")] {
        let (mut s, id) = framed(projection, 25_000.0);
        let err = s.run("layout.addElement", &json!({"kind": "grid", "frame": id, key: 1000})).unwrap_err();
        assert!(err.contains("1000 is too wide for degrees"), "{err}");
        assert!(grids(&s).is_empty());
        // The widest one is taken as it is.
        s.run("layout.addElement", &json!({"kind": "grid", "frame": id, key: 90})).unwrap();
        assert_eq!(grids(&s)[0].kind, GridKind::Graticule);
        // Nor on the graticule there is then.
        let err = s.run("layout.update", &json!({"element": id, "grid": {key: 1000}})).unwrap_err();
        assert!(err.contains("1000 is too wide for degrees"), "{err}");
        assert_eq!((grids(&s)[0].step.max(grids(&s)[0].step_y.unwrap_or(0.0)), grids(&s).len()), (90.0, 1));
        s.run("layout.update", &json!({"element": id, "grid": {"type": "measured", key: 1000}})).unwrap();
        s.run("layout.update", &json!({"element": id, "grid": {key: 2000}})).unwrap();
        assert_eq!(grids(&s)[0].kind, GridKind::Measured, "a measured grid's step is in its units");
    }
    // A step of 0 picks one, so it says nothing of the unit.
    let (mut s, id) = framed(SIRGAS_23S, 25_000.0);
    s.run("layout.addElement", &json!({"kind": "grid", "frame": id, "step": 0})).unwrap();
    assert_eq!(grids(&s)[0].kind, GridKind::Measured);
}

/// The type is picked once: a grid there is, as in a saved layout, keeps its own.
#[test]
fn a_grid_keeps_its_type_unless_it_is_asked_to_pick_one() {
    let (mut s, id) = framed("mercator", 25_000.0);
    s.run("layout.addElement", &json!({"kind": "grid", "frame": id})).unwrap();
    s.run("map.projection", &json!({"type": SIRGAS_23S})).unwrap();
    let mut s = new_session(Project::from_json(&serde_json::to_string(&s.project).unwrap()).unwrap());
    for grid in [json!(true), json!({"color": "#336699"}), json!({"labels": false})] {
        s.run("layout.update", &json!({"element": id, "grid": grid})).unwrap();
        assert_eq!(grids(&s)[0].kind, GridKind::Graticule, "{grid}");
    }
    s.run("layout.update", &json!({"element": id, "grid": {"type": "auto"}})).unwrap();
    assert_eq!(grids(&s)[0].kind, GridKind::Measured);
    for key in ["step", "stepY"] {
        let err = s.run("layout.update", &json!({"element": id, "grid": {"type": "auto", key: 500}})).unwrap_err();
        assert!(err.contains(&format!("{key} needs the grid's type")), "{err}");
    }
    let err = s.run("layout.update", &json!({"element": id, "grid": {"type": "both"}})).unwrap_err();
    assert!(err.contains("auto, graticule or measured"), "{err}");
}

#[test]
fn a_publication_of_a_map_in_a_projected_system_gets_its_grid_in_it() {
    for given in [json!({}), json!({"grid": "auto"}), json!({"grid": {"type": "auto"}}), json!({"grid": {"color": "#336699"}})] {
        let (s, r) = sheet(SIRGAS_23S, given.clone()).unwrap();
        assert_eq!(r["grid"], json!({"type": "measured", "crs": SIRGAS_23S, "step": 2000.0}), "{given}");
        assert!(texts(&s).contains("Datum: SIRGAS 2000 · UTM grid: 2 km"), "{}", texts(&s));
        assert_eq!(grids(&s).iter().map(|g| (g.kind, g.step)).collect::<Vec<_>>(), [(GridKind::Measured, 2000.0)]);
    }
    // A graticule where one is asked for, and on a map in degrees, in Web Mercator or of a country.
    for (projection, given) in [
        (SIRGAS_23S, json!({"grid": {"type": "graticule"}})),
        (SIRGAS_23S, json!({"grid": {"format": "dms"}})),
        ("equirectangular", json!({})),
        ("mercator", json!({})),
    ] {
        let (s, r) = sheet(projection, given.clone()).unwrap();
        assert_eq!(r["grid"], json!(0.02), "{projection} {given}");
        assert!(texts(&s).contains("Graticule: 1′12″"), "{}", texts(&s));
    }
    let (_, r) = sheet(SIRGAS_23S, json!({"extent": [-50.0, -25.0, -40.0, -15.0]})).unwrap();
    assert!(r["grid"].is_number(), "{r}");
    // The scale asked for counts, not the one the extent would fit at.
    let (_, r) = sheet(SIRGAS_23S, json!({"scale": 2_000_000})).unwrap();
    assert!(r["grid"].is_number(), "{r}");
    let (_, r) = sheet(SIRGAS_23S, json!({"grid": "none"})).unwrap();
    assert_eq!(r["grid"], Value::Null);
    let err = sheet(SIRGAS_23S, json!({"grid": "measured"})).map(|_| ()).unwrap_err();
    assert!(err.contains(r#"grid is "none", "auto", "both" or an object"#), "{err}");
}

/// The kind goes by the scale the frame comes out at, on figures too, whose height follows the map.
#[test]
fn a_publication_picks_its_grid_by_the_scale_it_is_drawn_at() {
    let (s, r) = sheet(SIRGAS_23S, json!({"profile": "figure-1col", "language": "pt"})).unwrap();
    assert_eq!((&r["grid"]["type"], &r["grid"]["crs"]), (&json!("measured"), &json!(SIRGAS_23S)), "{r}");
    assert!(texts(&s).contains("Quadrícula UTM: ") && !texts(&s).contains("Gratícula"), "{}", texts(&s));
    for profile in ["figure-1col", "thesis-half", "thesis-full", "a4-portrait", "a4-landscape"] {
        let mut kinds = std::collections::HashSet::new();
        for half in [0.15, 0.3, 0.45, 0.6, 0.75, 0.9, 1.05, 1.2, 1.5, 2.0, 3.0] {
            let extent = json!([-44.0 - half, -19.9 - half, -44.0 + half, -19.9 + half]);
            let (s, r) = sheet(SIRGAS_23S, json!({"profile": profile, "extent": extent})).unwrap();
            let scale = r["scale"].as_f64().unwrap();
            let measured = grids(&s)[0].kind == GridKind::Measured;
            // (A frame near the limit may cross it again with the other kind's labels.)
            if !(900_000.0..=1_100_000.0).contains(&scale) {
                assert_eq!(measured, scale <= 1_000_000.0, "{profile} {half} 1:{scale}");
            }
            kinds.insert(measured);
        }
        assert_eq!(kinds.len(), 2, "{profile} has both");
    }
}

#[test]
fn a_publication_draws_both_grids_each_labelled_on_its_own_edges() {
    let edges = |top, bottom, left, right| GridEdges { top, bottom, left, right };
    for profile in ["a4-portrait", "figure-1col"] {
        let (s, r) = sheet(SIRGAS_23S, json!({"grid": "both", "profile": profile, "sources": ["Every {grid}"]})).unwrap();
        let drawn = grids(&s);
        let [measured, graticule] = drawn.as_slice() else { panic!("{} grids", drawn.len()) };
        assert_eq!(
            (measured.kind, measured.style, measured.edges),
            (GridKind::Measured, GridStyle::Lines, edges(false, true, true, false))
        );
        assert_eq!(
            (graticule.kind, graticule.style, graticule.edges),
            (GridKind::Graticule, GridStyle::Ticks, edges(true, false, false, true))
        );
        assert_eq!(graticule.step, 0.02);
        let step = measured.step;
        assert_eq!(r["grid"], json!([{"type": "measured", "crs": SIRGAS_23S, "step": step}, {"type": "graticule", "step": 0.02}]));
        assert!(step > 0.0 && texts(&s).contains(&format!("UTM grid: {} km · Graticule: 1′12″", step / 1000.0)), "{}", texts(&s));
        // (A figure's sources go in its caption.)
        assert!(profile == "figure-1col" || texts(&s).contains(&format!("Every {} km · 1′12″", step / 1000.0)), "{}", texts(&s));
    }
    for (language, said) in [("pt", "Quadrícula UTM: 2 km · Gratícula: 1′12″"), ("es", "Cuadrícula UTM: 2 km · Retícula: 1′12″")]
    {
        let (s, _) = sheet(SIRGAS_23S, json!({"grid": "both", "language": language})).unwrap();
        assert!(texts(&s).contains(said), "{}", texts(&s));
    }
    // The map's system decides nothing here: on another map the measured grid is its UTM zone's.
    let (s, r) = sheet("mercator", json!({"grid": "both"})).unwrap();
    assert_eq!(r["grid"][0]["crs"], "EPSG:32723", "{r}");
    assert!(texts(&s).contains("UTM grid (EPSG:32723): 2 km · Graticule: 1′12″"), "{}", texts(&s));
}
