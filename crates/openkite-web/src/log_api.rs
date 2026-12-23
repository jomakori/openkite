//! `POST /api/logs`: tail one pod's container logs for the dock pane.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, LogParams};
use serde::Deserialize;
use serde_json::json;

use crate::Live;

const LOG_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default, Deserialize)]
pub struct LogCall {
    #[serde(default)]
    pub namespace: String,
    #[serde(default)]
    pub pod: String,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub tail_lines: Option<i64>,
}

impl LogCall {
    fn validated(&self) -> Result<(String, String, Option<String>, i64), String> {
        let namespace = self.namespace.trim();
        let pod = self.pod.trim();
        if namespace.is_empty() || pod.is_empty() {
            return Err("a log request needs a namespace and a pod".to_owned());
        }
        let container = self
            .container
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let tail = self.tail_lines.unwrap_or(500).clamp(1, 2000);
        Ok((namespace.to_owned(), pod.to_owned(), container, tail))
    }
}

/// Deterministic fixture log lines for the fixtures console, clamped to the tail.
#[cfg(feature = "fixtures")]
fn fixture_lines(namespace: &str, pod: &str, container: Option<&str>, tail: i64) -> Vec<String> {
    let container = container.unwrap_or("main");
    let lines = [
        format!("2026-01-04T09:10:05Z INFO {namespace}/{pod} serving container={container}"),
        format!("2026-01-04T09:10:06Z INFO {container} request handled pod={pod} status=200"),
        format!("2026-01-04T09:10:07Z INFO {pod} healthz ok ready=true"),
    ];
    let keep = (tail.clamp(1, 2000) as usize).min(lines.len());
    lines[lines.len() - keep..].to_vec()
}

fn fail(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(json!({ "ok": false, "error": message.into() })),
    )
        .into_response()
}

pub async fn logs(State(live): State<Arc<Live>>, Json(call): Json<LogCall>) -> Response {
    let (namespace, pod, container, tail_lines) = match call.validated() {
        Ok(parts) => parts,
        Err(message) => return fail(StatusCode::BAD_REQUEST, message),
    };
    #[cfg(feature = "fixtures")]
    if crate::term_api::stub_requested() {
        let lines = fixture_lines(&namespace, &pod, container.as_deref(), tail_lines);
        return Json(json!({ "ok": true, "lines": lines })).into_response();
    }
    let Live::Connected(engine) = live.as_ref() else {
        return fail(StatusCode::BAD_GATEWAY, "engine unavailable");
    };
    let api: Api<Pod> = Api::namespaced(engine.client(), &namespace);
    let params = LogParams {
        container,
        tail_lines: Some(tail_lines),
        timestamps: true,
        ..LogParams::default()
    };
    match tokio::time::timeout(LOG_TIMEOUT, api.logs(&pod, &params)).await {
        Ok(Ok(text)) => {
            let lines: Vec<&str> = text.lines().collect();
            Json(json!({ "ok": true, "lines": lines })).into_response()
        }
        Ok(Err(error)) => fail(
            StatusCode::BAD_GATEWAY,
            format!("pod logs unavailable: {error}"),
        ),
        Err(_) => fail(StatusCode::GATEWAY_TIMEOUT, "the log request timed out"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_names_missing_parts_and_clamps_tail() {
        assert!(LogCall::default().validated().is_err());
        let call = LogCall {
            namespace: "prod".to_owned(),
            pod: "api-0".to_owned(),
            container: Some(" ".to_owned()),
            tail_lines: Some(99999),
        };
        let (_, _, container, tail) = call.validated().expect("valid call");
        assert_eq!(container, None);
        assert_eq!(tail, 2000);
    }

    #[cfg(feature = "fixtures")]
    #[test]
    fn fixtures_stub_names_the_target_and_clamps_the_tail() {
        let lines = fixture_lines("demo", "api-7d9f-abcde", Some("app"), 500);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("demo/api-7d9f-abcde"));
        assert!(lines.iter().any(|line| line.contains("container=app")));
        assert!(lines.iter().any(|line| line.contains("request handled")));
        let clamped = fixture_lines("demo", "api-7d9f-abcde", None, 1);
        assert_eq!(clamped.len(), 1);
        assert!(clamped[0].contains("healthz ok"));
    }
}
