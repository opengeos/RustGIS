//! Every control on a surface can be reached: none lies on another, and none is cut off where
//! scrolling doesn't bring it into view. Drawn in a stand-in for a long language
//! ([`crate::i18n::pseudo`]), at the smallest window the desktop app allows and at a laptop's.
//!
//! It runs on Linux only: what a surface says differs a little by platform (shortcuts, tools found),
//! and one is enough to see a row that doesn't fit.
//!
//! What it can't see: text painted without a widget, menus until they are opened, and the phone.

use crate::i18n::pseudo;
use crate::{LeftPane, RightPane, RustGisApp};
use egui::accesskit::{Action, ActionRequest, Role, TreeId};
use egui::{Event, Id, LayerId, Rect, Vec2, vec2};
use egui_kittest::kittest::NodeT;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, HashSet};

thread_local! {
    /// Downloads started on this thread (the Web Data panes'), so a surface that downloads as it
    /// opens fails however quickly the download ends.
    static DOWNLOADS: Cell<usize> = const { Cell::new(0) };
}

/// Counts a download started.
pub(crate) fn downloaded() {
    DOWNLOADS.set(DOWNLOADS.get() + 1);
}

type Harness<'a> = egui_kittest::Harness<'a, RustGisApp>;

/// A laptop's window, then the desktop app's smallest (`with_min_inner_size` in `apps/rustgis`).
const SIZES: [Vec2; 2] = [vec2(1280.0, 720.0), vec2(900.0, 560.0)];
/// The surfaces are tested in this many parts, side by side.
const PARTS: usize = 4;
/// How much of a control may be covered or cut off: rounding and borders.
const SLACK: f32 = 2.5;
/// Where the ribbon ends. It is tested on the ribbon's own surfaces, not again on each of the rest.
const RIBBON_BOTTOM: f32 = 176.0;

