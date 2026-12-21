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
    let err = s.run("layout.update", &json!({"element": legend, "headings": [{"text": "A"}], "oneRow": true})).unwrap_err();
    assert!(err.to_string().contains("headings lay the legend's blocks in its columns"), "{err}");
    s.run("layout.update", &json!({"element": legend, "headings": [{"text": "A"}]})).unwrap();
    let err = s.run("layout.update", &json!({"element": legend, "columnBreaks": ["Rivers"]})).unwrap_err();
    assert!(err.to_string().contains("headings lay the legend's blocks in its columns"), "{err}");
    let text = s.project.layouts[0].elements.iter().find(|e| e.kind.code() != "legend").unwrap().id;
    let err = s.run("layout.update", &json!({"element": text, "headings": [{"text": "A"}]})).unwrap_err();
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
