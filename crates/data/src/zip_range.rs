//! The members of a zip at a web address that Add Data's `"layer"` picks, fetched by HTTP range
//! instead of the whole archive (#5084): its end record from its last bytes, then its central
//! directory, then the records of the members asked for. What comes is put together as a zip of
//! those members alone, which the zip readers read (and inflate) as they read the whole archive.
//! Nothing is fetched here: the caller fetches each part this asks for, and reads the archive
//! whole, as before, wherever this answers that only the whole archive tells.

/// How many of an archive's last bytes are asked for: its end record and the longest comment.
pub const TAIL: u64 = 22 + 65_535;

const END: u32 = 0x0605_4B50;
const CENTRAL: u32 = 0x0201_4B50;
const LOCAL: u32 = 0x0403_4B50;
const LOCATOR64: u32 = 0x0706_4B50;
/// The most a member's record may hold past its compressed data: its local header, a name and an
/// extra field of up to 64 KiB each, and a data descriptor.
const RECORD_EXTRA: u64 = 30 + 2 * 65_535 + 24;

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?))
}

/// What an archive's last [`TAIL`] bytes say comes next.
#[derive(Debug)]
pub enum AfterTail {
    /// Fewer bytes came than were asked for: they are the whole archive.
    Whole,
    /// Its central directory was among them.
    Directory(Directory),
    /// Its central directory is at the octets `first..=last`: read with [`Directory::parse`].
    Fetch { first: u64, last: u64, entries: u16 },
    /// An archive not read by range (ZIP64, on several disks, without an end record): read whole,
    /// as before, which reads it or says why it can't.
    Unsupported(&'static str),
}

/// What comes after an archive's last bytes, `tail` (at most [`TAIL`] of them).
pub fn after_tail(tail: &[u8]) -> AfterTail {
    if (tail.len() as u64) < TAIL {
        return AfterTail::Whole;
    }
    // The end record is the last one, as the zip reader finds it.
    let Some(end) = (0..=tail.len().saturating_sub(22)).rev().find(|&i| u32_at(tail, i) == Some(END)) else {
        return AfterTail::Unsupported("no end record");
    };
    let field16 = |at: usize| u16_at(tail, end + at).unwrap_or(u16::MAX);
    let field32 = |at: usize| u32_at(tail, end + at).unwrap_or(u32::MAX);
    let (disk, directory_disk, here, entries) = (field16(4), field16(6), field16(8), field16(10));
    let (size, offset) = (field32(12), field32(16));
    let locator = end.checked_sub(20).is_some_and(|at| u32_at(tail, at) == Some(LOCATOR64));
    if locator || entries == u16::MAX || size == u32::MAX || offset == u32::MAX {
        return AfterTail::Unsupported("ZIP64");
    }
    if disk != 0 || directory_disk != 0 || here != entries {
        return AfterTail::Unsupported("several disks");
    }
    if entries == 0 || size == 0 {
        return AfterTail::Unsupported("no members");
    }
    let size = size as usize;
    // The directory is just before its end record, unless something comes between (a signature).
    if let Some(start) = end.checked_sub(size).filter(|&s| u32_at(tail, s) == Some(CENTRAL))
        && let Some(bytes) = tail.get(start..end)
    {
        return match Directory::parse(bytes.to_vec(), u64::from(offset), entries) {
            Ok(directory) => AfterTail::Directory(directory),
            Err(why) => AfterTail::Unsupported(why),
        };
    }
    AfterTail::Fetch { first: u64::from(offset), last: u64::from(offset) + size as u64 - 1, entries }
}

/// A member as the central directory records it.
#[derive(Debug, Clone)]
struct Entry {
    name: String,
    /// Its record in the directory's bytes.
    record: std::ops::Range<usize>,
    /// Where its local header starts in the archive.
    local: u64,
    compressed: u64,
}

/// A zip's central directory.
#[derive(Debug)]
pub struct Directory {
    bytes: Vec<u8>,
    /// Where it starts in the archive, as its end record says.
    at: u64,
    entries: Vec<Entry>,
}

/// A member's record to fetch, the octets `first..=last` of the archive: its local header, name,
/// extra field and data (and what follows, up to the next record).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    entry: usize,
    pub first: u64,
    pub last: u64,
}

