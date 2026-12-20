//! Add Data From URL of a zip with `"layer"`: only the members it picks are fetched, by range
//! (#5084), as `rustgis_data::zip_range` plans, and handed on as a zip of those members, which is
//! read as the whole archive would be. Where the server doesn't answer ranges, or the archive can't
//! be read by range, the whole archive is downloaded, as before.

use crate::render::rustgis_tiles::cache::{self, Done, FetchedDone, RANGE, TAIL, Validators};
use rustgis_data::zip_range::{self, AfterTail, Assembly, Directory, Part};

/// Fetches `url` (with a byte range's mark) within `max` octets, then calls its `FetchedDone`
/// with the answer and its validators.
pub(crate) type Get = std::sync::Arc<dyn Fn(&str, usize, FetchedDone) + Send + Sync>;
/// Downloads the whole archive, as before, then calls its `Done`.
pub(crate) type Whole = Box<dyn FnOnce(Done) + Send>;

/// The `"layer"` to fetch alone from the archive at `url`: one given, for an address of a `.zip`
/// not asked for by range itself, unless `"whole": true` asks for all of it.
pub(crate) fn wanted<'a>(url: &str, layer: Option<&'a str>, whole: bool) -> Option<&'a str> {
    let layer = layer.map(str::trim).filter(|l| !l.is_empty() && !whole)?;
    if cache::split_range(url).1.is_some() || cache::split_tail(url).1.is_some() {
        return None;
    }
    let plain = rustgis_data::s3_address::inner(crate::render::rustgis_tiles::logins::inner(url));
    let path = plain.split(['?', '#']).next().unwrap_or(plain).to_ascii_lowercase();
    path.ends_with(".zip").then_some(layer)
}

/// The octets `max` allows of `n`, or `None` past it.
fn within(n: u64, max: usize) -> Option<usize> {
    usize::try_from(n).ok().filter(|&n| n <= max)
}

/// How many of the archive's last octets are asked for within `max`.
fn tail_len(max: usize) -> usize {
    usize::try_from(zip_range::TAIL).unwrap_or(usize::MAX).min(max)
}

