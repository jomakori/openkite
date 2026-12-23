//! Pure model for the inspector slide-over: which tabs a kind gets, the quick-action
//! bar, and the panel data the caller hands in.
//!
//! Manifests arrive on demand. [`InspectorData`] carries `manifest: Option<Manifest>` and
//! [`Row`](crate::table::Row) has no manifest field at all, so a list row can never drag
//! YAML along with it.

use serde::{Deserialize, Serialize};

/// One inspector tab. The order of [`Tab::ALL`] is the order the prototype renders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tab {
    #[default]
    Overview,
    Containers,
    Metrics,
    Resources,
    Instances,
    Details,
    Schema,
    Yaml,
    Events,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Overview,
        Tab::Containers,
        Tab::Metrics,
        Tab::Resources,
        Tab::Instances,
        Tab::Details,
        Tab::Schema,
        Tab::Yaml,
        Tab::Events,
    ];

    /// Stable id used for `data-tab` and as the panel discriminator.
    pub fn id(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Containers => "containers",
            Tab::Metrics => "metrics",
            Tab::Resources => "resources",
            Tab::Instances => "instances",
            Tab::Details => "details",
            Tab::Schema => "schema",
            Tab::Yaml => "yaml",
            Tab::Events => "events",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Containers => "Containers",
            Tab::Metrics => "Metrics",
            Tab::Resources => "Resources",
            Tab::Instances => "Instances",
            Tab::Details => "Details",
            Tab::Schema => "Schema",
            Tab::Yaml => "YAML",
            Tab::Events => "Events",
        }
    }
}

/// Kinds whose objects own containers: only pods carry a pod spec to lay out.
const CONTAINER_KINDS: &[&str] = &["pods"];

/// Kinds the server can aggregate usage for. A kind only keeps the Metrics tab after the
/// detail request lands when cards were actually returned, so no empty dead tab remains.
const METRIC_KINDS: &[&str] = &[
    "pods",
    "deployments",
    "statefulsets",
    "daemonsets",
    "replicasets",
    "namespaces",
    "nodes",
];

/// Kinds whose server detail carries live related object links.
const RESOURCE_KINDS: &[&str] = &[
    "deployments",
    "statefulsets",
    "daemonsets",
    "replicasets",
    "jobs",
];

/// Kinds whose objects get no Events tab: definitions, RBAC, storage classes,
/// network policies, and config/secret objects have no useful per-object
/// event stream. Event rows use the dedicated event inspector, not these tabs.
const NO_EVENT_KINDS: &[&str] = &[
    "crds",
    "configmaps",
    "secrets",
    "networkpolicies",
    "storageclasses",
    "serviceaccounts",
    "roles",
    "clusterroles",
    "rolebindings",
];

/// Tab set for a kind, in render order, from capabilities the server can actually fill.
///
/// Resources and Schema stay out of every kind's tab set while the server returns no
/// resource links or CRD schemas; their panels remain available for when it does.
pub fn tabs_for(kind: &str) -> Vec<Tab> {
    if kind == "crds" {
        return vec![Tab::Instances, Tab::Details, Tab::Schema, Tab::Yaml];
    }
    let mut tabs = vec![Tab::Overview];
    if CONTAINER_KINDS.contains(&kind) {
        tabs.push(Tab::Containers);
    }
    if METRIC_KINDS.contains(&kind) {
        tabs.push(Tab::Metrics);
    }
    if RESOURCE_KINDS.contains(&kind) {
        tabs.push(Tab::Resources);
    }
    tabs.push(Tab::Yaml);
    if !NO_EVENT_KINDS.contains(&kind) {
        tabs.push(Tab::Events);
    }
    tabs
}

/// Tabs to draw once server data is known. Data-dependent tabs disappear rather than
/// opening an empty panel. Before the lazy detail lands they stay visible while pending.
pub fn visible_tabs(kind: &str, data: &InspectorData) -> Vec<Tab> {
    let mut tabs = tabs_for(kind);
    if !data.detail_state.pending() {
        tabs.retain(|tab| match tab {
            Tab::Metrics => {
                !data.metrics.is_empty()
                    || data.detail_note.is_some()
                    || data.detail_error.is_some()
            }
            Tab::Resources => !data.resources.is_empty(),
            Tab::Instances => !data.instances.is_empty(),
            _ => true,
        });
    }
    if tabs.is_empty() {
        tabs.push(Tab::Overview);
    }
    tabs
}

