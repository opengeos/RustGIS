//! The elements picked together with Shift+click, for Align and Distribute (#6545).
//!
//! `selected` stays the one element the Format pane, the handles, the arrow keys and Delete act on.
//! The others ride beside it in `also`, valid only while `selected` is the element they were picked
//! with, in the layout they were picked in. Selecting without Shift ([`LayoutView::select`]), another
//! element becoming the selected one, or another layout (whose elements may have the same ids) leaves
//! them behind, and [`LayoutView::keep`] drops them at the next frame, so they never come back.

use super::LayoutView;
use rustgis_engine::map::layout::Layout;

impl LayoutView {
    /// Forgets the extra picks once `selected` is not the element they were picked with, or the
    /// layout shown is not the one they were picked in (ids are per layout).
    pub(crate) fn keep(&mut self, layout: &Layout) {
        if self.also_for != self.selected || self.also_in != Some(layout.instance_id()) {
            self.also.clear();
            self.also_for = self.selected;
            self.also_in = Some(layout.instance_id());
        }
        // Gone from the layout (deleted, undone): an element added later with that id isn't one of them.
        self.also.retain(|&id| layout.element(id).is_some());
    }

    /// After the user's Undo or Redo, before anything else runs: the picks still in the layout stay,
    /// as an undone Align leaves them. One that is gone is let go now, as the next element added
    /// takes its id.
    pub(crate) fn kept_by_undo(&mut self, layout: Option<&Layout>, history_moves: u64) {
        if let Some(layout) = layout {
            self.keep(layout);
            self.also_at = history_moves;
        }
    }

    /// Selects `id` (or nothing) on its own: a click without Shift, a `ui.layoutSelect`. Even the
    /// element already selected, which leaves the picks beside it.
    pub(crate) fn select(&mut self, id: Option<u32>) {
        self.selected = id;
        self.forget_picks();
    }

    /// Lets go of every pick but the selected element.
    pub(crate) fn forget_picks(&mut self) {
        self.also.clear();
        self.also_for = self.selected;
    }

    /// A right-click on one of the picked elements: it becomes the selected one, so the menu acts on
    /// what is under the pointer, and the rest stay picked beside it.
    pub(crate) fn promote(&mut self, id: u32, layout: &Layout) {
        self.keep(layout);
        let mut all = self.picked(layout);
        if let Some(at) = all.iter().position(|&i| i == id) {
            all.swap(0, at);
            self.selected = Some(id);
            self.also = all.into_iter().skip(1).collect();
            self.also_for = self.selected;
        }
    }

    /// Every element picked, the selected one first: the ones a command of the layout acts on.
    pub(crate) fn picked(&self, layout: &Layout) -> Vec<u32> {
        let Some(first) = self.selected.filter(|&id| layout.element(id).is_some()) else { return Vec::new() };
        let mut all = vec![first];
        if self.also_for == self.selected && self.also_in == Some(layout.instance_id()) {
            for &id in &self.also {
                if !all.contains(&id) && layout.element(id).is_some() {
                    all.push(id);
                }
            }
        }
        all
    }

