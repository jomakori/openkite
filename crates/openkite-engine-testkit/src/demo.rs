//! A seeded cluster used by both the fixture-backed web shell and the tests that assert
//! on it: the same objects a reviewer sees in a preview are the ones the checks read.

use k8s_openapi::jiff::Timestamp;
use serde_json::{json, Value};

use crate::{PrinterColumn, ResourceDef, Scenario};

/// Namespace every seeded workload lives in.
pub const NAMESPACE: &str = "demo";

/// A custom resource the console has no hand-written table for: discovery is the only
/// place its columns come from.
pub const GADGET_GROUP: &str = "example.com";
pub const GADGET_VERSION: &str = "v1";
pub const GADGET_KIND: &str = "Gadget";
pub const GADGET_PLURAL: &str = "gadgets";

/// The aggregated metrics API that reports live pod and node usage.
pub const METRICS_GROUP: &str = "metrics.k8s.io";
pub const METRICS_VERSION: &str = "v1beta1";

/// The kinds the console reads, one definition each.
struct Kinds {
    namespaces: ResourceDef,
    nodes: ResourceDef,
    pods: ResourceDef,
    events: ResourceDef,
    deployments: ResourceDef,
    applications: ResourceDef,
    projects: ResourceDef,
    applicationsets: ResourceDef,
    crds: ResourceDef,
    gadgets: ResourceDef,
    pod_metrics: ResourceDef,
    node_metrics: ResourceDef,
}

impl Kinds {
    fn new() -> Self {
        Self {
            namespaces: ResourceDef::new("", "v1", "Namespace", "namespaces", false),
            nodes: ResourceDef::new("", "v1", "Node", "nodes", false),
            pods: ResourceDef::new("", "v1", "Pod", "pods", true),
            events: ResourceDef::new("", "v1", "Event", "events", true),
            deployments: ResourceDef::new("apps", "v1", "Deployment", "deployments", true),
            applications: ResourceDef::new(
                "argoproj.io",
                "v1alpha1",
                "Application",
                "applications",
                true,
            ),
            // Namespaced like Application: real AppProjects and repo connections live
            // in the Argo CD install namespace, same as the fixture's "argocd" namespace.
            projects: ResourceDef::new(
                "argoproj.io",
                "v1alpha1",
                "AppProject",
                "appprojects",
                true,
            ),
            applicationsets: ResourceDef::new(
                "argoproj.io",
                "v1alpha1",
                "ApplicationSet",
                "applicationsets",
                true,
            ),
            crds: ResourceDef::new(
                "apiextensions.k8s.io",
                "v1",
                "CustomResourceDefinition",
                "customresourcedefinitions",
                false,
            ),
            gadgets: {
                let mut def = ResourceDef::new(
                    GADGET_GROUP,
                    GADGET_VERSION,
                    GADGET_KIND,
                    GADGET_PLURAL,
                    true,
                );
                def.printer_columns = vec![
                    PrinterColumn::new("Status", "string", ".status.phase", 0),
                    PrinterColumn::new("Capacity", "string", ".spec.capacity", 0),
                ];
                def
            },
            // The metrics API is read-only: metrics-server serves usage, never writes.
            pod_metrics: read_only(ResourceDef::new(
                METRICS_GROUP,
                METRICS_VERSION,
                "PodMetrics",
                "pods",
                true,
            )),
            node_metrics: read_only(ResourceDef::new(
                METRICS_GROUP,
                METRICS_VERSION,
                "NodeMetrics",
                "nodes",
                false,
            )),
        }
    }
}

/// Restricts a resource definition to the three verbs a metrics reader calls.
fn read_only(mut def: ResourceDef) -> ResourceDef {
    def.verbs = ["get", "list", "watch"]
        .into_iter()
        .map(String::from)
        .collect();
    def
}

