//! A kind the API server advertises but curation does not name must stay out of the nav:
//! no `Other` group, no page route. Its rows, columns and inspector payload are still
//! reachable through the backend by its served plural, read-only.
//!
//! Fixture-gated: the console reads the testkit's fake apiserver, which advertises the
//! `example.com/v1` `Gadget` CRD-style kind. `gadgets` appears in no `KIND_COLUMNS` entry
//! and no `CATALOGUE` row.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{demo, FakeApiserver};
use openkite_ui::nav::CATALOGUE;
use openkite_web::{router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

/// The old un-curated path: the `Other` group slug, then the plural.
const GADGET_PATH: &str = "/other/gadgets";

/// The fixture apiserver granting read verbs only.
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

/// The `additionalPrinterColumns` the apiserver declares for the gadget kind, read from the
/// same discovery document the console reads.
async fn declared_columns(apiserver: &FakeApiserver) -> Vec<String> {
    let path = format!("/apis/{}/{}", demo::GADGET_GROUP, demo::GADGET_VERSION);
    let request = http::Request::get(&path)
        .body(Vec::new())
        .expect("discovery request builds");
    let text = apiserver
        .client()
        .request_text(request)
        .await
        .expect("discovery document answers");
    let doc: Value = serde_json::from_str(&text).expect("discovery document parses");
    doc["resources"]
        .as_array()
        .expect("resources list")
        .iter()
        .find(|resource| resource["name"] == demo::GADGET_PLURAL)
        .expect("gadget resource is advertised")["additionalPrinterColumns"]
        .as_array()
        .expect("printer columns")
        .iter()
        .map(|column| column["name"].as_str().expect("column name").to_owned())
        .collect()
}

#[tokio::test]
async fn an_uncurated_kind_stays_out_of_the_nav_and_has_no_page_route() {
    let (_apiserver, live) = read_only_live().await;
    let nav_keys: Vec<String> = live
        .catalogue_kinds()
        .await
        .into_iter()
        .map(|kind| kind.key.to_string())
        .collect();
    assert!(
        !nav_keys.iter().any(|key| key == demo::GADGET_PLURAL),
        "uncurated gadget leaked into the nav: {nav_keys:?}"
    );
    assert!(nav_keys.iter().all(|key| key != "helm"), "{nav_keys:?}");

    let (status, body) = get(Arc::clone(&live), GADGET_PATH).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Discovery still backs the backend: the kind's own rows resolve by served plural.
    let found = live.rows_for(demo::GADGET_PLURAL, None, false).await;
    assert!(found.degraded.is_none(), "{:?}", found.degraded);
    // The kind is not in a static table: `columns()` falls back to the default, so the
    // surface below cannot be coming from `table_columns`.
    let static_labels: Vec<&str> = openkite_ui::table::columns(demo::GADGET_PLURAL)
        .iter()
        .map(|column| column.label)
        .collect();
    assert_eq!(
        static_labels,
        ["Name", "Status", "Age"],
        "gadgets must fall back to the default table: no static entry names it"
    );
    for name in ["rack-a", "rack-b"] {
        assert!(
            found.rows.iter().any(|row| row.name == name),
            "row {name} missing"
        );
    }
}

#[tokio::test]
async fn the_header_is_the_servers_own_printer_columns() {
    let (apiserver, live) = read_only_live().await;
    let declared = declared_columns(&apiserver).await;
    assert_eq!(
        declared,
        ["Status", "Capacity"],
        "fixture declares its columns"
    );

    let found = live.rows_for(demo::GADGET_PLURAL, None, false).await;
    assert!(found.degraded.is_none(), "{:?}", found.degraded);

    let mut expected = vec!["Name".to_owned()];
    expected.extend(declared);
    let served: Vec<String> = found
        .columns
        .iter()
        .map(|column| column.label.clone())
        .collect();
    assert_eq!(
        served, expected,
        "table header must be the identity column plus additionalPrinterColumns"
    );
    // The cell values come from the same columns, not from the default table.
    let cells: Vec<&str> = found
        .rows
        .iter()
        .flat_map(|row| row.cells.values())
        .map(String::as_str)
        .collect();
    assert!(cells.contains(&"Ready"), "status cell missing: {cells:?}");
    assert!(cells.contains(&"3"), "capacity cell missing: {cells:?}");
}

#[tokio::test]
async fn the_discovered_kind_opens_read_only_in_the_inspector() {
    let (_apiserver, live) = read_only_live().await;
    let (status, body) = post_detail(
        Arc::clone(&live),
        json!({
            "group": demo::GADGET_GROUP,
            "kind": demo::GADGET_PLURAL,
            "namespace": demo::NAMESPACE,
            "name": "rack-a",
        }),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
    let detail = &body["detail"];

    // YAML: a real manifest for the object, not a template.
    let yaml = detail["yaml"].as_str().expect("manifest");
    assert!(yaml.contains("kind: Gadget"), "{yaml}");
    assert!(yaml.contains("name: rack-a"), "{yaml}");
    assert!(yaml.contains("capacity"), "{yaml}");
    assert!(yaml.contains("phase: Ready"), "{yaml}");

    // Read-only: the fixture grants list/get/watch and nothing writes, so the permission
    // check resolution must deny every mutating verb for this kind.
    let permissions = live.permissions_for_kind(demo::GADGET_PLURAL).await;
    assert!(permissions.can_list(), "list should be granted");
    assert!(
        !permissions.can_write(),
        "read-only kind must deny every write verb"
    );
    assert!(!permissions.can_create());
    assert!(!permissions.can_update());
    assert!(!permissions.can_delete());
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
async fn discovered_kind_has_no_nav_row_in_the_overview() {
    let (_apiserver, live) = read_only_live().await;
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
