//! Console shell: sidebar, nav tree, topbar and the main region the pages render into.

use dioxus::prelude::*;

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
    /// Opens the settings pane; the shell owns whether it is showing.
    #[props(default)]
    pub on_settings: Option<EventHandler<()>>,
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
        children,
        ..
    } = props;
    let open_settings = props.on_settings;
    let kinds = props.kinds.unwrap_or_else(|| CATALOGUE.to_vec());
    let groups: Vec<NavGroup> = build_nav(&kinds, VIEWS);
    let trail: Vec<String> = match entry_for_path(&groups, &active_path) {
        Some((group, entry)) => vec![group.title.to_owned(), entry.label.clone()],
        None => vec!["Overview".to_owned()],
    };

    // The sheet indexes the shell's own destinations, so it is built from the same kinds
    // the sidebar renders: one catalogue, one search index.
    let mut sheet =
        use_signal(|| search_sheet::Sheet::new(search_sheet::targets(&kinds, &cluster)));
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
    let on_key = EventHandler::new(move |key: SheetKey| {
        if let Some(href) = sheet.write().press(key) {
            navigate(&href);
        }
    });
    let on_accept = EventHandler::new(move |href: String| {
        sheet.write().close();
        navigate(&href);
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
                    span { class: "brand-mark", Icon { name: "cluster" } }
                    span { class: "brand-word", "Open" strong { "Kite" } }
                }
                button { class: "cluster-btn", r#type: "button", aria_label: "Switch cluster",
                    Icon { name: "cluster" }
                    span { class: "cluster-text", "{cluster}" }
                    Icon { name: "chevron" }
                }
                nav { class: "nav", aria_label: "Resource navigation",
                    for group in groups.iter() {
                        div { class: "nav-section", key: "{group.title}",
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
                        span { class: "version", "v{env!(\"CARGO_PKG_VERSION\")}" }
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
                        button { class: "icon-btn", r#type: "button", aria_label: "Search",
                            "data-search-open": "true",
                            onclick: move |_| open_search.call(()),
                            Icon { name: "search" }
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
            }
            nav { class: "bottom-nav", aria_label: "Mobile navigation",
                div { class: "bottom-tabs",
                    a { class: tab_class(is_workloads(&active_path), ""), href: "/table",
                        Icon { name: "workloads" }
                        span { "Workloads" }
                    }
                    a { class: tab_class(active_path.starts_with("/argocd"), " argo"), href: "/argocd",
                        Icon { name: "argo" }
                        span { "Argo CD" }
                    }
                    a { class: tab_class(!is_workloads(&active_path) && !active_path.starts_with("/argocd"), ""), href: "/",
                        Icon { name: "dock" }
                        span { "Console" }
                    }
                }
            }
            {sheet_view}
        }
    }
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
        assert!(!is_workloads("/argocd"));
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
}
