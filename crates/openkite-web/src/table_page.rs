//! The live resource table body: page head, `ResourceTable` and the inspector.
//!
//! This is the one component the SSR page and the hydrated page share, so the live
//! tree cannot drift from the markup the server sent. It owns the table state and
//! the inspector state; everything it renders comes from the rows it was handed.

use dioxus::prelude::*;
#[cfg(target_arch = "wasm32")]
use openkite_ui::detail::DetailReply;
use openkite_ui::detail::ObjectDetail;
use openkite_ui::dock_target::{
    SelectedRow, DOCK_LOGS_REQUEST, DOCK_TERMINAL_REQUEST, SELECTED_ROW,
};
use openkite_ui::inspector::{
    Detail, DetailState, EventLink, EventSummary, InspectorData, InspectorState, Range, Tab,
};
use openkite_ui::manifest_edit::ManifestEdit;
use openkite_ui::table::UsageSummary;
use openkite_ui::{
    namespace_filter, set_namespace_filter, Inspector, Permissions, ResourceTable, Row, TableState,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

use crate::action_request::ActionRequest;
use crate::wire_events::DetailTarget;

/// How often an open metrics tab re-reads usage. The sample cadence is the chart's resolution:
/// asking faster just draws a busier line over the same snapshot.
#[cfg(target_arch = "wasm32")]
const METRICS_POLL_MS: u32 = 15_000;

/// One poll interval. `document::eval` answers as soon as the bridge replies, not when the
/// timer inside its script fires, so a loop waiting on it spins and pins the renderer; a
/// `setTimeout` promise only settles when the interval is actually up.
#[cfg(target_arch = "wasm32")]
async fn poll_pause(ms: u32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ =
                window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms as i32);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Which dock tab an inspector quick action asks for.
///
/// The dock lives in the shell root while these buttons live in the page body, so the request
/// travels through the shared counters in `dock_target` instead of a prop. The inspector stays
/// open: the dock opens over it, so the reader keeps the object's details behind the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockRequest {
    Logs,
    Terminal,
}

impl DockRequest {
    fn for_action(action: &str) -> Option<Self> {
        match action {
            "logs" => Some(Self::Logs),
            "shell" => Some(Self::Terminal),
            _ => None,
        }
    }

