//! Argo CD applications, read off the objects the apiserver serves.
//!
//! The console never talks to the Argo CD API: an `Application` is a custom resource, so
//! the grid and its drilldown are projections of the object's own JSON. This module is the
//! projection (name, project, sync/health, repository, age, the managed resources under
//! `status.resources`); [`crate::argo_view`] is the markup.

use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Group of the kind the applications page is built from. The views never name a kind:
/// the web layer resolves [`APPLICATIONS`] through discovery and hands the objects here.
pub const GROUP: &str = "argoproj.io";

/// Plural of the `Application` kind, as discovery reports it.
pub const APPLICATIONS: &str = "applications";

/// What a missing status field reads as, matching the overview board's wording.
pub const UNKNOWN: &str = "Unknown";

/// One entry of an application's `status.resources`: an object Argo CD manages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgoResource {
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub sync: String,
}

/// One application as the grid and the drilldown render it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgoApplication {
    pub name: String,
    pub namespace: String,
    pub project: String,
    pub sync: String,
    pub health: String,
    /// Revision the application is synced to, `-` when the object carries none.
    pub revision: String,
    /// Where the manifests come from: `spec.source.repoURL`, or the first `spec.sources`
    /// entry for a multi-source application. `-` when the object carries neither.
    pub repository: String,
    /// Age since `metadata.creationTimestamp`, kubectl-style (`12s`, `5m`, `3h`, `9d`,
    /// `2y`). Empty when the object carries no timestamp, as on the other tables.
    pub age: String,
    /// Destination namespace (or server, for a cluster-scoped destination).
    pub destination: String,
    /// Objects under `status.resources`, in the order Argo CD reported them.
    pub resources: Vec<ArgoResource>,
    /// `Some(tone)` when the application needs a human: an unhealthy one is `danger`, an
    /// out-of-sync one is `warn`. The grid paints its row chip from this field, so the
    /// distinction lives in the model instead of being re-derived from markup.
    pub attention: Option<&'static str>,
}

impl ArgoApplication {
    /// Number of managed resources that are not synced, for the drilldown's summary line.
    pub fn drifting(&self) -> usize {
        self.resources
            .iter()
            .filter(|resource| resource.sync != "Synced")
            .count()
    }
}

/// Applications of one Argo CD project, sorted by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectGroup {
    pub project: String,
    pub applications: Vec<ArgoApplication>,
}

/// Reads one application off its object. Missing fields degrade to [`UNKNOWN`] rather than
/// failing the page: a half-written object is still worth showing.
pub fn application(object: &Value) -> ArgoApplication {
    application_at(object, now_seconds())
}

/// [`application`] with the clock injected, so the age column is testable.
fn application_at(object: &Value, now: i64) -> ArgoApplication {
    let name = text(object, "/metadata/name");
    let namespace = text(object, "/metadata/namespace");
    let project = non_empty(text(object, "/spec/project")).unwrap_or_else(|| "default".to_owned());
    let sync = non_empty(text(object, "/status/sync/status")).unwrap_or_else(|| UNKNOWN.to_owned());
    let health =
        non_empty(text(object, "/status/health/status")).unwrap_or_else(|| UNKNOWN.to_owned());
    let revision = non_empty(text(object, "/status/sync/revision"))
        .or_else(|| non_empty(text(object, "/spec/source/targetRevision")))
        .unwrap_or_else(|| "-".to_owned());
    // A multi-source application has no `spec.source`; its first source is the one the
    // grid shows, as the prototype's single Repository cell does.
    let repository = non_empty(text(object, "/spec/source/repoURL"))
        .or_else(|| non_empty(text(object, "/spec/sources/0/repoURL")))
        .unwrap_or_else(|| "-".to_owned());
    let age = age_at(&text(object, "/metadata/creationTimestamp"), now);
    let destination = non_empty(text(object, "/spec/destination/namespace"))
        .or_else(|| non_empty(text(object, "/spec/destination/server")))
        .unwrap_or_else(|| "-".to_owned());

    let attention = if health != "Healthy" {
        Some("danger")
    } else if sync != "Synced" {
        Some("warn")
    } else {
        None
    };

    ArgoApplication {
        resources: resources(object, &namespace),
        name,
        namespace,
        project,
        sync,
        health,
        revision,
        repository,
        age,
        destination,
        attention,
    }
}

