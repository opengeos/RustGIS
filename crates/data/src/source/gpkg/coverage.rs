//! Fast, snapshot-consistent R-tree coverage proof and bounded in-process cache for GeoPackage
//! complete-extent reads ([`super::GpkgSource::read_clip_area`]).
//!
//! To guarantee no feature is silently omitted when reading through an R-tree, `read_clip_area`
//! proves whether every row in the feature table appears in `rtree_<table>_<geom>_rowid`.
//! Walking `rtree_..._rowid` in key order through SQLite does random 4 KiB reads when its leaf
//! pages are interleaved with `_node` pages on disk, and `SUM(1)` also steps through every row in
//! SQLite's VM.
//!
//! Instead, while the caller's read transaction holds SQLite's read lock / WAL read mark:
//! 1. If the database is unchanged since an earlier proof (checked by file identity, size, mtime,
//!    SQLite header bytes including `file_change_counter`, WAL/SHM state, and `PRAGMA data_version`),
//!    the remembered proof is reused in microseconds.
//! 2. Otherwise, when the database has no active WAL frames, table row counts read only the B-tree
//!    interior pages and leaf page headers (`0x0d` cell counts) directly from the file in ascending
//!    disk page order with coalesced multi-threaded reads (`crate::threads::max()`).
//! 3. When a WAL has active frames and the table is large, several read-only SQLite connections
//!    count disjoint rowid ranges after proving via `PRAGMA data_version` that every connection
//!    acquired the same WAL snapshot as the caller's transaction.
//! 4. Any unexpected structure, corrupt page, or concurrent write falls back cleanly to SQLite on
//!    the caller's snapshot connection.

use super::{file_identity, open_db};
use crate::progress;
use crate::{DataError, Result};
use rusqlite::Connection;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Maximum entries in the process-wide coverage proof cache.
const MAX_CACHED_TABLES: usize = 64;

/// Maximum unindexed row ids remembered per cached table (keeps memory bounded).
pub(super) const MAX_CACHED_UNINDEXED: usize = 16_384;

/// SQLite B-tree page types for rowid tables.
const PAGE_TABLE_INTERIOR: u8 = 0x05;
const PAGE_TABLE_LEAF: u8 = 0x0d;

/// Maximum B-tree depth allowed before falling back to SQLite (guards against cyclic/corrupt files).
const MAX_BTREE_DEPTH: usize = 32;

/// Minimum leaf pages before spawning worker threads for B-tree header reads.
const PARALLEL_LEAVES: usize = 128;

/// Coalesce sorted pages separated by at most this many pages into one read, up to `MAX_SPAN_BYTES`.
const COALESCE_GAP: u32 = 8;
const MAX_SPAN_BYTES: usize = 1 << 20;

/// Minimum rowid span before using parallel SQLite connections in WAL mode.
const PARALLEL_WAL_SPAN: i128 = 100_000;

/// Metadata fingerprint of one file on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileMeta {
    identity: Option<(u64, u64)>,
    len: u64,
    mtime: SystemTime,
}

impl FileMeta {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta.modified().ok()?;
        Some(Self { identity: file_identity(path), len: meta.len(), mtime })
    }
}

/// State of the database's `-wal` and `-shm` sidecar files.
#[derive(Clone, Debug, PartialEq, Eq)]
enum WalStamp {
    Absent,
    Empty(FileMeta),
    Present { wal: FileMeta, wal_header: [u8; 32], shm_header: [u8; 48] },
}

/// Complete on-disk state fingerprint of a SQLite database file and its WAL sidecars.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CoverageStamp {
    main: FileMeta,
    /// Bytes `16..44` of page 1: page size, write/read versions (18..20), reserved, change counter
    /// (24..28), db size in pages (28..32), freelist (32..40), schema cookie (40..44).
    db_header: [u8; 28],
    wal: WalStamp,
}

impl CoverageStamp {
    /// Captures the current state of `path` and its `-wal`/`-shm` sidecars.
    /// Returns `None` if the header cannot be verified (e.g., non-SQLite, truncated, or a non-empty
    /// WAL whose `-shm` WAL-index header is absent or mid-update).
    pub(super) fn capture(path: &Path) -> Option<Self> {
        let main = FileMeta::of(path)?;
        let mut head = [0u8; 44];
        let mut f = File::open(path).ok()?;
        f.read_exact(&mut head).ok()?;
        if head.get(0..16) != Some(b"SQLite format 3\0".as_slice()) {
            return None;
        }
        let mut db_header = [0u8; 28];
        db_header.copy_from_slice(head.get(16..44)?);
        let wal = capture_wal(path)?;
        Some(Self { main, db_header, wal })
    }

