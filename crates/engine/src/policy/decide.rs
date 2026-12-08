use super::{
    Effect, Effects,
    plan::{Node, Op},
    scope::{AgentAccess, AssistantAccess, Kind, Scope},
};
use crate::Session;
use rustgis_plugins::manifest::Permission;
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Decision {
    Allow,
    Remember,
    Ask,
    Deny,
}
/// Lazily resolves protected roots once for all nodes checked in this decision.
#[derive(Default)]
pub(super) struct DecisionContext {
    #[cfg(not(target_arch = "wasm32"))]
    protected_roots: std::cell::OnceCell<Option<Vec<std::path::PathBuf>>>,
}

impl DecisionContext {
    /// Why Full access doesn't write `path`: it is in, or links into, RustGIS's own settings,
    /// data or plugin folders, or couldn't be checked against them. `None` when neither.
    fn place_held(&self, _path: &std::path::Path, _yourself: &str) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            held_text(super::protected_files::place_held(_path, &self.protected_roots), _yourself)
        }
        #[cfg(target_arch = "wasm32")]
        None
    }
    fn file_access_needs_approval(&self, _node: &Node) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            super::protected_files::uses_protected_files(_node, &self.protected_roots)
        }
        #[cfg(target_arch = "wasm32")]
        false
    }
}

/// The one permission table. A new effect requires an explicit disposition here.
pub(super) fn decide(s: &Session, scope: &Scope, node: &Node, context: &DecisionContext) -> Result<Decision, String> {
    // Base access refusal supplies actionable guidance even for an attached read-only caller.
    // An admitted operation still checks live settings and its captured load before any work.
    let d = kind(s, &scope.kind, node, context);
    if d == Decision::Deny {
        return Err(refusal(s, &scope.kind, node));
    }
    scope.check(node.effects)?;
    node.current()?;
    Ok(d)
}
/// Applies one table to the current principal and its narrowing intersections.
fn kind(s: &Session, k: &Kind, node: &Node, context: &DecisionContext) -> Decision {
    use Decision::*;
    use Effect::*;
    match k {
        Kind::User => Allow,
        Kind::Peer => {
            if node.effects.contains(Replaces) && !node.effects.contains(Files) {
                Allow
            } else {
                Deny
            }
        }
        Kind::Assistant(access) => at_level(s, *access, node, context, false),
        Kind::Agent { access: AgentAccess::Level(access), users_project, actor } => {
            if node.effects.contains(History) && !owns_history(s, node, *users_project, actor.as_deref()) {
                Deny
            } else {
                at_level(s, *access, node, context, !users_project)
            }
        }
        Kind::Agent { access: AgentAccess::Full, .. } => Allow,
        Kind::Agent { access, users_project, actor } => node
            .effects
            .iter()
            .map(|e| match e {
                Edits => Allow,
                Files | Network | Plugin => match access {
                    AgentAccess::Refuse => Deny,
                    AgentAccess::Review => Ask,
                    AgentAccess::CliYes if full_access_asks(node.id()) || e == Files && context.file_access_needs_approval(node) => Ask,
                    AgentAccess::Allow | AgentAccess::CliYes | AgentAccess::Full => Allow,
                    AgentAccess::Level(level) => at_level(s, *level, node, context, !users_project),
                },
                Automation | Reserved | Unreviewed => Deny,
                Replaces => {
                    if *users_project {
                        Deny
                    } else {
                        Allow
                    }
                }
                History if owns_history(s, node, *users_project, actor.as_deref()) => Allow,
                History => Deny,
            })
            .max()
            .unwrap_or(Allow),
        Kind::Item { within, .. } => {
            let own = node.effects.iter().any(|e| !matches!(e, Edits | History))
                || match &node.op {
                    Op::Tool(pin) => super::effects::imported("gp.run", &serde_json::json!({"tool":pin.spec().id,"params":node.params})),
                    _ => super::effects::imported(node.id(), &node.params),
                };
            if own { Deny } else { kind(s, within, node, context) }
        }
        Kind::Plugin { pin, within } => {
            if is_plugin_blocked_database_command(node.id()) {
                return Deny;
            }
            let m = &pin.0.manifest;
            let own = node.effects.iter().all(|e| match e {
                Edits => m.has(Permission::Edit),
                Files => {
                    m.has(Permission::Files)
                        || (node.id() == "raster.mosaic" && crate::cmd::imagery::mosaic_stays_in_project(s, &node.params))
                }
                Network => m.has(Permission::Network),
                Plugin => matches!(&node.op, Op::Tool(t) if t.plugin().is_some_and(|p| p.0.manifest.id == m.id)) && m.has(Permission::Edit),
                Automation | Reserved | Replaces | History | Unreviewed => false,
            });
            if !own {
                return Deny;
            }
            // Approval of this plugin admits its manifest's host requests. Item restrictions
            // remain an intersection; the outer caller cannot grant an imported item authority.
            /// Retains imported-item restrictions inside an approved plugin manifest.
            fn item(s: &Session, k: &Kind, n: &Node, context: &DecisionContext) -> Decision {
                match k {
                    Kind::Item { .. } => kind(s, k, n, context),
                    Kind::Plugin { within, .. } => item(s, within, n, context),
                    _ => Allow,
                }
            }
            item(s, within, node, context)
        }
    }
}
/// Agents take back only their own top step in a shared project.
fn owns_history(s: &Session, node: &Node, users_project: bool, actor: Option<&str>) -> bool {
    if users_project && actor.is_none() {
        return false;
    }
    let top = if node.id() == "edit.undo" { s.undo_actor() } else { s.redo_actor() };
    actor.is_none_or(|me| top.is_none_or(|by| by == Some(me)))
}