/// Problems there are today, as [`problems`] names them. Only take lines out: a new problem is
/// fixed, not listed, and a line whose problem is gone fails the test.
const KNOWN: &[&str] = &[
    r#"dialog sourcecoop at 1280: cut off Button "List Products""#,
    r#"dialog sourcecoop at 900: cut off Button "List Products""#,
    r#"layer properties display at 1280: cut off SpinButton "Transparency""#,
    r#"layer properties display at 900: cut off SpinButton "Transparency""#,
    r#"pane Assistant at 1280: cut off Button "Label the cities with their names" and 4 more"#,
    r#"pane Assistant at 1280: cut off Button "Show""#,
    r#"pane Assistant at 900: cut off Button "Label the cities with their names""#,
    r#"pane Assistant at 900: cut off Button "Show""#,
    r#"pane Assistant at 900: cut off Button "Switch to a dark basemap" and 1 more"#,
    r#"pane Assistant at 900: cut off Button "Which 5 countries have the largest GDP?" and 1 more"#,
    r#"pane Design at 1280: cut off ComboBox "Destination key""#,
    r#"pane Design at 1280: cut off ComboBox "Origin key""#,
    r#"pane Design at 900: cut off ComboBox "Destination key""#,
    r#"pane Design at 900: cut off ComboBox "Origin key""#,
    r#"pane Geoprocessing at 1280: cut off Button "Aggregate Points to Grid""#,
    r#"pane Geoprocessing at 1280: cut off Button "Buffer""#,
    r#"pane Geoprocessing at 1280: cut off Button "Calculate Geometry Attributes""#,
    r#"pane Geoprocessing at 1280: cut off Button "Check DEM""#,
    r#"pane Geoprocessing at 1280: cut off Button "Check Geometry""#,
    r#"pane Geoprocessing at 1280: cut off Button "Clip""#,
    r#"pane Geoprocessing at 1280: cut off Button "Dissolve""#,
    r#"pane Geoprocessing at 1280: cut off Button "Erase""#,
    r#"pane Geoprocessing at 1280: cut off Button "Export Features""#,
    r#"pane Geoprocessing at 1280: cut off Button "Feature Envelope To Polygon""#,
    r#"pane Geoprocessing at 1280: cut off Button "Feature To Point""#,
    r#"pane Geoprocessing at 1280: cut off Button "Feature Vertices To Points""#,
    r#"pane Geoprocessing at 1280: cut off Button "Generate Tessellation""#,
    r#"pane Geoprocessing at 1280: cut off Button "IDW Interpolation""#,
    r#"pane Geoprocessing at 1280: cut off Button "Identity""#,
    r#"pane Geoprocessing at 1280: cut off Button "Install Whitebox and GeoLibre tools""#,
    r#"pane Geoprocessing at 1280: cut off Button "Intersect""#,
    r#"pane Geoprocessing at 1280: cut off Button "Join Field""#,
    r#"pane Geoprocessing at 1280: cut off Button "Kernel Density""#,
    r#"pane Geoprocessing at 1280: cut off Button "Merge""#,
    r#"pane Geoprocessing at 1280: cut off Button "Minimum Bounding Geometry""#,
    r#"pane Geoprocessing at 1280: cut off Button "Near""#,
    r#"pane Geoprocessing at 1280: cut off Button "OD Cost Matrix""#,
    r#"pane Geoprocessing at 1280: cut off Button "Ordinary Kriging""#,
    r#"pane Geoprocessing at 1280: cut off Button "Pivot Table""#,
    r#"pane Geoprocessing at 1280: cut off Button "Points Along Lines""#,
    r#"pane Geoprocessing at 1280: cut off Button "Polygon To Line""#,
    r#"pane Geoprocessing at 1280: cut off Button "Raster to PMTiles""#,
    r#"pane Geoprocessing at 1280: cut off Button "Repair Geometry""#,
    r#"pane Geoprocessing at 1280: cut off Button "Select Layer By Attribute""#,
    r#"pane Geoprocessing at 1280: cut off Button "Select Layer By Location""#,
    r#"pane Geoprocessing at 1280: cut off Button "Service Area""#,
    r#"pane Geoprocessing at 1280: cut off Button "Simplify""#,
    r#"pane Geoprocessing at 1280: cut off Button "Spatial Join""#,
    r#"pane Geoprocessing at 1280: cut off Button "Split Line At Vertices""#,
    r#"pane Geoprocessing at 1280: cut off Button "Split""#,
    r#"pane Geoprocessing at 1280: cut off Button "Summarize Within""#,
    r#"pane Geoprocessing at 1280: cut off Button "Summary Statistics""#,
    r#"pane Geoprocessing at 1280: cut off Button "Symmetrical Difference""#,
    r#"pane Geoprocessing at 1280: cut off Button "Tabulate Area""#,
    r#"pane Geoprocessing at 1280: cut off Button "Tabulate Intersection""#,
    r#"pane Geoprocessing at 1280: cut off Button "Texture Shading""#,
    r#"pane Geoprocessing at 1280: cut off Button "Tissot's Indicatrix""#,
    r#"pane Geoprocessing at 1280: cut off Button "Union""#,
    r#"pane Geoprocessing at 1280: cut off Button "Unsplit Line""#,
    r#"pane Geoprocessing at 1280: cut off Button "Update""#,
    r#"pane Geoprocessing at 1280: cut off Button "Vector to PMTiles""#,
    r#"pane Geoprocessing at 1280: cut off Button "XY Table To Point""#,
    r#"pane Geoprocessing at 1280: cut off Button "Zonal Statistics""#,
    r#"pane Geoprocessing at 900: cut off Button "Calculate Geometry Attributes""#,
    r#"pane Geoprocessing at 900: cut off Button "Dissolve""#,
    r#"pane Geoprocessing at 900: cut off Button "Feature To Point""#,
    r#"pane Geoprocessing at 900: cut off Button "Feature Vertices To Points""#,
    r#"pane Geoprocessing at 900: cut off Button "Join Field""#,
    r#"pane Geoprocessing at 900: cut off Button "Merge""#,
    r#"pane Geoprocessing at 900: cut off Button "Minimum Bounding Geometry""#,
    r#"pane Geoprocessing at 900: cut off Button "Points Along Lines""#,
    r#"pane Geoprocessing at 900: cut off Button "Select Layer By Attribute""#,
    r#"pane Geoprocessing at 900: cut off Button "Select Layer By Location""#,
    r#"pane Geoprocessing at 900: cut off Button "XY Table To Point""#,
    r#"pane Labeling at 1280: overlap Button "Move Down" and Button "Remove""#,
    r#"pane Labeling at 900: overlap Button "Move Down" and Button "Remove""#,
    r#"pane Notebook at 900: cut off Button "World""#,
    r#"pane Script at 1280: cut off Button "Clear""#,
    r#"pane Script at 900: cut off Button "Clear""#,
    r#"pane Symbology at 1280: cut off SpinButton "Transparency""#,
    r#"pane Symbology at 900: cut off SpinButton "Transparency""#,
    r#"ribbon Settings at 1280: cut off CheckBox "Download Datum Grids""#,
    r#"ribbon Settings at 900: cut off CheckBox "Download Datum Grids""#,
    r#"start open at 1280: cut off Button "QGIS Project…""#,
    r#"start open at 900: cut off Button "GeoLibre Project…""#,
    r#"start open at 900: cut off Button "Open…""#,
    r#"start open at 900: cut off Button "QGIS Project…""#,
    r#"view designer at 1280: cut off Button "Copy Command""#,
    r#"view designer at 900: cut off Button "Copy Command""#,
    r#"view designer at 900: cut off Button "Export…""#,
    r#"view designer at 900: cut off Button "Fit""#,
    r#"view designer at 900: cut off Button "Import…""#,
    r#"view designer, pane at 1280: cut off Button "Copy Command""#,
    r#"view designer, pane at 1280: cut off Button "Export…""#,
    r#"view designer, pane at 1280: cut off Button "Import…""#,
    r#"view designer, pane at 1280: cut off SpinButton "Transparency""#,
    r#"view designer, pane at 900: cut off Button "Arrange""#,
    r#"view designer, pane at 900: cut off Button "Copy Command""#,
    r#"view designer, pane at 900: cut off Button "Export…""#,
    r#"view designer, pane at 900: cut off Button "Fit""#,
    r#"view designer, pane at 900: cut off Button "Import…""#,
    r#"view designer, pane at 900: cut off Button "Open""#,
    r#"view designer, pane at 900: cut off Button "Save""#,
    r#"view designer, pane at 900: cut off Button "▶ Run""#,
    r#"view designer, pane at 900: cut off SpinButton "Transparency""#,
    r#"view table at 900: cut off Button "×""#,
    r#"view table at 900: cut off CheckBox "Selected only""#,
    r#"view table at 900: cut off TextInput "Filter rows…""#,
    r#"view table, pane at 1280: cut off Button "×""#,
    r#"view table, pane at 1280: cut off CheckBox "Selected only""#,
    r#"view table, pane at 1280: cut off SpinButton "Transparency""#,
    r#"view table, pane at 1280: cut off TextInput "Filter rows…""#,
    r#"view table, pane at 900: cut off Button "Add field""#,
    r#"view table, pane at 900: cut off Button "Calculate Geometry""#,
    r#"view table, pane at 900: cut off Button "Calculate field""#,
    r#"view table, pane at 900: cut off Button "Clear selection""#,
    r#"view table, pane at 900: cut off Button "Delete selected rows""#,
    r#"view table, pane at 900: cut off Button "Select By Attributes""#,
    r#"view table, pane at 900: cut off Button "Switch selection""#,
    r#"view table, pane at 900: cut off Button "Zoom to selection""#,
    r#"view table, pane at 900: cut off Button "×""#,
    r#"view table, pane at 900: cut off CheckBox "Selected only""#,
    r#"view table, pane at 900: cut off SpinButton "Transparency""#,
    r#"view table, pane at 900: cut off TextInput "Filter rows…""#,
    r#"workflows trend at 1280: cut off ComboBox "Test""#,
    r#"workflows trend at 1280: cut off RadioButton "One layer: a Zarr variable or a raster's bands""#,
    r#"workflows trend at 1280: cut off TextInput "Dates""#,
    r#"workflows trend at 900: cut off ComboBox "Test""#,
    r#"workflows trend at 900: cut off RadioButton "One layer: a Zarr variable or a raster's bands""#,
    r#"workflows trend at 900: cut off TextInput "Dates""#,
];

