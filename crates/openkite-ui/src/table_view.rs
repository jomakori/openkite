//! Table surface: toolbar, sortable header, virtualised body, bulk bar and footer.
//!
//! Markup mirrors the console prototype's `resource-table` markup and class names, so the
//! reference stylesheet applies without overrides. Interaction rules live in
//! [`crate::table`]; this module only wires them to markup.

use dioxus::prelude::*;

use crate::access::{DeniedPanel, Permissions};
use crate::chart::Sparkline;
use crate::metrics::Threshold;
use crate::namespace_filter::{namespace_filter, set_namespace_filter};

use crate::menu::PopupMenu;
use crate::nav::icon_for;
use crate::table::{
    effect_for, health_dots, key_opens_row, pill_class, severity_dot, severity_tone,
    virtual_window, Row, RowEffect, RowPart, Sort, TableState,
};

/// Rows above this count render through a virtual window instead of all at once.
const VIRTUAL_THRESHOLD: usize = 200;
/// Viewport height assumed when the parent owns the real scroll geometry.
const VIEWPORT_PX: f64 = 640.0;

#[derive(Props, Clone, PartialEq, Debug, Default)]
pub struct ResourceTableProps {
    /// Catalogue kind, used to look up the column set and the row icon.
    pub kind: String,
    /// Plural label shown in the filter placeholder and the row-count line.
    pub label: String,
    pub rows: Vec<Row>,
    pub state: TableState,
    /// Namespaces with row counts, for the chip row. Empty hides the row, as the
    /// prototype does for kinds that are not namespaced in practice.
    pub namespaces: Vec<(String, usize)>,
    /// Id of the row the inspector is showing. That row carries the `selected` class so the
    /// table tells the reader which object the panel belongs to, including after a switch.
    #[props(default)]
    pub inspected: Option<String>,
    /// Emitted when a row body is clicked or activated from the keyboard.
    pub on_open: EventHandler<String>,
    /// Emitted with the complete next state after any interaction.
    pub on_state: EventHandler<TableState>,
    /// Current body scroll offset in pixels; owned by the parent so this stays hook-free.
    pub scroll_top: f64,
    /// Emitted when the body scrolls.
    pub on_scroll: EventHandler<f64>,
    /// What the identity may do to this resource; a denied list replaces the table
    /// with the reason, and a denied delete removes the bulk action.
    #[props(default)]
    pub permissions: Permissions,
    /// Bands a trend reading is marked against. Defaults to the reference gauges' 70/85.
    #[props(default)]
    pub threshold: Threshold,
    /// Page path the namespace chips point at, so each chip is a real link the console
    /// script can turn into a server round-trip. Empty keeps the chips button-only.
    #[props(default)]
    pub path: String,
    /// Cluster label named by the empty state when no namespace is selected.
    #[props(default)]
    pub scope: String,
}

/// Empty-state line: events name their aggregation window, every other kind points at the
/// filters. A filtered events table is empty for the same reason as any other kind.
fn empty_hint(kind: &str, query: &str) -> &'static str {
    if kind == "events" && query.is_empty() {
        "No events in the last 15 minutes."
    } else {
        "No resources match the current filters."
    }
}

/// The shared namespace selection after clicking a row's namespace cell.
///
/// Clicking the namespace already applied clears the filter; clicking any other one focuses it.
/// Empty cell text never becomes a filter (cluster-scoped rows leave the cell blank).
fn toggled_namespace_filter(current: Option<&str>, clicked: &str) -> Option<String> {
    if clicked.is_empty() || current == Some(clicked) {
        None
    } else {
        Some(clicked.to_string())
    }
}

fn toggle_namespace_filter(clicked: &str) {
    let current = namespace_filter();
    set_namespace_filter(toggled_namespace_filter(current.as_deref(), clicked));
}

