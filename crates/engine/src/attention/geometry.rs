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
use rustgis_map::{Layer, Map};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// A count with its thousands set apart with commas (`22,447`).
fn thousands(n: usize) -> String {
    rustgis_map::graphics::commas(&n.to_string())
}

/// The most features one request lists (`attention.features`).
pub const MAX_LISTED: usize = 500;
/// The features a request lists when it doesn't say how many.
pub const LISTED: usize = 50;

/// The latest Check Geometry result of each layer this session, by the layer's live identity
/// ([`Layer::instance_id`]): a layer that takes a removed one's id never shows its result, and
/// Undo of a removal brings the layer back with it. Results are let go when another project is
/// opened ([`GeometryChecks::follow`]).
#[derive(Default)]
pub struct GeometryChecks {
    /// The project they were made in ([`Session::opened`]).
    opened: u64,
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
    generation: u64,
}

impl GeometryChecks {
    /// Keeps what a run found as its layer's result. A check of the whole layer replaces the
    /// earlier result; one of only some features (a selection, or what a definition query keeps)
    /// updates it for those alone ([`merge`]). A result whose layer isn't known (no stamp, as for a
    /// file given by its path) isn't kept, nor one whose layer is no longer in the project.
    pub(crate) fn land(&mut self, mut findings: Box<GeometryFindings>, project: &Project) {
        let Some(stamp) = findings.layer.as_ref() else { return };
        let instance = stamp.instance;
        if !project.maps.iter().flat_map(|map| &map.layers).any(|layer| layer.instance_id() == instance) {
            return;
        }
        let mut earlier_flagged = false;
        // Whether this check read every feature the earlier result covered.
        let mut covers_earlier = true;
        if let Some(earlier) = self.by_layer.remove(&instance) {
            earlier_flagged = earlier.earlier_flagged || !earlier.findings.flagged.is_empty();
            covers_earlier = match (&findings.covered, &earlier.findings.covered) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some(now), Some(before)) => before.iter().all(|id| now.binary_search(id).is_ok()),
            };
            merge(&mut findings, *earlier.findings);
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
        self.by_layer.insert(instance, Held { findings, counts, earlier_flagged, fixed, generation: self.landed });
    }

    /// Lets the results go when the session's project is another one than they were made in.
    pub(crate) fn follow(&mut self, opened: u64) {
        if self.opened != opened {
            self.opened = opened;
            self.by_layer = HashMap::new();
        }
    }

    /// The memory the results hold.
    pub fn held_bytes(&self) -> usize {
        self.by_layer.values().map(|held| std::mem::size_of::<Held>() + held.findings.held_bytes()).sum::<usize>()
            + self.by_layer.capacity() * (std::mem::size_of::<u64>() + std::mem::size_of::<Held>())
    }

    fn of(&self, layer: &Layer) -> Option<&Held> {
        self.by_layer.get(&layer.instance_id())
    }

    /// Whether the layer's latest check this session found nothing where an earlier one found
    /// something, having read every feature the earlier result covered: what was flagged was fixed.
    pub fn fixed(&self, layer: &Layer) -> bool {
        self.of(layer).is_some_and(|held| held.fixed)
    }
}

