//! Whole reads of layers read in place, kept for the tools that run after them.
//!
//! A tool reads a layer read in place whole ([`Layer::load_all_counted`]), and before this every
//! tool read it again: five tools on a large layer read it five times. [`KeptRead`] keeps those
//! reads while they fit, so the tools that follow take the same rows without reading the file.
//!
//! What is kept is a read of the file as it is: it goes when its layer is removed, replaced or
//! reloaded, when the file or one of its companions (a Shapefile's `.dbf`, a GeoPackage's
//! write-ahead log) changes size or time, and when the saved fields, or the filters that decide
//! whether a text field is read as dates, change what a read names. Only files on this computer
//! and files kept in the project are kept: a database or a file by its web address can change
//! without telling.
//!
//! Memory: reads are kept only while they leave the share of memory a job plans for
//! ([`rustgis_data::memory::share`]) as it would be without them, so a read or a tool that fitted
//! still fits; the least recently used go first ([`KeptRead::make_way`], after each command and
//! before each tool), and an edit that needs their memory drops them all
//! (`Session::room_for_edit`). On the parcels (448k rows, 121 fields) one read is about 2.5 GB, so
//! it is kept on a computer with 16 GB, and not on one with 8. They aren't part of what the session
//! says it holds, which counts what it can't give back. Where the memory isn't known (the browser)
//! nothing is kept.

use std::sync::{Arc, Mutex, PoisonError};

use rustgis_data::{Dataset, Field, GeometryType};
use rustgis_map::{Layer, Unreadable, source::ReadIdentity};

/// The whole reads kept for the session's tools (see the module's documentation). Cloning shares
/// them: a tool running on another thread, or a model or script run ahead on a copy of the
/// session, takes and keeps the same reads.
#[derive(Clone, Default)]
pub(crate) struct KeptRead {
    /// Least recently used first.
    kept: Arc<Mutex<Vec<Kept>>>,
    /// How many times a layer's file was read here rather than taken from what is kept.
    #[cfg(test)]
    reads: Arc<std::sync::atomic::AtomicUsize>,
}

struct Kept {
    key: Key,
    /// The fields the read named, from the source's header ([`Layer::whole_read_fields`]).
    fields: Option<Vec<Field>>,
    dataset: Dataset,
    unread: Unreadable,
    bytes: u64,
}

/// What a read of a layer depends on beside its header's fields.
#[derive(PartialEq)]
struct Key {
    id: u32,
    instance: u64,
    revision: u64,
    name: String,
    dataset_name: String,
    source: Option<String>,
    table: Option<String>,
    geometry_type: GeometryType,
    zm_dropped: bool,
    identity: ReadIdentity,
    files: Vec<Stamp>,
}

/// A file as it was when it was read: its name, size and time of last change, and on Unix which
/// file it is and when its status changed, so a file replaced by one of the same size and time
/// isn't taken for it.
#[derive(PartialEq)]
struct Stamp {
    name: std::ffi::OsString,
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// Device, inode and status change time (seconds, nanoseconds), on Unix.
    file: Option<(u64, u64, i64, i64)>,
}

impl Stamp {
    fn of(name: std::ffi::OsString, meta: &std::fs::Metadata) -> Stamp {
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let file = None;
        Stamp { name, len: meta.len(), modified: meta.modified().ok(), file }
    }
}

impl Key {
    /// `None` for a layer whose reads aren't kept: not read in place, or read from a database or by
    /// a web address, or from a file that can't be looked at now.
    fn of(l: &Layer) -> Option<Key> {
        let identity = l.source.as_ref()?.read_identity();
        let files = if identity.is_embedded() { Vec::new() } else { stamps(std::path::Path::new(identity.path.as_deref()?))? };
        Some(Key {
            id: l.id,
            instance: l.instance_id(),
            revision: l.replacement_revision(),
            name: l.name.clone(),
            dataset_name: l.dataset.name.clone(),
            source: l.dataset.source.clone(),
            table: l.linked_table().map(String::from),
            geometry_type: l.dataset.geometry_type,
            zm_dropped: l.dataset.zm_dropped,
            identity,
            files,
        })
    }

    fn same_layer(&self, l: &Layer) -> bool {
        self.id == l.id && self.instance == l.instance_id()
    }
}

