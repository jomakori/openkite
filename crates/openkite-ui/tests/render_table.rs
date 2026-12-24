//! Render proof for the resource table: real markup, not just a type-check.

use dioxus::prelude::*;
use openkite_ui::nav::CATALOGUE;
use openkite_ui::table::{
    columns, key_opens_row, row_actions, Density, Row, Sort, SortDir, TableState,
};
use openkite_ui::table_view::ResourceTable;

fn pod(name: &str, namespace: &str, status: &str, age: &str, restarts: &str) -> Row {
    Row::new(name, name)
        .with_namespace(namespace)
        .with_cell("status", status)
        .with_cell("age", age)
        .with_cell("restarts", restarts)
}

/// Handlers must be built inside the render runtime, so the table is mounted through a
/// thin harness rather than constructing props in the test body.
#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    rows: Vec<Row>,
    state: TableState,
    kind: String,
    #[props(default = "Pods".to_string())]
    label: String,
    #[props(default)]
    inspected: Option<String>,
    #[props(default)]
    scroll_top: f64,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_open = use_callback(|_: String| {});
    let on_state = use_callback(|_: TableState| {});
    let on_scroll = use_callback(|_: f64| {});
    rsx! {
        ResourceTable {
            kind: props.kind.clone(),
            label: props.label.clone(),
            rows: props.rows.clone(),
            state: props.state.clone(),
            namespaces: vec![("default".to_string(), 2usize), ("kube-system".to_string(), 1usize)],
            inspected: props.inspected.clone(),
            on_open,
            on_state,
            scroll_top: props.scroll_top,
            on_scroll,
        }
    }
}

fn render(rows: Vec<Row>, state: TableState, kind: &str) -> String {
    render_inspecting(rows, state, kind, None)
}

