//! ArcGIS packages (#4159): a project package (`.ppkx`), map package (`.mpkx`) or layer package
//! (`.lpkx`), and ArcMap's `.mpk` and `.lpk`, are 7z archives holding `esriinfo/item.pkinfo` (the
//! package's name, type and version) and a version folder (`p20/`, `v10x/`) with the project, map
//! or layer and its data: file geodatabases, shapefiles, rasters, point clouds.
//!
//! A file geodatabase is a folder of many files, so [`unpack`] writes the package out to a folder
//! beside it named after it (`Chile.ppkx` → `Chile/`), and the readers open what is inside. A
//! second unpack of the same package finds the folder it made ([`MARKER`]) and reuses it.
//!
//! The archive is hostile input. Before anything is written, every entry's name is checked to
//! stay inside the folder (no `..`, no absolute or drive paths, no links or other special files,
//! no two entries on one path), and the entry count and the unpacked size the archive declares
//! are checked against [`Limits`]; the decoder never hands out more than an entry declares. The
//! decoders' memory (the header and each dictionary) is limited with [`memory::planned`]. Entries
//! are streamed to their files; the archive isn't held in memory.
//!
//! The unpack is written to a hidden folder beside the package first and renamed into place only
//! once complete, with its marker. A failed or cancelled unpack (Cancel is looked at between
//! pieces of 64 KiB, with the bytes counted for the progress) removes that folder, so nothing is
//! left that a later unpack would take for a finished one. One ended by a crash or a power loss
//! can leave that folder; the next unpack of the package removes it.
//!
//! Native only: the browser has no folder to unpack to (it can follow later, reading the archive's
//! entries in memory). The 7z reading is `sevenz-rust2` (Apache-2.0), decoding only.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sevenz_rust2::{ArchiveEntry, ArchiveReader, EntryDecision, Password};

use crate::{DataError, Result, memory, progress};

/// The file an unpacked folder holds to say which package it was unpacked from (see
/// [`Fingerprint`]). No entry of a package may have this name.
pub const MARKER: &str = ".rustgis-package.json";

/// The file a hidden unpacking folder holds while it is written, naming the computer and the
/// process writing it, so that one left by a killed process can be told from one still in use.
/// No entry of a package may have this name either.
const STAMP: &str = ".rustgis-unpacking.json";

/// How long a hidden unpacking folder must have gone unchanged before one left by a killed process
/// is removed: a backstop beside the stamp.
const LEFT_FOR: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// The largest marker read; one that would be larger is written without the description.
const MAX_MARKER: u64 = 64 << 10;

/// The marker's version. A marker of a later version is read for the fields this one knows; the
/// folder is reused when they match and otherwise left as it is.
const MARKER_VERSION: u64 = 2;

/// The entry holding the package's description.
const PKINFO: &str = "esriinfo/item.pkinfo";

/// The largest `item.pkinfo` read (it is a few hundred bytes).
const MAX_PKINFO: u64 = 1 << 20;

/// The most parts an entry's path may have, and the most bytes: deeper or longer than any
/// package's own, and more than some systems can hold.
const MAX_DEPTH: usize = 64;
const MAX_PATH_BYTES: usize = 4096;

/// The most bytes of the package's name a hidden unpacking folder's name keeps, so that it stays
/// within what a file name may be (255 bytes) whatever the package is called.
const MAX_STAGING_STEM: usize = 64;

/// The most characters of an unknown package type an error shows.
const MAX_SHOWN_KIND: usize = 80;

/// The package types [`unpack`] opens, as `item.pkinfo` names them.
pub const KINDS: [&str; 3] = ["Project Package", "Map Package", "Layer Package"];

/// What may be unpacked from one package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most entries (files and folders).
    pub entries: usize,
    /// The most bytes all files take together, unpacked.
    pub bytes: u64,
    /// The most memory, in bytes, the check before writing may take for the entries' paths and
    /// every folder they lie in: each path's bytes and [`KEY_COST`] for keeping it. This bounds
    /// that check's memory and time.
    pub names: usize,
}

/// What keeping one path costs the check before writing beyond its bytes, in memory: its place in
/// a hash set (with the room the set grows into) and its allocation. Measured at about 100 bytes a
/// path in the memory a process holds (4 million short paths in a `HashSet<String>`, 64-bit Linux).
pub const KEY_COST: usize = 112;

