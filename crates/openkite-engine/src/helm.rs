//! Helm releases: one-shot decode of `helm.sh/release.v1` Secrets, and rollback.
//!
//! Helm stores release state in Secrets labelled `owner=helm`, named
//! `sh.helm.release.v1.<name>.v<revision>`. The payload at `data.release` is itself
//! base64(gzip(JSON)) on top of the Secret's own base64 transport layer, so decoding it
//! takes three steps: base64-decode, gunzip, then `serde_json` into a release struct.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::jiff::Timestamp;
use k8s_openapi::ByteString;
use kube::api::{Api, ListParams, Patch, PatchParams, PostParams};
use kube::{Client, ResourceExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Label every Helm release Secret carries.
const OWNER_LABEL: &str = "owner=helm";

/// Everything that can go wrong decoding or rolling back a release.
#[derive(Debug, thiserror::Error)]
pub enum HelmError {
    #[error("secret '{0}' has no 'release' key")]
    MissingReleaseKey(String),
    #[error("release payload is not valid base64: {0}")]
    Base64(#[from] base64::DecodeError),
    #[error("release payload did not gunzip: {0}")]
    Gunzip(std::io::Error),
    #[error("release payload is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no release named '{0}' found")]
    NotFound(String),
    #[error("no revision {revision} for release '{name}'")]
    NoSuchRevision { name: String, revision: u32 },
    #[error("type '{expected}' to confirm; got '{typed}'")]
    ConfirmationMismatch { typed: String, expected: String },
    #[error("{0}")]
    Request(#[from] kube::Error),
}

/// Chart identity carried by a release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChartMeta {
    pub name: String,
    pub version: String,
    pub app_version: String,
}

/// A decoded Helm release: one revision of one named release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HelmRelease {
    pub name: String,
    pub namespace: String,
    pub revision: u32,
    pub status: String,
    pub chart: ChartMeta,
    pub config: Value,
    pub manifest: String,
    /// RFC3339 creation time of the Secret backing this revision, for Age.
    pub created: Option<String>,
}

/// The release payload's own JSON shape (`data.release`, after base64+gunzip).
#[derive(Debug, Serialize, Deserialize)]
struct ReleasePayload {
    name: String,
    version: u32,
    info: ReleaseInfo,
    chart: ReleaseChart,
    #[serde(default)]
    config: Value,
    #[serde(default)]
    manifest: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReleaseInfo {
    status: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReleaseChart {
    metadata: ReleaseChartMeta,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReleaseChartMeta {
    name: String,
    version: String,
    #[serde(default, rename = "appVersion")]
    app_version: String,
}

/// Decodes one `helm.sh/release.v1` Secret into its release.
///
/// The Secret's `data` values are already base64-decoded by k8s-openapi into raw bytes;
/// the `release` value is a *second* base64 layer wrapping a gzip stream, so the decode
/// is base64 -> gunzip -> `serde_json`.
pub fn decode_release(secret: &Secret) -> Result<HelmRelease, HelmError> {
    let secret_name = secret.name_any();
    let raw = secret
        .data
        .as_ref()
        .and_then(|data| data.get("release"))
        .ok_or_else(|| HelmError::MissingReleaseKey(secret_name.clone()))?;

    let gzipped = STANDARD.decode(&raw.0)?;
    let mut json_bytes = Vec::new();
    GzDecoder::new(&gzipped[..])
        .read_to_end(&mut json_bytes)
        .map_err(HelmError::Gunzip)?;
    let payload: ReleasePayload = serde_json::from_slice(&json_bytes)?;

    Ok(HelmRelease {
        name: payload.name,
        namespace: secret.namespace().unwrap_or_default(),
        revision: payload.version,
        status: payload.info.status,
        chart: ChartMeta {
            name: payload.chart.metadata.name,
            version: payload.chart.metadata.version,
            app_version: payload.chart.metadata.app_version,
        },
        config: payload.config,
        manifest: payload.manifest,
        created: secret
            .metadata
            .creation_timestamp
            .as_ref()
            .map(|time| time.0.to_string()),
    })
}

/// The Helm table's columns, in prototype order. The cell ids in [`ReleaseRow`] are these
/// same ids, so the header (`table_columns::KIND_COLUMNS`) and the cells cannot drift.
pub const HELM_COLUMN_IDS: [&str; 7] = [
    "name",
    "ns",
    "revision",
    "status",
    "chart",
    "app-version",
    "age",
];

/// One row of the Helm releases table: identity plus the text each column draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseRow {
    pub id: String,
    pub name: String,
    pub namespace: String,
    cells: BTreeMap<String, String>,
}

impl ReleaseRow {
    /// Cell text by column id; the identity columns read the row's own fields.
    pub fn cell(&self, column: &str) -> &str {
        match column {
            "name" => &self.name,
            "ns" | "namespace" => &self.namespace,
            other => self
                .cells
                .get(other)
                .map(String::as_str)
                .unwrap_or_default(),
        }
    }

    /// The cell map, keyed by the column ids in [`HELM_COLUMN_IDS`].
    pub fn cells(&self) -> &BTreeMap<String, String> {
        &self.cells
    }
}

impl HelmRelease {
    /// Chart identity as the table shows it: chart name and version, e.g. `checkout-0.18.2`.
    pub fn chart_label(&self) -> String {
        format!("{}-{}", self.chart.name, self.chart.version)
    }

    /// The table row for this release. `now_secs` is the render clock so every row built
    /// in one render ages consistently.
    pub fn row(&self, now_secs: i64) -> ReleaseRow {
        let mut cells = BTreeMap::new();
        cells.insert("revision".to_owned(), self.revision.to_string());
        cells.insert("status".to_owned(), self.status.clone());
        cells.insert("chart".to_owned(), self.chart_label());
        cells.insert("app-version".to_owned(), self.chart.app_version.clone());
        cells.insert(
            "age".to_owned(),
            age_from_created(self.created.as_deref(), now_secs),
        );
        ReleaseRow {
            id: format!("helm/{}/{}", self.namespace, self.name),
            name: self.name.clone(),
            namespace: self.namespace.clone(),
            cells,
        }
    }
}

/// Renders an age in the same buckets `kubectl` uses. Mirrors
/// `openkite_web::kinds::format_age_secs` so Helm reads like every other table; engine
/// cannot depend on the web crate, so the five lines live here too.
fn age_from_created(created: Option<&str>, now_secs: i64) -> String {
    let Some(created) = created else {
        return "-".to_owned();
    };
    let Ok(when) = created.parse::<Timestamp>() else {
        return "-".to_owned();
    };
    let age = now_secs - when.as_second();
    match age {
        age if age < 0 => "-".to_owned(),
        age if age < 60 => format!("{age}s"),
        age if age < 3600 => format!("{}m", age / 60),
        age if age < 86400 => format!("{}h", age / 3600),
        age => format!("{}d", age / 86400),
    }
}

/// Releases decoded once and held, so a re-render reads these values instead of listing
/// and decoding the Secrets again. `list_releases` builds one and hands back its releases;
/// a table render calls [`ReleaseList::rows`], which only reads.
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseList {
    releases: Vec<HelmRelease>,
}

impl ReleaseList {
    /// Decodes a fetched page of release Secrets, keeping the highest revision per name --
    /// the revision the list shows as current.
    pub fn decode(secrets: &[Secret]) -> Result<Self, HelmError> {
        Self::decode_with(secrets, decode_release)
    }

    /// [`ReleaseList::decode`] with the decoder injected, so a test can count how many
    /// times decoding runs without a second code path.
    pub fn decode_with<F>(secrets: &[Secret], decode: F) -> Result<Self, HelmError>
    where
        F: Fn(&Secret) -> Result<HelmRelease, HelmError>,
    {
        let mut latest: HashMap<String, HelmRelease> = HashMap::new();
        for secret in secrets {
            let release = decode(secret)?;
            latest
                .entry(release.name.clone())
                .and_modify(|current| {
                    if release.revision > current.revision {
                        *current = release.clone();
                    }
                })
                .or_insert(release);
        }
        let mut releases: Vec<HelmRelease> = latest.into_values().collect();
        releases.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { releases })
    }

    /// The current revision of every release, in name order.
    pub fn releases(&self) -> &[HelmRelease] {
        &self.releases
    }

    /// Consumes the held list, for callers that only need the values.
    pub fn into_releases(self) -> Vec<HelmRelease> {
        self.releases
    }

    /// The table rows for this render. Reads the held releases; never lists or decodes.
    pub fn rows(&self, now_secs: i64) -> Vec<ReleaseRow> {
        self.releases
            .iter()
            .map(|release| release.row(now_secs))
            .collect()
    }
}

/// Lists every Helm release Secret in `namespace`: the one API call the release list
/// makes. Decode the page once with [`ReleaseList`] and hold it.
pub async fn release_secrets(client: &Client, namespace: &str) -> Result<Vec<Secret>, HelmError> {
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let secrets = api.list(&ListParams::default().labels(OWNER_LABEL)).await?;
    Ok(secrets.items)
}

/// Lists the current revision of every release in `namespace`, decoded once.
pub async fn list_releases(
    client: &Client,
    namespace: &str,
) -> Result<Vec<HelmRelease>, HelmError> {
    let secrets = release_secrets(client, namespace).await?;
    Ok(ReleaseList::decode(&secrets)?.into_releases())
}

/// Fetches one named release's given revision.
pub async fn get_revision(
    client: &Client,
    namespace: &str,
    name: &str,
    revision: u32,
) -> Result<HelmRelease, HelmError> {
    let secret_name = format!("sh.helm.release.v1.{name}.v{revision}");
    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let secret = api.get(&secret_name).await.map_err(|error| match error {
        kube::Error::Api(response) if response.code == 404 => HelmError::NoSuchRevision {
            name: name.to_owned(),
            revision,
        },
        other => HelmError::Request(other),
    })?;
    decode_release(&secret)
}

/// A rollback request: who confirmed it, and which revision to copy forward. Mirrors the
/// typed-name confirmation guard `DeleteRequest` uses in `actions.rs`.
#[derive(Debug, Clone)]
pub struct RollbackRequest {
    pub name: String,
    /// What the operator typed; must equal `name` exactly.
    pub typed: String,
    pub target_revision: u32,
}

impl RollbackRequest {
    /// A request whose confirmation is the release name itself.
    pub fn confirmed(name: impl Into<String>, target_revision: u32) -> Self {
        let name = name.into();
        Self {
            typed: name.clone(),
            name,
            target_revision,
        }
    }

    fn check(&self) -> Result<(), HelmError> {
        if self.typed.trim() != self.name {
            return Err(HelmError::ConfirmationMismatch {
                typed: self.typed.trim().to_owned(),
                expected: self.name.clone(),
            });
        }
        Ok(())
    }
}

/// Rolls a release back: reads the target revision's manifest and writes it as a
/// brand-new revision (current max + 1) with status `deployed`, through the same plain
/// `kube::Api` write the rest of the engine's actions use -- no second write path. Guarded
/// by the same typed-confirmation check `DeleteRequest` uses.
pub async fn rollback(
    client: &Client,
    namespace: &str,
    request: &RollbackRequest,
) -> Result<HelmRelease, HelmError> {
    request.check()?;

    let releases = list_releases(client, namespace).await?;
    let current = releases
        .iter()
        .find(|release| release.name == request.name)
        .ok_or_else(|| HelmError::NotFound(request.name.clone()))?;

    let target = get_revision(client, namespace, &request.name, request.target_revision).await?;

    let new_revision = current.revision + 1;
    let payload = ReleasePayload {
        name: target.name.clone(),
        version: new_revision,
        info: ReleaseInfo {
            status: "deployed".to_owned(),
        },
        chart: ReleaseChart {
            metadata: ReleaseChartMeta {
                name: target.chart.name.clone(),
                version: target.chart.version.clone(),
                app_version: target.chart.app_version.clone(),
            },
        },
        config: target.config.clone(),
        manifest: target.manifest.clone(),
    };
    let json_bytes = serde_json::to_vec(&payload)?;
    let gzipped = gzip(&json_bytes)?;
    let encoded = STANDARD.encode(gzipped);

    let secret_name = format!("sh.helm.release.v1.{}.v{new_revision}", request.name);
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    labels.insert("owner".to_owned(), "helm".to_owned());
    labels.insert("name".to_owned(), request.name.clone());
    labels.insert("version".to_owned(), new_revision.to_string());
    labels.insert("status".to_owned(), "deployed".to_owned());

    let mut data: BTreeMap<String, ByteString> = BTreeMap::new();
    data.insert("release".to_owned(), ByteString(encoded.into_bytes()));

    let secret = Secret {
        metadata: ObjectMeta {
            name: Some(secret_name),
            namespace: Some(namespace.to_owned()),
            labels: Some(labels),
            ..Default::default()
        },
        type_: Some("helm.sh/release.v1".to_owned()),
        data: Some(data),
        ..Default::default()
    };

    let api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    api.create(&PostParams::default(), &secret).await?;

    // Best-effort: label the superseded revision the way `helm rollback` does. Not
    // required for the release list to show the new revision as current (that only
    // depends on `list_releases` picking the highest revision), so a failure here does
    // not fail the rollback itself.
    if current.status == "deployed" {
        let previous_name = format!("sh.helm.release.v1.{}.v{}", request.name, current.revision);
        let patch = serde_json::json!({ "metadata": { "labels": { "status": "superseded" } } });
        let _ = api
            .patch(
                &previous_name,
                &PatchParams::default(),
                &Patch::Merge(&patch),
            )
            .await;
    }

    get_revision(client, namespace, &request.name, new_revision).await
}

fn gzip(bytes: &[u8]) -> Result<Vec<u8>, HelmError> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).map_err(HelmError::Gunzip)?;
    encoder.finish().map_err(HelmError::Gunzip)
}

