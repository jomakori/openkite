//! Render proof for the inspector: tab set, quick actions and panel markup.

use dioxus::prelude::*;
use openkite_ui::detail::DetailReply;
use openkite_ui::inspector::{
    action_bar, tabs_for, Container, Detail, DetailState, Event, EventLink, EventSummary,
    InspectorData, InspectorState, Manifest, MetricCard, ResourceLink, Scheduling, SchemaNode, Tab,
};
use openkite_ui::inspector_view::Inspector;
use openkite_ui::nav::CATALOGUE;
use openkite_ui::table::columns;

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    kind: String,
    kind_label: String,
    state: InspectorState,
    data: InspectorData,
    event: Option<EventSummary>,
    event_link: Option<EventLink>,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_close = use_callback(|_: ()| {});
    let on_tab = use_callback(|_: Tab| {});
    let on_action = use_callback(|_: String| {});
    let on_goto = use_callback(|_: String| {});
    rsx! {
        Inspector {
            name: "api-7d9c4f8b6-2xqzt".to_string(),
            kind_label: props.kind_label.clone(),
            kind: props.kind.clone(),
            namespace: Some("prod".to_string()),
            state: props.state.clone(),
            data: props.data.clone(),
            on_close,
            on_tab,
            on_action,
            on_goto,
            event: props.event.clone(),
            event_link: props.event_link.clone(),
        }
    }
}

