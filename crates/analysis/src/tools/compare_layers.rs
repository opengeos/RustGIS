//! Compare Layers (#6395): what was added, removed or changed between two versions of a layer or
//! table, their records paired by key. Neither input is changed.
//!
//! Geometry is compared in x and y without regard to a ring's starting vertex or direction or to
//! the order of parts. With no tolerance both geometries are put in one canonical form (each ring
//! at its least rotation, found by the two-candidate method of Shiloach, "Fast canonization of
//! circular strings", 1981) and compared; with one, parts are paired by augmenting paths.
use super::*;
use crate::attribute_join::{JoinKey, KeyComparison, key_comparison};
use std::collections::{HashMap, VecDeque};

const TOOL: &str = "Compare Layers";
/// The key values a refusal names.
const NAMED_KEYS: usize = 3;

type Keys = Vec<JoinKey>;

/// A record of the output: its row in the new or the old version, and what became of it.
struct Record {
    old: bool,
    row: usize,
    change: &'static str,
    fields: String,
}

/// A field of the output and where the old version holds it.
struct Column {
    old: Option<usize>,
    ty: FieldType,
}

fn no_memory<E: std::fmt::Display>(e: E) -> String {
    format!("{TOOL}: not enough memory for the comparison: {e}")
}

/// Whether `f` is the whole number `i` exactly, and a Double holds `i` as it is.
fn exact(i: i64, f: f64) -> bool {
    f as i128 == i128::from(i) && i as f64 == f
}

fn tolerance(p: &Json) -> Result<f64, String> {
    let given = match p.get("tolerance") {
        None | Some(Json::Null) => Some(0.0),
        Some(Json::Number(n)) => n.as_f64(),
        Some(Json::String(t)) if t.trim().is_empty() => Some(0.0),
        Some(Json::String(t)) => t.trim().parse().ok(),
        Some(_) => None,
    };
    given.filter(|t| t.is_finite() && *t >= 0.0).ok_or_else(|| format!("{TOOL}: Tolerance must be a number of metres, 0 or more"))
}

/// The rows of the input `k` names, each once.
fn compared_rows(inp: &dyn Inputs, p: &Json, k: &str, ds: &Dataset) -> Vec<usize> {
    if inp.is_empty_selection(s(p, k)) {
        return Vec::new();
    }
    each_once(rows(inp, p, k, ds))
}

fn key_of(ds: &Dataset, row: usize, keys: &[(usize, KeyComparison)]) -> Option<Keys> {
    keys.iter().map(|&(f, how)| JoinKey::from_value_compared(ds.value(row, f), how, ds.zone_of(f))).collect()
}

/// Each row with its key, and how many rows had a null in theirs. A repeated key refuses the run.
fn keyed(ds: &Dataset, rows: &[usize], keys: &[(usize, KeyComparison)]) -> Result<(Vec<(usize, Keys)>, usize), String> {
    let mut out = Vec::new();
    out.try_reserve_exact(rows.len()).map_err(no_memory)?;
    let mut nulls = 0usize;
    let mut seen: HashMap<Keys, bool> = HashMap::new();
    seen.try_reserve(rows.len()).map_err(no_memory)?;
    let (mut repeats, mut first) = (0usize, Vec::new());
    for &row in rows {
        crate::control::check()?;
        crate::control::advance(1);
        let Some(key) = key_of(ds, row, keys) else {
            nulls += 1;
            continue;
        };
        match seen.get_mut(&key) {
            Some(repeated) => {
                if !std::mem::replace(repeated, true) {
                    repeats += 1;
                    if first.len() < NAMED_KEYS {
                        first.push(key.iter().map(JoinKey::display).collect::<Vec<_>>().join(" + "));
                    }
                }
            }
            None => {
                seen.insert(key.clone(), false);
                out.push((row, key));
            }
        }
    }
    if repeats > 0 {
        return Err(format!(
            "{TOOL}: 'key' repeats in '{}': {repeats} {} on more than one record (first: {})",
            ds.name,
            if repeats == 1 { "key" } else { "keys" },
            first.join(", ")
        ));
    }
    Ok((out, nulls))
}