/// A control drawn in the last frame.
#[derive(Clone)]
struct Control {
    id: Id,
    parent: Id,
    layer: LayerId,
    /// All of it.
    rect: Rect,
    /// The part its clip rectangle leaves.
    seen: Rect,
    role: Role,
    label: String,
}

impl Control {
    /// How much of its width and height is cut off.
    fn cut(&self) -> Vec2 {
        (self.rect.size() - self.seen.size().max(Vec2::ZERO)).max(Vec2::ZERO)
    }

    fn name(&self) -> String {
        format!("{:?} \"{}\"", self.role, pseudo::unpadded(&self.label))
    }
}

/// Whether a user works a widget of this role.
fn interactive(role: Role) -> bool {
    use Role::*;
    matches!(
        role,
        Button
            | CheckBox
            | RadioButton
            | ComboBox
            | Link
            | TextInput
            | MultilineTextInput
            | Slider
            | SpinButton
            | ColorWell
            | Switch
            | MenuItem
            | Tab
    )
}

/// The controls drawn in the last frame.
fn controls(h: &Harness) -> Vec<Control> {
    let mut named = HashMap::new();
    for node in h.root().children_recursive() {
        let node = node.accesskit_node();
        let label = node.label().or_else(|| node.placeholder().map(String::from)).unwrap_or_default();
        named.insert(node.locate().0.0, (node.role(), label));
    }
    h.ctx.viewport(|v| {
        let widgets = v.prev_pass.widgets.layers().flat_map(|(layer, widgets)| widgets.iter().map(move |w| (*layer, w)));
        widgets
            .filter(|(_, w)| w.visible && w.rect.is_finite() && w.rect.width() > SLACK && w.rect.height() > SLACK)
            .filter_map(|(layer, w)| {
                let (role, label) = named.get(&w.id.value())?.clone();
                interactive(role).then_some(Control {
                    id: w.id,
                    parent: w.parent_id,
                    layer,
                    rect: w.rect,
                    seen: w.interact_rect,
                    role,
                    label,
                })
            })
            .collect()
    })
}

