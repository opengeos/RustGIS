//! Aligning and distributing elements on the page (#6545).

use std::collections::BTreeSet;

use super::*;

/// `elements`: element ids or names, each counted once.
fn chosen(l: &Layout, p: &Value) -> Result<Vec<u32>, String> {
    let list = p.get("elements").and_then(Value::as_array).ok_or("elements is required: a list of element ids or names")?;
    // Each name costs a look at every element, so a list longer than the layout is hostile, not a selection.
    if list.len() > l.elements.len() {
        return Err(format!("elements lists {} entries, more than the layout's {} elements", list.len(), l.elements.len()));
    }
    if list.is_empty() {
        return Err("elements is empty: give the elements to work on".into());
    }
    let mut ids = BTreeSet::new();
    for v in list {
        let id = match v {
            Value::String(name) => element_named(l, name)?,
            v => v.as_u64().and_then(|n| u32::try_from(n).ok()).ok_or("elements holds ids or names")?,
        };
        if l.element(id).is_none() {
            return Err(format!("no element {id}"));
        }
        ids.insert(id);
    }
    Ok(ids.into_iter().collect())
}

/// Why a command doesn't move an element, whether it still marks the edge the others line up with,
/// and whether it goes where its frame goes anyway, so "left in place" would be false of it.
struct Pin {
    why: &'static str,
    marks: bool,
    follows: bool,
}

/// Why a command leaves the element where it is, if it does, and whether it still marks the edge
/// the others line up with: only a locked element does. One that goes with its frame or is drawn
/// where its frame's map shows a place isn't where its own box says.
fn pinned(l: &Layout, id: u32) -> Option<Pin> {
    let e = l.element(id)?;
    if matches!(&e.kind, ElementKind::Profile(p) if !l.is_free_profile(p)) {
        Some(Pin { why: "it is placed by its frame and goes with it", marks: false, follows: true })
    } else if e.anchor.is_some() {
        Some(Pin { why: "it is drawn where its frame's map shows a place", marks: false, follows: true })
    } else if e.locked {
        Some(Pin { why: "it is locked", marks: true, follows: false })
    } else {
        None
    }
}

/// A text option: `None` when left out or null, an error when it isn't text.
fn text_option<'a>(p: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} is text")),
    }
}

/// The turned box of an element as (x, y, w, h), or its place along an axis: (start, size).
fn along(l: &Layout, id: u32, vertical: bool) -> (f64, f64) {
    let (x, y, w, h) = l.element(id).map_or((0.0, 0.0, 0.0, 0.0), |e| e.bounds());
    if vertical { (y, h) } else { (x, w) }
}

