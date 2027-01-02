//! The lists read once as the app starts and saved whole when they change: the recent projects, the
//! recent and favourite coordinate systems, and the layout arrangements and relief presets saved by
//! name. When the preferences can't be read at the start, which isn't the same as none saved, none of
//! them is saved until a later read works, so what is stored is never written over by the short list
//! of this session. What was added here meanwhile is then added to what is stored (#6573).

use crate::sourcespane::{BUSY_RETRY, Retry, read_pref};
use crate::{RustGisApp, Services, backstage, crsexplorer, crspicker};

#[derive(Default)]
pub(crate) struct State {
    /// The lists are still to be read: none is saved meanwhile.
    waiting: bool,
    /// When they are tried again.
    retry: Retry,
    /// The recent coordinate systems were cleared meanwhile: those stored go too.
    recent_crs_cleared: bool,
}

impl State {
    pub(crate) fn waiting(&self) -> bool {
        self.waiting
    }

    /// The recent coordinate systems were cleared: those still to be read don't come back.
    pub(crate) fn forget_recent_crs(&mut self) {
        self.recent_crs_cleared = self.waiting;
    }
}

/// The lists as they are stored.
struct Stored {
    projects: Option<String>,
    recent_crs: Option<String>,
    favorite_crs: Option<String>,
    arrangements: Option<String>,
    relief_presets: Option<String>,
}

impl Stored {
    /// All of them, or an error when one can't be read.
    fn read(services: &Services) -> Result<Self, String> {
        Ok(Self {
            projects: read_pref(services, backstage::RECENT_PREF)?,
            recent_crs: read_pref(services, crspicker::RECENT_PREF)?,
            favorite_crs: read_pref(services, crsexplorer::FAVORITES_PREF)?,
            arrangements: read_pref(services, crate::LAYOUT_ARRANGEMENTS_PREF)?,
            relief_presets: read_pref(services, crate::RELIEF_PRESETS_PREF)?,
        })
    }
}

/// Reads the lists as the app starts. When the preferences can't be read they stay empty, and
/// [`retry`] reads them later.
pub(crate) fn load(app: &mut RustGisApp) {
    match Stored::read(&app.services) {
        Ok(stored) => {
            let projects = stored.projects.as_deref().unwrap_or_default();
            app.ui.recent_projects = backstage::projects_from_pref(projects);
            app.ui.recent_crs = crspicker::from_pref(stored.recent_crs.as_deref().unwrap_or_default());
            app.ui.favorite_crs = crspicker::from_pref(stored.favorite_crs.as_deref().unwrap_or_default());
            app.read_layout_arrangements(stored.arrangements.as_deref());
            app.read_relief_presets(stored.relief_presets.as_deref());
        }
        Err(_) => {
            app.ui.start_lists.waiting = true;
            app.ui.start_lists.retry.failed(web_time::Instant::now(), BUSY_RETRY.0, BUSY_RETRY.1);
        }
    }
}

/// Reads the lists that couldn't be read at the start, when they are due to be tried again. How soon
/// they are, if they still can't be read.
pub(crate) fn retry(app: &mut RustGisApp) -> Option<std::time::Duration> {
    if !app.ui.start_lists.waiting {
        return None;
    }
    if app.ui.start_lists.retry.due(web_time::Instant::now()) {
        match Stored::read(&app.services) {
            Ok(stored) => merge(app, &stored),
            // Timed from when the read returned, as the other settings are.
            Err(_) => app.ui.start_lists.retry.failed(web_time::Instant::now(), BUSY_RETRY.0, BUSY_RETRY.1),
        }
    }
    app.ui.start_lists.retry.wait(web_time::Instant::now())
}

