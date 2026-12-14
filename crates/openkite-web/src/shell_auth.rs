//! Who may drive the shell and settings routes.
//!
//! When Cloudflare Access is not configured (dev and test runs), a request from loopback is the
//! local developer and needs no token; every other peer is refused. When Access is configured,
//! every peer — loopback included, since a sidecar proxy can arrive on loopback — has to present
//! a Cloudflare Access JWT in `Cf-Access-Jwt-Assertion`, signed by the team's JWKS and addressed
//! to a configured audience.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Header Cloudflare Access injects once it has verified the user at the edge.
pub const JWT_HEADER: &str = "cf-access-jwt-assertion";

/// Team domain (`<team>.cloudflareaccess.com`) whose JWKS signs the Access tokens.
pub const TEAM_DOMAIN_ENV: &str = "OPENKITE_CF_ACCESS_TEAM_DOMAIN";

/// Comma-separated list of accepted `aud` values for the Access application.
pub const AUD_ENV: &str = "OPENKITE_CF_ACCESS_AUD";

/// Clock skew tolerated on `exp`/`nbf`.
const LEEWAY_SECONDS: i64 = 60;

/// How long a fetched JWKS may serve tokens before it is fetched again.
const JWKS_TTL: Duration = Duration::from_secs(600);

/// Minimum spacing between forced unknown-kid refetches, so a junk `kid` cannot drive HTTP.
const MIN_REFETCH_INTERVAL: Duration = Duration::from_secs(60);

/// The authenticated caller of a shell or settings route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// Cloudflare Access verified this user; `sub` is the stable identity.
    Access { sub: String },
    /// The request arrived over loopback.
    Local,
}

impl Caller {
    /// Identity stored on shell sessions and compared on every later call.
    #[must_use]
    pub fn identity(&self) -> &str {
        match self {
            Caller::Access { sub } => sub,
            Caller::Local => "local",
        }
    }
}

/// Cloudflare Access deployment settings for this console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessConfig {
    /// Bare team domain, e.g. `team.cloudflareaccess.com`.
    pub team_domain: String,
    /// Accepted `aud` claim values.
    pub auds: Vec<String>,
}

impl AccessConfig {
    /// Reads the deployment settings; `None` when either variable is missing or empty.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let team_domain = std::env::var(TEAM_DOMAIN_ENV)
            .ok()
            .and_then(|value| normalise_team(&value))?;
        let aud = std::env::var(AUD_ENV).ok()?;
        let auds: Vec<String> = aud
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect();
        if auds.is_empty() {
            return None;
        }
        Some(Self { team_domain, auds })
    }

    /// Expected `iss` claim.
    #[must_use]
    pub fn issuer(&self) -> String {
        format!("https://{}", self.team_domain)
    }

    /// Where the team's signing keys live.
    #[must_use]
    pub fn jwks_url(&self) -> String {
        format!("https://{}/cdn-cgi/access/certs", self.team_domain)
    }
}

/// Turns the configured team value into a bare `<team>.cloudflareaccess.com` host.
///
/// Accepts a bare team name or a full `https://...` URL; `None` when there is nothing left.
fn normalise_team(raw: &str) -> Option<String> {
    let team = raw.trim().trim_end_matches('/');
    let team = team
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let team = team.trim_end_matches('/');
    if team.is_empty() {
        return None;
    }
    if team.contains('.') {
        Some(team.to_owned())
    } else {
        Some(format!("{team}.cloudflareaccess.com"))
    }
}

/// One RSA key from the Access JWKS.
#[derive(Debug, Clone, Deserialize)]
pub struct Jwk {
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub kty: String,
    #[serde(default)]
    pub n: Option<String>,
    #[serde(default)]
    pub e: Option<String>,
}

/// A decoded JWKS document.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Jwks {
    #[serde(default)]
    pub keys: Vec<Jwk>,
}

#[derive(Debug, Deserialize)]
struct Claims {
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    aud: Option<serde_json::Value>,
    #[serde(default)]
    exp: Option<i64>,
    #[serde(default)]
    nbf: Option<i64>,
}

#[derive(Debug)]
struct VerifyError {
    message: String,
    unknown_kid: bool,
}

impl VerifyError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unknown_kid: false,
        }
    }
}

/// Verifies a Cloudflare Access token against an already-decoded JWKS.
///
/// Split from the fetch so tests exercise every claim check without a network call.
pub fn verify(
    token: &str,
    jwks: &Jwks,
    auds: &[String],
    issuer: &str,
    now: i64,
) -> Result<Caller, String> {
    verify_parts(token, jwks, auds, issuer, now).map_err(|error| error.message)
}

