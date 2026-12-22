//! Console shell: sidebar, nav tree, topbar and the main region the pages render into.

use dioxus::prelude::*;

use crate::inspector::Range;
use crate::namespace_filter::{namespace_filter, set_namespace_filter};
use crate::nav::{build_nav, entry_for_path, CatalogueKind, NavEntry, NavGroup, CATALOGUE, VIEWS};
use crate::search_sheet::{self, Key as SheetKey, Scope};
use crate::search_sheet_view::{SearchSheet, SearchSheetProps};
use crate::settings::{
    builtin_themes, parse_zed_theme, set_preferred_range, Appearance, Preference, Settings, Theme,
};
use crate::settings_view::{palette, SettingsSheet, ThemeScope};
use crate::version_label;

/// Per-kind row counts behind the nav badges; filled from the cluster, never guessed.
///
/// Keys are owned so the sidebar's `&'static str` catalogue keys and the wire's
/// owned strings share one map.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Counts {
    counts: std::collections::BTreeMap<String, usize>,
}

impl Counts {
    /// Empty counts, so a shell can render before the first frame lands.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one kind count.
    pub fn with(mut self, kind: &str, rows: usize) -> Self {
        self.counts.insert(kind.to_owned(), rows);
        self
    }

    /// The whole map, for callers that hand counts on to a view.
    pub fn as_map(&self) -> &std::collections::BTreeMap<String, usize> {
        &self.counts
    }

    /// Rows known for a kind; zero when no frame has landed yet.
    pub fn get(&self, kind: &str) -> usize {
        self.counts.get(kind).copied().unwrap_or(0)
    }
}

/// Watch state shown in the sidebar footer.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Connection {
    Live,
    Degraded,
    Offline,
}

impl Connection {
    /// Footer wording for the state.
    pub fn label(self) -> &'static str {
        match self {
            Connection::Live => "Watching cluster",
            Connection::Degraded => "Connection degraded",
            Connection::Offline => "Disconnected",
        }
    }

    /// Class suffix that picks the status dot colour.
    pub fn tone(self) -> &'static str {
        match self {
            Connection::Live => "ok",
            Connection::Degraded => "warn",
            Connection::Offline => "err",
        }
    }
}

/// How the sidebar lays out a category's entries.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NavLayout {
    /// One full-width row per resource.
    Nested,
    /// Compact two-column tiles.
    #[default]
    Grid,
}

impl NavLayout {
    /// Persisted and DOM value; `tree` is kept for existing saved layouts.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nested => "tree",
            Self::Grid => "grid",
        }
    }

    /// Visible label in the sidebar switch and settings selector.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nested => "Tree",
            Self::Grid => "Tree-grid",
        }
    }

    /// Reads a stored value, mapping older names onto the current choices.
    pub fn from_stored(value: &str) -> Self {
        match value {
            "tree" | "nested" => Self::Nested,
            "grid" | "tree-grid" | "grid-tiles" => Self::Grid,
            _ => Self::default(),
        }
    }
}

/// One page in the shell's back history.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct HistoryEntry {
    pub path: String,
    #[serde(default)]
    pub label: String,
}

impl HistoryEntry {
    pub fn new(path: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            label: label.into(),
        }
    }
}

/// The shell's back stack: capped, newest last, never the page you are on.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct NavigationHistory {
    entries: Vec<HistoryEntry>,
}

impl NavigationHistory {
    /// The same cap the prototype's `navPush` keeps.
    pub const CAP: usize = 25;

    pub fn from_entries(entries: impl IntoIterator<Item = HistoryEntry>) -> Self {
        let mut history = Self::default();
        for entry in entries {
            history.push(entry);
        }
        history
    }

    /// Reads the persisted stack, treating missing labels as the path and broken storage as empty.
    pub fn from_stored(raw: &str) -> Self {
        let Ok(entries) = serde_json::from_str::<Vec<HistoryEntry>>(raw) else {
            return Self::default();
        };
        Self::from_entries(entries.into_iter().map(|mut entry| {
            if entry.label.trim().is_empty() {
                entry.label = entry.path.clone();
            }
            entry
        }))
    }

    /// Serializes the stack as the entry list localStorage holds.
    pub fn to_stored(&self) -> String {
        serde_json::to_string(self.entries()).unwrap_or_else(|_| "[]".to_owned())
    }

    /// Adds the page being left, dropping identical consecutive entries.
    pub fn push(&mut self, entry: HistoryEntry) {
        if entry.path.trim().is_empty() {
            return;
        }
        if let Some(same) = self
            .entries
            .last_mut()
            .filter(|last| last.path == entry.path)
        {
            if !entry.label.trim().is_empty() {
                same.label = entry.label;
            }
            return;
        }
        self.entries.push(entry);
        if self.entries.len() > Self::CAP {
            let excess = self.entries.len() - Self::CAP;
            self.entries.drain(0..excess);
        }
    }

    /// Records the page being left under its own path and visible label.
    pub fn visit(&mut self, path: &str, label: &str) {
        if path.trim().is_empty() {
            return;
        }
        self.push(HistoryEntry::new(path, label));
    }