fn render(kind: &str, state: InspectorState, data: InspectorData) -> String {
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            kind: kind.to_string(),
            kind_label: "Pod".to_string(),
            state,
            data,
            event: None,
            event_link: None,
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn render_event(event: EventSummary, event_link: Option<EventLink>) -> String {
    let mut state = InspectorState::default();
    state.open(&event.row);
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            kind: "events".to_string(),
            kind_label: "Event".to_string(),
            state,
            data: InspectorData::default(),
            event: Some(event),
            event_link,
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn open_on(kind: &str, tab: Tab) -> InspectorState {
    let mut state = InspectorState::default();
    state.open("pod/prod/api-7d9");
    assert!(state.show_tab(kind, tab), "{kind} has no {tab:?} tab");
    state
}

/// Force a panel that no kind currently offers a tab for, so its renderer stays covered
/// for when the server starts returning resource links or CRD schemas.
fn open_panel(tab: Tab) -> InspectorState {
    let mut state = InspectorState::default();
    state.open("crd/prod/widgets");
    state.tab = tab;
    state
}

fn rendered_tab_ids(html: &str) -> Vec<&str> {
    html.split("data-tab=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .collect()
}

fn sample_detail() -> Detail {
    Detail {
        props: vec![
            ("Status".to_string(), "Running".to_string()),
            ("Node".to_string(), "node-a".to_string()),
        ],
        labels: vec![("app".to_string(), "api".to_string())],
        annotations: vec![("checksum/config".to_string(), "9f2c".to_string())],
        conditions: vec![
            ("Ready".to_string(), true),
            ("ContainersReady".to_string(), false),
        ],
        scheduling: Scheduling {
            node: Some("node-a".to_string()),
            node_selector: vec![("kubernetes.io/os".to_string(), "linux".to_string())],
            tolerations: vec!["node.kubernetes.io/not-ready:NoExecute".to_string()],
            affinity: None,
        },
    }
}

#[test]
fn tab_strip_matches_the_rule_for_every_kind() {
    let state = open_on("pods", Tab::Overview);
    for kind in CATALOGUE.iter() {
        let html = render(kind.key.as_ref(), state.clone(), InspectorData::default());
        let expected: Vec<&str> = tabs_for(kind.key.as_ref())
            .into_iter()
            .map(Tab::id)
            .collect();
        assert_eq!(
            rendered_tab_ids(&html),
            expected,
            "tab strip drifted for {}",
            kind.key.as_ref()
        );
    }
}

#[test]
fn tab_strip_offers_only_tabs_the_kind_can_fill() {
    let cases: &[(&str, &[&str])] = &[
        ("nodes", &["overview", "metrics", "yaml", "events"]),
        ("namespaces", &["overview", "metrics", "yaml", "events"]),
        ("events", &["overview", "yaml", "events"]),
        (
            "pods",
            &["overview", "containers", "metrics", "yaml", "events"],
        ),
        (
            "deployments",
            &["overview", "metrics", "resources", "yaml", "events"],
        ),
        (
            "daemonsets",
            &["overview", "metrics", "resources", "yaml", "events"],
        ),
        (
            "statefulsets",
            &["overview", "metrics", "resources", "yaml", "events"],
        ),
        (
            "replicasets",
            &["overview", "metrics", "resources", "yaml", "events"],
        ),
        ("jobs", &["overview", "resources", "yaml", "events"]),
        ("cronjobs", &["overview", "yaml", "events"]),
        ("configmaps", &["overview", "yaml"]),
        ("secrets", &["overview", "yaml"]),
        ("services", &["overview", "yaml", "events"]),
        ("ingresses", &["overview", "yaml", "events"]),
        ("hpas", &["overview", "yaml", "events"]),
        ("pvcs", &["overview", "yaml", "events"]),
        ("pvs", &["overview", "yaml", "events"]),
        ("networkpolicies", &["overview", "yaml"]),
        ("storageclasses", &["overview", "yaml"]),
        ("serviceaccounts", &["overview", "yaml"]),
        ("roles", &["overview", "yaml"]),
        ("clusterroles", &["overview", "yaml"]),
        ("rolebindings", &["overview", "yaml"]),
        ("crds", &["instances", "details", "schema", "yaml"]),
        ("certificates", &["overview", "yaml", "events"]),
        ("widgets", &["overview", "yaml", "events"]),
    ];
    for &(kind, expected) in cases {
        let tab = if kind == "crds" {
            Tab::Instances
        } else {
            Tab::Overview
        };
        let html = render(kind, open_on(kind, tab), InspectorData::default());
        assert_eq!(rendered_tab_ids(&html), expected.to_vec(), "{kind}: {html}");
    }
}

#[test]
fn popup_tab_strip_crd_schema_and_omits_resources_and_noise() {
    // crds get the schema and instance surfaces; resources stay hidden.
    for tab in [Tab::Instances, Tab::Yaml] {
        let html = render("crds", open_on("crds", tab), InspectorData::default());
        assert!(
            !html.contains("data-tab=\"resources\""),
            "crds offered Resources: {html}"
        );
        assert!(
            html.contains("data-tab=\"schema\""),
            "crds missing Schema: {html}"
        );
        assert!(
            html.contains("insp-tab-schema") && !html.contains("insp-tab-resources"),
            "crds tab ids drifted: {html}"
        );
    }

    let html = render(
        "configmaps",
        open_on("configmaps", Tab::Overview),
        InspectorData::default(),
    );
    assert!(!html.contains("data-tab=\"events\""), "{html}");
    assert!(!html.contains("insp-tab-events"), "{html}");
    assert!(html.contains("data-tab=\"yaml\""), "{html}");
}

#[test]
fn exactly_one_tab_is_selected() {
    let html = render(
        "pods",
        open_on("pods", Tab::Metrics),
        InspectorData::default(),
    );
    assert_eq!(html.matches("aria-selected=\"true\"").count(), 1, "{html}");
    assert!(html.contains("id=\"insp-tab-metrics\""), "{html}");
    assert!(
        html.contains("aria-controls=\"insp-panel-metrics\""),
        "{html}"
    );
}

#[test]
fn closed_inspector_is_hidden_and_off_the_scrim() {
    let html = render("pods", InspectorState::default(), InspectorData::default());
    assert!(html.contains("data-open=\"false\""), "{html}");
    assert!(html.contains("aria-hidden=\"true\""), "{html}");
    assert!(html.contains("data-part=\"scrim\""), "{html}");
}

#[test]
fn yaml_is_pending_until_the_manifest_is_fetched() {
    let pending = render("pods", open_on("pods", Tab::Yaml), InspectorData::default());
    assert!(pending.contains("data-yaml=\"pending\""), "{pending}");
    assert!(pending.contains("Fetching manifest"), "{pending}");
    assert!(!pending.contains("data-yaml=\"loaded\""), "{pending}");

    let data = InspectorData {
        manifest: Some(Manifest::new("kind: Pod\nmetadata:\n  name: api\n")),
        ..InspectorData::default()
    };
    let loaded = render("pods", open_on("pods", Tab::Yaml), data);
    assert!(loaded.contains("data-yaml=\"loaded\""), "{loaded}");
    assert!(loaded.contains("y-k"), "{loaded}");
    assert!(loaded.contains("y-d"), "{loaded}");
    assert!(loaded.contains(">kind<"), "{loaded}");
    assert!(loaded.contains("3 lines"), "{loaded}");
}

#[test]
fn list_columns_never_carry_a_manifest() {
    for kind in CATALOGUE.iter() {
        let keys: Vec<&str> = columns(kind.key.as_ref()).iter().map(|c| c.id).collect();
        assert!(
            !keys.iter().any(|k| *k == "yaml" || *k == "manifest"),
            "{} carries manifest data in the list: {keys:?}",
            kind.key.as_ref()
        );
    }
}

#[test]
fn quick_actions_match_the_bar_split() {
    let bar = action_bar("pods");
    let html = render(
        "pods",
        open_on("pods", Tab::Overview),
        InspectorData::default(),
    );
    for action in bar.left.iter().chain(bar.right.iter()) {
        assert!(
            html.contains(&format!("data-act=\"{}\"", action.id)),
            "missing {} in the bar: {html}",
            action.id
        );
    }
    assert!(html.contains("data-menu=\"actions\""), "{html}");
    assert!(
        !html.contains("menu-wrap open"),
        "menu starts closed: {html}"
    );
    assert!(html.contains("role=\"menuitem\""), "{html}");
    assert_eq!(
        html.matches("menu-item danger").count(),
        1,
        "delete is the only dangerous tucked action: {html}"
    );
}

#[test]
fn overview_renders_props_conditions_and_labels() {
    let data = InspectorData::with_detail(sample_detail());
    let html = render("pods", open_on("pods", Tab::Overview), data);
    assert!(html.contains("data-panel=\"overview\""), "{html}");
    assert!(html.contains("<dt>Status</dt>"), "{html}");
    assert!(html.contains("class=\"cond ok\""), "{html}");
    assert!(html.contains("class=\"cond warn\""), "{html}");
    assert!(html.contains("class=\"label-chip\""), "{html}");
    assert!(html.contains("app"), "{html}");
}

#[test]
fn containers_panel_renders_one_card_per_container() {
    let data = InspectorData {
        containers: vec![
            Container {
                name: "api".to_string(),
                image: "ghcr.io/jomakori/openkite:latest".to_string(),
                ports: "8080/TCP".to_string(),
                restarts: 2,
                ready: true,
                requests: "100m / 128Mi".to_string(),
                limits: "500m / 512Mi".to_string(),
                liveness: "/healthz".to_string(),
                mounts: "/var/run/secrets".to_string(),
            },
            Container {
                name: "sidecar".to_string(),
                ..Container::default()
            },
        ],
        ..InspectorData::default()
    };
    let html = render("pods", open_on("pods", Tab::Containers), data);
    assert_eq!(html.matches("class=\"ctr-card\"").count(), 2, "{html}");
    assert!(html.contains("2 restarts"), "{html}");
    assert!(html.contains("/healthz"), "{html}");
}

#[test]
fn metrics_panel_draws_a_chart_card_per_metric() {
    let data = InspectorData {
        metrics: vec![
            MetricCard {
                label: "CPU".to_string(),
                value: "180m / 500m".to_string(),
                pct: 36,
                samples: vec![24, 30, 36],
                reported: 1,
                wanted: 1,
            },
            MetricCard {
                label: "Memory".to_string(),
                value: "420Mi / 512Mi".to_string(),
                pct: 82,
                samples: vec![70, 76, 82],
                reported: 2,
                wanted: 3,
            },
        ],
        ..InspectorData::default()
    };
    let html = render("pods", open_on("pods", Tab::Metrics), data);
    assert_eq!(html.matches("class=\"chart-card\"").count(), 2, "{html}");
    assert!(html.contains("data-metric=\"CPU\""), "{html}");
    assert!(html.contains("180m / 500m"), "{html}");
    assert!(html.contains("class=\"spark\""), "{html}");
    assert!(html.contains("2/3 pods reporting"), "{html}");
    assert!(!html.contains("class=\"meter\""), "no bar gauges: {html}");
}

/// The reply the server actually sends for a pod, parsed off the wire and folded into the
/// data the row alone can produce — the path the live inspector takes.
fn arrived() -> InspectorData {
    let reply: DetailReply = serde_json::from_value(serde_json::json!({
        "ok": true,
        "detail": {
            "containers": [{
                "name": "app",
                "image": "ghcr.io/jomakori/openkite:cache",
                "ports": "—",
                "ready": false,
                "restarts": 7,
                "requests": "250m · 256Mi",
                "limits": "512Mi",
                "liveness": "—",
                "mounts": "—",
            }],
            "yaml": "apiVersion: v1\nkind: Pod\nmetadata:\n  name: cache-2f1a-uvwxy\n",
            "events": [{
                "warning": true,
                "reason": "BackOff",
                "message": "Back-off restarting failed container app",
                "age": "0s",
                "count": 6,
                "span": "9m",
            }],
            "metrics": null,
            "note": "No metrics-server is reporting usage on this cluster.",
        },
        "error": null,
    }))
    .expect("wire reply parses");
    reply
        .detail
        .expect("detail present")
        .merge(InspectorData::with_detail(sample_detail()))
}

#[test]
fn containers_appear_when_the_detail_reply_lands() {
    let html = render("pods", open_on("pods", Tab::Containers), arrived());
    assert!(html.contains("ghcr.io/jomakori/openkite:cache"), "{html}");
    assert!(html.contains("250m · 256Mi"), "{html}");
    assert!(html.contains("7 restarts"), "{html}");
    assert!(!html.contains("Fetching containers"), "{html}");
    assert!(!html.contains("has no containers"), "{html}");
}

#[test]
fn yaml_pane_says_loaded_only_when_the_reply_carried_a_manifest() {
    let loaded = render("pods", open_on("pods", Tab::Yaml), arrived());
    assert!(loaded.contains("data-yaml=\"loaded\""), "{loaded}");
    assert!(loaded.contains("y-k"), "{loaded}");
    assert!(loaded.contains(">kind<"), "{loaded}");
    assert!(loaded.contains("> Pod<"), "{loaded}");

    // A reply that carried no manifest (a kind the server cannot render) must not claim to
    // be loaded: the pane keeps its pending state instead of rendering empty YAML.
    let mut without = InspectorData::with_detail(sample_detail());
    without.detail_state = DetailState::Loaded;
    let html = render("pods", open_on("pods", Tab::Yaml), without);
    assert!(!html.contains("data-yaml=\"loaded\""), "{html}");
    assert!(html.contains("data-yaml=\"pending\""), "{html}");
}

#[test]
fn metrics_without_a_source_render_the_servers_note_not_a_blank_panel() {
    let html = render("pods", open_on("pods", Tab::Metrics), arrived());
    assert!(html.contains("data-metrics=\"unavailable\""), "{html}");
    assert!(
        html.contains("No metrics-server is reporting usage on this cluster."),
        "{html}"
    );
    assert!(!html.contains("data-metrics=\"pending\""), "{html}");
    assert_eq!(html.matches("class=\"meter\"").count(), 0, "{html}");
}

#[test]
fn resource_links_are_followable() {
    let data = InspectorData {
        resources: vec![ResourceLink {
            id: "deployment/prod/api".to_string(),
            label: "Deployment/api".to_string(),
            status: Some("3/3".to_string()),
        }],
        ..InspectorData::default()
    };
    let html = render("crds", open_panel(Tab::Resources), data);
    assert!(html.contains("data-goto=\"deployment/prod/api\""), "{html}");
    assert!(html.contains("Deployment/api"), "{html}");
}

#[test]
fn events_panel_marks_warnings() {
    let data = InspectorData {
        events: vec![
            Event {
                kind: "Normal".to_string(),
                reason: "Scheduled".to_string(),
                message: "Assigned to node-a".to_string(),
                age: "2m".to_string(),
                count: 1,
                span: String::new(),
            },
            Event {
                kind: "Warning".to_string(),
                reason: "BackOff".to_string(),
                message: "Back-off restarting failed container".to_string(),
                age: "40s".to_string(),
                count: 12,
                span: "2m".to_string(),
            },
        ],
        ..InspectorData::default()
    };
    let html = render("pods", open_on("pods", Tab::Events), data);
    assert_eq!(html.matches("class=\"ev warn\"").count(), 1, "{html}");
    assert!(
        html.contains("Back-off restarting failed container"),
        "{html}"
    );
}

#[test]
fn schema_panel_falls_back_to_one_field() {
    let html = render("crds", open_panel(Tab::Schema), InspectorData::default());
    assert_eq!(html.matches("class=\"schema-row\"").count(), 1, "{html}");
    assert!(html.contains("No schema published"), "{html}");
}

#[test]
fn nested_schema_rows_indent_by_depth() {
    let data = InspectorData {
        schema: vec![SchemaNode::new("spec", "object", "Desired state")
            .with_children(vec![SchemaNode::new("replicas", "integer", "Pod count")])],
        ..InspectorData::default()
    };
    let html = render("crds", open_panel(Tab::Schema), data);
    assert!(html.contains("data-depth=\"0\""), "{html}");
    assert!(html.contains("data-depth=\"1\""), "{html}");
    assert!(html.contains("Pod count"), "{html}");
}

/// The scrim must never arrive visible. At desktop width a `show` baked into markup fills the
/// viewport at z-index 65 and eats the row click that switches the panel; `wire_inspector`
/// adds the class below the narrow breakpoint and nowhere else.
#[test]
fn the_scrim_is_never_shown_by_markup() {
    let html = render(
        "pods",
        open_on("pods", Tab::Overview),
        InspectorData::default(),
    );
    assert!(html.contains("class=\"inspector-scrim\""), "{html}");
    assert!(!html.contains("inspector-scrim show"), "{html}");

    let html = render("pods", InspectorState::default(), InspectorData::default());
    assert!(html.contains("class=\"inspector-scrim\""), "{html}");
    assert!(!html.contains("inspector-scrim show"), "{html}");
}

#[test]
fn event_inspector_shows_event_fields_without_tabs_or_actions() {
    let html = render_event(
        EventSummary {
            row: "event/default/abc".to_string(),
            severity: "Error".to_string(),
            reason: "Failed".to_string(),
            message: "Failed to pull image".to_string(),
            involved_kind: "Pod".to_string(),
            involved_name: "api-0".to_string(),
            involved_namespace: "prod".to_string(),
            namespace: "prod".to_string(),
            count: 3,
            last_seen: Some(1_800_000_000_000),
            age: "5m".to_string(),
        },
        Some(EventLink {
            label: "Pod/api-0".to_string(),
            href: "/workloads/pods?select=prod/api-0".to_string(),
        }),
    );
    assert!(html.contains("data-panel=\"event\""), "{html}");
    assert!(html.contains("class=\"pill danger\""), "{html}");
    assert!(html.contains("Error"), "{html}");
    assert!(html.contains("Failed to pull image"), "{html}");
    assert!(html.contains("Pod/api-0"), "{html}");
    assert!(
        html.contains("data-goto=\"/workloads/pods?select=prod/api-0\""),
        "{html}"
    );
    assert!(html.contains("5m"), "{html}");
    assert!(!html.contains("insp-tabs"), "{html}");
    assert!(!html.contains("insp-tab-containers"), "{html}");
    assert!(!html.contains("qa-row"), "{html}");
    assert!(!html.contains("data-part=\"delete\""), "{html}");
    assert!(!html.contains("data-menu=\"actions\""), "{html}");
}
