//! Pure column projection: turn raw Kubernetes objects into `openkite-ui` table
//! rows using a kind's `additionalPrinterColumns`. No kube client, no async — that
//! wiring lands in a later slice.

use openkite_engine::catalogue::PrinterColumn;
use openkite_ui::table::{ColumnView, Row};
use serde_json::Value;

/// Resolve a dotted path (e.g. `metadata.name`, `spec.replicas`) against a JSON
/// object and render it as a display string. A leading `.` (the convention used by
/// Kubernetes `additionalPrinterColumns` jsonPath values, e.g. `.spec.replicas`) is
/// stripped before walking. Supports a trailing `[N]` on a segment for plain array
/// indexing (e.g. `spec.containers[0].name`); anything fancier (filters, wildcards)
/// is out of scope here. Missing keys, out-of-range indices, and JSON `null` all
/// resolve to `None`.
pub fn cell(obj: &Value, path: &str) -> Option<String> {
    let path = path.trim_start_matches('.');
    if path.is_empty() {
        return None;
    }

    let mut current = obj;
    for segment in path.split('.') {
        if segment.is_empty() {
            return None;
        }
        let (key, index) = match segment.find('[') {
            Some(pos) if segment.ends_with(']') => {
                let idx_str = &segment[pos + 1..segment.len() - 1];
                let idx: usize = idx_str.parse().ok()?;
                (&segment[..pos], Some(idx))
            }
            _ => (segment, None),
        };
        current = if key.is_empty() {
            current
        } else {
            current.get(key)?
        };
        if let Some(idx) = index {
            current = current.get(idx)?;
        }
    }

    match current {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Array(_) | Value::Object(_) => Some(current.to_string()),
    }
}

/// Render an age in seconds the way `kubectl` does: the single largest whole unit
/// (days, hours, minutes, seconds). `None` or a negative value (clock skew, no
/// creation timestamp) renders as `-`.
pub fn format_age_secs(age_secs: Option<i64>) -> String {
    match age_secs {
        None => "-".to_string(),
        Some(s) if s < 0 => "-".to_string(),
        Some(s) if s < 60 => format!("{s}s"),
        Some(s) if s < 3600 => format!("{}m", s / 60),
        Some(s) if s < 86400 => format!("{}h", s / 3600),
        Some(s) => format!("{}d", s / 86400),
    }
}

/// The `openkite-ui` column id a printer column feeds. The table reads cells by
/// column id (`ns`, `age`, …), while the API names columns as a human label
/// (`Namespace`, `Age`), so the projection has to translate between the two.
pub fn column_id(name: &str) -> String {
    let mut words = name.split_whitespace().map(str::to_ascii_lowercase);
    let mut id = words.next().unwrap_or_default().to_string();
    for word in words {
        id.push('-');
        id.push_str(&word);
    }
    if id == "namespace" {
        id = "ns".to_string();
    }
    id
}

/// A `date` printer column carries an RFC 3339 timestamp; the table shows an age.
/// Anything that does not parse keeps its raw text rather than claiming `-`.
pub fn age_from_timestamp(timestamp: &str, now_secs: i64) -> String {
    use time::format_description::well_known::Rfc3339;
    use time::OffsetDateTime;

    match OffsetDateTime::parse(timestamp, &Rfc3339) {
        Ok(when) => format_age_secs(Some(now_secs - when.unix_timestamp())),
        Err(_) => timestamp.to_string(),
    }
}

/// The table header for a discovered kind: the identity column first, then one column
/// per `additionalPrinterColumns` entry. Column ids come from the same `column_id` the
/// row cells are keyed with, so header and cells cannot drift.
pub fn columns_from_printer_columns(columns: &[PrinterColumn]) -> Vec<ColumnView> {
    let mut out = vec![ColumnView::new("name", "Name")];
    for column in columns {
        let id = column_id(&column.name);
        if out.iter().any(|col| col.id == id) {
            continue;
        }
        out.push(ColumnView::new(id, column.name.as_str()));
    }
    out
}