impl Default for Limits {
    /// 200,000 entries (a package of a hundred geodatabases has a few thousand) and 64 GiB: room
    /// for a national dataset, refusing an archive that would fill the disk on a bogus header.
    /// For the paths, what the computer has room for now ([`memory::planned`]) within 16 MiB and
    /// 256 MiB: a package of a few thousand entries takes well under 1 MiB.
    fn default() -> Self {
        Limits { entries: 200_000, bytes: 64 << 30, names: memory::planned(16 << 20, 256 << 20, 1) }
    }
}

/// What `item.pkinfo` says of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageInfo {
    /// The package's name, for the group its layers go in.
    pub name: String,
    /// Its type: one of [`KINDS`].
    pub kind: String,
    /// The ArcGIS version that made it, as written (`2.6`, `3.1`, `10.8`).
    pub version: String,
}

/// A package unpacked, or found unpacked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpacked {
    /// The folder holding its contents, beside the package.
    pub folder: PathBuf,
    pub info: PackageInfo,
    /// Whether the folder was there already, from an earlier unpack of the same package.
    pub reused: bool,
    /// Its files and folders.
    pub entries: usize,
    /// Its files' bytes.
    pub bytes: u64,
}

/// The folder `package` unpacks to: beside it, named after it without its extension.
pub fn folder_for(package: &Path) -> Result<PathBuf> {
    // Without an extension, the folder would have the package's own name.
    if package.extension().is_none() {
        return Err(DataError::Format(format!(
            "{}: a package's name ends in its extension (.ppkx, .mpkx, .lpkx, .mpk or .lpk), which names \
             the folder it unpacks to; rename the file with its extension",
            package.display()
        )));
    }
    // `..ppkx` has the stem `.`: the folder the package is in.
    let stem = package
        .file_stem()
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .ok_or_else(|| DataError::Format(format!("{}: a package needs a file name to name the folder it unpacks to", package.display())))?;
    Ok(package.with_file_name(stem))
}

/// Unpacks the package at `package` to [`folder_for`] it within the default [`Limits`], or reuses
/// the folder an earlier unpack of the same package made.
pub fn unpack(package: &Path) -> Result<Unpacked> {
    unpack_within(package, Limits::default())
}