/// Whether two values of a field are the same: two nulls are, and so are the same whole number held
/// as Long and as Double. A number and the same number as text are not.
fn same_value(a: ValueRef<'_>, a_zone: Option<rustgis_data::Zone>, b: ValueRef<'_>, b_zone: Option<rustgis_data::Zone>) -> bool {
    match (a, b) {
        (ValueRef::Int(i), ValueRef::Float(f)) | (ValueRef::Float(f), ValueRef::Int(i)) => exact(i, f),
        (ValueRef::Float(x), ValueRef::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (ValueRef::DateTime(_), ValueRef::DateTime(_)) => {
            JoinKey::from_value_compared(a, KeyComparison::Instant, a_zone)
                == JoinKey::from_value_compared(b, KeyComparison::Instant, b_zone)
        }
        _ => a == b,
    }
}

/// Whether a column of type `ty` holds `v` as it is.
fn holds(ty: FieldType, v: ValueRef<'_>) -> bool {
    match v {
        ValueRef::Null => true,
        ValueRef::Int(i) => ty == FieldType::Integer || (ty == FieldType::Double && exact(i, i as f64)),
        ValueRef::Float(_) => ty == FieldType::Double,
        ValueRef::Text(_) => ty == FieldType::Text,
        ValueRef::Bool(_) => ty == FieldType::Boolean,
        ValueRef::Date(_) => ty == FieldType::Date,
        ValueRef::DateTime(_) => ty == FieldType::DateTime,
    }
}

/// A date-time without an offset, read in the zone `from`, as it is written to a field in the zone
/// `to`: with its offset where the two zones differ, so that it stays the same moment.
/// An error where that moment is outside the years a date-time holds.
fn in_zone(v: ValueRef<'_>, from: Option<rustgis_data::Zone>, to: Option<rustgis_data::Zone>) -> Result<Option<Value>, ()> {
    let ValueRef::DateTime(t) = v else { return Ok(None) };
    if from == to || t.offset().is_some() {
        return Ok(None);
    }
    let offset = from.map_or(0, |zone| zone.offset(t.micros()).0 / 60);
    let moved = v.moment_key(from).zip(i16::try_from(offset).ok()).and_then(|(at, offset)| rustgis_data::DateTime::with_offset(at, offset));
    moved.map(|t| Some(Value::DateTime(t))).ok_or(())
}

fn written(ty: FieldType, v: ValueRef<'_>) -> Value {
    match (ty, v) {
        (_, ValueRef::Null) => Value::Null,
        (FieldType::Text, v) => Value::Text(v.to_string()),
        (FieldType::Double, ValueRef::Int(i)) => Value::Float(i as f64),
        (_, v) => v.to_value(),
    }
}

/// A place as numbers that sort as the coordinates do, with -0 as 0.
fn place(c: Coord) -> (i64, i64) {
    let key = |v: f64| {
        let bits = (v + 0.0).to_bits() as i64;
        bits ^ (((bits >> 63) as u64) >> 1) as i64
    };
    (key(c.x), key(c.y))
}

/// A ring without its closing vertex.
fn open(ring: &[Coord]) -> &[Coord] {
    match ring.split_last() {
        Some((last, rest)) if !rest.is_empty() && rest.first().is_some_and(|f| place(*f) == place(*last)) => rest,
        _ => ring,
    }
}

/// Where the least rotation of `r` starts.
fn least_rotation(r: &[(i64, i64)]) -> usize {
    let n = r.len();
    let (mut i, mut j, mut k) = (0, 1, 0);
    while i < n && j < n && k < n {
        let (a, b) = (r.get((i + k) % n), r.get((j + k) % n));
        match a.cmp(&b) {
            std::cmp::Ordering::Equal => {
                k += 1;
                continue;
            }
            std::cmp::Ordering::Greater => i += k + 1,
            std::cmp::Ordering::Less => j += k + 1,
        }
        if i == j {
            j += 1;
        }
        k = 0;
    }
    i.min(j)
}

/// A version's reading of its rings that go around a pole: whether the left-hand rule its source
/// states puts the other side inside than a source that states none.
struct Sides<'a> {
    ds: &'a Dataset,
    /// The conversion to longitude/latitude, asked of the system at the first ring that needs it:
    /// a layer with no rings never fails on a system that can't be converted.
    to_lonlat: std::cell::OnceCell<Result<Option<rustgis_data::raster::Transformer>, String>>,
}