/// Whether a kind exposes a tab. Used to keep the active tab valid after the kind changes.
pub fn has_tab(kind: &str, tab: Tab) -> bool {
    tabs_for(kind).contains(&tab)
}

/// Which row is open and which tab is showing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InspectorState {
    pub open: Option<String>,
    pub tab: Tab,
    /// Whether the overflow action menu is showing.
    pub menu_open: bool,
    /// The chart window the metrics row asks the server for. It survives switching
    /// objects, so a reader who widened to 24h keeps that window as they browse.
    pub range: Range,
}

impl InspectorState {
    /// Open a row. A different row starts on Overview, the same row keeps its tab.
    ///
    /// Returns whether the inspected object changed. Activating the row already under
    /// inspection is a no-op, matching the prototype (`openkite-console.js:1070`): it
    /// must not close the open panel, and it must not write the state signal either — a
    /// write is what re-runs the detail fetcher, so a no-op click stays one request.
    pub fn open(&mut self, id: impl Into<String>) -> bool {
        let id = id.into();
        if self.open.as_deref() == Some(id.as_str()) {
            return false;
        }
        self.tab = Tab::Overview;
        self.open = Some(id);
        true
    }

    pub fn close(&mut self) {
        self.open = None;
        self.tab = Tab::Overview;
        self.menu_open = false;
    }

    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
    }

    /// Choose a chart window. Returns whether it changed, so the page only issues a new
    /// detail request when the window really moved.
    pub fn set_range(&mut self, range: Range) -> bool {
        if self.range == range {
            return false;
        }
        self.range = range;
        true
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Switch tabs, refusing a tab the kind does not have.
    pub fn show_tab(&mut self, kind: &str, tab: Tab) -> bool {
        if !has_tab(kind, tab) {
            return false;
        }
        self.tab = tab;
        true
    }
}

/// One inspector action button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickAction {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub danger: bool,
}

impl QuickAction {
    /// The prototype styles Logs as the primary action.
    pub fn primary(self) -> bool {
        self.id == "logs"
    }
}

const ACTIONS: &[QuickAction] = &[
    QuickAction {
        id: "logs",
        label: "Logs",
        icon: "logs",
        danger: false,
    },
    QuickAction {
        id: "shell",
        label: "Shell",
        icon: "terminal",
        danger: false,
    },
    QuickAction {
        id: "scale",
        label: "Scale",
        icon: "scale",
        danger: false,
    },
    QuickAction {
        id: "restart",
        label: "Restart",
        icon: "refresh",
        danger: false,
    },
    QuickAction {
        id: "trigger",
        label: "Trigger now",
        icon: "sync",
        danger: false,
    },
    QuickAction {
        id: "cordon",
        label: "Cordon",
        icon: "close",
        danger: false,
    },
    QuickAction {
        id: "drain",
        label: "Drain",
        icon: "arrow",
        danger: false,
    },
    QuickAction {
        id: "edit",
        label: "Edit YAML",
        icon: "pencil",
        danger: false,
    },
    QuickAction {
        id: "delete",
        label: "Delete",
        icon: "trash",
        danger: true,
    },
];

/// Actions kept out of the button row and tucked into the overflow menu.
pub const TUCKED: &[&str] = &["scale", "restart", "cordon", "drain", "delete"];

/// Actions a kind offers, in prototype order. Only actions the inspector's own
/// callback handles are listed; row-scoped actions live in the row menu.
pub fn actions_for(kind: &str) -> &'static [&'static str] {
    match kind {
        "pods" => &["logs", "shell", "edit", "delete"],
        "deployments" | "statefulsets" => &["logs", "scale", "restart", "edit", "delete"],
        "daemonsets" => &["logs", "restart", "edit", "delete"],
        "nodes" => &["cordon", "drain", "edit"],
        "cronjobs" => &["trigger", "edit", "delete"],
        "jobs" | "replicasets" | "namespaces" | "services" | "secrets" | "configmaps" | "pvcs"
        | "storageclasses" => &["logs", "delete"],
        _ => &[],
    }
}

