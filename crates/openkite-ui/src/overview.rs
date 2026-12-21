//! Overview board model: which widgets exist, how the layout is stored, and what
//! data each visible widget asks for.
//!
//! The board never queries on its own. It reports the interests its visible
//! widgets need, so hiding a widget stops the caller fetching for it.

use std::collections::BTreeMap;

use crate::table::Row;

/// The eight board widgets, in their default order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum WidgetId {
    Attention,
    Usage,
    Problems,
    Restarts,
    Capacity,
    Nodes,
    Health,
    Events,
}

impl WidgetId {
    /// Default order, matching the reference board.
    pub const ALL: [WidgetId; 8] = [
        WidgetId::Attention,
        WidgetId::Usage,
        WidgetId::Problems,
        WidgetId::Restarts,
        WidgetId::Capacity,
        WidgetId::Nodes,
        WidgetId::Health,
        WidgetId::Events,
    ];

    /// Stable key used in markup and in the saved layout.
    pub fn id(self) -> &'static str {
        match self {
            WidgetId::Attention => "attention",
            WidgetId::Usage => "usage",
            WidgetId::Problems => "problems",
            WidgetId::Restarts => "restarts",
            WidgetId::Capacity => "capacity",
            WidgetId::Nodes => "nodes",
            WidgetId::Health => "health",
            WidgetId::Events => "events",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        WidgetId::ALL.iter().copied().find(|w| w.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            WidgetId::Attention => "Needs attention",
            WidgetId::Usage => "Cluster usage",
            WidgetId::Problems => "Pending & failing pods",
            WidgetId::Restarts => "High pod restarts",
            WidgetId::Capacity => "Capacity",
            WidgetId::Nodes => "Nodes",
            WidgetId::Health => "Workload health",
            WidgetId::Events => "Recent events",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            WidgetId::Attention => "Failing pods, degraded workloads and warnings at a glance.",
            WidgetId::Usage => "CPU and memory across the selected namespaces.",
            WidgetId::Problems => "Pods that are not running, with restart counts.",
            WidgetId::Restarts => "Pods that restart most often. Set your own threshold.",
            WidgetId::Capacity => "Requests against allocatable CPU, memory, pods and storage.",
            WidgetId::Nodes => "Per-node CPU and memory utilisation.",
            WidgetId::Health => "Pods by status and the busiest namespaces.",
            WidgetId::Events => "Latest cluster events with a warnings filter.",
        }
    }

    /// Width a widget takes when the saved layout has no opinion.
    pub fn default_size(self) -> Size {
        match self {
            WidgetId::Attention | WidgetId::Usage | WidgetId::Events => Size::Full,
            _ => Size::Half,
        }
    }

    /// Row data this widget reads.
    pub fn interests(self) -> &'static [Interest] {
        match self {
            WidgetId::Attention => &[
                Interest::Pods,
                Interest::Deployments,
                Interest::Nodes,
                Interest::Events,
            ],
            WidgetId::Usage | WidgetId::Problems | WidgetId::Restarts => &[Interest::Pods],
            WidgetId::Capacity => &[],
            WidgetId::Nodes => &[Interest::Nodes],
            WidgetId::Health => &[Interest::Pods, Interest::Namespaces],
            WidgetId::Events => &[Interest::Events],
        }
    }
}

/// A query a widget needs. Hiding the widget drops the interest.
#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Interest {
    Pods,
    Deployments,
    Nodes,
    Events,
    Namespaces,
}

impl Interest {
    pub fn kind(self) -> &'static str {
        match self {
            Interest::Pods => "pods",
            Interest::Deployments => "deployments",
            Interest::Nodes => "nodes",
            Interest::Events => "events",
            Interest::Namespaces => "namespaces",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Full,
    Half,
}

impl Size {
    pub fn id(self) -> &'static str {
        match self {
            Size::Full => "full",
            Size::Half => "half",
        }
    }

    fn flip(self) -> Self {
        match self {
            Size::Full => Size::Half,
            Size::Half => Size::Full,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    Left,
    Right,
}

impl Lane {
    pub fn id(self) -> &'static str {
        match self {
            Lane::Left => "L",
            Lane::Right => "R",
        }
    }
}

/// One rendered row of the board: a full-width widget, or a band of two lanes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Group {
    Full(WidgetId),
    Band {
        left: Vec<WidgetId>,
        right: Vec<WidgetId>,
    },
}

/// Board layout: order, visibility, per-widget size and lane, restart threshold.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OverviewLayout {
    pub order: Vec<WidgetId>,
    pub hidden: Vec<WidgetId>,
    pub sizes: BTreeMap<WidgetId, Size>,
    pub lanes: BTreeMap<WidgetId, Lane>,
    pub threshold: u32,
    pub editing: bool,
}

