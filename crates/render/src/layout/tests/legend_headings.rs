//! A legend's headings (#5196): each over a block of the layers and classes it names, in the map's
//! order within it; what none names first; blocks kept whole in a column when they fit in one.

use super::*;
use rustgis_map::layout::LegendHeading;

/// A heading `text` over `classes` of the layer `layer` and the `layers` named.
fn heading(text: &str, layers: &[&str], (layer, classes): (&str, &[&str])) -> LegendHeading {
    let mut h = LegendHeading { text: text.into(), layers: layers.iter().map(|l| l.to_string()).collect(), ..Default::default() };
    if !classes.is_empty() {
        h.classes.insert(layer.into(), classes.iter().map(|c| c.to_string()).collect());
    }
    h
}

/// The rows of `map`'s legend under `headings`, as `# <heading>`, `head <name>` and class labels,
/// and what the headings name that no row under them shows.
fn rows_of(map: &Map, o: &LegendOptions, headings: &[LegendHeading]) -> (Vec<String>, Vec<String>) {
    let (rows, _, unshown) = legend_rows_headed(map, None, o, headings);
    let rows = rows
        .iter()
        .map(|r| match r {
            LegendRow::Heading(h) => format!("# {h}"),
            LegendRow::Head(name) => format!("head {name}"),
            LegendRow::Class(_, e) => e.label.clone(),
            _ => "other".into(),
        })
        .collect();
    (rows, unshown)
}

/// The issue's case: two headings over four classes of one layer, given out of the map's order,
/// draw two blocks, each under its heading, the classes in the map's order within it; a heading is
/// bold, a little larger than a layer's name.
#[test]
fn a_legend_draws_each_heading_over_its_block_in_the_maps_order() {
    // Four classes, c0 to c3, and the fallback row left out.
    let map = rows_map(6);
    let o = LegendOptions { hide_other: true, ..opts(true) };
    let headings = [heading("Cenozoic", &[], ("pts", &["c2", "c0"])), heading("Mesozoic", &[], ("PTS", &["c3", "c1"]))];
    LINES_DRAWN.set(Some(Vec::new()));
    let mut pm = Pixmap::new(600, 600).unwrap();
    crate::canvas::with_canvas(&mut pm, |c| {
        let r = Rect::from_xywh(0.0, 0.0, 600.0, 600.0).unwrap();
        legend_headed(c, r, &map, (("Legend", ""), 1, LegendFit::Manual, &headings), None, o, INK, 1.0);
    });
    let lines = LINES_DRAWN.take().unwrap_or_default();
    let texts: Vec<&str> = lines.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(texts, ["Legend", "Cenozoic", "pts", "c0", "c2", "Mesozoic", "pts", "c1", "c3"]);
    let px = |s: &str| lines.iter().find(|(t, _)| t == s).map_or(0.0, |l| l.1);
    assert!((px("Cenozoic") - px("pts") * LEGEND_HEADING_PT / LEGEND_NAME_PT).abs() < 1e-4, "{lines:?}");
    // Each heading's row is taller than a row, so the blocks stand apart.
    let (rows, ..) = legend_rows_headed(&map, None, &o, &headings);
    let sides = symbol_sides(&rows, 1e6);
    let sizes = RowSizes::of(&rows, &sides, 1.0, o.look());
    assert_eq!(Measured::new(&rows, &sides, &sizes).heights.first().copied(), Some(LEGEND_ROW * LEGEND_TITLE_ROWS));
    assert!(rows_of(&map, &o, &headings).1.is_empty());
}

/// A legend without headings lists and draws its rows as before: the same lines, at the same sizes
/// and places, as the drawing gave them before headings were added (taken from it).
#[test]
fn a_legend_without_headings_draws_as_before() {
    let map = rows_map(6);
    let (rows, unshown) = rows_of(&map, &opts(true), &[]);
    assert_eq!((rows, unshown.len()), (vec!["head pts".to_string(), "c0".into(), "c1".into(), "c2".into(), "c3".into(), "c99".into()], 0));
    LINES_AT.set(Some(Vec::new()));
    let mut pm = Pixmap::new(300, 300).unwrap();
    crate::canvas::with_canvas(&mut pm, |c| {
        let r = Rect::from_xywh(0.0, 0.0, 300.0, 300.0).unwrap();
        legend_headed(c, r, &map, (("Legend", ""), 2, LegendFit::Manual, &[]), None, opts(true), INK, 1.0);
    });
    let at = |t: &str, x: f32, y: f32, px: f32| (t.to_string(), x, y, px);
    let drawn: Vec<_> =
        LINES_AT.take().unwrap_or_default().into_iter().map(|(t, x, y, px)| at(&t, round(x), round(y), round(px))).collect();
    let expected = EXPECTED_AS_BEFORE;
    assert_eq!(drawn, expected.map(|(t, x, y, px)| at(t, x, y, px)), "{drawn:?}");
}

