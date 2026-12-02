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
    #[serde(default)]
    pub replicas: Option<u32>,
    #[serde(default)]
    pub propagation: Option<String>,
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
