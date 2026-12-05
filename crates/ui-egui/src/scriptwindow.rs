//! The Script editor in a window of its own (#3824): a system window where the app can open one
//! and a window inside it where it can't (the browser), with the script's lines numbered.

use egui::text_edit::TextEditOutput;
use egui::{Ui, ViewportBuilder, ViewportCommand, ViewportId};
use serde_json::Value;

use crate::theme::Tokens;
use crate::{RightPane, RustGisApp};

/// The window's id among the app's viewports.
fn viewport() -> ViewportId {
    ViewportId::from_hash_of("script_window")
}

/// Whether the editor is in its window, and a move or a call for it that waits for the frame to
/// be drawn.
#[derive(Default)]
pub(crate) struct Detached {
    pub(crate) out: bool,
    /// Asked to move it (`true`: out), done once the frame has drawn it where it is: one box
    /// can't be in two places in a frame.
    asked: Option<bool>,
    /// The window is to come forward: the Script was opened while it holds the editor.
    pub(crate) forward: bool,
    /// The right-click menu of the system window's fields: the main window's closes a menu whose
    /// field it doesn't draw.
    menu: crate::fieldmenu::FieldMenu,
}

/// `ui.script.window {"detached": …}`; without it, the other of the two.
pub(crate) fn command(app: &mut RustGisApp, params: &Value) -> Result<(), String> {
    let w = &mut app.workflow.script_window;
    let out = match params.get("detached") {
        None | Some(Value::Null) => !w.asked.unwrap_or(w.out),
        Some(Value::Bool(out)) => *out,
        Some(_) => return Err(tl!("\"detached\" is true or false").to_string()),
    };
    w.asked = (out != w.out).then_some(out);
    Ok(())
}

/// Whether the Script Results window is drawn by the script's system window rather than the main
/// one.
pub(crate) fn owns_details(app: &RustGisApp, ctx: &egui::Context) -> bool {
    app.workflow.script_window.out && !ctx.embed_viewports()
}

/// What the Script pane shows while the editor is in its window.
pub(crate) fn placeholder(app: &mut RustGisApp, ui: &mut Ui) {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.label(tl!("The script is in a window of its own."));
        if ui.button(tl!("Bring it back")).clicked() {
            app.workflow.script_window.asked = Some(false);
        }
    });
}

/// The window, while the editor is in it, and then a move asked for.
pub(crate) fn show(app: &mut RustGisApp, ctx: &egui::Context) {
    if app.workflow.script_window.out {
        window(app, ctx);
    }
    app.workflow.script_window.forward = false;
    let Some(out) = app.workflow.script_window.asked.take() else { return };
    app.workflow.script_window.out = out;
    if out {
        // The map takes the pane's room.
        app.ui.close_right(RightPane::Script);
    } else {
        app.ui.open_right(RightPane::Script);
    }
    ctx.request_repaint();
}

fn window(app: &mut RustGisApp, ctx: &egui::Context) {
    crate::analysispane::start_over_in_another_project(app);
    // A dialog or a question up in the main window: the editor waits for its answer.
    let waits = crate::chrome::behind_a_dialog(app, ctx);
    let forward = app.workflow.script_window.forward || app.workflow.script_focus_requested;
    // As large as the editor likes, within an app window that holds it (the browser's).
    let screen = ctx.content_rect();
    let size = egui::vec2(760.0, 680.0).min(screen.size() - egui::vec2(48.0, 96.0));
    if ctx.embed_viewports() {
        inside_the_app(app, ctx, size, forward);
        return;
    }
    let builder = ViewportBuilder::default().with_title(tl!("Script")).with_inner_size(size).with_min_inner_size([360.0, 320.0]);
    ctx.show_viewport_immediate(viewport(), builder, |ui, _| {
        let t = Tokens::get(ui.ctx());
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) {
            app.workflow.script_window.asked = Some(false);
        }
        let asked = asked_of_the_main_window(app);
        if waits {
            ctx.input_mut(|i| i.events.retain(|e| !types(e)));
        }
        std::mem::swap(&mut app.ui.field_menu, &mut app.workflow.script_window.menu);
        crate::fieldmenu::play(app, &ctx);
        crate::chrome::window_shortcuts(app, &ctx);
        egui::CentralPanel::default().show(ui, |ui| {
            if waits {
                ui.disable();
            }
            crate::analysispane::script_editor(app, ui, &t);
        });
        crate::analysispane::script_details(app, &ctx);
        crate::fieldmenu::show(app, &ctx);
        std::mem::swap(&mut app.ui.field_menu, &mut app.workflow.script_window.menu);
        if asked_of_the_main_window(app) != asked {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        } else if forward {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    });
}

/// The window where the app can't open one of the system's (the browser): its keys, dialogs and
/// menus are the app's own. Drawn here rather than by egui's stand-in for a viewport, which
/// opens in the top corner and can't be closed.
fn inside_the_app(app: &mut RustGisApp, ctx: &egui::Context, size: egui::Vec2, forward: bool) {
    let mut open = true;
    let shown = egui::Window::new(tl!("Script"))
        .id(egui::Id::unique("script_window"))
        .open(&mut open)
        .collapsible(false)
        .default_pos(ctx.content_rect().center() - size / 2.0)
        .default_size(size)
        .min_size([360.0, 320.0])
        .show(ctx, |ui| {
            let t = Tokens::get(ui.ctx());
            crate::analysispane::script_editor(app, ui, &t);
        });
    if let Some(shown) = shown.filter(|_| forward) {
        ctx.move_to_top(shown.response.layer_id);
    }
    if !open {
        app.workflow.script_window.asked = Some(false);
    }
}

/// What the main window shows to be answered or used: it comes forward when this changes.
fn asked_of_the_main_window(app: &RustGisApp) -> (Option<&'static str>, bool, bool, bool) {
    (app.dialogs.open, app.ui.command_search.is_some(), app.ui.backstage, crate::saveprompt::waiting(app))
}

/// Whether an event types or runs something.
fn types(e: &egui::Event) -> bool {
    matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Ime(_))
}

/// The room the line numbers of `script` take, in points.
pub(crate) fn numbers_width(ui: &Ui, script: &str) -> i8 {
    let digits = script.split('\n').count().to_string().len().max(2);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let digit = ui.fonts_mut(|f| f.glyph_width(&font, '0'));
    (digit * digits as f32 + 8.0).min(f32::from(i8::MAX)) as i8
}

/// Each line of the text, with the top and bottom of its first row, in the galley's own
/// coordinates: a line that wraps is one, as a run's error names them.
fn numbered(galley: &egui::Galley) -> Vec<(usize, egui::Rangef)> {
    let (mut line, mut first, mut out) = (1, true, Vec::new());
    for row in &galley.rows {
        if first {
            out.push((line, row.rect().y_range()));
        }
        first = row.ends_with_newline;
        line += usize::from(row.ends_with_newline);
    }
    out
}

/// The line numbers, to the left of the box's text.
pub(crate) fn paint_numbers(ui: &Ui, out: &TextEditOutput, room: f32) {
    let origin = crate::widgets::text_origin(out);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let color = ui.visuals().weak_text_color();
    let right = out.response.rect.left() + room - 4.0;
    for (line, rows) in numbered(&out.galley) {
        let top = rows.min + origin.y;
        if ui.clip_rect().y_range().intersects(egui::Rangef::new(top, rows.max + origin.y)) {
            ui.painter().text(egui::pos2(right, top), egui::Align2::RIGHT_TOP, line, font.clone(), color);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
