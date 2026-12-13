//! Packages built here for the tests (#4159): 7z archives, LZMA-compressed as ArcGIS writes them,
//! holding `esriinfo/item.pkinfo` and `p20/` with a geodatabase of RustGIS's own test tables and
//! a GeoTIFF. Not an Esri package.

use std::io::Cursor;
use std::sync::Arc;

use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};

use super::*;
use crate::progress::tests::Counted;

const PKINFO_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<pkinfo Culture="en-US">
<ID>00000000-0000-0000-0000-000000000000</ID>
<name>Sample</name>
<version>3.1</version>
<size>0</size>
<type>Project Package</type>
<servable>false</servable>
</pkinfo>"#;

/// One entry of a package being built: its name, its bytes (`None`: a folder) and its 7-Zip
/// attributes, if any.
struct Entry {
    name: String,
    data: Option<Vec<u8>>,
    attributes: Option<u32>,
}

fn file(name: &str, data: impl Into<Vec<u8>>) -> Entry {
    Entry { name: name.into(), data: Some(data.into()), attributes: None }
}

fn folder(name: &str) -> Entry {
    Entry { name: name.into(), data: None, attributes: None }
}

/// A 7z archive of `entries`, LZMA-compressed and not solid, as ArcGIS packages are.
fn archive(entries: Vec<Entry>) -> Vec<u8> {
    let mut w = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    w.set_content_methods(vec![EncoderMethod::LZMA.into()]);
    for e in entries {
        let mut entry = match e.data {
            Some(_) => ArchiveEntry::new_file(&e.name),
            None => ArchiveEntry::new_directory(&e.name),
        };
        if let Some(a) = e.attributes {
            entry.has_windows_attributes = true;
            entry.windows_attributes = a;
        }
        match e.data {
            Some(data) => w.push_archive_entry(entry, Some(Cursor::new(data))).unwrap(),
            None => w.push_archive_entry::<&[u8]>(entry, None).unwrap(),
        };
    }
    w.finish().unwrap().into_inner()
}

/// A 7z archive of `files`, LZMA-compressed in one solid block, in this order.
fn solid_archive(files: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
    let mut w = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    w.set_content_methods(vec![EncoderMethod::LZMA.into()]);
    let (entries, readers) = files.into_iter().map(|(name, data)| (ArchiveEntry::new_file(name), Cursor::new(data).into())).unzip();
    w.push_archive_entries(entries, readers).unwrap();
    w.finish().unwrap().into_inner()
}

