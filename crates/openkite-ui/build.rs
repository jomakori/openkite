//! Stamps the console with the release it shipped from.
//!
//! `svu` tags the repo but never touches `Cargo.toml`, so `CARGO_PKG_VERSION` stays at the
//! workspace default and the footer showed a version no release ever had. The release
//! workflow passes the computed tag in `OPENKITE_VERSION`; local builds fall back to the
//! crate version so the same code still compiles without the variable.

use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=OPENKITE_VERSION");

    let stamped = env::var("OPENKITE_VERSION")
        .ok()
        .map(|v| v.trim().trim_start_matches('v').to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION"));

    println!("cargo:rustc-env=OPENKITE_VERSION={stamped}");
}