/// The file at `path` and its companions (the files beside it whose names start with its name
/// before the extension, such as a Shapefile's `.dbf` or a GeoPackage's `-wal`), or every file in
/// it for a folder (a File Geodatabase); `None` when it can't be looked at.
fn stamps(path: &std::path::Path) -> Option<Vec<Stamp>> {
    let stamp = Stamp::of;
    let meta = std::fs::metadata(path).ok()?;
    let mut files = Vec::new();
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).ok()? {
            let entry = entry.ok()?;
            files.push(stamp(entry.file_name(), &entry.metadata().ok()?));
        }
    } else {
        let own = path.file_name()?;
        files.push(stamp(own.to_os_string(), &meta));
        let stem = format!("{}.", path.file_stem()?.to_str()?.to_lowercase());
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let Some(lower) = name.to_str().map(str::to_lowercase) else { continue };
            // SQLite's shared-memory index changes as readers come and go, not with the data.
            if name != own && lower.starts_with(&stem) && !lower.ends_with("-shm") {
                files.push(stamp(name, &entry.metadata().ok()?));
            }
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Some(files)
}

impl KeptRead {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Kept>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The read kept of `l`, when it is still a read of the layer and its file as they are now.
    pub(crate) fn get(&self, l: &Layer) -> Option<(Dataset, Unreadable)> {
        let key = Key::of(l)?;
        if !self.lock().iter().any(|k| k.key == key) {
            return None;
        }
        // Opening the source to look at its header may take a moment: not while others wait.
        let fields = l.whole_read_fields().ok()?;
        let mut kept = self.lock();
        let at = kept.iter().position(|k| k.key == key && k.fields == fields)?;
        let hit = kept.remove(at);
        let found = (hit.dataset.clone(), hit.unread.clone());
        kept.push(hit);
        Some(found)
    }

    /// `l` read whole: the read kept of it ([`KeptRead::get`]), or `read()`, kept when it fits. An
    /// earlier read of `l` that no longer is goes before `read()` starts, so the two are never
    /// held together.
    pub(crate) fn read(
        &self,
        l: &Layer,
        read: impl FnOnce() -> Result<(Dataset, Unreadable), String>,
    ) -> Result<(Dataset, Unreadable), String> {
        if let Some(found) = self.get(l) {
            return Ok(found);
        }
        let key = Key::of(l);
        // Stale: its layer as it was, or its file before it changed.
        let stale = self.take(|k| k.key.same_layer(l));
        drop(stale);
        #[cfg(test)]
        self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (dataset, unread) = read()?;
        // Looked at again after the read: a file that changed while it was read isn't kept.
        if let Some(key) = key.filter(|k| Key::of(l).is_some_and(|now| now == *k))
            && let Ok(fields) = l.whole_read_fields()
        {
            self.keep(Kept { key, fields, bytes: dataset.features.held_bytes() as u64, dataset: dataset.clone(), unread: unread.clone() });
        }
        Ok((dataset, unread))
    }

    /// Keeps `new` when it can be kept without lowering the share of memory a job plans for
    /// ([`KeptRead::make_way`]), the least recently used reads of other layers giving way first.
    fn keep(&self, new: Kept) {
        let (id, instance) = (new.key.id, new.key.instance);
        let mut kept = self.lock();
        // Two tools that ran together may both have read it.
        let gone: Vec<Kept> = kept.extract_if(.., |k| k.key.id == id && k.key.instance == instance).collect();
        kept.push(new);
        drop(kept);
        drop(gone);
        self.make_way(|i, n| (i, n) == (id, instance));
        // Still lowering it with only this one: not kept either.
        self.make_way(|_, _| false);
    }

    /// Drops the least recently used read of a layer `keeps` doesn't accept while what is kept
    /// lowers the share of memory a job plans for ([`rustgis_data::memory::share`]), so keeping
    /// reads never turns a run that fitted into a refusal. Run after each command, as what the
    /// session holds and the computer has free change, and before a tool reads, sparing the
    /// layers it reads.
    pub(crate) fn make_way(&self, keeps: impl Fn(u32, u64) -> bool) {
        if self.lock().is_empty() {
            return;
        }
        // Asks the system: not under the lock.
        let (memory, free, held) = (rustgis_data::memory::physical(), rustgis_data::memory::available(), rustgis_data::memory::held());
        let mut kept = self.lock();
        // Where the memory isn't known, nothing says what keeping costs: nothing is kept.
        if memory.is_none() {
            let gone = std::mem::take(&mut *kept);
            drop(kept);
            drop(gone);
            return;
        }
        let total: u64 = kept.iter().map(|k| k.bytes).sum();
        // The share with only `kept_bytes` of them kept: those count as held (what the session
        // says it holds leaves them out), and the rest as free (what the system says is free
        // doesn't count any of them).
        let share_with = |kept_bytes: u64| {
            let freed = total.saturating_sub(kept_bytes);
            rustgis_data::memory::share(memory, held.saturating_add(kept_bytes), free.map(|f| f.saturating_add(freed)))
        };
        let full = share_with(0);
        let mut gone = Vec::new();
        let mut left = total;
        while left > 0 && share_with(left) < full {
            let Some(at) = kept.iter().position(|k| !keeps(k.key.id, k.key.instance)) else { break };
            let old = kept.remove(at);
            left = left.saturating_sub(old.bytes);
            gone.push(old);
        }
        drop(kept);
        drop(gone);
    }

