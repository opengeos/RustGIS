//! Throwaway probe: peak memory and time of one off-screen frame with labels. Run one scenario per
//! process: PROBE=points|polys|manyverts, PROBE_LABELS=0 turns the labels off.
#![cfg(target_os = "linux")]
use rustgis_data::{Dataset, Field, FieldType, Geometry, GeometryType, Value};
use rustgis_geom::Coord;
use rustgis_map::{Camera, Map};
use rustgis_render::{View, render_offscreen};

fn hwm() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let l = s.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap();
    l.trim().trim_end_matches("kB").trim().parse::<u64>().unwrap() / 1024
}
fn rss() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    let l = s.lines().find_map(|l| l.strip_prefix("VmRSS:")).unwrap();
    l.trim().trim_end_matches("kB").trim().parse::<u64>().unwrap() / 1024
}

#[test]
fn probe() {
    let Ok(which) = std::env::var("PROBE") else { return };
    let mut rng = 12345u64;
    let mut next = move || {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (rng >> 33) as f64 / (1u64 << 31) as f64
    };
    let (kind, n, verts) = match which.as_str() {
        "points" => (GeometryType::Point, 500_000, 0),
        "polys" => (GeometryType::Polygon, 2_000, 5_000),
        "manyverts" => (GeometryType::Polygon, 100_000, 100),
        other => panic!("unknown scenario {other}"),
    };
    let mut d = Dataset::new("probe", kind, vec![Field::new("name", FieldType::Text)]);
    for i in 0..n {
        let (cx, cy) = (next() * 10.0, next() * 6.0);
        let g = if verts == 0 {
            Geometry::Point(Coord::new(cx, cy))
        } else {
            let r = 0.02;
            let ring: Vec<Coord> = (0..=verts)
                .map(|k| {
                    let a = (k % verts) as f64 / verts as f64 * std::f64::consts::TAU;
                    Coord::new(cx + r * a.cos(), cy + r * a.sin())
                })
                .collect();
            Geometry::Polygon(vec![vec![ring]])
        };
        d.push(Some(g), vec![Value::Text(format!("feature {i}"))]);
    }
    let mut m = Map::new("probe");
    let id = m.add_dataset(d);
    let labels = std::env::var("PROBE_LABELS").map_or(true, |v| v != "0");
    if let Some(l) = m.layer_mut(id) {
        l.labels.enabled = labels;
        l.labels.default.field = "name".into();
    }
    let camera = Camera::new(rustgis_geom::lonlat_to_merc(Coord::new(5.0, 3.0)), 1200.0);
    m.camera = camera;
    let view = View { width: 1200.0, height: 800.0, pixels_per_point: 1.0, camera, sky: false };
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let (held, base) = (rss(), hwm());
    let t = std::time::Instant::now();
    let f = render_offscreen(&mut m, &view).unwrap();
    let ms = t.elapsed().as_millis();
    let mut h = 1469598103934665603u64;
    for l in &f.labels {
        for b in l.text.bytes().chain(l.x.to_bits().to_le_bytes()).chain(l.y.to_bits().to_le_bytes()).chain(l.angle.map_or(0, |a| a.to_bits()).to_le_bytes()) {
            h = (h ^ u64::from(b)).wrapping_mul(1099511628211);
        }
    }
    println!("PROBE hash={h:016x} {which} labels={labels}: placed={} peak=+{} MB (held {held} MB) {ms} ms", f.labels.len(), hwm() - base);
}