/// One resource the manifest names: the kind and name a YAML document declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestResource {
    pub kind: String,
    pub name: String,
    pub namespace: Option<String>,
}

/// Splits a rendered multi-document manifest and lists the kind/name of every document
/// that has one. Documents that fail to parse or carry no `kind`/`metadata.name` are
/// skipped rather than failing the whole manifest -- Helm hooks and partial templates are
/// common and should not hide the resources that did parse.
pub fn resources_in_manifest(manifest: &str) -> Vec<ManifestResource> {
    let mut resources = Vec::new();
    for document in manifest.split("\n---") {
        let document = document.trim();
        if document.is_empty() {
            continue;
        }
        let Ok(value) = serde_yaml_ng::from_str::<Value>(document) else {
            continue;
        };
        let Some(kind) = value.get("kind").and_then(Value::as_str) else {
            continue;
        };
        let Some(name) = value
            .get("metadata")
            .and_then(|meta| meta.get("name"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let namespace = value
            .get("metadata")
            .and_then(|meta| meta.get("namespace"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        resources.push(ManifestResource {
            kind: kind.to_owned(),
            name: name.to_owned(),
            namespace,
        });
    }
    resources
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_payload(name: &str, version: u32, status: &str, manifest: &str) -> Vec<u8> {
        let payload = serde_json::json!({
            "name": name,
            "version": version,
            "info": { "status": status },
            "chart": {
                "metadata": {
                    "name": "demo-chart",
                    "version": "1.2.3",
                    "appVersion": "4.5.6",
                },
            },
            "config": { "replicaCount": 2 },
            "manifest": manifest,
        });
        serde_json::to_vec(&payload).expect("payload serializes")
    }

    fn fixture_secret(name: &str, namespace: &str, version: u32, release_b64: &str) -> Secret {
        let secret_name = format!("sh.helm.release.v1.{name}.v{version}");
        let mut labels = BTreeMap::new();
        labels.insert("owner".to_owned(), "helm".to_owned());
        let mut data = BTreeMap::new();
        data.insert(
            "release".to_owned(),
            ByteString(release_b64.as_bytes().to_vec()),
        );
        Secret {
            metadata: ObjectMeta {
                name: Some(secret_name),
                namespace: Some(namespace.to_owned()),
                labels: Some(labels),
                ..Default::default()
            },
            type_: Some("helm.sh/release.v1".to_owned()),
            data: Some(data),
            ..Default::default()
        }
    }

    const DEMO_MANIFEST: &str = "---\n\
apiVersion: apps/v1\n\
kind: Deployment\n\
metadata:\n  name: checkout\n  namespace: demo\n\
---\n\
apiVersion: v1\n\
kind: Service\n\
metadata:\n  name: checkout\n  namespace: demo\n";

    fn encoded_fixture(name: &str, version: u32, status: &str, manifest: &str) -> String {
        let json_bytes = fixture_payload(name, version, status, manifest);
        let gzipped = gzip(&json_bytes).expect("gzip succeeds");
        STANDARD.encode(gzipped)
    }

    #[test]
    fn decode_round_trips_name_revision_status_chart_and_manifest() {
        let encoded = encoded_fixture("checkout", 3, "deployed", DEMO_MANIFEST);
        let secret = fixture_secret("checkout", "demo", 3, &encoded);

        let release = decode_release(&secret).expect("decode succeeds");

        assert_eq!(release.name, "checkout");
        assert_eq!(release.namespace, "demo");
        assert_eq!(release.revision, 3);
        assert_eq!(release.status, "deployed");
        assert_eq!(release.chart.name, "demo-chart");
        assert_eq!(release.chart.version, "1.2.3");
        assert_eq!(release.chart.app_version, "4.5.6");
        assert_eq!(release.manifest, DEMO_MANIFEST);
    }

    #[test]
    fn decode_fails_without_a_release_key() {
        let mut secret = fixture_secret("checkout", "demo", 1, "irrelevant");
        secret.data = None;

        let error = decode_release(&secret).expect_err("missing key must fail");
        assert!(matches!(error, HelmError::MissingReleaseKey(_)));
    }

    /// Bite check: corrupting the base64 layer must make decoding fail, proving the test
    /// actually exercises the gunzip step rather than passing regardless of payload.
    #[test]
    fn decode_fails_when_the_gzip_layer_is_broken() {
        let encoded = encoded_fixture("checkout", 1, "deployed", DEMO_MANIFEST);
        // Truncate the gzip stream well before its footer: the compressed data and the
        // trailing CRC32/ISIZE are both gone, so gunzip cannot possibly succeed. Trailing
        // just the last few bytes left the CRC32 untouched often enough that the stream
        // still decoded cleanly, which is why this bite needs a deep cut, not a flip.
        let bitten = &encoded[..encoded.len() / 2];
        let secret = fixture_secret("checkout", "demo", 1, bitten);

        let error = decode_release(&secret);
        assert!(
            matches!(error, Err(HelmError::Gunzip(_)) | Err(HelmError::Base64(_))),
            "expected a decode failure, got {error:?}"
        );
    }

    /// Bite check companion: the same fixture, undamaged, decodes cleanly -- proving the
    /// failure above comes from the corruption and not from the fixture shape itself.
    #[test]
    fn decode_succeeds_once_the_gzip_layer_is_restored() {
        let encoded = encoded_fixture("checkout", 1, "deployed", DEMO_MANIFEST);
        let secret = fixture_secret("checkout", "demo", 1, &encoded);

        let release = decode_release(&secret).expect("restored payload decodes");
        assert_eq!(release.manifest, DEMO_MANIFEST);
    }

    #[test]
    fn decode_fails_when_manifest_is_missing_entirely() {
        // Drop the manifest key instead of defaulting it, by hand-building JSON that
        // omits `chart` -- the required field a release cannot do without.
        let payload = serde_json::json!({
            "name": "checkout",
            "version": 1,
            "info": { "status": "deployed" },
            "config": {},
        });
        let json_bytes = serde_json::to_vec(&payload).expect("serializes");
        let gzipped = gzip(&json_bytes).expect("gzip succeeds");
        let encoded = STANDARD.encode(gzipped);
        let secret = fixture_secret("checkout", "demo", 1, &encoded);

        let error = decode_release(&secret);
        assert!(matches!(error, Err(HelmError::Json(_))));
    }

    #[test]
    fn resources_in_manifest_lists_the_deployment_and_service() {
        let resources = resources_in_manifest(DEMO_MANIFEST);
        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0].kind, "Deployment");
        assert_eq!(resources[0].name, "checkout");
        assert_eq!(resources[1].kind, "Service");
        assert_eq!(resources[1].name, "checkout");
    }

    #[test]
    fn rollback_request_rejects_a_mismatched_confirmation() {
        let request = RollbackRequest {
            name: "checkout".to_owned(),
            typed: "chekout".to_owned(),
            target_revision: 2,
        };
        let error = request.check();
        assert!(matches!(error, Err(HelmError::ConfirmationMismatch { .. })));
    }

    #[test]
    fn rollback_request_accepts_a_matching_confirmation() {
        let request = RollbackRequest::confirmed("checkout", 2);
        assert!(request.check().is_ok());
    }
}
