//! A CRD-style kind the API server advertises (`example.com/v1` `Gadget`) has no curated
//! catalogue row, so the console gives it no nav row and no route: discovery never invents
//! a surface. CRDs themselves stay reachable through the curated Definitions page.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{demo, FakeApiserver};
use openkite_ui::nav::CATALOGUE;
use openkite_web::{router, Live};
use tower::ServiceExt;

/// The retired route the discovered kind used to land on.
const GADGET_PATH: &str = "/other/gadgets";

async fn read_only_live() -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(demo::scenario()).await;
    for verb in ["list", "get", "watch"] {
        apiserver.allow_access(verb, demo::GADGET_GROUP, demo::GADGET_PLURAL, None);
    }
    let live = Arc::new(Live::from_engine(Engine::from_client(
        apiserver.client(),
        "discovered-kind-test",
    )));
    (apiserver, live)
}

async fn get(live: Arc<Live>, path: &str) -> (StatusCode, String) {
    let response = router(live)
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .expect("router answers");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn discovered_gadget_is_not_in_the_catalogue() {
    assert!(
        !CATALOGUE
            .iter()
            .any(|row| row.key.as_ref() == demo::GADGET_PLURAL),
        "gadgets must not be added to CATALOGUE"
    );
}

#[tokio::test]
async fn discovered_kind_has_no_route_and_no_nav_row() {
    let (_apiserver, live) = read_only_live().await;

    let (status, body) = get(Arc::clone(&live), GADGET_PATH).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        !body.contains("class=\"resource-table"),
        "discovered kind must not render a table: {body}"
    );

    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(
        !overview.contains("/other/"),
        "the shell must not advertise an /other/ route: {overview}"
    );
    assert!(
        !overview.contains(&format!("href=\"{GADGET_PATH}\"")),
        "gadgets appeared in the nav: {overview}"
    );
    assert!(
        !overview.contains(">Gadgets<"),
        "gadgets appeared as a nav or search label: {overview}"
    );
}

#[tokio::test]
async fn crds_remain_on_the_curated_definitions_page() {
    let live = Arc::new(Live::unavailable());
    let (status, body) = get(Arc::clone(&live), "/custom-resources/crds").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(
        overview.contains("href=\"/custom-resources/crds\""),
        "Definitions must stay in the nav: {overview}"
    );
}