    /// Whether the database is in rollback journal mode (write & read format version != 2).
    /// In rollback mode SQLite guarantees `file_change_counter` increments on every commit, even
    /// within a single filesystem timestamp tick, so the cross-instance cache is airtight.
    pub(super) fn is_rollback_mode(&self) -> bool {
        self.db_header[2] != 2 && self.db_header[3] != 2 && matches!(self.wal, WalStamp::Absent)
    }

    /// Whether there are no active WAL frames on disk.
    pub(super) fn wal_is_empty(&self) -> bool {
        matches!(self.wal, WalStamp::Absent | WalStamp::Empty(_))
    }
}

fn sidecar_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn capture_wal(path: &Path) -> Option<WalStamp> {
    let wal_path = sidecar_path(path, "-wal");
    let wal_meta = match std::fs::metadata(&wal_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(WalStamp::Absent),
        Err(_) => return None,
    };
    let mtime = wal_meta.modified().ok()?;
    let meta = FileMeta { identity: file_identity(&wal_path), len: wal_meta.len(), mtime };
    if meta.len == 0 {
        return Some(WalStamp::Empty(meta));
    }
    let mut wal_header = [0u8; 32];
    let mut wf = File::open(&wal_path).ok()?;
    wf.read_exact(&mut wal_header).ok()?;
    // Verify the WAL-index (`-shm`) header: SQLite stores two identical 48-byte copies at offsets
    // 0 and 48 so a reader can detect a concurrent update without locking.
    let shm_path = sidecar_path(path, "-shm");
    let mut shm_buf = [0u8; 96];
    let mut sf = File::open(&shm_path).ok()?;
    sf.read_exact(&mut shm_buf).ok()?;
    let first = shm_buf.get(0..48)?;
    let second = shm_buf.get(48..96)?;
    if first != second {
        return None;
    }
    let mut shm_header = [0u8; 48];
    shm_header.copy_from_slice(first);
    Some(WalStamp::Present { wal: meta, wal_header, shm_header })
}

/// Remembered outcome of a coverage proof for a feature table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CoverageResult {
    /// Every row of the table is present in the R-tree (zero unindexed rows).
    Complete,
    /// Exact `by` ids of rows missing from the R-tree.
    Unindexed(Arc<[i64]>),
}

/// Per-`GpkgSource` remembered proof, verified against both [`CoverageStamp`] and `self.conn`'s
/// `PRAGMA data_version` (which detects every commit in both rollback and WAL mode).
#[derive(Clone)]
pub(super) struct InstanceCoverage {
    stamp: CoverageStamp,
    data_version: i64,
    result: CoverageResult,
}

impl InstanceCoverage {
    pub(super) fn new(stamp: CoverageStamp, data_version: i64, result: CoverageResult) -> Self {
        Self { stamp, data_version, result }
    }

