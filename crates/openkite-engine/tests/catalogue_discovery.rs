//! Pins the catalogue's kind inventory to the fixture apiserver's own `APIResourceList`
//! rows — the same document `kubectl api-resources` reads — so a discovery wiring bug
//! that drops or duplicates a kind fails here instead of silently shipping.
use std::collections::BTreeSet;

use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList;
use kube::Client;
use openkite_engine::discovery;
use openkite_engine_testkit::{demo, FakeApiserver};

/// group/version/kind triples read straight off the legacy `APIResourceList` rows the
/// apiserver serves per group-version (`/api/<version>`, `/apis/<group>/<version>`),
/// independent of `openkite_engine::discovery`'s own aggregated/legacy fetch path.
/// Subresources (`pods/status`) are skipped, matching the filter `kubectl` applies.
async fn legacy_resource_list_rows(client: &Client) -> BTreeSet<(String, String, String)> {
    let mut rows = BTreeSet::new();

    let core_versions = client
        .list_core_api_versions()
        .await
        .expect("list core api versions");
    for version in core_versions.versions {
        let list: APIResourceList = client
            .list_core_api_resources(&version)
            .await
            .expect("list core api resources");
        for resource in list.resources {
            if resource.name.contains('/') {
                continue;
            }
            rows.insert((String::new(), version.clone(), resource.kind));
        }
    }

    let groups = client.list_api_groups().await.expect("list api groups");
    for group in groups.groups {
        for version in &group.versions {
            let list: APIResourceList = client
                .list_api_group_resources(&version.group_version)
                .await
                .expect("list api group resources");
            for resource in list.resources {
                if resource.name.contains('/') {
                    continue;
                }
                rows.insert((group.name.clone(), version.version.clone(), resource.kind));
            }
        }
    }

    rows
}

#[tokio::test]
async fn catalogue_kind_count_matches_the_apiserver_resource_list_rows() {
    let apiserver = FakeApiserver::start(demo::scenario()).await;
    let client = apiserver.client();

    let expected = legacy_resource_list_rows(&client).await;
    let catalogue = discovery::fetch(&client).await.expect("discovery fetch");
    let actual: BTreeSet<(String, String, String)> = catalogue
        .entries
        .iter()
        .map(|entry| {
            (
                entry.group.clone(),
                entry.version.clone(),
                entry.kind.clone(),
            )
        })
        .collect();

    assert_eq!(
        catalogue.entries.len(),
        expected.len(),
        "catalogue holds {} kinds, the apiserver's ResourceList rows advertise {}",
        catalogue.entries.len(),
        expected.len(),
    );
    assert_eq!(
        actual, expected,
        "catalogue kind identities diverge from the apiserver's ResourceList rows"
    );
}
