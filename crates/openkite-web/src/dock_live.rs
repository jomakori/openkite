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
use openkite_ui::logs::{DockAction, DockTab, LogDock, PodChoice, ShellCall};
use openkite_ui::logs_view::Dock;
#[cfg(target_arch = "wasm32")]
use openkite_ui::term::TermKind;
use openkite_ui::term::{TermAction, TermLine, TermOutcome};
use openkite_ui::terminal::TerminalSession;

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
/// server's copy of the shell is still in the document (hidden, not removed), so an unscoped query
/// would focus its dead input instead of this one.
const FOCUS: &str = r"(function () {
  var tries = 0;
  function focus() {
    var input = document.querySelector('#ok-shell-root .terminal-input')
      || document.querySelector('#ok-shell-root .term-prompt input');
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
            let id = format!("{}/{}", selected.namespace, selected.name);
            let pod = PodChoice::new(&id, &selected.name, &selected.namespace);
            if !dock.choices.iter().any(|choice| {
                choice.namespace == selected.namespace && choice.name == selected.name
            }) {
                dock.choices.push(pod.clone());
            }
            dock.open_pod(pod);
        }
    }
    dock.open = true;
    dock.apply(DockAction::ShowLogs);
}

/// Opens the terminal tab and reports whether the effect still has to start a session.
fn open_terminal_for(dock: &mut LogDock) -> bool {
    dock.apply(DockAction::ShowTerminal);
    wants_new_shell(dock.open, dock.tab, dock.shell.is_some(), true)
}

