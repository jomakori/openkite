//! Lazy per-object detail: the wire shape the server answers `/api/detail` with and the
//! inspector's fetch deserializes.
//!
//! The list row deliberately carries no containers, manifest, events or metrics, so the
//! panes that need them wait for one request keyed on the selected object. Both halves of
//! that request live here so the server response and the client parse cannot drift.

use serde::{Deserialize, Serialize};

use crate::inspector::{
    Container, DetailState, Event, InspectorData, Manifest, MetricCard, ResourceLink, Scheduling,
    SchemaNode,
};

/// One object's detail as the server serves it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ObjectDetail {
    /// Containers in spec order, with the pod's own restarts and readiness folded in.
    #[serde(default)]
    pub containers: Vec<Container>,
    /// The object's manifest, already YAML text and already stripped of the noise the
    /// apiserver keeps for its own bookkeeping.
    #[serde(default)]
    pub yaml: Option<String>,
    /// Every event whose `involvedObject` is this object, newest first (full history,
    /// not limited to the `/events` 15-minute window).
    #[serde(default)]
    pub events: Vec<DetailEvent>,
    /// Live usage, when the cluster reports it for this object at all.
    #[serde(default)]
    pub metrics: Option<DetailMetrics>,
    /// Why a section is legitimately empty, e.g. no metrics-server behind the apiserver.
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub labels: Vec<(String, String)>,
    #[serde(default)]
    pub annotations: Vec<(String, String)>,
    #[serde(default)]
    pub conditions: Vec<(String, bool)>,
    #[serde(default)]
    pub scheduling: Scheduling,
    /// Related workloads/pods linked from the Overview panel.
    #[serde(default)]
    pub related: Vec<ResourceLink>,
    /// Live object references that back the Resources panel.
    #[serde(default)]
    pub resources: Vec<ResourceLink>,
    /// Custom resource instances owned by a CRD definition.
    #[serde(default)]
    pub instances: Vec<ResourceLink>,
    /// Discovered CRD OpenAPI schema tree.
    #[serde(default)]
    pub schema: Vec<SchemaNode>,
    /// Extra server-computed key/value rows shown in the Details tab.
    #[serde(default)]
    pub props: Vec<(String, String)>,
}

/// One event row, sized for the panel rather than for the wire's Event type.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailEvent {
    /// The server's raw event type; older payloads only carried `warning`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub warning: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub age: String,
    /// Occurrences collapsed into this row; `1` renders no badge.
    #[serde(default)]
    pub count: u32,
    /// First to last observation, e.g. `2m-40s`; empty when the row has no span.
    #[serde(default)]
    pub span: String,
}

/// Live usage as the metrics panel draws it: one card per measured resource.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailMetrics {
    #[serde(default)]
    pub cards: Vec<MetricCard>,
}

/// The reply envelope: `ok` mirrors the HTTP status so the client has one thing to check,
/// and exactly one of the other two fields is set.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailReply {
    pub ok: bool,
    #[serde(default)]
    pub detail: Option<ObjectDetail>,
    #[serde(default)]
    pub error: Option<String>,
}

impl ObjectDetail {
    /// Folds this reply into the row-derived data the inspector already has. The row's
    /// identity props stay; everything the row cannot know is replaced.
    pub fn merge(&self, mut data: InspectorData) -> InspectorData {
        data.containers = self.containers.clone();
        data.manifest = self.yaml.as_ref().map(Manifest::new);
        data.events = self.events.iter().map(DetailEvent::to_event).collect();
        data.metrics = self.metrics.clone().map(|m| m.cards).unwrap_or_default();
        data.detail_note = self.note.clone();
        data.detail.labels = self.labels.clone();
        data.detail.annotations = self.annotations.clone();
        data.detail.conditions = self.conditions.clone();
        data.detail.scheduling = self.scheduling.clone();
        data.related = self.related.clone();
        if !self.resources.is_empty() {
            data.resources = self.resources.clone();
        }
        if !self.instances.is_empty() {
            data.instances = self.instances.clone();
        }
        if !self.schema.is_empty() {
            data.schema = self.schema.clone();
        }
        if !self.props.is_empty() {
            data.detail.props = self.props.clone();
        }
        data.detail_error = None;
        data.detail_state = DetailState::Loaded;
        data
    }
}

impl DetailEvent {
    /// The server's aggregated row, flattened to the wire shape. The raw event type travels
    /// as-is so no severity is collapsed on the way to the panel.
    pub fn from_event(event: &Event) -> Self {
        DetailEvent {
            kind: event.kind.clone(),
            warning: event.kind == "Warning",
            reason: event.reason.clone(),
            message: event.message.clone(),
            age: event.age.clone(),
            count: event.count,
            span: event.span.clone(),
        }
    }

    /// The panel's own event type, whose class comes from the severity kind string.
    pub fn to_event(&self) -> Event {
        let kind = if !self.kind.is_empty() {
            self.kind.clone()
        } else if self.warning {
            "Warning".to_owned()
        } else {
            "Normal".to_owned()
        };
        Event {
            kind,
            reason: self.reason.clone(),
            message: self.message.clone(),
            age: self.age.clone(),
            count: self.count,
            span: self.span.clone(),
        }
    }
}
