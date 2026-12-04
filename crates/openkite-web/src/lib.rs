//! Browser shell: axum server that server-renders the openkite-ui console from
//! live cluster data (see `live.rs` for the cluster adapter).

mod shell_root;
pub mod table_page;
pub mod wire;
pub mod wire_actions;
pub mod wire_menu;
pub mod wire_overview;
pub mod wire_shell;
pub mod wire_table;
pub use shell_root::ShellRoot;
#[cfg(not(target_arch = "wasm32"))]
pub mod actions_api;
#[cfg(not(target_arch = "wasm32"))]
pub mod assets;
#[cfg(not(target_arch = "wasm32"))]
pub mod detail_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "fixtures"))]
pub mod fixtures;
#[cfg(not(target_arch = "wasm32"))]
pub mod kinds;
#[cfg(not(target_arch = "wasm32"))]
mod live;
#[cfg(not(target_arch = "wasm32"))]
pub use live::Live;
#[cfg(target_arch = "wasm32")]
pub mod hydrate;

// Everything below needs axum/tokio/dioxus-ssr, none of which build for wasm32
// (mio has no net support on that target). The wasm hydration client only ever
// reaches `wire`, `shell_root` and `hydrate` above, so the whole server
// implementation lives in one native-only inner module instead of being gated
// item-by-item.
#[cfg(not(target_arch = "wasm32"))]
pub use server::{router, serve, version};

#[cfg(not(target_arch = "wasm32"))]
mod server {
    use std::sync::Arc;

    use axum::{
        extract::{Path, Query, State},
        http::{header, StatusCode},
        response::{Html, IntoResponse, Response},
        routing::{get, post},
        Router,
    };
    use dioxus::prelude::*;
    use openkite_ui::overview::{BoardAction, OverviewData, OverviewLayout};
    use openkite_ui::table::{Row, Sort, TableState};
    use openkite_ui::{
        build_nav, entry_for_path, AppShell, CatalogueKind, Connection, Counts, Overview, VIEWS,
    };

    use crate::assets;
    use crate::wire;
    use crate::wire_overview;
    use crate::Live;

    /// Version baked in at build time; the release workflow passes the git tag.
    const BUILD_VERSION: &str = match option_env!("OPENKITE_VERSION") {
        Some(version) => version,
        None => env!("CARGO_PKG_VERSION"),
    };

    /// Console stylesheet, served verbatim at `/styles/console.css`.
    const CONSOLE_CSS: &str = include_str!("../../openkite-ui/assets/console.css");
    /// Chart stylesheet, served at `/styles/charts.css`. It lives beside the chart component
    /// rather than in the shared console sheet, and only adds the states the console lacks.
    const CHARTS_CSS: &str = include_str!("../../openkite-ui/src/chart/chart.css");
    /// Icon sprite the shell markup references by fragment id (`#i-name`).
    const ICONS_SVG: &str = include_str!("../../openkite-ui/assets/icons.svg");
    /// Absolute path the `asset!` macro bakes into icon hrefs at compile time inside
    /// `openkite-ui` (no bundler runs for this plain `cargo` build); stripped below so
    /// the inline sprite's fragment ids resolve instead of a dead filesystem link.
    const UI_CRATE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../openkite-ui");

    #[derive(Clone)]
    struct AppState {
        live: Arc<Live>,
    }

    /// Routes served by the browser shell.
    pub fn router(live: Arc<Live>) -> Router {
        let router = Router::new()
            .route("/healthz", get(healthz))
            .route("/", get(overview))
            .route("/overview", get(overview))
            .route("/table", get(table))
            .route("/events", get(events))
            .route("/argocd", get(argocd_page))
            .route("/{group}/{kind}", get(kind_page))
            .route("/styles/console.css", get(styles))
            .route("/styles/charts.css", get(chart_styles));
        #[cfg(feature = "hydrate")]
        let router = router.route("/assets/{*path}", get(assets::serve));
        // The action route has its own, narrower state (`Arc<Live>`, not the whole
        // `AppState`) so `openkite-web/src/actions_api.rs` stays decoupled from this
        // module's page-rendering state; both halves erase their state via
        // `with_state` before merging back into one `Router`.
        let actions = Router::new()
            .route("/api/actions", post(crate::actions_api::act))
            // The inspector's lazy detail read lives beside the action route and shares its
            // narrower state: `table_page` asks for one object instead of the page shipping
            // every row's manifest.
            .route("/api/detail", post(crate::detail_api::detail))
            .with_state(Arc::clone(&live));
        router
            .fallback(not_found)
            .with_state(AppState { live })
            .merge(actions)
    }

