//! The rows a layer's definition query keeps, kept until anything they were found from changes, so
//! the Layers pane, hit tests and each drawing don't run the query over every row each time they
//! ask. Kept without the rows themselves: a byte a row.

use std::sync::{Arc, Mutex, Weak};

use rustgis_data::query::Env;
use rustgis_data::raster::Crs;
use rustgis_data::{Dataset, Field, GeometryType};

/// Everything a query's matches are found from, as it was: compared by value, but for the rows,
/// compared by identity, which any change to a row's value or geometry, or to which rows there
/// are, replaces ([`rustgis_data::Features::allocation_key`]): an edit, a reload, a streamed
/// layer's rows read again.
#[derive(Debug, Clone)]
struct Found {
    rows: Weak<rustgis_data::Table>,
    query: String,
    fields: Vec<Field>,
    /// A query reads these too (the units of `$area`, the place of a row).
    crs: Option<Crs>,
    held_in: Crs,
    geometry_type: GeometryType,
    windowed: bool,
    /// The scale, page and row offset, kept only for a query that reads them
    /// ([`rustgis_data::query::reads_drawing_context`]).
    env: Option<Env>,
    /// One entry a row: whether the query keeps it. Shared by the layer's copies (Undo steps,
    /// drawings) that took it, never copied.
    keeps: Arc<[bool]>,
}

impl Found {
    fn of(&self, query: &str, ds: &Dataset, env: &Env) -> bool {
        self.rows.ptr_eq(&ds.features.allocation_key())
            && self.query == query
            && self.fields == ds.fields
            && self.crs == ds.crs
            && self.held_in == ds.held_in
            && self.geometry_type == ds.geometry_type
            && self.windowed == ds.windowed
            && self.env.as_ref().is_none_or(|kept| kept == env)
    }
}

/// A layer's own: a copy of the layer takes what it holds, and what a copy finds later (a
/// streamed chunk's rows, an Undo step's) stays that copy's.
#[derive(Debug, Default)]
pub(super) struct Cache(Mutex<Option<Found>>);

impl Clone for Cache {
    fn clone(&self) -> Self {
        Cache(Mutex::new(self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()))
    }
}

impl Cache {
    /// The rows `query` keeps of `ds` in `env`, as `find` finds them, found again only when
    /// something they are found from has changed since they were last found.
    pub(super) fn keeps(&self, query: &str, ds: &Dataset, env: &Env, find: impl FnOnce() -> Vec<bool>) -> Vec<bool> {
        // The memo is disposable; a poisoned lock leaves the rows as they were.
        if let Some(found) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|f| f.of(query, ds, env)) {
            return found.keeps.to_vec();
        }
        #[cfg(test)]
        RUNS.with(|r| r.set(r.get() + 1));
        // Found without the lock, which a copy of the layer drawing on another thread may want.
        let keeps = find();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Found {
            rows: ds.features.allocation_key(),
            query: query.to_owned(),
            fields: ds.fields.clone(),
            crs: ds.crs,
            held_in: ds.held_in,
            geometry_type: ds.geometry_type,
            windowed: ds.windowed,
            env: rustgis_data::query::reads_drawing_context(query).then(|| env.clone()),
            keeps: keeps.as_slice().into(),
        });
        keeps
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread ran a layer's definition query over its rows, for the tests.
    pub(crate) static RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
