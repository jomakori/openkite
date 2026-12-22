//! The resource table page as the hydration client receives it.
//!
//! `#openkite-table` carries the rows the server already loaded for `/table` and
//! `/{group}/{kind}`, so [`crate::shell_root::ShellRoot`] can mount the live
//! `ResourceTable` over the same data the SSR markup was rendered from — never a
//! second source and never a second set of columns.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use openkite_ui::access::{Permissions, Verb};
use openkite_ui::metrics::Series;
use openkite_ui::table::{ColumnView, CreateDefaults};
use openkite_ui::{Row, Sort, SortDir, TableState};

/// Id of the script tag [`table_script`] emits.
pub const TABLE_SCRIPT_ID: &str = "openkite-table";

/// Everything the live table needs to rebuild the page the server rendered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TablePageWire {
    /// Catalogue kind, e.g. `pods`.
    pub kind: String,
    /// Plural label, e.g. `Pods`.
    pub label: String,
    pub cluster: String,
    pub rows: Vec<RowWire>,
    /// Default sort the server rendered with; the client starts from this.
    pub sort: SortWire,
    pub permissions: PermissionsWire,
    /// Why the server could not read the rows live, so the hydrated page keeps the
    /// explanation the SSR page showed instead of silently presenting an empty table.
    #[serde(default)]
    pub degraded: Option<String>,
    /// Group heading for views that are not catalogue kinds (`/events` is Cluster).
    #[serde(default)]
    pub group: Option<String>,
    /// Row id -> the object that row stands for. Empty for ordinary tables.
    #[serde(default)]
    pub targets: Vec<crate::wire_events::DetailTarget>,
    /// Row id -> the event's own inspector summary. Empty for ordinary tables.
    #[serde(default)]
    pub events: Vec<openkite_ui::inspector::EventSummary>,
    /// Columns the kind is served with, when discovery supplied them. Empty means the
    /// kind has a hand-written table and the client resolves it from `kind` alone.
    #[serde(default)]
    pub columns: Vec<ColumnView>,
    /// Discovery metadata: whether objects of this kind live in a namespace. Drives
    /// Namespace column injection in the hydrated table, including CRD/printer kinds.
    #[serde(default)]
    pub namespaced: bool,
    /// Per-kind starting values for the create dialog, when the server has any.
    #[serde(default)]
    pub create_defaults: CreateDefaults,
    /// Usage summary for the six summary-capable kinds; the hydrated page must render
    /// the same panel the server did.
    #[serde(default)]
    pub summary: Option<openkite_ui::table::UsageSummary>,
}

impl TablePageWire {
    /// The state the live table starts from: catalogue defaults plus the payload's sort.
    pub fn state(&self) -> TableState {
        TableState {
            sort: self.sort.to_sort(),
            columns: self.columns.clone(),
            namespaced: self.namespaced,
            create_defaults: self.create_defaults.clone(),
            ..TableState::default()
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows.iter().map(Row::from).collect()
    }

    pub fn permissions(&self) -> Permissions {
        self.permissions.to_permissions()
    }
}

/// One row, flattened out of the private trend internals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowWire {
    pub id: String,
    pub name: String,
    pub namespace: Option<String>,
    pub cells: BTreeMap<String, String>,
    pub kids: Vec<RowWire>,
    /// Trend samples oldest first; absent when the surface was never measured.
    pub trend: Option<Vec<u8>>,
}

impl From<&Row> for RowWire {
    fn from(row: &Row) -> Self {
        RowWire {
            id: row.id.clone(),
            name: row.name.clone(),
            namespace: row.namespace.clone(),
            cells: row.cells.clone(),
            kids: row.kids.iter().map(RowWire::from).collect(),
            trend: row.trend.as_ref().map(|series| series.samples().to_vec()),
        }
    }
}

impl From<&RowWire> for Row {
    fn from(row: &RowWire) -> Self {
        Row {
            id: row.id.clone(),
            name: row.name.clone(),
            namespace: row.namespace.clone(),
            cells: row.cells.clone(),
            kids: row.kids.iter().map(Row::from).collect(),
            trend: row.trend.clone().map(Series::with_samples),
        }
    }
}

/// Sort column plus direction, direction spelled the way CSS/aria spell it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SortWire {
    pub column: String,
    /// `asc` or `desc`; anything else reads as `asc`.
    pub dir: String,
}

impl SortWire {
    fn to_sort(&self) -> Sort {
        let dir = if self.dir == "desc" {
            SortDir::Desc
        } else {
            SortDir::Asc
        };
        Sort::new(self.column.clone(), dir)
    }
}