/// Whether `a` and `b` lie on each other where they shouldn't.
fn overlap(a: &Control, b: &Control) -> bool {
    let both = a.seen.intersect(b.seen);
    if a.layer != b.layer || a.parent == b.id || b.parent == a.id || both.width() <= SLACK || both.height() <= SLACK {
        return false;
    }
    // A tab's own close button: small, on the tab, and named for it.
    let closes = |tab: &Control, close: &Control| {
        tab.rect.expand(0.5).contains_rect(close.rect)
            && close.rect.width() <= 20.0
            && pseudo::unpadded(&close.label) == format!("Close {}", pseudo::unpadded(&tab.label))
    };
    // An arrow that scrolls a strip lies on the end of what it scrolls: narrow, as tall as the
    // strip, with the control it covers inside its height.
    let scrolls = |arrow: &Control, under: &Control| {
        arrow.rect.width() <= 26.0
            && arrow.rect.expand2(vec2(0.0, SLACK)).y_range().contains(under.rect.min.y)
            && arrow.rect.expand2(vec2(0.0, SLACK)).y_range().contains(under.rect.max.y)
            && pseudo::unpadded(&arrow.label).starts_with("Scroll the ")
    };
    !(closes(a, b) || closes(b, a) || scrolls(a, b) || scrolls(b, a))
}

/// Scrolls the control into view, as a screen reader asks for it. `None` when it is gone then;
/// else how much of it is still cut off.
fn cut_after_scrolling(h: &mut Harness, id: Id) -> Option<Vec2> {
    let request = ActionRequest { action: Action::ScrollIntoView, target_tree: TreeId::ROOT, target_node: id.accesskit_id(), data: None };
    h.event(Event::AccessKitActionRequest(request));
    h.run_steps(3);
    controls(h).iter().find(|c| c.id == id).map(Control::cut)
}

/// The most controls cut off sideways, and places that cut them off at the top or bottom, a surface
/// may have. Each costs a scroll; a surface with more fails rather than leaving some unchecked.
const MOST_CLIPS: usize = 80;