/// [`unpack`] within `limits`.
///
/// Cancel is looked at for each entry while the entries are checked, and between pieces of 64 KiB
/// while the description is read and the entries are written; the written bytes are counted for
/// the progress. Two steps run without a look:
/// reading the archive's header (which may itself be compressed; its decoder's memory is limited
/// like the others') and removing a folder a killed unpack left behind.
///
/// An unpack ended by a crash or a power loss, rather than an error or Cancel, can leave its hidden
/// folder (`.Name.unpacking-<process>-<n>`) beside the package. The next unpack of that package on
/// the same computer removes it once the process that made it is gone and the folder has gone an
/// hour unchanged. One it can't prove left behind is kept for the user to remove: from another
/// computer (on a shared folder), without a readable stamp, or with no way to see the process.
///
/// A second unpack of a package whose folder is there already takes what it needs from the folder's
/// marker and doesn't decode the archive.
pub fn unpack_within(package: &Path, limits: Limits) -> Result<Unpacked> {
    let shown = package.file_name().map_or_else(|| package.display().to_string(), |n| n.to_string_lossy().into_owned());
    let in_words = |e: sevenz_rust2::Error| damaged(&shown, e);
    let target = folder_for(package)?;
    crate::open_guard::check(package)?;
    let mut file = File::open(package).map_err(|e| failed(&shown, "opening the package", e))?;
    let fingerprint = Fingerprint::of(&mut file).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => not_a_package(&shown),
        _ => failed(&shown, "reading the package", e),
    })?;
    // A folder this package was unpacked to, whose marker holds the description: nothing to decode.
    if fs::symlink_metadata(&target).is_ok()
        && let Some(Marker { fingerprint: found, entries, bytes, info: Some(info) }) = Marker::read(&target)
        && found == fingerprint
    {
        Staging::remove_left_behind(&target, LEFT_FOR);
        return Ok(Unpacked { folder: target, info, reused: true, entries, bytes });
    }
    // The header and each decoder's dictionary within what the computer has room for.
    // Decoding stays on this thread: with a memory limit set, sevenz-rust2 0.28 always builds the
    // single-threaded LZMA2 reader, never its multi-threaded one (which starts threads with
    // `std::thread::spawn`, past `threads` and the user's setting); `set_thread_count(1)` keeps it
    // so if that choice changes. The crate exposes nothing to assert on, so no test pins it: check
    // `ArchiveReader`'s decoder choice again when updating the crate.
    let memory_kb = memory::planned(256 << 20, usize::try_from(4_u64 << 30).unwrap_or(usize::MAX), 1) / 1024;
    let mut description = file.try_clone().map_err(|e| failed(&shown, "reading the package", e))?;
    let mut reader = ArchiveReader::new_with_memory_limit(file, Password::empty(), memory_kb).map_err(in_words)?;
    reader.set_thread_count(1);
    let plan = plan(&shown, reader.archive().files.as_slice(), limits)?;
    let pkinfo = read_description(&shown, &reader, &plan, memory_kb, &mut description)?;
    let info = read_pkinfo(&shown, &pkinfo)?;

    if fs::symlink_metadata(&target).is_ok() {
        return match Marker::read(&target) {
            Some(marker) if marker.fingerprint == fingerprint => {
                Staging::remove_left_behind(&target, LEFT_FOR);
                Ok(Unpacked { folder: target, info, reused: true, entries: marker.entries, bytes: marker.bytes })
            }
            Some(_) => Err(DataError::Format(format!(
                "{shown}: the folder {} beside it was unpacked from a different package of that name; \
                 move or rename the folder to unpack this one",
                target.display()
            ))),
            None => Err(DataError::Format(format!(
                "{shown}: a folder or file named {} is already beside it, so the package can't be unpacked \
                 there; move or rename it",
                target.display()
            ))),
        };
    }

    Staging::remove_left_behind(&target, LEFT_FOR);
    let staging = Staging::create(&shown, &target)?;
    progress::begin(usize::try_from(plan.bytes).unwrap_or(usize::MAX));
    let mut stopped: Option<DataError> = None;
    let mut written = 0usize;
    let result = reader.for_each_entries_with_decision(|entry, data| {
        written += 1;
        // Every name was checked by the plan; a folder entry naming the folder itself (`.`) has
        // nothing to write.
        let relative = match relative_path(entry.name()) {
            Ok(Some(relative)) => relative,
            Ok(None) if entry.is_directory() => return Ok(EntryDecision::Continue),
            _ => {
                stopped = Some(inconsistent(&shown));
                return Ok(EntryDecision::Stop);
            }
        };
        match write_entry(&shown, &staging.path, &relative, entry, data) {
            Ok(()) => Ok(EntryDecision::Continue),
            Err(e) => {
                stopped = Some(e);
                Ok(EntryDecision::Stop)
            }
        }
    });
    if let Some(e) = stopped {
        return Err(e);
    }
    result.map_err(in_words)?;
    if written != plan.entries {
        return Err(inconsistent(&shown));
    }
    progress::check()?;
    let marker = Marker { fingerprint, entries: plan.entries, bytes: plan.bytes, info: Some(info.clone()) };
    marker.write(&staging.path).map_err(|e| failed(&shown, "writing the unpacked folder", e))?;
    staging.finish(&shown, &target)?;
    Ok(Unpacked { folder: target, info, reused: false, entries: marker.entries, bytes: marker.bytes })
}

/// Reads `item.pkinfo` from the block that holds it, through `source` (a second handle on the
/// package). In a solid block the entries before it are decoded too, to reach it: those are read
/// through in pieces of 64 KiB with Cancel looked at between them, as the description is.
fn read_description(shown: &str, reader: &ArchiveReader<File>, plan: &Plan, memory_kb: usize, source: &mut File) -> Result<Vec<u8>> {
    let archive = reader.archive();
    let entry = archive.files.get(plan.pkinfo).ok_or_else(|| inconsistent(shown))?;
    if !entry.has_stream {
        return Ok(Vec::new());
    }
    let block = archive.stream_map.file_block_index.get(plan.pkinfo).copied().flatten().ok_or_else(|| inconsistent(shown))?;
    let password = Password::empty();
    let decoder = sevenz_rust2::BlockDecoder::new_with_memory_limit(1, memory_kb, block, archive, &password, source);
    let mut found: Option<Vec<u8>> = None;
    let mut stopped: Option<DataError> = None;
    let mut buf = vec![0u8; 64 << 10];
    let result = decoder.for_each_entries(&mut |e, data| {
        let wanted = std::ptr::eq(e, entry);
        let mut kept = Vec::new();
        loop {
            if let Err(e) = progress::check() {
                stopped = Some(e);
                return Ok(false);
            }
            let n = match data.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    stopped = Some(read_failed(shown, e));
                    return Ok(false);
                }
            };
            // The plan refused a description of more than `MAX_PKINFO`, and the decoder hands out
            // no more than an entry declares; the bound holds even if either didn't.
            if wanted && kept.len() < MAX_PKINFO as usize {
                kept.extend_from_slice(buf.get(..n).unwrap_or_default());
            }
        }
        if wanted {
            found = Some(kept);
            return Ok(false);
        }
        Ok(true)
    });
    if let Some(e) = stopped {
        return Err(e);
    }
    result.map_err(|e| damaged(shown, e))?;
    found.ok_or_else(|| inconsistent(shown))
}