/// Moves each element by its (id, shift) along the axis, puts profiles back beside their frames,
/// and says the elements left out and the ones that now run off the page. Nothing moved is no step
/// to undo.
fn apply(
    s: &mut Session,
    li: usize,
    command: &str,
    vertical: bool,
    shifts: &[(u32, f64)],
    kept: &[(u32, &'static str, bool)],
) -> CmdResult {
    let maps = &s.project.maps;
    let l = s.project.layouts.get_mut(li).ok_or("open a layout first")?;
    let before: Vec<(f64, f64)> = l.elements.iter().map(|e| (e.x, e.y)).collect();
    let off_before = rustgis_render::layout::elements_off_page_placed(l, maps);
    // Every new place is checked first, so a refused call moves nothing: the range `layout.update` keeps x and y in.
    // A shift the loop below skips as nothing isn't checked for range, but one that isn't a number is refused whatever its size.
    for &(id, by) in shifts.iter().filter(|(_, by)| !by.is_finite() || by.abs() > 1e-9) {
        let at = l.element(id).map_or(0.0, |e| if vertical { e.y } else { e.x });
        if !by.is_finite() || !(-5000.0..=5000.0).contains(&(at + by)) {
            let name = l.element(id).map_or("", |e| e.name.as_str());
            return Err(format!("{command} would take '{name}' outside -5000 to 5000 mm: choose elements that lie closer together"));
        }
    }
    for &(id, by) in shifts.iter().filter(|(_, by)| by.abs() > 1e-9) {
        if let Some(e) = l.element_mut(id) {
            if vertical { e.y += by } else { e.x += by }
        }
    }
    // Only after a move: a refit with nothing moved could resize a profile under a "moved nothing" answer.
    if shifts.iter().any(|(_, by)| by.abs() > 1e-9) {
        l.fit_profiles();
    }
    // Every element whose place changed, a profile that went with its frame too.
    let moved: Vec<Value> = l
        .elements
        .iter()
        .zip(&before)
        .filter(|(e, at)| (e.x, e.y) != **at)
        .map(|(e, _)| json!({"element": e.id, "x": e.x, "y": e.y}))
        .collect();
    // What runs off the page now and didn't, or ran off differently, before (#3389, #4013), as `layout.update` says it.
    let off: Vec<_> = rustgis_render::layout::elements_off_page_placed(l, maps)
        .into_iter()
        .filter(|now| !off_before.iter().any(|was| was.id == now.id && same_off_page(now, was)))
        .collect();
    // One that goes where its frame goes isn't "left in place": the two are said apart.
    let mut said = Vec::new();
    for (follows, what) in [(false, "left in place"), (true, "not moved on their own and go with their frame")] {
        let group: Vec<_> = kept.iter().filter(|(_, _, f)| *f == follows).collect();
        let names: Vec<String> =
            group.iter().take(5).map(|(id, why, _)| format!("'{}' ({why})", l.element(*id).map_or("", |e| e.name.as_str()))).collect();
        let more = if group.len() > 5 { ", …" } else { "" };
        if !group.is_empty() {
            said.push(format!("{command}: {} element(s) {what}: {}{more}", group.len(), names.join(", ")));
        }
    }
    for text in said {
        s.warn(text);
    }
    say_off_pages(s, &off);
    if moved.is_empty() {
        s.request_only = true;
    }
    Ok(json!({"moved": moved, "kept": kept.iter().map(|(id, why, _)| json!({"element": id, "why": why})).collect::<Vec<_>>()}))
}

pub(in crate::cmd::layout) fn align(s: &mut Session, p: &Value) -> CmdResult {
    let li = index(s, p)?;
    let (vertical, at) = match ps(p, "to") {
        Some("left") => (false, 0.0),
        Some("centerH") => (false, 0.5),
        Some("right") => (false, 1.0),
        Some("top") => (true, 0.0),
        Some("middle") => (true, 0.5),
        Some("bottom") => (true, 1.0),
        _ => return Err("to is left, centerH, right, top, middle or bottom".into()),
    };
    let l = s.project.layouts.get(li).ok_or("open a layout first")?;
    let ids = chosen(l, p)?;
    let page = match text_option(p, "relativeTo")? {
        None | Some("selection") => false,
        Some("page") => true,
        Some(_) => return Err("relativeTo is selection or page".into()),
    };
    if !page && ids.len() < 2 {
        return Err("give two or more elements, or \"relativeTo\": \"page\"".into());
    }
    // A locked element still marks where the others line up.
    let marks: Vec<u32> = ids.iter().copied().filter(|&id| pinned(l, id).is_none_or(|p| p.marks)).collect();
    let (lo, hi) = if page {
        (0.0, if vertical { l.height } else { l.width })
    } else {
        let spans = marks.iter().map(|&id| along(l, id, vertical));
        (spans.clone().map(|(a, _)| a).fold(f64::INFINITY, f64::min), spans.map(|(a, n)| a + n).fold(f64::NEG_INFINITY, f64::max))
    };
    let line = lo + (hi - lo) * at;
    let (mut shifts, mut kept) = (Vec::new(), Vec::new());
    for id in ids {
        match pinned(l, id) {
            Some(p) => kept.push((id, p.why, p.follows)),
            None => {
                let (start, size) = along(l, id, vertical);
                shifts.push((id, line - at * size - start));
            }
        }
    }
    apply(s, li, "layout.align", vertical, &shifts, &kept)
}

pub(in crate::cmd::layout) fn distribute(s: &mut Session, p: &Value) -> CmdResult {
    let li = index(s, p)?;
    let vertical = match ps(p, "axis") {
        Some("horizontal") => false,
        Some("vertical") => true,
        _ => return Err("axis is horizontal or vertical".into()),
    };
    let centers = match text_option(p, "by")? {
        None | Some("gaps") => false,
        Some("centers") => true,
        Some(_) => return Err("by is gaps or centers".into()),
    };
    let l = s.project.layouts.get(li).ok_or("open a layout first")?;
    // An element that stays would leave the others unevenly spaced, so it is left out of the row.
    let (mut row, mut kept) = (Vec::new(), Vec::new());
    for id in chosen(l, p)? {
        match pinned(l, id) {
            Some(p) => kept.push((id, p.why, p.follows)),
            None => row.push((id, along(l, id, vertical))),
        }
    }
    if row.len() < 3 {
        return Err(format!("distributing needs three or more elements that can move; {} can", row.len()));
    }
    // By centre when the centres are spaced, so the row's ends are the boxes whose centres are furthest apart.
    let key = |at: (f64, f64)| if centers { at.0 + at.1 / 2.0 } else { at.0 };
    row.sort_by(|a, b| key(a.1).total_cmp(&key(b.1)).then(a.0.cmp(&b.0)));
    let [(_, (first, first_size)), .., (_, (last, last_size))] = row.as_slice() else {
        return Err("distributing needs three or more elements that can move".into());
    };
    let (first, first_size, last, last_size) = (*first, *first_size, *last, *last_size);
    let steps = (row.len() - 1) as f64;
    let mut shifts = Vec::new();
    if centers {
        let (c0, c1) = (first + first_size / 2.0, last + last_size / 2.0);
        for (i, &(id, (start, size))) in row.iter().enumerate() {
            shifts.push((id, c0 + (c1 - c0) * i as f64 / steps - size / 2.0 - start));
        }
    } else {
        // The row ends at the furthest edge, so a wide box that starts early doesn't end it short.
        let end = row.iter().map(|(_, (start, size))| start + size).fold(f64::NEG_INFINITY, f64::max);
        let gap = (end - first - row.iter().map(|(_, (_, size))| size).sum::<f64>()) / steps;
        // Boxes wider together than the row they span would overlap: that is no distribution.
        if gap < -1e-9 {
            return Err(format!("the {} elements are wider together than the row they span, so no gap fits", row.len()));
        }
        let mut next = first;
        for &(id, (start, size)) in &row {
            shifts.push((id, next - start));
            next += size + gap;
        }
    }
    apply(s, li, "layout.distribute", vertical, &shifts, &kept)
}
