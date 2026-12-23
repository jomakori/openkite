//! The console's bottom dock, rendered live.
//!
//! The dock used to be server markup plus a `<script>` that posted to `/api/term` on its own.
//! That script was a second implementation of the terminal: it ran the command, appended the
//! lines and never told the pane, so the reducer's history, Ctrl-L and Ctrl-C were dead ends in
//! the browser. The dock is now a component. Every key and click is a [`DockAction`] and the
//! terminal's state lives in [`LogDock`] — ArrowUp/ArrowDown, Ctrl-L and Ctrl-C included — while
//! this file owns the single network edge: take the request the pane produced, POST it, hand the
//! answer back through the same pane.

use dioxus::prelude::*;
use openkite_ui::dock_target::{
    SelectedRow, DOCK_LOGS_REQUEST, DOCK_OPEN, DOCK_REQUEST, DOCK_TERMINAL_REQUEST, SELECTED_ROW,
};
#[cfg(any(target_arch = "wasm32", test))]
use openkite_ui::logs::DockTab;
use openkite_ui::logs::{
    decode_tab_order, AddMenuKey, AddMenuMode, DockAction, DockTabRef, LogDock, PodChoice,
};
#[cfg(target_arch = "wasm32")]
use openkite_ui::logs::{encode_tab_order, DOCK_TAB_ORDER_KEY};
use openkite_ui::logs_view::Dock;
#[cfg(target_arch = "wasm32")]
use openkite_ui::logs_view::ADD_MENU_POSITION_SCRIPT;
#[cfg(target_arch = "wasm32")]
use openkite_ui::term::TermKind;
use openkite_ui::term::{TermAction, TermLine, TermOutcome};

/// The pod the page's dock runs commands in, read from the wrapper's `data-term-*` attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockTarget {
    pub cluster: String,
    pub namespace: String,
    pub pod: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct DockLiveProps {
    /// Where the terminal runs; the prompt comes from it, not from the DOM.
    pub target: DockTarget,
}

/// Puts the keyboard back in the prompt, and keeps trying for a few frames.
///
/// A run disables the input, which drops focus to the body: without this the next ArrowUp would go
/// nowhere and the history would look broken again. Scoped to the hydrated root because the
/// server-rendered copy of the dock is still in the document (hidden, not removed), so an
/// unscoped query would focus its dead input instead of this one.
const FOCUS: &str = r"(function () {
  var tries = 0;
  function focus() {
    var input = document.querySelector('#ok-shell-root .term-prompt input');
    if (input && !input.disabled) { input.focus(); return; }
    if (tries++ < 40) requestAnimationFrame(focus);
  }
  focus();
})();";

/// Runs [`FOCUS`] off the render path.
fn keep_focus() {
    spawn(async move {
        let _ = document::eval(FOCUS).await;
    });
}

/// Shows the Logs tab and points its pane at the pod the inspector is showing.
///
/// Without this the tab opens on an empty body: the dock starts with no panes, so `ShowLogs`
/// only switches tabs and a reader coming from a pod inspector sees no pod at all. Re-clicking
/// for the same pod focuses the existing pane instead of retargeting it, so buffered lines are
/// not thrown away.
fn open_logs_for(dock: &mut LogDock, selected: Option<&SelectedRow>) {
    if let Some(selected) = selected.filter(|row| !row.namespace.is_empty() && !row.name.is_empty())
    {
        if let Some(at) = dock.panes.iter().position(|pane| {
            pane.pod.namespace == selected.namespace && pane.pod.name == selected.name
        }) {
            let _ = dock.apply(DockAction::Focus(at));
        } else {
            let id = format!("pod/{}/{}", selected.namespace, selected.name);
            let pod = match dock.choices.iter().find(|choice| choice.id == id).cloned() {
                Some(choice) => choice,
                None => {
                    let pod = PodChoice::new(&id, &selected.name, &selected.namespace);
                    dock.choices.push(pod.clone());
                    pod
                }
            };
            dock.open_pod(pod);
        }
    }
    dock.open = true;
    dock.apply(DockAction::ShowLogs);
}

/// Opens the terminal tab and reports whether the dock changed.
fn open_terminal_for(dock: &mut LogDock) -> bool {
    dock.apply(DockAction::ShowTerminal)
}