/// The same dispositions apply wherever the user chooses an access level.
fn at_level(s: &Session, access: AssistantAccess, node: &Node, context: &DecisionContext, private_project: bool) -> Decision {
    use Decision::*;
    use Effect::*;
    let full = access == AssistantAccess::Full;
    #[cfg(not(target_arch = "wasm32"))]
    let folder =
        (access == AssistantAccess::ProjectFolder && node.effects.contains(Files)).then(|| s.assistant_project_folder().ok()).flatten();
    #[cfg(target_arch = "wasm32")]
    let folder: Option<std::path::PathBuf> = None;
    if (full || folder.is_some()) && node.id().starts_with("connection.") && !node.effects.contains(Unreviewed) {
        return Ask;
    }
    if (full || folder.is_some())
        && node.effects.contains(Files)
        && !node.effects.contains(Unreviewed)
        && (full_access_asks(node.id()) || context.file_access_needs_approval(node))
    {
        return Ask;
    }
    let in_folder = folder.as_deref().is_some_and(|folder| super::folder::stays_inside(s, node, folder));
    node.effects
        .iter()
        .map(|e| match e {
            Edits | History => Allow,
            Files if in_folder => Allow,
            Files | Network | Plugin | Automation if full && !full_access_asks(node.id()) => Allow,
            Files | Network if full => Ask,
            Reserved if full && full_access_runs(node.id()) => Allow,
            Files | Network => Remember,
            Replaces if private_project => Allow,
            Plugin | Automation | Reserved | Replaces => Ask,
            Unreviewed => Deny,
        })
        .max()
        .unwrap_or(Allow)
}

