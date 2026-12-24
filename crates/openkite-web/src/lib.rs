//! Browser shell: axum server that server-renders the openkite-ui console from
//! live cluster data (see `live.rs` for the cluster adapter).

pub mod action_request;
pub mod dock_live;
mod shell_root;
pub mod table_page;
pub mod wire;
pub mod wire_actions;
pub mod wire_definitions;
pub mod wire_events;
pub mod wire_inspector;
pub mod wire_menu;
pub mod wire_overview;
pub mod wire_shell;
pub mod wire_table;
pub use shell_root::ShellRoot;

/// What this host can do — the one place the browser shell says it.
///
/// Views take this descriptor instead of asking what they were compiled for, so the same
/// components render the real control on the desktop shell and the explanation here.
pub fn host_capabilities() -> openkite_ui::HostCapabilities {
    openkite_ui::HostCapabilities::web()
}
#[cfg(not(target_arch = "wasm32"))]
pub mod actions_api;
#[cfg(not(target_arch = "wasm32"))]
pub mod assets;
#[cfg(not(target_arch = "wasm32"))]
pub mod crd_api;
#[cfg(not(target_arch = "wasm32"))]
mod definitions_page;
#[cfg(not(target_arch = "wasm32"))]
pub mod detail_api;
#[cfg(all(not(target_arch = "wasm32"), feature = "fixtures"))]
pub mod fixtures;
#[cfg(not(target_arch = "wasm32"))]
pub mod kinds;
#[cfg(not(target_arch = "wasm32"))]
mod live;
#[cfg(not(target_arch = "wasm32"))]
pub mod log_api;
#[cfg(not(target_arch = "wasm32"))]
pub mod manifest_api;
#[cfg(not(target_arch = "wasm32"))]
mod metric_history;
#[cfg(not(target_arch = "wasm32"))]
pub use live::{KindRows, Live};
#[cfg(target_arch = "wasm32")]
pub mod hydrate;
#[cfg(not(target_arch = "wasm32"))]
pub mod shell_api;
#[cfg(not(target_arch = "wasm32"))]
pub mod shell_auth;
#[cfg(not(target_arch = "wasm32"))]
pub mod star_api;
#[cfg(not(target_arch = "wasm32"))]
pub mod term_api;

// Everything below needs axum/tokio/dioxus-ssr, none of which build for wasm32
// (mio has no net support on that target). The wasm hydration client only ever
// reaches `wire`, `shell_root` and `hydrate` above, so the whole server
// implementation lives in one native-only inner module instead of being gated
// item-by-item.
#[cfg(not(target_arch = "wasm32"))]
pub use server::{router, serve, version, version_line};

#[cfg(not(target_arch = "wasm32"))]
mod server {
    use std::sync::Arc;

    use axum::{
        extract::{Path, Query, State},
        http::{header, StatusCode},
        response::{Html, IntoResponse, Response},
        routing::{delete, get, post},
        Router,
    };
    use dioxus::prelude::*;
    use openkite_ui::overview::{BoardAction, OverviewData, OverviewLayout};
    use openkite_ui::table::{Row, Sort, SortDir, TableState};
    use openkite_ui::{
        build_nav, entry_for_path, AppShell, CatalogueKind, Connection, Counts, Overview, VIEWS,
    };

    use crate::assets;
    use crate::definitions_page::{DefinitionsPage, DefinitionsPageProps};
    use crate::dock_live::{DockLive, DockTarget};
    use crate::wire;
    use crate::wire_overview;
    use crate::Live;

