//! ArcGIS packages opened by Add Data (#4159): a project package (`.ppkx`), map package
//! (`.mpkx`) or layer package (`.lpkx`), or ArcMap's `.mpk` and `.lpk`, is unpacked to a folder of
//! its own in the packages folder ([`Session::packages_folder`], reused when it is there already)
//! and the datasets it holds are added: those in `commondata/` and in its newest version folder
//! ([`rustgis_data::package::contents`]). Each is named by its path inside the package
//! (`p30/chile.gdb`), and a layer of one by that path and its own name (`p30/chile.gdb/roads`),
//! as `info.fileLayers` lists them and Add Data's `"layer"` takes them.
//!
//! What the package holds that isn't data (its project, maps and layers, toolboxes and styles) is
//! said with its loss code; its older version folders, copies of the same data, are said too.
//!
//! In the desktop app the unpack and the datasets' reads run on Add Data's read thread
//! ([`ahead`]), with progress and Cancel. Native only: the browser has no folder to unpack to.

use std::path::{Path, PathBuf};

use rustgis_data::package::{self, Contents, LeftOut, Unpacked};
use serde_json::{Value, json};

use super::ps;
use crate::{CmdResult, Session};

const NAME: &str = "Add Data";

/// The most datasets of a package an error names.
const MAX_NAMED: usize = 12;

/// Whether `path` names an ArcGIS package (by its extension, in any case).
pub(crate) fn is_package(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| rustgis_data::formats::esri_package(&e.to_ascii_lowercase()).is_some())
}

/// A package unpacked, with what it holds and the datasets Add Data opens from it.
struct Opened {
    unpacked: Unpacked,
    contents: Contents,
    members: Vec<Member>,
}

/// One dataset to add: Add Data's parameters for it, and its read when one was made ahead (and
/// for a file geodatabase, its feature classes and tables read ahead too).
struct Member {
    item: String,
    params: Value,
    ready: Option<super::reads::Ready>,
    geodatabase: Option<rustgis_data::Result<rustgis_data::filegdb::Read>>,
}

/// What [`ahead`] read: the package opened, or why not. The unpacking folders that couldn't be
/// removed meanwhile wait to be said, whether or not the read lands
/// ([`Session::say_packages_left_behind`]).
pub(crate) struct PackageRead {
    opened: Result<Opened, String>,
}

/// The key a package's read is placed under: the whole call, as `"layer"` picks what it reads.
fn key(p: &Value) -> String {
    format!("package:{p}")
}

/// The packages folder for `s`, or why there is none.
fn folder(s: &Session, path: &str) -> Result<PathBuf, String> {
    s.packages_folder().ok_or_else(|| {
        format!(
            "{path}: there is no folder to unpack packages to (no documents folder); name one with {}",
            rustgis_data::dirs::PACKAGES_ENV
        )
    })
}