/// `v` to two decimals, so a drawing's places compare exactly.
fn round(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

/// What [`a_legend_without_headings_draws_as_before`] drew before headings were added.
const EXPECTED_AS_BEFORE: [(&str, f32, f32, f32); 7] = [
    ("Legend", 0.0, 7.5, 15.96),
    ("pts", 0.0, 27.0, 11.97),
    ("c0", 28.0, 42.0, 11.31),
    ("c1", 28.0, 57.0, 11.31),
    ("c2", 79.41, 27.0, 11.31),
    ("c3", 79.41, 42.0, 11.31),
    ("c99", 79.41, 57.0, 11.31),
];

/// What no heading names keeps its place before the first; a class named goes under its heading
/// over the one naming its layer; a heading with nothing under it is left out, and what a heading
/// names that the legend doesn't show under it is said, never dropped unsaid.
#[test]
fn headings_keep_the_rest_first_and_say_what_they_cannot_show() {
    let map = rows_map(6);
    let o = opts(true);
    let (rows, unshown) = rows_of(&map, &o, &[heading("Late", &[], ("pts", &["c1"]))]);
    assert_eq!((rows, unshown.len()), (["head pts", "c0", "c2", "c3", "c99", "# Late", "head pts", "c1"].map(String::from).to_vec(), 0));
    // The class's heading over its layer's, whichever comes first.
    let both = [heading("All", &["PTS"], ("", &[])), heading("One", &[], ("pts", &["c0"]))];
    assert_eq!(rows_of(&map, &o, &both).0, ["# All", "head pts", "c1", "c2", "c3", "c99", "# One", "head pts", "c0"]);
    // Without names, no layer's name over its classes in either block.
    assert_eq!(rows_of(&map, &opts(false), &both).0, ["# All", "c1", "c2", "c3", "c99", "# One", "c0"]);
    // A layer the map hasn't, a class the layer doesn't list or the legend hides, and a layer an
    // earlier heading takes: the heading with nothing under it goes, and each is said.
    let mut hidden = rustgis_map::layout::HiddenClasses::default();
    hidden.by_layer.insert("pts".into(), ["c2".to_string()].into());
    let o = LegendOptions { hidden_classes: &hidden, ..opts(true) };
    let lost = [
        heading("Gone", &["roads", "pts"], ("pts", &["c2", "c9"])),
        heading("Taken", &[], ("pts", &["c0"])),
        heading("Again", &["pts"], ("", &[])),
    ];
    let (rows, unshown) = rows_of(&map, &o, &lost);
    assert_eq!(rows, ["# Gone", "head pts", "c1", "c3", "c99", "# Taken", "head pts", "c0"]);
    assert_eq!(
        unshown,
        ["\"Gone\": layer 'roads'", "\"Gone\": class 'c2' of 'pts'", "\"Gone\": class 'c9' of 'pts'", "\"Again\": layer 'pts'"]
    );
}

/// Blocks are laid in columns as rows are: a block that fits in a column isn't split, though the
/// rows would balance better split; one taller than a column flows on, its heading kept with the
/// first entry under it.
#[test]
fn a_block_stays_whole_in_a_column_unless_taller_than_one() {
    let map = rows_map(6);
    let o = LegendOptions { hide_other: true, ..opts(true) };
    let headings = [heading("A", &[], ("pts", &["c0"])), heading("B", &[], ("pts", &["c1", "c2", "c3"]))];
    let (rows, ..) = legend_rows_headed(&map, None, &o, &headings);
    let sides = symbol_sides(&rows, 1e6);
    let sizes = RowSizes::of(&rows, &sides, 1.0, o.look());
    let m = Measured::new(&rows, &sides, &sizes);
    // # A, pts, c0 | # B, pts, c1, c2, c3: not # B at the foot of the first column.
    assert_eq!(balanced(m, 2).0, [0, 3]);
    // In columns too short for block B, it flows on: its heading stays with its layer's name and
    // first class.
    let (starts, fits) = flow(m, 3, LEGEND_ROW * 3.5);
    assert_eq!((starts, fits), (vec![0, 3, 6], true));
}
