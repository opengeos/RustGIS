//! Reuse a single feature path without changing feature or stroke compositing order.
use super::{Canvas, Ctx, LineStroke, PathBuilder, Symbol};
use crate::line_markers::Pass;
use rustgis_geom::Coord;
// Retain paths up to this point count per draw chunk; this is not a byte/capacity budget.
const CACHE_POINTS: usize = 16_384;

#[derive(Default)]
pub(super) struct Paths {
    cached: Option<tiny_skia::Path>,
}
impl Paths {
    /// Draws a line's parts as its stacked `strokes`, reusing the last path's storage. Gives
    /// whether a stroke's marks were left out, past what it draws, for the caller to say once a
    /// line (`approximations::marks_capped`).
    pub fn draw(&mut self, ctx: &Ctx<'_>, pm: &mut Canvas, parts: &[Vec<Coord>], symbol: &Symbol, strokes: &[LineStroke]) -> bool {
        self.draw_parts(ctx, pm, parts, symbol, strokes, false, Pass::Ink)
    }
    /// Draw polygon rings as closed paths, including the closing segment for marker placement.
    pub fn draw_polygon(
        &mut self,
        ctx: &Ctx<'_>,
        pm: &mut Canvas,
        polygons: &[Vec<Vec<Coord>>],
        symbol: &Symbol,
        strokes: &[LineStroke],
    ) -> bool {
        self.draw_polygon_with_pass(ctx, pm, polygons, symbol, strokes, Pass::Ink)
    }
    pub fn draw_polygon_halo(
        &mut self,
        ctx: &Ctx<'_>,
        pm: &mut Canvas,
        polygons: &[Vec<Vec<Coord>>],
        symbol: &Symbol,
        strokes: &[LineStroke],
    ) -> bool {
        self.draw_polygon_with_pass(ctx, pm, polygons, symbol, strokes, Pass::Halo)
    }
    fn draw_polygon_with_pass(
        &mut self,
        ctx: &Ctx<'_>,
        pm: &mut Canvas,
        polygons: &[Vec<Vec<Coord>>],
        symbol: &Symbol,
        strokes: &[LineStroke],
        pass: Pass,
    ) -> bool {
        let parts: Vec<Vec<Coord>> = polygons
            .iter()
            .flatten()
            .filter_map(|ring| {
                let first = *ring.first()?;
                if ring.len() < 2 {
                    return None;
                }
                let mut closed = ring.clone();
                if closed.last() != Some(&first) {
                    closed.push(first);
                }
                Some(closed)
            })
            .collect();
        self.draw_parts(ctx, pm, &parts, symbol, strokes, true, pass)
    }
    fn draw_parts(
        &mut self,
        ctx: &Ctx<'_>,
        pm: &mut Canvas,
        parts: &[Vec<Coord>],
        symbol: &Symbol,
        strokes: &[LineStroke],
        closed: bool,
        pass: Pass,
    ) -> bool {
        let mut builder = PathBuilder::new();
        if let Some(path) = self.cached.take() {
            builder = path.clear();
        }
        let mut starts = super::DashStarts::default();
        for part in parts {
            ctx.ring_path_at(&mut builder, part, closed, &mut starts);
        }
        let path = builder.finish();
        let capped = ctx.stacked_path(pm, path.as_ref(), symbol, strokes, &starts, parts, pass);
        if let Some(path) = path {
            self.remember(path);
        }
        capped
    }
    fn remember(&mut self, path: tiny_skia::Path) {
        self.cached = if path.points().len() <= CACHE_POINTS { Some(path) } else { None };
    }
}
#[cfg(test)]
mod tests;
