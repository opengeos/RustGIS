//! The page drawn on a thread of its own, on a copy of the maps (#3253), so a large page doesn't
//! hold the window. Only where reads run off the frame (the desktop and mobile apps).

use super::{PageKey, landings, page_failed, show_page};
use crate::RustGisApp;
use rustgis_engine::cmd::layout::{PageMaps, ViewFailed, ViewPage, draw_view_page};
use rustgis_engine::map::layout::Layout;
use rustgis_engine::render::layout::PageInfo;
use std::sync::{Arc, mpsc};

/// A page to draw. Sent to one long-lived thread: decoded pictures and charts are kept per
/// thread, and a thread per drawing would decode them again each time.
struct Job {
    layout: Arc<Layout>,
    copy: PageMaps,
    dpi: f64,
    info: PageInfo,
    pictures: bool,
    /// [`rustgis_engine::Session::opened`]: another project, other pictures.
    opened: u64,
    detail: f32,
    diagnostics: rustgis_engine::data::diagnostics::Capture,
    ctx: egui::Context,
    reply: mpsc::Sender<Done>,
}

struct Done {
    drawn: Result<ViewPage, ViewFailed>,
    /// None after a bug: a copy left half drawn gives nothing back.
    copy: Option<PageMaps>,
}

/// The drawing under way.
struct Flight {
    key: PageKey,
    /// The layout it is of ([`Layout::instance_id`]).
    pictured: u64,
    opened: u64,
    name: String,
    landed: (u64, u64),
    started: web_time::Instant,
    /// A new drawing was asked for while this one ran ([`super::LayoutView::redraw`]).
    again: bool,
    done: mpsc::Receiver<Done>,
}

#[derive(Default)]
pub(super) struct Worker {
    jobs: Option<mpsc::Sender<Job>>,
    flight: Option<Flight>,
    /// The last drawing's copy, drawn on again while the project hasn't changed: a zoom or a
    /// resize reads nothing anew.
    copy: Option<PageMaps>,
    /// The system refused the thread: pages are drawn on the interface's from then on.
    refused: bool,
    #[cfg(test)]
    pub(super) refuse: bool,
    #[cfg(test)]
    pub(super) panic: bool,
}

impl Worker {
    pub(super) fn drawing(&self) -> bool {
        self.flight.is_some()
    }

    pub(super) fn draw_again(&mut self) {
        if let Some(f) = &mut self.flight {
            f.again = true;
        }
    }

    /// The thread, started on first use.
    fn thread(&mut self) -> std::io::Result<&mpsc::Sender<Job>> {
        #[cfg(test)]
        if self.refuse {
            return Err(std::io::Error::other("refused"));
        }
        if self.jobs.is_none() {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::Builder::new().name("Layout page".into()).spawn(move || run(rx))?;
            self.jobs = Some(tx);
        }
        self.jobs.as_ref().ok_or_else(|| std::io::Error::other("no thread"))
    }
}

fn run(jobs: mpsc::Receiver<Job>) {
    let mut opened = None;
    for job in jobs {
        if opened.replace(job.opened).is_some_and(|before| before != job.opened) {
            rustgis_engine::render::forget_decoded_pictures();
        }
        let Job { layout, mut copy, dpi, info, pictures, detail, diagnostics, ctx, reply, .. } = job;
        let _diagnostics = diagnostics.enter();
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            #[cfg(test)]
            assert!(info.page_name != tests::PANIC, "a bug in drawing");
            rustgis_engine::render::rustgis_tiles::template::with_optional_detail(Some(detail), || {
                draw_view_page(&layout, copy.maps_mut(), dpi, &info, pictures)
            })
        }));
        let done = match drawn {
            Ok(drawn) => Done { drawn, copy: Some(copy) },
            Err(payload) => {
                let incident = rustgis_engine::data::incident::caught(payload.as_ref());
                let error = rustgis_engine::data::incident::message("Layout view", false, &incident.id);
                Done { drawn: Err(ViewFailed { error, text_losses: Vec::new(), text_note: None }), copy: None }
            }
        };
        // The view may be gone: nothing to tell then.
        let _ = reply.send(done);
        ctx.request_repaint();
    }
}