/// Chip that names the filter an overview attention tile carried. Dismissing
/// it clears every value filter, including the event-type segment.
fn clear_filter_chip(label: String, state: TableState, emit: EventHandler<TableState>) -> Element {
    let aria = format!("Clear filter: {label}");
    rsx! {
        button {
            r#type: "button",
            class: "chip active flt",
            "data-flt": "clear",
            "aria-label": "{aria}",
            onclick: move |_| {
                let mut next = state.clone();
                next.clear_filters();
                emit.call(next);
            },
            "{label}"
            span { class: "chip-x", "aria-hidden": "true", "×" }
        }
    }
}

/// Direction glyph for a column, empty when it is not the active sort column.
pub fn sort_mark(sort: &Sort, column: &str) -> &'static str {
    if sort.column == column {
        sort.dir.mark()
    } else {
        ""
    }
}

/// Body cell for a column: the prototype renders kind-specific cells rather than raw text.
fn cell_body(row: &Row, column: &str, threshold: Threshold) -> Element {
    let value = row.cell(column);
    match column {
        "trend" => rsx! {
            Sparkline {
                series: row.trend.clone().unwrap_or_default(),
                threshold,
                label: "Trend",
            }
        },
        "ns" => {
            let active = namespace_filter().as_deref() == Some(value);
            let title = if active {
                format!("Clear the namespace filter for {value}")
            } else {
                format!("Filter everything by namespace {value}")
            };
            let next = value.to_string();
            rsx! {
                span { class: "cell-value",
                    span { class: "namespace",
                        button {
                            r#type: "button",
                            class: if active { "ns-link active" } else { "ns-link" },
                            "data-ns-filter": "{value}",
                            "data-part": "ns-link",
                            "aria-pressed": if active { "true" } else { "false" },
                            "aria-label": "{title}",
                            title: "{title}",
                            onclick: move |event| {
                                // The row opens the inspector on click; the namespace control only
                                // changes the shared filter and must not navigate.
                                event.stop_propagation();
                                toggle_namespace_filter(&next);
                            },
                            onkeydown: move |event| {
                                // Enter/Space activate the button; stop the row's key handler from
                                // also treating them as a row-open gesture. Tab still moves on.
                                let activates = match event.key() {
                                    Key::Enter => true,
                                    Key::Character(ref text) => key_opens_row(text),
                                    _ => false,
                                };
                                if activates {
                                    event.stop_propagation();
                                }
                            },
                            "{value}"
                        }
                    }
                }
            }
        }
        "health" => rsx! {
            span { class: "cell-value",
                span { class: "health-dots",
                    for ok in health_dots(row.cell("ready")) {
                        span { class: if ok { "dot ok" } else { "dot warn" } }
                    }
                }
            }
        },
        "restarts" => rsx! {
            span { class: "cell-value", span { class: "restarts", "{value}" } }
        },
        "ctrl" | "controller" => rsx! {
            span { class: "cell-value", span { class: "controller", "{value}" } }
        },
        "node" => rsx! {
            span { class: "cell-value", span { class: "node", "{value}" } }
        },
        "qos" | "age" => rsx! {
            span { class: "cell-value", span { class: "qos", "{value}" } }
        },
        "status" => rsx! {
            span { class: "cell-value",
                span { class: "pill {pill_class(value)}",
                    span { class: "dot {pill_class(value)}" }
                    "{value}"
                }
            }
        },
        // The prototype flags one column per kind as `pill`-styled, and for `events`
        // that column is `type`, whose only values are severities. Every other kind's
        // `type` cell (a service's `ClusterIP`, say) is plain mono text there, so the
        // severity vocabulary is what decides the pill here.
        "type" if value == "Warning" || value == "Normal" => rsx! {
            span { class: "cell-value",
                span { class: "pill {severity_tone(value)}",
                    span { class: "dot {severity_dot(severity_tone(value))}" }
                    "{value}"
                }
            }
        },
        "type" => rsx! {
            span { class: "cell-value", span { class: "qos", "{value}" } }
        },
        _ => rsx! {
            span { class: "cell-value", "{value}" }
        },
    }
}

