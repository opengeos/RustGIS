//! Align and Distribute from the layout view: Shift+click picks elements, and the Format pane's
//! buttons and the element's menu act on them (#6545).

use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use std::cell::Cell;
use std::rc::Rc;

/// A blank layout of rectangles at the given (x, y, w, h), with their ids.
fn blank(app: &mut RustGisApp, at: &[(f64, f64, f64, f64)]) -> (usize, Vec<u32>) {
    app.run("layout.new", json!({"name": "Align", "template": "blank"})).unwrap();
    let ids = at
        .iter()
        .map(|&(x, y, w, h)| {
            let v = app.run("layout.addElement", json!({"kind": "rectangle", "x": x, "y": y, "w": w, "h": h})).unwrap();
            v["element"].as_u64().unwrap() as u32
        })
        .collect();
    (app.session.active_layout.unwrap(), ids)
}

fn xs(h: &egui_kittest::Harness<'_, RustGisApp>, li: usize, ids: &[u32]) -> Vec<f64> {
    ids.iter().map(|&i| h.state().session.project.layouts[li].element(i).unwrap().x).collect()
}

/// The Format pane's Align and Distribute buttons act on the picked elements: the page when one is
/// selected, the others when several are, and Distribute waits for three.
#[test]
fn the_align_buttons_act_on_the_picked_elements() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 0.0, 10.0, 10.0), (50.0, 20.0, 20.0, 10.0), (90.0, 40.0, 10.0, 10.0)]);
    let mut h = egui_kittest::Harness::builder().with_size(vec2(700.0, 260.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            let layout = app.session.project.layouts[li].clone();
            if let Some(id) = app.layout.selected {
                super::element_actions(app, ui, &layout, li, id);
            }
        },
        app,
    );
    let layout = h.state().session.project.layouts[li].clone();
    // One element: its Align row goes to the page; Distribute is greyed.
    h.state_mut().layout.selected = Some(ids[1]);
    h.run_steps(2);
    assert!(h.get_by_label("Distribute Horizontally").accesskit_node().is_disabled(), "one element isn't distributed");
    h.get_by_label("Align Left").click();
    h.run_steps(2);
    assert_eq!(xs(&h, li, &ids), [10.0, 0.0, 90.0], "alone, it went to the page's left edge");
    h.state_mut().run("edit.undo", json!({})).unwrap();

    // Two picked: the first is not distributed, but lined up with the other.
    h.state_mut().layout.selected = Some(ids[0]);
    h.state_mut().layout.toggle(ids[1], &layout);
    h.run_steps(2);
    assert!(h.get_by_label("Distribute Horizontally").accesskit_node().is_disabled(), "two aren't distributed");
    let undo = h.state().session.undo_depth();
    h.get_by_label("Align Right").click();
    h.run_steps(2);
    assert_eq!(xs(&h, li, &ids), [60.0, 50.0, 90.0], "the two lined up on their right edges (70), the third left alone");
    assert_eq!(h.state().session.undo_depth(), undo + 1, "one undo step");
    h.state_mut().run("edit.undo", json!({})).unwrap();

    // Three picked: Distribute spaces them.
    h.state_mut().layout.toggle(ids[2], &layout);
    h.run_steps(2);
    assert!(!h.get_by_label("Distribute Horizontally").accesskit_node().is_disabled());
    h.get_by_label("Distribute Horizontally").click();
    h.run_steps(2);
    // Widths 10, 20, 10 across 10..100: two gaps of 25.
    assert_eq!(xs(&h, li, &ids), [10.0, 45.0, 90.0]);
}