/// Starts drawing the page for `key`. False when there is no thread to draw it on, which is said
/// once: the caller draws it on its own.
pub(super) fn start(
    app: &mut RustGisApp,
    ctx: &egui::Context,
    layout: &Arc<Layout>,
    key: PageKey,
    dpi: f64,
    info: &PageInfo,
    pictures: bool,
) -> bool {
    if !app.reads_off_frame || cfg!(target_arch = "wasm32") || app.layout.worker.refused {
        return false;
    }
    let jobs = match app.layout.worker.thread() {
        Ok(jobs) => jobs.clone(),
        Err(error) => {
            app.layout.worker.refused = true;
            app.session.warn(crate::i18n::fmt(
                "Layout pages are drawn on the interface's thread, which holds the window: no thread could be started ({error}).",
                &[("error", &error.to_string())],
            ));
            return false;
        }
    };
    let kept = app.layout.worker.copy.take().filter(|c| app.session.page_maps_current(c));
    let copy = kept.unwrap_or_else(|| app.session.page_maps());
    let (reply, done) = mpsc::channel();
    #[cfg(test)]
    let info = &PageInfo { page_name: if app.layout.worker.panic { tests::PANIC.into() } else { info.page_name.clone() }, ..info.clone() };
    let job = Job {
        layout: layout.clone(),
        copy,
        dpi,
        info: info.clone(),
        pictures,
        opened: app.session.opened,
        detail: rustgis_engine::render::rustgis_tiles::template::detail(ctx.pixels_per_point()),
        diagnostics: app.session.diagnostics.capture(),
        ctx: ctx.clone(),
        reply,
    };
    if jobs.send(job).is_err() {
        // The thread ended: another is started next time.
        app.layout.worker.jobs = None;
        return false;
    }
    app.layout.worker.flight = Some(Flight {
        key,
        pictured: layout.instance_id(),
        opened: app.session.opened,
        name: layout.name.clone(),
        landed: landings(),
        started: web_time::Instant::now(),
        again: false,
        done,
    });
    true
}

/// Takes the drawing that has finished, if one has: what it noted goes to the live layers, and
/// its page is shown when `shown` (the layout shown, [`Layout::instance_id`]) is still the one it
/// is of. One drawn before the project changed is shown as the picture before, saying nothing:
/// the next drawing says what holds. `shown` is none when no page is to be shown.
pub(super) fn land(app: &mut RustGisApp, ctx: &egui::Context, shown: Option<u64>) {
    let Some(flight) = &app.layout.worker.flight else { return };
    let done = match flight.done.try_recv() {
        Ok(done) => done,
        Err(mpsc::TryRecvError::Empty) => return,
        // The thread ended without an answer.
        Err(mpsc::TryRecvError::Disconnected) => {
            app.layout.worker.jobs = None;
            app.layout.worker.flight = None;
            return;
        }
    };
    let Some(flight) = app.layout.worker.flight.take() else { return };
    let mut copy = done.copy;
    if let Some(copy) = &mut copy {
        app.session.land_noted(copy);
    }
    let same = shown == Some(flight.pictured) && flight.opened == app.session.opened;
    if same {
        let (key, landed) = (flight.key, flight.landed);
        if key.0 == app.session.revision {
            match done.drawn {
                Ok(drawn) => show_page(app, ctx, key.1, key, landed, flight.started, drawn),
                Err(failed) => page_failed(app, ctx, &flight.name, key, landed, flight.started.elapsed(), failed),
            }
        } else if let Ok(drawn) = done.drawn {
            super::set_texture(app, ctx, &drawn.pixmap);
            app.layout.key = Some(key);
        }
        if flight.again {
            app.layout.key = None;
        }
    }
    app.layout.worker.copy = copy;
}

/// Once no layout is shown, lands what was being drawn and lets the copy of the maps go.
pub(crate) fn release(app: &mut RustGisApp, ctx: &egui::Context) {
    if app.session.active_layout.is_none() {
        land(app, ctx, None);
        app.layout.worker.copy = None;
    }
}

#[cfg(test)]
mod tests;
