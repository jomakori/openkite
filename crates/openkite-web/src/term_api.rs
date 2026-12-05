//! Console terminal: one command line, run through the engine's pod exec path.
//!
//! [`openkite_ui::term`] is the pure pane model; this module is the only place a command meets a
//! socket. It reuses [`PodExecSession`] — the same exec transport the pod shell drives — so the
//! dock terminal and the shell cannot drift apart in how they reach a container.
//!
//! A command runs as `sh -lc <line>` inside the pod the dock is showing, because that is what an
//! exec session can actually do: there is no cluster-wide shell to borrow, and pretending
//! otherwise would be a fake success. When there is no cluster or no pod to run in, the caller
//! gets a [`TermOutcome`] carrying the reason instead of a fabricated result.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use kube::Client;
use openkite_engine::driver::{ExecExit, PodExecRequest, PodExecSession};
use openkite_engine::exec::ExecState;
use openkite_ui::logs::{DockAction, LogDock};
use openkite_ui::term::{TermAction, TermOutcome, TermPane};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::Live;

/// Wall-clock budget for one command; a hung exec must not hold the prompt forever.
pub const TERM_TIMEOUT: Duration = Duration::from_secs(60);

/// How long to wait between drains once a stream stops handing back frames.
const DRAIN_POLL: Duration = Duration::from_millis(10);

/// Whether this build answers commands from the deterministic fixtures stub.
///
/// One function so the decision lives in a single place: a fixtures console echoes, anything else
/// talks to the cluster.
pub fn stub_requested() -> bool {
    #[cfg(feature = "fixtures")]
    {
        crate::fixtures::requested()
    }
    #[cfg(not(feature = "fixtures"))]
    {
        false
    }
}

/// Where a command runs: the pod the dock is attached to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermTarget {
    pub namespace: String,
    pub pod: String,
    pub container: Option<String>,
}

impl TermTarget {
    /// A target in a pod's sole container.
    pub fn new(namespace: impl Into<String>, pod: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            pod: pod.into(),
            container: None,
        }
    }

    /// A target in a named container.
    #[must_use]
    pub fn container(mut self, container: impl Into<String>) -> Self {
        self.container = Some(container.into());
        self
    }
}

/// Drives one dock action, running a submitted line through the exec path.
///
/// Everything except a submit is local pane state, so it is applied and answered directly; a
/// submit goes to the runner and only its answer is written back into the pane.
pub async fn handle(
    dock: &mut LogDock,
    live: &Live,
    target: &TermTarget,
    action: DockAction,
    stub: bool,
) -> bool {
    let DockAction::Term(TermAction::Submit) = action else {
        return dock.apply(action);
    };

    let Some(request) = dock.term.submit() else {
        return false;
    };
    let outcome = run(live, target, &request.command, stub).await;
    dock.term.finish(request.id, outcome)
}

/// Runs `command` for the pane and reports back what happened.
pub async fn run(live: &Live, target: &TermTarget, command: &str, stub: bool) -> TermOutcome {
    #[cfg(feature = "fixtures")]
    if stub {
        return fixtures::run(command);
    }
    #[cfg(not(feature = "fixtures"))]
    let _ = stub;

    match live {
        Live::Connected(engine) => exec(engine.client(), target, command).await,
        Live::Unavailable => TermOutcome::failed("no cluster connection"),
    }
}

async fn exec(client: Client, target: &TermTarget, command: &str) -> TermOutcome {
    let mut request = PodExecRequest::new(
        target.namespace.clone(),
        target.pod.clone(),
        ["sh", "-lc", command],
    );
    if let Some(container) = target.container.as_deref() {
        request = request.container(container.to_string());
    }

    let session = match PodExecSession::open(client, request).await {
        Ok(session) => session,
        Err(err) => return TermOutcome::failed(err.to_string()),
    };

    let mut stdout = String::new();
    let mut stderr = String::new();

    // The session is moved into the block rather than borrowed: `PodExecSession` is `Send` but
    // not `Sync` (it holds a boxed status future), so a borrow held across an await would make
    // this handler's future non-`Send` and axum would refuse it. Draining has to finish before
    // `wait` joins the pumps, and it has to finish within a budget, because a command that never
    // exits would otherwise leave the pane busy with no way back except Ctrl-C.
    let finished = timeout(TERM_TIMEOUT, async {
        let session = session;
        loop {
            while let Some(frame) = session.stdout().sink().pop().await {
                stdout.push_str(&String::from_utf8_lossy(&frame.bytes));
            }
            if let Some(stream) = session.stderr() {
                while let Some(frame) = stream.sink().pop().await {
                    stderr.push_str(&String::from_utf8_lossy(&frame.bytes));
                }
            }
            let out_closed = session.stdout().state() == ExecState::Closed;
            let err_closed = session
                .stderr()
                .is_none_or(|stream| stream.state() == ExecState::Closed);
            if out_closed && err_closed {
                break;
            }
            tokio::time::sleep(DRAIN_POLL).await;
        }
        match session.wait().await {
            Ok(ExecExit::Code(code)) => Some(code),
            Ok(ExecExit::Unknown) => None,
            Err(err) => {
                if !stderr.is_empty() && !stderr.ends_with('\n') {
                    stderr.push('\n');
                }
                stderr.push_str(&format!("exec session ended early: {err}"));
                None
            }
        }
    })
    .await;

    let exit = match finished {
        Ok(exit) => exit,
        Err(_) => {
            // Dropping the session aborts both pumps, so this is the only way out of a hung exec.
            if !stderr.is_empty() && !stderr.ends_with('\n') {
                stderr.push('\n');
            }
            stderr.push_str(&format!(
                "command timed out after {}s",
                TERM_TIMEOUT.as_secs()
            ));
            None
        }
    };

    TermOutcome {
        stdout,
        stderr,
        exit,
    }
}