    pub(super) fn matches(&self, stamp: &CoverageStamp, data_version: i64) -> Option<CoverageResult> {
        (self.stamp == *stamp && self.data_version == data_version).then(|| self.result.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CacheKey {
    pub(super) path: PathBuf,
    pub(super) table: String,
    pub(super) keys: String,
    pub(super) pk: String,
    pub(super) by: String,
}

struct CacheEntry {
    key: CacheKey,
    stamp: CoverageStamp,
    result: CoverageResult,
}

static CACHE: Mutex<Vec<CacheEntry>> = Mutex::new(Vec::new());

/// Looks up a remembered proof for a non-WAL database across `GpkgSource` opens in this process.
pub(super) fn lookup_global(key: &CacheKey, stamp: &CoverageStamp) -> Option<CoverageResult> {
    if !stamp.is_rollback_mode() {
        return None;
    }
    let mut cache = CACHE.lock().ok()?;
    let pos = cache.iter().position(|e| &e.key == key)?;
    if cache.get(pos)?.stamp == *stamp {
        let entry = cache.remove(pos);
        let result = entry.result.clone();
        cache.push(entry);
        Some(result)
    } else {
        // File changed: drop stale entry.
        cache.remove(pos);
        None
    }
}

/// Stores a verified proof for a non-WAL database in the bounded process-wide cache.
pub(super) fn store_global(key: CacheKey, stamp: CoverageStamp, result: CoverageResult) {
    if !stamp.is_rollback_mode() {
        return;
    }
    let Ok(mut cache) = CACHE.lock() else { return };
    if let Some(pos) = cache.iter().position(|e| e.key == key) {
        cache.remove(pos);
    }
    if cache.len() >= MAX_CACHED_TABLES {
        cache.remove(0);
    }
    cache.push(CacheEntry { key, stamp, result });
}

/// Queries SQLite's `PRAGMA data_version` on a connection that has no active transaction.
pub(super) fn data_version(conn: &Connection) -> Option<i64> {
    conn.query_row("PRAGMA data_version", [], |r| r.get(0)).ok()
}

/// Shared context for fast table row counting inside an active read snapshot.
pub(super) struct CountContext<'a> {
    pub(super) conn: &'a Connection,
    pub(super) path: Option<(&'a Path, Option<(u64, u64)>)>,
    pub(super) stamp_before: Option<&'a CoverageStamp>,
    /// Reads `PRAGMA data_version` on a connection outside the snapshot transaction; matching
    /// `dv_before` proves no commit happened since before the snapshot began.
    pub(super) probe_dv: &'a dyn Fn() -> Option<i64>,
    pub(super) dv_before: Option<i64>,
    pub(super) budget: usize,
    pub(super) cancellable: bool,
    pub(super) sql_error: &'a dyn Fn(rusqlite::Error) -> DataError,
}

impl CountContext<'_> {
    /// Counts rows in a SQLite rowid table (`raw_name`, unquoted) using the fastest snapshot-safe
    /// method available, falling back cleanly to `self.conn` (which holds the active read snapshot).
    pub(super) fn count_table(&self, raw_name: &str, quoted_table: &str, range_col: &str) -> Result<i64> {
        progress::check()?;

        // Path 1: direct B-tree leaf header count in ascending disk page order (multi-threaded).
        // Requires a real file on disk, no active WAL frames, and snapshot consistency proved via
        // `probe_dv` (plus `_snapshot`'s SHARED lock in rollback mode).
        if let (Some((path, expected_id)), Some(stamp), Some(dv0)) = (self.path, self.stamp_before, self.dv_before)
            && stamp.wal_is_empty()
            && let Some(count) = self.count_btree_direct(raw_name, path, expected_id, stamp, dv0)?
        {
            return Ok(count);
        }

        // Path 2: parallel read-only SQLite connections by rowid range (used for active WAL mode on
        // large tables), snapshot-verified via `probe_dv`.
        if let (Some((path, expected_id)), Some(dv0)) = (self.path, self.dv_before)
            && crate::threads::max() > 1
            && let Some(count) = self.count_parallel_sqlite(quoted_table, range_col, path, expected_id, dv0)?
        {
            return Ok(count);
        }

        // Path 3: single-connection SQLite fallback on the active snapshot.
        let expr = if self.cancellable { "coalesce(sum(1), 0)" } else { "count(*)" };
        self.conn.query_row(&format!("SELECT {expr} FROM {quoted_table}"), [], |row| row.get::<_, i64>(0)).map_err(self.sql_error)
    }

    /// Counts rows of a SQLite rowid table by walking only interior B-tree pages and summing the
    /// 2-byte `cell_count` field of every leaf page (`0x0d`) in ascending disk page order.
    /// Returns `Ok(None)` to fall back to SQLite whenever any invariant cannot be confirmed.
    fn count_btree_direct(
        &self,
        raw_name: &str,
        path: &Path,
        expected_id: Option<(u64, u64)>,
        stamp_before: &CoverageStamp,
        dv_before: i64,
    ) -> Result<Option<i64>> {
        let journal: String = match self.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)) {
            Ok(j) => j,
            Err(_) => return Ok(None),
        };
        let is_wal = journal.eq_ignore_ascii_case("wal");
        if is_wal && !stamp_before.wal_is_empty() {
            return Ok(None);
        }

        let rootpage: i64 = match self.conn.query_row(
            "SELECT rootpage FROM sqlite_master WHERE type = 'table' AND lower(name) = lower(?1)",
            [raw_name],
            |r| r.get(0),
        ) {
            Ok(r) => r,
            Err(_) => return Ok(None),
        };
        let Ok(root) = u32::try_from(rootpage) else { return Ok(None) };
        if root < 2 {
            return Ok(None);
        }

        let page_size_i64: i64 = match self.conn.query_row("PRAGMA page_size", [], |r| r.get(0)) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let page_count_i64: i64 = match self.conn.query_row("PRAGMA page_count", [], |r| r.get(0)) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        let Ok(page_size) = usize::try_from(page_size_i64) else { return Ok(None) };
        let Ok(page_count) = u32::try_from(page_count_i64) else { return Ok(None) };
        if !(512..=65_536).contains(&page_size) || !page_size.is_power_of_two() || root > page_count {
            return Ok(None);
        }

        if expected_id.is_some() && file_identity(path) != expected_id {
            return Ok(None);
        }
        let file = match File::open(path) {
            Ok(f) => f,
            Err(_) => return Ok(None),
        };
        let mut db_hdr = [0u8; 44];
        if read_exact_at(&file, &mut db_hdr, 0).is_err() || db_hdr.get(0..16) != Some(b"SQLite format 3\0".as_slice()) {
            return Ok(None);
        }
        let reserved = usize::from(db_hdr[20]);
        let Some(usable_size) = page_size.checked_sub(reserved).filter(|&u| u >= 480) else {
            return Ok(None);
        };
        let file_len = match file.metadata() {
            Ok(m) => m.len(),
            Err(_) => return Ok(None),
        };
        if file_len < u64::from(page_count).saturating_mul(page_size as u64) {
            return Ok(None);
        }

        let max_pages = (self.budget / 8 / size_of::<u32>()).max(4096).min(page_count as usize);

        let mut level: Vec<u32> = vec![root];
        let mut leaves: Vec<u32> = Vec::new();
        let mut direct_rows: u64 = 0;
        let mut visited_pages: usize = 0;
        let mut peek = [0u8; 8];

        for _depth in 0..MAX_BTREE_DEPTH {
            let Some(&first) = level.first() else {
                break;
            };
            level.sort_unstable();
            let first = level.first().copied().unwrap_or(first);
            let first_off = u64::from(first.saturating_sub(1)).saturating_mul(page_size as u64);
            if read_exact_at(&file, &mut peek, first_off).is_err() {
                return Ok(None);
            }
            if peek[0] == PAGE_TABLE_LEAF {
                leaves.extend_from_slice(&level);
                level.clear();
                break;
            }

            let Some((next_level, level_direct_rows)) =
                read_interior_level(path, &file, &level, page_size, page_count, usable_size, max_pages)?
            else {
                return Ok(None);
            };
            visited_pages = visited_pages.saturating_add(level.len());
            if visited_pages > page_count as usize {
                return Ok(None);
            }
            direct_rows = direct_rows.saturating_add(level_direct_rows);
            level = next_level;
        }

        if !level.is_empty() {
            return Ok(None);
        }

        visited_pages = visited_pages.saturating_add(leaves.len());
        if visited_pages > page_count as usize {
            return Ok(None);
        }

        let Some(leaf_rows) = count_leaf_pages(path, &file, &mut leaves, page_size, page_count)? else {
            return Ok(None);
        };
        let total = direct_rows.saturating_add(leaf_rows);

        // Final snapshot consistency proof: no commit occurred while we read pages, and in WAL
        // mode `-wal` is still empty/absent.
        if (self.probe_dv)() != Some(dv_before) {
            return Ok(None);
        }
        let Some(stamp_after) = CoverageStamp::capture(path) else {
            return Ok(None);
        };
        if stamp_after.db_header != stamp_before.db_header || (is_wal && !stamp_after.wal_is_empty()) {
            return Ok(None);
        }
        Ok(i64::try_from(total).ok())
    }