/// Every managed resource of one application. An application that has not synced yet
/// carries no `status.resources`; that is an empty list, not an error.
pub fn resources(object: &Value, app_namespace: &str) -> Vec<ArgoResource> {
    let Some(items) = object
        .pointer("/status/resources")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| ArgoResource {
            kind: text(item, "/kind"),
            name: text(item, "/name"),
            namespace: non_empty(text(item, "/namespace"))
                .unwrap_or_else(|| app_namespace.to_owned()),
            sync: non_empty(text(item, "/status")).unwrap_or_else(|| UNKNOWN.to_owned()),
        })
        .collect()
}

/// Every application in the list, in discovery order.
pub fn applications(objects: &[Value]) -> Vec<ArgoApplication> {
    objects.iter().map(application).collect()
}

/// Groups applications by project, projects and the applications inside them both sorted
/// by name, so the grid has a stable order without the server having to ask Argo CD.
pub fn group_by_project(mut applications: Vec<ArgoApplication>) -> Vec<ProjectGroup> {
    applications.sort_by(|a, b| a.project.cmp(&b.project).then_with(|| a.name.cmp(&b.name)));
    let mut groups: Vec<ProjectGroup> = Vec::new();
    for application in applications {
        match groups.last_mut() {
            Some(group) if group.project == application.project => {
                group.applications.push(application);
            }
            _ => groups.push(ProjectGroup {
                project: application.project.clone(),
                applications: vec![application],
            }),
        }
    }
    groups
}

/// How many applications the grid should flag, for the page subtitle.
pub fn attention_count(applications: &[ArgoApplication]) -> usize {
    applications
        .iter()
        .filter(|application| application.attention.is_some())
        .count()
}

/// Age of an object from its RFC 3339 creation timestamp, kubectl-style. Empty when the
/// object carries no timestamp or one this console cannot read.
fn age_at(timestamp: &str, now: i64) -> String {
    let Ok(created) = OffsetDateTime::parse(timestamp, &Rfc3339) else {
        return String::new();
    };
    seconds_unit(now.saturating_sub(created.unix_timestamp()).max(0))
}

fn now_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(0)
}

