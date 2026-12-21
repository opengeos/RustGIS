//! A legend's headings (#5196): given and taken off as one undo step, saved only when set, refused
//! when wrong, following a renamed layer, and saying what they name that the legend doesn't show.

use super::*;

/// A layout whose legend lists Countries by continent and Rivers in one symbol.
fn laid_out() -> (Session, u64) {
    let mut s = world();
    s.run("layer.symbology", &json!({"layer": "Countries", "type": "unique", "field": "continent"})).unwrap();
    s.run("layout.new", &json!({"template": "map"})).unwrap();
    let legend = s.project.layouts[0].elements.iter().find(|e| e.kind.code() == "legend").unwrap().id.into();
    (s, legend)
}

/// The legend's saved headings.
fn headings(s: &Session, legend: u64) -> Value {
    let e = s.project.layouts[0].element(legend as u32).unwrap();
    serde_json::to_value(&e.kind).unwrap()["Legend"]["headings"].clone()
}

/// What the notices of `s` say of headings.
fn said(s: &Session) -> Vec<String> {
    s.notices.iter().map(|n| n.text.clone()).filter(|t| t.contains("headings")).collect()
}

#[test]
fn headings_are_given_undone_taken_off_and_follow_a_renamed_layer() {
    let (mut s, legend) = laid_out();
    assert_eq!(headings(&s, legend), Value::Null);
    let depth = s.undo_depth();
    let given = json!([{"text": "Old World", "classes": {" countries ": ["Europe", "Africa"]}}, {"text": "Water", "layers": ["rivers"]}]);
    s.run("layout.update", &json!({"element": legend, "headings": given})).unwrap();
    // Kept under the layers' names as the map spells them; the classes in the order given.
    let kept = json!([{"text": "Old World", "classes": {"Countries": ["Europe", "Africa"]}}, {"text": "Water", "layers": ["Rivers"]}]);
    assert_eq!(headings(&s, legend), kept);
    assert!(said(&s).is_empty(), "{:?}", s.notices);
    assert_eq!(s.undo_depth(), depth + 1);
    s.run("edit.undo", &Value::Null).unwrap();
    assert_eq!(headings(&s, legend), Value::Null);
    s.run("edit.redo", &Value::Null).unwrap();
    assert_eq!(headings(&s, legend), kept);
    // The project saved requires a reader that knows them.
    let saved = serde_json::to_value(&s.project).unwrap();
    assert!(saved["requires"].as_array().is_some_and(|r| r.contains(&json!("layout-legend-headings"))), "{}", saved["requires"]);
    // A renamed layer keeps its place under its heading.
    s.run("layer.rename", &json!({"layer": "Rivers", "name": "Streams"})).unwrap();
    assert_eq!(headings(&s, legend)[1], json!({"text": "Water", "layers": ["Streams"]}));
    // `null` leaves them; `[]` takes them off.
    s.run("layout.update", &json!({"element": legend, "headings": null})).unwrap();
    assert_eq!(headings(&s, legend)[0]["text"], "Old World");
    s.run("layout.update", &json!({"element": legend, "headings": []})).unwrap();
    assert_eq!(headings(&s, legend), Value::Null);
    // A legend can be added with them.
    s.run("layout.addElement", &json!({"kind": "legend", "headings": [{"text": "Land", "layers": ["Countries"]}]})).unwrap();
    let added = s.project.layouts[0].elements.last().unwrap().id.into();
    assert_eq!(headings(&s, added), json!([{"text": "Land", "layers": ["Countries"]}]));
}