/// Deterministic stand-in used by the fixtures console: it echoes, and it never pretends to have
/// touched a cluster. Requesting `exit 3` yields a failing command so the failure path is
/// reachable without a live exec.
#[cfg(feature = "fixtures")]
pub mod fixtures {
    use openkite_ui::term::TermOutcome;

    /// The command that exercises the failure path in fixtures mode.
    pub const FAILING_COMMAND: &str = "exit 3";

    /// Echoes `command`, or reports exit 3 for [`FAILING_COMMAND`].
    pub fn run(command: &str) -> TermOutcome {
        let command = command.trim();
        if command == FAILING_COMMAND {
            return TermOutcome::completed(3, "", "fixtures stub: requested failure");
        }
        TermOutcome::completed(0, format!("{command}\n"), "")
    }
}

/// One command line as the console pane posts it to `/api/term`.
///
/// Every field is optional so a body that is missing one gets this module's own message instead
/// of a serde/extractor text nobody can act on.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TermCall {
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub pod: String,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub command: String,
}

impl TermCall {
    /// The pod this call names and the line to run, or the refusal the route answers with.
    fn validated(&self) -> Result<(TermTarget, &str), TermFailure> {
        let namespace = self.namespace.trim();
        let pod = self.pod.trim();
        let command = self.command.trim();
        if namespace.is_empty() || pod.is_empty() || command.is_empty() {
            return Err(TermFailure::bad_request(
                "a terminal command needs a namespace, a pod and a command line",
            ));
        }
        let mut target = TermTarget::new(namespace, pod);
        if let Some(container) = self
            .container
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            target = target.container(container);
        }
        Ok((target, command))
    }
}

/// A refusal the route answers with: an HTTP status plus the text the pane shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermFailure {
    pub status: StatusCode,
    pub message: String,
}