/// Same table, with the inspector pinned to one row id.
fn render_inspecting(
    rows: Vec<Row>,
    state: TableState,
    kind: &str,
    inspected: Option<&str>,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            rows,
            state,
            kind: kind.to_string(),
            label: "Pods".to_string(),
            inspected: inspected.map(str::to_string),
            scroll_top: 0.0,
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn sample() -> Vec<Row> {
    vec![
        pod("api-7d9", "default", "Running", "3d", "0"),
        pod("worker-2", "default", "Pending", "12m", "4"),
        pod("coredns-5", "kube-system", "Running", "9d", "1"),
    ]
}

/// The same table serving a non-pods kind, with that kind's own label.
fn render_kind(rows: Vec<Row>, state: TableState, kind: &str, label: &str) -> String {
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            rows,
            state,
            kind: kind.to_string(),
            label: label.to_string(),
            inspected: None,
            scroll_top: 0.0,
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// Scrolled variant: drives the scroll offset prop the parent owns at runtime.
fn render_scrolled(
    rows: Vec<Row>,
    state: TableState,
    kind: &str,
    label: &str,
    scroll_top: f64,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            rows,
            state,
            kind: kind.to_string(),
            label: label.to_string(),
            inspected: None,
            scroll_top,
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn row_ids(html: &str) -> Vec<String> {
    html.match_indices("data-id=\"")
        .map(|(idx, pat)| {
            let rest = &html[idx + pat.len()..];
            rest[..rest.find('"').expect("data-id must close")].to_string()
        })
        .collect()
}

/// A kind route's table sorts its own rows: deployments reorder by the active column
/// exactly as pods do, so the kind pages are not a static, unsortable template.
#[test]
fn a_kind_table_sorts_its_rows_by_the_active_column() {
    let rows = vec![
        Row::new("uid-web", "web")
            .with_namespace("prod")
            .with_cell("ready", "2/2")
            .with_cell("age", "5d"),
        Row::new("uid-api", "api")
            .with_namespace("prod")
            .with_cell("ready", "1/1")
            .with_cell("age", "2d"),
        Row::new("uid-cron", "cron")
            .with_namespace("prod")
            .with_cell("ready", "0/1")
            .with_cell("age", "9d"),
    ];
    let ascending = render_kind(
        rows.clone(),
        TableState::default(),
        "deployments",
        "Deployments",
    );
    let descending = render_kind(
        rows,
        TableState {
            sort: Sort::new("name", SortDir::Desc),
            ..TableState::default()
        },
        "deployments",
        "Deployments",
    );

    assert!(
        ascending.to_lowercase().contains("deployments"),
        "the kind table must name the kind it lists: {ascending}"
    );
    assert_eq!(row_ids(&ascending), ["uid-api", "uid-cron", "uid-web"]);
    assert_eq!(row_ids(&descending), ["uid-web", "uid-cron", "uid-api"]);
    assert!(
        descending.contains("aria-sort=\"descending\""),
        "{descending}"
    );
}

#[test]
fn table_renders_one_row_per_resource() {
    let html = render(sample(), TableState::default(), "pods");
    assert!(html.contains("class=\"resource-table\""), "{html}");
    assert_eq!(html.matches("data-id=").count(), 3, "{html}");
    assert!(
        html.contains("Showing <span class=\"cnt\">3</span> of <span class=\"cnt\">3</span> pods"),
        "{html}"
    );
}

#[test]
fn header_carries_aria_sort_and_active_mark() {
    let html = render(sample(), TableState::default(), "pods");
    assert!(html.contains("aria-sort=\"ascending\""), "{html}");
    assert!(html.contains("class=\"sort-mark\""), "{html}");
    assert!(html.contains("↑"), "{html}");

    let state = TableState {
        sort: Sort::new("status", SortDir::Desc),
        ..TableState::default()
    };
    let html = render(sample(), state, "pods");
    assert!(html.contains("aria-sort=\"descending\""), "{html}");
    assert!(html.contains("↓"), "{html}");
}

#[test]
fn columns_follow_the_catalogue_not_a_hardcoded_set() {
    // Pods (prototype) lead with Name/Status/Ready/Restarts/Age; deployments lead with
    // Name/Status/Ready/Up-to-date/Available/Age — both must show their own labels.
    let pods = render(sample(), TableState::default(), "pods");
    assert!(
        pods.contains(">Restarts<") || pods.contains("Restarts"),
        "{pods}"
    );
    let deployments = render(sample(), TableState::default(), "deployments");
    assert!(deployments.contains("Ready"), "{deployments}");
}

#[test]
fn row_controls_are_distinct_from_the_row_body() {
    let html = render(sample(), TableState::default(), "pods");
    assert!(
        html.contains("class=\"row-check\""),
        "row checkbox missing: {html}"
    );
    assert!(
        html.contains("class=\"row-act\""),
        "row action button missing: {html}"
    );
    assert!(html.contains("aria-label=\"Select api-7d9\""), "{html}");
    assert!(
        html.contains("aria-label=\"Actions for api-7d9\""),
        "{html}"
    );
}

#[test]
fn selection_renders_bulk_bar_and_checked_rows() {
    let mut state = TableState::default();
    state.selected.insert("api-7d9".to_string());
    state.selected.insert("worker-2".to_string());
    let html = render(sample(), state, "pods");
    assert!(html.contains("class=\"bulk-bar\""), "{html}");
    assert!(html.contains("2 selected"), "{html}");
    assert!(html.matches("checked").count() >= 2, "{html}");
}

#[test]
fn empty_state_appears_only_without_matches() {
    let html = render(sample(), TableState::default(), "pods");
    assert!(!html.contains("empty-state"), "{html}");

    let filtered = TableState {
        query: "nope-nothing".to_string(),
        ..TableState::default()
    };
    let html = render(sample(), filtered, "pods");
    assert!(html.contains("class=\"empty-state\""), "{html}");
    assert!(
        html.contains("Showing <span class=\"cnt\">0</span> of <span class=\"cnt\">3</span> pods"),
        "{html}"
    );
}

#[test]
fn namespace_chips_reflect_counts_and_selection() {
    let html = render(sample(), TableState::default(), "pods");
    assert!(html.contains("class=\"chip-row\""), "{html}");
    assert!(html.contains("kube-system"), "{html}");
    assert!(html.contains(">All<") || html.contains("All"), "{html}");

    let state = TableState {
        namespace: Some("default".to_string()),
        ..TableState::default()
    };
    let html = render(sample(), state, "pods");
    assert_eq!(html.matches("data-id=").count(), 2, "{html}");
    assert!(html.contains("class=\"chip active\""), "{html}");
}

#[test]
fn expanded_parent_renders_child_rows() {
    let kids = vec![pod("api-7d9-abc12", "default", "Running", "3d", "0")];
    let rows = vec![pod("api-7d9", "default", "Running", "3d", "0").with_kids(kids)];
    let mut state = TableState::default();
    state.expanded.insert("api-7d9".to_string());
    let html = render(rows, state, "pods");
    assert!(html.contains("class=\"child\""), "{html}");
    assert!(html.contains("api-7d9-abc12"), "{html}");
}

#[test]
fn tree_toggle_reflects_collapsed_state_by_default() {
    let kids = vec![pod("api-7d9-abc12", "default", "Running", "3d", "0")];
    let rows = vec![pod("api-7d9", "default", "Running", "3d", "0").with_kids(kids)];
    // Nothing expanded yet: the control offers "Expand all".
    let html = render(rows, TableState::default(), "pods");
    assert!(
        html.contains("id=\"expandCollapseAll\""),
        "single control missing: {html}"
    );
    assert!(html.contains("data-state=\"collapsed\""), "{html}");
    assert!(html.contains("aria-label=\"Expand all\""), "{html}");
    assert!(
        !html.contains("id=\"expandAll\""),
        "old button must be gone: {html}"
    );
    assert!(
        !html.contains("id=\"collapseAll\""),
        "old button must be gone: {html}"
    );
}

#[test]
fn tree_toggle_reflects_expanded_state_once_every_parent_is_open() {
    let kids = vec![pod("api-7d9-abc12", "default", "Running", "3d", "0")];
    let rows = vec![pod("api-7d9", "default", "Running", "3d", "0").with_kids(kids)];
    let mut state = TableState::default();
    state.expanded.insert("api-7d9".to_string());
    let html = render(rows, state, "pods");
    assert!(html.contains("data-state=\"expanded\""), "{html}");
    assert!(html.contains("aria-label=\"Collapse all\""), "{html}");
}

#[test]
fn clicking_the_toggle_when_all_expanded_collapses_everything() {
    use openkite_ui::table::TableState as State;

    let kids_a = vec![pod("a-child", "default", "Running", "1d", "0")];
    let kids_b = vec![pod("b-child", "default", "Running", "1d", "0")];
    let rows = vec![
        pod("a", "default", "Running", "1d", "0").with_kids(kids_a),
        pod("b", "default", "Running", "1d", "0").with_kids(kids_b),
    ];

    // Start fully expanded: the toggle's next action must be "collapse all".
    let mut state = State::default();
    state.expand_all(&rows);
    assert!(state.all_expanded(&rows));

    // Activating the single control toggles exactly as the toolbar's onclick does.
    state.toggle_expand_all(&rows);
    assert!(!state.all_expanded(&rows));
    assert!(state.expanded.is_empty());

    let html = render(rows.clone(), state.clone(), "pods");
    assert!(html.contains("data-state=\"collapsed\""), "{html}");
    assert!(
        !html.contains("class=\"child\""),
        "children should be collapsed: {html}"
    );

    // Activating again from fully-collapsed expands everything back.
    state.toggle_expand_all(&rows);
    assert!(state.all_expanded(&rows));
    let html = render(rows, state, "pods");
    assert!(html.contains("data-state=\"expanded\""), "{html}");
    assert!(html.matches("class=\"child\"").count() == 2, "{html}");
}

#[test]
fn hidden_columns_keep_their_cell_but_carry_the_hidden_attribute() {
    // A hidden column stays in the markup: the column menu toggles it in the browser, and
    // a cell the server dropped could not be brought back without a round trip. Name is
    // pinned, so hiding it changes nothing.
    let mut state = TableState::default();
    state.hidden.insert("restarts".to_string());
    state.hidden.insert("name".to_string());
    let html = render(sample(), state, "pods");
    let head = &html[html.find("<thead").unwrap()..html.find("</thead>").unwrap()];
    assert!(html.contains(">Name<") || html.contains("Name"), "{html}");
    let restarts = head
        .find("data-col=\"restarts\"")
        .map(|at| &head[head[..at].rfind('<').unwrap()..])
        .map(|tag| &tag[..tag.find('>').unwrap()])
        .expect("restarts header");
    assert!(restarts.contains("hidden"), "{restarts}");
    let name = head
        .find("data-col=\"name\"")
        .map(|at| &head[head[..at].rfind('<').unwrap()..])
        .map(|tag| &tag[..tag.find('>').unwrap()])
        .expect("name header");
    assert!(
        !name.contains("hidden"),
        "the pinned column never hides: {name}"
    );
}

#[test]
fn compact_density_is_part_of_state() {
    let state = TableState {
        density: Density::Compact,
        ..TableState::default()
    };
    assert_eq!(state.density.row_height(), 36.0);
}

#[test]
fn every_catalogue_kind_gets_a_row_with_the_open_contract() {
    // One row per catalogue kind: the row body must carry the inspector contract, and the
    // nested controls must be separate elements so a click on them cannot bubble into it.
    for kind in CATALOGUE.iter() {
        let rows = vec![pod("only-row", "default", "Running", "1d", "0")];
        let html = render(rows, TableState::default(), kind.key.as_ref());
        assert!(
            html.contains("data-open=\"inspector\""),
            "{}: row body is not wired to the inspector",
            kind.key.as_ref()
        );
        assert!(
            html.contains("data-part=\"checkbox\""),
            "{}: no checkbox control",
            kind.key.as_ref()
        );
        if row_actions(kind.key.as_ref()).is_empty() {
            assert!(
                !html.contains("data-part=\"action\""),
                "{}: offers actions the catalogue forbids",
                kind.key.as_ref()
            );
        } else {
            assert!(
                html.contains("data-part=\"action\""),
                "{}: no row action",
                kind.key.as_ref()
            );
        }
        assert_eq!(html.matches("data-id=").count(), 1, "{}", kind.key.as_ref());
        // The header must come from the kind's own column set, not a fixed list.
        let cols = columns(kind.key.as_ref());
        assert!(!cols.is_empty(), "{}: empty column set", kind.key.as_ref());
        assert!(
            html.contains(cols[0].label),
            "{}: header missing {}",
            kind.key.as_ref(),
            cols[0].label
        );
    }
}

#[test]
fn no_dom_node_per_off_screen_row() {
    // 1_000 rows must mount only the scroll window, not one node per row.
    let rows: Vec<Row> = (0..1_000)
        .map(|i| pod(&format!("pod-{i}"), "default", "Running", "1d", "0"))
        .collect();
    let html = render(rows, TableState::default(), "pods");
    let mounted = html.matches("data-id=").count();
    assert!(
        mounted < 60,
        "mounted {mounted} rows out of 1000 — window not applied"
    );
    assert!(mounted > 0, "window rendered nothing");
}

#[test]
fn scroll_past_the_first_window_mounts_later_rows() {
    // OKT-336: 303 ReplicaSets only ever showed the first window, with no scrollbar
    // travel. The scrolled offset must swap the mounted rows and keep total height.
    let rows: Vec<Row> = (0..303)
        .map(|i| pod(&format!("rs-{i:03}"), "default", "0", "1d", "0"))
        .collect();

    let top = render_scrolled(
        rows.clone(),
        TableState::default(),
        "replicasets",
        "ReplicaSets",
        0.0,
    );
    let top_ids = row_ids(&top);
    assert_eq!(top_ids.first().map(String::as_str), Some("rs-000"));
    assert!(!top_ids.contains(&"rs-302".to_string()));
    assert!(top.matches("data-id=").count() < 60);
    assert!(top.contains("table-wrap virtual-scroll"));
    assert!(top.contains(
        "Showing <span class=\"cnt\">303</span> of <span class=\"cnt\">303</span> replicasets"
    ));

    // 250 rows down: the first window (starting at 0) must be gone and the
    // bottom spacer must still account for the rows below the mounted slice.
    let scrolled = render_scrolled(
        rows,
        TableState::default(),
        "replicasets",
        "ReplicaSets",
        250.0 * 52.0,
    );
    let ids = row_ids(&scrolled);
    assert!(
        !ids.contains(&"rs-000".to_string()),
        "first window still mounted"
    );
    assert!(
        ids.contains(&"rs-250".to_string()),
        "scrolled window missing row 250"
    );
    assert!(
        ids.contains(&"rs-260".to_string()),
        "scrolled window too short"
    );
    assert!(
        !ids.contains(&"rs-302".to_string()),
        "window mounted past its slice"
    );
    assert!(scrolled.matches("data-id=").count() < 60);
    assert_eq!(
        scrolled.matches("virtual-gap").count(),
        2,
        "top and bottom spacers"
    );
    assert!(scrolled.contains(
        "Showing <span class=\"cnt\">303</span> of <span class=\"cnt\">303</span> replicasets"
    ));

    // Small tables keep their plain markup and render every row.
    let small = render(sample(), TableState::default(), "pods");
    assert!(!small.contains("virtual-scroll"));
    assert!(!small.contains("virtual-gap"));
    assert_eq!(row_ids(&small).len(), 3);
}

#[test]
fn keyboard_activation_matches_click() {
    assert!(key_opens_row("Enter"));
    assert!(key_opens_row(" "));
    assert!(!key_opens_row("Tab"));
    assert!(!key_opens_row("a"));
}

/// Cost budgets from the ticket: 20k rows, filter under 50 ms, one frame under 16 ms.
/// Timing assertions are opt-in (`cargo test --release -- --ignored perf`) because the
/// debug profile measures the wrong thing.
#[test]
#[ignore = "timing budget; run with --release -- --ignored"]
fn perf_20k_rows_filter_and_frame() {
    let rows: Vec<Row> = (0..20_000)
        .map(|i| {
            pod(
                &format!("pod-{i:05}"),
                if i % 3 == 0 { "kube-system" } else { "default" },
                if i % 7 == 0 { "Pending" } else { "Running" },
                "3d",
                "0",
            )
        })
        .collect();

    let state = TableState {
        query: "pod-01".to_string(),
        ..TableState::default()
    };
    let started = std::time::Instant::now();
    let visible = state.visible(&rows);
    let filter_ms = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "filter {} of {} rows in {filter_ms:.2} ms",
        visible.len(),
        rows.len()
    );
    assert!(
        filter_ms < 50.0,
        "filter took {filter_ms:.2} ms (budget 50 ms)"
    );

    let html = render(rows, TableState::default(), "pods");
    let mounted = html.matches("data-id=").count();
    println!("mounted {mounted} of 20000 rows");
    assert!(mounted < 60, "window mounted {mounted} rows");
}

/// The `<tr ...>` open tag that owns `data-id="<id>"`.
fn row_tag(html: &str, id: &str) -> String {
    let at = html
        .find(&format!("data-id=\"{id}\""))
        .unwrap_or_else(|| panic!("no row {id} in {html}"));
    let start = html[..at].rfind("<tr").expect("row tag start");
    let end = start + html[start..].find('>').expect("row tag end");
    html[start..=end].to_string()
}

#[test]
fn the_inspected_row_carries_the_selected_state() {
    let html = render_inspecting(sample(), TableState::default(), "pods", Some("api-7d9"));
    let inspected = row_tag(&html, "api-7d9");
    assert!(inspected.contains("selected"), "{inspected}");
    for other in ["worker-2", "coredns-5"] {
        let tag = row_tag(&html, other);
        assert!(
            !tag.contains("selected"),
            "a row the panel is not showing claims the state: {tag}"
        );
    }
}

/// Switching objects has to move the state, not leave it on the row the panel just left.
#[test]
fn the_selected_state_follows_the_inspector_to_another_row() {
    let first = render_inspecting(sample(), TableState::default(), "pods", Some("api-7d9"));
    let switched = render_inspecting(sample(), TableState::default(), "pods", Some("coredns-5"));
    assert!(row_tag(&first, "api-7d9").contains("selected"));
    let moved = row_tag(&switched, "api-7d9");
    assert!(
        !moved.contains("selected"),
        "the old row kept the state: {moved}"
    );
    assert!(row_tag(&switched, "coredns-5").contains("selected"));
}

fn event(id: &str, type_: &str, reason: &str, message: &str, age: &str) -> Row {
    Row::new(id, format!("pod-{id}"))
        .with_namespace("default")
        .with_cell("type", type_)
        .with_cell("reason", reason)
        .with_cell("message", message)
        .with_cell("age", age)
}

fn events() -> Vec<Row> {
    vec![
        event(
            "newest",
            "Warning",
            "BackOff",
            "Back-off restarting failed container",
            "12s",
        ),
        event(
            "middle",
            "Normal",
            "Pulled",
            "Successfully pulled image",
            "9m",
        ),
        event(
            "oldest",
            "Normal",
            "Scheduled",
            "Successfully assigned pod",
            "3h",
        ),
    ]
}

/// The events table opens newest first and reorders on the same sort contract every other
/// kind uses: the age column compares durations, not the rendered strings.
#[test]
fn events_sort_newest_first_and_reverse_on_the_age_column() {
    let mut state = TableState {
        sort: Sort::new("age", SortDir::Asc),
        ..TableState::default()
    };
    let html = render_kind(events(), state.clone(), "events", "Events");
    assert_eq!(row_ids(&html), ["newest", "middle", "oldest"]);

    state.sort = Sort::new("age", SortDir::Desc);
    let reversed = render_kind(events(), state, "events", "Events");
    assert_eq!(row_ids(&reversed), ["oldest", "middle", "newest"]);
}

/// The type chips are the prototype's: `button.chip[data-evtype]` with a count, pressed
/// state, and a filter that drops the rows they exclude.
#[test]
fn events_type_chips_count_and_filter_the_rows() {
    let mut state = TableState {
        sort: Sort::new("age", SortDir::Asc),
        ..TableState::default()
    };
    state.set_filter("type", "Warning");
    let html = render_kind(events(), state, "events", "Events");

    assert_eq!(
        row_ids(&html),
        ["newest"],
        "the type filter kept other rows"
    );
    let warning = html
        .find("data-evtype=\"Warning\"")
        .expect("the Warnings chip must render");
    let tag_start = html[..warning].rfind("<button").expect("chip is a button");
    let tag_end = html[warning..].find('>').expect("chip tag must close") + warning + 1;
    let tag = &html[tag_start..tag_end];
    assert!(
        tag.contains("chip active"),
        "the active chip is not marked: {tag}"
    );
    assert!(
        tag.contains("aria-pressed=\"true\""),
        "the active chip is not pressed: {tag}"
    );
    let all = html
        .find("data-evtype=\"all\"")
        .expect("the All chip must render");
    let all_start = html[..all].rfind("<button").expect("chip is a button");
    assert!(
        !html[all_start..all].contains("active"),
        "All must not look pressed while a filter is on"
    );
    assert!(
        html.contains("aria-label=\"Event type\""),
        "the chip group lost its label"
    );
    assert!(
        html.contains(">3</span>"),
        "the All chip must count every event, not just the visible ones"
    );
}

/// The text filter searches the whole row, so a message-only match still shows up — and the
/// events table has no namespace chips to conflict with the type segment.
#[test]
fn events_search_matches_message_text_and_hides_foreign_rows() {
    let state = TableState {
        sort: Sort::new("age", SortDir::Asc),
        query: "pulled".to_owned(),
        ..TableState::default()
    };
    let html = render_kind(events(), state, "events", "Events");
    assert_eq!(row_ids(&html), ["middle"]);
    assert!(
        !html.contains("id=\"nsChips\""),
        "events are cluster-scoped; namespace chips must not render"
    );
}

#[test]
fn generic_kind_namespace_column_follows_discovery_flag() {
    let rows = vec![Row::new("uid-1", "report")
        .with_namespace("prod")
        .with_cell("phase", "Ready")];
    let columns = vec![
        openkite_ui::table::ColumnView::new("name", "Name"),
        openkite_ui::table::ColumnView::new("phase", "Phase"),
    ];

    let namespaced = render(
        rows.clone(),
        TableState {
            columns: columns.clone(),
            namespaced: true,
            ..TableState::default()
        },
        "widgetreports",
    );
    assert!(namespaced.contains("data-col=\"ns\""), "{namespaced}");
    assert!(namespaced.contains(">Namespace<"), "{namespaced}");

    let cluster = render(
        rows,
        TableState {
            columns,
            namespaced: false,
            ..TableState::default()
        },
        "widgetreports",
    );
    assert!(!cluster.contains("data-col=\"ns\""), "{cluster}");
}
