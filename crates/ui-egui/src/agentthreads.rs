//! Agent threads on this computer (desktop). The assistant hands tasks to coding agents through
//! ACP ([`rustgis_assistant::acp`]); each task starts a thread that works in the background while
//! the conversation goes on, with a small window showing what it does and asking the user what it
//! asks. When it finishes, its report goes to the assistant, and the thread waits for follow-ups
//! with what it did in its context. Several threads can work at once.
//!
//! Threads end with a new conversation, when the user closes them, or after half an hour idle.

use std::path::{Path, PathBuf};
use std::time::Duration;

use egui::{Align, Layout, RichText, Ui, vec2};
use rustgis_assistant::{
    AssistantAccess,
    acp::{self, AgentSpec, Choice, Event, Permission},
};

use crate::RustGisApp;
use crate::localagents::{PreparedRun, Run};
use crate::theme::{Tokens, semibold};

/// How long a thread may wait for a follow-up before it's closed.
const IDLE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// A line in a thread's window.
enum Feed {
    /// A task it was given.
    Task(String),
    Said(String),
    Tool(String),
    Plan(String),
    Status(String),
}

struct ThreadRun {
    id: String,
    label: &'static str,
    run: Run,
    chat: Chat,
    window: bool,
    /// The newest of its RustGIS actions seen waiting (their ids only grow): the window opens when
    /// a newer one waits, so Hide still works while the same ones wait.
    map_seen: Option<u64>,
}

/// The most entries a chat keeps (the oldest go first).
const MAX_FEED: usize = 500;

/// Transcript and approval UI shared by a delegated window and a direct chat.
struct Chat {
    feed: Vec<Feed>,
    requests: Vec<Permission>,
    working: bool,
    /// When the task started, or when it went idle.
    since: web_time::Instant,
}

impl Default for Chat {
    fn default() -> Self {
        Self { feed: Vec::new(), requests: Vec::new(), working: false, since: web_time::Instant::now() }
    }
}

impl Chat {
    fn task(&mut self, task: String) {
        self.working = true;
        self.since = web_time::Instant::now();
        self.feed(Feed::Task(task));
    }

    fn ended(&mut self) {
        self.working = false;
        self.requests.clear();
        self.since = web_time::Instant::now();
    }

    fn poll(&mut self, run: &Run, auto: bool) -> (Option<(String, bool)>, bool) {
        // Automatic approval allows once; requests without a once-only option wait for
        // the user's decision.
        if auto {
            self.requests.retain(|p| {
                if p.can_once {
                    run.answer(p, Choice::Allow);
                    false
                } else {
                    true
                }
            });
        }
        let mut done = None;
        let mut asked = false;
        for event in run.events() {
            match event {
                Event::Permission(p) if auto && p.can_once => run.answer(&p, Choice::Allow),
                Event::Permission(p) => {
                    self.requests.push(p);
                    asked = true;
                }
                Event::Text(s) => self.feed(Feed::Said(s)),
                Event::Tool(s) => self.feed(Feed::Tool(s)),
                Event::Plan(p) => self.feed(Feed::Plan(p.join(" · "))),
                Event::Done { report, error } => {
                    self.ended();
                    done = Some((report, error));
                }
                Event::Closed => self.ended(),
            }
        }
        (done, asked)
    }

    fn feed(&mut self, f: Feed) {
        if self.feed.len() >= MAX_FEED {
            self.feed.remove(0);
        }
        self.feed.push(f);
    }
}

/// The threads, and whether they started the relay (and stop it when the last one ends).
#[derive(Default)]
pub struct Threads {
    runs: Vec<ThreadRun>,
    relay_ours: bool,
    pane: Option<Pane>,
    /// A stopped startup has no receiver. Join its worker at shutdown so it can reap any
    /// process that started after the receiver was dropped.
    starting_jobs: Vec<std::thread::JoinHandle<()>>,
}

impl Threads {
    /// How many threads there are, working or waiting for a follow-up.
    pub(crate) fn count(&self) -> usize {
        self.runs.len() + usize::from(self.pane.as_ref().is_some_and(Pane::live))
    }

    /// Publish the shared approval setting synchronously to every live ACP session.
    pub(crate) fn set_access(&self, access: AssistantAccess) {
        for t in &self.runs {
            t.run.set_access(access);
        }
        if let Some(run) = self.pane.as_ref().and_then(|p| p.run.as_ref()) {
            run.set_access(access);
        }
    }
}