impl TermFailure {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: message.into(),
        }
    }

    /// The JSON body every failure path shares, so a client never sees an empty response.
    fn refused(self) -> Response<axum::body::Body> {
        (
            self.status,
            Json(TermRefusal {
                ok: false,
                error: self.message,
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Serialize)]
struct TermRefusal {
    ok: bool,
    error: String,
}

/// One line of command output, shaped exactly like the pane's own lines (`cmd`/`out`/`err`).
#[derive(Debug, Serialize)]
pub struct TermJsonLine {
    pub kind: &'static str,
    pub text: String,
}

/// What `POST /api/term` sends back: the lines to append, and the exit the stub or exec reported.
#[derive(Debug, Serialize)]
pub struct TermReply {
    pub ok: bool,
    pub exit: Option<i32>,
    /// True when the fixtures stub answered, so the client can say so instead of implying a cluster.
    pub stub: bool,
    pub lines: Vec<TermJsonLine>,
}

/// Runs one call for the HTTP route: lookup, exec, and the lines to append.
pub async fn execute(
    live: &Live,
    target: &TermTarget,
    command: &str,
    stub: bool,
) -> Result<TermReply, TermFailure> {
    // Even a stubbed command names a pod the page is showing: answering for a pod that is not
    // there would be a fake success, so the lookup runs in fixtures mode as well. Only a stub
    // console with no cluster at all skips it, which is the one case it is meant to stand in for.
    match live.pod_lookup(&target.namespace, &target.pod).await {
        crate::live::PodLookup::Found => {}
        crate::live::PodLookup::Missing => {
            return Err(TermFailure::not_found(format!(
                "no pod {}/{} in this cluster",
                target.namespace, target.pod
            )))
        }
        crate::live::PodLookup::Unknown(reason) if stub => {
            tracing::debug!(%reason, "stub terminal without a cluster");
        }
        crate::live::PodLookup::Unknown(reason) => {
            return Err(TermFailure::unavailable(format!(
                "cannot reach the cluster: {reason}"
            )))
        }
    }

    // A multi-container pod refuses a bare exec, and the dock only knows the pod: fill the
    // container in here so the pane never surfaces "a container name must be specified".
    let mut target = target.clone();
    if target.container.is_none() {
        target.container = live.pod_container(&target.namespace, &target.pod).await;
    }
    let target = &target;

    // The pane builds the lines so a failure reads the same here as it does through `handle`.
    let mut pane = TermPane::new(format!("{}:{}", target.namespace, target.pod));
    pane.apply(TermAction::Input(command.to_owned()));
    let Some(request) = pane.submit() else {
        return Err(TermFailure::bad_request(
            "a terminal command needs a command line",
        ));
    };
    let outcome = run(live, target, command, stub).await;
    let ok = outcome.succeeded();
    let exit = outcome.exit;
    pane.finish(request.id, outcome);

    // The first line is the echoed prompt plus command; the browser already shows that one.
    let lines = pane
        .lines()
        .iter()
        .skip(1)
        .map(|line| TermJsonLine {
            kind: line.kind.id(),
            text: line.text.clone(),
        })
        .collect();
    Ok(TermReply {
        ok,
        exit,
        stub,
        lines,
    })
}

/// `POST /api/term`: runs one line in the pod the dock is attached to.
pub async fn term(
    State(live): State<Arc<Live>>,
    body: Bytes,
) -> axum::response::Response<axum::body::Body> {
    // Read as bytes, not through the `Json` extractor: a missing or malformed body then answers
    // with this module's JSON refusal, which the pane can print, instead of the extractor's
    // plain-text rejection.
    let call: TermCall = match serde_json::from_slice(&body) {
        Ok(call) => call,
        Err(error) => {
            return TermFailure::bad_request(format!("invalid terminal request: {error}")).refused()
        }
    };
    let (target, command) = match call.validated() {
        Ok(pair) => pair,
        Err(failure) => return failure.refused(),
    };
    match execute(&live, &target, command, stub_requested()).await {
        Ok(reply) => Json(reply).into_response(),
        Err(failure) => failure.refused(),
    }
}

#[cfg(all(test, feature = "fixtures"))]
mod tests {
    use super::*;

    fn target() -> TermTarget {
        TermTarget::new("payments", "api-7d9c4f8b6-2xqzt")
    }

    #[test]
    fn fixtures_stub_echoes_deterministically() {
        let first = fixtures::run("kubectl get pods");
        let second = fixtures::run("kubectl get pods");
        assert_eq!(first, second);
        assert_eq!(first.exit, Some(0));
        assert_eq!(first.stdout, "kubectl get pods\n");
    }

    #[test]
    fn fixtures_stub_reports_the_requested_failure() {
        let outcome = fixtures::run(fixtures::FAILING_COMMAND);
        assert_eq!(outcome.exit, Some(3));
        assert_eq!(
            outcome.failure_line().as_deref(),
            Some("exit code 3: fixtures stub: requested failure")
        );
    }

    #[tokio::test]
    async fn a_submit_runs_through_the_exec_path_and_lands_in_the_pane() {
        let mut dock = LogDock::for_context("prod-us-east-1", "payments");
        dock.apply(DockAction::ShowTerminal);
        let live = Live::Unavailable;

        assert!(
            !handle(
                &mut dock,
                &live,
                &target(),
                DockAction::Term(TermAction::Submit),
                true
            )
            .await,
            "an empty line never reaches the runner"
        );

        dock.apply(DockAction::Term(TermAction::Input(
            "kubectl get pods".to_string(),
        )));
        assert!(
            handle(
                &mut dock,
                &live,
                &target(),
                DockAction::Term(TermAction::Submit),
                true
            )
            .await
        );
        assert!(
            !dock.term.busy(),
            "the prompt is free again once the answer lands"
        );

        let texts: Vec<&str> = dock
            .term
            .lines()
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        assert_eq!(
            texts,
            vec![
                "prod-us-east-1:payments$ kubectl get pods",
                "kubectl get pods"
            ]
        );
    }

    #[tokio::test]
    async fn without_the_stub_a_missing_cluster_is_reported_not_faked() {
        let mut dock = LogDock::for_context("prod-us-east-1", "payments");
        dock.apply(DockAction::Term(TermAction::Input(
            "kubectl get pods".to_string(),
        )));
        assert!(
            handle(
                &mut dock,
                &Live::Unavailable,
                &target(),
                DockAction::Term(TermAction::Submit),
                false
            )
            .await
        );
        assert_eq!(
            dock.term.lines().back().map(|line| line.text.as_str()),
            Some("command failed: no cluster connection")
        );
    }
}