fn inconsistent(shown: &str) -> DataError {
    DataError::Format(format!("{shown}: the archive lists its entries inconsistently"))
}

/// A package's entries, checked before anything is written.
struct Plan {
    /// How many there are.
    entries: usize,
    /// Where `item.pkinfo` is in the archive's list of entries.
    pkinfo: usize,
    /// The files' bytes together.
    bytes: u64,
}

/// Checks every entry of the archive: its count, the bytes they declare, and that each one is an
/// ordinary file or folder whose name stays inside the folder, on a path of its own.
fn plan(shown: &str, entries: &[ArchiveEntry], limits: Limits) -> Result<Plan> {
    if entries.len() > limits.entries {
        return Err(DataError::Format(format!(
            "{shown}: the package holds {} entries; at most {} can be unpacked",
            entries.len(),
            limits.entries
        )));
    }
    let bytes = entries.iter().try_fold(0u64, |sum, e| sum.checked_add(e.size())).unwrap_or(u64::MAX);
    if bytes > limits.bytes {
        return Err(DataError::Format(format!(
            "{shown}: the package unpacks to {} bytes; at most {} can be unpacked",
            bytes, limits.bytes
        )));
    }
    // Each file's path, and every path a folder takes (one named by an entry, or above an entry),
    // folded and joined with `/` (which no part holds). Each is kept once and its bytes counted,
    // and a folder's ancestors are added deepest first until one is already there (all above it
    // are then too): the work and memory grow with the bytes kept, which `limits.names` bounds.
    let mut files: HashSet<String> = HashSet::new();
    let mut folders: HashSet<String> = HashSet::new();
    let mut kept = 0usize;
    let mut pkinfo = None;
    for (index, entry) in entries.iter().enumerate() {
        progress::check()?;
        let name = entry.name();
        let refused =
            |why: &str| DataError::Format(format!("{shown}: the entry \"{}\" {why}, so nothing was unpacked", name.escape_debug()));
        if entry.is_anti_item() {
            return Err(refused("is a deletion marker, which a package doesn't hold"));
        }
        if is_link_or_special(entry) {
            return Err(refused("is a link or a special file"));
        }
        let Some(relative) = relative_path(name).map_err(refused)? else {
            if entry.is_directory() {
                continue;
            }
            return Err(refused("has no name"));
        };
        if relative.iter().count() > MAX_DEPTH || name.len() > MAX_PATH_BYTES {
            return Err(refused(&format!("is deeper than {MAX_DEPTH} folders or longer than {MAX_PATH_BYTES} bytes")));
        }
        let key = folded(&relative);
        // At the top, a file or a folder of either name would stand where RustGIS writes its own.
        let top = key.split('/').next().unwrap_or_default();
        if [MARKER, STAMP].iter().any(|own| top == own.to_lowercase()) {
            return Err(refused("has the name RustGIS keeps for itself"));
        }
        let mut keep = |bytes: usize| {
            kept = kept.saturating_add(bytes);
            if kept > limits.names {
                return Err(DataError::Format(format!(
                    "{shown}: checking the package's entries needs more memory than there is room for now (over {} MiB \
                     for their names and folders); free some memory and open it again, or unpack it with 7-Zip and \
                     open the data inside",
                    limits.names >> 20
                )));
            }
            Ok(())
        };
        // The folders it lies in, deepest first.
        for (at, _) in key.rmatch_indices('/') {
            let above = key.get(..at).unwrap_or_default();
            if folders.contains(above) {
                break;
            }
            if files.contains(above) {
                return Err(refused("lies inside a file another entry names, as though it were a folder"));
            }
            keep(above.len() + KEY_COST)?;
            folders.insert(above.to_string());
        }
        if files.contains(&key) {
            return Err(refused(if entry.is_directory() {
                "names as a folder a file another entry names"
            } else {
                "names the same file as another entry"
            }));
        }
        if entry.is_directory() {
            if folders.insert(key.clone()) {
                keep(key.len() + KEY_COST)?;
            }
            continue;
        }
        if folders.contains(&key) {
            return Err(refused("names as a file a folder another entry names or lies in"));
        }
        if key == PKINFO {
            if entry.size() > MAX_PKINFO {
                return Err(refused("is too large for a package description"));
            }
            pkinfo = Some(index);
        }
        keep(key.len() + KEY_COST)?;
        files.insert(key);
    }
    let pkinfo = pkinfo.ok_or_else(|| {
        DataError::Format(format!(
            "{shown}: not an ArcGIS package: the archive has no {PKINFO}, which a project, map or layer package holds"
        ))
    })?;
    Ok(Plan { entries: entries.len(), pkinfo, bytes })
}

