//! Desktop recovery records and the engine's restricted replay entry point.

use std::io::{self, Write};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Project, Session};

/// Bound the work and allocation of encoding a command on the window's thread.
pub const ENTRY_BYTES: usize = 256 << 10;

type Input = rustgis_data::provenance::Fingerprint;

/// The original ingress, without an actor's private identity.
#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
pub(crate) enum Caller {
    User,
    Assistant,
    Agent,
    Plugin,
    Imported,
}

#[derive(Deserialize, Serialize)]
enum Stop {
    Credential,
    Size,
    External,
    Context,
}

#[derive(Deserialize, PartialEq, Serialize)]
pub(crate) struct Shape {
    // Map and layer order are significant. Counts never read or hash a feature.
    layers: Vec<Vec<(u32, usize, usize)>>,
    tables: Vec<(u32, usize, usize)>,
}

impl Shape {
    pub(crate) fn of(project: &Project) -> Self {
        Self {
            layers: project
                .maps
                .iter()
                .map(|m| m.layers.iter().map(|l| (l.id, l.dataset.features.len(), l.dataset.fields.len())).collect())
                .collect(),
            tables: project.tables.iter().map(|t| (t.id, t.dataset.features.len(), t.dataset.fields.len())).collect(),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Context {
    map: usize,
    layer: Option<u32>,
    layout: Option<usize>,
    editing: bool,
    layers: Vec<u32>,
    /// Selections are view state, so selecting features does not need its own journal record.
    selected: Vec<(u32, Vec<usize>)>,
}

impl Context {
    fn of(s: &Session) -> Option<Self> {
        let mut remaining = ENTRY_BYTES / 8;
        let mut selected = Vec::new();
        for layer in &s.map().layers {
            if !layer.selection.is_empty() {
                remaining = remaining.checked_sub(layer.selection.len())?;
                selected.push((layer.id, layer.selection.clone()));
            }
        }
        Some(Self {
            map: s.project.active_map,
            layer: s.active_layer.filter(|id| s.map().layer(*id).is_some()),
            layout: s.active_layout,
            editing: s.map().editing.settings.enabled,
            layers: s.selected_layers().into_iter().filter(|id| s.map().layer(*id).is_some()).collect(),
            selected,
        })
    }

    fn apply(self, s: &mut Session) -> Result<(), String> {
        let map = s.project.maps.get_mut(self.map).ok_or("the command's map is missing")?;
        if self.layer.is_some_and(|id| map.layer(id).is_none())
            || self.selected.iter().any(|(id, rows)| map.layer(*id).is_none_or(|l| rows.iter().any(|row| *row >= l.dataset.features.len())))
        {
            return Err("the command's selection is missing".into());
        }
        map.editing.settings.enabled = self.editing;
        map.clear_selection();
        for (id, rows) in self.selected {
            if let Some(layer) = map.layer_mut(id) {
                layer.selection = rows;
            }
        }
        s.project.active_map = self.map;
        s.set_layer_selection(self.layers, self.layer);
        s.active_layout = self.layout.filter(|i| *i < s.project.layouts.len());
        Ok(())
    }
}

/// The shell only sees an encoded, credential-checked entry or a checkpoint request.
pub enum Recorded {
    Base,
    Entry { bytes: Vec<u8>, checkpoint: bool },
}

/// Installed only by the native shell that owns recovery.
pub type Observe = Box<dyn FnMut(&Session, Recorded) + Send>;

#[derive(Deserialize, Serialize)]
struct Record<P> {
    command: String,
    revision: u64,
    before: u64,
    after: u64,
    caller: Caller,
    parameters: P,
    read_without_style: bool,
    stop: Option<Stop>,
    inputs: Vec<Input>,
    context: Option<Context>,
    shape: Option<Shape>,
    merge: Option<u64>,
}

/// Before-state captured only for outermost commands while the desktop opted in.
pub(crate) struct Before {
    opened: u64,
    saved: Option<u64>,
    state: u64,
    caller: Caller,
    context: Option<Context>,
    merge: Option<u64>,
}

impl Before {
    pub(crate) fn capture(s: &Session, id: &str, params: &Value) -> Option<Self> {
        if s.on_journal.is_none() || !crate::project_log::is_logged(s, id, params) {
            return None;
        }
        let merge = s.merge.as_ref().map(|_| if s.merge == s.merged && !s.undo.is_empty() { s.journal_group } else { s.revision });
        Some(Self { opened: s.opened, saved: s.saved, state: s.state, caller: s.journal_caller(id), context: Context::of(s), merge })
    }

    pub(crate) fn record(self, s: &mut Session, id: &str, params: &Value, outcome: &crate::CmdResult) {
        let event = if outcome.is_ok()
            && (self.opened != s.opened
                || !s.dirty() && (self.saved != s.saved || self.state != s.state || matches!(id, "project.save" | "project.saveAs")))
        {
            Recorded::Base
        } else if self.state != s.state || self.saved != s.saved {
            s.journal_group = self.merge.unwrap_or(s.revision);
            let caller = s.journal_command_caller.take();
            Self { caller: caller.unwrap_or(self.caller), ..self }.entry(s, id, params, outcome)
        } else {
            return;
        };
        if let Some(mut observer) = s.on_journal.take() {
            observer(s, event);
            s.on_journal = Some(observer);
        }
    }

    fn entry(self, s: &Session, id: &str, params: &Value, outcome: &crate::CmdResult) -> Recorded {
        // Use registry ids. A plugin id is externally supplied and can contain sensitive text.
        let command = s.registry.get(id).map_or("Plugin", |spec| spec.id).to_string();
        let mut record = Record {
            command,
            revision: s.revision,
            before: self.state,
            after: s.state,
            caller: self.caller,
            parameters: &Value::Null,
            read_without_style: outcome.as_ref().is_ok_and(|v| v.get("qgisStyle").is_none()),
            stop: None,
            inputs: Vec::new(),
            context: None,
            shape: None,
            merge: self.merge,
        };
        // Check size before applying the log's document-aware redactors, which inspect full text.
        record.inputs = rustgis_data::provenance::current();
        record.stop = if !bounded_depth(params, 0, &mut (ENTRY_BYTES / 2)) || encode(params).is_err() {
            Some(Stop::Size)
        } else if crate::project_log::needs_private_parameters(id, params)
            || record.inputs.iter().any(crate::project_log::private_fingerprint)
        {
            Some(Stop::Credential)
        } else if self.caller != Caller::User
            || reaches_outside(s, id, params) && !verified_read(id, params, &record.inputs, record.read_without_style)
        {
            Some(Stop::External)
        } else if outcome.is_err() || self.context.is_none() || params.get("ran").is_some() || id == "gp.finish" {
            Some(Stop::Context)
        } else {
            None
        };
        if record.stop.is_none() {
            record.parameters = params;
            record.context = self.context;
            record.shape = Some(Shape::of(&s.project));
            if let Ok(bytes) = encode(&record) {
                return Recorded::Entry { bytes, checkpoint: matches!(id, "edit.undo" | "edit.redo") };
            }
            record.stop = Some(Stop::Size);
        }
        record.parameters = &Value::Null;
        record.context = None;
        record.shape = None;
        if !matches!(record.stop, Some(Stop::External)) {
            record.inputs.clear();
        }
        let bytes = encode(&record).unwrap_or_else(|_| {
            record.inputs.clear();
            encode(&record).unwrap_or_default()
        });
        Recorded::Entry { bytes, checkpoint: true }
    }
}

fn bounded_depth(value: &Value, depth: usize, budget: &mut usize) -> bool {
    // Match the session log's maximum redaction depth. Reject deeper payloads rather than
    // persisting strings the secret checks would have omitted.
    let Some(remaining) = budget.checked_sub(1) else { return false };
    *budget = remaining;
    match value {
        Value::Object(obj) => depth < 8 && obj.values().all(|v| bounded_depth(v, depth + 1, budget)),
        Value::Array(items) => depth < 8 && items.iter().all(|v| bounded_depth(v, depth + 1, budget)),
        _ => true,
    }
}

/// Use the same effects as imported-item checks, including the parameter checks.
/// A private journal has checked dispatch too, so it does not use imported items'
/// lexical fallback for verbs such as "add", which would catch ordinary feature edits.
fn reaches_outside(s: &Session, id: &str, params: &Value) -> bool {
    s.registry.get(id).is_none_or(|spec| crate::policy::command_effects(spec, params).reaches_outside_project())
}

/// A read-only exception to the external-effect gate. The GeoJSON path reads just the file
/// when it is small and no optional style beside it was applied.
fn verified_read(id: &str, params: &Value, inputs: &[Input], read_without_style: bool) -> bool {
    let [input] = inputs else { return false };
    id == "layer.addData"
        && read_without_style
        && params.get("stream").and_then(crate::cmd::bool_value) != Some(true)
        && input.sha256.is_some()
        && input.size.is_some_and(|n| n <= 8 << 20)
        && params.get("path").and_then(Value::as_str).is_some_and(|p| {
            p.to_ascii_lowercase().ends_with(".geojson") && std::path::absolute(p).is_ok_and(|p| p.to_str() == Some(&input.path))
        })
}

fn encode<T: Serialize>(value: &T) -> serde_json::Result<Vec<u8>> {
    struct Bounded(Vec<u8>);
    impl Write for Bounded {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > ENTRY_BYTES.saturating_sub(self.0.len()) {
                return Err(io::Error::other("journal record exceeds its size limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut out = Bounded(Vec::new());
    serde_json::to_writer(&mut out, value)?;
    Ok(out.0)
}

pub(crate) struct Check {
    pub(crate) shape: Shape,
    /// An exception only for a read matched to these exact inputs. The engine checks the
    /// fingerprints gathered from the handles it actually opened before committing the edit.
    pub(crate) inputs: Option<Vec<Input>>,
}

/// Why a stored command did not run, with the registered command name for the recovery report.
pub struct Refusal {
    pub command: String,
    pub reason: String,
    pub external: bool,
}

impl Session {
    /// Records that recovery left commands unapplied, including the replayed prefix count.
    pub fn notify_recovery_stopped(&mut self, text: String) {
        self.notify_loss(rustgis_data::loss::LossCode::DroppedRecoveryCommands, text.into());
    }

    /// Installs the recovered project and its Undo and Redo steps into the live desktop session.
    pub fn adopt_recovery(&mut self, mut recovered: Self) -> Result<(), String> {
        use std::mem::take;
        crate::cmd::project::reset_to(self, take(&mut recovered.project))?;
        crate::cmd::connections::resolve_project(self);
        for notice in recovered.notices {
            self.notify(notice.text, notice.error);
        }
        let offset = self.states;
        let offset_state = |state: u64| offset.wrapping_add(state);
        for step in recovered.undo.iter_mut().chain(&mut recovered.redo) {
            step.4 = offset_state(step.4);
        }
        self.undo = recovered.undo;
        self.redo = recovered.redo;
        self.states = offset_state(recovered.states);
        self.state = offset_state(recovered.state);
        self.active_layer = recovered.active_layer;
        self.active_layout = recovered.active_layout;
        self.constructions = recovered.constructions;
        self.edit_counts = recovered.edit_counts;
        self.restore_recovery_paths(recovered.path, recovered.opened_package);
        self.revision = self.revision.wrapping_add(1);
        self.trim_undo_memory();
        self.undo_memory.publish(&self.project, &self.undo, &self.redo, self.state);
        Ok(())
    }
}

/// Rebuilds Undo history, refusing to take Undo or Redo steps outside the known base.
pub struct Replay {
    states: std::collections::BTreeMap<u64, u64>,
    previous: u64,
}

impl Replay {
    pub fn new(base: u64, s: &Session) -> Self {
        Self { states: [(base, s.state())].into(), previous: base }
    }

    /// Runs one bounded record. Errors or mismatched shapes never commit an edit.
    pub fn step(&mut self, s: &mut Session, bytes: &[u8]) -> Result<(), Refusal> {
        let record: Record<Value> = serde_json::from_slice(bytes).map_err(|_| Refusal {
            command: String::new(),
            reason: "the journal entry is unreadable".into(),
            external: false,
        })?;
        let spec = s.registry.get(record.command.as_str()).copied();
        let command = spec.map_or("unavailable command", |spec| spec.id);
        let refuse = |reason: &str| Refusal { command: command.into(), reason: reason.into(), external: false };
        if matches!(record.stop, Some(Stop::Credential)) {
            return Err(refuse("the command used credentials"));
        }
        if record.caller != Caller::User {
            return Err(refuse("the command ran with a restricted caller's permissions"));
        }
        if record.inputs.iter().any(|i| !rustgis_data::provenance::still_matches(i)) {
            let reason = if rustgis_data::progress::check().is_err() {
                "recovery was cancelled"
            } else {
                "an input changed or could not be verified"
            };
            return Err(refuse(reason));
        }
        if matches!(record.stop, Some(Stop::External)) {
            return Err(Refusal { external: true, ..refuse("the command could affect files, services or other work") });
        }
        if matches!(record.stop, Some(Stop::Size)) {
            return Err(refuse("the command exceeded the journal's size limit"));
        }
        let (Some(spec), Some(context), Some(shape)) = (spec, record.context, record.shape) else {
            return Err(refuse("the command needs context that could not be recorded"));
        };
        let (id, mut params) = (spec.id, record.parameters);
        if record.before != self.previous {
            return Err(refuse("the preceding project state is missing"));
        }
        let local_read = verified_read(id, &params, &record.inputs, record.read_without_style);
        if local_read && let Some(object) = params.as_object_mut() {
            // Do not start reading a style that appeared after the original import.
            object.insert("qgisStyle".into(), Value::Bool(false));
        }
        context.apply(s).map_err(|reason| refuse(&reason))?;
        if reaches_outside(s, id, &params) && !local_read {
            return Err(Refusal { external: true, ..refuse("the command could affect files, services or other work") });
        }
        let history = match id {
            "edit.undo" => Some(s.undo.last()),
            "edit.redo" => Some(s.redo.last()),
            _ => None,
        };
        if let Some(step) = history {
            if !step.is_some_and(|step| self.states.get(&record.after) == Some(&step.4) && Shape::of(&step.0) == shape) {
                return Err(refuse("the command needs history from before the recovery copy"));
            }
        } else if !spec.changes_project() || !spec.mutates {
            return Err(refuse("the command cannot be rolled back during recovery"));
        }
        if let Some(group) = record.merge {
            s.merge_undo(format!("recovery {group}"));
        }
        s.journal_replay = Some(Check { shape, inputs: local_read.then_some(record.inputs) });
        let result = s.run(id, &params);
        s.journal_replay = None;
        result.map_err(|reason| Refusal { external: reason == crate::policy::JOURNAL_EXTERNAL, ..refuse(&reason) })?;
        self.states.insert(record.after, s.state());
        self.previous = record.after;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn rejects_credentials_external_effects_and_wrong_counts() {
        let mut s = Session::new(Project::default());
        let captured = Arc::new(Mutex::new(None));
        let out = captured.clone();
        s.on_journal = Some(Box::new(move |_, event| *out.lock().unwrap() = Some(event)));
        let mut restored = Session::new(Project::default());
        let mut replay = Replay::new(s.state(), &restored);
        s.run("layer.template", &json!({"template":"points","name":"Sites","password":"synthetic-test-value"})).unwrap();
        let Recorded::Entry { bytes, checkpoint } = captured.lock().unwrap().take().unwrap() else { panic!("no entry") };
        assert!(checkpoint);
        assert!(!String::from_utf8_lossy(&bytes).contains("synthetic-test-value"));
        assert!(replay.step(&mut restored, &bytes).err().unwrap().reason.contains("credentials"));
        assert!(restored.map().layers.is_empty());

        s.run("project.new", &Value::Null).unwrap();
        let mut replay = Replay::new(s.state(), &restored);
        s.run("layer.template", &json!({"template":"points","name":"Sites"})).unwrap();
        let Recorded::Entry { bytes, .. } = captured.lock().unwrap().take().unwrap() else { panic!("no entry") };
        let original: Value = serde_json::from_slice(&bytes).unwrap();
        let mut record = original.clone();
        record["command"] = json!("share.exportMap");
        record["parameters"] = json!({"path":"unused.png"});
        assert!(replay.step(&mut restored, &encode(&record).unwrap()).err().unwrap().external);
        let mut record = original.clone();
        record["caller"] = json!("Assistant");
        assert!(replay.step(&mut restored, &encode(&record).unwrap()).err().unwrap().reason.contains("restricted"));
        let mut record = original;
        record["shape"]["layers"] = json!([[]]);
        assert!(replay.step(&mut restored, &encode(&record).unwrap()).err().unwrap().reason.contains("counts"));
        assert!(restored.map().layers.is_empty() && restored.undo_label().is_none());
        replay.step(&mut restored, &bytes).unwrap_or_else(|e| panic!("{}", e.reason));
        assert!(restored.map().layer_by_name("Sites").is_some());
    }
    #[test]
    fn checked_local_input_and_its_undo_redo_match_the_live_project() {
        let dir = std::env::temp_dir().join(format!("rustgis-replay-input-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sites.geojson");
        std::fs::write(&file, r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,2]}}]}"#).unwrap();
        let mut live = Session::new(Project::default());
        live.mark_unsaved();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let out = captured.clone();
        live.on_journal = Some(Box::new(move |_, event| {
            if let Recorded::Entry { bytes, .. } = event {
                out.lock().unwrap().push(bytes);
            }
        }));
        live.log.set_on(false);
        let params = json!({"path":file});
        let ready = crate::cmd::reads::read_ahead(&mut live, "layer.addData", &params).unwrap();
        let read = ready.run(&rustgis_analysis::control::Control::new()).unwrap();
        crate::cmd::reads::read_land(&mut live, read).unwrap();
        live.run("edit.undo", &Value::Null).unwrap();
        live.run("edit.redo", &Value::Null).unwrap();
        let records = captured.lock().unwrap();
        let mut restored = Session::new(Project::default());
        let mut replay = Replay::new(0, &restored);
        assert_eq!(records.len(), 3);
        for record in records.iter() {
            replay.step(&mut restored, record).unwrap_or_else(|e| panic!("{}", e.reason));
        }
        assert_eq!(restored.map().layers[0].dataset.features, live.map().layers[0].dataset.features);

        std::fs::write(&file, b"changed").unwrap();
        let mut refused = Session::new(Project::default());
        let error = Replay::new(0, &refused).step(&mut refused, &records[0]).err().unwrap();
        assert!(error.reason.contains("input changed"));
        assert!(refused.map().layers.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
