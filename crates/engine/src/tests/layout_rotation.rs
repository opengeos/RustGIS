//! Turning a layout element about its centre.

use super::*;
use rustgis_map::layout::{Element, ElementKind, Layout};

/// A map layout with an element of `kind` added with `params`; its id.
fn added(kind: &str, mut params: Value) -> (Session, u64) {
    let mut s = world();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    params["kind"] = json!(kind);
    let id = s.run("layout.addElement", &params).unwrap()["element"].as_u64().unwrap();
    (s, id)
}

fn element(s: &Session, id: u64) -> &Element {
    s.project.layouts[0].elements.iter().find(|e| u64::from(e.id) == id).unwrap()
}

fn update(s: &mut Session, id: u64, mut params: Value) -> Result<Value, String> {
    params["element"] = json!(id);
    s.run("layout.update", &params)
}

fn saved(s: &Session) -> Value {
    serde_json::to_value(&s.project).unwrap()
}

fn requires_turn(s: &Session) -> bool {
    saved(s)["requires"].as_array().is_some_and(|r| r.contains(&json!("layout-element-rotation")))
}

#[test]
fn a_rectangle_turns_and_the_turn_undoes() {
    let (mut s, id) = added("rectangle", json!({}));
    update(&mut s, id, json!({"rotation": 30})).unwrap();
    assert_eq!(element(&s, id).rotation(), 30.0);
    assert!(requires_turn(&s));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(element(&s, id).rotation(), 0.0);
    assert!(!requires_turn(&s));
}

#[test]
fn every_kind_but_a_map_frame_and_a_line_takes_a_rotation() {
    for kind in ["rectangle", "ellipse", "legend", "northArrow", "scaleBar", "colorbar"] {
        let (s, id) = added(kind, json!({"rotation": 90}));
        assert_eq!(element(&s, id).rotation(), 90.0, "{kind}");
        assert!(requires_turn(&s), "{kind}");
    }
}

#[test]
fn a_turn_is_kept_within_half_a_turn_each_way() {
    for (given, kept) in [(450.0, 90.0), (-270.0, 90.0), (-90.0, -90.0)] {
        let (mut s, id) = added("rectangle", json!({}));
        update(&mut s, id, json!({"rotation": given})).unwrap();
        assert_eq!(element(&s, id).rotation(), kept, "{given}");
    }
    let (mut s, id) = added("rectangle", json!({}));
    assert!(update(&mut s, id, json!({"rotation": "x"})).is_err());
}

#[test]
fn an_upright_element_saves_no_turn() {
    let (mut s, id) = added("rectangle", json!({}));
    let before = serde_json::to_string(&s.project.layouts[0]).unwrap();
    assert!(!before.contains("rotation"));
    update(&mut s, id, json!({"rotation": 0})).unwrap();
    assert_eq!(serde_json::to_string(&s.project.layouts[0]).unwrap(), before);
}

#[test]
fn a_map_frame_and_a_line_refuse_a_rotation() {
    let mut s = world();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let before = saved(&s);
    let err = s.run("layout.addElement", &json!({"kind": "line", "rotation": 30})).unwrap_err();
    assert!(err.contains("don't take a rotation"), "{err}");
    assert_eq!(saved(&s), before);
    let line = s.run("layout.addElement", &json!({"kind": "line"})).unwrap()["element"].as_u64().unwrap();
    let frame = u64::from(s.project.layouts[0].first_frame().unwrap());
    for id in [line, frame] {
        let before = saved(&s);
        let err = update(&mut s, id, json!({"rotation": 30})).unwrap_err();
        assert!(err.contains("don't take a rotation"), "{id}: {err}");
        assert_eq!(saved(&s), before);
    }
}

#[test]
fn a_turned_text_keeps_its_own_turn_and_requires_nothing_new() {
    let (s, id) = added("text", json!({"text": "A", "rotation": 45}));
    let ElementKind::Text { rotation, .. } = element(&s, id).kind else { panic!() };
    assert_eq!(rotation, 45.0);
    assert_eq!(element(&s, id).rotation(), 45.0);
    assert!(!requires_turn(&s));
}

