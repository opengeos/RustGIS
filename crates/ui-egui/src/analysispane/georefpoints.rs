//! Load and save the Georeference control points (#5207): the section's table to and from a QGIS `.points`, an IIIF
//! Georeference Annotation or a CSV/TXT file. The engine reads and writes the text (`raster.gcpRead`,
//! `raster.gcpWrite`); this chooses the file and puts the points in the table, asking first when it holds typed ones.

use super::*;
use rustgis_engine::data::loss::{LossCode, Note};

/// What a file gave, while the user decides what to do with the points the table already holds.
pub(super) struct Loaded {
    file: String,
    rows: GeorefRows,
    /// The system the file's numbers are in: its own, else the table's.
    crs: Crs,
    /// The transformation the file names, as a label of [`GEOREF_CHOICES`].
    transform: Option<String>,
    /// The size in pixels of the image an IIIF annotation says it was made for.
    target_size: Option<(u64, u64)>,
    /// Whose table the question was asked of ([`Workflow::georef_owner`]): another table ends it.
    owner: Option<(u64, u64)>,
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
}

/// The file's text, as the browser's and the phone's picker give it: refused over the size the engine takes, or when
/// it isn't UTF-8.
fn text_of(name: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > rustgis_engine::data::gcp_file::MAX_BYTES {
        let mb = (crate::GCP_FILE_MAX_BYTES >> 20).to_string();
        return Err(crate::i18n::fmt("{file} is larger than {mb} MB", &[("file", name), ("mb", &mb)]));
    }
    std::str::from_utf8(bytes).map(str::to_owned).map_err(|_| crate::i18n::fmt("{file} isn't UTF-8 text", &[("file", name)]))
}

/// The text of the file at `path`, read up to one byte past the size the engine takes.
#[cfg(not(target_arch = "wasm32"))]
fn read_text(path: &str) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(rustgis_engine::data::gcp_file::MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| crate::i18n::fmt("{path}: {error}", &[("path", path), ("error", &e.to_string())]))?;
    text_of(&file_name(path), &bytes)
}

fn label_of(id: &str) -> Option<String> {
    GEOREF_CHOICES.iter().find(|(_, i)| *i == id).map(|(label, _)| (*label).to_string())
}

/// Load Points…: the picker of the shell (the desktop's answers a path, the browser's and the phone's the bytes),
/// else the system's dialog.
pub(super) fn load(app: &mut RustGisApp) {
    // The answer belongs to the table the picker was opened for, whatever happens while it is open.
    app.workflow.georef_load_for = Some(table_key(app));
    if let Some(open) = &app.services.open_async {
        open("georefPoints");
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = crate::dialogs::pick_open(crate::GCP_FILE_EXTENSIONS, tl!("Control points")) {
        open_path(app, &path);
    }
}

/// The table a load is for: whose points it holds and the raster the section works on, as instance ids, so another
/// layer, a project replaced or a raster removed is another table.
type TableKey = (Option<(u64, u64)>, Option<(u64, u64)>);

fn table_key(app: &RustGisApp) -> TableKey {
    let map = app.session.map();
    (app.workflow.georef_owner, georef_active_raster(app).map(|l| (map.instance_id(), l.instance_id())))
}

/// A file the desktop's picker chose.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_path(app: &mut RustGisApp, path: &str) {
    received(app, &file_name(path), read_text(path));
}

/// A file the browser's or the phone's picker read: the problems are said, as the engine's are.
pub(crate) fn picked(app: &mut RustGisApp, name: &str, bytes: &[u8]) -> Result<Value, String> {
    // An answer with no name is a cancelled picker: nothing waits for it any more.
    if name.is_empty() {
        app.workflow.georef_load_for = None;
        return Ok(Value::Null);
    }
    received(app, name, text_of(name, bytes));
    Ok(Value::Null)
}

/// The text of the file `name`, read in the table or offered first when the table holds typed points.
fn received(app: &mut RustGisApp, name: &str, text: Result<String, String>) {
    // The table the picker was opened for is gone or another one now: the file isn't put in this one.
    if app.workflow.georef_load_for.take().is_some_and(|key| key != table_key(app)) {
        app.session.say(Note::loss(
            LossCode::DroppedFeature,
            crate::i18n::fmt("{file} wasn't loaded: the points it was for changed", &[("file", name)]),
        ));
        return;
    }
    match text.and_then(|text| read_file(app, name, &text)) {
        Ok(loaded) if has_typed_points(&app.workflow) => {
            if let Some(waiting) = app.workflow.georef_loaded.replace(loaded) {
                app.session.say(Note::loss(
                    LossCode::DroppedFeature,
                    crate::i18n::fmt("{file} wasn't loaded: another file came while it waited for the answer", &[("file", &waiting.file)]),
                ));
            }
        }
        Ok(loaded) => {
            // A file that waited for its answer while the typed points went is older than this one.
            if let Some(waiting) = app.workflow.georef_loaded.take() {
                app.session.say(Note::loss(
                    LossCode::DroppedFeature,
                    crate::i18n::fmt("{file} wasn't loaded: a newer file came", &[("file", &waiting.file)]),
                ));
            }
            apply(app, loaded, false);
        }
        Err(e) => (app.workflow.result, app.workflow.error) = (None, Some(e)),
    }
}

