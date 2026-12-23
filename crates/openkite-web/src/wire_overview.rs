//! Wire mirror of the overview board's page props: the types in
//! `openkite_ui::overview` carry `&'static str` fields and keys (`OverviewData::counts`,
//! `CapacityGauge::tone`) that cannot round-trip through serde, so a hydration client
//! needs an owned-string mirror instead, the same way `wire::ShellProps` mirrors the
//! shell chrome. This module mirrors the page *data* (`OverviewData`) and the page
//! *layout* (`OverviewLayout`), plus the small enums both carry (`WidgetId`, `Size`,
//! `Lane`, `Group`, `Attention`). `BoardAction` is not mirrored: it is an outbound
//! event the board emits, never part of the page props the server renders with.
//!
//! Every mirrored enum keeps a `#[serde(other)]` fallback variant so a client built
//! against an older/newer server never hard-errors on an unknown tag; conversions back
//! to the `openkite-ui` types are total (no panics, no unwraps on wire data) by either
//! dropping an unrecognised key (matching `wire::to_counts`'s fallback) or substituting
//! a safe default value.

use std::collections::BTreeMap;

use openkite_ui::metrics::{MetricSource, MetricWindow, MetricsView, Series, Threshold};
use openkite_ui::overview::{
    Attention, CapacityGauge, EventRow, Group, Lane, NodeRow, OverviewData, OverviewLayout,
    ProblemRow, Size, WidgetId,
};

/// Serializable mirror of [`WidgetId`]. `Unknown` absorbs any tag this build does not
/// recognise instead of failing to parse.
#[derive(
    serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "lowercase")]
pub enum WidgetIdWire {
    Attention,
    Usage,
    Problems,
    Restarts,
    Capacity,
    Nodes,
    Health,
    Events,
    #[serde(other)]
    Unknown,
}

impl WidgetIdWire {
    /// Stable wire id, matching [`WidgetId::id`] for every known variant.
    pub fn as_id(self) -> &'static str {
        match self {
            WidgetIdWire::Attention => "attention",
            WidgetIdWire::Usage => "usage",
            WidgetIdWire::Problems => "problems",
            WidgetIdWire::Restarts => "restarts",
            WidgetIdWire::Capacity => "capacity",
            WidgetIdWire::Nodes => "nodes",
            WidgetIdWire::Health => "health",
            WidgetIdWire::Events => "events",
            WidgetIdWire::Unknown => "unknown",
        }
    }
}

impl From<WidgetId> for WidgetIdWire {
    fn from(id: WidgetId) -> Self {
        match id {
            WidgetId::Attention => WidgetIdWire::Attention,
            WidgetId::Usage => WidgetIdWire::Usage,
            WidgetId::Problems => WidgetIdWire::Problems,
            WidgetId::Restarts => WidgetIdWire::Restarts,
            WidgetId::Capacity => WidgetIdWire::Capacity,
            WidgetId::Nodes => WidgetIdWire::Nodes,
            WidgetId::Health => WidgetIdWire::Health,
            WidgetId::Events => WidgetIdWire::Events,
        }
    }
}

/// Recovers the `openkite-ui` widget id, or `None` for a tag this build does not know
/// (`Unknown`). Callers drop the unmatched entry, the same fallback `wire::to_counts`
/// uses for an uncurated kind.
fn to_widget_id(wire: WidgetIdWire) -> Option<WidgetId> {
    match wire {
        WidgetIdWire::Attention => Some(WidgetId::Attention),
        WidgetIdWire::Usage => Some(WidgetId::Usage),
        WidgetIdWire::Problems => Some(WidgetId::Problems),
        WidgetIdWire::Restarts => Some(WidgetId::Restarts),
        WidgetIdWire::Capacity => Some(WidgetId::Capacity),
        WidgetIdWire::Nodes => Some(WidgetId::Nodes),
        WidgetIdWire::Health => Some(WidgetId::Health),
        WidgetIdWire::Events => Some(WidgetId::Events),
        WidgetIdWire::Unknown => None,
    }
}

