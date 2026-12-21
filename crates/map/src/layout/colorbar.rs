//! The colorbar's ticks and the colour scale it shows.

use super::*;

/// Which side of a colorbar its tick labels sit on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TickSide {
    /// Below a horizontal bar, right of a vertical one.
    #[default]
    End,
    /// Above a horizontal bar, left of a vertical one.
    Start,
}

impl TickSide {
    /// A side by name: `below`/`right`/`end` or `above`/`left`/`start`.
    pub fn from_name(s: &str) -> Option<TickSide> {
        match s.trim().to_ascii_lowercase().as_str() {
            "below" | "right" | "end" | "bottom" => Some(TickSide::End),
            "above" | "left" | "start" | "top" => Some(TickSide::Start),
            _ => None,
        }
    }
}

/// Labelled values a colorbar shows at most.
pub const MAX_COLORBAR_TICKS: usize = 21;

/// Most decimals a colorbar's labels are written with.
pub const MAX_COLORBAR_DECIMALS: u8 = 6;

pub(super) fn ticks() -> usize {
    5
}

/// What a colorbar draws: a raster layer's colour scale, or a vector layer's Graduated Colors classes.
#[derive(Clone, Debug, PartialEq)]
pub enum ColorScale {
    /// A continuous ramp from `lo` to `hi`, its colours evenly spaced over the values.
    Ramp { lo: f64, hi: f64, colors: Vec<Rgba> },
    /// Classes, each bounded by two of `edges` (one more than there are colours).
    Steps { edges: Vec<f64>, colors: Vec<Rgba> },
    /// A colour per value.
    Values(Vec<(f64, Rgba)>),
    /// A vector layer's Graduated Colors classes (#5197): a box each, all as wide, low to high,
    /// and the numbers written at their edges, one edge more than there are colours. An open end
    /// has none; where a class switched off is left out, the edge between its neighbours has two,
    /// the upper bound of the class below and the lower bound of the class above.
    Classes { edges: Vec<Vec<f64>>, colors: Vec<Rgba> },
}

/// Most values a colorbar gives a block of their own (unique values, colour tables).
pub const MAX_COLORBAR_VALUES: usize = 64;

/// Colours sampled along a continuous colorbar.
pub(super) const RAMP_SAMPLES: usize = 256;

/// The raster layer a colorbar shows: `layer` by name, or the topmost raster the map shows (its
/// groups visible too) with a colour scale ([`color_scale`]) that isn't drawn by classes: a legend lists those (#1679), and a colorbar
/// of their codes would be the only key a land cover had. An RGB composite or a land cover over a
/// DEM leaves it to the DEM. A raster on a ramp (Stretch, a tinted hillshade) whose pixels aren't
/// read yet keeps its place: it is returned with no colour scale to show, rather than the one of
/// a raster under it.
///
/// A layer named is a raster or a vector layer drawn by Graduated Colors with classes: any other
/// is refused ([`colorbar_refusal`]). None named, a vector layer is never the one.
pub fn colorbar_layer<'a>(map: &'a Map, layer: Option<&str>) -> Option<&'a Layer> {
    match layer {
        Some(n) => map.layer_by_name(n).filter(|l| colorbar_shows(l)),
        None => map.layers.iter().filter(|l| map.shows(l)).find(|l| {
            l.raster.as_ref().is_some_and(|r| match r.data {
                None => matches!(r.style.renderer, RasterRenderer::Stretch { .. } | RasterRenderer::ShadedRelief { ramp: Some(_), .. }),
                Some(_) => !r.style.renderer.draws_classes() && color_scale(r).is_some(),
            })
        }),
    }
}

