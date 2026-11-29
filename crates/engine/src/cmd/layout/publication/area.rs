//! A publication's area given in the map's own coordinate system (#3322).

use super::*;
use rustgis_data::raster::Crs;

/// The cells a side of the grid that finds what a rectangle covers. Its inside is sampled as well as
/// its edges: a rectangle wider than its projection has no edge on the Earth.
const GRID: u32 = 32;

/// `extent` read in `crs`, which is the active map's own system: the area's size as a
/// longitude/latitude extent (for the graticule and the north arrow, which go by degrees), and the
/// rectangle itself in the map's coordinates, which is what the frame shows.
pub(super) fn in_map_system(s: &Session, extent: Option<&Value>, crs: Crs) -> Result<(Extent, Extent), String> {
    let extent = extent.filter(|v| !v.is_null()).ok_or("crs goes with extent")?;
    let map = s.map();
    // Web Mercator's own system is the Earth's: another body's map has none to name.
    let own = map.own_system().filter(|_| map.body().is_earth()).ok_or(
        "the map has no flat system of its own here (the globe, a world projection or another body's map): give extent in degrees without crs",
    )?;
    if crs != own {
        return Err(format!(
            "extent is in {}, but the map is in {}: give it in the map's system, or in degrees without crs",
            crs.label(),
            own.label()
        ));
    }
    let sides: Option<Vec<f64>> =
        extent.as_array().filter(|a| a.len() == 4).and_then(|a| a.iter().map(|x| x.as_f64().filter(|x| x.is_finite())).collect());
    let plane = match sides.as_deref() {
        Some([w, so, e, n]) if w < e && so < n => Extent::new(*w, *so, *e, *n),
        _ => return Err("extent is [west, south, east, north] in the map's coordinates with crs".into()),
    };
    let places: Vec<Coord> = crate::cmd::workspace::places_in(map, plane, GRID).collect();
    if places.is_empty() {
        return Err("the extent names no place on the map".into());
    }
    // The frame keeps its centre in longitude and latitude, and one it can't be drawn at is moved.
    let center = map
        .to_lonlat(plane.center())
        .filter(|c| rustgis_map::layout::frame_center_placed(map, *c))
        .ok_or("the extent's centre has no place on the map")?;
    Ok((size_in_degrees(map, plane, center, &places), plane))
}

/// An extent as large as `places`, those of `plane` centred on `center` (the part of a rectangle off
/// the Earth counts for nothing, though the frame still shows it): continuous over ±180°; and
/// around a pole, where the width in longitude says nothing, a square twice the way from the pole to
/// the farthest of them.
fn size_in_degrees(map: &rustgis_map::Map, plane: Extent, center: Coord, places: &[Coord]) -> Extent {
    let flat = map.flat();
    let holds = |c: Coord| c.x >= plane.min_x && c.x <= plane.max_x && c.y >= plane.min_y && c.y <= plane.max_y;
    // Only a pole the projection places: Web Mercator puts its own at 85°.
    let pole = [90.0, -90.0].into_iter().find(|lat| {
        let at = Coord::new(center.x, *lat);
        rustgis_map::layout::frame_center_placed(map, at) && flat.forward_checked(at).is_some_and(holds)
    });
    if let Some(pole) = pole {
        let far = places.iter().map(|c| (c.y - pole).abs()).fold(0.0, f64::max);
        return Extent::new(-far, -far, far, far);
    }
    let mut size = Extent::EMPTY;
    for c in places {
        size.expand(Coord::new(center.x + (c.x - center.x + 180.0).rem_euclid(360.0) - 180.0, c.y));
    }
    size
}