impl<'a> Sides<'a> {
    fn of(ds: &'a Dataset) -> Sides<'a> {
        Sides { ds, to_lonlat: Default::default() }
    }

    /// `None` where a vertex has no longitude/latitude to read the ring in.
    fn other_side(&self, ring: &[Coord], hole: bool) -> Result<Option<bool>, String> {
        if !self.ds.ring_side_scan_applies() {
            return Ok(Some(false));
        }
        let to = self.to_lonlat.get_or_init(|| {
            self.ds
                .ring_side_conversion()
                .map_err(|(held, why)| format!("{TOOL}: the system of '{}' ({}) can't be converted: {why}", self.ds.name, held.label()))
        });
        Ok(match to.as_ref().map_err(Clone::clone)? {
            None => ring.iter().all(|c| c.is_finite()).then(|| rustgis_geom::loop_changes_side(ring, hole)),
            Some(to) => {
                let ring: Option<Vec<Coord>> = ring.iter().map(|&c| to.to_lonlat_unnoted(c)).collect();
                ring.map(|ring| rustgis_geom::loop_changes_side(&ring, hole))
            }
        })
    }
}

/// A ring's vertices at their least rotation, and which side of a pole it has inside.
type Ring = (Vec<(i64, i64)>, Option<bool>);

fn canonical_ring(ring: &[Coord]) -> Vec<(i64, i64)> {
    let mut a: Vec<(i64, i64)> = open(ring).iter().map(|&c| place(c)).collect();
    let mut b: Vec<(i64, i64)> = a.iter().rev().copied().collect();
    for r in [&mut a, &mut b] {
        let start = least_rotation(r);
        r.rotate_left(start);
    }
    a.min(b)
}

/// A geometry in the one form its other writings share: parts sorted, rings at their least
/// rotation. A multipoint of one point is that point.
#[derive(PartialEq)]
enum Canonical {
    Points(Vec<(i64, i64)>),
    Lines(Vec<Vec<(i64, i64)>>),
    Polygons(Vec<(Option<Ring>, Vec<Ring>)>),
}

impl Canonical {
    /// Whether the side of a pole some ring has inside couldn't be read.
    fn unread(&self) -> bool {
        let Canonical::Polygons(polygons) = self else { return false };
        polygons.iter().any(|(outer, holes)| outer.iter().chain(holes).any(|(_, side)| side.is_none()))
    }
}

fn canonical(g: &Geometry, sides: &Sides<'_>) -> Result<Canonical, String> {
    Ok(match g {
        Geometry::Point(c) => Canonical::Points(vec![place(*c)]),
        Geometry::MultiPoint(points) => {
            let mut out: Vec<_> = points.iter().map(|&c| place(c)).collect();
            out.sort_unstable();
            Canonical::Points(out)
        }
        Geometry::Line(parts) => {
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                crate::control::check()?;
                out.push(part.iter().map(|&c| place(c)).collect::<Vec<_>>());
            }
            out.sort_unstable();
            Canonical::Lines(out)
        }
        Geometry::Polygon(polygons) => {
            let mut out = Vec::with_capacity(polygons.len());
            for rings in polygons {
                let (mut outer, mut holes) = (None, Vec::new());
                for ring in rings {
                    crate::control::check()?;
                    let hole = outer.is_some();
                    let read = (canonical_ring(ring), sides.other_side(ring, hole)?);
                    match hole {
                        false => outer = Some(read),
                        true => holes.push(read),
                    }
                }
                holes.sort_unstable();
                out.push((outer, holes));
            }
            out.sort_unstable();
            Canonical::Polygons(out)
        }
    })
}

/// A vertex as parts are matched by it: where it is, and its height and measure where they are
/// compared too (none where only x and y are).
#[derive(Clone, Copy)]
struct Vertex {
    at: Coord,
    values: [Option<i64>; 2],
}

impl Vertex {
    fn same(self, other: Vertex) -> bool {
        place(self.at) == place(other.at) && self.values == other.values
    }
}

/// A geometry's parts, their vertices with the values of `zm` in the order the geometry has them.
enum Parts {
    Points(Vec<Vertex>),
    Lines(Vec<Vec<Vertex>>),
    Polygons(Vec<Vec<Vec<Vertex>>>),
}

fn parts(g: &Geometry, zm: Option<&rustgis_data::Zm>) -> Parts {
    let (z, m) = zm.map_or((None, None), |zm| (zm.z(), zm.m()));
    let value = |list: Option<&[f64]>, i: usize| list.and_then(|l| l.get(i)).filter(|v| !v.is_nan()).map(|&v| place(Coord::new(v, 0.0)).0);
    let mut i = 0usize;
    let mut vertex = |&at: &Coord| {
        let v = Vertex { at, values: [value(z, i), value(m, i)] };
        i += 1;
        v
    };
    match g {
        Geometry::Point(c) => Parts::Points(vec![vertex(c)]),
        Geometry::MultiPoint(points) => Parts::Points(points.iter().map(vertex).collect()),
        Geometry::Line(lines) => Parts::Lines(lines.iter().map(|l| l.iter().map(&mut vertex).collect()).collect()),
        Geometry::Polygon(polygons) => {
            Parts::Polygons(polygons.iter().map(|rings| rings.iter().map(|r| r.iter().map(&mut vertex).collect()).collect()).collect())
        }
    }
}

/// A ring without the closing vertex that repeats its first.
fn unclosed(ring: &[Vertex]) -> &[Vertex] {
    match ring.split_last() {
        Some((last, rest)) if rest.first().is_some_and(|f| f.same(*last)) => rest,
        _ => ring,
    }
}

/// Whether two places are within the tolerance: flat in a projected system's own plane, on the
/// ellipsoid in longitude/latitude.
struct Within<'a> {
    own: Option<f64>,
    metres: f64,
    pace: crate::control::Pace,
    sides: &'a [Sides<'a>; 2],
}