/// Distribute with a locked element among three leaves two that can move: the command refuses, and
/// the click says why instead of doing nothing.
#[test]
fn a_distribute_the_command_refuses_is_said() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 0.0, 10.0, 10.0), (50.0, 20.0, 20.0, 10.0), (90.0, 40.0, 10.0, 10.0)]);
    app.run("layout.update", json!({"layout": li, "element": ids[2], "locked": true})).unwrap();
    let layout = app.session.project.layouts[li].clone();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(700.0, 260.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            let layout = app.session.project.layouts[li].clone();
            if let Some(id) = app.layout.selected {
                super::element_actions(app, ui, &layout, li, id);
            }
        },
        app,
    );
    h.state_mut().layout.selected = Some(ids[0]);
    h.state_mut().layout.toggle(ids[1], &layout);
    h.state_mut().layout.toggle(ids[2], &layout);
    h.run_steps(2);
    let (mark, before) = (h.state().session.notice_mark(), h.state().session.undo_depth());
    h.get_by_label("Distribute Horizontally").click();
    h.run_steps(2);
    assert_eq!(h.state().session.undo_depth(), before, "nothing moved");
    let said: Vec<String> = h.state().session.notices_since(mark).iter().map(|n| n.text.clone()).collect();
    let shown = h.state().dialogs.error.clone();
    assert!(
        said.iter().any(|t| t.contains("three or more")) || shown.as_deref().is_some_and(|e| e.contains("three or more")),
        "the refusal is shown: notices {said:?}, error {shown:?}"
    );
}

/// Shift+click on the page picks a second element beside the first, and a plain click goes back
/// to one; a right-click on a picked element keeps them all.
#[test]
fn shift_click_picks_a_second_element_on_the_page() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 10.0, 30.0, 20.0), (80.0, 60.0, 30.0, 20.0)]);
    let layout = app.session.project.layouts[li].clone();
    let area = Rc::new(Cell::new(Rect::NOTHING));
    let shown = area.clone();
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            shown.set(ui.available_rect_before_wrap());
            super::show(app, ui);
        },
        app,
    );
    h.run_steps(3);
    let (page, s) = page_rect(&h.state().layout, area.get(), &layout);
    let centre = |i: usize| {
        let e = layout.element(ids[i]).unwrap();
        to_screen(page, s, (e.x + e.w / 2.0, e.y + e.h / 2.0))
    };
    let click = |h: &mut egui_kittest::Harness<'_, RustGisApp>, pos: Pos2, mods: Modifiers, button: PointerButton| {
        h.event_modifiers(Event::PointerMoved(pos), mods);
        h.step();
        h.event_modifiers(Event::PointerButton { pos, button, pressed: true, modifiers: mods }, mods);
        h.step();
        h.event_modifiers(Event::PointerButton { pos, button, pressed: false, modifiers: mods }, mods);
        h.run_steps(3);
    };
    let picked = |h: &egui_kittest::Harness<'_, RustGisApp>| {
        let l = &h.state().session.project.layouts[li];
        h.state().layout.picked(l)
    };
    click(&mut h, centre(0), Modifiers::NONE, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[0]]);
    click(&mut h, centre(1), Modifiers::SHIFT, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[0], ids[1]], "Shift+click added the second");
    // A right-click on a picked element makes it the selected one and keeps the other: its menu acts on
    // what is under the pointer, not on the first one picked.
    click(&mut h, centre(1), Modifiers::NONE, PointerButton::Secondary);
    assert_eq!(picked(&h), vec![ids[1], ids[0]]);
    assert_eq!(h.state().layout.selected, Some(ids[1]));
    h.get_by_label_contains("Delete Element").click();
    h.run_steps(3);
    let l = &h.state().session.project.layouts[li];
    assert!(l.element(ids[1]).is_none() && l.element(ids[0]).is_some(), "Delete took the element under the pointer");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(2);
    // A plain click on the selected one drops the other: it is not picked any more.
    click(&mut h, centre(0), Modifiers::NONE, PointerButton::Primary);
    click(&mut h, centre(1), Modifiers::SHIFT, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[0], ids[1]]);
    click(&mut h, centre(0), Modifiers::NONE, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[0]], "a click without Shift on the selected element drops the other pick");
    // A plain click on the second goes back to it alone.
    click(&mut h, centre(1), Modifiers::NONE, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[1]]);
    // Shift+click on empty page leaves the picks as they are.
    click(&mut h, centre(0), Modifiers::SHIFT, PointerButton::Primary);
    let bare = to_screen(page, s, (layout.width - 1.0, layout.height - 1.0));
    click(&mut h, bare, Modifiers::SHIFT, PointerButton::Primary);
    assert_eq!(picked(&h), vec![ids[1], ids[0]]);
}

