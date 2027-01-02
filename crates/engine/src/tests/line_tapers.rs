//! A width that changes along a line stroke (#5199): set by command, refused where it can't be read,
//! saved with the capability an older reader needs to refuse it.

use super::*;
use rustgis_map::LineTaper;

/// The fixture's taper reads back as written, and the project requires `line-tapers` for it, so an
/// older reader refuses it rather than drawing one width and saving it without the taper. Taken
/// off, the project requires nothing more.
#[test]
fn a_taper_reads_back_and_is_required() {
    let text = include_str!("../../../../schema/fixtures/line_tapers.rgis");
    let mut fixture = Project::from_json(text).unwrap();
    assert!(fixture.take_read_notices(&crate::project::ALL_PARTS).is_empty());
    let want = Some(LineTaper { from: 1.0, to: 6.0 });
    assert_eq!(fixture.maps[0].layers[0].line_strokes[0].taper, want);
    let saved = serde_json::to_value(&fixture).unwrap();
    assert_eq!(saved["requires"], json!([crate::project::LINE_TAPERS]));
    assert_eq!(Project::from_json(&saved.to_string()).unwrap().maps[0].layers[0].line_strokes[0].taper, want);
    // One out of range is brought into it, and said.
    let wide = text.replace("\"to\":6.0}", "\"to\":1e9}");
    assert_ne!(wide, text);
    let mut wide = Project::from_json(&wide).unwrap();
    let most = rustgis_map::symbology::MAX_STROKE_WIDTH;
    assert_eq!(wide.maps[0].layers[0].line_strokes[0].taper, Some(LineTaper { from: 1.0, to: most }));
    assert_eq!(wide.take_read_notices(&crate::project::ALL_PARTS).len(), 1);
    fixture.maps[0].layers[0].line_strokes[0].taper = None;
    assert_eq!(serde_json::to_value(&fixture).unwrap()["requires"], json!(null));
}

/// `layer.lineStrokes` takes a taper of two widths, on the layer or on one class, and refuses one it
/// can't read whole, naming the stroke and leaving the layer as it was.
#[test]
fn line_strokes_take_a_taper() {
    let mut s = Session::new(crate::sample::world_project());
    let needs = |s: &Session| s.project.required_capabilities().contains(&crate::project::LINE_TAPERS);
    let rivers = |t: Value| json!({"layer": "Rivers", "strokes": [{"width": 1}, {"taper": t}]});
    s.run("layer.lineStrokes", &rivers(json!({"from": 1, "to": 6.5}))).unwrap();
    let got = |s: &Session| s.map().layer_by_name("Rivers").unwrap().line_strokes.get(1).and_then(|st| st.taper);
    let want = Some(LineTaper { from: 1.0, to: 6.5 });
    assert_eq!((got(&s), needs(&s)), (want, true));
    let whole = "stroke 2: taper: an object, such as {\"from\": 1, \"to\": 6}";
    for (t, says) in [
        (json!({"from": 1}), "stroke 2: taper: to must be a width in points"),
        (json!({"from": null, "to": 6}), "stroke 2: taper: from must be a width in points"),
        (json!({"from": 1, "to": "6"}), "stroke 2: taper: to must be a width in points"),
        (json!(6), whole),
        (json!(false), whole),
    ] {
        assert_eq!(s.run("layer.lineStrokes", &rivers(t.clone())).unwrap_err().to_string(), says, "{t}");
        assert_eq!(got(&s), want, "{t}");
    }
    s.run("layer.lineStrokes", &rivers(Value::Null)).unwrap();
    assert_eq!((got(&s), needs(&s)), (None, false));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(got(&s), want);
    s.run("layer.lineStrokes", &json!({"layer": "Rivers", "strokes": []})).unwrap();

    let field = s.map().layer_by_name("Rivers").unwrap().dataset.fields[0].name.clone();
    s.run("layer.symbology", &json!({"layer": "Rivers", "type": "unique", "field": field})).unwrap();
    assert!(!needs(&s));
    s.run("layer.lineStrokes", &json!({"layer": "Rivers", "other": true, "strokes": [{"taper": {"from": 1, "to": 6}}]})).unwrap();
    assert!(needs(&s), "a class's own");
    // And in a saved style alone.
    s.run("style.new", &json!({"layer": "Rivers", "name": "Flows"})).unwrap();
    s.run("layer.symbology", &json!({"layer": "Rivers", "type": "single"})).unwrap();
    assert!(!s.map().layer_by_name("Rivers").unwrap().has_stroke_tapers() && needs(&s), "a saved style's");
}

/// Keys a taper doesn't read are said, a width out of range, a width given to a stroke whose taper
/// is drawn instead, and a taper given to markers, which don't take it: once, not with every later
/// change of the stroke.
#[test]
fn what_a_taper_does_not_draw_is_said() {
    let mut s = Session::new(crate::sample::world_project());
    let mut said = |stroke: Value| {
        let mark = s.notice_mark();
        s.run("layer.lineStrokes", &json!({"layer": "Rivers", "strokes": [stroke]})).unwrap();
        // What the window translates, but for the count: said by template.
        assert!(s.notices_since(mark).iter().filter(|n| n.text.contains("stroke(s)")).all(|n| n.localized.is_some()));
        s.notices_since(mark).iter().map(|n| n.text.clone()).collect::<Vec<_>>()
    };
    let t = json!({"from": 1, "to": 6});
    assert_eq!(said(json!({"taper": t})), Vec::<String>::new());
    assert_eq!(said(json!({"taper": {"from": 1, "to": 6, "by": 2}})), ["layer.lineStrokes taper ignores 'by' (it reads from, to)"]);
    assert_eq!(said(json!({"taper": {"from": -1, "to": 1e300}})), ["Rivers: 2 line stroke setting(s) brought into range"]);
    let wide = json!({"width": 3, "taper": t});
    assert_eq!(said(wide.clone()), ["1 stroke(s) keep a width but aren't drawn in it: their taper is drawn"]);
    assert_eq!(said(wide), Vec::<String>::new());
    let marked = json!({"taper": t, "markers": {"mark": "circle"}});
    let undrawn = "1 stroke(s) drawn as markers or an arrow keep a taper but aren't drawn with it: it applies to a line";
    assert_eq!(said(marked.clone()), [undrawn]);
    assert_eq!(said(marked), Vec::<String>::new());
}
