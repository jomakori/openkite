//! The dock's add-tab menu is fed by the served console, not an empty list.
//!
//! Fixture-gated: CI runs this file with `--features fixtures`.

#![cfg(feature = "fixtures")]

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use openkite_web::{fixtures, router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

fn console(live: Live) -> axum::Router {
    router(Arc::new(live))
}

async fn body_of(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn get_choices() -> Request<Body> {
    Request::get("/api/dock-choices")
        .body(Body::empty())
        .unwrap()
}

fn post_logs(body: &str) -> Request<Body> {
    Request::post("/api/logs")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

#[tokio::test]
async fn dock_choices_lists_real_pods_and_deployments_from_fixtures() {
    let response = console(fixtures::connect().await)
        .oneshot(get_choices())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_of(response).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], Value::Bool(true));
    let choices = parsed["choices"].as_array().expect("choices array");
    assert!(!choices.is_empty(), "fixture choices must not be empty");

    let mut ids = BTreeSet::new();
    for row in choices {
        for field in ["id", "name", "namespace", "workload_kind", "workload_name"] {
            assert!(
                row[field].as_str().is_some_and(|text| !text.is_empty()),
                "row lost {field}: {row}"
            );
        }
        assert!(row["containers"].is_array(), "containers always present");
        assert!(row["subtitle"].is_string(), "subtitle always present");
        assert!(row.get("status").is_some(), "status field always present");
        assert!(
            ids.insert(row["id"].as_str().unwrap().to_owned()),
            "duplicate choice id in {row}"
        );
    }

    let pods: HashSet<(String, String)> = choices
        .iter()
        .filter(|row| row["workload_kind"] == "Pods")
        .map(|row| {
            (
                row["namespace"].as_str().unwrap().to_owned(),
                row["name"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert!(
        pods.contains(&("demo".to_owned(), "api-7d9f-abcde".to_owned())),
        "the seeded api pod is offered: {pods:?}"
    );

    let deployments: Vec<&Value> = choices
        .iter()
        .filter(|row| row["workload_kind"] == "Deployments")
        .collect();
    assert!(!deployments.is_empty(), "deployments group is not empty");
    for row in choices {
        let target = (
            row["namespace"].as_str().unwrap().to_owned(),
            row["name"].as_str().unwrap().to_owned(),
        );
        assert!(
            pods.contains(&target),
            "every choice targets a real pod in the Pods group: {row}"
        );
    }

    let api = deployments
        .iter()
        .find(|row| row["workload_name"] == "api")
        .unwrap_or_else(|| panic!("no api deployment row: {deployments:?}"));
    assert_eq!(api["name"], "api-7d9f-abcde");
    assert_eq!(api["subtitle"], "demo · api-7d9f-abcde");
    assert_eq!(api["status"], "2/2");
    assert_eq!(api["containers"], json!(["app"]));

    let api_pod = choices
        .iter()
        .find(|row| row["id"] == "pod/demo/api-7d9f-abcde")
        .expect("api pod choice");
    assert_eq!(api_pod["subtitle"], "demo · demo-a");
    assert_eq!(api_pod["status"], "Running");
    assert_eq!(api_pod["containers"], json!(["app"]));
}

#[tokio::test]
async fn dock_choices_without_an_engine_answers_an_empty_list() {
    let response = console(Live::unavailable())
        .oneshot(get_choices())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_of(response).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], Value::Bool(true));
    assert_eq!(parsed["choices"], json!([]));
}

#[tokio::test]
async fn dock_choices_refuses_other_methods() {
    let response = console(Live::unavailable())
        .oneshot(
            Request::post("/api/dock-choices")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn logs_in_fixtures_mode_return_deterministic_lines() {
    std::env::set_var("OPENKITE_DATA_MODE", "fixtures");
    let response = console(fixtures::connect().await)
        .oneshot(post_logs(
            r#"{"namespace":"fixture-ns","pod":"fixture-pod-1","container":"app","tail_lines":500}"#,
        ))
        .await
        .unwrap();
    let clamped = console(fixtures::connect().await)
        .oneshot(post_logs(
            r#"{"namespace":"fixture-ns","pod":"fixture-pod-2","tail_lines":1}"#,
        ))
        .await
        .unwrap();
    std::env::remove_var("OPENKITE_DATA_MODE");

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_of(response).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], Value::Bool(true));
    let lines = parsed["lines"].as_array().expect("lines array");
    assert!(!lines.is_empty(), "fixture logs show lines: {body}");
    assert!(
        lines.iter().any(|line| line
            .as_str()
            .is_some_and(|text| text.contains("fixture-pod-1"))),
        "lines name the pod: {body}"
    );
    assert!(
        lines.iter().any(|line| line
            .as_str()
            .is_some_and(|text| text.contains("container=app"))),
        "lines name the container: {body}"
    );

    assert_eq!(clamped.status(), StatusCode::OK);
    let body = body_of(clamped).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], Value::Bool(true));
    assert_eq!(parsed["lines"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn logs_still_validate_the_request_before_any_stub() {
    let response = console(fixtures::connect().await)
        .oneshot(post_logs(r#"{"namespace":"","pod":"api-7d9f-abcde"}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_of(response).await;
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], Value::Bool(false));
}
