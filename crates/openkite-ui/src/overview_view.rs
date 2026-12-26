//! Overview board render layer: bands, cards, the edit bar and the widget tray.
//!
//! Layout rules live in [`crate::overview`]; this module only turns a layout plus
//! fetched rows into markup and reports what the user clicked.

use dioxus::prelude::*;

use crate::chart::{WorkloadChart, WorkloadSeries};
use crate::metrics::{MetricsView, Series};

use crate::overview::{
    drag_moved, drag_start_allowed, Attention, BoardAction, EventFilter, EventRow, Group, Lane,
    OverviewData, OverviewLayout, Size, WidgetId, HEAD_TOUCH_LONG_PRESS_MS,
};

/// Active pointer drag: which widget, which pointer, where it started and where
/// it is now. `active` turns true only after the 3 px mouse / 6 px touch
/// threshold is crossed.
#[derive(Clone, Copy, PartialEq)]
struct DragState {
    id: WidgetId,
    pointer_id: i32,
    start_x: f64,
    start_y: f64,
    x: f64,
    y: f64,
    touch: bool,
    active: bool,
    /// Lane the drag started in, for same-lane reorders where no lane
    /// `pointerenter` fires before drop.
    source_lane: Option<Lane>,
}

/// Delay before a press may start a drag. Grip presses and mouse presses on
/// the panel head start at zero; touch presses on the head wait out the
/// long-press gate.
fn drag_start_delay_ms(from_head: bool, pointer_type: &str) -> u64 {
    if drag_start_allowed(from_head, pointer_type, 0) {
        0
    } else {
        HEAD_TOUCH_LONG_PRESS_MS
    }
}

fn capture_pointer(pointer_id: i32) {
    pointer_capture("setPointerCapture", pointer_id);
}

fn release_pointer(pointer_id: i32) {
    pointer_capture("releasePointerCapture", pointer_id);
}

fn pointer_capture(method: &'static str, pointer_id: i32) {
    let script = format!(
        "try {{ const board = document.querySelector('section.overview'); \
         if (board) board.{method}({pointer_id}); }} catch (error) {{}}"
    );
    spawn(async move {
        let _ = dioxus::document::eval(&script).await;
    });
}

/// Pointer drag controller owned by the Overview board. Grip presses start
/// immediately; panel-head touch presses wait for the long-press timer.
#[derive(Clone, Copy, PartialEq)]
struct DragCtx {
    state: Signal<Option<DragState>>,
    drop_lane: Signal<Option<Lane>>,
    drop_before: Signal<Option<WidgetId>>,
    hold: Signal<u64>,
    enabled: bool,
}

impl DragCtx {
    fn is_active(self, id: WidgetId) -> bool {
        let state = self.state.read();
        (*state)
            .map(|state| state.id == id && state.active)
            .unwrap_or(false)
    }

    fn next_hold(mut self) -> u64 {
        let token = (*self.hold.peek()).wrapping_add(1);
        self.hold.set(token);
        token
    }

    fn begin(self, id: WidgetId, evt: PointerEvent, from_head: bool, source_lane: Option<Lane>) {
        if !self.enabled {
            return;
        }
        let point = evt.client_coordinates();
        let pointer_type = evt.pointer_type();
        let pointer_id = evt.pointer_id();
        let touch = pointer_type.eq_ignore_ascii_case("touch");
        let delay_ms = drag_start_delay_ms(from_head, &pointer_type);
        let token = self.next_hold();
        capture_pointer(pointer_id);
        if delay_ms == 0 {
            self.start(id, pointer_id, point.x, point.y, touch, source_lane);
            return;
        }
        let drag = self;
        spawn(async move {
            let script = format!("new Promise((done) => setTimeout(done, {delay_ms}))");
            let _ = dioxus::document::eval(&script).await;
            if *drag.hold.peek() != token {
                return;
            }
            if !drag_start_allowed(from_head, &pointer_type, HEAD_TOUCH_LONG_PRESS_MS) {
                return;
            }
            drag.start(id, pointer_id, point.x, point.y, touch, source_lane);
        });
    }

    fn start(
        mut self,
        id: WidgetId,
        pointer_id: i32,
        x: f64,
        y: f64,
        touch: bool,
        source_lane: Option<Lane>,
    ) {
        self.state.set(Some(DragState {
            id,
            pointer_id,
            start_x: x,
            start_y: y,
            x,
            y,
            touch,
            active: false,
            source_lane,
        }));
        self.drop_lane.set(None);
        self.drop_before.set(None);
    }

    fn moved(mut self, evt: &PointerEvent) {
        let Some(mut current) = *self.state.read() else {
            return;
        };
        if current.pointer_id != evt.pointer_id() {
            return;
        }
        let point = evt.client_coordinates();
        current.x = point.x;
        current.y = point.y;
        if !current.active {
            current.active = drag_moved(
                current.start_x,
                current.start_y,
                point.x,
                point.y,
                if current.touch { "touch" } else { "mouse" },
            );
        }
        self.state.set(Some(current));
    }

    fn finish(mut self) -> Option<(WidgetId, Lane, Option<WidgetId>)> {
        let current = *self.state.read();
        let lane = *self.drop_lane.read();
        let before = *self.drop_before.read();
        self.next_hold();
        self.state.set(None);
        self.drop_lane.set(None);
        self.drop_before.set(None);
        drop_outcome(current, lane, before)
    }

    fn cancel(mut self) {
        self.next_hold();
        self.state.set(None);
        self.drop_lane.set(None);
        self.drop_before.set(None);
    }
}

/// Resolves a drag that became active into its drop target. A same-lane reorder
/// may never see a lane `pointerenter`, so it falls back to the lane the drag
/// started in; an explicit drop lane always wins.
fn drop_outcome(
    current: Option<DragState>,
    drop_lane: Option<Lane>,
    drop_before: Option<WidgetId>,
) -> Option<(WidgetId, Lane, Option<WidgetId>)> {
    let current = current?;
    if !current.active {
        return None;
    }
    let lane = drop_lane.or(current.source_lane);
    lane.map(|lane| {
        (
            current.id,
            lane,
            drop_before.filter(|other| *other != current.id),
        )
    })
}

#[derive(Props, Clone, PartialEq)]
pub struct OverviewProps {
    pub layout: OverviewLayout,
    pub data: OverviewData,
    pub namespaces: Vec<String>,
    pub on_action: EventHandler<BoardAction>,
}

