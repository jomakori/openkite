//! Pure model for the resource table: columns, rows, sorting, filtering, the virtual
//! window, selection and the row-interaction contract.
//!
//! Rendering lives in [`crate::table_view`]; everything here is testable without a DOM,
//! which is what lets the contract be checked across every catalogue kind.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// One table column. `id` matches the row cell key and the sort key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Column {
    pub id: &'static str,
    pub label: &'static str,
}

/// A column resolved for one page. Kinds the app has no hand-written table for take their
/// columns from the API server's own printer columns, so both halves are owned here.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ColumnView {
    pub id: String,
    pub label: String,
}

impl ColumnView {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        ColumnView {
            id: id.into(),
            label: label.into(),
        }
    }

    /// Widen one hand-written column.
    pub fn of(column: &Column) -> Self {
        ColumnView::new(column.id, column.label)
    }
}

/// The workloads list usage summary panel (pods, workloads, namespaces, nodes).
/// Readings are real samples from the live metrics source; an empty `ranges` list
/// carries the reason no reading is available instead of inventing numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UsageSummary {
    pub label: String,
    pub count: usize,
    pub ranges: Vec<UsageRange>,
    pub note: Option<String>,
}

/// One selectable time window of the usage summary, aggregated from the stored
/// readings for that window. A percentage stays `None` until the history covers
/// enough of the window; the UI shows it as unavailable, never as today's value.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UsageRange {
    pub id: String,
    pub label: String,
    pub cpu_pct: Option<u8>,
    pub mem_pct: Option<u8>,
    pub cpu_samples: Vec<u8>,
    pub mem_samples: Vec<u8>,
}

/// Kinds whose list surface carries the usage summary panel.
pub fn summary_kind(kind: &str) -> bool {
    matches!(
        kind,
        "pods" | "deployments" | "statefulsets" | "daemonsets" | "namespaces" | "nodes"
    )
}

/// A table row: identity plus the cell values keyed by column id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub cells: BTreeMap<String, String>,
    /// Child rows shown when the row is expanded (Deployment -> ReplicaSets, ...).
    pub kids: Vec<Row>,
    /// Recent readings for the trend column. `None` on a row whose surface has no
    /// metrics, which is what keeps the column off a list nothing measured.
    pub trend: Option<crate::metrics::Series>,
}

impl Row {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Row {
            id: id.into(),
            name: name.into(),
            namespace: None,
            cells: BTreeMap::new(),
            kids: Vec::new(),
            trend: None,
        }
    }

    /// Attaches the reading history the trend column draws.
    pub fn with_trend(mut self, trend: crate::metrics::Series) -> Self {
        self.trend = Some(trend);
        self
    }

    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = Some(namespace.into());
        self
    }

    pub fn with_cell(mut self, id: impl Into<String>, value: impl Into<String>) -> Self {
        self.cells.insert(id.into(), value.into());
        self
    }

    pub fn with_kids(mut self, kids: Vec<Row>) -> Self {
        self.kids = kids;
        self
    }

    /// Cell text for a column, falling back to the row's own identity fields.
    pub fn cell(&self, column: &str) -> &str {
        match column {
            "name" => &self.name,
            "ns" | "namespace" => self.namespace.as_deref().unwrap_or_default(),
            other => self
                .cells
                .get(other)
                .map(String::as_str)
                .unwrap_or_default(),
        }
    }
}

/// Node a row's kebab menu should target for `drain`: only node rows carry one,
/// and it is the node's own name. Every other kind's menu omits the Drain item.
pub fn verb_menu_node<'a>(kind: &str, row: &'a Row) -> &'a str {
    if kind == "nodes" {
        row.name.as_str()
    } else {
        ""
    }
}

pub const DEFAULT_COLUMNS: &[Column] = &[
    Column {
        id: "name",
        label: "Name",
    },
    Column {
        id: "status",
        label: "Status",
    },
    Column {
        id: "age",
        label: "Age",
    },
];

const APPLICATIONS_COLUMNS: &[Column] = &[
    Column {
        id: "name",
        label: "Name",
    },
    Column {
        id: "sync",
        label: "Sync",
    },
    Column {
        id: "health",
        label: "Health",
    },
    Column {
        id: "repo",
        label: "Repository",
    },
    Column {
        id: "age",
        label: "Age",
    },
];

const APPLICATIONSETS_COLUMNS: &[Column] = &[
    Column {
        id: "name",
        label: "Name",
    },
    Column {
        id: "status",
        label: "Status",
    },
    Column {
        id: "age",
        label: "Age",
    },
];

const APPPROJECTS_COLUMNS: &[Column] = &[
    Column {
        id: "name",
        label: "Name",
    },
    Column {
        id: "description",
        label: "Description",
    },
    Column {
        id: "destinations",
        label: "Destinations",
    },
    Column {
        id: "age",
        label: "Age",
    },
];

/// Curated columns for catalogue kinds that sit outside the generated built-in table.
fn extra_columns(kind: &str) -> Option<&'static [Column]> {
    match kind {
        "applications" => Some(APPLICATIONS_COLUMNS),
        "applicationsets" => Some(APPLICATIONSETS_COLUMNS),
        "appprojects" => Some(APPPROJECTS_COLUMNS),
        _ => None,
    }
}

/// Columns for a hand-written catalogue kind. The static [`namespaced`] list is the
/// fallback for callers without discovery metadata; live tables use [`columns_for`].
pub fn columns(kind: &str) -> Vec<Column> {
    columns_for(kind, namespaced(kind))
}

