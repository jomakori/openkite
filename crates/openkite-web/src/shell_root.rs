//! `ShellRoot`: re-renders the shell chrome (sidebar, nav, topbar, cluster and
//! connection chrome) around the page body.
//!
//! The body is picked from the payload the route embedded, in this order:
//! `#openkite-table` → the live `ResourceTable` page (`crate::table_page`),
//! `#openkite-overview` → the live `Overview` board, otherwise the
//! server-rendered `body_html` the hydration client read out of `#page-body`.
//! A missing or unparseable payload therefore never panics or blanks the page:
//! it just keeps the markup the server sent.

use dioxus::prelude::*;
#[cfg(any(target_arch = "wasm32", test))]
use openkite_ui::inspector::Range;
use openkite_ui::nav::{curated_gvk, kind_path, CATALOGUE};
use openkite_ui::overview_view::encode_query_value;
use openkite_ui::search_sheet::Resource;
#[cfg(any(target_arch = "wasm32", test))]
use openkite_ui::settings::{Density as SettingsDensity, Preference, Theme};
use openkite_ui::shell::select_href;
use openkite_ui::shell::HistoryEntry;
#[cfg(target_arch = "wasm32")]
use openkite_ui::shell::NavigationHistory;
use openkite_ui::{
    apply, namespace_filter, set_namespace_filter, set_preferred_range, AppShell, Appearance,
    BoardAction, CatalogueKind, NavLayout, Outcome, Overview, OverviewData, OverviewLayout,
    Settings,
};

use crate::dock_live::{DockLive, DockTarget};
use crate::table_page::TableView;
use crate::wire::{connection_from_label, to_counts, to_kinds, ShellProps};
use crate::wire_overview::{OverviewLayoutWire, OverviewPageWire};
use crate::wire_table::TablePageWire;

// Only the wasm32 persistence functions below touch `localStorage`; the native
// fallbacks are no-ops, so this constant is wasm32-only to avoid a dead_code
// warning on the native (server) build.
#[cfg(target_arch = "wasm32")]
const OVERVIEW_LAYOUT_KEY: &str = "openkite.overview.layout";
#[cfg(any(target_arch = "wasm32", test))]
const SETTINGS_KEY: &str = "openkite.settings";
#[cfg(any(target_arch = "wasm32", test))]
const NAV_LAYOUT_KEY: &str = "openkite-navlayout";
#[cfg(any(target_arch = "wasm32", test))]
const LEGACY_NAV_LAYOUT_KEY: &str = "openkite.navlayout";
#[cfg(any(target_arch = "wasm32", test))]
const HISTORY_KEY: &str = "openkite-navhistory";

/// Inputs for [`ShellRoot`]: the shell chrome props, the server-rendered page
/// body (the fallback), and the raw `#openkite-table` / `#openkite-overview` JSON
/// texts if the hydration client found those script tags.
#[derive(Props, Clone, PartialEq)]
pub struct ShellRootProps {
    pub props: ShellProps,
    pub body_html: String,
    pub overview_json: Option<String>,
    /// The pods table payload; `None` on every route that renders a static body.
    #[props(default)]
    pub table_json: Option<String>,
}