fn geotiff() -> Vec<u8> {
    use crate::raster::{ColorHint, Crs, GeoTransform, Raster};
    let gt = GeoTransform { origin_x: 0.0, origin_y: 4.0, pixel_width: 1.0, pixel_height: -1.0 };
    let cells = (0..16u8).map(f32::from).collect();
    let r = Raster::new("dem", 4, 4, vec![cells], gt, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
    crate::raster::geotiff::write(&r, 0).unwrap()
}

/// The entries of the sample package: its description, a thumbnail, the project, a geodatabase
/// of one feature class and a GeoTIFF.
fn sample_entries() -> Vec<Entry> {
    let mut entries = vec![
        folder("esriinfo"),
        file("esriinfo/item.pkinfo", PKINFO_XML),
        file("esriinfo/thumbnail/thumbnail.png", b"not really a picture".to_vec()),
        folder("p20"),
        file("p20/sample.aprx", b"a project RustGIS doesn't read yet".to_vec()),
        folder("p20/sample.gdb"),
    ];
    for (name, bytes) in crate::filegdb::tests::one_layer_geodatabase() {
        entries.push(file(&format!("p20/sample.gdb/{name}"), bytes));
    }
    entries.push(file("p20/dem.tif", geotiff()));
    entries
}

/// A folder holding `Sample.ppkx` made of `entries`; the package's path.
fn package_in(dir: &Path, entries: Vec<Entry>) -> PathBuf {
    let path = dir.join("Sample.ppkx");
    fs::write(&path, archive(entries)).unwrap();
    path
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

/// Asserts `unpack` of `package` failed with a message holding `words`, and wrote nothing beside
/// it.
fn refused(package: &Path, limits: Limits, words: &str) {
    let dir = package.parent().unwrap();
    let before = names(dir);
    let e = unpack_within(package, limits).unwrap_err().to_string();
    assert!(e.contains(words), "{e:?} should say {words:?}");
    assert!(e.contains("Sample.ppkx"), "{e:?} names the package");
    assert_eq!(names(dir), before, "nothing written beside the package");
}

#[test]
fn a_package_unpacks_beside_itself_and_its_data_reads() {
    let dir = tempfile::tempdir().unwrap();
    let package = package_in(dir.path(), sample_entries());
    let unpacked = unpack(&package).unwrap();
    assert_eq!(unpacked.folder, dir.path().join("Sample"));
    assert_eq!(unpacked.info, PackageInfo { name: "Sample".into(), kind: "Project Package".into(), version: "3.1".into() });
    assert!(!unpacked.reused);
    assert_eq!(unpacked.entries, sample_entries().len());
    assert_eq!(names(dir.path()), ["Sample", "Sample.ppkx"], "no unpacking folder is left");
    let p20 = unpacked.folder.join("p20");
    assert_eq!(names(&p20), ["dem.tif", "sample.aprx", "sample.gdb"]);
    let gdb = crate::filegdb::read_dir(&p20.join("sample.gdb"), None).unwrap();
    assert_eq!(gdb.layers.len(), 1);
    assert_eq!(gdb.layers[0].0.name, "Parcels");
    let tif = fs::read(p20.join("dem.tif")).unwrap();
    assert_eq!(tif, geotiff());
    let r = crate::raster::read_tiff_with_sidecar("dem.tif", &tif, None).unwrap();
    assert_eq!((r.width, r.height), (4, 4));
}

#[test]
fn a_second_open_reuses_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let package = package_in(dir.path(), sample_entries());
    let first = unpack(&package).unwrap();
    // Something the first unpack didn't write shows the second doesn't write again.
    fs::write(first.folder.join("p20/note.txt"), "mine").unwrap();
    let second = unpack(&package).unwrap();
    assert!(second.reused);
    assert_eq!((second.folder.as_path(), second.entries, second.bytes), (first.folder.as_path(), first.entries, first.bytes));
    assert_eq!(second.info, first.info);
    assert_eq!(fs::read_to_string(first.folder.join("p20/note.txt")).unwrap(), "mine");
    assert_eq!(names(dir.path()), ["Sample", "Sample.ppkx"]);
}

#[test]
fn a_folder_not_unpacked_from_this_package_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    // A folder of the user's, of the package's name.
    fs::create_dir(dir.path().join("Sample")).unwrap();
    fs::write(dir.path().join("Sample/mine.txt"), "mine").unwrap();
    let package = package_in(dir.path(), sample_entries());
    refused(&package, Limits::default(), "already beside it");
    assert_eq!(names(&dir.path().join("Sample")), ["mine.txt"]);

    // A folder unpacked from another package of that name: a new download, say.
    fs::remove_dir_all(dir.path().join("Sample")).unwrap();
    unpack(&package).unwrap();
    let mut other = sample_entries();
    other.push(file("p20/extra.txt", "new"));
    fs::write(&package, archive(other)).unwrap();
    refused(&package, Limits::default(), "different package");
    assert!(!dir.path().join("Sample/p20/extra.txt").exists());
}

#[test]
fn entries_leading_out_of_the_folder_are_refused_and_nothing_is_written() {
    for (name, why) in [
        ("../evil.txt", "leads out of the folder"),
        ("p20/../../evil.txt", "leads out of the folder"),
        ("p20\\..\\..\\evil.txt", "leads out of the folder"),
        ("/tmp/evil.txt", "absolute path"),
        ("\\evil.txt", "absolute path"),
        ("C:/evil.txt", "drive"),
        ("p20/file.txt:stream", "drive or a stream"),
        ("p20/CON", "Windows"),
        ("p20/com¹", "Windows"),
        ("p20/LPT³.txt", "Windows"),
        ("p20/Com²", "Windows"),
        ("p20/evil.", "Windows"),
        ("p20/a\u{7}b", "control character"),
        ("p20/what?.txt", "Windows doesn't allow"),
        ("p20/a<b>.txt", "Windows doesn't allow"),
        ("p20/\"quoted\"", "Windows doesn't allow"),
        ("p20/a|b", "Windows doesn't allow"),
        ("p20/*", "Windows doesn't allow"),
        (MARKER, "RustGIS keeps"),
    ] {
        let outer = tempfile::tempdir().unwrap();
        let dir = outer.path().join("inner");
        fs::create_dir(&dir).unwrap();
        let mut entries = sample_entries();
        // After ordinary entries, so a reader writing as it goes would have started.
        entries.push(file(name, "evil"));
        let package = package_in(&dir, entries);
        refused(&package, Limits::default(), why);
        assert_eq!(names(outer.path()), ["inner"], "{name}: nothing outside the folder");
    }
}