/// A small cluster: three namespaces, two nodes, four deployments, six pods across the
/// phases the console colours differently, pod and node usage from the metrics API, two
/// events, four ArgoCD applications across three projects (one degraded, one out of sync,
/// one never synced), three AppProjects and two repo connections.
pub fn scenario() -> Scenario {
    let kinds = Kinds::new();
    let mut scenario = Scenario::new()
        .with_resource(kinds.namespaces.clone())
        .with_resource(kinds.nodes.clone())
        .with_resource(kinds.pods.clone())
        .with_resource(kinds.events.clone())
        .with_resource(kinds.deployments.clone())
        .with_resource(kinds.applications.clone())
        .with_resource(kinds.projects.clone())
        .with_resource(kinds.applicationsets.clone())
        .with_resource(kinds.crds.clone())
        .with_resource(kinds.gadgets.clone())
        .with_resource(kinds.pod_metrics.clone())
        .with_resource(kinds.node_metrics.clone());

    for name in ["demo", "kube-system", "argocd"] {
        scenario = scenario.add(
            &kinds.namespaces,
            json!({
                "apiVersion": "v1",
                "kind": "Namespace",
                "metadata": {"name": name, "creationTimestamp": "2026-01-04T09:00:00Z"},
                "status": {"phase": "Active"},
            }),
        );
    }

    for (name, cpu, memory, ready) in [
        ("demo-a", "4", "16Gi", true),
        ("demo-b", "8", "32Gi", false),
    ] {
        scenario = scenario.add(
            &kinds.nodes,
            json!({
                "apiVersion": "v1",
                "kind": "Node",
                "metadata": {"name": name, "creationTimestamp": "2026-01-04T09:02:00Z"},
                "status": {
                    "capacity": {"cpu": cpu, "memory": memory, "pods": "110"},
                    "allocatable": {"cpu": cpu, "memory": memory, "pods": "110"},
                    "conditions": [{"type": "Ready", "status": if ready { "True" } else { "False" }}],
                    "nodeInfo": {"kubeletVersion": "v1.32.1", "osImage": "Ubuntu 24.04.2 LTS"},
                },
            }),
        );
    }

    for (name, workload) in [
        ("api", "checkout"),
        ("worker", "checkout"),
        ("frontend", "storefront"),
        ("cache", "storefront"),
    ] {
        let replicas = if workload == "checkout" { 2 } else { 1 };
        let ready = if name == "cache" { 0 } else { replicas };
        scenario = scenario.add(
            &kinds.deployments,
            json!({
                "apiVersion": "apps/v1",
                "kind": "Deployment",
                "metadata": {
                    "name": name,
                    "namespace": NAMESPACE,
                    "creationTimestamp": "2026-01-04T09:05:00Z",
                },
                "spec": {"replicas": replicas, "selector": {"matchLabels": {"app": name}}},
                "status": {"replicas": replicas, "readyReplicas": ready, "availableReplicas": ready},
            }),
        );
    }

    for (index, (name, phase, restarts, ready)) in [
        ("api-7d9f-abcde", "Running", 0, true),
        ("api-7d9f-fghij", "Running", 2, true),
        ("worker-5b6c-klmno", "Running", 0, true),
        ("frontend-8c4d-pqrst", "Pending", 0, false),
        ("cache-2f1a-uvwxy", "Running", 7, false),
        ("migration-9a8b-zabcd", "Failed", 0, false),
    ]
    .into_iter()
    .enumerate()
    {
        let node = if index % 2 == 0 { "demo-a" } else { "demo-b" };
        let workload = name.split('-').next().unwrap_or(name);
        let state = match phase {
            "Running" => json!({"running": {"startedAt": "2026-01-04T09:10:05Z"}}),
            "Pending" => json!({"waiting": {"reason": "ContainerCreating"}}),
            _ => json!({"terminated": {"reason": "Error", "exitCode": 1}}),
        };
        scenario = scenario.add(
            &kinds.pods,
            json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {
                    "name": name,
                    "namespace": NAMESPACE,
                    "uid": pod_uid(index),
                    "creationTimestamp": "2026-01-04T09:10:00Z",
                    "labels": {"app": workload},
                },
                "spec": {
                    "nodeName": node,
                    "containers": [{
                        "name": "app",
                        "image": format!("ghcr.io/jomakori/openkite:{workload}"),
                        "resources": {
                            "requests": {"cpu": "250m", "memory": "256Mi"},
                            "limits": {"memory": "512Mi"},
                        },
                    }],
                },
                "status": {
                    "phase": phase,
                    "startTime": "2026-01-04T09:10:05Z",
                    "containerStatuses": [{
                        "name": "app",
                        "ready": ready,
                        "restartCount": restarts,
                        "image": format!("ghcr.io/jomakori/openkite:{workload}"),
                        "state": state,
                    }],
                },
            }),
        );
    }

    // Only running pods report usage: the Pending frontend and Failed migration have no
    // metrics entry, so the console's "no sample for this pod" path stays reachable.
    for (name, cpu, memory) in [
        ("api-7d9f-abcde", "120m", "180Mi"),
        ("api-7d9f-fghij", "90m", "140Mi"),
        ("worker-5b6c-klmno", "200m", "210Mi"),
        ("cache-2f1a-uvwxy", "310m", "420Mi"),
    ] {
        scenario = scenario.add(
            &kinds.pod_metrics,
            json!({
                "apiVersion": format!("{METRICS_GROUP}/{METRICS_VERSION}"),
                "kind": "PodMetrics",
                "metadata": {"name": name, "namespace": NAMESPACE},
                "timestamp": "2026-01-04T09:11:00Z",
                "window": "30s",
                "containers": [{
                    "name": "app",
                    "usage": {"cpu": cpu, "memory": memory},
                }],
            }),
        );
    }

    // Node usage includes system pods, so these totals exceed the demo pods' own usage.
    for (name, cpu, memory) in [("demo-a", "1250m", "4500Mi"), ("demo-b", "2600m", "9800Mi")] {
        scenario = scenario.add(
            &kinds.node_metrics,
            json!({
                "apiVersion": format!("{METRICS_GROUP}/{METRICS_VERSION}"),
                "kind": "NodeMetrics",
                "metadata": {"name": name},
                "timestamp": "2026-01-04T09:11:00Z",
                "window": "30s",
                "usage": {"cpu": cpu, "memory": memory},
            }),
        );
    }

    // Events from the last few minutes. The kubelet re-emits one back-off per retry, so three
    // raw Events for one pod must reach the list as a single row carrying their counts; the
    // scheduling failure stays separate because its cause is different.
    for (index, minutes) in [(0usize, 4), (1, 2), (2, 0)] {
        scenario = scenario.add(
            &kinds.events,
            json!({
                "apiVersion": "v1",
                "kind": "Event",
                "metadata": {
                    "name": format!("cache-2f1a-uvwxy.{index:04}"),
                    "namespace": NAMESPACE,
                    "uid": format!("ev-backoff-{index}"),
                },
                "type": "Warning",
                "reason": "BackOff",
                "message": "Back-off restarting failed container app in pod cache-2f1a-uvwxy_demo",
                "count": index as i32 + 1,
                "firstTimestamp": minutes_ago(9),
                "lastTimestamp": minutes_ago(minutes),
                "involvedObject": {
                    "apiVersion": "v1",
                    "kind": "Pod",
                    "namespace": NAMESPACE,
                    "name": "cache-2f1a-uvwxy",
                    "uid": pod_uid(4),
                },
            }),
        );
    }

    scenario = scenario.add(
        &kinds.events,
        json!({
            "apiVersion": "v1",
            "kind": "Event",
            "metadata": {
                "name": "frontend-8c4d-pqrst.17f1",
                "namespace": NAMESPACE,
                "uid": "ev-scheduling-0",
            },
            "type": "Normal",
            "reason": "FailedScheduling",
            "message": "0/2 nodes are available: insufficient cpu",
            "count": 1,
            "firstTimestamp": minutes_ago(3),
            "lastTimestamp": minutes_ago(3),
            "involvedObject": {
                "apiVersion": "v1",
                "kind": "Pod",
                "namespace": NAMESPACE,
                "name": "frontend-8c4d-pqrst",
                "uid": pod_uid(3),
            },
        }),
    );

    // Four applications across three projects, seeded out of order so the grid's
    // project-then-name sort is observable: one perfectly healthy, one out of sync, one
    // degraded, and one that has never synced (empty `status.resources`).
    for (name, project, revision, sync, health, resources) in [
        (
            "search",
            "storefront",
            "7b31f0a",
            "Synced",
            "Degraded",
            &[
                ("Deployment", "search", NAMESPACE, "Synced"),
                ("StatefulSet", "search-index", NAMESPACE, "Synced"),
            ][..],
        ),
        (
            "checkout",
            "checkout",
            "1e0c4bd",
            "Synced",
            "Healthy",
            &[
                ("Deployment", "checkout", NAMESPACE, "Synced"),
                ("Service", "checkout", NAMESPACE, "Synced"),
                ("ConfigMap", "checkout-config", NAMESPACE, "Synced"),
            ][..],
        ),
        (
            "cart",
            "storefront",
            "7b31f0a",
            "OutOfSync",
            "Healthy",
            &[
                ("Deployment", "cart", NAMESPACE, "OutOfSync"),
                ("Service", "cart", NAMESPACE, "Synced"),
            ][..],
        ),
        ("sandbox", "practice", "-", "Synced", "Healthy", &[][..]),
    ] {
        scenario = scenario.add(
            &kinds.applications,
            application(name, project, revision, sync, health, resources),
        );
    }

    for (name, repos) in [
        ("checkout", vec!["https://github.com/jomakori/openkite"]),
        (
            "storefront",
            vec!["https://github.com/jomakori/openkite-storefront"],
        ),
        ("practice", vec!["https://github.com/jomakori/openkite"]),
    ] {
        scenario = scenario.add(&kinds.projects, project(name, repos));
    }

    for (name, url, repo_type) in [
        ("openkite", "https://github.com/jomakori/openkite", "git"),
        (
            "openkite-storefront",
            "https://github.com/jomakori/openkite-storefront",
            "git",
        ),
    ] {
        scenario = scenario.add(&kinds.applicationsets, applicationset(name, url, repo_type));
    }

    scenario = scenario.add(
        &kinds.crds,
        json!({
            "apiVersion": "apiextensions.k8s.io/v1",
            "kind": "CustomResourceDefinition",
            "metadata": {
                "name": "gadgets.example.com",
                "creationTimestamp": "2026-01-04T09:10:00Z",
            },
            "spec": {
                "group": GADGET_GROUP,
                "scope": "Namespaced",
                "names": {
                    "kind": GADGET_KIND,
                    "plural": GADGET_PLURAL,
                    "singular": "gadget",
                },
                "versions": [{"name": GADGET_VERSION, "served": true, "storage": true}],
            },
        }),
    );

    for (name, phase, capacity) in [("rack-a", "Ready", "3"), ("rack-b", "Draining", "8")] {
        scenario = scenario.add(
            &kinds.gadgets,
            json!({
                "apiVersion": format!("{GADGET_GROUP}/{GADGET_VERSION}"),
                "kind": GADGET_KIND,
                "metadata": {
                    "name": name,
                    "namespace": NAMESPACE,
                    "creationTimestamp": "2026-01-05T10:00:00Z",
                },
                "spec": {"capacity": capacity},
                "status": {"phase": phase},
            }),
        );
    }

    scenario
}