/// A raster layer's colour scale as the map draws it (stretch, enhancement and all), or `None`
/// when it has none: RGB, a hillshade without a tint, or pixels that couldn't be read.
pub fn color_scale(rl: &RasterLayer) -> Option<ColorScale> {
    let r = rl.data.as_ref()?;
    let mask = &rl.style.mask;
    // Coloured without the mask, so a hidden value leaves no gap in the bar.
    let style = RasterStyle { mask: RasterMask::default(), ..rl.style.clone() };
    let masked = rl.masked_stats();
    let view_stats = masked.as_deref().map(Vec::as_slice);
    let band = style.renderer.bands().first().copied().unwrap_or(0);
    let stats = view_stats.and_then(|s| s.first()).or_else(|| r.bands.get(band).map(|b| &b.stats))?;
    let colorizer = Colorizer::new(&style, r, view_stats);
    // A relief's bar is the colour of its flat ground: under the balanced light (#1977), flat
    // ground's own hillshade, which keeps the ramp's colour; under the plain light, full light.
    let shade = match style.renderer {
        RasterRenderer::ShadedRelief { altitude, balanced: true, .. } => {
            Some(crate::raster::hillshade(&[0.0; 9], 1.0, 1.0, 0.0, altitude, 1.0))
        }
        RasterRenderer::ShadedRelief { .. } => Some(255),
        _ => None,
    };
    let at = |v: f64| colorizer.key_color(&[v as f32], shade).map(Rgba);
    match &style.renderer {
        RasterRenderer::Stretch { .. } | RasterRenderer::ShadedRelief { ramp: Some(_), .. } => {
            let n = Normalizer::drawn(&style, r, 0, stats);
            let (lo, hi) = (n.lo, n.hi);
            let colors = (0..RAMP_SAMPLES)
                .map(|i| at(lo + (hi - lo) * i as f64 / (RAMP_SAMPLES - 1) as f64).unwrap_or(Rgba::new(0, 0, 0, 0)))
                .collect();
            Some(ColorScale::Ramp { lo, hi, colors })
        }
        RasterRenderer::Classify { breaks, ramp, .. } => {
            let first = *breaks.first()?;
            let mut edges = vec![if stats.min.is_finite() { stats.min.min(first) } else { first }];
            edges.extend(breaks.iter().copied());
            // Each class's colour from a value inside it, so the enhancement applies as on the map.
            let colors = edges
                .windows(2)
                .enumerate()
                .map(|(i, w)| {
                    match w {
                        [a, b] if a < b => at((a + b) / 2.0),
                        [_, b] => at(*b),
                        _ => None,
                    }
                    .unwrap_or_else(|| style.renderer.classify_color(i).unwrap_or_else(|| ramp.pick(i, breaks.len())))
                })
                .collect();
            Some(ColorScale::Steps { edges, colors })
        }
        RasterRenderer::UniqueValues { values, .. } => {
            let v: Vec<(f64, Rgba)> = values
                .iter()
                .filter(|(v, _)| !mask.hides(*v as f32))
                .take(MAX_COLORBAR_VALUES)
                .map(|(v, c)| (*v, at(*v).unwrap_or(*c)))
                .collect();
            (!v.is_empty()).then_some(ColorScale::Values(v))
        }
        RasterRenderer::Colormap { .. } => {
            let cats = r.bands.first().and_then(|b| b.stats.categories.as_ref())?;
            let v: Vec<(f64, Rgba)> =
                cats.iter().filter(|v| !mask.hides(**v as f32)).filter_map(|v| at(*v).map(|c| (*v, c))).take(MAX_COLORBAR_VALUES).collect();
            (!v.is_empty()).then_some(ColorScale::Values(v))
        }
        RasterRenderer::Rgb { .. } | RasterRenderer::ShadedRelief { ramp: None, .. } => None,
    }
}

/// What a colorbar can show, said where a layer named for one can't be.
pub const COLORBAR_SHOWS: &str =
    "a colorbar shows a raster layer's colour scale or the classes of a vector layer drawn by Graduated Colors";

/// Why a colorbar can't show `l`, named as its layer (#5197): `None` for a raster, or a vector
/// layer drawn by Graduated Colors with classes ([`colorbar_shows`]); otherwise what draws it,
/// and what a colorbar shows.
pub fn colorbar_refusal(l: &Layer) -> Option<String> {
    use crate::symbology::Renderer;
    let drawn = match &l.renderer {
        _ if colorbar_shows(l) => return None,
        _ if l.geometry_type() == rustgis_data::GeometryType::None => "is a table, with nothing drawn",
        Renderer::Graduated { breaks, .. } if breaks.is_empty() => "is drawn by Graduated Colors with no classes",
        Renderer::Graduated { .. } => "is drawn as bins or a heat map",
        Renderer::Single(_) => "is drawn by a single symbol",
        Renderer::Unique { .. } => "is drawn by Unique Values",
        Renderer::Proportional { .. } => "is drawn by Proportional Symbols",
    };
    Some(format!("'{}' {drawn}: {COLORBAR_SHOWS}", l.name))
}