fn verify_parts(
    token: &str,
    jwks: &Jwks,
    auds: &[String],
    issuer: &str,
    now: i64,
) -> Result<Caller, VerifyError> {
    let mut segments = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64), None) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return Err(VerifyError::new(
            "token is not three dot-separated segments",
        ));
    };
    let header: serde_json::Value = decode_json(header_b64, "header")?;
    let alg = header.get("alg").and_then(serde_json::Value::as_str);
    if alg != Some("RS256") {
        return Err(VerifyError::new(format!(
            "shell tokens must be RS256, got {alg:?}"
        )));
    }
    let kid = header
        .get("kid")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let jwk = jwks
        .keys
        .iter()
        .find(|key| key.kty == "RSA" && key.kid.as_deref().unwrap_or_default() == kid)
        .ok_or_else(|| VerifyError {
            message: format!("no signing key for kid {kid:?}"),
            unknown_kid: true,
        })?;
    let n = jwk
        .n
        .as_deref()
        .ok_or_else(|| VerifyError::new("signing key has no modulus"))?;
    let e = jwk
        .e
        .as_deref()
        .ok_or_else(|| VerifyError::new("signing key has no exponent"))?;
    let modulus = URL_SAFE_NO_PAD
        .decode(n)
        .map_err(|_| VerifyError::new("signing key modulus is not base64url"))?;
    let exponent = URL_SAFE_NO_PAD
        .decode(e)
        .map_err(|_| VerifyError::new("signing key exponent is not base64url"))?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature_b64)
        .map_err(|_| VerifyError::new("token signature is not base64url"))?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    let key = RsaPublicKeyComponents {
        n: &modulus,
        e: &exponent,
    };
    key.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        signing_input.as_bytes(),
        &signature,
    )
    .map_err(|_| VerifyError::new("token signature does not verify"))?;

    let payload = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| VerifyError::new("token payload is not base64url"))?;
    let claims: Claims = serde_json::from_slice(&payload)
        .map_err(|_| VerifyError::new("token payload is not JSON"))?;
    if claims.iss.as_deref() != Some(issuer) {
        return Err(VerifyError::new("token issuer is not this team"));
    }
    if claims.exp.is_none() {
        return Err(VerifyError::new("token has no expiry"));
    }
    if let Some(exp) = claims.exp {
        if now > exp + LEEWAY_SECONDS {
            return Err(VerifyError::new("token has expired"));
        }
    }
    if let Some(nbf) = claims.nbf {
        if now + LEEWAY_SECONDS < nbf {
            return Err(VerifyError::new("token is not valid yet"));
        }
    }
    let audience_ok = match claims.aud.as_ref() {
        Some(serde_json::Value::String(aud)) => auds.iter().any(|expected| expected == aud),
        Some(serde_json::Value::Array(values)) => values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|aud| auds.iter().any(|expected| expected == aud)),
        _ => false,
    };
    if !audience_ok {
        return Err(VerifyError::new("token audience is not configured"));
    }
    let identity = claims
        .sub
        .filter(|sub| !sub.trim().is_empty())
        .or_else(|| claims.email.filter(|email| !email.trim().is_empty()))
        .ok_or_else(|| VerifyError::new("token names no subject or email"))?;
    Ok(Caller::Access { sub: identity })
}

fn decode_json(segment: &str, what: &str) -> Result<serde_json::Value, VerifyError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(segment)
        .map_err(|_| VerifyError::new(format!("token {what} is not base64url")))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| VerifyError::new(format!("token {what} is not JSON")))
}

struct CachedJwks {
    keys: Jwks,
    fetched: Instant,
}

/// Authenticates shell and settings callers, caching the team JWKS in memory.
pub struct ShellAuth {
    config: Option<AccessConfig>,
    http: reqwest::Client,
    jwks: Mutex<Option<CachedJwks>>,
}

impl ShellAuth {
    /// Builds the gate from the deployment environment.
    #[must_use]
    pub fn from_env() -> Self {
        let config = AccessConfig::from_env();
        if config.is_none() {
            tracing::warn!(
                "{TEAM_DOMAIN_ENV} or {AUD_ENV} is unset; non-loopback shell and settings \
                 requests will be refused"
            );
        }
        Self::with_config(config)
    }

