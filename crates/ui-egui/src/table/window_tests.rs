//! The attribute table in a window of its own (#3930): moved there and back with its state, its
//! keys, the wait for the main window, and the window remembered.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use egui::{Event, Key, Modifiers, Pos2, Rect, ViewportEvent, ViewportId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rustgis_engine::data::{Dataset, Field, FieldType, GeometryType, Value as V};
use serde_json::{Value, json};

use crate::RustGisApp;
use crate::detach::Part;

/// What the table's system window was given, and what it drew and was built with, in its last
/// pass.
#[derive(Default)]
struct Window {
    events: Vec<Event>,
    close: bool,
    passes: usize,
    texts: Vec<String>,
    position: Option<Pos2>,
    size: Option<egui::Vec2>,
    /// Where the system reports the window, and the time of the pass.
    outer: Option<Rect>,
    time: f64,
}

thread_local! {
    static WINDOW: RefCell<Window> = RefCell::default();
}

fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
        egui::Shape::Vec(all) => all.iter().for_each(|s| texts(s, out)),
        _ => {}
    }
}

/// A system window as `eframe` draws one: a pass of its own, with its own input.
fn system_windows() {
    egui::Context::set_immediate_viewport_renderer(|ctx, mut window| {
        let id = window.ids.this;
        let (events, close, outer, time) = WINDOW.with_borrow_mut(|w| {
            w.position = window.builder.position;
            w.size = window.builder.inner_size;
            (std::mem::take(&mut w.events), std::mem::take(&mut w.close), w.outer, w.time)
        });
        let mut input = egui::RawInput {
            viewport_id: id,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 520.0))),
            focused: true,
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut info = egui::ViewportInfo { focused: Some(true), outer_rect: outer, inner_rect: outer, ..Default::default() };
        if close {
            info.events.push(ViewportEvent::Close);
        }
        input.viewports.insert(id, info);
        let mut out = ctx.run_ui(input, |ui| (window.viewport_ui_cb)(ui));
        out.textures_delta.clear();
        WINDOW.with_borrow_mut(|w| {
            w.passes += 1;
            w.texts.clear();
            out.shapes.iter().for_each(|s| texts(&s.shape, &mut w.texts));
        });
    });
}

/// A layer of three parcels, its table open under the map, as the app draws them in a frame.
fn harness(app: RustGisApp, system: bool) -> (Harness<'static, RustGisApp>, u32) {
    WINDOW.take();
    if system {
        system_windows();
    }
    let mut app = app;
    let mut ds = Dataset::new("Parcels", GeometryType::Point, vec![Field::new("Name", FieldType::Text)]);
    for name in ["Bravo parcel", "Alpha parcel", "Other lot"] {
        ds.push(None, vec![V::Text(name.into())]);
    }
    let id = app.session.map_mut().add_dataset(ds);
    app.session.table_layer = Some(id);
    let mut fonts = false;
    let mut h = Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            let ctx = ui.ctx().clone();
            crate::inuse::follow(app, &ctx);
            crate::fieldmenu::play(app, &ctx);
            crate::chrome::shortcuts(app, &ctx);
            super::show(app, ui);
            super::show_window(app, &ctx);
            crate::fieldmenu::show(app, &ctx);
        },
        app,
    );
    h.ctx.set_embed_viewports(!system);
    steps(&mut h);
    (h, id)
}

fn steps(h: &mut Harness<'static, RustGisApp>) {
    for _ in 0..4 {
        h.step();
    }
}

fn run(h: &mut Harness<'static, RustGisApp>, id: &str, params: Value) {
    let done = h.state_mut().run(id, params);
    assert!(done.is_ok(), "{done:?}");
    steps(h);
}

fn shown() -> Vec<String> {
    WINDOW.with_borrow(|w| w.texts.clone())
}

fn in_window(text: &str) -> bool {
    shown().iter().any(|t| t == text)
}

fn press(h: &mut Harness<'static, RustGisApp>, modifiers: Modifiers, key: Key) {
    let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
    WINDOW.with_borrow_mut(|w| w.events.extend([event(true), event(false)]));
    steps(h);
}

