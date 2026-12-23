//! Live cluster adapter: turns `Engine` queries into the view-models `openkite-ui` renders.
//!
//! Every list call gets its own timeout and turns a failure into an empty result for that
//! slice, so one flaky query degrades a widget instead of failing the whole page.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{Event, Namespace, Node, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
use kube::api::{Api, ListParams};
use kube::core::discovery::v2::GroupVersionKind as DiscoveryGvk;
use kube::core::{ApiResource, DynamicObject, GroupVersionKind};
use openkite_engine::actions::{
    ActionError, Actions, DeleteRequest, DrainOptions, DrainStep, DrainTarget, Propagation,
    SkipReason,
};
use openkite_engine::catalogue::{columns_for, CatalogueEntry};
use openkite_engine::Engine;
use openkite_ui::detail::{DetailEvent, DetailMetrics, ObjectDetail};
use openkite_ui::inspector::{Container, MetricCard, Range, ResourceLink, Scheduling, SchemaNode};
use openkite_ui::metrics::{MetricSource, MetricsView, Series, SourceProbe};
use openkite_ui::overview::{
    CapacityGauge, DeploymentRow, EventRow, NodeRow, OverviewData, OverviewLayout,
};
use openkite_ui::shell::{Connection, Counts};
use openkite_ui::table::{ColumnView, CreateDefaults, Row, UsageRange, UsageSummary};
use openkite_ui::{CatalogueKind, CATALOGUE};

use crate::actions_api::{ActionFailure, ActionRequest};
use crate::metric_history::{self, MetricKey};

/// Budget for any single cluster list call; a slower query yields an empty result, not a hang.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

/// Cluster access for the web shell: a connected engine, or a stand-in that answers every
/// query with empty data (used when the initial connect fails, and by tests).
pub enum Live {
    Connected(Arc<Engine>),
    Unavailable,
}

/// Rows for one kind's table, or an empty set with the reason the caller can show instead.
pub struct KindRows {
    pub rows: Vec<Row>,
    /// Columns the API server advertises for the kind. Empty means the kind has a
    /// hand-written table, so the UI falls back to it.
    pub columns: Vec<ColumnView>,
    /// Discovery metadata for the kind: whether objects live in a namespace.
    pub namespaced: bool,
    pub degraded: Option<String>,
    /// Live usage summary for the six summary-capable kinds.
    pub summary: Option<UsageSummary>,
}

/// Raw objects of one kind, as [`Live::objects_for`] returns them: the list plus the reason
/// the list is empty when a query degraded.
pub struct ObjectsFound {
    pub objects: Vec<serde_json::Value>,
    pub degraded: Option<String>,
}

/// Whether a pod the terminal dock is about to run a command in actually exists.
///
/// A plain `Result` would conflate "no cluster to ask" with "asked, and the pod is gone": the
/// first is inconclusive and the fixtures stub is allowed to answer anyway, the second is a
/// genuine 404 and must refuse. Keeping them apart means the terminal route never reports an
/// inconclusive failure as a missing pod.
pub enum PodLookup {
    Found,
    Missing,
    Unknown(String),
}

/// One add-tab choice: the workload row the dock offers and the pod it resolves to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DockChoice {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub containers: Vec<String>,
    pub workload_kind: String,
    pub workload_name: String,
    pub subtitle: String,
    pub status: Option<String>,
}

/// Minimal valid manifest for the create dialog. The console asks only for a name and
/// namespace, so each built-in kind gets the smallest shape the apiserver accepts.
fn default_manifest(
    kind: &str,
    group: &str,
    version: &str,
    name: &str,
    namespace: Option<&str>,
) -> serde_json::Value {
    let api_version = if group.is_empty() {
        version.to_owned()
    } else {
        format!("{group}/{version}")
    };
    let mut metadata = serde_json::Map::new();
    metadata.insert("name".to_owned(), serde_json::json!(name));
    if let Some(namespace) = namespace {
        metadata.insert("namespace".to_owned(), serde_json::json!(namespace));
    }
    let pod_spec = serde_json::json!({
        "containers": [{ "name": "main", "image": "nginx:1.27" }]
    });
    let workload_spec = |extra: serde_json::Value| {
        let mut spec = serde_json::json!({
            "selector": { "matchLabels": { "app.kubernetes.io/name": name } },
            "template": {
                "metadata": { "labels": { "app.kubernetes.io/name": name } },
                "spec": pod_spec.clone()
            }
        });
        if let (Some(target), Some(extra)) = (spec.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        spec
    };
    let mut object = serde_json::json!({
        "apiVersion": api_version,
        "kind": kind,
        "metadata": serde_json::Value::Object(metadata),
    });
    let spec = match kind {
        "Pod" => pod_spec,
        "Deployment" | "ReplicaSet" => workload_spec(serde_json::json!({ "replicas": 1 })),
        "StatefulSet" => workload_spec(serde_json::json!({
            "replicas": 1,
            "serviceName": name,
        })),
        "DaemonSet" => workload_spec(serde_json::json!({})),
        "Job" => {
            let mut tmpl = serde_json::json!({
                "template": {
                    "metadata": { "labels": { "app.kubernetes.io/name": name } },
                    "spec": pod_spec.clone()
                }
            });
            if let Some(target) = tmpl
                .pointer_mut("/template/spec")
                .and_then(serde_json::Value::as_object_mut)
            {
                target.insert("restartPolicy".to_owned(), serde_json::json!("Never"));
            }
            tmpl
        }
        "CronJob" => serde_json::json!({
            "schedule": "0 * * * *",
            "jobTemplate": {
                "spec": {
                    "template": {
                        "metadata": { "labels": { "app.kubernetes.io/name": name } },
                        "spec": {
                            "restartPolicy": "Never",
                            "containers": [{ "name": "main", "image": "nginx:1.27" }]
                        }
                    }
                }
            }
        }),
        "Service" => serde_json::json!({
            "selector": { "app.kubernetes.io/name": name },
            "ports": [{ "port": 80, "targetPort": 80 }]
        }),
        "PersistentVolumeClaim" => serde_json::json!({
            "accessModes": ["ReadWriteOnce"],
            "resources": { "requests": { "storage": "1Gi" } }
        }),
        _ => return object,
    };
    if let Some(target) = object.as_object_mut() {
        target.insert("spec".to_owned(), spec);
    }
    object
}

const IMAGE_POINTERS: [&str; 3] = [
    "/spec/containers/0/image",
    "/spec/template/spec/containers/0/image",
    "/spec/jobTemplate/spec/template/spec/containers/0/image",
];

fn manifest_image(manifest: &serde_json::Value) -> Option<String> {
    IMAGE_POINTERS.iter().find_map(|pointer| {
        manifest
            .pointer(pointer)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    })
}

fn image_pointer(manifest: &serde_json::Value) -> Option<&'static str> {
    IMAGE_POINTERS.iter().copied().find(|pointer| {
        manifest
            .pointer(pointer)
            .and_then(serde_json::Value::as_str)
            .is_some()
    })
}

/// The create dialog's editable starting values for one catalogue kind, read from the
/// same manifest the server would submit if the operator left those fields untouched.
pub(crate) fn create_defaults_for_kind(kind_key: &str) -> CreateDefaults {
    let Some((group, kind)) = openkite_ui::nav::curated_gvk(kind_key) else {
        return CreateDefaults::default();
    };
    let manifest = default_manifest(kind, group, "v1", "created", None);
    CreateDefaults {
        image: manifest_image(&manifest),
        replicas: manifest
            .pointer("/spec/replicas")
            .and_then(serde_json::Value::as_u64)
            .and_then(|replicas| u32::try_from(replicas).ok()),
    }
}

fn apply_create_overrides(
    mut manifest: serde_json::Value,
    image: Option<&str>,
    replicas: Option<u32>,
) -> Result<serde_json::Value, String> {
    if let Some(replicas) = replicas {
        if replicas == 0 {
            return Err("replicas must be greater than 0".to_owned());
        }
        if manifest.pointer("/spec/replicas").is_some() {
            if let Some(spec) = manifest
                .pointer_mut("/spec")
                .and_then(serde_json::Value::as_object_mut)
            {
                spec.insert("replicas".to_owned(), serde_json::json!(replicas));
            }
        }
    }
    if let Some(image) = image {
        if image.chars().any(char::is_control) {
            return Err(
                "image must be a non-empty container image reference without whitespace".to_owned(),
            );
        }
        let image = image.trim();
        if image.is_empty()
            || image.len() > 512
            || image
                .chars()
                .any(|character| character.is_whitespace() || character.is_control())
        {
            return Err(
                "image must be a non-empty container image reference without whitespace".to_owned(),
            );
        }
        if let Some(pointer) = image_pointer(&manifest) {
            if let Some(slot) = manifest.pointer_mut(pointer) {
                *slot = serde_json::json!(image);
            }
        }
    }
    Ok(manifest)
}

#[allow(clippy::too_many_arguments)]
fn create_manifest(
    kind: &str,
    group: &str,
    version: &str,
    name: &str,
    namespace: Option<&str>,
    image: Option<&str>,
    replicas: Option<u32>,
) -> Result<serde_json::Value, ActionFailure> {
    let manifest = default_manifest(kind, group, version, name, namespace);
    apply_create_overrides(manifest, image, replicas).map_err(ActionFailure::bad_request)
}

/// Builds the three summary windows from stored history. Each window carries the
/// mean of its own readings and stays `None` until the history covers enough of it.
fn usage_ranges(
    cpu_key: &MetricKey,
    mem_key: &MetricKey,
    _now: i64,
    mut window: impl FnMut(&MetricKey, Range) -> (Option<u8>, Vec<u8>),
) -> Vec<UsageRange> {
    [Range::OneHour, Range::SixHours, Range::OneDay]
        .into_iter()
        .map(|range| {
            let (cpu_pct, cpu_samples) = window(cpu_key, range);
            let (mem_pct, mem_samples) = window(mem_key, range);
            UsageRange {
                id: range.id().to_owned(),
                label: range.label().to_owned(),
                cpu_pct,
                mem_pct,
                cpu_samples,
                mem_samples,
            }
        })
        .collect()
}

impl Live {
    /// Connects now; falls back to [`Live::Unavailable`] on failure so the server still starts
    /// and serves an empty console instead of refusing to boot without a cluster. With the
    /// `fixtures` feature and `OPENKITE_DATA_MODE=fixtures`, the seeded local cluster is used
    /// instead and no cluster credential is read at all.
    pub async fn connect() -> Self {
        #[cfg(feature = "fixtures")]
        if crate::fixtures::requested() {
            return crate::fixtures::connect().await;
        }

        match Engine::connect(None).await {
            Ok(engine) => {
                let live = Live::from_engine(engine);
                if let Some(client) = live.client() {
                    tokio::spawn(sample_pod_metrics(client));
                }
                live
            }
            Err(error) => {
                tracing::warn!(%error, "engine connect failed; serving an empty console");
                Live::Unavailable
            }
        }
    }

    /// Wraps an engine a caller already connected.
    pub fn from_engine(engine: Engine) -> Self {
        Live::Connected(Arc::new(engine))
    }

    /// A state that answers every query with empty data: the CI/test fallback, no kube creds needed.
    pub fn unavailable() -> Self {
        Live::Unavailable
    }

    /// Sidebar connection indicator for the current state.
    pub fn connection(&self) -> Connection {
        match self {
            Live::Connected(_) => Connection::Live,
            Live::Unavailable => Connection::Offline,
        }
    }

    /// The cluster client this console talks to, or `None` when no cluster connected.
    ///
    /// Used by the API routes that need the typed kube client directly (shell pods, exec) rather
    /// than a projected view-model.
    pub fn client(&self) -> Option<kube::Client> {
        match self {
            Live::Connected(engine) => Some(engine.client()),
            Live::Unavailable => None,
        }
    }

    /// Cluster label shown in the shell chrome.
    pub fn cluster(&self) -> String {
        match self {
            Live::Connected(engine) => engine.context().to_owned(),
            Live::Unavailable => "unavailable".to_owned(),
        }
    }

    /// The resource kinds the sidebar shows: one row per served curated GVK, or the full
    /// curated catalogue when there is no cluster to discover and when discovery fails.
    /// Kinds outside [`CATALOGUE`] are dropped, never given a nav row.
    pub async fn catalogue_kinds(&self) -> Vec<CatalogueKind> {
        let Live::Connected(engine) = self else {
            return CATALOGUE.to_vec();
        };
        match engine.catalogue().await {
            Ok(snapshot) => nav_kinds(&snapshot.catalogue.entries),
            Err(error) => {
                tracing::warn!(%error, "catalogue discovery failed; the nav keeps the curated list");
                CATALOGUE.to_vec()
            }
        }
    }

    /// Whether `pod` exists in `namespace`, checked before the terminal dock execs into it.
    ///
    /// A plain `Result` would conflate "no cluster to ask" with "asked, and the pod is gone";
    /// [`PodLookup`] keeps those apart so the fixtures stub can answer anyway on the first case
    /// while a genuine 404 always refuses.
    pub async fn pod_lookup(&self, namespace: &str, pod: &str) -> PodLookup {
        let Live::Connected(engine) = self else {
            return PodLookup::Unknown("no cluster connection".to_owned());
        };
        let api: Api<Pod> = Api::namespaced(engine.client(), namespace);
        match tokio::time::timeout(QUERY_TIMEOUT, api.get(pod)).await {
            Ok(Ok(_)) => PodLookup::Found,
            Ok(Err(kube::Error::Api(response))) if response.code == 404 => PodLookup::Missing,
            Ok(Err(error)) => PodLookup::Unknown(error.to_string()),
            Err(_) => PodLookup::Unknown("pod lookup timed out".to_owned()),
        }
    }

    /// The first container the pod declares, so a container-less command still has a target.
    ///
    /// A multi-container pod refuses a bare exec and the dock only knows the pod it is pointed
    /// at, so the route fills the container in here instead of making the browser carry the
    /// container list.
    pub async fn pod_container(&self, namespace: &str, pod: &str) -> Option<String> {
        let Live::Connected(engine) = self else {
            return None;
        };
        let api: Api<Pod> = Api::namespaced(engine.client(), namespace);
        let pod = tokio::time::timeout(QUERY_TIMEOUT, api.get(pod))
            .await
            .ok()?
            .ok()?;
        pod.spec?
            .containers
            .first()
            .map(|container| container.name.clone())
    }

    /// Events for `/events`, optionally scoped to one involved object, collapsed inside the
    /// 15-minute aggregation window.
    ///
    /// The object scope is a field selector on the apiserver (`involvedObject.uid=<uid>`), so
    /// a per-object query lists exactly the events the server attributes to that object.
    /// The inspector sidebar does not call this: it uses `POST /api/detail`, which keeps the
    /// object's full event history without the window.
    pub async fn events(&self, object_uid: Option<&str>) -> Vec<openkite_ui::inspector::Event> {
        let Live::Connected(engine) = self else {
            return Vec::new();
        };
        let client = engine.client();
        let raw = match object_uid {
            Some(uid) => timed(openkite_engine::events::list_for_object(&client, uid)).await,
            None => timed(list_all::<Event>(client.clone())).await,
        };
        aggregated_event_rows(&raw.unwrap_or_default())
    }

    /// `/events` as table rows plus the object each row stands for.
    ///
    /// Same events, same aggregation as [`Self::events`]; the difference is the shape the
    /// table needs — one cell per column, and a row id that maps to the involved object so a
    /// click can open it in the shared inspector.
    pub async fn events_table(
        &self,
        object_uid: Option<&str>,
    ) -> (
        Vec<openkite_ui::table::Row>,
        Vec<crate::wire_events::DetailTarget>,
        Vec<openkite_ui::inspector::EventSummary>,
        Option<String>,
    ) {
        let Live::Connected(engine) = self else {
            return (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Some("The cluster is not reachable right now.".to_owned()),
            );
        };
        let client = engine.client();
        let raw = match object_uid {
            Some(uid) => timed(openkite_engine::events::list_for_object(&client, uid)).await,
            None => timed(list_all::<Event>(client.clone())).await,
        };
        let (raw, degraded) = match raw {
            Some(events) => (events, None),
            None => (
                Vec::new(),
                Some("Events could not be read from the cluster.".to_owned()),
            ),
        };
        let keys = self.event_kind_keys().await;
        let now_secs = (openkite_engine::events::now_millis() / 1000) as i64;
        let (rows, targets, events) =
            crate::wire_events::table_rows(&aggregated_events(&raw), now_secs, |kind| {
                keys.get(kind).cloned()
            });
        (rows, targets, events, degraded)
    }

    /// Involved kind (`Pod`) -> catalogue key, nav label and route (`pods`, `Pods`,
    /// `/workloads/pods`) for the kinds the cluster actually serves, so an event inspector
    /// can link to its object only when that kind has a page.
    async fn event_kind_keys(&self) -> BTreeMap<String, (String, String, String)> {
        let Live::Connected(engine) = self else {
            return BTreeMap::new();
        };
        let Ok(snapshot) = engine.catalogue().await else {
            return BTreeMap::new();
        };
        let mut keys = BTreeMap::new();
        for entry in &snapshot.catalogue.entries {
            // Subresources (`pods/log`) are not rows anywhere, so they are not targets either.
            if entry.plural.contains('/') {
                continue;
            }
            let Some(kind) = CatalogueKind::from_served(&entry.group, &entry.kind, &entry.plural)
            else {
                continue;
            };
            let path = openkite_ui::nav::entry_path(kind.group, kind.key.as_ref());
            keys.entry(entry.kind.clone()).or_insert((
                kind.key.to_string(),
                kind.label.to_string(),
                path,
            ));
        }
        keys
    }

    /// Board data for `/`. See module docs for the per-field timeout/fallback behaviour.
    pub async fn overview(&self) -> OverviewData {
        let Live::Connected(engine) = self else {
            return OverviewData::from_counts("unavailable", &Counts::new());
        };
        let client = engine.client();

        // One round-trip window for all seven lists: `join!` keeps a slow kind from
        // stacking its timeout on top of the others.
        let (pods, nodes_raw, namespaces_raw, events_raw, deployments, pod_usage, node_usage) = tokio::join!(
            timed(list_all::<Pod>(client.clone())),
            timed(list_all::<Node>(client.clone())),
            timed(list_all::<Namespace>(client.clone())),
            timed(list_all::<Event>(client.clone())),
            timed(list_all::<Deployment>(client.clone())),
            timed(fetch_pod_usage(client.clone())),
            timed(fetch_node_usage(client.clone())),
        );
        let pods = pods.unwrap_or_default();
        let nodes_raw = nodes_raw.unwrap_or_default();
        let namespaces_raw = namespaces_raw.unwrap_or_default();
        let events_raw = events_raw.unwrap_or_default();
        let deployments = deployments.unwrap_or_default();
        let pod_usage_answered = pod_usage.is_some();
        let node_usage_answered = node_usage.is_some();
        let pod_usage = pod_usage.unwrap_or_default();
        let node_usage = node_usage.unwrap_or_default();

        let pressure = Pressure::read(&nodes_raw, &pods);
        let active_pods = pods.iter().filter(|pod| pod_is_active(pod)).count();
        let mut counts = Counts::new()
            .with("pods", pods.len())
            .with("nodes", nodes_raw.len())
            .with("namespaces", namespaces_raw.len())
            .with("events", events_raw.len())
            .with("deployments", deployments.len());
        if let Some(cpu_pct) = pressure.cpu_pct() {
            counts = counts.with("cpu_pct", usize::from(cpu_pct));
        }
        if let Some(mem_pct) = pressure.mem_pct() {
            counts = counts.with("mem_pct", usize::from(mem_pct));
        }

        let threshold = OverviewLayout::default().threshold;
        let mut data = OverviewData::from_counts(engine.context(), &counts)
            .with_pods(pod_rows(&pods, &pod_usage, false), threshold)
            .with_deployments(deployment_rows(&deployments))
            .with_metrics(metrics_view(
                &pods,
                pod_usage_answered || node_usage_answered,
            ));
        data.nodes = node_rows(&nodes_raw, &node_usage);
        data.events = event_rows(&events_raw);
        data.namespaces = namespace_cpu(&pods, &pod_usage);
        data.namespace_metrics = namespace_metrics(
            &pods,
            &pod_usage,
            data.metrics.source,
            data.metrics.threshold,
        );
        data.capacity = pressure.gauges(active_pods);
        data
    }