/// Wraps the dashboard body in a live `AppShell`. When `overview_json` parses
/// into an [`OverviewPageWire`], the body is the live `Overview` board, seeded
/// from that payload and then overridden by any saved `localStorage` layout;
/// any parse failure, or no payload at all, falls back to `body_html`
/// rendered as opaque markup, exactly as before this slice.
#[allow(non_snake_case)]
pub fn ShellRoot(props: ShellRootProps) -> Element {
    let ShellRootProps {
        props,
        body_html,
        overview_json,
        table_json,
    } = props;
    let counts = to_counts(&props.counts);
    let kinds = to_kinds(&props.kinds);
    let connection = connection_from_label(&props.connection);

    let table = table_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<TablePageWire>(json).ok());

    let parsed = overview_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<OverviewPageWire>(json).ok());
    let data: Option<OverviewData> = parsed
        .as_ref()
        .map(|wire| OverviewData::from(wire.data.clone()));
    let seed_layout: OverviewLayoutWire = parsed
        .map(|wire| wire.layout)
        .unwrap_or_else(default_layout_wire);

    let mut layout = use_signal(move || {
        let mut selected =
            load_persisted_layout().unwrap_or_else(|| OverviewLayout::from(seed_layout));
        if overview_customize_requested() {
            selected.editing = true;
        }
        selected
    });
    #[cfg(target_arch = "wasm32")]
    use_effect(move || clear_overview_customize_query());
    #[cfg(target_arch = "wasm32")]
    let mut namespace_from_url = use_signal(|| false);
    #[cfg(target_arch = "wasm32")]
    use_effect(move || {
        if namespace_from_url() {
            return;
        }
        namespace_from_url.set(true);
        apply_namespace_query();
    });
    #[cfg(target_arch = "wasm32")]
    let mut namespace_sync_ready = use_signal(|| false);
    #[cfg(target_arch = "wasm32")]
    use_effect(move || {
        let selected = namespace_filter();
        if !namespace_sync_ready() {
            namespace_sync_ready.set(true);
            return;
        }
        sync_namespace_query(selected.as_deref());
    });

    let selected_namespaces: Vec<String> = namespace_filter().into_iter().collect();
    let served_kinds = kinds.clone();
    let on_action = use_callback(move |action: BoardAction| {
        let outcome = apply(&mut layout.write(), action);
        match outcome {
            Outcome::None => persist_layout(&layout.read()),
            Outcome::Navigate(path) => {
                if let Some(destination) = board_goto_path(&served_kinds, &path) {
                    navigate_to(&destination);
                }
            }
            Outcome::OpenKind(key) => {
                if let Some(path) = kind_path_for(&served_kinds, key) {
                    navigate_to(&path);
                }
            }
            Outcome::OpenFiltered {
                kind,
                filter,
                label,
            } => {
                let selected = namespace_filter();
                if let Some(path) =
                    filtered_kind_path(&served_kinds, kind, &filter, &label, selected.as_deref())
                {
                    navigate_to(&path);
                }
            }
            Outcome::ClearNamespaces => clear_namespaces(),
        }
    });

    // The table payload wins over the overview payload, and over `body_html`: a route
    // never carries both, and a route with neither keeps the server's markup.
    let group = table.as_ref().and_then(|table| {
        table.group.clone().or_else(|| {
            kinds
                .iter()
                .find(|kind| kind.key == table.kind)
                .map(|kind| kind.group.to_string())
        })
    });
    // The search sheet indexes the rows this page already holds; no page, no rows.
    let resources: Vec<Resource> = table
        .as_ref()
        .map(|table| {
            table
                .rows
                .iter()
                .map(|row| {
                    Resource::new(
                        &table.label,
                        row.namespace.as_deref().unwrap_or_default(),
                        &row.name,
                        &props.active_path,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let table_body = table.map(|table| {
        let rows = table.rows();
        let state = table.state();
        #[cfg(target_arch = "wasm32")]
        let mut state = state;
        #[cfg(target_arch = "wasm32")]
        apply_table_query(&table.kind, &mut state);
        let permissions = table.permissions();
        rsx! {
            TableView {
                kind: table.kind.clone(),
                label: table.label.clone(),
                group: group.clone(),
                cluster: table.cluster.clone(),
                degraded: table.degraded.clone(),
                rows,
                state,
                permissions,
                targets: table.targets.clone(),
                events: table.events.clone(),
                summary: table.summary.clone(),
            }
        }
    });

    let body = match table_body {
        Some(body) => body,
        None => match data {
            Some(data) => rsx! {
                Overview {
                    layout: layout.read().clone(),
                    data,
                    namespaces: selected_namespaces,
                    on_action,
                }
            },
            None => rsx! {
                div { dangerous_inner_html: "{body_html}" }
            },
        },
    };

    let dock_target = DockTarget {
        cluster: props.cluster.clone(),
        namespace: String::new(),
        pod: String::new(),
    };

    let initial_settings = load_persisted_settings().unwrap_or_default();
    #[cfg(target_arch = "wasm32")]
    let initial_range = initial_settings.default_range;
    let system = system_appearance();
    let initial_nav_layout = load_persisted_nav_layout();
    let initial_history = load_persisted_history();
    #[cfg(target_arch = "wasm32")]
    use_effect(move || set_preferred_range(initial_range));
    let on_settings_change = EventHandler::new(move |next: Settings| {
        set_preferred_range(next.default_range);
        persist_settings(&next);
    });
    let on_nav_layout_change = EventHandler::new(move |next: NavLayout| persist_nav_layout(next));
    let on_history_change =
        EventHandler::new(move |next: Vec<HistoryEntry>| persist_history(&next));
    let on_navigate = EventHandler::new(move |path: String| navigate_to(&path));
    let overview_active = props.active_path == "/overview" || props.active_path == "/";
    let on_overview_customize = EventHandler::new(move |_: ()| {
        if overview_active {
            if !layout.peek().editing {
                apply(&mut layout.write(), BoardAction::ToggleEdit);
            }
            return;
        }
        navigate_to("/overview?customize=1");
    });

    rsx! {
        AppShell {
            counts,
            active_path: props.active_path.clone(),
            kinds: Some(kinds),
            resources,
            cluster: props.cluster.clone(),
            connection,
            initial_settings: Some(initial_settings),
            system,
            initial_nav_layout,
            initial_history,
            on_settings_change: Some(on_settings_change),
            on_nav_layout_change: Some(on_nav_layout_change),
            on_history_change: Some(on_history_change),
            on_navigate: Some(on_navigate),
            on_overview_customize: Some(on_overview_customize),
            dock: rsx! {
                DockLive { target: dock_target }
            },
            children: body,
        }
    }
}

/// Translates an overview attention tile into the table filter its destination
/// page and column should carry. `restarts:<n>` comes from the board threshold.
fn board_filter(kind: &str, filter: &str) -> Option<(&'static str, String)> {
    match kind {
        "pods" => match filter {
            "failing" => Some(("status", "CrashLoopBackOff|Failed".to_owned())),
            "pending" => Some(("status", "Pending|ContainerCreating".to_owned())),
            "problems-all" => Some((
                "status",
                "Pending|ContainerCreating|CrashLoopBackOff|Failed".to_owned(),
            )),
            _ => filter
                .strip_prefix("restarts:")
                .and_then(|threshold| threshold.parse::<u32>().ok())
                .filter(|threshold| *threshold > 0)
                .map(|threshold| ("restarts", format!(">={threshold}"))),
        },
        "deployments" if filter == "degraded" => Some(("ready", "degraded".to_owned())),
        "nodes" if filter == "not-ready" => Some(("status", "not-ready".to_owned())),
        "events" if filter.eq_ignore_ascii_case("Warning") => Some(("type", "Warning".to_owned())),
        _ => None,
    }
}

/// Destination for an attention tile: served kind path, its predicate, the
/// tile label and the current namespace scope when the kind is namespaced.
fn filtered_kind_path(
    kinds: &[CatalogueKind],
    kind: &str,
    filter: &str,
    label: &str,
    namespace: Option<&str>,
) -> Option<String> {
    let base = kind_path_for(kinds, kind)?;
    let (column, expression) = board_filter(kind, filter)?;
    let predicate = format!("{column}:{expression}");
    let mut query = vec![
        format!("filter={}", encode_query_value(&predicate)),
        format!("flabel={}", encode_query_value(label)),
    ];
    if matches!(kind, "pods" | "deployments" | "events") {
        if let Some(namespace) = namespace.filter(|value| !value.is_empty()) {
            query.push(format!("namespace={}", encode_query_value(namespace)));
        }
    }
    Some(format!("{base}?{}", query.join("&")))
}

/// Curated route for `key`, only when the host serves it; unserved kinds are a no-op.
fn kind_path_for(kinds: &[CatalogueKind], key: &str) -> Option<String> {
    if kinds.iter().any(|kind| kind.key.as_ref() == key) {
        kind_path(key)
    } else {
        None
    }
}

fn default_layout_wire() -> OverviewLayoutWire {
    OverviewLayoutWire::from(&OverviewLayout::default())
}

/// Every `localStorage` access is guarded: no `window`, a thrown error, or
/// unparseable JSON all fall back to defaults silently, never panicking.
#[cfg(target_arch = "wasm32")]
fn load_persisted_layout() -> Option<OverviewLayout> {
    let window = web_sys::window()?;
    let storage = window.local_storage().ok().flatten()?;
    let raw = storage.get_item(OVERVIEW_LAYOUT_KEY).ok().flatten()?;
    let wire: OverviewLayoutWire = serde_json::from_str(&raw).ok()?;
    Some(OverviewLayout::from(wire))
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_layout() -> Option<OverviewLayout> {
    None
}

/// Persists `layout` under [`OVERVIEW_LAYOUT_KEY`], forcing `editing` false
/// first — Customize is not a persisted mode. Every failure path (no
/// `window`, storage denied, serialization error) is a silent no-op.
#[cfg(target_arch = "wasm32")]
fn persist_layout(layout: &OverviewLayout) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    let mut wire = OverviewLayoutWire::from(layout);
    wire.editing = false;
    let Ok(json) = serde_json::to_string(&wire) else {
        return;
    };
    let _ = storage.set_item(OVERVIEW_LAYOUT_KEY, &json);
}

#[cfg(not(target_arch = "wasm32"))]
fn persist_layout(_layout: &OverviewLayout) {}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(serde::Serialize, serde::Deserialize)]
struct SettingsWire {
    preference: String,
    theme_light: String,
    theme_dark: String,
    density: String,
    #[serde(default)]
    imported: Option<Theme>,
    #[serde(default)]
    default_range: Option<String>,
}

#[cfg(any(target_arch = "wasm32", test))]
impl SettingsWire {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            preference: settings.preference.as_str().to_owned(),
            theme_light: settings.theme_light.clone(),
            theme_dark: settings.theme_dark.clone(),
            density: settings.density.as_str().to_owned(),
            imported: settings.imported.clone(),
            default_range: Some(settings.default_range.id().to_owned()),
        }
    }

    fn into_settings(self) -> Settings {
        let mut settings = Settings::default();
        settings.preference = match self.preference.as_str() {
            "light" => Preference::Light,
            "dark" => Preference::Dark,
            "system" => Preference::System,
            _ => settings.preference,
        };
        if !self.theme_light.is_empty() {
            settings.theme_light = self.theme_light;
        }
        if !self.theme_dark.is_empty() {
            settings.theme_dark = self.theme_dark;
        }
        settings.density = match self.density.as_str() {
            "compact" => SettingsDensity::Compact,
            "comfortable" => SettingsDensity::Comfortable,
            _ => settings.density,
        };
        settings.imported = self.imported;
        if let Some(range) = self.default_range.as_deref().and_then(Range::from_id) {
            settings.default_range = range;
        }
        settings
    }
}

#[cfg(target_arch = "wasm32")]
fn load_persisted_settings() -> Option<Settings> {
    let window = web_sys::window()?;
    let storage = window.local_storage().ok().flatten()?;
    let raw = storage.get_item(SETTINGS_KEY).ok().flatten()?;
    let wire: SettingsWire = serde_json::from_str(&raw).ok()?;
    Some(wire.into_settings())
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_settings() -> Option<Settings> {
    None
}

#[cfg(target_arch = "wasm32")]
fn persist_settings(settings: &Settings) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    let Ok(json) = serde_json::to_string(&SettingsWire::from_settings(settings)) else {
        return;
    };
    let _ = storage.set_item(SETTINGS_KEY, &json);
}

#[cfg(not(target_arch = "wasm32"))]
fn persist_settings(_settings: &Settings) {}

#[cfg(any(target_arch = "wasm32", test))]
fn stored_nav_layout(primary: Option<String>, legacy: Option<String>) -> NavLayout {
    primary
        .or(legacy)
        .map(|raw| NavLayout::from_stored(&raw))
        .unwrap_or_default()
}

#[cfg(target_arch = "wasm32")]
fn load_persisted_nav_layout() -> NavLayout {
    let Some(window) = web_sys::window() else {
        return NavLayout::default();
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return NavLayout::default();
    };
    let primary = storage.get_item(NAV_LAYOUT_KEY).ok().flatten();
    let legacy = storage.get_item(LEGACY_NAV_LAYOUT_KEY).ok().flatten();
    stored_nav_layout(primary, legacy)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_nav_layout() -> NavLayout {
    NavLayout::default()
}

#[cfg(target_arch = "wasm32")]
fn persist_nav_layout(layout: NavLayout) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    let _ = storage.set_item(NAV_LAYOUT_KEY, layout.as_str());
}

#[cfg(not(target_arch = "wasm32"))]
fn persist_nav_layout(_layout: NavLayout) {}

#[cfg(target_arch = "wasm32")]
fn load_persisted_history() -> Vec<HistoryEntry> {
    let Some(window) = web_sys::window() else {
        return Vec::new();
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return Vec::new();
    };
    let Some(raw) = storage.get_item(HISTORY_KEY).ok().flatten() else {
        return Vec::new();
    };
    NavigationHistory::from_stored(&raw).entries().to_vec()
}

#[cfg(not(target_arch = "wasm32"))]
fn load_persisted_history() -> Vec<HistoryEntry> {
    Vec::new()
}

#[cfg(target_arch = "wasm32")]
fn persist_history(entries: &[HistoryEntry]) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    let _ = storage.set_item(
        HISTORY_KEY,
        &NavigationHistory::from_entries(entries.iter().cloned()).to_stored(),
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn persist_history(_entries: &[HistoryEntry]) {}

#[cfg(target_arch = "wasm32")]
fn overview_customize_requested_from(search: &str) -> bool {
    search
        .trim_start_matches('?')
        .split('&')
        .any(|pair| pair == "customize=1" || pair == "customize=overview")
}

fn overview_customize_requested() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(window) = web_sys::window() else {
            return false;
        };
        let Ok(search) = window.location().search() else {
            return false;
        };
        return overview_customize_requested_from(&search);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

#[cfg(target_arch = "wasm32")]
fn clear_overview_customize_query() {
    replace_query(|search| {
        let kept: Vec<&str> = search
            .trim_start_matches('?')
            .split('&')
            .filter(|pair| !pair.is_empty() && !pair.starts_with("customize="))
            .collect();
        if kept.is_empty() {
            String::new()
        } else {
            format!("?{}", kept.join("&"))
        }
    });
}

/// The curated kind key a board object id uses: events name lower-case singular
/// kinds (`pod`), while table ids may already use the key or its served kind.
fn curated_key_for_object_kind(kind: &str) -> Option<String> {
    CATALOGUE.iter().find_map(|entry| {
        let key = entry.key.as_ref();
        let matches = key.eq_ignore_ascii_case(kind)
            || curated_gvk(key).is_some_and(|(_, served)| served.eq_ignore_ascii_case(kind));
        matches.then(|| key.to_owned())
    })
}

/// Resolves the board's `Goto` value to an in-app URL. Board object rows emit
/// `kind/namespace/name` (or `kind/name` for cluster-scoped kinds); those are
/// not routes, so they become the served kind's table plus `?select=`.
fn board_goto_path(kinds: &[CatalogueKind], target: &str) -> Option<String> {
    if target.starts_with('/') {
        return (!target.starts_with("//")).then(|| target.to_owned());
    }
    let mut parts = target.splitn(3, '/');
    let kind = parts.next()?;
    let key = curated_key_for_object_kind(kind)?;
    let path = kind_path_for(kinds, &key)?;
    match parts.collect::<Vec<_>>().as_slice() {
        [name] if !name.is_empty() && !name.contains('/') => Some(select_href(&path, "", name)),
        [namespace, name] if !namespace.is_empty() && !name.is_empty() && !name.contains('/') => {
            Some(select_href(&path, namespace, name))
        }
        _ => None,
    }
}

/// Clears the shared namespace selection and the URL that carries it.
fn clear_namespaces() {
    set_namespace_filter(None);
    clear_namespace_query();
}

/// Reads a percent-encoded query value without panicking on malformed input.
#[cfg(any(target_arch = "wasm32", test))]
fn decode_query_value(value: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        if bytes[index] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[index]);
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(target_arch = "wasm32", test))]
fn raw_query_value(search: &str, key: &str) -> Option<String> {
    search.trim_start_matches('?').split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        (name == key && !value.is_empty()).then(|| decode_query_value(value))
    })
}

