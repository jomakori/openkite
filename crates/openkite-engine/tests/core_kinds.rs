//! Per-kind cell projections: the only Rust allowed to name a Kubernetes kind.
//!
//! Twelve kinds reach the console through discovery alone, so no match on a kind name
//! exists outside `openkite_engine::projection`. Three of them declare printer columns
//! that land on a map or on `limits[0]`, which the generic JSONPath resolver can only
//! render as raw JSON — those are the cases below. Everything else must fall through
//! (`None`) so the declared path keeps winning.

use openkite_engine::projection::projected_cell;
use serde_json::{json, Value};

fn quota() -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ResourceQuota",
        "metadata": {"name": "demo-quota", "namespace": "demo"},
        "spec": {"hard": {"cpu": "8", "memory": "32Gi", "pods": "40"}},
        "status": {
            "hard": {"cpu": "8", "memory": "32Gi", "pods": "40"},
            "used": {"cpu": "2", "memory": "4Gi", "pods": "6"},
        },
    })
}

fn limit_range() -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "LimitRange",
        "metadata": {"name": "demo-limits", "namespace": "demo"},
        "spec": {
            "limits": [
                {"type": "Container", "max": {"cpu": "2", "memory": "4Gi"}},
                {"type": "Pod", "max": {"cpu": "4", "memory": "8Gi"}},
            ],
        },
    })
}

#[test]
fn resource_quota_maps_render_as_value_lists() {
    let object = quota();
    assert_eq!(
        projected_cell("ResourceQuota", "Request", &object).as_deref(),
        Some("cpu=2, memory=4Gi, pods=6"),
        "status.used is a map: it must read as a value list, not raw JSON"
    );
    assert_eq!(
        projected_cell("ResourceQuota", "Limit", &object).as_deref(),
        Some("cpu=8, memory=32Gi, pods=40"),
        "status.hard is a map: it must read as a value list, not raw JSON"
    );
}

#[test]
fn limit_range_names_every_entry_and_decodes_max() {
    let object = limit_range();
    assert_eq!(
        projected_cell("LimitRange", "Type", &object).as_deref(),
        Some("Container, Pod"),
        "limits[0].type hides the range's second entry"
    );
    assert_eq!(
        projected_cell("LimitRange", "Max", &object).as_deref(),
        Some("cpu=2, memory=4Gi"),
        "limits[0].max is a map: it must read as a value list"
    );
}

#[test]
fn kinds_without_a_projection_fall_through() {
    let pod = json!({
        "apiVersion": "v1",
        "kind": "Pod",
        "metadata": {"name": "checkout-1", "namespace": "demo"},
        "status": {"phase": "Running"},
    });
    assert_eq!(
        projected_cell("Pod", "Status", &pod),
        None,
        "a kind the apiserver's own columns describe must keep the declared JSONPath"
    );

    let slice = json!({
        "apiVersion": "discovery.k8s.io/v1",
        "kind": "EndpointSlice",
        "addressType": "IPv4",
        "ports": [{"port": 8080}],
    });
    assert_eq!(
        projected_cell("EndpointSlice", "Address Type", &slice),
        None,
        "an indexed scalar path needs no projection"
    );

    let budget = json!({
        "apiVersion": "policy/v1",
        "kind": "PodDisruptionBudget",
        "status": {"disruptionsAllowed": 1},
    });
    assert_eq!(
        projected_cell("PodDisruptionBudget", "Allowed Disruptions", &budget),
        None,
        "disruptionsAllowed is a scalar: the declared path already renders it"
    );
}

#[test]
fn columns_a_projection_does_not_handle_fall_through() {
    assert_eq!(
        projected_cell("ResourceQuota", "Age", &quota()),
        None,
        "only Request and Limit point at maps"
    );
    assert_eq!(
        projected_cell("LimitRange", "Created At", &limit_range()),
        None
    );
}

#[test]
fn missing_or_mistyped_maps_do_not_panic() {
    let bare = json!({"apiVersion": "v1", "kind": "ResourceQuota", "metadata": {"name": "x"}});
    assert_eq!(projected_cell("ResourceQuota", "Request", &bare), None);

    let wrong = json!({"kind": "LimitRange", "spec": {"limits": "not-a-list"}});
    assert_eq!(projected_cell("LimitRange", "Max", &wrong), None);

    let empty = json!({"kind": "LimitRange", "spec": {"limits": []}});
    assert_eq!(projected_cell("LimitRange", "Max", &empty), None);
    assert_eq!(projected_cell("LimitRange", "Type", &empty), None);
}

#[test]
fn null_quantities_read_as_a_dash() {
    let object = json!({
        "kind": "ResourceQuota",
        "status": {"used": {"cpu": "2", "memory": null}},
    });
    assert_eq!(
        projected_cell("ResourceQuota", "Request", &object).as_deref(),
        Some("cpu=2, memory=-")
    );
}