    /// One row per pod for `/table`.
    /// What the identity may do to one resource, as the view model wants it.
    ///
    /// A review that fails leaves the console as it was rather than blanking a working
    /// screen; the failure is logged so it can be seen.
    /// Access decisions for `kind_key` (a curated key or a served plural), reviewed against
    /// the kind's own API group and resolved plural. Reviewing with an empty group denies
    /// every grouped kind, which reads as "you cannot read Deployments" on a cluster that
    /// allows it.
    pub async fn permissions_for_kind(&self, kind_key: &str) -> openkite_ui::access::Permissions {
        let Live::Connected(engine) = self else {
            return openkite_ui::access::Permissions::default();
        };
        let Some(entry) =
            engine.catalogue().await.ok().and_then(|snapshot| {
                resolve_entry(&snapshot.catalogue.entries, kind_key, "").cloned()
            })
        else {
            return openkite_ui::access::Permissions::default();
        };
        self.permissions(&entry.group, &entry.plural, None).await
    }

    pub async fn permissions(
        &self,
        group: &str,
        resource: &str,
        namespace: Option<&str>,
    ) -> openkite_ui::access::Permissions {
        let Live::Connected(engine) = self else {
            return openkite_ui::access::Permissions::default();
        };
        match engine
            .gate()
            .capabilities(&engine.client(), group, resource, namespace)
            .await
        {
            Ok(capabilities) => {
                let mut permissions = openkite_ui::access::Permissions::default();
                for (verb, view) in [
                    (
                        openkite_engine::access::Verb::Get,
                        openkite_ui::access::Verb::Get,
                    ),
                    (
                        openkite_engine::access::Verb::List,
                        openkite_ui::access::Verb::List,
                    ),
                    (
                        openkite_engine::access::Verb::Create,
                        openkite_ui::access::Verb::Create,
                    ),
                    (
                        openkite_engine::access::Verb::Update,
                        openkite_ui::access::Verb::Update,
                    ),
                    (
                        openkite_engine::access::Verb::Delete,
                        openkite_ui::access::Verb::Delete,
                    ),
                ] {
                    permissions.set(view, capabilities.allows(verb), capabilities.reason(verb));
                }
                permissions
            }
            Err(error) => {
                tracing::warn!(%error, resource, "authorization review failed; showing controls");
                openkite_ui::access::Permissions::default()
            }
        }
    }

    /// Runs one gated workload action: the access review decides first.
    pub async fn act(&self, request: &ActionRequest) -> Result<String, ActionFailure> {
        let Live::Connected(engine) = self else {
            return Err(ActionFailure::upstream("engine unavailable"));
        };

        let entry = engine.catalogue().await.ok().and_then(|snapshot| {
            resolve_entry(&snapshot.catalogue.entries, &request.plural, &request.group).cloned()
        });
        let namespaced = entry
            .as_ref()
            .map(|entry| entry.namespaced)
            .unwrap_or_else(|| {
                request
                    .namespace
                    .as_deref()
                    .is_some_and(|ns| !ns.is_empty())
            });
        let (group, version, plural, kind) = match entry {
            Some(entry) => (entry.group, entry.version, entry.plural, entry.kind),
            None => (
                request.group.clone(),
                request.version.clone(),
                request.plural.clone(),
                crate::actions_api::guess_kind(&request.plural),
            ),
        };

        let ui_verb = openkite_ui::access::verb_for_action(&request.verb);
        let permissions = self
            .permissions(&group, &plural, request.namespace.as_deref())
            .await;
        if !permissions.allows(ui_verb) {
            let scope = request
                .namespace
                .as_deref()
                .map(str::to_owned)
                .unwrap_or_else(|| "cluster scope".to_owned());
            return Err(ActionFailure::forbidden(format!(
                "{verb} {kind} '{name}' is not permitted: no rule allows {verb} on {group}/{plural} in {scope}",
                verb = request.verb,
                kind = kind,
                name = request.name,
                group = group,
                plural = plural,
                scope = scope,
            )));
        }

        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind {
                group: group.clone(),
                version: version.clone(),
                kind: kind.clone(),
            },
            &plural,
        );
        let actions = Actions::new(engine.client());