/// Put the real process fixture into the same live-thread collection the checkbox updates.
#[cfg(test)]
pub(crate) fn insert_test_run(app: &mut RustGisApp, run: Run) {
    app.assistant.threads.runs.push(ThreadRun {
        id: "goose-1".into(),
        label: "goose",
        run,
        chat: Chat { working: true, ..Chat::default() },
        window: false,
        map_seen: None,
    });
}

impl Drop for Threads {
    fn drop(&mut self) {
        // Ordinary Close/New conversation clears runs without blocking. Actual application
        // shutdown also waits for cleanup workers, so no child is abandoned on process exit.
        self.runs.clear();
        self.pane = None;
        for job in self.starting_jobs.drain(..) {
            let _ = job.join();
        }
        crate::localagents::finish_stops();
    }
}

pub(crate) const CLI_NAME: &str = if cfg!(windows) { "rustgis-cli.exe" } else { "rustgis-cli" };

/// The CLI shipped beside the app.
pub(crate) fn cli_beside(app_exe: &Path) -> Option<PathBuf> {
    let cli = app_exe.with_file_name(CLI_NAME);
    cli.is_file().then_some(cli)
}

/// The CLI of the running app: beside it, or where the macOS installs put it (the same lookup as
/// the connection test's, so the two never disagree).
pub(crate) fn cli() -> Option<PathBuf> {
    crate::connectui::installed_cli(std::env::current_exe().ok().as_deref())
}

/// Starts the tasks the assistant handed out, passes on what threads did, asked and reported,
/// and gives the assistant the reports once it's free.
pub fn poll(app: &mut RustGisApp, ctx: &egui::Context) {
    // Apply restored/programmatic setting changes before queued tasks or follow-ups start.
    let access = app.assistant.agents_access;
    let auto = access == AssistantAccess::Full;
    app.assistant.threads.set_access(access);
    let delegations = app.assistant.agent.as_mut().map(|a| a.take_delegations()).unwrap_or_default();
    for d in delegations {
        start(app, d, ctx);
    }
    poll_pane(app, ctx);
    let (mut reports, mut closed) = (Vec::new(), Vec::new());
    for t in &mut app.assistant.threads.runs {
        let newest = t.run.map_approvals().iter().map(|a| a.id).max();
        if newest > t.map_seen {
            t.window = true;
            t.map_seen = newest;
        }
        let (done, asked) = t.chat.poll(&t.run, auto);
        if let Some((report, error)) = done {
            t.window = !t.chat.requests.is_empty() || !t.run.map_approvals().is_empty();
            reports.push((t.id.clone(), format!("{report}\n\n(Its files: {})", t.run.work.display()), error));
        } else if asked {
            t.window = true;
        }
        if !t.chat.working && (t.run.finished() || t.chat.since.elapsed() > IDLE_LIMIT) {
            closed.push(t.id.clone());
        }
    }
    if let Some(agent) = app.assistant.agent.as_mut() {
        for (id, report, error) in reports {
            agent.thread_report(&id, report, error);
        }
    }
    for id in closed {
        close(app, &id);
    }
    // Keep a report that could start a built-in turn until its chat is visible again.
    if app.assistant.threads.pane.is_none() {
        deliver(app, ctx);
    }
}

/// The threads' reports, to the assistant once it's free.
fn deliver(app: &mut RustGisApp, ctx: &egui::Context) {
    let Some(mut agent) = app.assistant.agent.take() else { return };
    let step = agent.deliver(&app.session);
    app.assistant.agent = Some(agent);
    if let Some(step) = step {
        crate::assistant::follow(app, step, ctx);
    }
}

/// Starts a thread on a task, or sends a follow-up to one.
fn start(app: &mut RustGisApp, d: rustgis_assistant::agent::Delegation, ctx: &egui::Context) {
    crate::assistant::notice_agent_access_upgrade(app);
    if d.follow_up {
        let access = app.assistant.agents_access;
        let sent = app.assistant.threads.runs.iter_mut().find(|t| t.id == d.thread).is_some_and(|t| {
            let sent = !t.chat.working && t.run.follow_up(&d.task, access);
            if sent {
                t.window = true;
                t.chat.task(d.task.clone());
            }
            sent
        });
        if !sent {
            fail(app, &d.thread, format!("{} couldn't take the follow-up: its thread has ended.", d.agent.label));
        }
        return;
    }
    let started = ensure_relay(app).and_then(|relay| {
        let (command, cli, work) = launch_details(d.agent)?;
        Run::start(d.agent, &command, &d.task, &relay, &cli, work, app.assistant.agents_access, ctx.clone())
    });
    match started {
        Ok(run) => app.assistant.threads.runs.push(ThreadRun {
            id: d.thread,
            label: d.agent.label,
            run,
            chat: Chat { feed: vec![Feed::Task(d.task)], working: true, ..Chat::default() },
            window: true,
            map_seen: None,
        }),
        Err(e) => fail(app, &d.thread, e),
    }
}