/// Names the strongest external effect for an approval/refusal.
pub(super) fn reason(effects: Effects) -> &'static str {
    use Effect::*;
    if effects.contains(Unreviewed) {
        "it uses an unreviewed external runner or plugin"
    } else if effects.contains(Plugin) {
        "it runs a plugin's code; approve each run"
    } else if effects.contains(Replaces) {
        "it replaces the open project"
    } else if effects.contains(Automation) || effects.contains(Reserved) {
        "it is reserved to you (plugins, scripts, tasks, models and the GeoLibre runner)"
    } else if effects.contains(Files) && effects.contains(Network) {
        "it reads files and connects to addresses on the internet"
    } else if effects.contains(Files) {
        "it reads or writes files on this computer"
    } else if effects.contains(Network) {
        "it connects to an address on the internet"
    } else {
        "this operation needs your approval"
    }
}
/// Why an operation that asks was not run where nothing can ask for approval (the standalone MCP
/// server, a run with no approval to consume): the step that asks, what held it back, and what lets
/// it run (#3985).
pub(super) fn unasked(s: &Session, scope: &Scope, root: &Node, context: &DecisionContext) -> String {
    /// The deepest step of `n` that doesn't run as it is: a script's or a task's line, not the script.
    fn asking<'a>(s: &Session, scope: &Scope, n: &'a Node, context: &DecisionContext) -> Option<&'a Node> {
        n.children
            .iter()
            .find_map(|c| asking(s, scope, c, context))
            .or_else(|| (decide(s, scope, n, context).ok() != Some(Decision::Allow)).then_some(n))
    }
    /// The principal an imported item or a plugin narrows: whose access level the step is held to.
    fn principal(k: &Kind) -> &Kind {
        match k {
            Kind::Item { within, .. } | Kind::Plugin { within, .. } => principal(within),
            other => other,
        }
    }
    let node = asking(s, scope, root, context).unwrap_or(root);
    // A step this caller may not run at all is refused as such: no setting of its own runs it.
    if let Err(refused) = decide(s, scope, node, context) {
        return refused;
    }
    let id = node.id();
    let principal = principal(&scope.kind);
    let full = matches!(
        principal,
        Kind::Assistant(AssistantAccess::Full)
            | Kind::Agent { access: AgentAccess::Level(AssistantAccess::Full) | AgentAccess::CliYes | AgentAccess::Full, .. }
    );
    // The way out names what this caller has: a standalone server's options, or the app's settings.
    let (yourself, full_level) = match principal {
        Kind::Agent { users_project: false, .. } => ("run it in the RustGIS app or with rustgis-cli run", "--access full"),
        Kind::Agent { .. } => ("run it yourself in RustGIS", "Connected agent access at Full access"),
        _ => ("run it yourself in RustGIS", "the assistant's Full access"),
    };
    let at_full = match principal {
        Kind::Agent { users_project: false, .. } => "this server runs it at --access full".to_string(),
        _ => format!("{full_level} runs it"),
    };
    // A save over another file asks at every level, Full access included ([`crate::cmd::project`]).
    // Only a caller at Full access, which reads files anyway, learns that the file exists; below it
    // every save asks, so the refusal says that and nothing about the file. A save whose file
    // couldn't be resolved names no file.
    let save = matches!(id, "project.save" | "project.saveAs") && node.file_places.is_none();
    let path = crate::cmd::ps(&node.params, "path");
    // A name a project can't be saved under is refused as such, whatever the file there.
    let unnamed =
        path.filter(|_| matches!(id, "project.save" | "project.saveAs")).and_then(|p| crate::cmd::project::project_path(p.into()).err());
    let why = if let Some(unnamed) = unnamed {
        unnamed
    } else if save && path.is_none() && !full {
        format!(
            "this project hasn't been saved to a file yet, and this caller's access level asks you first for any save ({at_full} for project.saveAs to a new file); {yourself}"
        )
    } else if save && path.is_none() {
        format!("this project hasn't been saved to a file yet; save it with project.saveAs and a path, or {yourself}")
    } else if matches!(id, "project.save" | "project.saveAs") && !full {
        format!(
            "it writes a project file, and this caller's access level asks you first for any save ({at_full} for a new file or the open project's own); {yourself}"
        )
    } else if let Some(held) = path.filter(|_| save).and_then(|p| context.place_held(&crate::cmd::project::saved_file(p.into()), yourself))
    {
        // Checked before whether the file exists: Full access doesn't read these folders either.
        held
    } else if let Some(path) =
        path.map(|p| crate::cmd::project::saved_file(p.into())).filter(|p| save && std::fs::symlink_metadata(p).is_ok())
    {
        format!("{} already exists and isn't the open project's file; save to a new file, or {yourself}", path.display())
    } else if !full {
        // Full access still asks for some steps, so this doesn't promise it runs this one.
        format!("{}, and this caller's access level asks you first; {yourself}, or see whether {full_level} runs it", reason(node.effects))
    } else if id.starts_with("connection.") {
        format!("it uses saved connections, sign-ins or keys, which only you manage; {yourself}")
    } else if full_access_asks(id) {
        format!("it writes the command log or saved sources, or runs SQL whose files can't be listed before it runs; {yourself}")
    } else if [Effect::Reserved, Effect::Replaces, Effect::Automation, Effect::Plugin, Effect::Unreviewed]
        .into_iter()
        .any(|effect| node.effects.contains(effect))
    {
        // Full access still asks for these whatever the files: the files aren't the reason.
        format!("{}; {yourself}", reason(node.effects))
    } else if node.effects.contains(Effect::Files) {
        context.held_files(node, yourself).unwrap_or_else(|| format!("{}; {yourself}", reason(node.effects)))
    } else {
        format!("{}; {yourself}", reason(node.effects))
    };
    let line = node.line.map(|line| format!("line {line}: ")).unwrap_or_default();
    format!("{line}'{id}' was not run: {why}. This call can't ask for your approval")
}

