//! The live resource table body: page head, `ResourceTable` and the inspector.
//!
//! This is the one component the SSR page and the hydrated page share, so the live
//! tree cannot drift from the markup the server sent. It owns the table state and
//! the inspector state; everything it renders comes from the rows it was handed.

use dioxus::prelude::*;
#[cfg(target_arch = "wasm32")]
use openkite_ui::detail::DetailReply;
use openkite_ui::detail::ObjectDetail;
use openkite_ui::inspector::{Detail, DetailState, InspectorData, InspectorState, Tab};
use openkite_ui::{Inspector, Permissions, ResourceTable, Row, TableState};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;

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
}

#[allow(non_snake_case)]
pub fn TableView(props: TableViewProps) -> Element {
    let mut state = use_signal(|| props.state.clone());
    let mut inspector = use_signal(InspectorState::default);
    let mut scroll_top = use_signal(|| 0.0f64);

    let on_state = use_callback(move |next: TableState| state.set(next));
    let on_scroll = use_callback(move |top: f64| scroll_top.set(top));

    let open_kind = props.kind.clone();
    let on_open = use_callback(move |id: String| {
        let mut next = inspector();
        next.open(id, &open_kind);
        inspector.set(next);
    });

    let on_close = use_callback(move |_: ()| close_inspector(inspector));

    // One detail request per open object. The future reads the inspector signal, so opening,
    // re-opening or closing the panel re-runs it and Dioxus drops the request in flight; the
    // drop guard inside `request_detail` turns that into an aborted fetch. The table is a
    // separate component reading its own props, so none of this re-renders it or moves the
    // selected row.
    let fetch_kind = props.kind.clone();
    let fetch_rows = props.rows.clone();
    let detail = use_resource(move || {
        let kind = fetch_kind.clone();
        let rows = fetch_rows.clone();
        async move {
            let Some(id) = inspector().open.clone() else {
                return Fetch::Idle;
            };
            let Some(row) = rows.iter().find(|row| row.id == id) else {
                return Fetch::Idle;
            };
            request_detail(&kind, row.namespace.as_deref(), &row.name).await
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
    let data = match open_row.as_ref() {
        None => InspectorData::default(),
        Some(row) => {
            let mut data = InspectorData::with_detail(detail_for(row));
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
    let kind_label = kind_label(&props.kind, &props.label);
    let name = open_row
        .as_ref()
        .map(|row| row.name.clone())
        .unwrap_or_default();
    let namespace = open_row.as_ref().and_then(|row| row.namespace.clone());
    let inspector_kind = props.kind.clone();

    let on_tab = use_callback(move |tab: Tab| {
        let mut next = inspector();
        next.show_tab(&inspector_kind, tab);
        inspector.set(next);
    });
    let action_kind = props.kind.clone();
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
            _ => {}
        }
        inspector.set(next);
    });
    let on_goto = use_callback(move |path: String| navigate_to(&path));

    let subtitle = format!("All {} in {}", props.label.to_lowercase(), props.cluster);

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
                kind: props.kind.clone(),
                namespace,
                state: open,
                data,
                on_close,
                on_tab,
                on_action,
                on_goto,
                permissions: props.permissions.clone(),
            }
        }
    }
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
async fn request_detail(kind: &str, namespace: Option<&str>, name: &str) -> Fetch {
    let payload = serde_json::json!({
        "kind": kind,
        "namespace": namespace,
        "name": name,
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
async fn request_detail(_kind: &str, _namespace: Option<&str>, _name: &str) -> Fetch {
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
}