/// Serializable mirror of [`Size`]. An unknown tag falls back to `Half`, the narrower
/// width, rather than failing the whole layout.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SizeWire {
    Full,
    Half,
    #[serde(other)]
    Unknown,
}

impl From<Size> for SizeWire {
    fn from(size: Size) -> Self {
        match size {
            Size::Full => SizeWire::Full,
            Size::Half => SizeWire::Half,
        }
    }
}

impl From<SizeWire> for Size {
    fn from(wire: SizeWire) -> Self {
        match wire {
            SizeWire::Full => Size::Full,
            SizeWire::Half | SizeWire::Unknown => Size::Half,
        }
    }
}

/// Serializable mirror of [`Lane`]. An unknown tag falls back to `Left`, the same
/// default `OverviewLayout::groups` picks for a widget with no recorded lane.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LaneWire {
    Left,
    Right,
    #[serde(other)]
    Unknown,
}

impl From<Lane> for LaneWire {
    fn from(lane: Lane) -> Self {
        match lane {
            Lane::Left => LaneWire::Left,
            Lane::Right => LaneWire::Right,
        }
    }
}

impl From<LaneWire> for Lane {
    fn from(wire: LaneWire) -> Self {
        match wire {
            LaneWire::Right => Lane::Right,
            LaneWire::Left | LaneWire::Unknown => Lane::Left,
        }
    }
}

/// Serializable mirror of [`Group`]. Not part of the embedded payload this slice
/// ships (groups are derived from the layout, not stored), but kept ready for the
/// client slice that will need to hand the same rows back to the board components.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum GroupWire {
    Full {
        id: WidgetIdWire,
    },
    Band {
        left: Vec<WidgetIdWire>,
        right: Vec<WidgetIdWire>,
    },
    #[serde(other)]
    Unknown,
}

impl From<&Group> for GroupWire {
    fn from(group: &Group) -> Self {
        match group {
            Group::Full(id) => GroupWire::Full { id: (*id).into() },
            Group::Band { left, right } => GroupWire::Band {
                left: left.iter().copied().map(WidgetIdWire::from).collect(),
                right: right.iter().copied().map(WidgetIdWire::from).collect(),
            },
        }
    }
}

impl From<GroupWire> for Group {
    fn from(wire: GroupWire) -> Self {
        match wire {
            GroupWire::Full { id } => match to_widget_id(id) {
                Some(id) => Group::Full(id),
                // A full-width group whose widget tag nobody here recognises carries
                // no widget to render; an empty band is the safe, panic-free stand-in.
                None => Group::Band {
                    left: Vec::new(),
                    right: Vec::new(),
                },
            },
            GroupWire::Band { left, right } => Group::Band {
                left: left.into_iter().filter_map(to_widget_id).collect(),
                right: right.into_iter().filter_map(to_widget_id).collect(),
            },
            GroupWire::Unknown => Group::Band {
                left: Vec::new(),
                right: Vec::new(),
            },
        }
    }
}

/// Serializable mirror of [`Attention`]: already all owned `usize`s, so this is a
/// plain 1:1 field copy.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AttentionWire {
    pub failing: usize,
    pub pending: usize,
    pub restarts: usize,
    pub degraded: usize,
    pub nodes: usize,
    pub warnings: usize,
}

impl From<&Attention> for AttentionWire {
    fn from(attention: &Attention) -> Self {
        AttentionWire {
            failing: attention.failing,
            pending: attention.pending,
            restarts: attention.restarts,
            degraded: attention.degraded,
            nodes: attention.nodes,
            warnings: attention.warnings,
        }
    }
}

impl From<AttentionWire> for Attention {
    fn from(wire: AttentionWire) -> Self {
        Attention {
            failing: wire.failing,
            pending: wire.pending,
            restarts: wire.restarts,
            degraded: wire.degraded,
            nodes: wire.nodes,
            warnings: wire.warnings,
        }
    }
}

/// Serializable mirror of [`ProblemRow`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ProblemRowWire {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub restarts: u32,
}