/// An item's path inside the package, with `/` between its parts on every system.
fn item_name(item: &Path) -> String {
    item.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// Whether the dataset at `item` can hold several layers, one picked by its name (`"layer"`): a
/// geodatabase, a GeoPackage, a spreadsheet, a database, a file of a format with layers (GPX, KML,
/// a drawing) or a raster read through GDAL (its subdatasets).
fn holds_layers(item: &Path) -> bool {
    let name = item.to_string_lossy().to_ascii_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    ext == "gdb"
        || matches!(ext, "gpkg" | "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" | "duckdb" | "ddb" | "dwg" | "osm" | "tab" | "gmt")
        || rustgis_data::formats::by_extension(ext).is_some_and(|f| f.multi_layer_name)
        || rustgis_data::raster::gdal::is_gdal_raster_name(&name)
}

/// Unpacks the package at `path` into `packages` and picks what `p` asks for: the dataset or layer
/// `"layer"` names, or every dataset.
fn open(path: &str, packages: &Path, p: &Value) -> Result<Opened, String> {
    let unpacked = package::unpack_within(Path::new(path), packages, package::Limits::default()).map_err(|e| e.to_string())?;
    let contents = package::contents(&unpacked.folder);
    let shown = Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    let names: Vec<String> = contents.items.iter().map(|item| item_name(item)).collect();
    if names.is_empty() {
        return Err(if unpacked.reused {
            // Its datasets removed from the folder since: unpacked again once the folder is gone.
            format!(
                "{shown}: the folder it was unpacked to, {}, holds none of its data now; remove that folder to unpack the package again",
                unpacked.folder.display()
            )
        } else {
            format!("{shown}: the package holds no data RustGIS opens")
        });
    }
    // What each dataset is given: Add Data's own parameters but for the package's path and pick.
    let given = |item: &Path, layer: Option<&str>| {
        let mut q = p.clone();
        if let Some(q) = q.as_object_mut() {
            q.remove("name");
            q.remove("layer");
            q.insert("path".into(), json!(unpacked.folder.join(item).display().to_string()));
            if let Some(layer) = layer {
                q.insert("layer".into(), json!(layer));
            }
        }
        q
    };
    let members = match ps(p, "layer").map(|l| l.trim().replace('\\', "/")).filter(|l| !l.is_empty()) {
        None => contents
            .items
            .iter()
            .zip(&names)
            .map(|(item, name)| Member { item: name.clone(), params: given(item, None), ready: None, geodatabase: None })
            .collect(),
        Some(want) => {
            // Part by part, without regard to case: a dataset's parts, then what is left (its
            // layer, as the dataset names it).
            let parts: Vec<&str> = want.split('/').collect();
            let found = contents.items.iter().zip(&names).find_map(|(item, name)| {
                let own: Vec<&str> = name.split('/').collect();
                let same = own.len() <= parts.len() && own.iter().zip(&parts).all(|(a, b)| a.to_lowercase() == b.to_lowercase());
                same.then(|| (item, name, parts.get(own.len()..).map(|rest| rest.join("/")).filter(|rest| !rest.is_empty())))
            });
            // What is left names a layer only of a dataset that holds several: of another (a
            // GeoJSON), whose reader would pass it over, it names nothing.
            let found = found.filter(|(item, _, layer)| layer.is_none() || holds_layers(item));
            let Some((item, name, layer)) = found else {
                let mut listed = names.iter().take(MAX_NAMED).cloned().collect::<Vec<_>>().join(", ");
                if names.len() > MAX_NAMED {
                    listed.push_str(", …");
                }
                return Err(format!("{shown}: no layer '{want}' in the package (it holds: {listed})"));
            };
            vec![Member { item: name.clone(), params: given(item, layer.as_deref()), ready: None, geodatabase: None }]
        }
    };
    Ok(Opened { unpacked, contents, members })
}

#[cfg(test)]
thread_local! {
    /// The memory [`within_memory`] plans for on this thread, instead of the computer's.
    static PLANNED: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// The memory a package's datasets may take, all read ahead before the first lands: what RustGIS
/// plans for a job now ([`rustgis_data::memory::share`]), `None` when it isn't known.
fn planned() -> Option<u64> {
    #[cfg(test)]
    if let Some(planned) = PLANNED.with(std::cell::Cell::get) {
        return Some(planned);
    }
    use rustgis_data::memory;
    memory::share(memory::physical(), memory::held(), memory::available())
}

/// The bytes the dataset at `path` takes on disk: a folder's files (a geodatabase's), or the file
/// with those of its name beside it (a Shapefile's `.dbf`).
fn disk_bytes(path: &Path) -> u64 {
    let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| if m.is_file() { m.len() } else { 0 });
    let in_folder = |folder: &Path, keep: &dyn Fn(&Path) -> bool| {
        std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| keep(p)).map(|p| len(&p)).sum()
    };
    if path.is_dir() {
        return in_folder(path, &|_| true);
    }
    let stem = path.file_stem().map(|s| s.to_ascii_lowercase());
    match path.parent() {
        Some(folder) => in_folder(folder, &|p: &Path| p.file_stem().map(|s| s.to_ascii_lowercase()) == stem),
        None => len(path),
    }
}

