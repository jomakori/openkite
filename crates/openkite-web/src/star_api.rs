//! Per-user starred CRDs for the Definitions page.
//!
//! Stars are stored server-side in a ConfigMap in the console namespace, keyed by a
//! hash of the caller identity `shell_auth` already established. The browser only
//! ever sends the CRD name and whether to star or unstar it.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
use k8s_openapi::api::core::v1::ConfigMap;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, Patch, PatchParams, PostParams};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::detail_api::DetailFailure;
use crate::live::Live;
use crate::shell_api::ShellSettings;
use crate::shell_auth::Caller;

/// ConfigMap the console keeps starred CRDs in.
const STARS_CONFIGMAP: &str = "openkite-definition-stars";
/// Upper bound on how many CRDs one user may star.
const MAX_STARS: usize = 500;

#[derive(Debug, Serialize)]
struct StarsReply {
    ok: bool,
    stars: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StarRequest {
    pub name: String,
    pub starred: bool,
}

impl IntoResponse for StarsReply {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

/// The namespace the console's own ConfigMaps live in.
fn console_namespace() -> String {
    std::env::var("OPENKITE_CONSOLE_NAMESPACE")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ShellSettings::from_env().namespace)
}

/// ConfigMap-safe key for one caller: a digest of the identity, so the raw Access `sub`
/// never leaks into object metadata.
fn user_key(caller: &Caller) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, caller.identity().as_bytes());
    let mut key = String::from("u-");
    for byte in digest.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// Reads one user's stars from the ConfigMap; a missing ConfigMap or key is an empty list.
async fn load_stars(
    client: &kube::Client,
    namespace: &str,
    key: &str,
) -> Result<Vec<String>, DetailFailure> {
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    let config_map = api
        .get_opt(STARS_CONFIGMAP)
        .await
        .map_err(|error| DetailFailure::upstream(format!("stars ConfigMap unreadable: {error}")))?;
    let raw = config_map
        .and_then(|config_map| config_map.data)
        .and_then(|mut data| data.remove(key));
    Ok(raw
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default())
}

/// Writes one user's stars back, creating the ConfigMap the first time.
async fn store_stars(
    client: &kube::Client,
    namespace: &str,
    key: &str,
    stars: &[String],
) -> Result<(), DetailFailure> {
    let value = serde_json::to_string(stars)
        .map_err(|error| DetailFailure::upstream(format!("stars encode failed: {error}")))?;
    let mut data = BTreeMap::new();
    data.insert(key.to_owned(), value);
    let config_map = ConfigMap {
        metadata: ObjectMeta {
            name: Some(STARS_CONFIGMAP.to_owned()),
            namespace: Some(namespace.to_owned()),
            ..Default::default()
        },
        data: Some(data.clone()),
        ..Default::default()
    };
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    match api.create(&PostParams::default(), &config_map).await {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(error)) if error.code == 409 => api
            .patch(
                STARS_CONFIGMAP,
                &PatchParams::default(),
                &Patch::Merge(&json!({ "data": data })),
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                DetailFailure::upstream(format!("stars ConfigMap not updated: {error}"))
            }),
        Err(error) => Err(DetailFailure::upstream(format!(
            "stars ConfigMap not created: {error}"
        ))),
    }
}

/// A CRD name is the object's DNS-1123 subdomain name; anything else cannot exist.
fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 253 {
        return false;
    }
    let allowed = |byte: u8| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.'
    };
    name.bytes().all(allowed)
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && name
            .bytes()
            .last()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

/// `GET /api/stars`: the caller's starred CRD names.
pub async fn get_stars(
    State(live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
) -> Response {
    let Some(client) = live.client() else {
        return StarsReply {
            ok: true,
            stars: Vec::new(),
        }
        .into_response();
    };
    let namespace = console_namespace();
    let key = user_key(&caller);
    match load_stars(&client, &namespace, &key).await {
        Ok(stars) => StarsReply { ok: true, stars }.into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// `POST /api/stars`: star or unstar one CRD for the caller.
pub async fn toggle_star(
    State(live): State<Arc<Live>>,
    Extension(caller): Extension<Caller>,
    Json(request): Json<StarRequest>,
) -> Response {
    let name = request.name.trim().to_owned();
    if !valid_name(&name) {
        return DetailFailure::bad_request("not a valid CRD name").into_response();
    }
    let Some(client) = live.client() else {
        return DetailFailure::upstream("no cluster connection").into_response();
    };
    let namespace = console_namespace();
    let key = user_key(&caller);
    let mut stars = match load_stars(&client, &namespace, &key).await {
        Ok(stars) => stars,
        Err(failure) => return failure.into_response(),
    };
    if request.starred {
        if !stars.iter().any(|star| star == &name) {
            if stars.len() >= MAX_STARS {
                return DetailFailure::bad_request(format!(
                    "a user may star at most {MAX_STARS} CRDs"
                ))
                .into_response();
            }
            stars.push(name);
        }
    } else {
        stars.retain(|star| star != &name);
    }
    stars.sort();
    stars.dedup();
    if let Err(failure) = store_stars(&client, &namespace, &key, &stars).await {
        return failure.into_response();
    }
    StarsReply { ok: true, stars }.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crd_names_are_validated_as_dns_subdomains() {
        assert!(valid_name("gadgets.example.com"));
        assert!(valid_name("widgets"));
        assert!(!valid_name("Gadgets.example.com"));
        assert!(!valid_name("../widgets"));
        assert!(!valid_name(""));
        assert!(!valid_name("-widgets"));
    }

    #[test]
    fn identity_keys_are_stable_and_do_not_expose_the_subject() {
        let key = user_key(&Caller::Local);
        assert_eq!(key, user_key(&Caller::Local));
        assert!(key.starts_with("u-"));
        assert!(!key.contains("local"));
        assert_eq!(key.len(), 2 + 64);
    }
}
