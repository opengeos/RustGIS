//! Full access still asks before accessing app-managed files or files used to load a plugin.

use super::{effects::PLACE_KEYS, plan::Node};
use serde_json::Value;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

pub(super) fn uses_protected_files(node: &Node) -> bool {
    let mut paths = node.file_places.iter().map(String::as_str).collect::<Vec<_>>();
    if !parameters(&node.params, &mut paths, 0) {
        return true;
    }
    if paths.is_empty() {
        return false;
    }

    let Some(startup_paths) = rustgis_plugins::store::startup_paths() else { return true };
    let roots: Vec<_> = [rustgis_data::dirs::config_dir(), rustgis_data::dirs::app_data_dir(), rustgis_plugins::store::dir()]
        .into_iter()
        .flatten()
        .chain(startup_paths)
        .chain(rustgis_plugins::list().iter().filter_map(|plugin| plugin.dir().map(Path::to_path_buf)))
        .collect();
    let Some(roots) = roots.iter().map(|path| resolved(path)).collect::<Option<Vec<_>>>() else { return true };

    let needs_review = |path: &str| !path.is_empty() && touches_root(Path::new(path), &roots);
    paths.into_iter().any(|path| needs_review(path) || (path.trim() != path && needs_review(path.trim())))
}

/// Check the location being opened and the directory holding its name. A link inside a
/// protected folder might point outside it, where its target can still affect the app.
fn touches_root(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(place) = resolved(path) else { return true };
    let parent = path.parent().and_then(resolved);
    roots.iter().any(|root| place.starts_with(root) || parent.as_ref().is_some_and(|parent| parent.starts_with(root)))
}

fn parameters<'a>(params: &'a Value, paths: &mut Vec<&'a str>, depth: usize) -> bool {
    match params {
        Value::Object(object) if depth < 16 => object.iter().all(|(key, value)| {
            if !matches!(key.as_str(), "url" | "uri" | "connection")
                && PLACE_KEYS.contains(&key.as_str())
                && let Some(path) = value.as_str()
            {
                paths.push(path);
            }
            parameters(value, paths, depth + 1)
        }),
        Value::Array(array) if depth < 16 => array.iter().all(|value| parameters(value, paths, depth + 1)),
        Value::Object(_) | Value::Array(_) => false,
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