impl From<&ProblemRow> for ProblemRowWire {
    fn from(row: &ProblemRow) -> Self {
        ProblemRowWire {
            id: row.id.clone(),
            name: row.name.clone(),
            namespace: row.namespace.clone(),
            status: row.status.clone(),
            restarts: row.restarts,
        }
    }
}

impl From<ProblemRowWire> for ProblemRow {
    fn from(wire: ProblemRowWire) -> Self {
        ProblemRow {
            id: wire.id,
            name: wire.name,
            namespace: wire.namespace,
            status: wire.status,
            restarts: wire.restarts,
        }
    }
}

/// Serializable mirror of [`NodeRow`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct NodeRowWire {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub cpu_pct: Option<u8>,
    #[serde(default)]
    pub mem_pct: Option<u8>,
    pub note: String,
    pub degraded: bool,
}

impl From<&NodeRow> for NodeRowWire {
    fn from(row: &NodeRow) -> Self {
        NodeRowWire {
            id: row.id.clone(),
            name: row.name.clone(),
            cpu_pct: row.cpu_pct,
            mem_pct: row.mem_pct,
            note: row.note.clone(),
            degraded: row.degraded,
        }
    }
}

impl From<NodeRowWire> for NodeRow {
    fn from(wire: NodeRowWire) -> Self {
        NodeRow {
            id: wire.id,
            name: wire.name,
            cpu_pct: wire.cpu_pct,
            mem_pct: wire.mem_pct,
            note: wire.note,
            degraded: wire.degraded,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct PodSummaryWire {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub restarts: u32,
}

impl From<&openkite_ui::overview::PodSummary> for PodSummaryWire {
    fn from(row: &openkite_ui::overview::PodSummary) -> Self {
        PodSummaryWire {
            id: row.id.clone(),
            name: row.name.clone(),
            namespace: row.namespace.clone(),
            status: row.status.clone(),
            restarts: row.restarts,
        }
    }
}

impl From<PodSummaryWire> for openkite_ui::overview::PodSummary {
    fn from(wire: PodSummaryWire) -> Self {
        openkite_ui::overview::PodSummary {
            id: wire.id,
            name: wire.name,
            namespace: wire.namespace,
            status: wire.status,
            restarts: wire.restarts,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct DeploymentRowWire {
    pub name: String,
    pub namespace: String,
    pub have: usize,
    pub want: usize,
}

impl From<&openkite_ui::overview::DeploymentRow> for DeploymentRowWire {
    fn from(row: &openkite_ui::overview::DeploymentRow) -> Self {
        DeploymentRowWire {
            name: row.name.clone(),
            namespace: row.namespace.clone(),
            have: row.have,
            want: row.want,
        }
    }
}

impl From<DeploymentRowWire> for openkite_ui::overview::DeploymentRow {
    fn from(wire: DeploymentRowWire) -> Self {
        openkite_ui::overview::DeploymentRow {
            name: wire.name,
            namespace: wire.namespace,
            have: wire.have,
            want: wire.want,
        }
    }
}

/// Serializable mirror of [`EventRow`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct EventRowWire {
    pub target: Option<String>,
    pub kind: String,
    pub reason: String,
    pub object: String,
    pub message: String,
    pub age: String,
}

impl From<&EventRow> for EventRowWire {
    fn from(row: &EventRow) -> Self {
        EventRowWire {
            target: row.target.clone(),
            kind: row.kind.clone(),
            reason: row.reason.clone(),
            object: row.object.clone(),
            message: row.message.clone(),
            age: row.age.clone(),
        }
    }
}

impl From<EventRowWire> for EventRow {
    fn from(wire: EventRowWire) -> Self {
        EventRow {
            target: wire.target,
            kind: wire.kind,
            reason: wire.reason,
            object: wire.object,
            message: wire.message,
            age: wire.age,
        }
    }
}

/// Recovers a `'static` tone string for a wire value. `CapacityGauge::tone` is
/// `&'static str` on the `openkite-ui` side; the only tones the gauge ever sets are
/// below, so an unrecognised wire value falls back to `"normal"` rather than leaking
/// an allocation into a `'static` slot.
fn static_tone(tone: &str) -> &'static str {
    match tone {
        "warn" => "warn",
        "crit" => "crit",
        "normal" => "normal",
        _ => "normal",
    }
}

/// Serializable mirror of [`CapacityGauge`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct CapacityGaugeWire {
    pub label: String,
    pub value: String,
    pub pct: u8,
    pub tone: String,
}

impl From<&CapacityGauge> for CapacityGaugeWire {
    fn from(gauge: &CapacityGauge) -> Self {
        CapacityGaugeWire {
            label: gauge.label.clone(),
            value: gauge.value.clone(),
            pct: gauge.pct,
            tone: gauge.tone.to_owned(),
        }
    }
}

impl From<CapacityGaugeWire> for CapacityGauge {
    fn from(wire: CapacityGaugeWire) -> Self {
        CapacityGauge {
            label: wire.label,
            value: wire.value,
            pct: wire.pct,
            tone: static_tone(&wire.tone),
        }
    }
}

/// Serializable mirror of [`MetricSource`]. An unknown tag falls back to `Absent`, the
/// type's own default — a client that cannot confirm a source should show the empty
/// state, not claim metrics it cannot back.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum MetricSourceWire {
    MetricsServer,
    Prometheus,
    #[default]
    Absent,
    #[serde(other)]
    Unknown,
}

impl From<MetricSource> for MetricSourceWire {
    fn from(source: MetricSource) -> Self {
        match source {
            MetricSource::MetricsServer => MetricSourceWire::MetricsServer,
            MetricSource::Prometheus => MetricSourceWire::Prometheus,
            MetricSource::Absent => MetricSourceWire::Absent,
        }
    }
}

impl From<MetricSourceWire> for MetricSource {
    fn from(wire: MetricSourceWire) -> Self {
        match wire {
            MetricSourceWire::MetricsServer => MetricSource::MetricsServer,
            MetricSourceWire::Prometheus => MetricSource::Prometheus,
            MetricSourceWire::Absent | MetricSourceWire::Unknown => MetricSource::Absent,
        }
    }
}

/// Serializable mirror of [`Threshold`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThresholdWire {
    pub warn: u8,
    pub crit: u8,
}

impl From<Threshold> for ThresholdWire {
    fn from(threshold: Threshold) -> Self {
        ThresholdWire {
            warn: threshold.warn,
            crit: threshold.crit,
        }
    }
}

impl From<ThresholdWire> for Threshold {
    fn from(wire: ThresholdWire) -> Self {
        // `Threshold::new` clamps `crit` up to `warn`, so a corrupt wire pair (e.g.
        // `crit < warn`) still lands on a valid, total threshold rather than panicking.
        Threshold::new(wire.warn, wire.crit)
    }
}

/// Serializable mirror of [`MetricWindow`]. `Series` keeps its sample cap private, so
/// the wire form carries only the samples (oldest first); rebuilding goes through
/// [`Series::with_samples`], which re-applies the crate's own default cap.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct MetricWindowWire {
    #[serde(default)]
    pub cpu: Vec<u8>,
    #[serde(default)]
    pub mem: Vec<u8>,
    #[serde(default)]
    pub net: Vec<u8>,
    #[serde(default)]
    pub disk: Vec<u8>,
}