/// Whether an entry is a link (a Unix symbolic link, a Windows reparse point) or a device, pipe or
/// socket, by the attributes 7-Zip stores: the Windows ones, and in the high 16 bits (flagged by
/// 0x8000) the Unix mode.
fn is_link_or_special(entry: &ArchiveEntry) -> bool {
    if !entry.has_windows_attributes {
        return false;
    }
    let attributes = entry.windows_attributes();
    const REPARSE_POINT: u32 = 0x400;
    const DEVICE: u32 = 0x40;
    if attributes & (REPARSE_POINT | DEVICE) != 0 {
        return true;
    }
    if attributes & 0x8000 != 0 {
        let kind = (attributes >> 16) & 0o170_000;
        return kind != 0 && kind != 0o100_000 && kind != 0o040_000;
    }
    false
}

/// An entry's name as a path inside the folder: `None` for a name of no parts (`""`, `.`), and
/// why not for one that would leave the folder or can't be a file name on every system. `/` and
/// `\` both separate parts, on every system.
fn relative_path(name: &str) -> std::result::Result<Option<PathBuf>, &'static str> {
    if name.starts_with(['/', '\\']) {
        return Err("is an absolute path");
    }
    let mut path = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part {
            "" | "." => continue,
            ".." => return Err("leads out of the folder (\"..\")"),
            _ => {}
        }
        if part.contains(':') {
            return Err("names a drive or a stream (\":\")");
        }
        if part.chars().any(|c| c.is_control()) {
            return Err("holds a control character");
        }
        if part.contains(['<', '>', '"', '|', '?', '*']) {
            return Err("holds a character Windows doesn't allow in a file name (< > \" | ? *)");
        }
        if part.ends_with(['.', ' ']) || reserved_on_windows(part) {
            return Err("can't be a file name on Windows");
        }
        path.push(part);
        // `push` of a plain part never makes a root or a parent; say so rather than trust it.
        if !matches!(path.components().next_back(), Some(Component::Normal(_))) {
            return Err("leads out of the folder");
        }
    }
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(path))
}

/// Whether `part` is a device name Windows keeps (`CON`, `aux.txt`, `COM1`…), in any case.
fn reserved_on_windows(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        // Characters, not bytes: `COM¹` is five bytes and still a device.
        || (stem.chars().count() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().nth(3).is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c)))
}

/// A path's parts in lower case and in one Unicode form (NFC), so two entries that are one file on
/// a system that ignores case or the form (`é` written as one character or as two) are told apart
/// from two files.
fn folded(path: &Path) -> String {
    use unicode_normalization::UnicodeNormalization;
    let parts: Vec<String> = path.iter().map(|p| p.to_string_lossy().nfc().collect::<String>().to_lowercase()).collect();
    parts.join("/")
}

/// Writes one entry inside `root` (a folder this unpack made, so nothing in it is a link), copying
/// its data in pieces and counting them for the progress.
fn write_entry(shown: &str, root: &Path, relative: &Path, entry: &ArchiveEntry, data: &mut dyn Read) -> Result<()> {
    progress::check()?;
    let path = root.join(relative);
    let writing = format!("writing {}", relative.display());
    let failed = |e: std::io::Error| failed(shown, &writing, e);
    if entry.is_directory() {
        fs::create_dir_all(&path).map_err(failed)?;
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let mut out = match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(out) => out,
        // The plan let no two entries name one file; a system that holds two names as one still
        // can (another Unicode form it folds, say).
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(DataError::Format(format!(
                "{shown}: the entry \"{}\" names the same file as another entry on this system, so it can't be unpacked",
                entry.name().escape_debug()
            )));
        }
        Err(e) => return Err(failed(e)),
    };
    let mut buf = vec![0u8; 64 << 10];
    loop {
        let n = match data.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(read_failed(shown, e)),
        };
        out.write_all(buf.get(..n).unwrap_or_default()).map_err(failed)?;
        progress::step(n)?;
    }
    out.flush().map_err(failed)?;
    Ok(())
}