    /// Serve until the process receives SIGTERM or Ctrl-C.
    pub async fn serve() -> std::io::Result<()> {
        let port: u16 = std::env::var("PORT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(8080);
        let address = std::net::SocketAddr::from(([0, 0, 0, 0], port));

        let listener = tokio::net::TcpListener::bind(address).await?;
        let live = Arc::new(Live::connect().await);
        tracing::info!(%address, version = version(), "openkite-web listening");

        axum::serve(listener, router(live))
            .with_graceful_shutdown(shutdown_signal())
            .await
    }

    /// Release tag from the environment, falling back to the build-time value.
    pub fn version() -> String {
        std::env::var("OPENKITE_VERSION").unwrap_or_else(|_| BUILD_VERSION.to_owned())
    }

    async fn healthz() -> &'static str {
        "ok"
    }

    async fn styles() -> impl IntoResponse {
        ([(header::CONTENT_TYPE, "text/css")], CONSOLE_CSS)
    }

    async fn chart_styles() -> impl IntoResponse {
        ([(header::CONTENT_TYPE, "text/css")], CHARTS_CSS)
    }

    async fn overview(State(state): State<AppState>) -> impl IntoResponse {
        let data = state.live.overview().await;
        let kinds = state.live.catalogue_kinds().await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        Html(render_overview(data, kinds, connection, cluster))
    }

    async fn table(State(state): State<AppState>) -> impl IntoResponse {
        // The pods page renders the trend column by default, so this fetch asks for readings;
        // hiding the column stops the drawing, and the feed pauses with it.
        let rows = state.live.table(true).await;
        let kinds = state.live.catalogue_kinds().await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        let permissions = state.live.permissions("", "pods", None).await;
        // Nav badges show real cluster-wide counts (pods/deployments/events/namespaces/
        // nodes), not just this page's own row count.
        let counts = counts_from_data(&state.live.overview().await);
        Html(render_table(
            rows,
            kinds,
            connection,
            cluster,
            permissions,
            counts,
        ))
    }

    /// Events page query: `?uid=<object uid>` scopes the list to one involved object, the same
    /// scope the per-object Events tab asks the apiserver for.
    #[derive(serde::Deserialize)]
    struct EventsQuery {
        uid: Option<String>,
    }

    async fn events(
        State(state): State<AppState>,
        Query(query): Query<EventsQuery>,
    ) -> impl IntoResponse {
        let uid = query.uid.filter(|uid| !uid.is_empty());
        let rows = state.live.events(uid.as_deref()).await;
        let kinds = state.live.catalogue_kinds().await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        Html(render_events(rows, kinds, connection, cluster, uid))
    }

    async fn kind_page(
        State(state): State<AppState>,
        Path((group, kind)): Path<(String, String)>,
    ) -> Response {
        let kinds = state.live.catalogue_kinds().await;
        let groups = build_nav(&kinds, VIEWS);
        let path = format!("/{group}/{kind}");
        let Some((_, entry)) = entry_for_path(&groups, &path) else {
            return (StatusCode::NOT_FOUND, Html(not_found_html())).into_response();
        };
        let key = entry.badge_kind.clone().unwrap_or_else(|| kind.clone());
        kind_view(&state, path, key, entry.label.clone(), kinds).await
    }

    /// `/argocd` is the Argo CD "Applications" view in the nav; the same rows the
    /// discovered `applications` kind serves, under the label the nav shows.
    async fn argocd_page(State(state): State<AppState>) -> Response {
        let kinds = state.live.catalogue_kinds().await;
        kind_view(
            &state,
            "/argocd".to_string(),
            "applications".to_string(),
            "Applications".to_string(),
            kinds,
        )
        .await
    }

    async fn not_found() -> impl IntoResponse {
        (StatusCode::NOT_FOUND, Html(not_found_html()))
    }

