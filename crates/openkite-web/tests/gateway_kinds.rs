//! Gateway API kinds are advertised by the fixture apiserver but have no curated catalogue
//! row, so they get no console surface: discovery does not invent nav rows or routes for
//! them. Each `/other/<plural>` path is retired and answers 404.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{gateway_kinds, FakeApiserver, Scenario};
use openkite_ui::nav::CATALOGUE;
use openkite_web::{router, Live};
use tower::ServiceExt;

fn kind_path(plural: &str) -> String {
    format!("/other/{plural}")
}

async fn read_only_live(scenario: Scenario, plurals: &[&str]) -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(scenario).await;
    for plural in plurals {
        for verb in ["list", "get", "watch"] {
            apiserver.allow_access(verb, gateway_kinds::GATEWAY_GROUP, plural, None);
        }
    }
    let live = Arc::new(Live::from_engine(Engine::from_client(
        apiserver.client(),
        "gateway-kinds-test",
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

const KINDS: &[&str] = &[
    gateway_kinds::GATEWAY_CLASS_PLURAL,
    gateway_kinds::GATEWAY_PLURAL,
    gateway_kinds::HTTP_ROUTE_PLURAL,
];

#[test]
fn gateway_kinds_are_not_in_the_catalogue() {
    for plural in KINDS {
        assert!(
            !CATALOGUE.iter().any(|row| row.key.as_ref() == *plural),
            "{plural} must not be added to CATALOGUE"
        );
    }
}

#[tokio::test]
async fn gateway_kinds_have_no_route_and_no_nav_row() {
    let (_apiserver, live) = read_only_live(gateway_kinds::scenario(), KINDS).await;

    for plural in KINDS {
        let path = kind_path(plural);
        let (status, body) = get(Arc::clone(&live), &path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{plural}: {body}");
        assert!(
            !body.contains("class=\"resource-table"),
            "{plural} rendered a table: {body}"
        );
    }

    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(
        !overview.contains("/other/"),
        "the shell must not advertise an /other/ route: {overview}"
    );
    for plural in KINDS {
        assert!(
            !overview.contains(&format!("href=\"{}\"", kind_path(plural))),
            "{plural} appeared in the nav: {overview}"
        );
    }
}

#[tokio::test]
async fn an_extra_discovered_kind_needs_no_code_change_and_stays_unrouted() {
    // Added in the fixture only: no curated row, so it must not become a console surface.
    let (def, object) = gateway_kinds::grpc_route();
    let plural = gateway_kinds::GRPC_ROUTE_PLURAL;
    let scenario = gateway_kinds::scenario()
        .with_resource(def.clone())
        .add(&def, object);

    let mut plurals: Vec<&str> = KINDS.to_vec();
    plurals.push(plural);
    let (_apiserver, live) = read_only_live(scenario, &plurals).await;

    let (status, body) = get(Arc::clone(&live), &kind_path(plural)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(!overview.contains("/other/"), "{overview}");
}
