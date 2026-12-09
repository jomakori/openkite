//! Fixture resource definitions for OKT-241: twelve "core" kinds the console must render
//! via apiserver-advertised discovery alone (table + inspector, read-only), needing no
//! per-kind Rust beyond the three projections in `openkite_engine::projection`
//! (PodDisruptionBudget, ResourceQuota, LimitRange) whose own printer columns point at a
//! map or array and so cannot express the row as a plain string.
//!
//! Printer columns below are deliberately plain JSONPaths wherever the generic
//! `openkite_web::kinds::cell` resolver can already read them (scalars, booleans, single
//! strings) — only the three flagged kinds get a column that points at a map/array, to
//! prove the "insufficient" case rather than assume it.

use serde_json::{json, Value};

use crate::{PrinterColumn, ResourceDef, Scenario};

/// Namespace every namespaced seeded object lives in.
pub const NAMESPACE: &str = "demo";

/// One definition per kind, in the ticket's order.
pub struct Kinds {
    pub endpoint_slices: ResourceDef,
    pub pod_disruption_budgets: ResourceDef,
    pub resource_quotas: ResourceDef,
    pub limit_ranges: ResourceDef,
    pub leases: ResourceDef,
    pub priority_classes: ResourceDef,
    pub runtime_classes: ResourceDef,
    pub csi_drivers: ResourceDef,
    pub volume_attachments: ResourceDef,
    pub api_services: ResourceDef,
    pub mutating_webhook_configurations: ResourceDef,
    pub validating_webhook_configurations: ResourceDef,
}

impl Kinds {
    pub fn new() -> Self {
        let mut pod_disruption_budgets = ResourceDef::new(
            "policy",
            "v1",
            "PodDisruptionBudget",
            "poddisruptionbudgets",
            true,
        );
        pod_disruption_budgets.printer_columns = vec![
            PrinterColumn::new("Min Available", "string", ".spec.minAvailable", 0),
            PrinterColumn::new("Max Unavailable", "string", ".spec.maxUnavailable", 0),
            PrinterColumn::new(
                "Allowed Disruptions",
                "integer",
                ".status.disruptionsAllowed",
                0,
            ),
        ];

        let mut resource_quotas =
            ResourceDef::new("", "v1", "ResourceQuota", "resourcequotas", true);
        resource_quotas.printer_columns = vec![
            // Maps: the generic cell() resolver can only render these as raw JSON, which
            // is the "insufficient" case `project_resource_quota` exists to decode.
            PrinterColumn::new("Request", "string", ".status.used", 0),
            PrinterColumn::new("Limit", "string", ".status.hard", 0),
        ];

        let mut limit_ranges = ResourceDef::new("", "v1", "LimitRange", "limitranges", true);
        limit_ranges.printer_columns = vec![
            // An index into the first entry only, and a map: both degrade under the
            // generic resolver, which is why `project_limit_range` exists.
            PrinterColumn::new("Type", "string", ".spec.limits[0].type", 0),
            PrinterColumn::new("Max", "string", ".spec.limits[0].max", 0),
        ];

        let mut endpoint_slices = ResourceDef::new(
            "discovery.k8s.io",
            "v1",
            "EndpointSlice",
            "endpointslices",
            true,
        );
        endpoint_slices.printer_columns = vec![
            PrinterColumn::new("Address Type", "string", ".addressType", 0),
            PrinterColumn::new("Ports", "integer", ".ports[0].port", 0),
        ];

        let mut leases = ResourceDef::new("coordination.k8s.io", "v1", "Lease", "leases", true);
        leases.printer_columns = vec![PrinterColumn::new(
            "Holder",
            "string",
            ".spec.holderIdentity",
            0,
        )];

        let mut priority_classes = ResourceDef::new(
            "scheduling.k8s.io",
            "v1",
            "PriorityClass",
            "priorityclasses",
            false,
        );
        priority_classes.printer_columns = vec![
            PrinterColumn::new("Value", "integer", ".value", 0),
            PrinterColumn::new("Global-Default", "boolean", ".globalDefault", 0),
        ];

        let mut runtime_classes =
            ResourceDef::new("node.k8s.io", "v1", "RuntimeClass", "runtimeclasses", false);
        runtime_classes.printer_columns =
            vec![PrinterColumn::new("Handler", "string", ".handler", 0)];

        let mut csi_drivers =
            ResourceDef::new("storage.k8s.io", "v1", "CSIDriver", "csidrivers", false);
        csi_drivers.printer_columns = vec![
            PrinterColumn::new("Attach Required", "boolean", ".spec.attachRequired", 0),
            PrinterColumn::new("Pod Info", "boolean", ".spec.podInfoOnMount", 0),
        ];

        let mut volume_attachments = ResourceDef::new(
            "storage.k8s.io",
            "v1",
            "VolumeAttachment",
            "volumeattachments",
            false,
        );
        volume_attachments.printer_columns = vec![
            PrinterColumn::new("Attacher", "string", ".spec.attacher", 0),
            PrinterColumn::new("PV", "string", ".spec.source.persistentVolumeName", 0),
            PrinterColumn::new("Node", "string", ".spec.nodeName", 0),
        ];

        let mut api_services = ResourceDef::new(
            "apiregistration.k8s.io",
            "v1",
            "APIService",
            "apiservices",
            false,
        );
        api_services.printer_columns = vec![
            PrinterColumn::new("Service", "string", ".spec.service.name", 0),
            PrinterColumn::new("Available", "string", ".status.conditions[0].status", 0),
        ];

        let mut mutating_webhook_configurations = ResourceDef::new(
            "admissionregistration.k8s.io",
            "v1",
            "MutatingWebhookConfiguration",
            "mutatingwebhookconfigurations",
            false,
        );
        mutating_webhook_configurations.printer_columns = vec![PrinterColumn::new(
            "Webhooks",
            "string",
            ".webhooks[0].name",
            0,
        )];

        let mut validating_webhook_configurations = ResourceDef::new(
            "admissionregistration.k8s.io",
            "v1",
            "ValidatingWebhookConfiguration",
            "validatingwebhookconfigurations",
            false,
        );
        validating_webhook_configurations.printer_columns = vec![PrinterColumn::new(
            "Webhooks",
            "string",
            ".webhooks[0].name",
            0,
        )];

        Self {
            endpoint_slices,
            pod_disruption_budgets,
            resource_quotas,
            limit_ranges,
            leases,
            priority_classes,
            runtime_classes,
            csi_drivers,
            volume_attachments,
            api_services,
            mutating_webhook_configurations,
            validating_webhook_configurations,
        }
    }
}