/// `ui.layoutSelect` on the element already selected drops the picks beside it; one it refuses
/// leaves the selection and the picks as they were.
#[test]
fn ui_layout_select_drops_the_picks_only_when_it_selects() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 0.0, 10.0, 10.0), (50.0, 20.0, 10.0, 10.0)]);
    let layout = app.session.project.layouts[li].clone();
    app.layout.selected = Some(ids[0]);
    app.layout.toggle(ids[1], &layout);
    assert!(app.run("ui.layoutSelect", json!({"element": 9999})).is_err());
    assert_eq!(app.layout.picked(&layout), vec![ids[0], ids[1]], "a refused call changes nothing");
    app.run("ui.layoutSelect", json!({"element": ids[0]})).unwrap();
    assert_eq!(app.layout.picked(&layout), vec![ids[0]], "selecting the selected element drops the rest");
}

/// Double-clicking a map frame zooms it to the map view, but not with Shift: the two clicks of a
/// Shift+double-click pick and let go of what is under the pointer, so the selected frame is not it.
#[test]
fn shift_double_click_does_not_zoom_the_selected_map_frame() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(150.0, 20.0, 40.0, 30.0)]);
    let frame = app.run("layout.addFrame", json!({"x": 10, "y": 20, "w": 100, "h": 60})).unwrap()["element"].as_u64().unwrap() as u32;
    // A frame that shows the whole map, and a map view that is not that: a zoom to the view changes it.
    app.run("layout.frameZoom", json!({"element": frame, "to": "full"})).unwrap();
    let camera = &mut app.session.map_mut().camera;
    camera.res /= 8.0;
    let layout = app.session.project.layouts[li].clone();
    let area = Rc::new(Cell::new(Rect::NOTHING));
    let shown = area.clone();
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).with_step_dt(0.05).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                // The harness spreads a press and its release over frames; the second click must still count.
                ui.ctx().options_mut(|o| o.input_options.max_double_click_delay = 1.5);
                fonts = true;
                return;
            }
            shown.set(ui.available_rect_before_wrap());
            super::show(app, ui);
        },
        app,
    );
    h.run_steps(3);
    let (page, s) = page_rect(&h.state().layout, area.get(), &layout);
    let at = |id: u32| {
        let e = layout.element(id).unwrap();
        to_screen(page, s, (e.x + e.w / 2.0, e.y + e.h / 2.0))
    };
    let twice = |h: &mut egui_kittest::Harness<'_, RustGisApp>, pos: Pos2, mods: Modifiers| {
        h.event_modifiers(Event::PointerMoved(pos), mods);
        h.step();
        for _ in 0..2 {
            h.event_modifiers(Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: mods }, mods);
            h.event_modifiers(Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: mods }, mods);
            h.step();
        }
        h.run_steps(3);
    };
    let shown_frame =
        |h: &egui_kittest::Harness<'_, RustGisApp>| format!("{:?}", h.state().session.project.layouts[li].element(frame).unwrap().kind);
    let before = shown_frame(&h);
    // Control: a double-click on the frame does zoom it, so the gesture below is a real one.
    twice(&mut h, at(frame), Modifiers::NONE);
    let zoomed = shown_frame(&h);
    assert_ne!(zoomed, before, "a double-click on a map frame zooms it to the view");
    h.state_mut().run("edit.undo", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(shown_frame(&h), before);
    // Time passes, so the next two clicks are a double-click of their own and not the third of a triple.
    h.run_steps(60);
    // The frame selected, Shift+double-click on another element: the frame stays as it was.
    h.state_mut().layout.selected = Some(frame);
    twice(&mut h, at(ids[0]), Modifiers::SHIFT);
    assert_eq!(shown_frame(&h), before, "Shift+double-click elsewhere does not zoom the selected frame");
}