/// Look up one action by id.
pub fn action(id: &str) -> Option<QuickAction> {
    ACTIONS.iter().copied().find(|a| a.id == id)
}

/// How the bar is split: Logs/Shell sit left, the rest right, the tucked set goes to the
/// overflow menu with Edit first and Delete last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionBar {
    pub left: Vec<QuickAction>,
    pub right: Vec<QuickAction>,
    pub menu: Vec<QuickAction>,
}

pub fn action_bar(kind: &str) -> ActionBar {
    let offered: Vec<QuickAction> = actions_for(kind)
        .iter()
        .filter_map(|id| action(id))
        .collect();
    let visible = |a: &QuickAction| a.id != "edit" && !TUCKED.contains(&a.id);
    let bar = ActionBar {
        left: offered
            .iter()
            .copied()
            .filter(|a| visible(a) && (a.id == "logs" || a.id == "shell"))
            .collect(),
        right: offered
            .iter()
            .copied()
            .filter(|a| visible(a) && a.id != "logs" && a.id != "shell")
            .collect(),
        menu: offered
            .iter()
            .copied()
            .filter(|a| a.id == "edit")
            .chain(
                offered
                    .iter()
                    .copied()
                    .filter(|a| TUCKED.contains(&a.id) && a.id != "delete"),
            )
            .chain(offered.iter().copied().filter(|a| a.id == "delete"))
            .collect(),
    };
    bar
}

/// A fetched manifest. Only the inspector ever holds one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub text: String,
}

impl Manifest {
    pub fn new(text: impl Into<String>) -> Self {
        Manifest { text: text.into() }
    }

    /// Line count, used for the gutter.
    pub fn line_count(&self) -> usize {
        self.text.lines().count().max(1)
    }
}

/// Overview key/value rows, labels, annotations and conditions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detail {
    pub props: Vec<(String, String)>,
    pub labels: Vec<(String, String)>,
    pub annotations: Vec<(String, String)>,
    /// Condition name and whether it currently passes.
    pub conditions: Vec<(String, bool)>,
    pub scheduling: Scheduling,
}

/// Placement and scheduling controls read from the pod template.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduling {
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub node_selector: Vec<(String, String)>,
    #[serde(default)]
    pub tolerations: Vec<String>,
    #[serde(default)]
    pub affinity: Option<String>,
}

/// A chart window the metrics panel offers. The id is the wire value the detail request
/// carries and the chip's `data-range`; the window is how far back the server looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Range {
    #[serde(rename = "15m")]
    FifteenMinutes,
    #[default]
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "6h")]
    SixHours,
    #[serde(rename = "24h")]
    OneDay,
}

impl Range {
    /// Every window, in the order the chips read.
    pub const ALL: [Range; 4] = [
        Range::FifteenMinutes,
        Range::OneHour,
        Range::SixHours,
        Range::OneDay,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Range::FifteenMinutes => "15m",
            Range::OneHour => "1h",
            Range::SixHours => "6h",
            Range::OneDay => "24h",
        }
    }

    /// Parses the wire id; absent or retired values fall back to `None`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|range| range.id() == id)
    }

    pub fn label(self) -> &'static str {
        self.id()
    }

    /// How far back a reading may be and still belong to this window.
    pub fn window(self) -> std::time::Duration {
        match self {
            Range::FifteenMinutes => std::time::Duration::from_secs(15 * 60),
            Range::OneHour => std::time::Duration::from_secs(60 * 60),
            Range::SixHours => std::time::Duration::from_secs(6 * 60 * 60),
            Range::OneDay => std::time::Duration::from_secs(24 * 60 * 60),
        }
    }
}

/// One usage reading the metrics panel draws: the current value, its share of what was
/// reserved, and the samples behind it.
///
/// `reported`/`wanted` are pod counts, so a workload whose pods are not all sampled says
/// `n/m pods reporting` rather than pretending the aggregate covers every pod.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MetricCard {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: String,
    /// Usage as a share of the reserved request, clamped to 100 when drawn; `None` when
    /// nothing was requested to measure against.
    #[serde(default)]
    pub pct: Option<u8>,
    /// Readings inside the requested window, oldest first.
    #[serde(default)]
    pub samples: Vec<u8>,
    #[serde(default)]
    pub reported: u32,
    #[serde(default)]
    pub wanted: u32,
}

