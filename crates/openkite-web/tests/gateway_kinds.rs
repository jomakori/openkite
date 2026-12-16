//! Gateway API kinds are served by discovery but uncurated: they stay out of the nav and
//! have no page route, while their rows, columns and inspector payload still resolve by
//! served plural and read-only access.
//!
//! Fixture-gated: the console reads the testkit's fake apiserver, which advertises
//! `gateway.networking.k8s.io/v1` with each resource's own `additionalPrinterColumns`.
//! `gatewayclasses`, `gateways` and `httproutes` appear in no `KIND_COLUMNS` entry, no
//! `CATALOGUE` row and no `match` arm — discovery is the only place their surface comes from.
//! The fourth case below adds a kind the fixture never had (and the code has never seen) to
//! prove exactly that.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{gateway_kinds, FakeApiserver, Scenario};
use openkite_ui::nav::CATALOGUE;
use openkite_web::{router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

/// The un-curated group slug every Gateway API kind lands on, then the plural.
fn kind_path(plural: &str) -> String {
    format!("/other/{plural}")
}

/// Grants read verbs only for every kind in the scenario, then points a console at it. A kind
/// discovery adds is a read-only surface, which is what the ticket promises.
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

/// The `additionalPrinterColumns` the apiserver declares for one kind, read from the same
/// discovery document the console reads.
async fn declared_columns(apiserver: &FakeApiserver, plural: &str) -> Vec<String> {
    let path = format!(
        "/apis/{}/{}",
        gateway_kinds::GATEWAY_GROUP,
        gateway_kinds::GATEWAY_VERSION
    );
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
        .find(|resource| resource["name"] == plural)
        .unwrap_or_else(|| panic!("{plural} is advertised"))["additionalPrinterColumns"]
        .as_array()
        .expect("printer columns")
        .iter()
        .map(|column| column["name"].as_str().expect("column name").to_owned())
        .collect()
}

/// One case per kind: the header the apiserver asks for, and the cells it fills.
struct KindCase {
    plural: &'static str,
    columns: &'static [&'static str],
    /// Values a seeded row's cells must show, proving the rows came from the advertised paths.
    cells: &'static [&'static str],
    /// The object names the seeded rows carry.
    names: &'static [&'static str],
}

const KINDS: &[KindCase] = &[
    KindCase {
        plural: gateway_kinds::GATEWAY_CLASS_PLURAL,
        columns: &["Controller", "Age"],
        cells: &[
            "example.net/gateway-controller",
            "example.net/internal-controller",
        ],
        names: &["public-gateway", "internal-gateway"],
    },
    KindCase {
        plural: gateway_kinds::GATEWAY_PLURAL,
        columns: &["Class", "Address", "Age"],
        cells: &["public-gateway", "203.0.113.10", "10.0.0.7"],
        names: &["edge", "mesh"],
    },
    KindCase {
        plural: gateway_kinds::HTTP_ROUTE_PLURAL,
        columns: &["Hostnames", "Parent", "Age"],
        cells: &["www.example.com", "api.example.com"],
        names: &["web", "api"],
    },
];