/// Builds the dock the console mounts: default closed on Logs, then restores a saved strip order.
/// Restoring *after* construction keeps refs to tabs that are not open yet (for example `Log(0)`
/// before a pane exists) parked in `tab_order`, so they claim their saved slot when they appear.
/// Malformed stored values decode to `None` and leave natural order untouched.
fn dock_with_stored_order(cluster: &str, namespace: &str, stored_order: Option<&str>) -> LogDock {
    let mut dock = LogDock::for_context(cluster, namespace);
    // The mockup ships the dock closed (`aria-hidden="true"` until a tab opens it); opening
    // it on load buried the page behind a 340px panel on a phone. It starts on Logs so the
    // first open lands on a log pane instead of an empty terminal tab.
    dock.open = false;
    if let Some(order) = stored_order.and_then(decode_tab_order) {
        let _ = dock.apply(DockAction::RestoreTabOrder(order));
    }
    dock
}

/// Reads the saved dock tab order, if browser storage is available and readable.
#[cfg(target_arch = "wasm32")]
fn load_stored_tab_order() -> Option<String> {
    let window = web_sys::window()?;
    let storage = window.local_storage().ok().flatten()?;
    storage.get_item(DOCK_TAB_ORDER_KEY).ok().flatten()
}

#[cfg(not(target_arch = "wasm32"))]
fn load_stored_tab_order() -> Option<String> {
    None
}

/// Persists the dock's current strip order. Like the overview layout, every browser-storage
/// failure (no window, storage denied) is a silent no-op.
#[cfg(target_arch = "wasm32")]
fn persist_tab_order(tabs: &[DockTabRef]) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(Some(storage)) = window.local_storage() else {
        return;
    };
    let _ = storage.set_item(DOCK_TAB_ORDER_KEY, &encode_tab_order(tabs));
}

#[cfg(not(target_arch = "wasm32"))]
fn persist_tab_order(_tabs: &[DockTabRef]) {}

/// Wire row of `/api/dock-choices`, mirroring `PodChoice`'s add-menu fields.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, Clone, serde::Deserialize)]
struct DockChoiceWire {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    containers: Vec<String>,
    #[serde(default)]
    workload_kind: String,
    #[serde(default)]
    workload_name: String,
    #[serde(default)]
    subtitle: String,
    #[serde(default)]
    status: Option<String>,
}

#[cfg(any(target_arch = "wasm32", test))]
#[derive(Debug, serde::Deserialize)]
struct DockChoicesAnswer {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    choices: Vec<DockChoiceWire>,
}

/// Maps a `/api/dock-choices` body onto pod choices, skipping malformed rows.
#[cfg(any(target_arch = "wasm32", test))]
fn choices_from_body(body: &str) -> Option<Vec<PodChoice>> {
    let answer: DockChoicesAnswer = serde_json::from_str(body).ok()?;
    if !answer.ok {
        return None;
    }
    let choices = answer
        .choices
        .into_iter()
        .filter(|row| !row.id.is_empty() && !row.name.is_empty() && !row.namespace.is_empty())
        .map(|row| {
            let mut choice = PodChoice::new(&row.id, &row.name, &row.namespace);
            let containers: Vec<&str> = row.containers.iter().map(String::as_str).collect();
            if !containers.is_empty() {
                choice = choice.with_containers(&containers);
            }
            if !row.workload_kind.is_empty() || !row.workload_name.is_empty() {
                let kind = if row.workload_kind.is_empty() {
                    "Pods"
                } else {
                    row.workload_kind.as_str()
                };
                let name = if row.workload_name.is_empty() {
                    row.name.as_str()
                } else {
                    row.workload_name.as_str()
                };
                choice = choice.with_workload(kind, name);
            }
            if !row.subtitle.is_empty() {
                choice = choice.with_subtitle(&row.subtitle);
            }
            if let Some(status) = row.status.as_deref().filter(|status| !status.is_empty()) {
                choice = choice.with_status(status);
            }
            choice
        })
        .collect();
    Some(choices)
}

/// Merges server choices into the dock without overriding an inspector-added choice.
#[cfg(any(target_arch = "wasm32", test))]
fn merge_choices(existing: &mut Vec<PodChoice>, incoming: Vec<PodChoice>) {
    for choice in incoming {
        if !existing.iter().any(|present| present.id == choice.id) {
            existing.push(choice);
        }
    }
}