    fn with_config(config: Option<AccessConfig>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config,
            http,
            jwks: Mutex::new(None),
        }
    }

    /// Whether Cloudflare Access is configured for non-loopback callers.
    #[must_use]
    pub fn configured(&self) -> bool {
        self.config.is_some()
    }

    async fn jwks(&self, config: &AccessConfig, refresh: bool) -> Result<Jwks, String> {
        // Copy the cached keys out of the lock before any await: an HTTP fetch must never
        // serialise every other request behind the mutex.
        {
            let cached = self.jwks.lock().await;
            if let Some(entry) = cached.as_ref() {
                if !refresh && entry.fetched.elapsed() < JWKS_TTL {
                    return Ok(entry.keys.clone());
                }
                if refresh && entry.fetched.elapsed() < MIN_REFETCH_INTERVAL {
                    // A junk kid is attacker-controlled; serve the cached keys and let the
                    // caller fail verification instead of amplifying HTTP requests.
                    return Ok(entry.keys.clone());
                }
            }
        }
        let response = self
            .http
            .get(config.jwks_url())
            .send()
            .await
            .map_err(|error| format!("could not fetch Cloudflare Access keys: {error}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Cloudflare Access keys answered {}",
                response.status()
            ));
        }
        let keys: Jwks = response
            .json()
            .await
            .map_err(|error| format!("invalid Cloudflare Access keys: {error}"))?;
        let mut cached = self.jwks.lock().await;
        *cached = Some(CachedJwks {
            keys: keys.clone(),
            fetched: Instant::now(),
        });
        Ok(keys)
    }

    /// Decides who is calling: loopback is local only when Access is unconfigured; otherwise
    /// every peer needs a verified Access token.
    pub async fn authorize(&self, peer: IpAddr, headers: &HeaderMap) -> Result<Caller, String> {
        if peer.is_loopback() && self.config.is_none() {
            return Ok(Caller::Local);
        }
        let config = self.config.as_ref().ok_or_else(|| {
            format!("shell routes need Cloudflare Access; set {TEAM_DOMAIN_ENV} and {AUD_ENV}")
        })?;
        let token = headers
            .get(JWT_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| format!("missing {JWT_HEADER}"))?;
        let now = now_unix();
        let keys = self.jwks(config, false).await?;
        match verify_parts(token, &keys, &config.auds, &config.issuer(), now) {
            Ok(caller) => Ok(caller),
            Err(error) if error.unknown_kid => {
                // The team may have rotated keys since the cache was filled: fetch once more.
                let keys = self.jwks(config, true).await?;
                verify_parts(token, &keys, &config.auds, &config.issuer(), now)
                    .map_err(|error| error.message)
            }
            Err(error) => Err(error.message),
        }
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or_default()
}

/// Axum middleware for the shell and settings routes; inserts the [`Caller`] on success.
pub async fn gate(
    State(auth): State<Arc<ShellAuth>>,
    ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    match auth.authorize(peer.ip(), request.headers()).await {
        Ok(caller) => {
            request.extensions_mut().insert(caller);
            next.run(request).await
        }
        Err(error) => {
            tracing::warn!(%error, "shell request refused");
            refused(error)
        }
    }
}

