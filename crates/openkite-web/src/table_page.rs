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
use openkite_ui::{
    namespace_filter, set_namespace_filter, Inspector, Permissions, ResourceTable, Row, TableState,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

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
}

#[allow(non_snake_case)]
pub fn TableView(props: TableViewProps) -> Element {
    let namespaced = props
        .rows
        .iter()
        .any(|row| row.namespace.as_deref().is_some_and(|ns| !ns.is_empty()));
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
    #[cfg(target_arch = "wasm32")]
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
        #[cfg(target_arch = "wasm32")]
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
    let kind_label = match target.as_ref() {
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
    let action_kind = inspector_kind.clone();
    let on_action = use_callback(move |action: String| {
        let mut next = inspector();
        match action.as_str() {
            "more" => next.toggle_menu(),
            "delete" => {
                if let Some(id) = next.open.clone() {
                    open_delete_confirm(&action_kind, &id);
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
            _ => {}
        }
        inspector.set(next);
    });
    let on_goto = use_callback(move |path: String| navigate_to(&path));

    let subtitle = props
        .subtitle
        .clone()
        .unwrap_or_else(|| format!("All {} in {}", props.label.to_lowercase(), props.cluster));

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
                kind_label,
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

/// What the lazy detail request produced for the open object. The host build only ever
/// produces `Idle` (SSR does not fetch), so the other two variants read as unused there.
#[derive(Clone, PartialEq)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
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

/// Singular kind label for the inspector header.
fn kind_label(kind: &str, label: &str) -> String {
    match kind {
        "pods" => "Pod".to_owned(),
        _ => label.trim_end_matches('s').to_owned(),
    }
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

/// The query without its `select` parameter, `None` when it carried nothing else.
#[cfg(any(target_arch = "wasm32", test))]
fn strip_select(search: &str) -> Option<String> {
    let kept: Vec<&str> = search
        .trim_start_matches('?')
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with("select="))
        .collect();
    if kept.is_empty() {
        None
    } else {
        Some(kept.join("&"))
    }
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
        assert_eq!(strip_select("?select=prod/api-0"), None);
        assert_eq!(strip_select(""), None);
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
}
