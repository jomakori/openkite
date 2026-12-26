//! Inspector slide-over: header, tab strip and the seven panels.
//!
//! Markup follows the console prototype's `inspector` markup and class names (`insp-tabs`,
//! `kv-list`, `chip-list`, `ctr-card`, `chart-card`, `inst-list`, `ev-list`, `yaml`,
//! `qa-row`). Rules such as which tabs a kind has live in [`crate::inspector`]; this module
//! only renders them and wires events.

use dioxus::prelude::*;

use crate::access::{verb_for_action, Permissions};
use crate::dock_target::DOCK_OPEN;
use crate::inspector::{
    action_bar, default_schema, ActionBar, DetailState, EventLink, EventSummary, InspectorData,
    InspectorState, MetricCard, QuickAction, Range, ResourceLink, SchemaNode, Tab,
};
use crate::manifest_edit::{highlight_verbatim, ManifestEdit};
use crate::manifest_edit_view::ManifestEditor;
use crate::metrics::Series;

#[derive(Props, Clone, PartialEq)]
pub struct InspectorProps {
    /// Object name shown in the header.
    pub name: String,
    /// Singular kind label, e.g. `Pod`.
    pub kind_label: String,
    /// Catalogue kind key, e.g. `pods`. Drives the tab set and the action bar.
    pub kind: String,
    pub namespace: Option<String>,
    pub state: InspectorState,
    pub data: InspectorData,
    pub on_close: EventHandler<()>,
    pub on_tab: EventHandler<Tab>,
    pub on_action: EventHandler<String>,
    /// Follow a link from the Resources panel.
    pub on_goto: EventHandler<String>,
    /// Pick the chart window a metrics card plots. Absent when the shell keeps no window.
    #[props(default)]
    pub on_range: EventHandler<Range>,
    /// What the identity may do to this kind; an action it cannot perform is absent.
    #[props(default)]
    pub permissions: Permissions,
    /// Set for an event row: the panel renders the event itself, without tabs or actions.
    #[props(default)]
    pub event: Option<EventSummary>,
    /// Explicit link to the involved object, present only when its kind is served.
    #[props(default)]
    pub event_link: Option<EventLink>,
    /// YAML editor state while the user is editing this object's manifest.
    #[props(default)]
    pub manifest_edit: Option<ManifestEdit>,
    #[props(default)]
    pub on_manifest_edit: EventHandler<()>,
    #[props(default)]
    pub on_manifest_input: EventHandler<String>,
    #[props(default)]
    pub on_manifest_reset: EventHandler<()>,
    #[props(default)]
    pub on_manifest_dry_run: EventHandler<()>,
    #[props(default)]
    pub on_manifest_apply: EventHandler<()>,
    #[props(default)]
    pub on_manifest_cancel: EventHandler<()>,
}

/// Icon from the sprite.
fn icon(name: &'static str) -> Element {
    let href = format!("#i-{name}");
    rsx! {
        svg { class: "icon", use { href: "{href}" } }
    }
}

fn manifest_or_placeholder(
    data: &InspectorData,
    can_edit: bool,
    on_manifest_edit: EventHandler<()>,
) -> Element {
    // The manifest only exists once the detail request lands, so a failed request must
    // say so instead of spinning "Fetching manifest…" for the life of the panel.
    if let Some(manifest) = data.manifest.as_ref() {
        return rsx! {
            div { class: "yaml-bar",
                span { class: "mono", "{manifest.line_count()} lines" }
                if can_edit {
                    button {
                        r#type: "button",
                        class: "btn",
                        "data-part": "manifest-edit",
                        onclick: move |_| on_manifest_edit.call(()),
                        "Edit"
                    }
                } else {
                    span { class: "mono muted", "read only" }
                }
            }
            pre { class: "yaml", "data-yaml": "loaded",
                for segment in highlight_verbatim(&manifest.text) {
                    span { class: "{segment.class}", "{segment.text}" }
                }
            }
        };
    }
    if let Some(error) = data.detail_error.as_ref() {
        return rsx! {
            div { class: "yaml-bar",
                span { class: "mono muted", "Manifest unavailable" }
            }
            pre { class: "yaml", "data-yaml": "error", "{error}" }
        };
    }
    rsx! {
        div { class: "yaml-bar",
            span { class: "mono muted", "Fetching manifest…" }
        }
        pre { class: "yaml", "data-yaml": "pending", aria_busy: "true", "" }
    }
}

fn link_list(links: &[ResourceLink], on_goto: EventHandler<String>) -> Element {
    rsx! {
        ul { class: "inst-list",
            for link in links.iter() {
                li {
                    button {
                        r#type: "button",
                        class: "inst-link",
                        "data-goto": "{link.id}",
                        onclick: {
                            let id = link.id.clone();
                            move |_| on_goto.call(id.clone())
                        },
                        span { class: "mono", "{link.label}" }
                        if let Some(status) = link.status.clone() {
                            span { class: "muted", "{status}" }
                        }
                    }
                }
            }
        }
    }
}

