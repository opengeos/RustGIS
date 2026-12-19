//! `stac.addMosaic`: the GeoTIFF tiles a STAC ItemCollection lists, on this computer, as one raster
//! layer (#4543). The layer keeps the list's path and the asset taken, so a saved project opens it
//! again from them (`rustgis_data::raster::mosaic`). It runs as a background raster command: off the
//! window, with progress by tile and Cancel between tiles.

use serde_json::Value;

use super::ps;
use super::workflows::Work;
use crate::{CmdResult, CommandSpec as C, Session};

pub fn commands() -> Vec<C> {
    vec![
        C::new("stac.addMosaic", "Add Raster Mosaic", "Home › Add › Web Data › STAC Search", add_mosaic)
            .roles(&[])
            .effects(crate::policy::Effects::NONE.with(crate::policy::Effect::Files))
            .inputs(mosaic_inputs)
            .raster("Add Raster Mosaic", mosaic_work)
            .params(
                r#"{"path": a STAC ItemCollection (a .json file listing items whose assets are GeoTIFF files on this computer, as stac.download saves them), "asset"?: key (the asset taken from each item, default its "data" asset or else its first GeoTIFF), "name"?: text (default the list's file name), "ran"?: (internal: a raster the app has worked out)} → one raster layer of every tile, read at the detail a screen needs (the first listed winning where tiles overlap); zooming in doesn't read the tiles again at full detail. Tiles must be in one coordinate system and have the same bands; a tile that can't be read is named in a notice"#,
            ),
    ]
}

/// The most entries of a tile's folder [`mosaic_inputs`] looks through for sidecars.
#[cfg(not(target_arch = "wasm32"))]
const TILE_FOLDER_LISTED: usize = 10_000;
/// Cap on total path bytes carried into the policy plan so large mosaics fail closed instead of
/// exceeding the plan's byte budget.
#[cfg(not(target_arch = "wasm32"))]
const MAX_MOSAIC_PLACES_BYTES: usize = 32 * 1024;

/// Binds the STAC ItemCollection and every local GeoTIFF tile (and companion sidecars) it names
/// so protected-folder admission checks and the runtime open guard cover the tiles (#4795).
fn mosaic_inputs(_: &super::InputContext<'_>, p: &Value) -> Result<super::Inputs, String> {
    if p.get("asset").is_some_and(|v| !v.is_null() && !v.is_string()) {
        return Err("asset is text".into());
    }
    let given = |key: &str| ps(p, key).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let path = given("path").ok_or("path is a STAC ItemCollection: a .json file listing GeoTIFF tiles on this computer")?;
    let asset = given("asset");
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, asset);
        Ok(super::Inputs::layers(std::iter::empty()))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut inputs = super::Inputs::layers(std::iter::empty());
        let list_path = std::path::Path::new(&path);
        inputs.file_given = Some(list_path.to_path_buf());
        let Some(roots) = crate::policy::protected_roots() else {
            return Ok(inputs);
        };
        // Never open or read a list file that is itself inside (or linked into) a protected root.
        if rustgis_data::open_guard::in_root(list_path, &roots) != Some(false) || !list_path.is_file() {
            return Ok(inputs);
        }
        let Some(tile_paths) = rustgis_data::raster::mosaic::tile_places(list_path, asset.as_deref()) else {
            return Ok(inputs);
        };
        // Re-verify after reading in case a parent directory was swapped into a protected root.
        if rustgis_data::open_guard::in_root(list_path, &roots) != Some(false) {
            return Ok(inputs);
        }
        match collect_mosaic_places(list_path, &tile_paths, &roots) {
            Ok(places) => inputs.file_places = Some(places),
            Err(unlisted) => inputs.unlisted = unlisted,
        }
        Ok(inputs)
    }
}

