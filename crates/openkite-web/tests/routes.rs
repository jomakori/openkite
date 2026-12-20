//! In-process route tests against `Live::unavailable()` — no kube creds needed.

use std::sync::Arc;

use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use openkite_web::{router, Live};
use tower::ServiceExt;

#[path = "../../openkite-ui/build/version.rs"]
mod version;

fn test_router() -> axum::Router {
    router(Arc::new(Live::unavailable()))
}

#[tokio::test]
async fn healthz_reports_ok() {
    let response = test_router()
        .oneshot(
            Request::get("/healthz")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&body[..], b"ok");
}

#[tokio::test]
async fn overview_renders_the_console_shell() {
    let response = test_router()
        .oneshot(Request::get("/").body(axum::body::Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("console.css"));
    assert!(html.contains("charts.css"));
    assert!(html.contains("frost-dark"));
    assert!(html.contains("Cluster overview"));
}

#[tokio::test]
async fn table_renders_the_console_shell() {
    let response = test_router()
        .oneshot(
            Request::get("/table")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(html.contains("console.css"));
    assert!(html.contains("charts.css"));
    assert!(html.contains("frost-dark"));
    assert!(html.contains("Pods"));
}

#[tokio::test]
async fn styles_serve_the_console_stylesheet() {
    let response = test_router()
        .oneshot(
            Request::get("/styles/console.css")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/css"
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let css = String::from_utf8(body.to_vec()).unwrap();
    assert!(css.contains("--shadow-terminal"));
}

#[tokio::test]
async fn charts_stylesheet_is_served_beside_the_console_sheet() {
    let response = test_router()
        .oneshot(
            Request::get("/styles/charts.css")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let css = String::from_utf8(body.to_vec()).unwrap();
    // The chart sheet is the one that carries the threshold mark, not the console sheet.
    assert!(css.contains(".trend-cell"));
    assert!(css.contains("data-tone=\"warn\""));
}

// OKT-311: the served page must carry the popup menu and column menu the script drives.
#[tokio::test]
async fn table_page_ships_the_menu_markup_and_script() {
    let response = test_router()
        .oneshot(
            Request::get("/table")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    for needle in [
        "class=\"menu-scrim\"",
        "class=\"menu-pop col-menu\"",
        "class=\"col-list",
        "class=\"col-move\"",
        "id=\"colBtn\"",
        "aria-haspopup=\"menu\"",
        "data-menu-pop=\"colBtn\"",
        "data-col-reset",
        "id=\"openkite-menu\"",
    ] {
        assert!(html.contains(needle), "missing {needle}");
    }
}

#[tokio::test]
async fn table_page_menu_script_delegates_from_the_document() {
    let response = test_router()
        .oneshot(
            Request::get("/table")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    let script = html
        .split_once("<script id=\"openkite-menu\">")
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(script, _)| script)
        .expect("the served page must carry the menu script");

    // Hydration replaces the SSR tree, so per-node binding would leave the live trigger
    // dead. The script must listen on the document and resolve the panel from the
    // trigger it was clicked on.
    for needle in [
        "document.addEventListener('click'",
        "event.target.closest('[data-menu-trigger]')",
        "event.target.closest('[data-menu-pop]')",
        "closest(LIVE_ROOT)",
        "var LIVE_ROOT = '#ok-shell-root'",
        "ok:hydrated",
    ] {
        assert!(script.contains(needle), "menu script lost {needle}");
    }
    assert!(
        !script.contains("getElementById"),
        "menu script must not look menu nodes up by id: hydration duplicates every id"
    );
}

#[tokio::test]
async fn unknown_paths_404() {
    let response = test_router()
        .oneshot(
            Request::get("/nope")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(
        html.contains("href=\"/\""),
        "404 page should link home: {html}"
    );
}

#[tokio::test]
async fn events_renders_the_console_shell() {
    let response = test_router()
        .oneshot(
            Request::get("/events")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("console.css"), "{body}");
    assert!(body.contains("frost-dark"), "{body}");
    assert!(body.contains("Events"), "{body}");
    assert!(
        body.contains("No events in the last 15 minutes"),
        "the empty state states the aggregation window: {body}"
    );
}

#[tokio::test]
async fn cluster_events_serves_the_events_view() {
    let response = test_router()
        .oneshot(
            Request::get("/cluster/events")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("<h1>Events</h1>"), "{body}");
    assert!(
        body.contains("id=\"openkite-table\""),
        "the route must embed the events table payload: {body}"
    );
    assert!(
        body.contains("No events in the last 15 minutes"),
        "the events payload states the empty aggregation window: {body}"
    );
}

#[tokio::test]
async fn favicon_serves_the_brand_mark() {
    let response = test_router()
        .oneshot(
            Request::get("/favicon.svg")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get(header::CONTENT_TYPE).unwrap(),
        "image/svg+xml"
    );
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let svg = String::from_utf8(body.to_vec()).unwrap();
    assert!(
        svg.contains("<svg"),
        "favicon is not an svg document: {svg}"
    );
    assert!(
        svg.contains("M16 3l11.5 10L16 28 4.5 13 16 3z"),
        "favicon is not the kite mark"
    );
}

/// The sprite is inlined into the served document, so icon references must be bare
/// fragments. A build-machine path here means the browser 404s every glyph.
#[tokio::test]
async fn served_pages_reference_icons_by_fragment_only() {
    let response = test_router()
        .oneshot(
            Request::get("/overview")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    let body = response.into_body().collect().await.unwrap().to_bytes();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(
        !html.contains("icons.svg"),
        "icon reference leaks a sprite path"
    );
    assert!(
        !html.contains("CARGO_MANIFEST_DIR"),
        "icon reference leaks a build path"
    );
    assert!(
        html.contains("href=\"#i-kite\""),
        "brand mark is not the kite glyph"
    );

    let label = openkite_ui::version_label();
    assert!(
        version::is_semver(openkite_ui::VERSION),
        "footer is stamped with non-semver version {:?}",
        openkite_ui::VERSION
    );
    assert_ne!(label, "v0.1.0", "footer shows the Cargo placeholder");
    assert_eq!(
        version::normalize(openkite_ui::VERSION).as_deref(),
        Some(openkite_ui::VERSION),
        "VERSION must already be bare, normalized semver"
    );
    assert!(
        html.contains(&format!("class=\"version\">{label}<")),
        "footer does not show the build version {label}"
    );
}

#[test]
fn cli_version_line_matches_the_footer_label() {
    assert_eq!(
        openkite_web::version_line(),
        format!("openkite-web {}", openkite_ui::version_label())
    );
    assert_eq!(openkite_web::version(), openkite_ui::VERSION);
}