/// Columns for `kind`, injecting the Namespace column only when discovery reports
/// the kind as namespaced. Curated and printer-column sets are otherwise unchanged.
pub fn columns_for(kind: &str, namespaced: bool) -> Vec<Column> {
    let mut cols: Vec<Column> = extra_columns(kind)
        .or_else(|| {
            crate::table_columns::KIND_COLUMNS
                .iter()
                .find(|(name, _)| *name == kind)
                .map(|(_, cols)| *cols)
        })
        .unwrap_or(DEFAULT_COLUMNS)
        .to_vec();
    if namespaced && !cols.iter().any(|column| column.id == "ns") {
        cols.insert(
            1,
            Column {
                id: "ns",
                label: "Namespace",
            },
        );
    }
    cols
}

/// Kinds whose objects live in a namespace. The hand-curated table has no
/// explicit Namespace column for most of these; the table inserts one after Name.
pub fn namespaced(kind: &str) -> bool {
    matches!(
        kind,
        "pods"
            | "deployments"
            | "statefulsets"
            | "daemonsets"
            | "replicasets"
            | "jobs"
            | "cronjobs"
            | "services"
            | "ingresses"
            | "configmaps"
            | "secrets"
            | "pvcs"
            | "hpas"
            | "networkpolicies"
            | "serviceaccounts"
            | "roles"
            | "rolebindings"
            | "certificates"
            | "servicemonitors"
            | "applications"
            | "applicationsets"
            | "appprojects"
            | "widgets"
    )
}

/// Whether a kind has its own curated column list (rather than the discovery fallback).
pub fn has_curated_columns(kind: &str) -> bool {
    extra_columns(kind).is_some()
        || crate::table_columns::KIND_COLUMNS
            .iter()
            .any(|(name, _)| *name == kind)
}

/// The per-kind row action catalogue, in menu order. Events deliberately have no
/// actions; pods/workloads/nodes get the verbs the backend actually implements.
pub fn row_actions(kind: &str) -> &'static [&'static str] {
    match kind {
        "pods" => &["logs", "shell", "forward", "edit", "delete"],
        "deployments" | "statefulsets" => &["logs", "scale", "restart", "edit", "delete"],
        "daemonsets" => &["logs", "restart", "edit", "delete"],
        "replicasets" | "jobs" => &["logs", "edit", "delete"],
        "cronjobs" => &["trigger", "edit", "delete"],
        "services" => &["forward", "edit", "delete"],
        "nodes" => &["cordon", "drain", "edit"],
        "events" => &[],
        _ => &["edit", "delete"],
    }
}

/// The trend column a measured list carries. Deliberately not part of the generated
/// column table: the prototype injects it after `age` the same way, and a list whose
/// rows carry no readings must not render an empty column.
pub const TREND_COLUMN: Column = Column {
    id: "trend",
    label: "Trend",
};

/// Kinds the prototype gives a trend column.
pub fn trend_kinds(kind: &str) -> bool {
    matches!(
        kind,
        "pods"
            | "nodes"
            | "deployments"
            | "statefulsets"
            | "daemonsets"
            | "replicasets"
            | "namespaces"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

impl SortDir {
    pub fn toggled(self) -> Self {
        match self {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        }
    }

    pub fn aria(self) -> &'static str {
        match self {
            SortDir::Asc => "ascending",
            SortDir::Desc => "descending",
        }
    }

    pub fn mark(self) -> &'static str {
        match self {
            SortDir::Asc => "↑",
            SortDir::Desc => "↓",
        }
    }
}

/// Sort column plus direction. The prototype defaults to name ascending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub dir: SortDir,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            column: "name".to_string(),
            dir: SortDir::Asc,
        }
    }
}

impl Sort {
    pub fn new(column: impl Into<String>, dir: SortDir) -> Self {
        Sort {
            column: column.into(),
            dir,
        }
    }

    /// Clicking the active column flips direction; a new column starts ascending.
    pub fn clicked(&self, column: &str) -> Self {
        if self.column == column {
            Sort {
                column: self.column.clone(),
                dir: self.dir.toggled(),
            }
        } else {
            Sort {
                column: column.to_string(),
                dir: SortDir::Asc,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Density {
    Comfortable,
    Compact,
}

impl Density {
    pub fn toggle(self) -> Self {
        match self {
            Density::Comfortable => Density::Compact,
            Density::Compact => Density::Comfortable,
        }
    }

    /// Row height in CSS pixels, matching the prototype's density classes.
    pub fn row_height(self) -> f64 {
        match self {
            Density::Comfortable => 52.0,
            Density::Compact => 36.0,
        }
    }

    pub fn class(self) -> &'static str {
        match self {
            Density::Comfortable => "comfortable",
            Density::Compact => "compact",
        }
    }
}

/// Per-kind starting values for the create dialog, derived from the manifest the server
/// would otherwise submit unchanged.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CreateDefaults {
    /// Default container image for workloads that create containers.
    #[serde(default)]
    pub image: Option<String>,
    /// Default replica count for workloads that support scaling.
    #[serde(default)]
    pub replicas: Option<u32>,
}

/// Table state. One state per rendered table (the shell keeps one per active kind).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableState {
    pub query: String,
    pub namespace: Option<String>,
    pub sort: Sort,
    pub density: Density,
    pub page_size: usize,
    pub page: usize,
    pub selected: BTreeSet<String>,
    pub hidden: BTreeSet<String>,
    /// Value filters keyed by column id. The prototype's event-type chips are the only
    /// user of this: an id absent from the map means "all", and the map is view-local
    /// state exactly like `query`.
    pub filters: BTreeMap<String, String>,
    /// Chip label for a filter that arrived from an overview attention tile. Cleared
    /// together with the filters when the reader dismisses the chip.
    pub filter_label: Option<String>,
    /// View-local column order set from the column menu; empty means catalogue order.
    /// Only the pinned identity column and the columns this kind actually has are honoured.
    pub order: Vec<String>,
    /// Columns this kind is served with. Empty for a kind with a hand-written table; a
    /// discovered kind fills it from the printer columns its API server advertises, which
    /// is why no kind needs its own entry in the static tables to render.
    pub columns: Vec<ColumnView>,
    /// Whether discovery reports the kind as namespaced. Controls Namespace column
    /// injection and the create dialog's namespace choice.
    pub namespaced: bool,
    /// Starting values for the create dialog, or empty fields for kinds without them.
    pub create_defaults: CreateDefaults,
    pub expanded: BTreeSet<String>,
}

impl Default for TableState {
    fn default() -> Self {
        TableState {
            query: String::new(),
            namespace: None,
            sort: Sort::default(),
            density: Density::Comfortable,
            page_size: 100,
            page: 0,
            selected: BTreeSet::new(),
            hidden: BTreeSet::new(),
            filters: BTreeMap::new(),
            filter_label: None,
            order: Vec::new(),
            columns: Vec::new(),
            namespaced: false,
            create_defaults: CreateDefaults::default(),
            expanded: BTreeSet::new(),
        }
    }
}

impl TableState {
    /// The identity column: it leads the table, cannot be hidden and cannot be moved.
    pub fn pinned_column(kind: &str) -> &'static str {
        columns(kind).first().map(|col| col.id).unwrap_or("name")
    }

