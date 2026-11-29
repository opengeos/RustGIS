//! Right-to-left display text paints rewritten, and leaves the screen in logical order.

use egui::OutputCommand;
use rustgis_engine::data::display_marks::{MARKS, RUN_END, logical};
use serde_json::json;

use super::*;
use crate::{RustGisApp, Services};

const TEMPLATE: &str = "Added: {names}";
const NAME: &str = "GeoPackage 42";

fn fa() -> Lang {
    Lang::from_code("fa").unwrap()
}

/// The sample project with the interface in Persian.
fn persian() -> RustGisApp {
    let mut app = RustGisApp::with_sample();
    app.run("ui.language", json!({"code": "fa"})).unwrap();
    set_current(fa());
    app
}

/// A message as painted, and as it must leave the screen.
fn message() -> (String, String) {
    let args = &[("names", NAME)];
    let (shown, text) = (fmt(TEMPLATE, args), fmt_raw(TEMPLATE, args));
    assert_ne!(shown, text, "the fixture must be rewritten for display");
    (shown, text)
}

fn marked(s: &str) -> bool {
    s.contains(MARKS)
}

#[test]
fn every_persian_text_comes_back_from_its_display_form() {
    let mut rewritten = 0;
    for text in fa().0.catalog().values().flat_map(|entries| entries.values()) {
        let shown = rtl::visual(text);
        if shown == *text {
            assert_eq!(logical(&shown), None);
            continue;
        }
        rewritten += 1;
        assert_eq!(logical(&shown).as_ref(), Some(text));
    }
    assert!(rewritten > 0);
}

#[test]
fn data_without_marks_is_left_alone() {
    for data in ["Cities", "رودخانه GeoPackage (2)", "پنل ygolobmyS", ""] {
        assert_eq!(logical(data), None, "{data:?}");
    }
}

#[test]
fn only_the_marked_part_of_a_composed_string_is_put_back() {
    set_current(fa());
    let (shown, text) = message();
    set_current(Lang::EN);
    let composed = format!("roads (a) · {shown} · (b) رود 12");
    assert_eq!(logical(&composed), Some(format!("roads (a) · {text} · (b) رود 12")));
}

#[test]
fn a_display_form_cut_anywhere_keeps_its_text() {
    set_current(fa());
    let (shown, _) = message();
    set_current(Lang::EN);
    let letters = |s: &str| s.chars().filter(|c| !MARKS.contains(c)).count();
    for (at, _) in shown.char_indices() {
        for piece in [&shown[..at], &shown[at..]] {
            let back = logical(piece).unwrap_or_else(|| piece.to_owned());
            assert_eq!(letters(&back), letters(piece), "{piece:?} gave {back:?}");
        }
    }
}

#[test]
fn english_text_takes_no_marks() {
    set_current(Lang::EN);
    let shown = fmt(TEMPLATE, &[("names", NAME)]);
    assert!(!marked(&shown), "{shown:?}");
    assert_eq!(logical(&shown), None);
}

#[test]
fn a_layer_buffered_from_the_map_menu_is_named_in_logical_order() {
    let mut app = persian();
    let args = &[("distance", "500 m")];
    let (shown, text) = (fmt("Buffer {distance}", args), fmt_raw("Buffer {distance}", args));
    assert_ne!(shown, text);
    app.run("gp.bufferPoint", json!({"lon": 8.5, "lat": 47.4, "distance": 500.0, "units": "Meters", "name": shown})).unwrap();
    assert!(app.session.map().layers.iter().any(|l| l.name == text), "no layer named {text:?}");
    let saved = serde_json::to_string(&app.session.project).unwrap();
    set_current(Lang::EN);
    assert!(!marked(&saved), "the saved project holds a display mark");
}

#[test]
fn a_notice_is_kept_in_logical_order() {
    let mut app = persian();
    let (shown, text) = message();
    app.session.notify(shown.clone(), false);
    assert_eq!(app.session.notices.last().unwrap().text, text);
    app.session.notify_redacted(rustgis_engine::Session::redacted(&shown), true);
    assert_eq!(app.session.notices.last().unwrap().text, text);
    let report = app.session.diagnostics.report(rustgis_engine::data::diagnostics::Filter::All);
    set_current(Lang::EN);
    assert!(report.contains(&text) && !marked(&report), "{report}");
}

#[test]
fn a_download_is_offered_under_its_logical_name() {
    let offered = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = offered.clone();
    let mut app = persian().with_services(Services {
        download: Some(Box::new(move |name, _| {
            seen.borrow_mut().push(name.to_owned());
            Ok(())
        })),
        ..Default::default()
    });
    let (shown, text) = message();
    assert!(app.download_bytes(&format!("{shown}.csv"), Vec::new()));
    app.save_download(&shown).unwrap();
    set_current(Lang::EN);
    assert_eq!(*offered.borrow(), [format!("{text}.csv"), format!("{text}.rgis")]);
    assert_eq!(app.session.project.name, text);
}