    /// Counts rows in a table across multiple read-only SQLite connections split by key range.
    /// Used for WAL databases with active frames when the table is large.
    /// Proves every worker connection sees the exact same WAL snapshot as `self.conn` by checking
    /// `self.probe_dv` after every worker has started its read transaction.
    fn count_parallel_sqlite(
        &self,
        quoted_table: &str,
        range_col: &str,
        path: &Path,
        expected_id: Option<(u64, u64)>,
        dv_before: i64,
    ) -> Result<Option<i64>> {
        let bounds: (Option<i64>, Option<i64>) = match self.conn.query_row(
            &format!("SELECT (SELECT min({range_col}) FROM {quoted_table}), (SELECT max({range_col}) FROM {quoted_table})"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ) {
            Ok(b) => b,
            Err(_) => return Ok(None),
        };
        let (Some(first), Some(last)) = bounds else {
            return Ok(Some(0));
        };
        let span = i128::from(last) - i128::from(first) + 1;
        if span < PARALLEL_WAL_SPAN {
            return Ok(None);
        }

        let threads = crate::threads::max().clamp(1, 8);
        if threads <= 1 {
            return Ok(None);
        }

        if expected_id.is_some() && file_identity(path) != expected_id {
            return Ok(None);
        }
        let probe = progress::current();
        let mut workers: Vec<Connection> = Vec::with_capacity(threads);
        for _ in 0..threads {
            let Ok(mut c) = open_db(path) else { return Ok(None) };
            if let Some(p) = probe.clone() {
                let _ = c.progress_handler(4096, Some(move || p.cancelled()));
            }
            if c.execute_batch("BEGIN DEFERRED;").is_err()
                || c.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |r| r.get::<_, i64>(0)).is_err()
            {
                return Ok(None);
            }
            workers.push(c);
        }
        // If `data_version` still matches `dv_before`, zero commits occurred between `self.conn`'s
        // snapshot and the last worker's read mark, so every worker sees the exact same snapshot.
        if (self.probe_dv)() != Some(dv_before) {
            return Ok(None);
        }

        let Ok(span_u128) = u128::try_from(span) else { return Ok(None) };
        let chunks = (threads * 4) as u128;
        let Ok(step) = i128::try_from(span_u128.div_ceil(chunks)) else { return Ok(None) };
        let mut ranges: Vec<(i64, i64)> = Vec::new();
        let mut cur = i128::from(first);
        while cur <= i128::from(last) {
            let end = (cur + step - 1).min(i128::from(last));
            if let (Ok(a), Ok(b)) = (i64::try_from(cur), i64::try_from(end)) {
                ranges.push((a, b));
            } else {
                return Ok(None);
            }
            cur = end + 1;
        }

        let expr = if self.cancellable { "coalesce(sum(1), 0)" } else { "count(*)" };
        let sql = format!("SELECT {expr} FROM {quoted_table} WHERE {range_col} >= ?1 AND {range_col} <= ?2");
        let next = AtomicUsize::new(0);
        let total = AtomicU64::new(0);
        let cancelled = AtomicBool::new(false);
        let failed = AtomicBool::new(false);
        let ranges_ref: &[(i64, i64)] = &ranges;
        let sql_ref: &str = &sql;

        let run = |c: Connection| {
            let _guard = progress::install(probe.clone());
            let Ok(mut st) = c.prepare(sql_ref) else {
                failed.store(true, Ordering::Relaxed);
                return;
            };
            let mut local = 0u64;
            loop {
                if cancelled.load(Ordering::Relaxed) || failed.load(Ordering::Relaxed) {
                    break;
                }
                if progress::check().is_err() {
                    cancelled.store(true, Ordering::Relaxed);
                    break;
                }
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some(&(lo, hi)) = ranges_ref.get(idx) else {
                    break;
                };
                match st.query_row([lo, hi], |r| r.get::<_, i64>(0)) {
                    Ok(n) if n >= 0 => local = local.saturating_add(n as u64),
                    Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) => {
                        cancelled.store(true, Ordering::Relaxed);
                        break;
                    }
                    _ => {
                        failed.store(true, Ordering::Relaxed);
                        break;
                    }
                }
            }
            total.fetch_add(local, Ordering::Relaxed);
        };