/// Takes the lists as they are stored, with what was added here while they couldn't be read, and saves
/// those that gained something. The arrangements and presets are saved by the frame that compares them
/// with what was read.
fn merge(app: &mut RustGisApp, stored: &Stored) {
    let state = std::mem::take(&mut app.ui.start_lists);

    let kept = backstage::projects_from_pref(stored.projects.as_deref().unwrap_or_default());
    let added = std::mem::replace(&mut app.ui.recent_projects, kept.clone());
    for path in added.iter().rev() {
        backstage::remember_project(&mut app.ui.recent_projects, path);
    }
    if app.ui.recent_projects != kept {
        app.save_recent_projects();
    }

    let kept = crspicker::from_pref(stored.recent_crs.as_deref().unwrap_or_default());
    let start = if state.recent_crs_cleared { Vec::new() } else { kept.clone() };
    let added = std::mem::replace(&mut app.ui.recent_crs, start);
    for code in added.iter().rev() {
        crspicker::remember(&mut app.ui.recent_crs, code);
    }
    if app.ui.recent_crs != kept {
        app.save_start_list(crspicker::RECENT_PREF, &app.ui.recent_crs.join("\n"));
    }

    let kept = crspicker::from_pref(stored.favorite_crs.as_deref().unwrap_or_default());
    let added = std::mem::replace(&mut app.ui.favorite_crs, kept.clone());
    for code in &added {
        crsexplorer::star(&mut app.ui.favorite_crs, code);
    }
    if app.ui.favorite_crs != kept {
        app.save_start_list(crsexplorer::FAVORITES_PREF, &app.ui.favorite_crs.join("\n"));
    }

    // One saved here replaces one stored under the same name but for case, as saving it does.
    let added = std::mem::take(&mut app.session.layout_arrangements);
    app.read_layout_arrangements(stored.arrangements.as_deref());
    add_named(&mut app.session.layout_arrangements, added);
    let added = std::mem::take(&mut app.session.relief_presets);
    app.read_relief_presets(stored.relief_presets.as_deref());
    add_named(&mut app.session.relief_presets, added);
}

/// Adds `added` to `named`, in the place of those under the same names but for case.
fn add_named(named: &mut serde_json::Map<String, serde_json::Value>, added: serde_json::Map<String, serde_json::Value>) {
    for (name, value) in added {
        named.retain(|kept, _| kept.to_lowercase() != name.to_lowercase());
        named.insert(name, value);
    }
}

/// As the app closes: lists still to be read are tried once more, whatever their delay. What was added
/// to them and still can't be saved is logged and said, as for the other settings.
pub(crate) fn save_at_exit(app: &mut RustGisApp) {
    if !app.ui.start_lists.waiting {
        return;
    }
    app.ui.start_lists.retry.at_once();
    retry(app);
    if !app.ui.start_lists.waiting {
        app.save_layout_favourite();
        app.save_relief_presets();
        return;
    }
    let added = app.ui.start_lists.recent_crs_cleared
        || !(app.ui.recent_projects.is_empty()
            && app.ui.recent_crs.is_empty()
            && app.ui.favorite_crs.is_empty()
            && app.session.layout_arrangements.is_empty()
            && app.session.relief_presets.is_empty());
    if added {
        let why = "the saved ones couldn't be read";
        log::warn!("some settings changed in this session weren't saved: {why}");
        app.session.warn(crate::i18n::fmt(
            "Some settings changed in this session weren't saved as RustGIS closed: {why}.",
            &[("why", crate::tl!("the saved ones couldn't be read"))],
        ));
    }
}

