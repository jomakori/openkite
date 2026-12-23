//! The fixture-backed shell renders the seeded cluster: a preview with no cluster
//! credential shows the same objects the checks assert on.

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

#[tokio::test]
async fn seeded_pods_reach_the_table() {
    let live = Arc::new(fixtures::connect().await);
    assert_eq!(live.cluster(), fixtures::CONTEXT);

    let (status, body) = fetch(live, "/table").await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("api-7d9f-abcde"),
        "seeded pod missing from the table"
    );
}

#[tokio::test]
async fn overview_counts_the_seeded_cluster() {
    let live = Arc::new(fixtures::connect().await);

    let (status, body) = fetch(Arc::clone(&live), "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains(fixtures::CONTEXT), "cluster label missing");
    let data = live.overview().await;
    assert_eq!(
        data.metrics.source.id(),
        "metrics-server",
        "seeded NodeMetrics must answer the overview usage source"
    );
    assert_eq!(
        data.metrics
            .series("1h", "cpu")
            .and_then(|s| s.samples().last()),
        Some(&32),
        "cluster CPU share"
    );
    assert_eq!(
        data.metrics
            .series("1h", "mem")
            .and_then(|s| s.samples().last()),
        Some(&29),
        "cluster memory share"
    );
    assert!(
        data.metrics.series("24h", "cpu").is_some(),
        "seeded history covers every selectable range"
    );

    // The fixture apiserver serves metrics.k8s.io, so no chart card is left claiming
    // there is no source.
    assert!(
        body.contains("data-source=\"metrics-server\""),
        "overview must label the seeded metrics source"
    );
    assert!(
        !body.contains("data-empty=\"source\""),
        "seeded metrics must leave no card without a source: {body}"
    );
    assert!(
        body.contains("data-od-id=\"overview-attention\""),
        "fixtures must not read as an empty console"
    );
}

/// The pods nav badge on `/table` must read the cluster-wide count the overview
/// endpoint reports, not the number of rows the table page itself renders — the two
/// happen to agree on the seeded scenario, but the badge must be wired to the former.
#[tokio::test]
async fn table_nav_badge_pod_count_matches_overview_count() {
    let live = Arc::new(fixtures::connect().await);
    let expected_pods = *live
        .overview()
        .await
        .counts
        .get("pods")
        .expect("overview counts the seeded pods");

    let (status, body) = fetch(live, "/table").await;
    assert_eq!(status, StatusCode::OK);

    let marker = "data-count=\"pods\"";
    let marker_at = body
        .find(marker)
        .expect("pods nav badge carries data-count");
    let after_marker = &body[marker_at + marker.len()..];
    let open = after_marker.find('>').expect("badge attribute closes");
    let rest = &after_marker[open + 1..];
    let close = rest.find('<').expect("badge span has a closing tag");
    let rendered: usize = rest[..close]
        .trim()
        .parse()
        .expect("badge text is the pod count");

    assert_eq!(
        rendered, expected_pods,
        "nav badge must show the overview's cluster-wide pod total, not the page's own row count"
    );
}

/// Regression for the fixture apiserver race: every concurrent `connect()` call must
/// share the single server the module starts, not race to start (and drop) its own.
/// `multi_thread` is required here — a `current_thread` runtime would serialize the
/// connects and never reproduce the race the old check-then-set `OnceLock` had.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn concurrent_connects_share_one_apiserver() {
    let handles: Vec<_> = (0..32)
        .map(|_| {
            tokio::spawn(async {
                let live = fixtures::connect().await;
                let base_url = fixtures::base_url().await;
                (base_url, live)
            })
        })
        .collect();

    let mut base_urls = Vec::with_capacity(32);
    let mut lives = Vec::with_capacity(32);
    for handle in handles {
        let (base_url, live) = handle.await.expect("connect task panicked");
        base_urls.push(base_url);
        lives.push(live);
    }

    let first = base_urls[0].clone();
    assert!(
        base_urls.iter().all(|url| url == &first),
        "every concurrent connect() must land on the same fixture apiserver, got {base_urls:?}"
    );

    for live in lives {
        let (status, body) = fetch(Arc::new(live), "/table").await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            body.contains("api-7d9f-abcde"),
            "seeded pod missing from the table on one of the 32 concurrent connections"
        );
    }
}