impl Part {
    /// How many octets it is.
    pub fn len(&self) -> u64 {
        self.last - self.first + 1
    }

    /// Never: a part holds at least a local header.
    pub fn is_empty(&self) -> bool {
        false
    }
}

impl Directory {
    /// The directory of `entries` members in `bytes`, which start at the archive's octet `at`.
    pub fn parse(bytes: Vec<u8>, at: u64, entries: u16) -> Result<Directory, &'static str> {
        let mut found = Vec::with_capacity(usize::from(entries));
        let mut p = 0usize;
        for _ in 0..entries {
            let damaged = "a damaged directory";
            if u32_at(&bytes, p) != Some(CENTRAL) {
                return Err(damaged);
            }
            let field16 = |at: usize| u16_at(&bytes, p + at).map(usize::from).ok_or(damaged);
            let field32 = |at: usize| u32_at(&bytes, p + at).ok_or(damaged);
            let (compressed, expanded, local) = (field32(20)?, field32(24)?, field32(42)?);
            if [compressed, expanded, local].contains(&u32::MAX) {
                return Err("ZIP64");
            }
            let (name_len, extra_len, comment_len) = (field16(28)?, field16(30)?, field16(32)?);
            let end = p + 46 + name_len + extra_len + comment_len;
            let name = bytes.get(p + 46..p + 46 + name_len).filter(|_| end <= bytes.len()).ok_or(damaged)?;
            // As the zip reader names a member.
            let name = String::from_utf8_lossy(name).into_owned();
            found.push(Entry { name, record: p..end, local: u64::from(local), compressed: u64::from(compressed) });
            p = end;
        }
        Ok(Directory { bytes, at, entries: found })
    }

    /// The records `want` (Add Data's `"layer"`) needs, in the directory's order, or `None` when
    /// only the whole archive tells ([`choose`]) or its records don't lie where the directory says.
    pub fn pick(&self, want: &str) -> Option<Vec<Part>> {
        let chosen = choose(self.entries.iter().map(|e| e.name.as_str()), want)?;
        // A record runs to the next one, or to the directory.
        let mut starts: Vec<u64> = self.entries.iter().map(|e| e.local).chain([self.at]).collect();
        starts.sort_unstable();
        chosen
            .into_iter()
            .map(|entry| {
                let e = self.entries.get(entry)?;
                let next = *starts.iter().find(|&&s| s > e.local)?;
                let end = next.min(e.local.saturating_add(e.compressed).saturating_add(RECORD_EXTRA));
                (end - e.local >= 30 + e.compressed).then(|| Part { entry, first: e.local, last: end - 1 })
            })
            .collect()
    }
}

