//! Throwaway shell pods: create one, stream a terminal over chunked HTTP, reap it after a TTL.
//!
//! The console cannot exec a shell out of thin air, so this module makes the pod it needs: a
//! single container running `alpine/k8s`, a service account bound to `cluster-admin` unless the
//! deployment is restricted, and a TTL after which the janitor deletes it even if nobody came
//! back. The terminal itself rides [`PodExecSession`], the same exec transport the dock terminal
//! uses, and reaches the browser as a chunked HTTP body — the shell has no websocket feature, so
//! input arrives as separate POSTs into the live session instead.
//!
//! Every failure the caller can act on (bad image, image pull failure, unschedulable pod, expired
//! or unknown session) is an error line or a JSON refusal, never a stream that hangs.
//!
//! Trust boundary: every route here is wrapped by [`crate::shell_auth::gate`]. Each [`Caller`]
//! owns the shells it creates; stream, input, resize and delete refuse a caller that does not own
//! the session with 403, and at most [`MAX_SESSIONS`] live sessions may exist at once.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use k8s_openapi::api::core::v1::{
    ConfigMap, Container, Pod, PodSpec, ResourceRequirements, ServiceAccount,
};
use k8s_openapi::api::rbac::v1::{ClusterRoleBinding, RoleRef, Subject};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::jiff::Timestamp;
use kube::api::{Api, DeleteParams, ListParams, Patch, PatchParams, PostParams};
use kube::Client;
use openkite_engine::driver::{PodExecRequest, PodExecSession};
use openkite_engine::exec::ExecState;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, Mutex};

use crate::shell_auth::Caller;
use crate::Live;

/// Label every shell pod carries; the janitor and the delete-on-close path only ever touch pods
/// that have it, so a name that happens to start with the prefix is not enough.
pub const SHELL_LABEL: (&str, &str) = ("app", "openkite-shell");

/// Name prefix of a shell pod; the 32 lowercase hex characters after it are the session id.
pub const POD_PREFIX: &str = "openkite-shell-";

/// Annotation carrying the identity that created a shell pod.
pub const OWNER_ANNOTATION: &str = "openkite.dev/shell-owner";

/// How many shell sessions may be open at once.
pub const MAX_SESSIONS: usize = 4;

/// Service account a shell pod runs as.
pub const SERVICE_ACCOUNT: &str = "openkite-shell";

/// Cluster-scoped binding that gives that account its kubectl reach.
pub const CLUSTER_ADMIN_BINDING: &str = "openkite-shell-cluster-admin";

/// ConfigMap the console reads and writes settings through.
pub const SETTINGS_CONFIGMAP: &str = "openkite-shell-settings";

/// Pinned default: `latest` and untagged references are refused, so the default has to be pinned
/// too or the console would reject its own manifest.
pub const DEFAULT_IMAGE: &str = "alpine/k8s:1.31.13";

/// Default lifetime of one shell pod.
pub const DEFAULT_TTL_SECONDS: u64 = 3600;

/// Bounds a settings write may move the TTL between.
pub const MIN_TTL_SECONDS: u64 = 60;
pub const MAX_TTL_SECONDS: u64 = 86_400;

/// How long `POST /api/shell` waits for the pod to report Ready before it gives up and deletes it.
pub const READY_TIMEOUT: Duration = Duration::from_secs(90);

/// Poll interval while waiting for Ready, and while draining exec output.
const POLL: Duration = Duration::from_millis(20);

/// How often the janitor lists shell pods.
const JANITOR_INTERVAL: Duration = Duration::from_secs(60);

/// Output chunks buffered toward one HTTP stream before the pump waits for the client.
const STREAM_QUEUE: usize = 64;

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// What a shell pod is made of, and whether it gets cluster-admin.
///
/// Seeded from `OPENKITE_SHELL_IMAGE` / `_NAMESPACE` / `_ADMIN` / `_TTL`, then overlaid by the
/// `openkite-shell-settings` ConfigMap, so a running console can be retuned without a redeploy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellSettings {
    pub image: String,
    pub namespace: String,
    /// `false` is the restricted mode: the shell pod gets its service account but no
    /// ClusterRoleBinding, so it can only do what that account's namespaced RBAC allows.
    pub admin: bool,
    pub ttl_seconds: u64,
}

impl Default for ShellSettings {
    fn default() -> Self {
        Self {
            image: DEFAULT_IMAGE.to_owned(),
            namespace: "default".to_owned(),
            admin: true,
            ttl_seconds: DEFAULT_TTL_SECONDS,
        }
    }
}

