//! One geometry for the highest return and ground IDW.
use super::*;
use crate::{control, warp::Grid};
use rustgis_data::raster::{ColorHint, Raster, geotiff};

#[derive(Clone, Copy, Default)]
struct Ground {
    nearest: f64,
    sum: f64,
    weight: f64,
}

impl Ground {
    // Scale weights by the nearest distance so close points cannot overflow.
    // Coincident returns share the estimate equally and override other points.
    fn add(&mut self, distance: f64, z: f64) {
        if self.weight == 0.0 {
            self.nearest = distance;
        } else if distance < self.nearest {
            let scale = (distance / self.nearest).powi(2);
            self.sum *= scale;
            self.weight *= scale;
            self.nearest = distance;
        }
        let w = if distance == self.nearest { 1.0 } else { (self.nearest / distance).powi(2) };
        self.sum += w * z;
        self.weight += w;
    }
}

pub(super) fn grid(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    let ds = input(inp, p, "input")?;
    let crs = ds.crs.filter(|c| crate::works_in(*c)).ok_or("Use points with a known local projected CRS")?;
    let project = ds.coord_crs().to(crs)?;
    let numeric_field = |name: &str| {
        let i = find_field_case_insensitive(ds, name)?;
        ds.fields[i].ty.is_numeric().then_some(i).ok_or_else(|| format!("Use a numeric '{name}' field"))
    };
    let elevation = numeric_field("z")?;
    let class = numeric_field("classification")?;
    let radius = num(p, "radius").filter(|r| r.is_finite() && *r > 0.0).ok_or("Set a positive ground search radius")?;
    let sel = selection_of(inp, p, "input");
    let rows = || selected_rows(sel, ds.features.len());
    let count = if sel.is_empty() { ds.features.len() } else { sel.len() };
    let point = |i: usize| -> Result<Coord, String> {
        let Some(Geometry::Point(c)) = ds.features.geometry(i) else {
            return Err(format!("Expected a single point at row {}", i + 1));
        };
        project.point(*c).filter(|q| q.x.is_finite() && q.y.is_finite()).ok_or_else(|| format!("Cannot project point at row {}", i + 1))
    };
    let reference = match p.get("grid") {
        None | Some(Json::Null) => "",
        Some(Json::String(name)) => name.as_str(),
        _ => return Err("Choose a reference raster by name".into()),
    };
    let mut mask = None;
    control::begin(count.saturating_mul(2));
    let g = if reference.is_empty() {
        let size =
            num(p, "cellSize").filter(|v| v.is_finite() && *v > 0.0).ok_or("Set a positive cell size or choose a reference raster")?;
        let (mut left, mut bottom, mut right, mut top) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (n, i) in rows().enumerate() {
            if n % 1024 == 0 {
                control::check()?;
                control::reached(n);
            }
            let q = point(i)?;
            left = left.min(q.x);
            right = right.max(q.x);
            bottom = bottom.min(q.y);
            top = top.max(q.y);
        }
        if !left.is_finite() {
            return Err("No points to define the grid".into());
        }
        // Use the same rounded origin as the binning pass. Adding half a cell
        // after division can lose the final row or column at a fractional edge.
        let min_x = left - size / 2.0;
        let max_y = top + size / 2.0;
        let span = |d: f64| ((d / size).floor() as usize).saturating_add(1);
        Grid { crs, min_x, max_y, cell_x: size, cell_y: size, width: span(right - min_x), height: span(max_y - bottom) }
    } else {
        if p.get("cellSize").is_some_and(|v| !v.is_null() && v.as_str() != Some("")) {
            return Err("Choose either a reference raster or a cell size".into());
        }
        let source = inp.raster(reference).ok_or("Reference raster not found")?;
        let r = source.raster;
        if r.overview.is_some() {
            return Err("Load the reference raster or a smaller crop at full resolution to match its grid".into());
        }
        if source.header_only || r.crs != crs || r.transform.pixel_width <= 0.0 || r.transform.pixel_height >= 0.0 {
            return Err("Use a loaded north-up raster in the points' projected CRS".into());
        }
        mask = Some(r);
        Grid::of(r)
    };
    let limit = rustgis_data::memory::planned(100_000, 32_000_000, 80);
    let len = g
        .width
        .checked_mul(g.height)
        .filter(|v| *v > 0 && *v <= limit)
        .ok_or_else(|| format!("Use a coarser grid or smaller extent (limit {limit} cells)"))?;
    let t = g.transform();
    if !t.is_valid() || g.min_x + g.cell_x == g.min_x || g.max_y - g.cell_y == g.max_y {
        return Err("Grid spacing is too small or invalid".into());
    }
    let inside = |x: usize, y: usize| mask.is_none_or(|r| r.value(0, x as i64, y as i64).is_some());
    let mut ground = vec![Ground::default(); len];
    let mut surface = vec![f32::NAN; len];
    let mut ignored = 0usize;
    for (n, i) in rows().enumerate() {
        if n % 256 == 0 {
            control::check()?;
            control::reached(count + n);
        }
        let q = point(i)?;
        let Some(z) = ds.value(i, elevation).as_f64().filter(|v| (*v as f32).is_finite()) else {
            ignored += 1;
            continue;
        };
        let code = ds
            .value(i, class)
            .as_f64()
            .filter(|v| (0.0..=255.0).contains(v) && v.fract() == 0.0)
            .ok_or_else(|| format!("Invalid classification at row {}", i + 1))?;
        let col = (q.x - g.min_x) / g.cell_x;
        let row = (g.max_y - q.y) / g.cell_y;
        let (x, y) = (col as usize, row as usize);
        if col >= 0.0 && row >= 0.0 && x < g.width && y < g.height && inside(x, y) {
            let cell = &mut surface[y * g.width + x];
            *cell = cell.max(z as f32);
        }
        if code != 2.0 {
            continue;
        }
        let range = |pos: f64, step: f64, end: usize| {
            let delta = radius / step;
            ((pos - delta).floor() as usize)..(((pos + delta).floor() as usize).saturating_add(1).min(end))
        };
        for j in range(row, g.cell_y, g.height) {
            control::check()?;
            for k in range(col, g.cell_x, g.width) {
                if k % 1024 == 0 {
                    control::check()?;
                }
                let c = t.to_world(k as f64 + 0.5, j as f64 + 0.5);
                let d = (q.x - c.x).hypot(q.y - c.y);
                if d <= radius && inside(k, j) {
                    ground[j * g.width + k].add(d, z);
                }
            }
        }
    }
    control::reached(count * 2);
    let mut terrain = Vec::with_capacity(len);
    for (i, cell) in ground.into_iter().enumerate() {
        if i % 1024 == 0 {
            control::check()?;
        }
        terrain.push(if cell.weight == 0.0 { f32::NAN } else { (cell.sum / cell.weight) as f32 });
    }
    let mut layers = Vec::new();
    for (label, values) in [("DTM", terrain), ("DSM", surface)] {
        control::check()?;
        let name = format!("{}_{label}", ds.name);
        let raster = Raster::new(&name, g.width as u32, g.height as u32, vec![values], t, crs, Some(f64::NAN), ColorHint::Gray, "Float32")
            .map_err(|e| e.to_string())?;
        let bytes = geotiff::write(&raster, 0).map_err(|e| e.to_string())?;
        layers.push(OutputLayer::Raster { file_name: format!("{name}.tif"), name, bytes });
    }
    let mut losses = Vec::new();
    if ignored > 0 {
        losses.push(rustgis_data::loss::LossMessage {
            code: rustgis_data::loss::LossCode::DroppedValue,
            text: format!("{}: skipped {ignored} points with missing or invalid z values", ds.name),
        });
    }
    Ok(ToolResult {
        output: Output::Layers(layers),
        losses,
        messages: vec![format!("LiDAR grid {} x {}. Elevations in source z units (unspecified).", g.width, g.height)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_data::raster::GeoTransform;
    use serde_json::json;

    struct Cloud(Dataset, Option<Raster>);
    impl Inputs for Cloud {
        fn dataset(&self, layer: &str) -> Option<&Dataset> {
            (layer == "points").then_some(&self.0)
        }
        fn selection(&self, _: &str) -> &[usize] {
            &[]
        }
        fn raster(&self, layer: &str) -> Option<crate::RasterInput<'_>> {
            let raster = self.1.as_ref()?;
            (layer == "ref").then_some(crate::RasterInput { raster, path: None, embedded: None, header_only: false })
        }
    }

    fn empty_points() -> Dataset {
        let mut ds = Dataset::new(
            "points",
            GeometryType::Point,
            vec![Field::new("z", FieldType::Double), Field::new("classification", FieldType::Integer)],
        );
        ds.held_in = Crs::Epsg(32618);
        ds.crs = Some(ds.held_in);
        ds
    }

    fn cloud() -> Cloud {
        let mut ds = empty_points();
        for (x, z, code) in [(0., 10., 2), (1., 40., 6), (2., 12., 2), (4., 19., 5), (1., 35., 6)] {
            ds.push(Some(Geometry::Point(Coord::new(500000.25 + x, 4500000.25))), vec![Value::Float(z), Value::Int(code)]);
        }
        Cloud(ds, None)
    }

    fn run(input: &Cloud, p: Json) -> (Vec<Raster>, Vec<String>) {
        let result = crate::run("lidarGrid", input, &p).unwrap_or_else(|e| panic!("{e}"));
        let Output::Layers(layers) = result.output else { panic!("expected rasters") };
        let grids = layers
            .into_iter()
            .map(|layer| {
                let OutputLayer::Raster { name, bytes, .. } = layer else { panic!("expected raster") };
                geotiff::read(std::io::Cursor::new(bytes), &name).unwrap_or_else(|e| panic!("{e}"))
            })
            .collect();
        (grids, result.messages)
    }

    #[test]
    fn roof_and_unobserved_edge_share_the_ground_grid() {
        let input = cloud();
        let params = json!({"input":"points","cellSize":1,"radius":1.1});
        let (r, _) = run(&input, params.clone());
        assert_eq!(r.len(), 2);
        for grid in &r {
            assert_eq!((grid.width, grid.height, grid.crs), (5, 1, Crs::Epsg(32618)));
            assert_eq!(grid.transform, r[0].transform);
        }
        assert_eq!(r[0].value(0, 1, 0), Some(11.0));
        assert_eq!(r[1].value(0, 1, 0), Some(40.0));
        assert_eq!(r[0].value(0, 4, 0), None);
        assert_eq!(r[1].value(0, 4, 0), Some(19.0));
        let codes = |grid: &Raster| (0..5).map(|x| grid.value(0, x, 0)).collect::<Vec<_>>();
        assert_eq!(codes(&r[0]), codes(&run(&input, params).0[0]));
        let (wide, _) = run(&input, json!({"input":"points","cellSize":1,"radius":3}));
        assert_eq!(wide[0].value(0, 4, 0), Some(12.));
        assert_eq!(wide[0].value(0, 0, 0), Some(10.0));
    }

    #[test]
    fn rejects_a_reduced_resolution_reference() {
        let mut input = cloud();
        let t = GeoTransform { origin_x: 499998.75, origin_y: 4500000.75, pixel_width: 2., pixel_height: -2. };
        let raster = Raster::new("ref", 4, 1, vec![vec![1.; 4]], t, Crs::Epsg(32618), None, ColorHint::Gray, "Float32")
            .unwrap_or_else(|e| panic!("{e}"));
        input.1 = Some(raster.read_at_step(2, (8, 2)));
        let result = crate::run("lidarGrid", &input, &json!({"input":"points","grid":"ref","radius":1}));
        assert!(matches!(result, Err(e) if e.contains("full resolution")));
    }

    #[test]
    fn shifted_reference_preserves_transform_and_nodata() {
        let mut input = cloud();
        let transform = GeoTransform { origin_x: 499998.75, origin_y: 4500000.75, pixel_width: 1., pixel_height: -1. };
        input.1 = Some(
            Raster::new(
                "ref",
                4,
                1,
                vec![vec![1., 1., f32::NAN, 1.]],
                transform,
                Crs::Epsg(32618),
                Some(f64::NAN),
                ColorHint::Gray,
                "Float32",
            )
            .unwrap_or_else(|e| panic!("{e}")),
        );
        let (r, _) = run(&input, json!({"input":"points","grid":"ref","radius":0.5}));
        for grid in &r {
            assert_eq!(grid.transform, transform);
            assert_eq!(grid.value(0, 2, 0), None);
        }
        assert_eq!(r[0].value(0, 0, 0), None);
        assert_eq!(r[0].value(0, 1, 0), Some(10.));
        assert_eq!(r[1].value(0, 3, 0), Some(12.));
        for size in [json!(1), json!(false), json!("invalid")] {
            let params = json!({"input":"points","grid":"ref","cellSize":size,"radius":1});
            assert!(matches!(crate::run("lidarGrid", &input, &params), Err(e) if e.contains("either")));
        }
        for grid in [json!(" ref"), json!(42)] {
            let params = json!({"input":"points","grid":grid,"radius":1});
            assert!(crate::run("lidarGrid", &input, &params).is_err());
        }
        assert!(crate::run("lidarGrid", &input, &json!({"input":"points","grid":42,"cellSize":1,"radius":1})).is_err());
    }

    #[test]
    fn rejects_boolean_elevations_and_classes() {
        for (index, name) in [(0, "z"), (1, "classification")] {
            let mut ds = empty_points();
            ds.fields[index].ty = FieldType::Boolean;
            let mut values = vec![Value::Float(8.), Value::Int(2)];
            values[index] = Value::Bool(true);
            ds.push(Some(Geometry::Point(Coord::new(500000., 4500000.))), values);
            let result = crate::run("lidarGrid", &Cloud(ds, None), &json!({"input":"points","cellSize":1,"radius":1}));
            assert!(matches!(result, Err(e) if e.contains(name) && e.contains("numeric")), "{name}");
        }
    }

    #[test]
    fn missing_elevations_are_counted_as_lost_values() {
        let mut input = cloud();
        let p = json!({"input":"points","cellSize":1,"radius":1});
        let losses = |input: &Cloud| crate::run("lidarGrid", input, &p).unwrap_or_else(|e| panic!("{e}")).losses;
        assert!(losses(&input).is_empty());
        for z in [Value::Null, Value::Float(f64::MAX)] {
            input.0.push(Some(Geometry::Point(Coord::new(500000.25, 4500000.25))), vec![z, Value::Int(2)]);
        }
        let lost = losses(&input);
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].code, rustgis_data::loss::LossCode::DroppedValue);
        assert!(lost[0].text.contains("points: skipped 2"));
    }

    #[test]
    fn planar_slope_interpolates_the_centre_and_preserves_exact_returns() {
        let mut input = cloud();
        for (x, z) in [(0., 14.), (2., 16.)] {
            input.0.push(Some(Geometry::Point(Coord::new(500000.25 + x, 4500002.25))), vec![Value::Float(z), Value::Int(2)]);
        }
        let (r, _) = run(&input, json!({"input":"points","cellSize":1,"radius":3}));
        assert_eq!(r[0].value(0, 1, 1), Some(13.));
        assert_eq!(r[1].value(0, 1, 1), None);
        assert_eq!(r[0].value(0, 2, 0), Some(16.));
    }

    #[test]
    fn fractional_cell_size_keeps_the_last_surface_return() {
        let mut ds = empty_points();
        for (x, z) in [(500000.25, 10.), (500001.3, 20.)] {
            ds.push(Some(Geometry::Point(Coord::new(x, 4500000.25))), vec![Value::Float(z), Value::Int(2)]);
        }
        let (r, _) = run(&Cloud(ds, None), json!({"input":"points","cellSize":0.3,"radius":0.3}));
        assert_eq!(r[1].value(0, 4, 0), Some(20.));
        assert_eq!(r[0].width, r[1].width);
    }

    #[test]
    fn radius_uses_the_centre_even_for_returns_inside_the_cell() {
        let mut ds = empty_points();
        // A neighbouring return is closer than the local one. Distinct elevations
        // distinguish which points actually contribute to the terrain.
        for (x, y, z) in [(0.0625, -0.0625, 10.), (1.0625, -0.5, 20.)] {
            ds.push(Some(Geometry::Point(Coord::new(x, y))), vec![Value::Float(z), Value::Int(2)]);
        }
        let transform = GeoTransform { origin_x: 0., origin_y: 0., pixel_width: 1., pixel_height: -1. };
        let grid = Raster::new("ref", 2, 1, vec![vec![1., 1.]], transform, ds.held_in, None, ColorHint::Gray, "Float32")
            .unwrap_or_else(|e| panic!("{e}"));
        let input = Cloud(ds, Some(grid));
        // Squared distances are 98/256 (local) and 81/256 (neighbour).
        for (radius, expected) in [(0.25, None), (0.5625, Some(20.)), (0.75, Some(2770. / 179.))] {
            let (r, _) = run(&input, json!({"input":"points","grid":"ref","radius":radius}));
            assert_eq!(r[0].value(0, 0, 0), expected);
            assert_eq!(r[1].value(0, 0, 0), Some(10.));
        }
    }

    #[test]
    fn rejects_bad_spacing_and_honours_cancellation() {
        let input = cloud();
        for size in [0., -1., 1e-15] {
            assert!(crate::run("lidarGrid", &input, &json!({"input":"points","cellSize":size,"radius":1})).is_err());
        }
        let stop = control::Control::cancelled_once_started();
        assert!(crate::run_with("lidarGrid", &input, &json!({"input":"points","cellSize":1,"radius":1}), &stop).is_err());
    }
}
