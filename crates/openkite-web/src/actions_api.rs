//! `POST /api/actions`: gated workload actions, answered as a JSON toast for the console.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use serde::Deserialize;
use serde_json::json;

use openkite_engine::actions::ActionError;

use crate::Live;

/// Body of `POST /api/actions`.
#[derive(Debug, Clone, Deserialize)]
pub struct ActionRequest {
    #[serde(default)]
    pub group: String,
    pub version: String,
    pub plural: String,
    #[serde(default)]
    pub namespace: Option<String>,
    /// Resource name; for `drain` this is the node the request drains.
    #[serde(default)]
    pub name: String,
    pub verb: String,
    #[serde(default)]
    pub typed: Option<String>,
    /// Optional container image override for `create` on kinds that create containers.
    #[serde(default)]
    pub image: Option<String>,
    /// Replica count for `scale`, or the create-time override for scalable workloads.
    #[serde(default)]
    pub replicas: Option<u32>,
    #[serde(default)]
    pub propagation: Option<String>,
    /// Optional manifest for `edit`: YAML (or JSON) the operator saved in the YAML editor.
    #[serde(default)]
    pub yaml: Option<String>,
    /// Optional explicit node cordon state; absent toggles the current state.
    #[serde(default)]
    pub unschedulable: Option<bool>,
}

/// Why an action did not run, carrying the HTTP status the console sees.
#[derive(Debug, Clone)]
pub struct ActionFailure {
    status: StatusCode,
    message: String,
}

impl ActionFailure {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// The reviewed capability does not allow this verb.
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    /// The request itself was malformed, unconfirmed, or named an unsupported verb.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    /// The apiserver could not be reached or refused for a reason other than access.
    pub fn upstream(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, message)
    }
}

impl IntoResponse for ActionFailure {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(json!({ "ok": false, "error": self.message })),
        )
            .into_response()
    }
}

/// Maps an engine action error onto the HTTP status the console expects.
impl From<ActionError> for ActionFailure {
    fn from(error: ActionError) -> Self {
        match &error {
            ActionError::Request(kube::Error::Api(response)) if response.code == 403 => {
                Self::forbidden(error.to_string())
            }
            ActionError::Request(_) => Self::upstream(error.to_string()),
            ActionError::ConfirmationMismatch { .. }
            | ActionError::MissingName
            | ActionError::Malformed(_)
            | ActionError::MissingTemplate { .. } => Self::bad_request(error.to_string()),
        }
    }
}

/// `plural` capitalised into a `Kind`-shaped guess, for a kind the catalogue has not discovered.
pub(crate) fn guess_kind(plural: &str) -> String {
    let singular = plural.strip_suffix('s').unwrap_or(plural);
    let mut chars = singular.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// `POST /api/actions`: runs one gated action and answers with a toast-ready JSON body.
pub async fn act(State(live): State<Arc<Live>>, Json(request): Json<ActionRequest>) -> Response {
    match live.act(&request).await {
        Ok(message) => Json(json!({ "ok": true, "message": message })).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// Body of `POST /api/workload-pod`: the first pod of one workload row.
#[derive(Debug, Clone, Deserialize)]
pub struct WorkloadPodRequest {
    #[serde(default)]
    pub namespace: Option<String>,
    pub plural: String,
    pub name: String,
}

/// `POST /api/workload-pod`: resolves one workload row to a pod for its Logs action.
pub async fn workload_pod(
    State(live): State<Arc<Live>>,
    Json(request): Json<WorkloadPodRequest>,
) -> Response {
    match live
        .workload_pod(&request.plural, request.namespace.as_deref(), &request.name)
        .await
    {
        Ok((namespace, pod)) => {
            Json(json!({ "ok": true, "namespace": namespace, "pod": pod })).into_response()
        }
        Err(failure) => failure.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(typed: serde_json::Value) -> serde_json::Value {
        json!({
            "group": "",
            "version": "",
            "plural": "pods",
            "namespace": "prod",
            "name": "api-0",
            "verb": "delete",
            "typed": typed,
        })
    }

    #[test]
    fn delete_confirmation_is_the_object_name_string() {
        let request: ActionRequest = serde_json::from_value(base(json!("api-0"))).unwrap();
        assert_eq!(request.typed.as_deref(), Some("api-0"));
        assert_eq!(request.name, "api-0");
    }

    #[test]
    fn boolean_delete_confirmation_is_rejected_by_the_wire_contract() {
        assert!(serde_json::from_value::<ActionRequest>(base(json!(false))).is_err());
        assert!(serde_json::from_value::<ActionRequest>(base(json!(true))).is_err());
    }

    #[test]
    fn create_and_edit_request_extensions_default_off_the_wire() {
        let request: ActionRequest = serde_json::from_value(json!({
            "version": "",
            "plural": "deployments",
            "namespace": "prod",
            "name": "web",
            "verb": "create",
        }))
        .unwrap();
        assert_eq!(request.typed, None);
        assert_eq!(request.yaml, None);
        assert_eq!(request.unschedulable, None);
    }
}