/// Whether a colorbar can show `l`, named as its layer: a raster, or a vector layer with
/// geometry drawn by Graduated Colors with classes, its features drawn as such (not as bins or a
/// heat map). [`colorbar_refusal`] says why not.
pub fn colorbar_shows(l: &Layer) -> bool {
    l.is_raster()
        || (l.geometry_type() != rustgis_data::GeometryType::None
            && !l.bins_points()
            && matches!(&l.renderer, crate::symbology::Renderer::Graduated { breaks, .. } if !breaks.is_empty()))
}

/// The scale a colorbar shows for `l`: a raster's colour scale ([`color_scale`]), or a vector
/// layer's Graduated Colors classes ([`graduated_scale`]).
pub fn colorbar_scale(l: &Layer) -> Option<ColorScale> {
    match &l.raster {
        Some(r) => color_scale(r),
        None => graduated_scale(l),
    }
}

/// A vector layer's Graduated Colors classes as a colorbar shows them (#5197): a box per class
/// in its colour as the map draws it ([`class_colour`]), and its bounds at the boxes' edges, none
/// at an open end ([`crate::symbology::OPEN_BELOW`], [`crate::symbology::OPEN_ABOVE`]) or where
/// a bound isn't a number. A class without a symbol of its own takes the map's fallback, the
/// first class's. The classes switched off are left out ([`colorbar_classes_off`] says which).
/// `None` for another renderer, or when every class is off.
pub fn graduated_scale(l: &Layer) -> Option<ColorScale> {
    use crate::symbology::{OPEN_ABOVE, OPEN_BELOW, Renderer, graduated_low};
    let Renderer::Graduated { breaks, min, off, .. } = &l.renderer else { return None };
    let written = |v: f64| (v.is_finite() && v > OPEN_BELOW && v < OPEN_ABOVE).then_some(v);
    let (mut edges, mut colors): (Vec<Vec<f64>>, Vec<Rgba>) = (Vec::new(), Vec::new());
    let mut lo = graduated_low(breaks, *min);
    for (i, hi) in breaks.iter().enumerate() {
        let below = std::mem::replace(&mut lo, *hi);
        if off.contains(&i) {
            continue;
        }
        // The edge under this box: the box before's upper bound, and this one's lower bound
        // where a class left out between them makes the two differ.
        match edges.last_mut() {
            Some(edge) => edge.extend(written(below).filter(|v| !edge.contains(v))),
            None => edges.push(written(below).into_iter().collect()),
        }
        edges.push(written(*hi).into_iter().collect());
        colors.push(class_colour(l, i));
    }
    (!colors.is_empty()).then_some(ColorScale::Classes { edges, colors })
}

/// The symbol the map draws Graduated Colors class `i` of `l` with: its own, else the first
/// class's, else the layer's default (as `Renderer::symbol_for`).
fn class_symbol(l: &Layer, i: usize) -> crate::symbology::Symbol {
    let symbols = match &l.renderer {
        crate::symbology::Renderer::Graduated { symbols, .. } => symbols.as_slice(),
        _ => &[],
    };
    symbols.get(i).or_else(|| symbols.first()).copied().unwrap_or_else(|| crate::symbology::Symbol::default_for(l.geometry_type(), 0))
}

