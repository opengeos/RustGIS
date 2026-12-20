//! Geometry problems in Needs attention: what the latest Check Geometry found in a layer, kept
//! for the session beside the layer it checked and never saved. A check runs only when asked
//! (`gp.run` with `checkGeometry`), never on load or edit; after another project is opened there
//! is no result, so nothing is listed until the check runs again.
//!
//! Only the flagged features are kept, each as its fingerprint, id, row and problems
//! ([`rustgis_analysis::findings::Flagged`], 32 bytes): memory follows what the check found, never
//! the layer. A row counts them; the features are listed only when asked for
//! (`attention.features`), a page at a time.

use super::{AttentionKind, name_taken};
use crate::{Project, Session};
use rustgis_analysis::findings::{self, Flagged, GeometryFindings, LayerStamp, PROBLEMS, Scope};
use rustgis_data::error::ErrorCode;
use rustgis_data::subject::{Fingerprint, Subject};
use rustgis_map::graphics::count as thousands;
use rustgis_map::{Layer, Map};
use serde_json::{Value, json};
use std::collections::HashMap;

/// The most features one request lists (`attention.features`).
pub const MAX_LISTED: usize = 500;
/// The features a request lists when it doesn't say how many.
pub const LISTED: usize = 50;
/// The most vertices one request fingerprints again to tell whether flagged features changed
/// since the check (after an edit, on the window's thread): about 26 ms of hashing (1 million
/// vertices took about 13 ms in a release build). Past it the request is refused.
pub const FINGERPRINTED_PER_REQUEST: usize = 2_000_000;

/// The latest Check Geometry result of each layer this session, by the layer's live identity
/// ([`Layer::instance_id`]): a layer that takes a removed one's id never shows its result, and
/// Undo of a removal brings the layer back with it. Each is of the project it was made in
/// ([`Session::opened`]) and shown only while that project is open; the others are let go once a
/// command has run to the end ([`GeometryChecks::follow`]).
#[derive(Default)]
pub struct GeometryChecks {
    by_layer: HashMap<u64, Held>,
    /// Counts the results kept, so each has its own [`GeometryAttention::generation`].
    landed: u64,
}

struct Held {
    findings: Box<GeometryFindings>,
    /// The features with each problem, in [`PROBLEMS`] order.
    counts: [u32; PROBLEMS.len()],
    /// An earlier check of the same layer this session flagged features.
    earlier_flagged: bool,
    /// The latest check covered everything the earlier result did and found nothing: what was
    /// flagged was fixed.
    fixed: bool,
    /// A partial check was folded into an earlier result across a change to the layer's geometry
    /// ([`merge`]): what it kept of the earlier one may be out of date, even after Undo brings the
    /// geometry it was stamped with back. Needs rechecking until a check of the whole layer.
    stale: bool,
    generation: u64,
    /// The project it was made in ([`Session::opened`]).
    opened: u64,
}

impl GeometryChecks {
    /// Keeps what a run found as its layer's result. A check of the whole layer replaces the
    /// earlier result; one of only some features (a selection, or what a definition query keeps)
    /// updates it for those alone ([`merge`]). A result whose layer isn't known (no stamp, as for a
    /// file given by its path) isn't kept, nor one whose layer is no longer in the project.
    ///
    /// `opened` is the session's project now ([`Session::opened`]), which the result belongs to.
    /// Those of an earlier project stay until the command ends ([`GeometryChecks::follow`]), so a
    /// script that opens a project, checks it and then fails, rolled back to the earlier project,
    /// shows that project's results again.
    ///
    /// Fails when the memory to fold a partial check into the earlier result can't be had: the
    /// earlier result is kept as it was, and the caller says the row wasn't updated.
    pub(crate) fn land(
        &mut self,
        mut findings: Box<GeometryFindings>,
        project: &Project,
        opened: u64,
    ) -> Result<(), std::collections::TryReserveError> {
        let Some(stamp) = findings.layer.as_ref() else { return Ok(()) };
        let instance = stamp.instance;
        if !project.maps.iter().flat_map(|map| &map.layers).any(|layer| layer.instance_id() == instance) {
            return Ok(());
        }
        let mut earlier_flagged = false;
        // Whether this check read every feature the earlier result covered: a check of the whole
        // layer always has; one of some rows only while the two read the same rows.
        let mut covers_earlier = true;
        let mut stale = false;
        if let Some(earlier) = self.by_layer.remove(&instance).filter(|earlier| earlier.opened == opened) {
            earlier_flagged = earlier.earlier_flagged || !earlier.findings.flagged.is_empty();
            let aligned = rows_align(findings.layer.as_ref(), earlier.findings.layer.as_ref());
            covers_earlier = match (&findings.covered, &earlier.findings.covered) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(now), Some(before)) => aligned && before.iter().all(|row| now.binary_search(row).is_ok()),
            };
            match merge(&mut findings, &earlier.findings) {
                Ok(Merged::Aligned) => stale = earlier.stale,
                Ok(Merged::Crossed) => stale = true,
                Ok(Merged::Nothing) => {}
                Err(e) => {
                    // No memory to fold the two together: the earlier result stays as it was.
                    self.by_layer.insert(instance, earlier);
                    return Err(e);
                }
            }
        }
        let mut counts = [0u32; PROBLEMS.len()];
        for flagged in &findings.flagged {
            for i in flagged.problems.indices() {
                if let Some(n) = counts.get_mut(i) {
                    *n = n.saturating_add(1);
                }
            }
        }
        let fixed = earlier_flagged && covers_earlier && findings.flagged.is_empty();
        self.landed = self.landed.wrapping_add(1);
        self.by_layer.insert(instance, Held { findings, counts, earlier_flagged, fixed, stale, generation: self.landed, opened });
        Ok(())
    }

    /// Lets go the results of projects other than the session's now, once a command has run to
    /// the end (and a failed one has rolled back to the project before it).
    pub(crate) fn follow(&mut self, opened: u64) {
        if self.by_layer.values().any(|held| held.opened != opened) {
            self.by_layer.retain(|_, held| held.opened == opened);
            self.by_layer.shrink_to_fit();
        }
    }

    /// The memory the results hold.
    pub fn held_bytes(&self) -> usize {
        self.by_layer.values().map(|held| std::mem::size_of::<Held>() + held.findings.held_bytes()).sum::<usize>()
            + self.by_layer.capacity() * (std::mem::size_of::<u64>() + std::mem::size_of::<Held>())
    }

    /// The layer's result, if it was made in the project open now (`opened`).
    fn of(&self, layer: &Layer, opened: u64) -> Option<&Held> {
        self.by_layer.get(&layer.instance_id()).filter(|held| held.opened == opened)
    }

    /// Whether the layer's latest check this session found nothing where an earlier one found
    /// something, having read every feature the earlier result covered: what was flagged was fixed.
    /// Only while the layer still holds the geometry the clean check read: after Undo or an edit
    /// to a geometry it isn't known to be fixed any more (an attribute edit keeps it).
    pub fn fixed(&self, layer: &Layer, opened: u64) -> bool {
        self.of(layer, opened)
            .is_some_and(|held| held.fixed && !held.stale && held.findings.layer.as_ref().is_some_and(|stamp| current(stamp, layer)))
    }
}

/// Whether two checks of a layer read the same rows: the layer held whole, with the same geometry
/// (any edit to a geometry or to which rows there are gives it another identity). A layer read in
/// place holds the rows in view, which follow the view, so its rows never count as the same.
fn rows_align(now: Option<&LayerStamp>, then: Option<&LayerStamp>) -> bool {
    match (now.and_then(|s| s.geometry.as_ref()), then.and_then(|s| s.geometry.as_ref())) {
        (Some(a), Some(b)) => a.ptr_eq(b),
        _ => false,
    }
}