/// Reads the `filter` + `flabel` pair an attention tile puts on its destination
/// URL. The filter expression is `column:value`; the label is only the chip text.
#[cfg(any(target_arch = "wasm32", test))]
fn table_query_filter(search: &str) -> Option<(String, String, Option<String>)> {
    let raw = raw_query_value(search, "filter")?;
    let (column, expression) = openkite_ui::table::parse_filter_expression(&raw)?;
    let label = raw_query_value(search, "flabel");
    Some((column, expression, label))
}

/// Applies the destination filter to the table the page mounts. Event type
/// filters stay in the event segment, so they do not also render a generic chip.
#[cfg(any(target_arch = "wasm32", test))]
fn apply_table_filter(kind: &str, state: &mut openkite_ui::TableState, search: &str) -> bool {
    let Some((column, expression, label)) = table_query_filter(search) else {
        return false;
    };
    state.set_filter(&column, &expression);
    state.filter_label = (!(kind == "events" && column == "type"))
        .then_some(label)
        .flatten();
    true
}

#[cfg(target_arch = "wasm32")]
fn apply_table_query(kind: &str, state: &mut openkite_ui::TableState) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(search) = window.location().search() else {
        return;
    };
    apply_table_filter(kind, state, &search);
}

#[cfg(any(target_arch = "wasm32", test))]
fn namespace_query_value(search: &str) -> Option<String> {
    raw_query_value(search, "namespace")
}