fn refused(error: String) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({ "ok": false, "error": error })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KID: &str = "kid-1";
    const JWK_N: &str = "gVRj1ZZ1hTccQvt_76o_pdoipqifepCa2Zfv-ByMIuq95G8AnbF03nfGx2bC2a1YPPyfvl5HA6Uc1er3Ua9717Ha0aC9st6ldg2rb13YljT5NfBWpOdxohGyJDfvZ-JCnXQrvAgrq5Wvel0gy3uLn__W9dXjgT30CeDoKrAKE4dFycU82kN2U61ux-JqSYRRCK0LNSiCzKSShPijoQmFgdI1qBWsTig-YRWboE3qP6sp4udk2ahTsCC6A1ge5Mb-xhglxwGP8tpogXEa6aa2U6-2KzZLmReyupffw5LxC3gM-J678KK0broMBpd-IRjbnhc0sSgtlTvoI2qfGKEJqQ";
    const JWK_E: &str = "AQAB";
    const TOKEN_VALID: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtpZC0xIn0.eyJzdWIiOiJ1c2VyLTEyMyIsImVtYWlsIjoiYUBiLmMiLCJpc3MiOiJodHRwczovL3RlYW0uY2xvdWRmbGFyZWFjY2Vzcy5jb20iLCJhdWQiOlsiYXVkLTEiXSwiaWF0IjoxNzAwMDAwMDAwLCJuYmYiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0.W4AU0anogb0GbeYKBHEVBobBq3MkTFSD2kwg-2Ef56ZorNtBdQGlzn3ALjjgXDb8UC2ssdSv-JQmyUTmOsRBGC8jDSq9d-6TFpM78FjiShmSpzfENZqtO-n_M3GpCU8YR2_anmQ2O6cUSnTuw01Aq2sMpN5FgeB6hV7CIrEMOT4JtEl24MUipTyO7zzuJabR8uZ7v3Be5dFKEHJaRcjTEfhodwep_uBME99Bg8QFxF0n4fG4mFlIuXPlyICJY5MQ_iqP0i4erjMOx34Mjf81BBpfP8Oh6YQaNtXQFkrTAuQqz5Vf7Ah4cfm_A7ED8DYvg3RjIU_4iO54UNOURHtwVw";
    const TOKEN_EXPIRED: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtpZC0xIn0.eyJzdWIiOiJ1c2VyLTEyMyIsImVtYWlsIjoiYUBiLmMiLCJpc3MiOiJodHRwczovL3RlYW0uY2xvdWRmbGFyZWFjY2Vzcy5jb20iLCJhdWQiOlsiYXVkLTEiXSwiaWF0IjoxNzAwMDAwMDAwLCJuYmYiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMDAwMX0.SQkCLbm0r2q0BfKAEGlOPyjC6NDk0zGRWVryU1gX2F2iDqtW-S-Jljmdve80OkThdKCIKUBUV1p5xXlAJbWjO7AfjyrHe4uCCLgLdfEXh0oAjBjw-aLRrCTauqMtEYMUIkRLfMuset5JA9mttal95WSRKGpd-atvmVBp2wmZHDdvCByPfno21MN68eSJqi0Nkcl2JDUfEzTKw-I-V8HLZYXQLj8stMRox9zAFJciFsFs-nsgnomthqQdKvlCIjgsVljVuCE9pzXA0xOv_oWxIV-E_1LXUGF9y7YRwPfheSu8emHWBVWEAw-gHDTdUw5uzq0K64aHgocCvTXSsO0pjw";
    const TOKEN_WRONG_AUD: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtpZC0xIn0.eyJzdWIiOiJ1c2VyLTEyMyIsImVtYWlsIjoiYUBiLmMiLCJpc3MiOiJodHRwczovL3RlYW0uY2xvdWRmbGFyZWFjY2Vzcy5jb20iLCJhdWQiOlsiYXVkLTIiXSwiaWF0IjoxNzAwMDAwMDAwLCJuYmYiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0.IAPHH_k8StQhzALokzkIejQGIcgwn-YAOcnZib2eRS3NlginCAY631jjduordgSljJlpN1rcK-VCcCwBnGsyRkWE5tt-rJwkwQS22s-B20TjSoG3XlberP_HrOnI-AGoPCcSZgm9Gv3lto1c8_DHxPsUtzqeI1qJlJ1Jnq-K9LzXnN8YVAaaLgtysoIbZftIAihcl4Pl_nrGq56L5qYOZ3tvc1ahtmDnhDl8h_E0sAwAf1BB7K7uQ8hMCaOzs25V6nYt04RlAgUayaTLRz8fbW93oM_blJKW1ONfIAlOYmmEztXQWQw-6pTq8Bg86O6qkK9_eVRBFdnZ6r4d_OJ5dA";
    const TOKEN_WRONG_ISS: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtpZC0xIn0.eyJzdWIiOiJ1c2VyLTEyMyIsImVtYWlsIjoiYUBiLmMiLCJpc3MiOiJodHRwczovL2V2aWwuY2xvdWRmbGFyZWFjY2Vzcy5jb20iLCJhdWQiOlsiYXVkLTEiXSwiaWF0IjoxNzAwMDAwMDAwLCJuYmYiOjE3MDAwMDAwMDAsImV4cCI6MTcwMDAwMzYwMH0.Ihnr5fuOw70a-xps3L0Jy8W1SGkuzcG7MQM4VQU8v0q8X0nEtwVIL35iWJH1YY11U4pwWaYrxtWKA8Lz5pUHZUfHK4j4wT_X0kwSbjghV4KtoTX-fWAeY5T61QbWcaNU4SR6q7jb7C_gLXn6HTkywcWpO3JW2QYOKwu3snzRaDNZgeHXEIdkLTMbx_jX6Px_8hhRYnn3HLvcfL3mgWsjcbdsPJIDJ_pMc0v69jGiKrjkkntPXyYu7xcBtby-349i0ZmUlktiHw0LzllubU-MAh1dnbi1L3yI5fone_SYpb_0GIBfDMaJELzA2iD4UDnmvuLDVFoSozQHelxxqixoZA";
    const TOKEN_NO_SUB: &str = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6ImtpZC0xIn0.eyJlbWFpbCI6ImFAYi5jIiwiaXNzIjoiaHR0cHM6Ly90ZWFtLmNsb3VkZmxhcmVhY2Nlc3MuY29tIiwiYXVkIjpbImF1ZC0xIl0sImlhdCI6MTcwMDAwMDAwMCwibmJmIjoxNzAwMDAwMDAwLCJleHAiOjE3MDAwMDM2MDB9.fY4aEW-LgmalyG1hCd1dNEMIYlhaWbJm8qiCFke6PdGf2yASxZaFbNm0Vhkjnvpk-jSK-jvxooJE_halipVbd2Tw6tieQTol_ea8tkol2aNVdBOLHQ6ge67SVuuyUpUxoe9xdNOmPHG70OQoDFd2Nf6SvMmDcq-FOJG0TS-mWHLO-qaCJWxYUJyrEM_SjqaefDAMe6u5b9RxHReRm3HAMPndZLFoOQz6p_egrcz0iO5U_r55wWNsW7KCZAelcAIbLnSvetkLPtk9SIDbcXlBM2FWwoH_xSsoOdryFGULCOydpFR-LX9CZjoFlEcIMEIDZkLdzHfIAw10SUDt7hwjjg";

    const ISSUER: &str = "https://team.cloudflareaccess.com";
    const NOW: i64 = 1_700_000_100;

    fn jwks() -> Jwks {
        Jwks {
            keys: vec![Jwk {
                kid: Some(KID.to_owned()),
                kty: "RSA".to_owned(),
                n: Some(JWK_N.to_owned()),
                e: Some(JWK_E.to_owned()),
            }],
        }
    }

    fn auds() -> Vec<String> {
        vec!["aud-1".to_owned()]
    }

    fn header_with(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(JWT_HEADER, token.parse().expect("a header value"));
        headers
    }

    #[tokio::test]
    async fn loopback_is_the_local_caller() {
        let auth = ShellAuth::with_config(None);
        let headers = HeaderMap::new();
        for peer in ["127.0.0.1", "::1"] {
            let caller = auth
                .authorize(peer.parse().expect("an ip"), &headers)
                .await
                .expect("loopback needs no token");
            assert_eq!(caller, Caller::Local);
            assert_eq!(caller.identity(), "local");
        }
    }

    #[tokio::test]
    async fn an_unconfigured_gate_refuses_a_remote_peer() {
        let auth = ShellAuth::with_config(None);
        let error = auth
            .authorize(
                "203.0.113.5".parse().expect("an ip"),
                &header_with(TOKEN_VALID),
            )
            .await
            .expect_err("remote peers need Access configured");
        assert!(error.contains(TEAM_DOMAIN_ENV), "{error}");
        assert!(error.contains(AUD_ENV), "{error}");
    }

    #[tokio::test]
    async fn loopback_is_not_local_once_access_is_configured() {
        let auth = ShellAuth::with_config(Some(AccessConfig {
            team_domain: "team.cloudflareaccess.com".to_owned(),
            auds: auds(),
        }));
        let peer: IpAddr = "127.0.0.1".parse().expect("an ip");
        let error = auth
            .authorize(peer, &HeaderMap::new())
            .await
            .expect_err("loopback still needs a token when Access is configured");
        assert!(error.contains(JWT_HEADER), "{error}");
        let error = auth
            .authorize(peer, &header_with("not-a-jwt"))
            .await
            .expect_err("invalid token from loopback is refused");
        assert!(
            error.contains("segments") || error.contains("base64url"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_missing_header_is_refused() {
        let auth = ShellAuth::with_config(Some(AccessConfig {
            team_domain: "team.cloudflareaccess.com".to_owned(),
            auds: auds(),
        }));
        let error = auth
            .authorize("203.0.113.5".parse().expect("an ip"), &HeaderMap::new())
            .await
            .expect_err("no token, no shell");
        assert!(error.contains(JWT_HEADER), "{error}");
        assert_eq!(refused(error).status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn a_valid_token_names_the_subject() {
        let caller = verify(TOKEN_VALID, &jwks(), &auds(), ISSUER, NOW).expect("valid token");
        assert_eq!(
            caller,
            Caller::Access {
                sub: "user-123".to_owned()
            }
        );
    }

    #[test]
    fn an_expired_token_is_refused_past_the_leeway() {
        assert_eq!(
            verify(
                TOKEN_EXPIRED,
                &jwks(),
                &auds(),
                ISSUER,
                1_700_000_001 + LEEWAY_SECONDS
            )
            .expect("inside the leeway"),
            Caller::Access {
                sub: "user-123".to_owned()
            }
        );
        let error = verify(
            TOKEN_EXPIRED,
            &jwks(),
            &auds(),
            ISSUER,
            1_700_000_001 + LEEWAY_SECONDS + 1,
        )
        .expect_err("expired");
        assert!(error.contains("expired"), "{error}");
    }

    #[test]
    fn a_token_for_another_audience_is_refused() {
        let error = verify(TOKEN_WRONG_AUD, &jwks(), &auds(), ISSUER, NOW).expect_err("wrong aud");
        assert!(error.contains("audience"), "{error}");
    }

    #[test]
    fn a_token_from_another_issuer_is_refused() {
        let error = verify(TOKEN_WRONG_ISS, &jwks(), &auds(), ISSUER, NOW).expect_err("wrong iss");
        assert!(error.contains("issuer"), "{error}");
    }

    #[test]
    fn a_token_without_a_subject_uses_the_email() {
        let caller = verify(TOKEN_NO_SUB, &jwks(), &auds(), ISSUER, NOW).expect("valid token");
        assert_eq!(
            caller,
            Caller::Access {
                sub: "a@b.c".to_owned()
            }
        );
    }

    #[test]
    fn a_tampered_token_is_refused() {
        let mut tampered = TOKEN_VALID.to_owned();
        let last = tampered.pop().expect("a signature");
        tampered.push(if last == 'A' { 'B' } else { 'A' });
        assert!(verify(&tampered, &jwks(), &auds(), ISSUER, NOW).is_err());
    }

    #[test]
    fn an_unknown_kid_is_reported_as_such() {
        let mut jwks = jwks();
        jwks.keys[0].kid = Some("rotated".to_owned());
        let error =
            verify_parts(TOKEN_VALID, &jwks, &auds(), ISSUER, NOW).expect_err("kid missing");
        assert!(error.unknown_kid, "{}", error.message);
    }

    #[test]
    fn a_bare_team_name_becomes_the_cloudflare_domain() {
        let bare = AccessConfig {
            team_domain: normalise_team("team").expect("a bare team name expands"),
            auds: auds(),
        };
        assert_eq!(bare.issuer(), ISSUER);
        assert_eq!(bare.team_domain, "team.cloudflareaccess.com");

        let url = AccessConfig {
            team_domain: normalise_team("https://team.cloudflareaccess.com/")
                .expect("a full URL normalises"),
            auds: auds(),
        };
        assert_eq!(url.issuer(), ISSUER);
        assert_eq!(
            url.jwks_url(),
            "https://team.cloudflareaccess.com/cdn-cgi/access/certs"
        );

        assert_eq!(normalise_team("   "), None);
        assert_eq!(normalise_team(""), None);
    }

    struct EnvGuard {
        saved: Vec<(&'static str, Option<String>)>,
    }

    impl EnvGuard {
        fn set(pairs: &[(&'static str, &str)]) -> Self {
            let saved = pairs
                .iter()
                .map(|(name, _)| (*name, std::env::var(name).ok()))
                .collect();
            for (name, value) in pairs {
                std::env::set_var(name, value);
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
    }

    #[tokio::test]
    async fn the_router_refuses_shell_creates_without_a_valid_token_when_access_is_set() {
        let _env = EnvGuard::set(&[(TEAM_DOMAIN_ENV, "team"), (AUD_ENV, "aud-1")]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a listener");
        let address = listener.local_addr().expect("a local address");
        let app = crate::router(Arc::new(crate::Live::Unavailable));
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("a client");
        let url = format!("http://{address}/api/shell");

        let missing = client.post(&url).send().await.expect("a reply");
        assert_eq!(missing.status(), reqwest::StatusCode::UNAUTHORIZED);

        let invalid = client
            .post(&url)
            .header(JWT_HEADER, "not-a-jwt")
            .send()
            .await
            .expect("a reply");
        assert_eq!(invalid.status(), reqwest::StatusCode::UNAUTHORIZED);

        server.abort();
    }
}
