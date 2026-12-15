//! Split the network at barriers once. Each start seeds the search without cutting other paths.
use super::*;
use crate::control::{Cancelled, Pace, begin, check, reached};
use rustgis_geom::wgs84_distance_m as distance;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

struct Edge {
    a: usize,
    b: usize,
    row: usize,
    length: f64,
    both: bool,
}

#[derive(Default)]
struct Node {
    edges: Vec<usize>,
    stop: bool,
}

#[derive(Clone, Copy)]
enum Origin {
    Vertex(usize),
    Inside { edge: usize, at: Coord, fraction: f64 },
}

struct Span {
    edge: usize,
    lo: f64,
    hi: f64,
}

struct Trace {
    points: Vec<Coord>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    starts: Vec<Origin>,
    blocked_rows: HashSet<usize>,
}

/// Reused across start groups. Only endpoints of fully reached edges participate.
#[derive(Default)]
struct CycleScratch {
    full: Vec<bool>,
    roots: Vec<usize>,
    group: Vec<usize>,
    arcs: Vec<Vec<usize>>,
    state: Vec<u8>,
}

impl Trace {
    fn build(graph: &Graph, starts: &[(u64, Placed)], barriers: &[(u64, Placed)], p: &Json) -> Result<Self, String> {
        check()?;
        let mut pace = Pace::default();
        let direction = s(p, "direction");
        let mut cuts = BTreeMap::<usize, Vec<(Placed, Option<usize>)>>::new();
        for (id, &(_, p)) in starts.iter().enumerate() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            cuts.entry(p.seg).or_default().push((p, Some(id)));
        }
        for &(_, p) in barriers {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            cuts.entry(p.seg).or_default().push((p, None));
        }
        let mut trace = Self {
            points: vec![Coord::new(0., 0.); graph.nodes()],
            nodes: (0..graph.nodes()).map(|_| Node::default()).collect(),
            edges: Vec::new(),
            starts: vec![Origin::Vertex(0); starts.len()],
            blocked_rows: HashSet::new(),
        };
        for i in 0..graph.segments() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            let seg = graph.segment(i).ok_or("Trace Network: missing segment")?;
            if crate::network::collapsed(seg.from, seg.to) {
                continue;
            }
            trace.points[seg.a] = seg.from;
            trace.points[seg.b] = seg.to;
            let mut left = seg.a;
            let mut split = cuts.remove(&i).unwrap_or_default();
            // Geodesic distance from the first vertex can decrease along a long segment.
            split.sort_by(|a, b| a.0.fraction.total_cmp(&b.0.fraction));
            // Only barriers change the topology. For every interval between two
            // barriers, locate its starts without cutting each other's paths.
            let mut first = 0;
            let mut from = 0.;
            let stops = split.iter().enumerate().filter_map(|(k, (p, id))| id.is_none().then_some((k, p.at, p.fraction)));
            for (end, at, to) in stops.chain(std::iter::once((split.len(), seg.to, 1.))) {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                let next = if end == split.len() || distance(at, seg.to) < 1e-6 {
                    seg.b
                } else if distance(at, trace.points[left]) < 1e-6 {
                    left
                } else {
                    trace.points.push(at);
                    trace.nodes.push(Node::default());
                    trace.nodes.len() - 1
                };
                for (start, id) in &split[first..end] {
                    if pace.stop(4096) {
                        return Err(Cancelled.into());
                    }
                    let index = id.ok_or("Trace Network: missing start")?;
                    trace.starts[index] = if left == next || distance(start.at, trace.points[left]) < 1e-6 {
                        Origin::Vertex(left)
                    } else if distance(start.at, trace.points[next]) < 1e-6 {
                        Origin::Vertex(next)
                    } else {
                        Origin::Inside { edge: trace.edges.len(), at: start.at, fraction: (start.fraction - from) / (to - from) }
                    };
                }
                trace.link(left, next, seg.row, direction);
                if end < split.len() {
                    trace.nodes[next].stop = true;
                    trace.blocked_rows.insert(seg.row);
                }
                left = next;
                first = end + 1;
                from = to;
            }
        }
        Ok(trace)
    }

    fn link(&mut self, a: usize, b: usize, row: usize, direction: &str) {
        if a == b {
            return;
        }
        let edge = self.edges.len();
        let forward = direction != "upstream";
        let reverse = direction != "downstream";
        if forward {
            self.nodes[a].edges.push(edge);
        }
        if reverse {
            self.nodes[b].edges.push(edge);
        }
        self.edges.push(Edge { a, b, row, both: forward && reverse, length: distance(self.points[a], self.points[b]) });
    }

    /// Checks Cancel during traversal and immediately before and after sorting the
    /// spans. The sort and the subsequent interval merge each finish before the
    /// next check, which for the merge is at the start of cycle counting.
    fn walk(&self, starts: &[Origin], limit: f64, direction: &str) -> Result<Vec<Span>, String> {
        check()?;
        let mut pace = Pace::default();
        let mut spans = Vec::new();
        let mut queue = BinaryHeap::new();
        let mut seen = HashSet::new();
        // A virtual start reaches each allowed endpoint at its own cost. Endpoint
        // searches share the queue, but never pay for another start's split.
        let mut travel = |edge: usize, at: Coord, fraction: f64, back: bool, d: f64, queue: &mut BinaryHeap<_>| {
            let e = &self.edges[edge];
            let to = if back { e.a } else { e.b };
            let end = if back { 0. } else { 1. };
            let length = if fraction == 0. || fraction == 1. { e.length } else { distance(at, self.points[to]) };
            let reached = if length <= limit - d {
                if d + length < limit && !self.nodes[to].stop {
                    queue.push(Reverse(((d + length).to_bits(), to)));
                }
                end
            } else {
                fraction + (end - fraction) * cut_fraction(at, self.points[to], limit - d)
            };
            spans.push(Span { edge, lo: fraction.min(reached), hi: fraction.max(reached) });
        };
        for &start in starts {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            match start {
                Origin::Vertex(n) => queue.push(Reverse((0u64, n))),
                Origin::Inside { edge, at, fraction } => {
                    if direction != "upstream" {
                        travel(edge, at, fraction, false, 0., &mut queue);
                    }
                    if direction != "downstream" {
                        travel(edge, at, fraction, true, 0., &mut queue);
                    }
                }
            }
        }
        while let Some(Reverse((bits, n))) = queue.pop() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            let d = f64::from_bits(bits);
            if self.nodes[n].stop || d >= limit || !seen.insert(n) {
                continue;
            }
            for &i in &self.nodes[n].edges {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                let back = self.edges[i].b == n;
                travel(i, self.points[n], if back { 1. } else { 0. }, back, d, &mut queue);
            }
        }
        // Merge only touching or overlapping intervals, preserving gaps and segment order.
        check()?;
        spans.sort_unstable_by(|a, b| a.edge.cmp(&b.edge).then_with(|| a.lo.total_cmp(&b.lo)));
        check()?;
        spans.dedup_by(|next, prev| {
            // Opposing cuts can round to adjacent fractions at a common endpoint.
            if prev.edge != next.edge || next.lo - prev.hi > 2. * f64::EPSILON {
                return false;
            }
            prev.hi = prev.hi.max(next.hi);
            true
        });
        Ok(spans)
    }

    /// Contract two-way portions before counting directed back edges. Visiting a
    /// two-way shortcut first can otherwise hide a return through a directed path.
    /// The initial buffer allocations and the sort of touched nodes each run to
    /// completion between Cancel checks.
    fn cycles(&self, reach: &[Span], scratch: &mut CycleScratch) -> Result<usize, String> {
        check()?;
        let mut pace = Pace::default();
        let CycleScratch { full, roots, group, arcs, state } = scratch;
        roots.clear();
        for span in reach {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            if span.lo == 0. && span.hi == 1. {
                if full.is_empty() {
                    full.resize(self.edges.len(), false);
                    group.resize(self.nodes.len(), usize::MAX);
                    arcs.resize_with(self.nodes.len(), Vec::new);
                    state.resize(self.nodes.len(), 0);
                }
                full[span.edge] = true;
                let e = &self.edges[span.edge];
                for n in [e.a, e.b] {
                    if state[n] == 0 {
                        state[n] = 1;
                        roots.push(n);
                    }
                }
            }
        }
        if roots.is_empty() {
            return Ok(0);
        }
        // Keep the original node order: the directed DFS back-edge count depends on it.
        check()?;
        roots.sort_unstable();
        check()?;
        let mut count = 0;
        let mut pending = Vec::new();
        for &root in roots.iter() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            state[root] = 0;
            if group[root] != usize::MAX || self.nodes[root].stop {
                continue;
            }
            group[root] = root;
            pending.push((root, usize::MAX));
            while let Some((n, parent)) = pending.pop() {
                for &i in &self.nodes[n].edges {
                    if pace.stop(4096) {
                        return Err(Cancelled.into());
                    }
                    let e = &self.edges[i];
                    let to = if e.a == n { e.b } else { e.a };
                    if i == parent || !full[i] || self.nodes[to].stop {
                        continue;
                    }
                    if !e.both {
                        arcs[root].push(to);
                    } else if group[to] == usize::MAX {
                        group[to] = root;
                        pending.push((to, i));
                    } else if n < to {
                        // Count each surplus edge once.
                        count += 1;
                    }
                }
            }
        }
        let mut stack = Vec::new();
        for &root in roots.iter() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            if state[root] != 0 || arcs[root].is_empty() {
                continue;
            }
            stack.push((root, 0));
            state[root] = 1;
            while let Some((n, k)) = stack.pop() {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                let Some(&target) = arcs[n].get(k) else {
                    state[n] = 2;
                    continue;
                };
                stack.push((n, k + 1));
                let to = group[target];
                match state[to] {
                    0 => {
                        state[to] = 1;
                        stack.push((to, 0));
                    }
                    1 => count += 1,
                    _ => {}
                }
            }
        }
        for &n in roots.iter() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            group[n] = usize::MAX;
            arcs[n].clear();
            state[n] = 0;
        }
        for span in reach {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            full[span.edge] = false;
        }
        Ok(count)
    }
}