/// The colour Graduated Colors class `i` of `l` shows on the map: a line's stroke, a polygon's
/// fill, a point's marks' fill. Only what draws something counts (a fill or stroke that shows a
/// colour; a line's stroke of some width; a point's marks, the strokes with markers), as the map
/// draws; with nothing left, the class's own colour. A stack of the layer's own (`fill_layers`,
/// `line_strokes`) with a layer that follows the class (no colour of its own) shows the class's
/// colour; one whose every layer has its own colour shows the same for every class, as the map
/// does. A class's own stack shows its topmost solid fill (a line's topmost plain stroke, without
/// markers or an arrow) in the order it is drawn ([`drawn_order`]), else its topmost layer: in its
/// own colour, or the class's.
fn class_colour(l: &Layer, i: usize) -> Rgba {
    use crate::fills::FillPattern;
    use crate::symbology::{LineStroke, Renderer};
    let symbol = class_symbol(l, i);
    let (strokes, fills) = match &l.renderer {
        Renderer::Graduated { class_strokes, class_fills, .. } => (class_strokes.get(&i), class_fills.get(&i)),
        _ => (None, None),
    };
    let own_strokes = strokes.is_some_and(|s| !s.is_empty());
    let stroke_stack = || drawn_order(own_or(strokes, &l.line_strokes), l.stroke_levels, |s| s.level);
    match l.geometry_type() {
        rustgis_data::GeometryType::Polyline => {
            // As the map draws a line's strokes: an arrow or markers whatever their width, in
            // their colour or only their outline; a stroke only with a width and a colour that
            // shows. Marks shown only by their outline show its colour.
            let outline = |s: &LineStroke| {
                let (_, w) = s.resolve(&symbol);
                s.markers.and_then(|m| m.outline).or(s.arrow.and_then(|a| a.outline)).filter(|o| o.a() > 0 && w > 0.0)
            };
            let draws = |s: &&LineStroke| {
                let (c, w) = s.resolve(&symbol);
                let marked = s.markers.is_some() || s.arrow.is_some();
                (c.a() > 0 && (marked || w > 0.0)) || (marked && outline(s).is_some())
            };
            let stack: Vec<&LineStroke> = stroke_stack().into_iter().filter(draws).collect();
            let plain = |s: &&LineStroke| s.markers.is_none() && s.arrow.is_none();
            let color = |s: &LineStroke| if s.resolve(&symbol).0.a() > 0 { s.color } else { outline(s) };
            shown(&stack, own_strokes, plain, color).unwrap_or(symbol.stroke)
        }
        rustgis_data::GeometryType::Polygon => {
            let own = fills.is_some_and(|f| !f.is_empty());
            let stack = drawn_order(own_or(fills, &l.fill_layers), l.stroke_levels, |f| f.level);
            // A fill shows its own colour (a gradient its first): one whose colour doesn't show
            // gives the class's box none.
            let stack: Vec<&crate::fills::FillLayer> =
                stack.into_iter().filter(|f| f.draws(symbol.fill) && f.color.unwrap_or(symbol.fill).a() > 0).collect();
            let solid = |f: &&crate::fills::FillLayer| matches!(f.pattern, FillPattern::Solid);
            shown(&stack, own, solid, |f| f.color).unwrap_or(symbol.fill)
        }
        // A point's strokes with markers are its marks, filled in the stroke's colour, else the
        // class's fill, and outlined in their outline where the stroke has a width
        // (`point_marks` in rustgis-render; a size of 0 is drawn at its smallest); without any,
        // its symbol's marker. Marks shown only by their outline show its colour.
        rustgis_data::GeometryType::Point => {
            let outline = |s: &LineStroke| {
                let width = s.width.unwrap_or(symbol.stroke_width);
                s.markers.and_then(|m| m.outline).filter(|o| o.a() > 0 && width > 0.0)
            };
            let filled = |s: &LineStroke| s.color.unwrap_or(symbol.fill).a() > 0;
            let marks = |s: &&LineStroke| s.markers.is_some() && (filled(s) || outline(s).is_some());
            let stack: Vec<&LineStroke> = stroke_stack().into_iter().filter(marks).collect();
            let color = |s: &LineStroke| if filled(s) { s.color } else { outline(s) };
            shown(&stack, own_strokes, |_| true, color).unwrap_or(symbol.fill)
        }
        rustgis_data::GeometryType::None => symbol.fill,
    }
}

/// The colour of its own a stack (bottom first) shows, `None` for the class's: a layer's stack
/// shows its class's colour wherever one of its layers follows the class; a class's `own` stack
/// shows its topmost `preferred` layer's (a solid fill, a plain stroke), else its topmost layer's.
fn shown<T>(stack: &[&T], own: bool, preferred: impl Fn(&&T) -> bool, color: impl Fn(&T) -> Option<Rgba>) -> Option<Rgba> {
    if !own && stack.iter().any(|t| color(t).is_none()) {
        return None;
    }
    stack.iter().rev().find(|t| preferred(t)).or(stack.last()).and_then(|t| color(t))
}