impl ShellSettings {
    /// Settings as the environment seeds them, before any ConfigMap overlay.
    ///
    /// A bad image in the environment is not fatal to boot: the console keeps its pinned default
    /// and logs why, because refusing to start over one env var helps nobody.
    pub fn from_env() -> Self {
        let mut settings = Self::default();
        if let Some(image) = env_value("OPENKITE_SHELL_IMAGE") {
            match validate_image(&image) {
                Ok(()) => settings.image = image,
                Err(reason) => {
                    tracing::warn!(%image, %reason, "OPENKITE_SHELL_IMAGE ignored");
                }
            }
        }
        if let Some(namespace) = env_value("OPENKITE_SHELL_NAMESPACE") {
            settings.namespace = namespace;
        }
        if let Some(admin) = env_value("OPENKITE_SHELL_ADMIN") {
            settings.admin = matches!(
                admin.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(ttl) = env_value("OPENKITE_SHELL_TTL").and_then(|ttl| ttl.parse::<u64>().ok()) {
            settings.ttl_seconds = ttl.clamp(MIN_TTL_SECONDS, MAX_TTL_SECONDS);
        }
        settings
    }

    /// Applies a ConfigMap's data over these settings; unknown keys and unparsable values are
    /// ignored so one bad field does not lose the rest.
    #[must_use]
    pub fn with_overlay(mut self, data: &BTreeMap<String, String>) -> Self {
        if let Some(image) = data.get("image").map(String::as_str) {
            match validate_image(image) {
                Ok(()) => self.image = image.to_owned(),
                Err(reason) => tracing::warn!(%image, %reason, "settings ConfigMap image ignored"),
            }
        }
        if let Some(namespace) = data
            .get("namespace")
            .map(String::as_str)
            .map(str::trim)
            .filter(|namespace| !namespace.is_empty())
        {
            self.namespace = namespace.to_owned();
        }
        if let Some(admin) = data.get("admin") {
            self.admin = matches!(
                admin.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(ttl) = data
            .get("ttl_seconds")
            .and_then(|ttl| ttl.trim().parse::<u64>().ok())
        {
            self.ttl_seconds = ttl.clamp(MIN_TTL_SECONDS, MAX_TTL_SECONDS);
        }
        self
    }

    /// The ConfigMap `data` these settings are stored as.
    #[must_use]
    pub fn to_map(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("admin".to_owned(), self.admin.to_string()),
            ("image".to_owned(), self.image.clone()),
            ("namespace".to_owned(), self.namespace.clone()),
            ("ttl_seconds".to_owned(), self.ttl_seconds.to_string()),
        ])
    }

    /// The pod lifetime as a duration.
    #[must_use]
    pub fn ttl(&self) -> Duration {
        Duration::from_secs(self.ttl_seconds)
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Rejects an image reference that would resolve differently tomorrow.
///
/// Untagged references mean `latest`, and an explicit `latest` is the same thing said out loud;
/// both make a shell pod that silently changes under the console's feet. A digest is accepted as
/// the most specific pin there is.
pub fn validate_image(image: &str) -> Result<(), String> {
    let image = image.trim();
    if image.is_empty() {
        return Err("an image reference is required".to_owned());
    }
    if image.contains("@sha256:") {
        return Ok(());
    }
    // A colon before the last slash is a registry port, not a tag.
    let last = image.rsplit('/').next().unwrap_or(image);
    match last.rsplit_once(':') {
        Some((repository, tag)) if !repository.is_empty() && !tag.is_empty() => {
            if tag.eq_ignore_ascii_case("latest") {
                Err(format!(
                    "image {image} is pinned to `latest`; pin a tag or digest"
                ))
            } else {
                Ok(())
            }
        }
        _ => Err(format!(
            "image {image} has no tag; an untagged image resolves to `latest`"
        )),
    }
}

/// The namespace the settings ConfigMap lives in: the console's own namespace.
fn console_namespace(settings: &ShellSettings) -> String {
    env_value("OPENKITE_CONSOLE_NAMESPACE").unwrap_or_else(|| settings.namespace.clone())
}

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

/// A fresh session id: the pod name is the id, so a client only ever hands back one string.
///
/// The suffix is 128 bits from the OS CSPRNG, rendered as lowercase hex.
///
/// Fails only when the OS CSPRNG refuses to produce bytes; the caller turns that into a 503.
pub fn new_id() -> Result<String, ShellFailure> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0u8; 16];
    csprng()
        .fill(&mut bytes)
        .map_err(|_| ShellFailure::unavailable("the OS CSPRNG is unavailable"))?;
    let mut id = String::with_capacity(POD_PREFIX.len() + 32);
    id.push_str(POD_PREFIX);
    for byte in bytes {
        id.push(HEX[usize::from(byte >> 4)] as char);
        id.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    Ok(id)
}

/// One shared CSPRNG for id minting.
fn csprng() -> &'static SystemRandom {
    static RNG: OnceLock<SystemRandom> = OnceLock::new();
    RNG.get_or_init(SystemRandom::new)
}

/// Whether `id` is one this module minted: the prefix, then exactly 32 lowercase hex characters.
///
/// Checked before any cluster call so a path segment cannot address an unrelated pod.
#[must_use]
pub fn is_shell_id(id: &str) -> bool {
    id.strip_prefix(POD_PREFIX).is_some_and(|suffix| {
        suffix.len() == 32 && suffix.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
    })
}

/// The pod that backs one shell session.
///
/// `command` keeps the container alive so it can be exec'd into; the browser's terminal opens a
/// separate `sh` session over exec rather than owning this process.
#[must_use]
pub fn pod_manifest(settings: &ShellSettings, id: &str) -> Pod {
    Pod {
        metadata: ObjectMeta {
            name: Some(id.to_owned()),
            namespace: Some(settings.namespace.clone()),
            labels: Some(BTreeMap::from([(
                SHELL_LABEL.0.to_owned(),
                SHELL_LABEL.1.to_owned(),
            )])),
            ..Default::default()
        },
        spec: Some(PodSpec {
            containers: vec![Container {
                name: "shell".to_owned(),
                image: Some(settings.image.clone()),
                command: Some(vec![
                    "sh".to_owned(),
                    "-lc".to_owned(),
                    "while :; do sleep 3600; done".to_owned(),
                ]),
                stdin: Some(true),
                tty: Some(true),
                resources: Some(ResourceRequirements {
                    requests: Some(BTreeMap::from([
                        ("cpu".to_owned(), Quantity("50m".to_owned())),
                        ("memory".to_owned(), Quantity("64Mi".to_owned())),
                    ])),
                    limits: Some(BTreeMap::from([
                        ("cpu".to_owned(), Quantity("200m".to_owned())),
                        ("memory".to_owned(), Quantity("128Mi".to_owned())),
                    ])),
                    ..Default::default()
                }),
                ..Default::default()
            }],
            service_account_name: Some(SERVICE_ACCOUNT.to_owned()),
            // The shell exists to run `kubectl`, so the token has to be mounted; the pod is
            // short-lived and deleted on close, which is what keeps that acceptable.
            automount_service_account_token: Some(true),
            restart_policy: Some("Never".to_owned()),
            termination_grace_period_seconds: Some(0),
            enable_service_links: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The service account, plus the cluster-admin binding unless this deployment is restricted.
///
/// A restricted console still creates the account (the pod names it) but no binding: it inherits
/// nothing beyond what the cluster's default RBAC already grants a service account.
pub struct ShellRbac {
    pub service_account: ServiceAccount,
    pub binding: Option<ClusterRoleBinding>,
}

#[must_use]
pub fn rbac(settings: &ShellSettings) -> ShellRbac {
    let service_account = ServiceAccount {
        metadata: ObjectMeta {
            name: Some(SERVICE_ACCOUNT.to_owned()),
            namespace: Some(settings.namespace.clone()),
            ..Default::default()
        },
        ..Default::default()
    };
    let binding = settings.admin.then(|| ClusterRoleBinding {
        metadata: ObjectMeta {
            name: Some(CLUSTER_ADMIN_BINDING.to_owned()),
            ..Default::default()
        },
        role_ref: RoleRef {
            api_group: Some("rbac.authorization.k8s.io".to_owned()),
            kind: "ClusterRole".to_owned(),
            name: "cluster-admin".to_owned(),
        },
        subjects: Some(vec![Subject {
            kind: "ServiceAccount".to_owned(),
            name: SERVICE_ACCOUNT.to_owned(),
            namespace: Some(settings.namespace.clone()),
            ..Default::default()
        }]),
    });
    ShellRbac {
        service_account,
        binding,
    }
}

/// One RBAC step `ensure_rbac` has to perform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RbacAction {
    /// Make sure the shell service account exists.
    CreateServiceAccount,
    /// Admin mode: bind the account to cluster-admin.
    CreateClusterAdminBinding,
    /// Restricted mode: remove any cluster-admin binding left over from admin mode.
    DeleteClusterAdminBinding,
}

/// The RBAC steps for `settings`: admin mode grants cluster-admin, restricted mode revokes it.
#[must_use]
pub fn rbac_actions(settings: &ShellSettings) -> Vec<RbacAction> {
    if settings.admin {
        vec![
            RbacAction::CreateServiceAccount,
            RbacAction::CreateClusterAdminBinding,
        ]
    } else {
        vec![
            RbacAction::CreateServiceAccount,
            RbacAction::DeleteClusterAdminBinding,
        ]
    }
}

/// Whether this pod is one of ours, by label rather than by name.
#[must_use]
pub fn is_shell_pod(pod: &Pod) -> bool {
    let labelled = pod
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(SHELL_LABEL.0))
        .is_some_and(|value| value == SHELL_LABEL.1);
    let named = pod
        .metadata
        .name
        .as_deref()
        .is_some_and(|name| name.starts_with(POD_PREFIX));
    labelled && named
}

/// The shell pods that have outlived `ttl`, newest-first order irrelevant: the janitor's input.
///
/// Only labelled pods are considered and an unlabelled one never expires, so a foreign pod with a
/// similar name can never be reaped by this predicate.
#[must_use]
pub fn expired_pods(pods: &[Pod], ttl: Duration, now: Timestamp) -> Vec<String> {
    let ttl_nanos = ttl.as_nanos() as i128;
    pods.iter()
        .filter(|pod| is_shell_pod(pod))
        .filter(|pod| {
            let Some(created) = pod.metadata.creation_timestamp.as_ref() else {
                // A pod with no creation time has no age to judge; deleting it would be a guess.
                return false;
            };
            now.as_nanosecond() - created.0.as_nanosecond() > ttl_nanos
        })
        .filter_map(|pod| pod.metadata.name.clone())
        .collect()
}

/// The label selector every shell-pod list and delete goes through: `app=openkite-shell`.
#[must_use]
pub fn shell_selector() -> String {
    format!("{}={}", SHELL_LABEL.0, SHELL_LABEL.1)
}

/// What one janitor pass reaps, resolved from the settings loaded for that tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JanitorPass {
    pub namespace: String,
    pub ttl: Duration,
    pub selector: String,
}

/// Maps settings onto one janitor pass, so a namespace or TTL change takes effect next tick.
#[must_use]
pub fn janitor_pass(settings: &ShellSettings) -> JanitorPass {
    JanitorPass {
        namespace: settings.namespace.clone(),
        ttl: settings.ttl(),
        selector: shell_selector(),
    }
}

/// Deletes expired shell pods forever, once a minute, until the process exits.
///
/// Spawned once at boot by `main`/`serve`; settings are re-read from the ConfigMap every tick so
/// namespace and TTL changes apply without a restart. A failed list is logged and retried on the
/// next tick rather than ending the loop.
pub fn spawn_janitor(client: Client) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let (settings, _) = load_settings(&client, &ShellSettings::from_env()).await;
            let pass = janitor_pass(&settings);
            let api: Api<Pod> = Api::namespaced(client.clone(), &pass.namespace);
            match api
                .list(&ListParams::default().labels(&pass.selector))
                .await
            {
                Ok(pods) => {
                    for name in expired_pods(&pods.items, pass.ttl, Timestamp::now()) {
                        tracing::info!(
                            namespace = %pass.namespace,
                            %name,
                            "deleting an expired shell pod"
                        );
                        if let Err(error) = api.delete(&name, &DeleteParams::default()).await {
                            tracing::warn!(%name, %error, "expired shell pod not deleted");
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        namespace = %pass.namespace,
                        %error,
                        "shell janitor could not list pods"
                    )
                }
            }
            tokio::time::sleep(JANITOR_INTERVAL).await;
        }
    })
}

