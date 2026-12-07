//! Full access still asks before accessing app-managed files or files used to load a plugin.

use super::plan::Node;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub(super) fn uses_protected_files(node: &Node, roots: &std::cell::OnceCell<Option<Vec<PathBuf>>>) -> bool {
    !matches!(held_place(node, roots), Held::No)
}

/// What holds a file operation back at Full access ([`uses_protected_files`]).
pub(super) enum Held<'a> {
    No,
    /// The files it reads or writes can't all be listed before it runs (or one has no name).
    Unlisted,
    /// The app's own folders couldn't be listed.
    UnknownRoots,
    /// This file is in, or links into, the app's settings, data or plugin folders.
    Protected(&'a Path),
}

pub(super) fn held_place<'a>(node: &'a Node, roots: &std::cell::OnceCell<Option<Vec<PathBuf>>>) -> Held<'a> {
    let Some(paths) = node.file_places.as_ref().filter(|paths| !paths.iter().any(|path| path.as_os_str().is_empty())) else {
        return Held::Unlisted;
    };
    let Some(roots) = roots.get_or_init(protected_roots) else { return Held::UnknownRoots };
    match paths.iter().find(|path| touches_root(path, roots)) {
        Some(path) => Held::Protected(path),
        None => Held::No,
    }
}

/// Whether `path` is in, or links into, RustGIS's own folders, or they couldn't be listed.
pub(super) fn guarded(path: &Path, roots: &std::cell::OnceCell<Option<Vec<PathBuf>>>) -> bool {
    roots.get_or_init(protected_roots).as_ref().is_none_or(|roots| touches_root(path, roots))
}

fn protected_roots() -> Option<Vec<PathBuf>> {
    let startup_paths = rustgis_plugins::store::startup_paths()?;
    [rustgis_data::dirs::config_dir(), rustgis_data::dirs::app_data_dir(), rustgis_plugins::store::dir()]
        .into_iter()
        .flatten()
        .chain(startup_paths)
        .chain(rustgis_plugins::list().iter().filter_map(|plugin| plugin.dir().map(Path::to_path_buf)))
        .try_fold(Vec::new(), |mut roots, path| {
            let absolute = std::path::absolute(&path).ok()?;
            let resolved = resolved(&absolute)?;
            if absolute != resolved {
                roots.push(absolute);
            }
            roots.push(resolved);
            Some(roots)
        })
}

/// A path can enter a protected folder and leave again through a link. Check its spelling
/// as well as the resolved location and its existing ancestors.
fn touches_root(path: &Path, roots: &[PathBuf]) -> bool {
    let Ok(absolute) = std::path::absolute(path) else { return true };
    let under_root = |place: &Path| roots.iter().any(|root| place.starts_with(root));
    if under_root(&absolute) {
        return true;
    }
    let Some(place) = resolved(&absolute) else { return true };
    under_root(&place) || absolute.ancestors().skip(1).filter_map(|parent| parent.canonicalize().ok()).any(|parent| under_root(&parent))
}

/// Resolves existing ancestors and links. A dangling link, an unreadable path, or a missing
/// component followed by `..` needs a review.
fn resolved(path: &Path) -> Option<PathBuf> {
    let absolute = std::path::absolute(path).ok()?;
    let mut path = absolute.as_path();
    let mut absent = Vec::new();
    loop {
        match path.canonicalize() {
            Ok(mut known) => {
                known.extend(absent.into_iter().rev());
                return Some(known);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if std::fs::symlink_metadata(path).is_ok() {
                    return None;
                }
                let Component::Normal(name) = path.components().next_back()? else { return None };
                absent.push(name);
                path = path.parent()?;
            }
            Err(_) => return None,
        }
    }
}
