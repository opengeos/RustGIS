//! `stac.download`: one asset of each of several STAC items, saved to a folder (#4543). It runs as
//! an export: off the window, with progress by file and Cancel between files and between the chunks
//! of one. Each file is written to disk as it arrives, so none is held in memory and one may be as
//! large as `MAX_FILE`. With `list` it also writes a STAC ItemCollection of what it saved beside the
//! files, which `stac.addMosaic` reads as one layer.

use serde_json::Value;

use super::exports::Work;
use crate::{CommandSpec as C, Session};

pub fn commands() -> Vec<C> {
    vec![
        C::new("stac.download", "Download STAC Assets", "Home › Add › Web Data › STAC Search", |s, p| super::exports::write_here(s, p, "stac.download"))
            .roles(&[])
            .effects(crate::policy::Effects::NONE.with(crate::policy::Effect::Network).with(crate::policy::Effect::Files))
            .export("Download STAC Assets", download_work)
            .opens(open_login)
            .view()
            .params(
                r#"{"items": [STAC items as stac.search returns them, or {"url": an item's address}, each with its own "asset"?: key], "asset"?: key for those without one (default: each item's, as stac.addAsset picks it), "folder": where the files are saved (made when missing; a file already downloaded there from the same address is kept and not fetched again), "list"?: a .json file name in the folder (a STAC ItemCollection of the items saved, naming their files, for stac.addMosaic; replaces an earlier list of that name, and is refused if the name holds anything else), "connection"?: "as service.add: the saved web-service connection whose login the items and files at its own address are read with (others are read without it; none is sent when it is left out)", "anonymous"?: bool (read without any saved login or implicit credentials)}"#,
            ),
    ]
}

#[cfg(target_arch = "wasm32")]
fn download_work(_: &Session, _: &Value) -> Result<Work, String> {
    Err("the web app can't save to a folder; download STAC assets in the desktop app".into())
}

