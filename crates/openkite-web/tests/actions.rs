//! `POST /api/actions` against the fixtures apiserver: no kube creds needed.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{demo, FakeApiserver};
use openkite_web::{router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

/// A fresh fixture apiserver, allowing only the given (verb, group, resource) rules.
/// The caller must keep the returned `FakeApiserver` alive for as long as `Live` is
/// used: dropping it closes the listening socket and every request becomes a 502.
async fn live_with_access(rules: &[(&str, &str, &str)]) -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(demo::scenario()).await;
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

#[tokio::test]
async fn drain_is_rejected_as_not_wired_yet() {
    let (_apiserver, live) = live_with_access(&[("update", "", "pods")]).await;
    let (status, body) = post_action(
        live,
        json!({
            "group": "", "version": "v1", "plural": "pods",
            "namespace": "demo", "name": "api-7d9f-abcde", "verb": "drain",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert!(body["error"].as_str().unwrap().contains("not wired yet"));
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