#[test]
fn the_table_moves_to_its_window_and_back_with_its_state() {
    let (mut h, id) = harness(RustGisApp::with_sample(), true);
    h.get_by_label("Name").click();
    steps(&mut h);
    h.state_mut().table.filter = "parcel".into();
    h.state_mut().session.run("select.rows", &json!({"layer": id, "rows": [1], "mode": "new"})).unwrap();
    steps(&mut h);
    let sort = h.state().table.sort;
    assert!(sort.is_some());
    h.get_by_label("Detach").click();
    steps(&mut h);
    assert!(h.state().table.window.out);
    assert!(WINDOW.with_borrow(|w| w.passes) > 0);
    // In the window, not under the map.
    assert!(in_window("Parcels") && in_window("Alpha parcel") && in_window("Attach"), "{:?}", shown());
    assert!(!in_window("Other lot"), "the filter came along");
    assert!(h.query_by_label("Alpha parcel").is_none());
    assert!(h.query_by_label("Detach").is_none());
    // Asked again, nothing moves.
    run(&mut h, "ui.table.window", json!({"detached": true}));
    assert!(h.state().table.window.out);
    run(&mut h, "ui.table.window", json!({"detached": false}));
    assert!(!h.state().table.window.out);
    h.get_by_label("Detach");
    h.get_by_label("Alpha parcel");
    assert_eq!(h.state().session.table_layer, Some(id));
    assert_eq!(h.state().table.sort, sort);
    assert_eq!(h.state().table.filter, "parcel");
    assert_eq!(h.state().session.map().layer(id).unwrap().selection, [1]);
    // Without a value it goes the other way.
    run(&mut h, "ui.table.window", Value::Null);
    assert!(h.state().table.window.out);
    assert!(h.state_mut().run("ui.table.window", json!({"detached": "yes"})).is_err());
}

#[test]
fn closing_the_window_attaches_and_closing_the_table_keeps_it_out() {
    let (mut h, id) = harness(RustGisApp::with_sample(), true);
    run(&mut h, "ui.table.window", json!({"detached": true}));
    WINDOW.with_borrow_mut(|w| w.close = true);
    steps(&mut h);
    assert!(!h.state().table.window.out);
    h.get_by_label("Alpha parcel");
    // Closed while out, the table opens in its window again.
    run(&mut h, "ui.table.window", json!({"detached": true}));
    h.state_mut().session.table_layer = None;
    steps(&mut h);
    let passes = WINDOW.with_borrow(|w| w.passes);
    steps(&mut h);
    assert_eq!(WINDOW.with_borrow(|w| w.passes), passes, "no window without a table");
    assert!(h.state().table.window.out);
    h.state_mut().session.table_layer = Some(id);
    steps(&mut h);
    assert!(in_window("Alpha parcel"));
    assert!(h.query_by_label("Alpha parcel").is_none());
}

#[test]
fn a_selection_made_in_the_window_is_the_maps() {
    let (mut h, id) = harness(RustGisApp::with_sample(), true);
    run(&mut h, "ui.table.window", json!({"detached": true}));
    // Select All, in the window, is for the table's layer, as in the table under the map.
    press(&mut h, Modifiers::COMMAND, Key::A);
    assert_eq!(h.state().session.map().layer(id).unwrap().selection, [0, 1, 2]);
    assert!(in_window("3 of 3 selected"), "{:?}", shown());
    // And the map's selection shows in the window.
    h.state_mut().session.run("select.rows", &json!({"layer": id, "rows": [2], "mode": "new"})).unwrap();
    steps(&mut h);
    assert!(in_window("1 of 3 selected"), "{:?}", shown());
}

#[test]
fn the_arrows_move_the_current_cell_in_the_window() {
    let (mut h, _) = harness(RustGisApp::with_sample(), true);
    run(&mut h, "ui.table.window", json!({"detached": true}));
    press(&mut h, Modifiers::NONE, Key::ArrowDown);
    assert!(h.state().table.current.is_some());
    // Not taken by the main window, where the table isn't.
    assert_ne!(crate::inuse::pane(h.state()), crate::inuse::Pane::Table);
}

#[test]
fn a_question_in_the_main_window_greys_the_table_out_and_says_why() {
    let (mut h, id) = harness(RustGisApp::with_sample(), true);
    run(&mut h, "ui.table.window", json!({"detached": true}));
    h.state_mut().ui.command_search = Some(String::new());
    steps(&mut h);
    assert!(in_window("Command Search is open in the main window."), "{:?}", shown());
    press(&mut h, Modifiers::COMMAND, Key::A);
    assert!(h.state().session.map().layer(id).unwrap().selection.is_empty());
    h.state_mut().ui.command_search = None;
    steps(&mut h);
    assert!(!in_window("Command Search is open in the main window."));
}

#[test]
fn inside_the_app_the_window_fits_a_small_screen() {
    let (mut h, _) = harness(RustGisApp::with_sample(), false);
    h.set_size(egui::vec2(640.0, 480.0));
    run(&mut h, "ui.table.window", json!({"detached": true}));
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(640.0, 480.0));
    for label in ["Attach", "Alpha parcel"] {
        let rect = h.get_by_label(label).rect();
        assert!(screen.contains_rect(rect), "{label} at {rect:?}");
    }
    h.get_by_label("Attach").click();
    steps(&mut h);
    assert!(!h.state().table.window.out);
}

#[test]
fn the_touch_interface_offers_no_window() {
    let (mut h, _) = harness(RustGisApp::with_sample(), true);
    h.state_mut().chrome = Some(|_, _| {});
    assert!(h.state_mut().run("ui.table.window", json!({"detached": true})).is_err());
    assert!(!h.state().table.window.out);
}

