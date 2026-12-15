//! Features merged before they're drawn ([`crate::Layer::merged`], #882 piece 8d): the polygons
//! of one class as one shape, without the outlines between neighbours, and its lines joined end to
//! end where two of them meet, so dashes and markers run on along the joined line.
//!
//! A merge is made on the shapes the map draws (projected and, at small scales, thinned) and kept
//! with the layer ([`Kept`]) until the rows drawn, their geometry, the map or the renderer change:
//! panning draws it again without merging. Selection, identify, labels and editing keep the
//! features themselves.

use std::collections::HashMap;

use rustgis_data::Geometry;
use rustgis_geom::{Coord, Extent};

/// The features of one class merged: drawn in place of its first row's feature (`row`), with
/// that row's style, the class's other polygons or lines drawing nothing.
#[derive(Clone, Debug)]
pub struct Shape {
    pub row: usize,
    pub geometry: Geometry,
    pub extent: Extent,
}

/// A merge kept with its layer, and what it was made from.
#[derive(Debug, Default)]
pub struct Kept {
    key: Option<Key>,
    shapes: std::sync::Arc<Vec<Shape>>,
}

/// What a merge was made from: the shapes drawn (their allocation and level), the rows drawn
/// and their classes.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// The shapes merged: where the drawn geometry lives (a projected, thinned or display copy is
    /// a new allocation when it is made again) and how many.
    pub shapes: usize,
    pub count: usize,
    /// The map drawn on and its level of detail.
    pub view: String,
    /// A digest of the rows drawn and the class each is in.
    pub rows: u64,
    /// The layer's geometry and projection revisions: an edit or a projection made again makes the
    /// merge again even where a new copy reuses the old one's place in memory.
    pub revs: (u64, u64),
}

impl Kept {
    /// The merge made from `key`, made by `make` when the one kept was made from anything else.
    pub fn get_or_make(&mut self, key: Key, make: impl FnOnce() -> Vec<Shape>) -> std::sync::Arc<Vec<Shape>> {
        if self.key.as_ref() != Some(&key) {
            self.shapes = std::sync::Arc::new(make());
            self.key = Some(key);
        }
        self.shapes.clone()
    }
}

/// A digest of `rows` and the class each is in (`class`): two drawings of the same rows in the
/// same classes merge alike.
pub fn digest(rows: &[usize], class: impl Fn(usize) -> Option<usize>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rows.len().hash(&mut h);
    for &row in rows {
        row.hash(&mut h);
        class(row).hash(&mut h);
    }
    h.finish()
}

/// The features of `rows` (`geometry` gives each row's drawn shape) merged class by class
/// (`class`; `None` is a class too, the renderer's only symbol or its other values): one
/// [`Shape`] per class with a polygon or a line among its rows, in the order of each class's first
/// row. Points aren't merged: a class of points alone gives none.
pub fn merge<'a>(rows: &[usize], geometry: impl Fn(usize) -> Option<&'a Geometry>, class: impl Fn(usize) -> Option<usize>) -> Vec<Shape> {
    let mut order: Vec<Option<usize>> = Vec::new();
    let mut members: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for &row in rows {
        let c = class(row);
        let list = members.entry(c).or_insert_with(|| {
            order.push(c);
            Vec::new()
        });
        list.push(row);
    }
    let mut shapes = Vec::new();
    for c in order {
        let rows = &members[&c];
        // Its polygons and its lines apart, each in place of its own first row (a layer can hold
        // both); its points aren't merged.
        let first = |polygon: bool| {
            rows.iter()
                .copied()
                .find(|&r| matches!((geometry(r), polygon), (Some(Geometry::Polygon(_)), true) | (Some(Geometry::Line(_)), false)))
        };
        let geoms = || rows.iter().filter_map(|&r| geometry(r));
        for (row, merged) in [(first(true), polygons(geoms())), (first(false), lines(geoms()))] {
            if let (Some(row), Some(geometry)) = (row, merged) {
                let extent = geometry.extent();
                shapes.push(Shape { row, geometry, extent });
            }
        }
    }
    shapes
}