/// What tells one package from another: its length, and its 7z start header, which holds the
/// offset, length and checksum of the header listing every entry with its size and checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fingerprint {
    length: u64,
    start_header: String,
}

impl Fingerprint {
    fn of(file: &mut File) -> std::io::Result<Self> {
        let length = file.seek(SeekFrom::End(0))?;
        file.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; 32];
        file.read_exact(&mut header)?;
        file.seek(SeekFrom::Start(0))?;
        let start_header = header.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Fingerprint { length, start_header })
    }
}

/// The marker an unpacked folder holds ([`MARKER`]).
struct Marker {
    fingerprint: Fingerprint,
    entries: usize,
    bytes: u64,
    /// The package's description; a marker of version 1 has none.
    info: Option<PackageInfo>,
}

impl Marker {
    /// The marker in `folder`, if it holds one this version can read.
    fn read(folder: &Path) -> Option<Marker> {
        let path = folder.join(MARKER);
        // A marker is a few hundred bytes; a link or a large file isn't one.
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_MARKER {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
        v.get("version")?.as_u64().filter(|&n| n >= 1)?;
        Some(Marker {
            fingerprint: Fingerprint { length: v.get("length")?.as_u64()?, start_header: v.get("startHeader")?.as_str()?.to_string() },
            entries: usize::try_from(v.get("entries")?.as_u64()?).ok()?,
            bytes: v.get("bytes")?.as_u64()?,
            info: v.get("info").and_then(|i| {
                let field = |name: &str| i.get(name)?.as_str().map(str::to_string);
                let kind = field("kind")?;
                // Only a type this version opens; another is decoded and refused as usual.
                let kind = KINDS.iter().find(|k| **k == kind)?.to_string();
                Some(PackageInfo { name: field("name")?, kind, version: field("version")? })
            }),
        })
    }

    fn write(&self, folder: &Path) -> std::io::Result<()> {
        let mut text = self.json(true);
        // A description too long for a marker (a name of tens of thousands of characters) is left
        // out: a reuse then decodes it again, as from a marker of version 1.
        if text.len() as u64 > MAX_MARKER {
            text = self.json(false);
        }
        let mut out = OpenOptions::new().write(true).create_new(true).open(folder.join(MARKER))?;
        out.write_all(text.as_bytes())?;
        out.flush()?;
        Ok(())
    }

    fn json(&self, with_info: bool) -> String {
        let v = serde_json::json!({
            "version": MARKER_VERSION,
            "length": self.fingerprint.length,
            "startHeader": self.fingerprint.start_header,
            "entries": self.entries,
            "bytes": self.bytes,
            "info": self.info.as_ref().filter(|_| with_info).map(|i| serde_json::json!({"name": i.name, "kind": i.kind, "version": i.version})),
        });
        v.to_string()
    }
}

/// The hidden folder an unpack is written to, beside its target; removed unless [`finish`]ed.
///
/// [`finish`]: Staging::finish
struct Staging {
    path: PathBuf,
    done: bool,
}

impl Staging {
    fn create(shown: &str, target: &Path) -> Result<Staging> {
        Self::create_as(shown, target, std::process::id())
    }