#[cfg(any(target_arch = "wasm32", test))]
fn query_with_namespace(search: &str, namespace: Option<&str>) -> String {
    let kept: Vec<&str> = search
        .trim_start_matches('?')
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("namespace"))
        .collect();
    let mut query = kept.join("&");
    if let Some(namespace) = namespace.filter(|value| !value.is_empty()) {
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str("namespace=");
        query.push_str(&encode_query_value(namespace));
    }
    if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    }
}

#[cfg(target_arch = "wasm32")]
fn apply_namespace_query() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(search) = window.location().search() else {
        return;
    };
    if let Some(namespace) = namespace_query_value(&search) {
        if namespace_filter().as_deref() != Some(namespace.as_str()) {
            set_namespace_filter(Some(namespace));
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn sync_namespace_query(namespace: Option<&str>) {
    replace_query(|search| query_with_namespace(search, namespace));
}

#[cfg(target_arch = "wasm32")]
fn clear_namespace_query() {
    replace_query(|search| query_with_namespace(search, None));
}

#[cfg(target_arch = "wasm32")]
fn replace_query(build: impl FnOnce(&str) -> String) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let location = window.location();
    let (Ok(path), Ok(search)) = (location.pathname(), location.search()) else {
        return;
    };
    let next = build(&search);
    if next == search {
        return;
    }
    let url = format!("{path}{next}");
    // `History` is not a web-sys feature here, so call replaceState through the
    // window object without pulling in a new Cargo feature.
    use wasm_bindgen::{JsCast, JsValue};
    let Ok(history) = js_sys::Reflect::get(&window, &JsValue::from_str("history")) else {
        return;
    };
    let Ok(replace) = js_sys::Reflect::get(&history, &JsValue::from_str("replaceState")) else {
        return;
    };
    let Ok(replace) = replace.dyn_into::<js_sys::Function>() else {
        return;
    };
    let _ = replace.call3(
        &history,
        &JsValue::NULL,
        &JsValue::from_str(""),
        &JsValue::from_str(&url),
    );
}

#[cfg(not(target_arch = "wasm32"))]
fn clear_namespace_query() {}

#[cfg(target_arch = "wasm32")]
fn system_appearance() -> Appearance {
    let Some(window) = web_sys::window() else {
        return Appearance::Dark;
    };
    match window
        .match_media("(prefers-color-scheme: dark)")
        .ok()
        .flatten()
    {
        Some(query) if query.matches() => Appearance::Dark,
        Some(_) => Appearance::Light,
        None => Appearance::Dark,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn system_appearance() -> Appearance {
    Appearance::Dark
}

#[cfg(target_arch = "wasm32")]
fn navigate_to(path: &str) {
    if let Some(window) = web_sys::window() {
        let _ = window.location().set_href(path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn navigate_to(_path: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn open_kind_resolves_only_served_curated_kinds() {
        assert_eq!(kind_path("pods").as_deref(), Some("/workloads/pods"));
        assert_eq!(
            kind_path("applications").as_deref(),
            Some("/custom-resources/applications")
        );
        assert_eq!(kind_path("events").as_deref(), Some("/events"));
        assert_eq!(
            kind_path_for(openkite_ui::CATALOGUE, "pods").as_deref(),
            Some("/workloads/pods")
        );
        for key in [
            "failing",
            "pending",
            "restarts",
            "problems-all",
            "degraded",
            "warnings",
            "gadgets",
        ] {
            assert_eq!(kind_path(key), None, "{key}");
            assert_eq!(kind_path_for(openkite_ui::CATALOGUE, key), None, "{key}");
        }
        assert_eq!(kind_path_for(&[], "pods"), None, "unserved kind is a no-op");
    }

    #[test]
    fn shell_html_has_no_other_or_attention_key_hrefs() {
        let data = openkite_ui::OverviewData::default();
        let layout = openkite_ui::OverviewLayout::default();
        let wire = crate::wire_overview::overview_page(&data, &layout);
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: String::new(),
                overview_json: Some(serde_json::to_string(&wire).unwrap()),
                table_json: None,
            },
        );
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(!html.contains("/other/"), "{html}");
        for key in [
            "failing",
            "pending",
            "restarts",
            "problems-all",
            "degraded",
            "warnings",
            "nodes",
        ] {
            assert!(!html.contains(&format!("href=\"/{key}\"")), "{key}: {html}");
        }
        assert!(html.contains("href=\"/workloads/pods\""), "{html}");
    }

    fn props() -> ShellProps {
        let mut counts = BTreeMap::new();
        counts.insert("pods".to_owned(), 3);
        ShellProps {
            counts,
            kinds: crate::wire::kinds(openkite_ui::CATALOGUE),
            active_path: "/workloads/pods".to_owned(),
            cluster: "prod-east".to_owned(),
            connection: "live".to_owned(),
        }
    }

    #[test]
    fn shell_root_wraps_the_body_html_untouched_with_no_overview_payload() {
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: "<div class=\"page-body-stub\">page</div>".to_owned(),
                overview_json: None,
                table_json: None,
            },
        );
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("page-body-stub"));
        assert!(html.contains("sidebar"));
        assert!(html.contains("prod-east"));
    }

    #[test]
    fn shell_root_falls_back_to_body_html_on_unparseable_overview_json() {
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: "<div class=\"page-body-stub\">page</div>".to_owned(),
                overview_json: Some("not json".to_owned()),
                table_json: None,
            },
        );
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("page-body-stub"));
    }

    #[test]
    fn shell_root_renders_the_live_overview_board_when_the_payload_parses() {
        let data = openkite_ui::OverviewData::default();
        let layout = openkite_ui::OverviewLayout::default();
        let wire = crate::wire_overview::overview_page(&data, &layout);
        let overview_json = serde_json::to_string(&wire).unwrap();
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: "<div class=\"page-body-stub\">page</div>".to_owned(),
                overview_json: Some(overview_json),
                table_json: None,
            },
        );
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(!html.contains("page-body-stub"));
        assert!(html.contains("ovCustomize"));
    }

    fn table_json() -> String {
        let rows = vec![
            openkite_ui::Row::new("uid-a", "api-0")
                .with_namespace("prod")
                .with_cell("status", "Running"),
            openkite_ui::Row::new("uid-b", "web-1")
                .with_namespace("prod")
                .with_cell("status", "Pending"),
        ];
        let wire = crate::wire_table::table_page(
            "pods",
            "Pods",
            "prod-east",
            &rows,
            &openkite_ui::Sort::default(),
            &openkite_ui::Permissions::allow_all(),
            None,
            Vec::new(),
            true,
        );
        serde_json::to_string(&wire).expect("table payload serializes")
    }

    fn render_shell(table_json: Option<String>) -> String {
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: "<div class=\"page-body-stub\">page</div>".to_owned(),
                overview_json: None,
                table_json,
            },
        );
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    fn ids(html: &str) -> Vec<String> {
        html.match_indices(" id=\"")
            .map(|(idx, _)| {
                let rest = &html[idx + " id=\"".len()..];
                rest[..rest.find('"').expect("id attribute must close")].to_owned()
            })
            .collect()
    }

    #[test]
    fn shell_root_renders_the_live_table_when_the_payload_parses() {
        let html = render_shell(Some(table_json()));
        assert!(!html.contains("page-body-stub"));
        assert!(
            html.contains("api-0"),
            "live rows must come from the payload"
        );
        assert!(
            html.contains("class=\"bulk-bar\"") || html.contains("th-sort"),
            "live table must be mounted"
        );
        assert!(
            html.contains(r#"data-name="api-0" data-namespace="prod""#),
            "the row must carry the identity a sheet row dispatches on: {html}"
        );
        assert!(
            html.contains("inspectorScrim"),
            "the live page owns the inspector"
        );
    }

    #[test]
    fn shell_root_falls_back_to_body_html_when_the_table_payload_is_unparseable() {
        let html = render_shell(Some("not json".to_owned()));
        assert!(html.contains("page-body-stub"));
        assert!(!html.contains("inspectorScrim"));
    }

    #[test]
    fn board_goto_paths_resolve_object_rows_to_served_kind_tables() {
        let kinds = openkite_ui::CATALOGUE;
        assert_eq!(
            board_goto_path(kinds, "pod/prod/api-2").as_deref(),
            Some("/workloads/pods?select=prod/api-2")
        );
        assert_eq!(
            board_goto_path(kinds, "deployment/prod/web").as_deref(),
            Some("/workloads/deployments?select=prod/web")
        );
        assert_eq!(
            board_goto_path(kinds, "node/node-1").as_deref(),
            Some("/cluster/nodes?select=node-1")
        );
        assert_eq!(
            board_goto_path(kinds, "namespace/prod").as_deref(),
            Some("/cluster/namespaces?select=prod")
        );
        assert_eq!(
            board_goto_path(kinds, "/workloads/pods?namespace=prod").as_deref(),
            Some("/workloads/pods?namespace=prod")
        );
        assert_eq!(board_goto_path(kinds, "//evil.example/x"), None);
        assert_eq!(board_goto_path(kinds, "gadget/prod/x"), None);
        assert_eq!(board_goto_path(kinds, "pod/prod/api-2/extra"), None);
        assert_eq!(board_goto_path(kinds, "pod/"), None);
        assert_eq!(
            board_goto_path(&[], "pod/prod/api-2"),
            None,
            "unserved kind must not navigate"
        );
    }

    #[test]
    fn namespace_query_round_trips_and_clears_only_the_namespace_param() {
        assert_eq!(
            namespace_query_value("?namespace=prod").as_deref(),
            Some("prod")
        );
        assert_eq!(
            namespace_query_value("?select=prod%2Fapi-0&namespace=team%20a").as_deref(),
            Some("team a")
        );
        assert_eq!(namespace_query_value("?namespace="), None);
        assert_eq!(namespace_query_value("?select=prod%2Fapi-0"), None);
        assert_eq!(
            query_with_namespace("?select=prod%2Fapi-0", Some("prod")),
            "?select=prod%2Fapi-0&namespace=prod"
        );
        assert_eq!(
            query_with_namespace("?namespace=prod&select=prod%2Fapi-0", Some("team a")),
            "?select=prod%2Fapi-0&namespace=team%20a"
        );
        assert_eq!(
            query_with_namespace("?select=prod%2Fapi-0&namespace=prod", None),
            "?select=prod%2Fapi-0"
        );
        assert_eq!(query_with_namespace("?namespace=prod", None), "");
        assert_eq!(encode_query_value("team a"), "team%20a");
    }

    #[test]
    fn attention_tiles_drill_into_the_exact_filter_their_count_used() {
        assert_eq!(
            board_filter("pods", "failing"),
            Some(("status", "CrashLoopBackOff|Failed".to_owned()))
        );
        assert_eq!(
            board_filter("pods", "restarts:5"),
            Some(("restarts", ">=5".to_owned()))
        );
        assert_eq!(
            board_filter("deployments", "degraded"),
            Some(("ready", "degraded".to_owned()))
        );
        assert_eq!(
            board_filter("nodes", "not-ready"),
            Some(("status", "not-ready".to_owned()))
        );
        assert_eq!(
            board_filter("events", "Warning"),
            Some(("type", "Warning".to_owned()))
        );
        assert_eq!(board_filter("pods", "restarts:0"), None);
        assert_eq!(board_filter("pods", "made-up"), None);

        let path = filtered_kind_path(
            CATALOGUE,
            "pods",
            "restarts:3",
            "Restarts ≥ 3",
            Some("prod"),
        )
        .expect("pods route");
        assert_eq!(
            path,
            "/workloads/pods?filter=restarts%3A%3E%3D3&flabel=Restarts%20%E2%89%A5%203&namespace=prod"
        );
    }

    #[test]
    fn destination_filter_is_applied_once_and_renders_its_chip() {
        let mut pods = openkite_ui::TableState::default();
        assert!(apply_table_filter(
            "pods",
            &mut pods,
            "?filter=status%3ACrashLoopBackOff%7CFailed&flabel=Failing&namespace=prod"
        ));
        assert_eq!(pods.filter("status"), Some("CrashLoopBackOff|Failed"));
        assert_eq!(pods.filter_label.as_deref(), Some("Failing"));

        let mut events = openkite_ui::TableState::default();
        assert!(apply_table_filter(
            "events",
            &mut events,
            "?filter=type%3AWarning&flabel=Warning"
        ));
        assert_eq!(events.filter("type"), Some("Warning"));
        assert_eq!(
            events.filter_label, None,
            "event type stays in the segment, not duplicated as a generic chip"
        );

        let mut untouched = openkite_ui::TableState::default();
        assert!(!apply_table_filter("pods", &mut untouched, "?select=prod"));
        assert!(untouched.filters.is_empty());
        assert!(table_query_filter("?filter=status%3A").is_none());
    }

    /// The hydrated page must carry one of every control: the SSR table is replaced by the
    /// live tree, never stacked underneath it.
    #[test]
    fn live_table_page_has_no_duplicate_ids() {
        let html = render_shell(Some(table_json()));
        let mut seen = std::collections::BTreeSet::new();
        let duplicates: Vec<String> = ids(&html)
            .into_iter()
            .filter(|id| !seen.insert(id.clone()))
            .collect();
        assert!(duplicates.is_empty(), "duplicate ids: {duplicates:?}");
        assert_eq!(html.matches(" id=\"inspectorScrim\"").count(), 1);
        assert_eq!(html.matches("class=\"inspector\"").count(), 1);
    }

    #[test]
    fn nav_layout_storage_uses_the_mockup_key_and_legacy_fallback() {
        assert_eq!(NAV_LAYOUT_KEY, "openkite-navlayout");
        assert_eq!(LEGACY_NAV_LAYOUT_KEY, "openkite.navlayout");
        assert_eq!(HISTORY_KEY, "openkite-navhistory");
        assert_eq!(stored_nav_layout(None, None), NavLayout::Grid);
        assert_eq!(
            stored_nav_layout(Some("tree".to_owned()), Some("grid".to_owned())),
            NavLayout::Nested,
            "the current key wins over the legacy one"
        );
        assert_eq!(
            stored_nav_layout(None, Some("tree".to_owned())),
            NavLayout::Nested,
            "an existing old value still selects Tree"
        );
        assert_eq!(
            stored_nav_layout(Some("nested".to_owned()), None),
            NavLayout::Nested
        );
        assert_eq!(
            stored_nav_layout(Some("retired".to_owned()), Some("tree".to_owned())),
            NavLayout::Grid,
            "an unknown current value falls back to Tree-grid, not legacy"
        );
    }

    #[test]
    fn settings_wire_round_trips_default_range_and_ignores_unknown_ids() {
        assert_eq!(SETTINGS_KEY, "openkite.settings");
        let mut settings = Settings::default();
        settings.set_default_range(Range::OneDay);
        let encoded = serde_json::to_string(&SettingsWire::from_settings(&settings))
            .expect("settings encode");
        assert!(
            encoded.contains(r#""default_range":"24h""#),
            "range persisted by wire id: {encoded}"
        );
        let decoded: SettingsWire = serde_json::from_str(&encoded).expect("settings decode");
        assert_eq!(decoded.into_settings().default_range, Range::OneDay);

        let mut unknown = SettingsWire::from_settings(&Settings::default());
        unknown.default_range = Some("7d".to_owned());
        assert_eq!(
            unknown.into_settings().default_range,
            Range::OneHour,
            "a retired id leaves the default one-hour window"
        );
    }
}