#[test]
fn cycles_keep_node_order_and_clear_only_the_reached_subgraph_between_starts() {
    let mut trace = Trace {
        points: (0..1000).map(|i| Coord::new(i as f64 / 1000., 0.)).collect(),
        nodes: (0..1000).map(|_| Node::default()).collect(),
        edges: Vec::new(),
        starts: Vec::new(),
        blocked_rows: HashSet::new(),
    };
    // DFS from 0 finds one back edge. Starting at the first edge's source (1) finds two.
    for (a, b) in [(1, 0), (0, 1), (0, 2), (2, 1)] {
        trace.link(a, b, 0, "downstream");
    }
    trace.link(3, 4, 1, "connected");
    let reach: Vec<_> = (0..5).map(|edge| Span { edge, lo: 0., hi: 1. }).collect();
    let mut scratch = CycleScratch::default();
    for _ in 0..2 {
        assert_eq!(trace.cycles(&reach[..4], &mut scratch).unwrap(), 1);
        assert_eq!(scratch.roots, [0, 1, 2]);
        assert_eq!(trace.cycles(&reach[..1], &mut scratch).unwrap(), 0);
        assert_eq!(scratch.roots, [0, 1]);
        assert_eq!(trace.cycles(&reach[4..], &mut scratch).unwrap(), 0);
        assert_eq!(scratch.roots, [3, 4]);
    }
    trace.nodes[1].stop = true;
    assert_eq!(trace.cycles(&reach, &mut scratch).unwrap(), 0);
}