        std::thread::scope(|scope| {
            let mut iter = workers.into_iter();
            let first_conn = iter.next();
            let handles: Vec<_> = iter
                .filter_map(|c| {
                    let mut opt = Some(c);
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            if let Some(conn) = opt.take() {
                                run(conn);
                            }
                        })
                        .ok()
                })
                .collect();
            if let Some(c) = first_conn {
                run(c);
            }
            for h in handles {
                if h.join().is_err() {
                    failed.store(true, Ordering::Relaxed);
                }
            }
        });

        if cancelled.load(Ordering::Relaxed) || progress::check().is_err() {
            return Err(DataError::Cancelled);
        }
        if failed.load(Ordering::Relaxed) {
            return Ok(None);
        }
        Ok(i64::try_from(total.load(Ordering::Relaxed)).ok())
    }
}

/// Builds coalesced `(start_pgno, end_pgno, slice_start, slice_end)` read spans from sorted pages.
fn build_spans(pages: &[u32], page_size: usize) -> Vec<(u32, u32, usize, usize)> {
    let max_span_pages = u32::try_from((MAX_SPAN_BYTES / page_size.max(1)).max(1)).unwrap_or(u32::MAX);
    let mut spans: Vec<(u32, u32, usize, usize)> = Vec::new();
    let mut i = 0usize;
    while let Some(&start) = pages.get(i) {
        let mut end = start;
        let group_start = i;
        i += 1;
        while let Some(&next_pg) = pages.get(i) {
            if next_pg.saturating_sub(end) <= COALESCE_GAP && next_pg.saturating_sub(start).saturating_add(1) <= max_span_pages {
                end = next_pg;
                i += 1;
            } else {
                break;
            }
        }
        spans.push((start, end, group_start, i));
    }
    spans
}