impl From<&MetricWindow> for MetricWindowWire {
    fn from(window: &MetricWindow) -> Self {
        MetricWindowWire {
            cpu: window.cpu.samples().to_vec(),
            mem: window.mem.samples().to_vec(),
            net: window.net.samples().to_vec(),
            disk: window.disk.samples().to_vec(),
        }
    }
}

impl From<MetricWindowWire> for MetricWindow {
    fn from(wire: MetricWindowWire) -> Self {
        MetricWindow {
            cpu: Series::with_samples(wire.cpu),
            mem: Series::with_samples(wire.mem),
            net: Series::with_samples(wire.net),
            disk: Series::with_samples(wire.disk),
        }
    }
}

/// Serializable mirror of [`MetricsView`]: the source, threshold and one sample window
/// per selectable range id (`1h`, `6h`, `24h`).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct MetricsViewWire {
    pub source: MetricSourceWire,
    pub threshold: ThresholdWire,
    #[serde(default)]
    pub ranges: BTreeMap<String, MetricWindowWire>,
}

impl Default for ThresholdWire {
    fn default() -> Self {
        Threshold::default().into()
    }
}

impl From<&MetricsView> for MetricsViewWire {
    fn from(view: &MetricsView) -> Self {
        MetricsViewWire {
            source: view.source.into(),
            threshold: view.threshold.into(),
            ranges: view
                .ranges
                .iter()
                .map(|(range, window)| (range.clone(), MetricWindowWire::from(window)))
                .collect(),
        }
    }
}

