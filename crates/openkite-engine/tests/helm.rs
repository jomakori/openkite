//! Acceptance tests for the Helm releases view, driven against the fixture apiserver.
//!
//! The fixtures encode real `helm.sh/release.v1` Secrets (gzip + base64 payload inside the
//! Secret's own base64 transport layer), so these tests decode through the same code the
//! console runs rather than around it.

use std::sync::atomic::{AtomicUsize, Ordering};

use k8s_openapi::jiff::Timestamp;
use openkite_engine::helm::{
    decode_release, get_revision, list_releases, release_secrets, resources_in_manifest, rollback,
    HelmError, ReleaseList, RollbackRequest, HELM_COLUMN_IDS,
};
use openkite_engine_testkit::helm::{
    release_scenario, ReleaseSpec, MANIFEST_V1, MANIFEST_V2, RELEASE_NAME, RELEASE_NAMESPACE,
};
use openkite_engine_testkit::FakeApiserver;

/// Render clock for the age assertions: the fixture Secrets are created 8 days earlier.
fn now_secs() -> i64 {
    "2026-12-09T00:00:00Z"
        .parse::<Timestamp>()
        .expect("fixed clock must parse")
        .as_second()
}

/// The list renders every column the header declares, and decoding happens once per
/// Secret even when the table is rendered twice.
#[tokio::test]
async fn releases_list_renders_the_columns_and_decodes_once() {
    let apiserver = FakeApiserver::start(release_scenario(&[
        ReleaseSpec::checkout(1, MANIFEST_V1),
        ReleaseSpec::checkout(2, MANIFEST_V2),
    ]))
    .await;
    let client = apiserver.client();

    let secrets = release_secrets(&client, RELEASE_NAMESPACE)
        .await
        .expect("release secrets must list");
    assert_eq!(secrets.len(), 2, "one Secret per revision");

    let decodes = AtomicUsize::new(0);
    let releases = ReleaseList::decode_with(&secrets, |secret| {
        decodes.fetch_add(1, Ordering::SeqCst);
        decode_release(secret)
    })
    .expect("both revisions must decode");

    let first = releases.rows(now_secs());
    let second = releases.rows(now_secs());

    assert_eq!(
        decodes.load(Ordering::SeqCst),
        2,
        "each Secret is decoded exactly once, not once per render"
    );
    assert_eq!(first, second, "a re-render reads the held values");

    assert_eq!(
        first.len(),
        1,
        "one row per release, at its current revision"
    );
    let row = &first[0];
    assert_eq!(row.name, RELEASE_NAME);
    assert_eq!(row.cell("ns"), RELEASE_NAMESPACE);
    assert_eq!(row.cell("revision"), "2", "the highest revision is current");
    assert_eq!(row.cell("status"), "deployed");
    assert_eq!(row.cell("chart"), "checkout-0.18.2");
    assert_eq!(row.cell("app-version"), "1.27.0");
    assert_eq!(row.cell("age"), "8d");

    for column in HELM_COLUMN_IDS {
        assert!(
            !row.cell(column).is_empty(),
            "column '{column}' must render a value"
        );
    }
}

/// Opening a release yields its manifest, and the manifest lists the Deployment and
/// Service the release contains -- by kind, name and namespace.
#[tokio::test]
async fn opening_a_release_yields_its_manifest_and_resources() {
    let apiserver =
        FakeApiserver::start(release_scenario(&[ReleaseSpec::checkout(2, MANIFEST_V2)])).await;
    let client = apiserver.client();

    let release = get_revision(&client, RELEASE_NAMESPACE, RELEASE_NAME, 2)
        .await
        .expect("revision 2 must load");
    assert!(
        release.manifest.contains("kind: Deployment") && release.manifest.contains("kind: Service"),
        "the manifest is the rendered chart output, not a summary"
    );

    let resources = resources_in_manifest(&release.manifest);
    let named: Vec<(&str, &str)> = resources
        .iter()
        .map(|resource| (resource.kind.as_str(), resource.name.as_str()))
        .collect();
    assert!(
        named.contains(&("Deployment", "checkout")),
        "expected Deployment/checkout in {named:?}"
    );
    assert!(
        named.contains(&("Service", "checkout")),
        "expected Service/checkout in {named:?}"
    );
    for resource in &resources {
        assert_eq!(resource.namespace.as_deref(), Some(RELEASE_NAMESPACE));
    }
}