// ---------------------------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------------------------

/// One command the browser sends an open stream.
#[derive(Debug)]
enum ShellCommand {
    Input(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// A session table entry: either a reserved slot waiting for its stream or a live exec session,
/// addressable by pod id from the input/resize/delete routes.
struct ShellSession {
    /// Identity of the caller that created the shell.
    owner: String,
    /// `None` while the create is still making the pod; `Some` once the stream owns the exec.
    commands: Option<mpsc::Sender<ShellCommand>>,
}

/// Reserves a slot for a new shell in one critical section: check the cap and insert a pending
/// entry without dropping the lock, so concurrent creates cannot overshoot the cap. A pending
/// entry holds its slot until its stream opens, it is deleted, or a failed create releases it.
fn reserve_slot(
    table: &mut HashMap<String, ShellSession>,
    owner: &str,
) -> Result<String, ShellFailure> {
    if table.len() >= MAX_SESSIONS {
        return Err(ShellFailure::too_many(format!(
            "at most {MAX_SESSIONS} shell sessions may be open at once"
        )));
    }
    let id = new_id()?;
    table.insert(
        id.clone(),
        ShellSession {
            owner: owner.to_owned(),
            commands: None,
        },
    );
    Ok(id)
}

/// Process-wide session table. Keyed by pod id, which is also the name the client holds.
fn sessions() -> &'static Mutex<HashMap<String, ShellSession>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, ShellSession>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

/// A refusal: HTTP status plus the `{ok:false,error}` body every route in this module shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellFailure {
    pub status: StatusCode,
    pub message: String,
}

impl ShellFailure {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    fn too_many(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: message.into(),
        }
    }

    fn refused(self) -> Response<Body> {
        (
            self.status,
            Json(ShellRefusal {
                ok: false,
                error: self.message,
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Serialize)]
struct ShellRefusal {
    ok: bool,
    error: String,
}

/// What `POST /api/shell` answers with.
#[derive(Debug, Serialize)]
pub struct ShellCreated {
    pub ok: bool,
    pub id: String,
    pub namespace: String,
    pub image: String,
    pub ttl_seconds: u64,
    pub admin: bool,
}

/// `GET`/`POST /api/settings` body: the settings plus where they came from.
#[derive(Debug, Serialize)]
pub struct SettingsReply {
    pub ok: bool,
    pub settings: ShellSettings,
    /// `configmap` when the stored ConfigMap supplied them, `env` when nothing was stored.
    pub source: &'static str,
}

/// Fields a settings write may change; absent fields keep their stored value.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SettingsPatch {
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
    #[serde(default)]
    pub admin: Option<bool>,
    #[serde(default)]
    pub ttl_seconds: Option<u64>,
}

impl SettingsPatch {
    /// Applies this patch over `base`, refusing what the cluster would refuse anyway.
    fn apply(self, base: &ShellSettings) -> Result<ShellSettings, ShellFailure> {
        let mut settings = base.clone();
        if let Some(image) = self.image {
            validate_image(&image).map_err(ShellFailure::bad_request)?;
            settings.image = image.trim().to_owned();
        }
        if let Some(namespace) = self.namespace {
            let namespace = namespace.trim().to_owned();
            if namespace.is_empty() {
                return Err(ShellFailure::bad_request("a shell namespace is required"));
            }
            settings.namespace = namespace;
        }
        if let Some(admin) = self.admin {
            settings.admin = admin;
        }
        if let Some(ttl) = self.ttl_seconds {
            if !(MIN_TTL_SECONDS..=MAX_TTL_SECONDS).contains(&ttl) {
                return Err(ShellFailure::bad_request(format!(
                    "ttl_seconds must be between {MIN_TTL_SECONDS} and {MAX_TTL_SECONDS}"
                )));
            }
            settings.ttl_seconds = ttl;
        }
        Ok(settings)
    }
}

fn client_or_refuse(live: &Live) -> Result<Client, ShellFailure> {
    live.client()
        .ok_or_else(|| ShellFailure::unavailable("no cluster connection"))
}

/// Settings from the environment, overlaid by the stored ConfigMap when one exists.
async fn load_settings(client: &Client, settings: &ShellSettings) -> (ShellSettings, &'static str) {
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), &console_namespace(settings));
    match api.get_opt(SETTINGS_CONFIGMAP).await {
        Ok(Some(config_map)) => {
            let data = config_map.data.unwrap_or_default();
            (settings.clone().with_overlay(&data), "configmap")
        }
        Ok(None) => (settings.clone(), "env"),
        Err(error) => {
            // Unreadable settings are not a reason to refuse a shell; the env seed is the fallback.
            tracing::warn!(%error, "shell settings ConfigMap unreadable; using environment");
            (settings.clone(), "env")
        }
    }
}