    /// Shift+click on element `id`: picks it with the others, or lets it go if it was picked (the
    /// next one then becomes the selected element).
    pub(crate) fn toggle(&mut self, id: u32, layout: &Layout) {
        self.keep(layout);
        let mut all = self.picked(layout);
        match all.iter().position(|&i| i == id) {
            Some(at) => {
                all.remove(at);
            }
            None => all.push(id),
        }
        self.selected = all.first().copied();
        self.also = all.into_iter().skip(1).collect();
        self.also_for = self.selected;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RustGisApp;
    use serde_json::json;

    /// A layout of four rectangles with ids, as the page would have them.
    fn four() -> (Layout, [u32; 4]) {
        let mut app = RustGisApp::with_sample();
        app.run("layout.new", json!({"name": "P", "template": "blank"})).unwrap();
        let mut ids = [0; 4];
        for (i, id) in ids.iter_mut().enumerate() {
            let at = i as f64 * 20.0;
            let v = app.run("layout.addElement", json!({"kind": "rectangle", "x": at, "y": at, "w": 10.0, "h": 10.0})).unwrap();
            *id = v["element"].as_u64().unwrap() as u32;
        }
        (app.session.project.layouts[app.session.active_layout.unwrap()].clone(), ids)
    }

    /// Every way the picked set can change, in one table: what is picked after each step.
    #[test]
    fn shift_click_picks_and_lets_go_and_any_other_selection_forgets() {
        let (layout, [a, b, c, d]) = four();
        let mut v = LayoutView::default();
        // Nothing selected: the first Shift+click selects, the next ones add.
        assert!(v.picked(&layout).is_empty());
        v.toggle(a, &layout);
        assert_eq!((v.selected, v.picked(&layout)), (Some(a), vec![a]));
        v.toggle(b, &layout);
        v.toggle(c, &layout);
        assert_eq!((v.selected, v.picked(&layout)), (Some(a), vec![a, b, c]));
        // Again on one picked: it lets go, the selected one stays.
        v.toggle(b, &layout);
        assert_eq!(v.picked(&layout), vec![a, c]);
        // Again on the selected one: the next becomes the selected one, the Format pane follows it.
        v.toggle(a, &layout);
        assert_eq!((v.selected, v.picked(&layout)), (Some(c), vec![c]));
        // A plain selection of another element, even back to one picked before, leaves the rest behind.
        v.toggle(a, &layout);
        v.toggle(b, &layout);
        v.selected = Some(d);
        v.keep(&layout);
        assert_eq!(v.picked(&layout), vec![d]);
        v.selected = Some(c);
        v.keep(&layout);
        assert_eq!(v.picked(&layout), vec![c], "what was picked with c earlier does not come back");
        // Selecting the element already selected, without Shift, drops the rest too.
        v.select(Some(a));
        v.toggle(b, &layout);
        assert_eq!(v.picked(&layout), vec![a, b]);
        v.select(Some(a));
        assert_eq!(v.picked(&layout), vec![a]);
        // A right-click on a picked one makes it the selected one and keeps the rest.
        v.toggle(b, &layout);
        v.toggle(c, &layout);
        v.promote(c, &layout);
        assert_eq!((v.selected, v.picked(&layout)), (Some(c), vec![c, b, a]));
        // And on one that is not picked, nothing changes here (the click selects it alone).
        v.promote(d, &layout);
        assert_eq!(v.picked(&layout), vec![c, b, a]);
        // Nothing selected: nothing picked, and no leftovers.
        v.toggle(a, &layout);
        v.selected = None;
        v.keep(&layout);
        assert!(v.picked(&layout).is_empty());
        v.selected = Some(a);
        assert_eq!(v.picked(&layout), vec![a]);
    }

    /// Another layout has elements with the same ids: the picks do not follow the selection there.
    #[test]
    fn picks_do_not_follow_the_selection_into_another_layout() {
        let mut app = RustGisApp::with_sample();
        let mut shown = Vec::new();
        for name in ["A", "B"] {
            app.run("layout.new", json!({"name": name, "template": "blank"})).unwrap();
            for i in 0..2 {
                app.run("layout.addElement", json!({"kind": "rectangle", "x": i as f64 * 20.0, "y": 0.0, "w": 10.0, "h": 10.0})).unwrap();
            }
            shown.push(app.session.project.layouts[app.session.active_layout.unwrap()].clone());
        }
        let (a, b) = (&shown[0], &shown[1]);
        let ids: Vec<u32> = a.elements.iter().map(|e| e.id).collect();
        assert_eq!(ids, b.elements.iter().map(|e| e.id).collect::<Vec<_>>(), "both layouts number their elements alike");
        let mut v = LayoutView::default();
        v.toggle(ids[0], a);
        v.toggle(ids[1], a);
        assert_eq!(v.picked(a), ids);
        // Shown the other layout, with the same element still selected: only it counts.
        assert_eq!(v.picked(b), vec![ids[0]]);
        v.keep(b);
        v.keep(a);
        assert_eq!(v.picked(a), vec![ids[0]], "and back in the first, the others were forgotten");
    }

    /// An element gone from the layout (deleted, or another layout shown) is not acted on.
    #[test]
    fn a_picked_element_that_is_gone_is_left_out() {
        let (mut layout, [a, b, c, _]) = four();
        let mut v = LayoutView::default();
        v.toggle(a, &layout);
        v.toggle(b, &layout);
        v.toggle(c, &layout);
        layout.elements.retain(|e| e.id != b);
        assert_eq!(v.picked(&layout), vec![a, c]);
        layout.elements.retain(|e| e.id != a);
        assert!(v.picked(&layout).is_empty(), "the selected one is gone: nothing is picked");
    }
}
