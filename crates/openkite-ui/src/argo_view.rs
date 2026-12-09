//! Markup for the Argo CD applications grid and its managed-resources drilldown.
//!
//! Both surfaces are pure projections of [`crate::argo::ArgoApplication`]: the grid is a
//! table per project, the drilldown a key/value block plus the resource table. Nothing here
//! names a kind or calls Argo CD — the web layer resolves the objects through discovery.

use dioxus::prelude::*;

use crate::argo::{ArgoApplication, ProjectGroup};
use crate::table::{severity_dot, severity_tone};

#[derive(Props, Clone, PartialEq)]
pub struct ArgoApplicationsProps {
    /// Applications grouped by project, already sorted by project then name.
    pub groups: Vec<ProjectGroup>,
}

/// The applications grid: one section per Argo CD project, one row per application.
#[allow(non_snake_case)]
pub fn ArgoApplications(props: ArgoApplicationsProps) -> Element {
    rsx! {
        div {
            if props.groups.is_empty() {
                div { class: "empty-state", "data-empty": "applications",
                    h2 { "No applications" }
                    p { class: "muted-note",
                        "This cluster serves no Application objects, so there is nothing to sync."
                    }
                }
            }
            for group in props.groups.iter().cloned() {
                section { class: "argo-group panel", "data-project": "{group.project}",
                    header { class: "argo-group-head",
                        h2 { class: "argo-name", "{group.project}" }
                        span { class: "badges muted-note",
                            if group.applications.len() == 1 {
                                "1 application"
                            } else {
                                "{group.applications.len()} applications"
                            }
                        }
                    }
                    div { class: "table-wrap",
                        table { class: "resource-table", "data-col-table": "applications",
                            thead {
                                tr {
                                    th { "data-col": "name", "data-col-label": "Name", "Name" }
                                    th { "data-col": "ns", "data-col-label": "Namespace", "Namespace" }
                                    th { "data-col": "project", "data-col-label": "Project", "Project" }
                                    th { "data-col": "sync", "data-col-label": "Sync", "Sync" }
                                    th { "data-col": "health", "data-col-label": "Health", "Health" }
                                    th { "data-col": "repo", "data-col-label": "Repository", "Repository" }
                                    th { "data-col": "age", "data-col-label": "Age", "Age" }
                                }
                            }
                            tbody {
                                for app in group.applications.iter().cloned() {
                                    tr {
                                        tabindex: "0",
                                        "data-id": "argo/{app.name}",
                                        "data-attention": "{attention(app.attention)}",
                                        td { "data-label": "Name", "data-first": "", "data-col": "name",
                                            span { class: "cell-value row-first",
                                                a {
                                                    class: "resource-name",
                                                    href: "/argocd/applications/{app.name}",
                                                    "{app.name}"
                                                }
                                            }
                                        }
                                        td { "data-label": "Namespace", "data-col": "ns",
                                            span { class: "cell-value",
                                                span { class: "namespace", "{app.namespace}" }
                                            }
                                        }
                                        td { "data-label": "Project", "data-col": "project",
                                            span { class: "cell-value", "{app.project}" }
                                        }
                                        td { "data-label": "Sync", "data-col": "sync",
                                            span { class: "cell-value", StatusPill { value: app.sync.clone() } }
                                        }
                                        td { "data-label": "Health", "data-col": "health",
                                            span { class: "cell-value", StatusPill { value: app.health.clone() } }
                                        }
                                        td { "data-label": "Repository", "data-col": "repo",
                                            span { class: "cell-value",
                                                span { class: "mono", "{app.repository}" }
                                            }
                                        }
                                        td { "data-label": "Age", "data-col": "age",
                                            span { class: "cell-value",
                                                span { class: "muted mono", "{app.age}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct ArgoDrilldownProps {
    pub app: ArgoApplication,
}

/// One application's drilldown: where it syncs from and to, then every object it manages.
#[allow(non_snake_case)]
pub fn ArgoDrilldown(props: ArgoDrilldownProps) -> Element {
    let app = props.app.clone();
    let count = app.resources.len();
    let drifting = app.drifting();
    rsx! {
        div {
            dl { class: "kv-list",
                div { class: "kv-row", dt { "Project" } dd { "{app.project}" } }
                div { class: "kv-row", dt { "Sync" } dd { StatusPill { value: app.sync.clone() } } }
                div { class: "kv-row", dt { "Health" } dd { StatusPill { value: app.health.clone() } } }
                div { class: "kv-row", dt { "Revision" } dd { "{app.revision}" } }
                div { class: "kv-row", dt { "Repository" } dd { span { class: "mono", "{app.repository}" } } }
                div { class: "kv-row", dt { "Destination" } dd { "{app.destination}" } }
            }
            if app.resources.is_empty() {
                div { class: "empty-state", "data-empty": "resources",
                    h2 { "No managed resources" }
                    p { class: "muted-note",
                        "Argo CD has not reported any objects for this application. An application that has never synced carries an empty resource list."
                    }
                }
            } else {
                p { class: "muted-note",
                    if drifting == 0 {
                        "{count} resources, all synced"
                    } else {
                        "{count} resources, {drifting} out of sync"
                    }
                }
                div { class: "table-wrap",
                    table { class: "resource-table", "data-col-table": "argo-resources",
                        thead {
                            tr {
                                th { "data-col": "kind", "data-col-label": "Kind", "Kind" }
                                th { "data-col": "name", "data-col-label": "Name", "Name" }
                                th { "data-col": "ns", "data-col-label": "Namespace", "Namespace" }
                                th { "data-col": "sync", "data-col-label": "Sync", "Sync" }
                            }
                        }
                        tbody { "data-resource-rows": "true",
                            for resource in app.resources.iter().cloned() {
                                tr { tabindex: "0",
                                    "data-id": "{resource.kind}/{resource.namespace}/{resource.name}",
                                    td { "data-label": "Kind", "data-first": "", "data-col": "kind",
                                        span { class: "cell-value row-first", "{resource.kind}" }
                                    }
                                    td { "data-label": "Name", "data-col": "name",
                                        span { class: "cell-value",
                                            span { class: "resource-name", "{resource.name}" }
                                        }
                                    }
                                    td { "data-label": "Namespace", "data-col": "ns",
                                        span { class: "cell-value",
                                            span { class: "namespace", "{resource.namespace}" }
                                        }
                                    }
                                    td { "data-label": "Sync", "data-col": "sync",
                                        span { class: "cell-value", StatusPill { value: resource.sync.clone() } }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The one status chip both surfaces use: the table's pill plus its dot, toned by
/// [`severity_tone`] so `Degraded` reads danger and `OutOfSync` reads warn.
#[derive(Props, Clone, PartialEq)]
struct StatusPillProps {
    value: String,
}

#[allow(non_snake_case)]
fn StatusPill(props: StatusPillProps) -> Element {
    let tone = severity_tone(&props.value);
    rsx! {
        span { class: "pill {tone}",
            span { class: "dot {severity_dot(tone)}" }
            "{props.value}"
        }
    }
}

/// `data-attention` value for a row; `none` keeps the attribute present so the grid's
/// state is readable from the markup for every row, not only the flagged ones.
fn attention(tone: Option<&'static str>) -> &'static str {
    tone.unwrap_or("none")
}