/// Reads the workload choices the dock offers, once, from the browser.
#[cfg(target_arch = "wasm32")]
async fn fetch_choices() -> Option<Vec<PodChoice>> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestInit, Response};

    let window = web_sys::window()?;
    let init = RequestInit::new();
    init.set_method("GET");
    let request = Request::new_with_str_and_init("/api/dock-choices", &init).ok()?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .ok()?;
    let response: Response = response.dyn_into().ok()?;
    if !response.ok() {
        return None;
    }
    let body = JsFuture::from(response.text().ok()?).await.ok()?;
    let body = body.as_string()?;
    choices_from_body(&body)
}

/// The pod a submitted line runs in: a pod-bound shell tab wins over the inspector row.
fn submitted_target(
    base: &DockTarget,
    bound: Option<&(PodChoice, Option<String>)>,
    selected: Option<&SelectedRow>,
) -> (DockTarget, Option<String>) {
    if let Some((choice, container)) = bound {
        return (
            DockTarget {
                cluster: base.cluster.clone(),
                namespace: choice.namespace.clone(),
                pod: choice.name.clone(),
            },
            container.clone(),
        );
    }
    let target = match selected.filter(|row| !row.name.is_empty()) {
        Some(row) => DockTarget {
            cluster: base.cluster.clone(),
            namespace: row.namespace.clone(),
            pod: row.name.clone(),
        },
        None => base.clone(),
    };
    (target, None)
}