    /// Takes the reads `which` picks out, to drop them once the lock is let go.
    fn take(&self, which: impl Fn(&Kept) -> bool) -> Vec<Kept> {
        self.lock().extract_if(.., |k| which(k)).collect()
    }

    /// Drops the reads of layers no map of `project` holds now as they were read: removed, or
    /// replaced by another of the same id, or loaded into memory.
    pub(crate) fn retain_layers(&self, project: &crate::project::Project) {
        let layers = || project.maps.iter().flat_map(|m| &m.layers);
        drop(self.take(|k| !layers().any(|l| k.key.same_layer(l) && l.is_streamed())));
    }

    /// Whether any read is kept.
    pub(crate) fn holds(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Drops every read kept.
    pub(crate) fn clear(&self) {
        drop(std::mem::take(&mut *self.lock()));
    }
}

#[cfg(test)]
mod tests {
    use crate::Session;
    use rustgis_data::{Coord, Dataset, Field, FieldType, Geometry, GeometryType, Value};
    use serde_json::json;
    use std::sync::atomic::Ordering;

    fn points() -> Dataset {
        let mut ds = Dataset::new("pts", GeometryType::Point, vec![Field::new("value", FieldType::Double)]);
        for i in 0..200u32 {
            ds.push_next(Some(Geometry::Point(Coord::new(f64::from(i % 20), f64::from(i / 20)))), vec![Value::Float(f64::from(i))]);
        }
        ds
    }

    /// Tools that follow one another on a layer read in place read its file once, with the same
    /// result and notices as the first; a change to the file, and removing the layer, end that.
    #[test]
    fn tools_that_follow_read_a_layer_once() {
        // Nothing is kept where the memory isn't known (the browser, a fuzzing build).
        if rustgis_data::memory::physical().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("rustgis-kept-read-{}-{}", std::process::id(), crate::project_log::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pts.gpkg");
        let mut s = Session::new(crate::Project::default());
        s.map_mut().add_dataset(points());
        s.run("share.exportLayer", &json!({"layer": "pts", "path": path})).unwrap();
        let mut s = Session::new(crate::Project::default());
        s.run("layer.addData", &json!({"path": path, "name": "pts", "stream": true})).unwrap();
        assert!(s.map().layer_by_name("pts").unwrap().is_streamed());
        let counter = std::sync::Arc::clone(&s.kept_read.reads);
        let reads = || counter.load(Ordering::Relaxed);
        let buffer = |s: &mut Session, out: &str| {
            let mark = s.notice_mark();
            let cmd = json!({"tool": "buffer", "params": {"input": "pts", "distance": 0.25, "output": out}});
            s.run("gp.run", &cmd).unwrap();
            let said: Vec<String> = s.notices_since(mark).iter().map(|n| n.text.replace(out, "OUT")).collect();
            (s.map().layer_by_name(out).unwrap().dataset.features.clone(), said)
        };

        let first = buffer(&mut s, "b1");
        assert_eq!(reads(), 1);
        assert!(s.kept_read.holds());
        let second = buffer(&mut s, "b2");
        assert_eq!(reads(), 1, "the second tool takes the kept read");
        assert_eq!(first.0.len(), 200);
        assert_eq!(first, second);

        // The file changes (here only its time): read again.
        let later = std::fs::metadata(&path).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(later).unwrap();
        assert_eq!(buffer(&mut s, "b3"), first);
        assert_eq!(reads(), 2, "a changed file is read again");

        s.run("layer.remove", &json!({"layer": "pts"})).unwrap();
        assert!(!s.kept_read.holds(), "a removed layer's read goes");
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