    /// Console stylesheet, served verbatim at `/styles/console.css`.
    const CONSOLE_CSS: &str = include_str!("../../openkite-ui/assets/console.css");
    /// Chart stylesheet, served at `/styles/charts.css`. It lives beside the chart component
    /// rather than in the shared console sheet, and only adds the states the console lacks.
    const CHARTS_CSS: &str = include_str!("../../openkite-ui/src/chart/chart.css");
    /// Sheet glue for the search dialog, served at `/styles/search.css`. The reference sheets
    /// are read-only, so app-only selectors live beside the component like `CHARTS_CSS`.
    const SEARCH_CSS: &str = include_str!("../../openkite-ui/src/search_sheet.css");
    /// Shell chrome extensions served at `/styles/shell.css`: the layout switch fill and the
    /// theme split/popover the vendored console sheet does not style.
    const SHELL_CSS: &str = include_str!("../../openkite-ui/src/shell.css");
    /// Icon sprite the shell markup references by fragment id (`#i-name`).
    const ICONS_SVG: &str = include_str!("../../openkite-ui/assets/icons.svg");
    /// Absolute path the `asset!` macro bakes into icon hrefs at compile time inside
    /// `openkite-ui` (no bundler runs for this plain `cargo` build); stripped below so
    /// the inline sprite's fragment ids resolve instead of a dead filesystem link.
    /// Brand mark the browser tab shows. Same glyph as the sidebar brand and the sprite.
    const FAVICON_SVG: &str = include_str!("../../openkite-ui/assets/favicon.svg");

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
            .route("/cluster/events", get(events))
            .route("/{group}/{kind}", get(kind_page))
            .route("/styles/console.css", get(styles))
            .route("/styles/charts.css", get(chart_styles))
            .route("/styles/search.css", get(search_styles))
            .route("/styles/shell.css", get(shell_styles))
            .route("/favicon.svg", get(favicon));
        #[cfg(feature = "hydrate")]
        let router = router.route("/assets/{*path}", get(assets::serve));
        // The action route has its own, narrower state (`Arc<Live>`, not the whole
        // `AppState`) so `openkite-web/src/actions_api.rs` stays decoupled from this
        // module's page-rendering state; both halves erase their state via
        // `with_state` before merging back into one `Router`.
        let actions = Router::new()
            .route("/api/actions", post(crate::actions_api::act))
            .route("/api/workload-pod", post(crate::actions_api::workload_pod))
            // Workload choices behind the dock's add-tab menu, read like the other dock APIs.
            .route("/api/dock-choices", get(crate::actions_api::dock_choices))
            // The inspector's lazy detail read lives beside the action route and shares its
            // narrower state: `table_page` asks for one object instead of the page shipping
            // every row's manifest.
            .route("/api/detail", post(crate::detail_api::detail))
            .route("/api/manifest", post(crate::manifest_api::apply))
            // Definitions drill-down: list the instances one CRD defines.
            .route("/api/crd-instances", post(crate::crd_api::instances))
            // The dock posts one command line per keystroke-run and reads back the lines the
            // pod printed; it shares the same narrow live state as the other API routes.
            .route("/api/term", post(crate::term_api::term))
            // Pod logs for the dock's pane: a real tail from the apiserver, polled while the
            // pane is following and not paused.
            .route("/api/logs", post(crate::log_api::logs))
            .with_state(Arc::clone(&live));
        // Shell and settings routes are the only privileged ones: every caller must be the
        // loopback developer or a Cloudflare Access user, and the handler sees who called.
        let guarded = Router::new()
            // Throwaway shell pods: create one, stream its exec session over chunked HTTP, and
            // feed input/resize back through the same narrow live state.
            .route("/api/shell", post(crate::shell_api::create))
            .route("/api/shell/{id}/stream", get(crate::shell_api::stream))
            .route("/api/shell/{id}/input", post(crate::shell_api::input))
            .route("/api/shell/{id}/resize", post(crate::shell_api::resize))
            .route("/api/shell/{id}", delete(crate::shell_api::delete))
            // Settings live in a ConfigMap, so they survive a restart without a redeploy.
            .route(
                "/api/settings",
                get(crate::shell_api::settings).post(crate::shell_api::save_settings),
            )
            // Starred CRDs are per caller and stored server-side.
            .route(
                "/api/stars",
                get(crate::star_api::get_stars).post(crate::star_api::toggle_star),
            )
            .route_layer(axum::middleware::from_fn_with_state(
                Arc::new(crate::shell_auth::ShellAuth::from_env()),
                crate::shell_auth::gate,
            ))
            .with_state(Arc::clone(&live));
        router
            .fallback(not_found)
            .with_state(AppState { live })
            .merge(actions)
            .merge(guarded)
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
        // Shell pods outlive their browser tabs when a client vanishes, so the reaper runs for as
        // long as the process does; without a cluster there is nothing to reap.
        if let Some(client) = live.client() {
            crate::shell_api::spawn_janitor(client);
        }
        tracing::info!(%address, version = %openkite_ui::version_label(), "openkite-web listening");

        axum::serve(
            listener,
            router(live).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(shutdown_signal())
        .await
    }

