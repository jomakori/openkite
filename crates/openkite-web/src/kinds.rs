//! Pure column projection: turn raw Kubernetes objects into `openkite-ui` table
//! rows using a kind's `additionalPrinterColumns`. No kube client, no async — that
//! wiring lands in a later slice.

use openkite_engine::catalogue::PrinterColumn;
use openkite_ui::table::{Column, ColumnView, Row};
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
///
/// Delegates to [`openkite_ui::format_age`], the one age formatter the whole console
/// uses, so this crate does not keep its own copy of the unit buckets.
pub fn format_age_secs(age_secs: Option<i64>) -> String {
    openkite_ui::format_age(age_secs)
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

/// Build rows against the hand-curated column list. This is what live list pages use
/// for catalogue kinds: discovery printer columns never replace the curated table, and
/// cells are projected from the object with kind-aware rules for the mockup's derived
/// columns (readiness fractions, statuses, ages, counts).
pub fn rows_from_curated(
    objects: &[Value],
    columns: &[Column],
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
                let value = curated_value(kind, column.id, column.label, obj, now_secs);
                row.cells.insert(column.id.to_owned(), value);
            }
            row
        })
        .collect()
}

fn number(value: &Value, pointer: &str) -> Option<i64> {
    value.pointer(pointer).and_then(Value::as_i64)
}

fn first_path(value: &Value, paths: &[&str]) -> Option<String> {
    paths
        .iter()
        .find_map(|path| cell(value, path).filter(|text| text != "null"))
}