        match request.verb.as_str() {
            "create" => {
                let name = request.name.trim().to_owned();
                if name.is_empty() {
                    return Err(ActionFailure::bad_request(
                        "create requires a resource name",
                    ));
                }
                if namespaced
                    && request
                        .namespace
                        .as_deref()
                        .unwrap_or_default()
                        .trim()
                        .is_empty()
                {
                    return Err(ActionFailure::bad_request("create requires a namespace"));
                }
                let manifest = create_manifest(
                    &kind,
                    &group,
                    &version,
                    &name,
                    if namespaced {
                        request.namespace.as_deref()
                    } else {
                        None
                    },
                    request.image.as_deref(),
                    request.replicas,
                )?;
                let object: DynamicObject = serde_json::from_value(manifest).map_err(|error| {
                    ActionFailure::bad_request(format!(
                        "create manifest could not be built: {error}"
                    ))
                })?;
                let created = actions
                    .create(
                        &resource,
                        if namespaced {
                            request.namespace.as_deref()
                        } else {
                            None
                        },
                        &object,
                    )
                    .await?;
                Ok(format!("create {kind} '{created}' requested"))
            }
            "edit" => {
                let yaml = request
                    .yaml
                    .as_deref()
                    .ok_or_else(|| ActionFailure::bad_request("edit requires a manifest"))?;
                let value: serde_json::Value = serde_yaml_ng::from_str(yaml).map_err(|error| {
                    ActionFailure::bad_request(format!("invalid YAML: {error}"))
                })?;
                let object: DynamicObject = serde_json::from_value(value).map_err(|error| {
                    ActionFailure::bad_request(format!("invalid object manifest: {error}"))
                })?;
                if object.metadata.name.as_deref() != Some(request.name.as_str()) {
                    return Err(ActionFailure::bad_request(
                        "manifest metadata.name must match the edited object",
                    ));
                }
                if namespaced
                    && object.metadata.namespace.as_deref() != request.namespace.as_deref()
                {
                    return Err(ActionFailure::bad_request(
                        "manifest metadata.namespace must match the edited object",
                    ));
                }
                actions
                    .replace(
                        &resource,
                        if namespaced {
                            request.namespace.as_deref()
                        } else {
                            None
                        },
                        &request.name,
                        &object,
                    )
                    .await?;
                Ok(format!("edit {kind} '{}' requested", request.name))
            }
            "delete" => {
                let propagation = match request.propagation.as_deref() {
                    Some("foreground") => Propagation::Foreground,
                    Some("orphan") => Propagation::Orphan,
                    _ => Propagation::Background,
                };
                let delete_request = DeleteRequest {
                    name: request.name.clone(),
                    typed: request.typed.clone().unwrap_or_default(),
                    propagation,
                };
                actions
                    .delete(&resource, request.namespace.as_deref(), &delete_request)
                    .await?;
                Ok(format!("delete {kind} '{}' requested", request.name))
            }
            "scale" => {
                let namespace = request
                    .namespace
                    .as_deref()
                    .ok_or_else(|| ActionFailure::bad_request("scale requires a namespace"))?;
                let replicas = request
                    .replicas
                    .ok_or_else(|| ActionFailure::bad_request("scale requires replicas"))?;
                actions
                    .scale(&resource, namespace, &request.name, replicas)
                    .await?;
                Ok(format!("scale {kind} '{}' requested", request.name))
            }
            "restart" => {
                let namespace = request
                    .namespace
                    .as_deref()
                    .ok_or_else(|| ActionFailure::bad_request("restart requires a namespace"))?;
                actions.restart(&resource, namespace, &request.name).await?;
                Ok(format!("restart {kind} '{}' requested", request.name))
            }
            "cordon" => {
                let unschedulable = request.unschedulable.unwrap_or(true);
                actions.cordon(&request.name, unschedulable).await?;
                let verb = if unschedulable { "cordon" } else { "uncordon" };
                Ok(format!("{verb} {kind} '{}' requested", request.name))
            }
            "trigger" => {
                let namespace = request
                    .namespace
                    .as_deref()
                    .ok_or_else(|| ActionFailure::bad_request("trigger requires a namespace"))?;
                if group != "batch" || !plural.eq_ignore_ascii_case("cronjobs") {
                    return Err(ActionFailure::bad_request(
                        "trigger applies only to batch CronJobs",
                    ));
                }
                let snapshot = engine.catalogue().await.map_err(|error| {
                    ActionFailure::upstream(format!("catalogue discovery failed: {error}"))
                })?;
                let cronjob = resolve_entry(&snapshot.catalogue.entries, "cronjobs", "batch")
                    .ok_or_else(|| {
                        ActionFailure::upstream("the cluster does not serve batch/v1 CronJobs")
                    })?;
                let cronjob_resource = ApiResource::from_gvk_with_plural(
                    &GroupVersionKind {
                        group: cronjob.group.clone(),
                        version: cronjob.version.clone(),
                        kind: cronjob.kind.clone(),
                    },
                    &cronjob.plural,
                );
                let job_name = trigger_job_name(&request.name, now_secs().max(0) as u64);
                let created = actions
                    .trigger(&cronjob_resource, namespace, &request.name, &job_name)
                    .await?;
                Ok(format!(
                    "trigger {kind} '{}' requested as job '{created}'",
                    request.name
                ))
            }
            "drain" => {
                let node = request.name.trim().to_owned();
                if node.is_empty() {
                    return Err(ActionFailure::bad_request(
                        "drain requires the node name in `name`",
                    ));
                }
                // Read first: a failed list leaves the cluster exactly as it was.
                let pods = list_all::<Pod>(engine.client())
                    .await
                    .map_err(ActionError::Request)?;
                let targets: Vec<DrainTarget> = pods
                    .iter()
                    .filter(|pod| {
                        pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref())
                            == Some(node.as_str())
                    })
                    .map(drain_target)
                    .collect();
                // `kubectl drain` order: the node stops taking pods before its pods leave.
                actions.cordon(&node, true).await?;
                let plan = actions.drain(&targets, &DrainOptions::default()).await?;
                Ok(drain_message(&node, &plan))
            }
            other => Err(ActionFailure::bad_request(format!(
                "unknown verb '{other}'"
            ))),
        }
    }

    /// Records the current live percentages and derives every summary window from
    /// stored history; a window without enough history stays unavailable.
    async fn usage_summary(
        &self,
        kind_key: &str,
        count: usize,
        namespace: Option<&str>,
    ) -> Option<UsageSummary> {
        if !openkite_ui::table::summary_kind(kind_key) {
            return None;
        }
        let label = openkite_ui::CATALOGUE
            .iter()
            .find(|kind| kind.key == kind_key)
            .map(|kind| kind.label.to_lowercase())
            .unwrap_or_else(|| kind_key.to_owned());
        let mut summary = UsageSummary {
            label,
            count,
            ranges: Vec::new(),
            note: None,
        };
        if count == 0 {
            summary.note =
                Some("No resources in this list; there is no usage to sample.".to_owned());
            return Some(summary);
        }
        let Live::Connected(engine) = self else {
            summary.note = Some("The cluster is unavailable; no live usage readings.".to_owned());
            return Some(summary);
        };
        let client = engine.client();
        let now = now_secs();
        let ns = namespace.filter(|ns| !ns.is_empty());
        let readings = if kind_key == "nodes" {
            let (nodes, usage) = tokio::join!(
                timed(list_all::<Node>(client.clone())),
                timed(fetch_node_usage(client.clone())),
            );
            match (nodes, usage) {
                (Some(nodes), Some(usage)) => {
                    let allocatable = |key: &str| -> f64 {
                        nodes
                            .iter()
                            .filter_map(|node| node.status.as_ref())
                            .filter_map(|status| status.allocatable.as_ref())
                            .filter_map(|entries| entries.get(key))
                            .filter_map(|quantity| parse_quantity(&quantity.0))
                            .sum()
                    };
                    if allocatable("cpu") <= 0.0 && allocatable("memory") <= 0.0 {
                        Err("The cluster reports no node capacity.".to_owned())
                    } else {
                        let cpu = sampled_node_totals(&nodes, &usage, "cpu");
                        let mem = sampled_node_totals(&nodes, &usage, "memory");
                        if cpu.is_none() && mem.is_none() {
                            Err("No metrics-server readings are available for nodes.".to_owned())
                        } else {
                            Ok((
                                cpu.map(|(used, total)| usage_pair(used, total, format_cpu))
                                    .unwrap_or_else(|| "—".to_owned()),
                                mem.map(|(used, total)| usage_pair(used, total, format_memory))
                                    .unwrap_or_else(|| "—".to_owned()),
                                cpu.and_then(|(used, total)| percent(used, total)),
                                mem.and_then(|(used, total)| percent(used, total)),
                            ))
                        }
                    }
                }
                _ => Err("No metrics-server readings are available for nodes.".to_owned()),
            }
        } else {
            let owned_replicasets = if kind_key == "deployments" {
                match timed(list_all::<ReplicaSet>(client.clone())).await {
                    Some(sets) => replica_sets_owned_by_deployments(&sets),
                    None => {
                        summary.note =
                            Some("Deployment replica sets could not be read.".to_owned());
                        return Some(summary);
                    }
                }
            } else {
                BTreeSet::new()
            };
            let (pods, usage) = tokio::join!(
                timed(list_all::<Pod>(client.clone())),
                timed(fetch_pod_usage(client.clone())),
            );
            match (pods, usage) {
                (Some(pods), Some(usage)) => {
                    let totals =
                        PodUsageTotals::collect(&pods, &usage, kind_key, &owned_replicasets, ns);
                    if totals.matched == 0 {
                        Err("No pods match this list; there is no usage to sample.".to_owned())
                    } else if !totals.sampled {
                        Err(
                            "No metrics-server readings are available for these resources."
                                .to_owned(),
                        )
                    } else {
                        Ok((
                            usage_pair(totals.cpu_used, totals.cpu_request, format_cpu),
                            usage_pair(totals.mem_used, totals.mem_request, format_memory),
                            totals.cpu_pct(),
                            totals.mem_pct(),
                        ))
                    }
                }
                _ => Err("No metrics-server readings are available for this cluster.".to_owned()),
            }
        };
        let (_, _, cpu_pct, mem_pct) = match readings {
            Ok(readings) => readings,
            Err(note) => {
                summary.note = Some(note);
                return Some(summary);
            }
        };
        let scope = ns.unwrap_or("cluster").to_owned();
        let cpu_key = MetricKey {
            kind: kind_key.to_owned(),
            namespace: Some(scope),
            name: "summary".to_owned(),
            label: "CPU".to_owned(),
        };
        let mem_key = MetricKey {
            label: "Memory".to_owned(),
            ..cpu_key.clone()
        };
        if let Some(cpu_pct) = cpu_pct {
            metric_history::record(&cpu_key, cpu_pct, now);
        }
        if let Some(mem_pct) = mem_pct {
            metric_history::record(&mem_key, mem_pct, now);
        }
        summary.ranges = usage_ranges(&cpu_key, &mem_key, now, |key, range| {
            metric_history::window(key, range, now)
        });
        Some(summary)
    }

    /// First pod owned by a workload row, so the row's Logs action can open the pods
    /// page with that pod selected and its log dock requested.
    pub async fn workload_pod(
        &self,
        kind_key: &str,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<(String, String), ActionFailure> {
        let Live::Connected(engine) = self else {
            return Err(ActionFailure::upstream("engine unavailable"));
        };
        if name.trim().is_empty() {
            return Err(ActionFailure::bad_request("logs requires a resource name"));
        }
        let namespace = namespace.filter(|ns| !ns.trim().is_empty());
        let pods = timed(list_all::<Pod>(engine.client()))
            .await
            .ok_or_else(|| ActionFailure::upstream("pods could not be read"))?;
        let owned_replicasets = if kind_key == "deployments" {
            let sets = timed(list_all::<ReplicaSet>(engine.client()))
                .await
                .ok_or_else(|| ActionFailure::upstream("replica sets could not be read"))?;
            replica_sets_owned_by_deployment(&sets, name)
        } else {
            BTreeSet::new()
        };
        let mut matches: Vec<(&Pod, String, String)> = Vec::new();
        for pod in &pods {
            let Some(pod_ns) = pod.metadata.namespace.as_deref() else {
                continue;
            };
            let Some(pod_name) = pod.metadata.name.as_deref() else {
                continue;
            };
            if namespace.is_some_and(|wanted| wanted != pod_ns) {
                continue;
            }
            let Some((owner_kind, owner_name)) = controller_owner(pod) else {
                continue;
            };
            let owned = match kind_key {
                "deployments" => {
                    owner_kind == "ReplicaSet"
                        && owned_replicasets.contains(&(pod_ns.to_owned(), owner_name.to_owned()))
                }
                "statefulsets" => owner_kind == "StatefulSet" && owner_name == name,
                "daemonsets" => owner_kind == "DaemonSet" && owner_name == name,
                "replicasets" => owner_kind == "ReplicaSet" && owner_name == name,
                "jobs" => owner_kind == "Job" && owner_name == name,
                _ => {
                    return Err(ActionFailure::bad_request(format!(
                        "logs are opened per pod; '{kind_key}' has no pod selector"
                    )));
                }
            };
            if owned {
                matches.push((pod, pod_ns.to_owned(), pod_name.to_owned()));
            }
        }
        let running = |pod: &&Pod| {
            pod.status
                .as_ref()
                .and_then(|status| status.phase.as_deref())
                == Some("Running")
        };
        matches.sort_by(|a, b| a.2.cmp(&b.2));
        let chosen = matches
            .iter()
            .find(|(pod, _, _)| running(pod))
            .or_else(|| matches.first())
            .ok_or_else(|| {
                ActionFailure::bad_request(format!("no pods found for {kind_key} '{name}'"))
            })?;
        Ok((chosen.1.clone(), chosen.2.clone()))
    }

    /// Workload choices for the dock's add-tab menu, one per workload row with a pod target.
    pub async fn dock_choices(&self) -> Vec<DockChoice> {
        let Live::Connected(engine) = self else {
            return Vec::new();
        };
        let Some(mut pods) = timed(list_all::<Pod>(engine.client())).await else {
            return Vec::new();
        };
        pods.retain(|pod| pod_ns_name(pod).is_some());
        pods.sort_by(|a, b| pod_ns_name(a).cmp(&pod_ns_name(b)));
        let pods: Vec<&Pod> = pods.iter().collect();
        let mut choices: Vec<DockChoice> = Vec::new();

        for pod in &pods {
            let Some((namespace, name)) = pod_ns_name(pod) else {
                continue;
            };
            choices.push(DockChoice {
                id: format!("pod/{namespace}/{name}"),
                name: name.to_owned(),
                namespace: namespace.to_owned(),
                containers: pod_containers(pod),
                workload_kind: "Pods".to_owned(),
                workload_name: name.to_owned(),
                subtitle: pod_subtitle(pod, namespace),
                status: pod.status.as_ref().and_then(|status| status.phase.clone()),
            });
        }

        let fixture_targets = cfg!(feature = "fixtures") && engine.context() == "fixtures";
        let replica_sets = timed(list_all::<ReplicaSet>(engine.client())).await;
        if let Some(mut deployments) = timed(list_all::<Deployment>(engine.client())).await {
            deployments.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
            for deployment in &deployments {
                let Some((namespace, name)) = meta_ns_name(&deployment.metadata) else {
                    continue;
                };
                let owned = replica_sets
                    .as_ref()
                    .map(|sets| replica_sets_owned_by_deployment(sets, name))
                    .unwrap_or_default();
                let target = best_pod(&pods, |pod| {
                    pod_ns_name(pod).is_some_and(|(pod_ns, _)| pod_ns == namespace)
                        && controller_owner(pod).is_some_and(|(kind, owner)| {
                            kind == "ReplicaSet"
                                && owned.contains(&(namespace.to_owned(), owner.to_owned()))
                        })
                })
                .or_else(|| {
                    if !fixture_targets {
                        return None;
                    }
                    best_pod(&pods, |pod| {
                        pod_ns_name(pod).is_some_and(|(pod_ns, _)| pod_ns == namespace)
                            && pod_matches_name(pod, name)
                    })
                });
                let Some(pod) = target else {
                    continue;
                };
                let status = deployment.status.as_ref().map(|status| {
                    let desired = deployment.spec.replicas.or(status.replicas).unwrap_or(0);
                    let ready = status
                        .available_replicas
                        .or(status.ready_replicas)
                        .unwrap_or(0);
                    format!("{ready}/{desired}")
                });
                push_workload_choice(&mut choices, pod, "Deployments", "deployment", name, status);
            }
        }

        if let Some(mut sets) = timed(list_all::<StatefulSet>(engine.client())).await {
            sets.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
            for set in &sets {
                let Some((namespace, name)) = meta_ns_name(&set.metadata) else {
                    continue;
                };
                let target = best_pod(&pods, |pod| owned_by(pod, namespace, "StatefulSet", name));
                let Some(pod) = target else {
                    continue;
                };
                let status = set.status.as_ref().map(|status| {
                    let desired = set.spec.replicas.unwrap_or(status.replicas);
                    format!("{}/{}", status.ready_replicas.unwrap_or(0), desired)
                });
                push_workload_choice(
                    &mut choices,
                    pod,
                    "StatefulSets",
                    "statefulset",
                    name,
                    status,
                );
            }
        }

        if let Some(mut sets) = timed(list_all::<DaemonSet>(engine.client())).await {
            sets.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
            for set in &sets {
                let Some((namespace, name)) = meta_ns_name(&set.metadata) else {
                    continue;
                };
                let target = best_pod(&pods, |pod| owned_by(pod, namespace, "DaemonSet", name));
                let Some(pod) = target else {
                    continue;
                };
                let status = set.status.as_ref().map(|status| {
                    format!(
                        "{}/{}",
                        status.number_ready, status.desired_number_scheduled
                    )
                });
                push_workload_choice(&mut choices, pod, "DaemonSets", "daemonset", name, status);
            }
        }

        let mut jobs = timed(list_all::<Job>(engine.client())).await;
        if let Some(list) = jobs.as_mut() {
            list.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
        }
        if let Some(list) = &jobs {
            for job in list {
                let Some((namespace, name)) = meta_ns_name(&job.metadata) else {
                    continue;
                };
                let target = best_pod(&pods, |pod| owned_by(pod, namespace, "Job", name));
                let Some(pod) = target else {
                    continue;
                };
                push_workload_choice(&mut choices, pod, "Jobs", "job", name, job_status(job));
            }
        }

        if let Some(mut cronjobs) = timed(list_all::<CronJob>(engine.client())).await {
            cronjobs.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
            for cronjob in &cronjobs {
                let Some((namespace, name)) = meta_ns_name(&cronjob.metadata) else {
                    continue;
                };
                let owned_jobs: BTreeSet<(String, String)> = jobs
                    .as_ref()
                    .map(|list| {
                        list.iter()
                            .filter(|job| {
                                job.metadata.namespace.as_deref() == Some(namespace)
                                    && job.metadata.owner_references.as_ref().is_some_and(
                                        |owners| {
                                            owners.iter().any(|owner| {
                                                owner.kind == "CronJob" && owner.name == name
                                            })
                                        },
                                    )
                            })
                            .filter_map(|job| {
                                Some((namespace.to_owned(), job.metadata.name.clone()?))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let target = best_pod(&pods, |pod| {
                    pod_ns_name(pod).is_some_and(|(pod_ns, _)| pod_ns == namespace)
                        && controller_owner(pod).is_some_and(|(kind, owner)| {
                            kind == "Job"
                                && owned_jobs.contains(&(namespace.to_owned(), owner.to_owned()))
                        })
                });
                let Some(pod) = target else {
                    continue;
                };
                let suspended = cronjob.spec.suspend.unwrap_or(false);
                let status = Some(if suspended { "Suspended" } else { "Active" }.to_owned());
                push_workload_choice(&mut choices, pod, "CronJobs", "cronjob", name, status);
            }
        }

        if let Some(mut sets) = replica_sets {
            sets.sort_by_key(|obj| {
                (
                    obj.metadata.namespace.clone().unwrap_or_default(),
                    obj.metadata.name.clone().unwrap_or_default(),
                )
            });
            for set in &sets {
                let Some((namespace, name)) = meta_ns_name(&set.metadata) else {
                    continue;
                };
                let target = best_pod(&pods, |pod| owned_by(pod, namespace, "ReplicaSet", name));
                let Some(pod) = target else {
                    continue;
                };
                let status = set.status.as_ref().map(|status| {
                    let desired = set.spec.replicas.unwrap_or(status.replicas);
                    format!("{}/{}", status.ready_replicas.unwrap_or(0), desired)
                });
                push_workload_choice(&mut choices, pod, "ReplicaSets", "replicaset", name, status);
            }
        }

        choices
    }

    /// Dry-run or apply an edited manifest, gated by the same update permission as edit.
    pub async fn apply_manifest(
        &self,
        request: &ActionRequest,
        yaml: &str,
        dry_run: bool,
    ) -> Result<serde_json::Value, ActionFailure> {
        let Live::Connected(engine) = self else {
            return Err(ActionFailure::upstream("engine unavailable"));
        };
        let entry = engine.catalogue().await.ok().and_then(|snapshot| {
            resolve_entry(&snapshot.catalogue.entries, &request.plural, &request.group).cloned()
        });
        let (group, version, plural, kind) = match entry {
            Some(entry) => (entry.group, entry.version, entry.plural, entry.kind),
            None => (
                request.group.clone(),
                if request.version.is_empty() {
                    "v1".to_owned()
                } else {
                    request.version.clone()
                },
                request.plural.clone(),
                crate::actions_api::guess_kind(&request.plural),
            ),
        };
        let permissions = self
            .permissions(&group, &plural, request.namespace.as_deref())
            .await;
        if !permissions.allows(openkite_ui::access::Verb::Update) {
            return Err(ActionFailure::forbidden(format!(
                "edit {kind} '{}' is not permitted: no rule allows update on {group}/{plural}",
                request.name
            )));
        }
        let api_version = if group.is_empty() {
            version.clone()
        } else {
            format!("{group}/{version}")
        };
        let resource = ApiResource {
            group,
            version,
            api_version,
            kind,
            plural,
        };
        let actions = Actions::new(engine.client());
        let applied = actions
            .apply_manifest(
                &resource,
                request.namespace.as_deref(),
                &request.name,
                yaml,
                dry_run,
            )
            .await?;
        serde_json::to_value(applied).map_err(|error| {
            ActionFailure::upstream(format!("applied object could not be read back: {error}"))
        })
    }

    /// One object's containers, manifest, events and usage, for the inspector's lazy panes.
    ///
    /// This is the read the list payload deliberately skips: the table ships rows, and the
    /// inspector asks for the single object it has open. Containers, events and the
    /// manifest come from that one `get`; usage comes from a second, optional
    /// `metrics.k8s.io` read that degrades to a note rather than a failure.
    pub async fn detail(
        &self,
        request: &crate::detail_api::DetailRequest,
    ) -> Result<ObjectDetail, crate::detail_api::DetailFailure> {
        use crate::detail_api::DetailFailure;

        let Live::Connected(engine) = self else {
            return Err(DetailFailure::upstream("engine unavailable"));
        };
        if request.name.trim().is_empty() {
            return Err(DetailFailure::bad_request("missing object name"));
        }

        let snapshot = engine.catalogue().await.map_err(|error| {
            DetailFailure::upstream(format!("catalogue discovery failed: {error}"))
        })?;
        let Some(entry) = resolve_entry(&snapshot.catalogue.entries, &request.kind, &request.group)
        else {
            return Err(DetailFailure::bad_request(format!(
                "unknown kind: {}",
                request.kind
            )));
        };

        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind {
                group: entry.group.clone(),
                version: entry.version.clone(),
                kind: entry.kind.clone(),
            },
            &entry.plural,
        );
        let client = engine.client();
        let api: Api<DynamicObject> = match (entry.namespaced, request.namespace.as_deref()) {
            (true, Some(namespace)) => Api::namespaced_with(client.clone(), namespace, &resource),
            (true, None) => {
                return Err(DetailFailure::bad_request(format!(
                    "{} is namespaced; a namespace is required",
                    entry.plural
                )))
            }
            _ => Api::all_with(client.clone(), &resource),
        };

        let name = request.name.as_str();
        let object = match tokio::time::timeout(QUERY_TIMEOUT, api.get(name)).await {
            Ok(Ok(object)) => object,
            Ok(Err(error)) => return Err(detail_failure(error, entry, name)),
            Err(_) => {
                tracing::warn!(kind = %entry.plural, %name, "detail query timed out");
                return Err(DetailFailure::upstream(format!(
                    "{} {name} query timed out",
                    entry.kind
                )));
            }
        };

        let raw = match serde_json::to_value(&object) {
            Ok(raw) => raw,
            Err(error) => {
                return Err(DetailFailure::upstream(format!(
                    "{name} could not be read back: {error}"
                )))
            }
        };

        // Events are scoped by the apiserver to the object's own uid so the inspector's Events
        // tab lists exactly what the cluster attributes to it. Unlike `/events`, this is the
        // object's full history: no 15-minute window drops older Events.
        let uid = raw
            .pointer("/metadata/uid")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let events = if uid.is_empty() {
            Vec::new()
        } else {
            timed(openkite_engine::events::list_for_object(&client, &uid))
                .await
                .unwrap_or_default()
                // The field selector already scopes the list; filtering here too keeps the
                // tab honest against an apiserver that answered with more than it was asked
                // for (the fixture fake ignores selectors).
                .into_iter()
                .filter(|event| event.involved_object.uid.as_deref() == Some(uid.as_str()))
                .collect()
        };

        let is_pod = entry.plural == "pods";
        // Discovery already told us whether this cluster serves metrics at all, so a pod
        // without a sample can say which of the two reasons applies.
        let metrics_served = snapshot
            .catalogue
            .entries
            .iter()
            .any(|entry| entry.group == "metrics.k8s.io" && entry.plural == "pods");
        let (metrics, note) = if is_pod {
            pod_detail_metrics(
                &client,
                &raw,
                request.namespace.as_deref(),
                name,
                metrics_served,
                request.range,
            )
            .await
        } else {
            (
                None,
                Some("Usage is reported per pod; open a pod to see CPU and memory.".to_owned()),
            )
        };

        let mut detail = object_detail_from(&raw, &events, metrics, note);
        let namespace = request.namespace.clone().or_else(|| {
            raw.pointer("/metadata/namespace")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        });
        let workload_kinds = [
            "deployments",
            "statefulsets",
            "daemonsets",
            "replicasets",
            "jobs",
        ];
        if workload_kinds.contains(&entry.plural.as_str()) {
            if let Some(ns) = namespace.as_deref() {
                let related = related_pods(&client, ns, &raw).await;
                detail.resources = related.clone();
                detail.related = related;
            }
        }
        if entry.plural == "customresourcedefinitions" {
            populate_crd_detail(&mut detail, &raw);
            if let Some(crd) = crd_resource(&raw) {
                let api: Api<DynamicObject> = Api::all_with(client.clone(), &crd.resource);
                match tokio::time::timeout(QUERY_TIMEOUT, api.list(&ListParams::default())).await {
                    Ok(Ok(list)) => {
                        for item in list.items {
                            let value = match serde_json::to_value(&item) {
                                Ok(value) => value,
                                Err(_) => continue,
                            };
                            let name = value
                                .pointer("/metadata/name")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or_default();
                            let ns = value
                                .pointer("/metadata/namespace")
                                .and_then(serde_json::Value::as_str);
                            if name.is_empty() {
                                continue;
                            }
                            let select = match ns {
                                Some(ns) => format!("{ns}/{name}"),
                                None => name.to_owned(),
                            };
                            detail.instances.push(ResourceLink {
                                id: format!(
                                    "/custom-resources/{}?select={select}",
                                    crd.resource.plural
                                ),
                                label: name.to_owned(),
                                status: value
                                    .pointer("/status/phase")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::to_owned),
                            });
                        }
                        detail
                            .props
                            .push(("Instances".to_owned(), detail.instances.len().to_string()));
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(%error, "CRD instances unavailable");
                        detail.note = Some(format!("Instances unavailable: {error}"));
                    }
                    Err(_) => detail.note = Some("The instances query timed out.".to_owned()),
                }
            }
            detail.schema = crd_schema(&raw);
        }
        Ok(detail)
    }

    pub async fn table(&self, trends: bool) -> Vec<Row> {
        let Live::Connected(engine) = self else {
            return Vec::new();
        };
        let client = engine.client();
        let (pods, usage) = tokio::join!(
            timed(list_all::<Pod>(client.clone())),
            timed(fetch_pod_usage(client)),
        );
        pod_rows(
            &pods.unwrap_or_default(),
            &usage.unwrap_or_default(),
            trends,
        )
    }

    /// One row per object of `kind_key` (a [`CatalogueEntry::plural`]), scoped to
    /// `namespace` when given. Any failure — no cluster, unknown kind, discovery
    /// gap, or a failed/timed-out list — degrades to an empty table and a reason
    /// the caller can show, instead of erroring the page.
    pub async fn rows_for(
        &self,
        kind_key: &str,
        namespace: Option<&str>,
        trends: bool,
    ) -> KindRows {
        let Live::Connected(engine) = self else {
            return KindRows {
                rows: Vec::new(),
                columns: Vec::new(),
                namespaced: false,
                degraded: Some("engine unavailable".to_owned()),
                summary: None,
            };
        };

        // Pods already have a typed projection that fills the table's health, restarts,
        // controller and QoS columns; the generic printer-column path cannot derive them.
        // `trends` only means anything for this projection: it is the page asking for the
        // readings the trend column draws.
        if kind_key == "pods" && namespace.is_none() {
            let rows = self.table(trends).await;
            let summary = self.usage_summary(kind_key, rows.len(), None).await;
            return KindRows {
                rows,
                // The typed pod projection has hand-written columns.
                columns: Vec::new(),
                namespaced: true,
                degraded: None,
                summary,
            };
        }

        let snapshot = match engine.catalogue().await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return KindRows {
                    rows: Vec::new(),
                    columns: Vec::new(),
                    namespaced: false,
                    degraded: Some(format!("catalogue discovery failed: {error}")),
                    summary: None,
                };
            }
        };

        let Some(entry) = resolve_entry(&snapshot.catalogue.entries, kind_key, "") else {
            return KindRows {
                rows: Vec::new(),
                columns: Vec::new(),
                namespaced: false,
                degraded: Some(format!("unknown kind: {kind_key}")),
                summary: None,
            };
        };

        let columns = columns_for(
            &snapshot.catalogue,
            &DiscoveryGvk {
                group: Some(entry.group.clone()),
                version: Some(entry.version.clone()),
                kind: Some(entry.kind.clone()),
            },
        );
        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind {
                group: entry.group.clone(),
                version: entry.version.clone(),
                kind: entry.kind.clone(),
            },
            &entry.plural,
        );

        let client = engine.client();
        let api: Api<DynamicObject> = match (entry.namespaced, namespace) {
            (true, Some(ns)) => Api::namespaced_with(client, ns, &resource),
            _ => Api::all_with(client, &resource),
        };

        match timed(api.list(&ListParams::default())).await {
            Some(list) => {
                let objects: Vec<serde_json::Value> = list
                    .items
                    .iter()
                    .filter_map(|item| serde_json::to_value(item).ok())
                    .collect();
                let curated = openkite_ui::table::has_curated_columns(kind_key);
                let now = now_secs();
                let (mut rows, columns) = if curated {
                    let curated_columns =
                        openkite_ui::table::columns_for(kind_key, entry.namespaced);
                    let rows =
                        crate::kinds::rows_from_curated(&objects, &curated_columns, kind_key, now);
                    (rows, curated_columns.iter().map(ColumnView::of).collect())
                } else {
                    (
                        crate::kinds::rows_from_objects(&objects, &columns, &entry.kind, now),
                        crate::kinds::columns_from_printer_columns(&columns),
                    )
                };
                if trends {
                    attach_history_trends(&mut rows, kind_key, |key| {
                        metric_history::series(key, Range::OneHour, now)
                    });
                }
                let summary = self.usage_summary(kind_key, rows.len(), namespace).await;
                KindRows {
                    rows,
                    columns,
                    namespaced: entry.namespaced,
                    degraded: None,
                    summary,
                }
            }
            None => KindRows {
                rows: Vec::new(),
                columns: Vec::new(),
                namespaced: entry.namespaced,
                degraded: Some(format!("{kind_key} query failed or timed out")),
                summary: None,
            },
        }
    }

    /// The raw objects of `plural`, resolved through discovery exactly as [`Self::rows_for`]
    /// does. Surfaces that project more of an object than a table row take the objects
    /// themselves instead of rows.
    /// Failures degrade to no objects plus a reason, never to an error page.
    pub async fn objects_for(&self, plural: &str, namespace: Option<&str>) -> ObjectsFound {
        let Live::Connected(engine) = self else {
            return ObjectsFound {
                objects: Vec::new(),
                degraded: Some("engine unavailable".to_owned()),
            };
        };

        let snapshot = match engine.catalogue().await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return ObjectsFound {
                    objects: Vec::new(),
                    degraded: Some(format!("catalogue discovery failed: {error}")),
                };
            }
        };

        let Some(entry) = resolve_entry(&snapshot.catalogue.entries, plural, "") else {
            return ObjectsFound {
                objects: Vec::new(),
                degraded: Some(format!("unknown kind: {plural}")),
            };
        };

        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind {
                group: entry.group.clone(),
                version: entry.version.clone(),
                kind: entry.kind.clone(),
            },
            &entry.plural,
        );

        let client = engine.client();
        let api: Api<DynamicObject> = match (entry.namespaced, namespace) {
            (true, Some(ns)) => Api::namespaced_with(client, ns, &resource),
            _ => Api::all_with(client, &resource),
        };

        match timed(api.list(&ListParams::default())).await {
            Some(list) => ObjectsFound {
                objects: list
                    .items
                    .iter()
                    .filter_map(|item| serde_json::to_value(item).ok())
                    .collect(),
                degraded: None,
            },
            None => ObjectsFound {
                objects: Vec::new(),
                degraded: Some(format!("{plural} query failed or timed out")),
            },
        }
    }
}

/// Maps a failed `get` onto the response the inspector shows: a missing object is a 404 the
/// client can phrase, a denied read names the object, everything else is upstream.
fn detail_failure(
    error: kube::Error,
    entry: &CatalogueEntry,
    name: &str,
) -> crate::detail_api::DetailFailure {
    use crate::detail_api::DetailFailure;
    match &error {
        kube::Error::Api(response) if response.code == 404 => {
            DetailFailure::not_found(format!("{} {name} does not exist", entry.kind))
        }
        kube::Error::Api(response) if response.code == 403 => {
            DetailFailure::forbidden(format!("{} {name}: {}", entry.kind, response.message))
        }
        _ => DetailFailure::upstream(format!("{} {name} read failed: {error}", entry.kind)),
    }
}

