//! Lazy per-object detail: the wire shape the server answers `/api/detail` with and the
//! inspector's fetch deserializes.
//!
//! The list row deliberately carries no containers, manifest, events or metrics, so the
//! panes that need them wait for one request keyed on the selected object. Both halves of
//! that request live here so the server response and the client parse cannot drift.

use serde::{Deserialize, Serialize};

use crate::inspector::{Container, DetailState, Event, Gauge, InspectorData, Manifest};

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
    /// Recent events whose `involvedObject` is this object, newest first.
    #[serde(default)]
    pub events: Vec<DetailEvent>,
    /// Live usage, when the cluster reports it for this object at all.
    #[serde(default)]
    pub metrics: Option<DetailMetrics>,
    /// Why a section is legitimately empty, e.g. no metrics-server behind the apiserver.
    #[serde(default)]
    pub note: Option<String>,
}

/// One event row, sized for the panel rather than for the wire's Event type, whose
/// `kind` is the `'static` string the list item class needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailEvent {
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

/// Live usage against the object's own requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DetailMetrics {
    /// Rendered usage against requests, e.g. `180m of 250m`.
    #[serde(default)]
    pub cpu: String,
    #[serde(default)]
    pub cpu_pct: u8,
    #[serde(default)]
    pub mem: String,
    #[serde(default)]
    pub mem_pct: u8,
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
        data.gauges = self.gauges();
        data.detail_note = self.note.clone();
        data.detail_error = None;
        data.detail_state = DetailState::Loaded;
        data
    }

    /// The two gauges the metrics panel plots, or an empty list when the cluster reports
    /// no usage for this object.
    pub fn gauges(&self) -> Vec<Gauge> {
        let Some(metrics) = self.metrics.as_ref() else {
            return Vec::new();
        };
        vec![
            Gauge {
                label: "CPU",
                value: metrics.cpu.clone(),
                pct: metrics.cpu_pct.min(100),
            },
            Gauge {
                label: "Memory",
                value: metrics.mem.clone(),
                pct: metrics.mem_pct.min(100),
            },
        ]
    }
}

impl DetailEvent {
    /// The server's aggregated row, flattened to the wire shape. `kind` is the only field
    /// that cannot travel as-is, because the panel keeps it `'static` for its class name.
    pub fn from_event(event: &Event) -> Self {
        DetailEvent {
            warning: event.kind == "Warning",
            reason: event.reason.clone(),
            message: event.message.clone(),
            age: event.age.clone(),
            count: event.count,
            span: event.span.clone(),
        }
    }

    /// The panel's own event type, whose class comes from the `'static` kind string.
    pub fn to_event(&self) -> Event {
        Event {
            kind: if self.warning { "Warning" } else { "Normal" },
            reason: self.reason.clone(),
            message: self.message.clone(),
            age: self.age.clone(),
            count: self.count,
            span: self.span.clone(),
        }
    }
}