    /// Pops the destination Back should open next.
    pub fn back(&mut self) -> Option<HistoryEntry> {
        self.entries.pop()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn last(&self) -> Option<&HistoryEntry> {
        self.entries.last()
    }
}

/// Icon reference into the console sprite.
#[component]
fn Icon(name: &'static str) -> Element {
    let href = format!("#i-{name}");
    rsx! {
        svg { class: "icon", use { href: "{href}" } }
    }
}

/// Header search entry point: the mockup's `#searchOrb`, a disclosure over the sheet.
///
/// The button is a disclosure, not a launcher: `aria-expanded` reports whether the sheet
/// is showing and `aria-controls` names the dialog it opens, so the control states what it
/// owns instead of only drawing a magnifier. It stays in the header at every width — a
/// phone has no sidebar to fall back on, so this is the only search entry point there.
#[component]
pub fn SearchOrb(open: bool, on_open: EventHandler<()>) -> Element {
    rsx! {
        button {
            id: "searchOrb",
            class: "icon-btn search-btn",
            r#type: "button",
            aria_label: "Search. Press slash or Control K",
            aria_expanded: if open { "true" } else { "false" },
            aria_controls: "searchSheet",
            title: "Search  ( / )",
            "data-search-open": "true",
            onclick: move |_| on_open.call(()),
            Icon { name: "search" }
        }
    }
}

/// One full-width nav row; badges read the counts map instead of the row set.
///
/// Rows stay anchors so the sidebar navigates without the hydration script; the active
/// row carries `aria-current` and the `active` class the stylesheet keys off.
#[component]
fn NavItem(entry: NavEntry, count: usize, active: bool) -> Element {
    let class = if active {
        "nav-item active"
    } else {
        "nav-item"
    };
    let badge_kind = entry.badge_kind.clone().unwrap_or_default();
    rsx! {
        a {
            class: "{class}",
            href: "{entry.path}",
            "data-swap-kind": "{badge_kind}",
            "data-swap-label": "{entry.label}",
            aria_current: if active { "page" } else { "false" },
            Icon { name: entry.icon }
            span { "{entry.label}" }
            if entry.badge_kind.is_some() && count > 0 {
                span { class: "nav-badge", "data-count": "{badge_kind}", "{count}" }
            }
        }
    }
}

/// One compact grid tile for the `Grid` sidebar layout.
#[component]
fn NavTile(entry: NavEntry, count: usize, active: bool) -> Element {
    let class = if active {
        "nav-card active"
    } else {
        "nav-card"
    };
    let badge_kind = entry.badge_kind.clone().unwrap_or_default();
    let title = entry.label.clone();
    rsx! {
        a {
            class: "{class}",
            href: "{entry.path}",
            title: "{title}",
            "data-swap-kind": "{badge_kind}",
            "data-swap-label": "{entry.label}",
            "data-nav-card": "true",
            aria_current: if active { "page" } else { "false" },
            Icon { name: entry.icon }
            span { class: "nc-l", "{entry.label}" }
            if entry.badge_kind.is_some() && count > 0 {
                span { class: "nav-badge", "data-count": "{badge_kind}", "{count}" }
            }
        }
    }
}

/// Up to two initials from the connected context, for the footer avatar.
///
/// The console has no signed-in person, so the avatar names the cluster instead: segments
/// split on any non-alphanumeric character ("prod-east-1" -> "PE").
fn initials(context: &str) -> String {
    let mut out = String::new();
    for segment in context.split(|c: char| !c.is_alphanumeric()) {
        if let Some(first) = segment.chars().next() {
            out.extend(first.to_uppercase());
            if out.chars().count() == 2 {
                break;
            }
        }
    }
    out
}

/// Inputs for the shell frame.
#[derive(Props, Clone, PartialEq, Debug)]
pub struct AppShellProps {
    pub counts: Counts,
    pub active_path: String,
    pub cluster: String,
    pub connection: Connection,
    /// Resource kinds the sidebar shows; the curated catalogue when the host passes none.
    #[props(default)]
    pub kinds: Option<Vec<CatalogueKind>>,
    /// Rows the current page payload already holds; the Resources scope indexes them.
    #[props(default)]
    pub resources: Vec<search_sheet::Resource>,
    /// Opens the settings pane; the shell owns whether it is showing.
    #[props(default)]
    pub on_settings: Option<EventHandler<()>>,
    /// Settings loaded from persistence; defaults when none were saved.
    #[props(default)]
    pub initial_settings: Option<Settings>,
    /// The platform appearance, used when the preference is `System`.
    #[props(default = Appearance::Dark)]
    pub system: Appearance,
    /// Layout loaded from persistence; Tree-grid by default.
    #[props(default)]
    pub initial_nav_layout: NavLayout,
    /// Back history loaded from persistence; empty on a fresh visit.
    #[props(default)]
    pub initial_history: Vec<HistoryEntry>,
    /// Called with the full settings object after any settings change, so the host persists it.
    #[props(default)]
    pub on_settings_change: Option<EventHandler<Settings>>,
    /// Called with the selected sidebar layout after a change, so the host persists it.
    #[props(default)]
    pub on_nav_layout_change: Option<EventHandler<NavLayout>>,
    /// Called with the remaining stack whenever navigation changes it.
    #[props(default)]
    pub on_history_change: Option<EventHandler<Vec<HistoryEntry>>>,
    /// Opens a destination programmatically; Back uses it with the popped path.
    #[props(default)]
    pub on_navigate: Option<EventHandler<String>>,
    /// Closes Settings and enters the overview board's customize mode.
    #[props(default)]
    pub on_overview_customize: Option<EventHandler<()>>,
    /// Log/terminal dock, rendered as a sibling of `#page-body` so hydration's
    /// `#page-body` innerHTML copy never duplicates it.
    pub dock: Element,
    pub children: Element,
}

/// The shell frame: fixed sidebar and topbar around the routed page body.
#[allow(non_snake_case)]
pub fn AppShell(props: AppShellProps) -> Element {
    let AppShellProps {
        counts,
        active_path,
        cluster,
        connection,
        resources,
        children,
        dock,
        ..
    } = props;
    let kinds = props.kinds.unwrap_or_else(|| CATALOGUE.to_vec());
    let groups: Vec<NavGroup> = build_nav(&kinds, VIEWS);
    let (section_label, current_label, current_entries) =
        match entry_for_path(&groups, &active_path) {
            Some((group, entry)) => (
                group.title.to_owned(),
                entry.label.clone(),
                group
                    .sidebar_entries()
                    .map(|item| {
                        (
                            item.label.clone(),
                            item.path.clone(),
                            item.path == active_path,
                        )
                    })
                    .collect::<Vec<_>>(),
            ),
            None => (
                "Cluster".to_owned(),
                "Overview".to_owned(),
                vec![(
                    "Overview".to_owned(),
                    "/overview".to_owned(),
                    active_path == "/overview" || active_path == "/",
                )],
            ),
        };
    let crumb_sections: Vec<(String, String, bool)> = groups
        .iter()
        .filter_map(|group| {
            group.sidebar_entries().next().map(|first| {
                (
                    group.title.to_owned(),
                    first.path.clone(),
                    group.title == section_label,
                )
            })
        })
        .collect();

    let mut history = use_signal(|| NavigationHistory::from_entries(props.initial_history.clone()));
    let persist_history = props.on_history_change;
    let navigate = props.on_navigate;
    let current_path = active_path.clone();
    let current_history_label = current_label.clone();
    let leave_path = current_path.clone();
    let leave_label = current_history_label.clone();
    let record_leave = EventHandler::new(move |_: ()| {
        history.write().visit(&leave_path, &leave_label);
        if let Some(handler) = persist_history {
            handler.call(history.read().entries().to_vec());
        }
    });
    let record_visit = EventHandler::new(move |destination: String| {
        if destination == current_path {
            return;
        }
        record_leave.call(());
    });
    let back_entry = history.read().last().cloned();
    let back_label = match &back_entry {
        Some(entry) => format!("Back to {}", entry.label),
        None => "Back".to_owned(),
    };
    let back_title = match &back_entry {
        Some(entry) => format!("Back to {} (Alt+←)", entry.label),
        None => "Back (Alt+←)".to_owned(),
    };
    let back_disabled = back_entry.is_none();
    let on_back = EventHandler::new(move |_: ()| {
        let Some(entry) = history.write().back() else {
            return;
        };
        if let Some(handler) = persist_history {
            handler.call(history.read().entries().to_vec());
        }
        if let Some(handler) = navigate {
            handler.call(entry.path);
        }
    });

    let notify_settings = props.on_settings;
    let mut settings_open = use_signal(|| false);
    let open_settings = EventHandler::new(move |_: ()| {
        settings_open.set(true);
        if let Some(handler) = notify_settings {
            handler.call(());
        }
    });
    let close_settings = EventHandler::new(move |_: ()| settings_open.set(false));
    let mut settings = use_signal(|| props.initial_settings.clone().unwrap_or_default());
    let system = props.system;
    let persist_settings = props.on_settings_change;
    let commit_settings = EventHandler::new(move |next: Settings| {
        settings.set(next.clone());
        if let Some(handler) = persist_settings {
            handler.call(next);
        }
    });
    let on_theme = EventHandler::new(move |id: String| {
        let mut next = settings.read().clone();
        next.set_theme(&id);
        commit_settings.call(next);
    });
    let on_preference = EventHandler::new(move |preference: crate::settings::Preference| {
        let mut next = settings.read().clone();
        next.preference = preference;
        commit_settings.call(next);
    });
    let on_default_range = EventHandler::new(move |range: Range| {
        set_preferred_range(range);
        let mut next = settings.read().clone();
        next.set_default_range(range);
        commit_settings.call(next);
    });
    let resolved_appearance = settings.read().appearance(system);
    let (flip_label, flip_target) = match resolved_appearance {
        Appearance::Dark => ("Switch to light mode", Preference::Light),
        Appearance::Light => ("Switch to dark mode", Preference::Dark),
    };
    let on_theme_flip = EventHandler::new(move |_: ()| {
        let mut next = settings.read().clone();
        next.preference = flip_target;
        commit_settings.call(next);
    });
    let on_density = EventHandler::new(move |density: crate::settings::Density| {
        let mut next = settings.read().clone();
        next.density = density;
        commit_settings.call(next);
    });
    let on_add_kubeconfig = EventHandler::new(move |path: String| {
        let mut next = settings.read().clone();
        next.add_kubeconfig(&path);
        commit_settings.call(next);
    });
    let on_remove_kubeconfig = EventHandler::new(move |path: String| {
        let mut next = settings.read().clone();
        next.remove_kubeconfig(&path);
        commit_settings.call(next);
    });
    let mut import_text = use_signal(String::new);
    let mut import_error = use_signal(|| None::<String>);
    let on_import_text = EventHandler::new(move |text: String| import_text.set(text));
    let on_import = EventHandler::new(move |_: ()| {
        let text = import_text.read().clone();
        match parse_zed_theme(&text) {
            Ok(theme) => {
                let mut next = settings.read().clone();
                next.use_theme(theme);
                commit_settings.call(next);
                import_error.set(None);
            }
            Err(error) => import_error.set(Some(error.message())),
        }
    });

    let mut nav_layout = use_signal(|| props.initial_nav_layout);
    let persist_layout = props.on_nav_layout_change;
    let on_nav_layout = EventHandler::new(move |layout: NavLayout| {
        nav_layout.set(layout);
        if let Some(handler) = persist_layout {
            handler.call(layout);
        }
    });
    let on_namespace = EventHandler::new(move |namespace: Option<String>| {
        set_namespace_filter(namespace);
    });
    let overview_customize = props.on_overview_customize;
    let on_overview_customize = EventHandler::new(move |_: ()| {
        close_settings.call(());
        record_visit.call("/overview".to_owned());
        if let Some(handler) = overview_customize {
            handler.call(());
        }
    });
    let popup_settings = settings();
    let mut menu_themes: Vec<Theme> = builtin_themes();
    for chosen in [
        popup_settings.theme_for(Appearance::Light),
        popup_settings.theme_for(Appearance::Dark),
    ] {
        if !menu_themes.iter().any(|theme| theme.id == chosen.id) {
            menu_themes.push(chosen);
        }
    }
    menu_themes.sort_by(|left, right| left.name.cmp(&right.name));
    let light_themes: Vec<Theme> = menu_themes
        .iter()
        .filter(|theme| theme.appearance == Appearance::Light)
        .cloned()
        .collect();
    let dark_themes: Vec<Theme> = menu_themes
        .iter()
        .filter(|theme| theme.appearance == Appearance::Dark)
        .cloned()
        .collect();
    let active_light = popup_settings.theme_for(Appearance::Light);
    let active_dark = popup_settings.theme_for(Appearance::Dark);
    let appearance_note = match popup_settings.preference {
        Preference::System => "Follows your device. Pick a theme for each.".to_owned(),
        Preference::Light => "Always light.".to_owned(),
        Preference::Dark => "Always dark.".to_owned(),
    };
    let selected_namespace = namespace_filter();
    let mut namespaces: Vec<String> = resources
        .iter()
        .map(|resource| resource.namespace.trim())
        .filter(|namespace| !namespace.is_empty())
        .map(str::to_owned)
        .collect();
    namespaces.sort();
    namespaces.dedup();
    if let Some(namespace) = &selected_namespace {
        if !namespaces.contains(namespace) {
            namespaces.push(namespace.clone());
            namespaces.sort();
        }
    }
    let layout = nav_layout();

    // The sheet indexes the shell's own destinations, so it is built from the same nav tree
    // the sidebar renders: one catalogue, one search index.
    let mut sheet = use_signal(|| {
        search_sheet::Sheet::new(search_sheet::targets(&groups, &resources, &cluster))
    });
    // Closing on a route change means mirroring the route into a signal an effect can watch;
    // props are not reactive, and the sheet must not outlive the page that opened it.
    let mut route = use_signal(|| active_path.clone());
    if *route.peek() != active_path {
        route.set(active_path.clone());
    }
    use_effect(move || {
        let _ = route.read();
        if sheet.peek().is_open() {
            sheet.write().close();
        }
    });

    let open_search = EventHandler::new(move |_: ()| sheet.write().open());
    let close_search = EventHandler::new(move |_: ()| sheet.write().close());
    let clear_search = EventHandler::new(move |_: ()| sheet.write().clear_query());
    // The orb reports the sheet's state, so the header re-renders with it: one signal drives
    // `aria-expanded` on the button and `aria-hidden` on the dialog, and they cannot drift.
    let search_open = sheet.read().is_open();
    let on_input = EventHandler::new(move |text: String| {
        sheet.write().type_query(&text);
        // The debounce is a timer, not a guess: the committed query is the text the field
        // holds when the timer fires, and a newer keystroke makes this run a no-op.
        spawn(async move {
            let script = format!(
                "new Promise((done) => setTimeout(done, {}))",
                search_sheet::DEBOUNCE_MS
            );
            let _ = dioxus::document::eval(&script).await;
            sheet.write().commit_if(&text);
        });
    });
    let on_scope = EventHandler::new(move |scope: Scope| sheet.write().set_scope(scope));
    let key_path = active_path.clone();
    let on_key = EventHandler::new(move |key: SheetKey| {
        let pressed = sheet.write().press(key);
        if let Some(row) = pressed {
            run_row(row, sheet, &key_path, Some(record_visit));
        }
    });
    let accept_path = active_path.clone();
    let on_accept = EventHandler::new(move |row: search_sheet::Row| {
        run_row(row, sheet, &accept_path, Some(record_visit));
    });

    let sheet_view = {
        let state = sheet.read();
        let props = SearchSheetProps {
            open: state.is_open(),
            query: state.draft().to_owned(),
            active_id: state.active_id().unwrap_or_default(),
            chips: state.chips(),
            groups: state.groups(),
            empty: state.empty_state().map(str::to_owned),
            on_input,
            on_scope,
            on_key,
            on_accept,
            on_clear: clear_search,
            on_close: close_search,
        };
        drop(state);
        rsx! { SearchSheet { ..props } }
    };

    let settings_view = rsx! {
        SettingsSheet {
            open: settings_open(),
            settings: settings(),
            system,
            themes: builtin_themes(),
            import_text: import_text(),
            import_error: import_error(),
            namespaces: namespaces.clone(),
            namespace: selected_namespace.clone(),
            nav_layout: layout,
            on_theme,
            on_preference,
            on_density,
            on_import_text,
            on_import,
            on_add_kubeconfig,
            on_remove_kubeconfig,
            on_namespace: Some(on_namespace),
            on_nav_layout: Some(on_nav_layout),
            on_range: Some(on_default_range),
            on_overview_customize: Some(on_overview_customize),
            on_close: close_settings,
        }
    };

    rsx! {
        ThemeScope { settings: settings(), system,
        div { class: "app",
            aside { class: "sidebar",
                div { class: "brand",
                    span { class: "brand-mark", Icon { name: "kite" } }
                    span { class: "brand-word", "Open" strong { "Kite" } }
                }
                button {
                    id: "clusterBtn",
                    class: "cluster-btn",
                    r#type: "button",
                    aria_haspopup: "menu",
                    aria_controls: "clusterMenu",
                    aria_label: "Switch cluster",
                    title: "Cluster and connection status",
                    "data-menu-trigger": "clusterMenu",
                    span { class: "status-line", span { class: "dot {connection.tone()}" } }
                    span { class: "cluster-text",
                        span { id: "clusterName", "{cluster}" }
                        small { id: "clusterMeta", "{connection.label()}" }
                    }
                    Icon { name: "chevron" }
                }
                div { class: "nav-controls", id: "navControls", "data-od-id": "menu-controls",
                    "data-history-path": "{active_path}",
                    "data-history-label": "{current_label}",
                    div { class: "seg-icons", role: "group", "aria-label": "Menu layout",
                        button {
                            class: "seg-ic",
                            r#type: "button",
                            "data-layout": "tree",
                            "aria-pressed": if layout == NavLayout::Nested { "true" } else { "false" },
                            "aria-label": "Tree layout",
                            title: "Tree",
                            onclick: move |_| on_nav_layout.call(NavLayout::Nested),
                            Icon { name: "tree" }
                        }
                        button {
                            class: "seg-ic",
                            r#type: "button",
                            "data-layout": "grid",
                            "aria-pressed": if layout == NavLayout::Grid { "true" } else { "false" },
                            "aria-label": "Tree-grid layout",
                            title: "Tree-grid",
                            onclick: move |_| on_nav_layout.call(NavLayout::Grid),
                            Icon { name: "treegrid" }
                        }
                    }
                }
                nav { class: "nav", aria_label: "Resource navigation",
                    for group in groups.iter() {
                        div { class: "nav-section", key: "{group.title}", "data-nav-group": "{group.title}",
                            button { class: "nav-group", r#type: "button", aria_expanded: "true",
                                span { "{group.title}" }
                                Icon { name: "chevron" }
                            }
                            if layout == NavLayout::Grid {
                                div { class: "nav-cards",
                                    for entry in group.sidebar_entries() {
                                        NavTile {
                                            key: "{entry.path}",
                                            entry: entry.clone(),
                                            count: entry.badge_kind.as_deref().map(|kind| counts.get(kind)).unwrap_or(0),
                                            active: entry.path == active_path,
                                        }
                                    }
                                }
                            } else {
                                div { class: "nav-items",
                                    for entry in group.sidebar_entries() {
                                        NavItem {
                                            key: "{entry.path}",
                                            entry: entry.clone(),
                                            count: entry.badge_kind.as_deref().map(|kind| counts.get(kind)).unwrap_or(0),
                                            active: entry.path == active_path,
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "sidebar-footer",
                    div { class: "foot-row",
                        button { class: "profile-btn", r#type: "button", aria_label: "Cluster context",
                            span { class: "avatar sm", "{initials(&cluster)}" }
                            span { class: "profile-text",
                                b { "{cluster}" }
                                small { "kube context" }
                            }
                            svg { class: "icon up", use { href: "#i-chevron" } }
                        }
                        button {
                            class: "icon-btn",
                            r#type: "button",
                            aria_label: "Settings",
                            "data-action": "settings",
                            onclick: move |_| open_settings.call(()),
                            Icon { name: "settings" }
                        }
                    }
                    div { class: "foot-meta",
                        span { class: "version", "{version_label()}" }
                        span { class: "status-line",
                            span { class: "dot {connection.tone()}" }
                            span { "{connection.label()}" }
                        }
                    }
                }
                // Mobile drawer grip: the rail slides on X, so the drag affordance is a
                // bar at its edge. Decorative for AT — Escape and the scrim button are
                // the keyboard paths out — and `touch-action:none` in the sheet keeps a
                // touch drag from scrolling the rail instead.
                div { class: "menu-handle", "aria-hidden": "true",
                    span { class: "mh-bar" }
                }
            }
            button { class: "sidebar-backdrop", r#type: "button", aria_label: "Close navigation" }
            main { class: "main",
                header { class: "topbar",
                    button {
                        class: "icon-btn menu-toggle",
                        r#type: "button",
                        aria_label: "Toggle navigation",
                        aria_haspopup: "true",
                        Icon { name: "menu" }
                    }
                    button {
                        id: "navBack",
                        class: "icon-btn nav-back",
                        r#type: "button",
                        hidden: back_disabled,
                        disabled: back_disabled,
                        aria_label: "{back_label}",
                        title: "{back_title}",
                        "data-back-path": back_entry.as_ref().map(|entry| entry.path.clone()).unwrap_or_default(),
                        onclick: move |_| on_back.call(()),
                        Icon { name: "arrow" }
                    }
                    div { class: "breadcrumbs", id: "breadcrumbs",
                        button {
                            id: "crumbCluster",
                            class: if section_label == "Cluster" { "crumb-cluster active" } else { "crumb-cluster" },
                            r#type: "button",
                            aria_haspopup: "menu",
                            aria_controls: "clusterMenu",
                            aria_label: "Open cluster overview for {cluster}",
                            title: "Cluster overview for {cluster}",
                            "data-menu-trigger": "clusterMenu",
                            span { class: "dot {connection.tone()}" }
                            span { id: "crumbClusterName", "{cluster}" }
                            svg { class: "icon dd", "aria-hidden": "true", use { href: "#i-chevron" } }
                        }
                        span { class: "crumb-trail", id: "crumbTrail",
                            svg { class: "icon sep", "aria-hidden": "true", use { href: "#i-chevron" } }
                            button {
                                id: "crumbSectionBtn",
                                class: "crumb-btn",
                                r#type: "button",
                                aria_haspopup: "menu",
                                aria_controls: "crumbMenu",
                                aria_label: "Switch category",
                                title: "Switch category",
                                "data-menu-trigger": "crumbMenu",
                                span { id: "crumbSection", "{section_label}" }
                                svg { class: "icon dd", "aria-hidden": "true", use { href: "#i-chevron" } }
                            }
                            svg { class: "icon sep", "aria-hidden": "true", use { href: "#i-chevron" } }
                            button {
                                id: "crumbCurrentBtn",
                                class: "crumb-btn",
                                r#type: "button",
                                aria_haspopup: "menu",
                                aria_controls: "crumbMenu",
                                aria_label: "Switch resource",
                                title: "Switch resource",
                                "data-menu-trigger": "crumbMenu",
                                span { class: "current", id: "crumbCurrent", "{current_label}" }
                                svg { class: "icon dd", "aria-hidden": "true", use { href: "#i-chevron" } }
                            }
                        }
                    }
                    div { class: "topbar-actions",
                        NsPill {
                            namespaces,
                            selected: selected_namespace,
                            on_namespace,
                        }
                        div { class: "theme-split topbar-extra", role: "group", "aria-label": "Theme",
                            button {
                                id: "themeFlip",
                                class: "icon-btn theme-toggle theme-flip",
                                r#type: "button",
                                "data-theme-flip": "true",
                                aria_label: "{flip_label}",
                                title: "{flip_label}",
                                onclick: move |_| on_theme_flip.call(()),
                                svg { class: "icon moon", "aria-hidden": "true", use { href: "#i-moon" } }
                                svg { class: "icon sun", "aria-hidden": "true", use { href: "#i-sun" } }
                            }
                            button {
                                id: "themeToggle",
                                class: "icon-btn theme-more",
                                r#type: "button",
                                "data-theme-toggle": "true",
                                aria_haspopup: "dialog",
                                aria_controls: "themeMenu",
                                aria_label: "Choose a theme",
                                title: "Choose a theme",
                                "data-menu-trigger": "themeMenu",
                                Icon { name: "chevron" }
                            }
                        }
                        SearchOrb { open: search_open, on_open: open_search }
                        button {
                            class: "icon-btn dock-toggle",
                            r#type: "button",
                            aria_label: "Logs and terminal",
                            "data-action": "dock",
                            onclick: move |_| {
                                crate::dock_target::DOCK_REQUEST.signal()
                                    .set(crate::dock_target::DOCK_REQUEST() + 1);
                            },
                            Icon { name: "terminal" }
                        }
                        button {
                            class: "icon-btn topbar-extra",
                            r#type: "button",
                            aria_label: "Settings",
                            "data-action": "settings",
                            onclick: move |_| open_settings.call(()),
                            Icon { name: "settings" }
                        }
                    }
                }
                div { id: "page-body", class: "page-body", {children} }
                {dock}
            }
            nav { class: "bottom-nav", aria_label: "Mobile navigation",
                div { class: "bottom-tabs",
                    a { class: tab_class(is_workloads(&active_path), ""), href: "/table",
                        Icon { name: "workloads" }
                        span { "Workloads" }
                    }
                    // The second tab is the dock switch, not a route: tapping it opens the
                    // dock and tapping it again minimises, which is the only close a phone has.
                    button {
                        class: tab_class(crate::dock_target::DOCK_OPEN(), ""),
                        r#type: "button",
                        aria_pressed: "{crate::dock_target::DOCK_OPEN()}",
                        "data-action": "dock-tab",
                        onclick: move |_| {
                            crate::dock_target::DOCK_REQUEST.signal()
                                .set(crate::dock_target::DOCK_REQUEST() + 1);
                        },
                        Icon { name: "dock" }
                        span { "Console" }
                    }
                }
            }
            {sheet_view}
            {settings_view}
            button {
                class: "menu-scrim",
                r#type: "button",
                "aria-label": "Close cluster menu",
                "data-menu-scrim": "clusterMenu",
                hidden: true,
            }
            div {
                id: "clusterMenu",
                class: "menu-pop cluster-menu",
                role: "menu",
                "aria-label": "Clusters",
                "data-menu-pop": "clusterBtn",
                hidden: true,
                div { class: "cm-search",
                    label { class: "search-field",
                        Icon { name: "search" }
                        input {
                            r#type: "search",
                            id: "clusterSearch",
                            "data-cluster-search": "",
                            placeholder: "Search clusters…",
                            "aria-label": "Search clusters",
                            "autocomplete": "off",
                        }
                    }
                }
                div { class: "cm-list",
                    div { class: "menu-group", "Current context" }
                    button {
                        class: "cm-item",
                        r#type: "button",
                        role: "menuitemradio",
                        "aria-checked": "true",
                        "data-cluster": "{cluster}",
                        "data-cluster-filter": "{cluster} {connection.label()}",
                        "data-menu-close": "",
                        span { class: "dot {connection.tone()}" }
                        span { class: "cm-text",
                            b { "{cluster}" }
                            small { "{connection.label()}" }
                        }
                        Icon { name: "check" }
                    }
                    p { class: "muted-note cm-empty", "data-cluster-empty": "", hidden: true }
                }
                div { class: "cm-foot",
                    a {
                        class: "cm-act",
                        href: "/overview",
                        "data-menu-close": "overview",
                        Icon { name: "cluster" }
                        span { "Open cluster overview" }
                    }
                    button {
                        class: "cm-act",
                        r#type: "button",
                        "data-menu-close": "",
                        onclick: move |_| open_settings.call(()),
                        Icon { name: "settings" }
                        span { "Manage kubeconfig paths…" }
                    }
                }
            }
            button {
                class: "menu-scrim",
                r#type: "button",
                "aria-label": "Close theme menu",
                "data-menu-scrim": "themeMenu",
                hidden: true,
            }
            div {
                id: "themeMenu",
                class: "menu-pop theme-menu",
                role: "dialog",
                "aria-label": "Appearance",
                "data-menu-pop": "themeToggle",
                hidden: true,
                div { class: "tm-head",
                    b { "Appearance" }
                    small { "{appearance_note}" }
                }
                div { class: "seg tm-seg", role: "group", "aria-label": "Mode",
                    for (option, mode_icon) in [
                        (Preference::System, "dock"),
                        (Preference::Light, "sun"),
                        (Preference::Dark, "moon"),
                    ] {
                        button {
                            key: "{option.as_str()}",
                            r#type: "button",
                            "data-tm-mode": "{option.as_str()}",
                            "aria-pressed": if popup_settings.preference == option { "true" } else { "false" },
                            onclick: move |_| on_preference.call(option),
                            Icon { name: mode_icon }
                            span { "{option.label()}" }
                        }
                    }
                }
                div { class: "tm-cols", "data-mode": "{popup_settings.preference.as_str()}",
                    if popup_settings.preference != Preference::Dark {
                        section { class: "tm-col", "data-variant": "light", role: "radiogroup", "aria-label": "Light themes",
                            h5 { "Light"
                                if resolved_appearance == Appearance::Light {
                                    span { class: "tm-live", "in use" }
                                }
                            }
                            for theme in light_themes.iter() {
                                button {
                                    key: "light-{theme.id}",
                                    class: "tm-row",
                                    r#type: "button",
                                    role: "radio",
                                    "aria-checked": if theme.id == active_light.id { "true" } else { "false" },
                                    "data-tm-pal": "{theme.id}",
                                    "data-tm-variant": "light",
                                    onclick: {
                                        let id = theme.id.clone();
                                        move |_| on_theme.call(id.clone())
                                    },
                                    span { class: "tm-sw", "aria-hidden": "true",
                                        for color in palette(theme) {
                                            i { style: "background:{color}" }
                                        }
                                    }
                                    span { class: "tm-name", "{theme.name}" }
                                    span { class: "tm-tick", "aria-hidden": "true" }
                                }
                            }
                        }
                    }
                    if popup_settings.preference != Preference::Light {
                        section { class: "tm-col", "data-variant": "dark", role: "radiogroup", "aria-label": "Dark themes",
                            h5 { "Dark"
                                if resolved_appearance == Appearance::Dark {
                                    span { class: "tm-live", "in use" }
                                }
                            }
                            for theme in dark_themes.iter() {
                                button {
                                    key: "dark-{theme.id}",
                                    class: "tm-row",
                                    r#type: "button",
                                    role: "radio",
                                    "aria-checked": if theme.id == active_dark.id { "true" } else { "false" },
                                    "data-tm-pal": "{theme.id}",
                                    "data-tm-variant": "dark",
                                    onclick: {
                                        let id = theme.id.clone();
                                        move |_| on_theme.call(id.clone())
                                    },
                                    span { class: "tm-sw", "aria-hidden": "true",
                                        for color in palette(theme) {
                                            i { style: "background:{color}" }
                                        }
                                    }
                                    span { class: "tm-name", "{theme.name}" }
                                    span { class: "tm-tick", "aria-hidden": "true" }
                                }
                            }
                        }
                    }
                }
            }
            button {
                class: "menu-scrim",
                r#type: "button",
                "aria-label": "Close breadcrumb menu",
                "data-menu-scrim": "crumbMenu",
                hidden: true,
            }
            nav {
                id: "crumbMenu",
                class: "menu-pop crumb-menu",
                role: "menu",
                "aria-label": "Breadcrumb options",
                "data-menu-pop": "crumbSectionBtn",
                hidden: true,
                div { class: "menu-group", "Category" }
                for (title, path, current) in crumb_sections.iter() {
                    a {
                        key: "section-{title}",
                        class: "rm-item",
                        href: "{path}",
                        role: "menuitemradio",
                        "aria-checked": if *current { "true" } else { "false" },
                        "data-crumb-section": "{title}",
                        "data-menu-close": "",
                        span { class: "rm-text", "{title}" }
                        if *current {
                            Icon { name: "check" }
                        }
                    }
                }
                div { class: "menu-group", "{section_label}" }
                for (label, path, current) in current_entries.iter() {
                    a {
                        key: "current-{label}",
                        class: "rm-item",
                        href: "{path}",
                        role: "menuitemradio",
                        "aria-checked": if *current { "true" } else { "false" },
                        "data-crumb-current": "{label}",
                        "data-menu-close": "",
                        span { class: "rm-text", "{label}" }
                        if *current {
                            Icon { name: "check" }
                        }
                    }
                }
            }
            // Route anchors are full document loads. The shell script clicks this hidden
            // bridge when one is followed so Rust records the page being left and owns
            // the only write to the persisted nav history.
            button {
                id: "navHistoryBridge",
                r#type: "button",
                hidden: true,
                tabindex: "-1",
                "aria-hidden": "true",
                onclick: move |_| record_leave.call(()),
            }
        }
        }
    }
}

/// Global namespace filter in the topbar: the mockup's `#nsPill` and `#nsMenu`.
///
/// The pill is the header surface for the same `NAMESPACE_FILTER` the table chips and
/// the settings sheet use. Options are the namespaces on this page's rows (plus a
/// selected namespace that survived a route change), so every choice is one the current
/// list can act on. The menu script owns open/place/dismiss and the search filter;
/// picking a row writes the shared signal, which rerenders the list pages.
#[component]
fn NsPill(
    namespaces: Vec<String>,
    selected: Option<String>,
    on_namespace: EventHandler<Option<String>>,
) -> Element {
    let active = selected.is_some();
    let count = namespaces.len();
    let label = selected.clone().unwrap_or_else(|| "Namespaces".to_owned());
    let aria_label = match &selected {
        Some(namespace) => format!("Namespace filter: {namespace}. Change"),
        None => format!("Namespace filter: all {count} namespaces. Change"),
    };
    let title = match &selected {
        Some(namespace) => format!("Namespaces: {namespace}"),
        None => "Filter by namespace".to_owned(),
    };
    let pill_class = if active { "ns-pill active" } else { "ns-pill" };
    let menu_count = if active {
        format!("1 of {count} selected")
    } else {
        "All namespaces".to_owned()
    };
    let items: Vec<(String, bool)> = namespaces
        .iter()
        .map(|namespace| {
            (
                namespace.clone(),
                selected.as_deref() == Some(namespace.as_str()),
            )
        })
        .collect();
    let empty = items.is_empty();
    rsx! {
        div { class: "{pill_class}", id: "nsPill", "data-od-id": "ns-filter",
            button {
                id: "nsPillBtn",
                r#type: "button",
                "aria-haspopup": "menu",
                "aria-controls": "nsMenu",
                "aria-label": "{aria_label}",
                title: "{title}",
                "data-menu-trigger": "nsMenu",
                svg { class: "icon", "aria-hidden": "true", use { href: "#i-filter" } }
                span { id: "nsPillText", "{label}" }
                span { id: "nsPillBadge",
                    if active {
                        span { class: "cnt on sel-count", "1" }
                    } else {
                        span { class: "all-badge",
                            span { class: "ab-word", "All" }
                            span { class: "cnt", "{count}" }
                        }
                    }
                }
                svg { class: "icon dd", "aria-hidden": "true", use { href: "#i-chevron" } }
            }
            button {
                id: "nsPillClear",
                r#type: "button",
                "aria-label": "Clear namespace filter",
                title: "Clear namespace filter",
                hidden: !active,
                onclick: move |_| on_namespace.call(None),
                svg { class: "icon", "aria-hidden": "true", use { href: "#i-close" } }
            }
        }
        button {
            class: "menu-scrim",
            r#type: "button",
            "aria-label": "Close menu",
            "data-menu-scrim": "nsMenu",
            hidden: true,
        }
        nav {
            id: "nsMenu",
            class: "menu-pop ns-menu",
            role: "menu",
            "aria-label": "Namespaces",
            "data-menu-pop": "nsPillBtn",
            hidden: true,
            div { class: "nsm-head",
                label { class: "search-field",
                    svg { class: "icon", "aria-hidden": "true", use { href: "#i-search" } }
                    input {
                        r#type: "search",
                        id: "nsmSearch",
                        "data-ns-search": "",
                        placeholder: "Search namespaces…",
                        "aria-label": "Search namespaces",
                        "autocomplete": "off",
                    }
                }
            }
            div { class: "nsm-actions",
                span { class: "nsm-count", id: "nsmCount", "{menu_count}" }
                button {
                    class: "x-mini",
                    r#type: "button",
                    "data-nsnone": "",
                    "aria-label": "Clear selection",
                    title: "Clear selection",
                    onclick: move |_| on_namespace.call(None),
                    svg { class: "icon", "aria-hidden": "true", use { href: "#i-close" } }
                }
            }
            div { class: "nsm-list", id: "nsmList", role: "menu", "aria-label": "Namespaces",
                for (namespace, is_selected) in items {
                    button {
                        key: "{namespace}",
                        r#type: "button",
                        class: "rm-item nf-item",
                        role: "menuitemcheckbox",
                        "aria-checked": if is_selected { "true" } else { "false" },
                        "data-nsm": "{namespace}",
                        onclick: move |_| {
                            let next = if is_selected {
                                None
                            } else {
                                Some(namespace.clone())
                            };
                            on_namespace.call(next);
                        },
                        span { class: "nf-box", "aria-hidden": "true" }
                        span { class: "rm-text", "{namespace}" }
                    }
                }
                p {
                    class: "muted-note nsm-empty",
                    "data-ns-empty": "",
                    hidden: !empty,
                    "No namespaces on this page"
                }
            }
            div { class: "nsm-foot", "Applies to every page" }
        }
    }
}

/// Runs one accepted row: closes the sheet first, then selects the object or takes the route.
fn run_row(
    row: search_sheet::Row,
    mut sheet: Signal<search_sheet::Sheet>,
    current: &str,
    on_visit: Option<EventHandler<String>>,
) {
    sheet.write().close();
    match row.act() {
        search_sheet::Act::Reload => open_target(search_sheet::RELOAD),
        search_sheet::Act::Navigate { href } => {
            if let Some(handler) = on_visit {
                handler.call(page_of(&href).to_owned());
            }
            open_target(&href);
        }
        search_sheet::Act::Inspect {
            href,
            namespace,
            name,
        } => {
            if let Some(handler) = on_visit {
                handler.call(page_of(&href).to_owned());
            }
            inspect_object(&href, current, &namespace, &name);
        }
    }
}

/// Opens the object a resource row names through the table's own row click.
///
/// The click is what selects the row and hands the inspector its identity, so a resource
/// row never opens a drawer of its own. When the row is not in this page's table (or is
/// virtualised off screen) the shell lands on the row's page with [`select_href`], and the
/// table there selects it on arrival.
fn inspect_object(href: &str, current: &str, namespace: &str, name: &str) {
    let script = inspect_script(href, current, namespace, name);
    spawn(async move {
        let _ = dioxus::document::eval(&script).await;
    });
}

/// The script [`inspect_object`] evaluates: select the row here, or land where it lives.
fn inspect_script(href: &str, current: &str, namespace: &str, name: &str) -> String {
    let landing = select_href(href, namespace, name).replace('\'', "%27");
    if page_of(href) != page_of(current) {
        return format!("window.location.assign('{landing}')");
    }
    format!(
        "(() => {{ const root = document.getElementById('{root}') || document; \
         const row = root.querySelector('{selector}'); \
         if (row) {{ row.focus(); row.click(); \
         requestAnimationFrame(() => row.focus()); }} \
         else {{ window.location.assign('{landing}'); }} }})()",
        root = crate::search_sheet_view::LIVE_ROOT_ID,
        selector = row_selector(namespace, name),
    )
}

/// Selector for the table row showing `namespace`/`name`, the click a sheet row stands for.
pub fn row_selector(namespace: &str, name: &str) -> String {
    format!(
        "tbody tr[data-name=\"{}\"][data-namespace=\"{}\"]",
        attr_value(name),
        attr_value(namespace)
    )
}

/// Attribute-safe spelling of a cell value: a selector has to survive a quote in a name.
fn attr_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The path part of a route: everything before the query or fragment.
pub fn page_of(href: &str) -> &str {
    href.split(['?', '#']).next().unwrap_or(href)
}

/// `href` plus the `select` parameter naming the row to open on arrival.
pub fn select_href(href: &str, namespace: &str, name: &str) -> String {
    let object = if namespace.is_empty() {
        name.to_owned()
    } else {
        format!("{namespace}/{name}")
    };
    let glue = if href.contains('?') { '&' } else { '?' };
    format!("{href}{glue}select={object}")
}

/// Runs a sheet row: the refresh action reloads, every other href is a route.
///
/// A server-rendered console has no client cache to invalidate, so reloading the document
/// is what re-reads the cluster.
fn open_target(href: &str) {
    if href == search_sheet::RELOAD {
        spawn(async move {
            let _ = dioxus::document::eval("window.location.reload()").await;
        });
        return;
    }
    navigate(href);
}

/// Navigates the document to `href`.
///
/// The console's routes are plain paths served by the same host, so a location assignment is
/// the whole navigation: no client router to thread through the shell.
fn navigate(href: &str) {
    let script = format!("window.location.assign('{}')", href.replace('\'', "%27"));
    spawn(async move {
        let _ = dioxus::document::eval(&script).await;
    });
}

/// True on the views the Workloads tab stands for.
fn is_workloads(active_path: &str) -> bool {
    active_path == "/table" || active_path.starts_with("/workloads")
}

/// Class for one mobile tab: `bottom-tab` plus `active` when it names the current view.
fn tab_class(active: bool, extra: &str) -> String {
    if active {
        format!("bottom-tab active{extra}")
    } else {
        format!("bottom-tab{extra}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_open_view_tab_is_active() {
        assert_eq!(tab_class(true, ""), "bottom-tab active");
        assert_eq!(tab_class(false, ""), "bottom-tab");
        assert!(is_workloads("/workloads/pods"));
        assert!(is_workloads("/table"));
        assert!(!is_workloads("/overview"));
        assert!(!is_workloads("/cluster/events"));
    }

    #[test]
    fn counts_read_missing_kinds_as_zero() {
        let counts = Counts::new().with("pods", 12);
        assert_eq!(counts.get("pods"), 12);
        assert_eq!(counts.get("secrets"), 0);
    }

    #[test]
    fn connection_states_carry_a_tone() {
        assert_eq!(Connection::Live.tone(), "ok");
        assert_eq!(Connection::Offline.label(), "Disconnected");
    }

    #[test]
    fn nav_layout_defaults_to_tree_grid_and_reads_legacy_names() {
        assert_eq!(NavLayout::default(), NavLayout::Grid);
        assert_eq!(NavLayout::default().label(), "Tree-grid");
        assert_eq!(NavLayout::Nested.label(), "Tree");
        assert_eq!(NavLayout::from_stored("tree"), NavLayout::Nested);
        assert_eq!(NavLayout::from_stored("grid"), NavLayout::Grid);
        assert_eq!(NavLayout::from_stored("tree-grid"), NavLayout::Grid);
        assert_eq!(NavLayout::from_stored("nested"), NavLayout::Nested);
        assert_eq!(NavLayout::from_stored("retired"), NavLayout::Grid);
    }

    #[test]
    fn history_caps_at_twenty_five_and_folds_the_current_page() {
        let mut history = NavigationHistory::default();
        for index in 0..30 {
            history.visit(&format!("/p{index}"), &format!("Page {index}"));
        }
        assert_eq!(history.len(), NavigationHistory::CAP);
        assert_eq!(history.entries().first().unwrap().path, "/p5");
        let last = history.last().cloned().unwrap();
        history.visit(&last.path, "Renamed");
        assert_eq!(history.len(), NavigationHistory::CAP);
        assert_eq!(history.last().unwrap().label, "Renamed");
        history.visit("  ", "Ignored");
        assert_eq!(history.len(), NavigationHistory::CAP);
    }

    #[test]
    fn history_pops_destinations_until_empty() {
        let mut history = NavigationHistory::default();
        history.visit("/overview", "Overview");
        history.visit("/workloads/pods", "Pods");
        assert_eq!(history.len(), 2);
        assert_eq!(history.back().unwrap().path, "/workloads/pods");
        assert_eq!(history.back().unwrap().path, "/overview");
        assert!(history.is_empty());
        assert!(history.back().is_none());
    }

    #[test]
    fn history_stored_roundtrip_and_legacy_fallback_preserve_labels() {
        let mut history = NavigationHistory::default();
        history.visit("/overview", "Overview");
        history.visit("/workloads/pods", "Pods");
        let encoded = history.to_stored();
        let decoded = NavigationHistory::from_stored(&encoded);
        assert_eq!(decoded.entries(), history.entries());
        assert_eq!(decoded.last().unwrap().label, "Pods");

        // Legacy rows without a label (or an empty label) fall back to the path.
        let legacy = NavigationHistory::from_stored(
            r#"[{"path":"/overview"},{"path":"/workloads/pods","label":""}]"#,
        );
        assert_eq!(legacy.len(), 2);
        assert_eq!(legacy.entries()[0].label, "/overview");
        assert_eq!(legacy.entries()[1].label, "/workloads/pods");

        // Garbage storage reads as an empty stack rather than panicking.
        assert!(NavigationHistory::from_stored("not json").is_empty());
        assert!(NavigationHistory::from_stored("[]").is_empty());
    }

    #[test]
    fn a_resource_row_clicks_its_row_instead_of_opening_a_bare_page() {
        let script = inspect_script("/config/configmaps", "/config/configmaps", "prod", "api-0");
        assert!(
            script.contains("getElementById('ok-shell-root')"),
            "the click must not land on the server-rendered table: {script}"
        );
        assert!(
            script
                .contains(r#"querySelector('tbody tr[data-name="api-0"][data-namespace="prod"]')"#),
            "the row is addressed by identity, not by position: {script}"
        );
        assert!(
            script.contains("row.click()"),
            "the selection has to be the row click itself: {script}"
        );
        assert!(
            script.contains("window.location.assign('/config/configmaps?select=prod/api-0')"),
            "a row that is not mounted has to be reached by landing on it: {script}"
        );
    }

    #[test]
    fn a_resource_row_on_another_page_lands_there_selecting_it() {
        let script = inspect_script("/config/configmaps", "/workloads/pods", "prod", "api-0");
        assert_eq!(
            script,
            "window.location.assign('/config/configmaps?select=prod/api-0')"
        );
        assert_eq!(
            page_of("/config/configmaps?select=prod/api-0"),
            "/config/configmaps"
        );
        assert_eq!(page_of("/a#b"), "/a");
        assert_eq!(
            select_href("/network/services?uid=7", "", "kubernetes"),
            "/network/services?uid=7&select=kubernetes"
        );
    }

    #[test]
    fn a_menu_row_is_a_route_and_the_refresh_row_is_a_reload() {
        let menu = search_sheet::Row {
            index: 0,
            id: "sheet-row-0".to_owned(),
            scope: Scope::Menu,
            title: "ConfigMaps".to_owned(),
            detail: "Config · prod".to_owned(),
            namespace: String::new(),
            name: "ConfigMaps".to_owned(),
            href: "/config/configmaps".to_owned(),
        };
        assert_eq!(
            menu.act(),
            search_sheet::Act::Navigate {
                href: "/config/configmaps".to_owned()
            }
        );
        let refresh = search_sheet::Row {
            index: 1,
            href: search_sheet::RELOAD.to_owned(),
            scope: Scope::Actions,
            ..menu
        };
        assert_eq!(refresh.act(), search_sheet::Act::Reload);
    }
}