fn read_file(app: &mut RustGisApp, name: &str, text: &str) -> Result<Loaded, String> {
    // A `.points` file is QGIS's, though its header may lack the column the sniffing looks for.
    let mut request = json!({"text": text});
    if name.to_ascii_lowercase().ends_with(".points") {
        request["format"] = json!("points");
    }
    let answer = app.session.run("raster.gcpRead", &request)?;
    let points = answer["points"].as_array().ok_or("the file gave no points")?;
    let rows = points
        .iter()
        .map(|p| {
            let at = |i: usize| p[i].as_f64().map(|v| v.to_string()).unwrap_or_default();
            (p[4].as_bool().unwrap_or(true), [at(0), at(1), at(2), at(3)])
        })
        .collect();
    let crs = match answer["crs"].as_str() {
        Some(code) => Crs::parse(code)?,
        None => georef_entry_crs(app),
    };
    // The points' systems are the Earth's: a local drawing's metres have no longitude and latitude to bring them to.
    if crs == Crs::Engineering {
        return Err(crate::i18n::fmt("{file} is in a local engineering system, which the points can't be given in", &[("file", name)]));
    }
    let transform = answer["transformation"].as_str().and_then(label_of);
    let target_size = answer["target"]["width"].as_u64().zip(answer["target"]["height"].as_u64());
    Ok(Loaded { file: name.to_string(), rows, crs, transform, target_size, owner: app.workflow.georef_owner })
}

/// Puts the file's points in the table: in place of the typed ones, or after them (`add`), in the table's system.
fn apply(app: &mut RustGisApp, loaded: Loaded, add: bool) {
    let Loaded { file, rows, crs, transform, target_size, .. } = loaded;
    // An annotation made for an image of another size: its pixels are read as they are, and that is said.
    if let (Some((w, h)), Some((_, (mw, mh)))) = (target_size, file_size(app))
        && (w, h) != (mw, mh)
    {
        let size = |w: u64, h: u64| format!("{w} × {h}");
        app.session.say(Note::loss(
            LossCode::AssumedImageSize,
            crate::i18n::fmt(
                "{file} was made for an image of {theirs} pixels and this layer's file is {mine}: its pixel positions are read as they are",
                &[("file", &file), ("theirs", &size(w, h)), ("mine", &size(mw, mh))],
            ),
        ));
    }
    if add {
        // The table keeps its own transformation: the file's isn't taken, and that is said.
        if let Some(t) = &transform {
            app.session.say(Note::loss(
                LossCode::DroppedValue,
                crate::i18n::fmt(
                    "The transformation {t} that {file} names isn't taken: the table keeps its own",
                    &[("t", &georef_label(t)), ("file", &file)],
                ),
            ));
        }
        let table = georef_entry_crs(app);
        let rows = if crs == table {
            rows
        } else {
            match crate::georefcrs::convert_rows(&rows, crs, table) {
                Ok(rows) => rows,
                Err((n, why)) => {
                    let (n, crs) = (n.to_string(), table.label());
                    app.workflow.error = Some(match why {
                        crate::georefcrs::Refused::System => {
                            crate::i18n::fmt("{crs} can't be used to convert the points, so nothing was added", &[("crs", &crs)])
                        }
                        _ => crate::i18n::fmt(
                            "Point {n} of the file has no place in {crs}, so nothing was added",
                            &[("n", &n), ("crs", &crs)],
                        ),
                    });
                    return;
                }
            }
        };
        let max = rustgis_engine::data::gcp_file::MAX_POINTS;
        if app.workflow.georef.len() + rows.len() > max {
            app.workflow.error =
                Some(crate::i18n::fmt("The table would hold more than {max} points, so nothing was added", &[("max", &max.to_string())]));
            return;
        }
        app.workflow.georef.extend(rows);
        forget_georef_answer(&mut app.workflow);
        return;
    }
    // Shift and scale only takes degrees: points in another system go with the transformation that takes them.
    let forced = transform.is_none() && georef_shift(&app.workflow) && !crate::georefcrs::is_degrees(crs);
    if forced {
        app.session.notify(
            crate::i18n::fmt(
                "Shift and scale only takes degrees: {file} is in {crs}, so the transformation is now Affine",
                &[("file", &file), ("crs", &crs.label())],
            ),
            false,
        );
    }
    let transform = transform.or_else(|| forced.then(|| label_of("affine")).flatten());
    georef_crs_apply(app, CrsChange { to: crs, follow: false, then_transform: transform }, Some(rows));
}