/// Folds an earlier result of the same layer into a partial check's (`new.covered` set). While the
/// two read the same rows ([`rows_align`]), the rows the check read are as it found them (those now
/// clean drop out, new ones are added), the earlier result's flagged features at rows it didn't
/// read keep their earlier state, and what the two cover together is what the result covers. When
/// the layer's geometry changed between them, rows may not line up, so nothing earlier is dropped
/// for its row: every earlier flagged feature stays but one the check flagged again (same id and
/// fingerprint), the result covers the rows the check read, and it needs rechecking until a check
/// of the whole layer. A check of the whole layer, or of data that replaced what the earlier one
/// read, keeps nothing of it. Fails, changing nothing, when the memory to fold them can't be had.
fn merge(new: &mut GeometryFindings, earlier: &GeometryFindings) -> Result<Merged, std::collections::TryReserveError> {
    #[cfg(test)]
    if tests::MERGE_FAILS.with(std::cell::Cell::get) {
        // As when the memory can't be had: an impossible reservation's error.
        Vec::<u8>::new().try_reserve(usize::MAX)?;
    }
    let (Some(covered), Some(then)) = (new.covered.as_ref(), earlier.layer.as_ref()) else { return Ok(Merged::Nothing) };
    if new.layer.as_ref().is_none_or(|now| then.replacement != now.replacement) {
        return Ok(Merged::Nothing);
    }
    if rows_align(new.layer.as_ref(), Some(then)) {
        let kept: Vec<&Flagged> =
            earlier.flagged.iter().filter(|f| f.row == u32::MAX || covered.binary_search(&u64::from(f.row)).is_err()).collect();
        let mut rows = Vec::new();
        if let Some(before) = &earlier.covered {
            rows.try_reserve_exact(before.len().saturating_add(covered.len()))?;
            rows.extend_from_slice(before);
            rows.extend_from_slice(covered);
        }
        new.flagged.try_reserve_exact(kept.len())?;
        new.flagged.extend(kept);
        new.flagged.shrink_to_fit();
        let scope = then.scope;
        match &earlier.covered {
            // The earlier check read them all: together, they still have.
            None => {
                new.covered = None;
                new.checked = new.of;
            }
            Some(_) => {
                if let Some(now) = new.layer.as_mut()
                    && scope != now.scope
                {
                    now.scope = Scope::Several;
                }
                rows.sort_unstable();
                rows.dedup();
                rows.shrink_to_fit();
                new.checked = rows.len().min(new.of);
                new.covered = (new.checked < new.of).then_some(rows);
            }
        }
    } else {
        // One for one: each feature the check flagged again stands for at most one earlier entry
        // with its id and fingerprint, so identical duplicates both stay when one is flagged again.
        let mut again: Vec<(u64, Fingerprint)> = Vec::new();
        again.try_reserve_exact(new.flagged.len())?;
        again.extend(new.flagged.iter().map(|f| (f.id, f.fingerprint)));
        again.sort_unstable();
        let mut matched: Vec<bool> = Vec::new();
        matched.try_reserve_exact(again.len())?;
        matched.resize(again.len(), false);
        let mut kept: Vec<&Flagged> = Vec::new();
        kept.try_reserve_exact(earlier.flagged.len())?;
        for f in &earlier.flagged {
            let key = (f.id, f.fingerprint);
            let first = again.partition_point(|k| *k < key);
            let free = (first..again.len()).take_while(|i| again.get(*i) == Some(&key)).find(|i| matched.get(*i) == Some(&false));
            match free.and_then(|i| matched.get_mut(i)) {
                Some(slot) => *slot = true,
                None => kept.push(f),
            }
        }
        new.flagged.try_reserve_exact(kept.len())?;
        new.flagged.extend(kept);
        new.flagged.shrink_to_fit();
        // The result keeps the new check's own geometry stamp, so rows of the two frames are never
        // joined later; what it kept of the earlier one may be out of date, so `land` marks it
        // stale until a check of the whole layer.
        return Ok(Merged::Crossed);
    }
    Ok(Merged::Aligned)
}

/// What [`merge`] kept of the earlier result.
enum Merged {
    /// Nothing: the check read the whole layer, or another data than the earlier one did.
    Nothing,
    /// Its features at rows the check didn't read: the two read the same rows.
    Aligned,
    /// Every feature but those the check flagged again: the geometry changed between the two.
    Crossed,
}

/// Whether a result still describes what the layer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The layer holds the geometry the check read.
    Open,
    /// Its geometry or rows changed after the check (an edit, or its data replaced): the result may
    /// no longer be right until the check runs again.
    NeedsRechecking,
}

impl Status {
    pub fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::NeedsRechecking => "needs-rechecking",
        }
    }
}

/// Stamps a Check Geometry result with the layer it read, as the run's snapshot held it. When the
/// check read a copy converted into another system (`converted`), the flagged features are
/// fingerprinted again from the geometry the layer holds, row for row, as a later look compares.
/// `extent` says the run had a processing extent, which narrows a layer read without a selection.
pub(crate) fn stamp(findings: &mut GeometryFindings, layer: Option<&Layer>, converted: bool, extent: bool) {
    let Some(layer) = layer else {
        findings.layer = None;
        return;
    };
    if converted {
        let features = &layer.dataset.features;
        for flagged in &mut findings.flagged {
            let held = usize::try_from(flagged.row).ok().and_then(|row| features.row(row)).filter(|f| f.id() == flagged.id);
            if let Some(feature) = held {
                flagged.fingerprint = Fingerprint::of_geometry(feature.geometry());
            }
        }
    }
    findings.layer = Some(LayerStamp {
        instance: layer.instance_id(),
        replacement: layer.replacement_revision(),
        geometry: (!layer.is_streamed()).then(|| layer.dataset.features.geometry_key()),
        scope: scope(findings, layer, extent),
    });
}

/// Why a check read only some of a layer's features, as far as can be told without reading them:
/// its selection alone, its definition query alone, or else (a processing extent, or more than
/// one of them) [`Scope::Several`], which says only how many.
fn scope(findings: &GeometryFindings, layer: &Layer, extent: bool) -> Scope {
    let selection = !findings.ignored_selection && !layer.selection.is_empty();
    // The extent narrows only a layer read without its selection.
    let extent = extent && !selection;
    let query = layer.definition_query.as_deref().is_some_and(|q| !q.trim().is_empty());
    match (selection, query, extent) {
        (true, false, _) => Scope::Selection,
        (false, true, false) => Scope::Query,
        _ => Scope::Several,
    }
}

/// The layer `stamp` was made of, still holding what was read then: the same live layer with the
/// same contents and, for one held whole, the same geometry (any edit to a geometry or to which
/// rows there are replaces its identity, and Undo brings the old one back). A layer read in place
/// from its file holds only the rows in view, which follow the view, not edits: it counts as
/// unchanged while its contents are.
fn current(stamp: &LayerStamp, layer: &Layer) -> bool {
    layer.instance_id() == stamp.instance
        && layer.replacement_revision() == stamp.replacement
        && match (&stamp.geometry, layer.is_streamed()) {
            (Some(key), false) => key.ptr_eq(&layer.dataset.features.geometry_key()),
            (None, true) => true,
            _ => false,
        }
}

/// A layer's flagged features, as a row of Needs attention.
pub struct GeometryAttention<'a> {
    pub map: &'a Map,
    pub layer: &'a Layer,
    findings: &'a GeometryFindings,
    counts: &'a [u32; PROBLEMS.len()],
    generation: u64,
    pub status: Status,
    /// An earlier map has the same name, so `map.activate` can't reach this one.
    map_name_taken: bool,
    /// Its data was replaced after the check: the ids it kept are another data's.
    replaced: bool,
}

/// A command a geometry row offers, bound to its layer.
#[derive(Clone, Debug, PartialEq)]
pub enum GeometryAction {
    /// Select the flagged features still as checked at their rows (`attention.select`).
    Select { layer: u32 },
    /// Repair Geometry on the layer, by its name (`gp.run`).
    Repair { name: String },
    /// Run Check Geometry on it again, by its name (`gp.run`): on the whole layer, whatever is
    /// selected (`"selectedOnly": false`), so Select flagged then Check again doesn't check only
    /// the features it selected.
    CheckAgain { name: String },
}

impl GeometryAction {
    pub fn command(&self) -> &'static str {
        match self {
            Self::Select { .. } => "attention.select",
            Self::Repair { .. } | Self::CheckAgain { .. } => "gp.run",
        }
    }

    pub fn params(&self) -> Value {
        match self {
            Self::Select { layer } => json!({"layer": layer, "kind": KIND_ID}),
            Self::Repair { name } => json!({"tool": "repairGeometry", "params": {"input": name}}),
            Self::CheckAgain { name } => json!({"tool": "checkGeometry", "params": {"input": name, "selectedOnly": false}}),
        }
    }
}

const KIND_ID: &str = AttentionKind::GeometryInvalid.spec().id;