impl Within<'_> {
    fn matches(&mut self, a: Vertex, b: Vertex) -> Result<bool, String> {
        Ok(self.near(a.at, b.at)? && a.values == b.values)
    }

    fn near(&mut self, a: Coord, b: Coord) -> Result<bool, String> {
        if self.pace.stop(4096) {
            return Err(crate::control::Cancelled.into());
        }
        Ok(place(a) == place(b)
            || match self.own {
                Some(units) => (a.x - b.x).hypot(a.y - b.y) <= units,
                None => rustgis_geom::wgs84_distance_m(a, b) <= self.metres,
            })
    }

    /// Vertex by vertex, in order.
    fn path(&mut self, a: &[Vertex], b: &[Vertex]) -> Result<bool, String> {
        if a.len() != b.len() {
            return Ok(false);
        }
        for (&p, &q) in a.iter().zip(b) {
            if !self.matches(p, q)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// From any starting vertex, either way round.
    fn ring(&mut self, a: &[Vertex], b: &[Vertex], hole: bool) -> Result<bool, String> {
        // The sides are read only of rings whose vertices match: reading one walks all of it.
        let [new, old] = self.sides;
        let places = |ring: &[Vertex]| ring.iter().map(|v| v.at).collect::<Vec<_>>();
        let same_side = || Ok::<_, String>(new.other_side(&places(a), hole)? == old.other_side(&places(b), hole)?);
        let (open_a, open_b) = (unclosed(a), unclosed(b));
        let n = open_a.len();
        if n != open_b.len() {
            return Ok(false);
        }
        let Some(&first) = open_a.first() else { return Ok(true) };
        for (start, &q) in open_b.iter().enumerate() {
            if !self.matches(first, q)? {
                continue;
            }
            'way: for back in [false, true] {
                for (i, &p) in open_a.iter().enumerate() {
                    let j = if back { (start + n - i) % n } else { (start + i) % n };
                    let Some(&q) = open_b.get(j) else { continue 'way };
                    if !self.matches(p, q)? {
                        continue 'way;
                    }
                }
                return same_side();
            }
        }
        Ok(false)
    }

    fn polygon(&mut self, a: &[Vec<Vertex>], b: &[Vec<Vertex>]) -> Result<bool, String> {
        let (Some((outer_a, holes_a)), Some((outer_b, holes_b))) = (a.split_first(), b.split_first()) else {
            return Ok(a.len() == b.len());
        };
        Ok(self.ring(outer_a, outer_b, false)?
            && pair_all(holes_a.len(), holes_b.len(), |i, j| match (holes_a.get(i), holes_b.get(j)) {
                (Some(a), Some(b)) => self.ring(a, b, true),
                _ => Ok(false),
            })?)
    }

    fn geometry(&mut self, a: &Parts, b: &Parts) -> Result<bool, String> {
        match (a, b) {
            (Parts::Points(a), Parts::Points(b)) => pair_all(a.len(), b.len(), |i, j| match (a.get(i), b.get(j)) {
                (Some(&p), Some(&q)) => self.matches(p, q),
                _ => Ok(false),
            }),
            (Parts::Lines(a), Parts::Lines(b)) => pair_all(a.len(), b.len(), |i, j| match (a.get(i), b.get(j)) {
                (Some(a), Some(b)) => self.path(a, b),
                _ => Ok(false),
            }),
            (Parts::Polygons(a), Parts::Polygons(b)) => pair_all(a.len(), b.len(), |i, j| match (a.get(i), b.get(j)) {
                (Some(a), Some(b)) => self.polygon(a, b),
                _ => Ok(false),
            }),
            _ => Ok(false),
        }
    }
}

/// Whether each of `n` parts can be paired with its own one of `m` that `same` accepts, found by
/// augmenting paths. The part at the same position is tried first.
fn pair_all(n: usize, m: usize, mut same: impl FnMut(usize, usize) -> Result<bool, String>) -> Result<bool, String> {
    if n != m {
        return Ok(false);
    }
    let mut owner: Vec<Option<usize>> = vec![None; n];
    let mut paired: Vec<Option<usize>> = vec![None; n];
    for start in 0..n {
        let mut from: HashMap<usize, usize> = HashMap::new();
        let mut queue = VecDeque::from([start]);
        let mut free = None;
        'search: while let Some(left) = queue.pop_front() {
            for right in (left..n).chain(0..left) {
                if from.contains_key(&right) || !same(left, right)? {
                    continue;
                }
                from.insert(right, left);
                match owner.get(right).copied().flatten() {
                    Some(next) => queue.push_back(next),
                    None => {
                        free = Some(right);
                        break 'search;
                    }
                }
            }
        }
        if free.is_none() {
            return Ok(false);
        }
        while let Some(right) = free {
            let Some(&left) = from.get(&right) else { break };
            if let Some(slot) = owner.get_mut(right) {
                *slot = Some(left);
            }
            free = paired.get_mut(left).and_then(|slot| slot.replace(right));
        }
    }
    Ok(true)
}