fn overview_panel(data: &InspectorData, on_goto: EventHandler<String>) -> Element {
    let detail = &data.detail;
    let scheduling = &detail.scheduling;
    let has_scheduling = scheduling.node.is_some()
        || !scheduling.node_selector.is_empty()
        || !scheduling.tolerations.is_empty()
        || scheduling.affinity.is_some();
    rsx! {
        div { class: "kv-list", "data-panel": "overview",
            for (key , value) in detail.props.iter() {
                div { class: "kv-row", dt { "{key}" } dd { class: "mono", "{value}" } }
            }
        }
        if !detail.conditions.is_empty() {
            div { class: "insp-eyebrow", "Conditions" }
            ul { class: "cond-list",
                for (name , ok) in detail.conditions.iter() {
                    li { class: if *ok { "cond ok" } else { "cond warn" },
                        span { class: "dot" }
                        span { class: "mono", "{name}" }
                        span { class: "muted", if *ok { "True" } else { "False" } }
                    }
                }
            }
        }
        if !data.metrics.is_empty() {
            div { class: "insp-eyebrow", "Usage" }
            div { class: "gauge-row",
                for card in data.metrics.iter() {
                    div { class: "meter",
                        div { class: "meter-head",
                            span { "{card.label}" }
                            span { class: "mono", "{card.value}" }
                        }
                        if let Some(pct) = card.pct {
                            div { class: "meter-track",
                                span { class: "meter-fill", style: "width:{pct.min(100)}%" }
                            }
                        }
                    }
                }
            }
        }
        if !detail.labels.is_empty() {
            div { class: "insp-eyebrow", "Labels" }
            div { class: "chip-list",
                for (key , value) in detail.labels.iter() {
                    span { class: "label-chip", b { "{key}" } "={value}" }
                }
            }
        }
        if !detail.annotations.is_empty() {
            div { class: "insp-eyebrow", "Annotations" }
            div { class: "kv-list",
                for (key , value) in detail.annotations.iter() {
                    div { class: "kv-row", dt { "{key}" } dd { class: "mono", "{value}" } }
                }
            }
        }
        if has_scheduling {
            div { class: "insp-eyebrow", "Scheduling" }
            div { class: "kv-list", "data-panel": "scheduling",
                if let Some(node) = scheduling.node.clone() {
                    div { class: "kv-row", dt { "Node" } dd { class: "mono", "{node}" } }
                }
                if !scheduling.node_selector.is_empty() {
                    div { class: "kv-row",
                        dt { "Node selector" }
                        dd { class: "mono",
                            for (key , value) in scheduling.node_selector.iter() {
                                div { "{key}={value}" }
                            }
                        }
                    }
                }
                if !scheduling.tolerations.is_empty() {
                    div { class: "kv-row",
                        dt { "Tolerations" }
                        dd { class: "mono", "{scheduling.tolerations.join(\", \")}" }
                    }
                }
                if let Some(affinity) = scheduling.affinity.clone() {
                    div { class: "kv-row", dt { "Affinity" } dd { class: "mono", "{affinity}" } }
                }
            }
        }
        if !data.related.is_empty() {
            div { class: "insp-eyebrow", "Related pods" }
            {link_list(&data.related, on_goto)}
        }
    }
}

fn containers_panel(data: &InspectorData) -> Element {
    // The row carries no container list, so an empty list only means "none" once the
    // detail request has come back; before that it renders the same pending hint the
    // YAML pane shows instead of claiming the pod has no containers.
    let settle = if data.detail_state.pending() {
        rsx! {
            p { class: "empty-hint", aria_busy: "true", "data-detail": "pending",
                "Fetching containers…"
            }
        }
    } else if data.containers.is_empty() {
        rsx! {
            p { class: "empty-hint", "data-detail": "empty", "This object has no containers." }
        }
    } else {
        rsx! {}
    };
    rsx! {
        div { "data-panel": "containers",
            if let Some(error) = data.detail_error.clone() {
                p { class: "empty-hint", "data-detail": "error", "{error}" }
            }
            {settle}
            for ctr in data.containers.iter() {
                div { class: "ctr-card",
                    div { class: "ctr-head",
                        span { class: "ctr-name mono", "{ctr.name}" }
                        if ctr.ready {
                            span { class: "pill success", "Ready" }
                        } else {
                            span { class: "pill warn", "Not ready" }
                        }
                        span { class: "muted mono", "{ctr.restarts} restarts" }
                    }
                    div { class: "kv-list",
                        div { class: "kv-row", dt { "Image" } dd { class: "mono", "{ctr.image}" } }
                        div { class: "kv-row", dt { "Ports" } dd { class: "mono", "{ctr.ports}" } }
                        div { class: "kv-row", dt { "Requests" } dd { class: "mono", "{ctr.requests}" } }
                        div { class: "kv-row", dt { "Limits" } dd { class: "mono", "{ctr.limits}" } }
                        div { class: "kv-row", dt { "Liveness" } dd { class: "mono", "{ctr.liveness}" } }
                        div { class: "kv-row", dt { "Mounts" } dd { class: "mono", "{ctr.mounts}" } }
                    }
                }
            }
        }
    }
}

/// Whether `label`'s chart is unfolded.
fn is_open(open: &[String], label: &str) -> bool {
    open.iter().any(|entry| entry == label)
}