/// A stack bottom first, as it is drawn: when the layer draws in levels (`Layer::stroke_levels`),
/// by each one's level (its place in the stack when it has none), the stack's order among equals.
fn drawn_order<T>(stack: &[T], levels: bool, level: impl Fn(&T) -> Option<u8>) -> Vec<&T> {
    let mut drawn: Vec<(usize, &T)> = stack.iter().enumerate().map(|(i, t)| (level(t).map_or(i, usize::from), t)).collect();
    if levels {
        drawn.sort_by_key(|(at, _)| *at);
    }
    drawn.into_iter().map(|(_, t)| t).collect()
}

/// A class's own stack, unless it has none (or an empty one): then the layer's.
fn own_or<'a, T>(stack: Option<&'a Vec<T>>, layer: &'a [T]) -> &'a [T] {
    stack.filter(|s| !s.is_empty()).map_or(layer, Vec::as_slice)
}

/// What a colorbar of `l` says of its Graduated Colors classes switched off, which it leaves out
/// as the map draws none of their features: how many, and their legend labels (the first 5); or
/// that it draws an empty placeholder, every class being off (then [`graduated_scale`] is `None`).
/// `None` when none is off.
pub fn colorbar_classes_off(l: &Layer) -> Option<String> {
    use crate::symbology::{Renderer, range_label};
    let Renderer::Graduated { breaks, min, off, class_labels, .. } = &l.renderer else { return None };
    let left_out: Vec<usize> = off.iter().copied().filter(|i| *i < breaks.len()).collect();
    if left_out.is_empty() || l.is_raster() {
        return None;
    }
    if left_out.len() == breaks.len() {
        return Some(format!("the colorbar draws an empty placeholder: every class of '{}' is switched off", l.name));
    }
    // Each class's legend label: its own, else its range, else (a bound that isn't a number) its
    // place, counted from 1.
    let label = |i: usize| {
        let (lo, hi) = class_bounds(breaks, *min, i);
        let range = || match lo.is_finite() && hi.is_finite() {
            true => range_label(lo, hi),
            false => format!("class {}", i + 1),
        };
        class_labels.get(&i).cloned().unwrap_or_else(range)
    };
    let mut labels: Vec<String> = left_out.iter().take(5).map(|i| label(*i)).collect();
    if left_out.len() > 5 {
        labels.push(format!("and {} more", left_out.len() - 5));
    }
    let n = left_out.len();
    Some(format!(
        "the colorbar leaves out {n} class{} of '{}' switched off, as the map draws none of their features: {}",
        if n == 1 { "" } else { "es" },
        l.name,
        labels.join(", ")
    ))
}

/// Class `i`'s bounds, low and high, as a Graduated Colors renderer of `breaks` from `min` has
/// them; NaN past its classes.
fn class_bounds(breaks: &[f64], min: f64, i: usize) -> (f64, f64) {
    let lo = match i.checked_sub(1) {
        Some(below) => breaks.get(below).copied().unwrap_or(f64::NAN),
        None => crate::symbology::graduated_low(breaks, min),
    };
    (lo, breaks.get(i).copied().unwrap_or(f64::NAN))
}

/// What a colorbar of `l` says of the bounds of its shown Graduated Colors classes that aren't
/// numbers (NaN, infinite), which it leaves unwritten at their edges (#5197): how many. An open
/// end ([`crate::symbology::OPEN_BELOW`], [`crate::symbology::OPEN_ABOVE`]) is no such bound: it
/// has no number to write. `None` when every bound shown is written.
pub fn colorbar_bounds_unwritten(l: &Layer) -> Option<String> {
    let crate::symbology::Renderer::Graduated { breaks, min, off, .. } = &l.renderer else { return None };
    if l.is_raster() {
        return None;
    }
    // Each bound by its place: 0 the first class's low, k the k-th break.
    let mut unwritten = std::collections::BTreeSet::new();
    for i in (0..breaks.len()).filter(|i| !off.contains(i)) {
        let (lo, hi) = class_bounds(breaks, *min, i);
        unwritten.extend([(i, lo), (i + 1, hi)].into_iter().filter(|(_, v)| !v.is_finite()).map(|(at, _)| at));
    }
    let n = unwritten.len();
    (n > 0).then(|| {
        format!(
            "the colorbar of '{}' leaves {n} class bound{} unwritten: {} a number (NaN or infinite)",
            l.name,
            if n == 1 { "" } else { "s" },
            if n == 1 { "it isn't" } else { "they aren't" }
        )
    })
}
