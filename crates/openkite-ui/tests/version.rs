//! Locks the build-time version stamp and its display/CLI forms to semver.

#[path = "../build/version.rs"]
mod version;

#[test]
fn stamped_version_is_semver_and_not_the_cargo_placeholder() {
    assert!(
        version::is_semver(openkite_ui::VERSION),
        "build stamped non-semver version {:?}",
        openkite_ui::VERSION
    );
    assert!(!openkite_ui::VERSION.starts_with('v'));
    assert_ne!(
        openkite_ui::VERSION,
        "0.1.0",
        "leaked Cargo package version"
    );
}

#[test]
fn display_label_adds_one_v_prefix() {
    let label = openkite_ui::version_label();
    assert_eq!(label, format!("v{}", openkite_ui::VERSION));
    assert!(version::is_semver(&label[1..]));
    for bad in ["v0.1.0", "vdev", "vpr-12"] {
        assert_ne!(label, bad);
    }
}

#[test]
fn validator_rejects_non_semver_build_stamps() {
    for bad in [
        "",
        "dev",
        "vdev",
        "pr-12",
        "vpr-12",
        "0.1",
        "0.1.0.0",
        "01.2.3",
        "1.02.3",
        "1.2.3-",
        "1.2.3+",
        "1.2.3-alpha..1",
        "1.2.3-01",
        "1.2.3-alpha_1",
        "vv1.2.3",
    ] {
        assert!(!version::is_semver(bad), "{bad:?} accepted as semver");
    }
    for bad in ["", "   ", "dev", "vdev", "pr-12", "vpr-12", "v"] {
        assert!(version::normalize(bad).is_none(), "{bad:?} normalized");
    }
}

#[test]
fn validator_accepts_supported_forms() {
    for good in [
        "1.31.2",
        "0.0.0-dev",
        "0.0.0-pr.12+abcdef0",
        "1.31.2-rc.1",
        "1.31.2+build.5",
        "1.0.0-alpha-1+build-7",
    ] {
        assert!(version::is_semver(good), "{good:?} rejected as semver");
    }
    assert_eq!(version::normalize(" v1.31.2 ").as_deref(), Some("1.31.2"));
}
