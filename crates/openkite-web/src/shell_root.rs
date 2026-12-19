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
use openkite_ui::nav::kind_path;
use openkite_ui::search_sheet::Resource;
#[cfg(target_arch = "wasm32")]
use openkite_ui::settings::{Density as SettingsDensity, Preference, Theme};
use openkite_ui::{
    apply, AppShell, Appearance, BoardAction, CatalogueKind, NavLayout, Outcome, Overview,
    OverviewData, OverviewLayout, Settings,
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
#[cfg(target_arch = "wasm32")]
const SETTINGS_KEY: &str = "openkite.settings";
#[cfg(target_arch = "wasm32")]
const NAV_LAYOUT_KEY: &str = "openkite.navlayout";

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
        load_persisted_layout().unwrap_or_else(|| OverviewLayout::from(seed_layout))
    });

    let served_kinds = kinds.clone();
    let on_action = use_callback(move |action: BoardAction| {
        let outcome = apply(&mut layout.write(), action);
        match outcome {
            Outcome::None => persist_layout(&layout.read()),
            Outcome::Navigate(path) => navigate_to(&path),
            Outcome::OpenKind(key) => {
                if let Some(path) = kind_path_for(&served_kinds, key) {
                    navigate_to(&path);
                }
            }
            Outcome::ClearNamespaces => {}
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
                    namespaces: Vec::<String>::new(),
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
    let system = system_appearance();
    let initial_nav_layout = load_persisted_nav_layout();
    let on_settings_change = EventHandler::new(move |next: Settings| persist_settings(&next));
    let on_nav_layout_change = EventHandler::new(move |next: NavLayout| persist_nav_layout(next));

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
            on_settings_change: Some(on_settings_change),
            on_nav_layout_change: Some(on_nav_layout_change),
            dock: rsx! {
                DockLive { target: dock_target }
            },
            children: body,
        }
    }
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

#[cfg(target_arch = "wasm32")]
#[derive(serde::Serialize, serde::Deserialize)]
struct SettingsWire {
    preference: String,
    theme_light: String,
    theme_dark: String,
    density: String,
    #[serde(default)]
    imported: Option<Theme>,
}

#[cfg(target_arch = "wasm32")]
impl SettingsWire {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            preference: settings.preference.as_str().to_owned(),
            theme_light: settings.theme_light.clone(),
            theme_dark: settings.theme_dark.clone(),
            density: settings.density.as_str().to_owned(),
            imported: settings.imported.clone(),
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

#[cfg(target_arch = "wasm32")]
fn load_persisted_nav_layout() -> NavLayout {
    let Some(window) = web_sys::window() else {
        return NavLayout::default();
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return NavLayout::default();
    };
    storage
        .get_item(NAV_LAYOUT_KEY)
        .ok()
        .flatten()
        .map(|raw| NavLayout::from_stored(&raw))
        .unwrap_or_default()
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
}
