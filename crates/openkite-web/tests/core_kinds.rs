//! The twelve kinds the console gained through discovery alone must each render a table
//! and an inspector, with no Rust naming them.
//!
//! Every kind here is served by the fixture apiserver's discovery document with its own
//! `additionalPrinterColumns`; none of them has a static table in `table_columns`. The
//! only per-kind Rust that may exist is `openkite_engine::projection::projected_cell`,
//! which exists for the three kinds whose declared columns land on a map or on
//! `limits[0]` and therefore cannot render as a cell.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{core_kinds, FakeApiserver};
use openkite_web::{router, Live};
use serde_json::{json, Value};
use tower::ServiceExt;

/// `(group, kind, plural, namespaced, seeded name)` for every kind this ticket adds.
///
/// The group is the discovery group (`""` is the core group) and the plural is the
/// resource name: together they name the route `/other/<plural>` and the detail request.
const KINDS: &[(&str, &str, &str, bool, &str)] = &[
    (
        "discovery.k8s.io",
        "EndpointSlice",
        "endpointslices",
        true,
        "checkout-ab12",
    ),
    (
        "policy",
        "PodDisruptionBudget",
        "poddisruptionbudgets",
        true,
        "checkout-pdb",
    ),
    ("", "ResourceQuota", "resourcequotas", true, "demo-quota"),
    ("", "LimitRange", "limitranges", true, "demo-limits"),
    (
        "coordination.k8s.io",
        "Lease",
        "leases",
        true,
        "demo-controller",
    ),
    (
        "scheduling.k8s.io",
        "PriorityClass",
        "priorityclasses",
        false,
        "high-priority",
    ),
    (
        "node.k8s.io",
        "RuntimeClass",
        "runtimeclasses",
        false,
        "gvisor",
    ),
    (
        "storage.k8s.io",
        "CSIDriver",
        "csidrivers",
        false,
        "ebs.csi.aws.com",
    ),
    (
        "storage.k8s.io",
        "VolumeAttachment",
        "volumeattachments",
        false,
        "csi-attach-1",
    ),
    (
        "apiregistration.k8s.io",
        "APIService",
        "apiservices",
        false,
        "v1beta1.metrics.k8s.io",
    ),
    (
        "admissionregistration.k8s.io",
        "MutatingWebhookConfiguration",
        "mutatingwebhookconfigurations",
        false,
        "demo-mutator",
    ),
    (
        "admissionregistration.k8s.io",
        "ValidatingWebhookConfiguration",
        "validatingwebhookconfigurations",
        false,
        "demo-validator",
    ),
];

/// The fixture apiserver granting read verbs for all twelve kinds. A kind discovery adds
/// is a read-only surface, so the grant is deliberately the one the ticket promises.
async fn read_only_live() -> (FakeApiserver, Arc<Live>) {
    let apiserver = FakeApiserver::start(core_kinds::scenario()).await;
    for (group, _kind, plural, _namespaced, _name) in KINDS {
        for verb in ["list", "get", "watch"] {
            apiserver.allow_access(verb, group, plural, None);
        }
    }
    let live = Arc::new(Live::from_engine(Engine::from_client(
        apiserver.client(),
        "core-kinds-test",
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

/// The table header labels, in DOM order. Only `<th>` carries `data-col-label`.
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

/// The `additionalPrinterColumns` the apiserver declares for one group/version, read from
/// the same discovery document the console reads — so the test never restates a header.
/// The core group (`""`) is served at `/api/v1`, every named group at `/apis/<group>/v1`.
async fn declared_columns(apiserver: &FakeApiserver, group: &str, plural: &str) -> Vec<String> {
    let path = if group.is_empty() {
        "/api/v1".to_owned()
    } else {
        format!("/apis/{group}/v1")
    };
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
        .map(|columns| {
            columns
                .iter()
                .map(|column| column["name"].as_str().expect("column name").to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Acceptance 1: every kind renders a table whose header is the server's own printer
/// columns and whose body carries the seeded row — reached through discovery alone.
#[tokio::test]
async fn every_core_kind_renders_a_table_from_discovery_alone() {
    let (apiserver, live) = read_only_live().await;

    for (group, kind, plural, _namespaced, name) in KINDS {
        let declared = declared_columns(&apiserver, group, plural).await;
        assert!(
            !declared.is_empty(),
            "{kind}: the fixture declares printer columns, so the header is not vacuous"
        );

        let path = format!("/other/{plural}");
        let (status, body) = get(Arc::clone(&live), &path).await;
        assert_eq!(status, StatusCode::OK, "{kind} at {path}: {body}");
        assert!(
            body.contains("class=\"resource-table"),
            "{kind}: no table: {body}"
        );
        assert!(!body.contains("unknown kind"), "{kind}: {body}");
        assert!(!body.contains("no rule allows"), "{kind}: {body}");

        let mut expected = vec!["Name".to_owned()];
        expected.extend(declared);
        assert_eq!(
            header_labels(&body),
            expected,
            "{kind}: header must be the identity column plus the server's own columns"
        );

        assert!(
            body.contains(name),
            "{kind}: the seeded row {name} is missing: {body}"
        );
        assert!(
            body.contains(&format!("data-col-table=\"{plural}\"")),
            "{kind}: the page did not select its own columns: {body}"
        );
    }
}

/// The three kinds whose own printer columns cannot express the row: the cell must read
/// as a value list, not as raw JSON. This is what makes the projection load-bearing.
#[tokio::test]
async fn map_columns_render_as_values_not_raw_json() {
    let (_apiserver, live) = read_only_live().await;

    // ResourceQuota: `status.used` is a map, so the declared path alone yields
    // `{"cpu":"2",...}` inside a table cell.
    let (status, body) = get(Arc::clone(&live), "/other/resourcequotas").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("cpu=2, memory=4Gi, pods=6"),
        "quota request cell must be decoded: {body}"
    );
    assert!(
        !body.contains("&quot;cpu&quot;") && !body.contains("\"cpu\":\"2\""),
        "quota cell must not be raw JSON: {body}"
    );

    // LimitRange: `limits[0].type` hides the second entry and `limits[0].max` is a map.
    let (status, body) = get(Arc::clone(&live), "/other/limitranges").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains("Container, Pod"),
        "limit range type cell must name every entry: {body}"
    );
    assert!(
        body.contains("cpu=2, memory=4Gi"),
        "limit range max cell must be decoded: {body}"
    );
}

/// Acceptance 2: the same objects open in the inspector with a real YAML manifest.
#[tokio::test]
async fn every_core_kind_opens_in_the_inspector_as_yaml() {
    let (_apiserver, live) = read_only_live().await;

    for (group, kind, plural, namespaced, name) in KINDS {
        let mut request = json!({"group": group, "kind": plural, "name": name});
        if *namespaced {
            request["namespace"] = json!(core_kinds::NAMESPACE);
        }
        let (status, body) = post_detail(Arc::clone(&live), request).await;
        assert_eq!(status, StatusCode::OK, "{kind}: {body}");
        assert_eq!(body["ok"].as_bool(), Some(true), "{kind}: {body}");

        let yaml = body["detail"]["yaml"]
            .as_str()
            .unwrap_or_else(|| panic!("{kind}: no manifest in {body}"));
        assert!(yaml.contains(&format!("kind: {kind}")), "{kind}: {yaml}");
        assert!(yaml.contains(&format!("name: {name}")), "{kind}: {yaml}");
        assert!(yaml.contains("apiVersion:"), "{kind}: {yaml}");
    }
}
