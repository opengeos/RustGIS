//! Which labels a scale bar keeps when they don't all fit (#3490).

use super::*;

/// The labels' spans of a bar whose divisions are 10 apart, each label `widths[j]` wide and
/// centred on its division.
fn spans(widths: &[f32]) -> Vec<(f32, f32)> {
    widths.iter().enumerate().map(|(j, w)| (10.0 * j as f32 - w / 2.0, 10.0 * j as f32 + w / 2.0)).collect()
}

/// What [`scale_bar_kept`] keeps of `n` labels all `w` wide, with `before` divisions before zero.
fn even(n: usize, w: f32, before: usize) -> Vec<usize> {
    scale_bar_kept(&spans(&vec![w; n]), before, 1.0)
}

#[test]
fn a_scale_bar_keeps_every_label_that_fits() {
    assert_eq!(even(5, 8.0, 0), [0, 1, 2, 3, 4]);
    assert_eq!(even(2, 8.0, 0), [0, 1]);
}

/// The case of the issue: the third label clears its neighbours but the fourth would touch the
/// last, so every second one is labelled rather than all but the fourth.
#[test]
fn a_scale_bar_with_one_label_too_close_labels_every_second_division() {
    assert_eq!(scale_bar_kept(&spans(&[2.0, 7.0, 7.0, 7.0, 16.0]), 0, 1.0), [0, 2, 4]);
}

#[test]
fn a_scale_bar_with_no_room_for_a_step_widens_it() {
    assert_eq!(even(5, 25.0, 0), [0, 4], "every second one still touches");
    assert_eq!(even(11, 15.0, 0), [0, 2, 4, 6, 8, 10]);
    assert_eq!(even(11, 35.0, 0), [0, 5, 10]);
    assert_eq!(even(7 + 1, 15.0, 0), [0, 7], "seven divisions have no even step between");
    assert_eq!(even(7, 25.0, 0), [0, 3, 6]);
}

/// The ends are drawn even where they touch each other, which the bar says ([`BarLayout::cramped`]).
#[test]
fn a_scale_bar_always_keeps_its_ends() {
    assert_eq!(even(5, 90.0, 0), [0, 4]);
    assert_eq!(even(2, 90.0, 0), [0, 1]);
}

/// With divisions before zero the step counts from zero, and the first label is kept.
#[test]
fn a_scale_bars_step_counts_from_zero() {
    // -2 -1 0 1 2 3 4
    assert_eq!(even(7, 15.0, 2), [0, 2, 4, 6]);
    // -1 touches 0, which every step keeps: only the ends are left.
    assert_eq!(scale_bar_kept(&spans(&[14.0, 14.0, 4.0, 4.0, 4.0, 4.0]), 1, 1.0), [0, 5]);
}

/// Over widths, text sizes, divisions and faces, the labels a bar places, read back from where
/// they stand along it, are its ends and, between them, every `step`th division from zero.
#[test]
fn a_scale_bar_draws_evenly_spaced_labels() {
    let mut faces = vec![text::Face::default()];
    if crate::fonts::serif_available() {
        let mut serif = ElementKind::scale_bar(0);
        if let ElementKind::ScaleBar { font, .. } = &mut serif {
            *font = rustgis_map::layout::FontFamily::Serif;
        }
        faces.push(BarOptions::of(&serif).unwrap().face);
    }
    for face in faces {
        for (divisions, before) in [(4, 0), (6, 0), (7, 0), (10, 0), (4, 2), (6, 1)] {
            for text_size in [8.0, 16.0, 40.0] {
                for w in (60..500).step_by(11) {
                    let bar = BarOptions { divisions, divisions_before_zero: before, text_size, face, ..BarOptions::default() };
                    let r = Rect::from_xywh(0.0, 0.0, w as f32, 400.0).unwrap();
                    let Some(b) = bar_layout(r, 100.0, &bar, 1.0, false) else { continue };
                    let seg = b.len / b.divs as f32;
                    let at: Vec<usize> = b.labels.iter().map(|(x, _)| ((x - b.x0) / seg).round() as usize).collect();
                    let after = b.divs - b.before;
                    let stepped = (1..=after).filter(|s| after % s == 0).any(|s| {
                        let step: Vec<usize> = (0..=b.divs).filter(|&j| j == 0 || j == b.divs || j.abs_diff(b.before) % s == 0).collect();
                        at == step
                    });
                    assert!(stepped || at == [0, b.divs], "{divisions}+{before} at {text_size} pt in {w} px: {at:?}");
                }
            }
        }
    }
}