/// Wrong types, blank or long texts, too many headings, what the map hasn't, names given twice and
/// what sets the columns otherwise are refused, changing nothing; another element is refused them.
#[test]
fn wrong_headings_are_refused() {
    let (mut s, legend) = laid_out();
    let long = "x".repeat(201);
    let many: Vec<Value> = (0..101).map(|i| json!({"text": format!("H{i}")})).collect();
    for (given, says) in [
        (json!({"text": "A"}), "headings is a list of"),
        (json!([null]), "headings is a list of"),
        (json!([{"text": 1e20}]), "headings is a list of"),
        (json!([{"text": false}]), "headings is a list of"),
        (json!([{"text": "A", "layers": "Rivers"}]), "headings is a list of"),
        (json!([{"text": "A", "classes": {"Countries": "Africa"}}]), "headings is a list of"),
        (json!([{"text": "A", "classDetails": {}}]), "headings is a list of"),
        (json!([{"text": "  "}]), "a text that isn't blank"),
        (json!([{"text": "A"}]), "the legend's heading 'A' names no layer or class to put under it"),
        (json!([{"text": "A", "layers": [], "classes": {"Countries": []}}]), "'A' names no layer or class"),
        (json!([{"text": "A", "layers": null, "classes": null}]), "'A' names no layer or class"),
        (json!([{"text": long}]), "at most 200 characters"),
        (json!(many), "at most 100 headings (101 given)"),
        (json!([{"text": "A", "layers": ["Nowhere"]}]), "no layer 'Nowhere'"),
        (json!([{"text": "A", "classes": {"Countries": ["Atlantis"]}}]), "'Countries' lists no class 'Atlantis'"),
        (json!([{"text": "A", "classes": {"Rivers": ["x"]}}]), "'Rivers' has no classes"),
        (json!([{"text": "A", "layers": ["Rivers"]}, {"text": "B", "layers": ["RIVERS"]}]), "headings name layer 'Rivers' twice"),
        (json!([{"text": "A", "classes": {"Countries": ["Asia"]}}, {"text": "B", "classes": {"Countries": ["Asia"]}}]), "twice"),
    ] {
        let err = s.run("layout.update", &json!({"element": legend, "headings": given})).unwrap_err();
        assert!(err.to_string().contains(says), "{given}: {err}");
        assert_eq!(headings(&s, legend), Value::Null);
    }
    let one = json!([{"text": "A", "layers": ["Countries"]}]);
    let err = s.run("layout.update", &json!({"element": legend, "headings": one, "oneRow": true})).unwrap_err();
    assert!(err.to_string().contains("headings lay the legend's blocks in its columns"), "{err}");
    s.run("layout.update", &json!({"element": legend, "headings": one})).unwrap();
    let err = s.run("layout.update", &json!({"element": legend, "columnBreaks": ["Rivers"]})).unwrap_err();
    assert!(err.to_string().contains("headings lay the legend's blocks in its columns"), "{err}");
    let text = s.project.layouts[0].elements.iter().find(|e| e.kind.code() != "legend").unwrap().id;
    let err = s.run("layout.update", &json!({"element": text, "headings": one})).unwrap_err();
    assert!(err.to_string().contains("only legends take headings"), "{err}");
    let err = s.run("layout.addElement", &json!({"kind": "text", "text": "T", "headings": []})).unwrap_err();
    assert!(err.to_string().contains("only legends take headings"), "{err}");
}

/// What a heading names that the legend doesn't show under it (a layer it leaves out, a class it
/// hides) is said, not dropped unsaid; headings over what it shows say nothing.
#[test]
fn a_heading_naming_what_the_legend_does_not_show_is_said() {
    let (mut s, legend) = laid_out();
    s.run("layout.update", &json!({"element": legend, "exclude": ["Rivers"], "hiddenClasses": {"Countries": ["Asia"]}})).unwrap();
    s.notices.clear();
    let given = json!([{"text": "Water", "layers": ["Rivers"]}, {"text": "East", "classes": {"Countries": ["Asia", "Africa"]}}]);
    s.run("layout.update", &json!({"element": legend, "headings": given})).unwrap();
    assert_eq!(
        said(&s),
        [
            "the legend's headings name what it doesn't show under them, so they leave it out: \"Water\": layer 'Rivers'; \"East\": class 'Asia' of 'Countries'"
        ]
    );
    // Said again when what the legend shows changes, and no more once it shows them.
    s.notices.clear();
    s.run("layout.update", &json!({"element": legend, "exclude": [], "hiddenClasses": {}})).unwrap();
    assert!(said(&s).is_empty(), "{:?}", s.notices);
}

/// Sets the legend's headings as a saved file could hold them, names gone stale included.
fn set_headings(s: &mut Session, legend: u64, list: Vec<rustgis_map::layout::LegendHeading>) {
    let e = s.project.layouts[0].elements.iter_mut().find(|e| u64::from(e.id) == legend);
    if let Some(rustgis_map::layout::ElementKind::Legend { headings, .. }) = e.map(|e| &mut e.kind) {
        headings.list = list;
    }
}

/// A heading of `text` over `layers`.
fn over(text: &str, layers: &[&str]) -> rustgis_map::layout::LegendHeading {
    rustgis_map::layout::LegendHeading { text: text.into(), layers: layers.iter().map(|l| l.to_string()).collect(), ..Default::default() }
}