/// The problems on the surface shown, each as `surface at width: what control`.
fn problems(h: &mut Harness, surface: &str) -> Vec<String> {
    let at = format!("{surface} at {}", h.ctx.content_rect().width());
    let mut found = Vec::new();
    let all = controls(h);
    // The ribbon and the header are tested on the ribbon's own surfaces, not again on each of the
    // rest. They are drawn on the window's background layer; a dialog over them isn't.
    let whole_window = surface.starts_with("ribbon ") || surface.starts_with("start ");
    let here: Vec<&Control> =
        all.iter().filter(|c| whole_window || c.layer != LayerId::background() || c.rect.max.y > RIBBON_BOTTOM).collect();
    for (i, a) in here.iter().enumerate() {
        for b in here[i + 1..].iter().filter(|b| overlap(a, b)) {
            found.push(format!("{at}: overlap {} and {}", a.name(), b.name()));
        }
    }
    // Controls cut off by the same edge are in the same clipped area: scrolling to the one furthest
    // past it shows whether that area scrolls.
    let mut clips: HashMap<(LayerId, [i32; 4]), (&Control, usize)> = HashMap::new();
    // Cut off sideways: each is scrolled to, since a row that doesn't scroll can share its edge with
    // one that does. Cut off at the bottom or top, they are mostly the rows of a list that scrolls.
    let sideways: Vec<&&Control> = here.iter().filter(|c| c.cut().x > SLACK).collect();
    assert!(sideways.len() <= MOST_CLIPS, "{at}: {} controls are cut off sideways; check them in parts", sideways.len());
    for c in sideways {
        match cut_after_scrolling(h, c.id) {
            None => found.push(format!("{at}: gone when scrolled to {}", c.name())),
            Some(cut) if cut.max_elem() > SLACK => found.push(format!("{at}: cut off {}", c.name())),
            Some(_) => {}
        }
    }
    for c in here.iter().filter(|c| c.cut().x <= SLACK && c.cut().y > SLACK) {
        let past = |e: f32, v: f32, sign: f32| if (v - e) * sign > SLACK { e.round() as i32 } else { i32::MIN };
        let edges = [
            past(c.seen.min.x, c.rect.min.x, -1.0),
            past(c.seen.max.x, c.rect.max.x, 1.0),
            past(c.seen.min.y, c.rect.min.y, -1.0),
            past(c.seen.max.y, c.rect.max.y, 1.0),
        ];
        let beyond = |c: &Control| (c.rect.size() - c.seen.size().max(Vec2::ZERO)).length() + c.rect.max.x + c.rect.max.y;
        let entry = clips.entry((c.layer, edges)).or_insert((c, 0));
        entry.1 += 1;
        if beyond(c) > beyond(entry.0) {
            entry.0 = c;
        }
    }
    assert!(clips.len() <= MOST_CLIPS, "{at}: {} places clip controls; check them in parts", clips.len());
    for (c, n) in clips.into_values() {
        // How many it cuts: an area that cuts off one more is a new problem.
        let more = if n > 1 { format!(" and {} more", n - 1) } else { String::new() };
        match cut_after_scrolling(h, c.id) {
            None => found.push(format!("{at}: gone when scrolled to {}{more}", c.name())),
            Some(cut) if cut.max_elem() > SLACK => found.push(format!("{at}: cut off {}{more}", c.name())),
            Some(_) => {}
        }
    }
    // Two controls of one name can't share a line.
    let mut seen: HashMap<String, usize> = HashMap::new();
    found
        .into_iter()
        .map(|f| {
            let n = seen.entry(f.clone()).or_default();
            *n += 1;
            if *n == 1 { f } else { format!("{f} ({n})") }
        })
        .collect()
}

/// The command that opens each pane. A new pane doesn't compile until it has one here, or `None`
/// where it needs what the sample project hasn't got.
fn pane_command(pane: RightPane) -> Option<&'static str> {
    Some(match pane {
        RightPane::Geoprocessing => "ui.pane.geoprocessing",
        RightPane::Symbology => "ui.pane.symbology",
        RightPane::History => "ui.pane.history",
        RightPane::Editing => "ui.pane.editing",
        RightPane::Annotation => "ui.pane.annotation",
        RightPane::Design => "ui.pane.design",
        RightPane::Script => "ui.pane.script",
        RightPane::Tasks => "ui.pane.tasks",
        RightPane::Jobs => "ui.pane.jobs",
        RightPane::Profile => "ui.pane.profile",
        RightPane::TimeSeries => "ui.pane.timeSeries",
        RightPane::Diagnostics => "ui.pane.diagnostics",
        RightPane::DiagnosticLog => "ui.pane.diagnosticLog",
        RightPane::Infographics => "ui.pane.infographics",
        RightPane::Report => "ui.pane.report",
        RightPane::Presentation => "ui.pane.presentation",
        RightPane::Notebook => "ui.pane.notebook",
        RightPane::Assistant => "ui.pane.assistant",
        RightPane::Shares => "ui.pane.shares",
        RightPane::Sql => "ui.pane.sql",
        RightPane::Directions => "ui.pane.directions",
        RightPane::Bookmarks => "ui.pane.bookmarks",
        RightPane::Format => "ui.pane.format",
        RightPane::Labeling => "ui.pane.labeling",
        RightPane::LayerProperties => "ui.pane.layerProperties",
        // Opened by section, by service and by a plugin: the first two are surfaces of their own.
        RightPane::Workflows | RightPane::WebData | RightPane::Plugin => return None,
    })
}

const PANES: [RightPane; 25] = [
    RightPane::Geoprocessing,
    RightPane::Symbology,
    RightPane::History,
    RightPane::Editing,
    RightPane::Annotation,
    RightPane::Design,
    RightPane::Script,
    RightPane::Tasks,
    RightPane::Jobs,
    RightPane::Profile,
    RightPane::TimeSeries,
    RightPane::Diagnostics,
    RightPane::DiagnosticLog,
    RightPane::Infographics,
    RightPane::Report,
    RightPane::Presentation,
    RightPane::Notebook,
    RightPane::Assistant,
    RightPane::Shares,
    RightPane::Sql,
    RightPane::Directions,
    RightPane::Bookmarks,
    RightPane::Format,
    RightPane::Labeling,
    RightPane::LayerProperties,
];

