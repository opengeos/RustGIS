//! The Layout view's page drawing and what is said of it (#3253).

use crate::RustGisApp;
use egui::vec2;
use rustgis_engine::data::{Coord, Dataset, Geometry, GeometryType};
use serde_json::json;

/// A directory of the test's own, removed with it.
struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn view(app: RustGisApp) -> egui_kittest::Harness<'static, RustGisApp> {
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            super::show(app, ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

fn failures(h: &egui_kittest::Harness<'static, RustGisApp>) -> Vec<String> {
    h.state().session.notices.iter().filter(|n| n.text.contains("couldn't be drawn")).map(|n| n.text.clone()).collect()
}

/// A page that can't be drawn keeps the picture drawn before, says why once, and isn't drawn
/// again until it changes or something lands.
#[test]
fn a_page_that_cannot_be_drawn_says_so_once_and_keeps_the_picture_before() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = Dir(std::env::temp_dir().join(format!("rustgis-page-fails-{}-{nanos}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let shp = dir.0.join("sites.shp");
    let mut ds = Dataset::new("sites", GeometryType::Point, vec![]);
    ds.push(Some(Geometry::Point(Coord::new(5.0, 5.0))), vec![]);
    rustgis_engine::data::io::write_path(&ds, &shp).unwrap();
    let mut app = RustGisApp::with_sample();
    app.run("layer.addData", json!({"path": shp.display().to_string(), "stream": true})).unwrap();
    app.run("layout.new", json!({"name": "Fails", "template": "blank"})).unwrap();
    app.run("layout.addFrame", json!({})).unwrap();
    let mut h = view(app);
    assert!(h.state().layout.texture.is_some(), "the page is drawn while the file is there");
    assert!(failures(&h).is_empty(), "{:?}", failures(&h));

    std::fs::remove_file(&shp).unwrap();
    // A legend that counts reads its layers whole, which the file now refuses.
    h.state_mut().run("layout.addElement", json!({"kind": "legend", "showCounts": true})).unwrap();
    h.run_steps(5);
    assert_eq!(failures(&h).len(), 1, "{:?}", h.state().session.notices.iter().map(|n| &n.text).collect::<Vec<_>>());
    assert!(h.state().layout.texture.is_some(), "the picture drawn before stays");
    assert!(h.state().layout.text_losses.is_some(), "and what the Format pane says of its texts");
    assert!(h.state().layout.key.is_some_and(|k| k.0 == h.state().session.revision), "not tried again on every frame");
    assert_eq!(super::tests::busy_marks(&h), 0, "a page that failed isn't still loading");

    h.state_mut().layout.redraw();
    h.run_steps(3);
    assert_eq!(failures(&h).len(), 1, "the same failure is said once: {:?}", failures(&h));
}
