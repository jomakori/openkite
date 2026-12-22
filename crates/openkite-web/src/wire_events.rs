//! The `/events` table payload: aggregated cluster Events as table rows, the event
//! inspector summary for each row, plus the object a row can explicitly link to.
//!
//! The prototype's events table is `Object / Type / Reason / Message / Age` over rows that
//! carry `ns`, `kind` and `count` but show none of them as columns
//! (`openkite-console.js:177`). Clicking a row inspects the event itself, so the event's
//! own fields travel with the payload instead of being guessed in the browser; the
//! involved object is only an explicit link inside that inspector.

#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use openkite_engine::projection::{Row as EngineRow, RowStatus};
#[cfg(not(target_arch = "wasm32"))]
use openkite_ui::table::Row;

/// One event row's optional link to the object it involves. Never a routing target on
/// its own: only the event inspector offers it as an explicit link, and only when the
/// involved kind is served by the console.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailTarget {
    /// The table row this target belongs to.
    pub row: String,
    /// Catalogue key of the involved object (`pods`, `deployments`, ...).
    pub kind: String,
    /// The nav label the inspector's header singularises (`Pods`).
    pub label: String,
    /// Route of the involved kind's table (`/workloads/pods`).
    #[serde(default)]
    pub path: String,
    pub namespace: String,
    pub name: String,
}

/// Events as table rows, one inspector summary per row, plus one [`DetailTarget`] per
/// row whose involved object is a kind the console serves.
///
/// `key_for` maps an involved kind (`Pod`) to its catalogue key, nav label and route; it
/// returns `None` for kinds the cluster does not serve, and those rows offer no link.
#[cfg(not(target_arch = "wasm32"))]
pub fn table_rows(
    rows: &[EngineRow],
    now_secs: i64,
    key_for: impl Fn(&str) -> Option<(String, String, String)>,
) -> (
    Vec<Row>,
    Vec<DetailTarget>,
    Vec<openkite_ui::inspector::EventSummary>,
) {
    let mut table = Vec::with_capacity(rows.len());
    let mut targets = Vec::new();
    let mut events = Vec::with_capacity(rows.len());
    for engine_row in rows {
        let RowStatus::Event(event) = &engine_row.status else {
            continue;
        };
        let id = engine_row.meta.uid.clone();
        let mut row = Row::new(id.clone(), engine_row.meta.name.clone());
        row.namespace = engine_row
            .meta
            .namespace
            .clone()
            .filter(|ns| !ns.is_empty());
        let type_ = event.type_.clone().filter(|kind| !kind.is_empty());
        let severity = type_.clone().unwrap_or_else(|| "Normal".to_owned());
        let age = crate::kinds::age_from_timestamp(
            engine_row.meta.created.as_deref().unwrap_or_default(),
            now_secs,
        );
        let mut cells = BTreeMap::new();
        cells.insert("type".to_owned(), severity.clone());
        cells.insert(
            "reason".to_owned(),
            event.reason.clone().unwrap_or_default(),
        );
        cells.insert(
            "message".to_owned(),
            event.message.clone().unwrap_or_default(),
        );
        cells.insert("age".to_owned(), age.clone());
        row.cells = cells;

        events.push(openkite_ui::inspector::EventSummary {
            row: id.clone(),
            severity,
            reason: event.reason.clone().unwrap_or_default(),
            message: event.message.clone().unwrap_or_default(),
            involved_kind: event.involved_kind.clone().unwrap_or_default(),
            involved_name: event.involved_name.clone().unwrap_or_default(),
            involved_namespace: event.involved_namespace.clone().unwrap_or_default(),
            namespace: row.namespace.clone().unwrap_or_default(),
            count: event.count.unwrap_or(1).max(0) as u32,
            last_seen: event.last_seen,
            age,
        });

        let involved_name = event.involved_name.clone().unwrap_or_default();
        if !involved_name.is_empty() {
            if let Some((kind, label, path)) = event.involved_kind.as_deref().and_then(&key_for) {
                targets.push(DetailTarget {
                    row: id,
                    kind,
                    label,
                    path,
                    namespace: event.involved_namespace.clone().unwrap_or_default(),
                    name: involved_name,
                });
            }
        }
        table.push(row);
    }
    (table, targets, events)
}

/// The `/events` hydration payload: the rows, the event summaries, the optional object
/// links, and the newest-first sort the prototype's events table opens with.
#[cfg(not(target_arch = "wasm32"))]
pub fn events_page(
    cluster: &str,
    rows: Vec<Row>,
    targets: Vec<DetailTarget>,
    events: Vec<openkite_ui::inspector::EventSummary>,
    degraded: Option<String>,
) -> crate::wire_table::TablePageWire {
    crate::wire_table::TablePageWire {
        kind: "events".to_owned(),
        label: "Events".to_owned(),
        cluster: cluster.to_owned(),
        rows: rows.iter().map(crate::wire_table::RowWire::from).collect(),
        sort: crate::wire_table::SortWire::from(&newest_first()),
        permissions: crate::wire_table::PermissionsWire::from(
            &openkite_ui::access::Permissions::allow_all(),
        ),
        degraded,
        group: Some("Cluster".to_owned()),
        targets,
        events,
        columns: Vec::new(),
        namespaced: false,
        create_defaults: openkite_ui::table::CreateDefaults::default(),
        summary: None,
    }
}

