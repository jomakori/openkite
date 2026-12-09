//! The Argo CD surfaces read the CRDs the fixture apiserver serves: the grid on `/argocd`
//! and one application's drilldown. No Argo CD API is involved, so what these tests read is
//! exactly what discovery plus the `Application` objects say.

#![cfg(feature = "fixtures")]

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use openkite_web::{fixtures, router, Live};
use tower::ServiceExt;

/// Fetches a route from a router built over `live` and returns status plus body.
async fn fetch(live: Arc<Live>, uri: &str) -> (StatusCode, String) {
    let response = router(live)
        .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
        .await
        .expect("router answers");
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

/// The markup of one grid row, from its `data-id` to its closing `</tr>`, so a test can
/// assert on a single application without matching a sibling's cells.
fn row<'a>(body: &'a str, name: &str) -> &'a str {
    let start = body
        .find(&format!("data-id=\"argo/{name}\""))
        .unwrap_or_else(|| panic!("no row for {name} in:\n{body}"));
    let end = start + body[start..].find("</tr>").expect("row closes");
    &body[start..end]
}

fn at(html: &str, needle: &str) -> usize {
    html.find(needle)
        .unwrap_or_else(|| panic!("{needle} missing from:\n{html}"))
}

/// Acceptance: the grid is rendered from the served CRDs and carries name, namespace,
/// project, sync and health, sorted by project then by name.
#[tokio::test]
async fn grid_renders_the_fixture_applications_sorted_by_project_then_name() {
    let live = Arc::new(fixtures::connect().await);

    let (status, body) = fetch(live, "/argocd").await;
    assert_eq!(status, StatusCode::OK, "grid must render: {body}");

    for label in ["Name", "Namespace", "Project", "Sync", "Health"] {
        assert!(
            body.contains(&format!("data-col-label=\"{label}\"")),
            "grid is missing the {label} column"
        );
    }

    // Every seeded application, with the cell values the CRD carries.
    for (name, project, sync, health) in [
        ("demo-cart", "storefront", "OutOfSync", "Healthy"),
        ("demo-checkout", "checkout", "Synced", "Healthy"),
        ("demo-search", "storefront", "Synced", "Degraded"),
        ("demo-sandbox", "practice", "Synced", "Healthy"),
    ] {
        let cells = row(&body, name);
        assert!(cells.contains(project), "{name}: project {project} missing");
        assert!(cells.contains(sync), "{name}: sync {sync} missing");
        assert!(cells.contains(health), "{name}: health {health} missing");
        assert!(
            cells.contains("class=\"namespace\">argocd<"),
            "{name}: namespace missing from its row"
        );
        assert!(
            cells.contains(&format!("href=\"/argocd/applications/{name}\"")),
            "{name}: row does not link to its drilldown"
        );
    }

    // Sorted by project first: checkout before practice before storefront.
    let checkout = at(&body, "data-project=\"checkout\"");
    let practice = at(&body, "data-project=\"practice\"");
    let storefront = at(&body, "data-project=\"storefront\"");
    assert!(
        checkout < practice && practice < storefront,
        "projects are not sorted: checkout={checkout} practice={practice} storefront={storefront}"
    );

    // Then by name inside a project: cart before search in storefront.
    let storefront_rows = &body[storefront..];
    assert!(
        at(storefront_rows, "data-id=\"argo/demo-cart\"")
            < at(storefront_rows, "data-id=\"argo/demo-search\""),
        "storefront applications are not sorted by name"
    );

    // The seeded cluster has four applications across three projects.
    assert!(
        body.contains("4 applications across 3 projects"),
        "the grid subtitle must count what it renders"
    );
}

/// Acceptance: a degraded or out-of-sync application is distinguishable in the row model,
/// not only by the colour of a chip.
#[tokio::test]
async fn degraded_and_out_of_sync_rows_carry_their_attention_marker() {
    let live = Arc::new(fixtures::connect().await);
    let (status, body) = fetch(live, "/argocd").await;
    assert_eq!(status, StatusCode::OK);

    let search = row(&body, "demo-search");
    assert!(
        search.contains("data-attention=\"danger\""),
        "degraded row must be marked danger: {search}"
    );
    assert!(search.contains(">Degraded<"), "degraded chip missing");

    let cart = row(&body, "demo-cart");
    assert!(
        cart.contains("data-attention=\"warn\""),
        "out-of-sync row must be marked warn: {cart}"
    );
    assert!(cart.contains(">OutOfSync<"), "out-of-sync chip missing");

    // Healthy and in-sync applications stay unmarked, so the marker means something.
    for healthy in ["demo-checkout", "demo-sandbox"] {
        let cells = row(&body, healthy);
        assert!(
            cells.contains("data-attention=\"none\""),
            "{healthy} must not be flagged: {cells}"
        );
    }

    assert!(
        body.contains("2 need attention"),
        "the subtitle must count the flagged applications"
    );
}

/// Acceptance: the drilldown lists the objects the application manages, as the CRD reports
/// them under `status.resources`.
#[tokio::test]
async fn drilldown_lists_the_resources_the_application_manages() {
    let live = Arc::new(fixtures::connect().await);

    let (status, body) = fetch(live, "/argocd/applications/demo-checkout").await;
    assert_eq!(status, StatusCode::OK, "drilldown must render: {body}");
    assert!(body.contains("<h1>demo-checkout</h1>"), "page title");

    for label in ["Kind", "Name", "Namespace", "Sync"] {
        assert!(
            body.contains(&format!("data-col-label=\"{label}\"")),
            "drilldown is missing the {label} column"
        );
    }

    // The three objects `status.resources` reports for demo-checkout.
    for (kind, name) in [
        ("Deployment", "checkout"),
        ("Service", "checkout"),
        ("ConfigMap", "checkout-config"),
    ] {
        let marker = format!("data-id=\"{kind}/demo/{name}\"");
        assert!(
            body.contains(&marker),
            "managed {kind}/{name} missing from the drilldown"
        );
    }
    assert!(
        body.contains("3 resources, all synced"),
        "the resource count must come from the CRD"
    );

    // Where it syncs from and to, also straight off the object.
    assert!(body.contains("1e0c4bd"), "revision missing");
    assert!(body.contains("<dt>Project</dt>"), "project row missing");
    assert!(body.contains(">checkout</dd>"), "project value missing");
}

/// Acceptance: an application that never synced reports no resources, and the drilldown
/// explains that instead of rendering an empty table.
#[tokio::test]
async fn drilldown_for_a_never_synced_application_shows_an_empty_state() {
    let live = Arc::new(fixtures::connect().await);

    let (status, body) = fetch(live, "/argocd/applications/demo-sandbox").await;
    assert_eq!(status, StatusCode::OK, "drilldown must render: {body}");

    assert!(
        body.contains("data-empty=\"resources\""),
        "missing resources must show the empty state"
    );
    assert!(
        body.contains("No managed resources"),
        "the empty state must say what is missing"
    );
    assert!(
        !body.contains("data-resource-rows"),
        "an application with no resources must not render a resource table"
    );
    // The facts still come from the object: the project and the unsynced revision.
    assert!(body.contains(">practice</dd>"), "project value missing");
    assert!(body.contains("<dd>-</dd>"), "unsynced revision missing");
}

/// The drilldown is addressed by name off the list the grid already reads: an application
/// the cluster does not serve is a 404, not an empty page.
#[tokio::test]
async fn unknown_application_is_not_found() {
    let live = Arc::new(fixtures::connect().await);

    let (status, _) = fetch(live, "/argocd/applications/does-not-exist").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
