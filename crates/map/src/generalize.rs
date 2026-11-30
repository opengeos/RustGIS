//! A generalised Shaded Relief's smoothing (#3145): a Gaussian of a size in metres, made of three
//! box passes each way (the Fast Almost Gaussian Filter's method). The renderer smooths the cells
//! a view reaches with it; cast shadows and the sky are traced over the whole grid smoothed here.

use std::sync::atomic::{AtomicBool, Ordering};

use rustgis_data::raster::{ColorHint, Raster};

use crate::raster::RasterMask;

/// The widest Gaussian a generalised Shaded Relief smooths with, in the cells it smooths.
pub const MAX_SIGMA_CELLS: f64 = 256.0;

/// The radii of three box filters that, passed one after another, are about a Gaussian of
/// `sigma` cells: boxes of two neighbouring odd widths, as many of each as bring their variance
/// nearest `sigma²` (the Fast Almost Gaussian Filter's method). Under about half a cell, none.
pub fn box_radii(sigma: f64) -> [usize; 3] {
    let s2 = if sigma.is_finite() { sigma.clamp(0.0, MAX_SIGMA_CELLS).powi(2) } else { 0.0 };
    let mut low = (4.0 * s2 + 1.0).sqrt().floor() as usize;
    if low.is_multiple_of(2) {
        low -= 1;
    }
    let l = low as f64;
    let wide = ((12.0 * s2 - 3.0 * l * l - 12.0 * l - 9.0) / (-4.0 * l - 4.0)).round();
    [0.0, 1.0, 2.0].map(|i| if i < wide { (low - 1) / 2 } else { low.div_ceil(2) })
}

/// A generalisation's Gaussian over `metres`, in cells of `r` made `scale` times larger (a coarser
/// level's), each way: along the row `row` of `r` (a geographic grid's cells narrow toward the
/// poles), and down the columns.
pub fn generalise_sigma(metres: f64, r: &Raster, scale: (f64, f64), row: f64) -> (f64, f64) {
    let (x, y) = if r.crs.is_geographic() {
        let (x, y) = r.cell_size();
        let lat = r.transform.to_world(0.0, row).y.to_radians().cos().abs().max(0.01);
        (x.abs() * 111_320.0 * lat, y.abs() * 110_574.0)
    } else {
        r.cell_size_ground_m()
    };
    let sigma = |cell: f64| if cell.abs() > 0.0 && metres.is_finite() { metres / cell.abs() } else { 0.0 };
    (sigma(x * scale.0), sigma(y * scale.1))
}

/// Cells to a block's side for a Gaussian of `sigma` cells at its widest: as many as make it fit
/// [`MAX_SIGMA_CELLS`], at least 1.
pub fn block_step(sigma: f64) -> i64 {
    // At most a block of 2³² cells a side, larger than any grid, so the sums stay in range.
    let fits = (sigma / MAX_SIGMA_CELLS).ceil();
    if fits > 1.0 { fits.min(4_294_967_296.0) as i64 } else { 1 }
}

/// Box filters of `radii` passed one after another along `line`, the cells past its ends counting
/// as 0: each pass makes every value the mean of the `2 × rad + 1` around it. What a pass spreads
/// past the ends is kept for the next one, so the line ends up as one filter of the three boxes'
/// kernel. `buf` and `tmp` are work space.
pub fn box_passes(line: &mut [f64], radii: [usize; 3], buf: &mut Vec<f64>, tmp: &mut Vec<f64>) {
    let reach: usize = radii.iter().sum();
    if reach == 0 || line.is_empty() {
        return;
    }
    buf.clear();
    buf.resize(reach, 0.0);
    buf.extend_from_slice(line);
    buf.resize(line.len() + 2 * reach, 0.0);
    for rad in radii.into_iter().filter(|r| *r > 0) {
        tmp.clear();
        tmp.extend_from_slice(buf);
        let width = (2 * rad + 1) as f64;
        let mut sum: f64 = tmp.iter().take(rad).sum();
        for (i, out) in buf.iter_mut().enumerate() {
            sum += tmp.get(i + rad).copied().unwrap_or(0.0);
            if i > rad {
                sum -= tmp.get(i - rad - 1).copied().unwrap_or(0.0);
            }
            *out = sum / width;
        }
    }
    line.copy_from_slice(&buf[reach..reach + line.len()]);
}