/// Containers as the panel renders them, read off the object's JSON: pod specs hang
/// `containers` directly under `spec`, workload specs one level deeper under the template.
/// Restarts and readiness come from the pod's own container statuses, matched by name.
fn containers_from(raw: &serde_json::Value) -> Vec<Container> {
    let Some(containers) = raw
        .pointer("/spec/containers")
        .or_else(|| raw.pointer("/spec/template/spec/containers"))
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    let statuses = raw
        .pointer("/status/containerStatuses")
        .and_then(serde_json::Value::as_array);
    containers
        .iter()
        .map(|container| {
            let name = text(container, "/name");
            let status = statuses
                .and_then(|statuses| statuses.iter().find(|status| text(status, "/name") == name));
            Container {
                image: text(container, "/image"),
                ports: ports_of(container),
                restarts: status
                    .and_then(|status| status.pointer("/restartCount"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0) as u32,
                ready: status
                    .and_then(|status| status.pointer("/ready"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                requests: resources_of(container, "requests"),
                limits: resources_of(container, "limits"),
                liveness: liveness_of(container),
                mounts: mounts_of(container),
                name,
            }
        })
        .collect()
}

/// The object's manifest as YAML, minus the bookkeeping the apiserver keeps for itself
/// (`managedFields` grows to hundreds of lines and no one reads it there) — the same
/// trim `kubectl get -o yaml` applies.
fn manifest_yaml(raw: &serde_json::Value) -> String {
    let mut value = raw.clone();
    if let Some(metadata) = value.get_mut("metadata").and_then(|m| m.as_object_mut()) {
        metadata.remove("managedFields");
    }
    serde_yaml_ng::to_string(&value).unwrap_or_else(|error| {
        tracing::warn!(%error, "manifest serialization failed");
        String::new()
    })
}

/// A string field by JSON pointer; empty when absent.
fn text(value: &serde_json::Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `8080/TCP, 9090/TCP`; `—` when the container declares no ports.
fn ports_of(container: &serde_json::Value) -> String {
    let ports: Vec<String> = container
        .pointer("/ports")
        .and_then(serde_json::Value::as_array)
        .map(|ports| {
            ports
                .iter()
                .filter_map(|port| {
                    let number = port.pointer("/containerPort")?.as_u64()?;
                    let protocol = port
                        .pointer("/protocol")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("TCP");
                    Some(format!("{number}/{protocol}"))
                })
                .collect()
        })
        .unwrap_or_default();
    if ports.is_empty() {
        "—".to_owned()
    } else {
        ports.join(", ")
    }
}

/// One resource row, `cpu · memory`, keeping the apiserver's quantity spelling so the card
/// reads like `kubectl describe`.
fn resources_of(container: &serde_json::Value, key: &str) -> String {
    let quantity = |resource: &str| -> Option<String> {
        container
            .pointer(&format!("/resources/{key}/{resource}"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    match (quantity("cpu"), quantity("memory")) {
        (None, None) => "—".to_owned(),
        (cpu, memory) => [cpu, memory]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

/// The probe as the card shows it: `GET /healthz:8080`, `exec cat /tmp/ready`, `TCP :9000`.
fn liveness_of(container: &serde_json::Value) -> String {
    let Some(probe) = container.pointer("/livenessProbe") else {
        return "—".to_owned();
    };
    if let Some(path) = probe
        .pointer("/httpGet/path")
        .and_then(serde_json::Value::as_str)
    {
        return format!("GET {path}:{}", probe_port(probe, "httpGet"));
    }
    if let Some(path) = probe
        .pointer("/grpc/port")
        .and_then(serde_json::Value::as_u64)
    {
        return format!("gRPC :{path}");
    }
    if let Some(port) = probe
        .pointer("/tcpSocket/port")
        .and_then(serde_json::Value::as_u64)
    {
        return format!("TCP :{port}");
    }
    let command: Vec<&str> = probe
        .pointer("/exec/command")
        .and_then(serde_json::Value::as_array)
        .map(|command| {
            command
                .iter()
                .filter_map(serde_json::Value::as_str)
                .collect()
        })
        .unwrap_or_default();
    if command.is_empty() {
        "—".to_owned()
    } else {
        format!("exec {}", command.join(" "))
    }
}

/// A probe's port, which the apiserver reports as a number or an IANA name.
fn probe_port(probe: &serde_json::Value, kind: &str) -> String {
    let pointer = format!("/{kind}/port");
    match probe.pointer(&pointer) {
        Some(serde_json::Value::Number(number)) => number.to_string(),
        Some(serde_json::Value::String(name)) => name.clone(),
        _ => "—".to_owned(),
    }
}

/// `2 volumes`; `—` when the container mounts nothing.
fn mounts_of(container: &serde_json::Value) -> String {
    let count = container
        .pointer("/volumeMounts")
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    match count {
        0 => "—".to_owned(),
        1 => "1 volume".to_owned(),
        count => format!("{count} volumes"),
    }
}

/// Feeds pod, namespace and cluster history while the server runs, so charts have the
/// samples from before a page rendered rather than one appended per request.
///
/// `pub(crate)` so the fixtures module can spawn it too: a fixture preview needs the
/// same live cadence as a real cluster connection, not just the one-off demo seed.
pub(crate) async fn sample_pod_metrics(client: kube::Client) {
    let mut ticker = tokio::time::interval(Duration::from_secs(15));
    loop {
        ticker.tick().await;
        sample_metrics_once(&client).await;
    }
}

/// Records one timestamped round of pod, namespace and cluster readings. A missing
/// metrics API skips its part silently, without logging or recording zeroes.
async fn sample_metrics_once(client: &kube::Client) {
    let (pods, pod_usage) = tokio::join!(
        quiet(list_all::<Pod>(client.clone())),
        quiet(fetch_pod_usage(client.clone())),
    );
    let at = now_secs();
    if let (Some(pods), Some(pod_usage)) = (pods, pod_usage) {
        record_pod_metrics(&pods, &pod_usage, at);
        record_namespace_metrics(&pods, &pod_usage, at);
    }
    let (nodes, node_usage) = tokio::join!(
        quiet(list_all::<Node>(client.clone())),
        quiet(fetch_node_usage(client.clone())),
    );
    if let (Some(nodes), Some(node_usage)) = (nodes, node_usage) {
        record_cluster_metrics(&nodes, &node_usage, at);
    }
}

/// Records cluster CPU and memory shares of node allocatable at `at`.
fn record_cluster_metrics(nodes: &[Node], node_usage: &Usage, at: i64) {
    for (label, unit) in [("CPU", "cpu"), ("Memory", "memory")] {
        if let Some(pct) = aggregate_pct(nodes, node_usage, unit) {
            metric_history::record(&MetricKey::cluster(label), pct, at);
        }
    }
}

/// Spacing between fixture history points, matching the live sampler cadence.
#[cfg(any(test, feature = "fixtures"))]
const DEMO_SAMPLE_SECS: i64 = 15;

/// Timestamps fixture history is seeded at, oldest first: the full retention window at
/// the live sampler cadence. Dense coverage leaves every selectable range with the span
/// its aggregate needs, even after the background sampler takes over.
#[cfg(any(test, feature = "fixtures"))]
fn demo_history_timestamps(now: i64) -> impl Iterator<Item = i64> {
    let steps = metric_history::RETENTION_SECS / DEMO_SAMPLE_SECS;
    (0..=steps).map(move |step| now - metric_history::RETENTION_SECS + step * DEMO_SAMPLE_SECS)
}

/// Seeds demo history across the selectable ranges so fixture previews show windowed
/// charts without waiting for a real hour of sampling.
#[cfg(feature = "fixtures")]
pub(crate) async fn seed_demo_history(client: kube::Client) {
    let (pods, nodes, pod_usage, node_usage) = tokio::join!(
        quiet(list_all::<Pod>(client.clone())),
        quiet(list_all::<Node>(client.clone())),
        quiet(fetch_pod_usage(client.clone())),
        quiet(fetch_node_usage(client.clone())),
    );
    let now = now_secs();
    for at in demo_history_timestamps(now) {
        if let (Some(nodes), Some(node_usage)) = (&nodes, &node_usage) {
            record_cluster_metrics(nodes, node_usage, at);
        }
        if let (Some(pods), Some(pod_usage)) = (&pods, &pod_usage) {
            record_namespace_metrics(pods, pod_usage, at);
            record_pod_metrics(pods, pod_usage, at);
        }
    }
}

/// Records CPU and memory usage per active pod as a share of its requests at `at`.
fn record_pod_metrics(pods: &[Pod], pod_usage: &Usage, at: i64) {
    for pod in pods {
        if !pod_is_active(pod) {
            continue;
        }
        let name = pod.metadata.name.as_deref().unwrap_or_default();
        let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
        if name.is_empty() || namespace.is_empty() {
            continue;
        }
        let key = format!("{namespace}/{name}");
        for (label, used, request) in [
            (
                "CPU",
                pod_usage.cpu.get(&key).copied(),
                pod_cpu_request(pod),
            ),
            (
                "Memory",
                pod_usage.mem.get(&key).copied(),
                pod_memory_request(pod),
            ),
        ] {
            if let Some(used) = used {
                if let Some(pct) = percent(used, request) {
                    metric_history::record(&MetricKey::pod(namespace, name, label), pct, at);
                }
            }
        }
    }
}

type NamespaceUsage = BTreeMap<String, (f64, f64)>;

/// Records each namespace's active sampled pod usage as a share of those pods' requests.
fn record_namespace_metrics(pods: &[Pod], pod_usage: &Usage, at: i64) {
    let (cpu_ns, mem_ns) = namespace_usage(pods, pod_usage);
    for (label, totals) in [("CPU", &cpu_ns), ("Memory", &mem_ns)] {
        for (namespace, (used, request)) in totals {
            if let Some(pct) = percent(*used, *request) {
                metric_history::record(&MetricKey::namespace_summary(namespace, label), pct, at);
            }
        }
    }
}

/// CPU and memory usage against requests, summed per namespace over active pods that
/// have both a usage sample and a positive request.
fn namespace_usage(pods: &[Pod], pod_usage: &Usage) -> (NamespaceUsage, NamespaceUsage) {
    let mut cpu: NamespaceUsage = BTreeMap::new();
    let mut mem: NamespaceUsage = BTreeMap::new();
    for pod in pods {
        if !pod_is_active(pod) {
            continue;
        }
        let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
        let name = pod.metadata.name.as_deref().unwrap_or_default();
        if namespace.is_empty() || name.is_empty() {
            continue;
        }
        let key = format!("{namespace}/{name}");
        if let (Some(used), request) = (pod_usage.cpu.get(&key).copied(), pod_cpu_request(pod)) {
            if request > 0.0 {
                let entry = cpu.entry(namespace.to_owned()).or_insert((0.0, 0.0));
                entry.0 += used;
                entry.1 += request;
            }
        }
        if let (Some(used), request) = (pod_usage.mem.get(&key).copied(), pod_memory_request(pod)) {
            if request > 0.0 {
                let entry = mem.entry(namespace.to_owned()).or_insert((0.0, 0.0));
                entry.0 += used;
                entry.1 += request;
            }
        }
    }
    (cpu, mem)
}

/// A pod that can hold scheduler requests and be reported by metrics-server: everything
/// except terminal pods, whose reservations are released.
fn pod_is_active(pod: &Pod) -> bool {
    !matches!(
        pod.status
            .as_ref()
            .and_then(|status| status.phase.as_deref()),
        Some("Succeeded") | Some("Failed")
    )
}

/// Pod usage and request sums for one summary list, accumulated independently per
/// resource over active pods that have that resource's sample and a positive request.
#[derive(Default)]
struct PodUsageTotals {
    matched: usize,
    sampled: bool,
    cpu_used: f64,
    cpu_request: f64,
    mem_used: f64,
    mem_request: f64,
}

impl PodUsageTotals {
    fn collect(
        pods: &[Pod],
        usage: &Usage,
        kind_key: &str,
        owned_replicasets: &BTreeSet<(String, String)>,
        namespace: Option<&str>,
    ) -> Self {
        let mut totals = PodUsageTotals::default();
        for pod in pods {
            let pod_ns = pod.metadata.namespace.as_deref().unwrap_or_default();
            if namespace.is_some_and(|wanted| wanted != pod_ns) {
                continue;
            }
            let name = pod.metadata.name.as_deref().unwrap_or_default();
            if name.is_empty() || pod_ns.is_empty() {
                continue;
            }
            if !pod_belongs_to(kind_key, pod, owned_replicasets) {
                continue;
            }
            totals.matched += 1;
            if !pod_is_active(pod) {
                continue;
            }
            let key = format!("{pod_ns}/{name}");
            if let Some(used) = usage.cpu.get(&key).copied() {
                totals.sampled = true;
                let request = pod_cpu_request(pod);
                if request > 0.0 {
                    totals.cpu_used += used;
                    totals.cpu_request += request;
                }
            }
            if let Some(used) = usage.mem.get(&key).copied() {
                totals.sampled = true;
                let request = pod_memory_request(pod);
                if request > 0.0 {
                    totals.mem_used += used;
                    totals.mem_request += request;
                }
            }
        }
        totals
    }

    fn cpu_pct(&self) -> Option<u8> {
        percent(self.cpu_used, self.cpu_request)
    }

    fn mem_pct(&self) -> Option<u8> {
        percent(self.mem_used, self.mem_request)
    }
}

/// Usage for one pod from `metrics.k8s.io`, against the pod's own requests. A cluster
/// without a metrics source answers that read with nothing, which is a note on the panel
/// rather than a failed detail request.
async fn pod_detail_metrics(
    client: &kube::Client,
    raw: &serde_json::Value,
    namespace: Option<&str>,
    name: &str,
    metrics_served: bool,
    range: Range,
) -> (Option<DetailMetrics>, Option<String>) {
    const NO_SOURCE: &str = "No metrics-server is reporting usage on this cluster.";
    // The apiserver serves metrics, it just has nothing for this object (a finished pod,
    // or one the scraper has not seen yet) — a different sentence than "no metrics here".
    const NO_SAMPLE: &str =
        "No usage is sampled for this pod; the metrics-server only reports running pods.";
    let Some(namespace) = namespace else {
        return (None, Some(NO_SOURCE.to_owned()));
    };
    if !metrics_served {
        return (None, Some(NO_SOURCE.to_owned()));
    }
    if matches!(
        raw.pointer("/status/phase")
            .and_then(serde_json::Value::as_str),
        Some("Succeeded") | Some("Failed")
    ) {
        return (None, Some(NO_SAMPLE.to_owned()));
    }
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind {
            group: "metrics.k8s.io".to_owned(),
            version: "v1beta1".to_owned(),
            kind: "PodMetrics".to_owned(),
        },
        "pods",
    );
    let api: Api<DynamicObject> = Api::namespaced_with(client.clone(), namespace, &resource);
    let usage = match tokio::time::timeout(QUERY_TIMEOUT, api.get(name)).await {
        Ok(Ok(usage)) => usage,
        Ok(Err(error)) => {
            tracing::debug!(%error, %name, "pod metrics unavailable");
            return (None, Some(NO_SAMPLE.to_owned()));
        }
        Err(_) => return (None, Some("The metrics query timed out.".to_owned())),
    };
    let Ok(usage) = serde_json::to_value(&usage) else {
        return (None, Some(NO_SOURCE.to_owned()));
    };

    let summed = |pointer: &str| -> f64 {
        usage
            .pointer("/containers")
            .and_then(serde_json::Value::as_array)
            .map(|containers| {
                containers
                    .iter()
                    .filter_map(|container| container.pointer(pointer))
                    .filter_map(serde_json::Value::as_str)
                    .filter_map(parse_quantity)
                    .sum()
            })
            .unwrap_or(0.0)
    };
    let (cpu_used, mem_used) = (summed("/usage/cpu"), summed("/usage/memory"));
    let (cpu_request, mem_request) = pod_json_requests(raw);

    // One card per resource, each carrying the server's series for the requested window.
    // The current reading is recorded first so the point just measured is always in it.
    let now = now_secs();
    let mut cards = Vec::new();
    for (label, used, request, format) in [
        (
            "CPU",
            cpu_used,
            cpu_request,
            format_cpu as fn(f64) -> String,
        ),
        ("Memory", mem_used, mem_request, format_memory),
    ] {
        let pct = percent(used, request);
        let key = MetricKey::pod(namespace, name, label);
        if let Some(pct) = pct {
            metric_history::record(&key, pct, now);
        }
        cards.push(MetricCard {
            label: label.to_owned(),
            value: usage_pair(used, request, format),
            pct,
            samples: metric_history::series(&key, range, now),
            reported: 1,
            wanted: 1,
        });
    }

    (Some(DetailMetrics { cards }), None)
}

/// Usage against requests, or the bare usage when the pod requests nothing to compare to.
fn usage_pair(used: f64, request: f64, format: fn(f64) -> String) -> String {
    if request > 0.0 {
        format!("{} / {}", format(used), format(request))
    } else {
        format!("{} of no request", format(used))
    }
}

/// Cores as `250m` below one core, `2.50` above.
fn format_cpu(cores: f64) -> String {
    if cores < 1.0 {
        format!("{}m", (cores * 1000.0).round() as i64)
    } else {
        format!("{cores:.2}")
    }
}

/// Bytes as `420Mi` below a gibibyte, `1.2Gi` above.
fn format_memory(bytes: f64) -> String {
    if bytes >= GIB {
        format!("{:.1}Gi", bytes / GIB)
    } else {
        format!("{}Mi", (bytes / (1024.0 * 1024.0)).round() as i64)
    }
}

/// CPU cores and memory bytes a pod requests, read off its JSON with the same accounting as
/// [`pod_cpu_request`]: app containers sum, init containers floor at their largest.
fn pod_json_requests(raw: &serde_json::Value) -> (f64, f64) {
    let sum = |path: &str, resource: &str| -> f64 {
        raw.pointer(path)
            .and_then(serde_json::Value::as_array)
            .map(|containers| {
                containers
                    .iter()
                    .filter_map(|container| {
                        container
                            .pointer(&format!("/resources/requests/{resource}"))
                            .and_then(serde_json::Value::as_str)
                            .and_then(parse_quantity)
                    })
                    .sum()
            })
            .unwrap_or(0.0)
    };
    let init = |resource: &str| -> f64 {
        raw.pointer("/spec/initContainers")
            .and_then(serde_json::Value::as_array)
            .map(|containers| {
                containers
                    .iter()
                    .filter_map(|container| {
                        container
                            .pointer(&format!("/resources/requests/{resource}"))
                            .and_then(serde_json::Value::as_str)
                            .and_then(parse_quantity)
                    })
                    .fold(0.0_f64, f64::max)
            })
            .unwrap_or(0.0)
    };
    (
        sum("/spec/containers", "cpu").max(init("cpu")),
        sum("/spec/containers", "memory").max(init("memory")),
    )
}

/// What a drain needs to know about one pod, read off the pod itself.
fn drain_target(pod: &Pod) -> DrainTarget {
    let mut target = DrainTarget::new(
        pod.metadata.name.clone().unwrap_or_default(),
        pod.metadata.namespace.clone().unwrap_or_default(),
    );
    if let Some(owner) = pod
        .metadata
        .owner_references
        .as_ref()
        .and_then(|owners| owners.first())
    {
        target = target.owned_by(owner.kind.clone());
    }
    let volumes = pod.spec.as_ref().and_then(|spec| spec.volumes.as_ref());
    if volumes.is_some_and(|volumes| volumes.iter().any(|volume| volume.empty_dir.is_some())) {
        target = target.with_empty_dir();
    }
    // A pod mounting the node's own filesystem cannot follow itself elsewhere. kubelet
    // mirrors carry the annotation instead of an owner, so they read as unmanaged pods.
    if volumes.is_some_and(|volumes| volumes.iter().any(|volume| volume.host_path.is_some())) {
        target = target.with_local_storage();
    }
    if pod
        .metadata
        .annotations
        .as_ref()
        .is_some_and(|annotations| annotations.contains_key("kubernetes.io/config.mirror"))
    {
        target = target.as_mirror();
    }
    target
}

/// The toast a finished drain shows: how many pods left, and what stayed behind.
fn drain_message(node: &str, plan: &[(String, DrainStep)]) -> String {
    let mut evicted = 0usize;
    let mut skips: Vec<(SkipReason, usize)> = Vec::new();
    for (_, step) in plan {
        match step {
            DrainStep::Evict => evicted += 1,
            DrainStep::Skip(reason) => match skips.iter_mut().find(|(seen, _)| seen == reason) {
                Some((_, count)) => *count += 1,
                None => skips.push((*reason, 1)),
            },
        }
    }
    let mut message = format!(
        "drained {evicted} {} from node {node}",
        if evicted == 1 { "pod" } else { "pods" }
    );
    if !skips.is_empty() {
        let skipped: Vec<String> = skips
            .iter()
            .map(|(reason, count)| format!("{count} {}", skip_noun(*reason, *count)))
            .collect();
        message.push_str(&format!(", skipped {}", skipped.join(", ")));
    }
    message
}

/// How one skip reason is named in the toast, singular for a count of one.
fn skip_noun(reason: SkipReason, count: usize) -> &'static str {
    match (reason, count == 1) {
        (SkipReason::DaemonSet, true) => "DaemonSet pod",
        (SkipReason::DaemonSet, false) => "DaemonSet pods",
        (SkipReason::MirrorPod, true) => "mirror pod",
        (SkipReason::MirrorPod, false) => "mirror pods",
        (SkipReason::EmptyDirData, true) => "pod holding emptyDir data",
        (SkipReason::EmptyDirData, false) => "pods holding emptyDir data",
        (SkipReason::LocalStorage, true) => "pod mounting local storage",
        (SkipReason::LocalStorage, false) => "pods mounting local storage",
    }
}

/// Seconds since the epoch, for turning `date` printer columns into an age.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// A DNS-safe Job name for a manual CronJob run: the CronJob's name lowercased and reduced
/// to `[a-z0-9-]`, truncated so the `-<timestamp>` suffix keeps the whole label under 63 chars.
fn trigger_job_name(cronjob: &str, timestamp: u64) -> String {
    let suffix = format!("-{timestamp}");
    let max_base = 63usize.saturating_sub(suffix.len());
    let mut base = String::new();
    let mut last_dash = false;
    for ch in cronjob.chars() {
        let next = if ch.is_ascii_alphanumeric() {
            last_dash = false;
            ch.to_ascii_lowercase()
        } else if !last_dash && !base.is_empty() {
            last_dash = true;
            '-'
        } else {
            continue;
        };
        if base.len() >= max_base {
            break;
        }
        base.push(next);
    }
    let base = base.trim_end_matches('-');
    let base = if base.is_empty() { "job" } else { base };
    format!("{base}{suffix}")
}

/// Runs `fut`, turning a timeout or a cluster error into `None` and logging the reason.
async fn timed<F, T>(fut: F) -> Option<T>
where
    F: std::future::Future<Output = Result<T, kube::Error>>,
{
    match tokio::time::timeout(QUERY_TIMEOUT, fut).await {
        Ok(Ok(value)) => Some(value),
        Ok(Err(error)) => {
            tracing::warn!(%error, "cluster query failed");
            None
        }
        Err(_) => {
            tracing::warn!("cluster query timed out");
            None
        }
    }
}

/// Like [`timed`], but silent: the background sampler must not log-spam on a cluster
/// that does not serve the metrics API.
async fn quiet<F, T>(fut: F) -> Option<T>
where
    F: std::future::Future<Output = Result<T, kube::Error>>,
{
    tokio::time::timeout(QUERY_TIMEOUT, fut).await.ok()?.ok()
}

/// Lists every object of a typed kind, cluster-wide, in one page.
async fn list_all<K>(client: kube::Client) -> Result<Vec<K>, kube::Error>
where
    K: kube::Resource<DynamicType = ()> + Clone + serde::de::DeserializeOwned + std::fmt::Debug,
{
    let api: Api<K> = Api::all(client);
    let list = api.list(&ListParams::default()).await?;
    Ok(list.items)
}

/// Live usage as the metrics API reports it, keyed `namespace/name`.
#[derive(Default)]
struct Usage {
    cpu: BTreeMap<String, f64>,
    mem: BTreeMap<String, f64>,
}

/// CPU and memory per pod from `metrics.k8s.io/v1beta1/PodMetrics`.
///
/// The API is optional on a cluster, so a missing API is an error the caller turns into
/// "no source" rather than a failure of the page.
async fn fetch_pod_usage(client: kube::Client) -> Result<Usage, kube::Error> {
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "PodMetrics"),
        "pods",
    );
    let items = Api::<DynamicObject>::all_with(client, &resource)
        .list(&ListParams::default())
        .await?
        .items;
    let mut usage = Usage::default();
    for item in &items {
        let Some(key) = metric_key(item) else {
            continue;
        };
        let containers = item
            .data
            .pointer("/containers")
            .and_then(|value| value.as_array());
        let mut cpu = 0.0;
        let mut mem = 0.0;
        for container in containers.into_iter().flatten() {
            cpu += container
                .pointer("/usage/cpu")
                .and_then(|value| value.as_str())
                .and_then(parse_quantity)
                .unwrap_or(0.0);
            mem += container
                .pointer("/usage/memory")
                .and_then(|value| value.as_str())
                .and_then(parse_quantity)
                .unwrap_or(0.0);
        }
        usage.cpu.insert(key.clone(), cpu);
        usage.mem.insert(key, mem);
    }
    Ok(usage)
}

/// Cluster-wide usage from `NodeMetrics`, for the overview's aggregate charts.
async fn fetch_node_usage(client: kube::Client) -> Result<Usage, kube::Error> {
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("metrics.k8s.io", "v1beta1", "NodeMetrics"),
        "nodes",
    );
    let items = Api::<DynamicObject>::all_with(client, &resource)
        .list(&ListParams::default())
        .await?
        .items;
    let mut usage = Usage::default();
    for item in &items {
        let Some(name) = item.metadata.name.clone() else {
            continue;
        };
        let cpu = item
            .data
            .pointer("/usage/cpu")
            .and_then(|value| value.as_str())
            .and_then(parse_quantity)
            .unwrap_or(0.0);
        let mem = item
            .data
            .pointer("/usage/memory")
            .and_then(|value| value.as_str())
            .and_then(parse_quantity)
            .unwrap_or(0.0);
        usage.cpu.insert(name.clone(), cpu);
        usage.mem.insert(name, mem);
    }
    Ok(usage)
}

/// `namespace/name` for a namespaced metrics item; `None` when the item says neither.
fn metric_key(item: &DynamicObject) -> Option<String> {
    let name = item.metadata.name.clone()?;
    Some(match item.metadata.namespace.clone() {
        Some(namespace) => format!("{namespace}/{name}"),
        None => name,
    })
}

/// Namespace and name of an object's metadata, when both are non-empty.
fn meta_ns_name(
    meta: &k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta,
) -> Option<(&str, &str)> {
    let namespace = meta.namespace.as_deref()?;
    let name = meta.name.as_deref()?;
    (!namespace.is_empty() && !name.is_empty()).then_some((namespace, name))
}

/// Namespace and name of a pod, when both are non-empty.
fn pod_ns_name(pod: &Pod) -> Option<(&str, &str)> {
    meta_ns_name(&pod.metadata)
}

/// Container names declared on a pod.
fn pod_containers(pod: &Pod) -> Vec<String> {
    pod.spec
        .as_ref()
        .map(|spec| spec.containers.iter().map(|c| c.name.clone()).collect())
        .unwrap_or_default()
}

/// Whether a pod reports the Running phase.
fn pod_running(pod: &Pod) -> bool {
    pod.status
        .as_ref()
        .and_then(|status| status.phase.as_deref())
        == Some("Running")
}

/// Add-menu sub-line for a pod row: `namespace · node`, or the namespace alone.
fn pod_subtitle(pod: &Pod, namespace: &str) -> String {
    match pod
        .spec
        .as_ref()
        .and_then(|spec| spec.node_name.as_deref())
        .filter(|node| !node.is_empty())
    {
        Some(node) => format!("{namespace} · {node}"),
        None => namespace.to_owned(),
    }
}

/// Whether a pod's labels or name prefix tie it to a deployment when owner refs are absent.
fn pod_matches_name(pod: &Pod, workload: &str) -> bool {
    let labelled = pod
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get("app"))
        .is_some_and(|app| app == workload);
    let prefixed = pod
        .metadata
        .name
        .as_deref()
        .is_some_and(|name| name.starts_with(&format!("{workload}-")));
    labelled || prefixed
}

/// Whether a pod's controller owner is the named workload kind in that namespace.
fn owned_by(pod: &Pod, namespace: &str, kind: &str, name: &str) -> bool {
    pod_ns_name(pod).is_some_and(|(pod_ns, _)| pod_ns == namespace)
        && controller_owner(pod)
            .is_some_and(|(owner_kind, owner)| owner_kind == kind && owner == name)
}

/// Best pod target from sorted pods: the first Running one, else the first.
fn best_pod<'a>(pods: &[&'a Pod], matches: impl Fn(&Pod) -> bool) -> Option<&'a Pod> {
    let candidates: Vec<&Pod> = pods.iter().copied().filter(|pod| matches(pod)).collect();
    candidates
        .iter()
        .copied()
        .find(|pod| pod_running(pod))
        .or_else(|| candidates.first().copied())
}