impl RustGisApp {
    /// Saves one of the lists read at the start, unless they are still to be read: [`retry`] then saves
    /// it with what is stored.
    pub(crate) fn save_start_list(&self, key: &str, value: &str) {
        if !self.ui.start_lists.waiting {
            self.save_pref(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::rc::Rc;

    fn corners(north_arrow: &str, legend: &str) -> Value {
        json!({"locator": "bottom-left", "northArrow": north_arrow, "legend": legend, "scaleBar": "bottom-right"})
    }

    /// Preferences that can be made unreadable, as by another program holding the file open.
    #[derive(Clone, Default)]
    struct File {
        stored: Rc<RefCell<BTreeMap<String, String>>>,
        unreadable: Rc<Cell<bool>>,
        saves: Rc<Cell<usize>>,
    }

    impl File {
        fn stored() -> Self {
            let file = Self::default();
            file.stored.borrow_mut().extend(
                [
                    (backstage::RECENT_PREF, "/old/a.rgis\n/old/b.rgis".to_string()),
                    (crspicker::RECENT_PREF, "EPSG:2056\nEPSG:32633".to_string()),
                    (crsexplorer::FAVORITES_PREF, "EPSG:3035\nEPSG:4326".to_string()),
                    (crate::LAYOUT_ARRANGEMENTS_PREF, json!({"Mine": corners("top-left", "top-right"), "Newer": 7}).to_string()),
                    (crate::RELIEF_PRESETS_PREF, json!({"Alps": {"altitude": 30}, "Newer": 7}).to_string()),
                ]
                .map(|(key, value)| (key.to_string(), value)),
            );
            file
        }

        fn start(&self) -> RustGisApp {
            let (load, read, save) = (self.clone(), self.clone(), self.clone());
            RustGisApp::with_sample().with_services(Services {
                load_pref: Some(Box::new(move |key| (!load.unreadable.get()).then(|| load.stored.borrow().get(key).cloned()).flatten())),
                read_pref: Some(Box::new(move |key| {
                    if read.unreadable.get() { Err("held open".into()) } else { Ok(read.stored.borrow().get(key).cloned()) }
                })),
                save_pref: Some(Box::new(move |key, value| {
                    save.saves.set(save.saves.get() + 1);
                    save.stored.borrow_mut().insert(key.into(), value.into());
                })),
                ..Services::default()
            })
        }

        fn get(&self, key: &str) -> String {
            self.stored.borrow().get(key).cloned().unwrap_or_default()
        }

        fn names(&self, key: &str) -> Vec<String> {
            let Ok(Value::Object(all)) = serde_json::from_str(&self.get(key)) else { panic!("{key}") };
            all.keys().cloned().collect()
        }
    }

    /// A frame in which the lists are due to be read again.
    fn frame(app: &mut RustGisApp) {
        app.ui.start_lists.retry.at_once();
        app.logic(&egui::Context::default());
    }

    fn add_to_each(app: &mut RustGisApp) {
        assert!(backstage::remember_project(&mut app.ui.recent_projects, "/new/c.rgis"));
        app.save_recent_projects();
        app.remember_crs_if_listed("EPSG:3857");
        app.toggle_favorite_crs("EPSG:2154");
        // Starred already in the list that couldn't be read.
        app.toggle_favorite_crs("EPSG:4326");
        app.run("layout.arrangement", json!({"save": "Poster", "arrangement": corners("top-right", "top-left")})).unwrap();
        app.session.relief_presets.insert("Jura".into(), json!({"altitude": 40}));
    }

    /// Lists that couldn't be read as the app started are read later, with what was added meanwhile,
    /// and what is stored is never written over by the additions alone.
    #[test]
    fn lists_unread_at_the_start_keep_what_is_stored() {
        let file = File::stored();
        let before = file.stored.borrow().clone();
        file.unreadable.set(true);
        let mut app = file.start();
        assert!(app.ui.recent_projects.is_empty());
        // The file can be read by the time of the saves, before the lists are tried again.
        file.unreadable.set(false);
        add_to_each(&mut app);
        app.save_layout_favourite();
        app.save_relief_presets();
        assert_eq!(*file.stored.borrow(), before, "nothing saved over the stored lists");

        file.unreadable.set(true);
        frame(&mut app);
        assert!(app.ui.start_lists.waiting(), "still unreadable");
        file.unreadable.set(false);
        frame(&mut app);
        assert_eq!(app.ui.recent_projects, ["/new/c.rgis", "/old/a.rgis", "/old/b.rgis"]);
        assert_eq!(app.ui.recent_crs, ["EPSG:3857", "EPSG:2056", "EPSG:32633"]);
        assert_eq!(app.ui.favorite_crs, ["EPSG:3035", "EPSG:4326", "EPSG:2154"]);
        assert_eq!(file.get(backstage::RECENT_PREF), "/new/c.rgis\n/old/a.rgis\n/old/b.rgis");
        assert_eq!(file.get(crspicker::RECENT_PREF), "EPSG:3857\nEPSG:2056\nEPSG:32633");
        assert_eq!(file.get(crsexplorer::FAVORITES_PREF), "EPSG:3035\nEPSG:4326\nEPSG:2154");
        let sorted = |key: &str| {
            let mut names = file.names(key);
            names.sort();
            names
        };
        assert_eq!(sorted(crate::LAYOUT_ARRANGEMENTS_PREF), ["Mine", "Newer", "Poster"]);
        assert_eq!(sorted(crate::RELIEF_PRESETS_PREF), ["Alps", "Jura", "Newer"]);

        // From here a list is saved as it changes.
        app.toggle_favorite_crs("EPSG:3035");
        assert_eq!(file.get(crsexplorer::FAVORITES_PREF), "EPSG:4326\nEPSG:2154");
    }

    /// With nothing added, the lists are only read.
    #[test]
    fn lists_read_later_unchanged_are_not_saved() {
        let file = File::stored();
        file.unreadable.set(true);
        let mut app = file.start();
        file.unreadable.set(false);
        file.saves.set(0);
        let before = file.stored.borrow().clone();
        frame(&mut app);
        assert_eq!(app.ui.recent_projects, ["/old/a.rgis", "/old/b.rgis"]);
        assert!(app.session.layout_arrangements.contains_key("Mine") && app.session.relief_presets.contains_key("Alps"));
        assert_eq!((file.saves.get(), &*file.stored.borrow()), (0, &before));
    }

    /// Recent coordinate systems cleared before they could be read don't come back.
    #[test]
    fn recent_systems_cleared_while_unread_stay_cleared() {
        let file = File::stored();
        file.unreadable.set(true);
        let mut app = file.start();
        file.unreadable.set(false);
        app.clear_recent_crs();
        app.remember_crs_if_listed("EPSG:3857");
        frame(&mut app);
        assert_eq!(app.ui.recent_crs, ["EPSG:3857"]);
        assert_eq!(file.get(crspicker::RECENT_PREF), "EPSG:3857");
    }

    /// Closing tries once more; what then still can't be saved is said, and only if there is any.
    #[test]
    fn lists_still_unread_at_exit_are_tried_once_more() {
        let wait = std::time::Duration::ZERO;
        let said = |app: &RustGisApp| app.session.notices.iter().any(|n| n.text.contains("weren't saved as RustGIS closed"));
        let file = File::stored();
        file.unreadable.set(true);
        let mut app = file.start();
        add_to_each(&mut app);
        file.unreadable.set(false);
        app.save_prefs_at_exit(wait);
        assert!(!said(&app));
        assert_eq!(file.get(backstage::RECENT_PREF), "/new/c.rgis\n/old/a.rgis\n/old/b.rgis");
        assert!(file.names(crate::LAYOUT_ARRANGEMENTS_PREF).contains(&"Poster".to_string()));
        assert!(file.names(crate::RELIEF_PRESETS_PREF).contains(&"Jura".to_string()));

        let file = File::stored();
        file.unreadable.set(true);
        let mut app = file.start();
        app.save_prefs_at_exit(wait);
        assert!(!said(&app), "nothing was added");
        add_to_each(&mut app);
        app.save_prefs_at_exit(wait);
        assert!(said(&app));
        assert_eq!(file.get(backstage::RECENT_PREF), "/old/a.rgis\n/old/b.rgis");
    }
}