impl Default for Kinds {
    fn default() -> Self {
        Self::new()
    }
}

/// One seeded object per kind, registered against the fixture apiserver so each kind's
/// table and inspector have something real to render.
pub fn scenario() -> Scenario {
    let kinds = Kinds::new();
    let scenario = Scenario::new()
        .with_resource(kinds.endpoint_slices.clone())
        .with_resource(kinds.pod_disruption_budgets.clone())
        .with_resource(kinds.resource_quotas.clone())
        .with_resource(kinds.limit_ranges.clone())
        .with_resource(kinds.leases.clone())
        .with_resource(kinds.priority_classes.clone())
        .with_resource(kinds.runtime_classes.clone())
        .with_resource(kinds.csi_drivers.clone())
        .with_resource(kinds.volume_attachments.clone())
        .with_resource(kinds.api_services.clone())
        .with_resource(kinds.mutating_webhook_configurations.clone())
        .with_resource(kinds.validating_webhook_configurations.clone());

    let scenario = scenario.add(&kinds.endpoint_slices, endpoint_slice());
    let scenario = scenario.add(&kinds.pod_disruption_budgets, pod_disruption_budget());
    let scenario = scenario.add(&kinds.resource_quotas, resource_quota());
    let scenario = scenario.add(&kinds.limit_ranges, limit_range());
    let scenario = scenario.add(&kinds.leases, lease());
    let scenario = scenario.add(&kinds.priority_classes, priority_class());
    let scenario = scenario.add(&kinds.runtime_classes, runtime_class());
    let scenario = scenario.add(&kinds.csi_drivers, csi_driver());
    let scenario = scenario.add(&kinds.volume_attachments, volume_attachment());
    let scenario = scenario.add(&kinds.api_services, api_service());
    let scenario = scenario.add(
        &kinds.mutating_webhook_configurations,
        mutating_webhook_configuration(),
    );
    scenario.add(
        &kinds.validating_webhook_configurations,
        validating_webhook_configuration(),
    )
}

fn endpoint_slice() -> Value {
    json!({
        "apiVersion": "discovery.k8s.io/v1",
        "kind": "EndpointSlice",
        "metadata": {
            "name": "checkout-ab12",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-01-04T09:20:00Z",
        },
        "addressType": "IPv4",
        "ports": [{"name": "http", "port": 8080, "protocol": "TCP"}],
        "endpoints": [{"addresses": ["10.0.0.5"], "conditions": {"ready": true}}],
    })
}