    async fn shutdown_signal() {
        let interrupt = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        let terminate = async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                match signal(SignalKind::terminate()) {
                    Ok(mut stream) => {
                        stream.recv().await;
                    }
                    Err(error) => tracing::error!(%error, "cannot watch SIGTERM"),
                }
            }
            #[cfg(not(unix))]
            std::future::pending::<()>().await;
        };

        tokio::select! {
            () = interrupt => {}
            () = terminate => {}
        }
        tracing::info!("shutdown signal received");
    }

    /// Builds `Counts` from the counts map `Live::overview` already filled.
    fn counts_from_data(data: &OverviewData) -> Counts {
        let mut counts = Counts::new();
        for (kind, rows) in &data.counts {
            counts = counts.with(kind, *rows);
        }
        counts
    }

    #[derive(Props, Clone, PartialEq)]
    struct OverviewPageProps {
        data: OverviewData,
        kinds: Vec<CatalogueKind>,
        cluster: String,
        connection: Connection,
    }

    #[allow(non_snake_case)]
    fn OverviewPage(props: OverviewPageProps) -> Element {
        let on_action = use_callback(|_: BoardAction| {});
        let counts = counts_from_data(&props.data);
        rsx! {
            AppShell {
                counts,
                active_path: "/overview".to_string(),
                kinds: Some(props.kinds.clone()),
                cluster: props.cluster.clone(),
                connection: props.connection,
                children: rsx! {
                    Overview {
                        layout: OverviewLayout::default(),
                        data: props.data.clone(),
                        namespaces: Vec::new(),
                        on_action,
                    }
                },
            }
        }
    }

    #[derive(Props, Clone, PartialEq)]
    struct TablePageProps {
        rows: Vec<Row>,
        kinds: Vec<CatalogueKind>,
        cluster: String,
        connection: Connection,
        permissions: openkite_ui::access::Permissions,
    }

    #[allow(non_snake_case)]
    fn TablePage(props: TablePageProps) -> Element {
        let counts = Counts::new().with("pods", props.rows.len());
        rsx! {
            AppShell {
                counts,
                active_path: "/workloads/pods".to_string(),
                kinds: Some(props.kinds.clone()),
                cluster: props.cluster.clone(),
                connection: props.connection,
                children: rsx! {
                    crate::table_page::TableView {
                        kind: "pods".to_string(),
                        label: "Pods".to_string(),
                        group: group_for(&props.kinds, "pods"),
                        cluster: props.cluster.clone(),
                        rows: props.rows.clone(),
                        state: TableState::default(),
                        permissions: props.permissions.clone(),
                    }
                },
            }
        }
    }

    /// The nav group a kind belongs to, as the page eyebrow shows it.
    fn group_for(kinds: &[CatalogueKind], key: &str) -> Option<String> {
        kinds
            .iter()
            .find(|kind| kind.key == key)
            .map(|kind| kind.group.to_string())
    }

    #[derive(Props, Clone, PartialEq)]
    struct KindPageProps {
        kind: String,
        label: String,
        rows: Vec<Row>,
        degraded: Option<String>,
        kinds: Vec<CatalogueKind>,
        cluster: String,
        connection: Connection,
        permissions: openkite_ui::access::Permissions,
        active_path: String,
    }

    #[allow(non_snake_case)]
    fn KindPage(props: KindPageProps) -> Element {
        let counts = Counts::new();
        rsx! {
            AppShell {
                counts,
                active_path: props.active_path.clone(),
                kinds: Some(props.kinds.clone()),
                cluster: props.cluster.clone(),
                connection: props.connection,
                children: rsx! {
                    crate::table_page::TableView {
                        kind: props.kind.clone(),
                        label: props.label.clone(),
                        group: group_for(&props.kinds, &props.kind),
                        cluster: props.cluster.clone(),
                        degraded: props.degraded.clone(),
                        rows: props.rows.clone(),
                        state: TableState::default(),
                        permissions: props.permissions.clone(),
                    }
                },
            }
        }
    }

    #[derive(Props, Clone, PartialEq)]
    struct EventsPageProps {
        rows: Vec<openkite_ui::inspector::Event>,
        kinds: Vec<CatalogueKind>,
        cluster: String,
        connection: Connection,
        object_uid: Option<String>,
    }

    #[allow(non_snake_case)]
    fn EventsPage(props: EventsPageProps) -> Element {
        let subtitle = match &props.object_uid {
            Some(uid) => format!("Events involving object {uid} in {}", props.cluster),
            None => format!("All events in {}", props.cluster),
        };
        let counts = Counts::new().with("events", props.rows.len());
        rsx! {
            AppShell {
                counts,
                active_path: "/events".to_string(),
                kinds: Some(props.kinds.clone()),
                cluster: props.cluster.clone(),
                connection: props.connection,
                children: rsx! {
                    div { class: "page-head",
                        div {
                            div { class: "eyebrow", "Cluster" }
                            h1 { "Events" }
                            p { class: "page-sub", "{subtitle}" }
                        }
                    }
                    if props.rows.is_empty() {
                        p { class: "empty-hint", "No events in the last 15 minutes." }
                    }
                    ul { class: "ev-list",
                        for event in props.rows.iter() {
                            li { class: if event.kind == "Warning" { "ev warn" } else { "ev" },
                                span { class: "dot" }
                                span { class: "ev-reason mono", "{event.reason}" }
                                if event.count > 1 {
                                    span { class: "ev-count muted mono", "x{event.count}" }
                                }
                                span { class: "ev-msg", "{event.message}" }
                                span { class: "muted mono",
                                    if event.span.is_empty() {
                                        "{event.age}"
                                    } else {
                                        "{event.span} / {event.age}"
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }

    /// Renders a page component to a full HTML document, patching the icon sprite's
    /// hrefs the same way `openkite-ui`'s `dump_*` examples do. `page_script` carries the
    /// route's payload tags — `#openkite-overview` on the overview route, `#openkite-table`
    /// on the pods routes — plus the wire scripts that route needs (empty string under a
    /// default SSR build), inserted right after the shell props script so it never
    /// disturbs the SSR body markup.
    fn html_document(
        title: &str,
        body_inner: String,
        props_script: &str,
        page_script: &str,
    ) -> String {
        let mut body = body_inner;
        body = body.replace(&format!("{UI_CRATE_DIR}/assets/icons.svg#"), "#");
        body = body.replace(&format!("{UI_CRATE_DIR}#"), "#");
        let script_tag = assets::script_tag();
        let shell_script = crate::wire_shell::shell_script();
        let menu_script = crate::wire_menu::menu_script();
        let props_block = if page_script.is_empty() {
            format!("{props_script}\n")
        } else {
            format!("{props_script}\n{page_script}\n")
        };
        format!(
            "<!doctype html>\n<html lang=\"en\" data-appearance=\"dark\" data-theme=\"frost-dark\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title}</title>\n<link rel=\"stylesheet\" href=\"/styles/console.css\">\n<link rel=\"stylesheet\" href=\"/styles/charts.css\">\n</head>\n<body>\n{ICONS_SVG}\n<div id=\"ok-shell\">{body}</div>\n<div id=\"ok-shell-root\"></div>\n{props_block}{shell_script}{menu_script}{script_tag}\n</body>\n</html>\n"
        )
    }

    fn render_overview(
        data: OverviewData,
        kinds: Vec<CatalogueKind>,
        connection: Connection,
        cluster: String,
    ) -> String {
        let counts = counts_from_data(&data);
        let props_script = wire::props_script(&wire::shell_props(
            &counts,
            &kinds,
            "/overview",
            cluster.clone(),
            connection,
        ));
        let layout = OverviewLayout::default();
        let overview_script =
            wire_overview::overview_script(&wire_overview::overview_page(&data, &layout));
        let mut dom = VirtualDom::new_with_props(
            OverviewPage,
            OverviewPageProps {
                data,
                kinds,
                cluster,
                connection,
            },
        );
        dom.rebuild_in_place();
        html_document(
            "openkite · Overview",
            dioxus_ssr::render(&dom),
            &props_script,
            &overview_script,
        )
    }

    fn render_table(
        rows: Vec<Row>,
        kinds: Vec<CatalogueKind>,
        connection: Connection,
        cluster: String,
        permissions: openkite_ui::access::Permissions,
        counts: Counts,
    ) -> String {
        let props_script = wire::props_script(&wire::shell_props(
            &counts,
            &kinds,
            "/workloads/pods",
            cluster.clone(),
            connection,
        ));
        let payload = crate::wire_table::table_page(
            "pods",
            "Pods",
            cluster.clone(),
            &rows,
            &Sort::default(),
            &permissions,
        );
        let page_script = [
            crate::wire_table::table_script(&payload),
            crate::wire_actions::actions_script(),
        ]
        .concat();
        let mut dom = VirtualDom::new_with_props(
            TablePage,
            TablePageProps {
                rows,
                kinds,
                cluster: cluster.clone(),
                connection,
                permissions,
            },
        );
        dom.rebuild_in_place();
        html_document(
            "openkite · Pods",
            dioxus_ssr::render(&dom),
            &props_script,
            &page_script,
        )
    }

    /// Loads one kind's rows and renders the shared kind page. Kept as a free function so
    /// both `/{group}/{kind}` and `/argocd` build the page the same way.
    async fn kind_view(
        state: &AppState,
        path: String,
        key: String,
        label: String,
        kinds: Vec<CatalogueKind>,
    ) -> Response {
        let found = state.live.rows_for(&key, None).await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        let permissions = state.live.permissions_for_kind(&key).await;
        Html(render_kind(KindPageProps {
            kind: key,
            label,
            rows: found.rows,
            degraded: found.degraded,
            kinds,
            cluster,
            connection,
            permissions,
            active_path: path,
        }))
        .into_response()
    }

    fn render_kind(props: KindPageProps) -> String {
        let counts = Counts::new();
        let props_script = wire::props_script(&wire::shell_props(
            &counts,
            &props.kinds,
            &props.active_path,
            props.cluster.clone(),
            props.connection,
        ));
        let label = props.label.clone();
        // Only the pods kind carries a live table payload; every other kind page keeps
        // the server-rendered body and just gets the wire script that drives it.
        let payload = if props.kind == "pods" {
            crate::wire_table::table_script(&crate::wire_table::table_page(
                props.kind.clone(),
                props.label.clone(),
                props.cluster.clone(),
                &props.rows,
                &Sort::default(),
                &props.permissions,
            ))
        } else {
            String::new()
        };
        let page_script = [payload, crate::wire_actions::actions_script()].concat();
        let mut dom = VirtualDom::new_with_props(KindPage, props);
        dom.rebuild_in_place();
        html_document(
            &format!("openkite · {label}"),
            dioxus_ssr::render(&dom),
            &props_script,
            &page_script,
        )
    }

    fn render_events(
        rows: Vec<openkite_ui::inspector::Event>,
        kinds: Vec<CatalogueKind>,
        connection: Connection,
        cluster: String,
        object_uid: Option<String>,
    ) -> String {
        let counts = Counts::new().with("events", rows.len());
        let props_script = wire::props_script(&wire::shell_props(
            &counts,
            &kinds,
            "/events",
            cluster.clone(),
            connection,
        ));
        let mut dom = VirtualDom::new_with_props(
            EventsPage,
            EventsPageProps {
                rows,
                kinds,
                cluster,
                connection,
                object_uid,
            },
        );
        dom.rebuild_in_place();
        html_document(
            "openkite · Events",
            dioxus_ssr::render(&dom),
            &props_script,
            "",
        )
    }

    fn not_found_html() -> String {
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>Not found</title></head><body><main><h1>Not found</h1><p><a href=\"/\">Back to the console</a></p></main></body></html>\n".to_owned()
    }

    #[cfg(test)]
    mod nav_route_tests {
        use super::*;
        use axum::body::Body;
        use axum::http::Request;
        use http_body_util::BodyExt;
        use openkite_ui::nav::{entry_path, CATALOGUE};
        use tower::ServiceExt;

        async fn body_of(uri: &str) -> (StatusCode, String) {
            let response = router(Arc::new(Live::unavailable()))
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8(body.to_vec()).unwrap())
        }

        #[tokio::test]
        async fn overview_path_serves_the_dashboard() {
            let (status, html) = body_of("/overview").await;
            assert_eq!(status, StatusCode::OK);
            let (root_status, root_html) = body_of("/").await;
            assert_eq!(root_status, StatusCode::OK);
            assert_eq!(
                html, root_html,
                "the alias must serve the same document as /"
            );
        }

        #[tokio::test]
        async fn pods_path_serves_the_pods_table() {
            let (status, html) = body_of("/workloads/pods").await;
            assert_eq!(status, StatusCode::OK);
            assert!(html.contains("<h1>Pods</h1>"), "kind heading missing");
            assert!(
                html.contains("engine unavailable"),
                "an unreachable cluster must say so instead of rendering a blank page"
            );
        }

        #[tokio::test]
        async fn every_catalogue_kind_has_a_served_path() {
            for kind in CATALOGUE {
                if kind.key == "events" {
                    // Events has its own list surface at /events.
                    continue;
                }
                let path = entry_path(kind.group, &kind.key);
                let (status, html) = body_of(&path).await;
                assert_eq!(status, StatusCode::OK, "{path} did not resolve");
                assert!(
                    html.contains(kind.label.as_ref()),
                    "{path} does not name the {} it lists",
                    kind.label
                );
            }
        }

        #[tokio::test]
        async fn unknown_kind_path_is_not_found() {
            let (status, _) = body_of("/nonsense/thing").await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
    }

    #[cfg(test)]
    mod asset_route_tests {
        use super::*;
        use axum::body::Body;
        use axum::http::Request;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        #[cfg(not(feature = "hydrate"))]
        #[tokio::test]
        async fn default_build_has_no_hydration_route_or_script_tag() {
            let router = router(Arc::new(Live::unavailable()));

            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(assets::JS_PATH)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);

            let page = router
                .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();
            assert!(
                !html.contains(assets::JS_PATH) && !html.contains("openkite hydration failed"),
                "SSR-only page must not reference the hydration bundle"
            );
        }

        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_serves_the_hydration_bundle() {
            let router = router(Arc::new(Live::unavailable()));

            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(assets::JS_PATH)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(body.as_ref(), assets::find("openkite.js").unwrap());

            // The bundle's own `import` statements reach into `snippets/`: any nested
            // manifest key must resolve too, or the module never evaluates. Which
            // nested keys exist depends on the assets dir the build embedded, so this
            // checks the serving rule rather than one directory's contents.
            if let Some((nested_key, nested_bytes)) =
                assets::ASSETS.iter().find(|(key, _)| key.contains('/'))
            {
                let nested_response = router
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/assets/{nested_key}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(nested_response.status(), StatusCode::OK);
                let nested_body = nested_response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes();
                assert_eq!(nested_body.as_ref(), *nested_bytes);
            }

            let missing_response = router
                .oneshot(
                    Request::builder()
                        .uri("/assets/does-not-exist.js")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(missing_response.status(), StatusCode::NOT_FOUND);
        }

        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_embeds_shell_props_for_the_route() {
            let router = router(Arc::new(Live::unavailable()));

            let page = router
                .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            let open_tag = "<script id=\"openkite-props\" type=\"application/json\">";
            let start = html
                .find(open_tag)
                .expect("hydrate build must embed the shell props script")
                + open_tag.len();
            let end = html[start..]
                .find("</script>")
                .expect("props script must have a closing tag");
            let json = &html[start..start + end];

            let props: wire::ShellProps =
                serde_json::from_str(json).expect("props script must parse back to ShellProps");
            assert_eq!(props.active_path, "/overview");
        }

        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_wraps_ssr_chrome_with_a_mount_root() {
            let router = router(Arc::new(Live::unavailable()));

            let page = router
                .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            assert!(
                html.contains("<div id=\"ok-shell-root\"></div>"),
                "document must carry an empty #ok-shell-root mount container"
            );
            let shell_start = html
                .find("<div id=\"ok-shell\">")
                .expect("document must wrap the SSR chrome in #ok-shell");
            let shell_end = html
                .find("</div>\n<div id=\"ok-shell-root\"></div>")
                .expect("#ok-shell must close immediately before #ok-shell-root");
            assert!(
                shell_start < shell_end,
                "#ok-shell-root must come after the #ok-shell chrome it wraps"
            );
            assert!(
                html.contains("import init from \"/assets/openkite.js\""),
                "document must boot the wasm module via an explicit init() call: {html}"
            );
        }

        /// Round-trip through the wire types with a hand-built fixture that exercises
        /// a non-default layout (hidden widget, custom size/lane, raised threshold),
        /// mirroring what `overview_script` embeds for a live render.
        #[cfg(feature = "hydrate")]
        #[test]
        fn overview_script_round_trips_fixture_data_and_layout() {
            let mut data = OverviewData::from_counts("fixture-cluster", &Counts::new());
            data.pods_total = 5;
            data.pods_running = 4;
            data.problems.push(openkite_ui::overview::ProblemRow {
                id: "pod-1".to_owned(),
                name: "web-1".to_owned(),
                namespace: "default".to_owned(),
                status: "CrashLoopBackOff".to_owned(),
                restarts: 9,
            });
            data.nodes.push(openkite_ui::overview::NodeRow {
                id: "node-1".to_owned(),
                name: "node-1".to_owned(),
                cpu_pct: 80,
                mem_pct: 60,
                note: "ok".to_owned(),
                degraded: true,
            });

            let mut layout = OverviewLayout::default();
            layout.hidden.push(openkite_ui::overview::WidgetId::Health);
            layout.sizes.insert(
                openkite_ui::overview::WidgetId::Nodes,
                openkite_ui::overview::Size::Full,
            );
            layout.lanes.insert(
                openkite_ui::overview::WidgetId::Argo,
                openkite_ui::overview::Lane::Right,
            );
            layout.threshold = 5;

            let page = wire_overview::overview_page(&data, &layout);
            let json = serde_json::to_string(&page).expect("fixture page serializes");
            let parsed: wire_overview::OverviewPageWire =
                serde_json::from_str(&json).expect("fixture page parses back");

            let restored_layout = OverviewLayout::from(parsed.layout);
            let restored_data = OverviewData::from(parsed.data);

            assert_eq!(
                restored_layout.order.len(),
                layout.order.len(),
                "widget count must survive the round trip"
            );
            assert_eq!(
                restored_layout.order, layout.order,
                "widget ids and their order must survive the round trip"
            );
            assert_eq!(
                restored_layout.sizes, layout.sizes,
                "per-widget sizes must match"
            );
            assert_eq!(
                restored_layout.lanes, layout.lanes,
                "lane assignment order/content must match"
            );
            assert_eq!(
                restored_data.attention(layout.threshold),
                data.attention(layout.threshold),
                "attention entries must match"
            );
        }

        /// The overview route must embed exactly one `#openkite-overview` payload, it
        /// must parse as JSON, and the widget ids it carries must be the same ids the
        /// SSR markup rendered (one `data-w="<id>"` card per visible widget).
        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_embeds_overview_script_matching_ssr_widget_ids() {
            let router = router(Arc::new(Live::unavailable()));

            let page = router
                .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            let open_tag = "<script id=\"openkite-overview\" type=\"application/json\">";
            assert_eq!(
                html.matches(open_tag).count(),
                1,
                "document must embed exactly one #openkite-overview script"
            );
            let start = html.find(open_tag).unwrap() + open_tag.len();
            let end = html[start..]
                .find("</script>")
                .expect("overview script must have a closing tag");
            let json = &html[start..start + end];

            let parsed_page: wire_overview::OverviewPageWire =
                serde_json::from_str(json).expect("overview script must parse back to JSON");
            let mut wire_ids: Vec<&str> = parsed_page
                .layout
                .order
                .iter()
                .map(|id| id.as_id())
                .collect();
            wire_ids.sort_unstable();

            let mut ssr_ids: Vec<&str> = html
                .match_indices("data-w=\"")
                .map(|(idx, _)| {
                    let rest = &html[idx + "data-w=\"".len()..];
                    &rest[..rest.find('"').expect("data-w attribute must close")]
                })
                .collect();
            ssr_ids.sort_unstable();

            assert_eq!(
                wire_ids, ssr_ids,
                "overview script widget ids must match the SSR widget cards"
            );
        }

        /// The pods routes must embed exactly one `#openkite-table` payload, it must parse,
        /// and its rows must be the rows the SSR table rendered — one source, not two.
        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_embeds_table_script_with_the_served_rows() {
            let router = router(Arc::new(Live::unavailable()));

            let page = router
                .oneshot(
                    Request::builder()
                        .uri("/table")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            let open_tag = "<script id=\"openkite-table\" type=\"application/json\">";
            assert_eq!(
                html.matches(open_tag).count(),
                1,
                "document must embed exactly one #openkite-table script"
            );
            let start = html.find(open_tag).unwrap() + open_tag.len();
            let end = html[start..]
                .find("</script>")
                .expect("table script must have a closing tag");
            let payload: crate::wire_table::TablePageWire =
                serde_json::from_str(&html[start..start + end])
                    .expect("table script must parse back to JSON");

            assert_eq!(
                payload.rows.len(),
                html.matches("data-id=\"").count(),
                "payload rows must be the rows the SSR table rendered"
            );

            let mut seen = std::collections::BTreeSet::new();
            let duplicates: Vec<&str> = html
                .match_indices(" id=\"")
                .map(|(idx, _)| {
                    let rest = &html[idx + " id=\"".len()..];
                    &rest[..rest.find('"').expect("id attribute must close")]
                })
                .filter(|id| !seen.insert(*id))
                .collect();
            assert!(duplicates.is_empty(), "duplicate ids: {duplicates:?}");
        }
    }
}