impl Default for OverviewLayout {
    fn default() -> Self {
        Self {
            order: WidgetId::ALL.to_vec(),
            hidden: Vec::new(),
            sizes: BTreeMap::new(),
            lanes: BTreeMap::new(),
            threshold: 3,
            editing: false,
        }
    }
}

impl OverviewLayout {
    pub fn size(&self, id: WidgetId) -> Size {
        self.sizes.get(&id).copied().unwrap_or(id.default_size())
    }

    pub fn is_hidden(&self, id: WidgetId) -> bool {
        self.hidden.contains(&id)
    }

    pub fn visible(&self) -> Vec<WidgetId> {
        self.order
            .iter()
            .copied()
            .filter(|id| !self.is_hidden(*id))
            .collect()
    }

    /// Rows the board needs: full-width widgets stand alone, half-width widgets
    /// share a band, balanced by rough height so the lanes stay level.
    pub fn groups(&self) -> Vec<Group> {
        let mut out = Vec::new();
        let mut band: Option<(Vec<WidgetId>, Vec<WidgetId>)> = None;
        let (mut left, mut right) = (0u32, 0u32);

        for id in self.visible() {
            if self.size(id) == Size::Full {
                if let Some((l, r)) = band.take() {
                    out.push(Group::Band { left: l, right: r });
                }
                left = 0;
                right = 0;
                out.push(Group::Full(id));
                continue;
            }
            let (l, r) = band.get_or_insert_with(|| (Vec::new(), Vec::new()));
            let lane = match self.lanes.get(&id).copied() {
                Some(lane) => lane,
                None if left <= right => Lane::Left,
                None => Lane::Right,
            };
            match lane {
                Lane::Left => {
                    l.push(id);
                    left += weight(id);
                }
                Lane::Right => {
                    r.push(id);
                    right += weight(id);
                }
            }
        }
        if let Some((l, r)) = band {
            out.push(Group::Band { left: l, right: r });
        }
        out
    }

    /// Moves a widget one slot inside its own lane or the full-width run.
    pub fn move_by(&mut self, id: WidgetId, delta: isize) -> bool {
        let mut groups = self.groups();
        let Some(gi) = groups.iter().position(|g| match g {
            Group::Full(w) => *w == id,
            Group::Band { left, right } => left.contains(&id) || right.contains(&id),
        }) else {
            return false;
        };

        match &mut groups[gi] {
            Group::Full(_) => {
                let j = gi as isize + delta;
                if j < 0 || j as usize >= groups.len() {
                    return false;
                }
                groups.swap(gi, j as usize);
            }
            Group::Band { left, right } => {
                let lane = if left.contains(&id) { left } else { right };
                let i = match lane.iter().position(|w| *w == id) {
                    Some(i) => i,
                    None => return false,
                };
                let j = i as isize + delta;
                if j < 0 || j as usize >= lane.len() {
                    return false;
                }
                lane.swap(i, j as usize);
            }
        }
        self.commit(groups);
        true
    }

    /// Moves a half-width widget into the other lane of its band.
    pub fn swap_lane(&mut self, id: WidgetId) -> bool {
        let mut groups = self.groups();
        let Some(group) = groups.iter_mut().find(|g| match g {
            Group::Band { left, right } => left.contains(&id) || right.contains(&id),
            Group::Full(_) => false,
        }) else {
            return false;
        };
        let Group::Band { left, right } = group else {
            return false;
        };
        if left.contains(&id) {
            left.retain(|w| *w != id);
            right.push(id);
        } else {
            right.retain(|w| *w != id);
            left.push(id);
        }
        self.commit(groups);
        true
    }

    /// Drops a half-width widget into `lane`, before `before` when that widget
    /// is still visible. Full-width widgets cannot land in a lane.
    pub fn drop_into_lane(&mut self, id: WidgetId, lane: Lane, before: Option<WidgetId>) -> bool {
        if self.size(id) != Size::Half || self.is_hidden(id) {
            return false;
        }
        let before = before.filter(|other| *other != id && !self.is_hidden(*other));
        if let Some(target) = before {
            if self.size(target) != Size::Half {
                return false;
            }
        }
        self.order.retain(|widget| *widget != id);
        let index = before
            .and_then(|target| self.order.iter().position(|widget| *widget == target))
            .unwrap_or(self.order.len());
        self.order.insert(index, id);
        self.lanes.insert(id, lane);
        true
    }

