//! Drawing a turned layout element.

use super::*;

/// A 100 × 100 mm page with a black rectangle in (10, 40, 80, 20) mm turned `turn` degrees.
fn page(turn: f64) -> Layout {
    let mut l = Layout::new("L", 100.0, 100.0);
    let black = Rgba::rgb(0, 0, 0);
    let kind = ElementKind::Rectangle { fill: black, outline: black, width: 0.0, radius: 0.0, dash: None };
    let id = l.add("Box", (10.0, 40.0, 80.0, 20.0), kind);
    l.element_mut(id).unwrap().set_rotation(turn);
    l
}

/// 254 dpi: ten pixels a millimetre.
fn png(l: &Layout) -> Pixmap {
    render(l, &mut [], 254.0, &PageInfo::default()).unwrap()
}

#[test]
fn a_quarter_turn_stands_the_box_up_with_no_filtered_pixel() {
    let pm = png(&page(90.0));
    assert_eq!(ink_bounds(&pm), (400, 100, 599, 899));
    assert!(pm.pixels().iter().all(|p| p.red() == 0 || p.red() == 255), "a pixel was filtered");
}

#[test]
fn another_turn_inks_the_turned_box() {
    let pm = png(&page(30.0));
    assert!(rgb(&pm, 500, 500).0 < 10);
    // Past the upright box's top, under the turned one; and inside the upright box, off it.
    assert!(rgb(&pm, 760, 660).0 < 128 && rgb(&pm, 880, 420).0 > 128);
}

#[test]
fn the_edges_of_a_turned_box_are_smoothed() {
    let pm = png(&page(30.0));
    let smoothed = pm.pixels().iter().filter(|p| (40..216).contains(&p.red())).count();
    assert!(smoothed > 500, "{smoothed} pixels between black and white");
}

#[test]
fn a_box_turned_onto_the_page_from_off_it_is_drawn() {
    let mut l = page(90.0);
    // Upright it lies wholly above the page; turned, it reaches down into it.
    l.elements[0].y = -25.0;
    let pm = png(&l);
    assert!(rgb(&pm, 500, 50).0 < 10);
    assert!(meets(&l.elements[0], [0.0, 0.0, 100.0, 100.0], 0.0));
    let svg = crate::svg::layout_svg(&l, &mut [], 96.0, &PageInfo::default()).unwrap().0;
    assert!(svg.contains(r#"transform="rotate(90 50 -15)""#), "{svg}");
}

#[test]
fn the_recording_of_a_turned_box_draws_what_its_picture_shows() {
    let l = page(30.0);
    let shown = png(&l);
    let (drawing, _) = render_drawing(&l, &mut [], 254.0, &PageInfo::default()).unwrap();
    let (_, _, items) = drawing.finish();
    let items = crate::vector::without_layers(items);
    assert!(!items.iter().any(|i| matches!(i, crate::vector::Item::Image { .. })), "kept as vectors");
    let mut replayed = Pixmap::new(shown.width(), shown.height()).unwrap();
    replayed.fill(tiny_skia::Color::WHITE);
    crate::vector::replay(&items, &mut replayed, Transform::identity());
    let differ = shown.pixels().iter().zip(replayed.pixels()).filter(|(a, b)| a.red().abs_diff(b.red()) > 128).count();
    assert!(differ < 500, "{differ} pixels differ");
}

#[test]
fn the_svg_turns_the_background_and_the_content_once_each() {
    let mut l = page(30.0);
    l.elements[0].background = Some(rustgis_map::layout::Background::filled(Rgba::rgb(255, 0, 0)));
    let svg = crate::svg::layout_svg(&l, &mut [], 96.0, &PageInfo::default()).unwrap().0;
    // The background's own turn, and one group round the content.
    assert_eq!(svg.matches(r#"transform="rotate(30 50 50)""#).count(), 2, "{svg}");
    assert!(svg.contains(r#"<g transform="rotate(30 50 50)">"#), "{svg}");
}

#[test]
fn a_turned_box_off_the_page_edge_is_said_by_its_turned_box() {
    let mut l = page(0.0);
    l.elements[0].x = 0.0;
    l.elements[0].w = 100.0;
    l.elements[0].y = 5.0;
    assert!(element_off_page(&l, &l.elements[0]).is_none());
    l.elements[0].set_rotation(90.0);
    assert!(element_off_page(&l, &l.elements[0]).is_some());
}

#[test]
fn a_turned_box_the_size_of_the_page_is_said_to_run_off_it() {
    let mut l = page(0.0);
    (l.elements[0].x, l.elements[0].y, l.elements[0].w, l.elements[0].h) = (0.0, 0.0, 100.0, 100.0);
    assert!(element_off_page(&l, &l.elements[0]).is_none(), "a neatline");
    l.elements[0].set_rotation(30.0);
    assert!(element_off_page(&l, &l.elements[0]).is_some());
}

#[test]
fn a_large_turned_boxs_picture_stays_within_the_pages_budget() {
    let mut l = Layout::new("L", 420.0, 297.0);
    let black = Rgba::rgb(0, 0, 0);
    let kind = ElementKind::Rectangle { fill: black, outline: black, width: 0.0, radius: 0.0, dash: None };
    let id = l.add("Slab", (60.0, 48.0, 300.0, 200.0), kind);
    l.element_mut(id).unwrap().set_rotation(90.0);
    let full = page_geometry(&l, 600.0).2;
    // With the margin round it, its upright box at the page's own resolution is a picture of
    // some 200 million pixels.
    let (pm, [_, _, w, _]) = render_element(&l, id, &mut [], 600.0, (&PageInfo::default(), &Env::default()), &mut None).unwrap().unwrap();
    assert!(f64::from(pm.width()) < 300.0 * full * 0.8, "{} pixels wide", pm.width());
    assert!((w - 300.0).abs() < 1.0, "{w} mm wide");
}

/// Each try of a turned element's picture keeps within its budget, drawn lower until it does.
#[test]
fn a_turned_picture_over_its_budget_is_drawn_lower() {
    let l = page(30.0);
    let e = &l.elements[0];
    let (k, budget) = (20.0, 1_000_000.0);
    let page = (&PageInfo::default(), &Env::default());
    let kept = (&mut PagePending::default(), true);
    let own = pixel_box(e, k).unwrap();
    let (pm, _, drawn) = element_picture(&l, e, &mut [], page, (k, budget), (own, 1), None, kept, &mut None).unwrap();
    assert!(drawn < k && f64::from(pm.width()) * f64::from(pm.height()) < budget, "{drawn} {}x{}", pm.width(), pm.height());
}

/// The box a turned element's vectors are recorded in is held to the page's budget, however far
/// past the page the element reaches.
#[test]
fn a_huge_turned_elements_recording_box_is_within_the_budget() {
    let mut l = page(30.0);
    (l.elements[0].x, l.elements[0].y, l.elements[0].w, l.elements[0].h) = (-2000.0, -2000.0, 5000.0, 5000.0);
    let (b, k, [_, _, w, _]) = element_bounds(&l, l.elements[0].id, 1200.0).unwrap().unwrap();
    assert!(f64::from(b.width()) * f64::from(b.height()) <= MAX_PIXELS, "{}x{}", b.width(), b.height());
    assert!((w - 5000.0).abs() < 1.0 && k > 0.0, "{w} mm at {k}");
}
