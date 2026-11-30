//! The wizard's review step.
use super::elements::elements_value;
use super::map::{area_label, name_label};
use super::*;
use rustgis_engine::cmd::layout::publication_preview;
use rustgis_engine::map::Camera;

/// The review step: the sheet once asked for, then what was picked.
pub(super) fn review_step(ui: &mut egui::Ui, s: &Session, d: &mut Draft) {
    preview_part(ui, s, d);
    picked_rows(ui, s, d);
}

/// What was picked, step by step.
fn picked_rows(ui: &mut egui::Ui, s: &Session, d: &Draft) {
    let none = tl!("(none)");
    let or_none = |t: &str| if t.trim().is_empty() { none.to_string() } else { t.trim().to_string() };
    egui::Grid::new("publication_wizard_review").num_columns(2).spacing(egui::vec2(12.0, 6.0)).show(ui, |ui| {
        let mut row = |key: &str, value: String| {
            ui.label(egui::RichText::new(key).weak());
            // A long value wraps in what the keys leave rather than widening the window.
            ui.add(egui::Label::new(value).wrap());
            ui.end_row();
        };
        row(tl!("Size"), size_label(&d.size));
        row(tl!("Map extent"), area_label(s, &d.area, d.coords.as_ref()));
        row(tl!("Name"), name_label(s, &d.name));
        if d.figure() {
            row(tl!("Elements"), elements_value(s, d));
            placement_rows(&mut row, s, d);
            row(tl!("Reference"), reference_value(d));
            return;
        }
        let turned = match d.orientation {
            Orientation::Auto => tl!("Auto: the way the map comes out larger"),
            Orientation::Portrait => tl!("Portrait"),
            Orientation::Landscape => tl!("Landscape"),
        };
        row(tl!("Orientation"), turned.to_string());
        let style = crate::ribbon::publication_style(&d.style).map(|s| s.0.to_string()).unwrap_or_else(|| d.style.clone());
        row(tl!("Style"), style);
        row(tl!("Elements"), elements_value(s, d));
        placement_rows(&mut row, s, d);
        kicker_row(&mut row, d);
        row(tl!("Title"), or_none(&d.title));
        row(tl!("Subtitle"), or_none(&d.subtitle));
        row(tl!("Note"), or_none(&d.note));
        figures_row(&mut row, d);
        let sources = lines(&d.sources).collect::<Vec<_>>().join("\n");
        row(tl!("Sources"), or_none(&sources));
        heading_row(&mut row, d, 0, tl!("Sources heading"), PUBLICATION_HEADINGS[0]);
        row(tl!("Reference"), reference_value(d));
        heading_row(&mut row, d, 1, tl!("Reference heading"), PUBLICATION_HEADINGS[1]);
        heading_row(&mut row, d, 2, tl!("Column heading"), none);
        row(tl!("Credit line"), credit_value(d));
        let accent = d.accent.map(hex).unwrap_or_else(|| tl!("The style's own").to_string());
        row(tl!("Accent"), accent);
        paper_review_row(&mut row, d);
    });
    if d.figure() {
        figure_note(ui);
    }
}

/// What a preview was drawn from, compared each frame it is shown: the area as picked, not
/// resolved ([`create_params`] may walk a whole layer), and what of the session the sheet reads
/// (`revision` moves with every command).
#[derive(PartialEq)]
struct Key {
    sent: Value,
    area: Area,
    coords: Option<Coords>,
    revision: u64,
    opened: u64,
    camera: Camera,
    view: (f64, f64),
}

impl Key {
    fn now(s: &Session, d: &Draft) -> Self {
        Self {
            sent: d.sent(s),
            area: d.area.clone(),
            coords: d.coords.clone(),
            revision: s.revision,
            opened: s.opened,
            camera: s.map().camera,
            view: s.view_size,
        }
    }
}

/// The sheet last drawn, or why there is none.
pub(super) struct Preview {
    key: Key,
    shown: Result<Shown, String>,
}

struct Shown {
    texture: egui::TextureHandle,
    warnings: Vec<String>,
    /// Something was still on its way when it was drawn.
    pending: bool,
}