impl From<&Sort> for SortWire {
    fn from(sort: &Sort) -> Self {
        SortWire {
            column: sort.column.clone(),
            dir: match sort.dir {
                SortDir::Asc => "asc".to_owned(),
                SortDir::Desc => "desc".to_owned(),
            },
        }
    }
}

/// Per-verb verdicts, carrying the apiserver's reason where it gave one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsWire {
    pub get: bool,
    pub list: bool,
    pub create: bool,
    pub update: bool,
    pub delete: bool,
    /// Why the collection read was denied, when the apiserver said why.
    pub list_denial: Option<String>,
}

impl PermissionsWire {
    fn to_permissions(&self) -> Permissions {
        let mut permissions = Permissions::allow_all();
        for (verb, allowed) in [
            (Verb::Get, self.get),
            (Verb::List, self.list),
            (Verb::Create, self.create),
            (Verb::Update, self.update),
            (Verb::Delete, self.delete),
        ] {
            let reason = if verb == Verb::List {
                self.list_denial.as_deref()
            } else {
                None
            };
            permissions.set(verb, allowed, reason);
        }
        permissions
    }
}

impl From<&Permissions> for PermissionsWire {
    fn from(permissions: &Permissions) -> Self {
        PermissionsWire {
            get: permissions.allows(Verb::Get),
            list: permissions.allows(Verb::List),
            create: permissions.allows(Verb::Create),
            update: permissions.allows(Verb::Update),
            delete: permissions.allows(Verb::Delete),
            list_denial: permissions.list_denial().map(str::to_owned),
        }
    }
}

/// Builds the payload from the rows a route already loaded.
#[allow(clippy::too_many_arguments)]
pub fn table_page(
    kind: impl Into<String>,
    label: impl Into<String>,
    cluster: impl Into<String>,
    rows: &[Row],
    sort: &Sort,
    permissions: &Permissions,
    degraded: Option<String>,
    columns: Vec<ColumnView>,
    namespaced: bool,
) -> TablePageWire {
    TablePageWire {
        kind: kind.into(),
        label: label.into(),
        cluster: cluster.into(),
        rows: rows.iter().map(RowWire::from).collect(),
        sort: SortWire::from(sort),
        permissions: PermissionsWire::from(permissions),
        degraded,
        group: None,
        targets: Vec::new(),
        events: Vec::new(),
        columns,
        namespaced,
        create_defaults: CreateDefaults::default(),
        summary: None,
    }
}

/// The `#openkite-table` payload tag. Emitted by every build: it is inert JSON with no
/// script, so an SSR-only binary just ships bytes no client reads, while a hydrate build
/// needs the tag on *every* kind route, not only `pods`.
pub fn table_script(page: &TablePageWire) -> String {
    let json = serde_json::to_string(page).expect("TablePageWire always serializes");
    let escaped = json.replace('<', "\\u003c");
    format!("<script id=\"{TABLE_SCRIPT_ID}\" type=\"application/json\">{escaped}</script>")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Vec<Row>, Sort, Permissions) {
        let rows = vec![
            Row::new("uid-a", "api-0")
                .with_namespace("prod")
                .with_cell("status", "Running")
                .with_trend(Series::with_samples([20, 40, 60])),
            Row::new("uid-b", "web-1").with_namespace("prod"),
        ];
        let mut permissions = Permissions::allow_all();
        permissions.set(Verb::Delete, false, None);
        // The payload carries the list denial because that is the reason the page renders;
        // write-verb reasons never reach the client.
        permissions.set(Verb::List, false, Some("forbidden"));
        (rows, Sort::default(), permissions)
    }

    #[test]
    fn table_page_round_trips_rows_sort_and_permissions() {
        let (rows, sort, permissions) = sample();
        let wire = table_page(
            "pods",
            "Pods",
            "prod-east",
            &rows,
            &sort,
            &permissions,
            None,
            Vec::new(),
            true,
        );
        let json = serde_json::to_string(&wire).expect("payload serializes");
        let back: TablePageWire = serde_json::from_str(&json).expect("payload parses");

        assert_eq!(back.rows(), rows);
        assert_eq!(back.state().sort, sort);
        assert!(back.state().namespaced);
        assert_eq!(back.permissions(), permissions);
        assert_eq!(back.cluster, "prod-east");
    }

    #[test]
    fn sort_wire_spells_direction_the_way_aria_does() {
        let wire = SortWire::from(&Sort::new("cpu", SortDir::Desc));
        assert_eq!(wire.dir, "desc");
        assert_eq!(wire.to_sort(), Sort::new("cpu", SortDir::Desc));
    }

    #[test]
    fn unknown_sort_direction_reads_as_ascending() {
        let wire = SortWire {
            column: "name".to_owned(),
            dir: "sideways".to_owned(),
        };
        assert_eq!(wire.to_sort(), Sort::new("name", SortDir::Asc));
    }
}