/// Lists the mosaic list file, each unique local tile it names, and companion files beside tiles
/// outside protected roots. Deduplicates tiles and collected paths eagerly while enforcing
/// [`MAX_MOSAIC_PLACES_BYTES`] before retaining additional paths, and verifies each directory is
/// outside protected roots before calling `read_dir` (#4795).
#[cfg(not(target_arch = "wasm32"))]
fn collect_mosaic_places(
    list_path: &std::path::Path,
    tile_paths: &[std::path::PathBuf],
    roots: &[std::path::PathBuf],
) -> Result<Vec<std::path::PathBuf>, super::Unlisted> {
    use super::Unlisted::{LargeFolder, Unknown};
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};

    let folded = |name: &str| name.chars().flat_map(char::to_lowercase).collect::<String>();
    let mut seen_tiles: HashSet<&Path> = HashSet::new();
    let mut seen_places: HashSet<PathBuf> = HashSet::new();
    let mut places: Vec<PathBuf> = Vec::new();
    let mut total_bytes = 0usize;
    let mut push_place = |path: PathBuf| -> Result<(), super::Unlisted> {
        if !seen_places.insert(path.clone()) {
            return Ok(());
        }
        total_bytes = total_bytes.saturating_add(path.to_string_lossy().len());
        if total_bytes > MAX_MOSAIC_PLACES_BYTES {
            return Err(Unknown);
        }
        places.push(path);
        Ok(())
    };
    push_place(list_path.to_path_buf())?;
    let mut dir_cache: HashMap<PathBuf, Vec<(String, PathBuf)>> = HashMap::new();
    for tile in tile_paths {
        if !seen_tiles.insert(tile.as_path()) {
            continue;
        }
        push_place(tile.clone())?;
        // Never enumerate a protected or unresolved folder; `held_place` will hold the tile itself.
        if rustgis_data::open_guard::in_root(tile, roots) != Some(false) || !tile.is_file() {
            continue;
        }
        let Some(stem) = tile.file_stem() else {
            return Err(Unknown);
        };
        let stem = folded(&format!("{}.", stem.to_string_lossy()));
        let dir = tile.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if rustgis_data::open_guard::in_root(dir, roots) != Some(false) {
            continue;
        }
        let entries = match dir_cache.entry(dir.to_path_buf()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let mut listed = Vec::new();
                for (count, entry) in std::fs::read_dir(dir).map_err(|_| Unknown)?.enumerate() {
                    if count >= TILE_FOLDER_LISTED {
                        if rustgis_data::open_guard::in_root(dir, roots) != Some(false) {
                            return Err(Unknown);
                        }
                        return Err(LargeFolder(std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())));
                    }
                    let name = entry.map_err(|_| Unknown)?.file_name();
                    listed.push((folded(&name.to_string_lossy()), dir.join(name)));
                }
                slot.insert(listed)
            }
        };
        for (name, full) in entries.iter() {
            if name.starts_with(&stem) {
                push_place(full.clone())?;
            }
        }
    }
    places.sort();
    Ok(places)
}

/// `stac.addMosaic`, the raster [`mosaic_work`] makes: on its caller's thread, with what the app has
/// worked out when it is given.
fn add_mosaic(s: &mut Session, p: &Value) -> CmdResult {
    super::workflows::made_or_ran(s, p, "stac.addMosaic")
}