/// Status pill text for a Job row.
fn job_status(job: &Job) -> Option<String> {
    let status = job.status.as_ref()?;
    if status.failed.unwrap_or(0) > 0 {
        Some("Failed".to_owned())
    } else if status.succeeded.unwrap_or(0) > 0 {
        Some("Complete".to_owned())
    } else if status.active.unwrap_or(0) > 0 {
        Some("Active".to_owned())
    } else {
        None
    }
}

/// Appends one workload row whose target pod resolved to a real pod.
fn push_workload_choice(
    choices: &mut Vec<DockChoice>,
    pod: &Pod,
    kind: &str,
    prefix: &str,
    workload: &str,
    status: Option<String>,
) {
    let Some((namespace, name)) = pod_ns_name(pod) else {
        return;
    };
    choices.push(DockChoice {
        id: format!("{prefix}/{namespace}/{workload}"),
        name: name.to_owned(),
        namespace: namespace.to_owned(),
        containers: pod_containers(pod),
        workload_kind: kind.to_owned(),
        workload_name: workload.to_owned(),
        subtitle: format!("{namespace} · {name}"),
        status,
    });
}

/// The controlling owner reference of a pod, when one names it.
fn controller_owner(pod: &Pod) -> Option<(&str, &str)> {
    pod.metadata
        .owner_references
        .as_ref()?
        .iter()
        .find_map(|owner| {
            (owner.controller == Some(true)).then_some((owner.kind.as_str(), owner.name.as_str()))
        })
}

/// Namespace/name pairs of ReplicaSets owned by a Deployment.
fn replica_sets_owned_by_deployments(sets: &[ReplicaSet]) -> BTreeSet<(String, String)> {
    sets.iter()
        .filter(|set| {
            set.metadata
                .owner_references
                .as_ref()
                .is_some_and(|owners| {
                    owners
                        .iter()
                        .any(|owner| owner.kind == "Deployment" && owner.controller == Some(true))
                })
        })
        .filter_map(|set| Some((set.metadata.namespace.clone()?, set.metadata.name.clone()?)))
        .collect()
}

/// Namespace/name pairs of ReplicaSets owned by one named Deployment. The summary can
/// count every Deployment-owned ReplicaSet, but a Deployment row's Logs action must only
/// resolve pods belonging to that one Deployment.
fn replica_sets_owned_by_deployment(
    sets: &[ReplicaSet],
    deployment: &str,
) -> BTreeSet<(String, String)> {
    sets.iter()
        .filter(|set| {
            set.metadata
                .owner_references
                .as_ref()
                .is_some_and(|owners| {
                    owners.iter().any(|owner| {
                        owner.kind == "Deployment"
                            && owner.controller == Some(true)
                            && owner.name == deployment
                    })
                })
        })
        .filter_map(|set| Some((set.metadata.namespace.clone()?, set.metadata.name.clone()?)))
        .collect()
}

/// Whether a pod belongs to the workload list the summary is aggregating. Pods and
/// namespaces use every pod; workload kinds count only pods their controllers own, so
/// a deployments summary cannot report a DaemonSet's usage.
fn pod_belongs_to(
    kind_key: &str,
    pod: &Pod,
    owned_replicasets: &BTreeSet<(String, String)>,
) -> bool {
    match kind_key {
        "pods" | "namespaces" => true,
        "deployments" => match controller_owner(pod) {
            Some(("ReplicaSet", name)) => {
                let namespace = pod.metadata.namespace.as_deref().unwrap_or_default();
                owned_replicasets.contains(&(namespace.to_owned(), name.to_owned()))
            }
            _ => false,
        },
        "statefulsets" => matches!(controller_owner(pod), Some(("StatefulSet", _))),
        "daemonsets" => matches!(controller_owner(pod), Some(("DaemonSet", _))),
        _ => false,
    }
}

/// Attaches per-object metric history to rows of the measured list kinds. The key carries
/// `None` namespace for cluster-scoped objects; absent history leaves the row without a
/// trend rather than inventing one.
fn attach_history_trends(rows: &mut [Row], kind: &str, series_for: impl Fn(&MetricKey) -> Vec<u8>) {
    if kind == "pods" || !openkite_ui::table::trend_kinds(kind) {
        return;
    }
    for row in rows {
        let key = MetricKey::object(kind, row.namespace.as_deref(), &row.name, "CPU");
        let samples = series_for(&key);
        row.trend = if samples.is_empty() {
            None
        } else {
            Some(Series::with_samples(samples))
        };
    }
}

/// Pod rows for both the overview board and the pods table. Columns mirror
/// `crates/openkite-ui/src/table_columns.rs`'s `pods` entry; no new columns invented.
fn pod_rows(pods: &[Pod], usage: &Usage, visible: bool) -> Vec<Row> {
    let now = now_secs();
    pods.iter()
        .map(|pod| {
            let name = pod.metadata.name.clone().unwrap_or_default();
            let namespace = pod.metadata.namespace.clone().unwrap_or_default();
            let status = pod
                .status
                .as_ref()
                .and_then(|status| status.phase.clone())
                .unwrap_or_default();
            let container_statuses = pod
                .status
                .as_ref()
                .and_then(|status| status.container_statuses.as_ref());
            let (ready_count, total, restarts) = container_statuses
                .map(|statuses| {
                    let ready = statuses.iter().filter(|cs| cs.ready).count();
                    let total = statuses.len();
                    let restarts: i32 = statuses.iter().map(|cs| cs.restart_count).sum();
                    (ready, total, restarts)
                })
                .unwrap_or((0, 0, 0));
            let qos = pod
                .status
                .as_ref()
                .and_then(|status| status.qos_class.clone())
                .unwrap_or_default();
            let node = pod
                .spec
                .as_ref()
                .and_then(|spec| spec.node_name.clone())
                .unwrap_or_default();
            let controller = pod
                .metadata
                .owner_references
                .as_ref()
                .and_then(|owners| {
                    owners
                        .iter()
                        .find(|owner| owner.controller.unwrap_or(false))
                })
                .map(|owner| format!("{}/{}", owner.kind, owner.name))
                .unwrap_or_default();

            let key = format!("{namespace}/{name}");
            let pct = pod_is_active(pod)
                .then(|| {
                    usage
                        .cpu
                        .get(&key)
                        .copied()
                        .and_then(|used| percent(used, pod_cpu_request(pod)))
                })
                .flatten();
            let mut row = Row::new(format!("pod/{namespace}/{name}"), name.clone())
                .with_namespace(&namespace)
                .with_cell("status", status)
                .with_cell("ready", format!("{ready_count}/{total}"))
                .with_cell("restarts", restarts.to_string())
                .with_cell("ctrl", controller)
                .with_cell("node", node)
                .with_cell("qos", qos)
                .with_cell("age", age_of(pod.metadata.creation_timestamp.as_ref()));
            // A hidden trend column draws nothing; a pod without usage keeps no history.
            if visible && pct.is_some() {
                let samples = metric_history::series(
                    &MetricKey::pod(&namespace, &name, "CPU"),
                    Range::OneHour,
                    now,
                );
                if !samples.is_empty() {
                    row = row.with_trend(Series::with_samples(samples));
                }
            }
            row
        })
        .collect()
}

/// Node rows for the overview board's node widget. Utilisation comes from live
/// `NodeMetrics` as a share of allocatable; `None` when that node has no reading.
fn node_rows(nodes: &[Node], usage: &Usage) -> Vec<NodeRow> {
    nodes
        .iter()
        .map(|node| {
            let name = node.metadata.name.clone().unwrap_or_default();
            let ready = node
                .status
                .as_ref()
                .and_then(|status| status.conditions.as_ref())
                .and_then(|conditions| {
                    conditions
                        .iter()
                        .find(|condition| condition.type_ == "Ready")
                })
                .map(|condition| condition.status == "True")
                .unwrap_or(false);
            let cordoned = node
                .spec
                .as_ref()
                .and_then(|spec| spec.unschedulable)
                .unwrap_or(false);

            let allocatable = |key: &str| -> f64 {
                node.status
                    .as_ref()
                    .and_then(|status| status.allocatable.as_ref())
                    .and_then(|entries| entries.get(key))
                    .and_then(|quantity| parse_quantity(&quantity.0))
                    .unwrap_or(0.0)
            };
            let pct = |used: Option<f64>, total: f64| -> Option<u8> {
                let used = used?;
                if total <= 0.0 {
                    return None;
                }
                Some(((used / total) * 100.0).round().clamp(0.0, 100.0) as u8)
            };
            let cpu_pct = pct(usage.cpu.get(&name).copied(), allocatable("cpu"));
            let mem_pct = pct(usage.mem.get(&name).copied(), allocatable("memory"));

            let roles = node
                .metadata
                .labels
                .as_ref()
                .map(|labels| {
                    let mut roles: Vec<String> = labels
                        .iter()
                        .filter_map(|(key, value)| {
                            if key.starts_with("node-role.kubernetes.io/") {
                                let role = key.trim_start_matches("node-role.kubernetes.io/");
                                if role.is_empty() {
                                    Some(value.clone())
                                } else {
                                    Some(role.to_owned())
                                }
                            } else if key == "kubernetes.io/role" {
                                Some(value.clone())
                            } else {
                                None
                            }
                        })
                        .filter(|role| !role.is_empty())
                        .collect();
                    roles.sort();
                    roles.dedup();
                    roles
                })
                .unwrap_or_default();
            let note = if !ready {
                "NotReady".to_owned()
            } else if cordoned {
                "Cordoned".to_owned()
            } else if roles.is_empty() {
                "Ready".to_owned()
            } else {
                roles.join(", ")
            };

            NodeRow {
                id: format!("node/{name}"),
                name,
                cpu_pct,
                mem_pct,
                note,
                degraded: !ready || cordoned,
            }
        })
        .collect()
}

/// Deployment ready/desired replica counts for the degraded-workloads tile.
fn deployment_rows(deployments: &[Deployment]) -> Vec<DeploymentRow> {
    deployments
        .iter()
        .map(|deployment| {
            let want = deployment.spec.replicas.unwrap_or(1).max(0) as usize;
            let have = deployment
                .status
                .as_ref()
                .and_then(|status| status.ready_replicas)
                .unwrap_or(0)
                .max(0) as usize;
            DeploymentRow {
                name: deployment.metadata.name.clone().unwrap_or_default(),
                namespace: deployment.metadata.namespace.clone().unwrap_or_default(),
                have,
                want,
            }
        })
        .collect()
}

/// Newest-first event rows; the board lists the full event set, never a 20-row cap.
fn event_rows(events: &[Event]) -> Vec<EventRow> {
    let mut sorted: Vec<&Event> = events.iter().collect();
    sorted.sort_by_key(|event| std::cmp::Reverse(event_time(event)));
    sorted
        .into_iter()
        .map(|event| {
            let involved = &event.involved_object;
            let kind = involved.kind.clone().unwrap_or_default();
            let name = involved.name.clone().unwrap_or_default();
            let target = if kind.is_empty() || name.is_empty() {
                None
            } else {
                let lower = kind.to_lowercase();
                Some(match involved.namespace.as_deref() {
                    Some(ns) if !ns.is_empty() => format!("{lower}/{ns}/{name}"),
                    _ => format!("{lower}/{name}"),
                })
            };
            let object = if kind.is_empty() {
                name.clone()
            } else {
                format!("{kind}/{name}")
            };
            EventRow {
                target,
                kind: event.type_.clone().unwrap_or_default(),
                reason: event.reason.clone().unwrap_or_default(),
                object,
                message: event.message.clone().unwrap_or_default(),
                age: age_of(event_time_ref(event)),
            }
        })
        .collect()
}

/// The timestamp an event's age is measured from: last observation, then the event
/// object's own creation.
fn event_time_ref(event: &Event) -> Option<&Time> {
    event
        .last_timestamp
        .as_ref()
        .or(event.metadata.creation_timestamp.as_ref())
}

/// Owned copy of [`event_time_ref`], so sort keys do not borrow from the sorted slice.
fn event_time(event: &Event) -> Option<Time> {
    event_time_ref(event).cloned()
}

/// Age of an object from its creation (or last-observation) timestamp, kubectl-style:
/// `12s`, `5m`, `3h`, `9d`, `14d`, `2y`. Empty when the timestamp is absent.
fn age_of(time: Option<&Time>) -> String {
    let Some(time) = time else {
        return String::new();
    };
    let then = time.0.as_second();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(then);
    units(now.saturating_sub(then).max(0))
}

/// Age of an aggregated row, whose last observation is milliseconds since the epoch.
fn age_of_millis(millis: Option<u64>) -> String {
    let Some(millis) = millis else {
        return String::new();
    };
    let now = openkite_engine::events::now_millis();
    units(now.saturating_sub(millis) as i64 / 1000)
}

/// First-to-last observation of an aggregated row, e.g. `40s`; empty when it never repeated.
fn span_of(first: Option<u64>, last: Option<u64>) -> String {
    match (first, last) {
        (Some(first), Some(last)) if last > first => units((last - first) as i64 / 1000),
        _ => String::new(),
    }
}

