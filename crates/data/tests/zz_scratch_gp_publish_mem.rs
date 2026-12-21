//! Scratch measurement, not committed.
#![cfg(target_os = "linux")]
use rustgis_data::Value;
use rustgis_data::sync::{FileSync, Synced};

fn peak() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find_map(|l| l.strip_prefix("VmHWM:")).unwrap().trim().trim_end_matches("kB").trim().parse::<u64>().unwrap() * 1024
}
fn rss() -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap();
    s.lines().find_map(|l| l.strip_prefix("VmRSS:")).unwrap().trim().trim_end_matches("kB").trim().parse::<u64>().unwrap() * 1024
}

#[test]
#[ignore = "scratch"]
fn measure() {
    let path = std::path::PathBuf::from(std::env::var("GP_PATH").unwrap());
    let file = std::fs::metadata(&path).unwrap().len();
    let base = rss();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let t = std::time::Instant::now();
    let mut ds = rustgis_data::io::read_path(&path).unwrap().0;
    let read_s = t.elapsed().as_secs_f64();
    let layer = rss().saturating_sub(base);
    let read_peak = peak().saturating_sub(base);
    let synced = Synced::record(FileSync::read(&path).unwrap(), &ds).unwrap();
    let f = (0..ds.fields.len()).find(|&i| ds.fields[i].ty == rustgis_data::FieldType::Text).unwrap();
    ds.features.set_value(0, f, Value::Text("Someone else".into()));
    let held = rss();
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let t = std::time::Instant::now();
    let r = rustgis_data::publish::geoparquet(&ds, &path, &synced);
    let pub_s = t.elapsed().as_secs_f64();
    let grew = peak().saturating_sub(held);
    match &r {
        Ok(p) => eprintln!("published {} rows", p.features),
        Err(e) => eprintln!("refused: {e}"),
    }
    eprintln!(
        "RESULT file={} MiB rows={} fields={} layer={} MiB read_peak={} MiB read={read_s:.1}s publish_growth={} MiB ({:.2}x layer) publish={pub_s:.1}s new_file={} MiB",
        file >> 20,
        ds.features.len(),
        ds.fields.len(),
        layer >> 20,
        read_peak >> 20,
        grew >> 20,
        grew as f64 / layer as f64,
        std::fs::metadata(&path).unwrap().len() >> 20
    );
}
