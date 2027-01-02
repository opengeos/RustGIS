//! A whole traverse is one feature and one Undo. The engine constructs the preview too.
use crate::{RightPane, RustGisApp, editpanes::DISTANCE_UNITS};
use rustgis_engine::{
    Session,
    data::{Coord, Geometry, GeometryType},
    map::{Layer, Projection, projection::Flat},
};
use serde_json::{Value, json};

#[derive(Default)]
pub(crate) struct Form {
    owner: Option<crate::dialogs::MapOwner>,
    layer: Option<(u32, u64, u64)>,
    x: String,
    y: String,
    units: Option<String>,
    /// The start in longitude/latitude, once picked or carried over a projection change.
    snapped: Option<Coord>,
    /// The projection X and Y are in.
    projection: Option<Projection>,
    /// What a projection change did to the start.
    moved: Option<String>,
    legs: Vec<(String, String)>,
    relative: bool,
    error: Option<String>,
    focus_leg: bool,
    /// Finish's answer, once the edit lands: with surface elevation it waits for a background read.
    finishing: Option<crate::Slot<crate::Landed>>,
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

struct Course {
    args: Value,
    count: usize,
    complete: bool,
}

impl Form {
    fn target<'a>(&self, session: &'a Session) -> Option<&'a Layer> {
        let (id, instance, revision) = self.layer?;
        if !self.owner.as_ref()?.in_view(session) {
            return None;
        }
        session
            .map()
            .layer(id)
            .filter(|layer| layer.instance_id() == instance && layer.replacement_revision() == revision && eligible(layer))
    }

    fn parameters(&self, app: &RustGisApp) -> Option<Course> {
        let map = app.session.map();
        let layer = self.target(&app.session)?;
        let start = self.snapped.or_else(|| map.to_lonlat(Coord::new(number(&self.x)?, number(&self.y)?)))?;
        if !start.is_finite() || start.y.abs() > 85. || app.ui.traverse_picking || self.legs.is_empty() || !map.editing.settings.enabled {
            return None;
        }
        let units = self.units.as_deref().unwrap_or(&app.forms.distance_units);
        let unit = rustgis_engine::geom::distance_unit_metres(&units.to_ascii_lowercase())?;
        let mut bearing = 0.;
        let mut legs = Vec::new();
        for (i, (angle, length)) in self.legs.iter().enumerate() {
            let (Some(a), Some(distance)) = (number(angle), number(length)) else { break };
            if distance <= 0. || distance * unit >= 2e7 {
                break;
            }
            bearing = if self.relative && i > 0 {
                if a.abs() > 180. {
                    break;
                }
                (bearing + a).rem_euclid(360.)
            } else {
                if !(0.0..=360.0).contains(&a) {
                    break;
                }
                a
            };
            legs.push(json!({"bearing":bearing,"distance":distance}));
        }
        let count = legs.len();
        if count == 0 {
            return None;
        }
        Some(Course {
            complete: count == self.legs.len() && (layer.geometry_type() != GeometryType::Polygon || count >= 2),
            count,
            args: json!({"layer":layer.id,"start":[start.x,start.y],"units":units,"legs":legs}),
        })
    }
}

fn target_key(layer: &Layer) -> (u32, u64, u64) {
    (layer.id, layer.instance_id(), layer.replacement_revision())
}

fn eligible(layer: &Layer) -> bool {
    !layer.is_raster() && !layer.graphics && matches!(layer.geometry_type(), GeometryType::Polyline | GeometryType::Polygon)
}

/// Every frame and after each command: takes a finished edit's answer, drops a course whose layer or
/// map is gone, and keeps the start in place when the map's projection changes.
pub(crate) fn sync(app: &mut RustGisApp) {
    let f = &mut app.forms.traverse;
    let landed = f.finishing.as_ref().and_then(|done| done.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
    if let Some(landed) = landed {
        f.finishing = None;
        match landed {
            crate::Landed::Ran(Ok(_)) => *f = Form::default(),
            crate::Landed::Ran(Err(e)) | crate::Landed::NotRun(e) => f.error = Some(e),
        }
    }
    let gone =
        f.owner.as_ref().is_some_and(|owner| !owner.in_view(&app.session)) || (f.layer.is_some() && f.target(&app.session).is_none());
    // A Finish under way keeps its course until its answer lands, above.
    if gone && f.finishing.is_none() {
        let entered = !f.x.is_empty() || !f.y.is_empty() || f.legs.iter().any(|(angle, length)| !angle.is_empty() || !length.is_empty());
        *f = Form::default();
        app.map.clear_traverse_click();
        if entered {
            app.session.notify(tl!("The traverse was cleared: its map is no longer in view, or its layer was removed or replaced."), false);
        }
    }
    if gone {
        app.ui.traverse_picking = false;
    }
    let map = app.session.map();
    let f = &mut app.forms.traverse;
    if f.projection.as_ref() != Some(&map.projection) {
        let old = f.projection.replace(map.projection.clone());
        if let Some(old) = old.filter(|_| !(f.x.is_empty() && f.y.is_empty())) {
            let typed = || Flat::of(&old).inverse(Coord::new(number(&f.x)?, number(&f.y)?));
            let start = f.snapped.or_else(typed).filter(|c| c.is_finite());
            f.snapped = start;
            if let Some(p) = start.and_then(|c| map.to_map(c)) {
                f.x = p.x.to_string();
                f.y = p.y.to_string();
                f.moved = Some(tl!("The map's projection changed. The start is at the same place, in the new map coordinates.").into());
            } else {
                f.snapped = None;
                f.x.clear();
                f.y.clear();
                f.moved = Some(tl!("The map's projection changed and the start could not be converted. Enter it again.").into());
            }
        }
    }
}

pub(crate) fn pick(app: &mut RustGisApp, c: Coord) {
    let f = &mut app.forms.traverse;
    if let Some(p) = app.session.map().to_map(c) {
        f.x = p.x.to_string();
        f.y = p.y.to_string();
        f.snapped = Some(c);
        f.projection = Some(app.session.map().projection.clone());
        f.moved = None;
        app.ui.traverse_picking = false;
    }
}

fn field(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    let label = ui.label(hint);
    let response = ui.add(egui::TextEdit::singleline(text).desired_width(74.));
    let _ = response.clone().labelled_by(label.id);
    response
}

/// A leg's box or button, named with the leg's number for a screen reader: every leg has the same
/// captions.
fn name_leg(ui: &egui::Ui, response: &egui::Response, leg: usize, caption: &str) {
    let name = crate::i18n::fmt("Leg {n}: {caption}", &[("n", &leg.to_string()), ("caption", caption)]);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.clear_labelled_by();
        node.set_label(name);
    });
}