#[allow(non_snake_case)]
pub fn DockLive(props: DockLiveProps) -> Element {
    let DockLiveProps { target } = props;
    let mut dock = use_signal({
        let target = target.clone();
        move || {
            let stored = load_stored_tab_order();
            dock_with_stored_order(&target.cluster, &target.namespace, stored.as_deref())
        }
    });

    // Persist every strip-order change (drag reorder, pane drop, close/add tab, requests) with a
    // reactive effect. The first run seeds the baseline from the already-restored dock and skips
    // writing, so initialization can never overwrite the stored order with defaults.
    let tab_order = use_memo(move || dock.read().tab_order.clone());
    let mut persisted_order = use_signal(&*tab_order);
    use_effect(move || {
        let order = tab_order();
        if *persisted_order.peek() == order {
            return;
        }
        persist_tab_order(&order);
        persisted_order.set(order);
    });

    // The prompt names the namespace the inspector is showing: the dock sits in the shell root,
    // so the selection reaches it through the shared signal instead of a prop.
    use_effect({
        let cluster = target.cluster.clone();
        move || {
            let mut dock = dock;
            if let Some(selected) = SELECTED_ROW().filter(|row| !row.namespace.is_empty()) {
                dock.write().set_context(&cluster, &selected.namespace);
            }
        }
    });

    // The inspector's Logs and Shell quick actions ask the dock for a tab through counters:
    // they live in the page body, the dock in the shell root. Logs opens on that tab with the
    // selected pod's pane; Shell opens the terminal tab.
    let mut seen_logs_request = use_signal(|| *DOCK_LOGS_REQUEST.peek());
    use_effect(move || {
        let request = DOCK_LOGS_REQUEST();
        if request == seen_logs_request() {
            return;
        }
        seen_logs_request.set(request);
        let selected = SELECTED_ROW();
        let mut dock = dock;
        let mut state = dock.write();
        open_logs_for(&mut state, selected.as_ref());
    });
    let mut seen_terminal_request = use_signal(|| *DOCK_TERMINAL_REQUEST.peek());
    use_effect(move || {
        let request = DOCK_TERMINAL_REQUEST();
        if request == seen_terminal_request() {
            return;
        }
        seen_terminal_request.set(request);
        let mut dock = dock;
        {
            let mut state = dock.write();
            open_terminal_for(&mut state);
        }
        keep_focus();
    });

    // The topbar button and the mobile Console tab toggle the dock: below 767px the mockup hides
    // the in-dock toggle, so the bottom tab is what a phone uses. The click arrives as a bumped
    // counter rather than a prop because both buttons live outside the dock.
    let mut seen_request = use_signal(|| *DOCK_REQUEST.peek());
    use_effect(move || {
        let request = DOCK_REQUEST();
        if request != seen_request() {
            seen_request.set(request);
            let mut dock = dock;
            dock.write().apply(DockAction::Toggle);
        }
    });

    // Seed the add-tab menu with the server's workload choices once the browser is live.
    #[cfg(target_arch = "wasm32")]
    use_future(move || async move {
        if let Some(choices) = fetch_choices().await {
            let mut dock = dock;
            let mut state = dock.write();
            merge_choices(&mut state.choices, choices);
        }
    });

    // Reposition the add-tab menu against its anchor after each open in the browser.
    let add_menu_open = use_memo(move || dock.read().add_menu.open);
    use_effect(move || {
        if add_menu_open() {
            #[cfg(target_arch = "wasm32")]
            spawn(async move {
                let _ = document::eval(ADD_MENU_POSITION_SCRIPT).await;
            });
        }
    });

    // Publish the state the Console tab renders from (`aria-pressed`, active style), and mirror
    // it onto `<body>` for the stylesheet's `body.dock-open .main` padding rules.
    let dock_open = use_memo(move || dock.read().open);
    use_effect(move || {
        let open = dock_open();
        DOCK_OPEN.signal().set(open);
        let _ = document::eval(&format!(
            "document.body.classList.toggle('dock-open', {open})"
        ));
    });

    // Follow logs while the dock is open on the Logs tab. Pane state decides who reads:
    // paused/stopped panes are skipped, and each reply lands through `LogPane::observe`.
    use_future(move || async move {
        #[cfg(target_arch = "wasm32")]
        {
            loop {
                let state = dock.read().clone();
                if state.open && state.tab == DockTab::Logs && !state.panes.is_empty() {
                    let jobs: Vec<(usize, String, String, String)> = state
                        .panes
                        .iter()
                        .enumerate()
                        .filter(|(_, pane)| pane.wants())
                        .map(|(index, pane)| {
                            (
                                index,
                                pane.pod.namespace.clone(),
                                pane.pod.name.clone(),
                                pane.container.clone(),
                            )
                        })
                        .collect();
                    for (index, namespace, pod, container) in jobs {
                        let outcome = fetch_logs(&namespace, &pod, &container).await;
                        let mut state = dock.write();
                        if let Some(pane) = state.panes.get_mut(index) {
                            if pane.pod.namespace == namespace
                                && pane.pod.name == pod
                                && pane.container == container
                            {
                                match outcome {
                                    Ok(lines) => {
                                        pane.observe(&lines);
                                    }
                                    Err(error) => pane.fail(error),
                                }
                            }
                        }
                    }
                }
                wait_ms(1000).await;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = dock;
        }
    });

    let on_action = use_callback({
        let target = target.clone();
        move |action: DockAction| {
            // Submit is the one action with a network edge behind it: the pane has already echoed
            // the command and gone busy by the time it returns a request, so all that is left is
            // to run it and hand the answer back under the id it was issued with.
            let DockAction::Term(TermAction::Submit) = &action else {
                let cancelled = matches!(action, DockAction::Term(TermAction::Cancel));
                let shell_pick = dock.read().add_menu.mode == AddMenuMode::Shell
                    && matches!(
                        action,
                        DockAction::PickAddMenuRow(_) | DockAction::AddMenuKey(AddMenuKey::Enter)
                    );
                let terminal_tab = shell_pick
                    || matches!(
                        action,
                        DockAction::ShowTerminal
                            | DockAction::NewTerminal
                            | DockAction::FocusTab(DockTabRef::Terminal(_))
                            | DockAction::OpenShell(_)
                            | DockAction::OpenShellIn { .. }
                    );
                dock.write().apply(action);
                let showing_terminal = dock.read().open
                    && matches!(dock.read().active_tab(), Some(DockTabRef::Terminal(_)));
                if cancelled || (terminal_tab && showing_terminal) {
                    keep_focus();
                }
                return;
            };
            let bound = dock.read().active_terminal_choice();
            let term_index = match dock.read().active_tab() {
                Some(DockTabRef::Terminal(index)) => index,
                _ => 0,
            };
            let Some(request) = dock.write().active_terminal_mut().submit() else {
                return;
            };
            let target = target.clone();
            let mut dock = dock;
            spawn(async move {
                let selected = SELECTED_ROW.read().clone();
                let (target, container) =
                    submitted_target(&target, bound.as_ref(), selected.as_ref());
                let answer = post(&target, &request.command, container.as_deref()).await;
                let mut dock = dock.write();
                let pane = if term_index == 0 {
                    Some(&mut dock.term)
                } else {
                    dock.extra_terms
                        .get_mut(term_index - 1)
                        .map(|extra| &mut extra.pane)
                };
                if let Some(pane) = pane {
                    match answer {
                        Ok(lines) => {
                            pane.finish_lines(request.id, lines);
                        }
                        Err(reason) => {
                            pane.finish(request.id, TermOutcome::failed(reason));
                        }
                    }
                }
                drop(dock);
                keep_focus();
            });
        }
    });

    rsx! {
        div {
            class: "dock-slot",
            "data-term-ns": "{target.namespace}",
            "data-term-pod": "{target.pod}",
            "data-term-cluster": "{target.cluster}",
            onmounted: move |_| keep_focus(),
            Dock { dock: dock.read().clone(), host: crate::host_capabilities(), on_action }
        }
    }
}

/// Sleeps for the polling interval in the browser without spinning the renderer.
#[cfg(target_arch = "wasm32")]
async fn wait_ms(ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(window) = web_sys::window() {
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
struct LogsAnswer {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    lines: Vec<String>,
    #[serde(default)]
    error: Option<String>,
}

/// Reads the latest tail for one container from `/api/logs`.
#[cfg(target_arch = "wasm32")]
async fn fetch_logs(namespace: &str, pod: &str, container: &str) -> Result<Vec<String>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Headers, Request, RequestInit, Response};

    fn describe(error: wasm_bindgen::JsValue) -> String {
        error.as_string().unwrap_or_else(|| format!("{error:?}"))
    }

    let call = serde_json::json!({
        "namespace": namespace,
        "pod": pod,
        "container": if container.is_empty() { None } else { Some(container) },
        "tail_lines": 500,
    });
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(&call.to_string()));
    let headers = Headers::new().map_err(describe)?;
    headers
        .set("content-type", "application/json")
        .map_err(describe)?;
    init.set_headers(&headers);
    let window = web_sys::window().ok_or("no window to read logs from")?;
    let request = Request::new_with_str_and_init("/api/logs", &init).map_err(describe)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(describe)?;
    let response: Response = response
        .dyn_into()
        .map_err(|_| "the log request did not answer".to_owned())?;
    let body = JsFuture::from(response.text().map_err(describe)?)
        .await
        .map_err(describe)?;
    let body = body.as_string().unwrap_or_default();
    match serde_json::from_str::<LogsAnswer>(&body) {
        Ok(answer) if answer.ok && response.ok() => Ok(answer.lines),
        Ok(answer) => Err(answer
            .error
            .unwrap_or_else(|| format!("log request refused ({})", response.status()))),
        Err(_) => Err(format!(
            "log reply could not be read ({})",
            response.status()
        )),
    }
}