impl DecisionContext {
    /// The file an operation is held back by at Full access, and how to let it through.
    fn held_files(&self, node: &Node, yourself: &str) -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use super::protected_files::{Held, held_place};
            let path = crate::cmd::ps(&node.params, "path");
            // The path given is checked first, by its spelling and where it leads, whether or not a
            // file is there; a file found with it is named by that path, not its own name. Full
            // access learns nothing of what is in RustGIS's own folders.
            if let Some(held) = path.and_then(|p| self.place_held(std::path::Path::new(p), yourself)) {
                return Some(held);
            }
            let with = |given: &str| {
                format!(
                    "a file it reads or writes with {given} is in, or links into, RustGIS's own settings, data or plugin folders, or couldn't be checked against them; use files outside them, or {yourself}"
                )
            };
            Some(match held_place(node, &self.protected_roots) {
                Held::No => return None,
                Held::Unlisted => match path {
                    Some(path)
                        if node.id() == "layer.addData"
                            && crate::cmd::b(&node.params, "qgisStyle") != Some(false)
                            && crate::cmd::qgis::takes_style_beside(std::path::Path::new(path)) =>
                    {
                        // The files it would read without a style: the key is suggested only when
                        // they are listed and none of them is held back too.
                        match crate::cmd::layer::files_without_a_style(std::path::Path::new(path)) {
                            Some(files) => match files.iter().any(|file| self.place_held(file, yourself).is_some()) {
                                true => with(path),
                                false => format!(
                                    "a QGIS style (.qml) beside {path} would be read too, and the pictures a style names may be anywhere on this computer; add it with \"qgisStyle\": false to leave the style unread"
                                ),
                            },
                            None => format!("RustGIS can't list every file it would read or write before it runs; {yourself}"),
                        }
                    }
                    _ => format!("RustGIS can't list every file it would read or write before it runs; {yourself}"),
                },
                held @ (Held::Protected(_) | Held::Unresolved(_)) => match path {
                    Some(path) => with(path),
                    None => return held_text(held, yourself),
                },
                held => return held_text(held, yourself),
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (node, yourself);
            None
        }
    }
}

/// The refusal for a file held back at Full access, `None` when it isn't.
#[cfg(not(target_arch = "wasm32"))]
fn held_text(held: super::protected_files::Held<'_>, yourself: &str) -> Option<String> {
    use super::protected_files::Held;
    Some(match held {
        Held::No => return None,
        Held::Unlisted => format!("RustGIS can't list every file it would read or write before it runs; {yourself}"),
        Held::UnknownRoots => {
            format!("RustGIS couldn't list its own settings and plugin folders to check the files against; {yourself}")
        }
        Held::Protected(path) => format!(
            "{} is in, or links into, RustGIS's own settings, data or plugin folders; use a file outside them, or {yourself}",
            path.display()
        ),
        Held::Unresolved(path) => format!(
            "RustGIS couldn't resolve {} to check it against its own settings, data and plugin folders; use another file, or {yourself}",
            path.display()
        ),
    })
}