/// A name the headings hold that no longer matches (its class gone with a change of style, its layer
/// not in the map) doesn't block an edit of the rest, as the Format pane's Remove makes: it is kept
/// and said. A name not held already is still checked.
#[test]
fn a_name_gone_stale_is_kept_and_does_not_block_taking_a_heading_off() {
    let (mut s, legend) = laid_out();
    let given = json!([{"text": "East", "classes": {"Countries": ["Asia"]}}, {"text": "Water", "layers": ["Rivers"]}]);
    s.run("layout.update", &json!({"element": legend, "headings": given})).unwrap();
    s.run("layer.symbology", &json!({"layer": "Countries", "type": "single"})).unwrap();
    s.notices.clear();
    let east = given[0].clone();
    s.run("layout.update", &json!({"element": legend, "headings": [east.clone()]})).unwrap();
    assert_eq!(headings(&s, legend), json!([{"text": "East", "classes": {"Countries": ["Asia"]}}]));
    assert_eq!(
        said(&s),
        ["the legend's headings name what it doesn't show under them, so they leave it out: \"East\": class 'Asia' of 'Countries'"]
    );
    let west = json!({"text": "West", "classes": {"Countries": ["Europe"]}});
    let err = s.run("layout.update", &json!({"element": legend, "headings": [east, west]})).unwrap_err();
    assert!(err.to_string().contains("'Countries' has no classes"), "{err}");
    // A layer the map hasn't, held already, is kept under a heading renamed.
    set_headings(&mut s, legend, vec![over("Gone", &["Atlantis"]), over("Water", &["Rivers"])]);
    let renamed = json!([{"text": "Lost", "layers": ["Atlantis"]}, {"text": "Water", "layers": ["Rivers"]}]);
    s.run("layout.update", &json!({"element": legend, "headings": renamed})).unwrap();
    assert_eq!(headings(&s, legend), renamed);
    let err = s.run("layout.update", &json!({"element": legend, "headings": [{"text": "New", "layers": ["Lemuria"]}]})).unwrap_err();
    assert!(err.to_string().contains("no layer 'Lemuria'"), "{err}");
}

/// Renamed onto a name another heading names, a layer stays under the first heading only, which is
/// said; renamed while another layer keeps its old name, its place is copied, unless the headings
/// would pass their limit of names, which is said.
#[test]
fn a_renamed_layer_meeting_another_heading_or_the_limit_is_said() {
    let (mut s, legend) = laid_out();
    let given = json!([{"text": "Water", "layers": ["Rivers"]}, {"text": "Towns", "layers": ["Cities"]}]);
    s.run("layout.update", &json!({"element": legend, "headings": given})).unwrap();
    let cities = s.map().layer_by_name("Cities").unwrap().id;
    let mark = s.notice_mark();
    s.run("layer.rename", &json!({"layer": cities, "name": "Rivers"})).unwrap();
    assert_eq!(headings(&s, legend), json!([{"text": "Water", "layers": ["Rivers"]}, {"text": "Towns"}]));
    let notices: Vec<String> = s.notices_since(mark).iter().map(|n| n.text.clone()).filter(|t| t.contains("renamed")).collect();
    assert_eq!(
        notices,
        [
            "'Cities', renamed 'Rivers', was named by two headings in 1 legend(s) and stays under the first only: a legend puts a layer or class under one heading"
        ]
    );
    // Two layers called Rivers now: renaming one copies the other's place beside it.
    s.run("layer.rename", &json!({"layer": cities, "name": "Streams"})).unwrap();
    assert_eq!(headings(&s, legend)[0], json!({"text": "Water", "layers": ["Rivers", "Streams"]}));
    s.run("layer.rename", &json!({"layer": cities, "name": "Rivers"})).unwrap();
    // At the limit, no copy, and that is said.
    let mut names: Vec<String> = (1..rustgis_map::layout::MAX_LEGEND_LABELS).map(|i| format!("x{i}")).collect();
    names.insert(0, "Rivers".into());
    let full = rustgis_map::layout::LegendHeading { text: "Water".into(), layers: names.clone(), ..Default::default() };
    set_headings(&mut s, legend, vec![full]);
    let mark = s.notice_mark();
    s.run("layer.rename", &json!({"layer": cities, "name": "Streams"})).unwrap();
    assert_eq!(headings(&s, legend)[0]["layers"], json!(names));
    let notices: Vec<String> = s.notices_since(mark).iter().map(|n| n.text.clone()).filter(|t| t.contains("renamed")).collect();
    assert_eq!(
        notices,
        [
            "'Rivers', renamed 'Streams', did not get its place under a heading in 1 legend(s): the legend's headings would pass their limit of 1000 layers and classes"
        ]
    );
}

/// The layers the headings name are inputs of the command that gives them: what an approval binds.
#[test]
fn the_layers_headings_name_are_the_commands_inputs() {
    let (s, legend) = laid_out();
    let named = |n: &str| (s.map().instance_id(), s.map().layer_by_name(n).unwrap().id);
    let given = json!([{"text": "Water", "layers": ["Rivers"]}, {"text": "East", "classes": {"Countries": ["Asia"]}}]);
    for (id, p) in [
        ("layout.addElement", json!({"kind": "legend", "headings": given})),
        ("layout.update", json!({"element": legend, "headings": given})),
    ] {
        let spec = crate::cmd::all().into_iter().find(|c| c.id == id).unwrap();
        let inputs = spec.inputs.unwrap()(&crate::cmd::InputSource::input_context(&s), &p).unwrap();
        for layer in ["Rivers", "Countries"] {
            assert!(inputs.layers.contains(&named(layer)), "{id} {layer}: {:?}", inputs.layers);
        }
        assert!(!inputs.layers.contains(&named("Cities")), "{id}: {:?}", inputs.layers);
        assert_eq!(inputs.state["selectors"]["headings"][1]["classes"], json!({"Countries": ["Asia"]}), "{id}");
    }
}
