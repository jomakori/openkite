//! Pins nav reachability: every kind the app actually serves (the fixture apiserver's
//! discovered catalogue, exactly as `Live::catalogue_kinds` reports it) must land on a
//! nav route. A kind with no route is a surface reachable only by typing its URL by
//! hand, which is the gap OKT-240 closes. Fixture-gated: CI runs this with `--features
//! fixtures`, same as `tests/parity.rs`.
#![cfg(feature = "fixtures")]

use openkite_ui::nav::{build_nav, coverage_gaps, VIEWS};
use openkite_web::fixtures;

#[tokio::test]
async fn every_served_kind_has_a_nav_route() {
    let live = fixtures::connect().await;
    let kinds = live.catalogue_kinds().await;
    assert!(
        !kinds.is_empty(),
        "fixture apiserver served no kinds — nothing for this gate to pin"
    );

    let groups = build_nav(&kinds, VIEWS);
    let gaps = coverage_gaps(&kinds, &groups);

    assert!(
        gaps.is_empty(),
        "{} of {} served kinds have no nav route: {:?}",
        gaps.len(),
        kinds.len(),
        gaps
    );
    println!(
        "nav coverage: {} served kinds all have a nav route",
        kinds.len()
    );
}