impl From<MetricsViewWire> for MetricsView {
    fn from(wire: MetricsViewWire) -> Self {
        MetricsView {
            source: wire.source.into(),
            threshold: wire.threshold.into(),
            ranges: wire
                .ranges
                .into_iter()
                .map(|(range, window)| (range, MetricWindow::from(window)))
                .collect(),
        }
    }
}

/// One namespace's usage windows, so the client can rescope the usage charts
/// from real per-namespace data without another fetch.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq, Default)]
pub struct NamespaceMetricsWire {
    pub namespace: String,
    pub metrics: MetricsViewWire,
}

/// Serializable mirror of [`OverviewData`]: everything the overview page renders from,
/// with every `&'static str` field or key turned into an owned `String`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Default)]
pub struct OverviewWire {
    pub cluster: String,
    pub counts: BTreeMap<String, usize>,
    pub pods_total: usize,
    pub pods_running: usize,
    pub pods_by_status: Vec<(String, usize)>,
    pub problems: Vec<ProblemRowWire>,
    pub restarts: Vec<ProblemRowWire>,
    #[serde(default)]
    pub pod_rows: Vec<PodSummaryWire>,
    #[serde(default)]
    pub deployments: Vec<DeploymentRowWire>,
    pub nodes: Vec<NodeRowWire>,
    pub events: Vec<EventRowWire>,
    pub namespaces: Vec<(String, f64)>,
    pub capacity: Vec<CapacityGaugeWire>,
    pub metrics: MetricsViewWire,
    #[serde(default)]
    pub namespace_metrics: Vec<NamespaceMetricsWire>,
}

impl From<&OverviewData> for OverviewWire {
    fn from(data: &OverviewData) -> Self {
        OverviewWire {
            cluster: data.cluster.clone(),
            counts: data.counts.clone(),
            pods_total: data.pods_total,
            pods_running: data.pods_running,
            pods_by_status: data.pods_by_status.clone(),
            problems: data.problems.iter().map(ProblemRowWire::from).collect(),
            restarts: data.restarts.iter().map(ProblemRowWire::from).collect(),
            pod_rows: data.pod_rows.iter().map(PodSummaryWire::from).collect(),
            deployments: data
                .deployments
                .iter()
                .map(DeploymentRowWire::from)
                .collect(),
            nodes: data.nodes.iter().map(NodeRowWire::from).collect(),
            events: data.events.iter().map(EventRowWire::from).collect(),
            namespaces: data.namespaces.clone(),
            capacity: data.capacity.iter().map(CapacityGaugeWire::from).collect(),
            metrics: MetricsViewWire::from(&data.metrics),
            namespace_metrics: data
                .namespace_metrics
                .iter()
                .map(|(namespace, metrics)| NamespaceMetricsWire {
                    namespace: namespace.clone(),
                    metrics: MetricsViewWire::from(metrics),
                })
                .collect(),
        }
    }
}

impl From<OverviewWire> for OverviewData {
    fn from(wire: OverviewWire) -> Self {
        OverviewData {
            cluster: wire.cluster,
            counts: wire.counts,
            pods_total: wire.pods_total,
            pods_running: wire.pods_running,
            pods_by_status: wire.pods_by_status,
            problems: wire.problems.into_iter().map(ProblemRow::from).collect(),
            restarts: wire.restarts.into_iter().map(ProblemRow::from).collect(),
            pod_rows: wire.pod_rows.into_iter().map(Into::into).collect(),
            deployments: wire.deployments.into_iter().map(Into::into).collect(),
            nodes: wire.nodes.into_iter().map(NodeRow::from).collect(),
            events: wire.events.into_iter().map(EventRow::from).collect(),
            namespaces: wire.namespaces,
            capacity: wire.capacity.into_iter().map(CapacityGauge::from).collect(),
            metrics: MetricsView::from(wire.metrics),
            namespace_metrics: wire
                .namespace_metrics
                .into_iter()
                .map(|entry| (entry.namespace, MetricsView::from(entry.metrics)))
                .collect(),
        }
    }
}

