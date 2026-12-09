//! Gateway API kinds: a CRD-served group with no hand-written surface in the console.
//!
//! These three kinds are the ones a Gateway API install serves at `v1`; the fixture
//! advertises them exactly the way a real apiserver does — a resource list per group
//! version, each resource carrying its own `additionalPrinterColumns`. Nothing in
//! `openkite-*` names them, so everything a reviewer sees on their page comes from
//! discovery: the group slug, the header, the cells and the inspector manifest.
//!
//! The declared column paths are the subset this console can resolve (a plain dotted
//! path with an optional `[N]` index). Upstream Gateway API also declares condition
//! filters such as `.status.conditions[?(@.type=="Accepted")].status`; a path the cell
//! resolver cannot walk renders as `-` rather than failing the page.

use serde_json::{json, Value};

use crate::{PrinterColumn, ResourceDef, Scenario};

/// The group every Gateway API kind here is served at.
pub const GATEWAY_GROUP: &str = "gateway.networking.k8s.io";
/// The version the group is served at.
pub const GATEWAY_VERSION: &str = "v1";

/// Cluster-scoped: the controller a class hands its gateways to.
pub const GATEWAY_CLASS_KIND: &str = "GatewayClass";
pub const GATEWAY_CLASS_PLURAL: &str = "gatewayclasses";

/// Namespaced: one load balancer's worth of listeners.
pub const GATEWAY_KIND: &str = "Gateway";
pub const GATEWAY_PLURAL: &str = "gateways";

/// Namespaced: how a gateway routes HTTP traffic.
pub const HTTP_ROUTE_KIND: &str = "HTTPRoute";
pub const HTTP_ROUTE_PLURAL: &str = "httproutes";

/// Namespaced: the fourth kind, used only to prove the three above need no code.
pub const GRPC_ROUTE_KIND: &str = "GRPCRoute";
pub const GRPC_ROUTE_PLURAL: &str = "grpcroutes";

/// The namespace the namespaced kinds live in, matching the rest of the fixture.
pub const NAMESPACE: &str = "demo";

/// `GatewayClass` is cluster-scoped, like a CRD with `scope: Cluster`.
pub fn gateway_class() -> ResourceDef {
    let mut def = ResourceDef::new(
        GATEWAY_GROUP,
        GATEWAY_VERSION,
        GATEWAY_CLASS_KIND,
        GATEWAY_CLASS_PLURAL,
        false,
    );
    def.printer_columns = vec![
        PrinterColumn::new("Controller", "string", ".spec.controllerName", 0),
        PrinterColumn::new("Age", "date", ".metadata.creationTimestamp", 0),
    ];
    def
}

/// `Gateway` is namespaced and reports the address its data plane got.
pub fn gateway() -> ResourceDef {
    let mut def = ResourceDef::new(
        GATEWAY_GROUP,
        GATEWAY_VERSION,
        GATEWAY_KIND,
        GATEWAY_PLURAL,
        true,
    );
    def.printer_columns = vec![
        PrinterColumn::new("Class", "string", ".spec.gatewayClassName", 0),
        PrinterColumn::new("Address", "string", ".status.addresses[0].value", 0),
        PrinterColumn::new("Age", "date", ".metadata.creationTimestamp", 0),
    ];
    def
}

/// `HTTPRoute` is namespaced and reports the hostname and parent gateway it routes.
pub fn http_route() -> ResourceDef {
    let mut def = ResourceDef::new(
        GATEWAY_GROUP,
        GATEWAY_VERSION,
        HTTP_ROUTE_KIND,
        HTTP_ROUTE_PLURAL,
        true,
    );
    def.printer_columns = vec![
        PrinterColumn::new("Hostnames", "string", ".spec.hostnames[0]", 0),
        PrinterColumn::new("Parent", "string", ".status.parents[0].parentRef.name", 0),
        PrinterColumn::new("Age", "date", ".metadata.creationTimestamp", 0),
    ];
    def
}