/// `POST /api/shell`: create the RBAC, create the pod, wait for Ready, hand back its id.
pub async fn create(
    State(live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
) -> Response<Body> {
    match create_inner(&live, &caller, sessions()).await {
        Ok(created) => Json(created).into_response(),
        Err(failure) => failure.refused(),
    }
}

async fn create_inner(
    live: &Live,
    caller: &Caller,
    table: &Mutex<HashMap<String, ShellSession>>,
) -> Result<ShellCreated, ShellFailure> {
    // The cap check and the reservation share one lock, so N concurrent creates cannot overshoot.
    let id = {
        let mut table = table.lock().await;
        reserve_slot(&mut table, caller.identity())?
    };
    let client = match client_or_refuse(live) {
        Ok(client) => client,
        Err(failure) => {
            table.lock().await.remove(&id);
            return Err(failure);
        }
    };
    let (settings, _) = load_settings(&client, &ShellSettings::from_env()).await;

    if let Err(failure) = ensure_rbac(&client, &settings).await {
        table.lock().await.remove(&id);
        return Err(failure);
    }

    let mut pod = pod_manifest(&settings, &id);
    pod.metadata
        .annotations
        .get_or_insert_with(BTreeMap::new)
        .insert(OWNER_ANNOTATION.to_owned(), caller.identity().to_owned());
    let api: Api<Pod> = Api::namespaced(client.clone(), &settings.namespace);
    if let Err(error) = api.create(&PostParams::default(), &pod).await {
        table.lock().await.remove(&id);
        return Err(ShellFailure::unavailable(format!(
            "could not create shell pod in {}: {error}",
            settings.namespace
        )));
    }

    if let Err(failure) = wait_ready(&api, &id).await {
        // A pod that never became Ready is garbage; do not leave it behind for the janitor.
        let _ = api.delete(&id, &DeleteParams::default()).await;
        table.lock().await.remove(&id);
        return Err(failure);
    }

    Ok(ShellCreated {
        ok: true,
        id,
        namespace: settings.namespace,
        image: settings.image,
        ttl_seconds: settings.ttl_seconds,
        admin: settings.admin,
    })
}

/// Applies [`rbac_actions`] to the cluster: the service account is created (tolerating 409),
/// admin mode creates the cluster-admin binding (tolerating 409), restricted mode deletes the
/// binding (tolerating 404), so switching admin off actually revokes cluster-admin.
async fn ensure_rbac(client: &Client, settings: &ShellSettings) -> Result<(), ShellFailure> {
    let rbac = rbac(settings);
    for action in rbac_actions(settings) {
        match action {
            RbacAction::CreateServiceAccount => {
                let accounts: Api<ServiceAccount> =
                    Api::namespaced(client.clone(), &settings.namespace);
                match accounts
                    .create(&PostParams::default(), &rbac.service_account)
                    .await
                {
                    Ok(_) => {}
                    Err(kube::Error::Api(error)) if error.code == 409 => {}
                    Err(error) => {
                        return Err(ShellFailure::unavailable(format!(
                            "could not create the {SERVICE_ACCOUNT} service account: {error}"
                        )))
                    }
                }
            }
            RbacAction::CreateClusterAdminBinding => {
                let Some(binding) = rbac.binding.as_ref() else {
                    continue;
                };
                let bindings: Api<ClusterRoleBinding> = Api::all(client.clone());
                match bindings.create(&PostParams::default(), binding).await {
                    Ok(_) => {}
                    Err(kube::Error::Api(error)) if error.code == 409 => {}
                    Err(error) => {
                        return Err(ShellFailure::unavailable(format!(
                            "could not bind {SERVICE_ACCOUNT} to cluster-admin: {error}; \
                             set OPENKITE_SHELL_ADMIN=false for restricted mode"
                        )))
                    }
                }
            }
            RbacAction::DeleteClusterAdminBinding => {
                let bindings: Api<ClusterRoleBinding> = Api::all(client.clone());
                match bindings
                    .delete(CLUSTER_ADMIN_BINDING, &DeleteParams::default())
                    .await
                {
                    Ok(_) => {}
                    Err(kube::Error::Api(error)) if error.code == 404 => {}
                    Err(error) => {
                        return Err(ShellFailure::unavailable(format!(
                            "could not remove the {CLUSTER_ADMIN_BINDING} cluster-admin binding: \
                             {error}"
                        )))
                    }
                }
            }
        }
    }
    Ok(())
}

/// Polls the pod until it reports Ready, or reports why it never will.
///
/// The reasons worth surfacing early — a rejected image name, a pull failure, an unschedulable
/// pod — are checked on every poll so the caller gets a sentence instead of a ninety-second wait.
async fn wait_ready(api: &Api<Pod>, id: &str) -> Result<(), ShellFailure> {
    let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
    loop {
        let pod = match api.get_opt(id).await {
            Ok(Some(pod)) => pod,
            Ok(None) => {
                return Err(ShellFailure::conflict(format!(
                    "shell pod {id} disappeared while it was starting"
                )))
            }
            Err(error) => {
                return Err(ShellFailure::unavailable(format!(
                    "could not read shell pod {id}: {error}"
                )))
            }
        };
        if let Some(reason) = not_ready_reason(&pod) {
            return Err(ShellFailure::unavailable(format!(
                "shell pod {id} cannot start: {reason}"
            )));
        }
        if is_ready(&pod) {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(ShellFailure::unavailable(format!(
                "shell pod {id} was not ready after {}s",
                READY_TIMEOUT.as_secs()
            )));
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Whether the pod's Ready condition is true.
#[must_use]
pub fn is_ready(pod: &Pod) -> bool {
    pod.status
        .as_ref()
        .and_then(|status| status.conditions.as_ref())
        .is_some_and(|conditions| {
            conditions
                .iter()
                .any(|condition| condition.type_ == "Ready" && condition.status == "True")
        })
}

/// The terminal reason a pod will never become Ready, if the status already carries one.
#[must_use]
pub fn not_ready_reason(pod: &Pod) -> Option<String> {
    let status = pod.status.as_ref()?;
    if status.phase.as_deref() == Some("Failed") {
        return Some(
            status
                .reason
                .clone()
                .or_else(|| status.message.clone())
                .unwrap_or_else(|| "the pod failed".to_owned()),
        );
    }
    if let Some(conditions) = status.conditions.as_ref() {
        for condition in conditions {
            let blocked = condition.status == "False"
                && matches!(condition.type_.as_str(), "PodScheduled" | "Initialized");
            if blocked {
                let reason = condition
                    .reason
                    .clone()
                    .unwrap_or_else(|| condition.type_.clone());
                let message = condition
                    .message
                    .clone()
                    .map(|message| format!(": {message}"))
                    .unwrap_or_default();
                return Some(format!("{reason}{message}"));
            }
        }
    }
    if let Some(statuses) = status.container_statuses.as_ref() {
        for container in statuses {
            let waiting = container
                .state
                .as_ref()
                .and_then(|state| state.waiting.as_ref());
            if let Some(waiting) = waiting {
                let reason = waiting.reason.as_deref().unwrap_or_default();
                if matches!(
                    reason,
                    "ErrImagePull"
                        | "ImagePullBackOff"
                        | "InvalidImageName"
                        | "CreateContainerError"
                ) {
                    let message = waiting
                        .message
                        .clone()
                        .map(|message| format!(": {message}"))
                        .unwrap_or_default();
                    return Some(format!("{reason}{message}"));
                }
            }
        }
    }
    None
}

/// `GET /api/shell/{id}/stream`: the exec session as a chunked body.
///
/// The body ends when the remote shell exits, the client disconnects, or `DELETE` closes the
/// session; every ending deletes the pod.
pub async fn stream(
    State(live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Response<Body> {
    match stream_inner(&live, &caller, &id).await {
        Ok(body) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "no-store"),
                // Proxies that buffer would turn a live terminal into one late dump.
                (header::HeaderName::from_static("x-accel-buffering"), "no"),
            ],
            body,
        )
            .into_response(),
        Err(failure) => failure.refused(),
    }
}

async fn stream_inner(live: &Live, caller: &Caller, id: &str) -> Result<Body, ShellFailure> {
    if !is_shell_id(id) {
        return Err(ShellFailure::bad_request(format!("{id} is not a shell id")));
    }
    let client = client_or_refuse(live)?;
    let (settings, _) = load_settings(&client, &ShellSettings::from_env()).await;

    let api: Api<Pod> = Api::namespaced(client.clone(), &settings.namespace);
    let pod = match api.get_opt(id).await {
        Ok(Some(pod)) if is_shell_pod(&pod) => pod,
        Ok(Some(_)) => {
            return Err(ShellFailure::not_found(format!(
                "no shell pod {id} in {}",
                settings.namespace
            )))
        }
        Ok(None) => {
            return Err(ShellFailure::not_found(format!(
                "no shell pod {id} in {}",
                settings.namespace
            )))
        }
        Err(error) => {
            return Err(ShellFailure::unavailable(format!(
                "could not read shell pod {id}: {error}"
            )))
        }
    };
    let owner = pod
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(OWNER_ANNOTATION))
        .map(String::as_str);
    if owner != Some(caller.identity()) {
        return Err(ShellFailure::forbidden(format!(
            "shell {id} belongs to another caller"
        )));
    }
    if !is_ready(&pod) {
        return Err(ShellFailure::conflict(format!(
            "shell pod {id} is not ready yet"
        )));
    }

    {
        let table = sessions().lock().await;
        if let Some(session) = table.get(id) {
            if session.owner != caller.identity() {
                return Err(ShellFailure::forbidden(format!(
                    "shell {id} belongs to another caller"
                )));
            }
            if session.commands.is_some() {
                return Err(ShellFailure::conflict(format!(
                    "shell {id} already has an open stream"
                )));
            }
        }
    }

    // A tty session multiplexes both streams onto stdout, which is what a terminal wants, and
    // hands back a resize channel.
    let request = PodExecRequest::new(
        settings.namespace.clone(),
        id.to_owned(),
        ["sh", "-lc", "exec sh"],
    )
    .tty(true);
    let session = PodExecSession::open(client.clone(), request)
        .await
        .map_err(|error| ShellFailure::unavailable(format!("exec into {id} failed: {error}")))?;

    let (out_tx, out_rx) = mpsc::channel::<Bytes>(STREAM_QUEUE);
    let (command_tx, command_rx) = mpsc::channel::<ShellCommand>(STREAM_QUEUE);
    let mut table = sessions().lock().await;
    let refused = match table.get_mut(id) {
        Some(existing) if existing.owner != caller.identity() => Some(Err(
            ShellFailure::forbidden(format!("shell {id} belongs to another caller")),
        )),
        Some(existing) if existing.commands.is_some() => Some(Err(ShellFailure::conflict(
            format!("shell {id} already has an open stream"),
        ))),
        Some(existing) => {
            existing.commands = Some(command_tx);
            None
        }
        None => {
            table.insert(
                id.to_owned(),
                ShellSession {
                    owner: caller.identity().to_owned(),
                    commands: Some(command_tx),
                },
            );
            None
        }
    };
    drop(table);
    if let Some(result) = refused {
        session.close();
        return result;
    }
    tokio::spawn(drive(
        session,
        command_rx,
        out_tx,
        client,
        settings.namespace.clone(),
        id.to_owned(),
    ));

    let stream = futures_util::stream::unfold(out_rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<Bytes, std::io::Error>(chunk), rx))
    });
    Ok(Body::from_stream(stream))
}