/// Explains denial without exposing private source or account equality data.
fn refusal(s: &Session, k: &Kind, n: &Node) -> String {
    match k {
        Kind::Item { kind, name, .. } => format!(
            "{}: this {kind} '{name}' came from a file, or was made or changed by an assistant, agent or plugin, so its steps may only edit the project; recreate the step yourself to run it",
            n.id()
        ),
        Kind::Plugin { pin, .. } => {
            let m = &pin.0.manifest;
            if is_plugin_blocked_database_command(n.id()) {
                return format!("{} cannot run '{}' (plugins can't access databases or run SQL)", m.name, n.id());
            }
            if let Op::Tool(tool) = &n.op
                && tool.plugin().is_some_and(|p| p.0.manifest.id != m.id)
            {
                return format!("{} cannot run '{}' (another plugin's code)", m.name, n.id());
            }
            let missing = if n.effects.contains(Effect::Edits) && !m.has(Permission::Edit) {
                Some("'edit' permission")
            } else if n.effects.contains(Effect::Files)
                && n.effects.contains(Effect::Network)
                && (!m.has(Permission::Files) || !m.has(Permission::Network))
            {
                Some("'files' and 'network' permissions")
            } else if n.effects.contains(Effect::Files) && !m.has(Permission::Files) {
                Some("'files' permission")
            } else if n.effects.contains(Effect::Network) && !m.has(Permission::Network) {
                Some("'network' permission")
            } else {
                None
            };
            match missing {
                Some(permission) => format!("{} needs the {permission} to run '{}'", m.name, n.id()),
                None => {
                    format!("{} cannot run '{}' (plugins can't run another plugin's code, automation or reserved actions)", m.name, n.id())
                }
            }
        }
        _ if n.effects.contains(Effect::History) => {
            let top = if n.id() == "edit.undo" { s.undo_actor() } else { s.redo_actor() };
            let whose = if top == Some(None) { "the user's" } else { "another agent's" };
            format!("an agent cannot undo or redo {whose} step; it undoes and redoes only its own top step")
        }
        _ => format!(
            "'{}' was not run: {}. This caller needs approval or --yes; these actions are reserved to the user unless this caller has full access",
            n.id(),
            reason(n.effects)
        ),
    }
}

/// File effects targeting the log or settings, or SQL whose sources cannot be inferred from
/// a database parameter.
fn full_access_asks(id: &str) -> bool {
    matches!(
        id,
        "project.log" | "project.exportLog" | "sources.save" | "sources.favourite" | "sources.remove" | "sql.query" | "layer.addSql"
    )
}

/// The `Reserved` commands the assistant's Full access runs without asking: they work with data,
/// models and plugins already there. Every other one asks: installing, enabling or removing
/// plugins and the GeoLibre runner, sign-ins, connections and their saved credentials, S3 listings
/// that use a connection, extensions, the command log and other app settings. A new `Reserved`
/// command asks until it is listed here.
fn full_access_runs(id: &str) -> bool {
    matches!(
        id,
        "gpkg.saveEdits"
            | "pg.saveEdits"
            | "layer.addDownload"
            | "model.new"
            | "model.save"
            | "plugin.list"
            | "plugin.registry"
            | "plugin.panel"
    )
}

/// Direct database and SQL commands are excluded from plugins even when a plugin holds `files`
/// and `network` permissions: they can use the user's live PostGIS session, reach local database
/// hosts outside HTTP address checks, or run DuckDB SQL. A DuckDB or GeoPackage file's tables
/// added with `layer.addData` stay a file read under `files`: that path runs no SQL the caller
/// writes, reaches no host and uses no saved session.
fn is_plugin_blocked_database_command(id: &str) -> bool {
    matches!(
        id,
        "pg.tables"
            | "pg.addLayer"
            | "pg.discardEdits"
            | "info.databaseTables"
            | "layer.addDatabase"
            | "sql.query"
            | "sql.schema"
            | "layer.addSql"
    )
}
