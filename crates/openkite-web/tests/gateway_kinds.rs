//! Gateway API kinds are catalogue-driven: `GatewayClass`, `Gateway` and `HTTPRoute` render a
//! table and an inspector because the apiserver advertises them, not because anything in this
//! codebase names them.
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

        let (status, body) = get(Arc::clone(&live), &kind_path(case.plural)).await;
        assert_eq!(status, StatusCode::OK, "{}: {body}", case.plural);
        assert!(body.contains("class=\"resource-table"), "{body}");
        assert!(!body.contains("unknown kind"), "{body}");
        assert!(!body.contains("no rule allows"), "{body}");

        let mut expected = vec!["Name".to_owned()];
        expected.extend(declared);
        assert_eq!(
            header_labels(&body),
            expected,
            "{} header must be the identity column plus its additionalPrinterColumns",
            case.plural
        );

        // At least one row, carrying the values the advertised paths point at.
        for name in case.names {
            assert!(
                body.contains(name),
                "{} row {name} missing: {body}",
                case.plural
            );
        }
        for cell in case.cells {
            assert!(
                body.contains(cell),
                "{} cell {cell} missing: {body}",
                case.plural
            );
        }

        // And the sidebar lists it at its group surface: discovery put it in the group, so the
        // nav row must exist without a hand-written entry.
        assert!(
            body.contains(&format!("href=\"{}\"", kind_path(case.plural))),
            "{} missing from the nav: {body}",
            case.plural
        );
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

    let (status, body) = get(Arc::clone(&live), &kind_path(plural)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        header_labels(&body),
        ["Name", "Hostnames", "Age"],
        "the added kind must get its own advertised header: {body}"
    );
    assert!(body.contains("grpc.example.com"), "{body}");
    assert!(
        body.contains(&format!("href=\"{}\"", kind_path(plural))),
        "the added kind must join the nav: {body}"
    );

    // And the three shipped kinds still render exactly as before, so the addition is inert.
    let (status, body) = get(live, &kind_path(gateway_kinds::GATEWAY_PLURAL)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header_labels(&body), ["Name", "Class", "Address", "Age"]);
    assert!(body.contains("203.0.113.10"), "{body}");
}