/// The web app saves nothing: its work says so.
#[cfg(target_arch = "wasm32")]
fn open_login(_: &mut Session, _: &Value) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop::{download_work, open_login};

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use rustgis_data::loss::{LossCode, Note, Notes};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    use super::super::exports::Wrote;
    use super::*;
    use crate::cmd::{b, ps};
    use crate::render::rustgis_tiles::address::Reach;
    use crate::render::rustgis_tiles::{cache, logins, stac};
    use crate::service_logins::Carried;

    /// The most bytes one file may have. It goes to disk as it arrives, so the limit is not memory's.
    const MAX_FILE: u64 = 16 << 30;
    const _: () = assert!(MAX_FILE > cache::MAX_DOWNLOAD as u64);
    /// The most items one download takes.
    const MAX_ITEMS: usize = 500;
    /// How long one file may take.
    const FILE_WAIT: Duration = Duration::from_secs(1800);
    /// The failed files a notice names, the rest counted.
    const NAMED: usize = 3;
    /// The most bytes of a file name before its digest and extension: file systems limit bytes.
    const MAX_NAME: usize = 150;

    /// The saved connection `connection` names, by its id: none when it is left out, null or blank.
    fn connection_key(p: &Value) -> Result<Option<&str>, String> {
        match p.get("connection") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(id)) if id.trim().is_empty() => Ok(None),
            Some(Value::String(id)) => Ok(Some(id.as_str())),
            Some(_) => Err(crate::service_logins::CONNECTION_TEXT.into()),
        }
    }

    const NOT_BOTH: &str =
        "connection and an anonymous read can't both be given: an anonymous read (`anonymous`, or a plugin's) sends no login";

    /// Validated `stac.download` parameters shared by `open_login` and `download_work` so an
    /// invalid start is refused before any remembered login is opened.
    struct Parsed<'a> {
        items: &'a [Value],
        folder: PathBuf,
        asset: Option<String>,
        list: Option<String>,
        anonymous: bool,
        connection: Option<&'a str>,
    }

    fn parse_params<'a>(s: &Session, p: &'a Value) -> Result<Parsed<'a>, String> {
        if s.downloads_files() {
            return Err("the web app can't save to a folder; download STAC assets in the desktop app".into());
        }
        let items =
            p.get("items").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or("give items (STAC items, or their addresses)")?;
        if items.len() > MAX_ITEMS {
            return Err(format!("{} items are more than one download takes ({MAX_ITEMS}): narrow the choice", items.len()));
        }
        let folder = ps(p, "folder").map(str::trim).filter(|f| !f.is_empty()).ok_or("give folder (where the files are saved)")?;
        let folder = PathBuf::from(folder);
        let asset = parse_asset_key(p)?.map(str::to_string);
        // Not text is refused, rather than read as no list asked for.
        let list = match p.get("list").filter(|v| !v.is_null()) {
            None => None,
            Some(v) => match v.as_str().map(str::trim) {
                Some("") => None,
                name => Some(list_name(name.unwrap_or_default())?),
            },
        };
        let anonymous = s.web_logins.is_anonymous() || b(p, "anonymous") == Some(true);
        let connection = connection_key(p)?;
        if connection.is_some() && p.get("anonymous").is_some_and(|v| !v.is_null() && crate::cmd::bool_value(v).is_none()) {
            return Err("anonymous must be true or false when a connection's login is to be sent".into());
        }
        if connection.is_some() && anonymous {
            return Err(NOT_BOTH.into());
        }
        Ok(Parsed { items, folder, asset, list, anonymous, connection })
    }

    /// Opens the login of `connection` where the export starts, as a request to it would (a saved
    /// login is read): the work has no session to do it with. Validates every parameter first so a
    /// refused start never opens a login, and nothing is fetched if opening fails.
    pub(crate) fn open_login(s: &mut Session, p: &Value) -> Result<(), String> {
        let parsed = parse_params(s, p)?;
        let Some(id) = parsed.connection else { return Ok(()) };
        let c = s.connections.connections.iter().find(|c| c.id == id && crate::service_logins::is_service(c)).cloned();
        let c = c.ok_or(crate::service_logins::NO_SUCH_CONNECTION)?;
        if !c.auth.is_empty() {
            crate::service_logins::request(s, Some(&c.id), &c.address)?;
        }
        Ok(())
    }

    pub(crate) fn download_work(s: &Session, p: &Value) -> Result<Work, String> {
        let Parsed { items, folder, asset, list, anonymous, connection } = parse_params(s, p)?;
        let login = match connection {
            None => None,
            Some(id) => crate::service_logins::carried(s, id)?,
        };
        let items = items.to_vec();
        Ok(Box::new(move || download(&items, asset.as_deref(), &folder, anonymous, login.as_ref(), list.as_deref())))
    }

    /// The file name a list is saved as: a plain `.json` name, which can't climb out of the folder.
    fn list_name(name: &str) -> Result<String, String> {
        let plain = !name.contains(['/', '\\', ':']) && name != "." && name != ".." && name.len() <= MAX_NAME;
        if plain && name.to_ascii_lowercase().ends_with(".json") && name.len() > ".json".len() {
            Ok(name.to_string())
        } else {
            Err("list is a file name ending in .json, such as mosaic.json: it is saved in the folder".into())
        }
    }

    /// The files and folders one run staged, taken away again if it fails or is cancelled before
    /// reaching its commit barrier: a cancelled export leaves nothing behind, another run sharing
    /// the folder never sees or reuses an unfinished tile, and once tiles are committed to their
    /// shared names they are never deleted so concurrent runs that reuse them cannot lose a tile
    /// (#4795).
    #[derive(Default)]
    struct Made {
        staged: Vec<rustgis_data::io::StagedWrite>,
        /// Deepest first.
        folders: Vec<PathBuf>,
    }

    impl Drop for Made {
        fn drop(&mut self) {
            // Remove private staged files before trying to delete newly created empty folders.
            self.staged.clear();
            // Only an empty folder is removed.
            for folder in &self.folders {
                let _ = std::fs::remove_dir(folder);
            }
        }
    }

    /// Outcome of handling one requested item in [`one`].
    enum ItemOutcome {
        /// Another item in this same run already resolved to the same destination file.
        Duplicate,
        /// A committed regular file already existed in the folder and was reused.
        Reused { path: PathBuf, cut: bool, entry: Value },
        /// Downloaded into a private temporary file beside its destination, awaiting commit.
        Staged { staged: rustgis_data::io::StagedWrite, cut: bool, entry: Value },
    }

    /// Error from [`one`]: either one item failed or the destination folder/volume itself cannot
    /// support atomic downloads (aborting the whole run before fetching missing tiles).
    enum OneError {
        Item(Option<String>, String),
        Fatal(String),
    }

    #[cfg(test)]
    thread_local! {
        static ATOMIC_PROBE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Probes once per run that `folder` supports atomic no-clobber file creation before writing a
    /// new list or fetching the first missing tile, leaving reuse-only runs free to succeed even
    /// in a read-only folder (#4795).
    fn ensure_atomic_folder(folder: &Path, checked: &mut bool) -> Result<(), String> {
        if *checked {
            return Ok(());
        }
        #[cfg(test)]
        ATOMIC_PROBE_CALLS.with(|c| c.set(c.get() + 1));
        rustgis_data::io::check_atomic_new_file(folder).map_err(|e| {
            if e.kind() == std::io::ErrorKind::Unsupported {
                format!(
                    "cannot save STAC downloads to {}: this volume does not support atomic no-clobber file creation (such as FAT32, exFAT, or some network shares); choose a folder on a local NTFS, APFS, or Linux filesystem instead ({e})",
                    folder.display()
                )
            } else if rustgis_data::open_guard::refusal(&e) {
                e.to_string()
            } else {
                format!("{}: {e}", folder.display())
            }
        })?;
        *checked = true;
        Ok(())
    }

    fn download(
        items: &[Value],
        asset: Option<&str>,
        folder: &Path,
        anonymous: bool,
        login: Option<&Carried>,
        list: Option<&str>,
    ) -> Result<Wrote, String> {
        rustgis_data::progress::begin(items.len());
        rustgis_data::progress::check().map_err(|e| e.to_string())?;
        rustgis_data::open_guard::check(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        // Before anything is fetched: capture the initial list destination state so a bad name
        // costs no download, an initially vacant path stays no-clobber, and an existing list is
        // validated once against this initial revision/digest (#4795).
        let initial_list_target = list.map(|name| inspect_list_destination(&folder.join(name))).transpose()?;
        let mut made = Made::default();
        // Create missing ancestors shallowest first and record only those this run actually
        // creates (deepest first), so cleanup never removes a folder a concurrent run created.
        let ancestors: Vec<&Path> = folder.ancestors().take_while(|a| !a.as_os_str().is_empty()).collect();
        for dir in ancestors.into_iter().rev() {
            if dir.is_dir() {
                continue;
            }
            match std::fs::create_dir(dir) {
                Ok(()) => made.folders.insert(0, dir.to_path_buf()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => {}
                Err(e) => return Err(format!("{}: {e}", dir.display())),
            }
        }
        // Probe upfront only when a new list file will definitely be installed via no-clobber
        // commit; otherwise defer until the first missing tile is about to be downloaded so a
        // reuse-only run without a list still succeeds in a read-only folder (#4795).
        let mut atomic_checked = false;
        if matches!(initial_list_target, Some(ListTarget::New)) {
            ensure_atomic_folder(folder, &mut atomic_checked)?;
        }
        let (mut files, mut failed, mut entries) = (Vec::new(), Vec::new(), Vec::new());
        let (mut reused_existing, mut shortened) = (0usize, 0usize);
        for (n, given) in items.iter().enumerate() {
            rustgis_data::progress::check().map_err(|e| e.to_string())?;
            match one(given, asset, folder, anonymous, login, &files, &mut atomic_checked) {
                Ok(ItemOutcome::Duplicate) => {}
                Ok(ItemOutcome::Reused { path, cut, entry }) => {
                    reused_existing += 1;
                    files.push(path.display().to_string());
                    entries.push(entry);
                    shortened += usize::from(cut);
                }
                Ok(ItemOutcome::Staged { staged, cut, entry }) => {
                    files.push(staged.destination().display().to_string());
                    made.staged.push(staged);
                    entries.push(entry);
                    shortened += usize::from(cut);
                }
                Err(OneError::Fatal(why)) => return Err(why),
                Err(OneError::Item(name, why)) => failed.push(format!("{}: {why}", name.unwrap_or_else(|| format!("item {}", n + 1)))),
            }
            rustgis_data::progress::step(1).map_err(|e| e.to_string())?;
        }
        if files.is_empty() {
            return Err(format!("nothing was downloaded: {}", named(&failed)));
        }
        // Stage the list while every downloaded tile is still private, keeping the initial target
        // so a file created during download cannot convert a vacant path into a replacement.
        let prepared_list =
            list.zip(initial_list_target).map(|(name, target)| prepare_list(folder, name, &files, entries, target)).transpose()?;
        // Final cancellation and open-guard barrier before any staged tile is made visible.
        rustgis_data::progress::check().map_err(|e| e.to_string())?;
        rustgis_data::open_guard::check(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let mut reused_at_commit = 0usize;
        let published_any = commit_staged_tiles(&mut made, &mut reused_at_commit)?;
        made.folders.clear();
        let listed = prepared_list.map(|prepared| commit_list_with(prepared, published_any, || {})).transpose()?;
        let reused = reused_existing.saturating_add(reused_at_commit);
        let downloaded = files.len().saturating_sub(reused);
        let mut notes = Notes::new();
        if reused > 0 {
            let notice = if reused_at_commit == 0 {
                format!("{reused} file(s) had already been downloaded to {}: kept, not fetched again", folder.display())
            } else {
                format!("{reused} file(s) were already present in {}: kept existing file(s)", folder.display())
            };
            notes.push(Note::plain(notice));
        }
        if shortened > 0 {
            notes.push(Note::loss(
                LossCode::ChangedCut,
                format!("{shortened} file name(s) were too long and were cut short in {}", folder.display()),
            ));
        }
        if !failed.is_empty() {
            notes.push(Note::loss(
                LossCode::DroppedFeature,
                format!("{} of {} items were not downloaded: {}", failed.len(), items.len(), named(&failed)),
            ));
        }
        notes.push(Note::plain(format!("{downloaded} file(s) downloaded to {}", folder.display())));
        let mut answer = json!({"folder": folder.display().to_string(), "files": files, "downloaded": downloaded, "reused": reused, "failed": failed.len()});
        if let Some((path, replaced)) = listed {
            let said = if replaced {
                "list of {n} item(s) written to {path}, replacing the earlier one"
            } else {
                "list of {n} item(s) written to {path}"
            };
            notes.push(Note::plain(said.replace("{n}", &files.len().to_string()).replace("{path}", &path)));
            answer["list"] = json!(path);
        }
        Ok(Wrote {
            answer,
            notes,
            diagnostics: Vec::new(),
            refused_notes: Vec::new(),
            written_path: Some(folder.display().to_string()),
            download: None,
            then: None,
            owner: None,
            crs_used: Vec::new(),
            crs_converted: Vec::new(),
        })
    }

    /// Why a file wasn't kept, or the error of writing it.
    struct Refused(String);

    impl From<std::io::Error> for Refused {
        fn from(e: std::io::Error) -> Self {
            Self(e.to_string())
        }
    }

    fn named(failed: &[String]) -> String {
        let mut text = failed.iter().take(NAMED).cloned().collect::<Vec<_>>().join("; ");
        if failed.len() > NAMED {
            text.push_str(&format!("; and {} more", failed.len() - NAMED));
        }
        text
    }

    /// Publishes each staged tile with atomic no-clobber install. If another run sharing the
    /// folder already published the same address as a non-empty regular file, that committed file
    /// is reused and our redundant staging copy is discarded. Returns whether this run published
    /// any new tile; already-published tiles are never unlinked on a subsequent error so another
    /// run cannot lose a tile it reused (#4795).
    fn commit_staged_tiles(made: &mut Made, reused: &mut usize) -> Result<bool, String> {
        let mut published_any = false;
        for staged in std::mem::take(&mut made.staged) {
            let dest = staged.destination().to_path_buf();
            match staged.commit_new_unchecked() {
                Ok(()) => {
                    made.folders.clear();
                    published_any = true;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => match rustgis_data::io::open_regular_no_follow(&dest) {
                    Ok(Some(file)) if file.metadata().is_ok_and(|m| m.len() > 0) => {
                        made.folders.clear();
                        *reused += 1;
                    }
                    Ok(Some(_)) => return Err(format!("{} already exists and is empty", dest.display())),
                    Ok(None) => return Err(format!("{}: {error}", dest.display())),
                    Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                        return Err(format!("{} already exists and is not a regular file", dest.display()));
                    }
                    Err(e) => return Err(format!("{}: {e}", dest.display())),
                },
                Err(error) => return Err(format!("{}: {error}", dest.display())),
            }
        }
        Ok(published_any)
    }

    /// Stages one item's asset privately beside its destination (or reuses an already-committed
    /// regular file); a failure gives the item's id when it was read.
    fn one(
        given: &Value,
        asset: Option<&str>,
        folder: &Path,
        anonymous: bool,
        login: Option<&Carried>,
        seen: &[String],
        atomic_checked: &mut bool,
    ) -> Result<ItemOutcome, OneError> {
        // An item given whole is read as `stac.addAsset` reads one: its assets may only be public.
        let mut wrapped = if given.get("url").is_some() && given.get("assets").is_none() { given.clone() } else { json!({"item": given}) };
        // An item's address at the connection's own origin is read with its login, normalized as `stac::item` trims it.
        if let Some(login) = login
            && let Some(slot) = wrapped.get_mut("url")
            && let Some(url) = slot.as_str().map(str::trim).filter(|u| !u.is_empty())
        {
            let bound = login.bind(url).map_err(|e| OneError::Item(None, e))?;
            *slot = json!(bound);
        }
        let item = crate::cmd::stac::item(&wrapped, anonymous).map_err(|e| OneError::Item(None, e))?;
        let fail = |e: String| OneError::Item(Some(item.id.clone()), e);
        // An item may name its own asset, as the STAC Search pane's choice on each card does.
        let item_asset = parse_asset_key(given).map_err(fail)?.or(asset);
        let (key, href) = item.asset_href(item_asset).map_err(fail)?;
        if !is_web_href(&href) {
            return Err(fail(format!("its {key} asset is not at a web address")));
        }
        let media = item.pick(Some(&key)).map(|a| a.media_type.clone()).unwrap_or_default();
        let (name, cut) = file_name(&item.id, &href, &media);
        let path = folder.join(&name);
        let saved = path.display().to_string();
        // Two ticked items may name one address: one file, fetched and counted once.
        if seen.contains(&saved) {
            return Ok(ItemOutcome::Duplicate);
        }
        let entry = list_entry(&item, &key, &media, &name);
        match rustgis_data::io::open_regular_no_follow(&path) {
            Ok(Some(file)) if file.metadata().is_ok_and(|m| m.len() > 0) => return Ok(ItemOutcome::Reused { path, cut, entry }),
            Ok(Some(_)) => return Err(fail(format!("{} already exists and is empty", path.display()))),
            Ok(None) => {}
            // Refuse a symlink (dangling or not) or directory rather than writing through or removing it.
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                return Err(fail(format!("{} already exists and is not a regular file", path.display())));
            }
            Err(error) => return Err(fail(format!("{}: {error}", path.display()))),
        }
        // Only now that a missing tile must be written: verify the folder/volume supports atomic
        // no-clobber installation before signing or fetching the tile from the network (#4795).
        ensure_atomic_folder(folder, atomic_checked).map_err(OneError::Fatal)?;
        rustgis_data::open_guard::check(folder).map_err(|e| fail(e.to_string()))?;
        let signed = stac::sign_blocking(&href, item.signs_with_planetary_computer()).map_err(fail)?;
        let signed = match login {
            Some(login) => login.bind(&signed).map_err(fail)?,
            None => signed,
        };
        let url = crate::service_logins::fetch_url(anonymous, &signed);
        let ceiling = if item.origin_reach == Reach::Public { Reach::Public } else { cache::ceiling_for(&url) };
        // Staged in an owner-only temporary file and installed only once the run reaches its
        // commit barrier: a failure or Cancel leaves none, and another run cannot reuse an
        // unfinished download (#4795).
        let (staged, ()) = rustgis_data::io::stage_private_with(&path, |out| {
            match cache::download_blocking_into(&url, MAX_FILE, FILE_WAIT, ceiling, out) {
                // Kept, an empty file would count as downloaded on every later run.
                Ok(0) => Err(Refused(format!("the server sent no bytes for its {key} asset"))),
                Ok(_) => Ok(()),
                // The cache's own refusal, word for word (a server's answer comes with its address or status).
                Err(e) if e == format!("larger than {MAX_FILE} bytes") => {
                    Err(Refused(format!("its {key} asset is larger than {} GiB, the most one file takes", MAX_FILE >> 30)))
                }
                Err(e) => Err(Refused(e)),
            }
        })
        .map_err(|e| fail(e.0))?;
        Ok(ItemOutcome::Staged { staged, cut, entry })
    }

    /// The item as a list gives it: a STAC item whose one asset is the file saved, by its name in
    /// the folder (the list is saved there), so the folder can be moved.
    fn list_entry(item: &stac::Item, key: &str, media: &str, file: &str) -> Value {
        let mut asset = json!({"href": file});
        if !media.is_empty() {
            asset["type"] = json!(media);
        }
        let mut entry = json!({
            "type": "Feature",
            "stac_version": "1.0.0",
            "id": item.id,
            "geometry": item.geometry,
            "properties": {"datetime": (item.own_datetime && !item.datetime.is_empty()).then_some(&item.datetime)},
            "links": [],
            "assets": {key: asset},
        });
        if let Some(bbox) = item.bbox {
            entry["bbox"] = json!(bbox);
        }
        if !item.collection.is_empty() {
            entry["collection"] = json!(item.collection);
        }
        entry
    }

    /// Whether `v` is a list of this kind: a FeatureCollection whose every feature carries `assets`, as each
    /// entry written here does. A user's own vector file of that name has features without them.
    fn is_a_list(v: &Value) -> bool {
        v.get("type").and_then(Value::as_str) == Some("FeatureCollection")
            && v.get("features")
                .and_then(Value::as_array)
                .is_some_and(|f| !f.is_empty() && f.iter().all(|i| i.get("assets").is_some_and(Value::is_object)))
    }

    /// The most bytes an existing list file may have when inspected for replacement.
    const MAX_LIST_BYTES: u64 = 64 << 20;

    /// Validated metadata and content digest of an existing regular list file (#4795).
    struct ValidatedList {
        revision: rustgis_data::raster::FileRevision,
        digest: [u8; 32],
    }

    impl ValidatedList {
        /// Confirms `path` is still the exact regular file validated before staging (neither
        /// removed, swapped for a link or directory, nor modified).
        fn confirm_unchanged(&self, path: &Path) -> Result<(), String> {
            let changed = || format!("{} changed while the list was being written: not replaced", path.display());
            let Some(file) = rustgis_data::io::open_regular_no_follow(path).map_err(|_| changed())? else {
                return Err(changed());
            };
            let meta = file.metadata().map_err(|_| changed())?;
            if meta.len() > MAX_LIST_BYTES {
                return Err(changed());
            }
            let current = rustgis_data::raster::FileRevision::capture(&meta).map_err(|_| changed())?;
            if current != self.revision {
                return Err(changed());
            }
            let digest = sha256_of_file(file).map_err(|_| changed())?;
            if digest != self.digest {
                return Err(changed());
            }
            Ok(())
        }
    }

    /// Streams `file` into SHA-256 within [`MAX_LIST_BYTES`] without buffering the whole file,
    /// closing the handle before returning so Windows can replace the path immediately afterward.
    fn sha256_of_file(file: std::fs::File) -> std::io::Result<[u8; 32]> {
        use std::io::Read;
        let mut reader = file.take(MAX_LIST_BYTES + 1);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 8192];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_LIST_BYTES {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "list exceeds maximum size"));
            }
            if let Some(chunk) = buf.get(..n) {
                hasher.update(chunk);
            }
        }
        Ok(hasher.finalize().into())
    }

    /// What sits at the list's destination when inspected before staging.
    enum ListTarget {
        /// Nothing exists there yet: install with no-clobber so a concurrent creation is never overwritten.
        New,
        /// An existing regular list file validated by [`inspect_list_destination`].
        Existing(ValidatedList),
    }

    /// A list serialized and staged beside its destination, ready to install without overwriting
    /// any file that was not validated as a list (#4795).
    struct PreparedList {
        folder: PathBuf,
        path: PathBuf,
        target: ListTarget,
        staged: rustgis_data::io::StagedWrite,
    }

    /// Whether a list saved at `path` creates a new file or replaces a validated regular list,
    /// refusing symbolic links, directories and non-list files without following symlinks.
    fn inspect_list_destination(path: &Path) -> Result<ListTarget, String> {
        use std::io::Read;
        let file = match rustgis_data::io::open_regular_no_follow(path) {
            Ok(Some(file)) => file,
            Ok(None) => return Ok(ListTarget::New),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
                return Err(format!("{} already exists and isn't a regular file: give list another name", path.display()));
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let meta = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.len() > MAX_LIST_BYTES {
            return Err(format!("{} already exists and isn't a list: give list another name", path.display()));
        }
        let revision = rustgis_data::raster::FileRevision::capture(&meta).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_LIST_BYTES + 1).read_to_end(&mut bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if bytes.len() as u64 > MAX_LIST_BYTES || !serde_json::from_slice::<Value>(&bytes).ok().is_some_and(|v| is_a_list(&v)) {
            return Err(format!("{} already exists and isn't a list: give list another name", path.display()));
        }
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        Ok(ListTarget::Existing(ValidatedList { revision, digest }))
    }

    /// Stages the serialized list beside `name` in `folder`, using the initial [`ListTarget`]
    /// captured before downloads started so a file created during download cannot turn a vacant
    /// destination into a replacement (#4795).
    fn prepare_list(folder: &Path, name: &str, files: &[String], entries: Vec<Value>, target: ListTarget) -> Result<PreparedList, String> {
        let path = folder.join(name);
        if files.iter().any(|f| Path::new(f).file_name().is_some_and(|n| n == name)) {
            return Err(format!("{name} is the name of a downloaded file: give list another name"));
        }
        // Looked at again: the folder may have changed while the files were fetched.
        rustgis_data::open_guard::check(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        rustgis_data::open_guard::check(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let text = serde_json::to_vec_pretty(&json!({"type": "FeatureCollection", "features": entries})).map_err(|e| e.to_string())?;
        let staged = rustgis_data::io::stage_no_follow(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(PreparedList { folder: folder.to_path_buf(), path, target, staged })
    }

    /// Failure while installing a staged list: distinguishes a destination conflict from I/O.
    enum ListCommitError {
        Conflict(String),
        Io(std::io::Error),
    }

    impl From<std::io::Error> for ListCommitError {
        fn from(error: std::io::Error) -> Self {
            Self::Io(error)
        }
    }

    /// Installs `prepared` without overwriting an unvalidated destination, running `before_commit`
    /// just before the final check/install (for deterministic race tests). When `published_any` is
    /// false (every tile was reused), honors Cancel right after `confirm_unchanged` finishes its
    /// digest check so replacing the list can still be cancelled cleanly (#4795).
    fn commit_list_with(prepared: PreparedList, published_any: bool, before_commit: impl FnOnce()) -> Result<(String, bool), String> {
        let PreparedList { folder, path, target, staged } = prepared;
        before_commit();
        rustgis_data::open_guard::check(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let kept_suffix = if published_any { format!(" (downloaded tiles were kept in {})", folder.display()) } else { String::new() };
        match target {
            ListTarget::New => {
                if !published_any {
                    rustgis_data::progress::check().map_err(|e| e.to_string())?;
                }
                staged.commit_new_unchecked().map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        format!("{} was created while the list was being written: give list another name{kept_suffix}", path.display())
                    } else if rustgis_data::open_guard::refusal(&error) {
                        error.to_string()
                    } else {
                        format!("{}: {error}", path.display())
                    }
                })?;
                Ok((path.display().to_string(), false))
            }
            ListTarget::Existing(validated) => {
                staged
                    .commit_if(|dest| {
                        validated.confirm_unchanged(dest).map_err(|msg| ListCommitError::Conflict(format!("{msg}{kept_suffix}")))?;
                        if !published_any {
                            rustgis_data::progress::check().map_err(|e| ListCommitError::Conflict(e.to_string()))?;
                        }
                        Ok(())
                    })
                    .map_err(|error| match error {
                        ListCommitError::Conflict(msg) => msg,
                        ListCommitError::Io(io_err) if rustgis_data::open_guard::refusal(&io_err) => io_err.to_string(),
                        ListCommitError::Io(io_err) => format!("{}: {io_err}", path.display()),
                    })?;
                Ok((path.display().to_string(), true))
            }
        }
    }

    /// Reads an optional `"asset"` key name, refusing non-string, non-null values rather than
    /// falling back silently.
    fn parse_asset_key(v: &Value) -> Result<Option<&str>, String> {
        match v.get("asset") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.as_str())),
            Some(_) => Err("asset must be a key name".into()),
        }
    }

    /// Whether `href` (or its unwrapped `rustgis-login:` address) is an http(s) web address
    /// (`Item::check_asset_scheme` also allows `s3://`, which is #4694).
    pub(super) fn is_web_href(href: &str) -> bool {
        let lower = logins::inner(href).to_ascii_lowercase();
        lower.starts_with("https://") || lower.starts_with("http://")
    }

    /// A file name for an item's asset, from text that is hostile: the address's last part, with
    /// the item's id in front unless it starts with it, then a short digest of the whole address.
    /// Different addresses never share a name, in this run or a later one, so a file already there
    /// is the one asked for (ids repeat between collections and catalogs). Also says whether the
    /// name was too long and lost its end, which keeps the id in front.
    pub(super) fn file_name(id: &str, href: &str, media: &str) -> (String, bool) {
        let unwrapped = logins::inner(href);
        let address = unwrapped.split(['?', '#']).next().unwrap_or_default();
        let last = clean(address.rsplit('/').next().unwrap_or_default());
        let id = clean(id);
        let stem = last.rsplit_once('.').map_or(last.as_str(), |(s, _)| s);
        let extension = match last.rsplit_once('.') {
            Some((_, e)) if !e.is_empty() && e.len() <= 8 => e.to_string(),
            _ if media.contains("tiff") => "tif".into(),
            _ if media.contains("las") => "laz".into(),
            _ => "dat".into(),
        };
        let named = id.is_empty() || stem == id || stem.starts_with(&format!("{id}_"));
        let whole = if named { stem.to_string() } else { format!("{id}_{stem}") };
        let mut end = whole.len().min(MAX_NAME);
        while !whole.is_char_boundary(end) {
            end -= 1;
        }
        let cut = end < whole.len();
        let whole = whole.get(..end).unwrap_or_default().trim_matches(['.', '_']);
        let whole = if whole.is_empty() { "asset" } else { whole };
        let device = whole.split('.').next().unwrap_or_default().to_ascii_uppercase();
        let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (device.len() == 4
                && (device.starts_with("COM") || device.starts_with("LPT"))
                && device.ends_with(|c: char| c.is_ascii_digit()));
        let digest: String = Sha256::digest(unwrapped.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
        (format!("{}{whole}_{digest}.{extension}", if reserved { "_" } else { "" }), cut)
    }

    /// Letters, digits, `.`, `-` and `_`; anything else (a separator, a drive's colon) is `_`.
    fn clean(text: &str) -> String {
        text.chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};

        /// A probe whose Cancel the test sets.
        #[derive(Default)]
        struct Stop(AtomicBool);

        impl rustgis_data::progress::Probe for Stop {
            fn cancelled(&self) -> bool {
                self.0.load(Ordering::Relaxed)
            }
            fn begin(&self, _: u64) {}
            fn advance(&self, _: u64) {}
        }

        /// The address of a test server, which stops its thread when dropped.
        struct Server {
            base: String,
            addr: std::net::SocketAddr,
            done: Arc<AtomicBool>,
        }

        impl Drop for Server {
            fn drop(&mut self) {
                self.done.store(true, Ordering::Relaxed);
                // Wakes the thread out of `accept`, to see it.
                let _ = std::net::TcpStream::connect(self.addr);
            }
        }

        /// How long a wait for the other thread may take before the test fails instead of hanging.
        const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

        /// Serves STAC items `<id>.json` whose `data` asset `<id>.tif` is 1 KiB, except that of `slow`: 64
        /// MiB, of which it sends the first MiB, says so on `reached`, waits on `go`, then sends the rest in
        /// chunks until the reader goes away. What it sent in all is said on `sent`.
        fn serve(ids: &[&str], slow: &str, reached: mpsc::Sender<()>, go: mpsc::Receiver<()>, sent: mpsc::Sender<usize>) -> Server {
            serve_with(ids, slow, 64 << 20, reached, go, Some(sent), None)
        }

        fn serve_with(
            ids: &[&str],
            slow: &str,
            big: usize,
            reached: mpsc::Sender<()>,
            go: mpsc::Receiver<()>,
            sent: Option<mpsc::Sender<usize>>,
            tif_requests: Option<Arc<std::sync::atomic::AtomicUsize>>,
        ) -> Server {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let done = Arc::new(AtomicBool::new(false));
            let stopped = done.clone();
            let ids: Arc<Vec<String>> = Arc::new(ids.iter().map(|i| i.to_string()).collect());
            let slow = Arc::new(slow.to_string());
            let gate = Arc::new(std::sync::Mutex::new(Some((reached, go))));
            let sent = Arc::new(std::sync::Mutex::new(sent));
            std::thread::Builder::new()
                .spawn(move || {
                    for stream in listener.incoming() {
                        let Ok(mut s) = stream else { continue };
                        if stopped.load(Ordering::Relaxed) {
                            return;
                        }
                        let (ids, slow, gate, sent, tif_requests) =
                            (ids.clone(), slow.clone(), gate.clone(), sent.clone(), tif_requests.clone());
                        let _ = std::thread::Builder::new().spawn(move || {
                            let mut buf = [0u8; 4096];
                            let read = s.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..read]).to_string();
                            let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                            let id = path.trim_start_matches('/').split('.').next().unwrap_or_default().to_string();
                            if !ids.contains(&id) {
                                let _ = write!(s, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            } else if path.ends_with(".json") {
                                let item = json!({"type": "Feature", "stac_version": "1.0.0", "id": id, "geometry": null,
                                    "properties": {"datetime": "2025-01-01T00:00:00Z"}, "links": [],
                                    "assets": {"data": {"href": format!("./{id}.tif"), "type": "image/tiff"}}});
                                let body = item.to_string();
                                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            } else if id == "huge" {
                                // Says it has a byte past the most one file takes, and sends none.
                                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 17179869185\r\nConnection: close\r\n\r\n");
                            } else if id != *slow {
                                if let Some(n) = &tif_requests {
                                    n.fetch_add(1, Ordering::Relaxed);
                                }
                                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 1024\r\nConnection: close\r\n\r\n");
                                let _ = s.write_all(&[7u8; 1024]);
                            } else {
                                if let Some(n) = &tif_requests {
                                    n.fetch_add(1, Ordering::Relaxed);
                                }
                                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {big}\r\nConnection: close\r\n\r\n");
                                let chunk = vec![7u8; 64 << 10];
                                let mut total = 0;
                                while total < big && s.write_all(&chunk).is_ok() {
                                    total += chunk.len();
                                    if total == 1 << 20
                                        && let Some((reached, go)) = gate.lock().unwrap().take()
                                    {
                                        let _ = reached.send(());
                                        let _ = go.recv_timeout(PATIENCE); // test-wait: the test releases it; the timeout only ends a failed test
                                    }
                                }
                                if let Some(sent) = sent.lock().unwrap().as_ref() {
                                    let _ = sent.send(total);
                                }
                            }
                        });
                    }
                })
                .unwrap();
            Server { base: format!("http://{addr}"), addr, done }
        }

        /// What a folder holds, so a leftover temporary file shows.
        fn left(folder: &Path) -> Vec<String> {
            std::fs::read_dir(folder)
                .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default()
        }

        /// Runs `ids` as one download, cancelling once `slow` has sent its first MiB; says how much of
        /// `slow` the server got to send.
        fn download_cancelled_in(ids: &[&str], slow: &str, folder: &Path) -> (Result<Wrote, String>, usize) {
            let (reached, seen) = mpsc::channel();
            let (release, go) = mpsc::channel();
            let (sent, sent_in_all) = mpsc::channel();
            let server = serve(ids, slow, reached, go, sent);
            let base = &server.base;
            let stop = Arc::new(Stop::default());
            let flag = stop.clone();
            let helper = std::thread::Builder::new()
                .spawn(move || {
                    // test-wait: the server says when its first MiB is out; the timeout only ends a failed test
                    if seen.recv_timeout(PATIENCE).is_ok() {
                        flag.0.store(true, Ordering::Relaxed);
                    }
                    let _ = release.send(());
                })
                .unwrap();
            let items: Vec<Value> = ids.iter().map(|id| json!({"url": format!("{base}/{id}.json")})).collect();
            let s = Session::new(crate::Project::default());
            let work = download_work(&s, &json!({"items": items, "folder": folder})).unwrap();
            let installed = rustgis_data::progress::install(Some(stop));
            let done = work();
            drop(installed);
            let _ = helper.join();
            // test-wait: the server says what it sent once the reader is gone; the timeout only ends a failed test
            (done, sent_in_all.recv_timeout(PATIENCE).unwrap_or(usize::MAX))
        }

        /// Cancel acts while a file is arriving, not after it: the run stops as cancelled, and neither
        /// the file nor a temporary one is left.
        #[test]
        fn cancel_stops_a_file_between_chunks_and_leaves_nothing() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-cancel-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (done, sent) = download_cancelled_in(&["big"], "big", &folder);
            assert_eq!(done.err().as_deref(), Some("cancelled"));
            // The rest of the file was never read: the reader went away with most of it unsent.
            assert!(sent < 32 << 20, "{sent} bytes were sent");
            assert!(left(&folder).is_empty(), "{:?}", left(&folder));
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// A cancel during the last file ends the run as cancelled and keeps nothing (a regression check: the
        /// run's next step looked at Cancel before this change too).
        #[test]
        fn cancel_in_the_last_file_cancels_the_run() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-cancel-last-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (done, sent) = download_cancelled_in(&["first", "last"], "last", &folder);
            assert_eq!(done.err().as_deref(), Some("cancelled"));
            assert!(sent < 32 << 20, "{sent} bytes were sent");
            assert!(left(&folder).is_empty(), "{:?}", left(&folder));
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// On Unix, a file is created owner-only while it arrives (without a post-open chmod race)
        /// and keeps that owner-only mode once renamed into place.
        #[cfg(unix)]
        #[test]
        fn a_file_is_private_while_it_arrives_and_once_kept() {
            use std::os::unix::fs::PermissionsExt;
            let folder = std::env::temp_dir().join(format!("rustgis-stac-private-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, seen) = mpsc::channel();
            let (release, go) = mpsc::channel();
            let (sent, _) = mpsc::channel();
            let server = serve(&["big"], "big", reached, go, sent);
            let looked = folder.clone();
            let modes = std::thread::Builder::new()
                .spawn(move || {
                    // test-wait: the server says when its first MiB is out; the timeout only ends a failed test
                    let _ = seen.recv_timeout(PATIENCE);
                    let modes: Vec<u32> = std::fs::read_dir(&looked)
                        .map(|d| {
                            d.filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).map(|m| m.permissions().mode() & 0o777).collect()
                        })
                        .unwrap_or_default();
                    let _ = release.send(());
                    modes
                })
                .unwrap();
            let s = Session::new(crate::Project::default());
            let items = json!([{"url": format!("{}/big.json", server.base)}]);
            let done = download_work(&s, &json!({"items": items, "folder": folder})).unwrap()().unwrap();
            let modes = modes.join().unwrap();
            assert_eq!(modes.len(), 1, "{modes:?}");
            assert_eq!(modes[0] & 0o077, 0, "the file was open to others while it arrived: {:o}", modes[0]);
            let kept = done.answer["files"][0].as_str().unwrap().to_string();
            let kept_mode = std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777;
            assert_eq!(kept_mode & 0o077, 0, "the kept file was open to others: {kept_mode:o}");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// A file past the most one takes is refused, saying so and which item it is, before any of it is
        /// written; the item with a small file is saved.
        #[test]
        fn a_file_past_the_most_one_takes_is_named_and_refused() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-huge-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, _) = mpsc::channel();
            let (_, go) = mpsc::channel();
            let (sent, _) = mpsc::channel();
            let server = serve(&["huge", "small"], "", reached, go, sent);
            let s = Session::new(crate::Project::default());
            let run = |ids: &[&str]| {
                let items: Vec<Value> = ids.iter().map(|id| json!({"url": format!("{}/{id}.json", server.base)})).collect();
                download_work(&s, &json!({"items": items, "folder": folder})).unwrap()()
            };
            let why = run(&["huge"]).err().expect("a file past the cap was kept");
            assert!(why.contains("huge: its data asset is larger than 16 GiB, the most one file takes"), "{why}");
            assert!(left(&folder).is_empty(), "{:?}", left(&folder));
            // With another item the run goes on and says which one it left.
            let done = run(&["huge", "small"]).unwrap();
            assert_eq!(done.answer["downloaded"], 1, "{:?}", done.answer);
            assert_eq!(done.answer["failed"], 1, "{:?}", done.answer);
            assert!(done.notes.iter().any(|n| n.text.contains("huge: its data asset is larger than 16 GiB")));
            let _ = std::fs::remove_dir_all(&folder);
        }

        #[test]
        fn names_stay_inside_the_folder_and_tell_items_apart() {
            // The readable part, and the sixteen hex digits of the address between it and the extension.
            let parts = |id: &str, href: &str, media: &str| {
                let (name, cut) = file_name(id, href, media);
                assert!(!cut, "{name}");
                let (stem, extension) = name.rsplit_once('.').unwrap();
                let (stem, digest) = stem.rsplit_once('_').unwrap();
                assert!(digest.len() == 16 && digest.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
                format!("{stem}.{extension}")
            };
            assert_eq!(parts("T1", "https://x.org/a/B04.tif?sig=1", ""), "T1_B04.tif");
            assert_eq!(parts("N123E456", "https://x.org/N123E456_dem.tif", ""), "N123E456_dem.tif");
            assert_eq!(parts("1", "https://x.org/10m.tif", ""), "1_10m.tif");
            assert_eq!(parts("../..", "https://x.org/..", "image/tiff; application=geotiff"), "asset.tif");
            assert_eq!(parts("con", "https://x.org/con", ""), "_con.dat");
            // One id and file name from two places (two collections) are two files.
            assert_ne!(file_name("T1", "https://x.org/a/B04.tif", "").0, file_name("T1", "https://x.org/b/B04.tif", "").0);
            // A login-bound address keeps the same file name across activations and matches plain.
            let b1 = rustgis_data::login_address::bind("0123456789abcdef", "https://x.org", "https://x.org/a/B04.tif").unwrap();
            let b2 = rustgis_data::login_address::bind("fedcba9876543210", "https://x.org", "https://x.org/a/B04.tif").unwrap();
            assert_eq!(file_name("T1", &b1, "").0, file_name("T1", "https://x.org/a/B04.tif", "").0);
            assert_eq!(file_name("T1", &b1, "").0, file_name("T1", &b2, "").0);
            // A long stem is cut, the id before it kept whole.
            let stem = "s".repeat(300);
            let (long, cut) = file_name("item-7", &format!("https://x.org/{stem}.tif"), "");
            assert!(cut && long.starts_with("item-7_sss") && long.len() == MAX_NAME + 21, "{long}");
            // The limit is in bytes, and falls between characters.
            let (wide, cut) = file_name(&"é".repeat(200), "https://x.org/b.tif", "");
            assert!(cut && wide.len() <= MAX_NAME + 21, "{wide}");
            for (name, _) in [file_name("a\\b:c", "https://x.org/%2e%2e%5cq.tif", ""), file_name("", "", "")] {
                assert!(!name.contains(['/', '\\', ':']), "{name}");
            }
        }

        /// An anonymous read, however it is written, can't be given a connection: the work refuses it as
        /// `open_login` does, before it looks for the connection.
        #[test]
        fn a_connection_with_an_anonymous_read_is_refused_by_the_work_too() {
            let s = Session::new(crate::Project::default());
            for anonymous in [json!(true), json!("true"), json!("yes"), json!(1)] {
                let p = json!({"items": [{"url": "http://127.0.0.1:9/a.json"}], "folder": "unused", "connection": "c1", "anonymous": anonymous});
                let why = download_work(&s, &p).err().expect("an anonymous read took a connection");
                assert!(why.contains("can't both be given"), "{anonymous}: {why}");
            }
            for unreadable in [json!(2), json!("maybe")] {
                let p = json!({"items": [{"url": "http://127.0.0.1:9/a.json"}], "folder": "unused", "connection": "c1", "anonymous": unreadable});
                let why = download_work(&s, &p).err().expect("an unreadable anonymous flag took a connection");
                assert!(why.contains("anonymous must be true or false"), "{unreadable}: {why}");
            }
        }

        #[test]
        fn web_href_accepts_upper_case_and_login_bound_schemes() {
            assert!(is_web_href("https://example.org/a.tif"));
            assert!(is_web_href("HTTP://example.org/a.tif"));
            let bound = rustgis_data::login_address::bind("0123456789abcdef", "https://example.org", "HTTPS://example.org/a.tif").unwrap();
            assert!(is_web_href(&bound));
            assert!(!is_web_href("s3://bucket/a.tif"));
            assert!(!is_web_href("rustgis-login:0123456789abcdef:19:https://example.org:s3://bucket/a.tif"));
        }

        /// Minimal valid STAC FeatureCollection list entry for list-replacement tests.
        fn sample_entry(id: &str, file: &str) -> Value {
            json!({
                "type": "Feature",
                "stac_version": "1.0.0",
                "id": id,
                "geometry": null,
                "properties": {"datetime": null},
                "links": [],
                "assets": {"data": {"href": file}}
            })
        }

        /// A new list destination never clobbers a file created after the initial check — even if
        /// another run created a valid list at that path before commit (#4795).
        #[test]
        fn list_commit_new_destination_refuses_file_created_before_commit() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-list-race-new-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let list_path = folder.join("mosaic.json");
            let files = vec![folder.join("a.tif").display().to_string()];
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("a", "a.tif")], initial).unwrap();
            let user_file = r#"{"remember": "do not overwrite"}"#;
            let err = commit_list_with(prepared, true, || {
                std::fs::write(&list_path, user_file).unwrap();
            })
            .unwrap_err();
            assert!(err.contains("was created while the list was being written"), "{err}");
            assert!(err.contains("downloaded tiles were kept"), "{err}");
            assert_eq!(std::fs::read_to_string(&list_path).unwrap(), user_file);
            assert_eq!(left(&folder), vec!["mosaic.json".to_string()], "no temporary files left behind");

            // Even if a peer writes a valid list while tiles are downloading, an initially vacant
            // destination keeps its no-clobber target and refuses to overwrite the peer's list.
            std::fs::remove_file(&list_path).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let peer_list =
                serde_json::to_vec_pretty(&json!({"type": "FeatureCollection", "features": [sample_entry("peer", "peer.tif")]})).unwrap();
            std::fs::write(&list_path, &peer_list).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("a", "a.tif")], initial).unwrap();
            let err = commit_list_with(prepared, false, || {}).unwrap_err();
            assert!(err.contains("was created while the list was being written"), "{err}");
            assert_eq!(std::fs::read(&list_path).unwrap(), peer_list);
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// Replacing an existing validated list confirms the destination is still that exact file:
        /// replacing it with another file, modifying it in place (even with identical length), or
        /// deleting it before commit fails with a conflict, cancelling when no tiles were published
        /// aborts replacement, and an unchanged validated list is replaced cleanly (#4795).
        #[test]
        fn list_commit_existing_destination_confirms_validated_file_before_replace() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-list-race-replace-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            let list_path = folder.join("mosaic.json");
            let earlier =
                serde_json::to_vec_pretty(&json!({"type": "FeatureCollection", "features": [sample_entry("old", "old.tif")]})).unwrap();
            let files = vec![folder.join("new.tif").display().to_string()];

            // Case 1: destination swapped for a non-list user file before commit.
            std::fs::write(&list_path, &earlier).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("new", "new.tif")], initial).unwrap();
            let user_file = r#"{"notes": "important"}"#;
            let err = commit_list_with(prepared, true, || {
                std::fs::write(&list_path, user_file).unwrap();
            })
            .unwrap_err();
            assert!(err.contains("changed while the list was being written"), "{err}");
            assert_eq!(std::fs::read_to_string(&list_path).unwrap(), user_file);
            assert_eq!(left(&folder), vec!["mosaic.json".to_string()]);

            // Case 2: destination overwritten in place with the exact same byte length.
            std::fs::write(&list_path, &earlier).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("new", "new.tif")], initial).unwrap();
            let same_len = vec![b' '; earlier.len()];
            let err = commit_list_with(prepared, true, || {
                std::fs::write(&list_path, &same_len).unwrap();
            })
            .unwrap_err();
            assert!(err.contains("changed while the list was being written"), "{err}");
            assert_eq!(std::fs::read(&list_path).unwrap(), same_len);
            assert_eq!(left(&folder), vec!["mosaic.json".to_string()]);

            // Case 3: destination removed before commit.
            std::fs::write(&list_path, &earlier).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("new", "new.tif")], initial).unwrap();
            let err = commit_list_with(prepared, false, || {
                std::fs::remove_file(&list_path).unwrap();
            })
            .unwrap_err();
            assert!(err.contains("changed while the list was being written"), "{err}");
            assert!(!list_path.exists());
            assert!(left(&folder).is_empty(), "{:?}", left(&folder));

            // Case 4: when every tile was reused (`published_any = false`), Cancel stops replacement.
            std::fs::write(&list_path, &earlier).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("new", "new.tif")], initial).unwrap();
            let stop = Arc::new(Stop(AtomicBool::new(true)));
            let _installed = rustgis_data::progress::install(Some(stop));
            let err = commit_list_with(prepared, false, || {}).unwrap_err();
            drop(_installed);
            assert_eq!(err, "cancelled");
            assert_eq!(std::fs::read(&list_path).unwrap(), earlier);

            // Case 5: unchanged validated earlier list is replaced cleanly.
            std::fs::write(&list_path, &earlier).unwrap();
            let initial = inspect_list_destination(&list_path).unwrap();
            let prepared = prepare_list(&folder, "mosaic.json", &files, vec![sample_entry("new", "new.tif")], initial).unwrap();
            let (written, replaced) = commit_list_with(prepared, false, || {}).unwrap();
            assert!(replaced);
            assert_eq!(Path::new(&written), list_path.as_path());
            let doc: Value = serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
            assert_eq!(doc["features"][0]["id"], "new");
            assert_eq!(left(&folder), vec!["mosaic.json".to_string()]);
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// `inspect_list_destination` refuses directories and links without following them (#4795).
        #[test]
        fn list_destination_refuses_directory_and_link() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-list-link-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();

            let as_dir = folder.join("dir.json");
            std::fs::create_dir(&as_dir).unwrap();
            assert!(inspect_list_destination(&as_dir).is_err());

            let target = folder.join("real.json");
            let valid = serde_json::to_vec(&json!({"type": "FeatureCollection", "features": [sample_entry("a", "a.tif")]})).unwrap();
            std::fs::write(&target, &valid).unwrap();
            let linked = folder.join("linked.json");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &linked).unwrap();
            #[cfg(windows)]
            {
                let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&linked).arg(&as_dir).output().unwrap();
                assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
            }
            let err = inspect_list_destination(&linked).err().expect("linked list destination must be refused");
            #[cfg(windows)]
            let _ = std::fs::remove_dir(&linked);
            assert!(err.contains("isn't a regular file"), "{err}");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// When two runs share a folder, the second run does not reuse a tile from an unfinished
        /// first run, and cancelling the first run never deletes the tile published by the second
        /// run (#4795).
        #[test]
        fn cancelled_run_does_not_expose_or_remove_tile_published_by_concurrent_run() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-shared-cancel-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, seen) = mpsc::channel();
            let (release, go) = mpsc::channel();
            let server = serve_with(&["first", "slow"], "slow", 2 << 20, reached, go, None, None);
            let base = server.base.clone();

            let stop = Arc::new(Stop::default());
            let flag = stop.clone();
            let folder_a = folder.clone();
            let base_a = base.clone();
            let run_a = std::thread::Builder::new()
                .spawn(move || {
                    let s = Session::new(crate::Project::default());
                    let items = json!([
                        {"url": format!("{base_a}/first.json")},
                        {"url": format!("{base_a}/slow.json")}
                    ]);
                    let work = download_work(&s, &json!({"items": items, "folder": folder_a, "list": "a.json"})).unwrap();
                    let _installed = rustgis_data::progress::install(Some(flag));
                    work()
                })
                .unwrap();

            // test-wait: server signals once Run A finished staging `first` and reached `slow`; timeout only stops a failed test
            seen.recv_timeout(PATIENCE).expect("Run A did not reach slow item");

            // While Run A is still running, `first`'s final path must not exist yet (staged privately).
            let (first_name, _) = file_name("first", &format!("{base}/first.tif"), "image/tiff");
            let first_path = folder.join(&first_name);
            assert!(!first_path.exists(), "unfinished run exposed {} before commit", first_path.display());

            // Run B downloads `first` and publishes `b.json` in the same folder.
            let s = Session::new(crate::Project::default());
            let run_b = download_work(&s, &json!({"items": [{"url": format!("{base}/first.json")}], "folder": folder, "list": "b.json"}))
                .unwrap()()
            .unwrap();
            assert_eq!((run_b.answer["downloaded"].as_u64(), run_b.answer["reused"].as_u64()), (Some(1), Some(0)));
            assert!(first_path.is_file());
            assert!(folder.join("b.json").is_file());

            // Cancel Run A and let it unwind: Run B's published tile and list must survive intact,
            // and Run A's private temp files must be cleaned up.
            stop.0.store(true, Ordering::Relaxed);
            let _ = release.send(());
            let res_a = run_a.join().unwrap();
            assert_eq!(res_a.err().as_deref(), Some("cancelled"));
            assert_eq!(std::fs::read(&first_path).unwrap(), vec![7u8; 1024]);
            assert!(folder.join("b.json").is_file());
            assert!(!folder.join("a.json").exists());
            let mut entries = left(&folder);
            entries.sort();
            let mut expected = vec![first_name, "b.json".to_string()];
            expected.sort();
            assert_eq!(entries, expected, "leftover staging files after cancel");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// Two concurrent runs downloading the same tile into a shared folder both finish cleanly:
        /// the second to commit sees `AlreadyExists`, keeps the already-published regular file as
        /// reused, and discards its own staging copy without clobbering (#4795).
        #[test]
        fn concurrent_runs_sharing_a_folder_both_succeed_without_clobber() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-shared-both-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, seen) = mpsc::channel();
            let (release, go) = mpsc::channel();
            let server = serve_with(&["first", "slow"], "slow", 2 << 20, reached, go, None, None);
            let base = server.base.clone();

            let folder_a = folder.clone();
            let base_a = base.clone();
            let run_a = std::thread::Builder::new()
                .spawn(move || {
                    let s = Session::new(crate::Project::default());
                    let items = json!([
                        {"url": format!("{base_a}/first.json")},
                        {"url": format!("{base_a}/slow.json")}
                    ]);
                    download_work(&s, &json!({"items": items, "folder": folder_a, "list": "a.json"})).unwrap()()
                })
                .unwrap();

            // test-wait: server signals once Run A finished staging `first` and reached `slow`; timeout only stops a failed test
            seen.recv_timeout(PATIENCE).expect("Run A did not reach slow item");

            let s = Session::new(crate::Project::default());
            let run_b = download_work(&s, &json!({"items": [{"url": format!("{base}/first.json")}], "folder": folder, "list": "b.json"}))
                .unwrap()()
            .unwrap();
            assert_eq!((run_b.answer["downloaded"].as_u64(), run_b.answer["reused"].as_u64()), (Some(1), Some(0)));

            // Release Run A to complete without cancellation.
            let _ = release.send(());
            let res_a = run_a.join().unwrap().unwrap();
            assert_eq!((res_a.answer["downloaded"].as_u64(), res_a.answer["reused"].as_u64()), (Some(1), Some(1)));
            assert!(folder.join("a.json").is_file());
            assert!(folder.join("b.json").is_file());
            let entries = left(&folder);
            assert_eq!(entries.len(), 4, "two tiles + two lists, no temp files: {entries:?}");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// Two items naming the same asset in one run only fetch and stage it once (#4795).
        #[test]
        fn duplicate_items_in_one_run_fetch_only_once() {
            let folder = std::env::temp_dir().join(format!("rustgis-stac-dup-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, _) = mpsc::channel();
            let (_, go) = mpsc::channel();
            let tif_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let server = serve_with(&["first"], "", 2 << 20, reached, go, None, Some(tif_requests.clone()));
            let s = Session::new(crate::Project::default());
            let u = json!({"url": format!("{}/first.json", server.base)});
            let done = download_work(&s, &json!({"items": [u.clone(), u], "folder": folder})).unwrap()().unwrap();
            assert_eq!((done.answer["downloaded"].as_u64(), done.answer["reused"].as_u64()), (Some(1), Some(0)));
            assert_eq!(tif_requests.load(Ordering::Relaxed), 1, "duplicate asset was fetched twice");
            let _ = std::fs::remove_dir_all(&folder);
        }

        /// A reuse-only run with no `list` does not probe or write into the destination folder, so
        /// it succeeds even when the folder is read-only; new lists and missing tiles probe once
        /// before downloading, while replacing an existing list with all tiles reused skips the
        /// no-clobber probe (#4795).
        #[test]
        fn reuse_only_run_succeeds_without_writing_to_read_only_folder() {
            let reset_probes = || ATOMIC_PROBE_CALLS.with(|c| c.set(0));
            let probe_count = || ATOMIC_PROBE_CALLS.with(std::cell::Cell::get);

            let folder = std::env::temp_dir().join(format!("rustgis-stac-readonly-reuse-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            let (reached, _) = mpsc::channel();
            let (_, go) = mpsc::channel();
            let tif_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let server = serve_with(&["first", "second"], "", 2 << 20, reached, go, None, Some(tif_requests.clone()));
            let s = Session::new(crate::Project::default());
            let first = json!({"url": format!("{}/first.json", server.base)});
            let second = json!({"url": format!("{}/second.json", server.base)});

            // 1. Initial download of a missing tile probes once before fetching.
            reset_probes();
            let initial = download_work(&s, &json!({"items": [first.clone()], "folder": folder})).unwrap()().unwrap();
            assert_eq!((initial.answer["downloaded"].as_u64(), initial.answer["reused"].as_u64()), (Some(1), Some(0)));
            assert_eq!(tif_requests.load(Ordering::Relaxed), 1);
            assert_eq!(probe_count(), 1, "missing tile must trigger exactly one capability probe");

            // 2. Writing a brand-new list (`ListTarget::New`) with all tiles reused probes upfront once.
            reset_probes();
            let new_list =
                download_work(&s, &json!({"items": [first.clone()], "folder": folder, "list": "mosaic.json"})).unwrap()().unwrap();
            assert_eq!((new_list.answer["downloaded"].as_u64(), new_list.answer["reused"].as_u64()), (Some(0), Some(1)));
            assert_eq!(probe_count(), 1, "new list must probe upfront once");

            // 3. Replacing an existing list (`ListTarget::Existing`) with all tiles reused skips the no-clobber probe.
            reset_probes();
            let existing_list =
                download_work(&s, &json!({"items": [first.clone()], "folder": folder, "list": "mosaic.json"})).unwrap()().unwrap();
            assert_eq!((existing_list.answer["downloaded"].as_u64(), existing_list.answer["reused"].as_u64()), (Some(0), Some(1)));
            assert_eq!(probe_count(), 0, "replacing an existing list with all tiles reused needs no no-clobber probe");

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
            }

            // 4. Re-running with only the already-present tile and no list performs 0 probes and succeeds even read-only.
            reset_probes();
            let reused = download_work(&s, &json!({"items": [first.clone()], "folder": folder})).unwrap()().unwrap();
            assert_eq!((reused.answer["downloaded"].as_u64(), reused.answer["reused"].as_u64()), (Some(0), Some(1)));
            assert_eq!(tif_requests.load(Ordering::Relaxed), 1, "reuse-only run should not re-fetch");
            assert_eq!(probe_count(), 0, "reuse-only run with no list must not probe the folder");

            // 5. On Unix (when not running as root), requesting a missing tile in the read-only folder
            //    fails fast at the capability probe before fetching `second.tif`.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let probe = folder.join(".ro-check");
                let enforces_readonly = match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
                    Ok(_) => {
                        let _ = std::fs::remove_file(&probe);
                        false
                    }
                    Err(_) => true,
                };
                if enforces_readonly {
                    reset_probes();
                    let Err(err) = download_work(&s, &json!({"items": [first.clone(), second.clone()], "folder": folder})).unwrap()()
                    else {
                        panic!("expected read-only folder refusal for missing tile");
                    };
                    assert!(err.contains(&folder.display().to_string()), "{err}");
                    assert_eq!(probe_count(), 1);
                    assert_eq!(tif_requests.load(Ordering::Relaxed), 1, "missing tile should not be fetched when folder is read-only");
                }
                let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755));
            }

            // 6. When writable again, downloading a second missing tile probes once (not per item).
            reset_probes();
            let added = download_work(&s, &json!({"items": [first, second], "folder": folder})).unwrap()().unwrap();
            assert_eq!((added.answer["downloaded"].as_u64(), added.answer["reused"].as_u64()), (Some(1), Some(1)));
            assert_eq!(probe_count(), 1);
            assert_eq!(tif_requests.load(Ordering::Relaxed), 2);
            let _ = std::fs::remove_dir_all(&folder);
        }
    }
}