/// How many of the rings of `rows` go around a pole and are read as another side than the smaller
/// one because the layer's source says its polygons lie on the left of their rings (none where it
/// doesn't), with those that can't be checked.
fn sided_rings(ds: &Dataset, rows: impl IntoIterator<Item = usize>, buf: &mut Vec<Coord>) -> Result<usize, String> {
    let mut pace = crate::control::Pace::default();
    let scan = ds.ring_side_scan(rows, rustgis_data::RingSideRule::PerRing, buf, |work| pace.stop(work));
    match scan.stop {
        None => Ok(scan.changing + scan.unchecked),
        Some(rustgis_data::RingSideStop::Cancelled) => Err(crate::control::Cancelled.into()),
        Some(rustgis_data::RingSideStop::OutOfMemory(e)) => Err(no_memory(e)),
        Some(rustgis_data::RingSideStop::Unconverted { held, why }) => {
            Err(format!("{TOOL}: the system of '{}' ({}) can't be converted: {why}", ds.name, held.label()))
        }
    }
}

/// The vertices of a row, ordered by their values and then north to south.
fn valued_vertices(row: rustgis_data::RowRef<'_>) -> Vec<Vertex> {
    let Some(g) = row.geometry() else { return Vec::new() };
    let mut out = match parts(&g, row.zm().as_deref()) {
        Parts::Points(points) => points,
        Parts::Lines(lines) => lines.into_iter().flatten().collect(),
        Parts::Polygons(polygons) => polygons.into_iter().flatten().flatten().collect(),
    };
    out.sort_unstable_by(|a, b| a.values.cmp(&b.values).then(a.at.y.total_cmp(&b.at.y)));
    out
}