/// The members a zip's `names` hold that `want` (Add Data's `"layer"`) needs, by their place, or
/// `None` when only the whole archive tells which layers `want` picks.
///
/// A GeoTIFF (`want` ending in `.tif` or `.tiff`, read by `io::read_zip_geotiff`): every member
/// named as it is (in its folder, when `want` gives one) with its sidecars, world files and
/// overviews beside it, which that reader reads or names. Another layer, picked by its name among
/// the layers the archive gives: the members whose names give that layer (its file name without
/// the extension, or that name's last word), with every file of theirs that the reader joins
/// (a Shapefile's `.dbf`, `.prj`, `.cpg`). Not when a member could give layers of other names (a
/// file of several layers, a city model, a nested zip, vector tiles), nor for `want` naming a
/// folder or a layer split by geometry (`points`, `lines`, `polygons`).
pub fn choose<'a>(names: impl Iterator<Item = &'a str>, want: &str) -> Option<Vec<usize>> {
    let want = want.trim().to_ascii_lowercase();
    if want.is_empty() {
        return None;
    }
    let names: Vec<String> = names.map(str::to_ascii_lowercase).collect();
    let leaf = |n: &str| n.rsplit('/').next().unwrap_or(n).to_string();
    let folder = |n: &str| n.rsplit_once('/').map(|(f, _)| f.to_string());
    let fork = |n: &str| n.split('/').any(|part| part == "__macosx" || part.starts_with("._"));
    let member = |n: &str| !n.ends_with('/') && !fork(n);
    // Members named `stem` or `stem.<anything>` (in `stem`'s folder).
    let beside = |stem: &str| {
        names
            .iter()
            .enumerate()
            .filter(|(_, n)| member(n) && (*n == stem || n.starts_with(&format!("{stem}."))))
            .map(|(i, _)| i)
            .collect::<Vec<usize>>()
    };
    if crate::io::is_zip_geotiff_layer(&want) {
        let named = leaf(&want);
        let stem = named.rsplit_once('.').map_or(named.as_str(), |(s, _)| s).to_string();
        let place = folder(&want);
        let chosen: Vec<usize> = names
            .iter()
            .enumerate()
            .filter(|(_, n)| member(n) && (place.is_none() || folder(n) == place))
            .filter(|(_, n)| {
                let l = leaf(n);
                l == stem || l.starts_with(&format!("{stem}."))
            })
            .map(|(i, _)| i)
            .collect();
        // No member is the GeoTIFF: the whole archive's read says which there are.
        return chosen.iter().any(|&i| leaf(&names[i]) == named).then_some(chosen);
    }
    if want.contains('/') || ["points", "lines", "polygons"].contains(&want.as_str()) {
        return None;
    }
    let ext = |n: &str| leaf(n).rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    let sidecar = |n: &str| n.ends_with(".aux.xml") || n.ends_with(".shp.xml");
    // A file of several layers names them itself (a metadata sidecar, by its name, is none), and
    // a geodatabase is a folder of them.
    let several = |n: &str| {
        !sidecar(n)
            && (crate::io::is_multi_layer_name(n)
                || matches!(
                    ext(n).as_str(),
                    "json" | "gml" | "xml" | "zip" | "pbf" | "mvt" | "osm" | "gpkg" | "sqlite" | "mbtiles" | "pmtiles"
                )
                || n.split('/').any(|part| part.ends_with(".gdb")))
    };
    if names.iter().any(|n| member(n) && several(n)) {
        return None;
    }
    // The layer a member gives is named by its file name without the extension.
    let picks = |stem: &str| {
        stem == want
            || stem.rsplit(' ').next() == Some(want.as_str())
            || ["points", "lines", "polygons"].iter().any(|k| want == format!("{stem} {k}"))
    };
    let mut stems: Vec<String> = names
        .iter()
        .filter(|n| member(n))
        .filter_map(|n| {
            let (path, _) = n.rsplit_once('.')?;
            picks(&leaf(path)).then(|| path.to_string())
        })
        .collect();
    stems.sort();
    stems.dedup();
    let mut chosen: Vec<usize> = stems.iter().flat_map(|s| beside(s)).collect();
    chosen.sort_unstable();
    chosen.dedup();
    (!chosen.is_empty()).then_some(chosen)
}

/// The records fetched, put together as a zip of their own: each as it came, its directory record
/// as the archive's (but for where it now starts).
#[derive(Debug, Default)]
pub struct Assembly {
    out: Vec<u8>,
    central: Vec<u8>,
    count: u16,
}