/// An app whose preferences are `saved`, as the desktop app keeps them.
fn with_prefs(saved: &Arc<Mutex<Vec<(String, String)>>>, stored: Option<&str>) -> RustGisApp {
    let log = saved.clone();
    let stored = stored.map(str::to_string);
    let services = crate::Services {
        load_pref: Some(Box::new(move |k| (k == crate::detach::PREF).then(|| stored.clone()).flatten())),
        save_pref: Some(Box::new(move |k, v| {
            log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((k.to_string(), v.to_string()))
        })),
        ..crate::Services::default()
    };
    RustGisApp::with_sample().with_services(services)
}

fn last_saved(saved: &Arc<Mutex<Vec<(String, String)>>>) -> Value {
    // Nothing saved reads as null, which no assertion takes for an entry.
    let all = saved.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    all.iter().rev().find(|(k, _)| k == crate::detach::PREF).and_then(|(_, v)| serde_json::from_str(v).ok()).unwrap_or_default()
}

#[test]
fn the_window_is_remembered_with_where_it_was() {
    let saved = Arc::new(Mutex::new(Vec::new()));
    let (mut h, _) = harness(with_prefs(&saved, None), true);
    run(&mut h, "ui.table.window", json!({"detached": true}));
    assert_eq!(last_saved(&saved)["table"]["out"], json!(true));
    // Never moved: where the system puts it, as large as the table likes.
    assert_eq!(WINDOW.with_borrow(|w| (w.position, w.size)), (None, Some(egui::vec2(900.0, 520.0))));
    // Moved to the second monitor, and left there.
    let there = Rect::from_min_size(egui::pos2(2000.0, 80.0), egui::vec2(700.0, 400.0));
    WINDOW.with_borrow_mut(|w| (w.outer, w.time) = (Some(there), 1.0));
    steps(&mut h);
    WINDOW.with_borrow_mut(|w| w.time = 2.0);
    steps(&mut h);
    let entry = &last_saved(&saved)["table"];
    assert_eq!([&entry["x"], &entry["y"], &entry["w"], &entry["h"]], [&json!(2000.0), &json!(80.0), &json!(700.0), &json!(400.0)]);
    // The Script's entry, with the table's, and a part a newer version saved is kept.
    assert_eq!(last_saved(&saved)["script"]["out"], json!(false));

    // The next start: out again, where it was.
    let stored = json!({"table": entry, "chart": {"out": true}}).to_string();
    let saved = Arc::new(Mutex::new(Vec::new()));
    let (mut h, _) = harness(with_prefs(&saved, Some(&stored)), true);
    assert!(h.state().table.window.out);
    steps(&mut h);
    assert_eq!(WINDOW.with_borrow(|w| (w.position, w.size)), (Some(there.min), Some(there.size())));
    assert!(in_window("Alpha parcel"));
    run(&mut h, "ui.table.window", json!({"detached": false}));
    assert_eq!(last_saved(&saved)["chart"], json!({"out": true}), "another version's part is kept");
    assert_eq!(last_saved(&saved)["table"]["x"], json!(2000.0), "the place is kept while it is attached");
}

#[test]
fn a_window_off_every_monitor_opens_over_the_main_window() {
    let stored = json!({"table": {"out": true, "x": 2000.0, "y": 80.0, "w": 700.0, "h": 400.0}}).to_string();
    let saved = Arc::new(Mutex::new(Vec::new()));
    let mut app = with_prefs(&saved, Some(&stored));
    assert!(app.wants_monitors());
    // The second monitor unplugged: only the first is left.
    app.set_monitors(vec![Rect::from_min_size(Pos2::ZERO, egui::vec2(1920.0, 1080.0))]);
    assert!(!app.wants_monitors());
    let (mut h, _) = harness(app, true);
    steps(&mut h);
    // The harness's main window isn't placed: the system places the table's, as large as it was.
    assert_eq!(WINDOW.with_borrow(|w| (w.position, w.size)), (None, Some(egui::vec2(700.0, 400.0))));
    assert!(in_window("Alpha parcel"));
    // Its place was decided: the monitors aren't asked again while it is out.
    assert!(!h.state().wants_monitors());
}

#[test]
fn unreadable_saved_windows_are_said_and_never_saved_over() {
    let saved = Arc::new(Mutex::new(Vec::new()));
    let (mut h, _) = harness(with_prefs(&saved, Some("{not json")), true);
    assert!(h.state().session.notices_since(0).iter().any(|n| n.text.contains("windows of their own")));
    run(&mut h, "ui.table.window", json!({"detached": true}));
    assert!(saved.lock().unwrap().iter().all(|(k, _)| k != crate::detach::PREF));
}

#[test]
fn the_table_window_has_its_own_id() {
    assert_ne!(crate::detach::viewport::<super::Window>(), ViewportId::ROOT);
    assert_ne!(crate::detach::viewport::<super::Window>(), crate::detach::viewport::<crate::scriptwindow::Script>());
    assert_eq!(super::Window::KEY, "table");
}
