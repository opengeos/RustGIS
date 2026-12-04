//! Full-resolution spectral zones reduce one bounded source tile at a time.
use super::*;
use crate::image_grid::Source;
#[cfg(any(target_arch = "wasm32", test))]
use crate::render::rustgis_tiles::cache;
use crate::render::rustgis_tiles::cog;
#[cfg(test)]
use rustgis_data::Dataset;
#[cfg(any(target_arch = "wasm32", test))]
use std::sync::Mutex;

#[derive(Clone)]
pub(super) struct Identity {
    map: u64,
    id: u32,
    instance: u64,
    replacement: u64,
    data: std::sync::Weak<Vec<rustgis_data::Feature>>,
    crs: Crs,
    row: usize,
}
impl Identity {
    pub(super) fn capture(s: &Session, name: &str) -> Result<Self, String> {
        let polygon = s.map().layer_by_name(name).ok_or("no zone")?;
        Ok(Self {
            map: s.map().instance_id(),
            id: polygon.id,
            instance: polygon.instance_id(),
            replacement: polygon.replacement_revision(),
            data: polygon.dataset.features.allocation_key(),
            crs: polygon.dataset.coord_crs(),
            row: polygon.selection.first().copied().unwrap_or(0),
        })
    }
    pub(super) fn name<'a>(&self, s: &'a Session) -> Option<&'a str> {
        self.current(s).then(|| s.map().layer(self.id)).flatten().map(|layer| layer.name.as_str())
    }
    pub(super) fn current(&self, s: &Session) -> bool {
        s.map().instance_id() == self.map
            && s.map().layer(self.id).is_some_and(|l| {
                l.instance_id() == self.instance
                    && l.replacement_revision() == self.replacement
                    && l.dataset.coord_crs() == self.crs
                    && l.dataset.features.allocation_key().ptr_eq(&self.data)
                    && l.selection.first().copied().unwrap_or(0) == self.row
            })
    }
}
pub(super) struct Plan {
    source: Source,
    identity: Identity,
    path: String,
    name: String,
    raster: Arc<Raster>,
    crs: Crs,
    rings: Vec<Vec<Vec<Coord>>>,
}
pub(super) fn prepare(s: &Session, p: &Value) -> Result<Plan, String> {
    let name = spectral_zone(p).ok_or("no spectral zone")?;
    let (crs, rings) = zone_rings(s, name)?;
    let layer = s.map().layer_by_name(raster_name(s.map(), p)?).ok_or("no raster layer")?;
    let raster = layer.raster.as_ref().ok_or("no raster")?;
    Ok(Plan {
        source: Source::capture(s, layer.id)?,
        identity: Identity::capture(s, name)?,
        path: crate::service_logins::fetch_url(
            s.web_logins.is_anonymous() || layer.anonymous || raster.anonymous,
            raster.path.as_deref().ok_or("the in-place raster has no source file")?,
        ),
        name: layer.name.clone(),
        raster: raster.data.clone().ok_or("raster pixels are not loaded")?,
        crs,
        rings,
    })
}
struct Scan {
    plan: Plan,
    info: Arc<cog::Info>,
    reader: cog::area::Reader,
    cols: std::ops::Range<u32>,
    rows: std::ops::Range<u32>,
    next: (u32, u32),
    sums: Vec<f64>,
    count: u64,
    rounded: u64,
}
impl Scan {
    fn new(plan: Plan, info: Arc<cog::Info>) -> Result<Self, String> {
        let l = info.layout.levels.first().ok_or("no full-resolution grid")?;
        if info.layout.bands.max(1) != plan.raster.band_count() || info.layout.crs != plan.raster.crs {
            return Err("the source grid changed; reload the raster".into());
        }
        let reader = cog::area::Reader::new(info.clone(), plan.path.clone())?;
        let (cols, rows) = rasterops::zonal_window_on(&plan.raster, plan.crs, &plan.rings, &info.layout.transform, (l.width, l.height))?;
        let (tw, th) = (l.tile_width.max(1), l.tile_height.max(1));
        let cols = cols.start / tw..cols.end.div_ceil(tw);
        let rows = rows.start / th..rows.end.div_ceil(th);
        rustgis_data::progress::begin(
            (cols.end.saturating_sub(cols.start) as usize).saturating_mul(rows.end.saturating_sub(rows.start) as usize),
        );
        Ok(Self {
            sums: vec![0.; plan.raster.band_count()],
            next: (cols.start, rows.start),
            plan,
            info,
            reader,
            cols,
            rows,
            count: 0,
            rounded: 0,
        })
    }
    fn next(&self) -> Result<Option<u32>, String> {
        if self.cols.is_empty() || self.rows.is_empty() || self.next.1 >= self.rows.end {
            return Ok(None);
        }
        let l = self.info.layout.levels.first().ok_or("no full-resolution grid")?;
        self.next
            .1
            .checked_mul(l.across())
            .and_then(|i| i.checked_add(self.next.0))
            .map(Some)
            .ok_or("the zone's tile index is too large".into())
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn answer(&mut self, tile: cog::area::Tile) -> Result<(), String> {
        let all = (0..self.sums.len()).collect::<Vec<_>>();
        let (sums, n, rounded) = rasterops::zonal_sums_in(
            &tile.raster,
            self.plan.crs,
            &all,
            &self.plan.rings,
            &self.info.layout.transform,
            tile.origin,
            &|b, i| tile.rounded_at(b, i),
        )?;
        self.accept(sums, n, rounded)
    }
    fn accept(&mut self, sums: Vec<f64>, n: usize, rounded: u64) -> Result<(), String> {
        for (sum, part) in self.sums.iter_mut().zip(sums) {
            *sum += part;
        }
        self.count = self.count.checked_add(n as u64).ok_or("too many zone pixels")?;
        self.rounded = self.rounded.checked_add(rounded).ok_or("too many rounded zone values")?;
        self.next.0 += 1;
        if self.next.0 == self.cols.end {
            self.next = (self.cols.start, self.next.1 + 1);
        }
        Ok(())
    }
    fn finish(self) -> Result<spectral_point::Prepared, String> {
        if self.count == 0 {
            return Err("no pixels fall in the zone".into());
        }
        let names = self.plan.raster.bands.iter().map(|b| &b.name).collect::<Vec<_>>();
        let mut value =
            json!({"bands":names,"values":self.sums.iter().map(|s| s / self.count as f64).collect::<Vec<_>>(),"pixels":self.count});
        if self.plan.raster.bands.iter().any(|b| b.wavelength.is_some()) {
            value["wavelengths"] = json!(self.plan.raster.bands.iter().map(|b| b.wavelength).collect::<Vec<_>>());
            value["wavelengthUnit"] = json!("nm");
        }
        Ok(spectral_point::Prepared::zone(self.plan.source, self.plan.identity, self.plan.name, value, self.rounded))
    }
}
impl Plan {
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(self) -> Result<spectral_point::Prepared, String> {
        rustgis_data::progress::check().map_err(|e| e.to_string())?;
        let info = cog::area::info_blocking(&self.path)?;
        let mut scan = Scan::new(self, info)?;
        while let Some(index) = scan.next()? {
            rustgis_data::progress::check().map_err(|e| e.to_string())?;
            let tile = scan.reader.tile_blocking(index)?;
            rustgis_data::progress::without_counting(|| scan.answer(tile))?;
            rustgis_data::progress::step(1).map_err(|e| e.to_string())?;
        }
        scan.finish()
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub(super) fn read_async(self, done: Box<dyn FnOnce(Result<spectral_point::Prepared, String>) + Send>) {
        let scheduler = crate::cooperative::current();
        #[cfg(target_arch = "wasm32")]
        if scheduler.is_none() {
            done(Err("the browser has no scheduler for a spectral zone read".into()));
            return;
        }
        let path = self.path.clone();
        cog::area::info(
            &path,
            Box::new(move |answer| match answer.and_then(|info| Scan::new(self, info)) {
                Ok(scan) => pump(&Arc::new(Mutex::new(Pending {
                    scan: Some(scan),
                    scheduler,
                    reducing: None,
                    done: Some(done),
                    running: false,
                    waiting: false,
                    error: None,
                    still: cache::current_still(),
                }))),
                Err(error) => done(Err(error)),
            }),
        );
    }
}
#[cfg(any(target_arch = "wasm32", test))]
struct Pending {
    scan: Option<Scan>,
    scheduler: Option<crate::cooperative::Scheduler>,
    reducing: Option<Reducing>,
    done: Option<Box<dyn FnOnce(Result<spectral_point::Prepared, String>) + Send>>,
    running: bool,
    waiting: bool,
    error: Option<String>,
    still: Option<cache::Still>,
}
#[cfg(any(target_arch = "wasm32", test))]
struct Reducing {
    tile: cog::area::Tile,
    piece: Option<rasterops::ZonalPiece>,
    row: u32,
    sums: Vec<f64>,
    count: usize,
    rounded: u64,
}
#[cfg(any(target_arch = "wasm32", test))]
impl Reducing {
    fn new(tile: cog::area::Tile) -> Self {
        Self { sums: vec![0.; tile.raster.band_count()], tile, piece: None, row: 0, count: 0, rounded: 0 }
    }
    fn step(&mut self, scan: &Scan) -> Result<bool, String> {
        if self.row >= self.tile.raster.height {
            return Ok(true);
        }
        let started = web_time::Instant::now();
        let rows = self.row..self.row.saturating_add(32).min(self.tile.raster.height);
        if self.piece.is_none() {
            self.piece = Some(rasterops::ZonalPiece::new(&self.tile.raster, scan.plan.crs, &scan.plan.rings, rows.clone())?);
        }
        if started.elapsed() >= web_time::Duration::from_millis(4) {
            return Ok(false);
        }
        // Work up to one fixed piece or a short host turn, whichever ends first. The
        // analysis step scales its cells by polygon complexity; one containment/window
        // calculation cannot be interrupted. Aggregation never depends on this deadline.
        loop {
            let piece = self.piece.as_mut().ok_or("no zone reduction")?;
            if piece.step(&self.tile.raster, &scan.plan.rings, (&scan.info.layout.transform, self.tile.origin), &|b, i| {
                self.tile.rounded_at(b, i)
            })? {
                break;
            }
            if started.elapsed() >= web_time::Duration::from_millis(4) {
                return Ok(false);
            }
        }
        let (sums, n, changed) = self.piece.take().ok_or("no zone reduction")?.finish()?;
        for (sum, value) in self.sums.iter_mut().zip(sums) {
            *sum += value;
        }
        self.count = self.count.checked_add(n).ok_or("too many zone pixels")?;
        self.rounded = self.rounded.checked_add(changed).ok_or("too many rounded zone values")?;
        self.row = rows.end;
        Ok(false)
    }
}

// A cache hit may call back synchronously. Native tests iterate; browser reductions always
// hand off a bounded part to the next host turn, carrying the original request context.
#[cfg(any(target_arch = "wasm32", test))]
fn pump(shared: &Arc<Mutex<Pending>>) {
    {
        let mut state = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.running {
            return;
        }
        state.running = true;
    }
    loop {
        let request = {
            let mut guard = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let state = &mut *guard;
            if state.waiting {
                state.running = false;
                return;
            }
            if let Err(error) = cache::check_still(&state.still) {
                state.error = Some(error);
            }
            if state.error.is_none() && state.reducing.is_some() {
                let result = match (&state.scan, &mut state.reducing) {
                    (Some(scan), Some(work)) => work.step(scan),
                    _ => Err("no zone read".into()),
                };
                match result {
                    Err(error) => state.error = Some(error),
                    Ok(true) => {
                        if let (Some(scan), Some(work)) = (&mut state.scan, state.reducing.take()) {
                            if let Err(error) = scan.accept(work.sums, work.count, work.rounded) {
                                state.error = Some(error);
                            }
                        }
                    }
                    Ok(false) => {}
                }
                if state.error.is_none() {
                    if let Some(scheduler) = state.scheduler.clone() {
                        state.running = false;
                        drop(guard);
                        let pending = shared.clone();
                        scheduler.resume(Box::new(move |result| {
                            if let Err(error) = result {
                                pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner).error = Some(error);
                            }
                            pump(&pending);
                        }));
                        return;
                    }
                    continue;
                }
            }
            let next = if state.error.is_some() {
                None
            } else {
                match state.scan.as_ref().ok_or_else(|| "no zone read".to_string()).and_then(Scan::next) {
                    Ok(next) => next,
                    Err(error) => {
                        state.error = Some(error);
                        None
                    }
                }
            };
            if state.error.is_some() || next.is_none() {
                let result = match state.error.take() {
                    Some(error) => Err(error),
                    None => state.scan.take().ok_or("no zone read".into()).and_then(Scan::finish),
                };
                let done = state.done.take();
                state.reducing = None;
                state.running = false;
                drop(guard);
                if let Some(done) = done {
                    done(result);
                }
                return;
            }
            let request = state.scan.as_ref().map(|scan| (scan.reader.clone(), next));
            state.waiting = true;
            request
        };
        let Some((reader, Some(index))) = request else {
            let mut state = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            state.error = Some("the zone read has no next tile".into());
            state.waiting = false;
            continue;
        };
        let pending = shared.clone();
        reader.tile(
            index,
            Box::new(move |answer| {
                let scheduler = {
                    let mut state = pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    match cache::check_still(&state.still).and(answer) {
                        Ok(tile) => state.reducing = Some(Reducing::new(tile)),
                        Err(error) => state.error = Some(error),
                    }
                    state.waiting = false;
                    state.scheduler.clone()
                };
                if let Some(scheduler) = scheduler {
                    let next = pending.clone();
                    scheduler.resume(Box::new(move |result| {
                        if let Err(error) = result {
                            next.lock().unwrap_or_else(std::sync::PoisonError::into_inner).error = Some(error);
                        }
                        pump(&next);
                    }));
                } else {
                    pump(&pending);
                }
            }),
        );
        // A scheduled cache-hit callback must return before any reduction runs.
        let mut state = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.scheduler.is_some() {
            state.running = false;
            return;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    fn zone(s: &mut Session) -> u32 {
        let ring =
            |x0, y0, x1, y1| vec![Coord::new(x0, y0), Coord::new(x1, y0), Coord::new(x1, y1), Coord::new(x0, y1), Coord::new(x0, y0)];
        let outer = ring(10., 45.96, 10.04, 46.);
        let hole = ring(10.01, 45.98, 10.02, 45.99);
        let mut data = Dataset::new("zone", GeometryType::Polygon, vec![]);
        data.crs = Some(Crs::LonLat);
        // Overlapping parts count once; a hole excludes one otherwise valid source pixel.
        data.push(Some(Geometry::Polygon(vec![vec![outer.clone(), hole.clone()], vec![outer, hole]])), vec![]);
        s.map_mut().add_dataset(data)
    }
    #[test]
    fn cached_zone_reduction_yields_inside_a_tile_and_cancels_before_landing() {
        use std::collections::VecDeque;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        let path = s.map().layer(id).unwrap().raster.as_ref().unwrap().path.clone().unwrap();
        let full = Raster::new(
            "source",
            32,
            32,
            vec![vec![1.; 1024]; 3],
            GeoTransform { origin_x: 10., origin_y: 46., pixel_width: 0.01, pixel_height: -0.01 },
            Crs::LonLat,
            None,
            ColorHint::Rgb { alpha: false },
            "Float32",
        )
        .unwrap();
        std::fs::write(path, rustgis_data::raster::cogwrite::write(&full, 0).unwrap()).unwrap();
        let mut data = Dataset::new("turns", GeometryType::Polygon, vec![]);
        data.push(
            Some(Geometry::Polygon(vec![vec![vec![
                Coord::new(10., 45.68),
                Coord::new(10.32, 45.68),
                Coord::new(10.32, 46.),
                Coord::new(10., 46.),
                Coord::new(10., 45.68),
            ]]])),
            vec![],
        );
        s.map_mut().add_dataset(data);
        let p = json!({"layer":id,"zone":"turns"});
        let expected = prepare(&s, &p).unwrap().read().unwrap().land(&mut s).unwrap();
        assert_eq!(expected["pixels"], 1024);
        let queue = Arc::new(Mutex::new(VecDeque::<crate::cooperative::Resume>::new()));
        let scheduled = queue.clone();
        let _scheduler = crate::cooperative::scoped(move |resume| scheduled.lock().unwrap().push_back(resume));
        let live = Arc::new(AtomicBool::new(true));
        let held = live.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        cache::with_still(Arc::new(move || held.load(Ordering::SeqCst)), || {
            prepare(&s, &p).unwrap().read_async(Box::new(move |r| tx.send(r).unwrap()));
        });
        assert!(rx.try_recv().is_err(), "a cached tile must return to the host before reduction");
        let turn = queue.lock().unwrap().pop_front().unwrap();
        turn(Ok(()));
        assert!(rx.try_recv().is_err(), "a cached read must yield again before its totals can land");
        live.store(false, Ordering::SeqCst);
        let turn = queue.lock().unwrap().pop_front().unwrap();
        turn(Ok(()));
        assert!(rx.recv().unwrap().is_err(), "cancelled private totals must never land");
        let depth = s.undo_depth();
        let (tx, rx) = std::sync::mpsc::channel();
        prepare(&s, &p).unwrap().read_async(Box::new(move |r| tx.send(r).unwrap()));
        let mut turns = 0;
        loop {
            let next = queue.lock().unwrap().pop_front();
            let Some(next) = next else { break };
            turns += 1;
            assert!(turns < 256);
            next(Ok(()));
        }
        assert!(turns > 2);
        assert_eq!(rx.recv().unwrap().unwrap().land(&mut s).unwrap(), expected);
        assert_eq!(s.undo_depth(), depth);
    }
    #[test]
    fn spectral_zones_report_rounding_only_for_contributing_samples() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        let path = s.map().layer(id).unwrap().raster.as_ref().unwrap().path.clone().unwrap();
        let bytes = rustgis_data::raster::cog::example_with(&rustgis_data::raster::cog::Example {
            size: 32,
            tile: 16,
            bands: 3,
            wide: true,
            photometric: 2,
            no_overviews: true,
            ..Default::default()
        });
        std::fs::write(&path, bytes).unwrap();
        let mut data = Dataset::new("rounding", GeometryType::Polygon, vec![]);
        data.crs = Some(Crs::LonLat);
        for col in [0, 1] {
            let left = 10. + col as f64 / 32.;
            let right = 10. + (col + 1) as f64 / 32.;
            data.push(
                Some(Geometry::Polygon(vec![vec![vec![
                    Coord::new(left, 45.96875),
                    Coord::new(right, 45.96875),
                    Coord::new(right, 46.),
                    Coord::new(left, 46.),
                    Coord::new(left, 45.96875),
                ]]])),
                vec![],
            );
        }
        let polygon = s.map_mut().add_dataset(data);
        let p = json!({"layer":id,"zone":"rounding"});
        let mark = s.notice_mark();
        let clean = s.run("raster.spectral", &p).unwrap();
        assert_eq!(clean["pixels"], 1);
        assert_eq!(clean["values"], json!([16777216., 16777226., 16777236.]));
        assert!(s.notices_since(mark).iter().all(|n| n.loss().is_none()), "rounding outside the polygon does not change its means");
        s.map_mut().layer_mut(polygon).unwrap().selection = vec![1];
        let mark = s.notice_mark();
        let rounded = s.run("raster.spectral", &p).unwrap();
        assert_eq!(rounded["pixels"], 1);
        assert_eq!(rounded["values"], json!([16777216., 16777228., 16777236.]));
        let losses = s.notices_since(mark).iter().filter(|n| n.loss().is_some()).collect::<Vec<_>>();
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].loss(), Some(rustgis_data::loss::LossCode::ChangedRounded));
        assert_eq!(losses[0].text, "image: 3 full-resolution spectral zone band values rounded to f32");
    }
    #[test]
    fn spectral_zones_read_original_pixels_with_holes_and_overlapping_parts() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        let polygon = zone(&mut s);
        let rows = s.map().layer(polygon).unwrap().dataset.features.allocation_key();
        let held = rows.strong_count();
        let planned = prepare(&s, &json!({"layer":id,"zone":"zone"})).unwrap();
        assert_eq!(rows.strong_count(), held, "a pending zone must not pin the whole polygon layer and force a COW copy on edit");
        drop(planned);
        let p = json!({"layer":id,"zone":"zone"});
        let depth = s.undo_depth();
        let mark = s.notice_mark();
        let answer = s.run("raster.spectral", &p).unwrap();
        assert_eq!(answer["pixels"], 14);
        for (i, value) in answer["values"].as_array().unwrap().iter().enumerate() {
            let expected = (159120. + i as f64 * 1500. - 10605. - i as f64 * 100.) / 14.;
            assert_eq!(value.as_f64().unwrap(), expected);
        }
        assert!(s.notices_since(mark).iter().all(|n| n.loss().is_none()));
        assert_eq!(s.undo_depth(), depth);
        s.statistics_need_read_ahead(true);
        let ahead = crate::cmd::reads::read_ahead(&mut s, "raster.spectral", &p).unwrap();
        assert!(ahead.reads());
        let done = ahead.run(&crate::analysis::control::Control::new()).unwrap();
        assert_eq!(crate::cmd::reads::read_land(&mut s, done).unwrap(), answer);
        // Exercise the browser callback reducer even when the native source is already cached.
        let (tx, rx) = std::sync::mpsc::channel();
        prepare(&s, &p).unwrap().read_async(Box::new(move |r| {
            tx.send(r).unwrap();
        }));
        assert_eq!(rx.recv().unwrap().unwrap().land(&mut s).unwrap(), answer);
    }
    #[test]
    fn spectral_zones_reject_changed_polygon_or_source_and_cancel_without_landing() {
        for changed in ["polygon", "source", "selection", "selector", "cancel"] {
            let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
            let polygon = zone(&mut s);
            let p = json!({"layer":id,"zone":"zone"});
            let ahead = crate::cmd::reads::read_ahead(&mut s, "raster.spectral", &p).unwrap();
            let control = crate::analysis::control::Control::new();
            if changed == "cancel" {
                control.cancel();
                assert!(ahead.run(&control).is_err());
                continue;
            }
            let done = ahead.run(&control).unwrap();
            match changed {
                "polygon" => {
                    s.map_mut().layer_mut(polygon).unwrap().dataset.features.set_geometry(0, None);
                }
                "selection" => {
                    s.map_mut().layer_mut(polygon).unwrap().selection = vec![1];
                }
                "selector" => {
                    s.run("layer.rename", &json!({"layer":polygon,"name":"old zone"})).unwrap();
                    zone(&mut s);
                }
                _ => {
                    s.map_mut().layer_mut(id).unwrap().raster.as_mut().unwrap().path = Some("/changed.tif".into());
                }
            }
            assert!(crate::cmd::reads::read_land(&mut s, done).unwrap_err().contains("changed"), "{changed}");
        }
    }
    #[test]
    fn spectral_zones_keep_anonymous_sources_credential_free() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        zone(&mut s);
        for (layer_anonymous, raster_anonymous) in [(true, false), (false, true), (false, false)] {
            let l = s.map_mut().layer_mut(id).unwrap();
            l.anonymous = layer_anonymous;
            let r = l.raster.as_mut().unwrap();
            r.anonymous = raster_anonymous;
            r.path = Some("https://example.test/zone.tif".into());
            let plan = prepare(&s, &json!({"layer":id,"zone":"zone"})).unwrap();
            let request = crate::render::rustgis_tiles::s3::prepare(&plan.path).unwrap();
            assert_eq!(request.anonymous, layer_anonymous || raster_anonymous);
            assert!(!request.signed);
            assert!(request.headers.is_empty());
        }
    }
    #[test]
    fn spectral_zones_cross_tile_edges_and_exclude_nodata() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        let path = s.map().layer(id).unwrap().raster.as_ref().unwrap().path.clone().unwrap();
        let full = Raster::new(
            "source",
            513,
            513,
            (0..3)
                .map(|band| {
                    (0..513 * 513).map(|i| if i == 513 * 513 - 1 { -999. } else { (i % 513 + i / 513 * 10 + band * 100) as f32 }).collect()
                })
                .collect(),
            GeoTransform { origin_x: 10., origin_y: 46., pixel_width: 0.01, pixel_height: -0.01 },
            Crs::LonLat,
            Some(-999.),
            ColorHint::Rgb { alpha: false },
            "Float32",
        )
        .unwrap();
        std::fs::write(&path, rustgis_data::raster::cogwrite::write(&full, 0).unwrap()).unwrap();
        let ring =
            |x0, y0, x1, y1| vec![Coord::new(x0, y0), Coord::new(x1, y0), Coord::new(x1, y1), Coord::new(x0, y1), Coord::new(x0, y0)];
        let mut data = Dataset::new("edge", GeometryType::Polygon, vec![]);
        data.crs = Some(Crs::LonLat);
        data.push(Some(Geometry::Polygon(vec![vec![ring(15.11, 40.87, 15.13, 40.89)]])), vec![]);
        data.push(Some(Geometry::Polygon(vec![vec![ring(15.12, 40.87, 15.13, 40.88)]])), vec![]);
        let polygon = s.map_mut().add_dataset(data);
        let p = json!({"layer":id,"zone":"edge"});
        let answer = s.run("raster.spectral", &p).unwrap();
        assert_eq!(answer["pixels"], 3);
        assert_eq!(answer["values"], json!([16874. / 3., 17174. / 3., 17474. / 3.]));
        let (tx, rx) = std::sync::mpsc::channel();
        prepare(&s, &p).unwrap().read_async(Box::new(move |r| {
            tx.send(r).unwrap();
        }));
        assert_eq!(rx.recv().unwrap().unwrap().land(&mut s).unwrap(), answer);
        s.map_mut().layer_mut(polygon).unwrap().selection = vec![1];
        let mark = s.notice_mark();
        assert!(s.run("raster.spectral", &p).unwrap_err().contains("no pixels"));
        assert!(s.notices_since(mark).iter().all(|n| n.loss().is_none()));
    }
    #[test]
    fn spectral_zones_script_replay_consumes_full_resolution_results() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        zone(&mut s);
        let params = json!({"script":format!("raster.spectral {}",json!({"layer":id,"zone":"zone"}))});
        s.statistics_need_read_ahead(true);
        let ahead = crate::cmd::reads::read_ahead(&mut s, "script.run", &params).unwrap();
        let done = ahead.run(&crate::analysis::control::Control::new()).unwrap();
        // A replay cannot reopen the file. Its immutable source reference remains the same.
        std::fs::remove_file(s.map().layer(id).unwrap().raster.as_ref().unwrap().path.as_ref().unwrap()).unwrap();
        let answer = crate::cmd::reads::read_land(&mut s, done).unwrap();
        assert_eq!(answer["ran"][0]["result"]["pixels"], 14);
        assert!(s.points_ahead.is_none());
    }
    #[test]
    fn spectral_zones_keep_original_grid_cell_centres() {
        let (mut s, id, _file) = crate::cmd::select::point_fixture().unwrap();
        let path = s.map().layer(id).unwrap().raster.as_ref().unwrap().path.clone().unwrap();
        let transform = GeoTransform { origin_x: 10., origin_y: 46., pixel_width: 0.0001, pixel_height: -0.01 };
        let full = Raster::new(
            "source",
            516,
            1,
            (0..3).map(|band| (0..516).map(|col| (col + band * 100) as f32).collect()).collect(),
            transform,
            Crs::LonLat,
            None,
            ColorHint::Rgb { alpha: false },
            "Float32",
        )
        .unwrap();
        std::fs::write(&path, rustgis_data::raster::cogwrite::write(&full, 0).unwrap()).unwrap();
        let left = transform.to_world(514.5, 0.5).x;
        let right = transform.to_world(515.5, 0.5).x;
        let mut data = Dataset::new("centres", GeometryType::Polygon, vec![]);
        data.crs = Some(Crs::LonLat);
        data.push(
            Some(Geometry::Polygon(vec![vec![vec![
                Coord::new(left, 45.99),
                Coord::new(right, 45.99),
                Coord::new(right, 46.),
                Coord::new(left, 46.),
                Coord::new(left, 45.99),
            ]]])),
            vec![],
        );
        s.map_mut().add_dataset(data);
        let answer = s.run("raster.spectral", &json!({"layer":id,"zone":"centres"})).unwrap();
        assert_eq!(answer["pixels"], 1);
        assert_eq!(answer["values"], json!([514., 614., 714.]));
    }
}