    /// Every column this page serves: the discovered set when the kind was resolved from
    /// discovery, the hand-written table otherwise. This is the one place a kind's columns
    /// are chosen, so adding a kind never adds a branch anywhere else. Namespace injection
    /// is driven by discovery metadata, including for printer-column kinds.
    pub fn base_columns(&self, kind: &str) -> Vec<ColumnView> {
        let mut cols: Vec<ColumnView> = if self.columns.is_empty() {
            columns_for(kind, self.namespaced)
                .iter()
                .map(ColumnView::of)
                .collect()
        } else {
            self.columns.clone()
        };
        if self.namespaced && !cols.iter().any(|col| col.id == "ns") {
            cols.insert(1, ColumnView::new("ns", "Namespace"));
        }
        cols
    }

    /// The identity column for this page.
    pub fn pinned(&self, kind: &str) -> String {
        self.base_columns(kind)
            .first()
            .map(|col| col.id.clone())
            .unwrap_or_else(|| "name".to_string())
    }

    /// Every column for `kind`, in the order this view has arranged them. Ids the
    /// view does not know are ignored; columns it has never seen keep catalogue order.
    pub fn ordered_columns(&self, kind: &str) -> Vec<ColumnView> {
        let all = self.base_columns(kind);
        let mut out: Vec<ColumnView> = Vec::with_capacity(all.len());
        for id in &self.order {
            if let Some(col) = all.iter().find(|col| col.id == *id) {
                if !out.iter().any(|seen| seen.id == col.id) {
                    out.push(col.clone());
                }
            }
        }
        for col in all {
            if !out.iter().any(|seen| seen.id == col.id) {
                out.push(col);
            }
        }
        out
    }

    /// Columns actually rendered: the pinned identity column always leads and is
    /// always visible, as in the prototype.
    pub fn visible_columns(&self, kind: &str) -> Vec<ColumnView> {
        let pinned = self.pinned(kind);
        self.ordered_columns(kind)
            .into_iter()
            .filter(|col| col.id == pinned || !self.hidden.contains(&col.id))
            .collect()
    }

    /// Whether the column menu may disable `column`: never the pinned column, and
    /// never the last one still visible.
    pub fn can_hide(&self, kind: &str, column: &str) -> bool {
        if column == self.pinned(kind) {
            return false;
        }
        // The trend column is an extra beside the pinned identity column, so hiding it
        // can never empty the table.
        if column == TREND_COLUMN.id && trend_kinds(kind) {
            return true;
        }
        self.hidden.contains(column) || self.visible_columns(kind).len() > 1
    }

    pub fn set_column_visible(&mut self, kind: &str, column: &str, visible: bool) -> bool {
        if !visible && !self.can_hide(kind, column) {
            return false;
        }
        if visible {
            self.hidden.remove(column);
        } else {
            self.hidden.insert(column.to_string());
        }
        true
    }

    /// Move one column one slot up (`delta` -1) or down (+1) within the view order.
    /// The pinned column keeps the first slot, so a move can never displace it.
    pub fn move_column(&mut self, kind: &str, column: &str, delta: isize) -> bool {
        let pinned = Self::pinned_column(kind);
        if column == pinned {
            return false;
        }
        let ids: Vec<String> = self
            .ordered_columns(kind)
            .into_iter()
            .map(|col| col.id.to_string())
            .collect();
        let Some(from) = ids.iter().position(|id| id == column) else {
            return false;
        };
        let to = (from as isize + delta).clamp(1, ids.len() as isize - 1) as usize;
        if to == from {
            return false;
        }
        let mut next = ids;
        let moved = next.remove(from);
        next.insert(to, moved);
        self.order = next;
        true
    }

    /// Whether the view has moved or hidden anything. Drives the Reset button.
    pub fn columns_customised(&self, kind: &str) -> bool {
        if !self.hidden.is_empty() {
            return true;
        }
        let catalogue: Vec<String> = self
            .base_columns(kind)
            .iter()
            .map(|col| col.id.clone())
            .collect();
        let current: Vec<String> = self
            .ordered_columns(kind)
            .iter()
            .map(|col| col.id.clone())
            .collect();
        current != catalogue
    }

    /// Restore the catalogue order and every column's visibility.
    pub fn reset_columns(&mut self) {
        self.order.clear();
        self.hidden.clear();
    }