    /// Flattens bands back into order and records the lane each widget landed in.
    fn commit(&mut self, groups: Vec<Group>) {
        let mut order = Vec::new();
        let mut lanes = std::collections::BTreeMap::new();
        for group in groups {
            match group {
                Group::Full(w) => order.push(w),
                Group::Band { left, right } => {
                    for w in left {
                        order.push(w);
                        lanes.insert(w, Lane::Left);
                    }
                    for w in right {
                        order.push(w);
                        lanes.insert(w, Lane::Right);
                    }
                }
            }
        }
        for w in &self.order {
            if !order.contains(w) {
                order.push(*w);
            }
        }
        self.order = order;
        self.lanes = lanes;
    }

    pub fn toggle_size(&mut self, id: WidgetId) {
        let size = self.size(id).flip();
        self.sizes.insert(id, size);
        if size == Size::Full {
            self.lanes.remove(&id);
        }
    }

    pub fn hide(&mut self, id: WidgetId) {
        if !self.hidden.contains(&id) {
            self.hidden.push(id);
        }
    }

    pub fn show(&mut self, id: WidgetId) {
        self.hidden.retain(|w| *w != id);
    }

    pub fn reset(&mut self) {
        let editing = self.editing;
        *self = OverviewLayout {
            editing,
            ..OverviewLayout::default()
        };
    }

    /// Interests of the visible widgets only, sorted and deduplicated.
    pub fn interests(&self) -> Vec<Interest> {
        let mut out: Vec<Interest> = self
            .visible()
            .iter()
            .flat_map(|id| id.interests().iter().copied())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Saved form: `threshold;order=a,b;hidden=x;size=a:half;lane=b:R`.
    pub fn encode(&self) -> String {
        let order: Vec<&str> = self.order.iter().map(|w| w.id()).collect();
        let hidden: Vec<&str> = self.hidden.iter().map(|w| w.id()).collect();
        let sizes: Vec<String> = self
            .sizes
            .iter()
            .map(|(w, s)| format!("{}:{}", w.id(), s.id()))
            .collect();
        let lanes: Vec<String> = self
            .lanes
            .iter()
            .map(|(w, l)| format!("{}:{}", w.id(), l.id()))
            .collect();
        format!(
            "{};order={};hidden={};size={};lane={}",
            self.threshold,
            order.join(","),
            hidden.join(","),
            sizes.join(","),
            lanes.join(",")
        )
    }

    /// Reads a saved layout, dropping keys this build no longer knows.
    pub fn decode(raw: &str) -> Self {
        let mut layout = OverviewLayout::default();
        let mut parts = raw.split(';');
        if let Some(thr) = parts.next().and_then(|t| t.parse::<u32>().ok()) {
            layout.threshold = thr;
        }
        let mut order: Vec<WidgetId> = Vec::new();
        for part in parts {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            match key {
                "order" => {
                    for id in value.split(',').filter_map(WidgetId::from_id) {
                        if !order.contains(&id) {
                            order.push(id);
                        }
                    }
                }
                "hidden" => {
                    layout.hidden = value.split(',').filter_map(WidgetId::from_id).collect();
                }
                "size" => {
                    for (id, mode) in pairs(value) {
                        if let Some(id) = WidgetId::from_id(id) {
                            let size = if mode == "full" {
                                Size::Full
                            } else {
                                Size::Half
                            };
                            layout.sizes.insert(id, size);
                        }
                    }
                }
                "lane" => {
                    for (id, lane) in pairs(value) {
                        if let Some(id) = WidgetId::from_id(id) {
                            let lane = if lane == "R" { Lane::Right } else { Lane::Left };
                            layout.lanes.insert(id, lane);
                        }
                    }
                }
                _ => {}
            }
        }
        for id in WidgetId::ALL {
            if !order.contains(&id) {
                order.push(id);
            }
        }
        layout.order = order;
        layout
    }
}

/// Everything the board can ask for. The view emits these; the caller owns the state.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BoardAction {
    Move {
        id: WidgetId,
        delta: isize,
    },
    SwapLane(WidgetId),
    ToggleSize(WidgetId),
    Hide(WidgetId),
    Show(WidgetId),
    Reset,
    ToggleEdit,
    Threshold(u32),
    Goto(String),
    OpenKind(&'static str),
    /// Open a served kind pre-filtered for an attention tile, carrying the
    /// visible chip label and predicate the destination route should apply.
    OpenFiltered {
        kind: &'static str,
        filter: String,
        label: String,
    },
    /// Drop a dragged widget into `lane`, before `before` when that widget is
    /// still visible (otherwise at the end of the lane's run).
    Drop {
        id: WidgetId,
        lane: Lane,
        before: Option<WidgetId>,
    },
    ClearNamespaces,
}

/// Splits `a:half,b:full` into pairs.
fn pairs(value: &str) -> impl Iterator<Item = (&str, &str)> {
    value.split(',').filter_map(|entry| entry.split_once(':'))
}

fn weight(id: WidgetId) -> u32 {
    match id {
        WidgetId::Usage | WidgetId::Nodes | WidgetId::Events => 2,
        _ => 1,
    }
}

/// A pod that needs a look, as the board shows it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProblemRow {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub restarts: u32,
}