fn preview(app: &RustGisApp, p: &Value) -> Result<Vec<Coord>, String> {
    let (id, g) = rustgis_engine::cmd::design::traverse_preview(&app.session, p)?;
    let layer = app.session.map().layer(id).ok_or_else(|| tl!("Choose a layer").to_string())?;
    let ll = layer.dataset.geometry_to_lonlat(&g)?;
    match ll.as_ref() {
        Geometry::Line(lines) => lines.first(),
        Geometry::Polygon(polys) => polys.first().and_then(|rings| rings.first()),
        _ => None,
    }
    .cloned()
    .ok_or_else(|| tl!("No preview").to_string())
}

pub(crate) fn paint(app: &RustGisApp, p: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    if app.ui.right != Some(RightPane::Traverse) {
        return;
    }
    let Some(course) = app.forms.traverse.parameters(app) else { return };
    if let Ok(path) = preview(app, &course.args) {
        let mut prev = None;
        for c in path {
            let point = crate::mapview::lonlat_to_screen(app, rect, c);
            if let (Some(a), Some(b)) = (prev, point) {
                p.line_segment([a, b], egui::Stroke::new(2., color));
            }
            if let Some(b) = point {
                p.circle_filled(b, 3., color);
            }
            prev = point;
        }
    }
}

pub(crate) fn panel(app: &mut RustGisApp, ui: &mut egui::Ui) {
    sync(app);
    let waiting = app.forms.traverse.finishing.is_some();
    if waiting {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.label(tl!("Saving traverse… The course is kept until the edit finishes."));
        });
    }
    ui.add_enabled_ui(!waiting, |ui| body(app, ui));
}

