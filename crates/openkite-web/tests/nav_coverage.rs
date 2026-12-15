//! Pins nav reachability to the curated catalogue: every served curated kind lands on a
//! nav route, and served kinds outside [`CATALOGUE`] (like the fixture's `Gadget`) get no
//! row and no route. Fixture-gated: CI runs this with `--features fixtures`, same as
//! `tests/parity.rs`.
#![cfg(feature = "fixtures")]

use openkite_ui::nav::{build_nav, coverage_gaps, entry_for_path, CatalogueKind, CATALOGUE, VIEWS};
use openkite_web::fixtures;

#[tokio::test]
async fn every_served_curated_kind_has_a_nav_route_and_uncurated_kinds_get_none() {
    let live = fixtures::connect().await;
    let kinds = live.catalogue_kinds().await;
    assert!(
        !kinds.is_empty(),
        "fixture apiserver served no kinds — nothing for this gate to pin"
    );
    assert!(
        kinds
            .iter()
            .all(|kind| CATALOGUE.iter().any(|row| row.key == kind.key)),
        "Live::catalogue_kinds must only report curated kinds"
    );

    let groups = build_nav(&kinds, VIEWS);
    let gaps = coverage_gaps(&kinds, &groups);
    assert!(
        gaps.is_empty(),
        "{} of {} served curated kinds have no nav route: {:?}",
        gaps.len(),
        kinds.len(),
        gaps
    );
    assert!(
        groups.iter().all(|group| group.title != "Other"),
        "nav grew an Other group"
    );

    // The fixture advertises an uncurated CRD-style kind; it must not appear as a row.
    let uncurated = CatalogueKind::from_served("example.com", "Gadget", "gadgets");
    assert!(uncurated.is_none());
    assert!(entry_for_path(&groups, "/other/gadgets").is_none());
    assert!(
        groups
            .iter()
            .flat_map(|group| group.entries.iter())
            .all(|entry| CATALOGUE
                .iter()
                .any(|row| entry.badge_kind.as_deref() == Some(row.key.as_ref())
                    || entry.badge_kind.is_none())),
        "nav routed a kind outside the curated catalogue"
    );
    println!(
        "nav coverage: {} served curated kinds all have a nav route",
        kinds.len()
    );
}