#[component]
pub fn Overview(props: OverviewProps) -> Element {
    let action = props.on_action;
    let layout = props.layout.clone();
    let data = props.data.clone().scoped(&props.namespaces);
    let editing = layout.editing;
    let groups = layout.groups();
    let drag_state = use_signal(|| None::<DragState>);
    let drop_lane = use_signal(|| None::<Lane>);
    let drop_before = use_signal(|| None::<WidgetId>);
    let metric_detail = use_signal(|| None::<(String, String)>);
    let mut drag = DragCtx {
        state: drag_state,
        drop_lane,
        drop_before,
        hold: use_signal(|| 0_u64),
        enabled: editing,
    };
    let dragging = drag_state.read().is_some();
    let open_metric = metric_detail.read().clone();
    let scope_label = if props.namespaces.is_empty() {
        "Cluster".to_owned()
    } else {
        format!("Namespaces: {}", props.namespaces.join(", "))
    };

    rsx! {
        section { class: if dragging { "overview is-dragging" } else { "overview" },
            "aria-label": "Cluster overview",
            onpointermove: move |evt: PointerEvent| drag.moved(&evt),
            onpointerup: move |evt: PointerEvent| {
                release_pointer(evt.pointer_id());
                if let Some((id, lane, before)) = drag.finish() {
                    action.call(BoardAction::Drop { id, lane, before });
                }
            },
            onpointercancel: move |evt: PointerEvent| {
                release_pointer(evt.pointer_id());
                drag.cancel();
            },
            onkeydown: move |event: KeyboardEvent| {
                if matches!(event.key(), Key::Escape) {
                    drag.cancel();
                }
            },
            if !props.namespaces.is_empty() {
                div { class: "ov-ns-note", role: "status",
                    span {
                        "Showing namespaces: "
                        b { "{props.namespaces.join(\", \")}" }
                    }
                    button {
                        r#type: "button",
                        class: "icon-btn x-clear",
                        "aria-label": "Clear namespace filter",
                        onclick: move |_| action.call(BoardAction::ClearNamespaces),
                        svg { class: "icon", use { href: "#i-close" } }
                    }
                }
            }
            div { class: "overview-head",
                h1 { "Cluster overview" }
                p { class: "overview-meta", "{data.cluster} · {data.pods_total} pods" }
                button {
                    r#type: "button",
                    class: "btn btn-secondary",
                    id: "ovCustomize",
                    "aria-pressed": if editing { "true" } else { "false" },
                    onclick: move |_| action.call(BoardAction::ToggleEdit),
                    svg { class: "icon", use { href: "#i-settings" } }
                    span { if editing { "Done" } else { "Customize" } }
                }
            }
            if editing {
                div { class: "ov-edit-bar", role: "status",
                    span {
                        b { "Customizing overview." }
                        " Reorder, resize or hide widgets. Changes are saved on this device."
                    }
                    button {
                        r#type: "button",
                        class: "btn btn-secondary",
                        "data-act": "reset",
                        onclick: move |_| action.call(BoardAction::Reset),
                        "Reset to default"
                    }
                    button {
                        r#type: "button",
                        class: "btn btn-primary",
                        "data-act": "done",
                        onclick: move |_| action.call(BoardAction::ToggleEdit),
                        "Done"
                    }
                }
            }
            div { class: if dragging { "ov-widgets is-dragging" } else if editing { "ov-widgets editing" } else { "ov-widgets" },
                for group in groups {
                    match group {
                        Group::Full(id) => rsx! {
                            {card(id, &layout, &data, editing, action, drag, None, metric_detail, scope_label.clone())}
                            if drag.is_active(id) {
                                {placeholder(id, &layout)}
                            }
                        },
                        Group::Band { left, right } => rsx! {
                            div { class: "ov-band", "data-band": "true",
                                for (lane, ids) in [(Lane::Left, left), (Lane::Right, right)] {
                                    div { class: "ov-lane", "data-lane": "{lane.id()}",
                                        onpointerenter: move |_| {
                                            if drag.state.read().is_some() {
                                                drag.drop_lane.set(Some(lane));
                                            }
                                        },
                                        for id in ids {
                                            {card(id, &layout, &data, editing, action, drag, Some(lane), metric_detail, scope_label.clone())}
                                            if drag.is_active(id) {
                                                {placeholder(id, &layout)}
                                            }
                                        }
                                        div { class: "ov-lane-end", "aria-hidden": "true",
                                            onpointerenter: move |_| {
                                                if drag.state.read().is_some() {
                                                    drag.drop_lane.set(Some(lane));
                                                    drag.drop_before.set(None);
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
            }
            if let Some((metric, range)) = open_metric {
                {
                    let mut on_back_detail = metric_detail;
                    let mut on_range_detail = metric_detail;
                    let metric_key = metric.clone();
                    let on_back = EventHandler::new(move |_: ()| on_back_detail.set(None));
                    let on_range = EventHandler::new(move |next: String| {
                        on_range_detail.set(Some((metric_key.clone(), next)))
                    });
                    metric_pane(metric, range, &data, scope_label.clone(), on_back, on_range)
                }
            }
            if editing {
                div { class: "ov-tray",
                    h3 { "Available widgets" }
                    if layout.hidden.is_empty() {
                        p { class: "muted-note", "Every widget is on your overview." }
                    } else {
                        for id in layout.hidden.clone() {
                            div { class: "ov-tray-item", key: "{id.id()}",
                                div {
                                    b { "{id.title()}" }
                                    small { "{id.description()}" }
                                }
                                button {
                                    r#type: "button",
                                    class: "btn btn-secondary",
                                    "data-ovw": "add",
                                    "data-id": "{id.id()}",
                                    onclick: move |_| action.call(BoardAction::Show(id)),
                                    svg { class: "icon", use { href: "#i-plus" } }
                                    "Add"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One card: grip, edit bar and widget body.
#[allow(clippy::too_many_arguments)]
fn card(
    id: WidgetId,
    layout: &OverviewLayout,
    data: &OverviewData,
    editing: bool,
    action: EventHandler<BoardAction>,
    mut drag: DragCtx,
    lane: Option<Lane>,
    metric_detail: Signal<Option<(String, String)>>,
    scope: String,
) -> Element {
    let size = layout.size(id);
    let drag_state = *drag.state.read();
    let active = drag_state
        .map(|state| state.id == id && state.active)
        .unwrap_or(false);
    let style = match drag_state {
        Some(state) if active => format!(
            "left:{:.0}px;top:{:.0}px;width:{}px",
            state.x,
            state.y,
            if size == Size::Full { 560 } else { 360 }
        ),
        _ => String::new(),
    };
    let class = match (size, active) {
        (Size::Full, true) => "ov-w full dragging",
        (Size::Full, false) => "ov-w full",
        (Size::Half, true) => "ov-w half dragging",
        (Size::Half, false) => "ov-w half",
    };
    rsx! {
        section {
            class: "{class}",
            style: "{style}",
            "data-w": "{id.id()}",
            "data-pref": "{size.id()}",
            onpointerenter: move |_| {
                if (*drag.state.read())
                    .map(|state| state.active && state.id != id)
                    .unwrap_or(false)
                {
                    drag.drop_before.set(Some(id));
                }
            },
            button {
                r#type: "button",
                class: "ov-grip",
                "data-grip": "{id.id()}",
                "aria-label": "Reorder {id.title()}. Arrow keys move it.",
                title: "Drag to reorder",
                onpointerdown: move |evt: PointerEvent| drag.begin(id, evt, false, lane),
                onkeydown: move |event: KeyboardEvent| {
                    if !editing {
                        return;
                    }
                    let move_action = match event.key() {
                        Key::ArrowUp => Some(BoardAction::Move { id, delta: -1 }),
                        Key::ArrowDown => Some(BoardAction::Move { id, delta: 1 }),
                        Key::ArrowLeft | Key::ArrowRight => Some(BoardAction::SwapLane(id)),
                        _ => None,
                    };
                    if let Some(next) = move_action {
                        event.prevent_default();
                        action.call(next);
                    }
                },
                svg { view_box: "0 0 10 18", "aria-hidden": "true",
                    g { fill: "currentColor",
                        circle { cx: "2.5", cy: "3", r: "1.3" }
                        circle { cx: "7.5", cy: "3", r: "1.3" }
                        circle { cx: "2.5", cy: "9", r: "1.3" }
                        circle { cx: "7.5", cy: "9", r: "1.3" }
                        circle { cx: "2.5", cy: "15", r: "1.3" }
                        circle { cx: "7.5", cy: "15", r: "1.3" }
                    }
                }
            }
            div { class: "ov-body",
                if editing {
                    div { class: "ov-w-bar",
                        span { class: "ov-w-title", "{id.title()}" }
                        button {
                            r#type: "button",
                            class: "ovb",
                            "data-ovw": "up",
                            "data-id": "{id.id()}",
                            "aria-label": "Move {id.title()} up",
                            onclick: move |_| action.call(BoardAction::Move { id, delta: -1 }),
                            svg { class: "icon", style: "transform:rotate(-90deg)", use { href: "#i-chevron" } }
                        }
                        button {
                            r#type: "button",
                            class: "ovb",
                            "data-ovw": "down",
                            "data-id": "{id.id()}",
                            "aria-label": "Move {id.title()} down",
                            onclick: move |_| action.call(BoardAction::Move { id, delta: 1 }),
                            svg { class: "icon", style: "transform:rotate(90deg)", use { href: "#i-chevron" } }
                        }
                        if size == Size::Half {
                            button {
                                r#type: "button",
                                class: "ovb",
                                "data-ovw": "lane",
                                "data-id": "{id.id()}",
                                "aria-label": "Move {id.title()} to the other column",
                                title: "Other column",
                                onclick: move |_| action.call(BoardAction::SwapLane(id)),
                                svg { class: "icon", use { href: "#i-swap" } }
                            }
                        }
                        button {
                            r#type: "button",
                            class: "ovb txt",
                            "data-ovw": "size",
                            "data-id": "{id.id()}",
                            "aria-label": "Toggle width of {id.title()}",
                            onclick: move |_| action.call(BoardAction::ToggleSize(id)),
                            if size == Size::Full { "Full" } else { "Half" }
                        }
                        button {
                            r#type: "button",
                            class: "ovb",
                            "data-ovw": "hide",
                            "data-id": "{id.id()}",
                            "aria-label": "Hide {id.title()}",
                            onclick: move |_| action.call(BoardAction::Hide(id)),
                            svg { class: "icon", use { href: "#i-close" } }
                        }
                    }
                }
                {body(id, data, layout.threshold, action, drag, lane, metric_detail, scope.clone())}
            }
        }
    }
}

/// Dashed footprint that holds the dragged card's slot while it is lifted.
fn placeholder(id: WidgetId, layout: &OverviewLayout) -> Element {
    let class = match layout.size(id) {
        Size::Full => "ov-w full ov-ph",
        Size::Half => "ov-w half ov-ph",
    };
    rsx! {
        div {
            class: "{class}",
            "data-ph": "{id.id()}",
            "aria-hidden": "true",
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn body(
    id: WidgetId,
    data: &OverviewData,
    threshold: u32,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
    metric_detail: Signal<Option<(String, String)>>,
    scope: String,
) -> Element {
    match id {
        WidgetId::Attention => attention(data, threshold, action, drag, lane),
        WidgetId::Usage => usage(data, action, metric_detail, scope, drag, lane),
        WidgetId::Problems => problems(data, action, drag, lane),
        WidgetId::Restarts => restarts(data, threshold, action, drag, lane),
        WidgetId::Capacity => capacity(data, drag, lane),
        WidgetId::Nodes => nodes(data, action, drag, lane),
        WidgetId::Health => health(data, action, drag, lane),
        WidgetId::Events => events(data, action, drag, lane),
    }
}

fn panel(
    id: WidgetId,
    head: Option<Element>,
    body: Element,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    rsx! {
        div { class: "panel", "data-od-id": "overview-{id.id()}",
            div { class: "panel-head",
                h3 {
                    onpointerdown: move |evt: PointerEvent| drag.begin(id, evt, true, lane),
                    "{id.title()}"
                }
                {head}
            }
            {body}
        }
    }
}

fn all_clear(message: &str) -> Element {
    rsx! {
        div { class: "all-clear",
            svg { class: "icon", use { href: "#i-check" } }
            span { "{message}" }
        }
    }
}

fn attention(
    data: &OverviewData,
    threshold: u32,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    let att: Attention = data.attention(threshold);
    let restart_label = format!("Restarts ≥ {threshold}");
    let restart_filter = format!("restarts:{threshold}");
    rsx! {
        {panel(
            WidgetId::Attention,
            None,
            rsx! {
                div { class: "att-grid",
                    {tile(att.failing, "Failing pods", "danger", "failing", "Failing", "failing", "pods", action)}
                    {tile(att.pending, "Pending pods", "warn", "pending", "Pending", "pending", "pods", action)}
                    {tile(att.restarts, &restart_label, "warn", "restarts", &restart_label, &restart_filter, "pods", action)}
                    {tile(att.degraded, "Degraded workloads", "danger", "degraded", "Degraded", "degraded", "deployments", action)}
                    {tile(att.nodes, "Nodes not ready", "warn", "nodes", "Not ready", "not-ready", "nodes", action)}
                    {tile(att.warnings, "Warning events", "warn", "warnings", "Warnings", "Warning", "events", action)}
                }
            },
            drag,
            lane,
        )}
    }
}

/// Maps an attention tile's key to the catalogue kind its rows live under.
#[cfg(test)]
fn attention_kind(act: &str) -> Option<&'static str> {
    match act {
        "failing" | "pending" | "restarts" | "problems-all" => Some("pods"),
        "degraded" => Some("deployments"),
        "warnings" => Some("events"),
        "nodes" => Some("nodes"),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn tile(
    count: usize,
    label: &str,
    tone: &str,
    act: &'static str,
    chip: &str,
    predicate: &str,
    kind: &'static str,
    action: EventHandler<BoardAction>,
) -> Element {
    let class = if count == 0 {
        "att-tile ok".to_owned()
    } else {
        format!("att-tile {tone}")
    };
    let label = label.to_owned();
    let chip = chip.to_owned();
    let predicate = predicate.to_owned();
    let key = predicate.clone();
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            "data-act": "{act}",
            "data-filter": "{predicate}",
            onclick: move |_| {
                action.call(BoardAction::OpenFiltered {
                    kind,
                    filter: key.clone(),
                    label: chip.clone(),
                })
            },
            span { class: "att-n", "{count}" }
            span { class: "att-l", "{label}" }
        }
    }
}

fn usage(
    data: &OverviewData,
    _action: EventHandler<BoardAction>,
    metric_detail: Signal<Option<(String, String)>>,
    scope: String,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    if data.pods_total == 0 {
        return panel(
            WidgetId::Usage,
            None,
            all_clear("No pods in the selected namespaces"),
            drag,
            lane,
        );
    }
    rsx! {
        UsageCard { data: data.clone(), metric_detail, scope, drag, lane }
    }
}

/// Range tabs on the usage panel. The identifiers are the only values the tabs
/// carry in markup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UsageRange {
    OneHour,
    SixHours,
    OneDay,
}

impl UsageRange {
    const ALL: [UsageRange; 3] = [
        UsageRange::OneHour,
        UsageRange::SixHours,
        UsageRange::OneDay,
    ];

    fn id(self) -> &'static str {
        match self {
            UsageRange::OneHour => "1h",
            UsageRange::SixHours => "6h",
            UsageRange::OneDay => "24h",
        }
    }
}

/// Why a usage card cannot plot a reading.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RangeUnavailable {
    Source,
    NoSamples,
}

/// Select the samples a usage card draws for `metric` in the selected range.
///
/// A range only carries samples the server recorded inside its own window; a
/// range without enough history stays unavailable instead of reusing another.
fn usage_series<'a>(
    metrics: &'a MetricsView,
    range: &str,
    metric: &str,
) -> Result<&'a Series, RangeUnavailable> {
    if !metrics.source.is_available() {
        return Err(RangeUnavailable::Source);
    }
    let Some(series) = metrics.series(range, metric) else {
        return Err(RangeUnavailable::NoSamples);
    };
    if series.is_empty() {
        return Err(RangeUnavailable::NoSamples);
    }
    Ok(series)
}

/// The four clickable usage chart cards. Gauges and the inline drill-down are
/// gone: a card opens the metric-detail side pane and Overview stays behind it.
#[derive(Props, Clone, PartialEq)]
struct UsageChartsProps {
    metrics: MetricsView,
    range: UsageRange,
    scope: String,
    metric_detail: Signal<Option<(String, String)>>,
}

#[component]
fn UsageCharts(props: UsageChartsProps) -> Element {
    let metrics = props.metrics;
    let range = props.range;
    let scope = props.scope;
    let mut metric_detail = props.metric_detail;
    let cards = [
        ("cpu", "CPU", "var(--accent)"),
        ("mem", "Memory", "var(--violet)"),
        ("net", "Network", "var(--success)"),
        ("disk", "Filesystem I/O", "var(--warn)"),
    ];
    let range_id = range.id();
    rsx! {
        div { class: "chart-grid", "data-od-id": "usage-trends", "data-range": "{range_id}",
            for (key, label, colour) in cards {
                {
                    let on_open = EventHandler::new(move |metric: String| {
                        metric_detail.set(Some((metric, range_id.to_owned())))
                    });
                    match usage_series(&metrics, range_id, key) {
                        Ok(window) => {
                            let series = vec![WorkloadSeries::new(label, colour, window.clone())];
                            rsx! {
                                WorkloadChart {
                                    title: label,
                                    sub: format!("{range_id} window"),
                                    series,
                                    source: metrics.source,
                                    threshold: metrics.threshold,
                                    visible: true,
                                    metric: key.to_owned(),
                                    scope: scope.clone(),
                                    on_open: Some(on_open),
                                }
                            }
                        }
                        Err(reason) => {
                            let sub = if reason == RangeUnavailable::NoSamples {
                                format!("{range_id} unavailable")
                            } else {
                                format!("{range_id} window")
                            };
                            rsx! {
                                WorkloadChart {
                                    title: label,
                                    sub,
                                    series: Vec::new(),
                                    source: metrics.source,
                                    threshold: metrics.threshold,
                                    visible: true,
                                    metric: key.to_owned(),
                                    scope: scope.clone(),
                                    on_open: Some(on_open),
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The metric-detail inspector: the mockup's right rail shell, the compact live
/// chart, range-derived stats and the metric blurb. The full Overview stays
/// mounted behind it.
fn metric_pane(
    metric: String,
    range: String,
    data: &OverviewData,
    scope: String,
    on_back: EventHandler<()>,
    on_range: EventHandler<String>,
) -> Element {
    let label = metric_label(&metric);
    let colour = metric_colour(&metric);
    let blurb = metric_blurb(&metric);
    let series_name = if metric == "mem" {
        "working set"
    } else {
        "usage"
    };
    let selected = usage_series(&data.metrics, &range, &metric).ok();
    let stats = selected.and_then(|window| series_stats(window.samples()));
    let series = match selected {
        Some(window) => vec![WorkloadSeries::new(series_name, colour, window.clone())],
        None => Vec::new(),
    };
    let range_id = range.clone();
    let on_back_key = on_back;
    let on_back_icon = on_back;
    rsx! {
        button {
            r#type: "button",
            class: "inspector-scrim",
            "data-part": "scrim",
            "aria-label": "Close details",
            onclick: move |_| on_back.call(()),
        }
        aside {
            class: "inspector open metric-inspector",
            tabindex: "-1",
            "data-open": "true",
            "data-metric": "{metric}",
            "aria-label": "{label} detail",
            onkeydown: move |event: KeyboardEvent| {
                if matches!(event.key(), Key::Escape) {
                    event.stop_propagation();
                    on_back_key.call(());
                }
            },
            button {
                r#type: "button",
                class: "insp-handle",
                "aria-label": "Close details. You can also swipe right.",
                onclick: move |_| on_back.call(()),
                span { class: "ih-bar", "aria-hidden": "true" }
            }
            div { class: "inspector-header",
                div { class: "inspector-title",
                    h2 { "{label} · {scope}" }
                    span { "Metric details · last {range_id}" }
                }
                button {
                    r#type: "button",
                    class: "icon-btn",
                    "data-act": "metric-back",
                    "data-part": "close",
                    "aria-label": "Close details",
                    title: "Close details",
                    onclick: move |_| on_back_icon.call(()),
                    svg { class: "icon", "aria-hidden": "true", use { href: "#i-close" } }
                }
            }
            div { class: "inspector-body", style: "touch-action: pan-y",
                div { class: "yaml-bar",
                    div { class: "range-tabs", role: "group", "aria-label": "Time range",
                        for value in UsageRange::ALL {
                            button {
                                r#type: "button",
                                "data-range": "{value.id()}",
                                "aria-pressed": if value.id() == range.as_str() { "true" } else { "false" },
                                onclick: move |_| on_range.call(value.id().to_owned()),
                                "{value.id()}"
                            }
                        }
                    }
                }
                div { class: "chart-grid one",
                    WorkloadChart {
                        compact: true,
                        title: "{label}",
                        sub: String::new(),
                        series,
                        source: data.metrics.source,
                        threshold: data.metrics.threshold,
                        visible: true,
                    }
                }
                if let Some(stats) = stats {
                    div { class: "inspector-eyebrow", "Over the last {range}" }
                    div { class: "table-scroll",
                        table { class: "mstats",
                            thead {
                                tr {
                                    th {}
                                    th { "Now" }
                                    th { "Avg" }
                                    th { "p95" }
                                    th { "Peak" }
                                    th { "Min" }
                                }
                            }
                            tbody {
                                tr {
                                    th { "scope": "row",
                                        i { style: "background:{colour}" }
                                        "{series_name}"
                                    }
                                    td { "{stats.now}%" }
                                    td { "{stats.avg}%" }
                                    td { "{stats.p95}%" }
                                    td { "{stats.peak}%" }
                                    td { "{stats.min}%" }
                                }
                            }
                        }
                    }
                } else {
                    p { class: "empty-hint",
                        if data.metrics.source.is_available() {
                            "No samples for the last {range}"
                        } else {
                            "No samples from the metrics source"
                        }
                    }
                }
                p { class: "muted-note mblurb", "{blurb}" }
            }
        }
    }
}

fn metric_label(metric: &str) -> &'static str {
    match metric {
        "cpu" => "CPU",
        "mem" => "Memory",
        "net" => "Network",
        "disk" => "Filesystem I/O",
        _ => "Metric",
    }
}

fn metric_colour(metric: &str) -> &'static str {
    match metric {
        "cpu" => "var(--accent)",
        "mem" => "var(--violet)",
        "net" => "var(--success)",
        "disk" => "var(--warn)",
        _ => "var(--warn)",
    }
}

/// The mockup's explanatory blurb under a metric's stats table.
fn metric_blurb(metric: &str) -> &'static str {
    match metric {
        "cpu" => {
            "CPU time consumed, summed over the pods in scope. Sustained use near the \
limit means throttling; far below the request means the request is oversized."
        }
        "mem" => {
            "Working-set memory. Crossing the limit gets a container OOM-killed, so keep \
an eye on the peak, not only the average."
        }
        "net" => {
            "Traffic in and out of the pods in scope. Sudden asymmetry between receive \
and transmit often points at a retry storm or a chatty dependency."
        }
        "disk" => {
            "Disk throughput on the volumes in scope. High, steady writes with a growing \
mount usually means logs or a cache that is not being pruned."
        }
        _ => "",
    }
}

/// Whole-percent summary of one window's samples for the inspector stats table.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct MetricStats {
    now: u8,
    avg: u8,
    p95: u8,
    peak: u8,
    min: u8,
}

/// Derive Now/Avg/p95/Peak/Min from real samples. `None` when there is nothing
/// honest to summarise. p95 uses nearest-rank over the sorted window.
fn series_stats(samples: &[u8]) -> Option<MetricStats> {
    let now = *samples.last()?;
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let sum: u64 = sorted.iter().map(|value| u64::from(*value)).sum();
    let avg = ((sum + (n as u64) / 2) / n as u64).min(100) as u8;
    let rank = (95 * n).div_ceil(100);
    let p95 = sorted[rank.saturating_sub(1).min(n - 1)];
    Some(MetricStats {
        now,
        avg,
        p95,
        peak: *sorted.last()?,
        min: sorted[0],
    })
}

#[derive(Props, Clone, PartialEq)]
struct UsageCardProps {
    data: OverviewData,
    metric_detail: Signal<Option<(String, String)>>,
    scope: String,
    drag: DragCtx,
    lane: Option<Lane>,
}

/// The usage panel is always open. Its 1h/6h/24h range chips and four chart
/// cards replace the old collapse toggle, gauges and "View all" link.
#[component]
fn UsageCard(props: UsageCardProps) -> Element {
    let data = props.data;
    let metric_detail = props.metric_detail;
    let scope = props.scope;
    let drag = props.drag;
    let lane = props.lane;
    let mut range = use_signal(|| UsageRange::OneHour);
    let current = *range.read();
    rsx! {
        {panel(
            WidgetId::Usage,
            None,
            rsx! {
                div { class: "chip-row usage-ranges", role: "group", "aria-label": "Usage range",
                    for value in UsageRange::ALL {
                        button {
                            r#type: "button",
                            class: if current == value { "chip active" } else { "chip" },
                            "data-range": "{value.id()}",
                            "aria-pressed": if current == value { "true" } else { "false" },
                            onclick: move |_| range.set(value),
                            "{value.id()}"
                        }
                    }
                }
                UsageCharts { metrics: data.metrics.clone(), range: current, scope: scope.clone(), metric_detail }
            },
            drag,
            lane,
        )}
    }
}

fn problems(
    data: &OverviewData,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    let rows = data.problems.clone();
    let head = (!rows.is_empty()).then(|| {
        rsx! {
            button {
                r#type: "button",
                class: "link-back",
                "data-act": "problems-all",
                onclick: move |_| action.call(BoardAction::OpenFiltered {
                    kind: "pods",
                    filter: "problems-all".to_owned(),
                    label: "Not running".to_owned(),
                }),
                "View all "
                svg { class: "icon", use { href: "#i-arrow" } }
            }
        }
    });
    if rows.is_empty() {
        return panel(
            WidgetId::Problems,
            None,
            all_clear("No pending or failing pods"),
            drag,
            lane,
        );
    }
    rsx! {
        {panel(
            WidgetId::Problems,
            head,
            rsx! {
                div { class: "prob-list",
                    for pod in rows {
                        button {
                            r#type: "button",
                            class: "prob-row",
                            "data-goto": "{pod.id}",
                            onclick: move |_| action.call(BoardAction::Goto(pod.id.clone())),
                            span { class: "pill warn", "{pod.status}" }
                            span { class: "mono", "{pod.name}" }
                            span { class: "prob-ns", "{pod.namespace}" }
                            span { class: "prob-r", title: "Restarts", "↻ {pod.restarts}" }
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

fn restarts(
    data: &OverviewData,
    threshold: u32,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    let rows: Vec<_> = data
        .restarts
        .iter()
        .filter(|row| row.restarts >= threshold)
        .cloned()
        .collect();
    let max = rows.first().map(|r| r.restarts).unwrap_or(1).max(1);
    let head = Some(rsx! {
        label { class: "thr",
            span { "Restarts ≥" }
            select {
                "data-ov-thr": "true",
                "aria-label": "Restart threshold",
                onchange: move |evt| {
                    if let Ok(value) = evt.value().parse::<u32>() {
                        action.call(BoardAction::Threshold(value));
                    }
                },
                for n in [1u32, 3, 5, 10] {
                    option { value: "{n}", selected: n == threshold, "{n}" }
                }
            }
        }
    });
    if rows.is_empty() {
        return panel(
            WidgetId::Restarts,
            head,
            all_clear(&format!("No pod has restarted {threshold} times or more")),
            drag,
            lane,
        );
    }
    rsx! {
        {panel(
            WidgetId::Restarts,
            head,
            rsx! {
                div { class: "rank-list",
                    for pod in rows {
                        button {
                            r#type: "button",
                            class: "rank-row",
                            "data-goto": "{pod.id}",
                            onclick: move |_| action.call(BoardAction::Goto(pod.id.clone())),
                            span { class: "mono", "{pod.name}" }
                            span { class: "hbar",
                                span { class: "track",
                                    span {
                                        class: "fill danger",
                                        style: "width:{((pod.restarts.max(1) as f32 / max as f32) * 100.0).max(6.0):.0}%",
                                    }
                                }
                                span { class: "num", "{pod.restarts}×" }
                            }
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

fn capacity(data: &OverviewData, drag: DragCtx, lane: Option<Lane>) -> Element {
    rsx! {
        {panel(
            WidgetId::Capacity,
            None,
            rsx! {
                div { class: "panel-body",
                    div { class: "gauge-row",
                        for gauge in data.capacity.clone() {
                            div { class: "meter",
                                span { class: "meter-head",
                                    span { "{gauge.label}" }
                                    span { "{gauge.value}" }
                                }
                                span { class: "meter-track",
                                    span { class: "meter-fill {gauge.tone}", style: "width:{gauge.pct}%" }
                                }
                            }
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

fn nodes(
    data: &OverviewData,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    let head = Some(rsx! { span { class: "muted-note", "CPU · Memory" } });
    rsx! {
        {panel(
            WidgetId::Nodes,
            head,
            rsx! {
                div { class: "node-list",
                    for node in data.nodes.clone() {
                        button {
                            r#type: "button",
                            class: "node-row",
                            "data-goto": "{node.id}",
                            onclick: move |_| action.call(BoardAction::Goto(node.id.clone())),
                            span { class: "mono", "{node.name}" }
                            if let Some(pct) = node.cpu_pct {
                                span { class: "hbar", "data-metric": "cpu",
                                    span { class: "track",
                                        span { class: "fill", style: "width:{pct}%" }
                                    }
                                }
                            } else {
                                span { class: "muted-note", "data-unavailable": "cpu", "CPU —" }
                            }
                            if let Some(pct) = node.mem_pct {
                                span { class: "hbar", "data-metric": "memory",
                                    span { class: "track",
                                        span { class: "fill violet", style: "width:{pct}%" }
                                    }
                                }
                            } else {
                                span { class: "muted-note", "data-unavailable": "memory", "Memory —" }
                            }
                            span {
                                class: if node.degraded { "pill warn" } else { "pill success" },
                                "{node.note}"
                            }
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

fn health(
    data: &OverviewData,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    let total: usize = data.pods_by_status.iter().map(|(_, n)| *n).sum();
    let ranking = data.namespace_ranking();
    let top = ranking
        .first()
        .map(|(_, cpu)| *cpu)
        .unwrap_or(1.0)
        .max(f64::MIN_POSITIVE);
    rsx! {
        {panel(
            WidgetId::Health,
            None,
            rsx! {
                div { class: "panel-body",
                    if total > 0 {
                        div { class: "stackbar", role: "img", "aria-label": "Pods by status",
                            for (status, count) in data.pods_by_status.clone() {
                                span {
                                    style: "width:{(count as f32 / total as f32 * 100.0):.1}%",
                                    title: "{status}: {count}",
                                }
                            }
                        }
                    }
                    div { class: "seg-legend",
                        for (status, count) in data.pods_by_status.clone() {
                            span {
                                i {}
                                "{status} "
                                b { "{count}" }
                            }
                        }
                    }
                    div { class: "inspector-eyebrow", style: "margin-top:18px", "Top namespaces by CPU" }
                    if ranking.is_empty() {
                        div { class: "empty-hint", "No CPU samples yet" }
                    } else {
                        div { class: "rank-list", style: "margin-top:0",
                            for (ns, cpu) in ranking {
                                {
                                    let href = namespace_pods_path(&ns);
                                    let pct = ((cpu / top) * 100.0).max(4.0);
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            class: "rank-row",
                                            "data-ns-open": "{ns}",
                                            "data-cpu": "{cpu:.3}",
                                            onclick: move |_| action.call(BoardAction::Goto(href.clone())),
                                            span { class: "mono", "{ns}" }
                                            span { class: "hbar",
                                                span { class: "track",
                                                    span {
                                                        class: "fill",
                                                        style: "width:{pct:.0}%",
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

/// Percent-encodes a query value so a namespace cannot break the URL.
pub fn encode_query_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Route for a namespace card: the pods list scoped to that namespace. The shell
/// reads `?namespace=` on load, so the destination works as a direct link too.
fn namespace_pods_path(namespace: &str) -> String {
    let encoded = encode_query_value(namespace);
    format!("/workloads/pods?namespace={encoded}")
}

/// The overview's Recent events panel shows the mockup's first five matching rows;
/// the rest are reachable through the Events view.
const RECENT_EVENTS_LIMIT: usize = 5;

fn events(
    data: &OverviewData,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
) -> Element {
    rsx! {
        EventsWidget { events: data.events.clone(), action, drag, lane }
    }
}

#[derive(Props, Clone, PartialEq)]
struct EventsWidgetProps {
    events: Vec<EventRow>,
    action: EventHandler<BoardAction>,
    drag: DragCtx,
    lane: Option<Lane>,
}

#[component]
fn EventsWidget(props: EventsWidgetProps) -> Element {
    let action = props.action;
    let drag = props.drag;
    let lane = props.lane;
    let mut filter = use_signal(|| EventFilter::All);
    let current = filter();
    let head = Some(rsx! {
        div { class: "chip-row",
            button {
                r#type: "button",
                class: if current == EventFilter::All { "chip active" } else { "chip" },
                "aria-pressed": if current == EventFilter::All { "true" } else { "false" },
                "data-evf": EventFilter::All.key(),
                onclick: move |_| filter.set(EventFilter::All),
                "All"
            }
            button {
                r#type: "button",
                class: if current == EventFilter::Warning { "chip active" } else { "chip" },
                "aria-pressed": if current == EventFilter::Warning { "true" } else { "false" },
                "data-evf": EventFilter::Warning.key(),
                onclick: move |_| filter.set(EventFilter::Warning),
                "Warnings"
            }
            button {
                r#type: "button",
                class: "link-back",
                "data-kindgo": "events",
                onclick: move |_| action.call(BoardAction::OpenKind("events")),
                "View all "
                svg { class: "icon", use { href: "#i-arrow" } }
            }
        }
    });
    if props.events.is_empty() {
        return panel(
            WidgetId::Events,
            head,
            all_clear("No events yet"),
            drag,
            lane,
        );
    }
    let visible: Vec<EventRow> = props
        .events
        .iter()
        .filter(|event| current.accepts(event))
        .take(RECENT_EVENTS_LIMIT)
        .cloned()
        .collect();
    if visible.is_empty() {
        return panel(
            WidgetId::Events,
            head,
            all_clear("No warning events"),
            drag,
            lane,
        );
    }
    rsx! {
        {panel(
            WidgetId::Events,
            head,
            rsx! {
                table { class: "ev-table",
                    tbody {
                        for ev in visible {
                            {event_row(ev, action)}
                        }
                    }
                }
            },
            drag,
            lane,
        )}
    }
}

fn event_row(ev: EventRow, action: EventHandler<BoardAction>) -> Element {
    let data_goto = ev.target.clone();
    let click_target = ev.target.clone();
    let key_target = ev.target.clone();
    let clickable = ev.target.is_some();
    rsx! {
        tr {
            class: if clickable { "go" } else { "" },
            tabindex: if clickable { "0" } else { "-1" },
            "data-goto": data_goto,
            onclick: move |_| {
                if let Some(target) = click_target.clone() {
                    action.call(BoardAction::Goto(target));
                }
            },
            onkeydown: move |event: KeyboardEvent| {
                let activates = match event.key() {
                    Key::Enter => true,
                    Key::Character(ref text) => crate::table::key_opens_row(text),
                    _ => false,
                };
                if activates && key_target.is_some() {
                    event.prevent_default();
                    if let Some(target) = key_target.clone() {
                        action.call(BoardAction::Goto(target));
                    }
                }
            },
            td { style: "width:1%",
                span {
                    class: if ev.kind == "Warning" { "pill warn" } else { "pill success" },
                    "{ev.kind}"
                }
            }
            td { b { "{ev.reason}" } }
            td { class: "col-obj obj", "{ev.object}" }
            td { class: "col-msg msg", "{ev.message}" }
            td { class: "age", "{ev.age}" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Props, Clone, PartialEq)]
    struct HarnessProps {
        data: OverviewData,
        layout: OverviewLayout,
    }

    #[allow(non_snake_case)]
    fn Harness(props: HarnessProps) -> Element {
        let on_action = use_callback(|_: BoardAction| {});
        rsx! {
            Overview {
                layout: props.layout.clone(),
                data: props.data.clone(),
                namespaces: vec!["prod".to_string()],
                on_action,
            }
        }
    }

    fn event(target: Option<&str>, kind: &str) -> EventRow {
        EventRow {
            target: target.map(str::to_owned),
            kind: kind.to_owned(),
            reason: "BackOff".to_owned(),
            object: "pod/api-2".to_owned(),
            message: "back-off restarting failed container".to_owned(),
            age: "2m".to_owned(),
        }
    }

    fn render(data: OverviewData) -> String {
        let mut dom = VirtualDom::new_with_props(
            Harness,
            HarnessProps {
                data,
                layout: OverviewLayout::default(),
            },
        );
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn attention_tiles_open_real_catalogue_kinds() {
        for key in ["failing", "pending", "restarts", "problems-all"] {
            assert_eq!(attention_kind(key), Some("pods"), "{key}");
        }
        assert_eq!(attention_kind("degraded"), Some("deployments"));
        assert_eq!(attention_kind("warnings"), Some("events"));
        assert_eq!(attention_kind("nodes"), Some("nodes"));
        assert_eq!(attention_kind("unknown-key"), None);
    }

    #[test]
    fn namespace_cards_link_to_pods_scoped_to_that_namespace() {
        assert_eq!(
            namespace_pods_path("prod"),
            "/workloads/pods?namespace=prod"
        );
        assert_eq!(
            namespace_pods_path("team a"),
            "/workloads/pods?namespace=team%20a"
        );
    }

    #[test]
    fn overview_markup_wires_filter_chips_event_rows_and_namespace_cards() {
        let data = OverviewData {
            events: vec![
                event(Some("pod/prod/api-2"), "Warning"),
                event(None, "Normal"),
            ],
            namespaces: vec![("prod".to_owned(), 2.0)],
            ..OverviewData::default()
        };
        let html = render(data);
        assert!(html.contains("data-evf=\"all\""), "{html}");
        assert!(html.contains("data-evf=\"Warning\""), "{html}");
        assert!(html.contains("aria-pressed=\"true\""), "{html}");
        assert!(html.contains("data-goto=\"pod/prod/api-2\""), "{html}");
        assert!(!html.contains("data-goto=\"\""), "{html}");
        assert!(html.contains("data-ns-open=\"prod\""), "{html}");
    }

    #[derive(Props, Clone, PartialEq)]
    struct UsageChartsHarnessProps {
        metrics: MetricsView,
        range: UsageRange,
    }

    #[allow(non_snake_case)]
    fn UsageChartsHarness(props: UsageChartsHarnessProps) -> Element {
        let metric_detail = use_signal(|| None::<(String, String)>);
        rsx! {
            UsageCharts {
                metrics: props.metrics.clone(),
                range: props.range,
                scope: "Cluster".to_owned(),
                metric_detail,
            }
        }
    }

    fn render_usage(metrics: MetricsView, range: UsageRange) -> String {
        let mut dom = VirtualDom::new_with_props(
            UsageChartsHarness,
            UsageChartsHarnessProps { metrics, range },
        );
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn usage_range_selection_plots_only_that_ranges_samples() {
        use crate::metrics::MetricSource;

        let mut metrics = MetricsView {
            source: MetricSource::MetricsServer,
            ..MetricsView::default()
        };
        metrics.offer("1h", "cpu", 10);
        metrics.offer("1h", "cpu", 20);
        metrics.offer("6h", "cpu", 40);
        metrics.offer("6h", "cpu", 50);
        metrics.offer("6h", "cpu", 60);
        let one_hour = render_usage(metrics.clone(), UsageRange::OneHour);
        let six_hours = render_usage(metrics.clone(), UsageRange::SixHours);
        let day = render_usage(metrics, UsageRange::OneDay);

        assert!(one_hour.contains("data-range=\"1h\""), "{one_hour}");
        assert!(one_hour.contains("class=\"line\""), "{one_hour}");
        assert!(one_hour.contains("1h window"), "{one_hour}");
        assert!(
            !one_hour.contains("6h window"),
            "the 1h view must not draw the 6h window: {one_hour}"
        );

        assert!(six_hours.contains("data-range=\"6h\""), "{six_hours}");
        assert!(six_hours.contains("class=\"line\""), "{six_hours}");
        assert!(six_hours.contains("6h window"), "{six_hours}");
        assert!(
            !six_hours.contains("1h window"),
            "the 6h view must not draw the 1h window: {six_hours}"
        );

        assert!(
            !day.contains("class=\"line\""),
            "a range without its own history must not borrow another range's samples: {day}"
        );
        assert!(day.contains("24h unavailable"), "{day}");
        assert_ne!(one_hour, six_hours);
    }

    #[test]
    fn usage_series_names_the_honest_reason_a_range_is_unavailable() {
        use crate::metrics::MetricSource;

        let mut metrics = MetricsView {
            source: MetricSource::MetricsServer,
            ..MetricsView::default()
        };
        assert_eq!(
            usage_series(&metrics, "1h", "cpu"),
            Err(RangeUnavailable::NoSamples)
        );
        metrics.offer("1h", "cpu", 10);
        metrics.offer("1h", "cpu", 20);
        assert_eq!(
            usage_series(&metrics, "1h", "cpu"),
            Ok(metrics.series("1h", "cpu").unwrap())
        );
        assert_eq!(
            usage_series(&metrics, "6h", "cpu"),
            Err(RangeUnavailable::NoSamples),
            "samples recorded for one range do not stand in for another"
        );
        metrics.source = MetricSource::Absent;
        assert_eq!(
            usage_series(&metrics, "1h", "cpu"),
            Err(RangeUnavailable::Source)
        );
    }

    #[test]
    fn head_touch_waits_for_long_press_but_grip_and_mouse_start_immediately() {
        assert_eq!(drag_start_delay_ms(false, "touch"), 0);
        assert_eq!(drag_start_delay_ms(false, "mouse"), 0);
        assert_eq!(drag_start_delay_ms(true, "mouse"), 0);
        assert_eq!(drag_start_delay_ms(true, "touch"), HEAD_TOUCH_LONG_PRESS_MS);
    }

    #[test]
    fn same_lane_drop_falls_back_to_the_lane_the_drag_started_in() {
        let state = DragState {
            id: WidgetId::Usage,
            pointer_id: 1,
            start_x: 0.0,
            start_y: 0.0,
            x: 10.0,
            y: 0.0,
            touch: false,
            active: true,
            source_lane: Some(Lane::Right),
        };
        assert_eq!(
            drop_outcome(Some(state), None, None),
            Some((WidgetId::Usage, Lane::Right, None))
        );
        assert_eq!(
            drop_outcome(Some(state), None, Some(WidgetId::Usage)),
            Some((WidgetId::Usage, Lane::Right, None))
        );
        assert_eq!(
            drop_outcome(Some(state), None, Some(WidgetId::Nodes)),
            Some((WidgetId::Usage, Lane::Right, Some(WidgetId::Nodes)))
        );
        assert_eq!(
            drop_outcome(Some(state), Some(Lane::Left), None),
            Some((WidgetId::Usage, Lane::Left, None))
        );
        let inactive = DragState {
            active: false,
            ..state
        };
        assert_eq!(drop_outcome(Some(inactive), None, None), None);
    }

    #[derive(Props, Clone, PartialEq)]
    struct MetricPaneHarnessProps {
        data: OverviewData,
    }

    #[allow(non_snake_case)]
    fn MetricPaneHarness(props: MetricPaneHarnessProps) -> Element {
        let on_back = EventHandler::new(|_: ()| {});
        let on_range = EventHandler::new(|_: String| {});
        rsx! {
            {metric_pane(
                "cpu".to_owned(),
                "1h".to_owned(),
                &props.data,
                "Cluster".to_owned(),
                on_back,
                on_range,
            )}
        }
    }

    fn render_metric_pane(data: OverviewData) -> String {
        let mut dom =
            VirtualDom::new_with_props(MetricPaneHarness, MetricPaneHarnessProps { data });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn metric_pane_uses_inspector_shell_tabs_stats_and_blurb() {
        use crate::metrics::MetricSource;

        let mut metrics = crate::metrics::MetricsView {
            source: MetricSource::MetricsServer,
            ..crate::metrics::MetricsView::default()
        };
        for pct in [20, 40, 60, 80, 100] {
            metrics.offer("1h", "cpu", pct);
        }
        let data = OverviewData {
            metrics,
            ..OverviewData::default()
        };
        let html = render_metric_pane(data);

        assert!(
            html.contains("class=\"inspector open metric-inspector\""),
            "{html}"
        );
        assert!(html.contains("data-open=\"true\""), "{html}");
        assert!(html.contains("data-metric=\"cpu\""), "{html}");
        assert!(!html.contains("metric-pane"), "{html}");
        assert!(!html.contains("metric-detail"), "{html}");
        assert!(html.contains("class=\"insp-handle\""), "{html}");
        assert!(html.contains("class=\"inspector-header\""), "{html}");
        assert!(html.contains("class=\"inspector-title\""), "{html}");
        assert!(html.contains("CPU · Cluster"), "{html}");
        assert!(html.contains("Metric details · last 1h"), "{html}");
        assert!(html.contains("data-act=\"metric-back\""), "{html}");
        assert!(html.contains("data-part=\"close\""), "{html}");
        assert!(html.contains("aria-label=\"Close details\""), "{html}");
        assert!(html.contains("class=\"yaml-bar\""), "{html}");
        assert!(html.contains("class=\"range-tabs\""), "{html}");
        assert!(html.contains("aria-label=\"Time range\""), "{html}");
        for range_id in ["1h", "6h", "24h"] {
            assert!(
                html.contains(&format!("data-range=\"{range_id}\"")),
                "{html}"
            );
        }
        assert!(!html.contains("data-range=\"7d\""), "{html}");
        assert_eq!(html.matches("aria-pressed=\"true\"").count(), 1, "{html}");
        assert_eq!(html.matches("aria-pressed=\"false\"").count(), 2, "{html}");
        assert_eq!(
            html.matches("style=\"touch-action: pan-y\"").count(),
            1,
            "metric pane body must keep vertical scrolling while pointer drags are captured: {html}"
        );
        assert!(
            html.contains("class=\"inspector-body\" style=\"touch-action: pan-y\""),
            "touch-action must be inline on the inspector body: {html}"
        );
        assert!(
            html.contains("data-range=\"1h\" aria-pressed=\"true\""),
            "1h tab is the selected range: {html}"
        );
        assert!(html.contains("class=\"chart-grid one\""), "{html}");
        assert!(html.contains("0 0 320 176"), "{html}");
        assert!(!html.contains("chart-sub"), "{html}");
        assert!(!html.contains("Details ›"), "{html}");
        assert!(html.contains("Over the last 1h"), "{html}");
        assert!(html.contains("class=\"mstats\""), "{html}");
        assert!(html.contains(">usage<"), "{html}");
        for header in ["Now", "Avg", "p95", "Peak", "Min"] {
            assert!(html.contains(&format!(">{header}<")), "{html}");
        }
        assert!(html.contains("100%"), "{html}");
        assert!(html.contains("60%"), "{html}");
        assert!(html.contains("20%"), "{html}");
        assert!(html.contains("class=\"muted-note mblurb\""), "{html}");
        assert!(
            html.contains("CPU time consumed, summed over the pods in scope."),
            "{html}"
        );
        assert!(!html.contains("Against requests and limits"), "{html}");
        assert!(!html.contains("Biggest contributors"), "{html}");
    }

    #[test]
    fn metric_pane_renders_its_own_scrim_without_show_in_markup() {
        let html = render_metric_pane(OverviewData::default());

        assert!(html.contains("class=\"inspector-scrim\""), "{html}");
        assert!(html.contains("data-part=\"scrim\""), "{html}");
        assert!(html.contains("aria-label=\"Close details\""), "{html}");
        assert!(!html.contains("inspector-scrim show"), "{html}");
        assert!(!html.contains("id=\"inspectorScrim\""), "{html}");
        let scrim = html
            .find("class=\"inspector-scrim\"")
            .expect("metric scrim missing");
        let aside = html
            .find("class=\"inspector open metric-inspector\"")
            .expect("metric pane missing");
        assert!(scrim < aside, "scrim must precede the pane: {html}");
    }

    #[test]
    fn metric_pane_omits_stats_when_the_source_is_unavailable() {
        let html = render_metric_pane(OverviewData::default());
        assert!(
            html.contains("class=\"inspector open metric-inspector\""),
            "{html}"
        );
        assert!(
            html.contains("No samples from the metrics source"),
            "{html}"
        );
        assert!(!html.contains("class=\"mstats\""), "{html}");
        assert!(!html.contains("Over the last"), "{html}");
        assert!(html.contains("class=\"muted-note mblurb\""), "{html}");
    }

    #[test]
    fn series_stats_summarises_real_samples_with_nearest_rank_p95() {
        let stats = series_stats(&[10, 90, 20, 30, 40]).expect("samples summarise");
        assert_eq!(
            stats,
            MetricStats {
                now: 40,
                avg: 38,
                p95: 90,
                peak: 90,
                min: 10,
            }
        );
        assert_eq!(series_stats(&[]), None);
    }
}