fn pod_disruption_budget() -> Value {
    json!({
        "apiVersion": "policy/v1",
        "kind": "PodDisruptionBudget",
        "metadata": {
            "name": "checkout-pdb",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-01-04T09:21:00Z",
        },
        "spec": {
            "minAvailable": 1,
            "selector": {"matchLabels": {"app": "checkout"}},
        },
        "status": {
            "disruptionsAllowed": 1,
            "currentHealthy": 2,
            "desiredHealthy": 1,
            "expectedPods": 2,
        },
    })
}

fn resource_quota() -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "ResourceQuota",
        "metadata": {
            "name": "demo-quota",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-01-04T09:22:00Z",
        },
        "spec": {
            "hard": {"cpu": "8", "memory": "32Gi", "pods": "40"},
        },
        "status": {
            "hard": {"cpu": "8", "memory": "32Gi", "pods": "40"},
            "used": {"cpu": "2", "memory": "4Gi", "pods": "6"},
        },
    })
}

fn limit_range() -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "LimitRange",
        "metadata": {
            "name": "demo-limits",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-01-04T09:23:00Z",
        },
        "spec": {
            "limits": [
                {
                    "type": "Container",
                    "max": {"cpu": "2", "memory": "4Gi"},
                    "default": {"cpu": "500m", "memory": "512Mi"},
                },
                {
                    "type": "Pod",
                    "max": {"cpu": "4", "memory": "8Gi"},
                },
            ],
        },
    })
}

fn lease() -> Value {
    json!({
        "apiVersion": "coordination.k8s.io/v1",
        "kind": "Lease",
        "metadata": {
            "name": "demo-controller",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-01-04T09:24:00Z",
        },
        "spec": {"holderIdentity": "demo-controller-7d9f-abcde", "leaseDurationSeconds": 15},
    })
}

fn priority_class() -> Value {
    json!({
        "apiVersion": "scheduling.k8s.io/v1",
        "kind": "PriorityClass",
        "metadata": {"name": "high-priority", "creationTimestamp": "2026-01-04T09:25:00Z"},
        "value": 1000000,
        "globalDefault": false,
    })
}

fn runtime_class() -> Value {
    json!({
        "apiVersion": "node.k8s.io/v1",
        "kind": "RuntimeClass",
        "metadata": {"name": "gvisor", "creationTimestamp": "2026-01-04T09:26:00Z"},
        "handler": "runsc",
    })
}

fn csi_driver() -> Value {
    json!({
        "apiVersion": "storage.k8s.io/v1",
        "kind": "CSIDriver",
        "metadata": {"name": "ebs.csi.aws.com", "creationTimestamp": "2026-01-04T09:27:00Z"},
        "spec": {"attachRequired": true, "podInfoOnMount": true},
    })
}

fn volume_attachment() -> Value {
    json!({
        "apiVersion": "storage.k8s.io/v1",
        "kind": "VolumeAttachment",
        "metadata": {"name": "csi-attach-1", "creationTimestamp": "2026-01-04T09:28:00Z"},
        "spec": {
            "attacher": "ebs.csi.aws.com",
            "nodeName": "demo-a",
            "source": {"persistentVolumeName": "pv-demo-a"},
        },
        "status": {"attached": true},
    })
}

fn api_service() -> Value {
    json!({
        "apiVersion": "apiregistration.k8s.io/v1",
        "kind": "APIService",
        "metadata": {"name": "v1beta1.metrics.k8s.io", "creationTimestamp": "2026-01-04T09:29:00Z"},
        "spec": {
            "service": {"name": "metrics-server", "namespace": "kube-system"},
            "group": "metrics.k8s.io",
            "version": "v1beta1",
        },
        "status": {"conditions": [{"type": "Available", "status": "True"}]},
    })
}

fn mutating_webhook_configuration() -> Value {
    json!({
        "apiVersion": "admissionregistration.k8s.io/v1",
        "kind": "MutatingWebhookConfiguration",
        "metadata": {"name": "demo-mutator", "creationTimestamp": "2026-01-04T09:30:00Z"},
        "webhooks": [{"name": "mutate.demo.io", "clientConfig": {"service": {"name": "demo-mutator", "namespace": NAMESPACE}}}],
    })
}

fn validating_webhook_configuration() -> Value {
    json!({
        "apiVersion": "admissionregistration.k8s.io/v1",
        "kind": "ValidatingWebhookConfiguration",
        "metadata": {"name": "demo-validator", "creationTimestamp": "2026-01-04T09:31:00Z"},
        "webhooks": [{"name": "validate.demo.io", "clientConfig": {"service": {"name": "demo-validator", "namespace": NAMESPACE}}}],
    })
}