#[test]
fn links_and_special_files_are_refused() {
    const UNIX: u32 = 0x8000;
    for attributes in [UNIX | (0o120_777 << 16), UNIX | (0o020_644 << 16), UNIX | (0o010_644 << 16), 0x400, 0x40] {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = sample_entries();
        entries.push(Entry { name: "p20/link".into(), data: Some(b"/etc/passwd".to_vec()), attributes: Some(attributes) });
        let package = package_in(dir.path(), entries);
        refused(&package, Limits::default(), "link or a special file");
    }
    // An ordinary file's and folder's attributes are no reason to refuse.
    let dir = tempfile::tempdir().unwrap();
    let mut entries = sample_entries();
    entries.push(Entry { name: "p20/plain.txt".into(), data: Some(b"x".to_vec()), attributes: Some(UNIX | (0o100_644 << 16) | 0x20) });
    entries.push(Entry { name: "p20/sub".into(), data: None, attributes: Some(UNIX | (0o040_755 << 16) | 0x10) });
    assert!(unpack(&package_in(dir.path(), entries)).is_ok());
}

#[test]
fn two_entries_on_one_file_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut entries = sample_entries();
    entries.push(file("p20/DEM.tif", "again, in other letters"));
    refused(&package_in(dir.path(), entries), Limits::default(), "same file as another");
}

#[test]
fn a_file_where_another_entry_needs_a_folder_is_refused_in_either_order() {
    let cases: [(Vec<Entry>, &str); 4] = [
        (vec![file("p20/data", "a file"), file("p20/data/inside.txt", "under it")], "inside a file another entry names"),
        (vec![file("p20/data/inside.txt", "under it"), file("p20/data", "a file")], "a folder another entry names or lies in"),
        (vec![folder("p20/data"), file("p20/Data", "a file")], "a folder another entry names or lies in"),
        (vec![file("p20/data", "a file"), folder("p20/DATA")], "names as a folder a file"),
    ];
    for (extra, words) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = sample_entries();
        entries.extend(extra);
        refused(&package_in(dir.path(), entries), Limits::default(), words);
    }
}

#[test]
fn past_the_entry_or_size_limit_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let package = package_in(dir.path(), sample_entries());
    let count = sample_entries().len();
    refused(&package, Limits { entries: count - 1, ..Limits::default() }, &format!("holds {count} entries"));
    let bytes: u64 = sample_entries().iter().map(|e| e.data.as_ref().map_or(0, |d| d.len() as u64)).sum();
    refused(&package, Limits { bytes: bytes - 1, ..Limits::default() }, &format!("unpacks to {bytes} bytes"));
    // At the limits exactly, it unpacks.
    assert!(unpack_within(&package, Limits { entries: count, bytes }).is_ok());
}

#[test]
fn a_damaged_or_foreign_package_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Sample.ppkx");

    fs::write(&package, "").unwrap();
    refused(&package, Limits::default(), "not an ArcGIS package");
    fs::write(&package, "PK\u{3}\u{4} a zip, or anything else, long enough for a header").unwrap();
    refused(&package, Limits::default(), "not an ArcGIS package");

    // A 7z archive, but not a package.
    fs::write(&package, archive(vec![file("readme.txt", "hello")])).unwrap();
    refused(&package, Limits::default(), "has no esriinfo/item.pkinfo");

    // A package of a kind RustGIS doesn't open, and descriptions that can't be read.
    for (pkinfo, words) in [
        (PKINFO_XML.replace("Project Package", "Geoprocessing Package"), "of type \"Geoprocessing Package\""),
        (PKINFO_XML.replace("Project Package", &"x".repeat(10_000)), &format!("of type \"{}…\"", "x".repeat(80))),
        (PKINFO_XML.replace("<name>Sample</name>", ""), "has no name"),
        (PKINFO_XML.replace("<version>3.1</version>", ""), "has no version"),
        ("<pkinfo><name>x".to_string(), "isn't XML"),
        ("<other/>".to_string(), "isn't a package description"),
    ] {
        let mut entries = sample_entries();
        entries[1] = file("esriinfo/item.pkinfo", pkinfo);
        fs::write(&package, archive(entries)).unwrap();
        refused(&package, Limits::default(), words);
    }

    // Damaged: cut short, and a byte changed in an entry's compressed data.
    let good = archive(sample_entries());
    fs::write(&package, &good[..good.len() / 2]).unwrap();
    refused(&package, Limits::default(), "damaged");
    let mut flipped = good.clone();
    let at = flipped.len() / 2;
    flipped[at] ^= 0xFF;
    fs::write(&package, &flipped).unwrap();
    refused(&package, Limits::default(), "damaged");
}

