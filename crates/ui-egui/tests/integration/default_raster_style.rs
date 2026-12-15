//! The default raster style kept with the app's preferences, past its ranges (#4577).
use rustgis_engine::map::Stretch;
use rustgis_engine::{Project, Session};
use rustgis_ui_egui::{RustGisApp, Services};
use serde_json::{Value, json};

/// The app started with `stretch` in its saved default raster style, and what it says of it.
fn started(stretch: &Value) -> (RustGisApp, Vec<String>) {
    let pref = json!({"invert": true, "stretch": stretch}).to_string();
    let app = RustGisApp::new(Session::new(Project::default())).with_services(Services {
        load_pref: Some(Box::new(move |k| (k == "raster_default_style").then(|| pref.clone()))),
        ..Services::default()
    });
    assert!(app.session.raster_defaults.invert, "the preference is read");
    let said = app.session.notices.iter().map(|n| n.text.clone()).filter(|t| t.contains("default raster style")).collect();
    (app, said)
}

#[test]
fn a_saved_default_raster_style_past_its_ranges_is_brought_into_them_and_said() {
    for (saved, used, says) in [
        (
            json!({"PercentClip": {"low": 60.0, "high": 2.0}}),
            Stretch::PercentClip { low: 49.0, high: 2.0 },
            Some("The default raster style had its Percent Clip outside 0 to 49, so it was changed: low 60 is now 49"),
        ),
        (
            json!({"StandardDeviation": {"n": -1.0}}),
            Stretch::StandardDeviation { n: 0.1 },
            Some("The default raster style had its Standard Deviation outside 0.1 to 10, so it was changed: -1 is now 0.1"),
        ),
        (
            json!({"Custom": {"min": 0.0, "max": 9.0}}),
            Stretch::default(),
            Some("The default raster style held a custom stretch, in one raster's own units, so it was changed to the built-in stretch"),
        ),
        (json!({"PercentClip": {"low": 0.0, "high": 49.0}}), Stretch::PercentClip { low: 0.0, high: 49.0 }, None),
    ] {
        let (app, said) = started(&saved);
        assert_eq!(app.session.raster_defaults.stretch, used, "{saved}");
        assert_eq!(said, says.into_iter().collect::<Vec<_>>(), "{saved}");
    }
}