impl MetricCard {
    /// The samples as a chart series.
    pub fn series(&self) -> crate::metrics::Series {
        crate::metrics::Series::with_samples(self.samples.iter().copied())
    }

    /// `n/m pods reporting` when the aggregate is missing pods, `None` when it is whole.
    pub fn reporting(&self) -> Option<String> {
        (self.reported < self.wanted)
            .then(|| format!("{}/{} pods reporting", self.reported, self.wanted))
    }
}

/// One container card in the Containers panel.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Container {
    pub name: String,
    pub image: String,
    pub ports: String,
    pub restarts: u32,
    /// `ready` off the container's own status, so a card can say so without the row.
    pub ready: bool,
    pub requests: String,
    pub limits: String,
    pub liveness: String,
    pub mounts: String,
}

/// One row in the Events panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The server's raw event type (`Normal`, `Warning`, ...); rendered as the list item class.
    pub kind: String,
    pub reason: String,
    pub message: String,
    pub age: String,
    /// Occurrences collapsed into this row; `1` renders no badge.
    pub count: u32,
    /// First to last observation, e.g. `2m-40s`; empty when the row has no span.
    pub span: String,
}

/// One event row's own inspector payload: everything the `/events` row carries that its
/// inspector shows, keyed back to the row id it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventSummary {
    /// The table row this event belongs to.
    #[serde(default)]
    pub row: String,
    /// The server's raw event type/severity, never collapsed to `Normal`.
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub involved_kind: String,
    #[serde(default)]
    pub involved_name: String,
    #[serde(default)]
    pub involved_namespace: String,
    /// Namespace the Event object itself lives in.
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub count: u32,
    /// Last observation, Unix milliseconds, when the server reported one.
    #[serde(default)]
    pub last_seen: Option<u64>,
    /// Rendered age of the last observation, in the console's one age vocabulary.
    #[serde(default)]
    pub age: String,
}

/// An explicit link from the event inspector to its involved object, offered only when the
/// involved kind is one the console serves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventLink {
    pub label: String,
    pub href: String,
}

/// One linked instance in the Resources panel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLink {
    pub id: String,
    pub label: String,
    pub status: Option<String>,
}

/// One field in the Schema panel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaNode {
    pub name: String,
    pub ty: String,
    pub description: String,
    pub children: Vec<SchemaNode>,
}

impl SchemaNode {
    pub fn new(
        name: impl Into<String>,
        ty: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        SchemaNode {
            name: name.into(),
            ty: ty.into(),
            description: description.into(),
            children: Vec::new(),
        }
    }

    pub fn with_children(mut self, children: Vec<SchemaNode>) -> Self {
        self.children = children;
        self
    }
}

/// Everything the panels render. Fields the active kind does not use stay empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InspectorData {
    pub detail: Detail,
    /// Usage cards, one per measured resource, with the samples behind them.
    pub metrics: Vec<MetricCard>,
    pub containers: Vec<Container>,
    pub events: Vec<Event>,
    pub resources: Vec<ResourceLink>,
    /// Pods owned by a workload, shown in its Overview.
    pub related: Vec<ResourceLink>,
    /// Custom resource instances owned by a CRD.
    pub instances: Vec<ResourceLink>,
    pub schema: Vec<SchemaNode>,
    /// `None` until the manifest has been fetched for this row.
    pub manifest: Option<Manifest>,
    /// Where the lazy per-object fetch stands. The list row carries no containers,
    /// manifest, events or metrics, so those panes are only authoritative once this
    /// reads [`DetailState::Loaded`].
    pub detail_state: DetailState,
    /// Why the detail fetch failed, shown in the panes it would have filled.
    pub detail_error: Option<String>,
    /// Why a section is legitimately empty, e.g. a cluster with no metrics-server.
    pub detail_note: Option<String>,
}

/// Standing of the lazy detail request behind the inspector's data panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailState {
    /// Nothing has asked for the object's detail yet.
    #[default]
    Idle,
    /// The request is in flight.
    Loading,
    /// The reply landed; the panes show what it carried.
    Loaded,
    /// The request failed; [`InspectorData::detail_error`] says why.
    Failed,
}