/// Agent windows and the pane share the same listener and its lifetime.
fn ensure_relay(app: &mut RustGisApp) -> Result<rustgis_assistant::relay::Relay, String> {
    if app.relay.is_none() {
        app.run("ui.mcpRelay", serde_json::json!({}))?;
        app.assistant.threads.relay_ours = app.relay.is_some();
    }
    app.relay.clone().ok_or_else(|| tl!("The MCP relay couldn't start.").into())
}

fn launch_details(spec: &AgentSpec) -> Result<(Vec<String>, PathBuf, PathBuf), String> {
    let command = acp::command(spec).ok_or_else(|| {
        let message = if spec.adapter.is_some() {
            "{agent} or the Node.js needed for its ACP adapter wasn't found. Install it and try again."
        } else {
            "{agent} wasn't found. Install it and try again."
        };
        crate::i18n::fmt(message, &[("agent", spec.label)])
    })?;
    let cli = cli().ok_or(if cfg!(target_os = "macos") {
        tl!("rustgis-cli isn't beside RustGIS or where the macOS installs put it")
    } else {
        tl!("rustgis-cli isn't beside RustGIS")
    })?;
    let work = crate::localagents::work_folder(spec.id)?;
    Ok((command, cli, work))
}

/// A thread that couldn't do its task: the assistant hears why, and the thread is gone.
fn fail(app: &mut RustGisApp, id: &str, why: String) {
    if let Some(agent) = app.assistant.agent.as_mut() {
        agent.thread_report(id, why, true);
    }
    close(app, id);
}

/// Ends a thread (stopping its agent and everything it started).
fn close(app: &mut RustGisApp, id: &str) {
    app.assistant.threads.runs.retain(|t| t.id != id);
    if let Some(agent) = app.assistant.agent.as_mut() {
        agent.thread_closed(id);
    }
    stop_relay_if_unused(app);
}

/// Stops a working thread at the user's word: the assistant hears that, and the thread ends.
fn stop(app: &mut RustGisApp, id: &str) {
    let label = app.assistant.threads.runs.iter().find(|t| t.id == id).map(|t| t.label).unwrap_or_default();
    let working = app.assistant.threads.runs.iter().any(|t| t.id == id && t.chat.working);
    if working && let Some(agent) = app.assistant.agent.as_mut() {
        agent.thread_report(id, crate::i18n::fmt("{agent} was stopped by you.", &[("agent", label)]), true);
    }
    close(app, id);
}

fn stop_relay_if_unused(app: &mut RustGisApp) {
    if app.assistant.threads.count() == 0 && std::mem::take(&mut app.assistant.threads.relay_ours) && !crate::connectui::enabled(app) {
        let _ = app.run("ui.mcpRelay", serde_json::json!({"stop": true}));
    }
}

/// Ends every thread (a new conversation).
pub fn end_all(app: &mut RustGisApp) {
    app.assistant.threads.runs.clear();
    use_builtin(app);
}