/// Folds an earlier result of the same layer into a partial check's (`new.covered` set): the
/// features the check read are as it found them (those now clean drop out, new ones are added),
/// and the earlier result's flagged features it didn't read keep their earlier state. What the
/// two cover together is what the result covers. A check of the whole layer, or of data that
/// replaced what the earlier one read, keeps nothing of it. When the layer's geometry changed
/// between the two, the features kept from the earlier one may no longer be as it found them, so
/// the result needs rechecking until a check of the whole layer.
fn merge(new: &mut GeometryFindings, earlier: GeometryFindings) {
    let (Some(covered), Some(now), Some(then)) = (new.covered.as_ref(), new.layer.as_mut(), earlier.layer.as_ref()) else { return };
    if then.replacement != now.replacement {
        return;
    }
    let kept = earlier.flagged.into_iter().filter(|f| covered.binary_search(&f.id).is_err());
    new.flagged.extend(kept);
    new.flagged.shrink_to_fit();
    let same_geometry = match (&now.geometry, &then.geometry) {
        (Some(a), Some(b)) => a.ptr_eq(b),
        (None, None) => true,
        _ => false,
    };
    if !same_geometry {
        now.geometry.clone_from(&then.geometry);
    }
    match earlier.covered {
        // The earlier check read them all: together, they still have.
        None => {
            new.covered = None;
            new.checked = new.of;
        }
        Some(before) => {
            if then.scope != now.scope {
                now.scope = Scope::Several;
            }
            let mut ids = before;
            ids.extend_from_slice(covered);
            ids.sort_unstable();
            ids.dedup();
            ids.shrink_to_fit();
            new.checked = ids.len().min(new.of);
            new.covered = (new.checked < new.of).then_some(ids);
        }
    }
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
pub(crate) fn stamp(findings: &mut GeometryFindings, layer: Option<&Layer>, converted: bool) {
    let Some(layer) = layer else {
        findings.layer = None;
        return;
    };
    if converted {
        let features = &layer.dataset.features;
        let mut scratch = Vec::new();
        for flagged in &mut findings.flagged {
            let held = usize::try_from(flagged.row).ok().and_then(|row| features.row(row)).filter(|f| f.id() == flagged.id);
            if let Some(feature) = held {
                flagged.fingerprint = Fingerprint::of_geometry(feature.geometry(), &mut scratch);
            }
        }
    }
    findings.layer = Some(LayerStamp {
        instance: layer.instance_id(),
        replacement: layer.replacement_revision(),
        geometry: (!layer.is_streamed()).then(|| layer.dataset.features.geometry_key()),
        scope: if layer.selection.is_empty() { Scope::Query } else { Scope::Selection },
    });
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
    /// Select the flagged features still in the layer (`attention.select`).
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
    /// the check read only some of them.
    pub fn cause(&self) -> String {
        let n = self.count();
        let features = if n == 1 { "1 feature has".to_string() } else { format!("{} features have", thousands(n)) };
        match self.partial() {
            None => format!("{features} invalid geometry."),
            Some((checked, of)) => {
                let (checked, of) = (thousands(checked), thousands(of));
                match self.scope() {
                    Scope::Selection => format!(
                        "Checked only the {checked} of its {of} features selected: {features} invalid geometry. The rest weren't checked."
                    ),
                    Scope::Query => format!(
                        "Checked only the {checked} of its {of} features kept by its definition query: {features} invalid geometry. The rest weren't checked."
                    ),
                    Scope::Several => {
                        format!("Checked only {checked} of its {of} features: {features} invalid geometry. The rest weren't checked.")
                    }
                }
            }
        }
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
    /// still what was checked. While the layer is as checked ([`Status::Open`]) each is at its row
    /// then. After an edit, a feature at its row with its id and fingerprint is as checked;
    /// otherwise one pass over the layer finds the rows with its id, taking the one whose geometry
    /// still has its fingerprint (feature ids needn't be unique), else the first, changed. A layer
    /// read in place holds its rows for the view, perhaps in another system than the check read:
    /// found by id is all that can be told of it.
    fn locate<'b>(&self, wanted: impl Iterator<Item = &'b Flagged>) -> Vec<(&'b Flagged, Option<usize>, Now)> {
        if self.replaced {
            return wanted.map(|f| (f, None, Now::NotFound)).collect();
        }
        let features = &self.layer.dataset.features;
        let (open, streamed) = (self.status == Status::Open, self.layer.is_streamed());
        let mut scratch = Vec::new();
        let mut same =
            |row: usize, f: &Flagged| streamed || Fingerprint::of_geometry(features.geometry(row), &mut scratch) == f.fingerprint;
        let mut located = Vec::new();
        let mut unsure = HashSet::new();
        for f in wanted {
            let hint = usize::try_from(f.row).ok().filter(|row| features.row(*row).is_some_and(|feature| feature.id() == f.id));
            match hint {
                Some(row) if open || same(row, f) => located.push((f, Some(row), Now::AsChecked)),
                _ => {
                    unsure.insert(f.id);
                    located.push((f, None, Now::NotFound));
                }
            }
        }
        if unsure.is_empty() {
            return located;
        }
        let mut by_id: HashMap<u64, Vec<usize>> = HashMap::with_capacity(unsure.len());
        for (row, feature) in features.rows().enumerate() {
            if unsure.contains(&feature.id()) {
                by_id.entry(feature.id()).or_default().push(row);
            }
        }
        for entry in located.iter_mut().filter(|entry| entry.1.is_none()) {
            let Some(rows) = by_id.get(&entry.0.id) else { continue };
            (entry.1, entry.2) = match rows.iter().find(|row| same(**row, entry.0)) {
                Some(row) => (Some(*row), Now::AsChecked),
                None => (rows.first().copied(), Now::Changed),
            };
        }
        located
    }

    /// The flagged features from `offset`, at most `limit` of them (see [`FeaturePage`]).
    pub fn features(&self, offset: usize, limit: usize) -> FeaturePage {
        let flagged = &self.findings.flagged;
        let page = flagged.iter().skip(offset).take(limit.min(MAX_LISTED));
        let features: Vec<FeatureRow> = self
            .locate(page)
            .into_iter()
            .map(|(flagged, row, now)| {
                let geometry = row.and_then(|row| self.layer.dataset.features.geometry(row));
                let detail = (now == Now::AsChecked && findings::describable(geometry, flagged.problems))
                    .then(|| findings::describe(geometry))
                    .filter(|d| !d.is_empty());
                FeatureRow { flagged: *flagged, row, now, detail }
            })
            .collect();
        let offset = offset.min(flagged.len());
        let after = flagged.len().saturating_sub(offset + features.len());
        FeaturePage { offset, features, before: offset, after }
    }

    /// The commands a listed feature offers: zoom to it and select it, bound to its id and
    /// fingerprint, so another flagged feature of the same shape isn't taken with it.
    pub fn feature_actions(&self, feature: &FeatureRow) -> Vec<FeatureAction> {
        if self.map_name_taken || self.replaced || feature.now == Now::NotFound {
            return Vec::new();
        }
        let (layer, id, fingerprint) = (self.layer.id, feature.flagged.id, feature.flagged.fingerprint);
        vec![FeatureAction::ZoomTo { layer, id, fingerprint }, FeatureAction::Select { layer, id, fingerprint }]
    }

    pub(crate) fn page(&self, offset: usize, limit: usize) -> Value {
        let page = self.features(offset, limit);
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
        json!({
            "kind": self.kind().spec().id,
            "map": self.map.name,
            "subject": Subject::Layer { id: self.layer.id },
            "count": self.count(),
            "status": self.status.id(),
            "offset": page.offset,
            "features": features,
            "omitted": page.before + page.after,
        })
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
    /// and small enough to check again on the window's thread ([`findings::describable`]);
    /// otherwise its problems' names stand for it.
    pub detail: Option<String>,
}

/// What became of a flagged feature since the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Now {
    /// Its geometry is what was checked.
    AsChecked,
    /// Its geometry changed after the check.
    Changed,
    /// No row of the layer has its id: deleted, its layer's data replaced, or for a layer read in
    /// place, outside the part read for the view.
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

/// A command a listed feature offers, bound to its id and fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    ZoomTo { layer: u32, id: u64, fingerprint: Fingerprint },
    Select { layer: u32, id: u64, fingerprint: Fingerprint },
}

impl FeatureAction {
    pub fn command(&self) -> &'static str {
        match self {
            Self::ZoomTo { .. } => "attention.zoomTo",
            Self::Select { .. } => "attention.select",
        }
    }

    pub fn params(&self) -> Value {
        let (Self::ZoomTo { layer, id, fingerprint } | Self::Select { layer, id, fingerprint }) = self;
        json!({"layer": layer, "kind": KIND_ID, "fingerprint": fingerprint, "id": id})
    }
}