/// What `/api/term` answers with, mirrored so the client and the server agree on the wire without
/// the server module (axum, tokio) reaching the wasm build.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
struct TermAnswer {
    #[serde(default)]
    lines: Vec<TermAnswerLine>,
}

#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
struct TermAnswerLine {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    text: String,
}

/// A refusal: the route words its 400/404/405s as `{ ok: false, error }`.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
struct TermRefusal {
    #[serde(default)]
    error: String,
}

#[cfg(target_arch = "wasm32")]
async fn post(
    target: &DockTarget,
    command: &str,
    container: Option<&str>,
) -> Result<Vec<TermLine>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Headers, Request, RequestInit, Response};

    fn describe(error: wasm_bindgen::JsValue) -> String {
        error.as_string().unwrap_or_else(|| format!("{error:?}"))
    }

    let call = serde_json::json!({
        "namespace": target.namespace,
        "pod": target.pod,
        "container": container,
        "command": command,
    });
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_body(&wasm_bindgen::JsValue::from_str(&call.to_string()));
    let headers = Headers::new().map_err(describe)?;
    headers
        .set("content-type", "application/json")
        .map_err(describe)?;
    init.set_headers(&headers);

    let window = web_sys::window().ok_or("no window to run the command from")?;
    let request = Request::new_with_str_and_init("/api/term", &init).map_err(describe)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(describe)?;
    let response: Response = response
        .dyn_into()
        .map_err(|_| "the terminal request did not answer".to_owned())?;
    let body = JsFuture::from(response.text().map_err(describe)?)
        .await
        .map_err(describe)?;
    let body = body.as_string().unwrap_or_default();

    if !response.ok() {
        let reason = serde_json::from_str::<TermRefusal>(&body)
            .ok()
            .filter(|refusal| !refusal.error.is_empty())
            .map(|refusal| refusal.error)
            .unwrap_or_else(|| format!("terminal request refused ({})", response.status()));
        return Err(reason);
    }
    let answer: TermAnswer = serde_json::from_str(&body)
        .map_err(|error| format!("unreadable terminal answer: {error}"))?;
    Ok(answer
        .lines
        .into_iter()
        .map(|line| TermLine::new(kind(&line.kind), line.text))
        .collect())
}