/// Owns the exec session: forwards its output to the HTTP stream and its input from the POSTs.
///
/// Whatever ends the loop — a closed shell, a dropped client, `DELETE` — the pod is deleted
/// before the session is dropped, so no pod outlives its terminal.
async fn drive(
    mut session: PodExecSession,
    mut commands: mpsc::Receiver<ShellCommand>,
    out: mpsc::Sender<Bytes>,
    client: Client,
    namespace: String,
    id: String,
) {
    loop {
        let mut forwarded = true;
        let sink = session.stdout().sink().clone();
        while let Some(frame) = sink.pop().await {
            if out.send(Bytes::from(frame.bytes)).await.is_err() {
                // The browser went away: there is nobody left to send output to.
                forwarded = false;
                break;
            }
        }
        if !forwarded {
            break;
        }
        let output_closed = session.stdout().state() == ExecState::Closed;
        let error_closed = session
            .stderr()
            .is_none_or(|stderr| stderr.state() == ExecState::Closed);
        if output_closed && error_closed {
            break;
        }
        match tokio::time::timeout(POLL, commands.recv()).await {
            Ok(Some(ShellCommand::Input(bytes))) => {
                if session.write_stdin(&bytes).await.is_err() {
                    break;
                }
            }
            Ok(Some(ShellCommand::Resize(width, height))) => {
                if session.resize(width, height).await.is_err() {
                    break;
                }
            }
            Ok(Some(ShellCommand::Close) | None) => break,
            Err(_) => {}
        }
    }

    session.close();
    delete_pod(&client, &namespace, &id).await;
    sessions().lock().await.remove(&id);
}

/// The bytes one input call carries.
#[derive(Debug, Deserialize)]
pub struct ShellInput {
    #[serde(default)]
    pub data: String,
}

