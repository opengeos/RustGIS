//! A layout north arrow drawn from the user's own SVG (#4308).

use super::*;

const SQUARE: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="param(fill) #f00"/></svg>"#;

fn arrowed(params: Value) -> Result<(Session, u64), String> {
    let mut s = world();
    map_layout(&mut s);
    let mut p = params;
    p["kind"] = json!("northArrow");
    let id = s.run("layout.addElement", &p)?["element"].as_u64().unwrap();
    Ok((s, id))
}

fn saved(s: &Session, id: u64) -> Value {
    let e = s.project.layouts[0].elements.iter().find(|e| u64::from(e.id) == id).unwrap();
    serde_json::to_value(&e.kind).unwrap()["NorthArrow"].clone()
}

/// Runs `params` as `layout.update` of `id`, expecting it refused naming `said`, nothing changed.
fn refused(s: &mut Session, id: u64, mut params: Value, said: &str) {
    params["element"] = json!(id);
    let before = serde_json::to_value(&s.project).unwrap();
    let undo = s.undo_label();
    let err = s.run("layout.update", &params).expect_err(&params.to_string());
    assert!(err.contains(said), "{params}: {err}");
    assert_eq!(serde_json::to_value(&s.project).unwrap(), before, "{params}");
    assert_eq!(s.undo_label(), undo, "{params}");
}

#[test]
fn an_arrow_without_an_svg_saves_none() {
    let (s, id) = arrowed(json!({})).unwrap();
    assert!(saved(&s, id).get("svg").is_none());
}

#[test]
fn an_svg_is_kept_and_null_or_blank_takes_it_away() {
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    for none in [json!(null), json!("  ")] {
        s.run("layout.update", &json!({"element": id, "svg": none})).unwrap();
        assert!(saved(&s, id).get("svg").is_none());
        s.run("layout.update", &json!({"element": id, "svg": SQUARE})).unwrap();
    }
}

