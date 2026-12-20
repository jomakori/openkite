//! Semver shape check for the build-time `OPENKITE_VERSION` stamp.
//!
//! Kept dependency-free so `build.rs` and the tests can share it without
//! adding a crate to the build graph.

/// Returns the bare version when `raw` is `MAJOR.MINOR.PATCH[-pre][+build]`.
///
/// A leading `v` and surrounding whitespace are transport noise and stripped;
/// everything else must already be valid semver.
pub fn normalize(raw: &str) -> Option<String> {
    let version = raw.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    is_semver(version).then(|| version.to_owned())
}

/// True for a bare semver string, false for anything a release could not be.
pub fn is_semver(version: &str) -> bool {
    let (without_build, build) = match version.split_once('+') {
        Some((head, build)) => (head, Some(build)),
        None => (version, None),
    };
    if build.is_some_and(|build| !valid_identifiers(build, true)) {
        return false;
    }
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    if pre.is_some_and(|pre| !valid_identifiers(pre, false)) {
        return false;
    }
    let mut parts = core.split('.');
    matches!((parts.next(), parts.next(), parts.next(), parts.next()), (Some(major), Some(minor), Some(patch), None)
        if [major, minor, patch].into_iter().all(valid_number))
}

fn valid_number(part: &str) -> bool {
    !part.is_empty()
        && part.bytes().all(|b| b.is_ascii_digit())
        && (part == "0" || !part.starts_with('0'))
}

fn valid_identifiers(part: &str, build_metadata: bool) -> bool {
    !part.is_empty()
        && part.split('.').all(|ident| {
            !ident.is_empty()
                && ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && (build_metadata
                    || !(ident.bytes().all(|b| b.is_ascii_digit())
                        && ident.len() > 1
                        && ident.starts_with('0')))
        })
}