#[tokio::test]
async fn each_gateway_kind_renders_a_table_headed_by_its_printer_columns() {
    let plurals: Vec<&str> = KINDS.iter().map(|case| case.plural).collect();
    let (apiserver, live) = read_only_live(gateway_kinds::scenario(), &plurals).await;

    for case in KINDS {
        let declared = declared_columns(&apiserver, case.plural).await;
        assert_eq!(
            declared, case.columns,
            "fixture declares its own columns for {}",
            case.plural
        );

        // A kind with no static table: `columns()` falls back to the default, so the surface
        // asserted below cannot be coming from a hand-written column list.
        let static_labels: Vec<&str> = openkite_ui::table::columns(case.plural)
            .iter()
            .map(|column| column.label)
            .collect();
        assert_eq!(
            static_labels,
            ["Name", "Status", "Age"],
            "{} must fall back to the default table: no static entry names it",
            case.plural
        );

        let nav_keys: Vec<String> = live
            .catalogue_kinds()
            .await
            .into_iter()
            .map(|kind| kind.key.to_string())
            .collect();
        assert!(
            !nav_keys.iter().any(|key| key == case.plural),
            "{} leaked into the curated nav: {nav_keys:?}",
            case.plural
        );

        let (status, body) = get(Arc::clone(&live), &kind_path(case.plural)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{}: {body}", case.plural);

        let found = live.rows_for(case.plural, None, false).await;
        assert!(
            found.degraded.is_none(),
            "{}: {:?}",
            case.plural,
            found.degraded
        );

        let mut expected = vec!["Name".to_owned()];
        expected.extend(declared);
        let labels: Vec<String> = found
            .columns
            .iter()
            .map(|column| column.label.clone())
            .collect();
        assert_eq!(
            labels, expected,
            "{} header must be the identity column plus its additionalPrinterColumns",
            case.plural
        );

        // At least one row, carrying the values the advertised paths point at.
        for name in case.names {
            assert!(
                found.rows.iter().any(|row| row.name == *name),
                "{} row {name} missing",
                case.plural
            );
        }
        let cells: Vec<&str> = found
            .rows
            .iter()
            .flat_map(|row| row.cells.values())
            .map(String::as_str)
            .collect();
        for cell in case.cells {
            assert!(
                cells.iter().any(|value| value == cell),
                "{} cell {cell} missing: {cells:?}",
                case.plural
            );
        }
    }
}

#[tokio::test]
async fn each_gateway_kind_opens_in_the_inspector_with_a_real_manifest() {
    let plurals: Vec<&str> = KINDS.iter().map(|case| case.plural).collect();
    let (_apiserver, live) = read_only_live(gateway_kinds::scenario(), &plurals).await;

    for (plural, kind, name, namespace) in [
        (
            gateway_kinds::GATEWAY_CLASS_PLURAL,
            gateway_kinds::GATEWAY_CLASS_KIND,
            "public-gateway",
            None,
        ),
        (
            gateway_kinds::GATEWAY_PLURAL,
            gateway_kinds::GATEWAY_KIND,
            "edge",
            Some(gateway_kinds::NAMESPACE),
        ),
        (
            gateway_kinds::HTTP_ROUTE_PLURAL,
            gateway_kinds::HTTP_ROUTE_KIND,
            "web",
            Some(gateway_kinds::NAMESPACE),
        ),
    ] {
        let (status, body) = post_detail(
            Arc::clone(&live),
            json!({
                "group": gateway_kinds::GATEWAY_GROUP,
                "kind": plural,
                "namespace": namespace,
                "name": name,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{plural}: {body}");
        assert_eq!(body["ok"].as_bool(), Some(true));

        let yaml = body["detail"]["yaml"].as_str().expect("manifest");
        let manifest: Value = serde_yaml_ng::from_str(yaml).expect("inspector manifest parses");
        assert_eq!(
            manifest["apiVersion"].as_str(),
            Some(
                format!(
                    "{}/{}",
                    gateway_kinds::GATEWAY_GROUP,
                    gateway_kinds::GATEWAY_VERSION
                )
                .as_str()
            ),
            "{plural}: {yaml}"
        );
        assert_eq!(manifest["kind"].as_str(), Some(kind), "{plural}: {yaml}");
        assert_eq!(manifest["metadata"]["name"].as_str(), Some(name), "{yaml}");
    }
}

#[tokio::test]
async fn a_fourth_kind_in_the_same_group_needs_no_code_change() {
    // Added in the fixture only: no `match` arm, no `KIND_COLUMNS` entry, no migration.
    let (def, object) = gateway_kinds::grpc_route();
    let plural = gateway_kinds::GRPC_ROUTE_PLURAL;
    let scenario = gateway_kinds::scenario()
        .with_resource(def.clone())
        .add(&def, object);

    let mut plurals: Vec<&str> = KINDS.iter().map(|case| case.plural).collect();
    plurals.push(plural);
    let (apiserver, live) = read_only_live(scenario, &plurals).await;

    let declared = declared_columns(&apiserver, plural).await;
    assert_eq!(declared, ["Hostnames", "Age"]);

    let static_labels: Vec<&str> = openkite_ui::table::columns(plural)
        .iter()
        .map(|column| column.label)
        .collect();
    assert_eq!(static_labels, ["Name", "Status", "Age"]);

    let nav_keys: Vec<String> = live
        .catalogue_kinds()
        .await
        .into_iter()
        .map(|kind| kind.key.to_string())
        .collect();
    assert!(!nav_keys.iter().any(|key| key == plural), "{nav_keys:?}");

    let (status, body) = get(Arc::clone(&live), &kind_path(plural)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let found = live.rows_for(plural, None, false).await;
    assert!(found.degraded.is_none(), "{:?}", found.degraded);
    let labels: Vec<String> = found
        .columns
        .iter()
        .map(|column| column.label.clone())
        .collect();
    assert_eq!(
        labels,
        ["Name", "Hostnames", "Age"],
        "the added kind must get its own advertised header"
    );
    let cells: Vec<&str> = found
        .rows
        .iter()
        .flat_map(|row| row.cells.values())
        .map(String::as_str)
        .collect();
    assert!(
        cells.iter().any(|value| value == &"grpc.example.com"),
        "{cells:?}"
    );

    // And the three shipped kinds resolve exactly as before, so the addition is inert.
    let found = live
        .rows_for(gateway_kinds::GATEWAY_PLURAL, None, false)
        .await;
    assert!(found.degraded.is_none(), "{:?}", found.degraded);
    let labels: Vec<String> = found
        .columns
        .iter()
        .map(|column| column.label.clone())
        .collect();
    assert_eq!(labels, ["Name", "Class", "Address", "Age"]);
    let cells: Vec<&str> = found
        .rows
        .iter()
        .flat_map(|row| row.cells.values())
        .map(String::as_str)
        .collect();
    assert!(
        cells.iter().any(|value| value == &"203.0.113.10"),
        "{cells:?}"
    );
}

#[test]
fn gateway_kinds_are_not_in_the_catalogue() {
    for case in KINDS {
        assert!(
            !CATALOGUE.iter().any(|row| row.key.as_ref() == case.plural),
            "{} must not be added to CATALOGUE",
            case.plural
        );
    }
}

#[tokio::test]
async fn gateway_kinds_have_no_nav_row_in_the_overview() {
    let plurals: Vec<&str> = KINDS.iter().map(|case| case.plural).collect();
    let (_apiserver, live) = read_only_live(gateway_kinds::scenario(), &plurals).await;
    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(
        !overview.contains("/other/"),
        "the shell must not advertise an /other/ route: {overview}"
    );
    for plural in plurals {
        assert!(
            !overview.contains(&format!("href=\"{}\"", kind_path(plural))),
            "{plural} appeared in the nav: {overview}"
        );
    }
}
