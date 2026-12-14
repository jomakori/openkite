//! `POST /api/detail`: one object's containers, manifest, events and usage.
//!
//! The list payload carries rows only, so the inspector asks for the one object it has
//! open instead of the page dragging 98 manifests along. The route has its own state
//! (`Arc<Live>`, not the whole page state) exactly like [`crate::actions_api`], and it
//! reuses the engine's client — no second connection path to the cluster.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use openkite_ui::detail::DetailReply;
use openkite_ui::inspector::Range;
use serde::Deserialize;
use serde_json::json;

use crate::live::Live;

/// What the inspector knows about the object it has open.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DetailRequest {
    /// API group, e.g. `apps`; empty for the core group.
    #[serde(default)]
    pub group: String,
    /// Catalogue kind key, i.e. the resource plural, e.g. `pods`.
    pub kind: String,
    /// Namespace the object lives in; absent for cluster-scoped kinds.
    #[serde(default)]
    pub namespace: Option<String>,
    pub name: String,
    /// Chart window the metrics cards should cover: `15m`, `1h`, `6h` or `24h`. An absent or
    /// unknown value falls back to one hour rather than failing the request.
    #[serde(default, deserialize_with = "range_from_wire")]
    pub range: Range,
}

fn range_from_wire<'de, D>(deserializer: D) -> Result<Range, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = <Option<String> as serde::Deserialize>::deserialize(deserializer)?;
    Ok(match value.as_deref() {
        Some("15m") => Range::FifteenMinutes,
        Some("1h") => Range::OneHour,
        Some("6h") => Range::SixHours,
        Some("24h") => Range::OneDay,
        _ => Range::OneHour,
    })
}

/// Why a detail request could not be answered. Mirrors [`crate::actions_api::ActionFailure`]
/// so the client has one failure shape to read across both endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailFailure {
    pub status: StatusCode,
    pub message: String,
}

impl DetailFailure {
    pub fn bad_request(message: impl Into<String>) -> Self {
        DetailFailure {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        DetailFailure {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        DetailFailure {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    pub fn upstream(message: impl Into<String>) -> Self {
        DetailFailure {
            status: StatusCode::BAD_GATEWAY,
            message: message.into(),
        }
    }
}

impl IntoResponse for DetailFailure {
    fn into_response(self) -> Response {
        let body = Json(json!({ "ok": false, "error": self.message }));
        (self.status, body).into_response()
    }
}

/// The object's detail, or a clean failure the inspector can show in the panes it would
/// have filled.
pub async fn detail(State(live): State<Arc<Live>>, Json(request): Json<DetailRequest>) -> Response {
    match live.detail(&request).await {
        Ok(detail) => {
            let reply = DetailReply {
                ok: true,
                detail: Some(detail),
                error: None,
            };
            Json(reply).into_response()
        }
        Err(failure) => failure.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: serde_json::Value) -> Range {
        serde_json::from_value::<DetailRequest>(body)
            .expect("detail request parses")
            .range
    }

    #[test]
    fn range_travels_as_its_chip_label_and_defaults_to_one_hour() {
        let base = serde_json::json!({ "kind": "pods", "name": "api" });
        assert_eq!(parse(base.clone()), Range::OneHour, "absent -> 1h");
        assert_eq!(
            parse(serde_json::json!({ "kind": "pods", "name": "api", "range": "15m" })),
            Range::FifteenMinutes
        );
        assert_eq!(
            parse(serde_json::json!({ "kind": "pods", "name": "api", "range": "6h" })),
            Range::SixHours
        );
        assert_eq!(
            parse(serde_json::json!({ "kind": "pods", "name": "api", "range": "24h" })),
            Range::OneDay
        );
        assert_eq!(
            parse(serde_json::json!({ "kind": "pods", "name": "api", "range": "7d" })),
            Range::OneHour,
            "unknown -> 1h"
        );
    }
}
