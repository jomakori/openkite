//! Console shell: sidebar, nav tree, topbar and the main region the pages render into.

use dioxus::prelude::*;

use crate::menu::PopupMenu;
use crate::nav::{build_nav, entry_for_path, CatalogueKind, NavEntry, NavGroup, CATALOGUE, VIEWS};
use crate::search_sheet::{self, Key as SheetKey, Scope};
use crate::search_sheet_view::{SearchSheet, SearchSheetProps};

/// Per-kind row counts behind the nav badges; filled from the cluster, never guessed.
///
/// Keys are owned because the sidebar shows discovered kinds as well as curated ones, so a
/// count can arrive for a kind that has no `&'static str` spelling in this crate.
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

/// One nav tile; badges read the counts map instead of the row set.
///
/// Tiles stay anchors so the sidebar navigates without the hydration script; the active
/// tile carries `aria-current` and the `active` class the stylesheet keys off.
#[component]
fn NavTile(entry: NavEntry, count: usize, active: bool) -> Element {
    let class = if active {
        "nav-tile active"
    } else {
        "nav-tile"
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
            span { class: "nt-l", "{entry.label}" }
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
    let open_settings = props.on_settings;
    let kinds = props.kinds.unwrap_or_else(|| CATALOGUE.to_vec());
    let groups: Vec<NavGroup> = build_nav(&kinds, VIEWS);
    let trail: Vec<String> = match entry_for_path(&groups, &active_path) {
        Some((group, entry)) => vec![group.title.to_owned(), entry.label.clone()],
        None => vec!["Overview".to_owned()],
    };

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
            run_row(row, sheet, &key_path);
        }
    });
    let accept_path = active_path.clone();
    let on_accept = EventHandler::new(move |row: search_sheet::Row| {
        run_row(row, sheet, &accept_path);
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
            on_close: close_search,
        };
        drop(state);
        rsx! { SearchSheet { ..props } }
    };

    rsx! {
        div { class: "app",
            aside { class: "sidebar",
                div { class: "brand",
                    span { class: "brand-mark", Icon { name: "kite" } }
                    span { class: "brand-word", "Open" strong { "Kite" } }
                }
                button { class: "cluster-btn", r#type: "button", aria_label: "Switch cluster",
                    Icon { name: "cluster" }
                    span { class: "cluster-text", "{cluster}" }
                    Icon { name: "chevron" }
                }
                div { class: "nav-controls", "data-od-id": "nav-controls",
                    PopupMenu {
                        id: "navFilterMenu",
                        label: "Menu categories",
                        trigger: "navFilterBtn",
                        class: "nav-filter-menu",
                        trigger_class: "nav-filter-btn",
                        trigger_text: "All categories",
                        trigger_icon: "#i-chevron",
                        trigger_icon_dd: true,
                        trigger_od_id: "nav-filter",
                        button { class: "rm-item on", r#type: "button", role: "menuitem", "data-nav-group": "",
                            span { "All categories" }
                        }
                        for group in groups.iter() {
                            button {
                                key: "{group.title}",
                                class: "rm-item",
                                r#type: "button",
                                role: "menuitem",
                                "data-nav-group": "{group.title}",
                                span { "{group.title}" }
                                small { "{group.entries.len()}" }
                            }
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
                            div { class: "nav-grid",
                                for entry in group.entries.iter() {
                                    NavTile {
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
                            onclick: move |_| {
                                if let Some(handler) = open_settings {
                                    handler.call(());
                                }
                            },
                            Icon { name: "settings" }
                        }
                    }
                    div { class: "foot-meta",
                        span { class: "version", "v{env!(\"OPENKITE_VERSION\")}" }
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
                        aria_expanded: "false",
                        aria_haspopup: "true",
                        Icon { name: "menu" }
                    }
                    div { class: "breadcrumbs",
                        button { class: "crumb-cluster", r#type: "button", aria_label: "Cluster overview",
                            span { class: "dot {connection.tone()}" }
                            span { "{cluster}" }
                            Icon { name: "chevron" }
                        }
                        span { class: "crumb-trail",
                            for crumb in trail.iter() {
                                Icon { name: "chevron" }
                                span { class: "crumb", "{crumb}" }
                            }
                        }
                    }
                    div { class: "topbar-actions",
                        SearchOrb { open: search_open, on_open: open_search }
                        button {
                            class: "icon-btn",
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
                            class: "icon-btn",
                            r#type: "button",
                            aria_label: "Settings",
                            "data-action": "settings",
                            onclick: move |_| {
                                if let Some(handler) = open_settings {
                                    handler.call(());
                                }
                            },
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
                    // Argo CD Applications are a custom resource now, so the tab is a shortcut
                    // into the kind page the sidebar links to, not a route of their own.
                    a { class: tab_class(active_path == APPLICATIONS_PATH, " argo"), href: APPLICATIONS_PATH,
                        Icon { name: "argo" }
                        span { "Argo CD" }
                    }
                    // The mockup's third tab is the dock switch, not a route: tapping it opens the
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
        }
    }
}

/// Runs one accepted row: closes the sheet first, then selects the object or takes the route.
fn run_row(row: search_sheet::Row, mut sheet: Signal<search_sheet::Sheet>, current: &str) {
    sheet.write().close();
    match row.act() {
        search_sheet::Act::Reload => open_target(search_sheet::RELOAD),
        search_sheet::Act::Navigate { href } => open_target(&href),
        search_sheet::Act::Inspect {
            href,
            namespace,
            name,
        } => inspect_object(&href, current, &namespace, &name),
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

/// True on the views the Workloads tab stands for; every other non-Argo view is Overview.
fn is_workloads(active_path: &str) -> bool {
    active_path == "/table" || active_path.starts_with("/workloads")
}

/// The mobile tab's target: the Argo CD Applications kind page, which the sidebar reaches
/// through the same catalogue path (`nav::entry_path`). A test keeps the two in step.
const APPLICATIONS_PATH: &str = "/custom-resources/applications";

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
        assert_eq!(tab_class(true, " argo"), "bottom-tab active argo");
        assert_eq!(tab_class(false, ""), "bottom-tab");
        assert!(is_workloads("/workloads/pods"));
        assert!(is_workloads("/table"));
        assert!(!is_workloads("/overview"));
        assert!(!is_workloads("/cluster/events"));
        assert!(!is_workloads(APPLICATIONS_PATH));
    }

    #[test]
    fn the_argo_tab_targets_the_applications_kind_page() {
        assert_eq!(
            APPLICATIONS_PATH,
            crate::nav::entry_path("Custom Resources", "applications"),
            "the mobile tab drifted from the sidebar's catalogue path"
        );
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
