//! Whether polygons contain a multipoint, for Spatial Join and Select Layer By Location.

use geo::coordinate_position::CoordPos;
use geo::kernels::{Kernel, Orientation, RobustKernel};
use geo::{Coord, LineString, MultiPoint, MultiPolygon};

/// Whether `polygons` contain `points` (OGC: none outside, and at least one in the interior),
/// however each ring is wound: a ring holds what it winds around, and a hole takes that out of its
/// own polygon. geo's `Contains` for the same pair sums the winding of all rings together, which
/// counts a point in a hole wound the same way as its exterior ring as inside.
///
/// The points are sorted by y once, so each ring segment is compared only with those it spans.
pub(crate) fn contains_points(polygons: &MultiPolygon<f64>, points: &MultiPoint<f64>) -> bool {
    let mut sorted: Vec<Coord<f64>> = points.iter().map(|p| p.0).collect();
    sorted.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
    let mut placed = vec![CoordPos::Outside; sorted.len()];
    let mut ring = Ring { winding: vec![None; sorted.len()], met: Vec::new() };
    // The points in or on the exterior ring at hand, and where its holes leave them.
    let mut part: Vec<(usize, CoordPos)> = Vec::new();
    for polygon in polygons {
        part.clear();
        ring.place(polygon.exterior(), &sorted, |i, pos| part.push((i, pos)));
        if part.is_empty() {
            continue;
        }
        part.sort_unstable_by_key(|&(i, _)| i);
        for hole in polygon.interiors() {
            ring.place(hole, &sorted, |i, pos| {
                let found = part.binary_search_by_key(&i, |&(i, _)| i).ok().and_then(|at| part.get_mut(at));
                if let Some((_, held @ CoordPos::Inside)) = found {
                    *held = if pos == CoordPos::Inside { CoordPos::Outside } else { pos };
                }
            });
        }
        for &(i, pos) in &part {
            if let Some(held) = placed.get_mut(i)
                && (*held == CoordPos::Outside || pos == CoordPos::Inside)
            {
                *held = pos;
            }
        }
    }
    !placed.contains(&CoordPos::Outside) && placed.contains(&CoordPos::Inside)
}

/// Scratch for placing sorted points against one ring at a time.
struct Ring {
    /// Each point's winding number about the ring, or [`ON_RING`]; `None` until a segment counts.
    winding: Vec<Option<i64>>,
    /// The points with a winding number, each once: the ones to read and reset.
    met: Vec<usize>,
}

const ON_RING: i64 = i64::MAX;

impl Ring {
    /// Calls `found` with each of the `sorted` points inside the ring or on it.
    fn place(&mut self, ring: &LineString<f64>, sorted: &[Coord<f64>], mut found: impl FnMut(usize, CoordPos)) {
        for line in ring.lines() {
            let (a, b) = (line.start, line.end);
            let (low, high) = if a.y <= b.y { (a.y, b.y) } else { (b.y, a.y) };
            let first = sorted.partition_point(|p| p.y < low);
            for (i, p) in sorted.iter().enumerate().skip(first).take_while(|(_, p)| p.y <= high) {
                // A segment wholly to the left neither holds the point nor crosses the ray to its right.
                if a.x.max(b.x) < p.x {
                    continue;
                }
                let Some(winding) = self.winding.get_mut(i).filter(|w| **w != Some(ON_RING)) else { continue };
                let so_far = winding.unwrap_or(0);
                let now = match RobustKernel::orient2d(a, b, *p) {
                    Orientation::Collinear if a.x.min(b.x) <= p.x => ON_RING,
                    // Upward segments count their start and downward ones their end, so a vertex counts once.
                    Orientation::CounterClockwise if a.y <= p.y && b.y > p.y => so_far + 1,
                    Orientation::Clockwise if a.y > p.y && b.y <= p.y => so_far - 1,
                    _ => continue,
                };
                if winding.replace(now).is_none() {
                    self.met.push(i);
                }
            }
        }
        for i in self.met.drain(..) {
            match self.winding.get_mut(i).and_then(Option::take) {
                None | Some(0) => {}
                Some(ON_RING) => found(i, CoordPos::OnBoundary),
                Some(_) => found(i, CoordPos::Inside),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::{Polygon, polygon};

    fn square(x: f64, y: f64, side: f64) -> Polygon<f64> {
        polygon![(x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)]
    }

    #[test]
    fn every_point_is_in_or_on_some_part_and_one_is_inside() {
        // Two squares meeting at (4, 4), the second with a hole wound as its exterior ring and a
        // third part filling the middle of that hole.
        let mut holed = square(4.0, 4.0, 8.0);
        holed.interiors_push(square(6.0, 6.0, 4.0).exterior().clone());
        let parts = MultiPolygon(vec![square(0.0, 0.0, 4.0), holed, square(7.0, 7.0, 2.0)]);
        let holds = |points: &[(f64, f64)]| contains_points(&parts, &MultiPoint::from(points.to_vec()));
        assert!(holds(&[(1.0, 1.0), (5.0, 5.0), (8.0, 8.0)]), "inside each part");
        assert!(holds(&[(1.0, 1.0), (4.0, 4.0), (6.0, 8.0), (0.0, 4.0)]), "corners and a hole's edge count beside one inside");
        assert!(!holds(&[(4.0, 4.0), (6.0, 8.0), (2.0, 0.0)]), "none inside");
        assert!(!holds(&[(1.0, 1.0), (6.5, 6.5)]), "one in the hole, outside the part in it");
        assert!(!holds(&[(1.0, 1.0), (1.0, 5.0)]), "one outside every part");
        assert!(!holds(&[]), "no points");
    }
}