impl GeometryAttention<'_> {
    pub fn kind(&self) -> AttentionKind {
        AttentionKind::GeometryInvalid
    }

    /// Which check this row is of: another run of Check Geometry on the layer gives another.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// How many features the check flagged.
    pub fn count(&self) -> usize {
        self.findings.flagged.len()
    }

    /// How many features it checked, of how many the layer had, when it checked only some of
    /// them (a selection, or what a definition query keeps).
    pub fn partial(&self) -> Option<(usize, usize)> {
        (self.findings.checked < self.findings.of).then_some((self.findings.checked, self.findings.of))
    }

    /// Which features a partial result ([`GeometryAttention::partial`]) covers: the selected ones,
    /// those the definition query keeps, or, over several checks, some of each.
    pub fn scope(&self) -> Scope {
        self.findings.layer.as_ref().map_or(Scope::Query, |stamp| stamp.scope)
    }

    /// The flagged features with each kind of problem, by its id and plain words, most first.
    pub fn problems(&self) -> Vec<(&'static str, &'static str, usize)> {
        let mut problems: Vec<_> = PROBLEMS
            .iter()
            .zip(self.counts)
            .filter(|(_, n)| **n > 0)
            .map(|((id, words), n)| (*id, *words, usize::try_from(*n).unwrap_or(usize::MAX)))
            .collect();
        problems.sort_by_key(|a| std::cmp::Reverse(a.2));
        problems
    }

    /// The row's actions: none while its map can't be told from an earlier one of the same name;
    /// the tools only while no other layer of its map has its name (they find their input by
    /// name); selecting only while the ids it kept are the layer's own.
    pub fn actions(&self) -> Vec<GeometryAction> {
        if self.map_name_taken {
            return Vec::new();
        }
        let named = self.map.layers.iter().filter(|other| other.name.eq_ignore_ascii_case(&self.layer.name)).count() == 1;
        let mut actions = Vec::new();
        if !self.replaced {
            actions.push(GeometryAction::Select { layer: self.layer.id });
        }
        if named {
            actions.push(GeometryAction::Repair { name: self.layer.name.clone() });
            actions.push(GeometryAction::CheckAgain { name: self.layer.name.clone() });
        }
        actions
    }

    /// The row's cause, in English: how many features have problems, and of which features, when
    /// the check read only some of them. The window's Needs attention says the same, translated.
    pub fn cause(&self) -> String {
        let n = self.count();
        let count = thousands(n);
        let Some((checked, of)) = self.partial() else {
            return if n == 1 { "1 feature has invalid geometry.".to_string() } else { format!("{count} features have invalid geometry.") };
        };
        let (checked, of) = (thousands(checked), thousands(of));
        let have = if n == 1 { "1 has".to_string() } else { format!("{count} have") };
        let read = match self.scope() {
            Scope::Selection => format!("Checked only the {checked} selected of its {of} features"),
            Scope::Query => format!("Checked only the {checked} of its {of} features its definition query keeps"),
            Scope::Several => format!("Checked only {checked} of its {of} features"),
        };
        format!("{read}: {have} invalid geometry. The rest weren't checked.")
    }

    pub(crate) fn row(&self) -> Value {
        let spec = self.kind().spec();
        let problems: serde_json::Map<String, Value> = self.problems().into_iter().map(|(id, _, n)| (id.to_string(), json!(n))).collect();
        let actions: Vec<_> = self.actions().iter().map(|action| json!({"cmd": action.command(), "params": action.params()})).collect();
        json!({
            "kind": spec.id,
            "map": self.map.name,
            "subject": Subject::Layer { id: self.layer.id },
            "count": self.count(),
            "status": self.status.id(),
            "cause": self.cause(),
            "action": spec.action,
            "guide": self.kind().doc_url(),
            "details": {"checked": self.findings.checked, "of": self.findings.of, "problems": problems},
            "actions": actions,
        })
    }

    /// Where each flagged feature `wanted` keeps is in the layer now, and whether its geometry is
    /// still what was checked, looking only at the row it had when checked: the cost is the
    /// features asked for, whatever the layer's size, so it can run on the window's thread. While
    /// the layer is as checked ([`Status::Open`]) each is at its row then. After an edit, the row
    /// holding its id has it as checked when its geometry has its fingerprint (feature ids needn't
    /// be unique: a shared id is told apart by its shape there), else changed. A feature no longer
    /// at its row (moved by a delete or an insert, or deleted) isn't found: Check Geometry run again
    /// lists it again if it is still flagged, and a repaired or deleted one drops out. A layer read in place holds its rows for the view, perhaps in another system
    /// than the check read: at its row with its id is all that can be told of it.
    ///
    /// Telling whether a geometry changed hashes it whole, so the vertices to hash are summed
    /// first, and past [`FINGERPRINTED_PER_REQUEST`] the request is refused before any is hashed.
    fn locate<'b>(&self, wanted: impl Iterator<Item = &'b Flagged>) -> Result<Vec<(&'b Flagged, Option<usize>, Now)>, String> {
        if self.replaced {
            return Ok(wanted.map(|f| (f, None, Now::NotFound)).collect());
        }
        let features = &self.layer.dataset.features;
        let (open, streamed) = (self.status == Status::Open, self.layer.is_streamed());
        let hinted: Vec<(&Flagged, Option<usize>)> = wanted
            .map(|f| (f, usize::try_from(f.row).ok().filter(|row| features.row(*row).is_some_and(|feature| feature.id() == f.id))))
            .collect();
        if !open && !streamed {
            let vertices = hinted
                .iter()
                .filter_map(|(_, row)| features.geometry((*row)?))
                .map(rustgis_data::Geometry::coord_count)
                .fold(0usize, usize::saturating_add);
            #[cfg(not(test))]
            let cap = FINGERPRINTED_PER_REQUEST;
            #[cfg(test)]
            let cap = tests::FINGERPRINT_CAP.with(std::cell::Cell::get).unwrap_or(FINGERPRINTED_PER_REQUEST);
            if vertices > cap {
                return Err(format!(
                    "{} changed since the check and its flagged features are too large to compare here ({} vertices): run Check Geometry again",
                    self.layer.name,
                    thousands(vertices)
                ));
            }
        }
        Ok(hinted
            .into_iter()
            .map(|(f, hint)| match hint {
                Some(row) if open || streamed || Fingerprint::of_geometry(features.geometry(row)) == f.fingerprint => {
                    (f, Some(row), Now::AsChecked)
                }
                Some(row) => (f, Some(row), Now::Changed),
                None => (f, None, Now::NotFound),
            })
            .collect())
    }

    /// The flagged features from `offset`, at most `limit` of them (see [`FeaturePage`]), or why
    /// they can't be compared with the layer here ([`FINGERPRINTED_PER_REQUEST`]).
    pub fn features(&self, offset: usize, limit: usize) -> Result<FeaturePage, String> {
        let flagged = &self.findings.flagged;
        let page = flagged.iter().skip(offset).take(limit.min(MAX_LISTED));
        // Describing checks each geometry again: at most [`findings::DESCRIBED_PER_PAGE`] of work
        // (vertices, rings and parts) a request, so a page of 500 costs no more than one of 50
        // large ones.
        let mut budget = findings::DESCRIBED_PER_PAGE;
        let features: Vec<FeatureRow> = self
            .locate(page)?
            .into_iter()
            .map(|(flagged, row, now)| {
                let geometry = row.and_then(|row| self.layer.dataset.features.geometry(row));
                let cost = geometry.map_or(0, findings::describing_cost);
                let describe = now == Now::AsChecked && findings::describable(geometry, flagged.problems) && cost <= budget;
                if describe {
                    budget -= cost;
                }
                let detail = describe.then(|| findings::describe(geometry)).filter(|d| !d.is_empty());
                FeatureRow { flagged: *flagged, row, now, detail }
            })
            .collect();
        let offset = offset.min(flagged.len());
        let after = flagged.len().saturating_sub(offset + features.len());
        Ok(FeaturePage { offset, features, before: offset, after })
    }

    /// The commands a listed feature offers: zoom to it and select it, bound to its row as checked,
    /// id and fingerprint, so another flagged feature of the same shape (even with its id) isn't
    /// taken with it. None for one changed since the check: its row may hold another feature with
    /// its id, which a delete moved there.
    pub fn feature_actions(&self, feature: &FeatureRow) -> Vec<FeatureAction> {
        if self.map_name_taken || self.replaced || feature.now != Now::AsChecked {
            return Vec::new();
        }
        let (layer, row, id, fingerprint) = (self.layer.id, feature.flagged.row, feature.flagged.id, feature.flagged.fingerprint);
        vec![FeatureAction::ZoomTo { layer, row, id, fingerprint }, FeatureAction::Select { layer, row, id, fingerprint }]
    }

    pub(crate) fn page(&self, offset: usize, limit: usize) -> Result<Value, String> {
        let page = self.features(offset, limit)?;
        let features: Vec<Value> = page
            .features
            .iter()
            .map(|feature| {
                let actions: Vec<_> = self
                    .feature_actions(feature)
                    .iter()
                    .map(|action| json!({"cmd": action.command(), "params": action.params()}))
                    .collect();
                json!({
                    "subject": Subject::Feature { layer: self.layer.id, fingerprint: feature.flagged.fingerprint },
                    "id": feature.flagged.id,
                    "problems": feature.flagged.problems.ids().collect::<Vec<_>>(),
                    "problem": feature.flagged.problems.words().collect::<Vec<_>>().join("; "),
                    "detail": feature.detail,
                    "now": feature.now.id(),
                    "actions": actions,
                })
            })
            .collect();
        Ok(json!({
            "kind": self.kind().spec().id,
            "map": self.map.name,
            "subject": Subject::Layer { id: self.layer.id },
            "count": self.count(),
            "status": self.status.id(),
            "offset": page.offset,
            "features": features,
            "omitted": page.before + page.after,
        }))
    }
}