#[tokio::test]
async fn grouped_kinds_render_their_rows() {
    let live = Arc::new(fixtures::connect().await);

    for (uri, heading) in [
        ("/workloads/deployments", "<h1>Deployments</h1>"),
        ("/custom-resources/applications", "<h1>Applications</h1>"),
        ("/custom-resources/appprojects", "<h1>Projects</h1>"),
    ] {
        let (status, body) = fetch(live.clone(), uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} did not answer");
        assert!(body.contains(heading), "{uri} lost its heading");
        assert!(
            !body.contains("You cannot read"),
            "{uri} reviews the kind against the wrong API group"
        );
        assert!(
            body.contains("<tr tabindex=\"0\""),
            "{uri} rendered no rows"
        );
    }
}

#[tokio::test]
async fn table_rows_carry_the_action_menu_and_its_script() {
    let live = Arc::new(fixtures::connect().await);
    let (status, body) = fetch(live, "/table").await;
    assert_eq!(status, StatusCode::OK);

    assert!(
        body.contains("data-verb-menu=\"true\""),
        "no row carries a kebab that opens the action menu"
    );
    assert!(
        body.contains("data-plural=\"pods\""),
        "the kebab does not name the kind it would act on"
    );
    assert!(
        body.contains("data-node=\""),
        "pod rows do not carry the node a drain would target"
    );
    assert!(
        body.contains("id=\"rowMenu\""),
        "the page has no menu container for the kebab to fill"
    );
    assert!(
        body.contains("id=\"dlgScrim\""),
        "the page has no confirmation dialog"
    );
    assert!(
        body.contains("<script id=\"openkite-actions\">"),
        "the page serves the menu markup but no script to drive it"
    );
}

#[tokio::test]
async fn every_page_serves_the_search_sheet() {
    let live = Arc::new(fixtures::connect().await);
    for path in ["/", "/table", "/custom-resources/applications"] {
        let (status, body) = fetch(live.clone(), path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        for landmark in [
            "search-sheet",
            "sheet-scopes",
            "sheet-results",
            "sheet-foot",
        ] {
            assert!(
                body.contains(landmark),
                "{path} serves no search sheet landmark {landmark}"
            );
        }
        assert!(
            body.contains("role=\"dialog\" aria-modal=\"true\" aria-hidden=\"true\""),
            "{path} renders the sheet as anything but a closed dialog"
        );
        assert!(
            body.contains("data-search-open=\"true\""),
            "{path} has no control to open the sheet"
        );
        // One copy in the served document: the sheet lives inside the SSR chrome, which the
        // hydration client retires once the live tree is mounted. A second copy here would
        // reintroduce the duplicated `id="searchSheet"` that made Cmd/Ctrl-K inert.
        assert_eq!(
            body.matches("id=\"searchSheet\"").count(),
            1,
            "{path} serves the sheet more than once"
        );
        assert!(
            body.contains("<div id=\"ok-shell-root\"></div>"),
            "{path} has no mount container for the live tree"
        );
    }
}

#[tokio::test]
async fn every_page_carries_the_mobile_drawer_and_tab_bar() {
    let live = Arc::new(fixtures::connect().await);
    for path in ["/", "/table", "/custom-resources/applications"] {
        let (status, body) = fetch(live.clone(), path).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(
            body.contains("class=\"sidebar-backdrop\""),
            "{path} has no scrim for the drawer to sit on"
        );
        assert!(
            body.contains("class=\"bottom-nav\""),
            "{path} serves no phone tab bar"
        );
        assert!(
            body.contains("<script id=\"openkite-shell\">"),
            "{path} renders the drawer button but nothing to open it"
        );
    }
}

#[tokio::test]
async fn the_phone_tab_bar_marks_the_open_view() {
    let live = Arc::new(fixtures::connect().await);
    let (_, overview) = fetch(live.clone(), "/").await;
    // The second tab is the dock switch, not the overview route (the mockup's bottom bar carries
    // Workloads and Console only), so no tab is marked on the overview page.
    assert!(
        !overview.contains("class=\"bottom-tab active\""),
        "a tab is marked on the overview page, which has no tab of its own"
    );
    assert!(
        overview.contains("class=\"bottom-tab\" type=\"button\"")
            && overview.contains("\"dock-tab\""),
        "the Console tab is not the dock switch"
    );
    let (_, table) = fetch(live.clone(), "/table").await;
    assert!(
        table.contains("class=\"bottom-tab active\" href=\"/table\""),
        "the workloads tab is not marked while a workload table is open"
    );
    let (_, applications) = fetch(live, "/custom-resources/applications").await;
    assert!(
        !applications.contains("bottom-tab active"),
        "Applications is an ordinary custom resource, not a bottom-nav tab"
    );
}