fn labels_text(value: Option<&Value>) -> String {
    let Some(map) = value.and_then(Value::as_object) else {
        return "-".to_owned();
    };
    if map.is_empty() {
        return "-".to_owned();
    }
    map.iter()
        .map(|(key, value)| {
            format!(
                "{key}={}",
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn curated_value(kind: &str, id: &str, label: &str, obj: &Value, now_secs: i64) -> String {
    if id == "name" {
        return cell(obj, "metadata.name").unwrap_or_else(|| "-".to_owned());
    }
    if id == "ns" || id == "namespace" {
        return cell(obj, "metadata.namespace").unwrap_or_else(|| "-".to_owned());
    }
    if id == "age" {
        return cell(obj, "metadata.creationTimestamp")
            .map(|stamp| age_from_timestamp(&stamp, now_secs))
            .unwrap_or_else(|| "-".to_owned());
    }
    if let Some(projected) = openkite_engine::projection::projected_cell(kind, label, obj) {
        return projected;
    }
    let ready_pair = |ready: Option<i64>, wanted: Option<i64>| match (ready, wanted) {
        (Some(ready), Some(wanted)) => format!("{ready}/{wanted}"),
        _ => "-".to_owned(),
    };
    let status_for_ready = |ready: Option<i64>, wanted: Option<i64>| {
        match (ready, wanted) {
            (Some(ready), Some(wanted)) if wanted > 0 && ready >= wanted => "Available",
            (Some(_), Some(0)) => "Available",
            (Some(_), Some(_)) => "Progressing",
            _ => "-",
        }
        .to_owned()
    };
    let value = match (kind, id) {
        ("nodes", "status") => {
            let ready = obj
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .and_then(|conditions| {
                    conditions.iter().find(|condition| {
                        condition.get("type").and_then(Value::as_str) == Some("Ready")
                    })
                })
                .and_then(|condition| condition.get("status"))
                .and_then(Value::as_str)
                == Some("True");
            let scheduling_disabled =
                obj.pointer("/spec/unschedulable").and_then(Value::as_bool) == Some(true);
            match (ready, scheduling_disabled) {
                (true, true) => "Ready,SchedulingDisabled",
                (true, false) => "Ready",
                (false, _) => "NotReady",
            }
            .to_owned()
        }
        ("nodes", "roles") => {
            let roles: Vec<String> = obj
                .pointer("/metadata/labels")
                .and_then(Value::as_object)
                .map(|labels| {
                    labels
                        .keys()
                        .filter_map(|key| key.strip_prefix("node-role.kubernetes.io/"))
                        .filter(|role| !role.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if roles.is_empty() {
                "worker".to_owned()
            } else {
                roles.join(", ")
            }
        }
        ("nodes", "version") => {
            cell(obj, "/status/nodeInfo/kubeletVersion").unwrap_or_else(|| "-".to_owned())
        }
        ("nodes", "cpu") => cell(obj, "status.allocatable.cpu").unwrap_or_else(|| "-".to_owned()),
        ("nodes", "mem") => {
            cell(obj, "status.allocatable.memory").unwrap_or_else(|| "-".to_owned())
        }
        ("namespaces", "status") => cell(obj, "status.phase").unwrap_or_else(|| "-".to_owned()),
        ("namespaces", "owner") => obj
            .pointer("/metadata/labels/app.kubernetes.io~1managed-by")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_owned(),
        ("pods", "status") => cell(obj, "status.phase").unwrap_or_else(|| "-".to_owned()),
        ("pods", "ready") | ("pods", "health") => {
            let statuses = obj
                .pointer("/status/containerStatuses")
                .and_then(Value::as_array);
            match statuses {
                Some(statuses) => {
                    let ready = statuses
                        .iter()
                        .filter(|status| status.get("ready").and_then(Value::as_bool) == Some(true))
                        .count();
                    format!("{ready}/{}", statuses.len())
                }
                None => "-".to_owned(),
            }
        }
        ("pods", "restarts") => obj
            .pointer("/status/containerStatuses")
            .and_then(Value::as_array)
            .map(|statuses| {
                statuses
                    .iter()
                    .filter_map(|status| status.get("restartCount").and_then(Value::as_i64))
                    .sum::<i64>()
                    .to_string()
            })
            .unwrap_or_else(|| "0".to_owned()),
        ("pods", "ctrl") => obj
            .pointer("/metadata/ownerReferences")
            .and_then(Value::as_array)
            .and_then(|owners| {
                owners
                    .iter()
                    .find(|owner| owner.get("controller").and_then(Value::as_bool) == Some(true))
            })
            .map(|owner| {
                format!(
                    "{}/{}",
                    owner.get("kind").and_then(Value::as_str).unwrap_or("-"),
                    owner.get("name").and_then(Value::as_str).unwrap_or("-")
                )
            })
            .unwrap_or_else(|| "-".to_owned()),
        ("pods", "node") => cell(obj, "spec.nodeName").unwrap_or_else(|| "-".to_owned()),
        ("pods", "qos") => cell(obj, "status.qosClass").unwrap_or_else(|| "-".to_owned()),
        ("deployments", "ready") => ready_pair(
            Some(number(obj, "/status/readyReplicas").unwrap_or(0)),
            Some(number(obj, "/spec/replicas").unwrap_or(1)),
        ),
        ("deployments", "status") => status_for_ready(
            Some(number(obj, "/status/readyReplicas").unwrap_or(0)),
            Some(number(obj, "/spec/replicas").unwrap_or(1)),
        ),
        ("statefulsets", "ready") => ready_pair(
            Some(number(obj, "/status/readyReplicas").unwrap_or(0)),
            Some(number(obj, "/spec/replicas").unwrap_or(1)),
        ),
        ("statefulsets", "status") => status_for_ready(
            Some(number(obj, "/status/readyReplicas").unwrap_or(0)),
            Some(number(obj, "/spec/replicas").unwrap_or(1)),
        ),
        ("daemonsets", "ready") => ready_pair(
            Some(number(obj, "/status/numberReady").unwrap_or(0)),
            Some(number(obj, "/status/desiredNumberScheduled").unwrap_or(0)),
        ),
        ("daemonsets", "status") => status_for_ready(
            Some(number(obj, "/status/numberReady").unwrap_or(0)),
            Some(number(obj, "/status/desiredNumberScheduled").unwrap_or(0)),
        ),
        ("crds", "group") => cell(obj, "spec.group").unwrap_or_else(|| "-".to_owned()),
        ("crds", "scope") => cell(obj, "spec.scope").unwrap_or_else(|| "-".to_owned()),
        ("crds", "versions") => {
            let versions: Vec<String> = obj
                .pointer("/spec/versions")
                .and_then(Value::as_array)
                .map(|versions| {
                    versions
                        .iter()
                        .filter_map(|version| version.get("name").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if versions.is_empty() {
                "-".to_owned()
            } else {
                versions.join(", ")
            }
        }
        ("crds", "instances") => "-".to_owned(),
        ("replicasets", "desired") => number(obj, "/spec/replicas")
            .map(|n| n.to_string())
            .unwrap_or_else(|| "-".to_owned()),
        ("replicasets", "current") => number(obj, "/status/replicas")
            .map(|n| n.to_string())
            .unwrap_or_else(|| "-".to_owned()),
        ("replicasets", "ready") => number(obj, "/status/readyReplicas")
            .map(|n| n.to_string())
            .unwrap_or_else(|| "0".to_owned()),
        ("jobs", "ready") => ready_pair(
            number(obj, "/status/succeeded"),
            number(obj, "/spec/completions"),
        ),
        ("jobs", "status") => {
            let succeeded = number(obj, "/status/succeeded").unwrap_or(0);
            let failed = number(obj, "/status/failed").unwrap_or(0);
            let completions = number(obj, "/spec/completions").unwrap_or(1);
            if succeeded >= completions {
                "Complete"
            } else if failed > 0 {
                "Failed"
            } else {
                "Active"
            }
            .to_owned()
        }
        ("cronjobs", "schedule") => cell(obj, "spec.schedule").unwrap_or_else(|| "-".to_owned()),
        ("cronjobs", "last") => first_path(
            obj,
            &["status.lastScheduleTime", "status.lastSuccessfulTime"],
        )
        .map(|stamp| age_from_timestamp(&stamp, now_secs))
        .unwrap_or_else(|| "Never".to_owned()),
        ("cronjobs", "status") => {
            if obj.pointer("/spec/suspend").and_then(Value::as_bool) == Some(true) {
                "Suspended".to_owned()
            } else {
                "Active".to_owned()
            }
        }
        ("configmaps", "keys") => count_keys(obj),
        ("secrets", "type") => cell(obj, "type").unwrap_or_else(|| "Opaque".to_owned()),
        ("secrets", "keys") => count_keys(obj),
        ("hpas", "target") => {
            let kind = cell(obj, "spec.scaleTargetRef.kind").unwrap_or_default();
            let name = cell(obj, "spec.scaleTargetRef.name").unwrap_or_default();
            format!("{kind}/{name}").trim_matches('/').to_owned()
        }
        ("hpas", "min") => cell(obj, "spec.minReplicas").unwrap_or_else(|| "1".to_owned()),
        ("hpas", "max") => cell(obj, "spec.maxReplicas").unwrap_or_else(|| "-".to_owned()),
        ("hpas", "replicas") => {
            cell(obj, "status.currentReplicas").unwrap_or_else(|| "-".to_owned())
        }
        ("services", "type") => cell(obj, "spec.type").unwrap_or_else(|| "ClusterIP".to_owned()),
        ("services", "clusterIP") => cell(obj, "spec.clusterIP").unwrap_or_else(|| "-".to_owned()),
        ("services", "ports") => ports_text(obj),
        ("ingresses", "class") => {
            first_path(obj, &["spec.ingressClassName"]).unwrap_or_else(|| "-".to_owned())
        }
        ("ingresses", "hosts") => {
            let hosts: Vec<String> = obj
                .pointer("/spec/rules")
                .and_then(Value::as_array)
                .map(|rules| {
                    rules
                        .iter()
                        .filter_map(|rule| rule.get("host").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if hosts.is_empty() {
                "*".to_owned()
            } else {
                hosts.join(", ")
            }
        }
        ("ingresses", "address") => {
            let addrs: Vec<String> = obj
                .pointer("/status/loadBalancer/ingress")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            item.get("ip")
                                .or_else(|| item.get("hostname"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            if addrs.is_empty() {
                "-".to_owned()
            } else {
                addrs.join(", ")
            }
        }
        ("networkpolicies", "podSelector") => {
            labels_text(obj.pointer("/spec/podSelector/matchLabels"))
        }
        ("networkpolicies", "policyTypes") => {
            let types: Vec<String> = obj
                .pointer("/spec/policyTypes")
                .and_then(Value::as_array)
                .map(|types| {
                    types
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if types.is_empty() {
                "-".to_owned()
            } else {
                types.join(", ")
            }
        }
        ("pvcs", "status") => cell(obj, "status.phase").unwrap_or_else(|| "Pending".to_owned()),
        ("pvcs", "volume") => cell(obj, "spec.volumeName").unwrap_or_else(|| "-".to_owned()),
        ("pvcs", "capacity") => {
            cell(obj, "status.capacity.storage").unwrap_or_else(|| "-".to_owned())
        }
        ("pvcs", "storageClass") => {
            cell(obj, "spec.storageClassName").unwrap_or_else(|| "-".to_owned())
        }
        ("pvs", "status") => cell(obj, "status.phase").unwrap_or_else(|| "Available".to_owned()),
        ("pvs", "claim") => {
            let ns = cell(obj, "spec.claimRef.namespace").unwrap_or_default();
            let name = cell(obj, "spec.claimRef.name").unwrap_or_default();
            if name.is_empty() {
                "-".to_owned()
            } else {
                format!("{ns}/{name}")
            }
        }
        ("pvs", "capacity") => {
            cell(obj, "status.capacity.storage").unwrap_or_else(|| "-".to_owned())
        }
        ("pvs", "storageClass") => {
            cell(obj, "spec.storageClassName").unwrap_or_else(|| "-".to_owned())
        }
        ("storageclasses", "provisioner") => {
            cell(obj, "provisioner").unwrap_or_else(|| "-".to_owned())
        }
        ("storageclasses", "reclaim") => {
            cell(obj, "reclaimPolicy").unwrap_or_else(|| "Delete".to_owned())
        }
        ("storageclasses", "default") => {
            let default = obj
                .pointer("/metadata/annotations/storageclass.kubernetes.io~1is-default-class")
                .and_then(Value::as_str)
                == Some("true");
            if default {
                "Yes".to_owned()
            } else {
                "-".to_owned()
            }
        }
        ("serviceaccounts", "secrets") => obj
            .pointer("/secrets")
            .and_then(Value::as_array)
            .map(|items| items.len().to_string())
            .unwrap_or_else(|| "0".to_owned()),
        ("roles", "rules") | ("clusterroles", "rules") => obj
            .pointer("/rules")
            .and_then(Value::as_array)
            .map(|items| items.len().to_string())
            .unwrap_or_else(|| "0".to_owned()),
        ("rolebindings", "role") => cell(obj, "roleRef.name").unwrap_or_else(|| "-".to_owned()),
        ("rolebindings", "subjects") => {
            let subjects: Vec<String> = obj
                .pointer("/subjects")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("name").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            if subjects.is_empty() {
                "-".to_owned()
            } else {
                subjects.join(", ")
            }
        }
        ("certificates", "ready") => {
            let ready = obj
                .pointer("/status/conditions")
                .and_then(Value::as_array)
                .and_then(|conditions| {
                    conditions.iter().find(|condition| {
                        condition.get("type").and_then(Value::as_str) == Some("Ready")
                            && condition.get("status").and_then(Value::as_str) == Some("True")
                    })
                })
                .is_some();
            if ready {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        ("certificates", "secret") => {
            cell(obj, "spec.secretName").unwrap_or_else(|| "-".to_owned())
        }
        ("certificates", "issuer") => {
            cell(obj, "spec.issuerRef.name").unwrap_or_else(|| "-".to_owned())
        }
        ("servicemonitors", "selector") => labels_text(obj.pointer("/spec/selector/matchLabels")),
        ("servicemonitors", "interval") => {
            cell(obj, "spec.endpoints[0].interval").unwrap_or_else(|| "30s".to_owned())
        }
        ("applications", "sync") => {
            cell(obj, "status.sync.status").unwrap_or_else(|| "Unknown".to_owned())
        }
        ("applications", "health") => {
            cell(obj, "status.health.status").unwrap_or_else(|| "Unknown".to_owned())
        }
        ("applications", "repo") => {
            cell(obj, "spec.source.repoURL").unwrap_or_else(|| "-".to_owned())
        }
        ("applicationsets", "status") => first_path(
            obj,
            &[
                "status.conditions[0].type",
                "status.health.status",
                "status.conditions[0].status",
            ],
        )
        .unwrap_or_else(|| "-".to_owned()),
        ("appprojects", "description") => {
            cell(obj, "spec.description").unwrap_or_else(|| "-".to_owned())
        }
        ("appprojects", "destinations") => obj
            .pointer("/spec/destinations")
            .and_then(Value::as_array)
            .map(|items| items.len().to_string())
            .unwrap_or_else(|| "0".to_owned()),
        _ => generic_curated(id, obj),
    };
    value
}

fn count_keys(obj: &Value) -> String {
    obj.get("data")
        .and_then(Value::as_object)
        .map(|data| data.len().to_string())
        .unwrap_or_else(|| "0".to_owned())
}

fn ports_text(obj: &Value) -> String {
    let ports: Vec<String> = obj
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .map(|ports| {
            ports
                .iter()
                .filter_map(|port| {
                    let number = port.get("port")?.as_i64()?;
                    let protocol = port
                        .get("protocol")
                        .and_then(Value::as_str)
                        .unwrap_or("TCP");
                    Some(format!("{number}/{protocol}"))
                })
                .collect()
        })
        .unwrap_or_default();
    if ports.is_empty() {
        "-".to_owned()
    } else {
        ports.join(", ")
    }
}

fn generic_curated(id: &str, obj: &Value) -> String {
    let paths: &[&str] = match id {
        "status" => &[
            "status.phase",
            "status.state",
            "status.conditions[0].status",
        ],
        "type" => &["type"],
        "owner" => &["metadata.ownerReferences[0].name"],
        "widgets" | "widget" => &["spec.widget", "status.widget"],
        _ => &[],
    };
    first_path(obj, paths).unwrap_or_else(|| "-".to_owned())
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
    fn rows_from_curated_projects_deployment_readiness_and_age() {
        let objects = vec![json!({
            "metadata": {
                "uid": "dep-1",
                "name": "web",
                "namespace": "prod",
                "creationTimestamp": "2026-01-01T00:00:00Z"
            },
            "spec": {"replicas": 3},
            "status": {"readyReplicas": 2}
        })];
        let columns = openkite_ui::table::columns("deployments");
        let rows = rows_from_curated(&objects, &columns, "deployments", 1_767_225_600);
        let row = &rows[0];
        assert_eq!(row.name, "web");
        assert_eq!(row.namespace.as_deref(), Some("prod"));
        assert_eq!(row.cells.get("ready").map(String::as_str), Some("2/3"));
        assert_eq!(
            row.cells.get("status").map(String::as_str),
            Some("Progressing")
        );
        assert!(row.cells.contains_key("age"));
        assert_eq!(
            columns.iter().map(|c| c.label).collect::<Vec<_>>(),
            ["Name", "Namespace", "Ready", "Age", "Status"]
        );
    }

    #[test]
    fn rows_from_curated_names_pods_and_injects_namespace_columns() {
        let objects = vec![json!({
            "metadata": {
                "uid": "pod-1",
                "name": "api-0",
                "namespace": "prod",
                "ownerReferences": [{"kind": "ReplicaSet", "name": "api", "controller": true}]
            },
            "spec": {"nodeName": "node-a"},
            "status": {
                "phase": "Running",
                "qosClass": "Burstable",
                "containerStatuses": [
                    {"ready": true, "restartCount": 1},
                    {"ready": false, "restartCount": 2}
                ]
            }
        })];
        let columns = openkite_ui::table::columns("pods");
        let rows = rows_from_curated(&objects, &columns, "pods", 1_800_000_000);
        let row = &rows[0];
        assert_eq!(row.cells.get("health").map(String::as_str), Some("1/2"));
        assert_eq!(row.cells.get("restarts").map(String::as_str), Some("3"));
        assert_eq!(
            row.cells.get("ctrl").map(String::as_str),
            Some("ReplicaSet/api")
        );
        assert_eq!(row.cells.get("node").map(String::as_str), Some("node-a"));
        assert_eq!(row.cells.get("qos").map(String::as_str), Some("Burstable"));
        assert_eq!(row.cells.get("status").map(String::as_str), Some("Running"));

        let configmaps = openkite_ui::table::columns("configmaps");
        assert_eq!(
            configmaps.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec!["name", "ns", "keys", "age"]
        );
    }

    #[test]
    fn curated_projection_handles_namespaced_and_cluster_scoped_generic_kinds() {
        let namespace = json!({
            "metadata": {
                "uid": "ns-1",
                "name": "prod",
                "labels": {"app.kubernetes.io/managed-by": "helm"}
            },
            "status": {"phase": "Active"}
        });
        let columns = openkite_ui::table::columns("namespaces");
        let rows = rows_from_curated(&[namespace], &columns, "namespaces", 1_800_000_000);
        assert_eq!(rows[0].cells.get("owner").map(String::as_str), Some("helm"));
        assert_eq!(
            rows[0].cells.get("status").map(String::as_str),
            Some("Active")
        );

        let crd = json!({
            "metadata": {"uid": "crd-1", "name": "widgets.demo.io"},
            "spec": {
                "group": "demo.io",
                "scope": "Namespaced",
                "versions": [{"name": "v1"}, {"name": "v1beta1"}]
            }
        });
        let columns = openkite_ui::table::columns("crds");
        let rows = rows_from_curated(&[crd], &columns, "crds", 1_800_000_000);
        assert_eq!(
            rows[0].cells.get("group").map(String::as_str),
            Some("demo.io")
        );
        assert_eq!(
            rows[0].cells.get("scope").map(String::as_str),
            Some("Namespaced")
        );
        assert_eq!(
            rows[0].cells.get("versions").map(String::as_str),
            Some("v1, v1beta1")
        );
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

    #[test]
    fn node_status_reports_scheduling_disabled() {
        let node = json!({
            "metadata": {"uid": "n-1", "name": "worker-1"},
            "spec": {"unschedulable": true},
            "status": {"conditions": [{"type": "Ready", "status": "True"}]}
        });
        let columns = openkite_ui::table::columns("nodes");
        let rows = rows_from_curated(&[node], &columns, "nodes", 1_800_000_000);
        assert_eq!(
            rows[0].cells.get("status").map(String::as_str),
            Some("Ready,SchedulingDisabled")
        );
    }

    #[test]
    fn argocd_projections_read_real_status_and_source_fields() {
        let application = json!({
            "metadata": {"uid": "app-1", "name": "web", "namespace": "argocd"},
            "spec": {"source": {"repoURL": "https://github.com/org/repo.git"}},
            "status": {"sync": {"status": "Synced"}, "health": {"status": "Healthy"}}
        });
        let columns = openkite_ui::table::columns("applications");
        let rows = rows_from_curated(&[application], &columns, "applications", 1_800_000_000);
        assert_eq!(
            rows[0].cells.get("sync").map(String::as_str),
            Some("Synced")
        );
        assert_eq!(
            rows[0].cells.get("health").map(String::as_str),
            Some("Healthy")
        );
        assert_eq!(
            rows[0].cells.get("repo").map(String::as_str),
            Some("https://github.com/org/repo.git")
        );

        let project = json!({
            "metadata": {"uid": "proj-1", "name": "default"},
            "spec": {
                "description": "Platform workloads",
                "destinations": [{"server": "https://a"}, {"server": "https://b"}]
            }
        });
        let columns = openkite_ui::table::columns("appprojects");
        let rows = rows_from_curated(&[project], &columns, "appprojects", 1_800_000_000);
        assert_eq!(
            rows[0].cells.get("description").map(String::as_str),
            Some("Platform workloads")
        );
        assert_eq!(
            rows[0].cells.get("destinations").map(String::as_str),
            Some("2")
        );
    }
}