    /// [`create`] for process `pid`, which the stamp names.
    ///
    /// [`create`]: Staging::create
    fn create_as(shown: &str, target: &Path, pid: u32) -> Result<Staging> {
        let making = |e| failed(shown, "making a folder beside it to unpack to", e);
        let prefix = Self::prefix(target);
        for n in 0..1000u32 {
            let path = target.with_file_name(format!("{prefix}{pid}-{n}"));
            match fs::create_dir(&path) {
                Ok(()) => {
                    let staging = Staging { path, done: false };
                    let stamp = serde_json::json!({
                        "host": sysinfo::System::host_name().ok(),
                        "pid": pid,
                        "package": Self::stem(target),
                    });
                    let mut out = OpenOptions::new().write(true).create_new(true).open(staging.path.join(STAMP)).map_err(making)?;
                    out.write_all(stamp.to_string().as_bytes()).map_err(making)?;
                    return Ok(staging);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(making(e)),
            }
        }
        Err(DataError::Format(format!("{shown}: no free name for a folder to unpack to beside it")))
    }

    /// The name of `target` (the folder unpacked to), which a stamp records.
    fn stem(target: &Path) -> String {
        target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// How the hidden folders unpacking to `target` are named, before the process and a count:
    /// `.Name.unpacking-`, with a long name cut short and told apart by a hash of the whole.
    fn prefix(target: &Path) -> String {
        let stem = Self::stem(target);
        if stem.len() <= MAX_STAGING_STEM {
            return format!(".{stem}.unpacking-");
        }
        let mut cut = MAX_STAGING_STEM - 17;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        // FNV-1a: the same on every computer and in every version, unlike the standard hasher.
        let hash = stem.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
        format!(".{}~{hash:016x}.unpacking-", stem.get(..cut).unwrap_or_default())
    }

    /// Removes the hidden folders beside `target` that unpacks of it on this computer left when
    /// their process ended without cleaning up (killed, or the computer lost power). It removes
    /// only a folder it can prove was left: its stamp names this computer and a process that is no
    /// longer running, and it has gone `left_for` unchanged ([`LEFT_FOR`]). Any other is kept: one from another
    /// computer (on a shared folder), one without a readable stamp, a link, a young one, and one
    /// whose process this one can't see.
    fn remove_left_behind(target: &Path, left_for: std::time::Duration) {
        let Some(dir) = target.parent() else { return };
        let Ok(host) = sysinfo::System::host_name() else { return };
        let stem = Self::stem(target);
        let prefix = Self::prefix(target);
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        let Ok(listing) = fs::read_dir(dir) else { return };
        let own = std::process::id();
        let mut system = None;
        for item in listing.flatten() {
            let name = item.file_name();
            let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(prefix.as_str())) else { continue };
            let Some((pid, n)) = rest.split_once('-') else { continue };
            let (Ok(pid), Ok(_)) = (pid.parse::<u32>(), n.parse::<u32>()) else { continue };
            if pid == own || !item.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let folder = item.path();
            // A finished folder is never a stage, whatever its name (another package's, say).
            if fs::symlink_metadata(folder.join(MARKER)).is_ok()
                || !Self::stamped_by(&folder, &host, pid, &stem)
                || !Self::unchanged_for(&folder, left_for)
            {
                continue;
            }
            let system = system.get_or_insert_with(|| sysinfo::System::new().ok());
            let Some(system) = system.as_mut() else { return };
            let process = sysinfo::Pid::from_u32(pid);
            system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&[process]), true, sysinfo::ProcessRefreshKind::nothing());
            if system.process(process).is_none() {
                // `remove_dir_all` doesn't follow links. A failure leaves it for the next unpack.
                let _ = fs::remove_dir_all(&folder);
            }
        }
    }

    /// Whether `folder`'s stamp says this computer's process `pid` made it to unpack to `stem`.
    fn stamped_by(folder: &Path, host: &str, pid: u32, stem: &str) -> bool {
        let path = folder.join(STAMP);
        let Ok(meta) = fs::symlink_metadata(&path) else { return false };
        if !meta.is_file() || meta.len() > 4 << 10 {
            return false;
        }
        let Some(stamp) = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else {
            return false;
        };
        stamp.get("host").and_then(|h| h.as_str()) == Some(host)
            && stamp.get("pid").and_then(|p| p.as_u64()) == Some(u64::from(pid))
            && stamp.get("package").and_then(|p| p.as_str()) == Some(stem)
    }