/// One pod's status/restart summary. Kept for every pod (not only problem
/// pods) so the client can recompute totals and attention counts when the
/// namespace selection changes without another server fetch.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct PodSummary {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub status: String,
    pub restarts: u32,
}

/// A Deployment's ready/desired replica counts. `have < want` is the mockup's
/// "degraded workload" predicate.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct DeploymentRow {
    pub name: String,
    pub namespace: String,
    pub have: usize,
    pub want: usize,
}

impl DeploymentRow {
    pub fn is_degraded(&self) -> bool {
        self.have < self.want
    }
}

/// Drag gesture contract from the mockup: 3 px mouse, 6 px touch, and a
/// 260 ms long-press before a touch on the panel head starts dragging.
pub const MOUSE_DRAG_THRESHOLD: f64 = 3.0;
pub const TOUCH_DRAG_THRESHOLD: f64 = 6.0;
pub const HEAD_TOUCH_LONG_PRESS_MS: u64 = 260;

/// Movement threshold for a pointer type.
pub fn drag_threshold(pointer_type: &str) -> f64 {
    if pointer_type.eq_ignore_ascii_case("touch") {
        TOUCH_DRAG_THRESHOLD
    } else {
        MOUSE_DRAG_THRESHOLD
    }
}

/// Whether a press on the grip or panel head may start a drag. A grip starts
/// immediately; a touch on the head must be held for the long-press delay.
pub fn drag_start_allowed(from_head: bool, pointer_type: &str, held_ms: u64) -> bool {
    !from_head || !pointer_type.eq_ignore_ascii_case("touch") || held_ms >= HEAD_TOUCH_LONG_PRESS_MS
}

/// Whether pointer movement has crossed the drag threshold.
pub fn drag_moved(start_x: f64, start_y: f64, x: f64, y: f64, pointer_type: &str) -> bool {
    let dx = x - start_x;
    let dy = y - start_y;
    let threshold = drag_threshold(pointer_type);
    dx * dx + dy * dy >= threshold * threshold
}

/// Everything the board renders from: counts plus rows for the visible widgets.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct OverviewData {
    pub cluster: String,
    pub counts: BTreeMap<String, usize>,
    pub pods_total: usize,
    pub pods_running: usize,
    pub pods_by_status: Vec<(String, usize)>,
    pub problems: Vec<ProblemRow>,
    pub restarts: Vec<ProblemRow>,
    /// Every pod's namespace/status/restarts, used for namespace scoping.
    pub pod_rows: Vec<PodSummary>,
    /// Deployments with ready/desired counts, used for the degraded tile.
    pub deployments: Vec<DeploymentRow>,
    pub nodes: Vec<NodeRow>,
    pub events: Vec<EventRow>,
    /// Top namespaces by real CPU usage (cores), already filtered to non-zero
    /// and sorted descending. Empty when no metrics answered.
    pub namespaces: Vec<(String, f64)>,
    pub capacity: Vec<CapacityGauge>,
    /// Source, band and windowed samples the usage charts draw from. Empty until a
    /// caller attaches one, which is what a cluster without metrics-server looks like.
    pub metrics: crate::metrics::MetricsView,
    /// Per-namespace usage windows, keyed by namespace, so selecting namespaces
    /// recomputes the usage charts from real data instead of leaving them cluster-wide.
    pub namespace_metrics: Vec<(String, crate::metrics::MetricsView)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NodeRow {
    pub id: String,
    pub name: String,
    /// Live node utilisation from `metrics.k8s.io` as a share of allocatable;
    /// `None` when metrics are unavailable (never a request-pressure stand-in).
    pub cpu_pct: Option<u8>,
    pub mem_pct: Option<u8>,
    /// Pill label: role(s), `Cordoned`, `Ready`, or `NotReady`.
    pub note: String,
    /// Warning tone: cordoned or not-ready nodes.
    pub degraded: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EventRow {
    pub target: Option<String>,
    pub kind: String,
    pub reason: String,
    pub object: String,
    pub message: String,
    pub age: String,
}

impl EventRow {
    /// Namespace carried in a namespaced `data-goto` target (`kind/ns/name`).
    /// Cluster-scoped targets (`node/name`) and missing targets return `None`.
    pub fn namespace(&self) -> Option<&str> {
        let mut parts = self.target.as_deref()?.split('/');
        let _kind = parts.next()?;
        let namespace = parts.next()?;
        let name = parts.next()?;
        if namespace.is_empty() || name.is_empty() || parts.next().is_some() {
            return None;
        }
        Some(namespace)
    }
}

/// Which events the overview board lists. `all` keeps every event; `Warning`
/// narrows the table to warning events, matching the two chips in the widget.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EventFilter {
    #[default]
    All,
    Warning,
}

