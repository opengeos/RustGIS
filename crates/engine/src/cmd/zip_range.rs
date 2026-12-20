//! Add Data From URL of a zip with `"layer"`: only the members it picks are fetched, by range
//! (#5084), as `rustgis_data::zip_range` plans, and handed on as a zip of those members, which is
//! read as the whole archive would be. Where the server doesn't answer ranges, or the archive can't
//! be read by range, the whole archive is downloaded, as before.

use crate::render::rustgis_tiles::cache::{self, Done, RANGE, TAIL};
use rustgis_data::zip_range::{self, AfterTail, Assembly, Directory, Part};

/// Fetches `url` (with a byte range's mark) within `max` octets, then calls its `Done`.
pub(crate) type Get = std::sync::Arc<dyn Fn(&str, usize, Done) + Send + Sync>;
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

/// Gives `done` a zip of the members of the archive at `url` that `want` picks, fetched with `get`
/// by range within `max` octets in all, or the whole archive (`whole`) where only it tells or a
/// range isn't answered. Each step follows the one before (off the frame where `get` is).
pub(crate) fn fetch(url: String, want: String, max: usize, get: Get, whole: Whole, done: Done) {
    let asked = usize::try_from(zip_range::TAIL).unwrap_or(usize::MAX).min(max);
    let next = get.clone();
    get(
        &format!("{url}{TAIL}{}", zip_range::TAIL),
        asked,
        Box::new(move |r| {
            // No answer by range (or none at all): the whole archive, which says why if it fails.
            let Ok(tail) = r else { return whole(done) };
            let left = max.saturating_sub(tail.len());
            match zip_range::after_tail(&tail) {
                AfterTail::Whole => done(Ok(tail)),
                AfterTail::Unsupported(_) => whole(done),
                AfterTail::Directory(directory) => members(url, &want, directory, left, next, whole, done),
                AfterTail::Fetch { first, last, entries } => {
                    drop(tail);
                    let Some(len) = within(last - first + 1, left) else { return whole(done) };
                    let get = next.clone();
                    next(
                        &format!("{url}{RANGE}{first}-{last}"),
                        len,
                        Box::new(move |r| match r.ok().and_then(|bytes| Directory::parse(bytes, first, entries).ok()) {
                            Some(directory) => members(url, &want, directory, left - len, get, whole, done),
                            None => whole(done),
                        }),
                    );
                }
            }
        }),
    );
}

/// The members `want` picks of `directory`, fetched one after another.
fn members(url: String, want: &str, directory: Directory, left: usize, get: Get, whole: Whole, done: Done) {
    let Some(parts) = directory.pick(want) else { return whole(done) };
    // Past what is left, the whole archive is past it too: it says so as before.
    let need = parts.iter().map(Part::len).fold(0u64, u64::saturating_add);
    if within(need, left).is_none() {
        return whole(done);
    }
    record(url, directory, parts.into_iter(), Assembly::default(), get, whole, done);
}

/// The next member's record, then the zip once all are in.
fn record(url: String, directory: Directory, mut parts: std::vec::IntoIter<Part>, mut built: Assembly, get: Get, whole: Whole, done: Done) {
    let Some(part) = parts.next() else {
        return done(built.finish().map_err(str::to_string));
    };
    let len = usize::try_from(part.len()).unwrap_or(usize::MAX);
    let next = get.clone();
    get(
        &format!("{url}{RANGE}{}-{}", part.first, part.last),
        len,
        Box::new(move |r| match r.map(|bytes| built.add(&directory, &part, bytes)) {
            Ok(Ok(())) => record(url, directory, parts, built, next, whole, done),
            // A record that isn't the one the directory says, or no answer: the whole archive.
            _ => whole(done),
        }),
    );
}

/// [`fetch`] waited for, each step a blocking download: the command's (`layer.addUrl` run by a
/// script, the command line, Python, MCP or the Assistant). `public`: reaching public addresses
/// only.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fetch_blocking(url: &str, want: &str, public: bool) -> Result<Vec<u8>, String> {
    let get: Get = std::sync::Arc::new(move |u: &str, max: usize, done: Done| {
        done(if public {
            cache::download_public_within(u, max, cache::BLOCKING_TIMEOUT).map_err(cache::large_file_hint)
        } else {
            cache::download_blocking_limited(u, max)
        })
    });
    let at = url.to_string();
    let whole: Whole = Box::new(move |done: Done| {
        done(if public {
            cache::download_public_within(&at, cache::MAX_DOWNLOAD, cache::BLOCKING_TIMEOUT).map_err(cache::large_file_hint)
        } else {
            cache::download_blocking(&at)
        })
    });
    let (tx, rx) = std::sync::mpsc::channel();
    fetch(url.to_string(), want.to_string(), cache::MAX_DOWNLOAD, get, whole, Box::new(move |r| drop(tx.send(r))));
    // Every step above is waited for, so its answer is in.
    rx.recv().map_err(|_| "the download ended without an answer".to_string())?
}