/// Build one `Row` per object: `id` is `metadata.uid` (falling back to
/// `metadata.name` for objects that have no uid, e.g. fixtures), `name` is
/// `metadata.name`, `namespace` is `metadata.namespace` (`None` for cluster-scoped
/// kinds), and each cell is resolved from the matching printer column's jsonPath. A
/// column whose path is empty or fails to resolve renders as `-`.
///
/// A column whose declared path would only produce raw JSON (a map or an array of maps)
/// is handed to the engine's per-kind projection first; kinds with no projection fall
/// through to the generic resolution untouched.
pub fn rows_from_objects(
    objects: &[Value],
    columns: &[PrinterColumn],
    kind: &str,
    now_secs: i64,
) -> Vec<Row> {
    objects
        .iter()
        .map(|obj| {
            let id = cell(obj, "metadata.uid")
                .or_else(|| cell(obj, "metadata.name"))
                .unwrap_or_default();
            let name = cell(obj, "metadata.name").unwrap_or_default();

            let mut row = Row::new(id, name);
            row.namespace = cell(obj, "metadata.namespace");

            for column in columns {
                let value =
                    match openkite_engine::projection::projected_cell(kind, &column.name, obj) {
                        Some(projected) => projected,
                        None if column.json_path.is_empty() => "-".to_string(),
                        None => {
                            let raw =
                                cell(obj, &column.json_path).unwrap_or_else(|| "-".to_string());
                            if column.column_type == "date" {
                                age_from_timestamp(&raw, now_secs)
                            } else {
                                raw
                            }
                        }
                    };
                row.cells.insert(column_id(&column.name), value);
            }

            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn printer_column(name: &str, json_path: &str) -> PrinterColumn {
        PrinterColumn {
            name: name.to_string(),
            column_type: "string".to_string(),
            json_path: json_path.to_string(),
            priority: 0,
        }
    }

    #[test]
    fn cell_resolves_dotted_path() {
        let obj = json!({"metadata": {"name": "web-0"}, "spec": {"replicas": 3}});
        assert_eq!(cell(&obj, "metadata.name"), Some("web-0".to_string()));
        assert_eq!(cell(&obj, "spec.replicas"), Some("3".to_string()));
    }

    #[test]
    fn cell_strips_leading_dot_and_indexes_arrays() {
        let obj = json!({"spec": {"containers": [{"name": "nginx"}]}});
        assert_eq!(
            cell(&obj, ".spec.containers[0].name"),
            Some("nginx".to_string())
        );
    }

    #[test]
    fn cell_missing_path_is_none() {
        let obj = json!({"metadata": {"name": "web-0"}});
        assert_eq!(cell(&obj, "spec.replicas"), None);
        assert_eq!(cell(&obj, "status.conditions[5].type"), None);
    }

    #[test]
    fn cell_null_value_is_none() {
        let obj = json!({"spec": {"replicas": null}});
        assert_eq!(cell(&obj, "spec.replicas"), None);
    }

    #[test]
    fn format_age_secs_buckets() {
        assert_eq!(format_age_secs(Some(20)), "20s");
        assert_eq!(format_age_secs(Some(45 * 60)), "45m");
        assert_eq!(format_age_secs(Some(3 * 3600)), "3h");
        assert_eq!(format_age_secs(Some(12 * 86400)), "12d");
        assert_eq!(format_age_secs(Some(-5)), "-");
        assert_eq!(format_age_secs(None), "-");
    }

    #[test]
    fn rows_from_objects_builds_one_row_with_id_and_name() {
        let objects = vec![json!({
            "metadata": {"uid": "abc-123", "name": "web-0", "namespace": "default"},
            "spec": {"replicas": 3},
        })];
        let columns = vec![
            printer_column("Replicas", ".spec.replicas"),
            printer_column("Empty", ""),
        ];

        let rows = rows_from_objects(&objects, &columns, "Pod", 1_800_000_000);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.id, "abc-123");
        assert_eq!(row.name, "web-0");
        assert_eq!(row.namespace, Some("default".to_string()));
        assert_eq!(row.cells.get("replicas"), Some(&"3".to_string()));
        assert_eq!(row.cells.get("empty"), Some(&"-".to_string()));
    }

    #[test]
    fn rows_from_objects_falls_back_to_name_and_handles_cluster_scope() {
        let objects = vec![json!({
            "metadata": {"name": "default"},
        })];
        let columns: Vec<PrinterColumn> = vec![];

        let rows = rows_from_objects(&objects, &columns, "Namespace", 1_800_000_000);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.id, "default");
        assert_eq!(row.name, "default");
        assert_eq!(row.namespace, None);
        assert!(row.cells.is_empty());
    }
}
