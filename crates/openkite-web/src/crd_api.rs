//! `POST /api/crd-instances`: the instances a CustomResourceDefinition defines.
//!
//! The Definitions page uses this to open its drill-down popup. The route resolves the
//! CRD's group, version, kind and plural from the CRD object itself, lists the custom
//! resources dynamically, and leaves object detail to `POST /api/detail`.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::Json;
use kube::api::{Api, ListParams};
use kube::core::{ApiResource, DynamicObject, GroupVersionKind};
use serde::{Deserialize, Serialize};

use crate::detail_api::DetailFailure;
use crate::live::Live;

const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Deserialize)]
pub struct InstancesRequest {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Instance {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CrdApi {
    pub group: String,
    pub version: String,
    pub kind: String,
    pub plural: String,
    pub namespaced: bool,
}

#[derive(Debug, Serialize)]
struct InstancesReply {
    ok: bool,
    api: CrdApi,
    instances: Vec<Instance>,
}

fn string_at<'a>(value: &'a serde_json::Value, path: &[&str]) -> Option<&'a str> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_str()
}

/// Reads the served version a CRD prefers: storage first, then the first served entry.
fn served_version(spec: &serde_json::Value) -> Option<String> {
    let versions = spec.get("versions")?.as_array()?;
    let pick = |storage_only: bool| {
        versions.iter().find_map(|version| {
            let served = version
                .get("served")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let storage = version
                .get("storage")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            if served && (!storage_only || storage) {
                version
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            }
        })
    };
    pick(true).or_else(|| pick(false))
}

fn parse_api(raw: &serde_json::Value) -> Result<CrdApi, DetailFailure> {
    let spec = raw
        .get("spec")
        .ok_or_else(|| DetailFailure::bad_request("CRD has no spec"))?;
    let group = string_at(spec, &["group"])
        .ok_or_else(|| DetailFailure::bad_request("CRD has no group"))?
        .to_owned();
    let kind = string_at(spec, &["names", "kind"])
        .ok_or_else(|| DetailFailure::bad_request("CRD has no kind"))?
        .to_owned();
    let plural = string_at(spec, &["names", "plural"])
        .ok_or_else(|| DetailFailure::bad_request("CRD has no plural"))?
        .to_owned();
    let version =
        served_version(spec).ok_or_else(|| DetailFailure::bad_request("CRD serves no version"))?;
    let namespaced = string_at(spec, &["scope"]) == Some("Namespaced");
    Ok(CrdApi {
        group,
        version,
        kind,
        plural,
        namespaced,
    })
}

/// `POST /api/crd-instances`: list the objects of one CRD.
pub async fn instances(
    State(live): State<Arc<Live>>,
    Json(request): Json<InstancesRequest>,
) -> Response {
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return DetailFailure::bad_request("missing CRD name").into_response();
    }
    let Some(client) = live.client() else {
        return DetailFailure::upstream("no cluster connection").into_response();
    };
    let crd_resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("apiextensions.k8s.io", "v1", "CustomResourceDefinition"),
        "customresourcedefinitions",
    );
    let crd_api: Api<DynamicObject> = Api::all_with(client.clone(), &crd_resource);
    let crd = match tokio::time::timeout(QUERY_TIMEOUT, crd_api.get(&name)).await {
        Ok(Ok(crd)) => crd,
        Ok(Err(kube::Error::Api(error))) if error.code == 404 => {
            return DetailFailure::not_found(format!("CRD {name} not found")).into_response()
        }
        Ok(Err(error)) => {
            return DetailFailure::upstream(format!("CRD {name} could not be read: {error}"))
                .into_response()
        }
        Err(_) => {
            return DetailFailure::upstream(format!("CRD {name} query timed out")).into_response()
        }
    };
    let raw = match serde_json::to_value(&crd) {
        Ok(raw) => raw,
        Err(error) => {
            return DetailFailure::upstream(format!("CRD {name} could not be decoded: {error}"))
                .into_response()
        }
    };
    let api = match parse_api(&raw) {
        Ok(api) => api,
        Err(failure) => return failure.into_response(),
    };
    let gvk = GroupVersionKind {
        group: api.group.clone(),
        version: api.version.clone(),
        kind: api.kind.clone(),
    };
    let resource = ApiResource::from_gvk_with_plural(&gvk, &api.plural);
    let objects: Api<DynamicObject> = Api::all_with(client, &resource);
    let list = match tokio::time::timeout(QUERY_TIMEOUT, objects.list(&ListParams::default())).await
    {
        Ok(Ok(list)) => list,
        Ok(Err(error)) => {
            return DetailFailure::upstream(format!("{} could not be listed: {error}", api.plural))
                .into_response()
        }
        Err(_) => {
            return DetailFailure::upstream(format!("{} query timed out", api.plural))
                .into_response()
        }
    };
    let mut instances: Vec<Instance> = list
        .items
        .iter()
        .filter_map(|item| {
            let raw = serde_json::to_value(item).ok()?;
            let name = string_at(&raw, &["metadata", "name"])?.to_owned();
            let namespace = string_at(&raw, &["metadata", "namespace"])
                .filter(|namespace| !namespace.is_empty())
                .map(str::to_owned);
            Some(Instance { name, namespace })
        })
        .collect();
    instances.sort_by(|left, right| {
        left.namespace
            .cmp(&right.namespace)
            .then_with(|| left.name.cmp(&right.name))
    });
    Json(InstancesReply {
        ok: true,
        api,
        instances,
    })
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_served_crd_into_its_api_shape() {
        let raw = serde_json::json!({
            "spec": {
                "group": "example.com",
                "scope": "Namespaced",
                "names": {"kind": "Gadget", "plural": "gadgets"},
                "versions": [
                    {"name": "v1alpha1", "served": false, "storage": false},
                    {"name": "v1", "served": true, "storage": true}
                ]
            }
        });
        let api = parse_api(&raw).expect("CRD parses");
        assert_eq!(api.group, "example.com");
        assert_eq!(api.plural, "gadgets");
        assert_eq!(api.kind, "Gadget");
        assert_eq!(api.version, "v1");
        assert!(api.namespaced);
    }
}