/// The polygons among `geoms` as one, their shared edges gone (`None`: none, or all empty). One
/// union on the calling thread with no Cancel check inside it: SMV25's 76,487 buildings take some
/// 0.36 s in a release build, once for a merge kept with its layer ([`Kept`]).
pub fn polygons<'a>(geoms: impl Iterator<Item = &'a Geometry>) -> Option<Geometry> {
    let ring = |r: &Vec<Coord>| geo::LineString::from(r.iter().map(|c| geo::Coord { x: c.x, y: c.y }).collect::<Vec<_>>());
    let polys: Vec<geo::Polygon<f64>> = geoms
        .filter_map(|g| match g {
            Geometry::Polygon(p) => Some(p),
            _ => None,
        })
        .flatten()
        .filter_map(|rings| {
            let (outer, holes) = rings.split_first()?;
            Some(geo::Polygon::new(ring(outer), holes.iter().map(ring).collect()))
        })
        .collect();
    if polys.is_empty() {
        return None;
    }
    let union = rustgis_data::overlay::union_all(polys.iter());
    let back = |l: &geo::LineString<f64>| l.0.iter().map(|c| Coord::new(c.x, c.y)).collect::<Vec<_>>();
    let parts: Vec<Vec<Vec<Coord>>> =
        union.0.iter().map(|p| std::iter::once(back(p.exterior())).chain(p.interiors().iter().map(back)).collect()).collect();
    (!parts.is_empty()).then_some(Geometry::Polygon(parts))
}