#[allow(non_snake_case)]
pub fn ResourceTable(props: ResourceTableProps) -> Element {
    let state = props.state.clone();
    let visible: Vec<Row> = state.visible(&props.rows).into_iter().cloned().collect();
    let total = props.rows.len();
    // A trend column appears only when the rows actually carry readings, so a cluster
    // without metrics-server shows no empty column. Hidden columns stay in the markup
    // behind `hidden`: the column menu toggles them in the browser, and a cell the
    // server dropped could never come back without a round trip.
    let measured = props.rows.iter().any(|row| row.trend.is_some());
    let cols = state.menu_columns(&props.kind, measured);
    let pinned = state.pinned(&props.kind);
    let height = state.density.row_height();
    let icon = icon_for(&props.kind);
    let on_scroll = props.on_scroll;

    // Off-screen rows are never mounted: only the scroll window exists in the DOM.
    // The wrapper is the scroll container; spacer rows keep it as tall as every
    // visible row so its scrollbar can travel past the first window.
    let virtualised = visible.len() > VIRTUAL_THRESHOLD;
    let window = if virtualised {
        virtual_window(visible.len(), props.scroll_top, VIEWPORT_PX, height)
    } else {
        0..visible.len()
    };
    let rendered: Vec<Row> = visible[window.clone()].to_vec();
    let gap_top = if virtualised {
        window.start as f64 * height
    } else {
        0.0
    };
    let gap_bottom = if virtualised {
        (visible.len() - window.end) as f64 * height
    } else {
        0.0
    };
    let gap_span = cols.len() + 2;
    let wrap_class = if virtualised {
        "table-wrap virtual-scroll"
    } else {
        "table-wrap"
    };

    let selected_count = state.selected.len();
    let selectable: Vec<Row> = visible.clone();
    let all_rows: Vec<Row> = props.rows.clone();
    let emit = props.on_state;
    let open = props.on_open;
    let all_checked = {
        let refs: Vec<&Row> = visible.iter().collect();
        state.all_selected(&refs)
    };
    let lower_label = props.label.to_lowercase();
    let delete_available = crate::table::row_actions(&props.kind).contains(&"delete");
    // The column picker lists every column of the kind, in the view's order, so the
    // menu can restore an order the table itself no longer shows.
    let menu_kind = props.kind.clone();
    let menu_cols = cols.clone();
    let columns_customised = state.columns_customised(&menu_kind);

    if !props.permissions.can_list() {
        let reason = props.permissions.list_denial().map(str::to_owned);
        return rsx! {
            DeniedPanel { resource: props.label.clone(), reason }
        };
    }
    let all_expanded = state.all_expanded(&all_rows);
    let (tree_state, tree_icon, tree_label) = if all_expanded {
        ("expanded", "#i-collapse-all", "Collapse all")
    } else {
        ("collapsed", "#i-expand-all", "Expand all")
    };

    rsx! {
        // The prototype's event-type segment: `span.seg > button.chip[data-evtype]` with a
        // count span and `aria-pressed`, replacing the namespace chips for `/events`.
        if props.kind == "events" {
            {
                let count_of = |want: Option<&str>| props.rows.iter().filter(|row| {
                    want.is_none_or(|w| row.cell("type").eq_ignore_ascii_case(w))
                }).count();
                let chips = [
                    ("all", "All", None),
                    ("Warning", "Warnings", Some("Warning")),
                    ("Normal", "Normal", Some("Normal")),
                ];
                rsx! {
                    div { class: "chip-row",
                        span { class: "seg", role: "group", "aria-label": "Event type",
                            for (value, label, want) in chips.iter().copied() {
                                button {
                                    class: if state.filter("type") == want { "chip active" } else { "chip" },
                                    r#type: "button",
                                    "data-evtype": value,
                                    "aria-pressed": if state.filter("type") == want { "true" } else { "false" },
                                    onclick: {
                                        let st = state.clone();
                                        move |_| {
                                            let mut next = st.clone();
                                            next.set_filter("type", if value == "all" { "" } else { value });
                                            next.page = 0;
                                            emit.call(next);
                                        }
                                    },
                                    "{label}"
                                    span { class: "cnt", "{count_of(want)}" }
                                }
                            }
                        }
                        if let Some(label) = state.filter_label.clone() {
                            {clear_filter_chip(label, state.clone(), emit)}
                        }
                    }
                }
            }
        }
        // Events are cluster-scoped: their filter row is the event-type segment above, so
        // the namespace chips would be a second, always-All group.
        if props.kind != "events" {
            div { class: "chip-row", id: "nsChips", role: "group", "aria-label": "Namespace filter",
                hidden: props.namespaces.is_empty() && state.filter_label.is_none(),
                button {
                    class: if state.namespace.is_none() { "chip active" } else { "chip" },
                    r#type: "button",
                    "data-part": "ns-all",
                    "aria-pressed": if state.namespace.is_none() { "true" } else { "false" },
                    onclick: {
                        let st = state.clone();
                        move |_| {
                            let mut next = st.clone();
                            next.namespace = None;
                            next.page = 0;
                            emit.call(next);
                        }
                    },
                    "All"
                    span { class: "chip-count", "{total}" }
                }
                for (ns, count) in props.namespaces.iter().cloned() {
                    button {
                        class: if state.namespace.as_deref() == Some(ns.as_str()) { "chip active" } else { "chip" },
                        r#type: "button",
                        "data-part": "ns-chip",
                        "aria-pressed": if state.namespace.as_deref() == Some(ns.as_str()) { "true" } else { "false" },
                        onclick: {
                            let ns = ns.clone();
                            let st = state.clone();
                            move |_| {
                                let mut next = st.clone();
                                next.namespace = Some(ns.clone());
                                next.page = 0;
                                emit.call(next);
                            }
                        },
                        "{ns}"
                        span { class: "chip-count", "{count}" }
                    }
                }
                if let Some(label) = state.filter_label.clone() {
                    {clear_filter_chip(label, state.clone(), emit)}
                }
        }
        }

        if selected_count > 0 {
            div { class: "bulk-bar", "data-od-id": "bulk-bar",
                span { id: "bulkCount", "{selected_count} selected" }
                button {
                    class: "icon-btn x-clear",
                    r#type: "button",
                    "aria-label": "Clear selection",
                    title: "Clear selection",
                    onclick: {
                        let st = state.clone();
                        move |_| {
                            let mut next = st.clone();
                            next.clear_selection();
                            emit.call(next);
                        }
                    },
                    svg { class: "icon", use { href: "#i-close" } }
                }
                if props.permissions.can_delete() && delete_available {
                    // The wire action script owns the confirm dialog; this attribute is
                    // how the bulk bar opens it for the checked rows.
                    button { class: "btn btn-danger", r#type: "button", "data-bulk-delete": "true",
                        svg { class: "icon", use { href: "#i-trash" } }
                        "Delete"
                    }
                }
            }
        }

        div { class: "panel", "data-od-id": "pod-table-panel",
            div { class: "panel-tools", "data-od-id": "list-filter-bar",
                label { class: "search-field list-search",
                    svg { class: "icon", use { href: "#i-search" } }
                    input {
                        r#type: "search",
                        placeholder: "Filter {lower_label}…",
                        id: "podSearch",
                        "aria-label": "Filter list",
                        autocomplete: "off",
                        value: "{state.query}",
                        oninput: {
                            let st = state.clone();
                            move |event| {
                                let mut next = st.clone();
                                next.query = event.value();
                                next.page = 0;
                                emit.call(next);
                            }
                        },
                    }
                    span { class: "fl-badge", id: "flBadge", "aria-live": "polite",
                        span { class: "all-badge", "All " span { class: "cnt", "{state.visible(&props.rows).len()}" } }
                    }
                    button {
                        r#type: "button",
                        class: "fl-x",
                        id: "flClear",
                        "aria-label": "Clear filter",
                        hidden: state.query.is_empty(),
                        onclick: {
                            let st = state.clone();
                            move |_| {
                                let mut next = st.clone();
                                next.query.clear();
                                next.page = 0;
                                emit.call(next);
                            }
                        },
                        svg { class: "icon", use { href: "#i-close" } }
                    }
                }
                PopupMenu {
                    id: "colMenu",
                    label: "Columns",
                    trigger: "colBtn",
                    open: false,
                    class: "col-menu",
                    trigger_class: "icon-btn col-btn",
                    trigger_title: "Columns",
                    trigger_icon: "#i-treegrid",
                    trigger_od_id: "column-picker",
                    div { class: "col-menu-head",
                        b { class: "col-title", "Columns" }
                        button {
                            r#type: "button",
                            class: "col-reset",
                            "data-col-reset": "",
                            disabled: !columns_customised,
                            "Reset"
                        }
                    }
                    div { class: "col-list nsm-list",
                        role: "group",
                        "aria-label": "Table columns, in display order",
                        "data-col-list": "",
                        for (index, col) in menu_cols.iter().enumerate() {
                            div { class: "col-row", "data-col-row": "{col.id}",
                                span { class: "col-move",
                                    button {
                                        r#type: "button",
                                        class: "icon-btn",
                                        "data-col-move": "-1",
                                        "aria-label": "Move {col.label} up",
                                        disabled: index == 0,
                                        svg { class: "icon", "aria-hidden": "true", use { href: "#i-chevron" } }
                                    }
                                    button {
                                        r#type: "button",
                                        class: "icon-btn",
                                        "data-col-move": "1",
                                        "aria-label": "Move {col.label} down",
                                        disabled: index + 1 == menu_cols.len(),
                                        svg { class: "icon", "aria-hidden": "true", use { href: "#i-chevron" } }
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "rm-item nf-item",
                                    role: "menuitemcheckbox",
                                    "aria-checked": if state.hidden.contains(&col.id) { "false" } else { "true" },
                                    "data-col": "{col.id}",
                                    disabled: !state.can_hide(&menu_kind, &col.id),
                                    span { class: "nf-box", "aria-hidden": "true" }
                                    span { class: "rm-text", "{col.label}" }
                                }
                            }
                        }
                    }
                }
                div { class: "tree-bar", id: "treeBar", role: "group", "aria-label": "Expand or collapse all rows",
                    button {
                        class: "icon-btn",
                        id: "expandCollapseAll",
                        r#type: "button",
                        "aria-label": "{tree_label}",
                        title: "{tree_label}",
                        "data-state": "{tree_state}",
                        onclick: {
                            let st = state.clone();
                            let rows = all_rows.clone();
                            move |_| {
                                let mut next = st.clone();
                                next.toggle_expand_all(&rows);
                                emit.call(next);
                            }
                        },
                        svg { class: "icon", use { href: "{tree_icon}" } }
                    }
                }
            }

            div { class: "{wrap_class}",
                onscroll: move |event| {
                    on_scroll.call(event.data().scroll_top());
                },
                table { class: "resource-table", id: "wlTable", "data-col-table": "{props.kind}",
                    thead {
                        tr { id: "wlHead",
                            th { class: "col-check",
                                input {
                                    r#type: "checkbox",
                                    id: "selAll",
                                    "aria-label": "Select all",
                                    "data-part": "select-all",
                                    checked: all_checked,
                                    onchange: {
                                        let st = state.clone();
                                        let rows = selectable.clone();
                                        move |_| {
                                            let refs: Vec<&Row> = rows.iter().collect();
                                            let mut next = st.clone();
                                            if st.all_selected(&refs) {
                                                next.clear_selection();
                                            } else {
                                                next.select_all(&refs);
                                            }
                                            emit.call(next);
                                        }
                                    },
                                }
                            }
                            for col in cols.iter() {
                                th { "aria-sort": if state.sort.column == col.id { state.sort.dir.aria() } else { "none" },
                                    "data-col": "{col.id}",
                                    "data-col-label": "{col.label}",
                                    hidden: col.id != pinned && state.hidden.contains(&col.id),
                                    button {
                                        class: "th-sort",
                                        r#type: "button",
                                        "data-sort": "{col.id}",
                                        onclick: {
                                            let id = col.id.clone();
                                            let st = state.clone();
                                            move |_| {
                                                let mut next = st.clone();
                                                next.sort = st.sort.clicked(&id);
                                                emit.call(next);
                                            }
                                        },
                                        "{col.label}"
                                        span { class: "sort-mark", "{sort_mark(&state.sort, &col.id)}" }
                                    }
                                }
                            }
                            th { class: "col-act", span { class: "sr-only", "Actions" } }
                        }
                    }
                    tbody {
                        id: "podRows",
                        if gap_top > 0.0 {
                            tr { class: "virtual-gap", "aria-hidden": "true",
                                td { colspan: "{gap_span}", style: "height:{gap_top}px" }
                            }
                        }
                        for row in rendered.iter().cloned() {
                            RowView {
                                cols: cols.iter().skip(1).map(|col| (col.id.clone(), col.label.clone())).collect::<Vec<_>>(),
                                first_label: cols.first().map(|col| col.label.clone()).unwrap_or_else(|| "Name".to_string()),
                                first_id: cols.first().map(|col| col.id.clone()).unwrap_or_else(|| "name".to_string()),
                                icon: icon.to_string(),
                                row: row.clone(),
                                state: state.clone(),
                                inspected: props.inspected.clone(),
                                on_open: open,
                                on_state: emit,
                                threshold: props.threshold,
                                kind: props.kind.clone(),
                            }
                        }
                        if gap_bottom > 0.0 {
                            tr { class: "virtual-gap", "aria-hidden": "true",
                                td { colspan: "{gap_span}", style: "height:{gap_bottom}px" }
                            }
                        }
                    }
                }
            }

            div { class: "row-menu", id: "rowMenu", role: "menu", hidden: true }
            div { class: "dlg-scrim", id: "dlgScrim", hidden: true,
                div { class: "dlg", role: "dialog", "aria-modal": "true", "aria-labelledby": "dlgTitle",
                    h3 { id: "dlgTitle" }
                    div { class: "dlg-body", id: "dlgBody" }
                    div { class: "dlg-actions",
                        button { class: "btn btn-secondary", r#type: "button", id: "dlgCancel", "Cancel" }
                        button { class: "btn btn-primary", r#type: "button", id: "dlgOk", "Confirm" }
                    }
                }
            }

            if visible.is_empty() {
                // Events name their aggregation window, as the static page did; every other
                // kind points at the filters instead.
                div { class: "empty-state", id: "wlEmpty", "{empty_hint(&props.kind, &state.query)}" }
            }

            div { class: "panel-footer",
                span { id: "rowCount",
                    "Showing " span { class: "cnt", "{visible.len()}" } " of "
                    span { class: "cnt", "{total}" } " {lower_label}"
                }
                span { class: "footer-hint", "Select a row for details · ⋮ for actions" }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq, Debug)]
pub struct RowViewProps {
    pub row: Row,
    pub first_label: String,
    pub first_id: String,
    pub cols: Vec<(String, String)>,
    pub icon: String,
    pub state: TableState,
    pub on_open: EventHandler<String>,
    pub on_state: EventHandler<TableState>,
    #[props(default)]
    pub threshold: Threshold,
    /// Catalogue kind, so a row's action menu can decide what it may target.
    #[props(default)]
    pub kind: String,
    /// Set when the inspector is showing this row; the row keeps the `selected` state.
    #[props(default)]
    pub inspected: Option<String>,
}

#[allow(non_snake_case)]
fn RowView(props: RowViewProps) -> Element {
    let threshold = props.threshold;
    let row = props.row.clone();
    let state = props.state.clone();
    let selected = state.selected.contains(&row.id);
    let expanded = state.expanded.contains(&row.id);
    let inspected = props.inspected.as_deref() == Some(row.id.as_str());
    let has_kids = !row.kids.is_empty();
    let on_open = props.on_open;
    let emit = props.on_state;

    let mut class = String::new();
    if expanded {
        class.push_str("parent-open ");
    }
    if selected {
        class.push_str("checked ");
    }
    // The row the panel is showing keeps the prototype's `selected` state, and styles
    // from `.resource-table tbody tr.selected` — it has to follow the inspector on a switch.
    if inspected {
        class.push_str("selected");
    }

    let row_for_click = row.clone();
    let row_for_key = row.clone();
    let row_for_check = row.clone();
    let state_for_check = state.clone();
    let row_for_tree = row.clone();
    let state_for_tree = state.clone();
    let drill = row.cells.get("drill").cloned().unwrap_or_default();
    let orb = row.cells.get("orb").cloned().unwrap_or_default();
    let icon = format!("#i-{}", props.icon);
    let name = row.name.clone();
    // What the search sheet dispatches on: the row's own identity, not its position.
    let row_namespace = row.namespace.clone().unwrap_or_default();
    let menu_plural = props.kind.clone();
    let menu_namespace = row.namespace.clone().unwrap_or_default();
    let menu_node = crate::table::verb_menu_node(&props.kind, &row).to_string();
    let menu_name = row.name.clone();
    let has_actions = !crate::table::row_actions(&props.kind).is_empty();
    let row_status = row.cell("status").to_owned();
    // The dock runs commands in the row the inspector is showing, so the pods table is the one
    // that hands it a target; every other table leaves the dock on the page's own context.
    let target_row = (menu_plural == "pods").then(|| crate::dock_target::SelectedRow {
        namespace: menu_namespace.clone(),
        name: menu_name.clone(),
    });
    let target_for_click = target_row.clone();
    let target_for_key = target_row;

    rsx! {
        tr {
            tabindex: "0",
            "data-id": "{row.id}",
            "data-name": "{name}",
            "data-namespace": "{row_namespace}",
            "data-open": "inspector",
            class: "{class}",
            onclick: move |_| {
                if let Some(target) = target_for_click.clone() {
                    crate::dock_target::SELECTED_ROW.signal().set(Some(target));
                }
                if let RowEffect::OpenInspector = effect_for(RowPart::Body) {
                    on_open.call(row_for_click.id.clone());
                }
            },
            onkeydown: move |event: KeyboardEvent| {
                let opens = match event.key() {
                    Key::Enter => true,
                    Key::Character(ref text) => key_opens_row(text),
                    _ => false,
                };
                if opens {
                    event.prevent_default();
                    if let Some(target) = target_for_key.clone() {
                        crate::dock_target::SELECTED_ROW.signal().set(Some(target));
                    }
                    if let RowEffect::OpenInspector = effect_for(RowPart::Body) {
                        on_open.call(row_for_key.id.clone());
                    }
                }
            },
            td { class: "col-check", "data-label": "Select",
                input {
                    r#type: "checkbox",
                    class: "row-check",
                    "data-part": "checkbox",
                    "aria-label": "Select {name}",
                    checked: selected,
                    onclick: move |event| {
                        event.stop_propagation();
                        if let RowEffect::ToggleSelection = effect_for(RowPart::Checkbox) {
                            let mut next = state_for_check.clone();
                            next.toggle_selected(&row_for_check.id);
                            emit.call(next);
                        }
                    },
                }
            }
            td { "data-label": "{props.first_label}", "data-first": "", "data-col": "{props.first_id}",
                span { class: "cell-value row-first",
                    if has_kids {
                        button {
                            r#type: "button",
                            class: "tree-toggle",
                            "data-ptoggle": "{row.id}",
                            "data-part": "tree-toggle",
                            "aria-expanded": if expanded { "true" } else { "false" },
                            "aria-label": if expanded { "Collapse {name}" } else { "Expand {name}" },
                            onclick: move |event| {
                                event.stop_propagation();
                                if let RowEffect::Ignore = effect_for(RowPart::TreeToggle) {
                                    let mut next = state_for_tree.clone();
                                    next.toggle_expanded(&row_for_tree.id);
                                    emit.call(next);
                                }
                            },
                            svg { class: "icon", use { href: "#i-chevron" } }
                        }
                    }
                    span { class: "resource-name",
                        svg { class: "icon", use { href: "{icon}" } }
                        "{row.name}"
                    }
                    if !drill.is_empty() {
                        a {
                            class: "drill",
                            href: "{drill}",
                            "data-part": "drill",
                            "aria-label": "Open {name}",
                            onclick: move |event| {
                                event.stop_propagation();
                            },
                            svg { class: "icon", use { href: "#i-arrow-up-right" } }
                        }
                    }
                }
            }
            for col in props.cols.iter() {
                td {
                    "data-label": "{col.1}",
                    "data-col": "{col.0}",
                    hidden: props.state.hidden.contains(&col.0),
                    {cell_body(&row, &col.0, threshold)}
                }
            }
            td { class: "col-act", "data-label": "Actions",
                if !orb.is_empty() {
                    button {
                        r#type: "button",
                        class: "orb-count",
                        "data-part": "orb",
                        "aria-label": "{orb} related resources",
                        onclick: move |event| {
                            event.stop_propagation();
                        },
                        "{orb}"
                    }
                }
                if has_actions {
                    button {
                        r#type: "button",
                        class: "row-act",
                        "data-row-kebab": "true",
                        "data-part": "action",
                        "data-verb-menu": "true",
                        "data-plural": "{menu_plural}",
                        "data-namespace": "{menu_namespace}",
                        "data-name": "{menu_name}",
                        "data-node": "{menu_node}",
                        "data-row-status": "{row_status}",
                        "aria-label": "Actions for {name}",
                        "aria-haspopup": "menu",
                        "aria-expanded": "false",
                        onclick: move |event| {
                            event.stop_propagation();
                        },
                        svg { class: "icon", use { href: "#i-kebab" } }
                    }
                }
            }
        }
        if expanded {
            for kid in row.kids.iter().cloned() {
                tr { class: "child", tabindex: "0", "data-key": "{kid.id}",
                    td { class: "col-check" }
                    td { "data-label": "{props.first_label}", "data-first": "", "data-col": "{props.first_id}",
                        span { class: "cell-value row-first",
                            span { class: "resource-name",
                                svg { class: "icon", use { href: "{icon}" } }
                                "{kid.name}"
                            }
                        }
                    }
                    for col in props.cols.iter() {
                        td { "data-label": "{col.1}", {cell_body(&kid, &col.0, threshold)} }
                    }
                    td { class: "col-act" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::toggled_namespace_filter;

    #[test]
    fn namespace_cell_click_sets_and_clears_the_shared_filter() {
        assert_eq!(
            toggled_namespace_filter(None, "prod"),
            Some("prod".to_string()),
            "a click with no filter selects that namespace"
        );
        assert_eq!(
            toggled_namespace_filter(Some("prod"), "prod"),
            None,
            "clicking the active namespace again clears it"
        );
        assert_eq!(
            toggled_namespace_filter(Some("prod"), "staging"),
            Some("staging".to_string()),
            "clicking another namespace switches the filter"
        );
        assert_eq!(
            toggled_namespace_filter(Some("prod"), ""),
            None,
            "an empty namespace cell never installs an empty filter"
        );
    }
}