fn clock(since: web_time::Instant) -> String {
    let secs = since.elapsed().as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The threads in the assistant pane: each one's state, Show or Hide its window, and Close.
pub fn list(app: &mut RustGisApp, ui: &mut Ui, t: &Tokens) {
    if app.assistant.threads.runs.is_empty() {
        return;
    }
    let mut close_id = None;
    ui.label(RichText::new(tl!("Agent threads")).small().strong());
    for th in &mut app.assistant.threads.runs {
        ui.horizontal(|ui| {
            let (state, color) = if !th.chat.requests.is_empty() || !th.run.map_approvals().is_empty() {
                (tl!("Waiting for your answer").to_string(), t.amber)
            } else if th.chat.working {
                (format!("{} {}", tl!("Working"), clock(th.chat.since)), t.accent_text)
            } else {
                (tl!("Idle").to_string(), t.text_dim)
            };
            ui.label(RichText::new(format!("{} · {}", th.id, th.label)).small());
            ui.label(RichText::new(state).small().color(color));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("×").on_hover_text(tl!("Close thread")).clicked() {
                    close_id = Some(th.id.clone());
                }
                if th.chat.working || !th.chat.requests.is_empty() || !th.run.map_approvals().is_empty() {
                    let label = if th.window { tl!("Hide") } else { tl!("Show") };
                    if ui.small_button(label).clicked() {
                        th.window = !th.window;
                    }
                }
            });
        });
    }
    ui.add_space(4.0);
    if let Some(id) = close_id {
        stop(app, &id);
    }
    if app.assistant.threads.runs.iter().any(|th| th.chat.working || !th.run.map_approvals().is_empty()) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

/// A small window for each working thread: what its agent says and does, what it asks, and Stop.
pub fn windows(app: &mut RustGisApp, ctx: &egui::Context) {
    if app.assistant.threads.runs.is_empty() {
        return;
    }
    let t = Tokens::get(ctx);
    let screen = ctx.content_rect();
    let mut stop_id = None;
    for (i, th) in app.assistant.threads.runs.iter_mut().enumerate() {
        if !th.window || !(th.chat.working || !th.chat.requests.is_empty() || !th.run.map_approvals().is_empty()) {
            continue;
        }
        let offset = 28.0 * i as f32;
        let mut open = true;
        egui::Window::new(format!("{} · {}", th.label, th.id))
            .id(egui::Id::unique(("acp_thread", th.id.as_str())))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_size(vec2(380.0, 320.0))
            .default_pos(egui::pos2(screen.right() - 400.0 - offset, screen.bottom() - 380.0 - offset))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(clock(th.chat.since)).small().color(t.text_dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(tl!("Stop")).clicked() {
                            stop_id = Some(th.id.clone());
                        }
                        if ui.small_button(tl!("Open folder")).clicked() {
                            let _ = crate::open_with_system(&th.run.work);
                        }
                    });
                });
                th.chat.approvals(ui, &t, &app.session.registry, &th.run);
                ui.separator();
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| th.chat.transcript(ui, &t));
            });
        // Closing the window hides it; the thread goes on (Show brings it back).
        if !open {
            th.window = false;
        }
    }
    if let Some(id) = stop_id {
        stop(app, &id);
    }
    // Clocks and feeds move without input.
    ctx.request_repaint_after(Duration::from_millis(500));
}

impl Chat {
    fn approvals(&mut self, ui: &mut Ui, t: &Tokens, registry: &rustgis_engine::Registry, run: &Run) {
        let frame = egui::Frame::NONE.fill(t.amber.gamma_multiply(0.15)).corner_radius(6).inner_margin(8);
        let pending = run.map_approvals();
        if let Some(p) = pending.first() {
            frame.show(ui, |ui| {
                ui.push_id(p.id, |ui| {
                    if let Some(allow) = crate::approvalcard::agent_request(ui, registry, &p.reviews, pending.len()) {
                        run.answer_map(p.id, allow);
                    }
                });
            });
        }
        if let Some(p) = self.requests.first() {
            let answer = ui
                .push_id(&p.id, |ui| {
                    frame
                        .stroke(egui::Stroke::new(1.0, t.amber))
                        .show(ui, |ui| {
                            ui.label(RichText::new(tl!("An agent on this computer asks to:")).font(semibold(12.5)));
                            ui.label(RichText::new(&p.title).small());
                            if !p.detail.is_empty() {
                                // The whole input (up to 4 KB), scrolled rather than cut.
                                egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                                    ui.label(RichText::new(&p.detail).monospace().small());
                                });
                            }
                            if !p.can_once {
                                ui.label(tl!("This request has no one-time allow option."));
                            }
                            ui.horizontal_wrapped(|ui| {
                                let mut choice = None;
                                if crate::widgets::primary_button(ui, tl!("Allow"), p.can_once && p.complete, vec2(70.0, 26.0)).clicked() {
                                    choice = Some(Choice::Allow);
                                }
                                if p.can_always && ui.add_enabled(p.complete, egui::Button::new(tl!("Always allow"))).clicked() {
                                    choice = Some(Choice::AllowAlways);
                                }
                                if ui.button(tl!("Decline")).clicked() {
                                    choice = Some(Choice::Reject);
                                }
                                choice
                            })
                            .inner
                        })
                        .inner
                })
                .inner;
            if let Some(choice) = answer {
                run.answer(p, choice);
                self.requests.remove(0);
            }
        }
    }

    fn transcript(&self, ui: &mut Ui, t: &Tokens) {
        for line in &self.feed {
            let text = match line {
                Feed::Task(s) => RichText::new(s).strong(),
                Feed::Said(s) => RichText::new(s),
                Feed::Tool(s) => RichText::new(format!("• {s}")).color(t.text_dim),
                Feed::Plan(s) => RichText::new(s).italics().color(t.text_dim),
                Feed::Status(s) => RichText::new(s).color(t.text_dim),
            };
            ui.label(text.small());
        }
    }
}