/// Whether the heights or measures of two rows differ. Where the shapes are the same, their parts
/// have to pair up again with each vertex's values alike. Where the shape changed there is no such
/// pairing: then one holds a value the other doesn't, or a vertex of one has vertices of the other
/// within the tolerance and none of them with its values.
fn heights_differ(
    a: rustgis_data::RowRef<'_>,
    b: rustgis_data::RowRef<'_>,
    same_shape: bool,
    within: &mut Within<'_>,
) -> Result<bool, String> {
    if !a.has_zm() && !b.has_zm() {
        return Ok(false);
    }
    if same_shape && let (Some(g), Some(h)) = (a.geometry(), b.geometry()) {
        let (new, old) = (parts(&g, a.zm().as_deref()), parts(&h, b.zm().as_deref()));
        return Ok(!within.geometry(&new, &old)?);
    }
    let (a, b) = (valued_vertices(a), valued_vertices(b));
    let held = |list: &[Vertex]| {
        let mut values: Vec<_> = list.iter().map(|v| v.values).collect();
        values.dedup();
        values
    };
    if held(&a) != held(&b) {
        return Ok(true);
    }
    // No vertex within the tolerance is farther north or south than this, in the vertices' units
    // (a degree of latitude is more than 110 km).
    let reach = within.own.unwrap_or(within.metres / 110_000.0);
    for (from, to) in [(&a, &b), (&b, &a)] {
        let mut by_place: Vec<&Vertex> = to.iter().collect();
        by_place.sort_unstable_by(|a, b| a.at.y.total_cmp(&b.at.y));
        'vertex: for v in from {
            let (south, north) = (v.at.y - reach, v.at.y + reach);
            let start = to.partition_point(|w| w.values.cmp(&v.values).then(w.at.y.total_cmp(&south)).is_lt());
            for w in to.iter().skip(start).take_while(|w| w.values == v.values && w.at.y <= north) {
                if within.near(v.at, w.at)? {
                    continue 'vertex;
                }
            }
            let start = by_place.partition_point(|w| w.at.y.total_cmp(&south).is_lt());
            for w in by_place.iter().skip(start).take_while(|w| w.at.y <= north) {
                if within.near(v.at, w.at)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn records(n: usize) -> String {
    if n == 1 { "1 record".into() } else { format!("{n} records") }
}

pub(super) fn run(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    let new = input(inp, p, "input")?;
    let old = input(inp, p, "base")?;
    if new.windowed || old.windowed {
        return Err(format!("{TOOL}: a streamed layer can't be compared; load all its features first"));
    }
    let table = new.geometry_type == GeometryType::None;
    if table != (old.geometry_type == GeometryType::None) {
        return Err(format!("{TOOL} needs two layers or two tables"));
    }
    if new.geometry_type != old.geometry_type {
        return Err(format!("{TOOL}: '{}' and '{}' have different geometry types", new.name, old.name));
    }
    let metres = tolerance(p)?;
    let keep_unchanged = s(p, "keepUnchanged") == "Yes";

    let key_new = key_fields(new, p.get("key"), "Key Field")?;
    if key_new.is_empty() {
        return Err(format!("{TOOL}: name at least one Key Field"));
    }
    let (mut new_keys, mut old_keys) = (Vec::new(), Vec::new());
    for &f in &key_new {
        let Some(field) = new.fields.get(f) else { continue };
        let o = find_field_case_insensitive(old, &field.name)?;
        let Some(other) = old.fields.get(o) else { continue };
        let how = key_comparison(field, other)?;
        new_keys.push((f, how));
        old_keys.push((o, how));
    }

    let mut columns = Vec::with_capacity(new.fields.len());
    for field in &new.fields {
        columns.push(Column { old: old.find_field(&field.name)?, ty: field.ty });
    }
    let mut only_old = Vec::new();
    for (o, field) in old.fields.iter().enumerate() {
        if !columns.iter().any(|c| c.old == Some(o)) {
            only_old.push(field.name.as_str());
        }
    }
    let only_new: Vec<&str> = new.fields.iter().zip(&columns).filter(|(_, c)| c.old.is_none()).map(|(f, _)| f.name.as_str()).collect();
    let listed = key_fields(new, p.get("fields"), "Field")?;
    let compared: Vec<(usize, usize)> = columns
        .iter()
        .enumerate()
        .filter(|(f, _)| !key_new.contains(f) && (listed.is_empty() || listed.contains(f)))
        .filter_map(|(f, c)| c.old.map(|o| (f, o)))
        .collect();

    let rows_new = compared_rows(inp, p, "input", new);
    let rows_old = compared_rows(inp, p, "base", old);
    crate::control::begin(rows_new.len().saturating_add(rows_old.len()).saturating_add(rows_new.len()));
    let (new_rows, new_nulls) = keyed(new, &rows_new, &new_keys)?;
    let (old_rows, old_nulls) = keyed(old, &rows_old, &old_keys)?;

    let mut unpaired: HashMap<&Keys, usize> = HashMap::new();
    unpaired.try_reserve(old_rows.len()).map_err(no_memory)?;
    unpaired.extend(old_rows.iter().map(|(row, key)| (key, *row)));

    let sides = [Sides::of(new), Sides::of(old)];
    let mut within = Within { own: crate::convert::own_length(metres), metres, pace: Default::default(), sides: &sides };
    let mut out_rows: Vec<Record> = Vec::new();
    out_rows.try_reserve(new_rows.len()).map_err(no_memory)?;
    let (mut added, mut changed, mut unchanged, mut heights) = (0usize, 0usize, 0usize, 0usize);
    // Pairs with a ring whose side of a pole can't be read in one version or the other.
    let mut unread = 0usize;
    for (row, key) in &new_rows {
        crate::control::check()?;
        crate::control::advance(1);
        let Some(row_new) = new.features.row(*row) else { continue };
        let Some(before) = unpaired.remove(key) else {
            added += 1;
            out_rows.push(Record { old: false, row: *row, change: "added", fields: String::new() });
            continue;
        };
        let Some(row_old) = old.features.row(before) else { continue };
        let mut differ: Vec<&str> = compared
            .iter()
            .filter(|&&(f, o)| !same_value(new.value(*row, f), new.zone_of(f), old.value(before, o), old.zone_of(o)))
            .filter_map(|&(f, _)| new.fields.get(f).map(|f| f.name.as_str()))
            .collect();
        // A geometry with no vertex is no shape, as a null one is: formats differ in which they write.
        let [form, before_form] = [row_new, row_old].map(|row| row.geometry().filter(|g| g.coord_count() > 0));
        let same_shape = match (form, before_form) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                let (form, before) = (canonical(&a, &sides[0])?, canonical(&b, &sides[1])?);
                unread += usize::from(form.unread() || before.unread());
                form == before || (metres > 0.0 && within.geometry(&parts(&a, None), &parts(&b, None))?)
            }
            _ => false,
        };
        // Only x and y are compared: a pair whose heights or measures differ is counted.
        heights += usize::from(heights_differ(row_new, row_old, same_shape, &mut within)?);
        if !same_shape {
            differ.push("geometry");
        }
        let change = if differ.is_empty() {
            unchanged += 1;
            "unchanged"
        } else {
            changed += 1;
            "changed"
        };
        if !differ.is_empty() || keep_unchanged {
            out_rows.push(Record { old: false, row: *row, change, fields: differ.join(",") });
        }
    }
    let mut removed = 0usize;
    for (row, key) in &old_rows {
        crate::control::check()?;
        if unpaired.contains_key(key) {
            removed += 1;
            out_rows.try_reserve(1).map_err(no_memory)?;
            out_rows.push(Record { old: true, row: *row, change: "removed", fields: String::new() });
        }
    }

    // A removed record's old value can be of another type than the new version's field.
    let mut widened = Vec::new();
    for (f, column) in columns.iter_mut().enumerate() {
        let Some(o) = column.old else { continue };
        let removed_rows = || out_rows.iter().filter(|r| r.old).map(|r| old.value(r.row, o));
        let mut held = true;
        for v in removed_rows() {
            crate::control::check()?;
            held &= holds(column.ty, v);
        }
        if held {
            continue;
        }
        let mut numbers = matches!(column.ty, FieldType::Integer | FieldType::Double);
        if numbers {
            for v in removed_rows().chain(out_rows.iter().filter(|r| !r.old).map(|r| new.value(r.row, f))) {
                crate::control::check()?;
                numbers = holds(FieldType::Double, v);
                if !numbers {
                    break;
                }
            }
        }
        let ty = if numbers { FieldType::Double } else { FieldType::Text };
        if ty != column.ty {
            column.ty = ty;
            widened.push((f, ty));
        }
    }

    let fields: Vec<Field> = new
        .fields
        .iter()
        .zip(&columns)
        .map(|(field, c)| if field.ty == c.ty { field.clone() } else { Field::new(field.name.clone(), c.ty) })
        .collect();
    let mut out = Dataset::new(out_name(p, format!("{}_changes", new.name)), new.geometry_type, fields);
    for base in ["change", "changed_fields"] {
        let name = unique_field(&out, base);
        out.fields.push(Field::new(name, FieldType::Text));
    }
    let mut list = rustgis_data::Features::default();
    for (id, record) in out_rows.iter().enumerate() {
        crate::control::check()?;
        let source = if record.old { old } else { new };
        let mut attrs = Vec::new();
        attrs.try_reserve_exact(out.fields.len()).map_err(no_memory)?;
        for (f, column) in columns.iter().enumerate() {
            let from = if record.old { column.old } else { Some(f) };
            let Some(from) = from else {
                attrs.push(Value::Null);
                continue;
            };
            let v = source.value(record.row, from);
            let moved = match (record.old, out.fields.get(f)) {
                (true, Some(field)) if column.ty == FieldType::DateTime => in_zone(v, source.zone_of(from), field.zone).map_err(|()| {
                    format!(
                        "{TOOL}: {v} in '{}' of '{}' can't be kept as the same moment in the new version's time zone; give the two fields the same time zone",
                        field.name, source.name
                    )
                })?,
                _ => None,
            };
            attrs.push(written(column.ty, moved.as_ref().map_or(v, Value::view)));
        }
        attrs.push(Value::Text(record.change.to_string()));
        attrs.push(Value::Text(record.fields.clone()));
        let shape = source.features.row(record.row).and_then(|r| r.shape());
        if let Err(e) = list.try_push_shape(id as u64 + 1, shape, attrs) {
            drop(list);
            return Err(no_memory(e));
        }
    }
    out.features = list;
    // The sources' rule for rings round a pole holds for the output only when every source of a
    // written record states it.
    let sources = [(false, new), (true, old)];
    let written = |removed: bool| out_rows.iter().filter(move |r| r.old == removed).map(|r| r.row);
    out.polygon_on_left = match out_rows.is_empty() {
        true => new.polygon_on_left,
        false => sources.iter().all(|&(removed, ds)| ds.polygon_on_left || written(removed).next().is_none()),
    };
    let (mut side_loss, mut ring) = (None, Vec::new());
    if !out.polygon_on_left {
        for (removed, ds) in sources {
            let rings = sided_rings(ds, written(removed), &mut ring)?;
            if rings > 0 {
                side_loss = Some(rustgis_data::loss::LossMessage {
                    code: rustgis_data::loss::LossCode::DroppedRingSide,
                    text: format!(
                        "{TOOL}: the source of '{}' says its polygons lie on the left of their rings and the other version's doesn't, so the output reads {rings} ring(s) going around a pole as their smaller side",
                        ds.name
                    ),
                });
            }
        }
    }

    let mut messages = vec![format!("{TOOL}: {added} added, {removed} removed, {changed} changed, {unchanged} unchanged")];
    let mut losses: Vec<_> = side_loss.into_iter().collect();
    for (ds, n) in [(new, new_nulls), (old, old_nulls)] {
        if n > 0 {
            let (have, were) = if n == 1 { ("has", "wasn't") } else { ("have", "weren't") };
            losses.push(rustgis_data::loss::LossMessage {
                code: rustgis_data::loss::LossCode::DroppedFeature,
                text: format!("{TOOL}: {} of '{}' {have} a null key and {were} compared or written", records(n), ds.name),
            });
        }
    }
    let keys = new_keys.iter().zip(&old_keys).map(|(&(f, _), &(o, _))| (f, o));
    for (f, o) in keys.chain(compared.iter().copied()) {
        if let (Some(a), Some(b)) = (old.fields.get(o), new.fields.get(f))
            && a.ty != b.ty
        {
            messages.push(format!("{TOOL}: Field '{}' changed type from {} to {}", b.name, a.ty.label(), b.ty.label()));
        }
    }
    for (f, ty) in widened {
        if let Some(field) = new.fields.get(f) {
            messages.push(format!("{TOOL}: '{}' was made {} to hold the removed records' values", field.name, ty.label()));
        }
    }
    let quoted = |names: &[&str]| names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ");
    if !only_new.is_empty() {
        messages.push(format!("{TOOL}: only in '{}' and not compared: {}", new.name, quoted(&only_new)));
    }
    if !only_old.is_empty() {
        let text = format!("{TOOL}: only in '{}' and not compared: {}", old.name, quoted(&only_old));
        if removed > 0 {
            losses.push(rustgis_data::loss::LossMessage {
                code: rustgis_data::loss::LossCode::DroppedColumn,
                text: format!("{text}, so the removed records don't keep their values"),
            });
        } else {
            messages.push(text);
        }
    }
    let system = |k: &str| inp.own_dataset(s(p, k)).and_then(Result::ok).map(Dataset::coord_crs);
    if !table && system("input") != system("base") {
        messages.push(format!(
            "{TOOL}: '{}' is in another coordinate system and was reprojected; set a tolerance to ignore the rounding",
            old.name
        ));
    }
    if unread > 0 {
        losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedRingSide,
            text: format!(
                "{TOOL}: {} with a ring whose side of a pole couldn't be checked, so a change only in which side is inside isn't reported",
                records(unread)
            ),
        });
    }
    if heights > 0 {
        losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedZm,
            text: format!("{TOOL}: {} with different heights or measures, which aren't compared", records(heights)),
        });
    }
    let left_out = |ds: &Dataset, read: &[usize]| ds.features.len().saturating_sub(read.len());
    let narrowed = match (left_out(new, &rows_new), left_out(old, &rows_old)) {
        (n, 0) if n > 0 => Some((new, n, "removed")),
        (0, n) if n > 0 => Some((old, n, "added")),
        _ => None,
    };
    if let Some((ds, n, reads)) = narrowed {
        messages.push(format!(
            "{TOOL}: only '{}' has a selection or a definition query, which leaves out {}; a record left out reads as {reads} where the other version has it",
            ds.name,
            records(n)
        ));
    }
    let output = if table { Output::Table(out) } else { Output::Layer(out) };
    Ok(ToolResult { findings: None, output, messages, losses })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Versions([Dataset; 2]);
    impl Inputs for Versions {
        fn dataset(&self, name: &str) -> Option<&Dataset> {
            let [new, old] = &self.0;
            [new, old].into_iter().find(|ds| ds.name == name)
        }
        fn selection(&self, _: &str) -> &[usize] {
            &[]
        }
    }

    #[test]
    fn finding_removed_records_looks_at_cancel() {
        const N: usize = 500;
        let table = |name: &str, n: usize| {
            let mut ds = Dataset::new(name, GeometryType::None, vec![Field::new("id", FieldType::Integer)]);
            for i in 0..n {
                ds.push_next(None, vec![Value::Int(i as i64)]);
            }
            ds
        };
        let inputs = Versions([table("new", 0), table("old", N)]);
        let control = crate::control::Control::cancelled_at_look(u64::MAX);
        let p = serde_json::json!({"input": "new", "base": "old", "key": "id"});
        assert!(crate::run_with("compareLayers", &inputs, &p, &control).is_ok());
        // Once for each record as it is keyed, found removed, widened for its field and written.
        assert!(control.looked() >= 4 * N as u64, "{} looks", control.looked());
    }

    /// Seeing whether a column can be Double reads the removed and the written new records again.
    #[test]
    fn widening_a_column_to_double_looks_at_cancel() {
        const N: usize = 500;
        let table = |name: &str, ty, ids: std::ops::Range<usize>| {
            let fields = vec![Field::new("id", FieldType::Integer), Field::new("v", ty)];
            let mut ds = Dataset::new(name, GeometryType::None, fields);
            for i in ids {
                ds.push_next(None, vec![Value::Int(i as i64), if ty == FieldType::Double { Value::Float(0.5) } else { Value::Int(1) }]);
            }
            ds
        };
        let inputs = Versions([table("new", FieldType::Integer, 0..N), table("old", FieldType::Double, N..2 * N)]);
        let control = crate::control::Control::cancelled_at_look(u64::MAX);
        let p = serde_json::json!({"input": "new", "base": "old", "key": "id"});
        assert!(crate::run_with("compareLayers", &inputs, &p, &control).is_ok());
        // Keyed 2N, paired N, found removed N, each of two fields N, as Double 2N, written 2N.
        assert!(control.looked() >= 10 * N as u64, "{} looks", control.looked());
    }
}