// Invert the geodesic length along the coordinate segment, including at the antimeridian.
fn cut_fraction(a: Coord, b: Coord, meters: f64) -> f64 {
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..54 {
        let mid = (lo + hi) * 0.5;
        match distance(a, along(a, b, mid)).total_cmp(&meters) {
            std::cmp::Ordering::Equal => return mid,
            std::cmp::Ordering::Less => lo = mid,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    (lo + hi) * 0.5
}

// Bound both the row list and the graph before allocating either, even on a cache miss.
pub(super) fn check_size(ds: &Dataset, sel: &[usize], points: usize, budget: usize) -> Result<(), String> {
    let mut pace = Pace::default();
    let mut size = 0usize;
    let projected = !ds.lonlat_conversion()?.is_identity();
    for row in selected_rows(sel, ds.features.len()) {
        if pace.stop(4096) {
            return Err(Cancelled.into());
        }
        let mut count = 0usize;
        let mut scratch = 0usize;
        if let Some(Geometry::Line(parts)) = ds.features.geometry(row) {
            for part in parts {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                count = count.saturating_add(part.len().saturating_sub(1));
                // Reprojection copies a row at a time, including parts with no edges.
                if projected {
                    scratch = scratch.saturating_add(1).saturating_add(part.len());
                    if scratch > budget {
                        return Err("Trace Network: too many parts or vertices to reproject. Split the line into smaller features".into());
                    }
                }
            }
        }
        size = size.saturating_add(count.max(1));
        if points.saturating_add(size) > budget || (!crate::control::uncapped() && points.saturating_mul(size) > 50_000_000) {
            return Err("Trace Network: too many segments or points. Select a smaller network or fewer points".into());
        }
    }
    Ok(())
}

/// Checks Cancel between spans. Recording original coordinates for one projected
/// row runs to completion before the next check.
pub(in crate::tools) fn run(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    const TOOL: &str = "Trace Network";
    check()?;
    let mut pace = Pace::default();
    let mut args = p.clone();
    // A trace never multiplies distance by the service area's cost field.
    if let Some(obj) = args.as_object_mut() {
        obj.remove("costField");
    }
    let no_barriers = p.get("barriers").is_none_or(|v| v.is_null() || v.as_str() == Some(""));
    // Snapping scans every segment per point, including points eventually rejected.
    let mut points = 0usize;
    for key in ["starts", "barriers"] {
        if key == "barriers" && no_barriers {
            continue;
        }
        let ds = input(inp, p, key)?;
        let sel = selection_of(inp, p, key);
        points = points.saturating_add(if sel.is_empty() { ds.features.len() } else { sel.len() });
    }
    let ds = input(inp, p, "network")?;
    check_size(ds, selection_of(inp, p, "network"), points, rustgis_data::memory::planned(4096, 20_000_000, 1024))?;
    let mut net = network(inp, &args, TOOL)?;
    let mut collapsed = 0;
    let mut ambiguous = false;
    for i in 0..net.graph.segments() {
        if pace.stop(4096) {
            return Err(Cancelled.into());
        }
        if let Some(s) = net.graph.segment(i)
            && crate::network::collapsed(s.from, s.to)
        {
            ambiguous |= s.a != s.b;
            collapsed += 1;
        }
    }
    if collapsed == net.graph.segments() {
        return Err(format!("{TOOL}: '{}' has only collapsed segments", ds.name));
    }
    if ambiguous {
        return Err(format!(
            "Trace Network: '{}' has consecutive vertices at the same location with different longitudes. Use one longitude for each such vertex across the network and remove duplicate points",
            ds.name
        ));
    }
    if collapsed > 0 {
        net.losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedGeometry,
            text: format!("{TOOL}: {collapsed} collapsed segment(s) of '{}' were left out", ds.name),
        });
    }
    let (starts, other) = if no_barriers {
        place(inp, p, "starts", None, &mut net, TOOL)?
    } else {
        place_roles(inp, p, "starts", "barriers", &mut net, TOOL)?
    };
    let barriers: &[_] = if no_barriers { &[] } else { other.as_ref().unwrap_or(&starts) };
    let limit = if p.get("limit").is_none_or(|v| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty())) {
        f64::INFINITY
    } else {
        num(p, "limit")
            .map(|v| v * net.unit_m)
            .filter(|v| v.is_finite() && *v > 0.)
            .ok_or("Trace Network: limit must be a positive distance")?
    };
    let selection = s(p, "result") == "selection";
    let separate = p["perStart"] == true;
    if selection && separate {
        return Err("Trace Network: Separate Starts requires features".into());
    }
    let mut out = Dataset::new(
        out_name(p, format!("{}_Trace", net.ds.name)),
        GeometryType::Polyline,
        vec![
            Field::new("start_fid", FieldType::Integer),
            Field::new("length", FieldType::Double),
            Field::new("line_count", FieldType::Integer),
        ],
    );
    out.held_in = net.ds.coord_crs();
    out.crs = net.ds.crs;
    let convert = Crs::LonLat.to(if selection { Crs::LonLat } else { out.held_in })?;
    let mut held = rustgis_data::HeldPlaces::default();
    let mut held_row = None;
    const UNREPRESENTABLE: &str =
        "Trace Network: cannot represent the reached line in the network coordinate system. Use selection instead";
    let include_barriers = p["includeBarriers"] != false;
    let mut selected = Vec::new();
    let mut total = 0usize;
    let mut cycles = 0usize;
    let start_name = &input(inp, p, "starts")?.name;
    let mut empty = 0usize;
    let mut examples = Vec::new();
    let max_parts = rustgis_data::memory::planned(4096, 20_000_000, 256);
    let groups = starts.chunks(if separate { 1 } else { starts.len().max(1) });
    let visits = net.graph.nodes() + net.graph.segments() + 2 * points;
    // Non-stoppable runs must not scan an entire network once per start without a bound.
    if !crate::control::uncapped() && groups.len().saturating_mul(visits) > 50_000_000 {
        return Err("Trace Network: too many visits. Combine starts or select fewer features".into());
    }
    let trace = Trace::build(&net.graph, &starts, barriers, p)?;
    let mut scratch = CycleScratch::default();
    begin(groups.len());
    for (index, group) in groups.enumerate() {
        check()?;
        reached(index);
        let origins = if separate { &trace.starts[index..=index] } else { &trace.starts[..] };
        let reach = trace.walk(origins, limit, s(p, "direction"))?;
        cycles += trace.cycles(&reach, &mut scratch)?;
        let mut rows = HashSet::new();
        let mut parts = Vec::new();
        let mut length = 0.;
        for span in reach {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            let edge = &trace.edges[span.edge];
            if (!include_barriers && trace.blocked_rows.contains(&edge.row)) || (selection && rows.contains(&edge.row)) {
                continue;
            }
            // A positive fraction can round back to the vertex at a distance limit.
            let a = trace.points[edge.a];
            let b = trace.points[edge.b];
            let from = along(a, b, span.lo);
            let to = along(a, b, span.hi);
            if crate::network::collapsed(from, to) {
                continue;
            }
            rows.insert(edge.row);
            if selection {
                continue;
            }
            if (from.x - to.x).abs() > 180. {
                return Err("Trace Network: a reached line would cross the map at the antimeridian. Use selection instead".into());
            }
            let part = if convert.is_identity() {
                [from, to]
            } else {
                // Spans are in segment order. Keep the original endpoints for just
                // this row, including Web Mercator northings beyond the map edge.
                if held_row != Some(edge.row) {
                    held = rustgis_data::HeldPlaces::default();
                    if let Some(line) = ds.features.geometry(edge.row) {
                        out.hold_places(line, None, &mut held);
                    }
                    held_row = Some(edge.row);
                }
                let own = |c: Coord| {
                    if let Some(at) = held.get(c) {
                        return Ok(at);
                    }
                    if out.held_in == Crs::WebMercator && c.y.abs() > rustgis_geom::MAX_LAT {
                        return Err(UNREPRESENTABLE);
                    }
                    convert.point(c).filter(|c| c.is_finite()).ok_or(UNREPRESENTABLE)
                };
                let part = [own(from)?, own(to)?];
                // A cut can round to the projection of the original vertex, even
                // when that projection differs slightly from the stored vertex.
                if (held.get(from).is_none() && convert.point(to) == Some(part[0]))
                    || (held.get(to).is_none() && convert.point(from) == Some(part[1]))
                {
                    return Err(UNREPRESENTABLE.into());
                }
                part
            };
            if part[0] == part[1] {
                return Err(UNREPRESENTABLE.into());
            }
            total += 1;
            if total > max_parts {
                return Err("Trace Network: too many parts. Reduce the limit or combine starts".into());
            }
            length += distance(from, to);
            parts.push(part.to_vec());
        }
        if rows.is_empty() {
            if separate && let [(id, _)] = group {
                empty += 1;
                if examples.len() < 4 {
                    examples.push(id.cast_signed().to_string());
                }
            } else {
                net.notes.push(format!("{TOOL}: 1 trace(s) reached no lines"));
            }
            continue;
        }
        if selection {
            selected.extend(rows);
            selected.sort_unstable();
        } else {
            let id = match group {
                [(id, _)] => Value::Int(id.cast_signed()),
                _ => Value::Null,
            };
            out.push(Some(Geometry::Line(parts)), vec![id, Value::Float(length / net.unit_m), Value::Int(rows.len() as i64)]);
        }
    }
    if empty > 0 {
        if empty > examples.len() {
            examples.push("…".into());
        }
        let ids = examples.join(", ");
        net.losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedFeature,
            text: format!("{TOOL}: {empty} start(s) of '{start_name}' reached no lines and produced no feature (IDs: {ids})"),
        });
    }
    if cycles > 0 {
        net.notes.push(format!("{TOOL}: detected {cycles} cycle back edge(s) across traces"));
    }
    let output = if selection { Output::Selection { layer: net.ds.name.clone(), rows: selected } } else { Output::Layer(out) };
    net.notes.insert(0, format!("{TOOL}: traced from {} point(s)", starts.len()));
    Ok(ToolResult { output, messages: net.notes, losses: net.losses })
}