/// kubectl-style duration: `40s`, `5m`, `2h`, `3d`, `400d` — capped at days, matching the
/// frozen design's events age (`docs/reference/opendesign-console/openkite-console.js:3597`
/// never reaches a year unit either). Delegates to [`openkite_ui::format_age`], the one age
/// formatter the whole console uses, instead of keeping its own copy of the unit buckets.
/// Callers only ever pass a non-negative, already-clamped difference, so the `None`/negative
/// branch of `format_age` never triggers here.
fn units(seconds: i64) -> String {
    openkite_ui::format_age(Some(seconds))
}

/// The object detail the inspector renders: containers and manifest off the raw object,
/// plus every Event the apiserver listed for its uid.
///
/// The Events list uses full-history aggregation (`without_window`), not the 15-minute
/// aggregation `/events` renders. The sidebar's Events tab belongs to one object and must
/// keep Events of any age; the `/events` table keeps the live recent window.
fn object_detail_from(
    raw: &serde_json::Value,
    events: &[Event],
    metrics: Option<DetailMetrics>,
    note: Option<String>,
) -> ObjectDetail {
    let yaml = manifest_yaml(raw);
    ObjectDetail {
        containers: containers_from(raw),
        // An empty render is a failed render: the pane says "pending" rather than
        // claiming a manifest it cannot show.
        yaml: (!yaml.is_empty()).then_some(yaml),
        events: detail_events(events),
        metrics,
        note,
        labels: string_map(raw.pointer("/metadata/labels")),
        annotations: string_map(raw.pointer("/metadata/annotations")),
        conditions: conditions_from(raw),
        scheduling: scheduling_from(raw),
        props: Vec::new(),
        related: Vec::new(),
        resources: Vec::new(),
        instances: Vec::new(),
        schema: Vec::new(),
    }
}

fn string_map(value: Option<&serde_json::Value>) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = value
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|text| (key.clone(), text.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn conditions_from(raw: &serde_json::Value) -> Vec<(String, bool)> {
    raw.pointer("/status/conditions")
        .and_then(serde_json::Value::as_array)
        .map(|conditions| {
            conditions
                .iter()
                .filter_map(|condition| {
                    let name = condition
                        .get("type")
                        .and_then(serde_json::Value::as_str)?
                        .to_owned();
                    let ok =
                        condition.get("status").and_then(serde_json::Value::as_str) == Some("True");
                    Some((name, ok))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn scheduling_from(raw: &serde_json::Value) -> Scheduling {
    let spec = raw
        .pointer("/spec/template/spec")
        .or_else(|| raw.pointer("/spec"));
    let Some(spec) = spec else {
        return Scheduling::default();
    };
    let tolerations = spec
        .pointer("/tolerations")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let key = item
                        .get("key")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default();
                    let value = item.get("value").and_then(serde_json::Value::as_str);
                    let effect = item.get("effect").and_then(serde_json::Value::as_str);
                    if key.is_empty() && value.is_none() && effect.is_none() {
                        return None;
                    }
                    let mut text = key.to_owned();
                    if let Some(value) = value {
                        text.push('=');
                        text.push_str(value);
                    }
                    if let Some(effect) = effect {
                        text.push(':');
                        text.push_str(effect);
                    }
                    Some(text)
                })
                .collect()
        })
        .unwrap_or_default();
    let affinity = spec
        .pointer("/affinity")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            let mut names: Vec<&str> = map.keys().map(String::as_str).collect();
            names.sort_unstable();
            names.join(", ")
        });
    Scheduling {
        node: spec
            .get("nodeName")
            .and_then(serde_json::Value::as_str)
            .filter(|name| !name.is_empty())
            .map(str::to_owned),
        node_selector: string_map(spec.get("nodeSelector")),
        tolerations,
        affinity,
    }
}

struct CrdResource {
    resource: ApiResource,
}

fn crd_resource(raw: &serde_json::Value) -> Option<CrdResource> {
    let group = raw
        .pointer("/spec/group")
        .and_then(serde_json::Value::as_str)?;
    let plural = raw
        .pointer("/spec/names/plural")
        .and_then(serde_json::Value::as_str)?;
    let kind = raw
        .pointer("/spec/names/kind")
        .and_then(serde_json::Value::as_str)?;
    let versions = raw
        .pointer("/spec/versions")
        .and_then(serde_json::Value::as_array);
    let version = versions
        .and_then(|versions| {
            versions
                .iter()
                .find(|version| {
                    version.get("storage").and_then(serde_json::Value::as_bool) == Some(true)
                })
                .or_else(|| versions.first())
        })
        .and_then(|version| version.get("name").and_then(serde_json::Value::as_str))
        .or_else(|| {
            raw.pointer("/spec/version")
                .and_then(serde_json::Value::as_str)
        })?;
    let resource = ApiResource::from_gvk_with_plural(
        &GroupVersionKind {
            group: group.to_owned(),
            version: version.to_owned(),
            kind: kind.to_owned(),
        },
        plural,
    );
    Some(CrdResource { resource })
}

fn populate_crd_detail(detail: &mut ObjectDetail, raw: &serde_json::Value) {
    let mut props = Vec::new();
    for (label, pointer) in [
        ("Group", "/spec/group"),
        ("Kind", "/spec/names/kind"),
        ("Plural", "/spec/names/plural"),
        ("Scope", "/spec/scope"),
    ] {
        if let Some(value) = raw.pointer(pointer).and_then(serde_json::Value::as_str) {
            props.push((label.to_owned(), value.to_owned()));
        }
    }
    if let Some(versions) = raw
        .pointer("/spec/versions")
        .and_then(serde_json::Value::as_array)
    {
        let listed: Vec<String> = versions
            .iter()
            .filter_map(|version| {
                let name = version.get("name").and_then(serde_json::Value::as_str)?;
                let storage =
                    version.get("storage").and_then(serde_json::Value::as_bool) == Some(true);
                Some(if storage {
                    format!("{name} (storage)")
                } else {
                    name.to_owned()
                })
            })
            .collect();
        if !listed.is_empty() {
            props.push(("Versions".to_owned(), listed.join(", ")));
        }
    }
    if let Some(version) = raw
        .pointer("/spec/version")
        .and_then(serde_json::Value::as_str)
    {
        props.push(("Version".to_owned(), version.to_owned()));
    }
    detail.props = props;
}

fn crd_schema(raw: &serde_json::Value) -> Vec<SchemaNode> {
    let Some(versions) = raw
        .pointer("/spec/versions")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    let version = versions
        .iter()
        .find(|version| version.get("storage").and_then(serde_json::Value::as_bool) == Some(true))
        .or_else(|| versions.first());
    let Some(schema) = version.and_then(|version| version.pointer("/schema/openAPIV3Schema"))
    else {
        return Vec::new();
    };
    let root = schema_node("spec", schema);
    vec![root]
}

fn schema_node(name: &str, value: &serde_json::Value) -> SchemaNode {
    let ty = value
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("object")
        .to_owned();
    let description = value
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut children = Vec::new();
    if let Some(properties) = value
        .get("properties")
        .and_then(serde_json::Value::as_object)
    {
        let mut keys: Vec<&String> = properties.keys().collect();
        keys.sort();
        for key in keys {
            if let Some(property) = properties.get(key) {
                children.push(schema_node(key, property));
            }
        }
    }
    if let Some(items) = value.get("items") {
        children.push(schema_node("[]", items));
    }
    SchemaNode::new(name, ty, description).with_children(children)
}

async fn related_pods(
    client: &kube::Client,
    namespace: &str,
    raw: &serde_json::Value,
) -> Vec<ResourceLink> {
    let uid = raw
        .pointer("/metadata/uid")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if uid.is_empty() {
        return Vec::new();
    }
    let api: Api<Pod> = Api::namespaced(client.clone(), namespace);
    let Some(pods) = timed(api.list(&ListParams::default())).await else {
        return Vec::new();
    };
    let mut links: Vec<ResourceLink> = pods
        .items
        .into_iter()
        .filter(|pod| {
            pod.metadata
                .owner_references
                .as_ref()
                .is_some_and(|owners| owners.iter().any(|owner| owner.uid == uid))
        })
        .filter_map(|pod| {
            let name = pod.metadata.name?;
            let status = pod.status.as_ref().and_then(|status| status.phase.clone());
            Some(ResourceLink {
                id: format!("/workloads/pods?select={namespace}/{name}"),
                label: name,
                status,
            })
        })
        .collect();
    links.sort_by(|a, b| a.label.cmp(&b.label));
    links
}

/// Maps raw Events into the wire detail's Events list, retaining all history.
fn detail_events(events: &[Event]) -> Vec<DetailEvent> {
    let now = openkite_engine::events::now_millis();
    inspector_event_rows(openkite_engine::events::aggregate_all_rows(events, now))
        .iter()
        .map(DetailEvent::from_event)
        .collect()
}

/// Collapses raw events into the rows the `/events` view renders: one row per cause inside
/// the 15-minute aggregation window, newest first, carrying its occurrence count and
/// observed span.
fn aggregated_event_rows(events: &[Event]) -> Vec<openkite_ui::inspector::Event> {
    inspector_event_rows(aggregated_events(events))
}

/// Flattens engine event rows into the inspector's event shape.
fn inspector_event_rows(
    rows: Vec<openkite_engine::projection::Row>,
) -> Vec<openkite_ui::inspector::Event> {
    rows.into_iter()
        .filter_map(|row| {
            let openkite_engine::projection::RowStatus::Event(status) = row.status else {
                return None;
            };
            Some(openkite_ui::inspector::Event {
                kind: status
                    .type_
                    .filter(|kind| !kind.is_empty())
                    .unwrap_or_else(|| "Normal".to_owned()),
                reason: status.reason.unwrap_or_default(),
                message: status.message.unwrap_or_default(),
                age: age_of_millis(status.last_seen),
                count: status.count.unwrap_or(1).max(0) as u32,
                span: span_of(status.first_seen, status.last_seen),
            })
        })
        .collect()
}

/// The 15-minute aggregation `/events` renders, still in its engine shape: `/events` needs
/// the involved object's kind, name and namespace, which the UI `Event` drops. The object
/// detail sidebar deliberately does not use this path; it calls
/// [`openkite_engine::events::aggregate_all_rows`] so older Events stay visible.
fn aggregated_events(events: &[Event]) -> Vec<openkite_engine::projection::Row> {
    let now = openkite_engine::events::now_millis();
    let mut aggregator = openkite_engine::events::EventAggregator::new();
    for event in events {
        aggregator.observe(event, now);
    }
    aggregator.expire(now);

    aggregator
        .rows()
        .into_iter()
        .filter(|row| matches!(row.status, openkite_engine::projection::RowStatus::Event(_)))
        .collect()
}

/// Cluster-wide usage, measured as sampled node usage against node allocatable.
///
/// What the overview's charts draw from: the source that answered, the default band, and
/// one window per selectable range read from the background sampler's timestamped history.
/// A range without enough stored history stays empty; no request-pressure fallback.
fn metrics_view(pods: &[Pod], usage_answered: bool) -> MetricsView {
    let mut probe = SourceProbe::default();
    for pod in pods {
        probe.observe(
            pod.metadata.namespace.as_deref().unwrap_or_default(),
            pod.metadata.name.as_deref().unwrap_or_default(),
            pod.status
                .as_ref()
                .and_then(|status| status.phase.as_deref())
                == Some("Running"),
        );
    }
    let source = if usage_answered {
        MetricSource::MetricsServer
    } else {
        probe.detect()
    };
    let mut view = MetricsView {
        source,
        ..MetricsView::default()
    };
    let now = now_secs();
    for (label, metric) in [("CPU", "cpu"), ("Memory", "mem")] {
        let key = MetricKey::cluster(label);
        for range in [Range::OneHour, Range::SixHours, Range::OneDay] {
            let (pct, samples) = metric_history::window(&key, range, now);
            if pct.is_some() {
                for sample in samples {
                    view.offer(range.id(), metric, sample);
                }
            }
        }
    }
    view
}

/// Real per-namespace CPU/memory windows from the background sampler, on the same
/// active-sampled-pod request basis as the namespace usage summaries. A namespace without
/// enough history keeps empty windows rather than falling back to the cluster chart.
fn namespace_metrics(
    pods: &[Pod],
    pod_usage: &Usage,
    source: MetricSource,
    threshold: openkite_ui::metrics::Threshold,
) -> Vec<(String, MetricsView)> {
    let (cpu_ns, mem_ns) = namespace_usage(pods, pod_usage);
    let mut namespaces: Vec<String> = cpu_ns.keys().chain(mem_ns.keys()).cloned().collect();
    namespaces.sort();
    namespaces.dedup();
    let now = now_secs();

    let mut out = Vec::new();
    for namespace in namespaces {
        let mut view = MetricsView {
            source,
            threshold,
            ..MetricsView::default()
        };
        for range in [Range::OneHour, Range::SixHours, Range::OneDay] {
            for (label, metric) in [("CPU", "cpu"), ("Memory", "mem")] {
                let (pct, samples) = metric_history::window(
                    &MetricKey::namespace_summary(&namespace, label),
                    range,
                    now,
                );
                if pct.is_some() {
                    for sample in samples {
                        view.offer(range.id(), metric, sample);
                    }
                }
            }
        }
        out.push((namespace, view));
    }
    out
}

/// Sums usage and the allocatable of those same nodes for `key`, using only nodes that
/// actually reported a sample for that resource. `None` when no node reported one, so
/// callers never turn a missing resource into a fabricated 0.
fn sampled_node_totals(nodes: &[Node], usage: &Usage, key: &str) -> Option<(f64, f64)> {
    let by_node = if key == "cpu" { &usage.cpu } else { &usage.mem };
    let mut sampled = false;
    let mut used = 0.0;
    let mut total = 0.0;
    for node in nodes {
        let name = node.metadata.name.as_deref().unwrap_or_default();
        let Some(sample) = by_node.get(name).copied() else {
            continue;
        };
        sampled = true;
        used += sample;
        total += node
            .status
            .as_ref()
            .and_then(|status| status.allocatable.as_ref())
            .and_then(|entries| entries.get(key))
            .and_then(|quantity| parse_quantity(&quantity.0))
            .unwrap_or(0.0);
    }
    sampled.then_some((used, total))
}

/// Cluster usage as a share of allocatable, from `NodeMetrics` and the node list. `None`
/// when no node reported a sample for that resource or the sampled nodes report no
/// allocatable total, which leaves the caller's fallback in charge rather than plotting
/// a fabricated zero.
fn aggregate_pct(nodes: &[Node], usage: &Usage, key: &str) -> Option<u8> {
    let (used, total) = sampled_node_totals(nodes, usage, key)?;
    percent(used, total)
}

struct Pressure {
    cpu_used: f64,
    cpu_total: f64,
    mem_used: f64,
    mem_total: f64,
    pod_slots: f64,
}

impl Pressure {
    fn read(nodes: &[Node], pods: &[Pod]) -> Self {
        let allocatable = |key: &str| -> f64 {
            nodes
                .iter()
                .filter_map(|node| node.status.as_ref())
                .filter_map(|status| status.allocatable.as_ref())
                .filter_map(|entries| entries.get(key))
                .filter_map(|quantity| parse_quantity(&quantity.0))
                .sum()
        };
        let active = || pods.iter().filter(|pod| pod_is_active(pod));
        Pressure {
            cpu_used: active().map(pod_cpu_request).sum(),
            cpu_total: allocatable("cpu"),
            mem_used: active().map(pod_memory_request).sum(),
            mem_total: allocatable("memory"),
            pod_slots: allocatable("pods"),
        }
    }

    fn cpu_pct(&self) -> Option<u8> {
        percent(self.cpu_used, self.cpu_total)
    }

    fn mem_pct(&self) -> Option<u8> {
        percent(self.mem_used, self.mem_total)
    }

    /// One gauge per capacity kind the cluster reports; kinds with no allocatable total
    /// (a cluster that reports none, or a failed node list) are omitted rather than shown
    /// as `0 / 0`.
    fn gauges(&self, pods: usize) -> Vec<CapacityGauge> {
        [
            gauge(
                "CPU requests",
                format!("{:.1} / {:.0} cores", self.cpu_used, self.cpu_total),
                self.cpu_used,
                self.cpu_total,
            ),
            gauge(
                "Memory requests",
                format!(
                    "{:.0} / {:.0} GiB",
                    self.mem_used / GIB,
                    self.mem_total / GIB
                ),
                self.mem_used,
                self.mem_total,
            ),
            gauge(
                "Pods",
                format!("{} / {:.0}", pods, self.pod_slots),
                pods as f64,
                self.pod_slots,
            ),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Used-share of a total, rounded and clamped; `None` when there is no total to
/// measure against, so a missing denominator never reads as `0%`.
fn percent(used: f64, total: f64) -> Option<u8> {
    if total <= 0.0 {
        return None;
    }
    Some(((used / total) * 100.0).round().clamp(0.0, 100.0) as u8)
}

/// A gauge row, or `None` when the cluster reported no capacity to measure against.
fn gauge(label: &str, value: String, used: f64, total: f64) -> Option<CapacityGauge> {
    let pct = percent(used, total)?;
    Some(CapacityGauge {
        label: label.to_owned(),
        value,
        pct,
        tone: if pct >= 80 { "warn" } else { "" },
    })
}

/// CPU a pod has requested, in cores: the sum over app containers, floored by the
/// largest init container, which is how the scheduler accounts for it.
fn pod_cpu_request(pod: &Pod) -> f64 {
    let Some(spec) = pod.spec.as_ref() else {
        return 0.0;
    };
    let sum: f64 = spec.containers.iter().map(container_cpu).sum();
    let init = spec
        .init_containers
        .iter()
        .flatten()
        .map(container_cpu)
        .fold(0.0_f64, f64::max);
    sum.max(init)
}

/// Memory a pod has requested, in bytes; same accounting as [`pod_cpu_request`].
fn pod_memory_request(pod: &Pod) -> f64 {
    let Some(spec) = pod.spec.as_ref() else {
        return 0.0;
    };
    let sum: f64 = spec.containers.iter().map(container_memory).sum();
    let init = spec
        .init_containers
        .iter()
        .flatten()
        .map(container_memory)
        .fold(0.0_f64, f64::max);
    sum.max(init)
}

fn container_cpu(container: &k8s_openapi::api::core::v1::Container) -> f64 {
    container
        .resources
        .as_ref()
        .and_then(|resources| resources.requests.as_ref())
        .and_then(|requests| requests.get("cpu"))
        .and_then(|quantity| parse_quantity(&quantity.0))
        .unwrap_or(0.0)
}

fn container_memory(container: &k8s_openapi::api::core::v1::Container) -> f64 {
    container
        .resources
        .as_ref()
        .and_then(|resources| resources.requests.as_ref())
        .and_then(|requests| requests.get("memory"))
        .and_then(|quantity| parse_quantity(&quantity.0))
        .unwrap_or(0.0)
}

/// Parses a Kubernetes resource quantity into base units (cores, bytes). Returns `None`
/// for anything unparseable so a stray value counts as zero instead of poisoning a total.
fn parse_quantity(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(value) = raw.parse::<f64>() {
        return Some(value);
    }
    let split = raw
        .find(|character: char| character.is_ascii_alphabetic())
        .unwrap_or(raw.len());
    let (number, suffix) = raw.split_at(split);
    let value: f64 = number.parse().ok()?;
    let multiplier = match suffix {
        "n" => 1e-9,
        "u" => 1e-6,
        "m" => 1e-3,
        "k" => 1e3,
        "M" => 1e6,
        "G" => 1e9,
        "T" => 1e12,
        "P" => 1e15,
        "E" => 1e18,
        "Ki" => 1024.0,
        "Mi" => 1024.0f64.powi(2),
        "Gi" => GIB,
        "Ti" => 1024.0f64.powi(4),
        "Pi" => 1024.0f64.powi(5),
        "Ei" => 1024.0f64.powi(6),
        _ => return None,
    };
    Some(value * multiplier)
}

/// Per-namespace CPU usage in cores from real pod metrics; zero usage is
/// omitted and the result is sorted descending by CPU with name tie-breaks.
fn namespace_cpu(pods: &[Pod], usage: &Usage) -> Vec<(String, f64)> {
    let mut totals: BTreeMap<String, f64> = BTreeMap::new();
    for pod in pods {
        if !pod_is_active(pod) {
            continue;
        }
        let Some(namespace) = pod.metadata.namespace.as_deref() else {
            continue;
        };
        let Some(name) = pod.metadata.name.as_deref() else {
            continue;
        };
        let Some(cpu) = usage.cpu.get(&format!("{namespace}/{name}")).copied() else {
            continue;
        };
        if cpu > 0.0 {
            *totals.entry(namespace.to_owned()).or_default() += cpu;
        }
    }
    let mut rows: Vec<(String, f64)> = totals.into_iter().collect();
    rows.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    rows
}

/// Deterministic preference for a served API version: stable beats beta beats alpha, then
/// the newer major and higher prerelease ordinal win. Unknown shapes rank lowest.
fn version_rank(version: &str) -> (u32, u32, u32) {
    let Some(rest) = version.strip_prefix('v') else {
        return (0, 0, 0);
    };
    let split = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (major, suffix) = rest.split_at(split);
    let Ok(major) = major.parse::<u32>() else {
        return (0, 0, 0);
    };
    if suffix.is_empty() {
        return (3, major, 0);
    }
    if let Some(minor) = suffix.strip_prefix("beta") {
        return (2, major, minor.parse().unwrap_or(0));
    }
    if let Some(minor) = suffix.strip_prefix("alpha") {
        return (1, major, minor.parse().unwrap_or(0));
    }
    (0, 0, 0)
}

fn pick_preferred<'a>(
    entries: impl Iterator<Item = &'a CatalogueEntry>,
) -> Option<&'a CatalogueEntry> {
    entries.min_by(|a, b| {
        version_rank(&b.version)
            .cmp(&version_rank(&a.version))
            .then_with(|| a.version.cmp(&b.version))
    })
}

/// The one canonical mapping from a curated catalogue key to its served discovery entry.
///
/// A non-empty `group` narrows the candidates before any preference is applied. A key that is
/// itself a served plural wins; when curation also names a GVK for that key, the curated GVK is
/// preferred among plural matches (core `events` over `events.k8s.io`). Short curated keys
/// (`hpas`, `pvcs`, `pvs`, `crds`) fall through to the GVK map. Every remaining match picks the
/// preferred API version deterministically.
pub fn resolve_entry<'a>(
    entries: &'a [CatalogueEntry],
    key: &str,
    group: &str,
) -> Option<&'a CatalogueEntry> {
    let curated = openkite_ui::nav::curated_gvk(key);
    let in_group = |entry_group: &str| group.is_empty() || entry_group == group;
    let is_plural = |entry: &CatalogueEntry| {
        entry.plural.eq_ignore_ascii_case(key) && in_group(entry.group.as_str())
    };
    if entries.iter().any(&is_plural) {
        if let Some((curated_group, kind)) = curated {
            if let Some(entry) = pick_preferred(entries.iter().filter(|entry| {
                is_plural(entry) && entry.group == curated_group && entry.kind == kind
            })) {
                return Some(entry);
            }
        }
        return pick_preferred(entries.iter().filter(|entry| is_plural(entry)));
    }
    let (curated_group, kind) = curated?;
    pick_preferred(entries.iter().filter(|entry| {
        entry.group == curated_group && entry.kind == kind && in_group(entry.group.as_str())
    }))
}