/// `opened`, or a refusal when its datasets, read ahead together before any lands, would take
/// more than the memory planned for ([`planned`]): their size on disk, which a layer's features
/// take at least once read. One dataset is read by itself, as Add Data reads any file.
fn within_memory(path: &str, opened: Opened) -> Result<Opened, String> {
    if opened.members.len() < 2 {
        return Ok(opened);
    }
    let bytes: u64 = opened.members.iter().filter_map(|m| ps(&m.params, "path")).map(|p| disk_bytes(Path::new(p))).sum();
    match planned() {
        Some(room) if bytes > room => {
            let shown = Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
            Err(format!(
                "{shown}: its {} datasets take {} on disk, more than the {} of memory RustGIS plans for reading them together; add them one at a time by name with \"layer\" (Add Data's layer picker lists them)",
                opened.members.len(),
                crate::grids::size_text(bytes),
                crate::grids::size_text(room)
            ))
        }
        _ => Ok(opened),
    }
}

/// Add Data's read of a package, made on its read thread: the package unpacked (or its folder
/// found), and each dataset's own read made after it, as Add Data makes it for that file. The
/// command takes it ([`add`]); the unpack's progress and Cancel are the read's.
pub(crate) fn ahead(s: &Session, p: &Value, preview: bool) -> Option<super::reads::ReadWork> {
    let path = ps(p, "path")?.to_string();
    let packages = folder(s, &path).ok()?;
    let p = p.clone();
    Some(super::reads::ahead(NAME, key(&p), move || {
        let opened = open(&path, &packages, &p).and_then(|opened| within_memory(&path, opened)).and_then(|mut opened| {
            for member in &mut opened.members {
                // Cancel looked at between datasets too, which a reader may not.
                rustgis_data::progress::check().map_err(|e| e.to_string())?;
                // A dataset's read that fails gives its failure to the command, as Add Data's own.
                member.ready = super::layer::add_data_ahead(&member.params, preview).and_then(|work| work.run_here().ok());
                // A geodatabase's feature classes and tables too, which Add Data reads as it adds
                // them when the geodatabase is added by itself: here on the read thread, Cancel
                // looked at row by row.
                if let Some(gdb) = ps(&member.params, "path").filter(|path| rustgis_data::filegdb::is_geodatabase(Path::new(path))) {
                    let layer = ps(&member.params, "layer").map(str::trim).filter(|l| !l.is_empty());
                    member.geodatabase = Some(rustgis_data::filegdb::read_dir(Path::new(gdb), layer));
                }
            }
            Ok(opened)
        });
        PackageRead { opened }
    }))
}