    /// Columns for a measured list: the kind's own set with the trend column after
    /// `age`, unless it is hidden. Hiding it is how a list stops asking for readings,
    /// so the column picker doubles as the pause control.
    pub fn columns_with_trend(&self, kind: &str) -> Vec<ColumnView> {
        let mut cols = self.visible_columns(kind);
        if !trend_kinds(kind)
            || self.hidden.contains(TREND_COLUMN.id)
            || cols.iter().any(|col| col.id == TREND_COLUMN.id)
        {
            return cols;
        }
        let at = cols
            .iter()
            .position(|col| col.id == "age")
            .map(|index| index + 1)
            .unwrap_or(cols.len());
        cols.insert(at, ColumnView::of(&TREND_COLUMN));
        cols
    }

    /// Every column the menu must offer: the view's order plus the measured trend column
    /// when this list renders one, hidden columns included so they can be switched back.
    pub fn menu_columns(&self, kind: &str, measured: bool) -> Vec<ColumnView> {
        let mut cols = self.ordered_columns(kind);
        if !measured || !trend_kinds(kind) || cols.iter().any(|col| col.id == TREND_COLUMN.id) {
            return cols;
        }
        let at = cols
            .iter()
            .position(|col| col.id == "age")
            .map(|index| index + 1)
            .unwrap_or(cols.len());
        cols.insert(at, ColumnView::of(&TREND_COLUMN));
        cols
    }

    pub fn toggle_hidden(&mut self, column: &str) {
        if column == "name" {
            return;
        }
        if !self.hidden.remove(column) {
            self.hidden.insert(column.to_string());
        }
    }

    pub fn toggle_expanded(&mut self, row_id: &str) {
        if !self.expanded.remove(row_id) {
            self.expanded.insert(row_id.to_string());
        }
    }

    /// Expand every row that has children.
    pub fn expand_all(&mut self, rows: &[Row]) {
        self.expanded = rows
            .iter()
            .filter(|row| !row.kids.is_empty())
            .map(|row| row.id.clone())
            .collect();
    }

    /// Whether every row with children is currently expanded. This is the single source
    /// of truth for the toolbar's expand/collapse toggle: no parallel flag, so it cannot
    /// drift from what is actually open. A tree with no expandable rows reports `false`
    /// (nothing to collapse), matching the control's default "Expand all" state.
    pub fn all_expanded(&self, rows: &[Row]) -> bool {
        let mut any_expandable = false;
        for row in rows {
            if !row.kids.is_empty() {
                any_expandable = true;
                if !self.expanded.contains(&row.id) {
                    return false;
                }
            }
        }
        any_expandable
    }

    /// Expand everything if it is not already all open, otherwise collapse everything.
    /// This is exactly what the toolbar's single toggle control invokes.
    pub fn toggle_expand_all(&mut self, rows: &[Row]) {
        if self.all_expanded(rows) {
            self.expanded.clear();
        } else {
            self.expand_all(rows);
        }
    }

    pub fn toggle_selected(&mut self, row_id: &str) {
        if !self.selected.remove(row_id) {
            self.selected.insert(row_id.to_string());
        }
    }

    pub fn select_all(&mut self, rows: &[&Row]) {
        for row in rows {
            self.selected.insert(row.id.clone());
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn all_selected(&self, rows: &[&Row]) -> bool {
        !rows.is_empty() && rows.iter().all(|row| self.selected.contains(&row.id))
    }

    pub fn any_selected(&self, rows: &[&Row]) -> bool {
        rows.iter().any(|row| self.selected.contains(&row.id))
    }

    pub fn indeterminate(&self, rows: &[&Row]) -> bool {
        self.any_selected(rows) && !self.all_selected(rows)
    }

    /// Rows matching the query, the namespace chip and every value filter, sorted by
    /// [`Self::sort`].
    pub fn visible<'a>(&self, rows: &'a [Row]) -> Vec<&'a Row> {
        let query = self.query.trim().to_lowercase();
        let mut out: Vec<&Row> = rows
            .iter()
            .filter(|row| {
                self.namespace
                    .as_ref()
                    .is_none_or(|ns| row.namespace.as_deref() == Some(ns.as_str()))
            })
            .filter(|row| {
                self.filters
                    .iter()
                    .all(|(column, value)| filter_matches(row.cell(column), value))
            })
            .filter(|row| query.is_empty() || row_matches(row, &query))
            .collect();
        sort_rows(&mut out, &self.sort);
        out
    }

    /// The active filter for `column`, if any. `None` means the column is unfiltered.
    pub fn filter(&self, column: &str) -> Option<&str> {
        self.filters.get(column).map(String::as_str)
    }

    /// Sets (or, for an empty value, clears) one column's filter.
    pub fn set_filter(&mut self, column: &str, value: &str) {
        if value.is_empty() {
            self.filters.remove(column);
        } else {
            self.filters.insert(column.to_owned(), value.to_owned());
        }
    }

    /// Drops every value filter and the chip label a drill-down arrived with.
    pub fn clear_filters(&mut self) {
        self.filters.clear();
        self.filter_label = None;
        self.page = 0;
    }

    /// Page slice for the pager, clamped to the available rows.
    pub fn page_slice(&self, total: usize) -> Range<usize> {
        let size = self.page_size.max(1);
        let pages = total.div_ceil(size).max(1);
        let page = self.page.min(pages - 1);
        let start = page * size;
        start..(start + size).min(total)
    }

    pub fn page_count(&self, total: usize) -> usize {
        total.div_ceil(self.page_size.max(1)).max(1)
    }
}

/// Splits a drill-down expression such as `status:CrashLoopBackOff|Failed` or
/// `restarts:>=5` into the column id and the value the table matcher reads.
pub fn parse_filter_expression(raw: &str) -> Option<(String, String)> {
    let (column, expression) = raw.split_once(':')?;
    let column = column.trim();
    let expression = expression.trim();
    (!column.is_empty() && !expression.is_empty())
        .then(|| (column.to_owned(), expression.to_owned()))
}

