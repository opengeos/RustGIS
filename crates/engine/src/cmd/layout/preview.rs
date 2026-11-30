//! The sheet `layout.publication` would make, drawn without touching the project (#3475).

use rustgis_render::layout::{PageInfo, PagePending};
use serde_json::Value;

use crate::Session;

/// The resolution a preview is drawn at.
pub const PREVIEW_DPI: f64 = 36.0;

/// A publication sheet as it would be made.
pub struct PublicationPreview {
    pub pixmap: tiny_skia::Pixmap,
    /// What was still on its way when it was drawn.
    pub pending: PagePending,
    /// What `layout.publication` warns of and says, and what the drawing left out.
    pub warnings: Vec<String>,
}

/// A copy of `s` to run `layout.publication` on: what the command reads of the session, with the
/// logins already open (it opens none). Its streamed layers are read anew
/// ([`rustgis_map::Map::detach_reads`]).
pub(crate) fn preview_copy(s: &Session) -> Session {
    let mut project = s.project.clone();
    for m in &mut project.maps {
        m.detach_reads();
    }
    let mut copy = Session::new(project);
    copy.set_extensions(s.extensions().clone());
    copy.connections = s.connections.clone();
    copy.web_logins = s.web_logins.borrowing_open();
    for (origin, id) in s.database_logins.web_selections() {
        copy.database_logins.select(crate::connections::WEB, origin, id);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        copy.requests_into = Some(s.diagnostics.capture());
    }
    (copy.view_size, copy.active_layer, copy.opened) = (s.view_size, s.active_layer, s.opened);
    (copy.in_place_wait, copy.raster_defaults, copy.offers_grid_downloads, copy.auto_cache) =
        (s.in_place_wait, s.raster_defaults.clone(), s.offers_grid_downloads, s.auto_cache);
    copy.layout_favourite.clone_from(&s.layout_favourite);
    copy.layout_arrangements.clone_from(&s.layout_arrangements);
    // The copy shares this session's rows, which this session already counts (#2431).
    copy.undo_memory.memory = None;
    copy.undo_memory.use_readers(s.undo_memory.readers());
    copy.sync_policy_generation();
    copy
}

/// The sheet `layout.publication` with `params` would make, drawn at [`PREVIEW_DPI`] without
/// waiting for what is still on its way; `s` doesn't change. Its refusal is the error. The command
/// reads streamed layers as it does when run on `s`.
pub fn publication_preview(s: &Session, params: &Value) -> Result<PublicationPreview, String> {
    let mut copy = preview_copy(s);
    let made = copy.run("layout.publication", params)?;
    let layout = copy.project.layouts.last().ok_or("no layout")?.clone();
    let info = PageInfo { page: 1, pages: 1, page_name: String::new() };
    let (drawn, said) =
        rustgis_render::shadows_said(|| rustgis_render::layout::render_preview(&layout, &mut copy.project.maps, PREVIEW_DPI, &info));
    let (pixmap, mut pending) = drawn?;
    // Cast shadows still being worked out are content on its way too.
    pending.frames |= said.to_come;
    // What Create answers, then what it says as notices, then what the drawing left out.
    let mut warnings: Vec<String> =
        made["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect();
    warnings.extend(copy.notices.iter().map(|n| n.text.clone()));
    warnings.extend(said.notices);
    Ok(PublicationPreview { pixmap, pending, warnings })
}