/// Draws the sheet Create would make, on the UI thread, as Create runs `layout.publication`
/// there: only on request, not waiting for tiles. A thread of its own would not serve the browser,
/// and `layout.publication` has no progress or Cancel to give.
fn draw(ctx: &egui::Context, s: &Session, d: &Draft) -> Result<Shown, String> {
    let made = publication_preview(s, &create_params(s, d)?)?;
    let size = [made.pixmap.width() as usize, made.pixmap.height() as usize];
    let pixels = egui::ColorImage::from_rgba_premultiplied(size, made.pixmap.data());
    Ok(Shown {
        texture: ctx.load_texture("publication_preview", pixels, egui::TextureOptions::LINEAR),
        warnings: made.warnings,
        pending: made.pending.frames || made.pending.legends,
    })
}

/// The Preview button, and under it the sheet it last drew, as wide as the step, with what Create
/// would warn of; a refusal in its place.
fn preview_part(ui: &mut egui::Ui, s: &Session, d: &mut Draft) {
    if d.preview.as_ref().is_some_and(|p| p.key != Key::now(s, d)) {
        d.preview = None;
    }
    if ui.button(tl!("Preview")).clicked() {
        d.preview = Some(Preview { key: Key::now(s, d), shown: draw(ui.ctx(), s, d) });
    }
    let Some(preview) = &d.preview else { return };
    match &preview.shown {
        Err(e) => {
            ui.add(egui::Label::new(egui::RichText::new(e).color(ui.visuals().error_fg_color)).wrap());
        }
        Ok(shown) => {
            let size = shown.texture.size_vec2();
            let size = size * (ui.available_width() / size.x);
            let picture = egui::Image::new((shown.texture.id(), size)).alt_text(tl!("Preview of the sheet"));
            ui.add(picture);
            if shown.pending {
                ui.add(egui::Label::new(tl!("Some content was still loading: press Preview to draw it again.")).wrap());
            }
            for warning in &shown.warnings {
                ui.add(egui::Label::new(warning).wrap());
            }
        }
    }
    ui.separator();
}

/// The placement's row, and one more when Create also makes it the favourite.
fn placement_rows(row: &mut impl FnMut(&str, String), s: &Session, d: &Draft) {
    row(tl!("Placement"), d.arrangement.label(s));
    if d.favourite_to_set(s).is_some() {
        row(tl!("Favourite"), tl!("Create makes this arrangement the favourite").to_string());
    }
}

/// The reference as it will be drawn: the lines typed, or the command's default; left out, none,
/// but lines typed then are said not to be used.
fn reference_value(d: &Draft) -> String {
    let typed = lines(&d.reference).collect::<Vec<_>>().join("\n");
    match d.left_out(Field::Reference) {
        Some(_) if typed.is_empty() => tl!("(none)").to_string(),
        Some(_) => tl!("(none; the lines typed aren't used)").to_string(),
        None if typed.is_empty() && d.elements.frame_grid => {
            tl!("The default: projection, datum and graticule, filled in on the sheet").to_string()
        }
        None if typed.is_empty() => tl!("The default: projection and datum, filled in on the sheet").to_string(),
        None => typed,
    }
}

/// The credit line as it will be drawn: the one typed, or the command's default; switched off,
/// none, but one typed then is said not to be used.
fn credit_value(d: &Draft) -> String {
    let typed = d.author.trim();
    match d.off(Field::Author) {
        true if typed.is_empty() => tl!("(none)").to_string(),
        true => tl!("(none; the line typed isn't used)").to_string(),
        false if typed.is_empty() => default_credit(),
        false => typed.to_string(),
    }
}

/// A heading's row: the one typed, or `or` for the command's; for a section left out, none, but
/// one typed there is said not to be used rather than dropped unseen.
fn heading_row(row: &mut impl FnMut(&str, String), d: &Draft, at: usize, label: &str, or: &str) {
    let typed = d.headings[at].trim();
    let value = match d.left_out(Field::Heading(at)) {
        None if typed.is_empty() => or.to_string(),
        None => typed.to_string(),
        Some(_) if typed.is_empty() => return,
        Some(why) => not_used(why, typed),
    };
    row(label, value);
}

