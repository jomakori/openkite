//! `POST /api/actions` against the fixtures apiserver: no kube creds needed.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{demo, FakeApiserver, ResourceDef, Scenario};
use openkite_web::{router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

/// A fresh fixture apiserver, allowing only the given (verb, group, resource) rules.
/// The caller must keep the returned `FakeApiserver` alive for as long as `Live` is
/// used: dropping it closes the listening socket and every request becomes a 502.
async fn live_with_access(rules: &[(&str, &str, &str)]) -> (FakeApiserver, Arc<Live>) {
    live_with_scenario(demo::scenario(), rules).await
}

/// The same fixture apiserver over a caller-supplied scenario.
async fn live_with_scenario(
    scenario: Scenario,
    rules: &[(&str, &str, &str)],
) -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(scenario).await;
    for (verb, group, resource) in rules {
        apiserver.allow_access(verb, group, resource, None);
    }
    let live = Arc::new(Live::from_engine(Engine::from_client(
        apiserver.client(),
        "actions-test",
    )));
    (apiserver, live)
}

/// Posts one action body and returns the status plus the decoded JSON reply.
async fn post_action(live: Arc<Live>, body: Value) -> (StatusCode, Value) {
    let response = router(live)
        .oneshot(
            Request::post("/api/actions")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .expect("router answers");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).expect("json body"))
}

#[tokio::test]
async fn denied_verb_is_refused_before_it_reaches_the_apiserver() {
    let (_apiserver, live) = live_with_access(&[]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "pods",
            "namespace": "demo", "name": "api-7d9f-abcde", "verb": "delete",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["ok"].as_bool(), Some(false));
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("delete"), "{message}");
    assert!(message.contains("Pod"), "{message}");
}

#[tokio::test]
async fn delete_without_a_matching_typed_confirmation_is_refused() {
    let (_apiserver, live) = live_with_access(&[("delete", "", "pods")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "pods",
            "namespace": "demo", "name": "api-7d9f-abcde", "verb": "delete",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert!(body["error"].as_str().unwrap().contains("api-7d9f-abcde"));
}

#[tokio::test]
async fn unknown_verb_is_rejected() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "pods",
            "namespace": "demo", "name": "api-7d9f-abcde", "verb": "frobnicate",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert!(body["error"].as_str().unwrap().contains("frobnicate"));
}

// The demo fixture puts 3 of its 6 pods on `demo-a` (none owned, mirrored, or
// carrying emptyDir/hostPath volumes), so draining it evicts all 3 and skips none.
#[tokio::test]
async fn drain_reaches_the_engine_and_evicts_the_nodes_pods() {
    let (_apiserver, live) = live_with_access(&[("update", "", "nodes")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "nodes",
            "name": "demo-a", "verb": "drain",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"].as_bool(), Some(true));
    let message = body["message"].as_str().unwrap();
    assert!(
        message.contains("drained 3 pods from node demo-a"),
        "{message}"
    );
}

#[tokio::test]
async fn drain_without_permission_is_refused_before_it_reaches_the_apiserver() {
    let (apiserver, live) = live_with_access(&[]).await;
    let pods_before = pods_on_node(&apiserver, "demo-a").await;
    assert!(
        !pods_before.is_empty(),
        "scenario must schedule pods on demo-a for this test to mean anything"
    );
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "nodes",
            "name": "demo-a", "verb": "drain",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["ok"].as_bool(), Some(false));
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("drain"), "{message}");
    assert!(message.contains("demo-a"), "{message}");
    // Nothing mutated: the node keeps every pod it had, so the denied drain never
    // reached a cordon or an eviction. The access-review counter is not a usable
    // assertion here — resolving the node's pods is itself a set of reviews.
    assert_eq!(
        pods_on_node(&apiserver, "demo-a").await,
        pods_before,
        "a refused drain must not evict anything from the node"
    );
}

/// Names of the pods the fixture apiserver currently schedules onto `node`.
async fn pods_on_node(apiserver: &FakeApiserver, node: &str) -> Vec<String> {
    use k8s_openapi::api::core::v1::Pod;
    use kube::Api;

    let api: Api<Pod> = Api::all(apiserver.client());
    let mut names: Vec<String> = api
        .list(&Default::default())
        .await
        .expect("pods list")
        .items
        .into_iter()
        .filter(|pod| pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref()) == Some(node))
        .filter_map(|pod| pod.metadata.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn drain_without_a_node_name_is_a_bad_request() {
    let (_apiserver, live) = live_with_access(&[("update", "", "nodes")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "nodes",
            "name": "", "verb": "drain",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert!(body["error"].as_str().unwrap().contains("node"));
}

/// The demo cluster plus an HPA served at both `v1` and `v2`, with one object under `v2`.
fn hpa_scenario() -> Scenario {
    let v1 = ResourceDef::new(
        "autoscaling",
        "v1",
        "HorizontalPodAutoscaler",
        "horizontalpodautoscalers",
        true,
    );
    let v2 = ResourceDef::new(
        "autoscaling",
        "v2",
        "HorizontalPodAutoscaler",
        "horizontalpodautoscalers",
        true,
    );
    demo::scenario()
        .with_resource(v1)
        .with_resource(v2.clone())
        .add(
            &v2,
            json!({
                "apiVersion": "autoscaling/v2",
                "kind": "HorizontalPodAutoscaler",
                "metadata": {"name": "api", "namespace": "demo"},
                "spec": {"minReplicas": 1, "maxReplicas": 3},
            }),
        )
}

#[tokio::test]
async fn hpas_actions_review_the_served_autoscaling_resource() {
    let (_apiserver, live) = live_with_scenario(hpa_scenario(), &[]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "hpas",
            "namespace": "demo", "name": "api", "verb": "delete",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("HorizontalPodAutoscaler"), "{message}");
    assert!(
        message.contains("autoscaling/horizontalpodautoscalers"),
        "{message}"
    );
}

#[tokio::test]
async fn hpas_delete_targets_the_preferred_autoscaling_version() {
    let (_apiserver, live) = live_with_scenario(
        hpa_scenario(),
        &[("delete", "autoscaling", "horizontalpodautoscalers")],
    )
    .await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "hpas",
            "namespace": "demo", "name": "api", "verb": "delete", "typed": "api",
        }),
    )
    .await;

    // The object only exists at v2, so ok=true proves the resolved version was used.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
}

#[tokio::test]
async fn deployments_delete_targets_the_apps_group() {
    let (_apiserver, live) = live_with_access(&[("delete", "apps", "deployments")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "deployments",
            "namespace": "demo", "name": "api", "verb": "delete", "typed": "api",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
}

// Cordon patches a node directly and the fixtures apiserver serves PATCH for
// core cluster-scoped items, so this permitted verb answers ok=true; a
// namespaced verb would need the fixture to model more than access rules.
#[tokio::test]
async fn a_permitted_verb_runs_against_the_fixtures_apiserver() {
    let (_apiserver, live) = live_with_access(&[("update", "", "nodes")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "nodes",
            "name": "demo-a", "verb": "cordon",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["ok"].as_bool(), Some(true));
}
