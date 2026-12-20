//! Stamps the console with the release it shipped from.
//!
//! `svu` tags the repo but never touches `Cargo.toml`, so `CARGO_PKG_VERSION` stays at the
//! workspace default and the footer showed a version no release ever had. The release
//! workflow passes the computed tag in `OPENKITE_VERSION`; builds without it are stamped
//! with the semver dev placeholder `0.0.0-dev`, and any value that is not semver fails the
//! build instead of reaching a binary.

use std::env;

#[path = "build/version.rs"]
mod version;

fn main() {
    println!("cargo:rerun-if-env-changed=OPENKITE_VERSION");

    let stamped = match env::var("OPENKITE_VERSION") {
        Ok(raw) => version::normalize(&raw).unwrap_or_else(|| {
            panic!(
                "OPENKITE_VERSION={raw:?} is not semver (expected MAJOR.MINOR.PATCH[-pre][+build])"
            )
        }),
        Err(env::VarError::NotPresent) => "0.0.0-dev".to_owned(),
        Err(env::VarError::NotUnicode(_)) => panic!("OPENKITE_VERSION is not valid UTF-8"),
    };

    println!("cargo:rustc-env=OPENKITE_VERSION={stamped}");
}