/// A page of a row's flagged features.
pub struct FeaturePage {
    pub offset: usize,
    pub features: Vec<FeatureRow>,
    /// The flagged features before the page and after it, which it doesn't list.
    pub before: usize,
    pub after: usize,
}

/// One flagged feature, as the layer holds it now.
pub struct FeatureRow {
    pub flagged: Flagged,
    /// Its row in the layer now, when it is there.
    pub row: Option<usize>,
    pub now: Now,
    /// What is wrong with it, made again from its geometry when that is still what was checked
    /// and small enough to check again on the window's thread ([`findings::describable`]), while
    /// the request's [`findings::DESCRIBED_PER_PAGE`] lasts; otherwise its problems' names stand
    /// for it.
    pub detail: Option<String>,
}

/// What became of a flagged feature since the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    /// Its geometry is what was checked.
    AsChecked,
    /// Its geometry changed after the check.
    Changed,
    /// Not at its row as checked: moved (rows before it deleted or added) or deleted, its layer's
    /// data replaced, or for a layer read in place, outside the part read for the view. Check
    /// Geometry run again lists it again if it is still flagged.
    NotFound,
}

impl Now {
    pub fn id(self) -> &'static str {
        match self {
            Self::AsChecked => "asChecked",
            Self::Changed => "changed",
            Self::NotFound => "notFound",
        }
    }
}

/// A command a listed feature offers, bound to its row as checked, id and fingerprint: identical
/// flagged features (same id and shape) are told apart by their rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    ZoomTo { layer: u32, row: u32, id: u64, fingerprint: Fingerprint },
    Select { layer: u32, row: u32, id: u64, fingerprint: Fingerprint },
}

impl FeatureAction {
    pub fn command(&self) -> &'static str {
        match self {
            Self::ZoomTo { .. } => "attention.zoomTo",
            Self::Select { .. } => "attention.select",
        }
    }

    pub fn params(&self) -> Value {
        let (Self::ZoomTo { layer, row, id, fingerprint } | Self::Select { layer, row, id, fingerprint }) = self;
        json!({"layer": layer, "kind": KIND_ID, "fingerprint": fingerprint, "id": id, "row": row})
    }
}

/// The geometry rows of the project: one per layer whose latest check flagged features. Visits
/// only what the checks kept and each layer's identity: no feature is read.
pub fn rows<'a>(project: &'a Project, checks: &'a GeometryChecks, opened: u64) -> impl Iterator<Item = GeometryAttention<'a>> + 'a {
    project.maps.iter().enumerate().flat_map(move |(i, map)| {
        map.layers.iter().filter_map(move |layer| {
            let held = checks.of(layer, opened)?;
            let findings = held.findings.as_ref();
            if findings.flagged.is_empty() {
                return None;
            }
            let stamp = findings.layer.as_ref()?;
            let status = if !held.stale && current(stamp, layer) { Status::Open } else { Status::NeedsRechecking };
            Some(GeometryAttention {
                map,
                layer,
                findings,
                counts: &held.counts,
                generation: held.generation,
                status,
                map_name_taken: name_taken(project, i, map),
                replaced: layer.replacement_revision() != stamp.replacement,
            })
        })
    })
}

/// The row of the active map's layer `layer` for `kind`, or why there is none.
fn row_of<'a>(s: &'a Session, p: &Value) -> Result<GeometryAttention<'a>, String> {
    let kind = p.get("kind").and_then(Value::as_str).ok_or("kind is required: the row's kind, \"geometry-invalid\"")?;
    if AttentionKind::from_id(kind) != Some(AttentionKind::GeometryInvalid) {
        return Err(ErrorCode::InvalidParameter
            .message(format!("kind must be \"geometry-invalid\", the only kind whose features are listed, not '{kind}'")));
    }
    let id = s.layer_id(p)?;
    let layer = s.map().layer(id).ok_or("no such layer")?;
    let instance = layer.instance_id();
    rows(&s.project, &s.geometry_checks, s.opened).find(|row| row.layer.instance_id() == instance).ok_or_else(|| {
        format!("nothing needs attention for {}'s geometry: Check Geometry hasn't flagged any of its features this session", layer.name)
    })
}

/// `attention.features`: a page of a row's flagged features.
pub(crate) fn listed(s: &mut Session, p: &Value) -> crate::CmdResult {
    let count = |key: &str, default: usize| -> Result<usize, String> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(default),
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| ErrorCode::InvalidParameter.message(format!("{key} must be a whole number, 0 or more"))),
        }
    };
    let (offset, limit) = (count("offset", 0)?, count("limit", LISTED)?);
    if limit == 0 || limit > MAX_LISTED {
        return Err(ErrorCode::InvalidParameter.message(format!("limit must be 1 to {MAX_LISTED}")));
    }
    row_of(s, p)?.page(offset, limit)
}

/// The rows of the layer that hold the flagged features `p` names: all of them, or those with its
/// `fingerprint` (and its feature `id`, when given). Also how many of them no row holds.
fn flagged_rows(s: &Session, p: &Value) -> Result<(u32, Vec<usize>, usize), String> {
    let row = row_of(s, p)?;
    if row.replaced {
        return Err(format!(
            "{}'s data was replaced after Check Geometry ran, so the features it flagged aren't these: run Check Geometry again",
            row.layer.name
        ));
    }
    let fingerprint = match p.get("fingerprint") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_str()
                .ok_or_else(|| ErrorCode::InvalidParameter.message("fingerprint must be text: 32 hexadecimal digits"))?
                .parse::<Fingerprint>()
                .map_err(|e| ErrorCode::InvalidParameter.message(e))?,
        ),
    };
    let id = match p.get("id") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| ErrorCode::InvalidParameter.message("id must be a feature id: a whole number"))?),
    };
    let at = match p.get("row") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| ErrorCode::InvalidParameter.message("row must be the feature's row as checked: a whole number"))?,
        ),
    };
    if (id.is_some() || at.is_some()) && fingerprint.is_none() {
        return Err(ErrorCode::InvalidParameter.message("id and row need fingerprint: the feature's, from its subject"));
    }
    let wanted =
        row.findings.flagged.iter().filter(|f| {
            fingerprint.is_none_or(|fp| f.fingerprint == fp) && id.is_none_or(|id| f.id == id) && at.is_none_or(|at| f.row == at)
        });
    let found = row.locate(wanted)?;
    if found.is_empty() {
        return Err(format!("Check Geometry flagged no feature of {} with that fingerprint", row.layer.name));
    }
    // One feature by its row: taken only while that row still holds it as checked.
    if at.is_some() && found.iter().any(|(_, _, now)| *now != Now::AsChecked) {
        return Err(format!(
            "{} no longer holds that feature at its row as checked (changed, moved or deleted since the check): run Check Geometry again; it is listed again if it is still flagged",
            row.layer.name
        ));
    }
    // Only features as checked at their rows: a changed one's row may now hold another feature
    // with its id (a delete moved it there), so it is counted, not taken.
    let missing = found.iter().filter(|(_, _, now)| *now != Now::AsChecked).count();
    let mut rows: Vec<usize> = found.into_iter().filter(|(_, _, now)| *now == Now::AsChecked).filter_map(|(_, at, _)| at).collect();
    rows.sort_unstable();
    rows.dedup();
    Ok((row.layer.id, rows, missing))
}

/// What a selection or zoom left out: features no longer as checked at their rows (changed, moved
/// or deleted), or outside what a layer read in place holds for the view.
fn say_missing(s: &mut Session, layer: u32, missing: usize) {
    if missing == 0 {
        return;
    }
    let (name, streamed) = s.map().layer(layer).map_or((String::new(), false), |l| (l.name.clone(), l.is_streamed()));
    let text = match (missing == 1, streamed) {
        (true, true) => "1 of the flagged features is outside the part of it read for the view".to_string(),
        (false, true) => format!("{} of the flagged features are outside the part of it read for the view", thousands(missing)),
        (true, false) => {
            "1 of the flagged features is no longer as checked at its row (changed, moved or deleted since the check): run Check Geometry again: it is listed again if it is still flagged".to_string()
        }
        (false, false) => format!(
            "{} of the flagged features are no longer as checked at their rows (changed, moved or deleted since the check): run Check Geometry again: those still flagged are listed again",
            thousands(missing)
        ),
    };
    s.notify(format!("{text}: {name}"), false);
}

/// `attention.select`: selects the flagged features still as checked at their rows, or those with
/// a fingerprint, and says how many weren't.
pub(crate) fn select(s: &mut Session, p: &Value) -> crate::CmdResult {
    let (layer, rows, missing) = flagged_rows(s, p)?;
    let n = rows.len();
    crate::cmd::select::set(s, layer, rows, crate::cmd::select::Mode::New);
    s.active_layer = Some(layer);
    say_missing(s, layer, missing);
    Ok(json!({"selected": n, "missing": missing}))
}