/// Undo can remove a picked element and the next `layout.addElement` reuse its id before a frame
/// runs: the new element is not one the user picked.
#[test]
fn an_undone_pick_does_not_attach_to_the_element_that_takes_its_id() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 0.0, 10.0, 10.0)]);
    let add = |app: &mut RustGisApp, x: u32| {
        app.run("layout.addElement", json!({"kind": "rectangle", "x": x, "y": 20, "w": 10, "h": 10})).unwrap()["element"].as_u64().unwrap()
            as u32
    };
    let second = add(&mut app, 50);
    app.layout.selected = Some(ids[0]);
    app.layout.toggle(second, &app.session.project.layouts[li].clone());
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(add(&mut app, 90), second, "the id is reused, as the review describes");
    let layout = app.session.project.layouts[li].clone();
    app.layout.keep(&layout);
    assert_eq!(app.layout.picked(&layout), vec![ids[0]], "the new element is not picked");
}

/// The same undo and add inside a script: the new element isn't picked, and the user's own Undo of
/// an Align keeps the picks.
#[test]
fn an_undo_inside_a_script_lets_go_of_the_picks_and_the_users_own_keeps_them() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(10.0, 0.0, 10.0, 10.0), (50.0, 20.0, 10.0, 10.0)]);
    let layout = app.session.project.layouts[li].clone();
    app.layout.select(Some(ids[0]));
    app.layout.toggle(ids[1], &layout);
    app.run("layout.align", json!({"elements": ids, "to": "left"})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(app.layout.picked(&app.session.project.layouts[li]), ids, "an undone Align leaves them picked");
    let text = "edit.undo {}\nlayout.addElement {\"kind\": \"rectangle\", \"x\": 90, \"y\": 40, \"w\": 10, \"h\": 10}";
    app.run("script.run", json!({"script": text})).unwrap();
    let now = app.session.project.layouts[li].clone();
    assert_eq!(now.element(ids[1]).map(|e| e.x), Some(90.0), "the new element has the removed one's id");
    app.layout.keep(&now);
    assert_eq!(app.layout.picked(&now), vec![ids[0]]);
}

/// The element menu's Align rows line up the picked elements, as one step to undo.
#[test]
fn the_menus_align_rows_act_on_the_picked_elements() {
    let mut app = RustGisApp::with_sample();
    let (li, ids) = blank(&mut app, &[(150.0, 20.0, 30.0, 20.0), (180.0, 100.0, 30.0, 20.0)]);
    let layout = app.session.project.layouts[li].clone();
    app.layout.select(Some(ids[0]));
    app.layout.toggle(ids[1], &layout);
    let area = Rc::new(Cell::new(Rect::NOTHING));
    let shown = area.clone();
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1000.0, 760.0)).build_ui_state(
        move |ui, app: &mut RustGisApp| {
            if !fonts {
                crate::theme::install_fonts(ui.ctx(), &[], None);
                fonts = true;
                return;
            }
            shown.set(ui.available_rect_before_wrap());
            super::show(app, ui);
        },
        app,
    );
    h.run_steps(3);
    let (page, s) = page_rect(&h.state().layout, area.get(), &layout);
    let e = layout.element(ids[1]).unwrap();
    let pos = to_screen(page, s, (e.x + e.w / 2.0, e.y + e.h / 2.0));
    let depth = h.state().session.undo_depth();
    h.event(Event::PointerMoved(pos));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(5);
    h.get_by_label("Align").click();
    h.run_steps(5);
    h.get_by_label("Align Left").click();
    h.run_steps(5);
    assert_eq!(xs(&h, li, &ids), [150.0, 150.0]);
    assert_eq!(h.state().session.undo_depth(), depth + 1, "one undo step");
}