/// Add Data of a package: unpacks it (or takes the read made ahead) and adds the datasets it
/// holds, or the one `"layer"` names, saying what it left out.
pub(crate) fn add(s: &mut Session, p: &Value) -> CmdResult {
    let path = super::layer::s_req(p, "path")?;
    let read = match super::reads::take::<PackageRead>(s, &key(p)) {
        Some(read) => read,
        None => PackageRead { opened: folder(s, path).and_then(|packages| open(path, &packages, p)) },
    };
    s.say_packages_left_behind();
    let Opened { unpacked, contents, members } = read.opened?;
    let shown = Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    let mut added = Vec::new();
    let mut layers = Vec::new();
    let mut failed = Vec::new();
    for Member { item, params, ready, geodatabase } in members {
        let add = |s: &mut Session| match (geodatabase, ps(&params, "path")) {
            (Some(read), Some(gdb)) => {
                // As Add Data checks the geodatabase it reads itself.
                super::layer::add_data_checks(s, &params, gdb)?;
                super::layer::add_geodatabase_with(s, &params, gdb, Some(read))
            }
            _ => super::layer::add_data_file(s, &params),
        };
        match super::reads::placing(s, ready, add) {
            Ok(result) => {
                match result.get("layers").and_then(Value::as_array) {
                    Some(names) => layers.extend(names.iter().cloned()),
                    None => layers.extend(result.get("layer").cloned()),
                }
                added.push(json!({"item": item, "result": result}));
            }
            Err(e) => failed.push((item, e)),
        }
    }
    if added.is_empty() {
        let (item, e) = failed.into_iter().next().unwrap_or_default();
        return Err(if item.is_empty() { format!("{shown}: nothing was added") } else { format!("{shown}: {item}: {e}") });
    }
    // Said once a session for each package, however many of its layers are added; a failed add
    // withdraws what it said, so it is said by one that succeeds.
    if s.packages_said.insert(unpacked.folder.clone()) {
        say_contents(s, &shown, &contents);
    }
    if let Some((item, e)) = failed.first() {
        let text = if failed.len() == 1 {
            format!("{shown}: {item} wasn't added: {e}")
        } else {
            format!("{shown}: {} of its datasets weren't added; the first, {item}: {e}", failed.len())
        };
        s.notify_loss(rustgis_data::loss::LossCode::DroppedFeature, text.into());
    }
    Ok(json!({
        "layer": layers.first(),
        "layers": layers,
        "added": added,
        "package": {
            "folder": unpacked.folder.display().to_string(),
            "name": unpacked.info.name,
            "kind": unpacked.info.kind,
            "arcgis": unpacked.info.version,
            "reused": unpacked.reused,
            "version": contents.version,
        },
    }))
}

/// Says which version folder a package's data was taken from when it holds others, and what it
/// holds that isn't added: one notice for each loss code, with the count of each kind under it
/// (`1 toolbox and 2 styles`). Said again by a listing
/// (`info.fileLayers`), which a picker runs in a session of its own.
fn say_contents(s: &mut Session, shown: &str, contents: &Contents) {
    if let (Some(version), false) = (&contents.version, contents.other_versions.is_empty()) {
        s.notify(
            format!(
                "{shown}: its data was taken from its newest version folder, {version}; {} left out (copies saved for older ArcGIS versions)",
                contents.other_versions.join(", ")
            ),
            false,
        );
    }
    // One notice for each code, saying each kind under it with its count.
    use rustgis_data::loss::LossCode;
    let mut said: Vec<(LossCode, Vec<String>)> = Vec::new();
    for (kind, n) in &contents.left_out {
        let one = *n == 1;
        let (code, what) = match kind {
            LeftOut::Document => (
                LossCode::DroppedPackageDocument,
                if one {
                    "ArcGIS project, map or layer file (.aprx, .mapx, .lyrx…)"
                } else {
                    "ArcGIS project, map or layer files (.aprx, .mapx, .lyrx…)"
                },
            ),
            LeftOut::Toolbox => (LossCode::DroppedPackageItem, if one { "toolbox" } else { "toolboxes" }),
            LeftOut::Style => (LossCode::DroppedPackageItem, if one { "style" } else { "styles" }),
            LeftOut::Outside => (
                LossCode::DroppedPackageData,
                if one {
                    "dataset outside its commondata and newest version folders"
                } else {
                    "datasets outside its commondata and newest version folders"
                },
            ),
            LeftOut::TooDeep => (
                LossCode::DroppedPackageData,
                if one { "folder nested too deep to look through" } else { "folders nested too deep to look through" },
            ),
            LeftOut::Unreadable => (
                LossCode::DroppedPackageData,
                if one { "folder or file that couldn't be read" } else { "folders or files that couldn't be read" },
            ),
        };
        let part = format!("{n} {what}");
        match said.iter_mut().find(|(c, _)| *c == code) {
            Some((_, parts)) => parts.push(part),
            None => said.push((code, vec![part])),
        }
    }
    for (code, parts) in said {
        let listed = match parts.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => parts.concat(),
        };
        let after = if code == LossCode::DroppedPackageData {
            "add what they hold by itself from the folder the package was unpacked to"
        } else {
            "its data is added without them"
        };
        s.notify_loss(code, format!("{shown}: {listed} left out; {after}").into());
    }
}