/// Whether a node counts as not ready. Any status other than `Ready` counts,
/// including a cordoned node that is still Ready underneath. Shared by the
/// overview attention tile and the `not-ready` table filter so the count and
/// its drill-down agree.
pub fn node_not_ready(status: &str) -> bool {
    !status.eq_ignore_ascii_case("Ready")
}

/// Whether one cell satisfies a table filter expression.
///
/// Exact values stay case-insensitive; `|` ORs alternatives, comparison
/// operators (`>=`, `<=`, `>`, `<`) compare numbers, `degraded` matches a
/// `have/want` cell with fewer ready replicas, and `not-ready` excludes
/// Ready status. These are the predicates the overview attention tiles emit.
pub fn filter_matches(cell: &str, filter: &str) -> bool {
    let filter = filter.trim();
    if filter.is_empty() {
        return true;
    }
    if filter.eq_ignore_ascii_case("degraded") {
        if let Some((have, want)) = cell.split_once('/') {
            if let (Ok(have), Ok(want)) =
                (have.trim().parse::<usize>(), want.trim().parse::<usize>())
            {
                return have < want;
            }
        }
        return false;
    }
    if filter.eq_ignore_ascii_case("not-ready") {
        return node_not_ready(cell);
    }
    for (operator, compare) in [(">=", 0u8), ("<=", 1), (">", 2), ("<", 3)] {
        if let Some(rhs) = filter.strip_prefix(operator) {
            let (Some(left), Some(right)) = (
                cell.trim().parse::<f64>().ok(),
                rhs.trim().parse::<f64>().ok(),
            ) else {
                return false;
            };
            return match compare {
                0 => left >= right,
                1 => left <= right,
                2 => left > right,
                _ => left < right,
            };
        }
    }
    filter
        .split('|')
        .map(str::trim)
        .any(|alternative| cell.eq_ignore_ascii_case(alternative))
}

/// Case-insensitive match across the row's identity fields and every cell value.
pub fn row_matches(row: &Row, query_lower: &str) -> bool {
    if row.name.to_lowercase().contains(query_lower) {
        return true;
    }
    if row
        .namespace
        .as_deref()
        .is_some_and(|ns| ns.to_lowercase().contains(query_lower))
    {
        return true;
    }
    row.cells
        .values()
        .any(|value| value.to_lowercase().contains(query_lower))
}

/// Sorts rows in place. Numeric cells compare numerically (so 9 sorts before 10 and
/// `3d` before `12d`), everything else compares case-insensitively as text.
pub fn sort_rows(rows: &mut [&Row], sort: &Sort) {
    let column = sort.column.as_str();
    rows.sort_by(|a, b| {
        let left = a.cell(column);
        let right = b.cell(column);
        let ordering = match (numeric_value(left), numeric_value(right)) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal),
            _ => left.to_lowercase().cmp(&right.to_lowercase()),
        };
        match sort.dir {
            SortDir::Asc => ordering,
            SortDir::Desc => ordering.reverse(),
        }
    });
}

/// Numeric interpretation of a cell: plain numbers, and Kubernetes age/duration text.
pub fn numeric_value(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = trimmed.parse::<f64>() {
        return Some(value);
    }
    duration_seconds(trimmed)
}

/// Parses compact durations (`45s`, `12m`, `3h`, `9d`, `2y`) into seconds.
pub fn duration_seconds(text: &str) -> Option<f64> {
    let (number, unit) = text.split_at(text.find(|c: char| !c.is_ascii_digit())?);
    if number.is_empty() {
        return None;
    }
    let value: f64 = number.parse().ok()?;
    let scale = match unit.trim() {
        "s" => 1.0,
        "m" => 60.0,
        "h" => 3_600.0,
        "d" => 86_400.0,
        "w" => 604_800.0,
        "y" => 31_536_000.0,
        _ => return None,
    };
    Some(value * scale)
}

/// Fractional rows rendered around the viewport so scrolling never shows a blank band.
const OVERSCAN: usize = 8;

/// Virtual window over `total` rows for a scroll offset, in rows.
pub fn virtual_window(
    total: usize,
    scroll_px: f64,
    viewport_px: f64,
    row_height: f64,
) -> Range<usize> {
    if total == 0 || row_height <= 0.0 {
        return 0..0;
    }
    let first = ((scroll_px / row_height).floor() as usize).saturating_sub(OVERSCAN);
    let visible = (viewport_px / row_height).ceil() as usize + 1;
    let end = (first + visible + OVERSCAN * 2).min(total);
    first.min(total)..end
}

/// What part of a row a click landed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowPart {
    Body,
    Checkbox,
    NamespaceChip,
    ActionButton,
    DrillLink,
    OrbCount,
    TreeToggle,
}

/// What the click should do. Nested controls act on themselves only — the row must not
/// also open the inspector, which is the classic table interaction bug.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowEffect {
    OpenInspector,
    ToggleSelection,
    OpenRowMenu,
    Ignore,
}

/// Status pill flavour for a Kubernetes status string, matching the prototype's
/// `pill success|warn|err` classes.
pub fn pill_class(status: &str) -> &'static str {
    match status {
        "Running" | "Completed" | "Succeeded" | "Active" | "Bound" | "Ready" | "Healthy" => {
            "success"
        }
        "Pending" | "ContainerCreating" | "Terminating" | "Progressing" | "Suspended" => "warn",
        "Failed" | "Error" | "CrashLoopBackOff" | "Evicted" | "Unknown" | "Unhealthy" => "err",
        _ => "neutral",
    }
}