/// Rollback writes revision N-1's manifest as a brand-new revision N+1, and the list then
/// shows that new revision as current.
#[tokio::test]
async fn rollback_creates_a_new_revision_from_the_target_manifest() {
    let apiserver = FakeApiserver::start(release_scenario(&[
        ReleaseSpec::checkout(1, MANIFEST_V1),
        ReleaseSpec::checkout(2, MANIFEST_V2),
    ]))
    .await;
    let client = apiserver.client();

    let before = list_releases(&client, RELEASE_NAMESPACE)
        .await
        .expect("releases must list");
    assert_eq!(before.len(), 1);
    assert_eq!(
        before[0].revision, 2,
        "revision 2 is current before rollback"
    );

    let rolled_back = rollback(
        &client,
        RELEASE_NAMESPACE,
        &RollbackRequest::confirmed(RELEASE_NAME, 1),
    )
    .await
    .expect("rollback must succeed");
    assert_eq!(rolled_back.revision, 3, "rollback appends a revision");
    assert_eq!(rolled_back.status, "deployed");
    assert_eq!(
        rolled_back.manifest, MANIFEST_V1,
        "the new revision carries the target revision's manifest verbatim"
    );

    let after = list_releases(&client, RELEASE_NAMESPACE)
        .await
        .expect("releases must list after rollback");
    assert_eq!(after.len(), 1, "still one release");
    assert_eq!(after[0].revision, 3, "the new revision is current");
    assert_eq!(after[0].manifest, MANIFEST_V1);

    let secrets = release_secrets(&client, RELEASE_NAMESPACE)
        .await
        .expect("release secrets must list after rollback");
    assert_eq!(secrets.len(), 3, "a third Secret was written");
}

/// A mistyped confirmation aborts before anything is written.
#[tokio::test]
async fn rollback_requires_the_typed_confirmation() {
    let apiserver = FakeApiserver::start(release_scenario(&[
        ReleaseSpec::checkout(1, MANIFEST_V1),
        ReleaseSpec::checkout(2, MANIFEST_V2),
    ]))
    .await;
    let client = apiserver.client();

    let error = rollback(
        &client,
        RELEASE_NAMESPACE,
        &RollbackRequest {
            name: RELEASE_NAME.to_owned(),
            typed: "chekout".to_owned(),
            target_revision: 1,
        },
    )
    .await
    .expect_err("a mismatched confirmation must be rejected");
    assert!(
        matches!(error, HelmError::ConfirmationMismatch { .. }),
        "expected a confirmation mismatch, got {error:?}"
    );

    let secrets = release_secrets(&client, RELEASE_NAMESPACE)
        .await
        .expect("release secrets must list");
    assert_eq!(secrets.len(), 2, "nothing was written");
}

/// Asking for a revision that does not exist is a typed error, not a panic or a silent
/// empty release.
#[tokio::test]
async fn a_missing_revision_is_reported() {
    let apiserver =
        FakeApiserver::start(release_scenario(&[ReleaseSpec::checkout(1, MANIFEST_V1)])).await;
    let client = apiserver.client();

    let error = get_revision(&client, RELEASE_NAMESPACE, RELEASE_NAME, 9)
        .await
        .expect_err("revision 9 does not exist");
    assert!(
        matches!(error, HelmError::NoSuchRevision { .. }),
        "expected NoSuchRevision, got {error:?}"
    );
}