/// The lines among `geoms` joined end to end where exactly two of them meet (`None`: none). A
/// line is turned round to join one it meets end to end, never cut; where three or more meet
/// they stay apart, as do the ends of a ring.
pub fn lines<'a>(geoms: impl Iterator<Item = &'a Geometry>) -> Option<Geometry> {
    let parts: Vec<&Vec<Coord>> = geoms
        .filter_map(|g| match g {
            Geometry::Line(p) => Some(p),
            _ => None,
        })
        .flatten()
        .filter(|p| p.len() >= 2)
        .collect();
    if parts.is_empty() {
        return None;
    }
    let key = |c: &Coord| (c.x.to_bits(), c.y.to_bits());
    // The parts' ends at each place: (part, its last end).
    let mut at: HashMap<(u64, u64), Vec<(usize, bool)>> = HashMap::new();
    for (i, p) in parts.iter().enumerate() {
        at.entry(key(&p[0])).or_default().push((i, false));
        at.entry(key(&p[p.len() - 1])).or_default().push((i, true));
    }
    // The other part ending at the place `c`, when exactly two ends meet there and the other
    // isn't `part`'s own (a ring's ends).
    let other = |c: &Coord, part: usize| -> Option<(usize, bool)> {
        match at.get(&key(c))?.as_slice() {
            [a, b] if a.0 != b.0 => Some(if a.0 == part { *b } else { *a }),
            _ => None,
        }
    };
    let mut used = vec![false; parts.len()];
    let mut joined = Vec::new();
    for start in 0..parts.len() {
        if used[start] {
            continue;
        }
        // Back from `start` to the first part of its run (or round a ring of parts back to it).
        let (mut first, mut reversed) = (start, false);
        let mut steps = 0;
        loop {
            let p = parts[first];
            let head = if reversed { &p[p.len() - 1] } else { &p[0] };
            match other(head, first) {
                Some((q, q_last)) if !used[q] && q != start && steps < parts.len() => {
                    // `q` comes before: run forwards when its last end meets this head.
                    first = q;
                    reversed = !q_last;
                    steps += 1;
                }
                _ => break,
            }
        }
        // Forwards from there, joining each next part.
        let mut line: Vec<Coord> = Vec::new();
        let (mut part, mut rev) = (first, reversed);
        loop {
            used[part] = true;
            let p = parts[part];
            let mut pts: Vec<Coord> = if rev { p.iter().rev().copied().collect() } else { p.clone() };
            if !line.is_empty() {
                pts.remove(0);
            }
            line.extend(pts);
            let tail = *line.last().unwrap_or(&p[0]);
            match other(&tail, part) {
                Some((q, q_last)) if !used[q] => {
                    part = q;
                    rev = q_last;
                }
                _ => break,
            }
        }
        joined.push(line);
    }
    Some(Geometry::Line(joined))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64) -> Geometry {
        let c = |a: f64, b: f64| Coord::new(a, b);
        Geometry::Polygon(vec![vec![vec![c(x, y), c(x + 1.0, y), c(x + 1.0, y + 1.0), c(x, y + 1.0), c(x, y)]]])
    }

    fn line(pts: &[(f64, f64)]) -> Geometry {
        Geometry::Line(vec![pts.iter().map(|&(x, y)| Coord::new(x, y)).collect()])
    }

    #[test]
    fn neighbours_merge_into_one_shape_and_apart_ones_stay_apart() {
        let g = [square(0.0, 0.0), square(1.0, 0.0), square(5.0, 0.0)];
        let Some(Geometry::Polygon(parts)) = polygons(g.iter()) else { panic!("no merge") };
        assert_eq!(parts.len(), 2, "{parts:?}");
        let areas: Vec<usize> = parts.iter().map(|p| p[0].len()).collect();
        assert!(areas.iter().any(|&n| n >= 5), "the joined pair is one ring: {parts:?}");
    }

    #[test]
    fn lines_join_end_to_end_turning_a_part_round_but_not_at_a_fork() {
        // a→b, then c←b written backwards, then a fork at d where three meet.
        let g = [
            line(&[(0.0, 0.0), (1.0, 0.0)]),
            line(&[(2.0, 0.0), (1.0, 0.0)]),
            line(&[(2.0, 0.0), (3.0, 0.0)]),
            line(&[(3.0, 0.0), (4.0, 1.0)]),
            line(&[(3.0, 0.0), (4.0, -1.0)]),
        ];
        let Some(Geometry::Line(parts)) = lines(g.iter()) else { panic!("no lines") };
        assert_eq!(parts.len(), 3, "{parts:?}");
        let long = parts.iter().find(|p| p.len() == 4).expect("the first three joined");
        let xs: Vec<f64> = long.iter().map(|c| c.x).collect();
        assert!(xs == [0.0, 1.0, 2.0, 3.0] || xs == [3.0, 2.0, 1.0, 0.0], "{xs:?}");
    }

    #[test]
    fn a_ring_of_parts_joins_once_and_ends_where_it_started() {
        let g = [line(&[(0.0, 0.0), (1.0, 0.0)]), line(&[(1.0, 0.0), (1.0, 1.0)]), line(&[(1.0, 1.0), (0.0, 0.0)])];
        let Some(Geometry::Line(parts)) = lines(g.iter()) else { panic!("no lines") };
        assert_eq!(parts.len(), 1, "{parts:?}");
        assert_eq!(parts[0].len(), 4);
        assert_eq!(parts[0].first(), parts[0].last());
    }

    #[test]
    fn a_classs_polygons_and_lines_merge_apart_and_its_points_not_at_all() {
        let g = [square(0.0, 0.0), line(&[(0.0, 5.0), (1.0, 5.0)]), Geometry::Point(Coord::new(9.0, 9.0)), square(1.0, 0.0)];
        let shapes = merge(&[0, 1, 2, 3], |r| g.get(r), |_| None);
        assert_eq!(shapes.iter().map(|s| s.row).collect::<Vec<_>>(), [0, 1], "{shapes:?}");
        assert!(matches!(&shapes[0].geometry, Geometry::Polygon(p) if p.len() == 1));
        assert!(matches!(&shapes[1].geometry, Geometry::Line(p) if p.len() == 1));
    }

    #[test]
    fn classes_merge_apart_in_the_order_of_their_first_rows() {
        let g = [square(0.0, 0.0), square(1.0, 0.0), square(0.0, 1.0), square(1.0, 1.0)];
        let class = |r: usize| Some(usize::from(r.is_multiple_of(2)));
        let shapes = merge(&[3, 0, 1, 2], |r| g.get(r), class);
        assert_eq!(shapes.iter().map(|s| s.row).collect::<Vec<_>>(), [3, 0]);
        assert!(shapes.iter().all(|s| matches!(&s.geometry, Geometry::Polygon(p) if p.len() == 1)));
    }
}