/// The geometry rows of the project: one per layer whose latest check flagged features. Visits
/// only what the checks kept and each layer's identity: no feature is read.
pub fn rows<'a>(project: &'a Project, checks: &'a GeometryChecks) -> impl Iterator<Item = GeometryAttention<'a>> + 'a {
    project.maps.iter().enumerate().flat_map(move |(i, map)| {
        map.layers.iter().filter_map(move |layer| {
            let held = checks.of(layer)?;
            let findings = held.findings.as_ref();
            if findings.flagged.is_empty() {
                return None;
            }
            let stamp = findings.layer.as_ref()?;
            let status = if current(stamp, layer) { Status::Open } else { Status::NeedsRechecking };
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
    rows(&s.project, &s.geometry_checks).find(|row| row.layer.instance_id() == instance).ok_or_else(|| {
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
    Ok(row_of(s, p)?.page(offset, limit))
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
    if id.is_some() && fingerprint.is_none() {
        return Err(ErrorCode::InvalidParameter.message("id needs fingerprint: the feature's, from its subject"));
    }
    let wanted = row.findings.flagged.iter().filter(|f| fingerprint.is_none_or(|fp| f.fingerprint == fp) && id.is_none_or(|id| f.id == id));
    let found = row.locate(wanted);
    if found.is_empty() {
        return Err(format!("Check Geometry flagged no feature of {} with that fingerprint", row.layer.name));
    }
    let missing = found.iter().filter(|(_, at, _)| at.is_none()).count();
    let mut rows: Vec<usize> = found.into_iter().filter_map(|(_, at, _)| at).collect();
    rows.sort_unstable();
    rows.dedup();
    Ok((row.layer.id, rows, missing))
}

/// What a selection or zoom left out: features no longer in the layer, or outside what a layer
/// read in place holds for the view.
fn say_missing(s: &mut Session, layer: u32, missing: usize) {
    if missing == 0 {
        return;
    }
    let (name, streamed) = s.map().layer(layer).map_or((String::new(), false), |l| (l.name.clone(), l.is_streamed()));
    let they = if missing == 1 {
        "1 of the flagged features is".to_string()
    } else {
        format!("{} of the flagged features are", thousands(missing))
    };
    let place = if streamed { "outside the part of it read for the view" } else { "no longer in it (deleted since the check)" };
    s.notify(format!("{they} {place}: {name}"), false);
}

/// `attention.select`: selects the flagged features still in the layer, or those with a
/// fingerprint.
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
            "the feature is no longer in the layer, or not in the part of it read for the view".to_string()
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
        assert!(s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap()));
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
        assert_eq!(
            row["cause"],
            "Checked only the 2 of its 3 features selected: 1 feature has invalid geometry. The rest weren't checked."
        );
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
        let fixed = |s: &Session| s.geometry_checks.fixed(s.map().layer_by_name("Parcels").unwrap());
        // One clean feature checked: the two bowties are still listed, not fixed.
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [2]})).unwrap();
        check(&mut s, "Parcels");
        let row = rows(&mut s)[0].clone();
        assert_eq!(row["count"], 2);
        assert_eq!(row["status"], "open");
        assert_eq!(row["cause"], "2 features have invalid geometry.", "together the two checks covered every feature");
        assert!(!fixed(&s));
        // The first bowtie fixed and a square made a bowtie, those two checked: one drops out, one
        // is added, and the second bowtie, not read, keeps its earlier state.
        s.run("select.clear", &json!({})).unwrap();
        s.run("edit.enable", &json!({"on": true})).unwrap();
        set_geometry(&mut s, 0, &square(0.0));
        set_geometry(&mut s, 3, &bowtie(6.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0, 3]})).unwrap();
        check(&mut s, "Parcels");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        let ids: Vec<u64> = page["features"].as_array().unwrap().iter().map(|f| f["id"].as_u64().unwrap()).collect();
        let id = |row: usize| s.map().layer_by_name("Parcels").unwrap().dataset.features.row(row).unwrap().id();
        assert_eq!(ids, [id(3), id(1)]);
        // The layer changed after the first check, so what is kept of it may be out of date.
        assert_eq!(page["status"], "needs-rechecking");
        // Both bowties fixed, checked by a selection: the row goes, but not as fixed, since the
        // check read only two of the four features the result covered.
        set_geometry(&mut s, 1, &square(2.0));
        set_geometry(&mut s, 3, &square(6.0));
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [1, 3]})).unwrap();
        check(&mut s, "Parcels");
        assert!(rows(&mut s).is_empty());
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
        assert_eq!(
            row["cause"],
            "Checked only the 3 of its 4 features selected: 2 features have invalid geometry. The rest weren't checked."
        );
    }

    /// Feature ids needn't be unique: a flagged feature is found by its id and its fingerprint.
    #[test]
    fn a_flagged_feature_sharing_its_id_is_told_apart_by_its_shape() {
        let mut s = Session::new(Project::default());
        let mut ds = Dataset::new("Parcels", GeometryType::Polygon, vec![]);
        ds.features = vec![
            Feature::new(5, Some(square(0.0)), vec![]),
            Feature::new(7, Some(square(2.0)), vec![]),
            Feature::new(7, Some(bowtie(4.0)), vec![]),
        ]
        .into();
        crate::cmd::layer::add_dataset(&mut s, ds);
        let ids: Vec<u64> = s.map().layer_by_name("Parcels").unwrap().dataset.features.rows().map(|f| f.id()).collect();
        assert_eq!(ids, [5, 7, 7]);
        check(&mut s, "Parcels");
        // The first row deleted: the flagged feature's row hint fails, and id 7 has two rows.
        s.run("edit.enable", &json!({"on": true})).unwrap();
        s.run("select.rows", &json!({"layer": "Parcels", "rows": [0]})).unwrap();
        s.run("edit.delete", &Value::Null).unwrap();
        s.run("attention.select", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(s.map().layer_by_name("Parcels").unwrap().selection, vec![1], "the bowtie, not the square with its id");
        let page = s.run("attention.features", &json!({"layer": "Parcels", "kind": "geometry-invalid"})).unwrap();
        assert_eq!(page["features"][0]["now"], "asChecked");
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