#[cfg(not(target_arch = "wasm32"))]
async fn post(
    _target: &DockTarget,
    _command: &str,
    _container: Option<&str>,
) -> Result<Vec<TermLine>, String> {
    // The dock only exists in the browser; the server renders it for the first paint.
    Err("this build has no browser to run the command from".to_owned())
}

/// Maps a wire kind back onto the pane's own, defaulting to output.
#[cfg(target_arch = "wasm32")]
fn kind(kind: &str) -> TermKind {
    match kind {
        "cmd" => TermKind::Command,
        "err" => TermKind::Error,
        _ => TermKind::Output,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_request_opens_the_tab_with_the_selected_pods_pane() {
        let selected = SelectedRow {
            namespace: "prod".to_owned(),
            name: "api-7d9".to_owned(),
        };
        let mut dock = LogDock::default();
        open_logs_for(&mut dock, Some(&selected));

        assert!(dock.open, "Logs must open the dock");
        assert_eq!(dock.tab, DockTab::Logs);
        assert_eq!(dock.panes.len(), 1, "the selected pod gets a log pane");
        assert_eq!(dock.panes[0].pod.namespace, "prod");
        assert_eq!(dock.panes[0].pod.name, "api-7d9");
        assert_eq!(dock.choices.len(), 1, "the picker names the pod too");
    }

    #[test]
    fn logs_request_reuses_the_pane_for_the_same_pod_and_keeps_lines() {
        let selected = SelectedRow {
            namespace: "prod".to_owned(),
            name: "api-7d9".to_owned(),
        };
        let mut dock = LogDock::default();
        open_logs_for(&mut dock, Some(&selected));
        dock.panes[0].ingest(&["ready".to_owned()]);
        open_logs_for(&mut dock, Some(&selected));

        assert_eq!(dock.panes.len(), 1);
        assert_eq!(
            dock.panes[0].lines.len(),
            1,
            "reopening the same pod must not retarget and clear its lines"
        );
    }

    #[test]
    fn terminal_request_opens_the_terminal_tab() {
        let mut dock = LogDock::default();
        assert!(open_terminal_for(&mut dock), "the request changes the dock");
        assert!(dock.open, "the terminal request must open the dock");
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(!open_terminal_for(&mut dock), "reopening is a no-op");
    }

    #[test]
    fn initial_dock_restores_saved_order_and_ignores_malformed_storage() {
        let saved =
            openkite_ui::logs::encode_tab_order(&[DockTabRef::Log(0), DockTabRef::Terminal(0)]);
        let mut dock = dock_with_stored_order("prod", "payments", Some(&saved));
        assert!(!dock.open, "a restored dock still starts closed");
        assert_eq!(
            dock.tab_order,
            vec![DockTabRef::Log(0), DockTabRef::Terminal(0)]
        );
        assert_eq!(
            dock.tabs(),
            vec![DockTabRef::Terminal(0)],
            "a saved ref to a not-yet-open tab stays parked in tab_order"
        );
        dock.set_choices(vec![PodChoice::new("prod/api", "api", "prod")]);
        assert!(dock.apply(DockAction::AddPane("prod/api".to_owned())));
        assert_eq!(
            dock.tabs(),
            vec![DockTabRef::Log(0), DockTabRef::Terminal(0)],
            "the opened log pane claims its saved slot before the terminal"
        );

        for bad in ["", "t0,x1", "nope", "l-1", "t0,"] {
            let dock = dock_with_stored_order("prod", "payments", Some(bad));
            assert!(
                dock.tab_order.is_empty(),
                "malformed stored order {bad:?} must fall back to natural order"
            );
            assert_eq!(dock.tabs(), vec![DockTabRef::Terminal(0)]);
        }
    }

    #[test]
    fn focus_targets_the_terminal_prompt_inside_the_live_root() {
        assert!(
            FOCUS.contains("#ok-shell-root .term-prompt input"),
            "the dock renders the one-shot terminal prompt, not the retired session input"
        );
    }

    #[test]
    fn inspector_choice_id_matches_the_pod_choice_convention() {
        let selected = SelectedRow {
            namespace: "prod".to_owned(),
            name: "api-7d9".to_owned(),
        };
        let mut dock = LogDock::default();
        open_logs_for(&mut dock, Some(&selected));
        assert_eq!(dock.choices[0].id, "pod/prod/api-7d9");
        assert_eq!(dock.panes[0].pod.id, "pod/prod/api-7d9");
    }

    #[test]
    fn server_choices_merge_without_overriding_existing_ones() {
        let mut existing = vec![PodChoice::new("pod/prod/api-7d9", "api-7d9", "prod")];
        let incoming = vec![
            PodChoice::new("pod/prod/api-7d9", "api-7d9", "prod").with_status("Running"),
            PodChoice::new("deployment/prod/api", "api-7d9", "prod")
                .with_workload("Deployments", "api")
                .with_subtitle("prod · api-7d9")
                .with_status("2/2"),
        ];
        merge_choices(&mut existing, incoming);
        assert_eq!(existing.len(), 2, "duplicate ids are skipped");
        assert_eq!(existing[0].status, None, "existing choice is preserved");
        assert_eq!(existing[1].id, "deployment/prod/api");
        assert_eq!(existing[1].tab_label(), "api");
    }

    #[test]
    fn dock_choices_body_maps_workload_fields_and_skips_blank_rows() {
        let body = r#"{"ok":true,"choices":[
            {"id":"pod/demo/api-7d9f-abcde","name":"api-7d9f-abcde","namespace":"demo",
             "containers":["app"],"workload_kind":"Pods","workload_name":"api-7d9f-abcde",
             "subtitle":"demo · demo-a","status":"Running"},
            {"id":"deployment/demo/api","name":"api-7d9f-abcde","namespace":"demo",
             "containers":["app"],"workload_kind":"Deployments","workload_name":"api",
             "subtitle":"demo · api-7d9f-abcde","status":"2/2"},
            {"id":"","name":"x","namespace":"demo"}
        ]}"#;
        let choices = choices_from_body(body).expect("ok body parses");
        assert_eq!(choices.len(), 2, "malformed row skipped");
        assert_eq!(choices[0].subtitle, "demo · demo-a");
        assert_eq!(choices[1].workload_kind, "Deployments");
        assert_eq!(choices[1].workload_name, "api");
        assert_eq!(choices[1].status.as_deref(), Some("2/2"));
        assert!(choices_from_body(r#"{"ok":false,"choices":[]}"#).is_none());
    }

    #[test]
    fn bound_shell_tab_targets_its_pod_over_the_inspector_row() {
        let base = DockTarget {
            cluster: "prod".to_owned(),
            namespace: "fallback".to_owned(),
            pod: "fallback-pod".to_owned(),
        };
        let selected = SelectedRow {
            namespace: "payments".to_owned(),
            name: "inspector-pod".to_owned(),
        };
        let choice = PodChoice::new("deployment/prod/api", "api-7d9f-abcde", "prod")
            .with_workload("Deployments", "api");
        let (target, container) = submitted_target(
            &base,
            Some(&(choice, Some("app".to_owned()))),
            Some(&selected),
        );
        assert_eq!(target.namespace, "prod");
        assert_eq!(target.pod, "api-7d9f-abcde");
        assert_eq!(container.as_deref(), Some("app"));

        let (fallback, none) = submitted_target(&base, None, Some(&selected));
        assert_eq!(fallback.namespace, "payments");
        assert_eq!(fallback.pod, "inspector-pod");
        assert_eq!(none, None);
    }
}
