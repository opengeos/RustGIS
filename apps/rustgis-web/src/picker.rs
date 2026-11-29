//! Browser file-picker extension filters, shared with `ui-egui` so desktop and browser filters
//! cannot drift.

use rustgis_ui_egui::{GEOLIBRE_EXTS, ITEM_EXTS, PROJECT_EXTS};

/// Returns the static extension filter list for a named picker `purpose`, when it uses one.
pub(crate) fn filter_extensions(purpose: &str) -> Option<&'static [&'static str]> {
    match purpose {
        "project" => Some(PROJECT_EXTS),
        "item" => Some(ITEM_EXTS),
        // Browser extension filters match ASCII case-insensitively.
        "shapefile" => Some(&["shp", "dbf", "shx", "prj", "cpg", "cst", "zip"]),
        // The GeoLibre import offers what the desktop does: GeoLibre projects only.
        "geolibre" => Some(GEOLIBRE_EXTS),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The browser picker re-exports `ui-egui`'s canonical project and item extension slices.
    #[test]
    fn browser_picker_extensions_match_ui_egui_lists() {
        assert_eq!(filter_extensions("project"), Some(rustgis_ui_egui::PROJECT_EXTS));
        assert_eq!(filter_extensions("item"), Some(rustgis_ui_egui::ITEM_EXTS));
        assert_eq!(filter_extensions("geolibre"), Some(rustgis_ui_egui::GEOLIBRE_EXTS));
        assert_eq!(filter_extensions("unknown"), None);
    }

    /// Loose Shapefiles and dBASE tables can be picked with every code-page spelling.
    #[test]
    fn shapefile_picker_accepts_code_page_declarations() {
        use rustgis_ui_egui::rustgis_engine::data::io::declaration_paths;
        use std::path::Path;

        let extensions = filter_extensions("shapefile").unwrap();
        for name in ["parcels.shp", "owners.dbf"] {
            let path = Path::new(name);
            assert!(extensions.contains(&path.extension().unwrap().to_str().unwrap()));
            for part in declaration_paths(path) {
                let declaration = part.extension().unwrap().to_str().unwrap();
                assert!(extensions.iter().any(|ext| ext.eq_ignore_ascii_case(declaration)));
            }
        }
    }
}