/// Sidebar rows for a discovered catalogue: curated rows only, in curated order, for the
/// kinds the cluster actually serves. Uncurated kinds never appear.
fn nav_kinds(entries: &[CatalogueEntry]) -> Vec<CatalogueKind> {
    CATALOGUE
        .iter()
        .filter(|kind| resolve_entry(entries, &kind.key, "").is_some())
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::api::core::v1::{Container, PodSpec};
    use serde_json::json;

    fn pod_with_cpu(cpu: &str) -> Pod {
        let container = Container {
            name: "app".to_owned(),
            resources: Some(k8s_openapi::api::core::v1::ResourceRequirements {
                requests: Some(std::collections::BTreeMap::from([(
                    "cpu".to_owned(),
                    k8s_openapi::apimachinery::pkg::api::resource::Quantity(cpu.to_owned()),
                )])),
                ..Default::default()
            }),
            ..Default::default()
        };
        Pod {
            spec: Some(PodSpec {
                containers: vec![container],
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn catalogue_entry(group: &str, version: &str, kind: &str, plural: &str) -> CatalogueEntry {
        CatalogueEntry {
            group: group.to_owned(),
            version: version.to_owned(),
            kind: kind.to_owned(),
            plural: plural.to_owned(),
            singular: kind.to_lowercase(),
            namespaced: true,
            verbs: vec!["list".to_owned()],
            short_names: Vec::new(),
            categories: Vec::new(),
            additional_printer_columns: Vec::new(),
        }
    }

    #[test]
    fn create_defaults_are_valid_namespaced_and_cluster_scoped_manifests() {
        let pod = default_manifest("Pod", "", "v1", "api-0", Some("prod"));
        assert_eq!(pod["apiVersion"], "v1");
        assert_eq!(pod["kind"], "Pod");
        assert_eq!(pod["metadata"]["name"], "api-0");
        assert_eq!(pod["metadata"]["namespace"], "prod");
        assert_eq!(pod["spec"]["containers"][0]["name"], "main");

        let deployment = default_manifest("Deployment", "apps", "v1", "web", Some("prod"));
        assert_eq!(deployment["apiVersion"], "apps/v1");
        assert_eq!(deployment["spec"]["replicas"], 1);
        assert_eq!(
            deployment["spec"]["selector"]["matchLabels"]["app.kubernetes.io/name"],
            "web"
        );

        let stateful = default_manifest("StatefulSet", "apps", "v1", "db", Some("prod"));
        assert_eq!(stateful["spec"]["serviceName"], "db");

        let cron = default_manifest("CronJob", "batch", "v1", "nightly", Some("prod"));
        assert_eq!(cron["spec"]["schedule"], "0 * * * *");
        assert_eq!(
            cron["spec"]["jobTemplate"]["spec"]["template"]["spec"]["restartPolicy"],
            "Never"
        );

        let ns = default_manifest("Namespace", "", "v1", "prod", None);
        assert_eq!(ns["metadata"]["name"], "prod");
        assert!(ns["metadata"].get("namespace").is_none());
        assert!(ns.get("spec").is_none());
    }

    #[test]
    fn create_defaults_for_kind_matches_the_default_manifest() {
        for key in [
            "pods",
            "deployments",
            "statefulsets",
            "daemonsets",
            "jobs",
            "cronjobs",
            "services",
            "configmaps",
            "namespaces",
        ] {
            let (group, kind) = openkite_ui::nav::curated_gvk(key).expect("curated key");
            let manifest = default_manifest(kind, group, "v1", "created", None);
            let expected = CreateDefaults {
                image: manifest_image(&manifest),
                replicas: manifest
                    .pointer("/spec/replicas")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|replicas| u32::try_from(replicas).ok()),
            };
            assert_eq!(create_defaults_for_kind(key), expected, "kind {key}");
        }
        assert_eq!(
            create_defaults_for_kind("deployments").image.as_deref(),
            Some("nginx:1.27")
        );
        assert_eq!(create_defaults_for_kind("deployments").replicas, Some(1));
        assert_eq!(create_defaults_for_kind("pods").replicas, None);
        assert_eq!(create_defaults_for_kind("services").image, None);
        assert_eq!(
            create_defaults_for_kind("unknown"),
            CreateDefaults::default()
        );
    }

    #[test]
    fn create_manifest_applies_overrides_only_where_the_default_has_the_field() {
        let deployment = create_manifest(
            "Deployment",
            "apps",
            "v1",
            "web",
            Some("prod"),
            Some(" ghcr.io/acme/web:2.0 "),
            Some(3),
        )
        .expect("valid deployment");
        assert_eq!(
            deployment.pointer("/spec/template/spec/containers/0/image"),
            Some(&json!("ghcr.io/acme/web:2.0"))
        );
        assert_eq!(deployment["spec"]["replicas"], 3);
        assert_eq!(deployment["metadata"]["namespace"], "prod");

        let pod = create_manifest(
            "Pod",
            "",
            "v1",
            "api-0",
            Some("prod"),
            Some("busybox:1.36"),
            None,
        )
        .expect("valid pod");
        assert_eq!(pod["spec"]["containers"][0]["image"], "busybox:1.36");

        let cron = create_manifest(
            "CronJob",
            "batch",
            "v1",
            "nightly",
            Some("prod"),
            Some("alpine:3.20"),
            None,
        )
        .expect("valid cronjob");
        assert_eq!(
            cron.pointer("/spec/jobTemplate/spec/template/spec/containers/0/image"),
            Some(&json!("alpine:3.20"))
        );

        let service = create_manifest(
            "Service",
            "",
            "v1",
            "web",
            Some("prod"),
            Some("nginx:1.28"),
            Some(4),
        )
        .expect("service ignores absent override fields");
        assert!(service.pointer("/spec/replicas").is_none());
        assert!(manifest_image(&service).is_none());
        assert_eq!(service["spec"]["ports"][0]["port"], 80);

        let pod_without_replicas =
            create_manifest("Pod", "", "v1", "api-1", Some("prod"), None, Some(2))
                .expect("pod ignores replicas");
        assert!(pod_without_replicas.pointer("/spec/replicas").is_none());
    }

    #[test]
    fn create_manifest_rejects_invalid_image_and_replica_overrides() {
        let long_image = "a".repeat(513);
        for image in [
            "",
            "   ",
            "nginx latest",
            "nginx:1.27\n",
            long_image.as_str(),
        ] {
            assert!(
                create_manifest("Pod", "", "v1", "api", Some("prod"), Some(image), None).is_err(),
                "image {image:?} must be rejected"
            );
        }
        assert!(create_manifest(
            "Deployment",
            "apps",
            "v1",
            "web",
            Some("prod"),
            None,
            Some(0)
        )
        .is_err());
        assert!(create_manifest(
            "Service",
            "",
            "v1",
            "web",
            Some("prod"),
            Some("nginx:1.28"),
            None
        )
        .is_ok());
        assert!(create_manifest(
            "Service",
            "",
            "v1",
            "web",
            Some("prod"),
            Some("bad image"),
            None
        )
        .is_err());
    }

    #[test]
    fn discovered_kinds_keep_only_curated_rows() {
        let entries = vec![
            catalogue_entry("apps", "v1", "Deployment", "deployments"),
            catalogue_entry(
                "autoscaling",
                "v1",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry(
                "autoscaling",
                "v2",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry("example.com", "v1", "Widget", "widgets"),
        ];

        let kinds = nav_kinds(&entries);
        let keys: Vec<&str> = kinds.iter().map(|kind| kind.key.as_ref()).collect();
        assert_eq!(
            keys,
            ["deployments", "hpas"],
            "curated rows only, in catalogue order; the Widget is uncurated"
        );
        assert_eq!(kinds[1].label, "HPA");
        assert_eq!(kinds[1].group, "Config");
        assert_eq!(kinds[1].icon, "scale");
        assert!(kinds.iter().all(|kind| kind.group != "Other"));
    }

    #[test]
    fn short_curated_keys_resolve_to_served_plurals_and_scope() {
        let mut pv = catalogue_entry("", "v1", "PersistentVolume", "persistentvolumes");
        pv.namespaced = false;
        let mut crd = catalogue_entry(
            "apiextensions.k8s.io",
            "v1",
            "CustomResourceDefinition",
            "customresourcedefinitions",
        );
        crd.namespaced = false;
        let entries = vec![
            catalogue_entry(
                "autoscaling",
                "v1",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry(
                "autoscaling",
                "v2",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry("", "v1", "PersistentVolumeClaim", "persistentvolumeclaims"),
            pv,
            crd,
        ];

        let hpa = resolve_entry(&entries, "hpas", "").expect("hpas resolves");
        assert_eq!(hpa.plural, "horizontalpodautoscalers");
        assert_eq!(hpa.group, "autoscaling");
        assert_eq!(hpa.version, "v2");
        assert!(hpa.namespaced);

        let pvc = resolve_entry(&entries, "pvcs", "").expect("pvcs resolves");
        assert_eq!(pvc.plural, "persistentvolumeclaims");
        assert_eq!(pvc.group, "");
        assert!(pvc.namespaced);

        let pv = resolve_entry(&entries, "pvs", "").expect("pvs resolves");
        assert_eq!(pv.plural, "persistentvolumes");
        assert_eq!(pv.group, "");
        assert!(!pv.namespaced, "PersistentVolume is cluster-scoped");

        let crd = resolve_entry(&entries, "crds", "").expect("crds resolves");
        assert_eq!(crd.plural, "customresourcedefinitions");
        assert_eq!(crd.group, "apiextensions.k8s.io");
        assert_eq!(crd.version, "v1");
        assert!(
            !crd.namespaced,
            "CustomResourceDefinition is cluster-scoped"
        );
    }

    #[test]
    fn preferred_api_version_is_deterministic() {
        let entries = vec![
            catalogue_entry(
                "autoscaling",
                "v1",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry(
                "autoscaling",
                "v2beta2",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry(
                "autoscaling",
                "v2",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
            catalogue_entry(
                "autoscaling",
                "v2beta1",
                "HorizontalPodAutoscaler",
                "horizontalpodautoscalers",
            ),
        ];
        assert_eq!(
            resolve_entry(&entries, "hpas", "").map(|entry| entry.version.as_str()),
            Some("v2")
        );
        assert_eq!(
            resolve_entry(&entries, "horizontalpodautoscalers", "")
                .map(|entry| entry.version.as_str()),
            Some("v2")
        );
    }

    #[test]
    fn group_qualifier_narrows_plural_collisions_before_preference() {
        let entries = vec![
            catalogue_entry("", "v1", "Event", "events"),
            catalogue_entry("events.k8s.io", "v1", "Event", "events"),
            catalogue_entry("", "v1", "Pod", "pods"),
            catalogue_entry("metrics.k8s.io", "v1beta1", "PodMetrics", "pods"),
            catalogue_entry("networking.istio.io", "v1alpha3", "Gateway", "gateways"),
            catalogue_entry("gateway.networking.k8s.io", "v1", "Gateway", "gateways"),
        ];

        assert_eq!(
            resolve_entry(&entries, "events", "").map(|entry| entry.group.as_str()),
            Some("")
        );
        assert_eq!(
            resolve_entry(&entries, "events", "events.k8s.io").map(|entry| entry.group.as_str()),
            Some("events.k8s.io")
        );
        assert_eq!(
            resolve_entry(&entries, "pods", "").map(|entry| entry.group.as_str()),
            Some("")
        );
        assert_eq!(
            resolve_entry(&entries, "pods", "metrics.k8s.io").map(|entry| entry.kind.as_str()),
            Some("PodMetrics")
        );
        assert_eq!(
            resolve_entry(&entries, "gateways", "").map(|entry| entry.group.as_str()),
            Some("gateway.networking.k8s.io"),
            "without a group qualifier the preferred version wins"
        );
        assert_eq!(
            resolve_entry(&entries, "gateways", "networking.istio.io")
                .map(|entry| entry.group.as_str()),
            Some("networking.istio.io"),
            "an explicit group narrows candidates before version preference"
        );
    }

    #[test]
    fn quantities_parse_to_base_units() {
        assert_eq!(parse_quantity("250m"), Some(0.25));
        assert_eq!(parse_quantity("2"), Some(2.0));
        assert_eq!(parse_quantity("1Gi"), Some(1024.0 * 1024.0 * 1024.0));
        assert_eq!(parse_quantity("1.5"), Some(1.5));
        assert_eq!(parse_quantity("bogus"), None);
        assert_eq!(parse_quantity(""), None);
    }

    #[test]
    fn pod_requests_sum_across_containers() {
        let pod = pod_with_cpu("250m");
        assert_eq!(pod_cpu_request(&pod), 0.25);
        assert_eq!(pod_memory_request(&pod), 0.0);
    }

    #[test]
    fn ages_render_in_kubectl_units() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock before the epoch")
            .as_secs() as i64;
        assert_eq!(age_of(None), "");
        for (seconds, expected) in [(30, "30s"), (300, "5m"), (7_200, "2h"), (172_800, "2d")] {
            let time = Time(k8s_openapi::jiff::Timestamp::from_second(now - seconds).unwrap());
            assert_eq!(age_of(Some(&time)), expected);
        }
    }

    #[test]
    fn repeated_events_reach_the_view_as_one_counted_row() {
        let now = openkite_engine::events::now_millis();
        let events: Vec<Event> = (0..3)
            .map(|index| Event {
                metadata: k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta {
                    name: Some(format!("cache-2f1a-uvwxy.{index:04}")),
                    namespace: Some("demo".to_owned()),
                    uid: Some(format!("ev-backoff-{index}")),
                    ..Default::default()
                },
                type_: Some("Warning".to_owned()),
                reason: Some("BackOff".to_owned()),
                message: Some("Back-off restarting failed container app".to_owned()),
                count: Some(1),
                involved_object: k8s_openapi::api::core::v1::ObjectReference {
                    kind: Some("Pod".to_owned()),
                    name: Some("cache-2f1a-uvwxy".to_owned()),
                    namespace: Some("demo".to_owned()),
                    uid: Some("pod-uid".to_owned()),
                    ..Default::default()
                },
                first_timestamp: Some(Time(
                    k8s_openapi::jiff::Timestamp::from_millisecond((now - 120_000) as i64)
                        .expect("timestamp"),
                )),
                last_timestamp: Some(Time(
                    k8s_openapi::jiff::Timestamp::from_millisecond((now - index * 30_000) as i64)
                        .expect("timestamp"),
                )),
                ..Event::default()
            })
            .collect();

        let rows = aggregated_event_rows(&events);
        assert_eq!(rows.len(), 1, "one cause, one row");
        assert_eq!(rows[0].count, 3);
        assert_eq!(rows[0].kind, "Warning");
        assert_eq!(rows[0].span, "2m", "first to last observation");
        assert_eq!(rows[0].age, "0s");
    }

    #[test]
    fn non_warning_event_severity_survives_aggregation() {
        let now = openkite_engine::events::now_millis();
        let at = Time(
            k8s_openapi::jiff::Timestamp::from_millisecond((now - 10_000) as i64)
                .expect("timestamp"),
        );
        let events = vec![Event {
            metadata: k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta {
                name: Some("api-1.err".to_owned()),
                namespace: Some("demo".to_owned()),
                uid: Some("ev-error".to_owned()),
                ..Default::default()
            },
            type_: Some("Error".to_owned()),
            reason: Some("Failed".to_owned()),
            message: Some("Failed to pull image".to_owned()),
            count: Some(1),
            involved_object: k8s_openapi::api::core::v1::ObjectReference {
                kind: Some("Pod".to_owned()),
                name: Some("api-1".to_owned()),
                namespace: Some("demo".to_owned()),
                uid: Some("pod-uid".to_owned()),
                ..Default::default()
            },
            first_timestamp: Some(at.clone()),
            last_timestamp: Some(at),
            ..Event::default()
        }];
        let rows = aggregated_event_rows(&events);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "Error");
    }

    fn event_at(uid: &str, reason: &str, message: &str, count: i32, at: u64) -> Event {
        let stamp =
            Time(k8s_openapi::jiff::Timestamp::from_millisecond(at as i64).expect("timestamp"));
        Event {
            metadata: k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta {
                name: Some(format!("cache-2f1a-uvwxy.{uid}")),
                namespace: Some("demo".to_owned()),
                uid: Some(uid.to_owned()),
                ..Default::default()
            },
            type_: Some("Warning".to_owned()),
            reason: Some(reason.to_owned()),
            message: Some(message.to_owned()),
            count: Some(count),
            involved_object: k8s_openapi::api::core::v1::ObjectReference {
                kind: Some("Pod".to_owned()),
                name: Some("cache-2f1a-uvwxy".to_owned()),
                namespace: Some("demo".to_owned()),
                uid: Some("pod-uid".to_owned()),
                ..Default::default()
            },
            first_timestamp: Some(stamp.clone()),
            last_timestamp: Some(stamp),
            ..Event::default()
        }
    }

    #[test]
    fn old_events_reach_the_object_detail_events_list() {
        let old_at = openkite_engine::events::now_millis().saturating_sub(2 * 60 * 60 * 1_000);
        let events = vec![event_at(
            "ev-old",
            "BackOff",
            "Back-off restarting failed container app",
            3,
            old_at,
        )];

        let detail = object_detail_from(
            &serde_json::json!({
                "metadata": { "name": "cache-2f1a-uvwxy", "namespace": "demo", "uid": "pod-uid" }
            }),
            &events,
            None,
            None,
        );

        assert_eq!(
            detail.events.len(),
            1,
            "old event stays: {:?}",
            detail.events
        );
        let event = &detail.events[0];
        assert_eq!(event.reason, "BackOff");
        assert_eq!(event.count, 3);
        assert_eq!(event.kind, "Warning");
        assert!(event.warning);
        assert_eq!(event.age, "2h");
        let wire = serde_json::to_value(&detail).expect("detail serializes");
        assert_eq!(wire["events"][0]["reason"], "BackOff");
        assert_eq!(wire["events"][0]["count"].as_u64(), Some(3));
    }

    #[test]
    fn the_events_table_window_still_drops_old_events() {
        let old_at = openkite_engine::events::now_millis().saturating_sub(2 * 60 * 60 * 1_000);
        let events = vec![event_at(
            "ev-old",
            "BackOff",
            "Back-off restarting failed container app",
            3,
            old_at,
        )];
        let rows = aggregated_event_rows(&events);
        assert!(
            rows.is_empty(),
            "/events keeps its 15-minute window: {rows:?}"
        );
    }

    #[test]
    fn gauges_skip_kinds_the_cluster_does_not_report() {
        assert!(gauge("Pods", "0 / 0".to_owned(), 0.0, 0.0).is_none());
        let full = gauge("Pods", "9 / 10".to_owned(), 9.0, 10.0).expect("gauge");
        assert_eq!(full.pct, 90);
        assert_eq!(full.tone, "warn");
    }

    fn owned_pod(namespace: &str, name: &str, kind: &str, owner: &str) -> Pod {
        serde_json::from_value(json!({
            "metadata": {
                "namespace": namespace,
                "name": name,
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": kind,
                    "name": owner,
                    "uid": "owner-uid",
                    "controller": true
                }]
            },
            "status": {"phase": "Running"}
        }))
        .expect("pod json")
    }

    #[test]
    fn workload_usage_only_counts_pods_owned_by_that_workload_kind() {
        let sets: Vec<ReplicaSet> = serde_json::from_value(json!([
            {
                "metadata": {
                    "namespace": "prod",
                    "name": "web-abc",
                    "ownerReferences": [{
                        "apiVersion": "apps/v1",
                        "kind": "Deployment",
                        "name": "web",
                        "uid": "deploy-uid",
                        "controller": true
                    }]
                }
            },
            {
                "metadata": {
                    "namespace": "prod",
                    "name": "standalone-rs"
                }
            }
        ]))
        .expect("replica sets json");
        let owned = replica_sets_owned_by_deployments(&sets);
        assert!(owned.contains(&("prod".to_owned(), "web-abc".to_owned())));
        assert!(!owned.contains(&("prod".to_owned(), "standalone-rs".to_owned())));

        let web_sets = replica_sets_owned_by_deployment(&sets, "web");
        assert!(web_sets.contains(&("prod".to_owned(), "web-abc".to_owned())));
        let other_sets = replica_sets_owned_by_deployment(&sets, "api");
        assert!(
            !other_sets.contains(&("prod".to_owned(), "web-abc".to_owned())),
            "another Deployment's ReplicaSet must not resolve as this one's pods"
        );

        let deploy_pod = owned_pod("prod", "web-abc-1", "ReplicaSet", "web-abc");
        let orphan_pod = owned_pod("prod", "standalone-rs-1", "ReplicaSet", "standalone-rs");
        let stateful_pod = owned_pod("prod", "db-0", "StatefulSet", "db");
        let daemon_pod = owned_pod("prod", "agent-x", "DaemonSet", "agent");

        assert!(pod_belongs_to("deployments", &deploy_pod, &owned));
        assert!(!pod_belongs_to("deployments", &orphan_pod, &owned));
        assert!(!pod_belongs_to("deployments", &stateful_pod, &owned));
        assert!(pod_belongs_to("statefulsets", &stateful_pod, &owned));
        assert!(!pod_belongs_to("statefulsets", &deploy_pod, &owned));
        assert!(pod_belongs_to("daemonsets", &daemon_pod, &owned));
        assert!(!pod_belongs_to("daemonsets", &stateful_pod, &owned));
        assert!(pod_belongs_to("pods", &orphan_pod, &owned));
        assert!(pod_belongs_to("namespaces", &orphan_pod, &owned));
        assert!(!pod_belongs_to("services", &orphan_pod, &owned));
    }

    #[test]
    fn non_pod_rows_take_trend_only_from_supplied_history() {
        let now = 1_800_000_000;
        let mut history = crate::metric_history::MetricHistory::default();
        let deployment = MetricKey::object("deployments", Some("prod"), "api", "CPU");
        history.record(&deployment, 35, now - 20);
        history.record(&deployment, 40, now);
        let node = MetricKey::object("nodes", None, "node-a", "CPU");
        history.record(&node, 55, now);

        let mut rows = vec![
            Row::new("uid-api", "api").with_namespace("prod"),
            Row::new("uid-web", "web").with_namespace("prod"),
            Row::new("uid-node", "node-a"),
        ];
        attach_history_trends(&mut rows, "deployments", |key| {
            history
                .samples(key, Range::OneHour, now)
                .into_iter()
                .map(|sample| sample.pct)
                .collect()
        });
        assert_eq!(rows[0].trend, Some(Series::with_samples([35, 40])));
        assert!(rows[1].trend.is_none(), "no history means no trend");
        assert!(
            rows[2].trend.is_none(),
            "a cluster-scoped history entry is not a deployment's"
        );

        let mut node_rows = vec![Row::new("uid-node", "node-a")];
        attach_history_trends(&mut node_rows, "nodes", |key| {
            history
                .samples(key, Range::OneHour, now)
                .into_iter()
                .map(|sample| sample.pct)
                .collect()
        });
        assert_eq!(node_rows[0].trend, Some(Series::with_samples([55])));
    }

    fn summary_windows(
        history: &crate::metric_history::MetricHistory,
        cpu: &MetricKey,
        mem: &MetricKey,
        now: i64,
    ) -> Vec<UsageRange> {
        usage_ranges(cpu, mem, now, |key, range| {
            let pct = history.aggregate(key, range, now);
            let samples = if pct.is_some() {
                history
                    .samples(key, range, now)
                    .into_iter()
                    .map(|sample| sample.pct)
                    .collect()
            } else {
                Vec::new()
            };
            (pct, samples)
        })
    }

    #[test]
    fn usage_ranges_average_their_own_stored_history() {
        let now = 1_800_000_000;
        let cpu = MetricKey::object("deployments", Some("prod"), "summary", "CPU");
        let mem = MetricKey::object("deployments", Some("prod"), "summary", "Memory");
        let mut history = crate::metric_history::MetricHistory::default();
        let start = now - crate::metric_history::RETENTION_SECS;
        for step in 0..=96i64 {
            let at = start + step * 900;
            let cpu_pct = if at < now - 6 * 3600 {
                10
            } else if at < now - 3600 {
                40
            } else {
                80
            };
            let mem_pct = if at < now - 6 * 3600 {
                30
            } else if at < now - 3600 {
                50
            } else {
                90
            };
            history.record(&cpu, cpu_pct, at);
            history.record(&mem, mem_pct, at);
        }

        let ranges = summary_windows(&history, &cpu, &mem, now);
        let pcts: Vec<(&str, Option<u8>, Option<u8>)> = ranges
            .iter()
            .map(|range| (range.id.as_str(), range.cpu_pct, range.mem_pct))
            .collect();
        assert_eq!(
            pcts,
            vec![
                ("1h", Some(80), Some(90)),
                ("6h", Some(48), Some(58)),
                ("24h", Some(20), Some(37)),
            ],
            "each window averages the readings stored for that window, not the current value"
        );
        assert!(ranges.iter().all(|range| !range.cpu_samples.is_empty()));
        assert!(ranges.iter().all(|range| !range.mem_samples.is_empty()));
    }

    #[test]
    fn usage_ranges_are_unavailable_without_enough_history() {
        let now = 1_800_000_000;
        let cpu = MetricKey::object("pods", Some("prod"), "summary", "CPU");
        let mem = MetricKey::object("pods", Some("prod"), "summary", "Memory");

        let empty = crate::metric_history::MetricHistory::default();
        let ranges = summary_windows(&empty, &cpu, &mem, now);
        assert_eq!(ranges.len(), 3);
        assert!(ranges.iter().all(|range| range.cpu_pct.is_none()
            && range.mem_pct.is_none()
            && range.cpu_samples.is_empty()
            && range.mem_samples.is_empty()));

        // A few recent readings exist, but none of the windows is covered yet.
        let mut recent = crate::metric_history::MetricHistory::default();
        for step in 0..=5i64 {
            let at = now - 900 + step * 180;
            recent.record(&cpu, 70, at);
            recent.record(&mem, 60, at);
        }
        let ranges = summary_windows(&recent, &cpu, &mem, now);
        assert!(ranges
            .iter()
            .all(|range| range.cpu_pct.is_none() && range.mem_pct.is_none()));
        assert!(
            ranges
                .iter()
                .all(|range| range.cpu_samples.is_empty() && range.mem_samples.is_empty()),
            "a partial run must not be drawn as a full window"
        );
    }

    fn pod_with_requests(namespace: &str, name: &str, phase: &str, cpu: &str, memory: &str) -> Pod {
        let mut requests = serde_json::Map::new();
        if !cpu.is_empty() {
            requests.insert("cpu".to_owned(), json!(cpu));
        }
        if !memory.is_empty() {
            requests.insert("memory".to_owned(), json!(memory));
        }
        serde_json::from_value(json!({
            "metadata": {"namespace": namespace, "name": name},
            "spec": {"containers": [{
                "name": "app",
                "resources": {"requests": requests}
            }]},
            "status": {"phase": phase}
        }))
        .expect("pod json")
    }

    fn node_with_allocatable(cpu: &str, memory: &str, pods: &str) -> Node {
        serde_json::from_value(json!({
            "metadata": {"name": "node-a"},
            "status": {"allocatable": {"cpu": cpu, "memory": memory, "pods": pods}}
        }))
        .expect("node json")
    }

    #[test]
    fn terminal_pods_are_excluded_from_pressure_and_pod_slots() {
        let nodes = vec![node_with_allocatable("10", "10Gi", "10")];
        let pods = vec![
            pod_with_requests("prod", "running", "Running", "1", "2Gi"),
            pod_with_requests("prod", "pending", "Pending", "500m", ""),
            pod_with_requests("prod", "done", "Succeeded", "4", "1Gi"),
            pod_with_requests("prod", "failed", "Failed", "3", "1Gi"),
        ];
        let pressure = Pressure::read(&nodes, &pods);
        assert_eq!(pressure.cpu_used, 1.5);
        assert_eq!(pressure.mem_used, 2.0 * GIB);
        let active = pods.iter().filter(|pod| pod_is_active(pod)).count();
        assert_eq!(active, 2, "running and pending pods stay active");
        let gauges = pressure.gauges(active);
        let slots = gauges
            .iter()
            .find(|gauge| gauge.label == "Pods")
            .expect("pod slot gauge");
        assert_eq!(slots.value, "2 / 10");
        assert_eq!(slots.pct, 20);
    }

    #[test]
    fn node_summary_totals_ignore_unsampled_nodes_and_missing_resources() {
        let node_a = node_with_allocatable("10", "10Gi", "10");
        let node_b: Node = serde_json::from_value(json!({
            "metadata": {"name": "node-b"},
            "status": {"allocatable": {"cpu": "10", "memory": "10Gi", "pods": "10"}}
        }))
        .expect("node json");
        let cpu_only = Usage {
            cpu: BTreeMap::from([("node-a".to_owned(), 4.0)]),
            mem: BTreeMap::new(),
        };
        assert_eq!(
            sampled_node_totals(&[node_a.clone(), node_b.clone()], &cpu_only, "cpu"),
            Some((4.0, 10.0)),
            "sampled node usage over sampled node allocatable"
        );
        assert_eq!(
            sampled_node_totals(&[node_a.clone(), node_b.clone()], &cpu_only, "memory"),
            None,
            "missing memory map yields no totals, not a zero percentage"
        );
        let mem_only = Usage {
            cpu: BTreeMap::new(),
            mem: BTreeMap::from([("node-b".to_owned(), 2.0)]),
        };
        assert_eq!(
            sampled_node_totals(&[node_a.clone(), node_b.clone()], &mem_only, "cpu"),
            None
        );
        assert_eq!(
            sampled_node_totals(&[node_a, node_b], &mem_only, "memory"),
            Some((2.0, 10.0 * GIB))
        );
    }

    #[test]
    fn cluster_aggregate_uses_only_nodes_with_a_sample_for_that_resource() {
        let node_a = node_with_allocatable("10", "10Gi", "10");
        let node_b: Node = serde_json::from_value(json!({
            "metadata": {"name": "node-b"},
            "status": {"allocatable": {"cpu": "10", "memory": "10Gi", "pods": "10"}}
        }))
        .expect("node json");
        let usage = Usage {
            cpu: BTreeMap::from([("node-a".to_owned(), 4.0)]),
            mem: BTreeMap::new(),
        };
        assert_eq!(
            aggregate_pct(&[node_a.clone(), node_b.clone()], &usage, "cpu"),
            Some(40),
            "10 cores of sampled allocatable (40%), not 20 (20%)"
        );
        assert_eq!(
            aggregate_pct(&[node_a, node_b], &usage, "memory"),
            None,
            "no memory sample means no percentage, not 0%"
        );
    }

    #[test]
    fn missing_denominators_never_read_as_zero_percent() {
        assert_eq!(percent(0.5, 0.0), None);
        assert_eq!(percent(0.0, 0.0), None);
        assert_eq!(percent(1.0, 4.0), Some(25));
        assert_eq!(percent(9.0, 4.0), Some(100), "shares clamp at 100");
        let zero = pod_with_requests("prod", "zero", "Running", "", "");
        let totals =
            PodUsageTotals::collect(&[zero], &Usage::default(), "pods", &BTreeSet::new(), None);
        assert!(totals.cpu_pct().is_none());
        assert!(totals.mem_pct().is_none());
    }

    #[test]
    fn summary_cpu_and_memory_use_their_own_sampled_active_pods() {
        let pods = vec![
            pod_with_requests("prod", "cpu-only", "Running", "1", "4Gi"),
            pod_with_requests("prod", "mem-only", "Running", "2", "2Gi"),
            pod_with_requests("prod", "zero-request", "Running", "", ""),
            pod_with_requests("prod", "finished", "Succeeded", "8", "8Gi"),
        ];
        let usage = Usage {
            cpu: BTreeMap::from([
                ("prod/cpu-only".to_owned(), 0.8),
                ("prod/zero-request".to_owned(), 0.5),
                ("prod/finished".to_owned(), 7.0),
            ]),
            mem: BTreeMap::from([
                ("prod/mem-only".to_owned(), GIB),
                ("prod/zero-request".to_owned(), GIB),
                ("prod/finished".to_owned(), 7.0 * GIB),
            ]),
        };
        let totals = PodUsageTotals::collect(&pods, &usage, "pods", &BTreeSet::new(), None);
        assert_eq!(totals.matched, 4, "terminal pods still count as list rows");
        assert_eq!(
            totals.cpu_request, 1.0,
            "only the CPU-sampled pod's request"
        );
        assert_eq!(
            totals.mem_request,
            2.0 * GIB,
            "only the memory-sampled pod's request"
        );
        assert_eq!(totals.cpu_pct(), Some(80));
        assert_eq!(totals.mem_pct(), Some(50));
    }

    #[test]
    fn namespace_usage_uses_active_sampled_pod_requests_as_its_basis() {
        let pods = vec![
            pod_with_requests("ns-basis", "sampled", "Running", "2", "2Gi"),
            pod_with_requests("ns-basis", "unsampled", "Running", "2", "2Gi"),
            pod_with_requests("ns-basis", "done", "Failed", "4", "2Gi"),
        ];
        let usage = Usage {
            cpu: BTreeMap::from([
                ("ns-basis/sampled".to_owned(), 1.0),
                ("ns-basis/done".to_owned(), 4.0),
            ]),
            mem: BTreeMap::from([
                ("ns-basis/sampled".to_owned(), GIB),
                ("ns-basis/done".to_owned(), 2.0 * GIB),
            ]),
        };
        let (cpu, mem) = namespace_usage(&pods, &usage);
        assert_eq!(cpu.get("ns-basis"), Some(&(1.0, 2.0)));
        assert_eq!(mem.get("ns-basis"), Some(&(GIB, 2.0 * GIB)));
        assert_eq!(percent(cpu["ns-basis"].0, cpu["ns-basis"].1), Some(50));
        assert_eq!(percent(mem["ns-basis"].0, mem["ns-basis"].1), Some(50));
    }

    #[test]
    fn recorded_windows_include_only_samples_inside_their_own_range() {
        let now = 1_800_000_000;
        let cpu = MetricKey::cluster("range-test-cpu");
        metric_history::record(&cpu, 10, now - 6 * 3600);
        metric_history::record(&cpu, 20, now - 2 * 3600);
        metric_history::record(&cpu, 30, now);
        let (short_pct, short_samples) = metric_history::window(&cpu, Range::OneHour, now);
        assert_eq!(short_pct, None);
        assert!(
            short_samples.is_empty(),
            "older samples are outside 1h and do not span the window"
        );
        let (six_pct, six_samples) = metric_history::window(&cpu, Range::SixHours, now);
        assert_eq!(six_pct, Some(20));
        assert_eq!(six_samples, vec![10, 20, 30]);

        let fresh = MetricKey::cluster("range-test-fresh");
        metric_history::record(&fresh, 40, now - 10);
        let (_, fresh_short) = metric_history::window(&fresh, Range::OneHour, now);
        assert!(
            fresh_short.is_empty(),
            "one recent sample does not stand for a full hour"
        );
        let (_, fresh_day) = metric_history::window(&fresh, Range::OneDay, now);
        assert!(fresh_day.is_empty());
    }

    #[test]
    fn demo_seed_and_sampler_cover_every_range_as_time_advances() {
        let now = 1_800_000_000i64;
        let key = MetricKey::cluster("demo-seed-range-test");
        let mut history = metric_history::MetricHistory::default();
        let seeded: Vec<i64> = demo_history_timestamps(now).collect();
        assert_eq!(
            seeded.first().copied(),
            Some(now - metric_history::RETENTION_SECS)
        );
        assert_eq!(seeded.last().copied(), Some(now));
        assert_eq!(
            seeded.len(),
            (metric_history::RETENTION_SECS / DEMO_SAMPLE_SECS + 1) as usize
        );
        for at in seeded {
            history.record(&key, 32, at);
        }

        // Six minutes after seeding, before the sampler contributes, the seeded span
        // alone still satisfies the hour window; the longer ranges keep more margin.
        for range in [Range::OneHour, Range::SixHours, Range::OneDay] {
            assert_eq!(
                history.aggregate(&key, range, now + 6 * 60),
                Some(32),
                "{range:?} seeded coverage at +6m"
            );
            assert!(
                !history.samples(&key, range, now + 6 * 60).is_empty(),
                "{range:?} seeded samples at +6m"
            );
        }

        // The live sampler then appends a reading every 15 seconds, keeping every
        // selectable range populated long after the seed alone would go stale.
        let mut at = now;
        for advance in [6 * 60i64, 31 * 60, 61 * 60] {
            while at < now + advance {
                at += DEMO_SAMPLE_SECS;
                history.record(&key, 32, at);
            }
            for range in [Range::OneHour, Range::SixHours, Range::OneDay] {
                assert_eq!(
                    history.aggregate(&key, range, now + advance),
                    Some(32),
                    "{range:?} at +{advance}s"
                );
                let samples = history.samples(&key, range, now + advance);
                assert!(!samples.is_empty(), "{range:?} at +{advance}s has samples");
                assert_eq!(
                    samples.last().map(|sample| sample.at),
                    Some(now + advance),
                    "{range:?} at +{advance}s ends at the newest sample"
                );
            }
        }
    }

    #[test]
    fn trigger_job_name_is_a_dns_safe_label() {
        assert_eq!(
            trigger_job_name("Demo_Cron.Job", 1_700_000_000),
            "demo-cron-job-1700000000"
        );
        assert_eq!(trigger_job_name("---", 42), "job-42");
        let long = format!("{}-tail", "A".repeat(80));
        let name = trigger_job_name(&long, 1_700_000_000);
        assert!(name.len() <= 63, "{name}");
        assert!(
            name.starts_with("a") && name.ends_with("-1700000000"),
            "{name}"
        );
        assert!(
            name.chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'),
            "{name}"
        );
        assert!(!name.ends_with('-'), "{name}");
        assert!(!name.starts_with('-'), "{name}");
    }
}