#[test]
fn a_description_with_a_byte_order_mark_and_other_case_reads() {
    let xml = format!("\u{feff}{}", PKINFO_XML.replace("<type>Project Package</type>", "<Type>map package</Type>"));
    let info = read_pkinfo("x", xml.as_bytes()).unwrap();
    assert_eq!(info.kind, "Map Package");
}

#[test]
fn a_cancelled_unpack_leaves_nothing_and_the_next_one_unpacks() {
    let dir = tempfile::tempdir().unwrap();
    let package = package_in(dir.path(), sample_entries());
    let probe = Counted::cancelling_after(1);
    {
        let _g = progress::install(Some(probe.clone() as Arc<dyn progress::Probe>));
        assert!(matches!(unpack(&package), Err(DataError::Cancelled)));
    }
    assert!(probe.total.load(std::sync::atomic::Ordering::Relaxed) > 0, "the bytes are counted");
    assert_eq!(names(dir.path()), ["Sample.ppkx"], "no folder, finished or not");
    let unpacked = unpack(&package).unwrap();
    assert!(!unpacked.reused);
    assert!(unpacked.folder.join("p20/dem.tif").is_file());
}

#[test]
fn a_description_after_a_large_entry_in_a_solid_block_reads_and_cancels() {
    let large = vec![7u8; 8 << 20];
    let solid = solid_archive(vec![("p20/large.bin", large.clone()), ("esriinfo/item.pkinfo", PKINFO_XML.into())]);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Sample.ppkx");
    fs::write(&package, &solid).unwrap();

    // Reaching the description decodes the 8 MiB before it, in pieces, each one asked about.
    let probe = Arc::new(Counted { after_checks: Some(3), ..Default::default() });
    {
        let _g = progress::install(Some(probe.clone() as Arc<dyn progress::Probe>));
        assert!(matches!(unpack(&package), Err(DataError::Cancelled)));
    }
    assert_eq!(probe.total.load(std::sync::atomic::Ordering::Relaxed), 0, "cancelled before the entries were written");
    assert_eq!(names(dir.path()), ["Sample.ppkx"]);

    let unpacked = unpack(&package).unwrap();
    assert_eq!(unpacked.info.name, "Sample");
    assert_eq!(fs::read(unpacked.folder.join("p20/large.bin")).unwrap(), large);
}

#[test]
fn a_folder_a_killed_unpack_left_is_removed_and_a_live_ones_kept() {
    let dir = tempfile::tempdir().unwrap();
    let package = package_in(dir.path(), sample_entries());
    // No process has the largest id; this one is running.
    let dead = dir.path().join(format!(".Sample.unpacking-{}-0", u32::MAX));
    let live = dir.path().join(format!(".Sample.unpacking-{}-7", std::process::id()));
    let other = dir.path().join(".Other.unpacking-4294967295-0");
    // Another running process: the one that started these tests.
    #[cfg(unix)]
    let parent = dir.path().join(format!(".Sample.unpacking-{}-0", std::os::unix::process::parent_id()));
    #[cfg(not(unix))]
    let parent = live.clone();
    for folder in [&dead, &live, &other, &parent] {
        fs::create_dir_all(folder.join("p20")).unwrap();
        fs::write(folder.join("p20/half.bin"), "half").unwrap();
    }
    unpack(&package).unwrap();
    assert!(!dead.exists(), "a dead process's unpack is removed");
    assert!(live.exists() && parent.exists(), "a running process's unpack is kept");
    assert!(other.exists(), "another package's is not this unpack's to remove");
}

#[test]
fn hostile_bytes_never_panic_or_leave_a_folder() {
    let good = archive(sample_entries());
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Sample.ppkx");
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for round in 0..200 {
        let mut bytes = good.clone();
        for _ in 0..1 + round % 4 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let at = (seed as usize) % bytes.len();
            bytes[at] = (seed >> 32) as u8;
        }
        fs::write(&package, &bytes).unwrap();
        if unpack(&package).is_ok() {
            fs::remove_dir_all(dir.path().join("Sample")).unwrap();
        }
        assert_eq!(names(dir.path()), ["Sample.ppkx"], "round {round}");
    }
}