/// `typed`, said not to be used and why, rather than dropped unseen.
fn not_used(why: LeftOut, typed: &str) -> String {
    let text = [("text", typed)];
    // Each template at its own call, where catalog extraction sees it.
    match why {
        LeftOut::NoSources => i18n::fmt("{text} (not used: no sources)", &text),
        LeftOut::NoReference => i18n::fmt("{text} (not used: no reference)", &text),
        LeftOut::NotEditorial => i18n::fmt("{text} (not used: not an editorial sheet)", &text),
        LeftOut::NotEdge => i18n::fmt("{text} (not used: not an edge sheet)", &text),
        LeftOut::NoFigures => i18n::fmt("{text} (not used: not an edge or panel sheet)", &text),
    }
}

/// The kicker: its text on an edge sheet; on another, said not to be used, and no row with nothing
/// typed.
fn kicker_row(row: &mut impl FnMut(&str, String), d: &Draft) {
    let typed = d.kicker.trim();
    let value = match d.left_out(Field::Kicker) {
        None if typed.is_empty() => tl!("(none)").to_string(),
        None => typed.to_string(),
        Some(_) if typed.is_empty() => return,
        Some(why) => not_used(why, typed),
    };
    row(tl!("Kicker"), value);
}

/// The headline figures, one per line, as `kicker_row` says the kicker; a label typed with no value
/// is said not to be used.
fn figures_row(row: &mut impl FnMut(&str, String), d: &Draft) {
    let left_out = d.left_out(Field::FigureValue(0));
    let typed: Vec<String> = d
        .figures
        .iter()
        .map(|(value, label)| (value.trim(), label.trim()))
        .filter_map(|(value, label)| match (value.is_empty(), label.is_empty()) {
            (true, true) => None,
            (false, true) => Some(value.to_string()),
            (false, false) => Some(format!("{value} · {label}")),
            (true, false) if left_out.is_some() => Some(label.to_string()),
            (true, false) => Some(i18n::fmt("{label} (label without a value isn't used)", &[("label", label)])),
        })
        .collect();
    let typed = typed.join("\n");
    let value = match left_out {
        None if typed.is_empty() => tl!("(none)").to_string(),
        None => typed,
        Some(_) if typed.is_empty() => return,
        // Each line says it: said once, it would read as the last figure's alone.
        Some(why) => typed.lines().map(|line| not_used(why, line)).collect::<Vec<_>>().join("\n"),
    };
    row(tl!("Figures"), value);
}

/// An edge sheet's paper; one picked for another style is said not to be used.
fn paper_review_row(row: &mut impl FnMut(&str, String), d: &Draft) {
    let value = match (d.paper_sent(), d.paper.filter(|&c| c != egui::Color32::WHITE)) {
        (Some(c), _) => hex(c),
        _ if d.edge() => tl!("White").to_string(),
        (None, Some(c)) => not_used(LeftOut::NotEdge, &hex(c)),
        (None, None) => return,
    };
    row(tl!("Paper"), value);
}

#[cfg(test)]
mod tests {
    use super::harness::*;
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::kittest::Queryable;

    /// The review says what will be drawn: the default credit line, dated when the layout is made, and for
    /// a figure, that its texts and accent are left to the caption.
    #[test]
    fn the_review_says_what_will_be_drawn() {
        let mut app = app();
        open(&mut app);
        app.dialogs.publication.as_mut().unwrap().step = Step::Review;
        let mut h = harness(app);
        assert!(h.query_by_label("Made with RustGIS · today's date").is_some());
        assert!(h.query_by_label("Auto: the way the map comes out larger").is_some(), "the turn, decided at Create");
        h.state_mut().dialogs.publication.as_mut().unwrap().size = "figure-1col".into();
        h.run_steps(2);
        assert!(h.query_by_label_contains("its caption").is_some(), "a figure's texts aren't drawn");
    }

    /// A credit line typed and then switched off is said not to be used, as reference lines are;
    /// with none typed, the row says "(none)" and nothing more.
    #[test]
    fn the_review_says_a_credit_line_switched_off_isnt_used() {
        let default = "Made with RustGIS · today's date";
        let unused = "(none; the line typed isn't used)";
        let mut app = app();
        open(&mut app);
        app.dialogs.publication.as_mut().unwrap().step = Step::Review;
        let mut h = harness(app);
        // Other empty rows say "(none)" too: the credit row's is the one more.
        let others = h.query_all_by_label("(none)").count();
        for (author, no_author, listed) in [
            ("", false, default),
            ("J. G.", false, "J. G."),
            ("   ", false, default),
            ("J. G.", true, unused),
            ("", true, "(none)"),
            ("   ", true, "(none)"),
        ] {
            let d = h.state_mut().dialogs.publication.as_mut().unwrap();
            (d.author, d.no_author) = (author.into(), no_author);
            h.run_steps(4);
            for text in [default, "J. G.", unused] {
                assert_eq!(h.query_by_label(text).is_some(), text == listed, "{text}: {author:?}, off {no_author}");
            }
            let none = h.query_all_by_label("(none)").count();
            assert_eq!(none, others + usize::from(listed == "(none)"), "(none): {author:?}, off {no_author}");
        }
    }

