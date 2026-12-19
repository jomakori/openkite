//! Parity gate, served side: every surface the sidebar offers answers, and answers
//! with a table — rows when the cluster has them, an explicit empty state when it
//! does not.
//!
//! The nav is built from the *served* catalogue, exactly as the shell builds it, so a
//! link the sidebar renders is a link the router resolves. Fixture-gated: CI runs this
//! file with `--features fixtures`.
#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_ui::nav::{build_nav, VIEWS};
use openkite_web::{fixtures, router, Live};
use tower::ServiceExt;

/// Every path the sidebar offers for this data source, in nav order.
async fn surfaces(live: &Live) -> Vec<String> {
    build_nav(&live.catalogue_kinds().await, VIEWS)
        .into_iter()
        .flat_map(|group| group.entries)
        .map(|entry| entry.path)
        // Definitions has its own drill-down page, not a table surface.
        .filter(|path| path != "/custom-resources/crds")
        .collect()
}

async fn fetch(live: Arc<Live>, path: &str) -> (StatusCode, String) {
    let response = router(live)
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .expect("router answers");
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// The table region: rows, or the empty state, never neither.
fn table_region(body: &str) -> bool {
    body.contains("data-open=\"inspector\"") || body.contains("id=\"wlEmpty\"")
}

#[tokio::test]
async fn every_nav_surface_serves_its_table() {
    let live = Arc::new(fixtures::connect().await);
    let paths = surfaces(&live).await;
    assert!(
        paths.len() >= 8,
        "fixture catalogue offers {} surfaces — the gate expects the seeded kinds",
        paths.len()
    );

    let mut failures: Vec<String> = Vec::new();
    for path in &paths {
        let (status, body) = fetch(live.clone(), path).await;
        if status != StatusCode::OK {
            failures.push(format!("{path}: {status}"));
            continue;
        }
        if !table_region(&body) {
            failures.push(format!("{path}: no rows and no empty state"));
        }
        // An empty state is also what a rejected or unresolvable query renders, so the
        // gate has to read the copy: a surface that cannot be read is not a surface that
        // is empty.
        for (needle, why) in [
            ("unknown kind", "kind not in the registry"),
            ("no rule allows", "no fixture grant"),
            ("You cannot read", "request refused"),
        ] {
            if body.contains(needle) {
                failures.push(format!("{path}: {why} ({needle})"));
            }
        }
        let tables = body.matches("class=\"resource-table").count();
        let inspectors = body.matches("id=\"inspector\"").count();
        if tables > 0 && inspectors != 1 {
            failures.push(format!("{path}: {inspectors} inspector panels for a table"));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {} nav surfaces fell short: {:?}",
        failures.len(),
        paths.len(),
        failures
    );
    println!("parity: {} nav surfaces serve a table", paths.len());
}

#[tokio::test]
async fn argo_kinds_render_through_the_custom_resource_pages() {
    let live = Arc::new(fixtures::connect().await);
    let expected = [
        ("/custom-resources/applications", "Application"),
        ("/custom-resources/applicationsets", "ApplicationSet"),
        ("/custom-resources/appprojects", "AppProject"),
    ];

    let mut failures: Vec<String> = Vec::new();
    for (path, kind) in expected {
        let (status, body) = fetch(live.clone(), path).await;
        if status != StatusCode::OK {
            failures.push(format!("{path}: {status}"));
            continue;
        }
        if !body.contains("class=\"resource-table") {
            failures.push(format!("{path}: no table for {kind}"));
            continue;
        }
        if !body.contains("demo-") {
            failures.push(format!("{path}: table has no {kind} rows"));
        }
    }

    assert!(failures.is_empty(), "{}", failures.join("; "));
}

#[tokio::test]
async fn an_empty_cluster_still_explains_itself() {
    let live = Arc::new(Live::unavailable());
    let paths = surfaces(&live).await;
    assert!(
        paths.len() >= 25,
        "a cluster-less console advertises {} surfaces — the static catalogue is larger",
        paths.len()
    );

    let mut failures: Vec<String> = Vec::new();
    for path in &paths {
        let (status, body) = fetch(live.clone(), path).await;
        if status != StatusCode::OK {
            failures.push(format!("{path}: {status}"));
        } else if path != "/overview" && !body.contains("id=\"wlEmpty\"") {
            failures.push(format!("{path}: blank page, no empty state"));
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {} surfaces do not explain an empty cluster: {:?}",
        failures.len(),
        paths.len(),
        failures
    );
    println!("parity: {} surfaces explain an empty cluster", paths.len());
}
