//! What the errors of a drawing's layers are said as, by the map view and by every export alike.

use rustgis_map::Map;

/// The notices for a drawing's error, one for each of its kinds (joined by "; "), each with the
/// key it is said once under: its layer and its kind without counts ([`tile_error_kind`]), as the
/// counts change each time the map moves or a page is drawn again.
pub fn tile_error_notices(map: &Map, e: &str) -> Vec<(String, String)> {
    let (layer, why) = error_layer(map, e);
    why.split("; ")
        .map(|kind| {
            let notice = if layer.is_empty() { kind.to_string() } else { format!("{layer}: {kind}") };
            (format!("{layer}\0{}", tile_error_kind(kind)), notice)
        })
        .collect()
}

/// A drawing's error (`"{layer}: {why}"`, see [`crate::Rendered::tile_errors`]) as the layer it names
/// and why. The layer is the longest name of `map`'s tile or data layers the error starts with,
/// so a layer named "Imagery: 2020" isn't taken for one named "Imagery". An error naming none of
/// them is split at its first ": "; one without any is all why.
pub(crate) fn error_layer<'a>(map: &Map, e: &'a str) -> (&'a str, &'a str) {
    let named = map
        .tiles
        .iter()
        .map(|t| t.name.as_str())
        .chain(map.layers.iter().map(|l| l.name.as_str()))
        .filter_map(|n| Some((e.get(..n.len())?, e.strip_prefix(n)?.strip_prefix(": ")?)))
        .max_by_key(|(layer, _)| layer.len());
    named.or_else(|| e.split_once(": ")).unwrap_or(("", e))
}

/// Tile error reason `e` without its counts of tiles ("12 tiles left out", "3 tiles are partial",
/// "2 warped tile components left out" each become `#`) or what follows the host in the
/// addresses it names (each tile's differs, by its z/x/y): what it says beside them, the layer,
/// the server and the reason, is its kind.
pub fn tile_error_kind(e: &str) -> String {
    let unaddressed = without_urls(e);
    let mut out = String::with_capacity(unaddressed.len());
    let mut rest = unaddressed.as_str();
    while let Some(i) = rest.find(|c: char| c.is_ascii_digit()) {
        let (head, tail) = rest.split_at(i);
        out.push_str(head);
        let n = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
        let (digits, after) = tail.split_at(n);
        let starts_word = !out.ends_with(|c: char| c.is_alphanumeric() || c == '.' || c == ',');
        if starts_word && (after.starts_with(" tiles ") || after.starts_with(" warped tile")) {
            out.push('#');
        } else {
            out.push_str(digits);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `e` with the rest of each web address in it after its host (`http://` or `https://`, any case,
/// up to the next space or its end) replaced by `/…`: the path and query, which name the tile,
/// go; the server stays, so another server's failure is a kind of its own.
fn without_urls(e: &str) -> String {
    // ASCII lower case keeps each byte where it is, so positions in it are positions in `e`.
    let lower = e.to_ascii_lowercase();
    let mut out = String::with_capacity(e.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find("http://").into_iter().chain(lower[at..].find("https://")).min().map(|i| at + i) {
        out.push_str(&e[at..i]);
        let end = e[i..].find(char::is_whitespace).map_or(e.len(), |n| i + n);
        let url = &e[i..end];
        let host_from = url.find("://").map_or(0, |n| n + 3);
        let host_end = url[host_from..].find(['/', '?', '#']).map_or(url.len(), |n| host_from + n);
        out.push_str(&url[..host_end]);
        if host_end < url.len() {
            out.push_str("/…");
        }
        at = end;
    }
    out.push_str(&e[at..]);
    out
}

#[cfg(test)]
mod tests {
    use rustgis_map::{Map, TileKind, TileLayer};

    /// An error is said under the layer it names, whatever colons the name holds, each kind under
    /// a key of its own that no count changes.
    #[test]
    fn errors_are_said_under_the_layers_own_name() {
        let mut map = Map::new("Map");
        map.tiles = ["Imagery", "Imagery: 2020", "Imagery: 2021"]
            .map(|n| TileLayer::new(n, TileKind::Raster, "https://t.test/{z}/{x}/{y}"))
            .to_vec();
        let said = |e: &str| super::tile_error_notices(&map, e);
        let a = said("Imagery: 2020: 3 tiles left out: refused; sprite left out");
        assert_eq!(
            a.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
            ["Imagery: 2020: 3 tiles left out: refused", "Imagery: 2020: sprite left out"]
        );
        let b = said("Imagery: 2021: 3 tiles left out: refused; sprite left out");
        assert!(a.iter().all(|(k, _)| b.iter().all(|(other, _)| k != other)), "{a:?} {b:?}");
        assert_eq!(a, said("Imagery: 2020: 3 tiles left out: refused; sprite left out"));
        assert_eq!(a[0].0, said("Imagery: 2020: 9 tiles left out: refused")[0].0, "another count, the same kind");
        assert_eq!(said("Roads: refused")[0].1, "Roads: refused", "no such layer: its first colon");
        assert_eq!(said("refused")[0].1, "refused");
    }
}