/// `POST /api/shell/{id}/input`: types into the open session.
pub async fn input(
    State(_live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    let call: ShellInput = match serde_json::from_slice(&body) {
        Ok(call) => call,
        Err(error) => {
            return ShellFailure::bad_request(format!("invalid shell input: {error}")).refused()
        }
    };
    if call.data.is_empty() {
        return ShellFailure::bad_request("shell input is empty").refused();
    }
    let commands = match session_commands(&id, &caller).await {
        Ok(commands) => commands,
        Err(failure) => return failure.refused(),
    };
    match commands
        .send(ShellCommand::Input(call.data.into_bytes()))
        .await
    {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(_) => ShellFailure::conflict(format!("shell {id} is closed")).refused(),
    }
}

/// Terminal size for one resize call.
#[derive(Debug, Deserialize)]
pub struct ShellResize {
    pub cols: u16,
    pub rows: u16,
}

/// `POST /api/shell/{id}/resize`: tells the remote pty how big the pane is.
pub async fn resize(
    State(_live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response<Body> {
    let call: ShellResize = match serde_json::from_slice(&body) {
        Ok(call) => call,
        Err(error) => {
            return ShellFailure::bad_request(format!("invalid shell resize: {error}")).refused()
        }
    };
    if call.cols == 0 || call.rows == 0 || call.cols > 1000 || call.rows > 1000 {
        return ShellFailure::bad_request("a resize needs a sane cols/rows pair").refused();
    }
    let commands = match session_commands(&id, &caller).await {
        Ok(commands) => commands,
        Err(failure) => return failure.refused(),
    };
    match commands
        .send(ShellCommand::Resize(call.cols, call.rows))
        .await
    {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(_) => ShellFailure::conflict(format!("shell {id} is closed")).refused(),
    }
}

/// `DELETE /api/shell/{id}`: ends the session and deletes the pod now, not at the TTL.
pub async fn delete(
    State(live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
    Path(id): Path<String>,
) -> Response<Body> {
    if !is_shell_id(&id) {
        return ShellFailure::bad_request(format!("{id} is not a shell id")).refused();
    }
    {
        let table = sessions().lock().await;
        if let Some(session) = table.get(&id) {
            if session.owner != caller.identity() {
                return ShellFailure::forbidden(format!("shell {id} belongs to another caller"))
                    .refused();
            }
        }
    }
    let client = match client_or_refuse(&live) {
        Ok(client) => client,
        Err(failure) => return failure.refused(),
    };
    let (settings, _) = load_settings(&client, &ShellSettings::from_env()).await;
    // A pod whose stream was never opened (or already ended) is not in the table, so the pod's
    // own annotation is the ownership record that decides whether this caller may delete it.
    let api: Api<Pod> = Api::namespaced(client.clone(), &settings.namespace);
    match api.get_opt(&id).await {
        Ok(Some(pod)) if is_shell_pod(&pod) => {
            let owner = pod
                .metadata
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.get(OWNER_ANNOTATION))
                .map(String::as_str);
            if owner != Some(caller.identity()) {
                return ShellFailure::forbidden(format!("shell {id} belongs to another caller"))
                    .refused();
            }
        }
        Ok(_) => {}
        Err(error) => {
            return ShellFailure::unavailable(format!("could not read shell pod {id}: {error}"))
                .refused();
        }
    }

    // Closing the session lets the driver delete the pod; the direct delete covers a session that
    // is already gone (a stream that ended but whose janitor pass has not run yet).
    let closed = sessions()
        .lock()
        .await
        .remove(&id)
        .and_then(|session| session.commands)
        .is_some_and(|commands| commands.try_send(ShellCommand::Close).is_ok());
    delete_pod(&client, &settings.namespace, &id).await;
    Json(serde_json::json!({ "ok": true, "closed_stream": closed })).into_response()
}

async fn session_commands(
    id: &str,
    caller: &Caller,
) -> Result<mpsc::Sender<ShellCommand>, ShellFailure> {
    if !is_shell_id(id) {
        return Err(ShellFailure::bad_request(format!("{id} is not a shell id")));
    }
    let table = sessions().lock().await;
    let session = table.get(id).ok_or_else(|| {
        ShellFailure::not_found(format!(
            "shell {id} has no open stream; open /api/shell/{id}/stream first"
        ))
    })?;
    if session.owner != caller.identity() {
        return Err(ShellFailure::forbidden(format!(
            "shell {id} belongs to another caller"
        )));
    }
    let commands = session.commands.as_ref().ok_or_else(|| {
        ShellFailure::conflict(format!(
            "shell {id} has no open stream; open /api/shell/{id}/stream first"
        ))
    })?;
    Ok(commands.clone())
}

async fn delete_pod(client: &Client, namespace: &str, id: &str) {
    let api: Api<Pod> = Api::namespaced(client.clone(), namespace);
    // Only ever delete a pod the janitor's selector also owns: a name that matches but lacks
    // the shell label is somebody else's pod and is left alone.
    let pods = match api
        .list(&ListParams::default().labels(&shell_selector()))
        .await
    {
        Ok(list) => list.items,
        Err(error) => {
            tracing::warn!(%id, %error, "shell pod not deleted");
            return;
        }
    };
    if !owns_shell_pod(&pods, id) {
        tracing::warn!(%id, %namespace, "refusing to delete a pod that is not a shell pod");
        return;
    }
    match api.delete(id, &DeleteParams::default()).await {
        Ok(_) => {}
        Err(kube::Error::Api(error)) if error.code == 404 => {}
        Err(error) => tracing::warn!(%id, %error, "shell pod not deleted"),
    }
}

/// Whether the listed pods include `id` as a pod this module owns.
fn owns_shell_pod(pods: &[Pod], id: &str) -> bool {
    pods.iter()
        .any(|pod| pod.metadata.name.as_deref() == Some(id) && is_shell_pod(pod))
}

// ---------------------------------------------------------------------------------------------
// Settings routes
// ---------------------------------------------------------------------------------------------

/// `GET /api/settings`: what a new shell would be made of, and where that came from.
pub async fn settings(
    State(live): State<Arc<Live>>,
    Extension(_caller): Extension<Caller>,
) -> Response<Body> {
    let seed = ShellSettings::from_env();
    let (settings, source) = match live.client() {
        Some(client) => load_settings(&client, &seed).await,
        None => (seed, "env"),
    };
    Json(SettingsReply {
        ok: true,
        settings,
        source,
    })
    .into_response()
}

/// `POST /api/settings`: validates, stores the merged settings in the ConfigMap, returns them.
pub async fn save_settings(
    State(live): State<Arc<Live>>,
    Extension(_caller): Extension<Caller>,
    body: Bytes,
) -> Response<Body> {
    let patch: SettingsPatch = match serde_json::from_slice(&body) {
        Ok(patch) => patch,
        Err(error) => {
            return ShellFailure::bad_request(format!("invalid settings: {error}")).refused()
        }
    };
    let client = match client_or_refuse(&live) {
        Ok(client) => client,
        Err(failure) => return failure.refused(),
    };
    let seed = ShellSettings::from_env();
    let (current, _) = load_settings(&client, &seed).await;
    let settings = match patch.apply(&current) {
        Ok(settings) => settings,
        Err(failure) => return failure.refused(),
    };
    if let Err(failure) = store_settings(&client, &settings).await {
        return failure.refused();
    }
    Json(SettingsReply {
        ok: true,
        settings,
        source: "configmap",
    })
    .into_response()
}

/// Writes the settings ConfigMap, creating it the first time.
async fn store_settings(client: &Client, settings: &ShellSettings) -> Result<(), ShellFailure> {
    let config_map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(SETTINGS_CONFIGMAP.to_owned()),
            namespace: Some(console_namespace(settings)),
            ..Default::default()
        },
        data: Some(settings.to_map()),
        ..Default::default()
    };
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), &console_namespace(settings));
    match api.create(&PostParams::default(), &config_map).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(error)) if error.code == 409 => api
            .patch(
                SETTINGS_CONFIGMAP,
                &PatchParams::default(),
                &Patch::Merge(&config_map),
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                ShellFailure::unavailable(format!("settings ConfigMap not updated: {error}"))
            }),
        Err(error) => Err(ShellFailure::unavailable(format!(
            "settings ConfigMap not created: {error}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;

    fn make_settings() -> ShellSettings {
        ShellSettings {
            image: DEFAULT_IMAGE.to_owned(),
            namespace: "openkite-shells".to_owned(),
            admin: true,
            ttl_seconds: DEFAULT_TTL_SECONDS,
        }
    }

    fn pod(name: &str, label: Option<&str>, age_seconds: i64, now: Timestamp) -> Pod {
        Pod {
            metadata: ObjectMeta {
                name: Some(name.to_owned()),
                creation_timestamp: Some(Time(
                    Timestamp::from_second(now.as_second() - age_seconds).expect("timestamp"),
                )),
                labels: label.map(|value| BTreeMap::from([("app".to_owned(), value.to_owned())])),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn the_pod_spec_is_a_pinned_throwaway_kubectl_box() {
        let pod = pod_manifest(&make_settings(), "openkite-shell-0a1b2c3d");
        assert_eq!(
            pod.metadata.name.as_deref(),
            Some("openkite-shell-0a1b2c3d")
        );
        assert_eq!(pod.metadata.namespace.as_deref(), Some("openkite-shells"));
        assert_eq!(
            pod.metadata
                .labels
                .as_ref()
                .and_then(|labels| labels.get("app"))
                .map(String::as_str),
            Some("openkite-shell")
        );

        let spec = pod.spec.expect("a pod without a spec is not a pod");
        assert_eq!(spec.service_account_name.as_deref(), Some(SERVICE_ACCOUNT));
        assert_eq!(spec.automount_service_account_token, Some(true));
        assert_eq!(spec.restart_policy.as_deref(), Some("Never"));
        assert_eq!(spec.termination_grace_period_seconds, Some(0));
        assert_eq!(spec.enable_service_links, Some(false));

        let container = spec.containers.first().expect("one container");
        assert_eq!(container.image.as_deref(), Some(DEFAULT_IMAGE));
        assert_eq!(container.stdin, Some(true));
        assert_eq!(container.tty, Some(true));
        assert_eq!(
            container.command.as_deref(),
            Some(
                ["sh", "-lc", "while :; do sleep 3600; done"]
                    .map(str::to_owned)
                    .as_slice()
            )
        );
    }

    #[test]
    fn the_pod_asks_for_bounded_resources() {
        let pod = pod_manifest(&make_settings(), "openkite-shell-0a1b2c3d");
        let spec = pod.spec.expect("a pod without a spec is not a pod");
        let container = spec.containers.first().expect("one container");
        let resources = container.resources.as_ref().expect("resources are set");
        let requests = resources.requests.as_ref().expect("requests are set");
        assert_eq!(requests.get("cpu").map(|q| q.0.as_str()), Some("50m"));
        assert_eq!(requests.get("memory").map(|q| q.0.as_str()), Some("64Mi"));
        let limits = resources.limits.as_ref().expect("limits are set");
        assert_eq!(limits.get("cpu").map(|q| q.0.as_str()), Some("200m"));
        assert_eq!(limits.get("memory").map(|q| q.0.as_str()), Some("128Mi"));
    }

    #[test]
    fn the_selector_and_janitor_pass_follow_the_settings() {
        assert_eq!(shell_selector(), "app=openkite-shell");
        let changed = SettingsPatch {
            namespace: Some("elsewhere".to_owned()),
            ttl_seconds: Some(900),
            ..Default::default()
        }
        .apply(&make_settings())
        .expect("a valid patch");
        let pass = janitor_pass(&changed);
        assert_eq!(pass.namespace, "elsewhere");
        assert_eq!(pass.ttl, Duration::from_secs(900));
        assert_eq!(pass.selector, "app=openkite-shell");
    }

    #[test]
    fn delete_pod_only_owns_labelled_shell_pods() {
        let now = Timestamp::now();
        let pods = vec![
            pod("openkite-shell-aaaaaaaa", Some("openkite-shell"), 0, now),
            pod("openkite-shell-bbbbbbbb", Some("other-app"), 0, now),
            pod("openkite-shell-cccccccc", None, 0, now),
            pod("payments-api-0", Some("openkite-shell"), 0, now),
        ];
        assert!(owns_shell_pod(&pods, "openkite-shell-aaaaaaaa"));
        assert!(!owns_shell_pod(&pods, "openkite-shell-bbbbbbbb"));
        assert!(!owns_shell_pod(&pods, "openkite-shell-cccccccc"));
        assert!(!owns_shell_pod(&pods, "payments-api-0"));
    }

    #[test]
    fn admin_settings_bind_the_service_account_to_cluster_admin() {
        let rbac = rbac(&make_settings());
        assert_eq!(
            rbac.service_account.metadata.name.as_deref(),
            Some(SERVICE_ACCOUNT)
        );
        let binding = rbac.binding.expect("admin mode binds cluster-admin");
        assert_eq!(binding.role_ref.name, "cluster-admin");
        assert_eq!(binding.role_ref.kind, "ClusterRole");
        let subject = binding
            .subjects
            .as_ref()
            .and_then(|subjects| subjects.first())
            .expect("one subject");
        assert_eq!(subject.kind, "ServiceAccount");
        assert_eq!(subject.name, SERVICE_ACCOUNT);
        assert_eq!(subject.namespace.as_deref(), Some("openkite-shells"));
    }

    #[test]
    fn restricted_mode_creates_the_account_and_omits_the_binding() {
        let restricted = ShellSettings {
            admin: false,
            ..make_settings()
        };
        let rbac = rbac(&restricted);
        assert!(
            rbac.binding.is_none(),
            "restricted mode must not create a ClusterRoleBinding"
        );
        assert_eq!(
            rbac.service_account.metadata.name.as_deref(),
            Some(SERVICE_ACCOUNT),
            "the pod still names the account, so it still has to exist"
        );
    }

    #[test]
    fn the_janitor_reaps_only_owned_pods_that_outlived_the_ttl() {
        let now = Timestamp::now();
        let ttl = Duration::from_secs(600);
        let pods = vec![
            pod("openkite-shell-aaaaaaaa", Some("openkite-shell"), 900, now),
            pod("openkite-shell-bbbbbbbb", Some("openkite-shell"), 60, now),
            pod("openkite-shell-cccccccc", Some("other-app"), 900, now),
            pod("openkite-shell-dddddddd", None, 900, now),
            pod("payments-api-0", Some("openkite-shell"), 900, now),
        ];
        assert_eq!(
            expired_pods(&pods, ttl, now),
            vec!["openkite-shell-aaaaaaaa".to_owned()]
        );
    }

    #[test]
    fn settings_round_trip_through_the_configmap_map() {
        let settings = make_settings();
        assert_eq!(
            ShellSettings::default().with_overlay(&settings.to_map()),
            settings
        );
        let seeded = ShellSettings::default();
        assert_eq!(seeded.clone().with_overlay(&BTreeMap::new()), seeded);
    }

    #[test]
    fn settings_env_seed_survives_a_bad_overlay_field() {
        let data = BTreeMap::from([
            ("image".to_owned(), "nginx:latest".to_owned()),
            ("ttl_seconds".to_owned(), "not-a-number".to_owned()),
            ("namespace".to_owned(), "  shells  ".to_owned()),
        ]);
        let merged = ShellSettings::default().with_overlay(&data);
        assert_eq!(merged.image, DEFAULT_IMAGE, "latest is refused");
        assert_eq!(merged.ttl_seconds, DEFAULT_TTL_SECONDS);
        assert_eq!(merged.namespace, "shells");
    }

    #[test]
    fn an_unpinned_image_is_refused_and_a_pinned_one_accepted() {
        assert!(validate_image(DEFAULT_IMAGE).is_ok());
        assert!(validate_image("registry.example:5000/tools/kubectl:1.31").is_ok());
        assert!(validate_image("alpine@sha256:0123abcd").is_ok());
        assert!(validate_image("nginx").is_err(), "untagged means latest");
        assert!(validate_image("registry.example:5000/nginx").is_err());
        assert!(validate_image("nginx:latest").is_err());
        assert!(validate_image("").is_err());
    }

    #[test]
    fn a_settings_patch_refuses_what_the_cluster_would() {
        let base = make_settings();
        let latest = SettingsPatch {
            image: Some("nginx:latest".to_owned()),
            ..Default::default()
        };
        assert!(latest.apply(&base).is_err());

        let short_ttl = SettingsPatch {
            ttl_seconds: Some(5),
            ..Default::default()
        };
        assert!(short_ttl.apply(&base).is_err());

        let empty_namespace = SettingsPatch {
            namespace: Some("   ".to_owned()),
            ..Default::default()
        };
        assert!(empty_namespace.apply(&base).is_err());

        let accepted = SettingsPatch {
            image: Some(DEFAULT_IMAGE.to_owned()),
            admin: Some(false),
            ttl_seconds: Some(900),
            namespace: Some("shells".to_owned()),
        }
        .apply(&base)
        .expect("a pinned image, a sane ttl and a namespace are fine");
        assert!(!accepted.admin);
        assert_eq!(accepted.ttl_seconds, 900);
        assert_eq!(accepted.namespace, "shells");
    }

    #[test]
    fn shell_ids_are_prefixed_and_bounded() {
        let id = new_id().expect("an id from the OS CSPRNG");
        assert!(is_shell_id(&id), "{id} should be a shell id");
        assert_eq!(id.len(), POD_PREFIX.len() + 32);
        assert!(!is_shell_id("openkite-shell-0a1b2c3"));
        assert!(!is_shell_id("openkite-shell-0a1b2c3d"));
        assert!(!is_shell_id(&format!("{id}0")), "33 hex digits is too long");
        assert!(
            !is_shell_id(&id.to_uppercase()),
            "uppercase hex is not ours"
        );
        assert!(!is_shell_id(
            "openkite-shell-0a1b2c3d4e5f60718293a4b5c6d7e8g"
        ));
        assert!(!is_shell_id("kube-system"));
        assert!(!is_shell_id("../../etc/passwd"));
        assert_ne!(new_id().expect("an id"), new_id().expect("another id"));
    }

    #[test]
    fn restricted_mode_revokes_a_cluster_admin_binding_left_by_admin_mode() {
        let admin = make_settings();
        assert_eq!(
            rbac_actions(&admin),
            vec![
                RbacAction::CreateServiceAccount,
                RbacAction::CreateClusterAdminBinding
            ]
        );
        let restricted = ShellSettings {
            admin: false,
            ..make_settings()
        };
        assert_eq!(
            rbac_actions(&restricted),
            vec![
                RbacAction::CreateServiceAccount,
                RbacAction::DeleteClusterAdminBinding
            ]
        );
    }

    const SESSION_ID: &str = "openkite-shell-0a1b2c3d4e5f60718293a4b5c6d7e8f0";

    fn local() -> Extension<Caller> {
        Extension(Caller::Local)
    }

    fn as_caller(sub: &str) -> Extension<Caller> {
        Extension(Caller::Access {
            sub: sub.to_owned(),
        })
    }

    #[tokio::test]
    async fn another_caller_cannot_drive_or_close_someone_elses_shell() {
        let live = Arc::new(Live::Unavailable);
        let id = "openkite-shell-0a1b2c3d4e5f60718293a4b5c6d7e8f1";
        let (commands, _receiver) = mpsc::channel(4);
        sessions().lock().await.insert(
            id.to_owned(),
            ShellSession {
                owner: "alice".to_owned(),
                commands: Some(commands),
            },
        );
        let body = Bytes::from_static(b"{\"data\":\"ls\\n\"}");
        let refused = input(
            State(Arc::clone(&live)),
            as_caller("bob"),
            Path(id.to_owned()),
            body,
        )
        .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused = resize(
            State(Arc::clone(&live)),
            as_caller("bob"),
            Path(id.to_owned()),
            Bytes::from_static(b"{\"cols\":80,\"rows\":24}"),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused = delete(
            State(Arc::clone(&live)),
            as_caller("bob"),
            Path(id.to_owned()),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        assert!(
            sessions().lock().await.contains_key(id),
            "a refused delete must leave the owner's session alone"
        );
        sessions().lock().await.remove(id);
    }

    #[tokio::test]
    async fn a_full_session_table_refuses_new_shells() {
        let live = Live::Unavailable;
        let table = Mutex::new(HashMap::new());
        for index in 0..MAX_SESSIONS {
            let (commands, _receiver) = mpsc::channel(1);
            table.lock().await.insert(
                format!("openkite-shell-{index:032x}"),
                ShellSession {
                    owner: "alice".to_owned(),
                    commands: Some(commands),
                },
            );
        }
        let failure = create_inner(&live, &Caller::Local, &table)
            .await
            .expect_err("a full table must refuse");
        assert_eq!(failure.status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn a_pending_reservation_holds_a_slot_and_a_failed_create_releases_it() {
        let mut table = HashMap::new();
        for _ in 0..MAX_SESSIONS - 1 {
            reserve_slot(&mut table, "alice").expect("a free slot");
        }
        let pending = reserve_slot(&mut table, "alice").expect("the last slot");
        assert!(
            table[&pending].commands.is_none(),
            "a reservation has no stream yet but must still count"
        );
        let full = reserve_slot(&mut table, "bob").expect_err("the cap is full");
        assert_eq!(full.status, StatusCode::TOO_MANY_REQUESTS);

        let live_table = Mutex::new(HashMap::new());
        let failure = create_inner(&Live::Unavailable, &Caller::Local, &live_table)
            .await
            .expect_err("no cluster means no shell");
        assert_eq!(failure.status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(
            live_table.lock().await.is_empty(),
            "a create that failed must release its reservation"
        );
    }

    #[test]
    fn a_pod_that_cannot_start_reports_why() {
        use k8s_openapi::api::core::v1::{
            ContainerState, ContainerStateWaiting, ContainerStatus, PodCondition, PodStatus,
        };

        let pulling = Pod {
            metadata: ObjectMeta {
                name: Some("openkite-shell-aaaaaaaa".to_owned()),
                ..Default::default()
            },
            status: Some(PodStatus {
                phase: Some("Pending".to_owned()),
                container_statuses: Some(vec![ContainerStatus {
                    name: "shell".to_owned(),
                    image: "registry.example/missing:1".to_owned(),
                    image_id: String::new(),
                    ready: false,
                    restart_count: 0,
                    allocated_resources: None,
                    allocated_resources_status: None,
                    container_id: None,
                    last_state: None,
                    resources: None,
                    started: None,
                    stop_signal: None,
                    user: None,
                    volume_mounts: None,
                    state: Some(ContainerState {
                        waiting: Some(ContainerStateWaiting {
                            reason: Some("ImagePullBackOff".to_owned()),
                            message: Some("no such image".to_owned()),
                        }),
                        ..Default::default()
                    }),
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let reason = not_ready_reason(&pulling).expect("a pull failure is a reason");
        assert!(reason.contains("ImagePullBackOff"), "{reason}");

        let unschedulable = Pod {
            metadata: ObjectMeta {
                name: Some("openkite-shell-bbbbbbbb".to_owned()),
                ..Default::default()
            },
            status: Some(PodStatus {
                phase: Some("Pending".to_owned()),
                conditions: Some(vec![PodCondition {
                    type_: "PodScheduled".to_owned(),
                    status: "False".to_owned(),
                    reason: Some("Unschedulable".to_owned()),
                    message: Some("0/3 nodes are available".to_owned()),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        let reason = not_ready_reason(&unschedulable).expect("an unschedulable pod is a reason");
        assert!(reason.contains("Unschedulable"), "{reason}");

        let starting = Pod {
            metadata: ObjectMeta {
                name: Some("openkite-shell-cccccccc".to_owned()),
                ..Default::default()
            },
            status: Some(PodStatus {
                phase: Some("Pending".to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(not_ready_reason(&starting).is_none());
        assert!(!is_ready(&starting));
    }

    #[tokio::test]
    async fn the_input_and_resize_routes_refuse_what_they_cannot_address() {
        let live = Arc::new(Live::Unavailable);

        let malformed = input(
            State(Arc::clone(&live)),
            local(),
            Path("kube-system".to_owned()),
            Bytes::from_static(b"{\"data\":\"ls\\n\"}"),
        )
        .await;
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);

        let unknown = input(
            State(Arc::clone(&live)),
            local(),
            Path(SESSION_ID.to_owned()),
            Bytes::from_static(b"{\"data\":\"ls\\n\"}"),
        )
        .await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let empty = input(
            State(Arc::clone(&live)),
            local(),
            Path(SESSION_ID.to_owned()),
            Bytes::from_static(b"{\"data\":\"\"}"),
        )
        .await;
        assert_eq!(empty.status(), StatusCode::BAD_REQUEST);

        let bad_body = resize(
            State(Arc::clone(&live)),
            local(),
            Path(SESSION_ID.to_owned()),
            Bytes::from_static(b"nonsense"),
        )
        .await;
        assert_eq!(bad_body.status(), StatusCode::BAD_REQUEST);

        let zero = resize(
            State(Arc::clone(&live)),
            local(),
            Path(SESSION_ID.to_owned()),
            Bytes::from_static(b"{\"cols\":0,\"rows\":40}"),
        )
        .await;
        assert_eq!(zero.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn without_a_cluster_every_route_refuses_instead_of_hanging() {
        let live = Arc::new(Live::Unavailable);

        let created = create(State(Arc::clone(&live)), local()).await;
        assert_eq!(created.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(created.into_body(), usize::MAX)
            .await
            .expect("a refusal body");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("json refusal");
        assert_eq!(json["ok"], serde_json::Value::Bool(false));
        assert_eq!(json["error"], "no cluster connection");

        let streamed = stream(
            State(Arc::clone(&live)),
            local(),
            Path(SESSION_ID.to_owned()),
        )
        .await;
        assert_eq!(streamed.status(), StatusCode::SERVICE_UNAVAILABLE);

        let settings_reply = settings(State(Arc::clone(&live)), local()).await;
        assert_eq!(
            settings_reply.status(),
            StatusCode::OK,
            "settings need no cluster"
        );

        let saved = save_settings(
            State(Arc::clone(&live)),
            local(),
            Bytes::from_static(b"{\"ttl_seconds\":900}"),
        )
        .await;
        assert_eq!(saved.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn delete_only_accepts_a_shell_id() {
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let live = Arc::new(Live::Unavailable);
        let refused = runtime.block_on(delete(
            State(Arc::clone(&live)),
            local(),
            Path("payments-api-0".to_owned()),
        ));
        assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    }
}