/// Severity tone for a state or event-type value, spelled the way the prototype's
/// `tone()` and the stylesheet spell it (`success` / `warn` / `danger`). Used by the
/// `pill`-styled cells; [`pill_class`] keeps the older status vocabulary.
pub fn severity_tone(value: &str) -> &'static str {
    const WARN: [&str; 8] = [
        "Disabled",
        "Pending",
        "Warning",
        "Released",
        "Progressing",
        "Unknown",
        "Superseded",
        // Argo CD's own drift vocabulary: an application whose live state differs from git.
        "OutOfSync",
    ];
    const DANGER: [&str; 6] = ["Fail", "NotReady", "Lost", "Error", "Degraded", "False"];
    if DANGER.iter().any(|needle| value.contains(needle)) {
        "danger"
    } else if WARN.iter().any(|needle| value.contains(needle)) {
        "warn"
    } else {
        "success"
    }
}

/// The dot class that pairs with [`severity_tone`]; the stylesheet names the dots
/// `ok`/`warn`/`err`, not `success`/`warn`/`danger`.
pub fn severity_dot(tone: &str) -> &'static str {
    match tone {
        "danger" => "err",
        "warn" => "warn",
        _ => "ok",
    }
}

/// One dot per container in a `ready/total` value; `true` means ready, which mirrors the
/// prototype's `health-dots` rendering.
pub fn health_dots(ready: &str) -> Vec<bool> {
    let (up, total) = match ready.split_once('/') {
        Some((up, total)) => (
            up.trim().parse::<usize>().unwrap_or(0),
            total.trim().parse::<usize>().unwrap_or(0),
        ),
        None => {
            let single = ready.trim().parse::<usize>().unwrap_or(0);
            (single, single)
        }
    };
    let total = if total == 0 { up } else { total };
    (0..total).map(|index| index < up).collect()
}

/// Keyboard activation: Enter or Space on a focused row opens the inspector, exactly
/// like a click on the row body.
pub fn key_opens_row(key: &str) -> bool {
    matches!(key, "Enter" | " " | "Space" | "Spacebar")
}

