//! Definitions list page: CRD rows with a star toggle and a drill-down popup.
//!
//! The table is server-rendered and intentionally not hydrated as a table payload: the
//! inline `definitions_script` owns the star toggle, the right-side popup and the
//! sidebar filter. Keeping the body opaque through hydration means the script and the
//! hydrated shell never fight over the same rows.

use dioxus::prelude::*;
use openkite_ui::table::{ColumnView, Row};
use openkite_ui::{AppShell, CatalogueKind, Connection, Counts};

use crate::dock_live::{DockLive, DockTarget};

#[derive(Props, Clone, PartialEq)]
pub struct DefinitionsPageProps {
    pub rows: Vec<Row>,
    pub columns: Vec<ColumnView>,
    pub degraded: Option<String>,
    pub counts: Counts,
    pub kinds: Vec<CatalogueKind>,
    pub cluster: String,
    pub connection: Connection,
    pub active_path: String,
}

/// Columns to show after the name; falls back to the cell keys the rows actually carry.
fn display_columns(props: &DefinitionsPageProps) -> Vec<ColumnView> {
    let mut columns: Vec<ColumnView> = props
        .columns
        .iter()
        .filter(|column| {
            column.id != "name" && column.id != "ns" && column.id != "..." && column.id != "…"
        })
        .cloned()
        .collect();
    if columns.is_empty() {
        if let Some(first) = props.rows.first() {
            for key in first.cells.keys() {
                if key != "name" && key != "ns" && key != "..." && key != "…" {
                    let label = match key.as_str() {
                        "kind" => "Kind",
                        "group" => "Group",
                        "version" => "Version",
                        "scope" => "Scope",
                        "age" => "Age",
                        _ => key.as_str(),
                    };
                    columns.push(ColumnView::new(key.clone(), label));
                }
            }
        }
    }
    columns
}

#[allow(non_snake_case)]
pub fn DefinitionsPage(props: DefinitionsPageProps) -> Element {
    let columns = display_columns(&props);
    let subtitle = "Custom resource definitions registered with the API server.";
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
                div { class: "table-view definitions-view",
                    div { class: "page-head",
                        div {
                            div { class: "eyebrow", "Definitions" }
                            h1 { "Definitions" }
                            p { class: "page-sub", "{subtitle}" }
                        }
                    }
                    if let Some(reason) = props.degraded.clone() {
                        p { class: "page-note", "{reason}" }
                    }
                    div { class: "panel",
                        div { class: "table-wrap",
                            table { class: "resource-table", id: "definitions-table",
                                thead {
                                    tr {
                                        th { class: "col-star", "Star" }
                                        th { "Name" }
                                        for column in columns.iter() {
                                            th { key: "{column.id}", "{column.label}" }
                                        }
                                    }
                                }
                                tbody {
                                    for row in props.rows.iter() {
                                        tr {
                                            key: "{row.name}",
                                            tabindex: "0",
                                            "data-crd": "{row.name}",
                                            "data-open": "crd-popup",
                                            td { class: "col-star",
                                                button {
                                                    r#type: "button",
                                                    class: "star-toggle",
                                                    "data-star": "{row.name}",
                                                    "aria-pressed": "false",
                                                    "aria-label": "Star {row.name}",
                                                    title: "Star {row.name}",
                                                    span { class: "star-glyph", "☆" }
                                                }
                                            }
                                            td { "data-first": "", "data-col": "name",
                                                span { class: "cell-value row-first",
                                                    span { class: "resource-name",
                                                        svg { class: "icon", use { href: "#i-projects" } }
                                                        "{row.name}"
                                                    }
                                                }
                                            }
                                            for column in columns.iter() {
                                                td { key: "{column.id}", "data-col": "{column.id}",
                                                    span { class: "cell-value", "{row.cell(&column.id)}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}
