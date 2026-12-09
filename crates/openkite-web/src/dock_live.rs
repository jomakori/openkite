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
use openkite_ui::dock_target::{DOCK_OPEN, DOCK_REQUEST, SELECTED_ROW};
use openkite_ui::logs::{DockAction, DockTab, LogDock};
use openkite_ui::logs_view::Dock;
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
/// server's copy of the shell is still in the document (hidden, not removed), so an unscoped query
/// would focus its dead input instead of this one.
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

    // Publish the state the Console tab renders from (`aria-pressed`, active style).
    use_effect(move || {
        DOCK_OPEN.signal().set(dock.read().open);
    });

    let on_action = use_callback({
        let target = target.clone();
        move |action: DockAction| {
            // Submit is the one action with a network edge behind it: the pane has already echoed
            // the command and gone busy by the time it returns a request, so all that is left is
            // to run it and hand the answer back under the id it was issued with.
            let DockAction::Term(TermAction::Submit) = &action else {
                let cancelled = matches!(action, DockAction::Term(TermAction::Cancel));
                dock.write().apply(action);
                if cancelled {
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

/// Maps a wire kind back onto the pane's own, defaulting to output.
#[cfg(target_arch = "wasm32")]
fn kind(kind: &str) -> TermKind {
    match kind {
        "cmd" => TermKind::Command,
        "err" => TermKind::Error,
        _ => TermKind::Output,
    }
}