impl EventFilter {
    /// The value carried by `data-evf` and the chip's active class key.
    pub fn key(self) -> &'static str {
        match self {
            EventFilter::All => "all",
            EventFilter::Warning => "Warning",
        }
    }

    /// Whether `row` is shown while this filter is active.
    pub fn accepts(self, row: &EventRow) -> bool {
        match self {
            EventFilter::All => true,
            EventFilter::Warning => row.kind == "Warning",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CapacityGauge {
    pub label: String,
    pub value: String,
    pub pct: u8,
    pub tone: &'static str,
}

/// What the "needs attention" widget counts.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Attention {
    pub failing: usize,
    pub pending: usize,
    pub restarts: usize,
    pub degraded: usize,
    pub nodes: usize,
    pub warnings: usize,
}

impl OverviewData {
    /// Counts the attention widget from rows already in hand.
    pub fn attention(&self, threshold: u32) -> Attention {
        let failing = self
            .problems
            .iter()
            .filter(|p| p.status == "CrashLoopBackOff" || p.status == "Failed")
            .count();
        let pending = self
            .problems
            .iter()
            .filter(|p| p.status == "Pending" || p.status == "ContainerCreating")
            .count();
        Attention {
            failing,
            pending,
            restarts: self
                .restarts
                .iter()
                .filter(|p| p.restarts >= threshold)
                .count(),
            degraded: self.deployments.iter().filter(|d| d.is_degraded()).count(),
            // `note` is a pill label and may hold a role such as
            // "control-plane"; the table's status cell is what decides
            // NotReady/Cordoned, mirrored here by `degraded`.
            nodes: self.nodes.iter().filter(|n| n.degraded).count(),
            warnings: self.events.iter().filter(|e| e.kind == "Warning").count(),
        }
    }

    /// Board data from the caller's counts plus whatever rows were fetched.
    pub fn from_counts(cluster: impl Into<String>, counts: &crate::shell::Counts) -> Self {
        OverviewData {
            cluster: cluster.into(),
            counts: counts.as_map().clone(),
            ..OverviewData::default()
        }
    }

    /// Attaches the metrics window the usage charts draw from.
    pub fn with_metrics(mut self, metrics: crate::metrics::MetricsView) -> Self {
        self.metrics = metrics;
        self
    }

    /// Attaches Deployment ready/desired rows for the degraded-workloads tile.
    pub fn with_deployments(mut self, deployments: Vec<DeploymentRow>) -> Self {
        self.deployments = deployments;
        self
    }

    /// Sorts pod rows into the problems and restarts lists. Every pod with at
    /// least one restart is kept; the restart threshold is applied client-side
    /// from the persisted layout, so lowering it to 1 recovers one-restart pods.
    pub fn with_pods(mut self, pods: Vec<Row>, _threshold: u32) -> Self {
        self.pods_total = pods.len();
        self.pods_running = 0;
        self.problems.clear();
        self.restarts.clear();
        self.pod_rows.clear();
        let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
        for pod in &pods {
            let status = pod.cell("status").to_string();
            if status == "Running" {
                self.pods_running += 1;
            }
            *statuses.entry(status.clone()).or_default() += 1;
            let restarts = pod.cell("restarts").parse::<u32>().unwrap_or(0);
            let namespace = pod.namespace.clone().unwrap_or_default();
            self.pod_rows.push(PodSummary {
                id: pod.id.clone(),
                name: pod.name.clone(),
                namespace: namespace.clone(),
                status: status.clone(),
                restarts,
            });
            let entry = ProblemRow {
                id: pod.id.clone(),
                name: pod.name.clone(),
                namespace,
                status: status.clone(),
                restarts,
            };
            if matches!(
                status.as_str(),
                "Pending" | "ContainerCreating" | "CrashLoopBackOff" | "Failed"
            ) {
                self.problems.push(entry.clone());
            }
            if restarts >= 1 {
                self.restarts.push(entry);
            }
        }
        self.problems.sort_by_key(|p| std::cmp::Reverse(p.restarts));
        self.restarts.sort_by_key(|p| std::cmp::Reverse(p.restarts));
        self.pods_by_status = statuses.into_iter().collect();
        self
    }

    /// Top namespaces by CPU: drop zero/negative values, sort descending by
    /// usage, break ties by name so the order is deterministic.
    pub fn namespace_ranking(&self) -> Vec<(String, f64)> {
        let mut rows: Vec<(String, f64)> = self
            .namespaces
            .iter()
            .filter(|(_, cpu)| *cpu > 0.0)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        rows
    }

    /// Recomputes namespace-aware cards from the full cluster rows. Capacity,
    /// nodes and cluster metric windows stay cluster-wide, matching the mockup.
    pub fn scoped(&self, selected: &[String]) -> Self {
        if selected.is_empty() {
            return self.clone();
        }
        let wanted = |namespace: &str| selected.iter().any(|ns| ns == namespace);
        let mut scoped = self.clone();

        if !self.pod_rows.is_empty() {
            let pods: Vec<PodSummary> = self
                .pod_rows
                .iter()
                .filter(|pod| wanted(&pod.namespace))
                .cloned()
                .collect();
            scoped.pods_total = pods.len();
            scoped.pods_running = pods.iter().filter(|p| p.status == "Running").count();
            let mut statuses: BTreeMap<String, usize> = BTreeMap::new();
            for pod in &pods {
                *statuses.entry(pod.status.clone()).or_default() += 1;
            }
            scoped.pods_by_status = statuses.into_iter().collect();
            scoped.problems = Vec::new();
            scoped.restarts = Vec::new();
            for pod in &pods {
                let entry = ProblemRow {
                    id: pod.id.clone(),
                    name: pod.name.clone(),
                    namespace: pod.namespace.clone(),
                    status: pod.status.clone(),
                    restarts: pod.restarts,
                };
                if matches!(
                    pod.status.as_str(),
                    "Pending" | "ContainerCreating" | "CrashLoopBackOff" | "Failed"
                ) {
                    scoped.problems.push(entry.clone());
                }
                if pod.restarts >= 1 {
                    scoped.restarts.push(entry);
                }
            }
            scoped
                .problems
                .sort_by_key(|p| std::cmp::Reverse(p.restarts));
            scoped
                .restarts
                .sort_by_key(|p| std::cmp::Reverse(p.restarts));
            scoped.pod_rows = pods;
        }

        scoped.deployments = self
            .deployments
            .iter()
            .filter(|row| wanted(&row.namespace))
            .cloned()
            .collect();
        scoped.events = self
            .events
            .iter()
            .filter(|event| event.namespace().map(wanted).unwrap_or(false))
            .cloned()
            .collect();
        scoped.namespaces = self
            .namespaces
            .iter()
            .filter(|(namespace, _)| wanted(namespace))
            .cloned()
            .collect();
        if !self.namespace_metrics.is_empty() {
            let chosen: Vec<&crate::metrics::MetricsView> = self
                .namespace_metrics
                .iter()
                .filter(|(namespace, _)| wanted(namespace))
                .map(|(_, metrics)| metrics)
                .collect();
            let mut merged = self.metrics.clone();
            merged.cpu = sum_series(chosen.iter().map(|metrics| &metrics.cpu));
            merged.mem = sum_series(chosen.iter().map(|metrics| &metrics.mem));
            merged.net = sum_series(chosen.iter().map(|metrics| &metrics.net));
            merged.disk = sum_series(chosen.iter().map(|metrics| &metrics.disk));
            scoped.metrics = merged;
        }
        scoped.counts = self.counts.clone();
        scoped.counts.insert("pods".to_owned(), scoped.pods_total);
        scoped
    }
}

/// Point-wise sum of aligned series tails, clamped to a percentage. The series
/// are shares of the same cluster allocatable, so adding selected namespaces
/// gives the selected share without inventing samples.
fn sum_series<'a>(
    series: impl Iterator<Item = &'a crate::metrics::Series>,
) -> crate::metrics::Series {
    let lines: Vec<&crate::metrics::Series> = series.filter(|line| !line.is_empty()).collect();
    let longest = lines.iter().map(|line| line.len()).max().unwrap_or(0);
    let mut out = crate::metrics::Series::default();
    for index in 0..longest {
        let total: u32 = lines
            .iter()
            .filter_map(|line| {
                let skip = longest - line.len();
                line.samples()
                    .get(index.checked_sub(skip)?)
                    .copied()
                    .map(u32::from)
            })
            .sum();
        out.push(total.min(100) as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str) -> EventRow {
        EventRow {
            target: None,
            kind: kind.to_owned(),
            reason: "BackOff".to_owned(),
            object: "pod/api-0".to_owned(),
            message: "restarting".to_owned(),
            age: "2m".to_owned(),
        }
    }

    #[test]
    fn event_filter_keeps_every_event_for_all_and_warnings_only_for_warning() {
        let warning = event("Warning");
        let normal = event("Normal");
        assert_eq!(EventFilter::All.key(), "all");
        assert_eq!(EventFilter::Warning.key(), "Warning");
        assert!(EventFilter::All.accepts(&warning));
        assert!(EventFilter::All.accepts(&normal));
        assert!(EventFilter::Warning.accepts(&warning));
        assert!(!EventFilter::Warning.accepts(&normal));
    }

    #[test]
    fn restarts_keep_every_pod_above_one_so_the_client_threshold_can_choose() {
        use crate::table::Row;
        let rows = vec![
            Row::new("pod/prod/a", "a")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "1"),
            Row::new("pod/prod/b", "b")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "4"),
            Row::new("pod/prod/c", "c")
                .with_namespace("prod")
                .with_cell("status", "CrashLoopBackOff")
                .with_cell("restarts", "5"),
        ];
        let data = OverviewData::default().with_pods(rows, 3);
        assert_eq!(data.restarts.len(), 3);
        assert_eq!(data.attention(1).restarts, 3);
        assert_eq!(data.attention(3).restarts, 2);
        assert_eq!(data.attention(5).restarts, 1);
        assert_eq!(data.attention(10).restarts, 0);
    }

    #[test]
    fn namespace_scope_filters_rows_but_leaves_cluster_level_cards_alone() {
        use crate::table::Row;
        let rows = vec![
            Row::new("pod/prod/a", "a")
                .with_namespace("prod")
                .with_cell("status", "CrashLoopBackOff")
                .with_cell("restarts", "4"),
            Row::new("pod/prod/b", "b")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "0"),
            Row::new("pod/staging/c", "c")
                .with_namespace("staging")
                .with_cell("status", "Pending")
                .with_cell("restarts", "2"),
        ];
        let mut data = OverviewData::default()
            .with_pods(rows, 3)
            .with_deployments(vec![
                DeploymentRow {
                    name: "api".to_owned(),
                    namespace: "prod".to_owned(),
                    have: 1,
                    want: 2,
                },
                DeploymentRow {
                    name: "web".to_owned(),
                    namespace: "staging".to_owned(),
                    have: 2,
                    want: 2,
                },
            ]);
        data.events = vec![
            EventRow {
                target: Some("pod/prod/a".to_owned()),
                kind: "Warning".to_owned(),
                ..event("Warning")
            },
            EventRow {
                target: Some("pod/staging/c".to_owned()),
                kind: "Warning".to_owned(),
                ..event("Warning")
            },
            EventRow {
                target: Some("node/n1".to_owned()),
                kind: "Warning".to_owned(),
                ..event("Warning")
            },
        ];
        data.nodes = vec![NodeRow {
            id: "node/n1".to_owned(),
            name: "n1".to_owned(),
            cpu_pct: Some(20),
            mem_pct: Some(40),
            note: "NotReady".to_owned(),
            degraded: true,
        }];
        data.namespaces = vec![
            ("prod".to_owned(), 2.0),
            ("staging".to_owned(), 5.0),
            ("idle".to_owned(), 0.0),
        ];
        data.capacity = vec![CapacityGauge {
            label: "CPU".to_owned(),
            value: "1/4".to_owned(),
            pct: 25,
            tone: "normal",
        }];

        let scoped = data.scoped(&["prod".to_owned()]);
        assert_eq!(scoped.pods_total, 2);
        assert_eq!(scoped.problems.len(), 1);
        assert_eq!(scoped.problems[0].namespace, "prod");
        assert_eq!(scoped.restarts.len(), 1);
        assert_eq!(scoped.restarts[0].name, "a");
        assert_eq!(scoped.attention(1).failing, 1);
        assert_eq!(scoped.attention(1).pending, 0);
        assert_eq!(scoped.attention(1).degraded, 1);
        assert_eq!(scoped.attention(1).warnings, 1);
        assert_eq!(scoped.events.len(), 1);
        assert_eq!(scoped.namespaces, vec![("prod".to_owned(), 2.0)]);
        assert_eq!(scoped.nodes, data.nodes);
        assert_eq!(scoped.capacity, data.capacity);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn scoped_usage_recomputes_from_selected_namespaces_only() {
        let mut data = OverviewData::default();
        data.metrics = crate::metrics::MetricsView {
            source: crate::metrics::MetricSource::MetricsServer,
            cpu: crate::metrics::Series::with_samples([10u8, 20]),
            mem: crate::metrics::Series::with_samples([30u8, 40]),
            ..Default::default()
        };
        data.namespace_metrics = vec![
            (
                "prod".to_owned(),
                crate::metrics::MetricsView {
                    source: crate::metrics::MetricSource::MetricsServer,
                    cpu: crate::metrics::Series::with_samples([4u8, 8]),
                    mem: crate::metrics::Series::with_samples([10u8, 15]),
                    ..Default::default()
                },
            ),
            (
                "staging".to_owned(),
                crate::metrics::MetricsView {
                    source: crate::metrics::MetricSource::MetricsServer,
                    cpu: crate::metrics::Series::with_samples([3u8]),
                    mem: crate::metrics::Series::with_samples([5u8]),
                    ..Default::default()
                },
            ),
        ];
        let scoped = data.scoped(&["prod".to_owned(), "staging".to_owned()]);
        assert_eq!(scoped.metrics.cpu.samples(), &[4, 11]);
        assert_eq!(scoped.metrics.mem.samples(), &[10, 20]);
        let only_prod = data.scoped(&["prod".to_owned()]);
        assert_eq!(only_prod.metrics.cpu.samples(), &[4, 8]);
        assert_eq!(only_prod.metrics.mem.samples(), &[10, 15]);
    }

    #[test]
    fn restarts_and_attention_follow_the_persisted_threshold() {
        let rows = vec![
            Row::new("pod/prod/a", "a")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "3"),
            Row::new("pod/prod/b", "b")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "7"),
            Row::new("pod/prod/c", "c")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_cell("restarts", "1"),
        ];
        let data = OverviewData::default().with_pods(rows, 5);
        assert_eq!(data.restarts.len(), 3, "server keeps every restarted pod");
        assert_eq!(data.attention(5).restarts, 1);
        assert_eq!(data.attention(3).restarts, 2);
        assert_eq!(data.attention(1).restarts, 3);
        assert_eq!(data.attention(10).restarts, 0);
    }

    #[test]
    fn namespace_ranking_drops_zero_cpu_and_sorts_descending() {
        let data = OverviewData {
            namespaces: vec![
                ("small".to_owned(), 0.25),
                ("idle".to_owned(), 0.0),
                ("big".to_owned(), 2.5),
                ("mid".to_owned(), 1.0),
            ],
            ..OverviewData::default()
        };
        let ranking = data.namespace_ranking();
        assert_eq!(
            ranking,
            vec![
                ("big".to_owned(), 2.5),
                ("mid".to_owned(), 1.0),
                ("small".to_owned(), 0.25)
            ]
        );
    }

    #[test]
    fn drag_thresholds_match_mouse_and_touch_contract() {
        assert_eq!(drag_threshold("mouse"), 3.0);
        assert_eq!(drag_threshold("touch"), 6.0);
        assert!(!drag_moved(0.0, 0.0, 2.9, 0.0, "mouse"));
        assert!(drag_moved(0.0, 0.0, 3.0, 0.0, "mouse"));
        assert!(!drag_moved(0.0, 0.0, 5.0, 0.0, "touch"));
        assert!(drag_moved(0.0, 0.0, 6.0, 0.0, "touch"));
        assert!(drag_start_allowed(false, "touch", 0));
        assert!(!drag_start_allowed(true, "touch", 259));
        assert!(drag_start_allowed(true, "touch", 260));
        assert!(drag_start_allowed(true, "mouse", 0));
    }

    #[test]
    fn attention_counts_degraded_nodes_not_role_labels() {
        let nodes = [
            ("Ready", "Ready", false),
            ("control-plane", "control-plane", false),
            ("NotReady", "NotReady", true),
            ("Cordoned", "Cordoned", true),
            ("SchedulingDisabled", "SchedulingDisabled", true),
        ]
        .into_iter()
        .map(|(name, note, degraded)| NodeRow {
            id: format!("node/{name}"),
            name: name.to_owned(),
            cpu_pct: None,
            mem_pct: None,
            note: note.to_owned(),
            degraded,
        })
        .collect();
        let data = OverviewData {
            nodes,
            ..OverviewData::default()
        };
        assert_eq!(data.attention(5).nodes, 3);
        for note in ["Ready", "NotReady", "Cordoned", "SchedulingDisabled", ""] {
            assert_eq!(
                crate::table::node_not_ready(note),
                crate::table::filter_matches(note, "not-ready"),
                "{note}"
            );
        }
    }
}
