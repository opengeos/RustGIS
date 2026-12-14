//! The selection of a layer read in place, drawn as a pass of its own over the layer.
//!
//! The layer itself draws as it would with nothing selected: a sample of a crowded view, a read
//! of only the features near the view, only the fields its drawing reads, and the view kept for
//! the next frame. Its highlights come from the rows the layer holds instead (its view's read,
//! which the selection indexes, [`rustgis_map::Layer::selection`]), drawn over it in the order
//! they were selected. So a selection costs the drawing of the features selected, not a read and
//! drawing of every feature of the source, and a selected feature is highlighted whatever the
//! frame read: one left out of a sample, or held from beyond the view.

use rustgis_data::Geometry;
use rustgis_data::query::Env;
use rustgis_geom::{Coord, Extent};
use rustgis_map::{Layer, LineStroke, Symbol};

/// How the frame draws the layer, for its highlights.
pub(crate) struct Frame<'a> {
    pub flat: &'a rustgis_map::projection::Flat,
    /// The map's projection, which its projected copies are kept for.
    pub key: &'a str,
    /// On the globe, which draws longitude/latitude: no culling by the flat map's box.
    pub globe: bool,
    /// The scale its rows are filtered at, as the layer's own drawing filters them.
    pub scale: f64,
    pub env: &'a Env,
    pub style_env: Env,
    /// The view's distance clip: the centre, in longitude/latitude, and the distance.
    pub clip: Option<(Coord, f64)>,
    /// Whether its points stand upright, where each marker shows its own selection.
    pub upright: bool,
    /// The map extent the frame culls by (none on the globe).
    pub cull: Extent,
    /// Its pixels a point (scaled by the layer's size factor), and map units a pixel, for how far
    /// a highlight's marks and strokes reach past its shape.
    pub ppp: f32,
    pub map_per_px: f64,
}

/// Paints, with `paint`, the highlights of `layer`'s selected rows that the frame draws, in the
/// order they were selected: those its definition query, time window, display filters and view
/// distance keep, with a shape near the view. Each shape is the layer's exact one in map
/// coordinates, from the copy kept with its rows, made once for them (the read for the view comes
/// with it), and passed as it is kept: nothing of the layer is copied to draw it. Stops at a
/// frame's Cancel.
pub(crate) fn draw(layer: &mut Layer, frame: &Frame, mut paint: impl FnMut(&Geometry, &Symbol, &[LineStroke], f32)) {
    if layer.selection.is_empty() {
        return;
    }
    let crs = layer.dataset.coord_crs();
    if frame.globe {
        layer.lonlat_in();
    } else {
        layer.projected_in(frame.flat, frame.key);
    }
    let layer: &Layer = layer;
    let mut rows = layer.drawn_rows_with(frame.scale, frame.env);
    if let Some((centre, d)) = frame.clip {
        rustgis_map::within_view_distance(&mut rows, &layer.dataset, centre, d);
    }
    // A selected shape within a view's width of the view is highlighted without further ado; one
    // farther off only when its marks or strokes reach the view (an offset mark can), so one held
    // far beyond the view isn't drawn for nothing.
    let near = frame.cull.padded(1.0, 0.0);
    let shapes = layer.projected_cache();
    let extents = layer.projected_extents();
    let styler = layer.styler_with(frame.style_env.clone());
    for (rank, row) in layer.selection.iter().copied().enumerate() {
        // A frame no longer wanted draws no further (see `cancel`).
        if rank % 4096 == 0 && crate::cancel::requested() {
            return;
        }
        if rows.get(row) != Some(&true) {
            continue;
        }
        let g = if !frame.globe {
            shapes.get(row)
        } else if crs != rustgis_data::raster::Crs::LonLat {
            layer.lonlat_cache().get(row).and_then(Option::as_ref)
        } else {
            layer.dataset.features.geometry(row)
        };
        let Some(g) = g else { continue };
        if frame.upright && matches!(g, Geometry::Point(_) | Geometry::MultiPoint(_)) {
            continue;
        }
        let e = if frame.globe { None } else { Some(extents.get(row).copied().unwrap_or_else(|| g.extent())) };
        let far = e.filter(|e| !e.is_empty() && !e.intersects(&near));
        let (symbol, strokes) = styler.style(row);
        let (marks, turn) = (styler.marks(row, strokes), styler.marker_turn(row));
        if let Some(e) = far {
            let strokes = marks.iter().map(|s| s.offset.abs() + s.width.unwrap_or(0.0)).fold(0.0f32, f32::max);
            let reach = crate::point_marks::reach_turned(&symbol, &marks, turn).max(strokes).max(symbol.size) + symbol.stroke_width + 4.0;
            let r = f64::from(reach * frame.ppp) * frame.map_per_px;
            if !Extent::new(e.min_x - r, e.min_y - r, e.max_x + r, e.max_y + r).intersects(&frame.cull) {
                continue;
            }
        }
        paint(g, &symbol, &marks, turn);
    }
}