/// Serializable mirror of [`OverviewLayout`]. Field names match the `openkite-ui`
/// struct exactly, since the client slice feeds this straight into the same
/// `Overview`/board components that read `OverviewLayout`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct OverviewLayoutWire {
    pub order: Vec<WidgetIdWire>,
    pub hidden: Vec<WidgetIdWire>,
    pub sizes: BTreeMap<WidgetIdWire, SizeWire>,
    pub lanes: BTreeMap<WidgetIdWire, LaneWire>,
    pub threshold: u32,
    pub editing: bool,
}

impl From<&OverviewLayout> for OverviewLayoutWire {
    fn from(layout: &OverviewLayout) -> Self {
        OverviewLayoutWire {
            order: layout
                .order
                .iter()
                .copied()
                .map(WidgetIdWire::from)
                .collect(),
            hidden: layout
                .hidden
                .iter()
                .copied()
                .map(WidgetIdWire::from)
                .collect(),
            sizes: layout
                .sizes
                .iter()
                .map(|(id, size)| (WidgetIdWire::from(*id), SizeWire::from(*size)))
                .collect(),
            lanes: layout
                .lanes
                .iter()
                .map(|(id, lane)| (WidgetIdWire::from(*id), LaneWire::from(*lane)))
                .collect(),
            threshold: layout.threshold,
            editing: layout.editing,
        }
    }
}

impl From<OverviewLayoutWire> for OverviewLayout {
    fn from(wire: OverviewLayoutWire) -> Self {
        OverviewLayout {
            order: wire.order.into_iter().filter_map(to_widget_id).collect(),
            hidden: wire.hidden.into_iter().filter_map(to_widget_id).collect(),
            sizes: wire
                .sizes
                .into_iter()
                .filter_map(|(id, size)| to_widget_id(id).map(|id| (id, Size::from(size))))
                .collect(),
            lanes: wire
                .lanes
                .into_iter()
                .filter_map(|(id, lane)| to_widget_id(id).map(|id| (id, Lane::from(lane))))
                .collect(),
            threshold: wire.threshold,
            editing: wire.editing,
        }
    }
}

/// The whole overview page payload embedded next to the shell props: the board data
/// plus the layout the server rendered it with. This is what `#openkite-overview`
/// carries.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct OverviewPageWire {
    pub data: OverviewWire,
    pub layout: OverviewLayoutWire,
}

/// Builds the wire payload for one overview render.
pub fn overview_page(data: &OverviewData, layout: &OverviewLayout) -> OverviewPageWire {
    OverviewPageWire {
        data: OverviewWire::from(data),
        layout: OverviewLayoutWire::from(layout),
    }
}

/// `<script>` tag embedding the overview page payload as JSON, mirroring
/// `wire::props_script`: escaped so a value containing `</script>` cannot break out of
/// the tag, and empty when the `hydrate` feature is off so a default SSR build never
/// leaks the payload into the page.
#[cfg(feature = "hydrate")]
pub fn overview_script(page: &OverviewPageWire) -> String {
    let json = serde_json::to_string(page).expect("OverviewPageWire always serializes");
    let escaped = json.replace('<', "\\u003c");
    format!("<script id=\"openkite-overview\" type=\"application/json\">{escaped}</script>")
}