/// Whether an answer is of the file the first one was: the ETag both give, else the Last-Modified
/// both give, is the same. Where neither does, nothing tells it changed.
fn same_file(first: &Validators, now: &Validators) -> bool {
    if let (Some(a), Some(b)) = (&first.etag, &now.etag) {
        return a == b;
    }
    match (&first.last_modified, &now.last_modified) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// What a read by range carries from step to step.
struct Read {
    url: String,
    get: Get,
    whole: Whole,
    done: Done,
    /// The first answer's validators, which every later one must match.
    first: Validators,
}

impl Read {
    /// The whole archive, as before: where only it tells, a range isn't answered, or the file
    /// changed between answers. It says why if it fails.
    fn whole(self) {
        (self.whole)(self.done)
    }

    /// Asks for the octets `first..=last`, then `then` with them, or the whole archive when they
    /// don't come or come from another file.
    fn range(self, first: u64, last: u64, len: usize, then: impl FnOnce(Read, Vec<u8>) + Send + 'static) {
        let get = self.get.clone();
        let at = format!("{}{RANGE}{first}-{last}", self.url);
        get(
            &at,
            len,
            Box::new(move |r| match r {
                Ok(f) if same_file(&self.first, &f.validators) => then(self, f.bytes),
                _ => self.whole(),
            }),
        );
    }
}

/// Gives `done` a zip of the members of the archive at `url` that `want` picks, fetched with `get`
/// by range within `max` octets in all, or the whole archive (`whole`) where only it tells, a range
/// isn't answered or the file changed between answers. Each step follows the one before, off the
/// frame where `get` is; at most [`zip_range::MAX_PARTS`] members are asked for.
pub(crate) fn fetch(url: String, want: String, max: usize, get: Get, whole: Whole, done: Done) {
    let tail_at = format!("{url}{TAIL}{}", zip_range::TAIL);
    let next = get.clone();
    get(
        &tail_at,
        tail_len(max),
        Box::new(move |r| {
            // No answer by range (or none at all): the whole archive, which says why if it fails.
            let Ok(cache::Fetched { bytes: tail, validators, .. }) = r else { return whole(done) };
            let read = Read { url, get: next, whole, done, first: validators };
            let left = max.saturating_sub(tail.len());
            match zip_range::after_tail(&tail) {
                AfterTail::Whole => (read.done)(Ok(tail)),
                AfterTail::Unsupported(_) => read.whole(),
                AfterTail::Directory(directory) => members(read, &want, directory, left),
                AfterTail::Fetch { first, last, entries } => {
                    drop(tail);
                    let Some(len) = within(last - first + 1, left) else { return read.whole() };
                    read.range(first, last, len, move |read, bytes| match Directory::parse(bytes, first, entries) {
                        Ok(directory) => members(read, &want, directory, left - len),
                        Err(_) => read.whole(),
                    });
                }
            }
        }),
    );
}

/// The members `want` picks of `directory`, fetched one after another.
fn members(read: Read, want: &str, directory: Directory, left: usize) {
    let Some(parts) = directory.pick(want) else { return read.whole() };
    // Past what is left, the whole archive is past it too: it says so as before.
    let need = parts.iter().map(Part::len).fold(0u64, u64::saturating_add);
    if within(need, left).is_none() {
        return read.whole();
    }
    let built = Assembly::new(&directory, &parts);
    record(read, directory, parts.into_iter(), built);
}

/// The next member's record, then the zip once all are in.
fn record(read: Read, directory: Directory, mut parts: std::vec::IntoIter<Part>, mut built: Assembly) {
    let Some(part) = parts.next() else {
        return (read.done)(built.finish().map_err(str::to_string));
    };
    let len = usize::try_from(part.len()).unwrap_or(usize::MAX);
    read.range(part.first, part.last, len, move |read, bytes| match built.add(&directory, &part, bytes) {
        Ok(()) => record(read, directory, parts, built),
        // A record that isn't the one the directory says: the whole archive.
        Err(_) => read.whole(),
    });
}

/// [`fetch`]'s steps waited for, one after another in a loop, each with `get`: the zip of the
/// members `want` picks, or `None` for the whole archive.
#[cfg(not(target_arch = "wasm32"))]
fn ranged(url: &str, want: &str, max: usize, get: impl Fn(&str, usize) -> Result<cache::Fetched, String>) -> Option<Vec<u8>> {
    let cache::Fetched { bytes: tail, validators: first, .. } = get(&format!("{url}{TAIL}{}", zip_range::TAIL), tail_len(max)).ok()?;
    let mut left = max.saturating_sub(tail.len());
    let same = |f: cache::Fetched| same_file(&first, &f.validators).then_some(f.bytes);
    let directory = match zip_range::after_tail(&tail) {
        AfterTail::Whole => return Some(tail),
        AfterTail::Unsupported(_) => return None,
        AfterTail::Directory(directory) => directory,
        AfterTail::Fetch { first: at, last, entries } => {
            let len = within(last - at + 1, left)?;
            let bytes = get(&format!("{url}{RANGE}{at}-{last}"), len).ok().and_then(same)?;
            left -= len;
            Directory::parse(bytes, at, entries).ok()?
        }
    };
    drop(tail);
    let parts = directory.pick(want)?;
    within(parts.iter().map(Part::len).fold(0u64, u64::saturating_add), left)?;
    let mut built = Assembly::new(&directory, &parts);
    for part in &parts {
        let len = usize::try_from(part.len()).ok()?;
        let bytes = get(&format!("{url}{RANGE}{}-{}", part.first, part.last), len).ok().and_then(same)?;
        built.add(&directory, part, bytes).ok()?;
    }
    built.finish().ok()
}

/// [`fetch`] waited for, each step a blocking download: the command's (`layer.addUrl` run by a
/// script, the command line, Python, MCP or the Assistant). `public`: reaching public addresses
/// only.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_blocking(url: &str, want: &str, public: bool) -> Result<Vec<u8>, String> {
    use crate::render::rustgis_tiles::address::Reach;
    let ceiling = if public { Reach::Public } else { Reach::Local };
    let get = |u: &str, max: usize| cache::download_blocking_with_origin_within(u, max, cache::BLOCKING_TIMEOUT, &[], ceiling);
    if let Some(zip) = ranged(url, want, cache::MAX_DOWNLOAD, get) {
        return Ok(zip);
    }
    if public {
        cache::download_public_within(url, cache::MAX_DOWNLOAD, cache::BLOCKING_TIMEOUT).map_err(cache::large_file_hint)
    } else {
        cache::download_blocking(url)
    }
}