/// Puts `rows` of `file` to the question Load Points… asks when the table holds typed points: the layout test shows
/// the dialog with it.
#[cfg(test)]
pub(crate) fn ask_about(app: &mut RustGisApp, file: &str, rows: Vec<(bool, [String; 4])>) {
    let crs = georef_entry_crs(app);
    app.workflow.georef_loaded =
        Some(Loaded { file: file.to_string(), rows, crs, transform: None, target_size: None, owner: app.workflow.georef_owner });
}

/// Ends the question waiting when its table changed: the file isn't loaded, and that is said.
pub(super) fn drop_stale(app: &mut RustGisApp) {
    if stale(app)
        && let Some(loaded) = app.workflow.georef_loaded.take()
    {
        app.session.say(Note::loss(
            LossCode::DroppedFeature,
            crate::i18n::fmt("{file} wasn't loaded: the points it was for changed", &[("file", &loaded.file)]),
        ));
    }
}

/// Whether the question waiting belongs to a table that is no longer there: another layer's, or one whose raster was
/// removed or its project replaced while it waited.
fn stale(app: &RustGisApp) -> bool {
    let Some(loaded) = &app.workflow.georef_loaded else { return false };
    loaded.owner != app.workflow.georef_owner || loaded.owner.is_some_and(|key| raster_of(app.session.map(), key).is_none())
}

/// Asks what to do with the typed points when a file's arrive: Replace, Add or Cancel.
pub fn confirm_georef_load(app: &mut RustGisApp, ctx: &egui::Context) {
    drop_stale(app);
    let Some(loaded) = &app.workflow.georef_loaded else { return };
    // One question at a time: this one waits while another about the table is up.
    if app.workflow.georef_replace.is_some() || app.workflow.georef_crs_replace.is_some() {
        return;
    }
    // Nothing typed any more (a command, the assistant): nothing left to ask.
    if !has_typed_points(&app.workflow) {
        if let Some(loaded) = app.workflow.georef_loaded.take() {
            apply(app, loaded, false);
        }
        return;
    }
    let t = Tokens::get(ctx);
    let mut decision = None;
    let (n, file) = (loaded.rows.len().to_string(), loaded.file.clone());
    egui::Modal::new(egui::Id::unique("confirm_georef_load")).show(ctx, |ui| {
        ui.set_width(400.0);
        let title = crate::i18n::fmt("Load {n} points from {file}?", &[("n", &n), ("file", &file)]);
        ui.label(egui::RichText::new(title).font(semibold(15.0)));
        ui.add_space(4.0);
        let body = tl!("The table already holds points. Replace them with the file's, or add the file's after them.");
        ui.label(egui::RichText::new(body).color(t.text_dim));
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if crate::widgets::dialog_button(ui, tl!("Replace"), None, vec2(100.0, 28.0)).clicked() {
                decision = Some(Some(false));
            }
            if crate::widgets::dialog_button(ui, tl!("Add"), None, vec2(100.0, 28.0)).clicked() {
                decision = Some(Some(true));
            }
            if crate::widgets::dialog_button(ui, tl!("Cancel"), None, vec2(84.0, 28.0)).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                decision = Some(None);
            }
        });
    });
    let Some(decision) = decision else { return };
    if let Some(loaded) = app.workflow.georef_loaded.take()
        && let Some(add) = decision
    {
        apply(app, loaded, add);
    }
}

/// The file of the layer the section works on and its size in the file's own pixels ([`Raster::file_size`]).
fn file_size(app: &RustGisApp) -> Option<(String, (u64, u64))> {
    let raster = georef_active_raster(app)?.raster.as_ref()?;
    let name = file_name(raster.path.as_deref()?);
    let (w, h) = raster.data.as_ref()?.file_size();
    Some((name, (u64::from(w), u64::from(h))))
}

