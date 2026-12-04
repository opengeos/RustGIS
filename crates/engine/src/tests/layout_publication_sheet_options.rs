//! `layout.publication`'s sheet options: a fixed scale and an inset locator from another map
//! (#3739), and the language its own words are written in (#3740).

use super::*;
use rustgis_map::layout::{Element, ElementKind, Layout};

/// Fortaleza, in UTM zone 24S: some 17 km across.
const FORTALEZA: [f64; 4] = [-38.62, -3.83, -38.47, -3.70];

fn publish(s: &mut Session, extra: Value) -> Result<(Value, Layout), String> {
    let mut p = json!({"profile": "a4-portrait", "extent": FORTALEZA, "sources": ["IBGE"]});
    p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let r = s.run("layout.publication", &p)?;
    Ok((r, s.project.layouts.last().unwrap().clone()))
}

fn named<'a>(l: &'a Layout, name: &str) -> &'a Element {
    l.elements.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name}"))
}

fn text<'a>(l: &'a Layout, name: &str) -> &'a str {
    match &named(l, name).kind {
        ElementKind::Text { text, .. } => text,
        k => panic!("{name}: {k:?}"),
    }
}

fn frame(l: &Layout, name: &str) -> (String, f64, Option<u32>) {
    match &named(l, name).kind {
        ElementKind::MapFrame { map, scale, extent_of, .. } => (map.clone(), *scale, *extent_of),
        k => panic!("{name}: {k:?}"),
    }
}

fn utm24s() -> Session {
    let mut s = world();
    s.run("map.projection", &json!({"type": "EPSG:31984"})).unwrap();
    s
}

fn warned(r: &Value, part: &str) -> bool {
    r["warnings"].as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains(part))))
}

/// A Portuguese sheet writes its headings, reference, UTM zone, credit and date in Portuguese,
/// with a decimal comma (#3740).
#[test]
fn a_portuguese_sheet_writes_its_words_in_portuguese() {
    let mut s = utm24s();
    let (_, l) = publish(&mut s, json!({"language": "pt"})).unwrap();
    assert_eq!(text(&l, "Sources Heading"), "FONTES");
    assert_eq!(text(&l, "Reference Heading"), "REFERÊNCIA CARTOGRÁFICA");
    let reference = text(&l, "Reference");
    assert!(reference.contains("Projeção: UTM fuso 24S"), "{reference}");
    assert!(reference.contains("Datum: SIRGAS 2000 · Gratícula:"), "{reference}");
    assert_eq!(text(&l, "Author"), "Feito com o RustGIS · {date}");
    assert!(l.decimal_comma && l.day_first_date);
    // Its date day first, as the page draws it.
    let info = crate::render::layout::PageInfo { page: 1, pages: 1, page_name: String::new() };
    let date = crate::render::layout::expand("{date}", &l, &info, None);
    let parts: Vec<&str> = date.split('/').collect();
    assert!(parts.len() == 3 && parts[0].len() == 2 && parts[1].len() == 2 && parts[2].len() == 4, "{date}");
    // Spanish names its zone so too.
    let (_, l) = publish(&mut s, json!({"language": "es"})).unwrap();
    assert!(text(&l, "Reference").contains("Proyección: UTM huso 24S"));
    assert_eq!(text(&l, "Sources Heading"), "FUENTES");
}

/// What is given is kept as given in any language (#3740).
#[test]
fn a_languages_words_give_way_to_those_given() {
    let mut s = utm24s();
    let given = json!({"language": "pt", "headings": ["Dados", "Sistema"], "reference": ["Escala gráfica"], "author": "Prefeitura", "decimal": "."});
    let (_, l) = publish(&mut s, given).unwrap();
    assert_eq!((text(&l, "Sources Heading"), text(&l, "Reference Heading")), ("DADOS", "SISTEMA"));
    assert_eq!(text(&l, "Reference"), "Escala gráfica");
    assert_eq!(text(&l, "Author"), "Prefeitura");
    assert!(!l.decimal_comma && l.day_first_date);
}