/// A fourth kind in the same group, plus one object of it. A test that seeds this and
/// gets a table back is the proof that no `match` arm names the three above.
pub fn grpc_route() -> (ResourceDef, Value) {
    let mut def = ResourceDef::new(
        GATEWAY_GROUP,
        GATEWAY_VERSION,
        GRPC_ROUTE_KIND,
        GRPC_ROUTE_PLURAL,
        true,
    );
    def.printer_columns = vec![
        PrinterColumn::new("Hostnames", "string", ".spec.hostnames[0]", 0),
        PrinterColumn::new("Age", "date", ".metadata.creationTimestamp", 0),
    ];
    let object = json!({
        "apiVersion": format!("{GATEWAY_GROUP}/{GATEWAY_VERSION}"),
        "kind": GRPC_ROUTE_KIND,
        "metadata": {
            "name": "grpc",
            "namespace": NAMESPACE,
            "creationTimestamp": "2026-02-03T12:00:00Z",
        },
        "spec": {
            "parentRefs": [{"name": "edge"}],
            "hostnames": ["grpc.example.com"],
        },
    });
    (def, object)
}

/// The three Gateway API kinds, seeded: two classes, two gateways, two HTTP routes.
pub fn scenario() -> Scenario {
    let classes = gateway_class();
    let gateways = gateway();
    let routes = http_route();

    let mut scenario = Scenario::new()
        .with_resource(classes.clone())
        .with_resource(gateways.clone())
        .with_resource(routes.clone());

    for (name, controller) in [
        ("public-gateway", "example.net/gateway-controller"),
        ("internal-gateway", "example.net/internal-controller"),
    ] {
        scenario = scenario.add(
            &classes,
            json!({
                "apiVersion": format!("{GATEWAY_GROUP}/{GATEWAY_VERSION}"),
                "kind": GATEWAY_CLASS_KIND,
                "metadata": {
                    "name": name,
                    "creationTimestamp": "2026-02-01T10:00:00Z",
                },
                "spec": {"controllerName": controller},
                "status": {
                    "conditions": [{"type": "Accepted", "status": "True", "reason": "Accepted"}],
                },
            }),
        );
    }

    for (name, class, address) in [
        ("edge", "public-gateway", "203.0.113.10"),
        ("mesh", "internal-gateway", "10.0.0.7"),
    ] {
        scenario = scenario.add(
            &gateways,
            json!({
                "apiVersion": format!("{GATEWAY_GROUP}/{GATEWAY_VERSION}"),
                "kind": GATEWAY_KIND,
                "metadata": {
                    "name": name,
                    "namespace": NAMESPACE,
                    "creationTimestamp": "2026-02-02T09:30:00Z",
                },
                "spec": {
                    "gatewayClassName": class,
                    "listeners": [{"name": "http", "port": 80, "protocol": "HTTP"}],
                },
                "status": {"addresses": [{"type": "IPAddress", "value": address}]},
            }),
        );
    }

    for (name, parent, hostname) in [
        ("web", "edge", "www.example.com"),
        ("api", "mesh", "api.example.com"),
    ] {
        scenario = scenario.add(
            &routes,
            json!({
                "apiVersion": format!("{GATEWAY_GROUP}/{GATEWAY_VERSION}"),
                "kind": HTTP_ROUTE_KIND,
                "metadata": {
                    "name": name,
                    "namespace": NAMESPACE,
                    "creationTimestamp": "2026-02-02T11:00:00Z",
                },
                "spec": {
                    "parentRefs": [{"name": parent}],
                    "hostnames": [hostname],
                    "rules": [{"backendRefs": [{"name": name, "port": 8080}]}],
                },
                "status": {
                    "parents": [{
                        "parentRef": {"name": parent},
                        "conditions": [{"type": "Accepted", "status": "True"}],
                    }],
                },
            }),
        );
    }

    scenario
}