/// Parses one interior B-tree level (sorted ascending) with coalesced multi-threaded reads.
fn read_interior_level(
    path: &Path,
    file: &File,
    level: &[u32],
    page_size: usize,
    page_count: u32,
    usable_size: usize,
    max_pages: usize,
) -> Result<Option<(Vec<u32>, u64)>> {
    if level.first().is_none_or(|&p| p < 2) || level.last().is_none_or(|&p| p > page_count) {
        return Ok(None);
    }
    for pair in level.windows(2) {
        if pair.first() == pair.get(1) {
            return Ok(None);
        }
    }
    let spans = build_spans(level, page_size);
    let span_buf_bytes = MAX_SPAN_BYTES.max(page_size);
    let max_threads = crate::threads::max();
    let scratch_threads = (crate::memory::thread_scratch() / span_buf_bytes.max(1)).max(1);
    let threads =
        if level.len() < PARALLEL_LEAVES || spans.len() < 8 { 1 } else { max_threads.min(scratch_threads).min(spans.len() / 4).max(1) };

    let parse_span = |reader: &File, buf: &mut Vec<u8>, start: u32, end: u32, group: &[u32], out: &mut Vec<u32>| -> Option<u64> {
        let count_pages = usize::try_from(end.saturating_sub(start).saturating_add(1)).ok()?;
        let need = count_pages.saturating_mul(page_size);
        if buf.len() < need {
            buf.resize(need, 0);
        }
        let slice = buf.get_mut(..need)?;
        let off = u64::from(start - 1).saturating_mul(page_size as u64);
        read_exact_at(reader, slice, off).ok()?;
        let mut leaf_rows = 0u64;
        for &pgno in group {
            let rel = usize::try_from(pgno.saturating_sub(start)).ok()?.saturating_mul(page_size);
            let page = slice.get(rel..rel.saturating_add(page_size))?;
            let hdr = page.get(..12)?;
            match hdr[0] {
                PAGE_TABLE_INTERIOR => {
                    let ncells = usize::from(u16::from_be_bytes([hdr[3], hdr[4]]));
                    let ptr_end = 12usize.saturating_add(ncells.saturating_mul(2));
                    if ptr_end > usable_size {
                        return None;
                    }
                    let right = u32::from_be_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
                    if right < 2 || right > page_count {
                        return None;
                    }
                    for i in 0..ncells {
                        let ptr_at = 12 + i * 2;
                        let ptr_bytes = page.get(ptr_at..ptr_at.saturating_add(2))?;
                        let cell_off = usize::from(u16::from_be_bytes([ptr_bytes[0], ptr_bytes[1]]));
                        let bytes = page.get(cell_off..cell_off.saturating_add(4))?;
                        let child = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                        if child < 2 || child > page_count {
                            return None;
                        }
                        out.push(child);
                    }
                    out.push(right);
                }
                PAGE_TABLE_LEAF => {
                    let ncells = u16::from_be_bytes([hdr[3], hdr[4]]);
                    leaf_rows = leaf_rows.saturating_add(u64::from(ncells));
                }
                _ => return None,
            }
        }
        Some(leaf_rows)
    };

    if threads == 1 {
        let mut buf = Vec::with_capacity(span_buf_bytes.min(level.len().saturating_mul(page_size)));
        let mut next_level = Vec::new();
        let mut direct_rows = 0u64;
        for (idx, &(start, end, gs, ge)) in spans.iter().enumerate() {
            if idx.is_multiple_of(32) {
                progress::check()?;
            }
            let Some(group) = level.get(gs..ge) else { return Ok(None) };
            let Some(rows) = parse_span(file, &mut buf, start, end, group, &mut next_level) else {
                return Ok(None);
            };
            if next_level.len() > max_pages {
                return Ok(None);
            }
            direct_rows = direct_rows.saturating_add(rows);
        }
        return Ok(Some((next_level, direct_rows)));
    }

    let next = AtomicUsize::new(0);
    let child_count = AtomicUsize::new(0);
    let direct_rows = AtomicU64::new(0);
    let cancelled = AtomicBool::new(false);
    let fallback = AtomicBool::new(false);
    let collected: Mutex<Vec<Vec<u32>>> = Mutex::new(Vec::with_capacity(threads));
    let probe = progress::current();
    let spans_ref: &[(u32, u32, usize, usize)] = &spans;

    let run_worker = |use_shared: bool| {
        let _guard = progress::install(probe.clone());
        let owned = if use_shared { None } else { File::open(path).ok() };
        let reader = match &owned {
            Some(f) => f,
            None if use_shared => file,
            None => {
                fallback.store(true, Ordering::Relaxed);
                return;
            }
        };
        let mut buf = Vec::with_capacity(span_buf_bytes);
        let mut local_children = Vec::new();
        let mut local_rows = 0u64;
        loop {
            if cancelled.load(Ordering::Relaxed) || fallback.load(Ordering::Relaxed) {
                break;
            }
            if progress::check().is_err() {
                cancelled.store(true, Ordering::Relaxed);
                break;
            }
            let start_idx = next.fetch_add(8, Ordering::Relaxed);
            if start_idx >= spans_ref.len() {
                break;
            }
            let end_idx = start_idx.saturating_add(8).min(spans_ref.len());
            let Some(batch) = spans_ref.get(start_idx..end_idx) else {
                fallback.store(true, Ordering::Relaxed);
                break;
            };
            let before = local_children.len();
            for &(start, end, gs, ge) in batch {
                let Some(group) = level.get(gs..ge) else {
                    fallback.store(true, Ordering::Relaxed);
                    return;
                };
                let Some(rows) = parse_span(reader, &mut buf, start, end, group, &mut local_children) else {
                    fallback.store(true, Ordering::Relaxed);
                    return;
                };
                local_rows = local_rows.saturating_add(rows);
            }
            let added = local_children.len().saturating_sub(before);
            if child_count.fetch_add(added, Ordering::Relaxed).saturating_add(added) > max_pages {
                fallback.store(true, Ordering::Relaxed);
                return;
            }
        }
        direct_rows.fetch_add(local_rows, Ordering::Relaxed);
        if let Ok(mut guard) = collected.lock() {
            guard.push(local_children);
        } else {
            fallback.store(true, Ordering::Relaxed);
        }
    };

    let share_fd = cfg!(unix);
    std::thread::scope(|scope| {
        let workers: Vec<_> =
            (1..threads).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, || run_worker(share_fd)).ok()).collect();
        run_worker(true);
        for w in workers {
            if w.join().is_err() {
                fallback.store(true, Ordering::Relaxed);
            }
        }
    });

    if cancelled.load(Ordering::Relaxed) || progress::check().is_err() {
        return Err(DataError::Cancelled);
    }
    if fallback.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let Ok(parts) = collected.into_inner() else { return Ok(None) };
    let total_children: usize = parts.iter().map(Vec::len).sum();
    if total_children > max_pages {
        return Ok(None);
    }
    let mut next_level = Vec::with_capacity(total_children);
    for p in parts {
        next_level.extend(p);
    }
    Ok(Some((next_level, direct_rows.load(Ordering::Relaxed))))
}