/// Says the unpacking folders that couldn't be removed (the first few, and how many in all),
/// which take room until someone does. Said as what is on the disk, which a command rolled back
/// doesn't take back.
pub(crate) fn say_unremoved(s: &mut Session, (named, total): &(Vec<PathBuf>, usize)) {
    if let Some(first) = named.first() {
        let more = if *total > 1 { format!(" and {} more", total - 1) } else { String::new() };
        s.notify_written(format!(
            "A folder left from unpacking a package couldn't be removed: {}{more}; remove it to free its room",
            first.display()
        ));
    }
}

/// `info.fileLayers` of a package: unpacks it (or finds its folder) and lists its datasets, a
/// file holding several layers by each of them (`p30/chile.gdb/roads`).
pub(crate) fn list(s: &mut Session, p: &Value) -> CmdResult {
    let path = super::layer::s_req(p, "path")?;
    let packages = folder(s, path)?;
    let opened = open(path, &packages, &json!({"path": path}));
    s.say_packages_left_behind();
    let Opened { contents, unpacked, .. } = opened?;
    let shown = Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    say_contents(s, &shown, &contents);
    let mut layers = Vec::new();
    let mut rasters = Vec::new();
    for item in &contents.items {
        let name = item_name(item);
        let listing = super::layer::listed_layers(s, &json!({"path": unpacked.folder.join(item).display().to_string()}));
        let own: Vec<String> = listing
            .as_ref()
            .ok()
            .and_then(|v| v.get("layers").and_then(Value::as_array))
            .map(|names| names.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        if own.len() > 1 {
            layers.extend(own.iter().map(|layer| format!("{name}/{layer}")));
            let own_rasters = listing.as_ref().ok().and_then(|v| v.get("rasters").and_then(Value::as_array)).into_iter().flatten();
            rasters.extend(own_rasters.filter_map(Value::as_str).map(|r| format!("{name}/{r}")));
        } else {
            layers.push(name);
        }
    }
    let mut out = json!({"count": layers.len(), "layers": layers, "folder": unpacked.folder.display().to_string()});
    if !rasters.is_empty() {
        out["rasters"] = json!(rasters);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package of a GeoJSON and a geodatabase (damaged: a catalog of junk), written to `dir`.
    fn package(dir: &Path) -> PathBuf {
        use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};
        let mut w = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
        w.set_content_methods(vec![EncoderMethod::LZMA.into()]);
        let towns = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#;
        for (name, text) in [
            ("esriinfo/item.pkinfo", "<pkinfo><name>T</name><version>3.1</version><type>Map Package</type></pkinfo>"),
            ("p30/towns.geojson", towns),
            ("p30/data.gdb/a00000001.gdbtable", "not a table"),
            ("p30/data.gdb/a00000001.gdbtablx", "not an index"),
        ] {
            w.push_archive_entry(ArchiveEntry::new_file(name), Some(std::io::Cursor::new(text.as_bytes().to_vec()))).unwrap();
        }
        let path = dir.join("T.mpkx");
        std::fs::write(&path, w.finish().unwrap().into_inner()).unwrap();
        path
    }

    /// A package's geodatabase is read on the read thread with its other datasets, not in the
    /// command (which adds what was read, and says what failed).
    #[test]
    fn a_package_s_geodatabase_is_read_ahead() {
        struct Dir(PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = Dir(std::env::temp_dir().join(format!("rustgis-package-gdb-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let path = package(&dir.0);
        let mut s = Session::new(crate::Project::default());
        s.set_packages_folder(Some(dir.0.join("Packages")));
        let p = json!({"path": path.display().to_string()});
        let ready = ahead(&s, &p, true).unwrap().run_here().unwrap();
        let read = ready.value.downcast_ref::<PackageRead>().unwrap();
        let members = &read.opened.as_ref().unwrap().members;
        let gdb = members.iter().find(|m| m.item == "p30/data.gdb").unwrap();
        assert!(gdb.geodatabase.as_ref().is_some_and(Result::is_err), "read ahead, and failed there");
        assert!(members.iter().find(|m| m.item == "p30/towns.geojson").unwrap().geodatabase.is_none());
        let mark = s.notice_mark();
        let result = super::super::reads::placing(&mut s, Some(ready), |s| add(s, &p)).unwrap();
        assert_eq!(result["layers"].as_array().map(Vec::len), Some(1), "the GeoJSON added");
        assert!(
            s.notices_since(mark).iter().any(|n| n.text.contains("p30/data.gdb wasn't added") && n.loss().is_some()),
            "{:?}",
            s.notices_since(mark)
        );
    }

    #[test]
    fn a_package_s_geodatabase_read_ahead_is_checked_as_add_data_checks_one() {
        let dir = std::env::temp_dir().join(format!("rustgis-package-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = package(&dir);
        let mut s = Session::new(crate::Project::default());
        s.set_packages_folder(Some(dir.join("Packages")));
        let p = json!({"path": path.display().to_string(), "layer": "p30/data.gdb", "fields": ["x"]});
        let ready = ahead(&s, &p, true).unwrap().run_here().unwrap();
        let error = super::super::reads::placing(&mut s, Some(ready), |s| add(s, &p)).unwrap_err();
        assert!(error.contains(super::super::layer::ONLY_PARQUET_TABLES), "{error}");
        assert!(s.map().layers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_package_too_large_to_read_together_is_refused_with_a_way_out() {
        let dir = std::env::temp_dir().join(format!("rustgis-package-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = package(&dir);
        let mut s = Session::new(crate::Project::default());
        s.set_packages_folder(Some(dir.join("Packages")));
        let p = json!({"path": path.display().to_string()});
        PLANNED.with(|planned| planned.set(Some(16)));
        let ready = ahead(&s, &p, true).unwrap().run_here().unwrap();
        let read = ready.value.downcast_ref::<PackageRead>().unwrap();
        let error = read.opened.as_ref().err().unwrap();
        assert!(error.contains("its 2 datasets take") && error.contains("add them one at a time by name with \"layer\""), "{error}");
        // One of them, by name, is read.
        let one = json!({"path": path.display().to_string(), "layer": "p30/towns.geojson"});
        let ready = ahead(&s, &one, true).unwrap().run_here().unwrap();
        assert!(ready.value.downcast_ref::<PackageRead>().unwrap().opened.is_ok());
        PLANNED.with(|planned| planned.set(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_folder_left_behind_is_counted() {
        let mut s = Session::new(crate::Project::default());
        let named: Vec<PathBuf> = (0..16).map(|i| PathBuf::from(format!("/p/.x.unpacking-1-{i}"))).collect();
        let mark = s.notice_mark();
        say_unremoved(&mut s, &(named, 40));
        assert!(s.notices_since(mark).iter().any(|n| n.text.contains("/p/.x.unpacking-1-0 and 39 more")), "{:?}", s.notices_since(mark));
    }

    #[test]
    fn a_folder_left_behind_is_said_through_a_command_rolled_back() {
        let mut s = Session::new(crate::Project::default());
        let mark = s.notice_mark();
        let failed = s.guarded("Add Data", true, |s| {
            say_unremoved(s, &(vec![PathBuf::from("/p/.x.unpacking-1-0")], 1));
            Err("cancelled".into())
        });
        assert!(failed.is_err());
        assert!(s.notices_since(mark).iter().any(|n| n.text.contains("/p/.x.unpacking-1-0;")), "{:?}", s.notices_since(mark));
    }
}
