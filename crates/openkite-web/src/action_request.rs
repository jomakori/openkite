//! Request body DTO shared by the console action client and the server handler.

use serde::{Deserialize, Serialize};

/// Body of `POST /api/actions`.
#[derive(Debug, Clone, Deserialize, Serialize)]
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
