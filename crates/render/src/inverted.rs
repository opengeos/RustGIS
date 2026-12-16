//! Polygons filled outside ([`rustgis_map::Layer::inverted`], #882 piece 8d): each class's polygons
//! cut out of a frame reaching past the view, the rest drawn with the class's symbol.
//!
//! A class is drawn as one polygon: the frame, then every ring of the class's polygons that reach
//! into it. Polygons fill by the even-odd rule ([`crate::Ctx::polygon_path`]), so what lies inside
//! the frame and outside every polygon is filled, as is a polygon's hole and where two polygons of
//! the class overlap, as QGIS 4.4 draws it without merging; merged first
//! ([`rustgis_map::Layer::merged`]), the rings are the merge's, which don't overlap. The rings are
//! each stroked with the class's outline, so the outlines follow every feature, or the merged
//! edges. The frame's own outline lies past the view.

use rustgis_data::{Coord, Extent, Geometry};

/// What a class's outside fill copies a vertex for: its place.
pub(crate) const BYTES_PER_VERTEX: u64 = 16;

/// What it copies a ring for besides its vertices, counted as vertices: the ring's own list and
/// its allocation's bookkeeping, about 48 bytes.
const VERTICES_PER_RING: usize = 3;

/// Each class's fill outside its polygons, in the order the classes are drawn.
pub(crate) struct Inverted {
    /// A class's polygon: the frame and the class's rings.
    pub(crate) shapes: Vec<Geometry>,
    /// The row each shape is drawn as (one of its class's, for its style), in the classes' order.
    pub(crate) hosts: Vec<usize>,
}

/// The classes' fills outside the polygons `drawn` (those of `rows`, with their `extents`), each
/// row in the class `class` gives it: a layer without classes (`classes` false) is filled even
/// where none of its polygons is in `view`, as QGIS fills it; a class of a layer with classes only
/// where one of its polygons is in `view`. The fill reaches `frame`, past the view. `Err` with the
/// vertices it would copy (each ring counted as [`VERTICES_PER_RING`] more) when they are more
/// than `room`.
pub(crate) fn invert(
    drawn: &[Option<&Geometry>],
    extents: &[Extent],
    rows: &[bool],
    class: impl Fn(usize) -> Option<usize>,
    classes: bool,
    frame: Extent,
    view: Extent,
    room: usize,
) -> Result<Inverted, usize> {
    struct Class {
        host: usize,
        shown: bool,
        rows: Vec<usize>,
    }
    let polygons = |r: usize| match drawn.get(r) {
        Some(Some(Geometry::Polygon(parts))) if rows.get(r) == Some(&true) => Some(parts),
        _ => None,
    };
    let extent =
        |r: usize| extents.get(r).copied().unwrap_or_else(|| drawn.get(r).copied().flatten().map_or(Extent::EMPTY, Geometry::extent));
    // Classes in their order (a row of no class first, `<all other values>` last).
    let mut by_class = std::collections::BTreeMap::<Option<usize>, Class>::new();
    let mut vertices = 0usize;
    for r in 0..drawn.len() {
        let Some(parts) = polygons(r) else { continue };
        let c = by_class.entry(class(r)).or_insert(Class { host: r, shown: false, rows: Vec::new() });
        let e = extent(r);
        c.shown |= e.intersects(&view);
        // A polygon all outside the frame changes nothing drawn inside it.
        if e.intersects(&frame) {
            c.rows.push(r);
            vertices = parts.iter().flatten().fold(vertices, |n, ring| n.saturating_add(ring.len() + VERTICES_PER_RING));
        }
    }
    if vertices > room {
        return Err(vertices);
    }
    let ring = vec![
        Coord::new(frame.min_x, frame.min_y),
        Coord::new(frame.max_x, frame.min_y),
        Coord::new(frame.max_x, frame.max_y),
        Coord::new(frame.min_x, frame.max_y),
        Coord::new(frame.min_x, frame.min_y),
    ];
    let (mut shapes, mut hosts) = (Vec::new(), Vec::new());
    for c in by_class.into_values().filter(|c| c.shown || !classes) {
        let mut rings = vec![ring.clone()];
        rings.extend(c.rows.iter().filter_map(|&r| polygons(r)).flatten().flatten().cloned());
        shapes.push(Geometry::Polygon(vec![rings]));
        hosts.push(c.host);
    }
    Ok(Inverted { shapes, hosts })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Geometry {
        Geometry::Polygon(vec![vec![vec![
            Coord::new(x, y),
            Coord::new(x + s, y),
            Coord::new(x + s, y + s),
            Coord::new(x, y + s),
            Coord::new(x, y),
        ]]])
    }

    fn rings(g: &Geometry) -> usize {
        match g {
            Geometry::Polygon(p) => p.iter().map(Vec::len).sum(),
            _ => 0,
        }
    }

    #[test]
    fn each_class_in_view_is_one_polygon_drawn_in_the_classes_order() {
        // Rows 0 and 2 of class 1, row 1 of class 0, row 3 of class 2 far from the view.
        let g = [square(0.0, 0.0, 1.0), square(2.0, 0.0, 1.0), square(4.0, 0.0, 1.0), square(100.0, 100.0, 1.0)];
        let drawn: Vec<Option<&Geometry>> = g.iter().map(Some).collect();
        let class = |r: usize| Some([1, 0, 1, 2][r]);
        let (view, frame) = (Extent::new(-1.0, -1.0, 6.0, 2.0), Extent::new(-2.0, -2.0, 7.0, 3.0));
        let inv = invert(&drawn, &[], &[true; 4], class, true, frame, view, usize::MAX).unwrap();
        assert_eq!(inv.hosts, [1, 0], "class 0 first, then class 1; class 2 isn't in view");
        assert_eq!(rings(&inv.shapes[0]), 2, "the frame and one ring");
        assert_eq!(rings(&inv.shapes[1]), 3, "the frame and two rings");
    }

    #[test]
    fn a_layer_without_classes_is_filled_with_none_of_its_polygons_in_view() {
        let g = [square(100.0, 100.0, 1.0)];
        let (view, frame) = (Extent::new(0.0, 0.0, 1.0, 1.0), Extent::new(-1.0, -1.0, 2.0, 2.0));
        let inv = invert(&[Some(&g[0])], &[], &[true], |_| None, false, frame, view, usize::MAX).unwrap();
        assert_eq!((inv.hosts.as_slice(), rings(&inv.shapes[0])), ([0].as_slice(), 1), "the frame alone");
        let inv = invert(&[Some(&g[0])], &[], &[true], |_| Some(0), true, frame, view, usize::MAX).unwrap();
        assert!(inv.shapes.is_empty(), "a class with none in view isn't drawn");
    }

    #[test]
    fn rings_past_the_room_are_not_copied() {
        let g = [square(0.0, 0.0, 1.0), square(2.0, 0.0, 1.0)];
        let drawn: Vec<Option<&Geometry>> = g.iter().map(Some).collect();
        let e = Extent::new(-1.0, -1.0, 4.0, 2.0);
        // Two rings of five vertices, each counted three more.
        assert_eq!(invert(&drawn, &[], &[true; 2], |_| None, false, e, e, 15).err(), Some(16));
        assert!(invert(&drawn, &[], &[true; 2], |_| None, false, e, e, 16).is_ok());
        // A row not drawn (filtered out, say) is left out.
        let inv = invert(&drawn, &[], &[true, false], |_| None, false, e, e, 8).unwrap();
        assert_eq!(rings(&inv.shapes[0]), 2);
    }
}