fn body(app: &mut RustGisApp, ui: &mut egui::Ui) {
    let map = app.session.map();
    let f = &mut app.forms.traverse;
    f.owner.get_or_insert_with(|| crate::dialogs::MapOwner::of(&app.session));
    let layers = || map.layers.iter().filter(|l| eligible(l));
    let old = f.layer;
    if f.layer.is_none() {
        f.layer = layers().find(|l| Some(l.id) == app.session.active_layer).or_else(|| layers().next()).map(target_key);
    }
    let target = ui.label(tl!("Line or polygon layer"));
    egui::ComboBox::from_id_salt("traverse_layer")
        .selected_text(f.target(&app.session).map_or("", |l| &l.name))
        .show_ui(ui, |ui| {
            for l in layers() {
                ui.selectable_value(&mut f.layer, Some(target_key(l)), &l.name);
            }
        })
        .response
        .labelled_by(target.id);
    if old != f.layer {
        app.ui.traverse_picking = false;
        f.error = None;
        if old.is_some() {
            f.snapped = None;
            f.x.clear();
            f.y.clear();
            f.moved = None;
        }
    }
    if !map.editing.settings.enabled {
        ui.label(tl!("Turn on editing to finish."));
    }
    ui.separator();
    ui.strong(tl!("Start in map coordinates"));
    ui.horizontal_wrapped(|ui| {
        let x = field(ui, &mut f.x, "X");
        let y = field(ui, &mut f.y, "Y");
        if x.changed() || y.changed() {
            f.snapped = None;
            f.moved = None;
            app.ui.traverse_picking = false;
        }
    });
    if let Some(moved) = &f.moved {
        ui.label(moved);
    }
    ui.add_enabled_ui(f.layer.is_some(), |ui| ui.toggle_value(&mut app.ui.traverse_picking, tl!("Pick on map")));
    if app.ui.traverse_picking {
        ui.label(if map.editing.snapping.enabled {
            tl!("Click a start point. Map snapping applies.")
        } else {
            tl!("Click a start point.")
        });
    }
    ui.separator();
    ui.strong(tl!("Legs"));
    let unit_label = ui.label(tl!("Distance units"));
    let units = f.units.get_or_insert_with(|| app.forms.distance_units.clone());
    egui::ComboBox::from_id_salt("traverse_units")
        .selected_text(tl!(units.as_str()))
        .show_ui(ui, |ui| {
            for unit in DISTANCE_UNITS {
                ui.selectable_value(units, unit.to_string(), tl!(unit));
            }
        })
        .response
        .labelled_by(unit_label.id);
    ui.checkbox(&mut f.relative, tl!("Deflections after first leg"));
    let on_grid = f.target(&app.session).is_none_or(|l| rustgis_engine::analysis::works_in(l.dataset.coord_crs()));
    ui.label(if on_grid {
        tl!("Bearing clockwise from grid north (0–360°).")
    } else {
        tl!("Bearing clockwise from north (0–360°). Lengths are up to 0.7% off: the layer isn't projected.")
    });
    if f.relative {
        ui.label(tl!("Then turn right (+) or left (−) up to 180° from the previous leg."));
    }
    if map.editing.settings.ground_to_grid.is_some() {
        ui.label(tl!("Ground to grid is on."));
    }
    if f.legs.is_empty() {
        f.legs.push(Default::default());
    }
    let mut remove = None;
    let last = f.legs.len() - 1;
    let mut append = false;
    for (i, (angle, distance)) in f.legs.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label((i + 1).to_string());
                let caption = if f.relative && i > 0 { tl!("Turn") } else { tl!("Bearing") };
                let bearing = field(ui, angle, caption);
                name_leg(ui, &bearing, i + 1, caption);
                if i == last && f.focus_leg {
                    bearing.request_focus();
                    f.focus_leg = false;
                }
                let length = field(ui, distance, tl!("Distance"));
                name_leg(ui, &length, i + 1, tl!("Distance"));
                if length.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && i == last {
                    append = true;
                }
                let button = ui.small_button(tl!("Remove leg"));
                name_leg(ui, &button, i + 1, tl!("Remove leg"));
                if button.clicked() {
                    remove = Some(i);
                }
            })
        });
    }
    if let Some(i) = remove {
        f.legs.remove(i);
    }
    if ui.add_enabled(f.legs.len() < 10000, egui::Button::new(tl!("Add leg"))).clicked() || (append && f.legs.len() < 10000) {
        f.focus_leg = true;
        f.legs.push(Default::default());
    }
    ui.separator();
    let mut submit = None;
    let mut bad_leg = None;
    if let Some(course) = app.forms.traverse.parameters(app) {
        match preview(app, &course.args) {
            Ok(path) => {
                // Polygon closure adds a vertex after the last entered leg.
                if let Some(c) = path.get(course.count).and_then(|c| app.session.map().to_map(*c)) {
                    ui.label(tl!("Preview end (map X, Y)"));
                    ui.monospace(format!("{:.4}, {:.4}", c.x, c.y));
                }
                if course.complete {
                    submit = Some(course.args);
                } else if course.count < app.forms.traverse.legs.len() {
                    bad_leg = Some(course.count + 1);
                }
            }
            Err(e) => {
                ui.label(e);
            }
        }
    }
    if let Some(n) = bad_leg {
        ui.label(crate::i18n::fmt(
            "Leg {n} needs a valid angle and a positive distance. The preview stops before it.",
            &[("n", &n.to_string())],
        ));
    } else if submit.is_none() {
        ui.label(tl!("Choose a layer and enter a valid start and positive leg distances. Polygons need two legs."));
    }
    if let Some(e) = &app.forms.traverse.error {
        ui.label(e);
    }
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(submit.is_some(), egui::Button::new(tl!("Finish"))).clicked()
            && let Some(p) = submit
        {
            let done = crate::Slot::default();
            app.forms.traverse.error = None;
            app.forms.traverse.finishing = Some(done.clone());
            // `done` holds a refusal too.
            let _ = app.run_surface_edit_by_user("edit.traverse", p, done);
            sync(app);
        }
        if ui.button(tl!("Cancel")).clicked() {
            app.forms.traverse = Form::default();
            app.ui.close_right(RightPane::Traverse);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_engine::{
        Project,
        data::{Dataset, raster::Crs},
    };

    fn setup(kind: GeometryType, projected: bool) -> RustGisApp {
        let mut s = Session::new(Project::default());
        let mut ds = Dataset::new("Course", kind, vec![]);
        if projected {
            ds.hold_in(Crs::Epsg(32632)).unwrap();
        }
        let id = s.map_mut().add_dataset(ds);
        s.active_layer = Some(id);
        s.run("edit.enable", &json!({"on":true})).unwrap();
        let mut app = RustGisApp::new(s);
        app.forms.distance_units = "Meters".into();
        app.forms.traverse = Form {
            owner: Some(crate::dialogs::MapOwner::of(&app.session)),
            layer: Some(target_key(app.session.map().layer(id).unwrap())),
            legs: ["0", "90", "90", "90"].into_iter().map(|a| (a.into(), "1000".into())).collect(),
            relative: true,
            ..Default::default()
        };
        pick(&mut app, Coord::new(11.5, 48.7));
        app
    }

    #[test]
    fn traverse_preview_matches_one_undoable_command() {
        for kind in [GeometryType::Polyline, GeometryType::Polygon] {
            for projected in [false, true] {
                let mut app = setup(kind, projected);
                let p = app.forms.traverse.parameters(&app).unwrap().args;
                assert_eq!(p["legs"][3]["bearing"], 270.);
                let path = preview(&app, &p).unwrap();
                assert_eq!(path.len(), if kind == GeometryType::Polygon { 6 } else { 5 });
                let id = app.session.active_layer.unwrap();
                assert!(app.session.map().layer(id).unwrap().dataset.features.is_empty());
                let (_, expected) = rustgis_engine::cmd::design::traverse_preview(&app.session, &p).unwrap();
                app.run("edit.traverse", p).unwrap();
                let ds = &app.session.map().layer(id).unwrap().dataset;
                assert_eq!(ds.features.len(), 1);
                assert_eq!(ds.features[0].geometry.as_ref(), Some(&expected));
                let actual = ds.geometry_to_lonlat(ds.features[0].geometry.as_ref().unwrap()).unwrap();
                let drawn = if kind == GeometryType::Polygon {
                    assert_eq!(path.first(), path.last());
                    Geometry::Polygon(vec![vec![path]])
                } else {
                    Geometry::Line(vec![path])
                };
                assert_eq!(actual.as_ref(), &drawn);
                if projected && let Geometry::Line(lines) = &expected {
                    let vertices = &lines[0];
                    assert_eq!(vertices[1].x, vertices[0].x);
                    assert!((vertices[1].y - vertices[0].y - 1000.).abs() < 1e-8);
                    assert!((vertices[2].x - vertices[1].x - 1000.).abs() < 1e-8);
                }
                app.run("edit.undo", json!({})).unwrap();
                assert!(app.session.map().layer(id).unwrap().dataset.features.is_empty());
            }
        }
    }

    #[test]
    fn preview_stops_at_first_bad_row_and_recovers() {
        for kind in [GeometryType::Polyline, GeometryType::Polygon] {
            for projected in [false, true] {
                let mut app = setup(kind, projected);
                app.forms.traverse.snapped = None;
                for text in ["", "-1", "NaN", "20000000"] {
                    app.forms.traverse.legs[1].1 = text.into();
                    let course = app.forms.traverse.parameters(&app).unwrap();
                    assert!(!course.complete);
                    assert_eq!(course.count, 1);
                    let path = preview(&app, &course.args).unwrap();
                    assert_eq!(path.len(), 2);
                    assert_ne!(path[course.count], path[0]);
                }
                app.forms.traverse.legs.truncate(1);
                assert_eq!(app.forms.traverse.parameters(&app).unwrap().complete, kind == GeometryType::Polyline);
                app.forms.traverse.legs.push(("90".into(), "1000".into()));
                let course = app.forms.traverse.parameters(&app).unwrap();
                assert!(course.complete);
                let path = preview(&app, &course.args).unwrap();
                assert_ne!(path[course.count], path[0]);
                app.run("edit.traverse", course.args).unwrap();
                app.run("edit.undo", json!({})).unwrap();
                assert!(app.session.map().layer_by_name("Course").unwrap().dataset.features.is_empty());
            }
        }
    }

    #[test]
    fn traverse_units_are_local_and_grid_correction_uses_metres() {
        let mut app = setup(GeometryType::Polyline, true);
        app.forms.traverse.units = Some("Feet".into());
        app.run("edit.groundToGrid", json!({"scale":1.5,"rotation":90})).unwrap();
        let args = app.forms.traverse.parameters(&app).unwrap().args;
        let (_, Geometry::Line(lines)) = rustgis_engine::cmd::design::traverse_preview(&app.session, &args).unwrap() else {
            panic!("expected a line");
        };
        let v = &lines[0];
        assert!((v[1].x - v[0].x - 457.2).abs() < 1e-8);
        assert!((v[1].y - v[0].y).abs() < 1e-8);
        assert_eq!(app.forms.distance_units, "Meters");
    }

    fn polygon_selection_harness() -> egui_kittest::Harness<'static, RustGisApp> {
        let mut app = setup(GeometryType::Polyline, false);
        app.run("tool.set", json!({"tool":"selectPolygon"})).unwrap();
        app.ui.open_right(RightPane::Traverse);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280., 900.)).build_ui_state(
            |ui, app: &mut RustGisApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(6);
        h
    }

    #[test]
    fn edit_and_view_windows_open_the_same_pane() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        // A 1366 px laptop, then the sizes of the layout tests (the last is the app's smallest).
        for size in [egui::vec2(1366., 900.), egui::vec2(1280., 720.), egui::vec2(900., 560.)] {
            for tab in ["Edit", "View"] {
                let mut h = polygon_selection_harness();
                h.set_size(size);
                h.state_mut().ui.close_right(RightPane::Traverse);
                h.state_mut().run("ui.tab", json!({"tab":tab})).unwrap();
                h.run_steps(6);
                // The open pane's own tab has the same name, below the ribbon.
                fn on_ribbon<'a>(h: &'a egui_kittest::Harness<'static, RustGisApp>) -> egui_kittest::Node<'a> {
                    let buttons = h.query_all_by_role_and_label(Role::Button, "Traverse");
                    buttons.min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y)).expect("a Traverse button")
                }
                for open in [true, false] {
                    on_ribbon(&h).scroll_to_me();
                    h.run_steps(20);
                    let button = on_ribbon(&h);
                    let at = button.rect();
                    assert!(at.min.x >= 0. && at.max.x <= size.x && at.max.y < 200., "{tab} at {size}: on the ribbon, {at}");
                    button.click();
                    h.run_steps(6);
                    assert_eq!(h.state().ui.right == Some(RightPane::Traverse), open, "{tab} at {size}");
                    assert_eq!(h.query_by_label("Pick on map").is_some(), open, "{tab} at {size}");
                }
                assert_eq!(h.state().forms.traverse.legs.len(), 4, "the same course either way");
            }
        }
    }

    #[test]
    fn loading_a_pane_set_releases_the_traverse_pick() {
        use egui_kittest::kittest::Queryable;
        use rustgis_engine::Tool;

        for escape in [false, true] {
            let mut h = polygon_selection_harness();
            let start = h.state().forms.traverse.snapped;
            for pane in h.state().ui.right_open.clone() {
                h.state_mut().ui.close_right(pane);
            }
            assert!(h.state().ui.right.is_none());
            h.state_mut().run("ui.paneSet", json!({"save":"Mapping"})).unwrap();
            h.state_mut().ui.open_right(RightPane::Traverse);
            h.run_steps(6);
            h.get_by_label("Pick on map").click();
            h.run_steps(2);
            assert!(h.state().ui.traverse_picking);
            h.state_mut().run("ui.paneSet", json!({"load":"Mapping"})).unwrap();
            assert!(h.state().ui.right.is_none());
            assert!(!h.state().ui.traverse_picking);
            if escape {
                h.run_steps(6);
                h.key_press(egui::Key::Escape);
                h.run_steps(2);
                assert_eq!(h.state().session.tool, Tool::Explore);
            } else {
                h.state_mut().ui.open_right(RightPane::Traverse);
                h.run_steps(6);
                let at = h.state().map.view_rect.unwrap().0.center();
                crate::click_in_one_frame(&mut h, at, 1.);
                assert_eq!(h.state().map.sketch_len(), 1);
                assert_eq!(h.state().forms.traverse.snapped, start);
            }
        }
    }

    #[test]
    fn switching_maps_discards_traverse_with_reused_layer_id() {
        use egui_kittest::kittest::Queryable;

        for armed in [false, true] {
            let mut h = polygon_selection_harness();
            let first = h.state().session.map().name.clone();
            let id = h.state().session.active_layer.unwrap();
            h.state_mut().run("map.duplicate", json!({"name": "Second"})).unwrap();
            let second = h.state().session.map().name.clone();
            assert_ne!(first, second);
            assert!(h.state().session.map().layer(id).is_some());
            h.state_mut().run("map.activate", json!({"name": first})).unwrap();
            let app = h.state_mut();
            app.forms.traverse.owner = Some(crate::dialogs::MapOwner::of(&app.session));
            app.forms.traverse.layer = Some(target_key(app.session.map().layer(id).unwrap()));
            app.forms.traverse.legs.push(("90".into(), "1000".into()));
            pick(app, Coord::new(11.5, 48.7));
            assert!(app.forms.traverse.parameters(app).unwrap().complete);
            h.run_steps(2);
            if armed {
                h.get_by_label("Pick on map").click();
                h.run_steps(2);
                assert!(h.state().ui.traverse_picking);
            }

            h.state_mut().run("map.activate", json!({"name": second})).unwrap();
            assert!(!h.state().ui.traverse_picking);
            assert!(h.state().forms.traverse.parameters(h.state()).is_none());
            h.run_steps(2);
            let at = h.state().map.view_rect.unwrap().0.center();
            crate::click_in_one_frame(&mut h, at, 1.);
            let form = &h.state().forms.traverse;
            assert!(form.snapped.is_none());
            assert!(form.x.is_empty() && form.y.is_empty());
            assert_eq!(form.legs, vec![(String::new(), String::new())]);
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Finish").click();
            h.run_steps(2);
            assert!(h.state().session.map().layer(id).unwrap().dataset.features.is_empty());
        }
    }

    #[test]
    fn replacing_source_discards_course_but_geometry_edit_keeps_it() {
        for armed in [false, true] {
            let mut app = setup(GeometryType::Polyline, false);
            let id = app.session.active_layer.unwrap();
            let instance = app.session.map().layer(id).unwrap().instance_id();
            app.ui.traverse_picking = armed;
            app.session.map_mut().layer_mut(id).unwrap().touch_geometry();
            sync(&mut app);
            assert!(app.forms.traverse.snapped.is_some());
            assert_eq!(app.ui.traverse_picking, armed);
            assert_eq!(app.forms.traverse.parameters(&app).is_some(), !armed);

            let layer = app.session.map_mut().layer_mut(id).unwrap();
            layer.replace_source(Default::default());
            assert_eq!(layer.instance_id(), instance);
            assert!(eligible(layer));
            assert!(app.forms.traverse.target(&app.session).is_none());
            sync(&mut app);
            assert!(!app.ui.traverse_picking);
            let f = &app.forms.traverse;
            assert!(f.snapped.is_none() && f.x.is_empty() && f.y.is_empty() && f.legs.is_empty());
            assert!(f.parameters(&app).is_none());
        }
    }

    #[test]
    fn two_tool_clicks_after_pick_finish_even_away_from_pick() {
        use rustgis_engine::Tool;
        for tool in [Tool::SelectPolygon, Tool::Measure] {
            for displacement in [0., 60.] {
                let mut h = polygon_selection_harness();
                h.state_mut().session.tool = tool;
                h.run_steps(2);
                let b = h.state().map.view_rect.unwrap().0.center();
                crate::click_in_one_frame(&mut h, b - egui::vec2(50., 40.), 1.);
                crate::click_in_one_frame(&mut h, b - egui::vec2(50., 0.), 1.);
                assert_eq!(h.state().map.sketch_len(), 2);
                h.state_mut().ui.traverse_picking = true;
                crate::click_in_one_frame(&mut h, b + egui::vec2(displacement, 0.), 1.);
                assert!(!h.state().ui.traverse_picking);
                assert_eq!(h.state().map.sketch_len(), 2);
                crate::click_in_one_frame(&mut h, b, 0.05);
                assert_eq!(h.state().map.sketch_len(), 3);
                assert!(h.state().map.sketching());
                crate::click_in_one_frame(&mut h, b, 0.05);
                assert!(h.ctx.input(|i| i.pointer.button_triple_clicked(egui::PointerButton::Primary)));
                assert!(!h.state().map.sketching());
                assert_eq!(h.state().map.sketch_len(), if tool == Tool::Measure { 3 } else { 0 });
            }
        }
    }

    #[test]
    fn traverse_pick_borrows_one_polygon_click_and_disarms() {
        use egui_kittest::kittest::Queryable;
        let mut h = polygon_selection_harness();
        let at = h.state().map.view_rect.unwrap().0.center();
        for enabled in [false, true] {
            h.state_mut().run("edit.snapping", json!({"on":enabled})).unwrap();
            h.state_mut().forms.traverse.snapped = None;
            h.get_by_label("Pick on map").click();
            h.run_steps(2);
            assert!(h.state().ui.traverse_picking);
            crate::click_in_one_frame(&mut h, at, 1.);
            assert!(!h.state().ui.traverse_picking);
            assert!(h.state().forms.traverse.snapped.is_some());
            assert_eq!(h.state().map.sketch_len(), 0);
        }
        crate::click_in_one_frame(&mut h, at, 0.05);
        assert!(h.ctx.input(|input| input.pointer.button_double_clicked(egui::PointerButton::Primary)));
        assert_eq!(h.state().map.sketch_len(), 1);
        h.get_by_label("Pick on map").click();
        h.run_steps(2);
        crate::click_in_one_frame(&mut h, at + egui::vec2(25., 0.), 1.);
        assert_eq!(h.state().map.sketch_len(), 1);
        let start = h.state().forms.traverse.snapped;
        h.get_by_label("Pick on map").click();
        h.run_steps(2);
        assert!(h.state().ui.traverse_picking);
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(!h.state().ui.traverse_picking);
        assert_eq!(h.state().map.sketch_len(), 1);
        h.state_mut().ui.traverse_picking = true;
        h.state_mut().run("tool.set", json!({"tool":"explore"})).unwrap();
        assert!(!h.state().ui.traverse_picking);
        h.state_mut().ui.traverse_picking = true;
        h.state_mut().ui.close_right(RightPane::Traverse);
        h.state_mut().ui.open_right(RightPane::Traverse);
        assert!(!h.state().ui.traverse_picking);
        crate::click_in_one_frame(&mut h, at, 1.);
        assert_eq!(h.state().forms.traverse.snapped, start);
        assert_eq!(h.state().forms.traverse.legs.len(), 4);
    }

    /// Presses at `from`, drags 120 px to the right and lets go.
    fn drag_map(h: &mut egui_kittest::Harness<'static, RustGisApp>, from: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.input_mut().events.extend([egui::Event::PointerMoved(from), button(from, true)]);
        h.step();
        for i in 1..=8 {
            h.input_mut().events.push(egui::Event::PointerMoved(from + egui::vec2(15. * i as f32, 0.)));
            h.step();
        }
        h.input_mut().events.push(button(from + egui::vec2(120., 0.), false));
        h.run_steps(3);
    }

    #[test]
    fn dragging_pans_while_picking_and_a_click_still_picks() {
        use rustgis_engine::Tool;
        for tool in [Tool::Explore, Tool::Select, Tool::SelectPolygon, Tool::Measure] {
            let mut h = polygon_selection_harness();
            h.state_mut().session.tool = tool;
            h.state_mut().forms.traverse.snapped = None;
            h.state_mut().ui.traverse_picking = true;
            h.run_steps(2);
            let at = h.state().map.view_rect.unwrap().0.center() + egui::vec2(-80., 90.);
            let before = h.state().session.map().camera;
            drag_map(&mut h, at);
            let camera = h.state().session.map().camera;
            assert!((before.center.x - camera.center.x - 120. * before.res).abs() < 2. * before.res, "{tool:?} pans by the drag");
            assert_eq!(camera.res, before.res, "{tool:?}");
            assert!(h.state().ui.traverse_picking, "{tool:?} still picks");
            assert!(h.state().forms.traverse.snapped.is_none());
            assert_eq!(h.state().map.sketch_len(), 0, "{tool:?}");
            crate::click_in_one_frame(&mut h, at, 1.);
            assert!(h.state().forms.traverse.snapped.is_some(), "{tool:?}");
            assert!(!h.state().ui.traverse_picking);
            assert_eq!(h.state().session.map().camera.center, camera.center);
        }
    }

    #[test]
    fn a_projection_change_keeps_the_start_in_place_and_says_so() {
        let place = |app: &RustGisApp| {
            let start = app.forms.traverse.parameters(app).unwrap().args["start"].clone();
            Coord::new(start[0].as_f64().unwrap(), start[1].as_f64().unwrap())
        };
        let near = |a: Coord, b: Coord| (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9;
        for typed in [true, false] {
            let mut app = setup(GeometryType::Polyline, false);
            app.run("map.projection", json!({"type":"epsg:32632"})).unwrap();
            pick(&mut app, Coord::new(11.5, 48.7));
            assert!(app.forms.traverse.moved.is_none());
            if typed {
                let f = &mut app.forms.traverse;
                (f.x, f.y, f.snapped) = ("684000".into(), "5397000".into(), None);
            }
            let start = place(&app);
            for to in ["mercator", "epsg:32633", "globe", "epsg:32632"] {
                app.run("map.projection", json!({"type":to})).unwrap();
                assert!(near(place(&app), start), "typed={typed} {to}");
                assert!(app.forms.traverse.moved.is_some());
                // The numbers shown are the new system's: editing one of them starts from the same place.
                app.forms.traverse.snapped = None;
                assert!(near(place(&app), start), "typed={typed} {to} as shown");
            }
            // Half a start names no place in either system.
            let f = &mut app.forms.traverse;
            (f.x, f.y, f.snapped) = ("684000".into(), String::new(), None);
            app.run("map.projection", json!({"type":"mercator"})).unwrap();
            let f = &app.forms.traverse;
            assert!(f.x.is_empty() && f.y.is_empty() && f.moved.is_some());
            assert_eq!(f.legs.len(), 4);
        }
    }

    #[test]
    fn switching_tools_or_escape_after_a_pick_starts_a_new_click() {
        for escape in [false, true] {
            for to in ["measure", "selectPolygon", "explore"] {
                for displacement in [0., 60.] {
                    let mut h = polygon_selection_harness();
                    let from = if to == "measure" { "selectPolygon" } else { "measure" };
                    h.state_mut().run("tool.set", json!({"tool":from})).unwrap();
                    h.state_mut().ui.traverse_picking = true;
                    h.run_steps(2);
                    let b = h.state().map.view_rect.unwrap().0.center();
                    crate::click_in_one_frame(&mut h, b + egui::vec2(displacement, 0.), 1.);
                    assert!(!h.state().ui.traverse_picking);
                    if escape {
                        h.key_press(egui::Key::Escape);
                        h.step();
                    }
                    h.state_mut().run("tool.set", json!({"tool":to})).unwrap();
                    let res = h.state().session.map().camera.res;
                    let case = format!("escape={escape} to={to} displacement={displacement}");
                    crate::click_in_one_frame(&mut h, b, 0.05);
                    let sketched = usize::from(to != "explore");
                    assert_eq!((h.state().map.sketch_len(), h.state().map.sketching()), (sketched, sketched == 1), "{case}: first click");
                    assert_eq!(h.state().session.map().camera.res, res, "{case}: first click doesn't zoom");
                }
            }
        }
    }

    /// New features take heights from a raster read in place, so Finish starts a background read.
    #[test]
    fn finish_keeps_the_course_until_the_surface_read_lands() {
        use egui_kittest::kittest::Queryable;
        use rustgis_engine::data::raster::{ColorHint, FileRevision, GeoTransform, Raster, cogwrite};
        for end in ["land", "cancel", "fail"] {
            let file = tempfile::Builder::new().suffix(".tif").tempfile().unwrap();
            let grid = GeoTransform { origin_x: 11., origin_y: 49., pixel_width: 1., pixel_height: -1. };
            let mut dem = Raster::new("DEM", 2, 1, vec![vec![7., 9.]], grid, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
            std::fs::write(file.path(), cogwrite::write(&dem, 0).unwrap()).unwrap();
            dem.overview = Some((2, 1));
            dem.set_embedded_source_revision(FileRevision::of(file.path()).unwrap());
            let mut h = polygon_selection_harness();
            let app = h.state_mut();
            let id = app.session.active_layer;
            let mut raster = rustgis_engine::map::raster::RasterLayer::from_path(dem, file.path().display().to_string());
            raster.in_place = true;
            app.session.map_mut().add_raster("DEM", raster);
            app.session.active_layer = id;
            app.run("edit.elevation", json!({"mode":"surface","surface":"DEM"})).unwrap();
            app.reads_off_frame = true;
            h.run_steps(2);
            if end == "fail" {
                std::fs::write(file.path(), b"not a raster any more").unwrap();
            }
            let rows = |h: &egui_kittest::Harness<'static, RustGisApp>| {
                h.state().session.map().layer_by_name("Course").unwrap().dataset.features.len()
            };
            let form = |h: &egui_kittest::Harness<'static, RustGisApp>| {
                let f = &h.state().forms.traverse;
                (f.x.clone(), f.y.clone(), f.snapped, f.legs.clone(), f.relative)
            };
            let (entered, steps) = (form(&h), h.state().session.undo_labels().count());
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Finish").scroll_to_me();
            h.run_steps(20);
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Finish").click();
            h.step();
            assert!(crate::readjob::under_way(h.state()).is_some(), "{end}: the read is in the background");
            assert_eq!((rows(&h), form(&h)), (0, entered.clone()), "{end}: kept while it reads");
            if end == "cancel" {
                h.state().reads.cancel_for_tests();
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while h.state().forms.traverse.finishing.is_some() {
                assert!(std::time::Instant::now() < deadline, "{end}: the edit never ended");
                h.step();
                std::thread::yield_now();
            }
            h.run_steps(2);
            if end == "land" {
                assert_eq!(rows(&h), 1);
                assert_eq!(h.state().session.undo_labels().count(), steps + 1);
                assert!(form(&h).2.is_none() && form(&h).0.is_empty());
                h.state_mut().run("edit.undo", json!({})).unwrap();
            } else {
                assert_eq!(form(&h), entered, "{end}: kept for another try");
                assert!(h.state().forms.traverse.error.is_some(), "{end} is said");
                assert_eq!(h.state().session.undo_labels().count(), steps);
            }
            assert_eq!(rows(&h), 0, "{end}");
        }
    }

    #[test]
    fn traverse_pane_finish_and_cancel() {
        use egui_kittest::kittest::Queryable;
        let mut app = setup(GeometryType::Polyline, false);
        app.run("ui.pane.traverse", json!({})).unwrap();
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280., 900.)).build_ui_state(
            |ui, app: &mut RustGisApp| {
                app.logic(&ui.ctx().clone());
                app.ui(ui);
            },
            app,
        );
        for _ in 0..3 {
            h.step();
        }
        // Where the pane is taller than the window, Finish is scrolled to.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Finish").scroll_to_me();
        h.run_steps(20);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Finish").click();
        h.step();
        h.step();
        assert_eq!(h.state().session.map().layer_by_name("Course").unwrap().dataset.features.len(), 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
        h.step();
        h.state_mut().forms.traverse.units = Some("Feet".into());
        h.state_mut().ui.traverse_picking = true;
        h.step();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").scroll_to_me();
        h.run_steps(20);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel").click();
        h.step();
        h.step();
        assert!(h.state().session.map().layer_by_name("Course").unwrap().dataset.features.is_empty());
        assert_ne!(h.state().ui.right, Some(RightPane::Traverse));
        assert!(!h.state().ui.traverse_picking);
        assert_eq!(h.state().forms.distance_units, "Meters");
        assert!(h.state().forms.traverse.units.is_none());
    }

    #[test]
    fn traverse_invalid_rows_and_high_latitude() {
        let mut app = setup(GeometryType::Polyline, false);
        app.forms.distance_units = "Feet".into();
        app.run("edit.groundToGrid", json!({"scale":1.5,"rotation":15})).unwrap();
        pick(&mut app, Coord::new(12., 79.));
        app.forms.traverse.relative = false;
        let p = app.forms.traverse.parameters(&app).unwrap().args;
        assert_eq!(p["units"], "Feet");
        assert_eq!(p["legs"][2]["bearing"], 90.);
        let path = preview(&app, &p).unwrap();
        assert_eq!(path.len(), 5);
        app.run("edit.traverse", p).unwrap();
        let ds = &app.session.map().layer_by_name("Course").unwrap().dataset;
        assert_eq!(ds.features[0].geometry.as_ref(), Some(&Geometry::Line(vec![path])));
        app.run("edit.undo", json!({})).unwrap();
        app.forms.traverse.snapped = None;
        assert!(app.forms.traverse.parameters(&app).is_some());
        for text in ["", "-1", "NaN", "inf"] {
            app.forms.traverse.legs[0].1 = text.into();
            assert!(app.forms.traverse.parameters(&app).is_none());
        }
        app.forms.traverse.legs[0].1 = "1".into();
        app.forms.traverse.relative = true;
        app.forms.traverse.legs[1].0 = "-90".into();
        assert_eq!(app.forms.traverse.parameters(&app).unwrap().args["legs"][1]["bearing"], 270.);
        app.forms.traverse.legs[1].0 = "181".into();
        assert!(!app.forms.traverse.parameters(&app).unwrap().complete);
        app.forms.traverse.legs[1].0 = "0".into();
        app.ui.traverse_picking = true;
        assert!(app.forms.traverse.parameters(&app).is_none());
        app.ui.traverse_picking = false;
        app.forms.traverse.x = "NaN".into();
        assert!(app.forms.traverse.parameters(&app).is_none());
    }

    /// Every leg has the same captions, so each box and button is named with its leg's number.
    #[test]
    fn each_leg_is_named_by_its_number() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::Queryable;
        let mut h = polygon_selection_harness();
        for leg in 1..=4 {
            let angle = if leg == 1 { "Bearing" } else { "Turn" };
            h.get_by_role_and_label(Role::TextInput, &format!("Leg {leg}: {angle}"));
            h.get_by_role_and_label(Role::TextInput, &format!("Leg {leg}: Distance"));
        }
        h.get_by_role_and_label(Role::TextInput, "X");
        h.get_by_role_and_label(Role::Button, "Leg 2: Remove leg").click();
        h.run_steps(2);
        assert_eq!(h.state().forms.traverse.legs.len(), 3);
        assert!(h.query_by_label("Leg 4: Distance").is_none());
    }

    /// Hand-computed on the layer's own grid: N 30 E 100 m, then a right turn of 90, a left one of
    /// 45 and a right one of 180, each from the leg before.
    #[test]
    fn bearings_and_turns_match_a_hand_computed_course() {
        let mut app = setup(GeometryType::Polyline, true);
        let half = 0.5_f64;
        let root3 = 3_f64.sqrt() / 2.;
        let (cos75, sin75) = (75_f64.to_radians().cos(), 75_f64.to_radians().sin());
        // Bearings 30, 120, 75 and 255, as (east, north).
        let steps = [(half, root3), (root3, -half), (sin75, cos75), (-sin75, -cos75)];
        for relative in [true, false] {
            let angles = if relative { ["30", "90", "-45", "180"] } else { ["30", "120", "75", "255"] };
            app.forms.traverse.relative = relative;
            app.forms.traverse.legs = angles.into_iter().map(|a| (a.into(), "100".into())).collect();
            let args = app.forms.traverse.parameters(&app).unwrap().args;
            let (_, Geometry::Line(lines)) = rustgis_engine::cmd::design::traverse_preview(&app.session, &args).unwrap() else {
                panic!("expected a line");
            };
            for (pair, (e, n)) in lines[0].windows(2).zip(steps) {
                let step = (pair[1].x - pair[0].x, pair[1].y - pair[0].y);
                assert!((step.0 - 100. * e).abs() < 1e-6 && (step.1 - 100. * n).abs() < 1e-6, "{step:?}, relative={relative}");
            }
        }
    }

    #[test]
    fn the_pane_says_lengths_are_approximate_off_a_grid_and_which_leg_is_wrong() {
        use egui_kittest::kittest::Queryable;
        for projected in [false, true] {
            let mut app = setup(GeometryType::Polyline, projected);
            app.ui.open_right(RightPane::Traverse);
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1280., 900.)).build_ui_state(
                |ui, app: &mut RustGisApp| {
                    app.logic(&ui.ctx().clone());
                    app.ui(ui);
                },
                app,
            );
            h.run_steps(3);
            assert_eq!(h.query_by_label_contains("up to 0.7% off").is_some(), !projected);
            assert!(h.query_by_label_contains("Leg 2 needs").is_none());
            h.state_mut().forms.traverse.legs[1].1 = "0".into();
            h.run_steps(2);
            h.get_by_label_contains("Leg 2 needs");
        }
    }

    #[test]
    fn command_search_offers_the_pane_with_editing_off_or_no_layer() {
        let mut app = RustGisApp::new(Session::new(Project::default()));
        assert!(crate::chrome::search_disabled(&app, "edit.traverse").is_none());
        app.run("ui.pane.traverse", json!({})).unwrap();
        assert_eq!(app.ui.right, Some(RightPane::Traverse));
    }

    #[test]
    fn renaming_the_map_keeps_the_course_and_removing_its_layer_says_it_is_cleared() {
        let mut app = setup(GeometryType::Polyline, false);
        let mark = app.session.notice_mark();
        let cleared = |app: &RustGisApp| app.session.notices_since(mark).iter().filter(|n| n.text.contains("traverse was cleared")).count();
        let name = app.session.map().name.clone();
        app.run("map.rename", json!({"map":name,"name":"Survey"})).unwrap();
        assert_eq!(app.session.map().name, "Survey");
        sync(&mut app);
        assert!(app.forms.traverse.parameters(&app).unwrap().complete);
        assert_eq!(cleared(&app), 0);
        app.run("layer.remove", json!({"layer":"Course"})).unwrap();
        sync(&mut app);
        sync(&mut app);
        assert!(app.forms.traverse.legs.is_empty() && app.forms.traverse.x.is_empty());
        assert_eq!(cleared(&app), 1, "said once");
    }

    #[test]
    fn a_setup_opens_the_pane_and_one_that_hides_it_ends_the_pick() {
        let file = tempfile::Builder::new().suffix(".json").tempfile().unwrap();
        let mut h = polygon_selection_harness();
        let app = h.state_mut();
        app.run("ui.setup", json!({"save": file.path().display().to_string(), "parts": ["panes"]})).unwrap();
        let mut setup: Value = serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        assert_eq!(setup["interface"]["panes"]["right"], "traverse", "{setup}");
        setup["interface"]["panes"]["right"] = Value::Null;
        std::fs::write(file.path(), setup.to_string()).unwrap();
        app.ui.traverse_picking = true;
        app.run("ui.setup", json!({"open": file.path().display().to_string()})).unwrap();
        assert!(app.ui.right.is_none());
        app.run("ui.setup", json!({"leave": true})).unwrap();
        assert_eq!(app.ui.right, Some(RightPane::Traverse));
        assert!(!app.ui.traverse_picking);
    }

    /// The tool's own reset of a finished measurement, or after a radius selection, doesn't lose
    /// that the next quick click is the second of a double-click.
    #[test]
    fn two_clicks_after_a_pick_are_one_double_click_when_the_first_resets_the_tool() {
        use rustgis_engine::Tool;
        let mut h = polygon_selection_harness();
        h.state_mut().run("tool.set", json!({"tool":"measure"})).unwrap();
        h.run_steps(2);
        // 3 s is past the longest double-click the app allows after a slow frame.
        let b = h.state().map.view_rect.unwrap().0.center();
        crate::click_in_one_frame(&mut h, b - egui::vec2(50., 40.), 3.);
        crate::click_in_one_frame(&mut h, b - egui::vec2(50., 0.), 3.);
        crate::click_in_one_frame(&mut h, b - egui::vec2(50., 0.), 0.05);
        assert!(!h.state().map.sketching(), "a finished measurement on show");
        h.state_mut().ui.traverse_picking = true;
        crate::click_in_one_frame(&mut h, b, 3.);
        crate::click_in_one_frame(&mut h, b, 0.05);
        assert_eq!((h.state().map.sketch_len(), h.state().map.sketching()), (1, true), "a new measurement");
        crate::click_in_one_frame(&mut h, b, 0.05);
        assert!(!h.state().map.sketching(), "ended by the double-click");

        h.state_mut().run("tool.set", json!({"tool":"selectRadius"})).unwrap();
        h.state_mut().map.set_radius_text_for_tests("1000");
        h.run_steps(2);
        assert_eq!(h.state().session.tool, Tool::SelectRadius);
        h.state_mut().ui.traverse_picking = true;
        crate::click_in_one_frame(&mut h, b, 3.);
        let depth = h.state().session.undo_depth();
        crate::click_in_one_frame(&mut h, b, 0.05);
        crate::click_in_one_frame(&mut h, b, 0.05);
        assert_eq!(h.state().session.undo_depth(), depth + 1, "one selection step for the pair");
    }

    /// A map switched while Finish reads heights: the course goes only once the answer is in, and
    /// says so.
    #[test]
    fn a_map_switched_during_finish_is_not_silent() {
        let mut app = setup(GeometryType::Polyline, false);
        let done = crate::Slot::default();
        app.forms.traverse.finishing = Some(done.clone());
        let mark = app.session.notice_mark();
        let cleared = |app: &RustGisApp| app.session.notices_since(mark).iter().filter(|n| n.text.contains("traverse was cleared")).count();
        app.run("map.duplicate", json!({"name": "Second"})).unwrap();
        sync(&mut app);
        assert_eq!(app.forms.traverse.legs.len(), 4, "kept while the edit is under way");
        assert_eq!(cleared(&app), 0);
        *done.lock().unwrap() = Some(crate::Landed::NotRun("the map changed".into()));
        sync(&mut app);
        assert!(app.forms.traverse.legs.is_empty());
        assert_eq!(cleared(&app), 1);
    }

    /// Past the 180th meridian a map shows places with longitudes beyond 180°.
    #[test]
    fn a_start_past_the_antimeridian_is_taken() {
        let mut app = setup(GeometryType::Polyline, false);
        app.run("map.projection", json!({"type":"mercator"})).unwrap();
        let f = &mut app.forms.traverse;
        (f.x, f.y, f.snapped) = ("20594105.796755608".into(), "0".into(), None);
        let course = app.forms.traverse.parameters(&app).unwrap();
        assert!(course.complete && (course.args["start"][0].as_f64().unwrap() - 185.).abs() < 1e-6);
        let path = preview(&app, &course.args).unwrap();
        assert!(path.iter().all(|c| (c.x - 185.).abs() < 0.1), "{path:?}");
        app.run("edit.traverse", course.args).unwrap();
    }

    /// A drag between the pick and the next click is no click: that click is still the tool's first.
    #[test]
    fn a_drag_after_a_pick_keeps_the_next_click_single() {
        let mut h = polygon_selection_harness();
        h.state_mut().run("tool.set", json!({"tool":"explore"})).unwrap();
        h.state_mut().ui.traverse_picking = true;
        h.run_steps(2);
        let b = h.state().map.view_rect.unwrap().0.center();
        crate::click_in_one_frame(&mut h, b, 3.);
        assert!(!h.state().ui.traverse_picking);
        let time = h.ctx.input(|i| i.time);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for (after, event) in [
            (0.02, button(b, true)),
            (0.04, egui::Event::PointerMoved(b + egui::vec2(40., 0.))),
            (0.06, egui::Event::PointerMoved(b + egui::vec2(80., 0.))),
            (0.08, button(b + egui::vec2(80., 0.), false)),
        ] {
            h.input_mut().time = Some(time + after);
            h.input_mut().events.push(event);
            h.step();
        }
        let res = h.state().session.map().camera.res;
        crate::click_in_one_frame(&mut h, b, 0.02);
        assert!(h.ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)), "egui counts the pick's click");
        assert_eq!(h.state().session.map().camera.res, res, "no zoom");
    }
}