struct Pane {
    spec: &'static AgentSpec,
    opened: u64,
    input: String,
    chat: Chat,
    run: Option<Run>,
    starting: Option<std::sync::mpsc::Receiver<Result<PreparedRun, String>>>,
}

impl Pane {
    fn new(spec: &'static AgentSpec, opened: u64) -> Self {
        Self { spec, opened, input: String::new(), chat: Chat::default(), run: None, starting: None }
    }

    fn live(&self) -> bool {
        self.run.is_some() || self.starting.is_some()
    }

    fn end(&mut self, message: impl Into<String>) {
        self.starting = None;
        self.run = None;
        self.chat.ended();
        self.chat.feed(Feed::Status(message.into()));
    }
}

/// Leaving this responder revokes its grant. The built-in chat, drafts and settings are preserved.
pub(crate) fn use_builtin(app: &mut RustGisApp) {
    app.assistant.threads.pane = None;
    stop_relay_if_unused(app);
}

/// Revoke the pane's grant before the relay can run another call on a replacement project
/// or deliver a request to a pane that can no longer show its approvals.
pub(crate) fn stop_unavailable_pane(app: &mut RustGisApp) {
    let Some(pane) = &mut app.assistant.threads.pane else { return };
    if pane.live()
        && (pane.opened != app.session.opened
            || app.ui.right != Some(crate::RightPane::Assistant)
            || app.ui.backstage
            || app.relay.is_none())
    {
        pane.end(tl!("Agent stopped. Send a message to start a new session."));
        stop_relay_if_unused(app);
    }
}

fn poll_pane(app: &mut RustGisApp, ctx: &egui::Context) {
    use std::sync::mpsc::TryRecvError;

    let Some(pane) = &mut app.assistant.threads.pane else { return };
    if !pane.live() {
        return;
    }
    let access = app.assistant.agents_access;
    if let Some(starting) = &pane.starting {
        let landed = match starting.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(tl!("The agent couldn't start. Try again.").into())),
        };
        if let Some(result) = landed {
            pane.starting = None;
            match result.and_then(|prepared| prepared.begin(access)) {
                Ok(run) => pane.run = Some(run),
                Err(why) => pane.end(why),
            }
        }
    }
    if let Some(run) = &pane.run {
        let (done, _) = pane.chat.poll(run, access == AssistantAccess::Full);
        if !pane.chat.working && run.finished() {
            let message = done.map_or_else(|| tl!("The agent exited. Send a message to start a new session.").into(), |(report, _)| report);
            pane.end(message);
        } else if let Some((report, error)) = done
            && (error || !matches!(pane.chat.feed.last(), Some(Feed::Said(text)) if *text == report))
        {
            pane.chat.feed(if error { Feed::Status(report) } else { Feed::Said(report) });
        } else if !pane.chat.working && pane.chat.since.elapsed() > IDLE_LIMIT {
            pane.end(tl!("The agent session closed after being idle. Send a message to start a new session."));
        }
    }
    if pane.live() {
        // The worker and relay wake on events. Also give startup and idle deadlines a frame.
        ctx.request_repaint_after(Duration::from_millis(500));
    } else {
        stop_relay_if_unused(app);
    }
}