/// `attention.zoomTo`: zooms to the flagged feature with a fingerprint, as the layer holds it now.
pub(crate) fn zoom_to(s: &mut Session, p: &Value) -> crate::CmdResult {
    if p.get("fingerprint").is_none_or(Value::is_null) {
        return Err(ErrorCode::InvalidParameter.message("fingerprint is required: the feature's, from its subject"));
    }
    let (layer, rows, missing) = flagged_rows(s, p)?;
    let extent = s.map().layer(layer).map(|l| l.rows_extent(rows.iter().copied())).unwrap_or_default();
    if extent.is_empty() {
        say_missing(s, layer, missing);
        return Err(if rows.is_empty() {
            "the feature is no longer as checked at its row (changed, moved or deleted), or not in the part of the layer read for the view: run Check Geometry again: it is listed again if it is still flagged".to_string()
        } else {
            "the feature has no shape to zoom to".to_string()
        });
    }
    if extent.width() == 0.0 && extent.height() == 0.0 {
        s.zoom_to_point(extent.center(), &crate::cmd::search::around(extent.center()));
    } else {
        s.zoom_to(&extent);
    }
    Ok(json!({"features": rows.len()}))
}

#[cfg(test)]
mod tests {
    use crate::{Project, Session};

    thread_local! {
        /// Makes the next merges fail as when their memory can't be had.
        pub(super) static MERGE_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// A smaller [`super::FINGERPRINTED_PER_REQUEST`], so small features can pass it.
        pub(super) static FINGERPRINT_CAP: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }
    use rustgis_data::{Dataset, Feature, Field, FieldType, Geometry, GeometryType, Value as V};
    use rustgis_geom::Coord;
    use serde_json::{Value, json};

    fn ring(points: &[(f64, f64)]) -> Geometry {
        Geometry::Polygon(vec![vec![points.iter().map(|&(x, y)| Coord::new(x, y)).collect()]])
    }

    /// A ring that crosses itself, `at` degrees east.
    fn bowtie(at: f64) -> Geometry {
        ring(&[(at, 0.0), (at + 1.0, 1.0), (at + 1.0, 0.0), (at, 1.0), (at, 0.0)])
    }

    fn square(at: f64) -> Geometry {
        ring(&[(at, 0.0), (at + 1.0, 0.0), (at + 1.0, 1.0), (at, 1.0), (at, 0.0)])
    }

    /// A session with `name`: a polygon layer of these shapes, in this order.
    fn session_with(name: &str, shapes: Vec<Geometry>) -> Session {
        let mut s = Session::new(Project::default());
        add(&mut s, name, shapes);
        s
    }

    fn add(s: &mut Session, name: &str, shapes: Vec<Geometry>) -> u32 {
        let mut ds = Dataset::new(name, GeometryType::Polygon, vec![Field::new("n", FieldType::Integer)]);
        for (i, shape) in shapes.into_iter().enumerate() {
            ds.push(Some(shape), vec![V::Int(i as i64)]);
        }
        crate::cmd::layer::add_dataset(s, ds)
    }

    fn check(s: &mut Session, input: &str) {
        s.run("gp.run", &json!({"tool": "checkGeometry", "params": {"input": input}})).unwrap();
    }

    fn rows(s: &mut Session) -> Vec<Value> {
        let rows = s.run("project.needsAttention", &Value::Null).unwrap();
        rows.as_array().unwrap().clone()
    }

    #[test]
    fn a_check_gives_one_row_for_the_layer_with_its_count_and_a_clean_layer_none() {
        let mut s = session_with("Parcels", vec![square(0.0), bowtie(2.0), square(4.0), bowtie(6.0)]);
        let clean = add(&mut s, "Clean", vec![square(0.0), square(2.0)]);
        // Nothing until a check runs: never on load.
        assert!(rows(&mut s).is_empty());
        check(&mut s, "Clean");
        assert!(rows(&mut s).is_empty(), "a clean layer has no row");
        check(&mut s, "Parcels");
        let rows = rows(&mut s);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        let id = s.map().layer_by_name("Parcels").unwrap().id;
        assert_ne!(id, clean);
        assert_eq!(row["kind"], "geometry-invalid");
        assert_eq!(row["subject"], json!({"kind": "layer", "id": id}));
        assert_eq!(row["count"], 2);
        assert_eq!(row["status"], "open");
        assert_eq!(row["cause"], "2 features have invalid geometry.");
        assert_eq!(row["details"]["checked"], 4);
        assert_eq!(row["details"]["of"], 4);
        assert_eq!(row["details"]["problems"], json!({"self_intersection": 2}));
        assert_eq!(row["guide"], "https://rustgis.app/user-guide/#geometry-invalid");
        assert_eq!(
            row["actions"],
            json!([
                {"cmd": "attention.select", "params": {"layer": id, "kind": "geometry-invalid"}},
                {"cmd": "gp.run", "params": {"tool": "repairGeometry", "params": {"input": "Parcels"}}},
                {"cmd": "gp.run", "params": {"tool": "checkGeometry", "params": {"input": "Parcels", "selectedOnly": false}}},
            ])
        );
        // Its actions run as given: Select takes the two flagged features.
        for action in row["actions"].as_array().unwrap() {
            s.run(action["cmd"].as_str().unwrap(), &action["params"]).unwrap();
        }
        assert_eq!(s.map().layer(id).unwrap().selection.len(), 2);
    }