/// kubectl-style duration: `40s`, `5m`, `2h`, `3d`, `1y`. Same units the resource tables
/// print, kept here so the model renders without the web crate.
fn seconds_unit(seconds: i64) -> String {
    match seconds.max(0) {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        86_400..=31_535_999 => format!("{}d", seconds / 86_400),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

fn text(value: &Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(name: &str, project: &str, sync: &str, health: &str, resources: Value) -> Value {
        json!({
            "metadata": { "name": name, "namespace": "argocd" },
            "spec": {
                "project": project,
                "source": { "repoURL": "https://example.com/repo", "targetRevision": "main" },
                "destination": { "namespace": "demo" }
            },
            "status": {
                "sync": { "status": sync, "revision": "abc1234" },
                "health": { "status": health },
                "resources": resources
            }
        })
    }

    #[test]
    fn reads_the_grid_columns_and_the_sync_revision() {
        let app = application(&object(
            "demo-checkout",
            "checkout",
            "Synced",
            "Healthy",
            json!([]),
        ));

        assert_eq!(app.name, "demo-checkout");
        assert_eq!(app.namespace, "argocd");
        assert_eq!(app.project, "checkout");
        assert_eq!(app.sync, "Synced");
        assert_eq!(app.health, "Healthy");
        assert_eq!(app.revision, "abc1234");
        assert_eq!(app.destination, "demo");
        assert_eq!(app.attention, None);
    }

    #[test]
    fn reads_the_repository_off_spec_source() {
        let app = application(&object(
            "demo-checkout",
            "checkout",
            "Synced",
            "Healthy",
            json!([]),
        ));

        assert_eq!(app.repository, "https://example.com/repo");
    }

    #[test]
    fn a_multi_source_application_falls_back_to_its_first_source() {
        let app = application(&json!({
            "metadata": { "name": "demo-multi", "namespace": "argocd" },
            "spec": {
                "project": "practice",
                "sources": [
                    { "repoURL": "https://example.com/first" },
                    { "repoURL": "https://example.com/second" }
                ]
            }
        }));

        assert_eq!(app.repository, "https://example.com/first");
    }

    #[test]
    fn renders_age_in_kubectl_units() {
        let created = OffsetDateTime::parse("2024-01-01T00:00:00Z", &Rfc3339)
            .unwrap()
            .unix_timestamp();
        let object = json!({
            "metadata": {
                "name": "demo-age",
                "namespace": "argocd",
                "creationTimestamp": "2024-01-01T00:00:00Z"
            },
            "spec": { "project": "practice" }
        });

        assert_eq!(application_at(&object, created + 3 * 86_400 + 47).age, "3d");
        assert_eq!(application_at(&object, created + 5 * 60).age, "5m");
    }

    #[test]
    fn an_application_without_a_creation_timestamp_has_no_age() {
        let app = application(&json!({
            "metadata": { "name": "demo-new", "namespace": "argocd" }
        }));

        assert_eq!(app.age, "");
        assert_eq!(app.repository, "-");
    }

    #[test]
    fn reads_the_managed_resources_off_status_resources() {
        let app = application(&object(
            "demo-checkout",
            "checkout",
            "OutOfSync",
            "Healthy",
            json!([
                { "kind": "Deployment", "name": "checkout", "namespace": "demo", "status": "OutOfSync" },
                { "kind": "Service", "name": "checkout", "status": "Synced" }
            ]),
        ));

        assert_eq!(app.resources.len(), 2);
        assert_eq!(
            app.resources[0],
            ArgoResource {
                kind: "Deployment".to_owned(),
                name: "checkout".to_owned(),
                namespace: "demo".to_owned(),
                sync: "OutOfSync".to_owned(),
            }
        );
        // A namespaced resource without its own namespace falls back to the application's.
        assert_eq!(app.resources[1].namespace, "argocd");
        assert_eq!(app.drifting(), 1);
    }

    #[test]
    fn an_application_without_status_resources_is_empty_not_broken() {
        let app = application(&json!({
            "metadata": { "name": "demo-new", "namespace": "argocd" },
            "spec": { "project": "practice" }
        }));

        assert!(app.resources.is_empty());
        assert_eq!(app.sync, UNKNOWN);
        assert_eq!(app.health, UNKNOWN);
        assert_eq!(app.revision, "-");
        assert_eq!(app.attention, Some("danger"));
    }

    #[test]
    fn degraded_and_out_of_sync_rows_carry_their_tone() {
        let degraded = application(&object(
            "demo-search",
            "storefront",
            "Synced",
            "Degraded",
            json!([]),
        ));
        let drifting = application(&object(
            "demo-cart",
            "storefront",
            "OutOfSync",
            "Healthy",
            json!([]),
        ));
        let healthy = application(&object(
            "demo-checkout",
            "checkout",
            "Synced",
            "Healthy",
            json!([]),
        ));

        assert_eq!(degraded.attention, Some("danger"));
        assert_eq!(drifting.attention, Some("warn"));
        assert_eq!(healthy.attention, None);
    }

    #[test]
    fn groups_sort_by_project_then_name() {
        let apps = applications(&[
            object("demo-search", "storefront", "Synced", "Degraded", json!([])),
            object("demo-checkout", "checkout", "Synced", "Healthy", json!([])),
            object("demo-cart", "storefront", "OutOfSync", "Healthy", json!([])),
        ]);
        let groups = group_by_project(apps);

        let projects: Vec<&str> = groups.iter().map(|group| group.project.as_str()).collect();
        assert_eq!(projects, vec!["checkout", "storefront"]);
        let names: Vec<&str> = groups[1]
            .applications
            .iter()
            .map(|app| app.name.as_str())
            .collect();
        assert_eq!(names, vec!["demo-cart", "demo-search"]);
        assert_eq!(attention_count(&[groups[1].applications[0].clone()]), 1);
    }
}
