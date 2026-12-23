//! A Shapefile written in another system while datum grids arrive is refused, as its parts would
//! describe some rows by one conversion and others by another (it converts each row as it writes
//! it, after sizing its columns). Its own test binary: grids are process-wide.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustgis_data::raster::{Crs, crs};
use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};

/// Says grids arrived at its `at`th look at Cancel.
struct Arrives {
    at: usize,
    looks: AtomicUsize,
}

impl rustgis_data::progress::Probe for Arrives {
    fn cancelled(&self) -> bool {
        if self.looks.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
            crs::grids_changed();
        }
        false
    }
    fn begin(&self, _: u64) {}
    fn advance(&self, _: u64) {}
}

#[test]
fn a_shapefile_written_as_grids_arrive_is_refused_and_leaves_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let nad27 = Crs::Epsg(4267);
    let mut ds = Dataset::new("points", GeometryType::Point, vec![Field::new("n", FieldType::Integer)]);
    for i in 0..5_000i32 {
        ds.push(Some(Geometry::Point(Coord::new(-100.0 + f64::from(i) * 1e-4, 40.0))), vec![Value::Int(i64::from(i))]);
    }
    (ds.held_in, ds.crs) = (nad27, Some(nad27));
    {
        let ext = "shp";
        let path = dir.path().join(format!("out.{ext}"));
        std::fs::write(&path, b"before").unwrap();
        let written = {
            let _probe = rustgis_data::progress::install(Some(Arc::new(Arrives { at: 20, looks: AtomicUsize::new(0) })));
            rustgis_data::io::write_path_in(&ds, &path, Crs::LonLat)
        };
        let e = written.unwrap_err().to_string();
        assert!(e.contains("datum grids became available"), ".{ext}: {e}");
        assert_eq!(std::fs::read(&path).unwrap(), b"before", ".{ext}");
        // With no grid arriving, it is written.
        rustgis_data::io::write_path_in(&ds, &path, Crs::LonLat).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), b"before", ".{ext}");
    }
}