/// Without a language, or in English, the sheet is the one it always was; another language is
/// refused with the list (#3740).
#[test]
fn english_is_the_default_and_another_language_is_refused() {
    // Each in a project of its own: a second sheet's globe locator is a second map, named apart.
    let (_, plain) = publish(&mut utm24s(), json!({})).unwrap();
    let (_, english) = publish(&mut utm24s(), json!({"language": "en"})).unwrap();
    let mut s = utm24s();
    assert_eq!(serde_json::to_value(&plain.elements).unwrap(), serde_json::to_value(&english.elements).unwrap());
    assert_eq!(text(&plain, "Sources Heading"), "SOURCES");
    assert!(text(&plain, "Reference").contains("Projection: UTM zone 24S"));
    assert_eq!(text(&plain, "Author"), "Made with RustGIS · {date}");
    assert!(!plain.decimal_comma && !plain.day_first_date);
    assert!(serde_json::to_value(&plain).unwrap().get("day_first_date").is_none(), "left out of the file");
    let e = publish(&mut s, json!({"language": "fr"})).unwrap_err();
    assert_eq!(e, "unknown language 'fr': en, pt or es");
    assert!(publish(&mut s, json!({"language": 3})).unwrap_err().contains("en, pt or es"));
}

/// `layout.page` sets how `{date}` reads (#3740).
#[test]
fn layout_page_sets_the_date_order() {
    let mut s = world();
    s.run("layout.new", &json!({"name": "L"})).unwrap();
    let r = s.run("layout.page", &json!({"date": "dd/mm/yyyy"})).unwrap();
    assert_eq!(r["date"], "dd/mm/yyyy");
    assert!(s.project.layouts[0].day_first_date);
    let r = s.run("layout.page", &json!({"decimal": ","})).unwrap();
    assert_eq!((r["date"].as_str(), s.project.layouts[0].day_first_date), (Some("dd/mm/yyyy"), true), "left out: kept");
    s.run("layout.page", &json!({"date": "yyyy-mm-dd"})).unwrap();
    assert!(!s.project.layouts[0].day_first_date);
    assert!(s.run("layout.page", &json!({"date": "mm/dd/yyyy"})).unwrap_err().contains("dd/mm/yyyy"));
}

/// A scale asked for is drawn as asked, unrounded, and said where it cuts the extent (#3739).
#[test]
fn a_scale_asked_for_is_the_frames() {
    let mut s = world();
    let (r, l) = publish(&mut s, json!({"scale": 123_456})).unwrap();
    assert_eq!(frame(&l, "Map Frame").1, 123_456.0);
    assert_eq!(r["scale"], json!(123_456.0));
    assert!(!warned(&r, "needs"), "{r}");
    // Too large a scale for the extent: drawn at it all the same, with the one it needs.
    let (r, l) = publish(&mut s, json!({"scale": 9000})).unwrap();
    assert_eq!(frame(&l, "Map Frame").1, 9000.0);
    assert_eq!(r["scale"], json!(9000.0));
    assert!(warned(&r, "the extent needs 1:") && warned(&r, "drawn at 1:9,000, its edges left out"), "{r}");
    // The scale bar is fitted to that scale, as any other.
    let ElementKind::ScaleBar { frame: of, .. } = named(&l, "Scale Bar").kind else { panic!("a scale bar") };
    assert_eq!(of, named(&l, "Map Frame").id);
    assert!(s.run("layout.publication", &json!({"scale": 0})).unwrap_err().contains("scale is a number"));
}

/// An inset locator drawn from another map of the project: that map's, outlining the main frame,
/// and an unknown one refused with the maps there are (#3739).
#[test]
fn an_inset_locator_draws_another_map() {
    let mut s = world();
    let main = s.map().name.clone();
    s.run("map.new", &json!({"name": "Context"})).unwrap();
    s.run("map.activate", &json!({"name": main})).unwrap();
    let (r, l) = publish(&mut s, json!({"locator": "inset", "locatorMap": "context"})).unwrap();
    let (map, _, outlines) = frame(&l, "Locator");
    assert_eq!(map, "Context");
    assert_eq!(outlines, Some(named(&l, "Map Frame").id), "the main frame's area outlined");
    assert_eq!(r["locator"], json!("Context"), "{r}");
    // The default inset is the active map's.
    let (_, l) = publish(&mut s, json!({"locator": "inset"})).unwrap();
    assert_eq!(frame(&l, "Locator").0, main);
    let e = publish(&mut s, json!({"locator": "inset", "locatorMap": "Nope"})).unwrap_err();
    assert!(e.contains("no map named 'Nope'") && e.contains("'Context'") && e.contains(&format!("'{main}'")), "{e}");
    let e = publish(&mut s, json!({"locatorMap": "Context"})).unwrap_err();
    assert!(e.contains("\"locator\": \"inset\""), "{e}");
}