impl Assembly {
    /// Adds `record`, the octets fetched for `part` of `directory`, once it is the record the
    /// directory says (its local header, its name, room for its data).
    pub fn add(&mut self, directory: &Directory, part: &Part, record: Vec<u8>) -> Result<(), &'static str> {
        let wrong = "a member's record isn't where the directory says";
        let e = directory.entries.get(part.entry).ok_or(wrong)?;
        if record.len() as u64 != part.len() || u32_at(&record, 0) != Some(LOCAL) {
            return Err(wrong);
        }
        let central = directory.bytes.get(e.record.clone()).ok_or(wrong)?;
        let name_len = u16_at(central, 28).map(usize::from).ok_or(wrong)?;
        let (local_name, local_extra) = (u16_at(&record, 26).ok_or(wrong)?, u16_at(&record, 28).ok_or(wrong)?);
        if usize::from(local_name) != name_len || record.get(30..30 + name_len) != central.get(46..46 + name_len) {
            return Err(wrong);
        }
        if 30 + u64::from(local_name) + u64::from(local_extra) + e.compressed > record.len() as u64 {
            return Err(wrong);
        }
        let at = u32::try_from(self.out.len()).map_err(|_| "too large for a zip")?;
        let mut central = central.to_vec();
        central.get_mut(42..46).ok_or(wrong)?.copy_from_slice(&at.to_le_bytes());
        if self.out.is_empty() {
            self.out = record;
        } else {
            self.out.extend_from_slice(&record);
        }
        self.central.extend_from_slice(&central);
        self.count = self.count.checked_add(1).ok_or("too many members")?;
        Ok(())
    }

    /// The zip.
    pub fn finish(mut self) -> Result<Vec<u8>, &'static str> {
        let at = u32::try_from(self.out.len()).map_err(|_| "too large for a zip")?;
        let size = u32::try_from(self.central.len()).map_err(|_| "too large for a zip")?;
        self.out.append(&mut self.central);
        self.out.extend_from_slice(&END.to_le_bytes());
        self.out.extend_from_slice(&[0, 0, 0, 0]);
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&self.count.to_le_bytes());
        self.out.extend_from_slice(&size.to_le_bytes());
        self.out.extend_from_slice(&at.to_le_bytes());
        self.out.extend_from_slice(&0u16.to_le_bytes());
        Ok(self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(names: &[&str], want: &str) -> Option<Vec<usize>> {
        choose(names.iter().copied(), want)
    }

    #[test]
    fn a_geotiff_takes_what_lies_beside_it() {
        let names = ["d/m.tif", "d/m.tif.aux.xml", "d/m.tfw", "d/other.tif", "e/m.tif", "__MACOSX/d/._m.tif", "d/"];
        assert_eq!(chosen(&names, "d/m.tif"), Some(vec![0, 1, 2]));
        assert_eq!(chosen(&names, "M.TIF"), Some(vec![0, 1, 2, 4]));
        // Not there: the whole archive says which GeoTIFFs it holds.
        assert_eq!(chosen(&names, "x.tif"), None);
        assert_eq!(chosen(&names, "f/m.tif"), None);
    }

    #[test]
    fn a_table_takes_its_own_files_and_nothing_that_could_name_it() {
        let names = ["INEP/DADOS.csv", "INEP/dicionario.xlsx", "INEP/leia.pdf", "roads.shp", "roads.dbf", "roads.shp.xml", "roads2.dbf"];
        assert_eq!(chosen(&names, "dados"), Some(vec![0]));
        assert_eq!(chosen(&names, "roads"), Some(vec![3, 4, 5]));
        assert_eq!(chosen(&names, "roads points"), Some(vec![3, 4, 5]));
        assert_eq!(chosen(&names, "nothing"), None);
        assert_eq!(chosen(&names, "points"), None);
        assert_eq!(chosen(&names, "INEP/DADOS"), None);
        // A file of several layers could give a layer of any name.
        assert_eq!(chosen(&["a.csv", "b.gpkg"], "a"), None);
        assert_eq!(chosen(&["a.csv", "model.json"], "a"), None);
        assert_eq!(chosen(&["a.csv", "b.gdb/a00000001.gdbtable"], "a"), None);
        // A name's last word picks it.
        assert_eq!(chosen(&["Escolas 2023.csv", "x.csv"], "2023"), Some(vec![0]));
    }

    #[test]
    fn a_short_answer_is_the_whole_archive_and_zip64_is_read_whole() {
        assert!(matches!(after_tail(b"PK"), AfterTail::Whole));
        let mut tail = vec![0u8; TAIL as usize];
        let n = tail.len();
        tail[n - 22..n - 18].copy_from_slice(&END.to_le_bytes());
        tail[n - 42..n - 38].copy_from_slice(&LOCATOR64.to_le_bytes());
        assert!(matches!(after_tail(&tail), AfterTail::Unsupported("ZIP64")));
    }
}
