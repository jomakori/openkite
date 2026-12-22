//! `POST /api/manifest`: dry-run or apply the YAML edited in the inspector.

use std::sync::Arc;

use axum::extract::State;
use axum::response::{IntoResponse, Json, Response};
use serde::Deserialize;
use serde_json::json;

use crate::actions_api::ActionRequest;
use crate::Live;

#[derive(Debug, Clone, Deserialize)]
pub struct ManifestRequest {
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub version: String,
    pub plural: String,
    #[serde(default)]
    pub namespace: Option<String>,
    pub name: String,
    pub yaml: String,
    #[serde(default)]
    pub dry_run: bool,
}

pub async fn apply(
    State(live): State<Arc<Live>>,
    Json(request): Json<ManifestRequest>,
) -> Response {
    let action = ActionRequest {
        group: request.group.clone(),
        version: request.version.clone(),
        plural: request.plural.clone(),
        namespace: request.namespace.clone(),
        name: request.name.clone(),
        verb: "edit".to_owned(),
        typed: None,
        image: None,
        replicas: None,
        propagation: None,
        yaml: None,
        unschedulable: None,
    };
    match live.apply_manifest(&action, &request.yaml, request.dry_run).await {
        Ok(object) => Json(json!({
            "ok": true,
            "dry_run": request.dry_run,
            "message": if request.dry_run { "Dry run accepted by the apiserver." } else { "Manifest applied." },
            "object": object,
        }))
        .into_response(),
        Err(failure) => failure.into_response(),
    }
}
