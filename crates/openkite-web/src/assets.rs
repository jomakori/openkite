//! Static hydration assets served by the browser shell, and the `<script>`
//! tag that loads them into the server-rendered page. Everything here is
//! inert unless the `hydrate` feature is on: default (SSR-only) builds never
//! bake in or serve the WASM bundle.

/// Path the shell serves the hydration JS loader at.
pub const JS_PATH: &str = "/assets/openkite.js";
/// Path the shell serves the hydration WASM bundle at.
pub const WASM_PATH: &str = "/assets/openkite_bg.wasm";

/// JS loader bytes, baked in at compile time from `OPENKITE_WEB_ASSETS`.
/// Deliberately fails to compile if that env var is unset — only CI's
/// `hydrate` build sets it, so a stray local `--features hydrate` build is
/// supposed to fail loudly rather than silently ship an empty bundle.
#[cfg(feature = "hydrate")]
pub fn js_bytes() -> &'static [u8] {
    include_bytes!(concat!(env!("OPENKITE_WEB_ASSETS"), "/openkite.js"))
}

/// WASM bundle bytes, baked in the same way as [`js_bytes`].
#[cfg(feature = "hydrate")]
pub fn wasm_bytes() -> &'static [u8] {
    include_bytes!(concat!(env!("OPENKITE_WEB_ASSETS"), "/openkite_bg.wasm"))
}

/// `<script>` tag to inject just before `</body>` so the page hydrates.
/// Empty when the feature is off, so default builds serve plain SSR HTML
/// with no reference to an asset route that doesn't exist.
#[cfg(feature = "hydrate")]
pub fn script_tag() -> &'static str {
    "<script type=\"module\" src=\"/assets/openkite.js\"></script>"
}

#[cfg(not(feature = "hydrate"))]
pub fn script_tag() -> &'static str {
    ""
}
