//! The dock terminal must be reachable from the served console — a route that answers, and a
//! pods page whose HTML carries the pane — not merely renderable in an isolated view test.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use openkite_web::{router, Live};
use tower::ServiceExt;

fn console(live: Live) -> axum::Router {
    router(Arc::new(live))
}

fn post_term(body: &str) -> Request<Body> {
    Request::post("/api/term")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

async fn body_of(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The console a page test asks for: the seeded fixtures where the feature is on (every gate run
/// includes it), otherwise the unconnected shell, which must still serve the page and its dock.
async fn served_live() -> Live {
    #[cfg(feature = "fixtures")]
    {
        openkite_web::fixtures::connect().await
    }
    #[cfg(not(feature = "fixtures"))]
    {
        Live::unavailable()
    }
}

#[tokio::test]
async fn a_terminal_post_with_no_body_answers_400_with_a_json_error() {
    let response = console(Live::unavailable())
        .oneshot(post_term(""))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_of(response).await;
    let parsed: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], serde_json::Value::Bool(false));
    assert!(
        parsed["error"]
            .as_str()
            .is_some_and(|text| text.contains("invalid terminal request")),
        "unexpected refusal: {body}"
    );
}

#[tokio::test]
async fn a_terminal_post_without_a_target_answers_400() {
    let response = console(Live::unavailable())
        .oneshot(post_term(r#"{"command":"kubectl get pods"}"#))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_of(response).await;
    assert!(
        body.contains("namespace"),
        "refusal lost the reason: {body}"
    );
}

#[cfg(feature = "fixtures")]
#[tokio::test]
async fn a_terminal_post_for_a_pod_that_is_not_there_answers_404() {
    // Served in fixtures mode on purpose: the route must refuse an unknown pod there too, not
    // only when a cluster is reachable, or a stub console would fake a run in a pod nobody has.
    let live = openkite_web::fixtures::connect().await;
    let response = console(live)
        .oneshot(post_term(
            r#"{"namespace":"default","pod":"no-such-pod","command":"true"}"#,
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = body_of(response).await;
    let parsed: serde_json::Value =
        serde_json::from_str(&body).unwrap_or_else(|_| panic!("not json: {body}"));
    assert_eq!(parsed["ok"], serde_json::Value::Bool(false));
    assert!(
        body.contains("default/no-such-pod"),
        "refusal lost the target: {body}"
    );
}

#[tokio::test]
async fn the_terminal_route_refuses_other_methods() {
    let response = console(Live::unavailable())
        .oneshot(Request::get("/api/term").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
}

/// The dock is served on the pods page with the terminal it can actually answer.
///
/// The console has one terminal component and two hosts; this one runs the line server-side
/// through the same pod exec path, so the served page carries the prompt and the target the
/// submit needs. A host that could not answer it renders the explanation instead — see
/// `openkite-ui`'s `render_capabilities` test.
#[tokio::test]
async fn the_pods_page_serves_the_dock_and_its_terminal_pane() {
    let live = served_live().await;
    let response = console(live)
        .oneshot(Request::get("/workloads/pods").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let html = body_of(response).await;

    for needle in ["class=\"dock", "data-tab=\"term\"", "term-idle"] {
        assert!(
            html.contains(needle),
            "the served pods page cannot open a shell: no {needle}"
        );
    }
    assert!(
        !html.contains("data-term-hatch=\"true\""),
        "the browser host explains a terminal it has and can answer"
    );
    // The retired console is gone: the tab offers a session the server creates, not a command
    // the page builds from the selected pod. The dock root still names its target, which is what
    // the session create reads.
    for needle in ["term-prompt", "term-out"] {
        assert!(
            !html.contains(needle),
            "the served page still carries the retired console: {needle}"
        );
    }
}

/// The terminal has exactly one implementation: the pane's own reducer, which the hydration
/// client renders in `dock_live`. A page-served `<script>` that posted to `/api/term` would be a
/// second one — it would run the command, print the lines and leave the pane's history, Ctrl-L and
/// Ctrl-C unreachable, which is exactly the bug this guards against.
#[tokio::test]
async fn the_served_page_has_no_second_terminal_submit_path() {
    let live = served_live().await;
    let response = console(live)
        .oneshot(Request::get("/workloads/pods").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let html = body_of(response).await;

    assert!(
        !html.contains("/api/term"),
        "the served page carries something that posts to /api/term; the pane must be the only caller"
    );
    assert!(
        !html.contains("openkite-term"),
        "the served page still ships the terminal script"
    );

    // Hydration copies `#page-body`'s innerHTML verbatim, so a dock left inside it would be
    // painted twice: once as the copied markup, once by the live dock.
    let body = page_body(&html);
    assert!(
        !body.contains("dock-slot") && !body.contains("term-idle"),
        "#page-body carries the dock, so hydration would paint a second terminal"
    );
    assert_eq!(
        html.matches("data-term-ns=").count(),
        1,
        "the served page carries more than one terminal target"
    );
}

/// The innerHTML of `#page-body`: what the hydration client copies into its own tree.
fn page_body(html: &str) -> &str {
    let open = html
        .find("id=\"page-body\"")
        .expect("the served page has no #page-body");
    let start = open + html[open..].find('>').expect("unclosed #page-body tag") + 1;
    let mut depth = 1usize;
    let mut at = start;
    while depth > 0 {
        let next_open = html[at..].find("<div");
        let next_close = html[at..].find("</div>").expect("unclosed #page-body");
        match next_open {
            Some(offset) if offset < next_close => {
                depth += 1;
                at += offset + "<div".len();
            }
            _ => {
                depth -= 1;
                if depth == 0 {
                    return &html[start..at + next_close];
                }
                at += next_close + "</div>".len();
            }
        }
    }
    &html[start..]
}

#[cfg(feature = "fixtures")]
#[tokio::test]
async fn a_container_less_target_borrows_the_pods_first_container() {
    // A multi-container pod refuses a bare exec, and the dock only knows the pod, so the route
    // fills the container in. The lookup is what the route relies on, so it is checked directly.
    let live = openkite_web::fixtures::connect().await;
    assert_eq!(
        live.pod_container("demo", "api-7d9f-abcde")
            .await
            .as_deref(),
        Some("app"),
        "the first container of a seeded pod was not found"
    );
    assert_eq!(
        live.pod_container("demo", "no-such-pod").await,
        None,
        "a pod that is not there must not name a container"
    );
}

#[cfg(feature = "fixtures")]
#[tokio::test]
async fn a_post_without_a_container_still_runs() {
    // The dock sends no container; the route must still reach a command. The stub stands in for
    // the exec the fake apiserver does not implement, and the container default runs before it.
    let live = openkite_web::fixtures::connect().await;
    let target = openkite_web::term_api::TermTarget::new("demo", "api-7d9f-abcde");
    let outcome = openkite_web::term_api::execute(&live, &target, "echo hi", true)
        .await
        .expect("the stub always answers");

    assert!(outcome.stub, "the stub did not answer: {outcome:?}");
    assert_eq!(outcome.exit, Some(0));
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.text.contains("echo hi")),
        "the stub did not echo the command: {outcome:?}"
    );
}

#[cfg(feature = "fixtures")]
#[tokio::test]
async fn the_terminal_submit_reaches_the_stub_in_fixtures_mode() {
    // The stub is the only path allowed to answer without a cluster; live mode must never
    // pretend a command ran, which `execute(.., false)` covers in the unit tests.
    let live = openkite_web::fixtures::connect().await;
    let target = openkite_web::term_api::TermTarget::new("demo", "api-7d9f-abcde");
    let outcome = openkite_web::term_api::execute(&live, &target, "uname -s", true)
        .await
        .expect("the stub always answers");

    assert!(
        outcome.stub,
        "the fixtures stub did not answer: {outcome:?}"
    );
    assert!(
        outcome
            .lines
            .iter()
            .any(|line| line.text.contains("uname -s")),
        "the stub did not echo the command: {outcome:?}"
    );
    assert_eq!(outcome.exit, Some(0));
}
