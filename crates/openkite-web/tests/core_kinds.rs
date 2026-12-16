//! Kinds the fixture apiserver advertises that the curated catalogue does not name
//! (EndpointSlice, PodDisruptionBudget, ResourceQuota, LimitRange, …) are not console
//! surfaces: no nav row, no search entry and no route. Requesting one returns 404.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_engine::Engine;
use openkite_engine_testkit::{core_kinds, FakeApiserver};
use openkite_ui::nav::CATALOGUE;
use openkite_web::{router, Live};
use tower::ServiceExt;

/// `(group, kind, plural, namespaced, seeded name)` for every uncurated kind this fixture
/// advertises. None of them has a curated catalogue row.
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

/// The fixture apiserver granting read verbs for all twelve kinds, so a 404 cannot be
/// mistaken for a denied read.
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

#[test]
fn uncurated_kinds_are_not_in_the_catalogue() {
    for (_group, kind, plural, _namespaced, _name) in KINDS {
        assert!(
            !CATALOGUE
                .iter()
                .any(|row| row.key.as_ref() == *plural || row.label.as_ref() == *kind),
            "{kind} must not have a curated catalogue row"
        );
    }
}

#[tokio::test]
async fn uncurated_kinds_have_no_route_and_no_nav_row() {
    let (_apiserver, live) = read_only_live().await;

    for (_group, kind, plural, _namespaced, _name) in KINDS {
        let path = format!("/other/{plural}");
        let (status, body) = get(Arc::clone(&live), &path).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "{kind} at {path} must not render: {body}"
        );
        assert!(
            !body.contains("class=\"resource-table"),
            "{kind} rendered a table at {path}: {body}"
        );
    }

    let (status, overview) = get(live, "/overview").await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert!(
        !overview.contains("/other/"),
        "the shell must not advertise an /other/ route: {overview}"
    );
    for (_group, _kind, plural, _namespaced, _name) in KINDS {
        assert!(
            !overview.contains(&format!("href=\"/other/{plural}\"")),
            "{plural} appeared in the nav: {overview}"
        );
    }
}
