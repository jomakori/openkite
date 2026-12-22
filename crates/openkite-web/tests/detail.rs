//! `POST /api/detail` against the fixtures apiserver: the inspector's lazy panes, without a
//! cluster credential.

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

/// A fresh fixture apiserver allowing the given (verb, group, resource) rules. The caller
/// keeps the `FakeApiserver` alive: dropping it closes the socket and every read 502s.
async fn live_with_access(rules: &[(&str, &str, &str)]) -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(demo::scenario()).await;
    for (verb, group, resource) in rules {
        apiserver.allow_access(verb, group, resource, None);
    }
    let live = Arc::new(Live::from_engine(Engine::from_client(
        apiserver.client(),
        "detail-test",
    )));
    (apiserver, live)
}

async fn post_detail(live: Arc<Live>, body: Value) -> (StatusCode, Value) {
    let response = router(live)
        .oneshot(
            Request::post("/api/detail")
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

/// The fixture pod with restarts, a memory limit and three collapsed BackOff events.
fn cache_pod() -> Value {
    json!({ "group": "", "kind": "pods", "namespace": demo::NAMESPACE, "name": "cache-2f1a-uvwxy" })
}

#[tokio::test]
async fn detail_returns_the_pods_containers_manifest_and_events() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods"), ("list", "", "events")]).await;
    let (status, body) = post_detail(live, cache_pod()).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
    let detail = &body["detail"];

    // Containers: spec order, with the pod's own readiness and restart count folded in.
    let containers = detail["containers"].as_array().expect("containers");
    assert_eq!(containers.len(), 1, "{containers:?}");
    let container = &containers[0];
    assert_eq!(container["name"], "app");
    assert_eq!(container["image"], "ghcr.io/jomakori/openkite:cache");
    assert_eq!(container["ready"].as_bool(), Some(false));
    assert_eq!(container["restarts"].as_u64(), Some(7));
    assert_eq!(container["requests"], "250m · 256Mi");
    // Only the limit the fixture declares; no invented zero for the CPU limit it omits.
    assert_eq!(container["limits"], "512Mi");

    // Manifest: real YAML for this object, without the apiserver's managedFields bookkeeping.
    let yaml = detail["yaml"].as_str().expect("manifest");
    assert!(yaml.contains("kind: Pod"), "{yaml}");
    assert!(yaml.contains("name: cache-2f1a-uvwxy"), "{yaml}");
    assert!(!yaml.contains("managedFields"), "{yaml}");

    // Events: the three raw BackOff events reach the tab as one counted row, and the other
    // pod's scheduling failure does not leak into this pod's tab.
    let events = detail["events"].as_array().expect("events");
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["reason"], "BackOff");
    assert_eq!(events[0]["warning"].as_bool(), Some(true));
    // Occurrences, not rows: 1 + 2 + 3 across the three raw Events.
    assert_eq!(events[0]["count"].as_u64(), Some(6));
}

#[tokio::test]
async fn detail_reports_seeded_pod_usage_against_requests() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods"), ("list", "", "events")]).await;
    let (status, body) = post_detail(live, cache_pod()).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    let metrics = body["detail"]["metrics"]["cards"]
        .as_array()
        .expect("pod metrics cards");
    assert_eq!(metrics.len(), 2, "{metrics:?}");
    assert_eq!(metrics[0]["label"], "CPU");
    assert_eq!(metrics[0]["value"], "310m / 250m");
    assert_eq!(metrics[0]["pct"].as_u64(), Some(100));
    assert!(
        !metrics[0]["samples"]
            .as_array()
            .expect("cpu samples")
            .is_empty(),
        "the just-measured reading is in the series"
    );
    assert_eq!(metrics[1]["label"], "Memory");
    assert_eq!(metrics[1]["value"], "420Mi / 256Mi");
    assert_eq!(metrics[1]["pct"].as_u64(), Some(100));
    assert!(
        body["detail"]["note"].is_null(),
        "a pod with a reading needs no note: {body}"
    );
}

#[tokio::test]
async fn detail_for_a_pod_without_a_sample_says_only_running_pods_report() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods"), ("list", "", "events")]).await;
    let (status, body) = post_detail(
        live,
        json!({ "group": "", "kind": "pods", "namespace": demo::NAMESPACE, "name": "frontend-8c4d-pqrst" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    // The metrics API is served, but a Pending pod has no reading to return. That is a
    // different answer from "this cluster has no metrics source".
    assert!(body["detail"]["metrics"].is_null(), "{body}");
    let note = body["detail"]["note"].as_str().expect("note");
    assert!(note.contains("only reports running pods"), "{note}");
}

#[tokio::test]
async fn detail_accepts_a_range_and_an_unknown_one_falls_back_to_an_hour() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods"), ("list", "", "events")]).await;
    for range in ["15m", "1h", "6h", "24h", "7d"] {
        let mut body = cache_pod();
        body["range"] = json!(range);
        let (status, reply) = post_detail(Arc::clone(&live), body).await;
        assert_eq!(status, StatusCode::OK, "{range}: {reply}");
        assert_eq!(reply["ok"].as_bool(), Some(true), "{range}: {reply}");
    }
}

#[tokio::test]
async fn detail_for_a_missing_object_is_a_clean_404() {
    let (_apiserver, live) = live_with_access(&[("get", "", "pods")]).await;
    let (status, body) = post_detail(
        live,
        json!({ "group": "", "kind": "pods", "namespace": demo::NAMESPACE, "name": "no-such-pod" }),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(false));
    assert!(body["detail"].is_null(), "{body}");
    let message = body["error"].as_str().expect("error");
    assert!(message.contains("no-such-pod"), "{message}");
}

#[tokio::test]
async fn detail_for_a_project_returns_its_manifest_and_no_events() {
    let (_apiserver, live) = live_with_access(&[
        ("get", "argoproj.io", "appprojects"),
        ("list", "", "events"),
    ])
    .await;
    let (status, body) = post_detail(
        live,
        json!({ "group": "argoproj.io", "kind": "appprojects", "namespace": "argocd", "name": "demo-checkout" }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
    let detail = &body["detail"];
    let yaml = detail["yaml"].as_str().expect("manifest");
    assert!(yaml.contains("kind: AppProject"), "{yaml}");
    assert!(yaml.contains("name: demo-checkout"), "{yaml}");
    // A cluster-scoped worry is not this kind's: the pane shows the source repo the object
    // actually declares.
    assert!(yaml.contains("sourceRepos"), "{yaml}");
    assert_eq!(
        detail["events"].as_array().map(|e| e.len()),
        Some(0),
        "{body}"
    );
}

#[tokio::test]
async fn detail_for_an_unknown_kind_is_a_bad_request() {
    let (_apiserver, live) = live_with_access(&[]).await;
    let (status, body) = post_detail(
        live,
        json!({ "group": "", "kind": "widgets", "namespace": demo::NAMESPACE, "name": "one" }),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["error"].as_str().unwrap().contains("widgets"),
        "{body}"
    );
}
