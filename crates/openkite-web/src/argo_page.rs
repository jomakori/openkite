//! The Argo CD pages: the applications grid and one application's drilldown.
//!
//! Both are projections of the `Application` objects the server read through discovery
//! (`Live::objects_for`): nothing here calls the Argo CD API, and the markup itself comes
//! from `openkite_ui::argo_view`, which never names a kind. A cluster that does not serve
//! the CRD renders the `degraded` note instead of an error page.

use dioxus::prelude::*;
use openkite_ui::argo::{ArgoApplication, ProjectGroup};
use openkite_ui::argo_view::{ArgoApplications, ArgoDrilldown};
use openkite_ui::{AppShell, CatalogueKind, Connection, Counts};

use crate::dock_live::{DockLive, DockTarget};

/// The grid: every application Argo CD manages, one section per project.
#[derive(Props, Clone, PartialEq)]
pub struct ArgoGridPageProps {
    /// Applications grouped by project, already sorted by project then name.
    pub groups: Vec<ProjectGroup>,
    pub kinds: Vec<CatalogueKind>,
    pub cluster: String,
    pub connection: Connection,
    pub counts: Counts,
    /// Why the applications could not be read, when discovery or the list failed.
    #[props(default)]
    pub degraded: Option<String>,
}

#[allow(non_snake_case)]
pub fn ArgoGridPage(props: ArgoGridPageProps) -> Element {
    let total: usize = props
        .groups
        .iter()
        .map(|group| group.applications.len())
        .sum();
    let projects = props.groups.len();
    let flagged: usize = props
        .groups
        .iter()
        .map(|group| {
            group
                .applications
                .iter()
                .filter(|app| app.attention.is_some())
                .count()
        })
        .sum();
    let subtitle = match (total, flagged) {
        (0, _) => "No applications in this cluster".to_owned(),
        (count, 0) => format!(
            "{count} {} across {projects} {}, all in sync",
            plural(count, "application"),
            plural(projects, "project")
        ),
        (count, flagged) => format!(
            "{count} {} across {projects} {}, {flagged} need attention",
            plural(count, "application"),
            plural(projects, "project")
        ),
    };
    rsx! {
        AppShell {
            counts: props.counts.clone(),
            active_path: "/argocd".to_string(),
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
                div {
                    div { class: "page-head",
                        div {
                            div { class: "eyebrow", "Argo CD" }
                            h1 { "Applications" }
                            p { class: "page-sub", "{subtitle}" }
                        }
                    }
                    if let Some(reason) = props.degraded.clone() {
                        p { class: "muted-note", "{reason}" }
                    }
                    ArgoApplications { groups: props.groups.clone() }
                }
            },
        }
    }
}

/// One application: where it syncs from and to, then every object it manages.
#[derive(Props, Clone, PartialEq)]
pub struct ArgoAppPageProps {
    pub app: ArgoApplication,
    pub kinds: Vec<CatalogueKind>,
    pub cluster: String,
    pub connection: Connection,
    pub counts: Counts,
}

#[allow(non_snake_case)]
pub fn ArgoAppPage(props: ArgoAppPageProps) -> Element {
    let subtitle = format!(
        "Application in project {} · {} {}",
        props.app.project, props.app.sync, props.app.health
    );
    rsx! {
        AppShell {
            counts: props.counts.clone(),
            active_path: "/argocd".to_string(),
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
                div {
                    div { class: "page-head",
                        div {
                            div { class: "eyebrow", "Argo CD" }
                            h1 { "{props.app.name}" }
                            p { class: "page-sub", "{subtitle}" }
                        }
                    }
                    ArgoDrilldown { app: props.app.clone() }
                }
            },
        }
    }
}

/// `1 application` / `2 applications`, so a one-project cluster does not read as broken.
fn plural(count: usize, noun: &'static str) -> String {
    if count == 1 {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}
