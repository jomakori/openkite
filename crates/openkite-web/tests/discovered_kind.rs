//! A kind the API server advertises but no static table in this codebase names must still
//! render: table, inspector and YAML, read-only. Its header is the `additionalPrinterColumns`
//! the server declares, so adding a kind needs no new `match` arm anywhere.
//!
//! Fixture-gated: the console reads the testkit's fake apiserver, which advertises the
//! `example.com/v1` `Gadget` CRD-style kind. `gadgets` appears in no `KIND_COLUMNS` entry
//! and no `CATALOGUE` row — discovery is the only place its surface comes from.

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

/// The nav path a discovered kind lands on: the un-curated group slug, then the plural.
const GADGET_PATH: &str = "/other/gadgets";

/// The fixture apiserver granting read verbs only. A kind discovery adds is a read-only
/// surface, so the grant is deliberately the one the ticket promises.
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

/// The table header labels, in DOM order. Only `<th>` carries `data-col-label`; body cells
/// carry `data-label`, so this reads the header and nothing else.
fn header_labels(body: &str) -> Vec<String> {
    const NEEDLE: &str = "data-col-label=\"";
    let mut labels = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find(NEEDLE) {
        let after = &rest[start + NEEDLE.len()..];
        let Some(end) = after.find('"') else { break };
        labels.push(after[..end].to_owned());
        rest = &after[end..];
    }
    labels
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
async fn a_kind_in_no_static_table_still_renders_its_rows() {
    let (_apiserver, live) = read_only_live().await;
    let (status, body) = get(live, GADGET_PATH).await;

    assert_eq!(status, StatusCode::OK, "{body}");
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
    assert!(body.contains("class=\"resource-table"), "no table: {body}");
    assert!(!body.contains("unknown kind"), "{body}");
    assert!(!body.contains("no rule allows"), "{body}");
    // The two seeded rows, with the values their printer columns point at.
    assert!(body.contains("rack-a"), "{body}");
    assert!(body.contains("rack-b"), "{body}");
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

    let (status, body) = get(live, GADGET_PATH).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut expected = vec!["Name".to_owned()];
    expected.extend(declared);

    let served = header_labels(&body);
    assert_eq!(
        served, expected,
        "table header must be the identity column plus additionalPrinterColumns"
    );
    // The cell values come from the same columns, not from the default table.
    assert!(body.contains(">Ready<"), "status cell missing: {body}");
    assert!(body.contains(">3<"), "capacity cell missing: {body}");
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

    // Read-only: the fixture grants list/get/watch and nothing writes, so the payload the
    // page hands the client must deny every mutating verb for this kind. (`data-bulk-delete`
    // is no use here: the action script names that selector unconditionally.)
    let (status, page) = get(live, GADGET_PATH).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert!(
        page.contains("\"permissions\":{"),
        "table payload missing: {page}"
    );
    for verb in ["create", "update", "delete"] {
        assert!(
            page.contains(&format!("\"{verb}\":false")),
            "read-only kind must deny {verb}: {page}"
        );
    }
}