    /// Release version baked in at build time, bare semver (no leading `v`).
    pub fn version() -> &'static str {
        openkite_ui::VERSION
    }

    /// Line printed for `--version`; the `v` prefix matches the sidebar footer.
    pub fn version_line() -> String {
        format!("openkite-web {}", openkite_ui::version_label())
    }

    async fn healthz() -> &'static str {
        "ok"
    }

    async fn favicon() -> impl IntoResponse {
        ([(header::CONTENT_TYPE, "image/svg+xml")], FAVICON_SVG)
    }

    async fn styles(
        axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    ) -> impl IntoResponse {
        (
            [
                (header::CONTENT_TYPE, "text/css"),
                (header::CACHE_CONTROL, assets::cache_control(&uri)),
            ],
            CONSOLE_CSS,
        )
    }

    async fn chart_styles(
        axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    ) -> impl IntoResponse {
        (
            [
                (header::CONTENT_TYPE, "text/css"),
                (header::CACHE_CONTROL, assets::cache_control(&uri)),
            ],
            CHARTS_CSS,
        )
    }

    async fn search_styles(
        axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    ) -> impl IntoResponse {
        (
            [
                (header::CONTENT_TYPE, "text/css"),
                (header::CACHE_CONTROL, assets::cache_control(&uri)),
            ],
            SEARCH_CSS,
        )
    }

    async fn shell_styles(
        axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    ) -> impl IntoResponse {
        (
            [
                (header::CONTENT_TYPE, "text/css"),
                (header::CACHE_CONTROL, assets::cache_control(&uri)),
            ],
            SHELL_CSS,
        )
    }

    async fn overview(State(state): State<AppState>) -> impl IntoResponse {
        let data = state.live.overview().await;
        let kinds = state.live.catalogue_kinds().await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        Html(render_overview(data, kinds, connection, cluster))
    }

    async fn table(State(state): State<AppState>) -> impl IntoResponse {
        let kinds = state.live.catalogue_kinds().await;
        // Nav badges show real cluster-wide counts (pods/deployments/events/namespaces/
        // nodes), not just this page's own row count.
        let counts = counts_from_data(&state.live.overview().await);
        // The pods page renders the trend column by default, so this fetch asks for
        // readings; hiding the column stops the drawing, and the feed pauses with it.
        kind_view(
            &state,
            "/workloads/pods".to_string(),
            "pods".to_string(),
            "Pods".to_string(),
            kinds,
            true,
            counts,
        )
        .await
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
        let (rows, targets, events, degraded) = state.live.events_table(uid.as_deref()).await;
        let kinds = state.live.catalogue_kinds().await;
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        Html(render_events(EventPage {
            rows,
            targets,
            events,
            kinds,
            connection,
            cluster,
            object_uid: uid,
            degraded,
        }))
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
        kind_view(
            &state,
            path,
            key,
            entry.label.clone(),
            kinds,
            false,
            Counts::new(),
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
                dock: rsx! {
                    DockLive {
                        target: DockTarget {
                            cluster: props.cluster.clone(),
                            namespace: String::new(),
                            pod: String::new(),
                        },
                    }
                },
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

    /// The one table page: `/table` and every `/{group}/{kind}` render through it, so both
    /// surfaces produce identical markup from identical rows.
    #[derive(Props, Clone, PartialEq)]
    struct TablePageProps {
        kind: String,
        label: String,
        rows: Vec<Row>,
        degraded: Option<String>,
        counts: Counts,
        kinds: Vec<CatalogueKind>,
        cluster: String,
        connection: Connection,
        permissions: openkite_ui::access::Permissions,
        active_path: String,
        /// Overrides the nav lookup for views outside the catalogue (`/events`).
        #[props(default)]
        group: Option<String>,
        /// Sort the table opens with; the payload carries the same one.
        #[props(default)]
        state: TableState,
        #[props(default)]
        targets: Vec<crate::wire_events::DetailTarget>,
        /// Row id -> event inspector summary. Empty for ordinary tables.
        #[props(default)]
        events: Vec<openkite_ui::inspector::EventSummary>,
        #[props(default)]
        subtitle: Option<String>,
        #[props(default)]
        summary: Option<openkite_ui::table::UsageSummary>,
    }

    #[allow(non_snake_case)]
    fn TablePage(props: TablePageProps) -> Element {
        rsx! {
            AppShell {
                counts: props.counts.clone(),
                active_path: props.active_path.clone(),
                kinds: Some(props.kinds.clone()),
                cluster: props.cluster.clone(),
                connection: props.connection,
                dock: rsx! {
                    DockLive {
                        target: DockTarget {
                            cluster: props.cluster.clone(),
                            namespace: String::new(),
                            pod: String::new(),
                        },
                    }
                },
                children: rsx! {
                    crate::table_page::TableView {
                        kind: props.kind.clone(),
                        label: props.label.clone(),
                        group: props.group.clone().or_else(|| group_for(&props.kinds, &props.kind)),
                        cluster: props.cluster.clone(),
                        degraded: props.degraded.clone(),
                        rows: props.rows.clone(),
                        state: props.state.clone(),
                        permissions: props.permissions.clone(),
                        targets: props.targets.clone(),
                        events: props.events.clone(),
                        subtitle: props.subtitle.clone(),
                        summary: props.summary.clone(),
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
        let body = body_inner;
        let script_tag = assets::script_tag();
        let preload_tags = assets::preload_tags();
        let v = openkite_ui::VERSION;
        let shell_script = crate::wire_shell::shell_script();
        let menu_script = crate::wire_menu::menu_script();
        let inspector_script = crate::wire_inspector::inspector_script();
        let props_block = if page_script.is_empty() {
            format!("{props_script}\n")
        } else {
            format!("{props_script}\n{page_script}\n")
        };
        let theme_css = openkite_ui::builtin_theme_css();
        let theme_boot = openkite_ui::theme_boot_script();
        format!(
            "<!doctype html>\n<html lang=\"en\" data-appearance=\"dark\" data-theme=\"frost-dark\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<meta name=\"color-scheme\" content=\"light dark\">\n<title>{title}</title>\n{preload_tags}<style id=\"ok-theme-css\">{theme_css}</style>\n<script id=\"ok-theme-boot\">{theme_boot}</script>\n<link rel=\"stylesheet\" href=\"/styles/console.css?v={v}\">\n<link rel=\"stylesheet\" href=\"/styles/charts.css?v={v}\">\n<link rel=\"stylesheet\" href=\"/styles/search.css?v={v}\">\n<link rel=\"stylesheet\" href=\"/styles/shell.css?v={v}\">\n<link rel=\"icon\" type=\"image/svg+xml\" href=\"/favicon.svg\">\n</head>\n<body>\n{ICONS_SVG}\n<div id=\"ok-shell\">{body}</div>\n<div id=\"ok-shell-root\"></div>\n{props_block}{shell_script}{menu_script}{inspector_script}{script_tag}\n</body>\n</html>\n"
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

    /// Loads one kind's rows and renders the shared table page. `/table` and `/{group}/{kind}`
    /// both come through here, so both surfaces emit the same payload and the same hydrated
    /// components.
    async fn kind_view(
        state: &AppState,
        path: String,
        key: String,
        label: String,
        kinds: Vec<CatalogueKind>,
        trends: bool,
        counts: Counts,
    ) -> Response {
        let found = state.live.rows_for(&key, None, trends).await;
        let rows = found.rows;
        let summary = found.summary.clone();
        let columns = found.columns;
        let counts = counts.with(&key, rows.len());
        let connection = state.live.connection();
        let cluster = state.live.cluster();
        if key == "crds" {
            let page = DefinitionsPageProps {
                rows,
                columns,
                degraded: found.degraded.clone(),
                counts: counts.clone(),
                kinds: kinds.clone(),
                cluster: cluster.clone(),
                connection,
                active_path: path.clone(),
            };
            return Html(render_definitions_page(page)).into_response();
        }
        let permissions = state.live.permissions_for_kind(&key).await;
        let table_state = TableState {
            columns,
            namespaced: found.namespaced,
            create_defaults: crate::live::create_defaults_for_kind(&key),
            ..TableState::default()
        };
        Html(render_table_page(TablePageProps {
            kind: key,
            label,
            rows,
            degraded: found.degraded,
            counts,
            kinds,
            cluster,
            connection,
            permissions,
            active_path: path,
            group: None,
            state: table_state,
            targets: Vec::new(),
            events: Vec::new(),
            subtitle: None,
            summary,
        }))
        .into_response()
    }

    fn render_definitions_page(props: DefinitionsPageProps) -> String {
        let props_script = wire::props_script(&wire::shell_props(
            &props.counts,
            &props.kinds,
            props.active_path.clone(),
            props.cluster.clone(),
            props.connection,
        ));
        let page_script = crate::wire_definitions::definitions_script();
        let mut dom = VirtualDom::new_with_props(DefinitionsPage, props);
        dom.rebuild_in_place();
        html_document(
            "openkite · Definitions",
            dioxus_ssr::render(&dom),
            &props_script,
            &page_script,
        )
    }

    fn render_table_page(props: TablePageProps) -> String {
        let mut payload = crate::wire_table::table_page(
            props.kind.clone(),
            props.label.clone(),
            props.cluster.clone(),
            &props.rows,
            &props.state.sort,
            &props.permissions,
            props.degraded.clone(),
            props.state.columns.clone(),
            props.state.namespaced,
        );
        payload.summary = props.summary.clone();
        payload.create_defaults = props.state.create_defaults.clone();
        let title = format!("openkite · {}", props.label);
        render_table_document(props, payload, &title)
    }

    /// Renders a table page from props and the hydration payload they were built with, so
    /// `/events` can ship the same document with its own payload (targets, group, sort).
    fn render_table_document(
        props: TablePageProps,
        payload: crate::wire_table::TablePageWire,
        title: &str,
    ) -> String {
        let props_script = wire::props_script(&wire::shell_props(
            &props.counts,
            &props.kinds,
            &props.active_path,
            props.cluster.clone(),
            props.connection,
        ));
        let page_script = [
            crate::wire_table::table_script(&payload),
            crate::wire_actions::actions_script(),
        ]
        .concat();
        let mut dom = VirtualDom::new_with_props(TablePage, props);
        dom.rebuild_in_place();
        html_document(title, dioxus_ssr::render(&dom), &props_script, &page_script)
    }

    /// The `/events` route's inputs: the table rows, the event inspector summaries, and
    /// the optional links to each row's involved object.
    struct EventPage {
        rows: Vec<Row>,
        targets: Vec<crate::wire_events::DetailTarget>,
        events: Vec<openkite_ui::inspector::EventSummary>,
        kinds: Vec<CatalogueKind>,
        connection: Connection,
        cluster: String,
        object_uid: Option<String>,
        degraded: Option<String>,
    }

    fn render_events(page: EventPage) -> String {
        let subtitle = match &page.object_uid {
            Some(uid) => format!("Events involving object {uid} in {}", page.cluster),
            None => format!("All events in {}", page.cluster),
        };
        let counts = Counts::new().with("events", page.rows.len());
        let payload = crate::wire_events::events_page(
            &page.cluster,
            page.rows.clone(),
            page.targets.clone(),
            page.events.clone(),
            page.degraded.clone(),
        );
        let sort = Sort::new("age", SortDir::Asc);
        render_table_document(
            TablePageProps {
                kind: "events".to_owned(),
                label: "Events".to_owned(),
                rows: page.rows,
                degraded: page.degraded,
                counts,
                kinds: page.kinds,
                cluster: page.cluster,
                connection: page.connection,
                permissions: openkite_ui::access::Permissions::allow_all(),
                active_path: "/events".to_owned(),
                group: Some("Cluster".to_owned()),
                state: TableState {
                    sort,
                    ..TableState::default()
                },
                targets: page.targets,
                events: page.events,
                subtitle: Some(subtitle),
                summary: None,
            },
            payload,
            "openkite · Events",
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

        async fn cache_control_of(uri: &str) -> (StatusCode, Option<String>) {
            let response = router(Arc::new(Live::unavailable()))
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let value = response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            (status, value)
        }

        #[tokio::test]
        async fn stylesheet_cache_headers_follow_the_asset_version() {
            let (status, cache) = cache_control_of("/styles/console.css?v=test").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(
                cache.as_deref(),
                Some("public, max-age=31536000, immutable")
            );

            let (status, cache) = cache_control_of("/styles/console.css").await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(cache.as_deref(), Some("public, max-age=14400"));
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
        async fn events_path_serves_one_live_events_table() {
            let (status, html) = body_of("/events").await;
            assert_eq!(status, StatusCode::OK);
            assert!(html.contains("<h1>Events</h1>"), "events heading missing");
            assert!(
                !html.contains("ev-list"),
                "the old static event list must not sit beside the live table"
            );

            let open_tag = "<script id=\"openkite-table\" type=\"application/json\">";
            assert_eq!(
                html.matches(open_tag).count(),
                1,
                "/events does not carry exactly one table payload"
            );
            assert_eq!(
                html.matches("id=\"wlTable\"").count(),
                1,
                "/events does not carry exactly one table root"
            );
            assert!(
                html.contains("data-col-table=\"events\""),
                "/events renders another kind's columns"
            );

            let start = html.find(open_tag).unwrap() + open_tag.len();
            let end = html[start..]
                .find("</script>")
                .expect("table script must have a closing tag");
            let payload: crate::wire_table::TablePageWire =
                serde_json::from_str(&html[start..start + end])
                    .expect("table script must parse back to JSON");
            assert_eq!(payload.kind, "events");
            assert_eq!(payload.label, "Events");
            assert_eq!(payload.group.as_deref(), Some("Cluster"));
            assert_eq!(
                payload.sort.column, "age",
                "events must open on the newest first"
            );
            assert_eq!(payload.sort.dir, "asc");

            let mut seen = std::collections::BTreeSet::new();
            let duplicates: Vec<&str> = html
                .match_indices(" id=\"")
                .map(|(idx, _)| {
                    let rest = &html[idx + " id=\"".len()..];
                    &rest[..rest.find('"').expect("id attribute must close")]
                })
                .filter(|id| !seen.insert(*id))
                .collect();
            assert!(
                duplicates.is_empty(),
                "/events duplicate ids: {duplicates:?}"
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

        /// Every kind route ships the same `#openkite-table` payload `/table` ships, and
        /// exactly one table root: hydration must never stack a second table over a
        /// template, and a route that lost its payload would silently stay static.
        #[tokio::test]
        async fn every_catalogue_kind_ships_one_live_table_payload() {
            for kind in CATALOGUE {
                if kind.key == "events" {
                    // Events has its own list surface at /events.
                    continue;
                }
                if kind.key == "crds" {
                    // Definitions has its own drill-down surface at /custom-resources/crds.
                    continue;
                }
                let path = entry_path(kind.group, &kind.key);
                let (status, html) = body_of(&path).await;
                assert_eq!(status, StatusCode::OK, "{path} did not resolve");

                let open_tag = "<script id=\"openkite-table\" type=\"application/json\">";
                assert_eq!(
                    html.matches(open_tag).count(),
                    1,
                    "{path} does not carry exactly one table payload"
                );
                assert_eq!(
                    html.matches("id=\"wlTable\"").count(),
                    1,
                    "{path} does not carry exactly one table root"
                );
                assert!(
                    html.contains(&format!("data-col-table=\"{}\"", kind.key)),
                    "{path} renders another kind's columns"
                );

                let start = html.find(open_tag).unwrap() + open_tag.len();
                let end = html[start..]
                    .find("</script>")
                    .expect("table script must have a closing tag");
                let payload: crate::wire_table::TablePageWire =
                    serde_json::from_str(&html[start..start + end])
                        .expect("table script must parse back to JSON");
                assert_eq!(
                    payload.kind, kind.key,
                    "{path} ships another kind's rows in its payload"
                );
                assert_eq!(
                    payload.label,
                    kind.label.as_ref(),
                    "{path} ships another kind's label in its payload"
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
                assert!(
                    duplicates.is_empty(),
                    "{path} duplicate ids: {duplicates:?}"
                );
            }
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
        async fn hydrate_build_serves_the_embedded_fonts() {
            let router = router(Arc::new(Live::unavailable()));

            for name in [
                "ibm-plex-mono-400.woff2",
                "ibm-plex-mono-500.woff2",
                "ibm-plex-mono-600.woff2",
                "ibm-plex-sans-400.woff2",
                "ibm-plex-sans-500.woff2",
                "ibm-plex-sans-600.woff2",
                "ibm-plex-sans-700.woff2",
            ] {
                let response = router
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/assets/fonts/{name}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK, "{name} must be served");
                assert_eq!(
                    response
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .expect("font response must carry a content type"),
                    "font/woff2"
                );
                let body = response.into_body().collect().await.unwrap().to_bytes();
                assert_eq!(
                    body.as_ref(),
                    assets::find(&format!("fonts/{name}")).unwrap()
                );
            }
        }

        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_preloads_hydration_assets_in_head() {
            let router = router(Arc::new(Live::unavailable()));
            let page = router
                .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            let head_start = html.find("<head>").expect("document must open <head>");
            let head_end = html.find("</head>").expect("document must close </head>");
            let head = &html[head_start..head_end];
            let v = openkite_ui::VERSION;

            let modulepreload =
                format!("<link rel=\"modulepreload\" href=\"/assets/openkite.js?v={v}\">");
            let wasm_preload = format!(
                "<link rel=\"preload\" href=\"/assets/openkite_bg.wasm?v={v}\" as=\"fetch\" type=\"application/wasm\" crossorigin=\"anonymous\">"
            );
            assert!(
                head.contains(&modulepreload),
                "head must modulepreload the hydration JS: {head}"
            );
            assert!(
                head.contains(&wasm_preload),
                "head must preload the WASM bundle: {head}"
            );
            assert!(
                head.contains("as=\"fetch\""),
                "WASM preload must use fetch mode: {head}"
            );
            assert!(
                head.contains("type=\"application/wasm\""),
                "WASM preload must declare the wasm MIME type: {head}"
            );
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
                html.contains(&format!(
                    "import init from \"/assets/openkite.js?v={}\"",
                    openkite_ui::VERSION
                )),
                "document must boot the wasm module via an explicit init() call: {html}"
            );
        }

        /// `/events` mounts through the same shell root as every other table: hydrate sees one
        /// payload, one `#ok-shell-root`, and the boot call, so the mounted component — not the
        /// server's rows — owns the page after load.
        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_mounts_the_events_view() {
            let router = router(Arc::new(Live::unavailable()));
            let page = router
                .oneshot(
                    Request::builder()
                        .uri("/events")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            assert_eq!(
                html.matches("<div id=\"ok-shell-root\"></div>").count(),
                1,
                "the events page must carry exactly one mount root"
            );
            assert_eq!(
                html.matches("id=\"openkite-table\"").count(),
                1,
                "hydrate reads exactly one payload, so /events must ship exactly one"
            );
            assert!(
                html.contains(&format!(
                    "import init from \"/assets/openkite.js?v={}\"",
                    openkite_ui::VERSION
                )),
                "the events page must boot the wasm module"
            );
            assert!(
                html.contains("data-col-table=\"events\""),
                "the server markup for /events must already be the events table"
            );
            assert!(
                !html.contains("ev-list"),
                "the pre-table markup must be gone, not sitting beside the live list"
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
                cpu_pct: Some(80),
                mem_pct: Some(60),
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
                openkite_ui::overview::WidgetId::Nodes,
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

        /// A kind route must carry the same payload `/table` does — otherwise hydration has
        /// nothing to mount and the page stays the dead server template. `/cluster/nodes`
        /// is the kind route with cluster-scoped rows, so it also proves the payload's rows
        /// match the SSR table the kind's own columns rendered.
        #[cfg(feature = "hydrate")]
        #[tokio::test]
        async fn hydrate_build_embeds_the_table_payload_on_a_kind_route() {
            let router = router(Arc::new(Live::unavailable()));

            let page = router
                .oneshot(
                    Request::builder()
                        .uri("/cluster/nodes")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let body = page.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body.to_vec()).unwrap();

            assert!(
                html.contains("<div id=\"ok-shell-root\"></div>"),
                "kind route must carry the empty mount container the wasm client fills"
            );
            let open_tag = "<script id=\"openkite-table\" type=\"application/json\">";
            assert_eq!(
                html.matches(open_tag).count(),
                1,
                "kind route must embed exactly one #openkite-table script"
            );
            let start = html.find(open_tag).unwrap() + open_tag.len();
            let end = html[start..]
                .find("</script>")
                .expect("table script must have a closing tag");
            let payload: crate::wire_table::TablePageWire =
                serde_json::from_str(&html[start..start + end])
                    .expect("table script must parse back to JSON");

            assert_eq!(payload.kind, "nodes", "payload must name the routed kind");
            assert_eq!(payload.label, "Nodes");
            assert!(
                html.contains("data-col-table=\"nodes\""),
                "SSR table must be the nodes table, not the pods one"
            );
            assert_eq!(
                html.matches("id=\"wlTable\"").count(),
                1,
                "kind route must render exactly one table root"
            );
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