    /// Whether `folder` and its stamp have gone `age` unchanged (a clock that can't say keeps it).
    fn unchanged_for(folder: &Path, age: std::time::Duration) -> bool {
        [folder.to_path_buf(), folder.join(STAMP)].iter().all(|p| {
            fs::symlink_metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|elapsed| elapsed >= age)
        })
    }

    /// Moves the finished unpack to `target`.
    ///
    /// The standard library has no rename that refuses to replace, so another program that makes
    /// an empty folder at `target` between the look just before the rename and the rename itself
    /// has it replaced (a folder with anything in it is never replaced: the rename fails).
    fn finish(mut self, shown: &str, target: &Path) -> Result<()> {
        let finishing = |e| failed(shown, "finishing the unpacked folder", e);
        fs::remove_file(self.path.join(STAMP)).map_err(finishing)?;
        if fs::symlink_metadata(target).is_ok() {
            return Err(DataError::Format(format!(
                "{shown}: the folder {} appeared while the package was unpacked; open the package again",
                target.display()
            )));
        }
        fs::rename(&self.path, target).map_err(finishing)?;
        self.done = true;
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.done {
            // Ours alone, made by this unpack; `remove_dir_all` doesn't follow links.
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Reads `item.pkinfo`: its root `pkinfo` with a `name`, a `type` of [`KINDS`] and a `version`.
pub fn read_pkinfo(shown: &str, bytes: &[u8]) -> Result<PackageInfo> {
    let unreadable = |why: &str| DataError::Format(format!("{shown}: its package description ({PKINFO}) {why}"));
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).map_err(|_| unreadable("isn't UTF-8 text"))?;
    let doc = roxmltree::Document::parse(text).map_err(|e| unreadable(&format!("isn't XML: {e}")))?;
    let root = doc.root_element();
    if !root.tag_name().name().eq_ignore_ascii_case("pkinfo") {
        return Err(unreadable("isn't a package description"));
    }
    let field = |name: &str| {
        root.children()
            .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name))
            // All its text, not only the first piece: a comment or a CDATA section splits it.
            .map(|n| n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect::<String>())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    };
    let name = field("name").ok_or_else(|| unreadable("has no name"))?;
    let kind = field("type").ok_or_else(|| unreadable("has no type"))?;
    let version = field("version").ok_or_else(|| unreadable("has no version"))?;
    let Some(kind) = KINDS.iter().find(|k| k.eq_ignore_ascii_case(&kind)) else {
        // The type comes from the file: show enough of it to recognise, not all of it.
        let mut shown_kind: String = kind.chars().take(MAX_SHOWN_KIND).collect();
        if kind.chars().nth(MAX_SHOWN_KIND).is_some() {
            shown_kind.push('…');
        }
        return Err(DataError::Format(format!(
            "{shown}: a package of type \"{}\", which can't be opened; RustGIS opens project, map and layer packages",
            shown_kind.escape_debug()
        )));
    };
    Ok(PackageInfo { name, kind: kind.to_string(), version })
}

/// Whether an I/O error is the computer's (from the system, or a disk, permission or network kind)
/// rather than the archive's: the decoders report damaged data with errors of their own making, of
/// kinds such as invalid data or input, an early end, "unsupported" or "out of memory" (a size a
/// damaged header claims).
fn computer_failure(e: &std::io::Error) -> bool {
    use std::io::ErrorKind as K;
    e.raw_os_error().is_some()
        || matches!(
            e.kind(),
            K::PermissionDenied
                | K::NotFound
                | K::StorageFull
                | K::QuotaExceeded
                | K::ReadOnlyFilesystem
                | K::ResourceBusy
                | K::TimedOut
                | K::StaleNetworkFileHandle
                | K::Interrupted
                | K::WouldBlock
        )
}

/// A failure reading an entry's data: the computer's (a disk, a permission) as such, and the
/// decoder's own (a damaged block, a checksum), which come back as I/O errors too, as damage.
fn read_failed(shown: &str, e: std::io::Error) -> DataError {
    if computer_failure(&e) {
        return failed(shown, "reading the package", e);
    }
    DataError::Format(format!("{shown}: the package is damaged: {e}"))
}

/// A failure of the computer (a disk, a permission) while `doing` something with the package,
/// naming it; still an I/O error of its kind, so its advice is given.
fn failed(shown: &str, doing: &str, e: std::io::Error) -> DataError {
    DataError::Io(std::io::Error::new(e.kind(), format!("{shown}: {doing} failed: {e}")))
}

fn not_a_package(shown: &str) -> DataError {
    DataError::Format(format!("{shown}: not an ArcGIS package (a 7z archive), or a damaged one"))
}

/// The reader's error in words: a damaged or foreign archive, a package that needs a password or
/// a method that can't be read, or more memory than there is room for.
fn damaged(shown: &str, e: sevenz_rust2::Error) -> DataError {
    use sevenz_rust2::Error as E;
    match e {
        E::Io(e, _) | E::FileOpen(e, _) if computer_failure(&e) => failed(shown, "reading the package", e),
        E::BadSignature(_) => not_a_package(shown),
        E::PasswordRequired | E::MaybeBadPassword(_) => {
            DataError::Format(format!("{shown}: the package is protected by a password, which RustGIS can't open"))
        }
        E::UnsupportedCompressionMethod(m) => {
            DataError::Format(format!("{shown}: the package is compressed with {m}, which RustGIS can't read"))
        }
        E::MaxMemLimited { actaul_kb, .. } => DataError::Format(format!(
            "{shown}: unpacking the package needs {} MiB of memory, more than there is room for now",
            actaul_kb.div_ceil(1024)
        )),
        e => DataError::Format(format!("{shown}: the package is damaged: {e}")),
    }
}

#[cfg(test)]
mod tests;