/// Deterministic pod uid, so events can point at a pod the fixture also seeds.
fn pod_uid(index: usize) -> String {
    format!("00000000-0000-4000-8000-{index:012}")
}

/// RFC3339 timestamp `minutes` before the moment the fixture boots, so a seeded event is
/// always inside the aggregation window.
fn minutes_ago(minutes: u64) -> String {
    let then = Timestamp::now() - std::time::Duration::from_secs(minutes * 60);
    then.to_string()
}

/// One ArgoCD AppProject: the repo allow-list and destination the Argo panel shows.
fn project(name: &str, repos: Vec<&str>) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "AppProject",
        "metadata": {
            "name": format!("demo-{name}"),
            "namespace": "argocd",
            "creationTimestamp": "2026-01-04T09:15:00Z",
        },
        "spec": {
            "sourceRepos": repos,
            "destinations": [{"server": "https://kubernetes.default.svc", "namespace": NAMESPACE}],
        },
    })
}

/// One ArgoCD ApplicationSet: the repo it reads and the cluster generator it fans out
/// from, so the generic custom-resource columns have something to show.
fn applicationset(name: &str, url: &str, repo_type: &str) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "ApplicationSet",
        "metadata": {
            "name": format!("demo-{name}"),
            "namespace": "argocd",
            "creationTimestamp": "2026-01-04T09:16:00Z",
        },
        "spec": {
            "generators": [{"git": {"repoURL": url, "revision": "main"}}],
            "template": {"spec": {"source": {"repoURL": url, "type": repo_type}}},
        },
    })
}

/// One ArgoCD application: its project, the revision it syncs to, and the objects the
/// application manages (Argo CD reports those under `status.resources`). An application
/// that has not synced yet carries an empty resource list.
fn application(
    name: &str,
    project: &str,
    revision: &str,
    sync: &str,
    health: &str,
    resources: &[(&str, &str, &str, &str)],
) -> Value {
    let resources: Vec<Value> = resources
        .iter()
        .map(|(kind, name, namespace, status)| {
            json!({ "kind": kind, "name": name, "namespace": namespace, "status": status })
        })
        .collect();
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {"name": format!("demo-{name}"), "namespace": "argocd"},
        "spec": {
            "project": project,
            "source": {
                "repoURL": "https://github.com/jomakori/openkite",
                "targetRevision": "main",
                "path": format!("deploy/{name}"),
            },
            "destination": {"namespace": NAMESPACE},
        },
        "status": {
            "sync": {"status": sync, "revision": revision},
            "health": {"status": health},
            "resources": resources,
        },
    })
}
