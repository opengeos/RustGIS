//! Full access still asks before accessing app-managed files or files used to load a plugin.

use super::{effects::PLACE_KEYS, plan::Node};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub(super) fn uses_protected_files(node: &Node, roots: &std::cell::OnceCell<Option<Vec<PathBuf>>>) -> bool {
    let mut paths = node.file_places.iter().map(String::as_str).filter(|path| !path.trim().is_empty()).collect::<Vec<_>>();
    if !parameters(&node.params, &mut paths, false, 0) || !paths.iter().any(|path| !path.contains("://")) {
        return true;
    }

    let Some(roots) = roots.get_or_init(protected_roots) else { return true };
    paths.into_iter().any(|path| {
        let trimmed = path.trim();
        touches_root(Path::new(path), roots)
            || (trimmed != path && touches_root(Path::new(trimmed), roots))
            || trimmed.strip_prefix("file://").is_some_and(|path| touches_root(Path::new(path), roots))
    })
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

fn parameters<'a>(params: &'a Value, paths: &mut Vec<&'a str>, named: bool, depth: usize) -> bool {
    match params {
        Value::Object(object) if depth < 16 => object.iter().all(|(key, value)| {
            let named = PLACE_KEYS.iter().any(|place| place.eq_ignore_ascii_case(key))
                && !["url", "uri", "connection"].iter().any(|remote| remote.eq_ignore_ascii_case(key));
            parameters(value, paths, named, depth + 1)
        }),
        Value::Array(array) if depth < 16 => array.iter().all(|value| parameters(value, paths, named, depth + 1)),
        Value::Object(_) | Value::Array(_) => false,
        Value::String(path) => {
            if !path.trim().is_empty() && (named || crate::cmd::items::looks_like_path(path)) {
                paths.push(path);
            }
            true
        }
        _ => true,
    }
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