#[cfg(not(feature = "hydrate"))]
pub fn overview_script(_page: &OverviewPageWire) -> String {
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openkite_ui::metrics::MetricsView;
    use openkite_ui::overview::WidgetId;

    fn fixture_data() -> OverviewData {
        let mut data = OverviewData {
            cluster: "fixture-cluster".to_owned(),
            pods_total: 12,
            pods_running: 9,
            pods_by_status: vec![("Running".to_owned(), 9), ("Pending".to_owned(), 3)],
            problems: vec![ProblemRow {
                id: "pod-1".to_owned(),
                name: "web-1".to_owned(),
                namespace: "default".to_owned(),
                status: "CrashLoopBackOff".to_owned(),
                restarts: 7,
            }],
            restarts: vec![ProblemRow {
                id: "pod-2".to_owned(),
                name: "web-2".to_owned(),
                namespace: "default".to_owned(),
                status: "Running".to_owned(),
                restarts: 11,
            }],
            nodes: vec![NodeRow {
                id: "node-1".to_owned(),
                name: "node-1".to_owned(),
                cpu_pct: Some(42),
                mem_pct: Some(77),
                note: "ok".to_owned(),
                degraded: true,
            }],
            events: vec![EventRow {
                target: Some("pod-1".to_owned()),
                kind: "Warning".to_owned(),
                reason: "BackOff".to_owned(),
                object: "pod/web-1".to_owned(),
                message: "back-off restarting failed container".to_owned(),
                age: "3m".to_owned(),
            }],
            namespaces: vec![
                ("default".to_owned(), 10.0),
                ("kube-system".to_owned(), 2.0),
            ],
            capacity: vec![CapacityGauge {
                label: "CPU".to_owned(),
                value: "4.2 / 8".to_owned(),
                pct: 52,
                tone: "warn",
            }],
            metrics: fixture_metrics(),
            ..OverviewData::default()
        };
        data.counts.insert("pods".to_owned(), 12);
        data
    }

    fn fixture_metrics() -> MetricsView {
        let mut metrics = MetricsView {
            source: MetricSource::MetricsServer,
            threshold: Threshold::new(70, 85),
            ..MetricsView::default()
        };
        for sample in [10u8, 20, 30] {
            metrics.offer("1h", "cpu", sample);
        }
        for sample in [40u8, 50, 60] {
            metrics.offer("1h", "mem", sample);
        }
        metrics.offer("1h", "net", 5);
        metrics.offer("1h", "net", 6);
        metrics.offer("1h", "disk", 7);
        metrics.offer("6h", "cpu", 12);
        metrics.offer("6h", "cpu", 24);
        metrics
    }

    fn fixture_layout() -> OverviewLayout {
        let mut layout = OverviewLayout::default();
        layout.sizes.insert(WidgetId::Nodes, Size::Full);
        layout.lanes.insert(WidgetId::Problems, Lane::Right);
        layout.hidden.push(WidgetId::Health);
        layout.threshold = 5;
        layout.editing = true;
        layout
    }

    #[test]
    fn overview_data_round_trips_through_wire_json() {
        let data = fixture_data();
        let wire = OverviewWire::from(&data);
        let json = serde_json::to_string(&wire).expect("wire data serializes");
        let parsed: OverviewWire = serde_json::from_str(&json).expect("wire data parses back");
        let restored = OverviewData::from(parsed);

        assert_eq!(restored.cluster, data.cluster);
        assert_eq!(restored.problems, data.problems);
        assert_eq!(restored.restarts, data.restarts);
        assert_eq!(restored.nodes, data.nodes);
        assert_eq!(restored.events, data.events);
        assert_eq!(restored.namespaces, data.namespaces);
        assert_eq!(restored.capacity, data.capacity);
        assert_eq!(restored.counts, data.counts);
        assert_eq!(
            restored.metrics.ranges.keys().collect::<Vec<_>>(),
            data.metrics.ranges.keys().collect::<Vec<_>>(),
            "each range must survive the round trip"
        );
        assert_eq!(
            restored.metrics.series("1h", "cpu").map(|s| s.samples()),
            data.metrics.series("1h", "cpu").map(|s| s.samples()),
            "metric samples must survive the round trip"
        );
        assert_eq!(
            restored.metrics.series("6h", "cpu").map(|s| s.samples()),
            data.metrics.series("6h", "cpu").map(|s| s.samples()),
        );

        // Attention entries: computed from rows that all round-tripped above, so the
        // derived counts must match too.
        assert_eq!(restored.attention(3), data.attention(3));
    }

    #[test]
    fn overview_layout_round_trips_through_wire_json_preserving_widgets() {
        let layout = fixture_layout();
        let wire = OverviewLayoutWire::from(&layout);
        let json = serde_json::to_string(&wire).expect("wire layout serializes");
        let parsed: OverviewLayoutWire =
            serde_json::from_str(&json).expect("wire layout parses back");
        let restored = OverviewLayout::from(parsed);

        assert_eq!(
            restored.order.len(),
            layout.order.len(),
            "widget count must match"
        );
        assert_eq!(
            restored.order, layout.order,
            "widget order (ids) must match"
        );
        assert_eq!(restored.hidden, layout.hidden);
        assert_eq!(restored.sizes, layout.sizes, "per-widget sizes must match");
        assert_eq!(restored.lanes, layout.lanes, "lane assignment must match");
        assert_eq!(restored.threshold, layout.threshold);
        assert_eq!(restored.editing, layout.editing);
    }

    #[test]
    fn overview_page_round_trips_as_one_payload() {
        let data = fixture_data();
        let layout = fixture_layout();
        let page = overview_page(&data, &layout);

        let json = serde_json::to_string(&page).expect("page payload serializes");
        let parsed: OverviewPageWire =
            serde_json::from_str(&json).expect("page payload parses back");

        assert_eq!(parsed.data, page.data);
        assert_eq!(parsed.layout, page.layout);
        assert_eq!(
            OverviewData::from(parsed.data).attention(layout.threshold),
            data.attention(layout.threshold)
        );
    }

    #[test]
    fn unknown_widget_tag_is_dropped_not_panicked() {
        let json = r#"{"order":["attention","not-a-real-widget"],"hidden":[],"sizes":{},"lanes":{},"threshold":3,"editing":false}"#;
        let wire: OverviewLayoutWire =
            serde_json::from_str(json).expect("unknown tag still parses");
        assert_eq!(
            wire.order,
            vec![WidgetIdWire::Attention, WidgetIdWire::Unknown]
        );

        let layout = OverviewLayout::from(wire);
        assert_eq!(
            layout.order,
            vec![WidgetId::Attention],
            "unknown widget id is dropped"
        );
    }

    #[test]
    fn unknown_metric_source_falls_back_to_absent() {
        let json = r#"{"source":"not-a-real-source","threshold":{"warn":70,"crit":85}}"#;
        let wire: MetricsViewWire =
            serde_json::from_str(json).expect("unknown source still parses");
        let view = MetricsView::from(wire);
        assert_eq!(view.source, MetricSource::Absent);
        assert!(view.ranges.is_empty());
    }

    #[test]
    fn metric_windows_serialize_keyed_by_range() {
        let wire = MetricsViewWire::from(&fixture_metrics());
        let json = serde_json::to_value(&wire).expect("metrics view serializes");
        assert_eq!(json["ranges"]["1h"]["cpu"], serde_json::json!([10, 20, 30]));
        assert_eq!(json["ranges"]["6h"]["cpu"], serde_json::json!([12, 24]));
        assert!(json["ranges"].get("24h").is_none());

        let parsed: MetricsViewWire = serde_json::from_value(json).expect("metrics view parses");
        let restored = MetricsView::from(parsed);
        assert_eq!(
            restored.series("6h", "cpu").map(|s| s.samples()),
            Some(&[12, 24][..])
        );
        assert!(restored.series("24h", "cpu").is_none());
    }

    #[test]
    fn group_mirrors_round_trip() {
        let full = Group::Full(WidgetId::Usage);
        let band = Group::Band {
            left: vec![WidgetId::Nodes],
            right: vec![WidgetId::Events, WidgetId::Health],
        };

        for group in [full, band] {
            let wire = GroupWire::from(&group);
            let json = serde_json::to_string(&wire).expect("group serializes");
            let parsed: GroupWire = serde_json::from_str(&json).expect("group parses back");
            assert_eq!(Group::from(parsed), group);
        }
    }
}