#[allow(non_snake_case)]
pub fn DockLive(props: DockLiveProps) -> Element {
    let DockLiveProps { target } = props;
    let mut dock = use_signal({
        let target = target.clone();
        move || {
            let mut dock = LogDock::for_context(&target.cluster, &target.namespace);
            // The mockup ships the dock closed (`aria-hidden="true"` until a tab opens it); opening
            // it on load buried the page behind a 340px panel on a phone.
            dock.open = false;
            dock.tab = DockTab::Terminal;
            dock
        }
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

    let shell_namespace = target.namespace.clone();
    // A shell starts only after an explicit request (the terminal tab or the "New shell" button),
    // so detaching leaves the pane idle instead of churning a fresh cluster-admin pod.
    let mut shell_request = use_signal(|| false);

    // A requested terminal session asks the server for one. The pane is installed before the
    // call goes out because `POST /api/shell` blocks until the shell pod is Ready: the user sees
    // the connecting state from the first frame instead of an empty panel.
    use_effect(move || {
        let requested = shell_request();
        if !requested {
            return;
        }
        let state = dock.read().clone();
        if !wants_new_shell(state.open, state.tab, state.shell.is_some(), requested) {
            shell_request.set(false);
            return;
        }
        shell_request.set(false);
        let mut dock = dock;
        let namespace = shell_namespace.clone();
        spawn(async move {
            dock.write().shell = Some(TerminalSession::new(&namespace, "", 80, 24));
            // The connecting frame already renders the shell input, so put the caret in it
            // before the pod-ready request returns.
            keep_focus();
            match create_shell().await {
                Ok(start) => {
                    let session = TerminalSession::new(&start.namespace, &start.id, 80, 24)
                        .with_limits(start.ttl_seconds, start.admin);
                    let id = start.id.clone();
                    let mut state = dock.write();
                    state.start_shell(id.clone(), session);
                    drop(state);
                    keep_focus();
                    stream_shell(dock, id);
                }
                Err(reason) => {
                    if let Some(session) = dock.write().shell.as_mut() {
                        session.fail(&reason);
                    }
                }
            }
        });
    });

    // The inspector's Logs and Shell quick actions ask the dock for a tab through counters:
    // they live in the page body, the dock in the shell root. Logs opens on that tab with the
    // selected pod's pane; Shell opens the terminal tab and requests a session like the dock's
    // own terminal button does.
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
        let wants_shell = {
            let mut state = dock.write();
            open_terminal_for(&mut state)
        };
        if wants_shell {
            shell_request.set(true);
        }
        keep_focus();
    });

    // Closing the dock or leaving the terminal tab ends the session: a shell pod running with no
    // pane behind it is exactly the leak the server's janitor exists to catch.
    use_effect(move || {
        let state = dock.read().clone();
        let wanted = state.open && state.tab == DockTab::Terminal;
        if wanted || (state.shell.is_none() && state.shell_id.is_none()) {
            return;
        }
        let mut dock = dock;
        let done = {
            let mut state = dock.write();
            state.end_shell();
            state.take_shell_done()
        };
        if !done.is_empty() {
            spawn(async move {
                close_shells(dock, done).await;
            });
        }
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
            let open = dock.read().open;
            dock.write().open = !open;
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

    let on_action = use_callback({
        let target = target.clone();
        move |action: DockAction| {
            // Submit is the one action with a network edge behind it: the pane has already echoed
            // the command and gone busy by the time it returns a request, so all that is left is
            // to run it and hand the answer back under the id it was issued with.
            if matches!(action, DockAction::Shell(_)) {
                let mut dock = dock;
                let (calls, done) = {
                    let mut state = dock.write();
                    state.apply(action);
                    (state.take_shell_calls(), state.take_shell_done())
                };
                if !calls.is_empty() || !done.is_empty() {
                    spawn(async move {
                        close_shells(dock, done).await;
                        feed_shell(dock, calls).await;
                    });
                }
                return;
            }
            let DockAction::Term(TermAction::Submit) = &action else {
                let cancelled = matches!(action, DockAction::Term(TermAction::Cancel));
                let terminal_tab = matches!(action, DockAction::ShowTerminal);
                let wants_shell = terminal_tab && dock.read().shell.is_none();
                dock.write().apply(action);
                if wants_shell {
                    shell_request.set(true);
                }
                if cancelled || terminal_tab {
                    keep_focus();
                }
                return;
            };
            let Some(request) = dock.write().term.submit() else {
                return;
            };
            let target = target.clone();
            let mut dock = dock;
            spawn(async move {
                let target = match SELECTED_ROW.read().clone() {
                    Some(selected) if !selected.name.is_empty() => DockTarget {
                        cluster: target.cluster,
                        namespace: selected.namespace,
                        pod: selected.name,
                    },
                    _ => target,
                };
                let answer = post(&target, &request.command).await;
                let mut dock = dock.write();
                match answer {
                    Ok(lines) => {
                        dock.term.finish_lines(request.id, lines);
                    }
                    Err(reason) => {
                        dock.term.finish(request.id, TermOutcome::failed(reason));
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
async fn post(target: &DockTarget, command: &str) -> Result<Vec<TermLine>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Headers, Request, RequestInit, Response};

    fn describe(error: wasm_bindgen::JsValue) -> String {
        error.as_string().unwrap_or_else(|| format!("{error:?}"))
    }

    let call = serde_json::json!({
        "namespace": target.namespace,
        "pod": target.pod,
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
async fn post(_target: &DockTarget, _command: &str) -> Result<Vec<TermLine>, String> {
    // The dock only exists in the browser; the server renders it for the first paint.
    Err("this build has no browser to run the command from".to_owned())
}

/// Whether the dock should ask the server for a new shell session.
///
/// Only an explicit request while the terminal tab is open and no session exists starts one:
/// detaching clears the shell without setting this, so the pane stays idle until the user asks
/// again with the "New shell" button (or re-picks the terminal tab).
#[must_use]
pub fn wants_new_shell(open: bool, tab: DockTab, has_shell: bool, requested: bool) -> bool {
    open && tab == DockTab::Terminal && !has_shell && requested
}

/// What `/api/shell` answers with, mirrored so the client and the server agree on the wire without
/// the server module (axum, tokio) reaching the wasm build.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
struct ShellCreated {
    #[serde(default)]
    id: String,
    #[serde(default)]
    namespace: String,
    #[serde(default)]
    ttl_seconds: Option<u64>,
    #[serde(default)]
    admin: Option<bool>,
}

/// What a create answer hands the dock: the session id plus the lifecycle limits to show.
struct ShellStart {
    id: String,
    namespace: String,
    ttl_seconds: Option<u64>,
    admin: Option<bool>,
}

/// One frame the stream script sends back over the eval channel.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ShellFrame {
    /// Bytes the pty produced.
    Out { text: String },
    /// The transport failed; the server's words go into the pane unchanged.
    Fail { error: String },
    /// The remote shell exited and the body ended.
    End,
}

/// Creates a shell session and reads back what it is attached to.
#[cfg(target_arch = "wasm32")]
async fn create_shell() -> Result<ShellStart, String> {
    let body = send_json("POST", "/api/shell", None).await?;
    let created: ShellCreated =
        serde_json::from_str(&body).map_err(|error| format!("unreadable shell answer: {error}"))?;
    if created.id.is_empty() {
        return Err("the shell route answered without a session id".to_owned());
    }
    Ok(ShellStart {
        id: created.id,
        namespace: created.namespace,
        ttl_seconds: created.ttl_seconds,
        admin: created.admin,
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn create_shell() -> Result<ShellStart, String> {
    Err("this build has no browser to open a shell from".to_owned())
}

/// Reads the session's chunked body in the browser and hands each chunk to [`stream_shell`].
///
/// `web-sys` has no `ReadableStreamDefaultReader` here, so the read loop lives in one `eval`
/// script and posts what it decoded: the pty has no framing of its own, so text is decoded
/// streaming and applied as it arrives.
#[cfg(target_arch = "wasm32")]
fn stream_shell(mut dock: Signal<LogDock>, id: String) {
    let path = format!("/api/shell/{id}/stream");
    let script = format!(
        r#"(async function () {{
  try {{
    const response = await fetch("{path}", {{ cache: "no-store" }});
    if (!response.ok) {{
      let reason = "shell stream refused (" + response.status + ")";
      try {{ const body = await response.json(); if (body && body.error) reason = body.error; }} catch (e) {{}}
      dioxus.send({{ kind: "fail", error: reason }});
      return;
    }}
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    for (;;) {{
      const step = await reader.read();
      if (step.done) break;
      dioxus.send({{ kind: "out", text: decoder.decode(step.value, {{ stream: true }}) }});
    }}
    dioxus.send({{ kind: "end" }});
  }} catch (error) {{
    dioxus.send({{ kind: "fail", error: String(error) }});
  }}
}})();"#
    );
    spawn(async move {
        let mut eval = document::eval(&script);
        loop {
            // A replaced session owns a different id: frames for the old one must not land in
            // the new pane, and its output stream is already orphaned.
            if dock.read().shell_id.as_deref() != Some(id.as_str()) {
                return;
            }
            match eval.recv::<ShellFrame>().await {
                Ok(ShellFrame::Out { text }) => {
                    if let Some(session) = dock.write().shell.as_mut() {
                        session.apply_output(&text);
                    }
                }
                Ok(ShellFrame::Fail { error }) => {
                    let done = {
                        let mut state = dock.write();
                        if let Some(session) = state.shell.as_mut() {
                            session.fail(&error);
                        }
                        state.take_shell_done()
                    };
                    close_shells(dock, done).await;
                    return;
                }
                // The body ended: the shell exited, so the pane closes and the pod goes away.
                Ok(ShellFrame::End) => {
                    let done = {
                        let mut state = dock.write();
                        if let Some(session) = state.shell.as_mut() {
                            session.close();
                        }
                        state.take_shell_done()
                    };
                    close_shells(dock, done).await;
                    return;
                }
                Err(_) => return,
            }
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn stream_shell(_dock: Signal<LogDock>, _id: String) {}

/// Posts the input and resize calls the pane produced.
#[cfg(target_arch = "wasm32")]
async fn feed_shell(mut dock: Signal<LogDock>, calls: Vec<ShellCall>) {
    for call in calls {
        let (path, body) = match call {
            ShellCall::Input { id, data } => (
                format!("/api/shell/{id}/input"),
                serde_json::json!({ "data": data }),
            ),
            ShellCall::Resize { id, cols, rows } => (
                format!("/api/shell/{id}/resize"),
                serde_json::json!({ "cols": cols, "rows": rows }),
            ),
        };
        if let Err(reason) = send_json("POST", &path, Some(body)).await {
            if let Some(session) = dock.write().shell.as_mut() {
                session.fail(&reason);
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn feed_shell(_dock: Signal<LogDock>, _calls: Vec<ShellCall>) {}

/// Deletes the sessions the pane is done with, pod and all.
#[cfg(target_arch = "wasm32")]
async fn close_shells(_dock: Signal<LogDock>, ids: Vec<String>) {
    for id in ids {
        // A session that is already gone answers 404: the intent was to end it, so that is done.
        let _ = send_json("DELETE", &format!("/api/shell/{id}"), None).await;
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn close_shells(_dock: Signal<LogDock>, _ids: Vec<String>) {}

/// One JSON request to the console's own API, refusing with the server's own words.
#[cfg(target_arch = "wasm32")]
async fn send_json(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<String, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Headers, Request, RequestInit, Response};

    fn describe(error: wasm_bindgen::JsValue) -> String {
        error.as_string().unwrap_or_else(|| format!("{error:?}"))
    }

    let init = RequestInit::new();
    init.set_method(method);
    if let Some(body) = body {
        init.set_body(&wasm_bindgen::JsValue::from_str(&body.to_string()));
        let headers = Headers::new().map_err(describe)?;
        headers
            .set("content-type", "application/json")
            .map_err(describe)?;
        init.set_headers(&headers);
    }

    let window = web_sys::window().ok_or("no window to open a shell from")?;
    let request = Request::new_with_str_and_init(path, &init).map_err(describe)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(describe)?;
    let response: Response = response
        .dyn_into()
        .map_err(|_| "the shell request did not answer".to_owned())?;
    let text = JsFuture::from(response.text().map_err(describe)?)
        .await
        .map_err(describe)?;
    let text = text.as_string().unwrap_or_default();

    if !response.ok() {
        let reason = serde_json::from_str::<TermRefusal>(&text)
            .ok()
            .filter(|refusal| !refusal.error.is_empty())
            .map(|refusal| refusal.error)
            .unwrap_or_else(|| format!("{method} {path} refused ({})", response.status()));
        return Err(reason);
    }
    Ok(text)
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
    fn detach_leaves_the_terminal_idle_until_a_new_shell_is_requested() {
        // After a detach the pane has no shell and nobody asked: it must stay empty.
        assert!(!wants_new_shell(true, DockTab::Terminal, false, false));
        // Clicking the "New shell" affordance sets the request: now a shell starts.
        assert!(wants_new_shell(true, DockTab::Terminal, false, true));
        // An existing session is never replaced by a request.
        assert!(!wants_new_shell(true, DockTab::Terminal, true, true));
        // A closed dock or the logs tab never starts a shell.
        assert!(!wants_new_shell(false, DockTab::Terminal, false, true));
        assert!(!wants_new_shell(true, DockTab::Logs, false, true));
    }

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
    fn terminal_request_opens_the_terminal_tab_and_asks_for_a_shell() {
        let mut dock = LogDock::default();
        let wants_shell = open_terminal_for(&mut dock);

        assert!(dock.open, "Shell must open the dock");
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(wants_shell, "with no session the effect must start one");
        dock.shell = Some(TerminalSession::new("prod", "", 80, 24));
        assert!(
            !open_terminal_for(&mut dock),
            "an existing session is reused instead of starting another"
        );
    }

    #[test]
    fn shell_focus_targets_the_pod_shell_input_inside_the_live_root() {
        assert!(
            FOCUS.contains("#ok-shell-root .terminal-input"),
            "the dock renders TerminalSession's .terminal-input, not the old command prompt"
        );
        assert!(
            FOCUS.contains(".term-prompt input"),
            "the legacy command prompt remains a fallback"
        );
    }
}