/// The prototype's events default: newest first, which is `age` ascending over ages.
#[cfg(not(target_arch = "wasm32"))]
fn newest_first() -> openkite_ui::Sort {
    openkite_ui::Sort::new("age", openkite_ui::SortDir::Asc)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use openkite_engine::projection::{EventStatusRow, Row as EngineRow, RowMeta, RowStatus};

    use super::*;

    fn event_row(name: &str, type_: &str, reason: &str, count: i32) -> EngineRow {
        EngineRow {
            meta: RowMeta {
                uid: format!("event/pods/default/{name}"),
                name: name.to_owned(),
                namespace: Some("default".to_owned()),
                kind: "Event".to_owned(),
                created: Some("2026-12-04T10:00:00Z".to_owned()),
                labels_hash: 0,
                resource_version: None,
            },
            status: RowStatus::Event(EventStatusRow {
                type_: Some(type_.to_owned()),
                reason: Some(reason.to_owned()),
                count: Some(count),
                involved_kind: Some("Pod".to_owned()),
                involved_name: Some(name.to_owned()),
                involved_namespace: Some("default".to_owned()),
                involved_uid: Some("uid".to_owned()),
                message: Some(format!("{reason} on {name}")),
                first_seen: Some(0),
                last_seen: Some(0),
            }),
        }
    }

    #[test]
    fn each_row_becomes_the_prototypes_five_cells() {
        let rows = vec![event_row("api-1", "Warning", "BackOff", 7)];
        let (table, targets, events) = table_rows(&rows, 1_800_000_000, |kind| match kind {
            "Pod" => Some((
                "pods".to_owned(),
                "Pods".to_owned(),
                "/workloads/pods".to_owned(),
            )),
            _ => None,
        });
        assert_eq!(table.len(), 1);
        let row = &table[0];
        assert_eq!(row.name, "api-1");
        assert_eq!(row.cell("type"), "Warning");
        assert_eq!(row.cell("reason"), "BackOff");
        assert_eq!(row.cell("message"), "BackOff on api-1");
        assert!(!row.cell("age").is_empty());
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].kind, "pods");
        assert_eq!(targets[0].path, "/workloads/pods");
        assert_eq!(targets[0].name, "api-1");
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn an_unserved_involved_kind_still_renders_the_row() {
        let rows = vec![event_row("api-1", "Normal", "Pulled", 1)];
        let (table, targets, events) = table_rows(&rows, 1_800_000_000, |_| None);
        assert_eq!(table.len(), 1);
        assert!(targets.is_empty());
        assert_eq!(events[0].involved_kind, "Pod");
    }

    #[test]
    fn a_row_without_a_type_reads_as_normal() {
        let mut row = event_row("api-1", "Normal", "Pulled", 1);
        if let RowStatus::Event(event) = &mut row.status {
            event.type_ = None;
        }
        let (table, _, events) = table_rows(&[row], 1_800_000_000, |_| None);
        assert_eq!(table[0].cell("type"), "Normal");
        assert_eq!(events[0].severity, "Normal");
    }

    #[test]
    fn server_event_severity_is_preserved_not_collapsed_to_normal() {
        let rows = vec![event_row("api-1", "Error", "Failed", 3)];
        let (table, _, events) = table_rows(&rows, 1_800_000_000, |_| None);
        assert_eq!(table[0].cell("type"), "Error");
        assert_eq!(events[0].severity, "Error");
    }

    #[test]
    fn event_summary_maps_the_inspector_payload_from_the_row() {
        let mut row = event_row("api-1", "Warning", "BackOff", 7);
        if let RowStatus::Event(event) = &mut row.status {
            event.last_seen = Some(1_800_000_000_000);
        }
        let (table, _, events) = table_rows(&[row], 1_800_000_000, |_| None);
        let summary = &events[0];
        assert_eq!(summary.row, table[0].id);
        assert_eq!(summary.severity, "Warning");
        assert_eq!(summary.reason, "BackOff");
        assert_eq!(summary.message, "BackOff on api-1");
        assert_eq!(summary.involved_kind, "Pod");
        assert_eq!(summary.involved_name, "api-1");
        assert_eq!(summary.involved_namespace, "default");
        assert_eq!(summary.namespace, "default");
        assert_eq!(summary.count, 7);
        assert_eq!(summary.last_seen, Some(1_800_000_000_000));
        assert_eq!(summary.age, table[0].cell("age"));
        assert!(!summary.age.is_empty());
    }
}
