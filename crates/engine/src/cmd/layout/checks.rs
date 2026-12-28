//! What adding or changing a layout element says of it after reading its frame's layers: a legend's
//! fit, a frame's shape, a profile's gaps. Said by the command itself, except where the layout
//! view draws the page on a thread of its own: there they wait for that drawing, which reads the
//! same layers on its copy of the maps and can be stopped (#6128).

use rustgis_data::loss::LossCode;
use rustgis_map::Map;
use rustgis_map::layout::Layout;

use crate::Session;

/// Something said of one element once its layers are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementCheck {
    /// What a legend loses in its box, and what its headings name that it doesn't show.
    LegendFit,
    /// The latter alone.
    LegendHeadings,
    /// Why a frame isn't shaped by a layer's polygons, or what thinning their outline left out.
    FrameShape,
    /// Why a profile isn't drawn, or is read at fewer samples than its raster's cells.
    Profile,
}

/// The checks a command left to the drawing of the page.
#[derive(Default)]
pub(crate) struct ElementChecks {
    /// The layout ([`Layout::instance_id`]) whose page is drawn off the interface's thread.
    drawn_off_frame: Option<u64>,
    /// The layout, the element and what to say of it, in the order asked for.
    waiting: Vec<(u64, u32, ElementCheck)>,
}

/// What a check says, for the session it is of to say.
#[derive(Default)]
pub struct Said(Vec<(Option<LossCode>, String)>);

impl Said {
    pub(in crate::cmd::layout) fn warn(&mut self, text: impl Into<String>) {
        self.0.push((None, text.into()));
    }

    pub(in crate::cmd::layout) fn loss(&mut self, code: LossCode, text: String) {
        self.0.push((Some(code), text));
    }
}

/// Reads the layers each check needs in `maps` and gives what to say. An element that is gone says
/// nothing.
pub fn check_elements(layout: &Layout, maps: &mut [Map], checks: &[(u32, ElementCheck)]) -> Said {
    let mut said = Said::default();
    for &(id, check) in checks {
        match check {
            ElementCheck::LegendFit => super::legend::check_legend(layout, maps, id, true, &mut said),
            ElementCheck::LegendHeadings => super::legend::check_legend(layout, maps, id, false, &mut said),
            ElementCheck::FrameShape => super::frame::check_frame_shape(layout, maps, id, &mut said),
            ElementCheck::Profile => super::profile::check_profile(layout, maps, id, &mut said),
        }
    }
    said
}

/// Says `check` of element `id` of layout `li`: now, or with the page's next drawing when that is
/// off the interface's thread ([`Session::check_elements_with_page`]).
pub(in crate::cmd::layout) fn say(s: &mut Session, li: usize, id: u32, check: ElementCheck) {
    let Some(layout) = s.project.layouts.get(li) else { return };
    let of = layout.instance_id();
    if s.element_checks.drawn_off_frame == Some(of) {
        // The drawing says what it finds of every profile itself.
        if check == ElementCheck::Profile {
            return;
        }
        let waiting = &mut s.element_checks.waiting;
        // The whole of a legend covers its headings.
        waiting.retain(|w| *w != (of, id, check) && (check != ElementCheck::LegendFit || *w != (of, id, ElementCheck::LegendHeadings)));
        if check != ElementCheck::LegendHeadings || !waiting.contains(&(of, id, ElementCheck::LegendFit)) {
            waiting.push((of, id, check));
        }
        return;
    }
    let said = check_elements(layout, &mut s.project.maps, &[(id, check)]);
    s.say_element_checks(said);
}

impl Session {
    /// From here on, what a command would say of an element of `layout` ([`Layout::instance_id`])
    /// after reading its layers waits for [`Session::take_element_checks`], which its page's
    /// drawing off the interface's thread calls; none, and each command says it itself. Gives what
    /// was set, to put back after a command: only the interface's own commands wait, as the
    /// Assistant's, a plugin's and a script's answer with their notices.
    pub fn check_elements_with_page(&mut self, layout: Option<u64>) -> Option<u64> {
        std::mem::replace(&mut self.element_checks.drawn_off_frame, layout)
    }

    /// The checks waiting for the drawing of `layout`, which are then its to say, or to give back
    /// ([`Session::keep_element_checks`]). Those of a layout no longer there are let go.
    pub fn take_element_checks(&mut self, layout: u64) -> Vec<(u32, ElementCheck)> {
        let layouts = &self.project.layouts;
        self.element_checks.waiting.retain(|(of, ..)| layouts.iter().any(|l| l.instance_id() == *of));
        let mut taken = Vec::new();
        self.element_checks.waiting.retain(|&(of, id, check)| {
            if of == layout {
                taken.push((id, check));
            }
            of != layout
        });
        taken
    }

    /// Puts back the checks of a drawing that was stopped, or was of an earlier revision, for the
    /// next one; before those asked for since.
    pub fn keep_element_checks(&mut self, layout: u64, checks: Vec<(u32, ElementCheck)>) {
        let waiting = &mut self.element_checks.waiting;
        let kept: Vec<_> = checks.into_iter().map(|(id, check)| (layout, id, check)).filter(|w| !waiting.contains(w)).collect();
        waiting.splice(0..0, kept);
    }

    /// Says what checks found.
    pub fn say_element_checks(&mut self, said: Said) {
        for (code, text) in said.0 {
            match code {
                Some(code) => self.notify_loss(code, text.into()),
                None => self.warn(text),
            }
        }
    }
}