/// Flips one label's fold and returns whether it is open afterwards.
fn toggle_open(open: &mut Vec<String>, label: &str) -> bool {
    if let Some(index) = open.iter().position(|entry| entry == label) {
        open.remove(index);
        false
    } else {
        open.push(label.to_string());
        true
    }
}

#[derive(Props, Clone, PartialEq)]
struct MetricsPanelProps {
    metrics: Vec<MetricCard>,
    detail_state: DetailState,
    detail_error: Option<String>,
    detail_note: Option<String>,
    range: Range,
    #[props(default)]
    on_range: EventHandler<Range>,
}

#[derive(Props, Clone, PartialEq)]
struct MetricRowProps {
    card: MetricCard,
    /// Readings this row draws for the panel's window, oldest first.
    samples: Vec<u8>,
    expanded: bool,
    range: Range,
    on_toggle: EventHandler<String>,
    #[props(default)]
    on_range: EventHandler<Range>,
}

/// One usage card: a sparkline and its current value when folded, a range strip and a
/// full chart when open.
#[allow(non_snake_case)]
fn MetricRow(props: MetricRowProps) -> Element {
    let card = props.card.clone();
    // Both paths come from `Series`, so the drawn geometry is the model's. A lone sample
    // still yields geometry (a flat line), which is why the empty state is an explicit
    // two-sample check rather than "no geometry".
    let series = Series::with_samples(props.samples.iter().copied());
    let spark = series.geometry(72.0, 22.0);
    let chart = series.geometry_over(320.0, 124.0, 100.0);
    let plotted = series.len() >= 2;
    let expanded = props.expanded;
    let range = props.range;
    let on_range = props.on_range;
    let on_toggle = props.on_toggle;
    let label = card.label.clone();
    let reporting = card.reporting();
    let class = if expanded {
        "chart-card open"
    } else {
        "chart-card"
    };
    rsx! {
        figure {
            class: "{class}",
            "data-metric": "{label}",
            "data-scope": "object",
            figcaption {
                role: "button",
                tabindex: "0",
                "aria-expanded": if expanded { "true" } else { "false" },
                onclick: {
                    let label = label.clone();
                    move |_| on_toggle.call(label.clone())
                },
                onkeydown: {
                    let label = label.clone();
                    move |event: KeyboardEvent| {
                        let unfolds = match event.key() {
                            Key::Enter => true,
                            Key::Character(ref text) => text.as_str() == " ",
                            _ => false,
                        };
                        if unfolds {
                            on_toggle.call(label.clone());
                        }
                    }
                },
                span { class: "ct", "{label}" }
                span { class: "cs", "{card.value}" }
                if let Some(reporting) = reporting {
                    span { class: "cs muted", "{reporting}" }
                }
                span { class: "cd", "Details ›" }
                svg { class: "spark", view_box: "0 0 72 22",
                    if plotted {
                        if let Some(spark) = spark.as_ref() {
                            path { class: "area", d: "{spark.area}", fill: "currentColor", stroke: "none" }
                            path { class: "line", d: "{spark.line}", fill: "none", stroke: "currentColor" }
                        }
                    }
                }
            }
            if expanded {
                div { class: "yaml-bar",
                    div { class: "range-tabs", role: "group",
                        for option in Range::ALL.iter().copied() {
                            button {
                                r#type: "button",
                                "data-range": "{option.id()}",
                                "aria-pressed": if option == range { "true" } else { "false" },
                                onclick: move |_| on_range.call(option),
                                "{option.label()}"
                            }
                        }
                    }
                }
                div { class: "chart-wrap",
                    svg { class: "chart-svg", view_box: "0 0 320 124",
                        if plotted {
                            if let Some(chart) = chart.as_ref() {
                                path { class: "area", d: "{chart.area}", fill: "currentColor", stroke: "none" }
                                path { class: "line", d: "{chart.line}", fill: "none", stroke: "currentColor" }
                            }
                        }
                    }
                    if !plotted {
                        p { class: "spark-empty", "no samples yet" }
                    }
                }
            }
        }
    }
}

#[allow(non_snake_case)]
#[component]
fn MetricsPanel(props: MetricsPanelProps) -> Element {
    // Folds are keyed by label, so two cards open and close independently.
    let open = use_signal(Vec::<String>::new);

    // A cluster without a metrics-source reports nothing here; the panel says so in the
    // same empty-state style the Events pane uses rather than rendering a blank box.
    let settle = if let Some(error) = props.detail_error.clone() {
        rsx! {
            p { class: "empty-hint", "data-metrics": "error", "{error}" }
        }
    } else if props.detail_state.pending() {
        rsx! {
            p { class: "empty-hint", aria_busy: "true", "data-metrics": "pending",
                "Fetching usage…"
            }
        }
    } else if props.metrics.is_empty() {
        let note = props
            .detail_note
            .clone()
            .unwrap_or_else(|| "No metrics reported for this object.".to_string());
        rsx! {
            p { class: "empty-hint", "data-metrics": "unavailable", "{note}" }
        }
    } else {
        rsx! {}
    };

    let range = props.range;
    let on_range = props.on_range;
    let on_toggle = use_callback(move |label: String| {
        let mut open = open;
        toggle_open(&mut open.write(), &label);
    });
    let opened = open.read().clone();
    let rows: Vec<Element> = props
        .metrics
        .iter()
        .map(|card| {
            rsx! {
                MetricRow {
                    card: card.clone(),
                    samples: card.samples.clone(),
                    expanded: is_open(&opened, &card.label),
                    range,
                    on_toggle,
                    on_range,
                }
            }
        })
        .collect();
    rsx! {
        div { "data-panel": "metrics",
            {settle}
            div { class: "chart-grid compact",
                for row in rows { {row} }
            }
        }
    }
}

