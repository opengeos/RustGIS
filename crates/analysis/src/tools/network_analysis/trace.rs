//! Trace on a private split of the cached graph. No route or service area sees the cuts.
use super::*;
use crate::control::{Cancelled, Pace, begin, check, reached};
use rustgis_geom::wgs84_distance_m as distance;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

// Text parameters also accept JSON objects from scripts.
fn option(p: &Json, key: &str) -> Result<Json, String> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(Json::Null),
        Some(Json::String(t)) if t.trim().is_empty() => Ok(Json::Null),
        Some(Json::String(t)) => serde_json::from_str(t).map_err(|e| format!("Trace Network: invalid {key}: {e}")),
        Some(v) => Ok(v.clone()),
    }
}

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

struct Trace {
    points: Vec<Coord>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    starts: Vec<(u64, usize)>,
    blocked_rows: HashSet<usize>,
}

impl Trace {
    fn build(graph: &Graph, starts: &[(u64, Placed)], barriers: &[(u64, Placed)], p: &Json) -> Result<Self, String> {
        check()?;
        let mut pace = Pace::default();
        let direction = s(p, "direction");
        let mut cuts = BTreeMap::<usize, Vec<(Placed, Option<u64>)>>::new();
        for &(id, p) in starts {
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
            starts: Vec::new(),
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
            for (p, id) in split {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                let next = if distance(p.at, seg.to) < 1e-6 {
                    seg.b
                } else if distance(p.at, trace.points[left]) < 1e-6 {
                    left
                } else {
                    trace.points.push(p.at);
                    trace.nodes.push(Node::default());
                    trace.nodes.len() - 1
                };
                trace.link(left, next, seg.row, direction);
                if let Some(id) = id {
                    trace.starts.push((id, next));
                } else {
                    trace.nodes[next].stop = true;
                    trace.blocked_rows.insert(seg.row);
                }
                left = next;
            }
            trace.link(left, seg.b, seg.row, direction);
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

    fn walk(&self, starts: &[(u64, usize)], limit: f64) -> Result<Vec<[f64; 2]>, String> {
        check()?;
        let mut pace = Pace::default();
        let mut reach = vec![[0.; 2]; self.edges.len()];
        let mut queue = BinaryHeap::new();
        let mut seen = HashSet::new();
        for &(_, n) in starts {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            queue.push(Reverse((0u64, n)));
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
                let e = &self.edges[i];
                let back = e.b == n;
                let to = if back { e.a } else { e.b };
                let length = (limit - d).min(e.length);
                let slot = &mut reach[i][usize::from(back)];
                *slot = f64::max(*slot, length);
                if length >= e.length && !seen.contains(&to) {
                    queue.push(Reverse(((d + e.length).to_bits(), to)));
                }
            }
        }
        Ok(reach)
    }

    // Contract the two-way portions before counting directed back edges. Otherwise
    // visiting a two-way shortcut first can hide a return through a directed path.
    fn cycles(&self, reach: &[[f64; 2]]) -> Result<usize, String> {
        check()?;
        let mut pace = Pace::default();
        let mut group = vec![usize::MAX; self.nodes.len()];
        let mut arcs = vec![Vec::new(); self.nodes.len()];
        let mut count = 0;
        let mut pending = Vec::new();
        for root in 0..self.nodes.len() {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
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
                    let [left, right] = reach[i];
                    if i == parent || left + right < e.length || self.nodes[to].stop {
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
        let mut state = vec![0u8; self.nodes.len()];
        let mut stack = Vec::new();
        for root in 0..arcs.len() {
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
        Ok(count)
    }
}

// Invert the geodesic length along the coordinate segment, including at the antimeridian.
fn cut(a: Coord, b: Coord, meters: f64) -> Coord {
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..48 {
        let mid = (lo + hi) * 0.5;
        if distance(a, along(a, b, mid)) < meters {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    along(a, b, (lo + hi) * 0.5)
}

// Bound both the row list and the graph before allocating either, even on a cache miss.
pub(super) fn check_size(ds: &Dataset, sel: &[usize], points: usize, budget: usize) -> Result<(), String> {
    let mut pace = Pace::default();
    let mut size = 0usize;
    for row in selected_rows(sel, ds.features.len()) {
        if pace.stop(4096) {
            return Err(Cancelled.into());
        }
        let mut count = 0usize;
        if let Some(Geometry::Line(parts)) = ds.features.geometry(row) {
            for part in parts {
                if pace.stop(4096) {
                    return Err(Cancelled.into());
                }
                count = count.saturating_add(part.len().saturating_sub(1));
            }
        }
        size = size.saturating_add(count.max(1));
        if points.saturating_add(size) > budget || (!crate::control::uncapped() && points.saturating_mul(size) > 50_000_000) {
            return Err("Trace Network: too many segments or points. Select a smaller network or fewer points".into());
        }
    }
    Ok(())
}

pub(in crate::tools) fn run(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    const TOOL: &str = "Trace Network";
    check()?;
    let mut pace = Pace::default();
    let mut args = p.clone();
    // A trace never multiplies distance by the service area's cost field.
    if let Some(obj) = args.as_object_mut() {
        obj.remove("costField");
    }
    let limit_arg = option(p, "limit")?;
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
    for i in 0..net.graph.segments() {
        if pace.stop(4096) {
            return Err(Cancelled.into());
        }
        if net.graph.segment(i).is_some_and(|s| crate::network::collapsed(s.from, s.to)) {
            collapsed += 1;
        }
    }
    if collapsed == net.graph.segments() {
        return Err(format!("{TOOL}: '{}' has only collapsed segments", ds.name));
    }
    if collapsed > 0 {
        net.losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedGeometry,
            text: format!("{TOOL}: {collapsed} collapsed segment(s) of '{}' were left out", ds.name),
        });
    }
    let starts = place(inp, p, "starts", &mut net, TOOL)?;
    let barriers = if no_barriers { Vec::new() } else { place(inp, p, "barriers", &mut net, TOOL)? };
    let limit = if limit_arg.is_null() {
        f64::INFINITY
    } else {
        limit_arg
            .as_f64()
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
    let convert = Crs::LonLat.to(out.held_in)?;
    let own =
        |c| convert.point(c).filter(|c| c.is_finite()).ok_or("Trace Network: cannot represent the result in the network coordinate system");
    let include_barriers = p["includeBarriers"] != false;
    let mut selected = Vec::new();
    let mut total = 0usize;
    let mut cycles = 0usize;
    let mut empty = 0usize;
    let max_parts = rustgis_data::memory::planned(4096, 20_000_000, 256);
    let groups = starts.chunks(if separate { 1 } else { starts.len().max(1) });
    let visits = net.graph.nodes() + net.graph.segments() + 2 * points;
    // Non-stoppable runs must not scan an entire network once per start without a bound.
    if !crate::control::uncapped() && groups.len().saturating_mul(visits) > 50_000_000 {
        return Err("Trace Network: too many visits. Combine starts or select fewer features".into());
    }
    begin(groups.len());
    for (index, group) in groups.enumerate() {
        check()?;
        reached(index);
        // A split changes the sum of geodesic lengths. Independent starts must not cut each other's paths.
        let trace = Trace::build(&net.graph, group, &barriers, p)?;
        let reach = trace.walk(&trace.starts, limit)?;
        cycles += trace.cycles(&reach)?;
        let mut rows = HashSet::new();
        let mut parts = Vec::new();
        let mut length = 0.;
        for (edge, [left, right]) in trace.edges.iter().zip(reach) {
            if pace.stop(4096) {
                return Err(Cancelled.into());
            }
            if !include_barriers && trace.blocked_rows.contains(&edge.row) {
                continue;
            }
            if left + right <= 0. {
                continue;
            }
            rows.insert(edge.row);
            if selection {
                continue;
            }
            let a = trace.points[edge.a];
            let b = trace.points[edge.b];
            let mut add = |from, to| -> Result<(), String> {
                total += 1;
                if total > max_parts {
                    return Err("Trace Network: too many parts. Reduce the limit or combine starts".into());
                }
                length += distance(from, to);
                parts.push(vec![own(from)?, own(to)?]);
                Ok(())
            };
            if left + right >= edge.length {
                add(a, b)?;
            } else {
                if left > 0. {
                    add(a, cut(a, b, left))?;
                }
                if right > 0. {
                    add(cut(b, a, right), b)?;
                }
            }
        }
        if rows.is_empty() {
            empty += 1;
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
    if cycles > 0 {
        net.notes.push(format!("{TOOL}: detected {cycles} cycle back edge(s) across traces"));
    }
    if empty > 0 {
        net.notes.push(format!("{TOOL}: {empty} trace(s) reached no lines"));
    }
    let output = if selection { Output::Selection { layer: net.ds.name.clone(), rows: selected } } else { Output::Layer(out) };
    net.notes.insert(0, format!("{TOOL}: traced from {} point(s)", starts.len()));
    Ok(ToolResult { output, messages: net.notes, losses: net.losses })
}