/// Groups sorted leaf pages into contiguous/near-contiguous disk spans and sums their `0x0d` cell
/// counts, using multiple threads above [`PARALLEL_LEAVES`].
fn count_leaf_pages(path: &Path, file: &File, leaves: &mut [u32], page_size: usize, page_count: u32) -> Result<Option<u64>> {
    if leaves.is_empty() {
        return Ok(Some(0));
    }
    leaves.sort_unstable();
    for pair in leaves.windows(2) {
        if pair.first() == pair.get(1) {
            return Ok(None);
        }
    }
    if leaves.first().is_none_or(|&p| p < 2) || leaves.last().is_none_or(|&p| p > page_count) {
        return Ok(None);
    }

    let spans = build_spans(leaves, page_size);
    let span_buf_bytes = MAX_SPAN_BYTES.max(page_size);
    let max_threads = crate::threads::max();
    let scratch_threads = (crate::memory::thread_scratch() / span_buf_bytes.max(1)).max(1);
    let threads =
        if leaves.len() < PARALLEL_LEAVES || spans.len() < 8 { 1 } else { max_threads.min(scratch_threads).min(spans.len() / 4).max(1) };

    let read_span = |reader: &File, buf: &mut Vec<u8>, start: u32, end: u32, group: &[u32]| -> Option<u64> {
        let count_pages = usize::try_from(end.saturating_sub(start).saturating_add(1)).ok()?;
        let need = count_pages.saturating_mul(page_size);
        if buf.len() < need {
            buf.resize(need, 0);
        }
        let slice = buf.get_mut(..need)?;
        let off = u64::from(start - 1).saturating_mul(page_size as u64);
        read_exact_at(reader, slice, off).ok()?;
        let mut sum = 0u64;
        for &pgno in group {
            let rel = usize::try_from(pgno.saturating_sub(start)).ok()?.saturating_mul(page_size);
            let hdr = slice.get(rel..rel.saturating_add(5))?;
            if hdr.first() != Some(&PAGE_TABLE_LEAF) {
                return None;
            }
            let hi = *hdr.get(3)?;
            let lo = *hdr.get(4)?;
            sum = sum.saturating_add(u64::from(u16::from_be_bytes([hi, lo])));
        }
        Some(sum)
    };

    if threads == 1 {
        let mut buf = Vec::with_capacity(span_buf_bytes.min(leaves.len().saturating_mul(page_size)));
        let mut total = 0u64;
        for (idx, &(start, end, gs, ge)) in spans.iter().enumerate() {
            if idx.is_multiple_of(32) {
                progress::check()?;
            }
            let Some(group) = leaves.get(gs..ge) else { return Ok(None) };
            let Some(n) = read_span(file, &mut buf, start, end, group) else { return Ok(None) };
            total = total.saturating_add(n);
        }
        return Ok(Some(total));
    }

    let next = AtomicUsize::new(0);
    let total = AtomicU64::new(0);
    let cancelled = AtomicBool::new(false);
    let fallback = AtomicBool::new(false);
    let probe = progress::current();
    let leaves_ref: &[u32] = leaves;
    let spans_ref: &[(u32, u32, usize, usize)] = &spans;

    let run_worker = |use_shared: bool| {
        let _guard = progress::install(probe.clone());
        let owned = if use_shared { None } else { File::open(path).ok() };
        let reader = match &owned {
            Some(f) => f,
            None if use_shared => file,
            None => {
                fallback.store(true, Ordering::Relaxed);
                return;
            }
        };
        let mut buf = Vec::with_capacity(span_buf_bytes);
        let mut local = 0u64;
        loop {
            if cancelled.load(Ordering::Relaxed) || fallback.load(Ordering::Relaxed) {
                break;
            }
            if progress::check().is_err() {
                cancelled.store(true, Ordering::Relaxed);
                break;
            }
            let start_idx = next.fetch_add(16, Ordering::Relaxed);
            if start_idx >= spans_ref.len() {
                break;
            }
            let end_idx = start_idx.saturating_add(16).min(spans_ref.len());
            let Some(batch) = spans_ref.get(start_idx..end_idx) else {
                fallback.store(true, Ordering::Relaxed);
                break;
            };
            for &(start, end, gs, ge) in batch {
                let Some(group) = leaves_ref.get(gs..ge) else {
                    fallback.store(true, Ordering::Relaxed);
                    return;
                };
                let Some(n) = read_span(reader, &mut buf, start, end, group) else {
                    fallback.store(true, Ordering::Relaxed);
                    return;
                };
                local = local.saturating_add(n);
            }
        }
        total.fetch_add(local, Ordering::Relaxed);
    };

    // On Unix `read_at` (`pread`) is lock-free and thread-safe on one shared `File`.
    // On non-Unix platforms each worker opens its own read-only `File` handle.
    let share_fd = cfg!(unix);
    std::thread::scope(|scope| {
        let workers: Vec<_> =
            (1..threads).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, || run_worker(share_fd)).ok()).collect();
        run_worker(true);
        for w in workers {
            if w.join().is_err() {
                fallback.store(true, Ordering::Relaxed);
            }
        }
    });

    if cancelled.load(Ordering::Relaxed) || progress::check().is_err() {
        return Err(DataError::Cancelled);
    }
    if fallback.load(Ordering::Relaxed) {
        return Ok(None);
    }
    Ok(Some(total.load(Ordering::Relaxed)))
}

#[cfg(unix)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        match file.read_at(buf, offset) {
            Ok(0) => return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "short read")),
            Ok(n) => {
                buf = &mut buf[n..];
                offset = offset.saturating_add(n as u64);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> std::io::Result<()> {
    use std::io::Seek;
    let mut reader = file;
    reader.seek(std::io::SeekFrom::Start(offset))?;
    reader.read_exact(buf)
}