#[test]
fn an_svg_that_cant_be_drawn_is_refused_with_nothing_changed() {
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    let svg = |body: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">{body}</svg>"#);
    refused(&mut s, id, json!({"svg": "not an svg"}), "north arrow's image");
    refused(&mut s, id, json!({"svg": svg("<text>N</text>")}), "text");
    refused(
        &mut s,
        id,
        json!({"svg": svg(r#"<filter id="f"><feGaussianBlur stdDeviation="1"/></filter><rect width="9" height="9" filter="url(#f)"/>"#)}),
        "filters",
    );
    refused(&mut s, id, json!({"svg": svg(r#"<image href="a.png" width="9" height="9"/>"#)}), "images");
    refused(&mut s, id, json!({"svg": 5}), "text of an SVG");
    refused(&mut s, id, json!({"svg": SQUARE, "path": "a.svg"}), "not both");
    // Refused on add too.
    assert!(arrowed(json!({"svg": svg("<text>N</text>")})).is_err());
}

#[test]
fn another_element_takes_no_svg() {
    let mut s = world();
    map_layout(&mut s);
    assert!(s.run("layout.addElement", &json!({"kind": "scaleBar", "svg": SQUARE})).is_err());
}

#[test]
fn a_path_reads_the_file() {
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("n.svg");
    std::fs::write(&file, SQUARE).unwrap();
    let (s, id) = arrowed(json!({"path": file.to_str().unwrap()})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_svg_given_to_another_element_is_refused_not_ignored() {
    let mut s = world();
    map_layout(&mut s);
    let id = s.run("layout.addElement", &json!({"kind": "scaleBar"})).unwrap()["element"].as_u64().unwrap();
    refused(&mut s, id, json!({"svg": SQUARE}), "only a north arrow takes an svg");
    refused(&mut s, id, json!({"svg": null}), "only a north arrow takes an svg");
}

#[test]
fn a_locked_north_arrow_keeps_its_svg_when_told_null() {
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    s.run("layout.update", &json!({"element": id, "locked": true})).unwrap();
    refused(&mut s, id, json!({"svg": null}), "locked");
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    s.run("layout.update", &json!({"element": id, "svg": null, "locked": false})).unwrap();
    assert!(saved(&s, id).get("svg").is_none());
}

#[test]
fn a_null_svg_beside_a_path_gives_the_path() {
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-null-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("n.svg");
    std::fs::write(&file, SQUARE).unwrap();
    let (s, id) = arrowed(json!({"svg": null, "path": file.to_str().unwrap()})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    std::fs::remove_dir_all(&dir).ok();
}

/// A copy of the layout (an undo step, the view's placed copy) shares the arrow's SVG text, not a
/// copy of up to 256 KiB, and a colour edit keeps the very text the arrow has.
#[test]
fn a_copied_layout_and_a_colour_edit_share_the_arrows_svg_text() {
    use rustgis_map::layout::ElementKind;
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    let text = |layout: &rustgis_map::layout::Layout| match &layout.elements.iter().find(|e| u64::from(e.id) == id).unwrap().kind {
        ElementKind::NorthArrow { svg: Some(t), .. } => t.clone(),
        other => panic!("{other:?}"),
    };
    let first = text(&s.project.layouts[0]);
    assert!(std::sync::Arc::ptr_eq(&first, &text(&s.project.layouts[0].clone())));
    s.run("layout.update", &json!({"element": id, "fill": "#0a141e"})).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &text(&s.project.layouts[0])));
}

#[test]
fn an_address_given_as_a_north_arrows_path_says_svg_not_picture() {
    let Err(err) = arrowed(json!({"path": "https://example.com/n.svg"})) else { panic!("an address was read") };
    assert!(err.contains("a north arrow's svg is read from a file") && !err.contains("a picture"), "{err}");
}

#[test]
fn an_image_given_to_a_north_arrow_is_refused_not_ignored() {
    let (mut s, id) = arrowed(json!({})).unwrap();
    refused(&mut s, id, json!({"image": "AAAA"}), "a north arrow takes an svg or a path, not an image");
    refused(&mut s, id, json!({"svg": SQUARE, "image": "AAAA"}), "a north arrow takes an svg or a path, not an image");
}

#[test]
fn a_blank_svg_beside_a_path_gives_the_path() {
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-blank-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("n.svg");
    std::fs::write(&file, SQUARE).unwrap();
    let (s, id) = arrowed(json!({"svg": "", "path": file.to_str().unwrap()})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_svg_over_the_cap_is_refused() {
    let (mut s, id) = arrowed(json!({})).unwrap();
    let big = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><!--{}--></svg>", "x".repeat(2 << 20));
    refused(&mut s, id, json!({"svg": big}), "over 256 KiB");
    // Over the arrow's own cap, well under a marker's.
    let mid = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><!--{}--></svg>", "x".repeat(300 << 10));
    refused(&mut s, id, json!({"svg": mid}), "over 256 KiB");
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-cap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("big.svg");
    std::fs::write(&file, &mid).unwrap();
    refused(&mut s, id, json!({"path": file.to_str().unwrap()}), "over 256 KiB");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_path_refusal_speaks_of_an_svg() {
    let (mut s, id) = arrowed(json!({})).unwrap();
    refused(&mut s, id, json!({"path": "  "}), "path is the path of an SVG file");
}

#[test]
fn an_edit_that_is_not_a_colour_keeps_the_svg() {
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    s.run("layout.update", &json!({"element": id, "style": "compass"})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    // A colour reads it again, and keeps it.
    s.run("layout.update", &json!({"element": id, "fill": "#112233"})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
}

#[test]
fn a_path_on_an_existing_arrow_reads_the_file_and_one_that_is_not_an_svg_leaves_it() {
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-update-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (file, bad) = (dir.join("n.svg"), dir.join("bad.svg"));
    std::fs::write(&file, SQUARE).unwrap();
    std::fs::write(&bad, "not an svg").unwrap();
    let (mut s, id) = arrowed(json!({})).unwrap();
    s.run("layout.update", &json!({"element": id, "path": file.to_str().unwrap()})).unwrap();
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    refused(&mut s, id, json!({"path": bad.to_str().unwrap()}), "north arrow's image");
    assert_eq!(saved(&s, id)["svg"], json!(SQUARE));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_empty_file_is_refused_and_leaves_the_svg() {
    let dir = std::env::temp_dir().join(format!("rustgis-north-svg-empty-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let empty = dir.join("empty.svg");
    std::fs::write(&empty, "  \n").unwrap();
    let (mut s, id) = arrowed(json!({"svg": SQUARE})).unwrap();
    refused(&mut s, id, json!({"path": empty.to_str().unwrap()}), "SVG file is empty");
    assert!(arrowed(json!({"path": empty.to_str().unwrap()})).is_err());
    std::fs::remove_dir_all(&dir).ok();
}