    /// The review lists the kicker, figures and paper a sheet draws, says those typed that its
    /// style doesn't, and lists none of them where there is nothing to say.
    #[test]
    fn the_review_lists_the_kicker_figures_and_paper() {
        let mut app = app();
        open(&mut app);
        app.dialogs.publication.as_mut().unwrap().step = Step::Review;
        let mut h = harness(app);
        for key in ["Kicker", "Figures", "Paper"] {
            assert!(h.query_by_label(key).is_none(), "{key} on an empty classic sheet");
        }
        {
            let d = h.state_mut().dialogs.publication.as_mut().unwrap();
            d.style = "edge".into();
        }
        h.run_steps(4);
        for key in ["Kicker", "Figures", "Paper", "White"] {
            assert!(h.query_by_label(key).is_some(), "{key} on an empty edge sheet");
        }
        {
            let d = h.state_mut().dialogs.publication.as_mut().unwrap();
            d.kicker = " Census ".into();
            d.figures = [(" 12 ".into(), "towns".into()), (String::new(), "lost".into()), ("40".into(), String::new())];
            d.paper = Some(egui::Color32::from_rgb(0x1B, 0x24, 0x30));
        }
        h.run_steps(4);
        for text in ["Census", "12 · towns\nlost (label without a value isn't used)\n40", "#1B2430"] {
            assert!(h.query_by_label(text).is_some(), "{text}");
        }
        h.state_mut().dialogs.publication.as_mut().unwrap().style = "classic".into();
        h.run_steps(4);
        for text in [
            "Census (not used: not an edge sheet)",
            "12 · towns (not used: not an edge or panel sheet)\nlost (not used: not an edge or panel sheet)\n40 (not used: not an edge or panel sheet)",
            "#1B2430 (not used: not an edge sheet)",
        ] {
            assert!(h.query_by_label(text).is_some(), "{text}");
        }
    }

    type Wizard = egui_kittest::Harness<'static, RustGisApp>;

    const PICTURE: &str = "Preview of the sheet";

    /// The wizard on its review, `set` applied to the app first.
    fn reviewing(set: impl FnOnce(&mut RustGisApp)) -> Wizard {
        let mut app = app();
        open(&mut app);
        app.dialogs.publication.as_mut().unwrap().step = Step::Review;
        set(&mut app);
        harness(app)
    }

    fn preview(h: &mut Wizard) {
        h.get_by_role_and_label(Role::Button, "Preview").click();
        h.run_steps(4);
    }

    fn pictured(h: &Wizard) -> bool {
        h.query_by_role_and_label(Role::Image, PICTURE).is_some()
    }

    /// The layouts there are and the step Undo would take.
    fn made(h: &Wizard) -> (usize, Option<&'static str>) {
        let s = &h.state().session;
        (s.project.layouts.len(), s.undo_label())
    }

    #[test]
    fn a_preview_shows_the_sheet_and_makes_nothing() {
        let mut h = reviewing(|_| {});
        assert!(!pictured(&h), "drawn only on request");
        let before = made(&h);
        preview(&mut h);
        h.run_steps(20);
        assert!(pictured(&h), "it stays while nothing changes");
        assert_eq!(made(&h), before);
        assert!(h.query_by_role_and_label(Role::Button, "Preview").is_some(), "pressed again, it draws again");
    }

    /// The button and its picture come before the rows, which a sheet has more of than the step
    /// shows at once.
    #[test]
    fn preview_and_its_picture_come_before_the_rows() {
        let mut h = reviewing(|_| {});
        let top = |h: &Wizard, label: &str| h.get_by_label(label).rect().top();
        let button = h.get_by_role_and_label(Role::Button, "Preview").rect();
        assert!(button.bottom() <= top(&h, "Map extent"), "{button:?}");
        preview(&mut h);
        let picture = h.get_by_role_and_label(Role::Image, PICTURE).rect();
        assert!(button.bottom() <= picture.top() && picture.bottom() <= top(&h, "Map extent"), "{picture:?}");
    }

