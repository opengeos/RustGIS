//! Projected copies of the same geometry, shared between the layers that hold it. A tool that
//! adds fields to a layer's rows in a new layer, such as Join Field, makes a layer whose rows
//! share their geometry with the one it read ([`Features::shares_geometry`]); drawn, each would
//! otherwise make its own copy of that geometry in the map's projection, as large as the geometry
//! itself. The copies are listed here without being held: one lives as long as a layer holds it,
//! and a layer drawn later with the same geometry, in the same system and projection, takes it.
//!
//! [`Features::shares_geometry`]: rustgis_data::Features::shares_geometry

use std::sync::{Arc, Mutex, Weak};

use rustgis_data::Geometry;
use rustgis_data::raster::Crs;
use rustgis_geom::Extent;

/// A projected copy of one geometry, as [`crate::Layer::projected_in`] made it.
#[derive(Clone)]
pub(crate) struct Shared {
    pub(crate) geoms: Arc<Vec<Option<Geometry>>>,
    pub(crate) extents: Arc<Vec<Extent>>,
    pub(crate) vertices: usize,
    /// How many features have a place that can't be given in longitude/latitude, when the copy
    /// counted them (a layer held in another system).
    pub(crate) unplaced: Option<Result<usize, String>>,
}

struct Kept {
    /// The geometry it is a copy of ([`rustgis_data::Features::geometry_key`]).
    shapes: Weak<()>,
    /// The system that geometry is held in.
    crs: Crs,
    /// The projection, by the key layers keep their copies by ([`crate::Layer::is_cached`]).
    key: String,
    geoms: Weak<Vec<Option<Geometry>>>,
    extents: Weak<Vec<Extent>>,
    vertices: usize,
    unplaced: Option<Result<usize, String>>,
}

impl Kept {
    fn live(&self) -> bool {
        self.shapes.strong_count() > 0 && self.geoms.strong_count() > 0 && self.extents.strong_count() > 0
    }
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

fn kept() -> std::sync::MutexGuard<'static, Vec<Kept>> {
    // The list holds no data of its own, only the way to copies layers hold: recover it.
    KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The copy of geometry `shapes`, held in `crs`, in the projection `key` names, while a layer
/// holds one.
pub(crate) fn find(shapes: &Weak<()>, crs: Crs, key: &str) -> Option<Shared> {
    let mut kept = kept();
    kept.retain(Kept::live);
    let k = kept.iter().find(|k| k.shapes.ptr_eq(shapes) && k.crs == crs && k.key == key)?;
    Some(Shared { geoms: k.geoms.upgrade()?, extents: k.extents.upgrade()?, vertices: k.vertices, unplaced: k.unplaced.clone() })
}

/// Lets a layer drawn later with the same geometry take `copy` ([`find`]).
pub(crate) fn keep(shapes: Weak<()>, crs: Crs, key: &str, copy: &Shared) {
    let mut kept = kept();
    kept.retain(|k| k.live() && !(k.shapes.ptr_eq(&shapes) && k.crs == crs && k.key == key));
    kept.push(Kept {
        shapes,
        crs,
        key: key.to_string(),
        geoms: Arc::downgrade(&copy.geoms),
        extents: Arc::downgrade(&copy.extents),
        vertices: copy.vertices,
        unplaced: copy.unplaced.clone(),
    });
}