pub fn effect_for(part: RowPart) -> RowEffect {
    match part {
        RowPart::Body => RowEffect::OpenInspector,
        RowPart::Checkbox => RowEffect::ToggleSelection,
        RowPart::ActionButton => RowEffect::OpenRowMenu,
        RowPart::NamespaceChip | RowPart::DrillLink | RowPart::OrbCount | RowPart::TreeToggle => {
            RowEffect::Ignore
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TableState;
    use super::TREND_COLUMN;

    #[test]
    fn the_trend_column_follows_age_and_obeys_the_picker() {
        let state = TableState::default();
        let cols = state.columns_with_trend("pods");
        let age = cols.iter().position(|col| col.id == "age").unwrap();
        assert_eq!(cols[age + 1].id, TREND_COLUMN.id);

        let mut hidden = TableState::default();
        hidden.toggle_hidden(TREND_COLUMN.id);
        assert!(!hidden
            .columns_with_trend("pods")
            .iter()
            .any(|col| col.id == TREND_COLUMN.id));

        // A kind the prototype never measures keeps its own columns.
        assert!(!TableState::default()
            .columns_with_trend("events")
            .iter()
            .any(|col| col.id == TREND_COLUMN.id));
    }

    use super::*;

    fn sample_rows(count: usize) -> Vec<Row> {
        (0..count)
            .map(|i| {
                Row::new(format!("id-{i}"), format!("pod-{i}"))
                    .with_namespace(if i % 2 == 0 { "default" } else { "kube-system" })
                    .with_cell("status", if i % 3 == 0 { "Running" } else { "Pending" })
                    .with_cell("restarts", i.to_string())
                    .with_cell("age", format!("{}d", i % 30 + 1))
            })
            .collect()
    }

    #[test]
    fn every_catalogue_kind_has_columns_starting_with_name() {
        for kind in crate::nav::CATALOGUE.iter().map(|kind| kind.key.as_ref()) {
            let cols = columns(kind);
            assert!(!cols.is_empty(), "{kind} has no columns");
            assert!(
                &["name", "object"].contains(&cols[0].id),
                "{kind} must start with an identity column, got {}",
                cols[0].id
            );
        }
    }

    #[test]
    fn name_column_cannot_be_hidden() {
        let mut state = TableState::default();
        state.toggle_hidden("name");
        state.toggle_hidden("restarts");
        let visible = state.visible_columns("pods");
        assert_eq!(visible[0].id, "name");
        assert!(!visible.iter().any(|col| col.id == "restarts"));
    }

    #[test]
    fn filter_is_case_insensitive_and_covers_cells() {
        let rows = sample_rows(6);
        let mut state = TableState {
            query: "RUNNING".to_string(),
            ..TableState::default()
        };
        let visible = state.visible(&rows);
        assert_eq!(visible.len(), 2);
        state.query = "kube-system".to_string();
        assert_eq!(state.visible(&rows).len(), 3);
        let _ = rows;
    }

    #[test]
    fn namespace_chip_narrows_rows() {
        let rows = sample_rows(6);
        let mut state = TableState {
            namespace: Some("default".to_string()),
            ..TableState::default()
        };
        assert_eq!(state.visible(&rows).len(), 3);
        state.namespace = None;
        assert_eq!(state.visible(&rows).len(), 6);
    }

    #[test]
    fn numeric_columns_sort_numerically_both_ways() {
        let rows = sample_rows(12);
        let mut state = TableState {
            sort: Sort::new("restarts", SortDir::Asc),
            ..TableState::default()
        };
        let ascending: Vec<&str> = state
            .visible(&rows)
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(ascending.first(), Some(&"pod-0"));
        state.sort = Sort::new("restarts", SortDir::Desc);
        let descending: Vec<&str> = state
            .visible(&rows)
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(descending.first(), Some(&"pod-11"));
    }

    #[test]
    fn age_sorts_by_duration_not_lexically() {
        assert!(duration_seconds("9d") < duration_seconds("12d"));
        let rows = vec![
            Row::new("a", "a").with_cell("age", "12d"),
            Row::new("b", "b").with_cell("age", "9d"),
            Row::new("c", "c").with_cell("age", "2h"),
        ];
        let state = TableState {
            sort: Sort::new("age", SortDir::Asc),
            ..TableState::default()
        };
        let names: Vec<&str> = state
            .visible(&rows)
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(names, vec!["c", "b", "a"]);
    }

    #[test]
    fn clicking_a_sort_header_toggles_direction() {
        let sort = Sort::default();
        let clicked = sort.clicked("name");
        assert_eq!(clicked.dir, SortDir::Desc);
        let other = clicked.clicked("status");
        assert_eq!(other, Sort::new("status", SortDir::Asc));
    }

    #[test]
    fn selection_reports_all_any_and_indeterminate() {
        let rows = sample_rows(4);
        let refs: Vec<&Row> = rows.iter().collect();
        let mut state = TableState::default();
        assert!(!state.all_selected(&refs));
        assert!(!state.indeterminate(&refs));
        state.toggle_selected("id-0");
        assert!(state.indeterminate(&refs));
        state.select_all(&refs);
        assert!(state.all_selected(&refs));
        assert!(!state.indeterminate(&refs));
        state.clear_selection();
        assert!(!state.any_selected(&refs));
    }

    #[test]
    fn all_expanded_tracks_rows_without_a_parallel_flag() {
        let rows = vec![
            Row::new("parent-1", "parent-1").with_kids(vec![Row::new("child-1", "child-1")]),
            Row::new("parent-2", "parent-2").with_kids(vec![Row::new("child-2", "child-2")]),
            Row::new("leaf", "leaf"),
        ];
        let mut state = TableState::default();
        assert!(!state.all_expanded(&rows));
        state.expand_all(&rows);
        assert!(state.all_expanded(&rows));
        state.toggle_expand_all(&rows);
        assert!(!state.all_expanded(&rows));
        assert!(state.expanded.is_empty());
        state.toggle_expand_all(&rows);
        assert!(state.all_expanded(&rows));
    }

    #[test]
    fn all_expanded_is_false_when_nothing_can_expand() {
        let rows = vec![Row::new("leaf", "leaf")];
        let state = TableState::default();
        assert!(!state.all_expanded(&rows));
    }

    #[test]
    fn pager_clamps_and_slices() {
        let mut state = TableState {
            page_size: 10,
            ..TableState::default()
        };
        assert_eq!(state.page_count(95), 10);
        assert_eq!(state.page_slice(95), 0..10);
        state.page = 9;
        assert_eq!(state.page_slice(95), 90..95);
        state.page = 99;
        assert_eq!(state.page_slice(95), 90..95);
    }

    #[test]
    fn virtual_window_covers_viewport_plus_overscan_and_clamps() {
        let window = virtual_window(1_000, 5_200.0, 600.0, 52.0);
        assert!(window.start <= 100);
        assert!(window.end > window.start + 11);
        assert_eq!(virtual_window(0, 0.0, 600.0, 52.0), 0..0);
        let end = virtual_window(20, 0.0, 600.0, 52.0);
        assert_eq!(end.end, 20);
    }

    #[test]
    fn row_click_contract_separates_nested_controls() {
        assert_eq!(effect_for(RowPart::Body), RowEffect::OpenInspector);
        assert_eq!(effect_for(RowPart::Checkbox), RowEffect::ToggleSelection);
        assert_eq!(effect_for(RowPart::ActionButton), RowEffect::OpenRowMenu);
        assert_eq!(effect_for(RowPart::NamespaceChip), RowEffect::Ignore);
        assert_eq!(effect_for(RowPart::DrillLink), RowEffect::Ignore);
        assert_eq!(effect_for(RowPart::OrbCount), RowEffect::Ignore);
        assert_eq!(effect_for(RowPart::TreeToggle), RowEffect::Ignore);
        assert_eq!(pill_class("Running"), "success");
        assert_eq!(pill_class("Pending"), "warn");
        assert_eq!(pill_class("Failed"), "err");
        assert_eq!(health_dots("2/3"), vec![true, true, false]);
        assert_eq!(health_dots("1/1"), vec![true]);
        assert!(key_opens_row("Enter"));
        assert!(key_opens_row(" "));
        assert!(!key_opens_row("Tab"));
    }

    #[test]
    fn overview_filter_predicates_match_the_table_cells_they_drill_into() {
        assert!(filter_matches(
            "CrashLoopBackOff",
            "CrashLoopBackOff|Failed"
        ));
        assert!(filter_matches("Failed", "CrashLoopBackOff|Failed"));
        assert!(!filter_matches("Pending", "CrashLoopBackOff|Failed"));
        assert!(filter_matches("Pending", "Pending|ContainerCreating"));
        assert!(filter_matches("7", ">=5"));
        assert!(!filter_matches("3", ">=5"));
        assert!(filter_matches("1", ">=1"));
        assert!(filter_matches("1/3", "degraded"));
        assert!(!filter_matches("3/3", "degraded"));
        assert!(filter_matches("NotReady", "not-ready"));
        assert!(filter_matches("SchedulingDisabled", "not-ready"));
        assert!(!filter_matches("Ready", "not-ready"));
        assert!(filter_matches("Warning", "Warning"));
        assert!(!filter_matches("Normal", "Warning"));
    }

    #[test]
    fn filter_expression_splits_once_so_operators_survive() {
        assert_eq!(
            parse_filter_expression("restarts:>=5"),
            Some(("restarts".to_owned(), ">=5".to_owned()))
        );
        assert_eq!(
            parse_filter_expression("status:CrashLoopBackOff|Failed"),
            Some(("status".to_owned(), "CrashLoopBackOff|Failed".to_owned()))
        );
        assert_eq!(parse_filter_expression("no-colon"), None);
        assert_eq!(parse_filter_expression("status:"), None);
        assert_eq!(parse_filter_expression(":Ready"), None);
    }

    #[test]
    fn clearing_value_filters_also_drops_the_arrival_chip() {
        let mut state = TableState {
            filter_label: Some("Failing".to_owned()),
            ..TableState::default()
        };
        state.set_filter("status", "CrashLoopBackOff|Failed");
        state.clear_filters();
        assert!(state.filters.is_empty());
        assert!(state.filter_label.is_none());
    }

    #[test]
    fn curated_columns_inject_namespace_for_generic_namespaced_kinds_only() {
        let configmap = columns("configmaps");
        assert_eq!(
            configmap.iter().map(|c| c.id).collect::<Vec<_>>(),
            ["name", "ns", "keys", "age"]
        );
        assert_eq!(
            configmap.iter().map(|c| c.label).collect::<Vec<_>>(),
            ["Name", "Namespace", "Keys", "Age"]
        );
        let clusterrole = columns("clusterroles");
        assert!(clusterrole.iter().all(|c| c.id != "ns"));
        assert!(has_curated_columns("deployments"));
        assert!(has_curated_columns("applications"));
        assert_eq!(
            columns("applications")
                .iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            ["name", "ns", "sync", "health", "repo", "age"]
        );
        assert!(!has_curated_columns("gadgets"));
    }

    #[test]
    fn discovery_namespaced_flag_drives_namespace_column_for_generic_kinds() {
        let namespaced = columns_for("gadgets", true);
        assert_eq!(
            namespaced.iter().map(|c| c.id).collect::<Vec<_>>(),
            ["name", "ns", "status", "age"]
        );
        let cluster = columns_for("gadgets", false);
        assert!(cluster.iter().all(|c| c.id != "ns"));

        let printer = vec![
            ColumnView::new("name", "Name"),
            ColumnView::new("phase", "Phase"),
        ];
        let namespaced_state = TableState {
            columns: printer.clone(),
            namespaced: true,
            ..TableState::default()
        };
        assert_eq!(
            namespaced_state
                .menu_columns("widgetreports", false)
                .iter()
                .map(|c| (c.id.as_str(), c.label.as_str()))
                .collect::<Vec<_>>(),
            [("name", "Name"), ("ns", "Namespace"), ("phase", "Phase")]
        );
        let cluster_state = TableState {
            columns: printer,
            namespaced: false,
            ..TableState::default()
        };
        assert!(cluster_state
            .menu_columns("widgetreports", false)
            .iter()
            .all(|c| c.id != "ns"));
    }

    #[test]
    fn row_actions_are_the_mockup_catalogue_per_kind() {
        assert_eq!(
            row_actions("pods").to_vec(),
            vec!["logs", "shell", "forward", "edit", "delete"]
        );
        assert_eq!(
            row_actions("deployments").to_vec(),
            vec!["logs", "scale", "restart", "edit", "delete"]
        );
        assert_eq!(
            row_actions("statefulsets").to_vec(),
            vec!["logs", "scale", "restart", "edit", "delete"]
        );
        assert_eq!(
            row_actions("daemonsets").to_vec(),
            vec!["logs", "restart", "edit", "delete"]
        );
        assert_eq!(
            row_actions("cronjobs").to_vec(),
            vec!["trigger", "edit", "delete"]
        );
        assert_eq!(
            row_actions("nodes").to_vec(),
            vec!["cordon", "drain", "edit"]
        );
        assert!(row_actions("events").is_empty());
        assert!(!row_actions("pods").contains(&"drain"));
        assert!(row_actions("pods").contains(&"forward"));
        assert!(row_actions("services").contains(&"forward"));
        assert!(row_actions("nodes").contains(&"drain"));
        assert!(row_actions("configmaps").contains(&"delete"));
        let node = Row::new("node/a", "node-a");
        let pod = Row::new("pod/a", "api").with_cell("node", "node-a");
        assert_eq!(verb_menu_node("nodes", &node), "node-a");
        assert_eq!(verb_menu_node("pods", &pod), "");
    }

    #[test]
    fn summary_kinds_are_the_six_usage_surfaces() {
        for kind in [
            "pods",
            "deployments",
            "statefulsets",
            "daemonsets",
            "namespaces",
            "nodes",
        ] {
            assert!(summary_kind(kind), "{kind} should carry the usage summary");
        }
        for kind in ["events", "services", "cronjobs", "configmaps", "gadgets"] {
            assert!(
                !summary_kind(kind),
                "{kind} should not carry the usage summary"
            );
        }
    }

    #[test]
    fn twenty_thousand_rows_filter_and_sort_quickly() {
        let rows = sample_rows(20_000);
        let state = TableState {
            query: "kube-system".to_string(),
            sort: Sort::new("restarts", SortDir::Desc),
            ..TableState::default()
        };
        let started = std::time::Instant::now();
        let visible = state.visible(&rows);
        let elapsed = started.elapsed();
        assert_eq!(visible.len(), 10_000);
        assert_eq!(visible[0].name, "pod-19999");
        // Debug builds are ~10x slower than release; the release figure is what the
        // acceptance criterion measures.
        assert!(
            elapsed.as_millis() < 500,
            "filter+sort of 20k rows took {elapsed:?}, expected well under the debug budget"
        );
    }
}