fn send_to_pane(app: &mut RustGisApp, ctx: &egui::Context) {
    let access = app.assistant.agents_access;
    let Some(pane) = &mut app.assistant.threads.pane else { return };
    let task = pane.input.trim().to_owned();
    if task.is_empty() || pane.chat.working {
        return;
    }
    if let Some(run) = &pane.run {
        if run.follow_up(&task, access) {
            pane.input.clear();
            pane.chat.task(task);
        } else {
            pane.end(tl!("The agent couldn't take the message. Send it again to start a new session."));
            stop_relay_if_unused(app);
        }
        return;
    }

    let spec = pane.spec;
    crate::assistant::notice_agent_access_upgrade(app);
    let relay = ensure_relay(app);
    let Some(pane) = &mut app.assistant.threads.pane else { return };
    let relay = match relay {
        Ok(relay) => relay,
        Err(why) => {
            pane.end(why);
            return;
        }
    };
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let wake = ctx.clone();
    let starting = std::thread::Builder::new().name("rustgis-agent-start".into()).spawn(move || {
        let result = launch_details(spec).and_then(|(command, cli, work)| {
            // The frame applies the current level when it accepts this startup.
            Run::prepare(spec, &command, &task, &relay, &cli, work, AssistantAccess::Ask, wake.clone(), acp::Conversation::Direct)
        });
        let _ = sender.try_send(result);
        wake.request_repaint();
    });
    match starting {
        Ok(job) => {
            pane.opened = app.session.opened;
            pane.chat.task(std::mem::take(&mut pane.input));
            pane.starting = Some(receiver);
            let jobs = &mut app.assistant.threads.starting_jobs;
            jobs.retain(|j| !j.is_finished());
            jobs.push(job);
        }
        Err(why) => {
            pane.end(crate::thread_refused(&why));
            stop_relay_if_unused(app);
        }
    }
}

/// Chooses from the same catalog as the agent windows. Availability is checked when the user
/// sends a message, so an installation or PATH change can be retried without resetting the chat.
pub(crate) fn responder_picker(app: &mut RustGisApp, ui: &mut Ui) {
    let enabled = !app.assistant.busy() && !app.assistant.waiting_to_send();
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt("assistant_responder")
            .selected_text(tl!("Built-in assistant"))
            .height(260.0)
            .show_ui(ui, |ui| {
                if ui.selectable_label(true, tl!("Built-in assistant")).clicked() {
                    ui.close();
                }
                for spec in acp::AGENTS {
                    if ui.selectable_label(false, spec.label).clicked() {
                        app.connect.view = false;
                        app.assistant.threads.pane = Some(Pane::new(spec, app.session.opened));
                        ui.close();
                    }
                }
            })
            .response
            .accessible_name(tl!("Who answers"));
    });
}

/// Draws the selected local agent's conversation in place of the built-in one.
pub(crate) fn show_pane(app: &mut RustGisApp, ui: &mut Ui, t: &Tokens) -> bool {
    let Some(pane) = &app.assistant.threads.pane else { return false };
    let (mut back, mut send, mut stop) = (false, false, false);
    let mut access = None;
    let label = pane.spec.label;
    let busy = pane.chat.working;
    let frame = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 6));
    frame.show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(label).strong());
            back = ui.small_button(tl!("Built-in assistant")).on_hover_text(tl!("Switch back to the built-in assistant")).clicked();
            if busy {
                stop = ui.button(tl!("Stop")).clicked();
            }
        });
        ui.label(RichText::new(tl!("Uses its own sign-in, limits and costs.")).small().color(t.text_dim));
        access = crate::assistant::outside_access_picker(ui, tl!("Agent window access"), app.assistant.agents_access);
        if app.assistant.agents_access == AssistantAccess::Full {
            ui.label(
                RichText::new(tl!("The agent's requests that offer a one-time approval are allowed automatically.")).small().color(t.red),
            );
        }
    });
    if back {
        use_builtin(app);
        ui.ctx().request_repaint();
        return true;
    }
    if let Some(access) = access {
        crate::assistant::set_agent_window_access(app, access);
    }
    let Some(pane) = &mut app.assistant.threads.pane else { return false };
    egui::Panel::bottom("agent_chat_composer").frame(frame.fill(t.pane)).show(ui, |ui| {
        let id = ui.make_persistent_id("agent_chat_message");
        if !busy && ui.memory(|m| m.has_focus(id)) {
            send = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        }
        egui::ScrollArea::vertical().max_height(68.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut pane.input)
                    .id(id)
                    .desired_width(f32::INFINITY)
                    .desired_rows(2)
                    .hint_text(tl!("Ask about the map, or tell it what to do…")),
            )
            .accessible_name(tl!("Message to the agent"));
        });
        ui.horizontal_wrapped(|ui| {
            if busy {
                ui.spinner();
                ui.label(if pane.starting.is_some() { tl!("Starting agent…") } else { tl!("Working") });
            } else {
                send |= crate::widgets::primary_button(ui, tl!("Send"), !pane.input.trim().is_empty(), vec2(64.0, 26.0)).clicked();
            }
        });
    });
    egui::ScrollArea::vertical().id_salt("agent_chat").stick_to_bottom(true).auto_shrink([false, false]).min_scrolled_height(0.0).show(
        ui,
        |ui| {
            frame.show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                pane.chat.transcript(ui, t);
                if let Some(run) = &pane.run {
                    pane.chat.approvals(ui, t, &app.session.registry, run);
                }
            });
        },
    );
    if stop {
        pane.end(tl!("Agent stopped. Send a message to start a new session."));
        stop_relay_if_unused(app);
    } else if send {
        send_to_pane(app, ui.ctx());
    }
    true
}