#[test]
fn a_files_turn_on_a_text_a_line_or_a_map_frame_is_dropped() {
    let text = r#"{"name":"x","width":200,"height":100,"elements":[
        {"id":1,"name":"f","x":0,"y":0,"w":50,"h":50,"rotation":30,"kind":{"MapFrame":{"map":"M","center":{"x":0,"y":0},"scale":1e6}}},
        {"id":2,"name":"l","x":0,"y":0,"w":50,"h":5,"rotation":30,"kind":{"Line":{"color":[0,0,0,255],"width":1}}},
        {"id":3,"name":"t","x":0,"y":0,"w":50,"h":5,"rotation":30,"kind":{"Text":{"text":"a","size":10,"color":[0,0,0,255],"bold":false}}},
        {"id":4,"name":"r","x":0,"y":0,"w":50,"h":5,"rotation":450,"kind":{"Rectangle":{"fill":[0,0,0,0],"outline":[0,0,0,255],"width":1}}}]}"#;
    let mut l: Layout = serde_json::from_str(text).unwrap();
    assert_eq!(l.clamp().elements_adjusted, 4, "each turn dropped or normalised is said");
    let turns: Vec<f64> = l.elements.iter().map(Element::rotation).collect();
    assert_eq!(turns, [0.0, 0.0, 0.0, 90.0]);
    let written = serde_json::to_value(&l).unwrap();
    for i in 0..3 {
        assert!(written["elements"][i].get("rotation").is_none(), "{i}");
    }
}

#[test]
fn a_copy_keeps_the_turn() {
    let (mut s, id) = added("rectangle", json!({"rotation": 30}));
    let copy = s.run("layout.duplicateElement", &json!({"element": id})).unwrap()["element"].as_u64().unwrap();
    assert_eq!(element(&s, copy).rotation(), 30.0);
}

/// Whether the labels of the scale bar `id` are said to run off the page.
fn bar_off_page(s: &Session, id: u64) -> bool {
    let l = &s.project.layouts[0];
    rustgis_render::layout::text_losses(l, &s.project.maps, 96.0, &Default::default()).iter().any(|t| u64::from(t.id) == id && t.off_page)
}

#[test]
fn a_scale_bar_turned_past_the_pages_edge_is_said() {
    let (mut s, id) = added("scaleBar", json!({"x": 100, "y": 3, "w": 100, "h": 14}));
    assert!(!bar_off_page(&s, id));
    update(&mut s, id, json!({"rotation": 90})).unwrap();
    assert!(bar_off_page(&s, id));
}

#[test]
fn opening_a_project_says_a_turn_on_an_element_that_takes_none() {
    for (kind, said) in [("line", true), ("rectangle", false)] {
        let (s, id) = added(kind, json!({}));
        let mut file = saved(&s);
        let e = file["layouts"][0]["elements"].as_array_mut().unwrap().iter_mut().find(|e| e["id"] == json!(id)).unwrap();
        e["rotation"] = json!(30);
        let opened = Session::new(Project::from_json(&file.to_string()).unwrap());
        let told = opened.notices.iter().any(|n| n.text.contains("a turn on an element that takes none"));
        assert_eq!(told, said, "{kind}: {:?}", opened.notices.iter().map(|n| &n.text).collect::<Vec<_>>());
    }
}

#[test]
fn a_turned_legend_is_turned_in_the_svg() {
    let (mut s, id) = added("legend", json!({"rotation": 90}));
    let svg = rustgis_render::svg::layout_svg(&s.project.layouts[0], &mut s.project.maps, 72.0, &Default::default()).unwrap().0;
    let group = svg.split(&format!(r#"<g id="element-{id}""#)).nth(1).unwrap();
    assert!(group.split("</g>").next().unwrap().contains(r#"<g transform="rotate(90 "#), "{id}");
}