/// The heights of `band` of `r` smoothed with a Gaussian of `metres` as a whole grid, for the
/// traces of cast shadows and the sky: a raster of one band, each valid cell the filter's weighted
/// mean of the valid heights around it (no data and masked heights left out), the others NaN.
/// Past [`MAX_SIGMA_CELLS`] cells it smooths the mean heights of square blocks of cells, as the
/// renderer does, and reads between the blocks' centres. The grid's edges stop the filter, a
/// whole turn's too. `None` when `stop` is set, or there isn't the memory for it (8 bytes a cell
/// while it works, then 4).
pub fn smoothed(r: &Raster, band: usize, mask: &RasterMask, metres: f64, stop: &AtomicBool) -> Option<Raster> {
    let (w, h) = (i64::from(r.width), i64::from(r.height));
    let sy = generalise_sigma(metres, r, (1.0, 1.0), 0.0).1;
    let sx = |row: f64| generalise_sigma(metres, r, (1.0, 1.0), row).0;
    let step = block_step(sx(0.0).max(sx(h as f64)).max(sy)).min(w.max(h).max(1));
    let (cols, rows) = ((w + step - 1) / step, (h + step - 1) / step);
    let blocks = usize::try_from(cols.checked_mul(rows)?).ok()?;
    // Each block's sum of valid heights and their count, in `f32`: each pass keeps them means.
    let (mut sums, mut counts) = (Vec::new(), Vec::new());
    sums.try_reserve_exact(blocks).ok()?;
    counts.try_reserve_exact(blocks).ok()?;
    sums.resize(blocks, 0.0f32);
    counts.resize(blocks, 0.0f32);
    let height = |c: i64, row: i64| r.value(band, c, row).filter(|v| !mask.hides(*v));
    for row in 0..h {
        for c in 0..w {
            if let Some(v) = height(c, row) {
                let at = ((row / step) * cols + c / step) as usize;
                (sums[at], counts[at]) = (sums[at] + v, counts[at] + 1.0);
            }
        }
    }
    let (mut line, mut buf, mut tmp) = (Vec::new(), Vec::new(), Vec::new());
    for grid in [&mut sums, &mut counts] {
        for (j, block_row) in grid.chunks_mut(cols as usize).enumerate() {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            line.clear();
            line.extend(block_row.iter().map(|v| f64::from(*v)));
            let radii = box_radii(sx((j as i64 * step) as f64 + step as f64 / 2.0) / step as f64);
            box_passes(&mut line, radii, &mut buf, &mut tmp);
            block_row.iter_mut().zip(&line).for_each(|(v, l)| *v = *l as f32);
        }
        for c in 0..cols as usize {
            line.clear();
            line.extend(grid.iter().skip(c).step_by(cols as usize).map(|v| f64::from(*v)));
            box_passes(&mut line, box_radii(sy / step as f64), &mut buf, &mut tmp);
            for (k, v) in line.iter().enumerate() {
                grid[k * cols as usize + c] = *v as f32;
            }
        }
    }
    // Each block's height in its sum's place. A weight this small is what the passes leave of none.
    for (s, n) in sums.iter_mut().zip(&counts) {
        *s = if *n > 1e-9 { *s / n } else { f32::NAN };
    }
    drop(counts);
    let block = |i: i64, j: i64| sums.get((j.clamp(0, rows - 1) * cols + i.clamp(0, cols - 1)) as usize).copied().filter(|v| v.is_finite());
    let mut heights = Vec::new();
    heights.try_reserve_exact(usize::try_from(w * h).ok()?).ok()?;
    for row in 0..h {
        for c in 0..w {
            let v = height(c, row).and_then(|_| {
                if step == 1 {
                    return block(c, row);
                }
                // Between the centres of the four blocks around it, those with a height.
                let step = step as f64;
                let (x, y) = ((c as f64 + 0.5) / step - 0.5, (row as f64 + 0.5) / step - 0.5);
                let (i, j, fx, fy) = (x.floor() as i64, y.floor() as i64, x - x.floor(), y - y.floor());
                let (mut sum, mut weight) = (0.0, 0.0);
                for (di, dj, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                    if let Some(b) = block(i + di, j + dj) {
                        (sum, weight) = (sum + f64::from(b) * k, weight + k);
                    }
                }
                (weight > 0.0).then(|| (sum / weight) as f32)
            });
            heights.push(v.unwrap_or(f32::NAN));
        }
    }
    Raster::new(&r.name, r.width, r.height, vec![heights], r.transform, r.crs, None, ColorHint::Gray, "Float32").ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_data::raster::{Crs, GeoTransform};

    /// The whole grid smoothed in blocks (a Gaussian past the widest kernel) keeps an even
    /// height even, its no data NaN; stopped, it gives nothing.
    #[test]
    fn a_whole_grid_is_smoothed_in_blocks_past_the_widest_kernel_and_stops() {
        let gt = GeoTransform { origin_x: 0.0, origin_y: 600.0 * 30.0, pixel_width: 30.0, pixel_height: -30.0 };
        let data = (0..600 * 600).map(|i| if i % 600 < 3 && i / 600 < 3 { -9999.0 } else { 250.0 }).collect();
        let r = Raster::new("even", 600, 600, vec![data], gt, Crs::WebMercator, Some(-9999.0), ColorHint::Gray, "Float32").unwrap();
        assert!(block_step(generalise_sigma(10_000.0, &r, (1.0, 1.0), 0.0).0) >= 2);
        let s = smoothed(&r, 0, &RasterMask::default(), 10_000.0, &AtomicBool::new(false)).unwrap();
        for (i, v) in s.bands[0].data.iter().enumerate() {
            if i % 600 < 3 && i / 600 < 3 {
                assert!(v.is_nan(), "{i}");
            } else {
                assert!((v - 250.0).abs() < 1e-3, "{i}: {v}");
            }
        }
        assert!(smoothed(&r, 0, &RasterMask::default(), 10_000.0, &AtomicBool::new(true)).is_none());
    }
}