fn resources_panel(data: &InspectorData, on_goto: EventHandler<String>) -> Element {
    rsx! {
        div { "data-panel": "resources",
            if data.resources.is_empty() {
                p { class: "empty-hint", "Nothing references this object." }
            }
            ul { class: "inst-list",
                for link in data.resources.iter() {
                    li {
                        button {
                            r#type: "button",
                            class: "inst-link",
                            "data-goto": "{link.id}",
                            onclick: {
                                let id = link.id.clone();
                                move |_| on_goto.call(id.clone())
                            },
                            span { class: "mono", "{link.label}" }
                            if let Some(status) = link.status.clone() {
                                span { class: "muted", "{status}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn schema_nodes(nodes: &[SchemaNode], depth: usize) -> Element {
    rsx! {
        for node in nodes.iter() {
            div { class: "schema-row", "data-depth": "{depth}",
                span { class: "mono schema-name", "{node.name}" }
                span { class: "mono muted", "{node.ty}" }
                span { class: "schema-desc", "{node.description}" }
            }
            {schema_children(&node.children, depth + 1)}
        }
    }
}

/// Recursion helper kept out of `rsx!` so the nesting stays readable.
fn schema_children(nodes: &[SchemaNode], depth: usize) -> Element {
    if nodes.is_empty() {
        return rsx! {};
    }
    schema_nodes(nodes, depth)
}

fn schema_panel(data: &InspectorData) -> Element {
    let owned;
    let nodes = if data.schema.is_empty() {
        owned = default_schema();
        &owned[..]
    } else {
        &data.schema[..]
    };
    rsx! {
        div { "data-panel": "schema", {schema_nodes(nodes, 0)} }
    }
}

fn events_panel(data: &InspectorData) -> Element {
    // Events ride the same lazy request as the rest of the detail, so the empty sentence
    // is only true once that request has landed.
    let settle = if let Some(error) = data.detail_error.clone() {
        rsx! {
            p { class: "empty-hint", "data-events": "error", "{error}" }
        }
    } else if data.detail_state.pending() {
        rsx! {
            p { class: "empty-hint", aria_busy: "true", "data-events": "pending", "Fetching events…" }
        }
    } else if data.events.is_empty() {
        rsx! {
            p { class: "empty-hint", "data-events": "empty", "No events for this object." }
        }
    } else {
        rsx! {}
    };
    rsx! {
        div { "data-panel": "events",
            {settle}
            ul { class: "ev-list",
                for event in data.events.iter() {
                    li { class: if event.kind == "Warning" { "ev warn" } else { "ev" },
                        span { class: "dot" }
                        span { class: "ev-reason mono", "{event.reason}" }
                        if event.count > 1 {
                            span { class: "ev-count muted mono", "x{event.count}" }
                        }
                        span { class: "ev-msg", "{event.message}" }
                        span { class: "muted mono",
                            if event.span.is_empty() {
                                "{event.age}"
                            } else {
                                "{event.span} / {event.age}"
                            }
                        }
                    }
                }
            }
        }
    }
}

fn panel(
    tab: Tab,
    data: &InspectorData,
    range: Range,
    on_goto: EventHandler<String>,
    on_range: EventHandler<Range>,
    can_edit: bool,
    on_manifest_edit: EventHandler<()>,
) -> Element {
    let body = match tab {
        Tab::Overview => overview_panel(data, on_goto),
        Tab::Containers => containers_panel(data),
        Tab::Metrics => rsx! {
            MetricsPanel {
                metrics: data.metrics.clone(),
                detail_state: data.detail_state,
                detail_error: data.detail_error.clone(),
                detail_note: data.detail_note.clone(),
                range,
                on_range,
            }
        },
        Tab::Resources => resources_panel(data, on_goto),
        Tab::Instances => rsx! {
            div { "data-panel": "instances",
                if data.instances.is_empty() {
                    p { class: "empty-hint", "No instances found for this definition." }
                }
                {link_list(&data.instances, on_goto)}
            }
        },
        Tab::Details => rsx! {
            div { "data-panel": "details", class: "kv-list",
                if data.detail.props.is_empty() {
                    p { class: "empty-hint", "No additional details reported." }
                }
                for (key , value) in data.detail.props.iter() {
                    div { class: "kv-row", dt { "{key}" } dd { class: "mono", "{value}" } }
                }
            }
        },
        Tab::Schema => schema_panel(data),
        Tab::Yaml => {
            rsx! { div { "data-panel": "yaml", {manifest_or_placeholder(data, can_edit, on_manifest_edit)} } }
        }
        Tab::Events => events_panel(data),
    };
    rsx! {
        div { class: "insp-panel", role: "tabpanel", id: "insp-panel-{tab.id()}", {body} }
    }
}

fn action_menu_item(action: QuickAction, on_action: EventHandler<String>) -> Element {
    let class = if action.danger {
        "menu-item danger"
    } else {
        "menu-item"
    };
    rsx! {
        li { role: "none",
            button {
                r#type: "button",
                role: "menuitem",
                class: "{class}",
                "data-act": "{action.id}",
                onclick: move |_| on_action.call(action.id.to_string()),
                {icon(action.icon)}
                span { "{action.label}" }
            }
        }
    }
}

fn action_button(action: QuickAction, on_action: EventHandler<String>) -> Element {
    let class = if action.primary() {
        "btn btn-primary"
    } else if action.danger {
        "btn btn-danger"
    } else {
        "btn"
    };
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            "data-act": "{action.id}",
            onclick: move |_| on_action.call(action.id.to_string()),
            {icon(action.icon)}
            span { "{action.label}" }
        }
    }
}

/// An event's own inspector content: no tabs, no actions, just the event's fields and an
/// explicit link to the involved object when that kind has a page.
fn event_panel(
    event: &EventSummary,
    link: Option<&EventLink>,
    on_goto: EventHandler<String>,
) -> Element {
    let tone = match crate::table::severity_tone(&event.severity) {
        "warn" => "warn",
        "danger" => "danger",
        _ => "success",
    };
    let severity = if event.severity.is_empty() {
        "—".to_string()
    } else {
        event.severity.clone()
    };
    let namespace = if !event.namespace.is_empty() {
        event.namespace.clone()
    } else if !event.involved_namespace.is_empty() {
        event.involved_namespace.clone()
    } else {
        "—".to_string()
    };
    let involved = match (
        event.involved_kind.is_empty(),
        event.involved_name.is_empty(),
    ) {
        (false, false) => format!("{}/{}", event.involved_kind, event.involved_name),
        (true, false) => event.involved_name.clone(),
        (false, true) => event.involved_kind.clone(),
        (true, true) => "—".to_string(),
    };
    let last_seen = if !event.age.is_empty() {
        event.age.clone()
    } else {
        event
            .last_seen
            .map(|seen| seen.to_string())
            .unwrap_or_else(|| "—".to_string())
    };
    let link_element = link.map(|link| {
        let href = link.href.clone();
        rsx! {
            button {
                r#type: "button",
                class: "link-btn",
                "data-goto": "{link.href}",
                onclick: move |_| on_goto.call(href.clone()),
                "{link.label}"
            }
        }
    });
    rsx! {
        div { class: "insp-panel", "data-panel": "event",
            div { class: "kv-list",
                div { class: "kv-row",
                    dt { "Severity" }
                    dd { span { class: "pill {tone}", "{severity}" } }
                }
                div { class: "kv-row", dt { "Reason" } dd { class: "mono", "{event.reason}" } }
                div { class: "kv-row", dt { "Message" } dd { "{event.message}" } }
                div { class: "kv-row",
                    dt { "Involved" }
                    dd {
                        if let Some(link) = link_element {
                            {link}
                        } else {
                            span { class: "mono", "{involved}" }
                        }
                    }
                }
                div { class: "kv-row", dt { "Namespace" } dd { class: "mono", "{namespace}" } }
                div { class: "kv-row", dt { "Count" } dd { class: "mono", "{event.count}" } }
                div { class: "kv-row", dt { "Last seen" } dd { class: "mono", "{last_seen}" } }
            }
        }
    }
}

/// Inline display override for the inspector scrim. `wire_inspector` shows the scrim only on
/// narrow screens, and the dock's open state is reactive here so it can step aside under it.
fn scrim_style(dock_open: bool) -> &'static str {
    if dock_open {
        "display:none"
    } else {
        ""
    }
}

#[allow(non_snake_case)]
pub fn Inspector(props: InspectorProps) -> Element {
    let tabs = crate::inspector::visible_tabs(&props.kind, &props.data);
    let active = if tabs.contains(&props.state.tab) {
        props.state.tab
    } else {
        tabs.first().copied().unwrap_or(Tab::Overview)
    };
    let open = props.state.is_open();
    let can_edit = props.permissions.allows(crate::access::Verb::Update);
    // The dock layers over the inspector on narrow screens. Its own backdrop would cover the
    // dock with the full-bleed sheet behind it, so the scrim yields while the dock is open.
    let scrim_style = scrim_style(DOCK_OPEN());
    let offered = action_bar(&props.kind);
    let allowed = |action: &QuickAction| props.permissions.allows(verb_for_action(action.id));
    let bar = ActionBar {
        left: offered.left.into_iter().filter(allowed).collect(),
        right: offered.right.into_iter().filter(allowed).collect(),
        menu: offered.menu.into_iter().filter(allowed).collect(),
    };
    let on_action = props.on_action;
    let left_buttons: Vec<Element> = bar
        .left
        .iter()
        .map(|action| action_button(*action, on_action))
        .collect();
    let right_buttons: Vec<Element> = bar
        .right
        .iter()
        .map(|action| action_button(*action, on_action))
        .collect();
    let menu_items: Vec<Element> = bar
        .menu
        .iter()
        .map(|action| action_menu_item(*action, on_action))
        .collect();
    let on_tab = props.on_tab;
    let on_close = props.on_close;
    let on_goto = props.on_goto;
    let class = if open { "inspector open" } else { "inspector" };
    let ns = props.namespace.clone().unwrap_or_else(|| "—".to_string());

    rsx! {
        // The scrim is a phone-only presentation. Markup cannot decide that: the server does
        // not know the viewport, and a `show` baked into the open state would put a
        // z-index 65 blocker over the table at desktop width, where a row click has to reach
        // the row and switch the panel. `wire_inspector` adds `show` below the shell's
        // narrow breakpoint, the same breakpoint that makes the panel a full-bleed sheet.
        button {
            r#type: "button",
            id: "inspectorScrim",
            class: "inspector-scrim",
            style: scrim_style,
            "data-part": "scrim",
            aria_hidden: if scrim_style.is_empty() { "false" } else { "true" },
            aria_label: "Close the inspector",
            onclick: move |_| on_close.call(()),
        }
        aside {
            class: "{class}",
            id: "inspector",
            "data-open": "{open}",
            "aria-hidden": if open { "false" } else { "true" },
            div { class: "insp-handle", aria_hidden: "true" }
            header { class: "inspector-header",
                div { class: "insp-title",
                    span { class: "insp-eyebrow mono", "{ns}" }
                    h2 { id: "inspectorName", class: "mono", "{props.name}" }
                    span { id: "inspectorKind", class: "muted", "{props.kind_label}" }
                }
                div { class: "insp-tools",
                    if props.event.is_none() {
                        button {
                            r#type: "button",
                            class: "btn btn-ghost",
                            "data-part": "copy-name",
                            title: "Copy the object name",
                            onclick: move |_| on_action.call("copy-name".to_string()),
                            {icon("copy")}
                            span { "Copy" }
                        }
                        button {
                            r#type: "button",
                            class: "btn btn-ghost btn-danger",
                            "data-part": "delete",
                            title: "Delete this object",
                            onclick: move |_| on_action.call("delete".to_string()),
                            {icon("trash")}
                            span { "Delete" }
                        }
                        details { class: "insp-head-more", "data-part": "head-more",
                            summary {
                                class: "btn btn-ghost",
                                aria_label: "More actions for this object",
                                title: "More actions",
                                {icon("kebab")}
                            }
                            div { class: "insp-head-menu",
                                button {
                                    r#type: "button",
                                    class: "insp-head-item",
                                    "data-part": "head-copy-name",
                                    onclick: move |_| on_action.call("copy-name".to_string()),
                                    {icon("copy")}
                                    span { "Copy name" }
                                }
                                button {
                                    r#type: "button",
                                    class: "insp-head-item danger",
                                    "data-part": "head-delete",
                                    onclick: move |_| on_action.call("delete".to_string()),
                                    {icon("trash")}
                                    span { "Delete" }
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "btn btn-ghost",
                        "data-part": "close",
                        aria_label: "Close",
                        onclick: move |_| on_close.call(()),
                        {icon("close")}
                    }
                }
            }
            if let Some(edit) = props.manifest_edit.clone() {
                div { class: "inspector-body", style: "touch-action: pan-y",
                    ManifestEditor {
                        title: format!("{} / {}", props.kind_label, props.name),
                        edit,
                        on_input: props.on_manifest_input,
                        on_dry_run: props.on_manifest_dry_run,
                        on_apply: props.on_manifest_apply,
                        on_reset: props.on_manifest_reset,
                        on_close: props.on_manifest_cancel,
                    }
                }
            } else if let Some(event) = props.event.clone() {
                div { class: "inspector-body", style: "touch-action: pan-y",
                    {event_panel(&event, props.event_link.as_ref(), on_goto)}
                }
            } else {
                div { class: "qa-row",
                    div { class: "qa-left",
                        for button in left_buttons { {button} }
                    }
                    div { class: "qa-right",
                        for button in right_buttons { {button} }
                        if !bar.menu.is_empty() {
                            div {
                                class: if props.state.menu_open { "menu-wrap open" } else { "menu-wrap" },
                                button {
                                    r#type: "button",
                                    class: "btn btn-ghost",
                                    "data-part": "more",
                                    aria_haspopup: "menu",
                                    "aria-expanded": if props.state.menu_open { "true" } else { "false" },
                                    onclick: move |_| on_action.call("more".to_string()),
                                    {icon("kebab")}
                                }
                                ul { class: "menu", role: "menu", "data-menu": "actions",
                                    for item in menu_items { {item} }
                                }
                            }
                        }
                    }
                }
                div { class: "insp-tabs", role: "tablist", "aria-label": "Inspector sections",
                    for tab in tabs.iter().copied() {
                        button {
                            r#type: "button",
                            class: if tab == active { "insp-tab active" } else { "insp-tab" },
                            role: "tab",
                            id: "insp-tab-{tab.id()}",
                            "data-tab": "{tab.id()}",
                            "aria-selected": if tab == active { "true" } else { "false" },
                            "aria-controls": "insp-panel-{tab.id()}",
                            onclick: move |_| on_tab.call(tab),
                            "{tab.label()}"
                        }
                    }
                }
                div { class: "inspector-body", style: "touch-action: pan-y",
                    {panel(active, &props.data, props.state.range, on_goto, props.on_range, can_edit, props.on_manifest_edit)}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Props, Clone, PartialEq)]
    struct InspectorHarnessProps {
        manifest: bool,
        event: bool,
    }

    #[allow(non_snake_case)]
    fn InspectorHarness(props: InspectorHarnessProps) -> Element {
        let on_close = use_callback(|_: ()| {});
        let on_tab = use_callback(|_: Tab| {});
        let on_action = use_callback(|_: String| {});
        let on_goto = use_callback(|_: String| {});
        rsx! {
            Inspector {
                name: "pod-1".to_string(),
                kind_label: "Pod".to_string(),
                kind: "pods".to_string(),
                namespace: None,
                state: InspectorState::default(),
                data: InspectorData::default(),
                on_close,
                on_tab,
                on_action,
                on_goto,
                manifest_edit: if props.manifest { Some(ManifestEdit::default()) } else { None },
                event: if props.event { Some(EventSummary::default()) } else { None },
            }
        }
    }

    fn render_inspector(manifest: bool, event: bool) -> String {
        let mut dom =
            VirtualDom::new_with_props(InspectorHarness, InspectorHarnessProps { manifest, event });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn every_inspector_body_keeps_vertical_touch_scrolling() {
        for (manifest, event) in [(false, false), (true, false), (false, true)] {
            let html = render_inspector(manifest, event);
            assert_eq!(
                html.matches("style=\"touch-action: pan-y\"").count(),
                1,
                "manifest={manifest} event={event}: {html}"
            );
            assert!(
                html.contains("class=\"inspector-body\" style=\"touch-action: pan-y\""),
                "manifest={manifest} event={event}: {html}"
            );
        }
    }

    #[derive(Props, Clone, PartialEq)]
    struct RowHarnessProps {
        card: MetricCard,
        samples: Vec<u8>,
        expanded: bool,
        range: Range,
    }

    /// Handlers only exist inside a render runtime, so rows render through a harness
    /// rather than being constructed in the test body.
    #[allow(non_snake_case)]
    fn RowHarness(props: RowHarnessProps) -> Element {
        let on_toggle = use_callback(|_: String| {});
        let on_range = use_callback(|_: Range| {});
        rsx! {
            MetricRow {
                card: props.card.clone(),
                samples: props.samples.clone(),
                expanded: props.expanded,
                range: props.range,
                on_toggle,
                on_range,
            }
        }
    }

    #[derive(Props, Clone, PartialEq)]
    struct PanelHarnessProps {
        metrics: Vec<MetricCard>,
    }

    #[allow(non_snake_case)]
    fn PanelHarness(props: PanelHarnessProps) -> Element {
        let on_range = use_callback(|_: Range| {});
        rsx! {
            MetricsPanel {
                metrics: props.metrics.clone(),
                detail_state: DetailState::Loaded,
                detail_error: None,
                detail_note: None,
                range: Range::OneHour,
                on_range,
            }
        }
    }

    fn render_row(card: MetricCard, samples: Vec<u8>, expanded: bool, range: Range) -> String {
        let mut dom = VirtualDom::new_with_props(
            RowHarness,
            RowHarnessProps {
                card,
                samples,
                expanded,
                range,
            },
        );
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    fn render_panel(metrics: Vec<MetricCard>) -> String {
        let mut dom = VirtualDom::new_with_props(PanelHarness, PanelHarnessProps { metrics });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[derive(Props, Clone, PartialEq)]
    struct OverviewHarnessProps {
        metrics: Vec<MetricCard>,
    }

    #[allow(non_snake_case)]
    fn OverviewHarness(props: OverviewHarnessProps) -> Element {
        let on_goto = EventHandler::new(|_: String| {});
        overview_panel(
            &InspectorData {
                metrics: props.metrics.clone(),
                ..InspectorData::default()
            },
            on_goto,
        )
    }

    fn render_overview(metrics: Vec<MetricCard>) -> String {
        let mut dom = VirtualDom::new_with_props(OverviewHarness, OverviewHarnessProps { metrics });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[derive(Props, Clone, PartialEq)]
    struct EventsHarnessProps {
        data: InspectorData,
    }

    #[allow(non_snake_case)]
    fn EventsHarness(props: EventsHarnessProps) -> Element {
        events_panel(&props.data)
    }

    fn render_events(data: InspectorData) -> String {
        let mut dom = VirtualDom::new_with_props(EventsHarness, EventsHarnessProps { data });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    fn card(label: &str, value: &str, samples: &[u8]) -> MetricCard {
        MetricCard {
            label: label.to_string(),
            value: value.to_string(),
            pct: samples.last().copied(),
            samples: samples.to_vec(),
            reported: 1,
            wanted: 1,
        }
    }

    #[test]
    fn the_inspector_scrim_yields_to_the_open_dock() {
        assert_eq!(scrim_style(false), "");
        assert_eq!(scrim_style(true), "display:none");
    }

    #[test]
    fn two_cards_fold_independently() {
        let mut open = Vec::new();
        assert!(toggle_open(&mut open, "CPU"));
        assert!(!is_open(&open, "Memory"));
        assert!(toggle_open(&mut open, "Memory"));
        assert!(is_open(&open, "CPU") && is_open(&open, "Memory"));
        // Closing one leaves the other alone.
        assert!(!toggle_open(&mut open, "CPU"));
        assert!(!is_open(&open, "CPU"));
        assert!(is_open(&open, "Memory"));
    }

    #[test]
    fn a_lone_sample_says_there_are_no_samples_yet() {
        let html = render_row(card("CPU", "180m", &[40]), vec![40], true, Range::OneHour);
        assert!(html.contains("class=\"chart-svg\""), "frame stays: {html}");
        assert!(html.contains("no samples yet"), "{html}");
        assert!(
            !html.contains("class=\"line\""),
            "one reading has no slope to draw: {html}"
        );
    }

    #[test]
    fn two_samples_draw_the_chart_line() {
        let html = render_row(
            card("CPU", "180m", &[40, 55]),
            vec![40, 55],
            true,
            Range::OneHour,
        );
        assert!(html.contains("class=\"line\""), "{html}");
        assert!(!html.contains("no samples yet"), "{html}");
    }

    #[test]
    fn a_folded_card_keeps_the_chart_collapsed() {
        let html = render_row(
            card("CPU", "180m", &[40, 55]),
            vec![40, 55],
            false,
            Range::OneHour,
        );
        assert!(html.contains("class=\"spark\""), "{html}");
        assert!(!html.contains("class=\"chart-svg\""), "{html}");
        assert!(!html.contains("range-tabs"), "{html}");
        assert!(html.contains("aria-expanded=\"false\""), "{html}");
    }

    #[test]
    fn a_partial_aggregate_says_how_many_pods_reported() {
        let partial = MetricCard {
            reported: 2,
            wanted: 5,
            ..card("Memory", "420Mi", &[30, 42])
        };
        let html = render_row(partial, vec![30, 42], false, Range::OneHour);
        assert!(html.contains("2/5 pods reporting"), "{html}");
    }

    #[test]
    fn a_whole_aggregate_carries_no_reporting_note() {
        let html = render_row(
            card("Memory", "420Mi", &[30, 42]),
            vec![30, 42],
            false,
            Range::OneHour,
        );
        assert!(!html.contains("pods reporting"), "{html}");
    }

    #[test]
    fn exactly_one_range_chip_is_pressed() {
        let html = render_row(
            card("CPU", "180m", &[40, 55]),
            vec![40, 55],
            true,
            Range::SixHours,
        );
        assert_eq!(html.matches("aria-pressed=\"true\"").count(), 1, "{html}");
        assert!(html.contains("data-range=\"6h\""), "{html}");
        for id in ["15m", "1h", "24h"] {
            assert!(
                html.contains(&format!("data-range=\"{id}\" aria-pressed=\"false\"")),
                "chip {id} is not pressed: {html}"
            );
        }
    }

    #[test]
    fn the_panel_renders_one_chart_card_per_metric() {
        let html = render_panel(vec![
            card("CPU", "180m", &[10, 20]),
            card("Memory", "420Mi", &[30, 40]),
        ]);
        assert_eq!(html.matches("class=\"chart-card\"").count(), 2, "{html}");
        assert!(html.contains("data-scope=\"object\""), "{html}");
        assert!(
            !html.contains("gauge-row") && !html.contains("meter"),
            "the bar gauges are gone: {html}"
        );
    }

    #[test]
    fn the_panel_plots_exactly_the_servers_samples() {
        let cpu = card("CPU", "180m", &[10, 20, 30]);
        let panel = render_panel(vec![cpu.clone()]);
        let row = render_row(cpu.clone(), cpu.samples.clone(), false, Range::OneHour);
        assert!(
            panel.contains(&row),
            "the card draws its own samples: {panel}"
        );
    }

    #[test]
    fn events_empty_hint_does_not_claim_a_time_window() {
        let empty = render_events(InspectorData {
            detail_state: DetailState::Loaded,
            ..InspectorData::default()
        });
        assert!(empty.contains("No events for this object."), "{empty}");
        assert!(!empty.contains("15 minutes"), "{empty}");

        let pending = render_events(InspectorData {
            detail_state: DetailState::Loading,
            ..InspectorData::default()
        });
        assert!(pending.contains("Fetching events"), "{pending}");

        let failed = render_events(InspectorData {
            detail_state: DetailState::Failed,
            detail_error: Some("events could not be read".to_owned()),
            ..InspectorData::default()
        });
        assert!(failed.contains("events could not be read"), "{failed}");
    }

    #[test]
    fn overview_keeps_the_usage_gauge_row() {
        let html = render_overview(vec![
            card("CPU", "180m", &[10, 20]),
            card("Memory", "420Mi", &[30, 40]),
        ]);
        assert!(html.contains("gauge-row"), "{html}");
        assert!(html.contains(">Usage<"), "{html}");
        assert_eq!(html.matches("class=\"meter\"").count(), 2, "{html}");
        assert!(html.contains("width:20%"), "{html}");
    }

    #[test]
    fn a_card_without_a_request_draws_no_meter_track() {
        let mut no_request = card("CPU", "180m of no request", &[]);
        no_request.pct = None;
        let html = render_overview(vec![no_request]);
        assert!(html.contains("class=\"meter\""), "{html}");
        assert!(
            !html.contains("meter-track"),
            "a missing request omits the meter: {html}"
        );
        assert!(!html.contains("width:0%"), "{html}");
    }
}