#[cfg(test)]
pub(crate) fn pane_fixture(app: &mut RustGisApp) {
    if let Some(spec) = AgentSpec::from_id("goose") {
        let mut pane = Pane::new(spec, app.session.opened);
        pane.chat.feed(Feed::Task("Which layers are visible?".into()));
        pane.chat.feed(Feed::Tool("List layers".into()));
        pane.chat.feed(Feed::Said("Countries and Cities are visible.".into()));
        app.assistant.threads.pane = Some(pane);
    }
}

#[cfg(test)]
pub(crate) fn in_pane(app: &RustGisApp) -> bool {
    app.assistant.threads.pane.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::Value;

    fn wait_for(h: &mut Harness<'_, RustGisApp>, label: &str) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            h.step();
            if h.query_by_label(label).is_some() {
                return;
            }
            assert!(std::time::Instant::now() < until, "Agent pane did not show {label}");
            std::thread::sleep(Duration::from_millis(10)); // test-wait: process output wakes the app, but the harness steps manually
        }
    }

    #[test]
    fn agent_pane_asks_stops_and_returns_to_the_builtin_draft() {
        let relay = rustgis_assistant::relay::Relay::start(0).unwrap();
        let mut app = RustGisApp::with_sample();
        app.connect.detected = Some(Vec::new());
        app.assistant.input = "Keep this draft".into();
        app.relay = Some(relay.clone());
        app.run("ui.pane.assistant", Value::Null).unwrap();
        let mut h = Harness::builder().with_size(vec2(1400.0, 860.0)).build_ui_state(
            |ui, app: &mut RustGisApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        h.get_by_label("Who answers").click();
        h.run_steps(3);
        h.get_by_label("goose").click();
        h.run_steps(3);
        assert!(in_pane(h.state()));
        h.get_by_label("Agent window access");
        assert!(h.query_by_label("Assistant settings").is_none());

        // Submit a prepared child in place of a user's installed executable. The pane must
        // activate it at Ask, even if the worker started with a now-stale Full setting.
        let work = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let ctx = h.ctx.clone();
        let pane = h.state_mut().assistant.threads.pane.as_mut().unwrap();
        let prepared = Run::prepare(
            pane.spec,
            &crate::localagents::fixture_command(&exe),
            "ASK",
            &relay,
            &exe,
            work.path().to_path_buf(),
            AssistantAccess::Full,
            ctx,
            acp::Conversation::Direct,
        )
        .unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        assert!(sender.try_send(Ok(prepared)).is_ok());
        pane.chat.task("ASK".into());
        pane.starting = Some(receiver);

        wait_for(&mut h, "An agent on this computer asks to:");
        h.get_by_label("Decline").click();
        wait_for(&mut h, "Declined.");
        h.state_mut().assistant.threads.pane.as_mut().unwrap().input = "HANG".into();
        h.step();
        h.get_by_label("Send").click();
        wait_for(&mut h, "• Working forever");
        h.get_by_label("Stop").click();
        h.run_steps(3);
        assert!(!h.state().assistant.threads.pane.as_ref().unwrap().live());
        h.get_by_label("Agent stopped. Send a message to start a new session.");
        h.get_by_label("Built-in assistant").click();
        h.run_steps(3);
        assert!(!in_pane(h.state()));
        assert_eq!(h.state().assistant.input, "Keep this draft");
        h.get_by_label("Assistant settings");
    }
}
