//! Helm release fixtures, encoded the way Helm stores them in a Secret.
//!
//! Helm keeps one Secret per revision, named `sh.helm.release.v1.<release>.v<n>`, of type
//! `helm.sh/release.v1` and labelled `owner=helm`. The release payload is gzipped JSON and
//! then base64-encoded into `data.release`; Kubernetes base64-encodes the whole `data` map
//! again on the wire, so the fixture applies both layers exactly as a real release does.

use std::io::Write;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::{json, Value};

use crate::{ResourceDef, Scenario};

/// The namespace the fixtures live in, matching the rest of the demo scenario.
pub const RELEASE_NAMESPACE: &str = "demo";

/// The release the rollback test drives.
pub const RELEASE_NAME: &str = "checkout";

/// Revision 1's manifest: the Deployment and Service the list and rollback tests name.
pub const MANIFEST_V1: &str = "\
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: checkout
  namespace: demo
spec:
  replicas: 1
  selector:
    matchLabels:
      app: checkout
  template:
    metadata:
      labels:
        app: checkout
    spec:
      containers:
        - name: checkout
          image: checkout:1.0.0
---
apiVersion: v1
kind: Service
metadata:
  name: checkout
  namespace: demo
spec:
  selector:
    app: checkout
  ports:
    - port: 80
      targetPort: 8080
";

/// Revision 2's manifest: the same objects with a bumped replica count, so a rollback to
/// revision 1 is observable in the new revision's manifest text.
pub const MANIFEST_V2: &str = "\
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: checkout
  namespace: demo
spec:
  replicas: 2
  selector:
    matchLabels:
      app: checkout
  template:
    metadata:
      labels:
        app: checkout
    spec:
      containers:
        - name: checkout
          image: checkout:1.1.0
---
apiVersion: v1
kind: Service
metadata:
  name: checkout
  namespace: demo
spec:
  selector:
    app: checkout
  ports:
    - port: 80
      targetPort: 8080
";

/// One Helm release revision to encode into a fixture Secret.
#[derive(Clone, Debug)]
pub struct ReleaseSpec<'a> {
    pub name: &'a str,
    pub namespace: &'a str,
    pub revision: u32,
    pub status: &'a str,
    pub chart: &'a str,
    pub chart_version: &'a str,
    pub app_version: &'a str,
    pub manifest: &'a str,
    /// `metadata.creationTimestamp`, the clock the Age column reads.
    pub created: &'a str,
}

impl<'a> ReleaseSpec<'a> {
    /// A deployed revision of the checkout chart with the fixture manifest.
    pub fn checkout(revision: u32, manifest: &'a str) -> Self {
        Self {
            name: RELEASE_NAME,
            namespace: RELEASE_NAMESPACE,
            revision,
            status: "deployed",
            chart: "checkout",
            chart_version: "0.18.2",
            app_version: "1.27.0",
            manifest,
            created: "2026-12-01T00:00:00Z",
        }
    }
}

/// The release payload: JSON, gzipped, base64-encoded, as Helm writes it to `data.release`.
pub fn encode_payload(spec: &ReleaseSpec<'_>) -> String {
    let payload = json!({
        "name": spec.name,
        "namespace": spec.namespace,
        "version": spec.revision,
        "config": {},
        "manifest": spec.manifest,
        "info": { "status": spec.status },
        "chart": {
            "metadata": {
                "name": spec.chart,
                "version": spec.chart_version,
                "appVersion": spec.app_version,
            }
        }
    });
    let json = serde_json::to_vec(&payload).expect("release payload must serialize");
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json).expect("gzip write");
    let gzipped = encoder.finish().expect("gzip finish");
    STANDARD.encode(gzipped)
}

/// The Secret Helm would create for this revision, ready to seed into a [`Scenario`].
pub fn release_secret(spec: &ReleaseSpec<'_>) -> Value {
    let inner = encode_payload(spec);
    let name = format!("sh.helm.release.v1.{}.v{}", spec.name, spec.revision);
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": spec.namespace,
            "creationTimestamp": spec.created,
            "labels": {
                "owner": "helm",
                "name": spec.name,
                "status": spec.status,
                "version": spec.revision.to_string(),
            }
        },
        "type": "helm.sh/release.v1",
        // The second base64 layer: Kubernetes encodes Secret data values on the wire.
        "data": { "release": STANDARD.encode(inner.as_bytes()) }
    })
}

/// The core `Secret` kind the release fixtures are seeded under.
pub fn secrets_resource() -> ResourceDef {
    ResourceDef::new("", "v1", "Secret", "secrets", true)
}

/// A scenario serving `secrets` and seeded with one Secret per release revision.
pub fn release_scenario(specs: &[ReleaseSpec<'_>]) -> Scenario {
    let def = secrets_resource();
    let mut scenario = Scenario::new().with_resource(def.clone());
    for spec in specs {
        scenario = scenario.add(&def, release_secret(spec));
    }
    scenario
}