/// A file name as an IRI path: what isn't a letter, a digit or one of `-._~` as `%` and its byte.
fn iri_name(name: &str) -> String {
    name.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// What an IIIF annotation names: the layer's file and its size in the file's pixels.
fn target(app: &RustGisApp) -> Option<Value> {
    let (name, (width, height)) = file_size(app)?;
    Some(json!({"id": format!("file:{}", iri_name(&name)), "width": width, "height": height}))
}

/// Save Points…: the table written in `format` (`points`, `iiif` or `csv`): offered as a download where the shell has
/// one (the browser, the phone), else to the file the system's dialog picks.
pub(super) fn save(app: &mut RustGisApp, format: &'static str) {
    if let Some(why) = georef_entry_error(app) {
        (app.workflow.result, app.workflow.error) = (None, Some(why));
        return;
    }
    let pts = match georef_points(&app.workflow.georef) {
        Ok(pts) => pts,
        Err((point, field)) => {
            let field = georef_heads(georef_entry_crs(app)).get(field).cloned().unwrap_or_default();
            app.workflow.error =
                Some(crate::i18n::fmt("Point {n}: {field} isn't a number", &[("n", &point.to_string()), ("field", &field)]));
            return;
        }
    };
    let choice = GEOREF_CHOICES.iter().find(|(label, _)| *label == app.workflow.transform).map_or("", |(_, id)| *id);
    let transform = georef_transform(choice, app.workflow.georef.iter().filter(|r| r.0).count());
    // A system built from a definition goes as that definition: its code is a PROJ string without the units or axes.
    let crs = georef_entry_crs(app);
    let crs_text = if crs.epsg() == 0 {
        rustgis_engine::data::raster::wkt::to_wkt(crs).unwrap_or_else(|| crate::georefcrs::code(crs))
    } else {
        crate::georefcrs::code(crs)
    };
    let mut p = json!({"points": pts, "crs": crs_text, "format": format});
    if let Some(t) = transform {
        p["transform"] = json!(t);
    }
    if format == "iiif" {
        // What an annotation can't be made without is said before a file is asked for.
        if !app.workflow.georef.iter().any(|r| r.0) {
            app.workflow.error = Some(tl!("No point is switched on: an IIIF annotation can't hold the points that are off").to_string());
            return;
        }
        // A layer with a file whose pixels aren't read yet has a file to name: it is asked to wait, not told it has none.
        let unread = georef_active_raster(app).and_then(|l| l.raster.as_ref()).is_some_and(|r| r.path.is_some() && r.data.is_none());
        if unread && target(app).is_none() {
            app.workflow.error = Some(tl!("The layer's pixels aren't read yet").to_string());
            return;
        }
        match target(app) {
            Some(t) => p["target"] = t,
            None => {
                app.workflow.error = Some(tl!("An IIIF annotation names the layer's file: this layer has none").to_string());
                return;
            }
        }
    }
    let ext = match format {
        "iiif" => "json",
        other => other,
    };
    let layer = if app.workflow.layer.is_empty() { "control points" } else { app.workflow.layer.as_str() };
    let name = format!("{layer}.{ext}");
    // The browser and the phone download the file as it is made.
    if let Some(download) = &app.services.download {
        let Some((text, n)) = make(&mut app.session, &p, &mut app.workflow) else { return };
        let written = download(&name, std::sync::Arc::new(text.into_bytes())).map(|()| name);
        saved(app, written, n);
        return;
    }
    // On the desktop the file is chosen first, with the picker that doesn't hold the window: cancelling it says nothing of a
    // file that was never written. In a test the picker answers at once.
    let _ = app.ask_save(&name, &[ext], tl!("Control points"), move |app, path| {
        if let Some(path) = path {
            let named = std::path::Path::new(&path).extension().is_some_and(|e| e.eq_ignore_ascii_case(ext));
            let path = if named { path } else { format!("{path}.{ext}") };
            if let Some((text, n)) = make(&mut app.session, &p, &mut app.workflow) {
                let written = write_file(&path, &text).map(|()| path);
                saved(app, written, n);
            }
        }
        Ok(Value::Null)
    });
}

/// The file's text and how many points it holds, asked of the engine; its error is the pane's.
fn make(session: &mut rustgis_engine::Session, p: &Value, workflow: &mut Workflow) -> Option<(String, u64)> {
    match session.run("raster.gcpWrite", p) {
        Ok(answer) => match answer["text"].as_str() {
            // The points the file holds: an IIIF annotation leaves out those switched off.
            Some(text) => Some((text.to_string(), answer["count"].as_u64().unwrap_or(0))),
            None => {
                workflow.error = Some(tl!("The engine gave no text to save").to_string());
                None
            }
        },
        Err(e) => {
            (workflow.result, workflow.error) = (None, Some(e));
            None
        }
    }
}

/// What a save says once the file is written, or why it isn't.
fn saved(app: &mut RustGisApp, written: Result<String, String>, n: u64) {
    match written {
        Ok(name) => {
            app.workflow.error = None;
            app.session
                .notify(crate::i18n::fmt("Saved {n} points to {file}", &[("n", &n.to_string()), ("file", &file_name(&name))]), false);
        }
        Err(e) => (app.workflow.result, app.workflow.error) = (None, Some(e)),
    }
}

fn write_file(path: &str, text: &str) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::write(path, text).map_err(|e| crate::i18n::fmt("{path}: {error}", &[("path", path), ("error", &e.to_string())]))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, text);
        Err(tl!("This browser can't save the file").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QGIS: &str = include_str!("../../../data/tests/fixtures/gcp/qgis-degrees-one-off.points");

    fn file(name: &str, bytes: &[u8]) -> String {
        let dir = std::env::temp_dir().join(format!("rustgis-gcp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.display().to_string()
    }

    fn pick(path: &str) {
        crate::dialogs::PICKED.with(|c| *c.borrow_mut() = Some(path.to_string()));
    }

    fn typed() -> (bool, [String; 4]) {
        (true, ["1", "2", "-3.7038", "40.4168"].map(String::from))
    }

    /// #5207: Load Points… puts a QGIS file in an empty table as it is (the switched-off point stays off, the row is
    /// positive), in the file's system, with no question.
    #[test]
    fn load_fills_an_empty_table_from_a_qgis_file() {
        let mut app = RustGisApp::with_sample();
        pick(&file("one-off.points", QGIS.as_bytes()));
        load(&mut app);
        assert!(app.workflow.error.is_none(), "{:?}", app.workflow.error);
        assert!(app.workflow.georef_loaded.is_none() && !app.workflow.georef_asking());
        assert_eq!(app.workflow.georef.len(), 5);
        assert_eq!(app.workflow.georef.iter().filter(|r| !r.0).count(), 1);
        assert_eq!(app.workflow.georef[0].1[1], "78.94736842105263");
        assert_eq!(georef_entry_crs(&app), Crs::LonLat);
    }

    /// With typed points the file waits for Replace, Add or Cancel and the table is as it was until then.
    #[test]
    fn load_asks_before_it_touches_typed_points() {
        let mut app = RustGisApp::with_sample();
        app.workflow.georef.push(typed());
        pick(&file("ask.points", QGIS.as_bytes()));
        load(&mut app);
        assert!(app.workflow.georef_asking());
        assert_eq!(app.workflow.georef, vec![typed()]);

        let loaded = app.workflow.georef_loaded.take().unwrap();
        apply(&mut app, loaded, true);
        assert_eq!(app.workflow.georef.len(), 6, "Add keeps the typed point and brings the file's");
        assert_eq!(app.workflow.georef[0], typed());

        app.workflow.georef = vec![typed()];
        pick(&file("replace.points", QGIS.as_bytes()));
        load(&mut app);
        let loaded = app.workflow.georef_loaded.take().unwrap();
        apply(&mut app, loaded, false);
        assert_eq!(app.workflow.georef.len(), 5, "Replace drops the typed point");
    }

    /// A file that can't be used is said and leaves the table alone.
    #[test]
    fn load_says_what_it_cannot_read() {
        let mut app = RustGisApp::with_sample();
        app.workflow.georef.push(typed());
        for (name, bytes) in [("empty.csv", &b""[..]), ("binary.csv", &[0xff, 0xfe, 0x00][..]), ("words.txt", &b"not points\n"[..])] {
            app.workflow.error = None;
            pick(&file(name, bytes));
            load(&mut app);
            assert!(app.workflow.error.is_some(), "{name}");
            assert_eq!(app.workflow.georef, vec![typed()], "{name}");
            assert!(app.workflow.georef_loaded.is_none(), "{name}");
        }
        app.workflow.error = None;
        pick("/nonexistent/points.csv");
        load(&mut app);
        assert!(app.workflow.error.is_some());
    }

    /// Save Points… writes what Load Points… reads, in each format, and says what it can't write.
    #[test]
    fn save_writes_the_table_and_load_reads_it_back() {
        let mut app = RustGisApp::with_sample();
        pick(&file("seed.points", QGIS.as_bytes()));
        load(&mut app);
        let table = app.workflow.georef.clone();
        for (format, name) in [("points", "out.points"), ("csv", "out.csv"), ("points", "bare")] {
            let path = file(name, b"");
            std::fs::remove_file(&path).unwrap();
            pick(&path);
            save(&mut app, format);
            assert!(app.workflow.error.is_none(), "{name}: {:?}", app.workflow.error);
            let written = if name == "bare" { format!("{path}.points") } else { path };
            let mut other = RustGisApp::with_sample();
            pick(&written);
            load(&mut other);
            assert_eq!(other.workflow.georef, table, "{format} {name}");
        }
        // Cancelling the dialog says nothing of a file that was never written.
        let mark = app.session.notice_mark();
        crate::dialogs::PICKED.with(|c| *c.borrow_mut() = None);
        save(&mut app, "points");
        assert!(app.session.notices_since(mark).is_empty() && app.workflow.error.is_none(), "{:?}", app.session.notices_since(mark));
        // A name with another extension still gets the format's.
        let dotted = file("scan.v2", b"");
        std::fs::remove_file(&dotted).unwrap();
        pick(&dotted);
        save(&mut app, "points");
        assert!(std::path::Path::new(&format!("{dotted}.points")).exists() && !std::path::Path::new(&dotted).exists());
        // IIIF names the layer's file: with none, it is refused and no file is written.
        let iiif = file("out.json", b"");
        std::fs::remove_file(&iiif).unwrap();
        pick(&iiif);
        save(&mut app, "iiif");
        crate::dialogs::PICKED.with(|c| *c.borrow_mut() = None);
        assert!(app.workflow.error.is_some() && !std::path::Path::new(&iiif).exists());
        // A cell that isn't a number is named and nothing is asked of the user.
        app.workflow.georef[0].1[2] = "x".into();
        save(&mut app, "csv");
        assert!(app.workflow.error.as_deref().is_some_and(|e| e.contains("Point 1")));
    }

    /// In the browser and on a phone the file arrives as bytes and Save offers a download.
    #[test]
    fn the_browser_and_the_phone_hand_over_bytes_and_take_a_download() {
        let mut app = RustGisApp::with_sample();
        assert!(app.open_picked(&format!("{}one-off.points", crate::GCP_PICK), QGIS.as_bytes()).is_ok());
        assert_eq!(app.workflow.georef.len(), 5);
        // A cancelled picker answers with no name; a file that isn't text is said and changes nothing.
        assert!(app.open_picked(crate::GCP_PICK, &[]).is_ok());
        assert!(app.open_picked(&format!("{}bad.csv", crate::GCP_PICK), &[0xff, 0xfe]).is_ok());
        assert!(app.workflow.error.is_some() && app.workflow.georef.len() == 5);

        let got = std::rc::Rc::new(std::cell::RefCell::new(None));
        let seen = got.clone();
        app.services.download = Some(Box::new(move |name, bytes| {
            *seen.borrow_mut() = Some((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
        app.workflow.layer = "scan".into();
        save(&mut app, "csv");
        let (name, bytes) = got.borrow_mut().take().expect("a download");
        assert_eq!(name, "scan.csv");
        let mut other = RustGisApp::with_sample();
        other.open_picked(&format!("{}{name}", crate::GCP_PICK), &bytes).unwrap();
        assert_eq!(other.workflow.georef, app.workflow.georef);
    }

    /// A file with no system is read in the table's, and said.
    #[test]
    fn a_file_without_a_system_says_which_it_was_read_in() {
        let mut app = RustGisApp::with_sample();
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}p.csv", crate::GCP_PICK), b"1,2,3,4\n5,6,7,8\n").unwrap();
        assert_eq!(app.workflow.georef.len(), 2);
        assert!(app.session.notices_since(mark).iter().any(|n| n.text.contains("gives no coordinate system")));
    }

    fn layer_with_file(app: &mut RustGisApp, path: &str, size: (u32, u32), overview: Option<(u32, u32)>) {
        use rustgis_engine::data::raster::{ColorHint, GeoTransform, Raster};
        let gt = GeoTransform { origin_x: 0.0, origin_y: 1.0, pixel_width: 0.5, pixel_height: -0.5 };
        let name = std::path::Path::new(path).file_stem().and_then(|n| n.to_str()).unwrap_or("scan");
        let mut r = Raster::new(
            name,
            size.0,
            size.1,
            vec![vec![0.0; (size.0 * size.1) as usize]],
            gt,
            Crs::LonLat,
            None,
            ColorHint::Gray,
            "Float32",
        )
        .unwrap();
        r.overview = overview;
        let id = app.session.map_mut().add_raster(name, rustgis_engine::map::RasterLayer::from_path(r, path));
        app.run_ui("ui.georeference", &json!({"layer": id})).unwrap();
    }

    /// An IIIF annotation names the file and its size in the file's own pixels, also for a scan read reduced, and
    /// the name is an IRI.
    #[test]
    fn the_annotation_names_the_files_own_size() {
        let mut app = RustGisApp::with_sample();
        layer_with_file(&mut app, "/maps/my scan.tif", (501, 401), Some((1001, 801)));
        let t = target(&app).unwrap();
        assert_eq!((t["id"].as_str(), t["width"].as_u64(), t["height"].as_u64()), (Some("file:my%20scan.tif"), Some(1001), Some(801)));
        let mut whole = RustGisApp::with_sample();
        layer_with_file(&mut whole, "/maps/b.tif", (30, 20), None);
        let t = target(&whole).unwrap();
        assert_eq!((t["width"].as_u64(), t["height"].as_u64()), (Some(30), Some(20)));
    }

    /// An annotation made for an image of another size is read as it is, and said.
    #[test]
    fn an_annotation_for_another_size_says_so() {
        let mut app = RustGisApp::with_sample();
        layer_with_file(&mut app, "/maps/a.tif", (30, 20), None);
        let feature = r#"{"type":"Feature","properties":{"resourceCoords":[1,2]},"geometry":{"type":"Point","coordinates":[10,20]}}"#;
        let text = |w: u32| {
            format!(
                r#"{{"@context":["http://iiif.io/api/extension/georef/1/context.json"],"motivation":"georeferencing","target":{{"type":"Canvas","id":"x","width":{w},"height":20}},"body":{{"type":"FeatureCollection","features":[{feature},{feature},{feature}]}}}}"#
            )
        };
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}same.json", crate::GCP_PICK), text(30).as_bytes()).unwrap();
        assert!(app.session.notices_since(mark).iter().all(|n| !n.text.contains("was made for an image")));
        app.workflow.georef.clear();
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}other.json", crate::GCP_PICK), text(600).as_bytes()).unwrap();
        assert!(
            app.session
                .notices_since(mark)
                .iter()
                .any(|n| n.text.contains("600 × 20") && n.text.contains("30 × 20") && n.loss() == Some(LossCode::AssumedImageSize))
        );
    }

    /// A local engineering system can't be the table's: the file is refused and the table is as it was.
    #[test]
    fn a_file_in_an_engineering_system_is_refused() {
        let mut app = RustGisApp::with_sample();
        app.workflow.georef.push(typed());
        app.open_picked(&format!("{}e.csv", crate::GCP_PICK), b"#CRS: ENGINEERING\n1,2,3,4\n").unwrap();
        assert!(app.workflow.error.as_deref().is_some_and(|e| e.contains("engineering")));
        assert_eq!(app.workflow.georef, vec![typed()]);
        assert!(app.workflow.georef_loaded.is_none());
    }

    /// The question belongs to the table it was asked of: another layer's table, or one whose raster is gone, ends it.
    #[test]
    fn the_question_ends_with_its_table() {
        let mut app = RustGisApp::with_sample();
        layer_with_file(&mut app, "/maps/a.tif", (30, 20), None);
        georef_claim(&mut app);
        app.workflow.georef.push(typed());
        georef_claim(&mut app);
        assert!(app.workflow.georef_owner.is_some());
        ask_about(&mut app, "p.points", vec![typed()]);
        assert!(!stale(&app));
        // Another table: the owner is another layer's.
        let owner = app.workflow.georef_owner;
        app.workflow.georef_owner = Some((9, 9));
        assert!(stale(&app));
        // The raster removed from the project.
        app.workflow.georef_owner = owner;
        assert!(!stale(&app));
        let name = app.workflow.layer.clone();
        let id = app.session.map().layers.iter().find(|l| l.name == name).map(|l| l.id).unwrap();
        app.session.map_mut().remove_layers(&[id]);
        assert!(stale(&app));
    }

    /// Add keeps the table's transformation and says the file's wasn't taken; Replace takes it.
    #[test]
    fn add_says_the_files_transformation_isnt_taken() {
        let feature = r#"{"type":"Feature","properties":{"resourceCoords":[1,2]},"geometry":{"type":"Point","coordinates":[10,20]}}"#;
        let text = format!(
            r#"{{"@context":["http://iiif.io/api/extension/georef/1/context.json"],"motivation":"georeferencing","body":{{"type":"FeatureCollection","transformation":{{"type":"polynomial","options":{{"order":2}}}},"features":[{feature},{feature},{feature}]}}}}"#
        );
        let mut app = RustGisApp::with_sample();
        app.workflow.georef.push(typed());
        app.workflow.transform = "Affine".into();
        app.open_picked(&format!("{}t.json", crate::GCP_PICK), text.as_bytes()).unwrap();
        let loaded = app.workflow.georef_loaded.take().unwrap();
        let mark = app.session.notice_mark();
        apply(&mut app, loaded, true);
        assert_eq!((app.workflow.georef.len(), app.workflow.transform.as_str()), (4, "Affine"));
        assert!(app.session.notices_since(mark).iter().any(|n| n.text.contains("Polynomial 2") && n.text.contains("isn't taken")));
        app.workflow.georef = vec![typed()];
        app.open_picked(&format!("{}t.json", crate::GCP_PICK), text.as_bytes()).unwrap();
        let loaded = app.workflow.georef_loaded.take().unwrap();
        apply(&mut app, loaded, false);
        assert_eq!(app.workflow.transform, "Polynomial 2");
    }

    /// A file in a projected system turns Shift and scale only into Affine, and says so; another file arriving while one
    /// waits says the first wasn't loaded.
    #[test]
    fn the_changes_a_load_makes_are_said() {
        let mut app = RustGisApp::with_sample();
        assert_eq!(app.workflow.transform, "");
        app.workflow.transform = "Shift and scale only".into();
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}p.csv", crate::GCP_PICK), b"#CRS: EPSG:3857\n1,2,3,4\n5,6,7,8\n").unwrap();
        assert_eq!(app.workflow.transform, "Affine");
        assert!(app.session.notices_since(mark).iter().any(|n| n.text.contains("Shift and scale only takes degrees")));
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}one.csv", crate::GCP_PICK), b"#CRS: EPSG:3857\n1,2,3,4\n").unwrap();
        app.open_picked(&format!("{}two.csv", crate::GCP_PICK), b"#CRS: EPSG:3857\n1,2,3,4\n").unwrap();
        assert!(
            app.session
                .notices_since(mark)
                .iter()
                .any(|n| n.text.contains("one.csv wasn't loaded") && n.loss() == Some(LossCode::DroppedFeature))
        );
    }

    /// Save to IIIF says the points the file holds (those switched off are left out), and is refused before a file is
    /// asked for when it can't be made.
    #[test]
    fn saving_iiif_says_the_points_the_file_holds() {
        let mut app = RustGisApp::with_sample();
        layer_with_file(&mut app, "/maps/a.tif", (30, 20), None);
        app.workflow.georef =
            vec![typed(), (false, ["3", "4", "-3.5", "40.5"].map(String::from)), (true, ["5", "6", "-3.4", "40.6"].map(String::from))];
        let got = std::rc::Rc::new(std::cell::RefCell::new(None));
        let seen = got.clone();
        app.services.download = Some(Box::new(move |name, bytes| {
            *seen.borrow_mut() = Some((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
        let mark = app.session.notice_mark();
        save(&mut app, "iiif");
        assert!(
            app.session.notices_since(mark).iter().any(|n| n.text == "Saved 2 points to a.json"),
            "{:?}",
            app.session.notices_since(mark)
        );
        let (_, bytes) = got.borrow_mut().take().expect("a download");
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["body"]["features"].as_array().map(Vec::len), Some(2));
        // With none switched on there is nothing to write: said, and no file asked for or offered.
        app.workflow.georef.iter_mut().for_each(|r| r.0 = false);
        save(&mut app, "iiif");
        assert!(app.workflow.error.as_deref().is_some_and(|e| e.contains("No point is switched on")) && got.borrow().is_none());
    }

    /// An answer belongs to the table the picker was opened for: another layer, by the time it comes, is another table and
    /// the file isn't put in it; and a question waiting for a table that changed doesn't linger to block another answer.
    #[test]
    fn an_answer_goes_to_the_table_its_picker_was_opened_for() {
        let mut app = RustGisApp::with_sample();
        layer_with_file(&mut app, "/maps/a.tif", (30, 20), None);
        app.workflow.georef_load_for = Some(table_key(&app));
        layer_with_file(&mut app, "/maps/b.tif", (30, 20), None);
        let mark = app.session.notice_mark();
        app.open_picked(&format!("{}p.csv", crate::GCP_PICK), b"#CRS: EPSG:4326\n1,2,3,4\n").unwrap();
        assert!(app.workflow.georef.is_empty() && app.workflow.georef_load_for.is_none());
        assert!(
            app.session
                .notices_since(mark)
                .iter()
                .any(|n| n.text.contains("p.csv wasn't loaded") && n.loss() == Some(LossCode::DroppedFeature))
        );
        // The same table: it is put in. A cancelled picker clears what waited for it.
        app.workflow.georef_load_for = Some(table_key(&app));
        app.open_picked(&format!("{}p.csv", crate::GCP_PICK), b"#CRS: EPSG:4326\n1,2,3,4\n").unwrap();
        assert_eq!(app.workflow.georef.len(), 1);
        app.workflow.georef_load_for = Some(table_key(&app));
        app.open_picked(crate::GCP_PICK, &[]).unwrap();
        assert!(app.workflow.georef_load_for.is_none());
        // A waiting question whose table changed is dropped by the same call that drops the other questions.
        ask_about(&mut app, "q.points", vec![typed()]);
        app.workflow.georef_owner = Some((9, 9));
        crate::analysispane::forget_gone_georef_question(&mut app);
        assert!(app.workflow.georef_loaded.is_none() && !app.workflow.georef_asking());
    }
}