#[test]
fn the_clipboard_and_the_window_title_get_logical_order() {
    let app = persian();
    set_current(fa());
    let (shown, text) = message();
    // No Persian font is needed to read what leaves the window.
    let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().build_ui_state(
        |ui, app: &mut RustGisApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    // Set once the harness's first frames are done: only this test's frames are read.
    h.state_mut().session.project.name = shown.clone();
    h.state_mut().ui.copy_out = Some(shown);
    let mut copied = Vec::new();
    let mut titles = Vec::new();
    for _ in 0..3 {
        h.step();
        let output = h.output();
        for command in &output.platform_output.commands {
            if let OutputCommand::CopyText(s) = command {
                copied.push(s.clone());
            }
        }
        for command in output.viewport_output.values().flat_map(|v| &v.commands) {
            if let egui::ViewportCommand::Title(s) = command {
                titles.push(s.clone());
            }
        }
    }
    set_current(Lang::EN);
    assert_eq!(copied, std::slice::from_ref(&text));
    assert!(!titles.is_empty() && titles.iter().all(|t| t.starts_with(&text) && !marked(t)), "{titles:?}");
}

#[test]
fn the_marks_do_not_change_what_is_painted() {
    set_current(fa());
    let (shown, _) = message();
    set_current(Lang::EN);
    let plain = shown.replace(MARKS, "");
    assert_ne!(plain, shown, "the display form carries marks");
    let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().build_ui(move |ui| {
        let width = |s: &str| {
            let galley = ui.painter().layout_no_wrap(s.to_owned(), egui::FontId::proportional(14.0), egui::Color32::WHITE);
            galley.rect.size()
        };
        assert_eq!(width(&shown), width(&plain));
    });
    h.step();
}

/// The strings of the text shapes the last frame paints.
fn painted_texts<S>(h: &egui_kittest::Harness<'_, S>) -> Vec<String> {
    fn collect(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => into.push(text.galley.job.text.clone()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, into)),
            _ => {}
        }
    }
    let mut texts = Vec::new();
    h.output().shapes.iter().for_each(|s| collect(&s.shape, &mut texts));
    texts
}

/// Data is kept in logical order and painted like interface text, wherever it is painted; a
/// display form is painted as it is.
#[test]
fn data_in_logical_order_is_painted_in_display_form() {
    set_current(fa());
    let (shown, _) = message();
    set_current(Lang::EN);
    let data = "رود GeoPackage 42";
    let expected = rtl::visual(data).replace(MARKS, "");
    assert_ne!(expected, data, "the fixture must need rewriting to paint");
    let marked_label = shown.clone();
    let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().build_ui(move |ui| {
        if ui.ctx().plugin_opt::<LogicalOutput>().is_none() {
            ui.ctx().add_plugin(LogicalOutput);
        }
        ui.label(data);
        ui.label(&marked_label);
        ui.label("Cities");
        egui::Area::new(egui::Id::unique("over")).show(ui.ctx(), |ui| ui.label(data));
    });
    h.step();
    let texts = painted_texts(&h);
    assert_eq!(texts.iter().filter(|t| **t == expected).count(), 2, "{texts:?}");
    assert!(!texts.iter().any(|t| t == data), "{texts:?}");
    assert!(texts.contains(&shown) && texts.iter().any(|t| t == "Cities"), "{texts:?}");
}

/// A mark with no partner, as data may hold, is neither removed nor reorders anything.
#[test]
fn a_mark_with_no_partner_is_left_where_it_is() {
    set_current(fa());
    let (shown, _) = message();
    set_current(Lang::EN);
    for mark in MARKS {
        assert_eq!(logical(&format!("abc (d){mark} def")), None, "{mark:?}");
    }
    // A run and a line whose ends were cut off stay as they are painted.
    let end = shown.rfind(RUN_END).unwrap();
    assert_eq!(logical(&shown[..end]), None);
}

#[test]
fn a_layer_named_in_logical_order_is_painted_in_display_form_in_the_app() {
    let mut app = persian();
    set_current(fa());
    let data = "رود GeoPackage 42";
    let expected = rtl::visual(data).replace(MARKS, "");
    app.run("layer.rename", json!({"layer": "Cities", "name": data})).unwrap();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1400.0, 900.0)).allow_missing_glyphs().build_ui_state(
        |ui, app: &mut RustGisApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.step();
    let texts = painted_texts(&h);
    set_current(Lang::EN);
    assert!(texts.contains(&expected), "{texts:?}");
    assert!(!texts.iter().any(|t| t == data), "{texts:?}");
}

/// A text field places its caret and clicks by what it laid out, so that is what it paints.
#[test]
fn a_text_field_paints_what_it_edits() {
    let mut value = String::from("رود GeoPackage 42");
    let data = value.clone();
    let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().with_accessibility_check(false).build_ui(move |ui| {
        if ui.ctx().plugin_opt::<LogicalOutput>().is_none() {
            ui.ctx().add_plugin(LogicalOutput);
        }
        ui.text_edit_singleline(&mut value);
        ui.text_edit_multiline(&mut value);
    });
    h.step();
    let texts = painted_texts(&h);
    assert_eq!(texts.iter().filter(|t| **t == data).count(), 2, "{texts:?}");
}

/// The Script box lays its own text out, and paints it as it edits it too.
#[test]
fn the_script_box_paints_what_it_edits() {
    let data = "# رود GeoPackage 42";
    let mut h = egui_kittest::Harness::builder().allow_missing_glyphs().with_accessibility_check(false).build_ui(move |ui| {
        if ui.ctx().plugin_opt::<LogicalOutput>().is_none() {
            ui.ctx().add_plugin(LogicalOutput);
        }
        let palette = crate::scriptcolor::Palette::of(&crate::theme::Tokens::light());
        let galley = crate::scriptcolor::layout(ui, data, &[], palette, 600.0);
        ui.painter().galley(egui::pos2(8.0, 8.0), galley, egui::Color32::WHITE);
    });
    h.step();
    let texts = painted_texts(&h);
    assert!(texts.iter().any(|t| t == data), "{texts:?}");
}