    #[test]
    fn the_features_are_listed_a_page_at_a_time_and_say_how_many_are_left_out() {
        let shapes = (0..5).map(|i| bowtie(f64::from(i) * 2.0)).chain([square(20.0)]).collect();
        let mut s = session_with("Parcels", shapes);
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid", "offset": 1, "limit": 2})).unwrap();
        assert_eq!(page["count"], 5);
        assert_eq!(page["offset"], 1);
        assert_eq!(page["omitted"], 3);
        let features = page["features"].as_array().unwrap();
        assert_eq!(features.len(), 2);
        let first = &features[0];
        assert_eq!(first["now"], "asChecked");
        assert_eq!(first["problems"], json!(["self_intersection"]));
        assert_eq!(first["problem"], "A ring crosses or touches itself");
        assert!(first["detail"].as_str().is_some_and(|d| !d.is_empty()), "{first}");
        assert_eq!(first["subject"]["kind"], "feature");
        let fingerprint = first["subject"]["fingerprint"].as_str().unwrap();
        assert_eq!(fingerprint.len(), 32);
        assert_eq!(first["actions"][0]["cmd"], "attention.zoomTo");
        // Past the end: nothing listed, all of them omitted.
        let past = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid", "offset": 9})).unwrap();
        assert_eq!(past["features"], json!([]));
        assert_eq!(past["omitted"], 5);
        for limit in [0, 501] {
            let refused = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid", "limit": limit}));
            assert!(refused.unwrap_err().contains("limit must be 1 to 500"));
        }
        let wrong = s.run("attention.features", &json!({"layer": "Parcels", "kind": "source-unreadable"}));
        assert!(wrong.unwrap_err().contains("geometry-invalid"));
        // A feature's actions select and zoom to that feature alone.
        s.run("attention.select", &first["actions"][1]["params"]).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection.len(), 1);
        s.run("attention.zoomTo", &first["actions"][0]["params"]).unwrap();
        // The row's Select takes them all.
        s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection.len(), 5);
    }

    #[test]
    fn an_edit_after_the_check_needs_rechecking_until_it_is_undone() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0)]);
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s)[0]["status"], "open");
        // An attribute edit leaves the geometry the check read.
        s.run("edit.enable", &json!({"on": true})).unwrap();
        s.run("edit.setValue", &json!({"layer": "Parcels", "row": 1, "field": "n", "value": 7})).unwrap();
        assert_eq!(rows(&mut s)[0]["status"], "open");
        let geometry = json!({"type": "Polygon", "coordinates": [[[2.0, 0.0], [3.0, 0.0], [3.0, 2.0], [2.0, 0.0]]]});
        s.run("edit.setGeometry", &json!({"layer": "Parcels", "row": 1, "geometry": geometry})).unwrap();
        let rows_now = rows(&mut s);
        assert_eq!(rows_now[0]["status"], "needs-rechecking");
        assert_eq!(rows_now[0]["count"], 1, "its rows are kept, not dropped");
        s.run("edit.undo", &Value::Null).unwrap();
        assert_eq!(rows(&mut s)[0]["status"], "open");
        // The flagged feature itself, fixed: it says so when listed.
        let fixed = json!({"type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0]]]});
        s.run("edit.setGeometry", &json!({"layer": "Parcels", "row": 0, "geometry": fixed})).unwrap();
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(page["status"], "needs-rechecking");
        assert_eq!(page["features"][0]["now"], "changed");
        assert_eq!(page["features"][0]["detail"], Value::Null);
        check(&mut s, "Parcels");
        assert!(rows(&mut s).is_empty());
        assert!(s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap(), s.opened));
    }

    #[test]
    fn a_removed_layer_has_no_row_and_its_actions_bind_to_no_other_layer() {
        let mut s = session_with("Parcels", vec![bowtie(0.0)]);
        check(&mut s, "Parcels");
        let row = rows(&mut s)[0].clone();
        let id = s.map().layer_by_name("Parcels").unwrap().id;
        s.run("layer.remove", &json!({"layer": id})).unwrap();
        assert!(rows(&mut s).iter().all(|r| r["kind"] != "geometry-invalid"));
        // Another layer taking its id and name gets nothing of its result.
        let other = add(&mut s, "Parcels", vec![bowtie(0.0)]);
        let select = &row["actions"][0];
        if other == id {
            assert!(s.run("attention.select", &select["params"]).is_err());
            assert!(s.map().layer(other).unwrap().selection.is_empty());
        }
        assert!(rows(&mut s).is_empty());
        // Undo brings the removed layer back, and its row with it.
        s.run("edit.undo", &Value::Null).unwrap();
        s.run("edit.undo", &Value::Null).unwrap();
        assert_eq!(rows(&mut s).len(), 1);
    }

    #[test]
    fn a_layer_whose_data_was_replaced_needs_rechecking_and_offers_no_select() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0)]);
        check(&mut s, "Parcels");
        // Check Geometry's output went on top: the layer checked is found by its name.
        s.map_mut().layers.iter_mut().find(|layer| layer.name == "Parcels").unwrap().touch_replacement();
        let row = rows(&mut s)[0].clone();
        assert_eq!(row["status"], "needs-rechecking");
        assert!(row["actions"].as_array().unwrap().iter().all(|a| a["cmd"] != "attention.select"), "{row}");
        let refused = s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"}));
        assert!(refused.unwrap_err().contains("replaced"));
    }

    #[test]
    fn a_check_of_a_selection_says_it_covered_only_those() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0)]);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1, 2]})).unwrap();
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!(row["count"], 1);
        assert_eq!(row["details"]["checked"], 2);
        assert_eq!(row["details"]["of"], 3);
        assert_eq!(row["cause"], "Checked only the 2 selected of its 3 features: 1 has invalid geometry. The rest weren't checked.");
    }

    #[test]
    fn check_again_checks_the_whole_layer_whatever_is_selected() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0), bowtie(6.0)]);
        check(&mut s, "Parcels");
        let row = rows(&mut s)[0].clone();
        let actions = row["actions"].as_array().unwrap();
        let run = |s: &mut Session, cmd: &str| {
            let action = actions.iter().find(|a| a["cmd"] == cmd && a["params"]["tool"] != "repairGeometry").unwrap();
            s.run(action["cmd"].as_str().unwrap(), &action["params"]).unwrap();
        };
        // Select flagged, then one of them only: Check again still reads all four features.
        run(&mut s, "attention.select");
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1]})).unwrap();
        run(&mut s, "gp.run");
        let row = &rows(&mut s)[0];
        assert_eq!(row["count"], 3);
        assert_eq!(row["details"]["checked"], 4);
        assert_eq!(row["cause"], "3 features have invalid geometry.");
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![1], "the selection stays as it was");
        // The same on its own thread, as the pane runs it.
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::cmd::gp::{tool_complete, tool_start};
            let params = actions.iter().find(|a| a["params"]["tool"] == "checkGeometry").unwrap()["params"]["params"].clone();
            let run = tool_start(&mut s, "checkGeometry", &params).unwrap();
            let (id, done) = (run.id, run.run(&rustgis_analysis::control::Control::new()));
            tool_complete(&mut s, id, done).unwrap();
            s.run("gp.finish", &json!({"id": id})).unwrap();
            assert_eq!(rows(&mut s)[0]["details"]["checked"], 4);
        }
        // Check Geometry itself still checks only the selection: its output has the one feature,
        // and the row keeps what the whole-layer check found of the rest.
        check(&mut s, "Parcels");
        assert_eq!(s.map().layers[0].dataset.features.len(), 1);
        assert_eq!(rows(&mut s)[0]["details"]["checked"], 4);
        assert_eq!(rows(&mut s)[0]["count"], 3);
    }

    fn set_geometry(s: &mut Session, row: usize, shape: &Geometry) {
        assert!(matches!(shape, Geometry::Polygon(_)), "a polygon");
        let Geometry::Polygon(parts) = shape else { return };
        let rings: Vec<Vec<[f64; 2]>> = parts[0].iter().map(|ring| ring.iter().map(|c| [c.x, c.y]).collect()).collect();
        let geometry = json!({"type": "Polygon", "coordinates": rings});
        s.run("edit.setGeometry", &json!({"layer": "Parcels", "row": row, "geometry": geometry})).unwrap();
    }

    /// The review's case: a check of a selection after one of the whole layer updates the result
    /// for the features it read and keeps the rest; only a check covering everything the result
    /// covered can say they were fixed.
    #[test]
    fn a_partial_check_updates_only_the_features_it_read() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0), square(6.0)]);
        check(&mut s, "Parcels");
        let parcels = |s: &Session| s.map().layer_by_name("Parcels").unwrap().instance_id();
        let fixed = |s: &Session| s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap(), s.opened);
        // One clean feature checked: the two bowties are still listed, not fixed.
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [2]})).unwrap();
        check(&mut s, "Parcels");
        let row = rows(&mut s)[0].clone();
        assert_eq!(row["count"], 2);
        assert_eq!(row["status"], "open");
        assert_eq!(row["cause"], "2 features have invalid geometry.", "together the two checks covered every feature");
        assert!(!fixed(&s));
        // The first bowtie fixed and a square made a bowtie, those two checked: the new bowtie is
        // added, and since the geometry changed between the checks, rows may not line up, so
        // nothing found earlier is dropped for its row.
        s.run("select.clear", &json!({})).unwrap();
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 0, &square(0.0));
        set_geometry(&mut s, 3, &bowtie(6.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0, 3]})).unwrap();
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        let listed: Vec<(u64, &str)> =
            page["features"].as_array().unwrap().iter().map(|f| (f["id"].as_u64().unwrap(), f["now"].as_str().unwrap())).collect();
        let id = |row: usize| s.map().layer_by_name("Parcels").unwrap().dataset.features.row(row).unwrap().id();
        assert_eq!(listed, [(id(3), "asChecked"), (id(0), "changed"), (id(1), "asChecked")]);
        // What is kept of the earlier check may be out of date, and the row says it read only
        // the two.
        assert_eq!(page["status"], "needs-rechecking");
        assert_eq!(rows(&mut s)[0]["details"]["checked"], 2);
        // Both bowties fixed, checked by a selection: still listed, and not fixed, since the check
        // read only two of the four features after an edit.
        set_geometry(&mut s, 1, &square(2.0));
        set_geometry(&mut s, 3, &square(6.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1, 3]})).unwrap();
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s)[0]["count"], 3);
        assert!(!fixed(&s));
        // A check of the whole layer that finds nothing: fixed.
        s.run("select.clear", &json!({})).unwrap();
        check(&mut s, "Parcels");
        assert!(fixed(&s), "{}", parcels(&s));
    }

    #[test]
    fn two_partial_checks_cover_what_they_read_together() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0), square(6.0)]);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0, 2]})).unwrap();
        check(&mut s, "Parcels");
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1]})).unwrap();
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!(row["count"], 2);
        assert_eq!(row["details"]["checked"], 3);
        assert_eq!(row["cause"], "Checked only the 3 selected of its 4 features: 2 have invalid geometry. The rest weren't checked.");
    }

    /// A layer of these features, by id and shape, in this order.
    fn session_of(features: Vec<(u64, Geometry)>) -> Session {
        let mut s = Session::new(Project::default());
        let mut ds = Dataset::new("Parcels", GeometryType::Polygon, vec![]);
        ds.features = features.into_iter().map(|(id, shape)| Feature::new(id, Some(shape), vec![])).collect::<Vec<_>>().into();
        crate::cmd::layer::add_dataset(&mut s, ds);
        s
    }

    /// Feature ids needn't be unique: a flagged feature is looked for at its row as checked, and
    /// its fingerprint tells it from another with its id. One that moved isn't found there.
    #[test]
    fn a_flagged_feature_sharing_its_id_is_told_apart_by_its_shape() {
        let mut s = session_of(vec![(5, square(0.0)), (7, square(2.0)), (7, bowtie(4.0))]);
        let ids: Vec<u64> = s.map().layer_by_name("Parcels").unwrap().dataset.features.rows().map(|f| f.id()).collect();
        assert_eq!(ids, [5, 7, 7]);
        check(&mut s, "Parcels");
        let listed = |s: &mut Session| {
            let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
            page["features"][0]["now"].as_str().unwrap().to_string()
        };
        // The other feature with id 7 edited: the bowtie at its row is still as checked.
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 1, &square(2.5));
        assert_eq!(listed(&mut s), "asChecked");
        s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![2], "the bowtie, not the square with its id");
        // The bowtie itself edited: changed.
        set_geometry(&mut s, 2, &square(4.0));
        assert_eq!(listed(&mut s), "changed");
        s.run("edit.undo", &Value::Null).unwrap();
        // The first row deleted: the bowtie moved off its row, so it isn't found, and Select says so.
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        s.run("edit.delete", &Value::Null).unwrap();
        assert_eq!(listed(&mut s), "notFound");
        let selected = s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(selected, json!({"selected": 0, "missing": 1}));
        assert!(s.map().layer_by_name("Parcels").unwrap().selection.is_empty());
    }

    /// The review's case: two rows share an id, a check of the whole layer flags one, and a check
    /// of only the other leaves it flagged, as rows, not ids, say what a check read.
    #[test]
    fn a_partial_check_of_a_feature_sharing_an_id_keeps_the_other_flagged() {
        let mut s = session_of(vec![(7, bowtie(0.0)), (7, square(2.0))]);
        check(&mut s, "Parcels");
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1]})).unwrap();
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!(row["count"], 1);
        assert_eq!(row["status"], "open");
        assert_eq!(row["details"]["checked"], 2);
        assert!(!s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap(), s.opened));
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(page["features"][0]["now"], "asChecked");
    }

    /// A deleted flagged feature whose row now holds another feature with its id: changed, not
    /// taken for it. It offers no actions, and the row's Select leaves it out and counts it.
    #[test]
    fn a_deleted_feature_is_not_taken_for_a_sibling_with_its_id() {
        let mut s = session_of(vec![(7, bowtie(0.0)), (7, square(2.0))]);
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        s.run("edit.delete", &Value::Null).unwrap();
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(page["features"][0]["now"], "changed");
        assert_eq!(page["features"][0]["actions"], json!([]));
        let selected = s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(selected, json!({"selected": 0, "missing": 1}));
        assert!(s.map().layer_by_name("Parcels").unwrap().selection.is_empty(), "not the square");
        let fingerprint = page["features"][0]["subject"]["fingerprint"].clone();
        let zoom = s.run("attention.zoomTo", &json!({"layer": "Parcels", "kind": "geometry-invalid", "fingerprint": fingerprint}));
        assert!(zoom.is_err());
    }

    /// A partial check folded in across an edit keeps the row needing rechecking, even after Undo
    /// brings back the geometry the earlier check read; a check of the whole layer clears it.
    #[test]
    fn a_partial_check_across_an_edit_needs_rechecking_after_undo() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0), bowtie(4.0)]);
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 0, &square(0.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s)[0]["status"], "needs-rechecking");
        s.run("select.clear", &json!({})).unwrap();
        let first = |s: &Session| {
            let layer = s.map().layer_by_name("Parcels").unwrap();
            rustgis_data::subject::Fingerprint::of_geometry(layer.dataset.features.geometry(0))
        };
        let bowtie_print = rustgis_data::subject::Fingerprint::of_geometry(Some(&bowtie(0.0)));
        // Undo the check's output, then the edit.
        for _ in 0..4 {
            if first(&s) == bowtie_print {
                break;
            }
            s.run("edit.undo", &Value::Null).unwrap();
        }
        assert_eq!(first(&s), bowtie_print, "the edit undone");
        assert_eq!(rows(&mut s)[0]["status"], "needs-rechecking");
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!((row["status"].clone(), row["count"].clone()), (json!("open"), json!(2)));
    }

    /// A processing extent narrows a check without a selection or a definition query: the row
    /// says only how many it read, and Check again stays within the extent.
    #[test]
    fn a_check_narrowed_by_the_processing_extent_says_only_how_many() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0), bowtie(4.0)]);
        s.project.gp_env.extent = Some(rustgis_geom::Extent::new(-0.5, -0.5, 3.5, 1.5));
        check(&mut s, "Parcels");
        let row = rows(&mut s)[0].clone();
        assert_eq!(row["cause"], "Checked only 2 of its 3 features: 1 has invalid geometry. The rest weren't checked.");
        let again = row["actions"].as_array().unwrap().iter().find(|a| a["params"]["tool"] == "checkGeometry").unwrap().clone();
        s.run(again["cmd"].as_str().unwrap(), &again["params"]).unwrap();
        assert_eq!(rows(&mut s)[0]["details"]["checked"], 2);
    }

    /// A script that opens another project and then checks a layer of it keeps the result.
    #[test]
    fn a_script_that_opens_a_project_then_checks_keeps_the_result() {
        let mut s = session_with("Old", vec![bowtie(0.0)]);
        check(&mut s, "Old");
        let geojson = json!({"type": "FeatureCollection", "features": [{"type": "Feature", "properties": {}, "geometry":
            {"type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0], [0.0, 0.0]]]}}]});
        let add = json!({"fileName": "parcels.geojson", "text": geojson.to_string(), "name": "Parcels"});
        let run = json!({"tool": "checkGeometry", "params": {"input": "Parcels"}});
        let script = format!("project.new {{}}\nlayer.addDataText {add}\ngp.run {run}");
        s.run("script.run", &json!({"script": script})).unwrap();
        let rows = rows(&mut s);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["subject"]["id"], s.map().layer_by_name("Parcels").unwrap().id);
    }

    /// A partial check that can't be folded into the earlier result for lack of memory leaves the
    /// row as it was and says so, naming the layer.
    #[test]
    fn a_check_that_cant_be_kept_for_lack_of_memory_says_so() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0)]);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s)[0]["details"]["checked"], 1);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1]})).unwrap();
        let mark = s.notice_mark();
        MERGE_FAILS.with(|fails| fails.set(true));
        let ran = s.run("gp.run", &json!({"tool": "checkGeometry", "params": {"input": "Parcels"}}));
        MERGE_FAILS.with(|fails| fails.set(false));
        ran.unwrap();
        let row = &rows(&mut s)[0];
        assert_eq!((row["details"]["checked"].clone(), row["count"].clone()), (json!(1), json!(1)), "the earlier result, unchanged");
        let said: Vec<String> = s.notices_since(mark).iter().map(|n| n.text.clone()).collect();
        assert!(
            said.iter()
                .any(|t| t.starts_with("Parcels: its Needs attention result wasn't updated") && t.ends_with("run Check Geometry again")),
            "{said:?}"
        );
    }

    /// After an edit, telling whether flagged features changed hashes them whole: past the
    /// request's vertex cap, Select flagged and a page are refused with a way out.
    #[test]
    fn comparing_too_many_vertices_after_an_edit_is_refused() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0)]);
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 2, &square(4.5));
        let select = json!({"layer": "Parcels", "kind": "geometry-invalid"});
        // Two bowties of 5 vertices each: 10 to compare.
        FINGERPRINT_CAP.with(|cap| cap.set(Some(9)));
        let refused = s.run("attention.select", &select);
        let page = s.run("attention.features", &select);
        FINGERPRINT_CAP.with(|cap| cap.set(Some(10)));
        let allowed = s.run("attention.select", &select);
        FINGERPRINT_CAP.with(|cap| cap.set(None));
        let refused = refused.unwrap_err();
        assert!(refused.contains("changed since the check") && refused.contains("run Check Geometry again"), "{refused}");
        assert!(page.unwrap_err().contains("too large to compare here"));
        assert_eq!(allowed.unwrap()["selected"], 2);
    }

    /// `selectedOnly` reads `"false"` as false, as the tool does, and refuses what isn't true or
    /// false rather than reading it as the default.
    #[test]
    fn selected_only_is_read_as_the_tool_reads_it() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(2.0), square(4.0)]);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [2]})).unwrap();
        s.run("gp.run", &json!({"tool": "checkGeometry", "params": {"input": "Parcels", "selectedOnly": "false"}})).unwrap();
        let row = &rows(&mut s)[0];
        assert_eq!((row["count"].clone(), row["details"]["checked"].clone()), (json!(2), json!(3)));
        let refused = s.run("gp.run", &json!({"tool": "checkGeometry", "params": {"input": "Parcels", "selectedOnly": "no"}}));
        assert!(refused.unwrap_err().contains("must be true or false"));
    }

    /// A page describes features only within its vertex budget: past it, a feature is listed with
    /// its problems' names.
    #[test]
    fn a_page_describes_features_within_its_vertex_budget() {
        // Rings that cross themselves, each costing 500 (498 vertices, a ring and a part): 50 of
        // them use the whole budget.
        let crossing = |at: f64| {
            let mut points: Vec<(f64, f64)> =
                (0..497).map(|i| f64::from(i) * std::f64::consts::TAU / 497.0).map(|a| (at + a.cos(), a.sin())).collect();
            points.swap(10, 20);
            points.push(points[0]);
            ring(&points)
        };
        let shapes: Vec<Geometry> = (0..60).map(|i| crossing(f64::from(i) * 3.0)).collect();
        assert_eq!(rustgis_analysis::findings::describing_cost(&shapes[0]), 500);
        let mut s = session_with("Parcels", shapes);
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid", "limit": 60})).unwrap();
        let features = page["features"].as_array().unwrap();
        assert_eq!(features.len(), 60);
        let described = features.iter().filter(|f| f["detail"].is_string()).count();
        assert_eq!(described, rustgis_analysis::findings::DESCRIBED_PER_PAGE / 500);
        assert!(features.iter().all(|f| f["problem"].as_str().is_some_and(|p| !p.is_empty())));
    }

    /// Stacked copies of one shape: a listed feature's actions take that feature, the row's Select
    /// takes them all.
    #[test]
    fn a_listed_features_actions_take_it_alone_among_copies_of_its_shape() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), bowtie(0.0), square(4.0)]);
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        let features = page["features"].as_array().unwrap();
        assert_eq!(features[0]["subject"], features[1]["subject"], "the same shape, the same fingerprint");
        let select = &features[1]["actions"][1];
        assert_eq!(select["cmd"], "attention.select");
        s.run("attention.select", &select["params"]).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![1]);
        let zoom = s.run("attention.zoomTo", &features[1]["actions"][0]["params"]).unwrap();
        assert_eq!(zoom["features"], 1);
        s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection.len(), 2);
        let refused = s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid", "id": 1}));
        assert!(refused.unwrap_err().contains("fingerprint"));
    }

    /// A listed feature's actions name its row: of two features with the same id and shape, each
    /// selects only itself, and a row that no longer holds it as checked is refused.
    #[test]
    fn a_listed_features_row_tells_identical_features_with_its_id_apart() {
        let mut s = session_of(vec![(7, bowtie(0.0)), (7, bowtie(0.0)), (5, square(4.0))]);
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        let features = page["features"].as_array().unwrap().clone();
        assert_eq!(features[0]["subject"], features[1]["subject"]);
        for (i, feature) in features.iter().enumerate() {
            let select = &feature["actions"][1];
            assert_eq!(select["params"]["row"], i);
            s.run("attention.select", &select["params"]).unwrap();
            assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![i], "{select}");
        }
        // Without a row, id and fingerprint take both.
        let mut both = features[0]["actions"][1]["params"].clone();
        both.as_object_mut().unwrap().remove("row");
        s.run("attention.select", &both).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![0, 1]);
        // Row 0 changed: its action is refused, not given the other copy.
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 0, &bowtie(1.0));
        let refused = s.run("attention.select", &features[0]["actions"][1]["params"]).unwrap_err();
        assert!(refused.contains("no longer holds that feature at its row"), "{refused}");
        let refused = s.run("attention.zoomTo", &features[0]["actions"][0]["params"]).unwrap_err();
        assert!(refused.contains("no longer holds that feature at its row"), "{refused}");
        s.run("attention.select", &features[1]["actions"][1]["params"]).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![1]);
    }

    /// Resolved holds only while the layer still has the geometry the clean check read: an edit
    /// to a geometry, or Undo back before the repair, clears it; an attribute edit keeps it.
    #[test]
    fn resolved_lasts_only_while_the_geometry_is_as_the_clean_check_read_it() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0)]);
        let fixed = |s: &Session| s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap(), s.opened);
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 0, &square(0.0));
        check(&mut s, "Parcels");
        assert!(fixed(&s));
        s.run("edit.setValue", &json!({"layer": "Parcels", "row": 1, "field": "n", "value": 9})).unwrap();
        assert!(fixed(&s), "an attribute edit keeps it");
        set_geometry(&mut s, 1, &square(2.5));
        assert!(!fixed(&s), "a geometry edit clears it");
        let first = |s: &Session| {
            let layer = s.map().layer_by_name("Parcels").unwrap();
            rustgis_data::subject::Fingerprint::of_geometry(layer.dataset.features.geometry(0))
        };
        let bowtie_print = rustgis_data::subject::Fingerprint::of_geometry(Some(&bowtie(0.0)));
        for _ in 0..8 {
            if first(&s) == bowtie_print {
                break;
            }
            s.run("edit.undo", &Value::Null).unwrap();
        }
        assert_eq!(first(&s), bowtie_print, "back before the repair");
        assert!(!fixed(&s), "Undo back before the repair clears it");
    }

    /// A partial check across an edit keeps its own geometry stamp: after Undo brings the earlier
    /// geometry back, a later partial check isn't taken to read the same rows as the first one.
    #[test]
    fn a_partial_check_after_one_across_an_edit_and_undo_joins_no_rows() {
        let mut s = session_with("Parcels", vec![bowtie(0.0), square(2.0), bowtie(4.0)]);
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 1, &square(2.5));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [2]})).unwrap();
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s)[0]["details"]["checked"], 1);
        let second = |s: &Session| {
            let layer = s.map().layer_by_name("Parcels").unwrap();
            rustgis_data::subject::Fingerprint::of_geometry(layer.dataset.features.geometry(1))
        };
        let square_print = rustgis_data::subject::Fingerprint::of_geometry(Some(&square(2.0)));
        for _ in 0..6 {
            if second(&s) == square_print {
                break;
            }
            s.run("edit.undo", &Value::Null).unwrap();
        }
        assert_eq!(second(&s), square_print, "the edit undone");
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1]})).unwrap();
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!(row["details"]["checked"], 1, "only the rows the check read: {row}");
        assert_eq!(row["status"], "needs-rechecking");
    }

    /// Across an edit, each feature flagged again stands for one earlier entry: of two identical
    /// flagged duplicates, both stay when a partial check flags one again.
    #[test]
    fn a_partial_check_across_an_edit_keeps_both_identical_duplicates() {
        let mut s = session_of(vec![(7, bowtie(0.0)), (7, bowtie(0.0)), (5, square(4.0))]);
        check(&mut s, "Parcels");
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 2, &square(6.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        check(&mut s, "Parcels");
        let row = &rows(&mut s)[0];
        assert_eq!(row["count"], 2, "{row}");
        assert_eq!(row["status"], "needs-rechecking");
    }

    /// A script that opens a project, checks it and then fails is rolled back to the project
    /// before it, whose result is listed again.
    #[test]
    fn a_failed_script_that_opened_a_project_and_checked_it_keeps_the_earlier_result() {
        let mut s = session_with("Old", vec![bowtie(0.0)]);
        check(&mut s, "Old");
        let geojson = json!({"type": "FeatureCollection", "features": [{"type": "Feature", "properties": {}, "geometry":
            {"type": "Polygon", "coordinates": [[[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0], [0.0, 0.0]]]}}]});
        let add = json!({"fileName": "parcels.geojson", "text": geojson.to_string(), "name": "Parcels"});
        let run = json!({"tool": "checkGeometry", "params": {"input": "Parcels"}});
        let script = format!("project.new {{}}\nlayer.addDataText {add}\ngp.run {run}\nlayer.remove {{\"layer\": \"No such layer\"}}");
        assert!(s.run("script.run", &json!({"script": script})).is_err());
        assert!(s.map().layer_by_name("Old").is_some(), "rolled back");
        let rows = rows(&mut s);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["subject"]["id"], s.map().layer_by_name("Old").unwrap().id);
    }

    #[test]
    fn another_project_lets_the_results_go() {
        let mut s = session_with("Parcels", vec![bowtie(0.0)]);
        check(&mut s, "Parcels");
        assert_eq!(rows(&mut s).len(), 1);
        let text = serde_json::to_string(&s.project).unwrap();
        s.run("project.openText", &json!({"text": text})).unwrap();
        assert!(rows(&mut s).is_empty(), "results are never saved");
        assert_eq!(s.geometry_checks.held_bytes(), 0);
    }

    /// A layer held in Web Mercator is checked as a copy in longitude/latitude: its fingerprints are
    /// still of the geometry the layer holds, so a feature reads as checked.
    #[test]
    fn a_layer_held_in_another_system_is_fingerprinted_as_it_is_held() {
        let mut s = Session::new(Project::default());
        let mut ds = Dataset::new("Parcels", GeometryType::Polygon, vec![]);
        ds.crs = Some(rustgis_data::raster::Crs::WebMercator);
        ds.push(Some(bowtie(100_000.0)), vec![]);
        crate::cmd::layer::add_dataset(&mut s, ds);
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(page["features"][0]["now"], "asChecked", "{page}");
    }
}