    #[test]
    fn a_choice_changed_removes_the_preview_and_going_back_and_forth_keeps_it() {
        let mut h = reviewing(|_| {});
        preview(&mut h);
        click(&mut h, "Back");
        click(&mut h, "Next");
        assert!(pictured(&h), "nothing changed");
        click(&mut h, "Back");
        {
            let d = h.state_mut().dialogs.publication.as_mut().unwrap();
            (d.title, d.title_typed) = ("Another".into(), true);
        }
        click(&mut h, "Next");
        assert!(!pictured(&h));
    }

    #[test]
    fn moving_the_map_removes_the_preview() {
        let mut h = reviewing(|_| {});
        preview(&mut h);
        h.state_mut().session.map_mut().camera.center.x += 1000.0;
        h.run_steps(4);
        assert!(!pictured(&h));
        preview(&mut h);
        h.state_mut().session.view_size = (400.0, 900.0);
        h.run_steps(4);
        assert!(!pictured(&h), "the view resized");
    }

    #[test]
    fn a_change_to_the_project_removes_the_preview() {
        let mut h = reviewing(|_| {});
        preview(&mut h);
        h.state_mut().run("layout.new", json!({"page": "a4", "template": "map"})).unwrap();
        h.run_steps(4);
        assert!(!pictured(&h));
        preview(&mut h);
        h.state_mut().run("edit.undo", Value::Null).unwrap();
        h.run_steps(4);
        assert!(!pictured(&h), "undone");
    }

    /// The favourite is the app's, not the project's: Create reads it all the same.
    #[test]
    fn a_favourite_changed_removes_the_preview() {
        let mut h = reviewing(|app| app.dialogs.publication.as_mut().unwrap().arrangement = Arrangement::Favourite);
        preview(&mut h);
        h.state_mut().run("layout.arrangement", json!({"favourite": "mirrored"})).unwrap();
        h.run_steps(4);
        assert!(!pictured(&h));
    }

    #[test]
    fn the_preview_says_what_create_warns_of_under_the_picture() {
        let mut h = reviewing(|app| {
            app.run("map.projection", json!({"type": "globe"})).unwrap();
            app.dialogs.publication.as_mut().unwrap().elements.scale_bar = true;
        });
        let said = h.state().session.notices.len();
        let s = &h.state().session;
        let params = create_params(s, h.state().dialogs.publication.as_ref().unwrap()).unwrap();
        let warnings = rustgis_engine::cmd::layout::publication_preview(s, &params).unwrap().warnings;
        assert!(!warnings.is_empty());
        preview(&mut h);
        for w in &warnings {
            assert!(h.query_by_label(w).is_some(), "{w}");
        }
        assert_eq!(h.state().session.notices.len(), said);
    }

    #[test]
    fn a_refused_sheet_is_said_in_place_of_the_picture() {
        let mut h = reviewing(|app| app.dialogs.publication.as_mut().unwrap().style = "unknown".into());
        let said = h.state().session.notices.len();
        preview(&mut h);
        assert!(!pictured(&h));
        assert!(h.query_all_by_label_contains("unknown").count() > 1, "the refusal, besides the style's row");
        assert_eq!(h.state().session.notices.len(), said);
    }

    #[test]
    fn create_makes_the_same_layout_after_a_preview() {
        let sheet = |previewed: bool| {
            let mut h = reviewing(|_| {});
            if previewed {
                preview(&mut h);
            }
            click(&mut h, "Create");
            serde_json::to_value(h.state().session.project.layouts.last().expect("made")).unwrap()
        };
        assert_eq!(sheet(true), sheet(false));
    }

    #[test]
    fn the_next_wizard_opens_without_a_preview() {
        let mut h = reviewing(|_| {});
        preview(&mut h);
        click(&mut h, "Cancel");
        open(h.state_mut());
        h.state_mut().dialogs.publication.as_mut().unwrap().step = Step::Review;
        h.run_steps(4);
        assert!(!pictured(&h));
    }
}