/// What `stac.addMosaic` reads of the session (nothing), and the work that reads the list and its
/// tiles and makes the layer.
pub(crate) fn mosaic_work(_: &Session, p: &Value) -> Result<Work, String> {
    if let Some(key) = ["asset", "name"].into_iter().find(|k| p.get(*k).is_some_and(|v| !v.is_null() && !v.is_string())) {
        return Err(format!("{key} is text"));
    }
    let given = |key: &str| ps(p, key).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let path = given("path").ok_or("path is a STAC ItemCollection: a .json file listing GeoTIFF tiles on this computer")?;
    let asset = given("asset");
    let name = given("name").map(|n| super::within("name", "the layer's name", &n, 200)).transpose()?;
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, asset, name);
        Err("the web app can't read tile files on this computer; add the mosaic in the desktop app".into())
    }
    #[cfg(not(target_arch = "wasm32"))]
    Ok(Box::new(move || {
        rustgis_data::progress::check().map_err(|e| e.to_string())?;
        // Absolute, as a raster file's path is kept, so a project saved elsewhere finds the list.
        let path = std::path::absolute(&path).map(|p| p.display().to_string()).unwrap_or(path);
        let mut raster =
            rustgis_data::raster::read_path_with(std::path::Path::new(&path), asset.as_deref(), None).map_err(|e| e.with_context(&path))?;
        if let Some(name) = name {
            raster.name = name;
        }
        let tiles = raster.overview;
        let layer_name = raster.name.clone();
        let mut layer = rustgis_map::RasterLayer::from_path(raster, path);
        layer.subdataset = asset;
        let answer = serde_json::json!({"overview": tiles});
        Ok(super::workflows::made_layer(layer_name, layer, Some(answer), None))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::cmd::InputSource;
    use serde_json::json;

    #[test]
    fn the_list_is_required() {
        let s = Session::new(crate::Project::default());
        assert!(mosaic_work(&s, &json!({})).err().is_some_and(|e| e.contains("path is a STAC ItemCollection")));
        assert!(mosaic_work(&s, &json!({"path": "   "})).is_err());
    }

    /// `mosaic_inputs` carries the list, every local tile it selects for the requested asset, and
    /// each tile's companion sidecars into `file_places`, and fails closed (`file_places = None`)
    /// when the list cannot be read or parsed (#4795).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn mosaic_inputs_binds_local_tiles_and_sidecars_and_fails_closed() {
        let dir = std::env::temp_dir().join(format!("rustgis-stac-mosaic-inputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tiles_dir = dir.join("tiles");
        std::fs::create_dir_all(&tiles_dir).unwrap();
        let tile_a = tiles_dir.join("a.tif");
        let tile_a_pam = tiles_dir.join("a.tif.aux.xml");
        let tile_nir = tiles_dir.join("nir.tif");
        std::fs::write(&tile_a, b"not-parsed-here").unwrap();
        std::fs::write(&tile_a_pam, b"<PAMDataset/>").unwrap();
        std::fs::write(&tile_nir, b"not-parsed-here").unwrap();
        let list = dir.join("area.json");
        let doc = json!({
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "id": "a",
                    "assets": {
                        "data": {"href": "tiles/a.tif"},
                        "nir": {"href": "tiles/nir.tif"}
                    }
                },
                {
                    "type": "Feature",
                    "id": "web",
                    "assets": {"data": {"href": "https://example.org/w.tif"}}
                }
            ]
        });
        std::fs::write(&list, doc.to_string()).unwrap();

        let s = Session::new(crate::Project::default());
        let ctx = s.input_context();
        let default_inputs = mosaic_inputs(&ctx, &json!({"path": list})).unwrap();
        assert_eq!(default_inputs.file_given.as_deref(), Some(list.as_path()));
        let places = default_inputs.file_places.expect("default asset binds list, tile, and sidecar");
        assert!(places.contains(&list), "{places:?}");
        assert!(places.contains(&dir.join("tiles/a.tif")), "{places:?}");
        assert!(places.contains(&tile_a_pam), "{places:?}");
        assert!(!places.contains(&dir.join("tiles/nir.tif")), "unselected asset is not bound: {places:?}");

        let nir_inputs = mosaic_inputs(&ctx, &json!({"path": list, "asset": "nir"})).unwrap();
        let nir_places = nir_inputs.file_places.expect("named asset binds its tile");
        assert!(nir_places.contains(&dir.join("tiles/nir.tif")), "{nir_places:?}");
        assert!(!nir_places.contains(&dir.join("tiles/a.tif")), "{nir_places:?}");

        let junk = dir.join("junk.json");
        std::fs::write(&junk, "not json").unwrap();
        let bad_inputs = mosaic_inputs(&ctx, &json!({"path": junk})).unwrap();
        assert_eq!(bad_inputs.file_given.as_deref(), Some(junk.as_path()));
        assert!(bad_inputs.file_places.is_none(), "unreadable list fails closed");

        let missing = dir.join("missing.json");
        let absent_inputs = mosaic_inputs(&ctx, &json!({"path": missing})).unwrap();
        assert_eq!(absent_inputs.file_given.as_deref(), Some(missing.as_path()));
        assert!(absent_inputs.file_places.is_none(), "missing list fails closed");

        assert!(mosaic_inputs(&ctx, &json!({"path": list, "asset": 5})).is_err());
        assert!(mosaic_inputs(&ctx, &json!({})).is_err());

        // Repeated identical tile hrefs are deduplicated eagerly without blowing the byte budget.
        let repeated: Vec<Value> =
            (0..200).map(|i| json!({"type": "Feature", "id": format!("dup-{i}"), "assets": {"data": {"href": "tiles/a.tif"}}})).collect();
        let dup_list = dir.join("dups.json");
        std::fs::write(&dup_list, json!({"type": "FeatureCollection", "features": repeated}).to_string()).unwrap();
        let dup_places = mosaic_inputs(&ctx, &json!({"path": dup_list})).unwrap().file_places.expect("duplicates bounded");
        assert_eq!(dup_places.len(), 3, "list + single unique tile + sidecar: {dup_places:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