    fn bump(self) {
        match self {
            Self::Logs => DOCK_LOGS_REQUEST.signal().set(DOCK_LOGS_REQUEST() + 1),
            Self::Terminal => DOCK_TERMINAL_REQUEST
                .signal()
                .set(DOCK_TERMINAL_REQUEST() + 1),
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct TableViewProps {
    /// Catalogue kind, e.g. `pods`.
    pub kind: String,
    /// Plural label, e.g. `Pods`.
    pub label: String,
    /// Nav group shown as the eyebrow, e.g. `Workloads`.
    #[props(default)]
    pub group: Option<String>,
    pub cluster: String,
    /// Why the rows are degraded, when the host could not read them live.
    #[props(default)]
    pub degraded: Option<String>,
    pub rows: Vec<Row>,
    /// State the table starts from; the payload's sort seeds this.
    pub state: TableState,
    #[props(default)]
    pub permissions: Permissions,
    /// Row id -> the object that row can explicitly link to. For `/events` this is never
    /// what a click opens: the row opens its own event inspector, and the link lives there.
    #[props(default)]
    pub targets: Vec<DetailTarget>,
    /// Row id -> the event's own inspector summary. Non-empty only on `/events`.
    #[props(default)]
    pub events: Vec<EventSummary>,
    /// Overrides the generated `All <kind> in <cluster>` line (`/events?uid=` names the
    /// object the page is scoped to).
    #[props(default)]
    pub subtitle: Option<String>,
    /// Live usage summary for summary-capable list kinds; absent elsewhere.
    #[props(default)]
    pub summary: Option<UsageSummary>,
}

#[allow(non_snake_case)]
pub fn TableView(props: TableViewProps) -> Element {
    let namespaced = props.state.namespaced;
    let shared_namespace = namespace_filter();
    let initial_state = props.state.clone();
    let mut state = use_signal(move || {
        let mut initial = initial_state.clone();
        if namespaced {
            if let Some(namespace) = shared_namespace.clone() {
                initial.namespace = Some(namespace);
            }
        }
        initial
    });
    let initial_range = openkite_ui::preferred_range();
    let mut inspector = use_signal(move || InspectorState {
        range: initial_range,
        ..Default::default()
    });
    let mut manifest_edit = use_signal(|| Option::<ManifestEdit>::None);
    let mut manifest_owner = use_signal(|| Option::<String>::None);
    // Settings changes the default window without a reload; apply it while no
    // object is open so the next selection starts at the chosen range.
    use_effect(move || {
        let preferred = openkite_ui::preferred_range();
        let mut next = inspector();
        if next.open.is_none() && next.set_range(preferred) {
            inspector.set(next);
        }
    });
    let mut scroll_top = use_signal(|| 0.0f64);

    // The editor belongs to the object that was inspected when it opened. Drop the draft
    // as soon as the selection or the panel changes so another object cannot inherit it.
    use_effect(move || {
        let selected = inspector().open.clone();
        let mut owner = manifest_owner.peek().clone();
        let mut edit = manifest_edit.peek().clone();
        let previous = owner.clone();
        let cleared = sync_manifest_selection(&mut owner, &mut edit, selected.as_deref());
        if owner != previous {
            manifest_owner.set(owner);
            if cleared {
                manifest_edit.set(None);
            }
        }
    });

    use_effect(move || {
        if !namespaced {
            return;
        }
        let selected = namespace_filter();
        if state.peek().namespace != selected {
            let mut next = state.peek().clone();
            next.namespace = selected;
            next.page = 0;
            state.set(next);
        }
    });

    let on_state = use_callback(move |next: TableState| {
        if namespaced {
            set_namespace_filter(next.namespace.clone());
        }
        state.set(next);
    });
    let on_scroll = use_callback(move |top: f64| scroll_top.set(top));

    // A row click moves the panel to that object. Re-activating the row already on screen
    // is a no-op, as in the prototype (`openkite-console.js:1070`): it must not close the
    // panel, and it must not write the state either — one write is one detail request.
    // Opening a pod row also publishes the terminal target so the document's Logs/Shell quick
    // actions have a row to run against even when the panel was opened by landing, not a click.
    let open_kind = props.kind.clone();
    let open_rows = props.rows.clone();
    let on_open = use_callback(move |id: String| {
        let mut next = inspector();
        if !next.open(id.clone()) {
            return;
        }
        inspector.set(next);
        if open_kind == "pods" {
            if let Some(row) = open_rows.iter().find(|row| row.id == id) {
                if let Some(namespace) = row.namespace.clone().filter(|ns| !ns.is_empty()) {
                    SELECTED_ROW.signal().set(Some(SelectedRow {
                        namespace,
                        name: row.name.clone(),
                    }));
                }
            }
        }
    });

    let on_close = use_callback(move |_: ()| close_inspector(inspector));

    // A sheet row for an object this page does not have mounted lands here with `?select=`,
    // so the table opens it on arrival instead of showing a table with nothing selected.
    let landing_rows = props.rows.clone();
    let landing_kind = props.kind.clone();
    use_effect(move || {
        let Some((namespace, name)) = landed_selection() else {
            return;
        };
        let Some(row) = landing_rows.iter().find(|row| {
            row.name == name && row.namespace.as_deref().unwrap_or_default() == namespace
        }) else {
            return;
        };
        let mut next = inspector();
        if next.open(row.id.clone()) {
            inspector.set(next);
            if landing_kind == "pods" {
                if let Some(namespace) = row.namespace.clone().filter(|ns| !ns.is_empty()) {
                    SELECTED_ROW.signal().set(Some(SelectedRow {
                        namespace,
                        name: row.name.clone(),
                    }));
                }
                if logs_requested() {
                    DOCK_LOGS_REQUEST.signal().set(DOCK_LOGS_REQUEST() + 1);
                }
            }
            // The keyboard goes to the row, as a click leaves it, so Escape keeps working.
            focus_row(&row.id);
        }
        clear_landed_selection();
    });

    // One detail request per open object. The future reads the inspector signal, so opening,
    // closing or switching the panel re-runs it and Dioxus drops the request in flight; the
    // drop guard inside `request_detail` turns that into an aborted fetch. Switching is the
    // only write that reaches the signal with a new object — the table gets the inspected id
    // as a prop so the selected row follows the panel.
    // Usage is a snapshot: the server answers with the reading it has now, so a chart only
    // fills if the panel asks again. Poll while the metrics tab is open and the panel is up;
    // every other tab keeps the one read it already has.
    let mut tick = use_signal(|| 0u32);
    #[cfg(target_arch = "wasm32")]
    let _ticker = use_future(move || async move {
        loop {
            poll_pause(METRICS_POLL_MS).await;
            let state = inspector();
            if state.open.is_some() && state.tab == Tab::Metrics {
                tick += 1;
            }
        }
    });

    let fetch_kind = props.kind.clone();
    let fetch_rows = props.rows.clone();
    let fetch_targets = props.targets.clone();
    let fetch_events = props.events.clone();
    let detail = use_resource(move || {
        let _ = tick();
        let range = inspector().range;
        let kind = fetch_kind.clone();
        let rows = fetch_rows.clone();
        let targets = fetch_targets.clone();
        let events = fetch_events.clone();
        async move {
            let Some(id) = inspector().open.clone() else {
                return Fetch::Idle;
            };
            let Some((request_kind, namespace, name)) =
                detail_request_for(&id, &kind, &rows, &targets, &events)
            else {
                return Fetch::Idle;
            };
            request_detail(&request_kind, namespace.as_deref(), &name, range).await
        }
    });

    let on_keydown = move |event: KeyboardEvent| {
        if event.key() == Key::Escape && inspector().is_open() {
            event.prevent_default();
            close_inspector(inspector);
        }
    };

    let open = inspector();
    let open_row = open
        .open
        .as_ref()
        .and_then(|id| props.rows.iter().find(|row| &row.id == id))
        .cloned();
    // The inspected object: an event row inspects the event itself; every other row is the
    // row itself, or the object its link points at.
    let event = open
        .open
        .as_ref()
        .and_then(|id| props.events.iter().find(|event| &event.row == id))
        .cloned();
    let raw_target = open
        .open
        .as_ref()
        .and_then(|id| props.targets.iter().find(|target| &target.row == id))
        .cloned();
    let target = if event.is_some() {
        None
    } else {
        raw_target.clone()
    };
    let event_link = match (event.as_ref(), raw_target.as_ref()) {
        (Some(event), Some(link)) if !link.path.is_empty() => Some(EventLink {
            label: involved_label(event, link),
            href: openkite_ui::shell::select_href(&link.path, &link.namespace, &link.name),
        }),
        _ => None,
    };
    let data = match open_row.as_ref() {
        None => InspectorData::default(),
        Some(_) if event.is_some() => InspectorData::default(),
        Some(row) => {
            // A row that points at another object has no properties of its own worth
            // showing, so the panel starts empty and waits for the detail request.
            let mut data = if target.is_some() {
                InspectorData::default()
            } else {
                InspectorData::with_detail(detail_for(row))
            };
            // The row never carries containers, YAML, events or usage, so the panes read
            // their state off the fetch instead of off the row.
            match detail() {
                Some(Fetch::Ready(object)) => data = object.merge(data),
                Some(Fetch::Failed(error)) => {
                    data.detail_state = DetailState::Failed;
                    data.detail_error = Some(error);
                }
                _ => data.detail_state = DetailState::Loading,
            }
            data
        }
    };
    let label_of = |kind: &str, label: &str| kind_label(kind, label);
    let kind_text = match target.as_ref() {
        Some(target) => label_of(&target.kind, &target.label),
        None => label_of(&props.kind, &props.label),
    };
    let name = match target.as_ref() {
        Some(target) => target.name.clone(),
        None => open_row
            .as_ref()
            .map(|row| row.name.clone())
            .unwrap_or_default(),
    };
    let namespace = match target.as_ref() {
        Some(target) if !target.namespace.is_empty() => Some(target.namespace.clone()),
        Some(_) => None,
        None => open_row.as_ref().and_then(|row| row.namespace.clone()),
    };
    let inspector_kind = match target.as_ref() {
        Some(target) => target.kind.clone(),
        None => props.kind.clone(),
    };

    let tab_kind = inspector_kind.clone();
    let on_tab = use_callback(move |tab: Tab| {
        let mut next = inspector();
        next.show_tab(&tab_kind, tab);
        inspector.set(next);
    });
    // The write is what re-runs the detail resource with the new window; picking the chip
    // already showing changes nothing, so it must not refetch.
    let on_range = use_callback(move |range: Range| {
        let mut next = inspector();
        if next.set_range(range) {
            inspector.set(next);
        }
    });
    let action_target = ActionTarget {
        plural: inspector_kind.clone(),
        namespace: namespace.clone(),
        name: name.clone(),
    };
    let manifest_text = data.manifest.as_ref().map(|manifest| manifest.text.clone());
    let on_action = use_callback(move |action: String| {
        let mut next = inspector();
        match action.as_str() {
            "more" => next.toggle_menu(),
            "edit" => {
                let Some(edit) = start_manifest_edit(manifest_text.as_deref()) else {
                    return;
                };
                manifest_edit.set(Some(edit));
                next.tab = Tab::Yaml;
                inspector.set(next);
                return;
            }
            "delete" => {
                if let Some(id) = next.open.clone() {
                    open_delete_confirm(&action_target.plural, &id);
                }
            }
            "copy-name" => {
                if let Some(id) = next.open.clone() {
                    copy_name(&id);
                }
            }
            // Logs and Shell act on the shell root's dock. Ask its request counter for the tab;
            // the inspector stays open so on mobile the dock overlays it and the reader does not
            // lose the panel they came from.
            "logs" | "shell" => {
                if let Some(request) = DockRequest::for_action(&action) {
                    request.bump();
                }
                return;
            }
            "scale" => {
                let Some(replicas) = prompt_replicas() else {
                    return;
                };
                let request = action_target.scale(replicas);
                spawn(async move {
                    finish_action(post_action(&request).await);
                });
                return;
            }
            "restart" | "trigger" | "cordon" | "drain" => {
                let request = action_target.request(&action);
                spawn(async move {
                    finish_action(post_action(&request).await);
                });
                return;
            }
            _ => {}
        }
        inspector.set(next);
    });
    let on_goto = use_callback(move |path: String| navigate_to(&path));

    let editor_text = data.manifest.as_ref().map(|manifest| manifest.text.clone());
    let on_manifest_edit = use_callback(move |_: ()| {
        if let Some(edit) = start_manifest_edit(editor_text.as_deref()) {
            manifest_edit.set(Some(edit));
        }
    });
    let on_manifest_input = use_callback(move |text: String| {
        if let Some(mut edit) = manifest_edit() {
            edit.edit(text);
            manifest_edit.set(Some(edit));
        }
    });
    let on_manifest_reset = use_callback(move |_: ()| {
        if let Some(mut edit) = manifest_edit() {
            edit.reset();
            manifest_edit.set(Some(edit));
        }
    });
    let on_manifest_cancel = use_callback(move |_: ()| manifest_edit.set(None));
    let manifest_target_plural = props.kind.clone();
    let manifest_target_ns = namespace.clone();
    let manifest_target_name = name.clone();
    let on_manifest_dry_run = use_callback(move |_: ()| {
        let Some(mut edit) = manifest_edit() else {
            return;
        };
        if !edit.can_dry_run() {
            return;
        }
        edit.pending();
        manifest_edit.set(Some(edit.clone()));
        let target = ManifestTarget {
            plural: manifest_target_plural.clone(),
            namespace: manifest_target_ns.clone(),
            name: manifest_target_name.clone(),
        };
        let text = edit.text.clone();
        let baseline = edit.live.clone();
        spawn(async move {
            let outcome = request_manifest(&target, &text, true).await;
            if let Some(mut current) = manifest_edit() {
                let original = serde_yaml_ng::from_str::<serde_json::Value>(&baseline)
                    .unwrap_or(serde_json::Value::Null);
                match outcome {
                    ManifestOutcome::Accepted(object) => current.dry_ran(&original, &object),
                    ManifestOutcome::Conflict(message) => {
                        current.conflicted(message, &text, &baseline)
                    }
                    ManifestOutcome::Failed(message) => current.failed(message),
                }
                manifest_edit.set(Some(current));
            }
        });
    });
    let dry_target_plural = props.kind.clone();
    let dry_target_ns = namespace.clone();
    let dry_target_name = name.clone();
    let on_manifest_apply = use_callback(move |_: ()| {
        let Some(mut edit) = manifest_edit() else {
            return;
        };
        if !edit.can_apply() {
            return;
        }
        edit.pending();
        manifest_edit.set(Some(edit.clone()));
        let target = ManifestTarget {
            plural: dry_target_plural.clone(),
            namespace: dry_target_ns.clone(),
            name: dry_target_name.clone(),
        };
        let text = edit.text.clone();
        let baseline = edit.live.clone();
        spawn(async move {
            let outcome = request_manifest(&target, &text, false).await;
            if apply_refreshes_manifest(&outcome) {
                tick += 1;
            }
            if let Some(mut current) = manifest_edit() {
                let original = serde_yaml_ng::from_str::<serde_json::Value>(&baseline)
                    .unwrap_or(serde_json::Value::Null);
                match outcome {
                    ManifestOutcome::Accepted(object) => current.applied(&object, &original),
                    ManifestOutcome::Conflict(message) => {
                        current.conflicted(message, &text, &baseline)
                    }
                    ManifestOutcome::Failed(message) => current.failed(message),
                }
                manifest_edit.set(Some(current));
            }
        });
    });

    let subtitle = props
        .subtitle
        .clone()
        .unwrap_or_else(|| format!("All {} in {}", props.label.to_lowercase(), props.cluster));

    let create_one = kind_label(&props.kind, &props.label);
    let create_label = if create_one.chars().count() > 14 {
        "Create resource".to_owned()
    } else {
        format!("Create {create_one}")
    };
    let create_image = props
        .state
        .create_defaults
        .image
        .clone()
        .unwrap_or_default();
    let create_replicas = props
        .state
        .create_defaults
        .replicas
        .map(|replicas| replicas.to_string())
        .unwrap_or_default();
    rsx! {
        div {
            class: "table-view",
            onkeydown: on_keydown,
            div { class: "page-head",
                div {
                    if let Some(group) = props.group.clone() {
                        div { class: "eyebrow", "{group}" }
                    }
                    h1 { "{props.label}" }
                    p { class: "page-sub", "{subtitle}" }
                }
                if shows_create(&props.kind, &props.permissions) {
                    button {
                        r#type: "button",
                        class: "btn btn-primary",
                        id: "createBtn",
                        "data-create-kind": "{props.kind}",
                        "data-create-one": "{create_one}",
                        "data-create-plural": "{props.kind}",
                        "data-create-namespaced": if props.state.namespaced { "true" } else { "false" },
                        "data-create-image": "{create_image}",
                        "data-create-replicas": "{create_replicas}",
                        svg { class: "icon", use { href: "#i-plus" } }
                        "{create_label}"
                    }
                }
            }
            if let Some(summary) = props.summary.clone() {
                UsageSummaryPanel { summary }
            }
            if let Some(reason) = props.degraded.clone() {
                p { class: "page-note", "{reason}" }
            }
            ResourceTable {
                kind: props.kind.clone(),
                label: props.label.clone(),
                rows: props.rows.clone(),
                state: state(),
                namespaces: Vec::new(),
                inspected: open.open.clone(),
                on_open,
                on_state,
                scroll_top: scroll_top(),
                on_scroll,
                permissions: props.permissions.clone(),
                path: String::new(),
                scope: props.cluster.clone(),
            }
            Inspector {
                name,
                kind_label: kind_text,
                kind: inspector_kind.clone(),
                namespace,
                state: open,
                data,
                on_close,
                on_tab,
                on_action,
                on_goto,
                on_range,
                permissions: props.permissions.clone(),
                event,
                event_link,
                manifest_edit: manifest_edit(),
                on_manifest_edit,
                on_manifest_input,
                on_manifest_reset,
                on_manifest_dry_run,
                on_manifest_apply,
                on_manifest_cancel,
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct UsageSummaryPanelProps {
    summary: UsageSummary,
}

fn chart_points(samples: &[u8]) -> String {
    if samples.is_empty() {
        return String::new();
    }
    if samples.len() == 1 {
        return format!(
            "0,{} 100,{}",
            28 - (u32::from(samples[0].min(100)) * 28 / 100),
            28 - (u32::from(samples[0].min(100)) * 28 / 100)
        );
    }
    samples
        .iter()
        .enumerate()
        .map(|(index, pct)| {
            let x = index * 100 / (samples.len() - 1);
            let y = 28 - (u32::from((*pct).min(100)) * 28 / 100);
            format!("{x},{y}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[allow(non_snake_case)]
fn UsageSummaryPanel(props: UsageSummaryPanelProps) -> Element {
    let summary = props.summary;
    let mut open = use_signal(|| true);
    let mut active = use_signal(|| 0usize);
    let expanded = open();
    let selected = active().min(summary.ranges.len().saturating_sub(1));
    let current = summary.ranges.get(selected).cloned();
    let cpu_pct = current.as_ref().and_then(|range| range.cpu_pct);
    let mem_pct = current.as_ref().and_then(|range| range.mem_pct);
    let range_label = current
        .as_ref()
        .map(|range| range.label.as_str())
        .unwrap_or_default();
    let cpu_points = current
        .as_ref()
        .map(|range| chart_points(&range.cpu_samples))
        .unwrap_or_default();
    let mem_points = current
        .as_ref()
        .map(|range| chart_points(&range.mem_samples))
        .unwrap_or_default();
    let arc = |pct: Option<u8>| {
        pct.map(|pct| {
            let pct = pct.min(100);
            (pct, 100u8 - pct)
        })
        .unwrap_or((0, 100))
    };
    let cpu_arc = arc(cpu_pct);
    let mem_arc = arc(mem_pct);
    let cpu_dash = format!("{} {}", cpu_arc.0, cpu_arc.1);
    let mem_dash = format!("{} {}", mem_arc.0, mem_arc.1);
    let cpu_aria = cpu_pct
        .map(|pct| format!("CPU usage {pct}%"))
        .unwrap_or_else(|| "CPU usage unavailable".to_owned());
    let mem_aria = mem_pct
        .map(|pct| format!("Memory usage {pct}%"))
        .unwrap_or_else(|| "Memory usage unavailable".to_owned());
    let cpu_chart_aria = cpu_pct
        .map(|pct| format!("CPU usage {pct}% average over {range_label}"))
        .unwrap_or_else(|| format!("CPU usage unavailable over {range_label}"));
    let mem_chart_aria = mem_pct
        .map(|pct| format!("Memory usage {pct}% average over {range_label}"))
        .unwrap_or_else(|| format!("Memory usage unavailable over {range_label}"));
    let cpu_value = cpu_pct
        .map(|pct| pct.to_string())
        .unwrap_or_else(|| "—".to_owned());
    let mem_value = mem_pct
        .map(|pct| pct.to_string())
        .unwrap_or_else(|| "—".to_owned());
    rsx! {
        div {
            class: "panel summary-panel",
            id: "wlSummary",
            "data-summary-kind": "true",
            "data-open": if expanded { "true" } else { "false" },
            div { class: "panel-head",
                button {
                    r#type: "button",
                    class: "sum-toggle",
                    "data-sum": "true",
                    "aria-expanded": if expanded { "true" } else { "false" },
                    onclick: move |_| open.set(!open()),
                    svg { class: "icon", use { href: "#i-chevron" } }
                    "Usage " span { class: "cnt", "{summary.count}" } " {summary.label}"
                }
                div { class: "range-tabs", role: "group", "aria-label": "Usage range",
                    for (index, range) in summary.ranges.iter().enumerate() {
                        button {
                            r#type: "button",
                            class: if index == selected { "active" } else { "" },
                            "data-range": "{range.id}",
                            "aria-pressed": if index == selected { "true" } else { "false" },
                            onclick: move |_| active.set(index),
                            "{range.label}"
                        }
                    }
                }
            }
            if expanded {
                div { class: "panel-body",
                    if let Some(note) = summary.note.clone() {
                        p { class: "muted-note", role: "status", "{note}" }
                    }
                    if let Some(range) = current {
                        if range.cpu_pct.is_none() && range.mem_pct.is_none() {
                            p { class: "muted-note", role: "status",
                                "Not enough stored history to average {range.label} yet."
                            }
                        }
                        div { class: "sum-circles",
                            div { class: "gauge-row",
                                div {
                                    class: "gauge",
                                    role: "img",
                                    "aria-label": "{cpu_aria}",
                                    "data-gmetric": "CPU",
                                    svg { view_box: "0 0 42 42", "aria-hidden": "true",
                                        circle { class: "g-bg", cx: "21", cy: "21", r: "15.9155" }
                                        circle {
                                            class: "g-fg",
                                            cx: "21",
                                            cy: "21",
                                            r: "15.9155",
                                            stroke: "var(--accent)",
                                            stroke_dasharray: "{cpu_dash}",
                                            transform: "rotate(-90 21 21)",
                                        }
                                    }
                                    div { class: "g-val",
                                        "{cpu_value}"
                                        if cpu_pct.is_some() {
                                            small { "%" }
                                        }
                                    }
                                    div { class: "g-label", "CPU" }
                                }
                                div {
                                    class: "gauge",
                                    role: "img",
                                    "aria-label": "{mem_aria}",
                                    "data-gmetric": "Memory",
                                    svg { view_box: "0 0 42 42", "aria-hidden": "true",
                                        circle { class: "g-bg", cx: "21", cy: "21", r: "15.9155" }
                                        circle {
                                            class: "g-fg",
                                            cx: "21",
                                            cy: "21",
                                            r: "15.9155",
                                            stroke: "var(--violet)",
                                            stroke_dasharray: "{mem_dash}",
                                            transform: "rotate(-90 21 21)",
                                        }
                                    }
                                    div { class: "g-val",
                                        "{mem_value}"
                                        if mem_pct.is_some() {
                                            small { "%" }
                                        }
                                    }
                                    div { class: "g-label", "Memory" }
                                }
                            }
                        }
                        div { class: "sum-graphs",
                            div { class: "chart-grid",
                                figure { class: "chart-card", "data-chart": "CPU",
                                    figcaption {
                                        span { class: "ct", "CPU" }
                                        span { class: "cs",
                                            span { class: "chart-src", "History · {range.label}" }
                                        }
                                    }
                                    div { class: "chart-wrap",
                                        svg {
                                            class: "chart-svg",
                                            view_box: "0 0 100 28",
                                            preserve_aspect_ratio: "none",
                                            role: "img",
                                            "aria-label": "{cpu_chart_aria}",
                                            polyline {
                                                class: "line",
                                                fill: "none",
                                                stroke: "var(--accent)",
                                                stroke_width: "1.6",
                                                points: "{cpu_points}",
                                            }
                                        }
                                    }
                                }
                                figure { class: "chart-card", "data-chart": "Memory",
                                    figcaption {
                                        span { class: "ct", "Memory" }
                                        span { class: "cs",
                                            span { class: "chart-src", "History · {range.label}" }
                                        }
                                    }
                                    div { class: "chart-wrap",
                                        svg {
                                            class: "chart-svg",
                                            view_box: "0 0 100 28",
                                            preserve_aspect_ratio: "none",
                                            role: "img",
                                            "aria-label": "{mem_chart_aria}",
                                            polyline {
                                                class: "line",
                                                fill: "none",
                                                stroke: "var(--violet)",
                                                stroke_width: "1.6",
                                                points: "{mem_points}",
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    } else if summary.note.is_none() {
                        p { class: "muted-note", role: "status", "No live usage readings for this range." }
                    }
                }
            }
        }
    }
}

/// Decides whether an inspected row needs `/api/detail` and which object it names.
///
/// Event rows inspect themselves: their payload already carries every field the event
/// panel shows, so they never issue a detail request and never inherit the involved
/// object's identity. Every other row requests its linked object, or itself.
fn detail_request_for(
    id: &str,
    kind: &str,
    rows: &[Row],
    targets: &[DetailTarget],
    events: &[EventSummary],
) -> Option<(String, Option<String>, String)> {
    if events.iter().any(|event| event.row == id) {
        return None;
    }
    let row = rows.iter().find(|row| row.id == id)?;
    let target = targets.iter().find(|target| target.row == id);
    let request_kind = target
        .map_or(kind, |target| target.kind.as_str())
        .to_owned();
    let name = target
        .map_or(row.name.as_str(), |target| target.name.as_str())
        .to_owned();
    let namespace = match target {
        Some(target) if !target.namespace.is_empty() => Some(target.namespace.clone()),
        Some(_) => None,
        None => row.namespace.clone(),
    };
    Some((request_kind, namespace, name))
}

/// Moves the manifest editor to the newly selected object, dropping a draft that belonged
/// to the previous selection. Returns whether an editor was cleared.
fn sync_manifest_selection(
    owner: &mut Option<String>,
    edit: &mut Option<ManifestEdit>,
    selected: Option<&str>,
) -> bool {
    let selected = selected.map(str::to_owned);
    if *owner == selected {
        return false;
    }
    *owner = selected;
    let had_editor = edit.is_some();
    *edit = None;
    had_editor
}

/// Starts the manifest editor only from a loaded, non-empty manifest.
fn start_manifest_edit(text: Option<&str>) -> Option<ManifestEdit> {
    let text = text?;
    if text.trim().is_empty() {
        return None;
    }
    Some(ManifestEdit::start(text))
}

/// Whether a manifest apply outcome requires refetching the open object's detail.
fn apply_refreshes_manifest(outcome: &ManifestOutcome) -> bool {
    matches!(outcome, ManifestOutcome::Accepted(_))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ManifestTarget {
    plural: String,
    namespace: Option<String>,
    name: String,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
enum ManifestOutcome {
    Accepted(serde_json::Value),
    Conflict(String),
    Failed(String),
}

#[cfg(target_arch = "wasm32")]
#[derive(serde::Deserialize)]
struct ManifestReply {
    ok: bool,
    #[serde(default)]
    object: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

#[cfg(target_arch = "wasm32")]
async fn request_manifest(target: &ManifestTarget, yaml: &str, dry_run: bool) -> ManifestOutcome {
    let payload = serde_json::json!({
        "group": "",
        "version": "",
        "plural": target.plural,
        "namespace": target.namespace,
        "name": target.name,
        "yaml": yaml,
        "dry_run": dry_run,
    });
    let Some(window) = web_sys::window() else {
        return ManifestOutcome::Failed("This browser has no window to fetch from.".to_owned());
    };
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(&payload.to_string()));
    if let Ok(headers) = web_sys::Headers::new() {
        let _ = headers.set("content-type", "application/json");
        init.set_headers(&headers.into());
    }
    let response = match wasm_bindgen_futures::JsFuture::from(
        window.fetch_with_str_and_init("/api/manifest", &init),
    )
    .await
    {
        Ok(response) => response,
        Err(_) => {
            return ManifestOutcome::Failed(
                "The server did not answer the manifest request.".to_owned(),
            )
        }
    };
    let Ok(response) = response.dyn_into::<web_sys::Response>() else {
        return ManifestOutcome::Failed(
            "The manifest request did not return a response.".to_owned(),
        );
    };
    let status = response.status();
    let body = match response.text() {
        Ok(promise) => wasm_bindgen_futures::JsFuture::from(promise).await,
        Err(_) => Err(wasm_bindgen::JsValue::NULL),
    };
    let text = body
        .ok()
        .and_then(|body| body.as_string())
        .unwrap_or_default();
    match serde_json::from_str::<ManifestReply>(&text) {
        Ok(reply) if reply.ok => match reply.object {
            Some(object) => ManifestOutcome::Accepted(object),
            None => ManifestOutcome::Failed(
                reply
                    .message
                    .unwrap_or_else(|| "The manifest reply carried no object.".to_owned()),
            ),
        },
        Ok(reply) => {
            let message = reply
                .error
                .or(reply.message)
                .unwrap_or_else(|| format!("The manifest request failed ({status})."));
            if status == 409 {
                ManifestOutcome::Conflict(message)
            } else {
                ManifestOutcome::Failed(message)
            }
        }
        Err(_) => {
            ManifestOutcome::Failed(format!("The manifest reply could not be read ({status})."))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
async fn request_manifest(
    _target: &ManifestTarget,
    _yaml: &str,
    _dry_run: bool,
) -> ManifestOutcome {
    ManifestOutcome::Failed("Manifest editing needs a browser window.".to_owned())
}

/// What the lazy detail request produced for the open object. The host build only ever
/// produces `Idle` (SSR does not fetch), so the other two variants read as unused there.
#[derive(Clone, PartialEq)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[allow(clippy::large_enum_variant)]
enum Fetch {
    /// Nothing selected: no request was made.
    Idle,
    /// The request landed with the object's containers, manifest, events and usage.
    Ready(ObjectDetail),
    /// The request failed; the panes show this instead of a spinner forever.
    Failed(String),
}

/// Asks the server for one object's detail. The fetch is aborted when this future is dropped,
/// which is what closing the inspector does, so a late reply can never paint a closed panel.
#[cfg(target_arch = "wasm32")]
async fn request_detail(kind: &str, namespace: Option<&str>, name: &str, range: Range) -> Fetch {
    let payload = serde_json::json!({
        "kind": kind,
        "namespace": namespace,
        "name": name,
        "range": range.id(),
    });
    let Some(window) = web_sys::window() else {
        return Fetch::Failed("This browser has no window to fetch from.".to_owned());
    };
    let controller = match web_sys::AbortController::new() {
        Ok(controller) => AbortOnDrop(controller),
        Err(_) => return Fetch::Failed("This browser cannot cancel a request.".to_owned()),
    };
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(&payload.to_string()));
    init.set_signal(Some(&controller.0.signal()));
    if let Ok(headers) = web_sys::Headers::new() {
        let _ = headers.set("content-type", "application/json");
        init.set_headers(&headers.into());
    }

    let response = match wasm_bindgen_futures::JsFuture::from(
        window.fetch_with_str_and_init("/api/detail", &init),
    )
    .await
    {
        Ok(response) => response,
        Err(_) => return Fetch::Failed("The server did not answer the detail request.".to_owned()),
    };
    let Ok(response) = response.dyn_into::<web_sys::Response>() else {
        return Fetch::Failed("The detail request did not return a response.".to_owned());
    };
    let status = response.status();
    let body = match response.text() {
        Ok(promise) => wasm_bindgen_futures::JsFuture::from(promise).await,
        Err(_) => Err(wasm_bindgen::JsValue::NULL),
    };
    let text = body
        .ok()
        .and_then(|body| body.as_string())
        .unwrap_or_default();
    match serde_json::from_str::<DetailReply>(&text) {
        Ok(reply) if reply.ok => match reply.detail {
            Some(detail) => Fetch::Ready(detail),
            None => Fetch::Failed("The detail reply carried no object.".to_owned()),
        },
        Ok(reply) => Fetch::Failed(
            reply
                .error
                .unwrap_or_else(|| format!("the detail request failed ({status})")),
        ),
        Err(_) => Fetch::Failed(format!("The detail reply could not be read ({status}).")),
    }
}

/// Server-side rendering never asks: the panes render their pending state, and the hydrated
/// client fills them. A test build therefore sees exactly that pending state.
#[cfg(not(target_arch = "wasm32"))]
async fn request_detail(
    _kind: &str,
    _namespace: Option<&str>,
    _name: &str,
    _range: Range,
) -> Fetch {
    Fetch::Idle
}

/// Aborts the in-flight fetch when it goes out of scope, so closing the inspector cancels
/// the request instead of leaving it to finish into a panel nobody has open.
#[cfg(target_arch = "wasm32")]
struct AbortOnDrop(web_sys::AbortController);

#[cfg(target_arch = "wasm32")]
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Closes the inspector and hands the keyboard back to the row that opened it.
fn close_inspector(mut inspector: Signal<InspectorState>) {
    let previous = inspector().open.clone();
    let mut next = inspector();
    next.close();
    inspector.set(next);
    if let Some(id) = previous {
        focus_row(&id);
    }
}

/// Whether the page offers its create trigger: every resource list except the event
/// feed, and only when the reviewed identity may create objects of that kind.
fn shows_create(kind: &str, permissions: &Permissions) -> bool {
    kind != "events" && permissions.can_create()
}

/// Singular kind label for the inspector header and the create action.
fn kind_label(kind: &str, label: &str) -> String {
    let one = match kind {
        "pods" => "Pod",
        "nodes" => "Node",
        "namespaces" => "Namespace",
        "events" => "Event",
        "deployments" => "Deployment",
        "daemonsets" => "DaemonSet",
        "statefulsets" => "StatefulSet",
        "replicasets" => "ReplicaSet",
        "jobs" => "Job",
        "cronjobs" => "CronJob",
        "configmaps" => "ConfigMap",
        "secrets" => "Secret",
        "hpas" => "HorizontalPodAutoscaler",
        "services" => "Service",
        "ingresses" => "Ingress",
        "networkpolicies" => "NetworkPolicy",
        "pvcs" => "PersistentVolumeClaim",
        "pvs" => "PersistentVolume",
        "storageclasses" => "StorageClass",
        "serviceaccounts" => "ServiceAccount",
        "roles" => "Role",
        "clusterroles" => "ClusterRole",
        "rolebindings" => "RoleBinding",
        "crds" => "CustomResourceDefinition",
        "certificates" => "Certificate",
        "servicemonitors" => "ServiceMonitor",
        "applications" => "Application",
        "applicationsets" => "ApplicationSet",
        "appprojects" => "AppProject",
        _ => {
            return label.trim_end_matches('s').to_owned();
        }
    };
    one.to_owned()
}

/// The event's involved-object link label, preferring the server's real Kind over a plural trim.
fn involved_label(event: &EventSummary, link: &DetailTarget) -> String {
    let kind = if event.involved_kind.is_empty() {
        kind_label(&link.kind, &link.label)
    } else {
        event.involved_kind.clone()
    };
    format!("{kind}/{}", link.name)
}

/// The row's own cells, as the inspector's overview list.
fn detail_for(row: &Row) -> Detail {
    let mut props = Vec::new();
    if let Some(namespace) = &row.namespace {
        props.push(("Namespace".to_owned(), namespace.clone()));
    }
    for (id, value) in &row.cells {
        if value.is_empty() || id == "name" || id == "trend" {
            continue;
        }
        props.push((humanize(id), value.clone()));
    }
    Detail {
        props,
        ..Detail::default()
    }
}

fn humanize(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    let mut upper = true;
    for ch in id.chars() {
        if ch == '-' || ch == '_' {
            upper = true;
            out.push(' ');
            continue;
        }
        if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Returns focus to the row that opened the inspector, so Escape never drops the
/// keyboard on `<body>`.
#[cfg(target_arch = "wasm32")]
fn focus_row(id: &str) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let selector = format!("tr[data-id=\"{}\"]", id.replace('"', "\\\""));
    let Ok(Some(element)) = document.query_selector(&selector) else {
        return;
    };
    if let Some(element) = element.dyn_ref::<web_sys::HtmlElement>() {
        let _ = element.focus();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn focus_row(_id: &str) {}

/// Selects the row and lets the existing bulk bar open the shared confirm dialog:
/// the inspector never grows a destructive path of its own.
#[cfg(target_arch = "wasm32")]
fn open_delete_confirm(kind: &str, id: &str) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let row = format!(
        "tr[data-id=\"{}\"] .row-check, tr[data-id=\"{}\"] input[type=\"checkbox\"]",
        id.replace('"', "\\\""),
        id.replace('"', "\\\"")
    );
    let Ok(Some(check)) = document.query_selector(&row) else {
        return;
    };
    if let Some(check) = check.dyn_ref::<web_sys::HtmlElement>() {
        check.click();
    }
    if let Ok(Some(button)) = document.query_selector("[data-bulk-delete]") {
        if let Some(button) = button.dyn_ref::<web_sys::HtmlElement>() {
            button.click();
        }
    }
    let _ = kind;
}

#[cfg(not(target_arch = "wasm32"))]
fn open_delete_confirm(_kind: &str, _id: &str) {}

#[cfg(target_arch = "wasm32")]
fn copy_name(id: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let _ = window.navigator().clipboard().write_text(id);
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_name(_id: &str) {}

#[cfg(target_arch = "wasm32")]
fn navigate_to(path: &str) {
    if let Some(window) = web_sys::window() {
        let _ = window.location().set_href(path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn navigate_to(_path: &str) {}

/// The object a visible quick action applies to: its resource plural, namespace (when the
/// resource is namespaced) and name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActionTarget {
    plural: String,
    namespace: Option<String>,
    name: String,
}

impl ActionTarget {
    /// A `POST /api/actions` body for one of the non-delete quick actions.
    fn request(&self, verb: &str) -> ActionRequest {
        ActionRequest {
            group: String::new(),
            version: "v1".to_owned(),
            plural: self.plural.clone(),
            namespace: self.namespace.clone(),
            name: self.name.clone(),
            verb: verb.to_owned(),
            typed: None,
            image: None,
            replicas: None,
            propagation: None,
            yaml: None,
            unschedulable: None,
        }
    }

    fn scale(&self, replicas: u32) -> ActionRequest {
        let mut request = self.request("scale");
        request.replicas = Some(replicas);
        request
    }
}

/// Replicas typed into the scale prompt: a positive whole number, or nothing.
#[cfg(any(target_arch = "wasm32", test))]
fn parse_replicas(input: &str) -> Option<u32> {
    let replicas: u32 = input.trim().parse().ok()?;
    (replicas > 0).then_some(replicas)
}

#[cfg(target_arch = "wasm32")]
fn prompt_replicas() -> Option<u32> {
    let window = web_sys::window()?;
    let answer = window
        .prompt_with_message("Desired replicas")
        .ok()
        .flatten()?;
    match parse_replicas(&answer) {
        Some(replicas) => Some(replicas),
        None => {
            let _ = window.alert_with_message("Replicas must be a positive whole number.");
            None
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn prompt_replicas() -> Option<u32> {
    None
}

#[cfg(target_arch = "wasm32")]
#[derive(serde::Deserialize)]
struct ActionReply {
    ok: bool,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// `POST /api/actions` with the typed request body. Ok means the action was accepted.
#[cfg(target_arch = "wasm32")]
async fn post_action(request: &ActionRequest) -> Result<(), String> {
    let payload = serde_json::to_string(request).map_err(|error| error.to_string())?;
    let Some(window) = web_sys::window() else {
        return Err("This browser has no window to fetch from.".to_owned());
    };
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(&payload));
    if let Ok(headers) = web_sys::Headers::new() {
        let _ = headers.set("content-type", "application/json");
        init.set_headers(&headers.into());
    }
    let response = match wasm_bindgen_futures::JsFuture::from(
        window.fetch_with_str_and_init("/api/actions", &init),
    )
    .await
    {
        Ok(response) => response,
        Err(_) => return Err("The server did not answer the action request.".to_owned()),
    };
    let Ok(response) = response.dyn_into::<web_sys::Response>() else {
        return Err("The action request did not return a response.".to_owned());
    };
    let status = response.status();
    let body = match response.text() {
        Ok(promise) => wasm_bindgen_futures::JsFuture::from(promise).await,
        Err(_) => Err(wasm_bindgen::JsValue::NULL),
    };
    let text = body
        .ok()
        .and_then(|body| body.as_string())
        .unwrap_or_default();
    match serde_json::from_str::<ActionReply>(&text) {
        Ok(reply) if reply.ok => Ok(()),
        Ok(reply) => Err(reply
            .error
            .or(reply.message)
            .unwrap_or_else(|| format!("The action request failed ({status})."))),
        Err(_) => Err(format!("The action reply could not be read ({status}).")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn post_action(_request: &ActionRequest) -> Result<(), String> {
    Err("Actions need a browser window.".to_owned())
}

/// Reload after a successful action so the table and inspector show the cluster's new state.
fn finish_action(result: Result<(), String>) {
    match result {
        Ok(()) => reload_page(),
        Err(message) => show_action_error(&message),
    }
}

fn reload_page() {
    #[cfg(target_arch = "wasm32")]
    if let Some(window) = web_sys::window() {
        let _ = window.location().reload();
    }
}

fn show_action_error(message: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(window) = web_sys::window() {
        let _ = window.alert_with_message(&format!("Action failed: {message}"));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = message;
}

/// The object a `?select=` landing names: namespace and name, or just a cluster-scoped name.
#[cfg(any(target_arch = "wasm32", test))]
fn parse_select(search: &str) -> Option<(String, String)> {
    let value = query_value(search, "select")?;
    if value.is_empty() {
        return None;
    }
    Some(match value.split_once('/') {
        Some((namespace, name)) => (namespace.to_owned(), name.to_owned()),
        None => (String::new(), value),
    })
}

/// The query without its landing parameters, `None` when it carried nothing else.
#[cfg(any(target_arch = "wasm32", test))]
fn strip_select(search: &str) -> Option<String> {
    let kept: Vec<&str> = search
        .trim_start_matches('?')
        .split('&')
        .filter(|part| {
            !part.is_empty() && !part.starts_with("select=") && !part.starts_with("logs=")
        })
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join("&"))
    }
}

/// Whether the row's Logs action asked this landing to open the log dock.
#[cfg(any(target_arch = "wasm32", test))]
fn logs_requested_from(search: &str) -> bool {
    query_value(search, "logs").as_deref() == Some("1")
}

#[cfg(target_arch = "wasm32")]
fn logs_requested() -> bool {
    web_sys::window()
        .and_then(|window| window.location().search().ok())
        .is_some_and(|search| logs_requested_from(&search))
}

#[cfg(not(target_arch = "wasm32"))]
fn logs_requested() -> bool {
    false
}

/// One query parameter's value.
#[cfg(any(target_arch = "wasm32", test))]
fn query_value(search: &str, key: &str) -> Option<String> {
    for part in search.trim_start_matches('?').split('&') {
        if let Some(value) = part
            .strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('='))
        {
            return Some(value.to_owned());
        }
    }
    None
}

#[cfg(target_arch = "wasm32")]
fn landed_selection() -> Option<(String, String)> {
    let search = web_sys::window()?.location().search().ok()?;
    parse_select(&search)
}

#[cfg(not(target_arch = "wasm32"))]
fn landed_selection() -> Option<(String, String)> {
    None
}

/// Drops the landing parameter, so a re-render cannot reopen what the user just closed.
#[cfg(target_arch = "wasm32")]
fn clear_landed_selection() {
    let Some(window) = web_sys::window() else {
        return;
    };
    let location = window.location();
    let (Ok(path), Ok(search)) = (location.pathname(), location.search()) else {
        return;
    };
    let url = match strip_select(&search) {
        Some(query) => format!("{path}?{query}"),
        None => path,
    };
    if let Ok(history) = window.history() {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&url));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn clear_landed_selection() {}

#[cfg(test)]
mod tests {
    use super::*;
    use dioxus::prelude::VirtualDom;
    use openkite_ui::table::UsageRange;

    fn row() -> Row {
        Row::new("uid-a", "api-0")
            .with_namespace("prod")
            .with_cell("status", "Running")
            .with_cell("restarts", "2")
    }

    #[test]
    fn detail_lists_the_rows_own_cells() {
        let detail = detail_for(&row());
        assert_eq!(
            detail.props,
            vec![
                ("Namespace".to_owned(), "prod".to_owned()),
                ("Restarts".to_owned(), "2".to_owned()),
                ("Status".to_owned(), "Running".to_owned()),
            ]
        );
    }

    #[test]
    fn detail_skips_empty_cells() {
        let mut row = row();
        row.cells.insert("node".to_owned(), String::new());
        assert!(detail_for(&row)
            .props
            .iter()
            .all(|(_, value)| !value.is_empty()));
    }

    #[test]
    fn pods_read_as_one_pod() {
        assert_eq!(kind_label("pods", "Pods"), "Pod");
        assert_eq!(kind_label("services", "Services"), "Service");
    }

    #[test]
    fn create_trigger_is_offered_on_resource_lists_only_when_creation_is_allowed() {
        let allowed = Permissions::allow_all();
        assert!(shows_create("pods", &allowed));
        assert!(shows_create("configmaps", &allowed));
        assert!(
            !shows_create("events", &allowed),
            "the event feed has no create"
        );

        let denied = Permissions::deny_all("forbidden");
        assert!(!shows_create("pods", &denied));
    }

    #[test]
    fn event_link_label_uses_the_involved_kind() {
        let event = EventSummary {
            involved_kind: "Ingress".to_owned(),
            involved_name: "edge".to_owned(),
            ..EventSummary::default()
        };
        let link = DetailTarget {
            row: "event/default/abc".to_owned(),
            kind: "ingresses".to_owned(),
            label: "Ingresses".to_owned(),
            path: "/networking/ingresses".to_owned(),
            namespace: "prod".to_owned(),
            name: "edge".to_owned(),
        };
        assert_eq!(involved_label(&event, &link), "Ingress/edge");
    }

    #[test]
    fn a_landing_names_the_row_the_sheet_asked_for() {
        assert_eq!(
            parse_select("?select=prod/api-0"),
            Some(("prod".to_owned(), "api-0".to_owned()))
        );
        assert_eq!(
            parse_select("?uid=7&select=kubernetes"),
            Some((String::new(), "kubernetes".to_owned()))
        );
        assert_eq!(parse_select("?uid=7"), None);
        assert_eq!(parse_select("?select="), None);
        assert_eq!(parse_select(""), None);
        // The parameter goes once the table has spent it: a re-render must not reopen it.
        assert_eq!(
            strip_select("?uid=7&select=prod/api-0"),
            Some("uid=7".to_owned())
        );
        assert_eq!(
            strip_select("?uid=7&select=prod/api-0&logs=1"),
            Some("uid=7".to_owned())
        );
        assert_eq!(strip_select("?select=prod/api-0"), None);
        assert_eq!(strip_select(""), None);
        assert!(logs_requested_from("?select=prod/api-0&logs=1"));
        assert!(!logs_requested_from("?select=prod/api-0"));
    }

    #[test]
    fn an_event_row_never_requests_api_detail() {
        let event_row = Row::new("event/default/abc", "api-0.abc")
            .with_namespace("prod")
            .with_cell("type", "Warning")
            .with_cell("reason", "BackOff");
        let summary = EventSummary {
            row: event_row.id.clone(),
            severity: "Warning".to_owned(),
            reason: "BackOff".to_owned(),
            involved_kind: "Pod".to_owned(),
            involved_name: "api-0".to_owned(),
            involved_namespace: "prod".to_owned(),
            ..EventSummary::default()
        };
        let target = DetailTarget {
            row: event_row.id.clone(),
            kind: "pods".to_owned(),
            label: "Pods".to_owned(),
            path: "/workloads/pods".to_owned(),
            namespace: "prod".to_owned(),
            name: "api-0".to_owned(),
        };
        let request = detail_request_for(
            &event_row.id,
            "events",
            std::slice::from_ref(&event_row),
            &[target],
            &[summary],
        );
        assert_eq!(request, None, "an event row must never fetch /api/detail");
    }

    #[test]
    fn a_non_event_row_still_requests_detail() {
        let request = detail_request_for("uid-a", "pods", &[row()], &[], &[]);
        assert_eq!(
            request,
            Some((
                "pods".to_owned(),
                Some("prod".to_owned()),
                "api-0".to_owned()
            ))
        );
    }

    #[test]
    fn usage_summary_panel_renders_heading_ranges_and_collapse() {
        let summary = UsageSummary {
            label: "deployments".to_owned(),
            count: 4,
            ranges: vec![
                UsageRange {
                    id: "1h".to_owned(),
                    label: "1h".to_owned(),
                    cpu_pct: Some(12),
                    mem_pct: Some(34),
                    cpu_samples: vec![10, 12],
                    mem_samples: vec![30, 34],
                },
                UsageRange {
                    id: "6h".to_owned(),
                    label: "6h".to_owned(),
                    cpu_pct: Some(18),
                    mem_pct: Some(28),
                    cpu_samples: vec![10, 18],
                    mem_samples: vec![30, 28],
                },
                UsageRange {
                    id: "24h".to_owned(),
                    label: "24h".to_owned(),
                    cpu_pct: Some(9),
                    mem_pct: None,
                    cpu_samples: vec![9],
                    mem_samples: Vec::new(),
                },
            ],
            note: None,
        };
        let mut dom =
            VirtualDom::new_with_props(UsageSummaryPanel, UsageSummaryPanelProps { summary });
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("wlSummary"));
        assert!(html.contains("Usage"));
        assert!(html.contains("deployments"));
        assert!(html.contains("data-range=\"1h\""));
        assert!(html.contains("data-range=\"6h\""));
        assert!(html.contains("data-range=\"24h\""));
        assert!(html.contains("data-sum=\"true\""));
        assert!(html.contains("aria-expanded=\"true\""));
        assert!(html.contains("CPU usage 12%"));
        assert!(html.contains("Memory usage 34%"));
    }

    #[test]
    fn usage_summary_panel_states_unavailable_metrics_without_dead_controls() {
        let summary = UsageSummary {
            label: "nodes".to_owned(),
            count: 2,
            ranges: Vec::new(),
            note: Some("No metrics-server readings are available for nodes.".to_owned()),
        };
        let mut dom =
            VirtualDom::new_with_props(UsageSummaryPanel, UsageSummaryPanelProps { summary });
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("No metrics-server readings are available for nodes."));
        assert!(!html.contains("data-range="));
        assert!(html.contains("Usage"));
    }

    #[test]
    fn logs_and_shell_actions_route_to_the_dock_requests() {
        assert_eq!(DockRequest::for_action("logs"), Some(DockRequest::Logs));
        assert_eq!(
            DockRequest::for_action("shell"),
            Some(DockRequest::Terminal)
        );
        for other in ["more", "delete", "copy-name", "edit", ""] {
            assert_eq!(
                DockRequest::for_action(other),
                None,
                "{other} is not a dock quick action"
            );
        }
    }

    fn target(plural: &str, namespace: Option<&str>, name: &str) -> ActionTarget {
        ActionTarget {
            plural: plural.to_owned(),
            namespace: namespace.map(str::to_owned),
            name: name.to_owned(),
        }
    }

    #[test]
    fn action_builder_posts_the_typed_request_body() {
        let scale = target("deployments", Some("prod"), "api").scale(3);
        assert_eq!(
            serde_json::to_value(&scale).expect("payload"),
            serde_json::json!({
                "group": "",
                "version": "v1",
                "plural": "deployments",
                "namespace": "prod",
                "name": "api",
                "verb": "scale",
                "typed": null,
                "image": null,
                "replicas": 3,
                "propagation": null,
                "yaml": null,
                "unschedulable": null,
            })
        );
        for verb in ["restart", "trigger", "cordon", "drain"] {
            let request = target("cronjobs", Some("batch-ns"), "nightly").request(verb);
            assert_eq!(request.verb, verb);
            assert_eq!(request.plural, "cronjobs");
            assert_eq!(request.namespace.as_deref(), Some("batch-ns"));
            assert_eq!(request.name, "nightly");
            assert_eq!(request.replicas, None);
        }
        let node = target("nodes", None, "worker-1").request("drain");
        assert_eq!(node.namespace, None);
    }

    #[test]
    fn scale_accepts_only_positive_whole_replicas() {
        assert_eq!(parse_replicas("3"), Some(3));
        assert_eq!(parse_replicas(" 12 "), Some(12));
        assert_eq!(parse_replicas("0"), None);
        assert_eq!(parse_replicas("-1"), None);
        assert_eq!(parse_replicas("1.5"), None);
        assert_eq!(parse_replicas("many"), None);
        assert_eq!(parse_replicas(""), None);
        assert_eq!(parse_replicas("4294967296"), None);
    }

    #[test]
    fn a_manifest_editor_is_cleared_when_the_selection_changes() {
        let manifest = "apiVersion: v1\nkind: Pod\nmetadata:\n  name: api-0\n";
        let mut owner = Some("uid-a".to_owned());
        let mut edit = start_manifest_edit(Some(manifest));
        assert!(edit.is_some());

        assert!(sync_manifest_selection(
            &mut owner,
            &mut edit,
            Some("uid-b")
        ));
        assert!(
            edit.is_none(),
            "a stale draft must not follow the new object"
        );
        assert_eq!(owner.as_deref(), Some("uid-b"));

        // A draft opened for the current object survives unrelated panel updates.
        let mut edit = start_manifest_edit(Some(manifest));
        assert!(!sync_manifest_selection(
            &mut owner,
            &mut edit,
            Some("uid-b")
        ));
        assert!(edit.is_some());

        // Closing the inspector also drops the draft and forgets the owner.
        assert!(sync_manifest_selection(&mut owner, &mut edit, None));
        assert!(edit.is_none());
        assert!(owner.is_none());
    }

    #[test]
    fn editing_waits_for_a_loaded_non_empty_manifest() {
        assert!(start_manifest_edit(None).is_none(), "still loading");
        assert!(start_manifest_edit(Some("")).is_none(), "empty manifest");
        assert!(
            start_manifest_edit(Some("  \n\t")).is_none(),
            "blank manifest"
        );

        let manifest = "apiVersion: v1\nkind: Pod\nmetadata:\n  name: api-0\n";
        let edit = start_manifest_edit(Some(manifest)).expect("loaded manifest starts an editor");
        assert_eq!(edit.text, manifest);
        assert_eq!(edit.live, manifest);
    }

    #[test]
    fn only_an_accepted_apply_triggers_a_detail_refresh() {
        assert!(apply_refreshes_manifest(&ManifestOutcome::Accepted(
            serde_json::json!({})
        )));
        assert!(!apply_refreshes_manifest(&ManifestOutcome::Conflict(
            "conflict".to_owned()
        )));
        assert!(!apply_refreshes_manifest(&ManifestOutcome::Failed(
            "failed".to_owned()
        )));
    }

    #[test]
    fn every_action_the_inspector_offers_has_a_web_handler() {
        let handled = [
            "more",
            "edit",
            "delete",
            "copy-name",
            "logs",
            "shell",
            "scale",
            "restart",
            "trigger",
            "cordon",
            "drain",
        ];
        for kind in [
            "pods",
            "deployments",
            "statefulsets",
            "daemonsets",
            "nodes",
            "cronjobs",
            "jobs",
            "replicasets",
            "namespaces",
            "services",
            "secrets",
            "configmaps",
            "pvcs",
            "storageclasses",
            "ingresses",
        ] {
            for action in openkite_ui::inspector::actions_for(kind) {
                assert!(
                    handled.contains(action),
                    "{kind} offers {action}, which the table page does not handle"
                );
            }
        }
        assert!(!openkite_ui::inspector::actions_for("daemonsets").contains(&"scale"));
    }
}