impl DetailState {
    /// True while no reply has landed, so a panel shows a pending hint instead of
    /// claiming the object is empty.
    pub fn pending(self) -> bool {
        matches!(self, DetailState::Idle | DetailState::Loading)
    }
}

impl InspectorData {
    pub fn with_detail(detail: Detail) -> Self {
        InspectorData {
            detail,
            ..InspectorData::default()
        }
    }

    pub fn manifest_fetched(&self) -> bool {
        self.manifest.is_some()
    }
}

/// Kinds without a published schema fall back to this single field.
pub fn default_schema() -> Vec<SchemaNode> {
    vec![SchemaNode::new(
        "spec",
        "object",
        "No schema published for this definition",
    )]
}

/// Tile the tab list into one string for logs and assertions.
pub fn tab_ids(kind: &str) -> Vec<&'static str> {
    tabs_for(kind).into_iter().map(Tab::id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_follow_category_capabilities_for_every_catalogue_kind() {
        use crate::nav::CATALOGUE;
        use Tab::*;

        let cases: &[(&str, &[Tab])] = &[
            ("nodes", &[Overview, Metrics, Yaml, Events]),
            ("namespaces", &[Overview, Metrics, Yaml, Events]),
            ("events", &[Overview, Yaml, Events]),
            ("pods", &[Overview, Containers, Metrics, Yaml, Events]),
            ("deployments", &[Overview, Metrics, Resources, Yaml, Events]),
            ("daemonsets", &[Overview, Metrics, Resources, Yaml, Events]),
            (
                "statefulsets",
                &[Overview, Metrics, Resources, Yaml, Events],
            ),
            ("replicasets", &[Overview, Metrics, Resources, Yaml, Events]),
            ("jobs", &[Overview, Resources, Yaml, Events]),
            ("cronjobs", &[Overview, Yaml, Events]),
            ("configmaps", &[Overview, Yaml]),
            ("secrets", &[Overview, Yaml]),
            ("hpas", &[Overview, Yaml, Events]),
            ("services", &[Overview, Yaml, Events]),
            ("ingresses", &[Overview, Yaml, Events]),
            ("networkpolicies", &[Overview, Yaml]),
            ("pvcs", &[Overview, Yaml, Events]),
            ("pvs", &[Overview, Yaml, Events]),
            ("storageclasses", &[Overview, Yaml]),
            ("serviceaccounts", &[Overview, Yaml]),
            ("roles", &[Overview, Yaml]),
            ("clusterroles", &[Overview, Yaml]),
            ("rolebindings", &[Overview, Yaml]),
            ("crds", &[Instances, Details, Schema, Yaml]),
            ("certificates", &[Overview, Yaml, Events]),
            ("servicemonitors", &[Overview, Yaml, Events]),
            ("applications", &[Overview, Yaml, Events]),
            ("applicationsets", &[Overview, Yaml, Events]),
            ("appprojects", &[Overview, Yaml, Events]),
            // Discovered CRs and unknown kinds.
            ("widgets", &[Overview, Yaml, Events]),
        ];

        for &(kind, expected) in cases {
            assert_eq!(tabs_for(kind), expected.to_vec(), "{kind}");
        }
        for kind in CATALOGUE.iter() {
            let key = kind.key.as_ref();
            assert!(
                cases.iter().any(|(name, _)| *name == key),
                "CATALOGUE kind {key} missing from tab table"
            );
        }
    }

    #[test]
    fn only_pods_get_containers_and_metrics_tabs() {
        use crate::nav::CATALOGUE;

        let kinds: Vec<&str> = CATALOGUE
            .iter()
            .map(|kind| kind.key.as_ref())
            .chain(["widgets"])
            .collect();
        for kind in kinds {
            let tabs = tabs_for(kind);
            assert_eq!(
                tabs.contains(&Tab::Containers),
                kind == "pods",
                "{kind} Containers"
            );
            assert_eq!(
                tabs.contains(&Tab::Metrics),
                METRIC_KINDS.contains(&kind),
                "{kind} Metrics"
            );
            assert_eq!(
                tabs.contains(&Tab::Resources),
                RESOURCE_KINDS.contains(&kind),
                "{kind} Resources"
            );
            assert_eq!(tabs.contains(&Tab::Schema), kind == "crds", "{kind} Schema");
        }
    }

    #[test]
    fn kinds_without_useful_events_omit_the_events_tab() {
        for kind in [
            "crds",
            "configmaps",
            "secrets",
            "networkpolicies",
            "storageclasses",
            "serviceaccounts",
            "roles",
            "clusterroles",
            "rolebindings",
        ] {
            assert!(!tabs_for(kind).contains(&Tab::Events), "{kind}");
        }
        for kind in [
            "pods",
            "deployments",
            "nodes",
            "namespaces",
            "services",
            "ingresses",
            "hpas",
            "pvcs",
            "pvs",
            "certificates",
            "widgets",
        ] {
            assert!(tabs_for(kind).contains(&Tab::Events), "{kind}");
        }
    }

    #[test]
    fn every_kind_opens_on_overview_and_keeps_yaml_before_any_events() {
        use crate::nav::CATALOGUE;

        for kind in CATALOGUE
            .iter()
            .map(|kind| kind.key.as_ref())
            .chain(["widgets"])
        {
            let tabs = tabs_for(kind);
            let first = if kind == "crds" {
                Tab::Instances
            } else {
                Tab::Overview
            };
            assert_eq!(tabs.first(), Some(&first), "{kind}");
            let yaml = tabs
                .iter()
                .position(|tab| *tab == Tab::Yaml)
                .unwrap_or_else(|| panic!("{kind} lacks YAML"));
            if let Some(events) = tabs.iter().position(|tab| *tab == Tab::Events) {
                assert!(events > yaml, "{kind} Events before YAML");
                assert_eq!(tabs.last(), Some(&Tab::Events), "{kind}");
            } else {
                assert_eq!(tabs.last(), Some(&Tab::Yaml), "{kind}");
            }
        }
    }

    #[test]
    fn opening_another_row_returns_to_overview() {
        let mut state = InspectorState::default();
        assert!(state.open("pod/a"));
        assert!(state.show_tab("pods", Tab::Metrics));
        assert!(state.open("pod/b"));
        assert_eq!(state.tab, Tab::Overview);
        assert!(!state.open("pod/b"));
        assert_eq!(state.tab, Tab::Overview);
    }

    /// Clicking the row that is already inspected must not close the panel and must not
    /// ask for the detail twice: the fetcher re-runs on every write, so the click has to
    /// leave the state exactly as it found it.
    #[test]
    fn activating_the_inspected_row_again_is_a_no_op() {
        let mut state = InspectorState::default();
        assert!(state.open("pod/a"));
        assert!(state.show_tab("pods", Tab::Events));
        assert!(!state.open("pod/a"));
        assert_eq!(state.open.as_deref(), Some("pod/a"));
        assert_eq!(state.tab, Tab::Events, "the same row keeps its tab");
    }

    /// Switching rows writes the inspector state once per distinct object, which is what
    /// makes the page issue exactly one detail request per switch.
    #[test]
    fn switching_rows_writes_the_state_once_per_object() {
        let mut state = InspectorState::default();
        let writes = ["pod/a", "pod/a", "pod/b", "pod/b", "pod/b", "pod/a"]
            .into_iter()
            .filter(|id| state.open(*id))
            .count();
        assert_eq!(writes, 3);
        assert_eq!(state.open.as_deref(), Some("pod/a"));
    }

    #[test]
    fn the_action_menu_starts_closed_and_closes_with_the_inspector() {
        let mut state = InspectorState::default();
        assert!(state.open("pod/a"));
        assert!(!state.menu_open);
        state.toggle_menu();
        assert!(state.menu_open);
        state.close();
        assert!(!state.menu_open);
    }

    #[test]
    fn unavailable_tabs_are_refused() {
        let mut state = InspectorState::default();
        assert!(state.open("svc/a"));
        assert!(!state.show_tab("services", Tab::Metrics));
        assert_eq!(state.tab, Tab::Overview);
        assert!(state.show_tab("pods", Tab::Metrics));
        assert!(state.show_tab("services", Tab::Yaml));
        assert!(!state.show_tab("deployments", Tab::Containers));
        assert!(state.show_tab("deployments", Tab::Resources));
        assert!(!state.show_tab("configmaps", Tab::Events));
        assert!(!state.show_tab("crds", Tab::Resources));
        assert!(state.show_tab("crds", Tab::Schema));
        assert!(!state.show_tab("jobs", Tab::Metrics));
    }

    /// The window a reader picks is what the next detail request carries; asking for the
    /// window already showing is not a change and must not refetch.
    #[test]
    fn choosing_a_range_reports_only_real_changes() {
        let mut state = InspectorState::default();
        assert_eq!(state.range, Range::OneHour);
        assert!(!state.set_range(Range::OneHour));
        assert!(state.set_range(Range::OneDay));
        assert_eq!(state.range, Range::OneDay);
        assert!(state.open("pod/b"));
        assert_eq!(state.range, Range::OneDay, "the window survives a switch");
    }

    #[test]
    fn ranges_read_as_their_chip_labels() {
        assert_eq!(Range::ALL.map(Range::id), ["15m", "1h", "6h", "24h"]);
        assert_eq!(Range::default(), Range::OneHour);
        assert_eq!(Range::from_id("6h"), Some(Range::SixHours));
        assert_eq!(Range::from_id("nope"), None);
        assert_eq!(Range::FifteenMinutes.window().as_secs(), 900);
        assert_eq!(Range::OneDay.window().as_secs(), 86_400);
    }

    /// A card that covers every pod says nothing extra; a partial aggregate names the
    /// gap so the value is not read as the whole workload.
    #[test]
    fn a_partial_aggregate_names_its_reporting_gap() {
        let whole = MetricCard {
            label: "CPU".into(),
            value: "12m/40m".into(),
            pct: Some(30),
            samples: vec![20, 26, 30],
            reported: 3,
            wanted: 3,
        };
        assert_eq!(whole.reporting(), None);
        let partial = MetricCard {
            reported: 2,
            ..whole.clone()
        };
        assert_eq!(partial.reporting().as_deref(), Some("2/3 pods reporting"));
        assert_eq!(whole.series().samples(), [20, 26, 30]);
    }

    #[test]
    fn actions_split_into_logs_left_and_overflow_menu() {
        let pods = action_bar("pods");
        assert_eq!(
            pods.left.iter().map(|a| a.id).collect::<Vec<_>>(),
            ["logs", "shell"]
        );
        assert!(pods.right.is_empty());
        assert_eq!(
            pods.menu.iter().map(|a| a.id).collect::<Vec<_>>(),
            ["edit", "delete"]
        );
        assert!(pods.menu.last().unwrap().danger);
    }

    #[test]
    fn deployments_tuck_scale_and_restart() {
        let bar = action_bar("deployments");
        assert_eq!(bar.left.iter().map(|a| a.id).collect::<Vec<_>>(), ["logs"]);
        assert_eq!(
            bar.menu.iter().map(|a| a.id).collect::<Vec<_>>(),
            ["edit", "scale", "restart", "delete"]
        );
    }

    #[test]
    fn daemonsets_do_not_offer_scale() {
        assert_eq!(
            actions_for("daemonsets"),
            &["logs", "restart", "edit", "delete"]
        );
        let bar = action_bar("daemonsets");
        assert_eq!(
            bar.menu.iter().map(|a| a.id).collect::<Vec<_>>(),
            ["edit", "restart", "delete"]
        );
    }

    #[test]
    fn cronjobs_keep_trigger_in_the_row() {
        let bar = action_bar("cronjobs");
        assert!(bar.left.is_empty());
        assert_eq!(
            bar.right.iter().map(|a| a.id).collect::<Vec<_>>(),
            ["trigger"]
        );
    }

    #[test]
    fn manifest_only_exists_once_fetched() {
        let mut data = InspectorData::default();
        assert!(!data.manifest_fetched());
        data.manifest = Some(Manifest::new("kind: Pod\nmetadata:\n  name: api\n"));
        assert!(data.manifest_fetched());
        assert_eq!(data.manifest.as_ref().unwrap().line_count(), 3);
    }

    #[test]
    fn schema_fallback_is_one_object_field() {
        let fallback = default_schema();
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].name, "spec");
    }
}