/// The dialogs that open on the sample project. Natural Earth isn't one: it downloads as it opens.
const DIALOGS: &[&str] = &[
    "selectByAttributes",
    "goToXY",
    "createPointXY",
    "bookmark",
    "addField",
    "calculateField",
    "calculateGeometry",
    "renameLayer",
    "renameMap",
    "coordinateSystem",
    "projectProperties",
    "defineProjection",
    "addShapefile",
    "camera",
    "addTiles",
    "basemap",
    "body",
    "addSample",
    "layerTemplate",
    "addPolyline",
    "addCsv",
    "addDxf",
    "findPlace",
    "geocode",
    "addUrl",
    "addService",
    "addDatabase",
    "zarr",
    "exportLayer",
    "saveProject",
    "exportOrbit",
    "publicationWizard",
    "opendata",
    "sourcecoop",
];

/// A surface: its name, the commands that show it, and how to tell it is shown.
type Surface = (String, Vec<(&'static str, Value)>, Box<dyn Fn(&RustGisApp) -> bool>);

/// Every surface tested: its name and the commands that show it.
fn surfaces() -> Vec<Surface> {
    let cities = ("layer.select", json!({"layer": "Cities"}));
    let mut all: Vec<Surface> = Vec::new();
    // The Imagery extension's tab too: it is on by default.
    let imagery = rustgis_engine::extensions::tab_id("imagery");
    for tab in crate::ribbon::TABS.into_iter().map(String::from).chain([imagery]) {
        let name = format!("ribbon {}", tab.trim_start_matches("extension:"));
        all.push((name, vec![("ui.tab", json!({"tab": tab.clone()}))], Box::new(move |a| a.ui.tab == tab)));
    }
    for pane in PANES {
        let commands = pane_command(pane).map(|id| vec![cities.clone(), (id, Value::Null)]).unwrap_or_default();
        all.push((format!("pane {pane:?}"), commands, Box::new(move |a| a.ui.right == Some(pane))));
    }
    for tab in ["general", "source", "display", "query", "time"] {
        let topic = crate::layerprops::Topic::parse(tab);
        all.push((
            format!("layer properties {tab}"),
            vec![cities.clone(), ("ui.pane.layerProperties", json!({"tab": tab}))],
            Box::new(move |a| a.ui.right == Some(RightPane::LayerProperties) && Some(a.ui.layer_properties_tab) == topic),
        ));
    }
    for (section, _) in crate::analysispane::SECTIONS {
        all.push((
            format!("workflows {section}"),
            vec![cities.clone(), ("ui.pane.workflows", json!({"section": section}))],
            Box::new(move |a| a.ui.right == Some(RightPane::Workflows) && a.workflow.section == *section),
        ));
    }
    for name in DIALOGS {
        // A Web Data service opens in the right pane.
        let shown: Box<dyn Fn(&RustGisApp) -> bool> = match crate::panes::web_data_name(name) {
            Some(service) => Box::new(move |a| a.ui.right == Some(RightPane::WebData) && a.ui.web_data == service),
            None => Box::new(move |a| a.dialogs.open == Some(*name)),
        };
        all.push((format!("dialog {name}"), vec![cities.clone(), ("ui.dialog", json!({"name": name, "layer": "Cities"}))], shown));
    }
    let table = ("table.open", json!({"layer": "Cities"}));
    let layout = ("layout.new", json!({"page": "a4", "template": "map"}));
    let designer = ("ui.modelDesigner", Value::Null);
    let symbology = ("ui.pane.symbology", Value::Null);
    let with_pane = |a: &RustGisApp| a.ui.right.is_some();
    all.push(("left catalog".into(), vec![("ui.pane.catalog", Value::Null)], Box::new(|a| a.ui.left == Some(LeftPane::Catalog))));
    all.push(("left sources".into(), vec![("ui.pane.sources", Value::Null)], Box::new(|a| a.ui.left == Some(LeftPane::Sources))));
    all.push(("view table".into(), vec![table.clone()], Box::new(|a| a.session.table_layer.is_some())));
    all.push((
        "view table, pane".into(),
        vec![table, cities.clone(), symbology.clone()],
        Box::new(move |a| a.session.table_layer.is_some() && with_pane(a)),
    ));
    all.push(("view layout".into(), vec![layout.clone()], Box::new(|a| a.session.active_layout.is_some())));
    all.push((
        "view layout, pane".into(),
        vec![layout, ("ui.pane.format", Value::Null)],
        Box::new(move |a| a.session.active_layout.is_some() && with_pane(a)),
    ));
    all.push(("view designer".into(), vec![designer.clone()], Box::new(|a| a.mb.shown())));
    all.push(("view designer, pane".into(), vec![designer, cities, symbology], Box::new(move |a| a.mb.shown() && with_pane(a))));
    for page in ["open", "about"] {
        all.push((
            format!("start {page}"),
            vec![("ui.backstage", json!({"open": true}))],
            Box::new(move |a| a.ui.backstage && a.ui.backstage_page == page),
        ));
    }
    all
}

/// Shows `surface` in a fresh app; an error when it isn't shown or starts a download.
fn open(h: &mut Harness, (surface, commands, shown): &Surface) -> Result<(), String> {
    let downloads = DOWNLOADS.get();
    // A fresh app in the same window: fonts are loaded once, and nothing stays open.
    *h.state_mut() = app(surface);
    h.ctx.memory_mut(|m| {
        m.data.clear();
        m.reset_areas();
    });
    h.set_size(SIZES[0]);
    h.run_steps(3);
    for (id, params) in commands {
        h.state_mut().run(id, params.clone()).map_err(|e| format!("{surface}: {id}: {e}"))?;
    }
    if let Some(page) = ["open", "about"].into_iter().find(|p| *surface == format!("start {p}")) {
        h.state_mut().ui.backstage_page = page;
    }
    h.run_steps(4);
    if DOWNLOADS.get() > downloads {
        return Err(format!("{surface}: it downloads as it opens"));
    }
    if !shown(h.state()) { Err(format!("{surface}: not shown")) } else { Ok(()) }
}

/// Shows every [`PARTS`]th surface at each size and compares the problems found with [`KNOWN`].
fn check(part: usize) {
    pseudo::set(true);
    let mut h = harness();
    // The window with nothing opened: a surface shows controls it hasn't got.
    let bare: Surface = ("bare".into(), Vec::new(), Box::new(|_| true));
    let opened = open(&mut h, &bare);
    assert!(opened.is_ok(), "{opened:?}");
    let bare: Vec<HashSet<Id>> = SIZES
        .iter()
        .map(|size| {
            h.set_size(*size);
            h.run_steps(3);
            controls(&h).iter().map(|c| c.id).collect()
        })
        .collect();
    let (mut found, mut tested, mut read) = (BTreeSet::new(), BTreeSet::new(), 0);
    for surface in surfaces().into_iter().skip(part).step_by(PARTS) {
        let opened = open(&mut h, &surface);
        assert!(opened.is_ok(), "{opened:?}");
        let (name, _, shown) = &surface;
        for (size, bare) in SIZES.into_iter().zip(&bare) {
            h.set_size(size);
            h.run_steps(3);
            assert!(shown(h.state()), "{name} at {}: not shown", size.x);
            let all = controls(&h);
            // Home is the tab the bare window shows.
            let own = name == "ribbon Home" || all.iter().any(|c| !bare.contains(&c.id));
            assert!(own, "{name} at {}: shows no control of its own", size.x);
            read += all.len();
            found.extend(problems(&mut h, name));
        }
        tested.insert(name.clone());
    }
    pseudo::set(false);
    // Reading few of the controls would pass as few problems.
    let each = read / (tested.len() * SIZES.len());
    assert!(each >= MIN_CONTROLS, "only {each} controls were read on a surface, on average");
    let known: BTreeSet<String> =
        KNOWN.iter().filter(|k| tested.iter().any(|s| k.starts_with(&format!("{s} at ")))).map(|k| k.to_string()).collect();
    let new: Vec<&String> = found.difference(&known).collect();
    assert!(
        new.is_empty(),
        "controls that overlap, or that scrolling doesn't bring into view. Let the row wrap, scroll or shrink; don't add it to KNOWN:\n{new:#?}"
    );
    let gone: Vec<&String> = known.difference(&found).collect();
    assert!(gone.is_empty(), "no longer there: take these out of KNOWN:\n{gone:#?}");
}

/// The app's window, with the sample project.
fn harness() -> Harness<'static> {
    let mut h: Harness = egui_kittest::Harness::builder().with_size(SIZES[0]).with_step_dt(0.25).build_ui_state(
        |ui, app: &mut RustGisApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        RustGisApp::with_sample(),
    );
    h.run_steps(6);
    h
}

/// The fewest controls read on a surface, on average: a map with a pane open shows more.
const MIN_CONTROLS: usize = 60;

/// The sample project's app, with what differs between machines or costs time taken out.
fn app(surface: &str) -> RustGisApp {
    let mut app = RustGisApp::with_sample();
    // Drawing the map is half the time, and no control is in it. Infographics reads the layers shown.
    if surface != "pane Infographics" {
        for layer in &mut app.session.map_mut().layers {
            layer.visible = false;
        }
        app.session.map_mut().basemap = Default::default();
    }
    app.assistant.agents_found = Some(Default::default());
    app.ui.left = Some(LeftPane::Contents);
    app.ui.language = "en".into();
    app
}

#[test]
fn every_control_can_be_reached_0() {
    check(0);
}

#[test]
fn every_control_can_be_reached_1() {
    check(1);
}

#[test]
fn every_control_can_be_reached_2() {
    check(2);
}

#[test]
fn every_control_can_be_reached_3() {
    check(3);
}

/// Every surface is named once, so [`KNOWN`] lines mean one thing, and every line names one.
#[test]
fn known_problems_name_surfaces() {
    let names: Vec<String> = surfaces().into_iter().map(|(name, ..)| name).collect();
    assert_eq!(names.iter().collect::<BTreeSet<_>>().len(), names.len());
    for line in KNOWN {
        assert!(names.iter().any(|n| SIZES.iter().any(|s| line.starts_with(&format!("{n} at {}: ", s.x)))), "{line}: no such surface");
    }
    assert!(PANES.iter().all(|p| pane_command(*p).is_some()));
}

/// The test sees a problem of each kind, and a surface that doesn't open, so a test that stopped
/// seeing them doesn't pass.
#[test]
fn problems_are_seen() {
    let draw = |add: fn(&mut egui::Ui)| {
        let mut h: Harness = egui_kittest::Harness::builder()
            .with_size(vec2(300.0, 400.0))
            .build_ui_state(move |ui, _: &mut RustGisApp| add(ui), RustGisApp::with_sample());
        h.run_steps(3);
        problems(&mut h, "start test")
    };
    const LABELS: [&str; 3] = ["A first long label", "A second long label", "A third long label"];
    let wide = |ui: &mut egui::Ui| {
        ui.horizontal(|ui| LABELS.map(|l| ui.button(l)));
    };
    assert_eq!(draw(wide), ["start test at 300: cut off Button \"A third long label\""]);
    // The same row is fine where it scrolls.
    let scrolled = |ui: &mut egui::Ui| {
        egui::ScrollArea::horizontal().show(ui, |ui| ui.horizontal(|ui| LABELS.map(|l| ui.button(l))));
    };
    assert_eq!(draw(scrolled), Vec::<String>::new());
    let on_top = |ui: &mut egui::Ui| {
        ui.put(Rect::from_min_size(egui::pos2(20.0, 20.0), vec2(120.0, 30.0)), egui::Button::new("Under"));
        ui.put(Rect::from_min_size(egui::pos2(90.0, 20.0), vec2(120.0, 30.0)), egui::Button::new("Over"));
        // A small button wholly on another is still on it.
        ui.put(Rect::from_min_size(egui::pos2(20.0, 80.0), vec2(120.0, 30.0)), egui::Button::new("Wide"));
        ui.put(Rect::from_min_size(egui::pos2(40.0, 86.0), vec2(16.0, 16.0)), egui::Button::new("x"));
    };
    // Named as a tab and its close button, but not one on the other's end: still on each other.
    let named = |ui: &mut egui::Ui| {
        ui.put(Rect::from_min_size(egui::pos2(20.0, 20.0), vec2(120.0, 30.0)), egui::Button::new("Project"));
        ui.put(Rect::from_min_size(egui::pos2(90.0, 20.0), vec2(120.0, 30.0)), egui::Button::new("Close Project"));
    };
    assert_eq!(draw(named), ["start test at 300: overlap Button \"Project\" and Button \"Close Project\""]);
    assert_eq!(
        draw(on_top),
        ["start test at 300: overlap Button \"Under\" and Button \"Over\"", "start test at 300: overlap Button \"Wide\" and Button \"x\""]
    );
    // A command that succeeds without showing what it should.
    let mut h = harness();
    let unopened: Surface = ("pane Tools".into(), vec![("ui.tab", json!({"tab": "Data"}))], Box::new(|a| a.ui.right.is_some()));
    assert_eq!(open(&mut h, &unopened), Err("pane Tools: not shown".into()));
}
