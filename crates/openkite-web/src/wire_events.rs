//! The `/events` table payload: aggregated cluster Events as table rows, plus the object
//! each row stands for.
//!
//! The prototype's events table is `Object / Type / Reason / Message / Age` over rows that
//! carry `ns`, `kind` and `count` but show none of them as columns
//! (`openkite-console.js:177`). The object a row is about is what a click opens, so the
//! row -> object map travels with the payload instead of being guessed in the browser.

#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use openkite_engine::projection::{Row as EngineRow, RowStatus};
#[cfg(not(target_arch = "wasm32"))]
use openkite_ui::table::Row;

/// One event row's inspector destination: the involved object, not the Event.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailTarget {
    /// The table row this target belongs to.
    pub row: String,
    /// Catalogue key of the involved object (`pods`, `deployments`, ...).
    pub kind: String,
    /// The nav label the inspector's header singularises (`Pods`).
    pub label: String,
    pub namespace: String,
    pub name: String,
}

/// Events as table rows, plus one [`DetailTarget`] per row whose involved object is a kind
/// the console serves.
///
/// `key_for` maps an involved kind (`Pod`) to its catalogue key and nav label; it returns
/// `None` for kinds the cluster does not serve, and those rows simply open their own
/// fields instead of an object.
#[cfg(not(target_arch = "wasm32"))]
pub fn table_rows(
    rows: &[EngineRow],
    now_secs: i64,
    key_for: impl Fn(&str) -> Option<(String, String)>,
) -> (Vec<Row>, Vec<DetailTarget>) {
    let mut table = Vec::with_capacity(rows.len());
    let mut targets = Vec::new();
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
        let kind = match event.type_.as_deref() {
            Some(kind) if !kind.is_empty() => kind.to_owned(),
            _ => "Normal".to_owned(),
        };
        let mut cells = BTreeMap::new();
        cells.insert("type".to_owned(), kind);
        cells.insert(
            "reason".to_owned(),
            event.reason.clone().unwrap_or_default(),
        );
        cells.insert(
            "message".to_owned(),
            event.message.clone().unwrap_or_default(),
        );
        cells.insert(
            "age".to_owned(),
            crate::kinds::age_from_timestamp(
                engine_row.meta.created.as_deref().unwrap_or_default(),
                now_secs,
            ),
        );
        row.cells = cells;

        let involved_name = event.involved_name.clone().unwrap_or_default();
        if !involved_name.is_empty() {
            if let Some((kind, label)) = event.involved_kind.as_deref().and_then(&key_for) {
                targets.push(DetailTarget {
                    row: id,
                    kind,
                    label,
                    namespace: event.involved_namespace.clone().unwrap_or_default(),
                    name: involved_name,
                });
            }
        }
        table.push(row);
    }
    (table, targets)
}

/// The `/events` hydration payload: the rows, the object map, and the newest-first sort the
/// prototype's events table opens with.
#[cfg(not(target_arch = "wasm32"))]
pub fn events_page(
    cluster: &str,
    rows: Vec<Row>,
    targets: Vec<DetailTarget>,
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
        columns: Vec::new(),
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
        let (table, targets) = table_rows(&rows, 1_800_000_000, |kind| match kind {
            "Pod" => Some(("pods".to_owned(), "Pods".to_owned())),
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
        assert_eq!(targets[0].name, "api-1");
    }

    #[test]
    fn an_unserved_involved_kind_still_renders_the_row() {
        let rows = vec![event_row("api-1", "Normal", "Pulled", 1)];
        let (table, targets) = table_rows(&rows, 1_800_000_000, |_| None);
        assert_eq!(table.len(), 1);
        assert!(targets.is_empty());
    }

    #[test]
    fn a_row_without_a_type_reads_as_normal() {
        let mut row = event_row("api-1", "Normal", "Pulled", 1);
        if let RowStatus::Event(event) = &mut row.status {
            event.type_ = None;
        }
        let (table, _) = table_rows(&[row], 1_800_000_000, |_| None);
        assert_eq!(table[0].cell("type"), "Normal");
    }
}
