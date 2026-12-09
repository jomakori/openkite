//! Inspector slide-over: header, tab strip and the seven panels.
//!
//! Markup follows the console prototype's `inspector` markup and class names (`insp-tabs`,
//! `kv-list`, `chip-list`, `ctr-card`, `chart-card`, `inst-list`, `ev-list`, `yaml`,
//! `qa-row`). Rules such as which tabs a kind has live in [`crate::inspector`]; this module
//! only renders them and wires events.

use std::collections::HashMap;

use dioxus::prelude::*;

use crate::access::{verb_for_action, Permissions};
use crate::inspector::{
    action_bar, default_schema, ActionBar, DetailState, InspectorData, InspectorState, MetricCard,
    QuickAction, Range, SchemaNode, Tab,
};
use crate::metrics::{Series, SAMPLE_CAP};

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
}

/// Icon from the sprite.
fn icon(name: &'static str) -> Element {
    let href = format!("#i-{name}");
    rsx! {
        svg { class: "icon", use { href: "{href}" } }
    }
}

fn manifest_or_placeholder(data: &InspectorData) -> Element {
    // The manifest only exists once the detail request lands, so a failed request must
    // say so instead of spinning "Fetching manifest…" for the life of the panel.
    if let Some(manifest) = data.manifest.as_ref() {
        return rsx! {
            div { class: "yaml-bar",
                span { class: "mono", "{manifest.line_count()} lines" }
                span { class: "mono muted", "read only" }
            }
            pre { class: "yaml", "data-yaml": "loaded", "{manifest.text}" }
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

fn overview_panel(data: &InspectorData) -> Element {
    let detail = &data.detail;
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

/// One card as it arrived (label, value, percent, samples), enough to tell a fresh refresh
/// from a repeated one.
type CardSignature = Vec<(String, String, u8, Vec<u8>)>;

/// Sample history the metrics panel accumulates across refreshes, keyed by card label.
///
/// Observations carry no timestamps, so a window is bucketed by order: the newest quarter,
/// half, three quarters or all of the accumulated readings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MetricHistory {
    by_label: HashMap<String, Vec<u8>>,
    /// The refresh this history last folded in, so a repeated identical one adds nothing.
    seen: Option<CardSignature>,
}

impl MetricHistory {
    /// Folds one refresh of cards in; returns whether it carried anything new.
    pub fn observe(&mut self, cards: &[MetricCard]) -> bool {
        let signature: CardSignature = cards
            .iter()
            .map(|card| {
                (
                    card.label.clone(),
                    card.value.clone(),
                    card.pct,
                    card.samples.clone(),
                )
            })
            .collect();
        if self.seen.as_ref() == Some(&signature) {
            return false;
        }
        self.seen = Some(signature);
        for card in cards {
            let Some(latest) = card.samples.last().copied() else {
                continue;
            };
            let history = self.by_label.entry(card.label.clone()).or_default();
            // The first refresh seeds the window the server already had; later ones add
            // the reading that just arrived rather than replaying the whole window.
            if history.is_empty() {
                history.extend_from_slice(&card.samples);
            } else {
                history.push(latest);
            }
            if history.len() > SAMPLE_CAP {
                let excess = history.len() - SAMPLE_CAP;
                history.drain(..excess);
            }
        }
        true
    }

    /// The samples a card draws for `range`: accumulated history when there is any,
    /// otherwise the window the card itself carried.
    pub fn window(&self, card: &MetricCard, range: Range) -> Vec<u8> {
        let samples = match self.by_label.get(&card.label) {
            Some(history) if !history.is_empty() => history.as_slice(),
            _ => card.samples.as_slice(),
        };
        let quarters = match range {
            Range::FifteenMinutes => 1,
            Range::OneHour => 2,
            Range::SixHours => 3,
            Range::OneDay => 4,
        };
        let keep = samples.len().saturating_mul(quarters).div_ceil(4);
        samples[samples.len() - keep..].to_vec()
    }

    /// Readings kept for a label, oldest first.
    pub fn samples(&self, label: &str) -> &[u8] {
        self.by_label
            .get(label)
            .map(Vec::as_slice)
            .unwrap_or_default()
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
    let mut history = use_signal(MetricHistory::default);
    // Folding the refresh in during render keeps the buffer and the markup in step; the
    // signature guard makes a repeated identical refresh a no-op rather than a loop.
    let _ = history.write().observe(&props.metrics);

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
    let rows: Vec<Element> = {
        let accumulated = history.read();
        props
            .metrics
            .iter()
            .map(|card| {
                rsx! {
                    MetricRow {
                        card: card.clone(),
                        samples: accumulated.window(card, range),
                        expanded: is_open(&opened, &card.label),
                        range,
                        on_toggle,
                        on_range,
                    }
                }
            })
            .collect()
    };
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
            p { class: "empty-hint", "data-events": "empty", "No events in the last 15 minutes." }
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
) -> Element {
    let body = match tab {
        Tab::Overview => overview_panel(data),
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
        Tab::Schema => schema_panel(data),
        Tab::Yaml => {
            rsx! { div { "data-panel": "yaml", {manifest_or_placeholder(data)} } }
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

#[allow(non_snake_case)]
pub fn Inspector(props: InspectorProps) -> Element {
    let tabs = crate::inspector::tabs_for(&props.kind);
    let active = props.state.tab;
    let open = props.state.is_open();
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
            "data-part": "scrim",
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
            div { class: "inspector-body",
                {panel(active, &props.data, props.state.range, on_goto, props.on_range)}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn card(label: &str, value: &str, samples: &[u8]) -> MetricCard {
        MetricCard {
            label: label.to_string(),
            value: value.to_string(),
            pct: samples.last().copied().unwrap_or(0),
            samples: samples.to_vec(),
            reported: 1,
            wanted: 1,
        }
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
    fn history_grows_with_each_refresh_that_changed() {
        let mut history = MetricHistory::default();
        assert!(history.observe(&[card("CPU", "180m", &[10])]));
        assert_eq!(history.samples("CPU"), &[10]);
        assert!(history.observe(&[card("CPU", "190m", &[10, 20])]));
        assert_eq!(history.samples("CPU"), &[10, 20]);
    }

    #[test]
    fn a_repeated_identical_refresh_adds_nothing() {
        let mut history = MetricHistory::default();
        let refresh = [card("CPU", "180m", &[10, 20])];
        assert!(history.observe(&refresh));
        assert!(!history.observe(&refresh), "the same refresh is a no-op");
        assert_eq!(history.samples("CPU"), &[10, 20]);
    }

    #[test]
    fn history_caps_at_the_sample_cap_and_drops_the_oldest() {
        let mut history = MetricHistory::default();
        for sample in 0..(SAMPLE_CAP as u8 + 10) {
            history.observe(&[card("CPU", "180m", &[sample])]);
        }
        let kept = history.samples("CPU");
        assert_eq!(kept.len(), SAMPLE_CAP);
        assert_eq!(kept.last().copied(), Some(SAMPLE_CAP as u8 + 9));
        assert_eq!(
            kept.first().copied(),
            Some(10),
            "the oldest readings aged out"
        );
    }

    #[test]
    fn a_refresh_leaves_the_labels_it_did_not_carry_alone() {
        let mut history = MetricHistory::default();
        history.observe(&[card("CPU", "180m", &[10]), card("Memory", "420Mi", &[30])]);
        history.observe(&[card("CPU", "190m", &[10, 20])]);
        assert_eq!(history.samples("CPU"), &[10, 20]);
        assert_eq!(history.samples("Memory"), &[30], "Memory was not refreshed");
    }

    #[test]
    fn a_window_takes_the_newest_slice_of_the_history() {
        let mut history = MetricHistory::default();
        let samples: Vec<u8> = (0..8).collect();
        let cpu = card("CPU", "180m", &samples);
        history.observe(std::slice::from_ref(&cpu));
        assert_eq!(history.window(&cpu, Range::FifteenMinutes), vec![6, 7]);
        assert_eq!(history.window(&cpu, Range::OneHour), vec![4, 5, 6, 7]);
        assert_eq!(
            history.window(&cpu, Range::SixHours),
            vec![2, 3, 4, 5, 6, 7]
        );
        assert_eq!(history.window(&cpu, Range::OneDay), samples);
    }

    #[test]
    fn a_card_without_history_draws_its_own_samples() {
        let history = MetricHistory::default();
        let cpu = card("CPU", "180m", &[5, 6, 7, 8]);
        assert_eq!(history.window(&cpu, Range::OneHour), vec![7, 8]);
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
}
