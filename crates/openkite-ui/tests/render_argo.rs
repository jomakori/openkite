//! Render proof for the Argo CD surfaces: the applications grid and the resources
//! drilldown are asserted on real markup, not just on the model.

use dioxus::prelude::*;
use openkite_ui::argo::{application_at, applications, group_by_project, ArgoApplication};
use openkite_ui::argo_view::{ArgoApplications, ArgoDrilldown};
use serde_json::json;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

fn object(
    name: &str,
    project: &str,
    sync: &str,
    health: &str,
    resources: serde_json::Value,
) -> serde_json::Value {
    json!({
        "metadata": {
            "name": name,
            "namespace": "argocd",
            "creationTimestamp": "2024-06-01T00:00:00Z"
        },
        "spec": {
            "project": project,
            "source": { "repoURL": "https://github.com/jomakori/openkite", "targetRevision": "main" },
            "destination": { "namespace": "demo" }
        },
        "status": {
            "sync": { "status": sync, "revision": "1e0c4bd" },
            "health": { "status": health },
            "resources": resources
        }
    })
}

/// The seeded scenario's applications, in an order that is neither project nor name order
/// so the grid's sort is observable in the markup.
fn scenario() -> Vec<ArgoApplication> {
    applications(&[
        object("demo-search", "storefront", "Synced", "Degraded", json!([])),
        object(
            "demo-checkout",
            "checkout",
            "Synced",
            "Healthy",
            json!([
                { "kind": "Deployment", "name": "checkout", "namespace": "demo", "status": "Synced" },
                { "kind": "Service", "name": "checkout", "namespace": "demo", "status": "Synced" }
            ]),
        ),
        object("demo-cart", "storefront", "OutOfSync", "Healthy", json!([])),
    ])
}

fn render_grid(apps: Vec<ArgoApplication>) -> String {
    let mut dom = VirtualDom::new_with_props(
        ArgoApplications,
        openkite_ui::argo_view::ArgoApplicationsProps {
            groups: group_by_project(apps),
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn render_drilldown(app: ArgoApplication) -> String {
    let mut dom = VirtualDom::new_with_props(
        ArgoDrilldown,
        openkite_ui::argo_view::ArgoDrilldownProps { app },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// Position of `needle` in `html`, panicking with the markup when it is missing — a failed
/// `find` is the assertion, so the message has to show what was rendered.
fn at(html: &str, needle: &str) -> usize {
    html.find(needle)
        .unwrap_or_else(|| panic!("{needle} missing from\n{html}"))
}

#[test]
fn grid_renders_the_repository_and_age_columns() {
    let html = render_grid(scenario());

    // Both columns are headers of the grid; dropping either one fails here.
    for column in ["Repository", "Age"] {
        assert!(
            html.contains(&format!("data-col-label=\"{column}\"")),
            "grid has no {column} column\n{html}"
        );
    }

    // The repository cell carries the source URL, in the mockup's `mono` cell class.
    assert!(
        html.contains("class=\"mono\">https://github.com/jomakori/openkite<"),
        "grid did not render the repository URL in a mono cell\n{html}"
    );
}

#[test]
fn grid_renders_the_exact_age_for_a_fixed_clock() {
    // Clock and creation timestamp are both fixed, so the age cell's value is asserted
    // exactly instead of only checking its shape — "0s" and "1y" would both have passed
    // the old shape-only check. `object()` hardcodes the creation timestamp to
    // 2024-06-01T00:00:00Z, so the fixed clock has to start from that same instant.
    let created = OffsetDateTime::parse("2024-06-01T00:00:00Z", &Rfc3339)
        .unwrap()
        .unix_timestamp();
    let object = object("demo-checkout", "checkout", "Synced", "Healthy", json!([]));
    let app = application_at(&object, created + 3 * 86_400 + 47);
    let html = render_grid(vec![app]);

    let age = &html[at(&html, "data-col=\"age\"")..];
    let value_at = at(age, "class=\"muted mono\">") + "class=\"muted mono\">".len();
    let age_value: String = age[value_at..]
        .chars()
        .take_while(|ch| *ch != '<')
        .collect();
    assert_eq!(
        age_value, "3d",
        "age cell did not render the exact value\n{html}"
    );
}

#[test]
fn grid_renders_name_namespace_project_sync_and_health() {
    let html = render_grid(scenario());

    // Header row carries the seven columns the ticket names.
    for column in ["Name", "Namespace", "Project", "Sync", "Health"] {
        assert!(
            html.contains(&format!("data-col-label=\"{column}\"")),
            "grid has no {column} column\n{html}"
        );
    }
    // And each cell of the checkout application.
    for cell in [
        ">demo-checkout<",
        ">argocd<",
        ">checkout<",
        ">Synced<",
        ">Healthy<",
    ] {
        assert!(html.contains(cell), "grid lost the {cell} cell\n{html}");
    }
    assert!(
        html.contains("href=\"/argocd/applications/demo-checkout\""),
        "the application name is not a link into its drilldown\n{html}"
    );
}

#[test]
fn grid_sorts_projects_then_applications() {
    let html = render_grid(scenario());

    let checkout = at(&html, "data-project=\"checkout\"");
    let storefront = at(&html, "data-project=\"storefront\"");
    assert!(
        checkout < storefront,
        "projects are not sorted: checkout must precede storefront\n{html}"
    );
    let cart = at(&html, "demo-cart");
    let search = at(&html, "demo-search");
    assert!(
        cart < search,
        "applications inside a project are not sorted by name\n{html}"
    );
}

#[test]
fn degraded_and_out_of_sync_rows_are_distinguishable() {
    let html = render_grid(scenario());

    // The row model's attention field drives a data attribute, so the grid's state is
    // readable from the markup for every row, not only the flagged ones.
    assert!(
        html.contains("data-id=\"argo/demo-search\" data-attention=\"danger\""),
        "the degraded application's row carries no danger marker\n{html}"
    );
    assert!(
        html.contains("data-id=\"argo/demo-cart\" data-attention=\"warn\""),
        "the out-of-sync application's row carries no warn marker\n{html}"
    );
    assert!(
        html.contains("data-id=\"argo/demo-checkout\" data-attention=\"none\""),
        "the healthy application's row is flagged anyway\n{html}"
    );

    // The chips keep the console's existing pill vocabulary.
    let degraded = &html[at(&html, "data-id=\"argo/demo-search\"")..];
    assert!(
        degraded.contains("class=\"pill danger\""),
        "a degraded health does not render the danger pill\n{html}"
    );
    let drifting = &html[at(&html, "data-id=\"argo/demo-cart\"")..];
    assert!(
        drifting.contains("class=\"pill warn\""),
        "an out-of-sync status does not render the warn pill\n{html}"
    );
}

#[test]
fn drilldown_lists_every_managed_resource_with_its_sync_state() {
    let app = applications(&[object(
        "demo-checkout",
        "checkout",
        "Synced",
        "Healthy",
        json!([
            { "kind": "Deployment", "name": "checkout", "namespace": "demo", "status": "Synced" },
            { "kind": "Service", "name": "checkout", "namespace": "demo", "status": "OutOfSync" }
        ]),
    )])
    .remove(0);
    let html = render_drilldown(app);

    // Where it syncs from and to.
    assert!(
        html.contains("1e0c4bd"),
        "drilldown lost the sync revision\n{html}"
    );
    assert!(
        html.contains(">demo<"),
        "drilldown lost the destination\n{html}"
    );
    // The frozen design's application inspector also shows Repository (openkite-console.js
    // kv('Repository', mono)), so the drilldown must answer the question the grid does.
    assert!(
        html.contains("<dt>Repository</dt><dd><span class=\"mono\">https://github.com/jomakori/openkite</span></dd>"),
        "drilldown lost the Repository row\n{html}"
    );

    // Every managed resource, with kind, name, namespace and its own sync state.
    for cell in ["Deployment", "Service", "checkout", "demo", "OutOfSync"] {
        assert!(html.contains(cell), "drilldown lost {cell}\n{html}");
    }
    assert_eq!(
        html.matches("data-resource-rows").count(),
        1,
        "the resource table is not the single managed-resources list\n{html}"
    );
    let rows = html.matches("data-id=\"Deployment/demo/checkout\"").count()
        + html.matches("data-id=\"Service/demo/checkout\"").count();
    assert_eq!(
        rows, 2,
        "drilldown did not render both managed resources\n{html}"
    );
    assert!(
        html.contains("2 resources, 1 out of sync"),
        "drilldown mis-summarises the drift\n{html}"
    );
}

#[test]
fn drilldown_without_status_resources_shows_a_real_empty_state() {
    let app = applications(&[object(
        "demo-new",
        "practice",
        "Synced",
        "Healthy",
        json!([]),
    )])
    .remove(0);
    let html = render_drilldown(app);

    assert!(
        html.contains("data-empty=\"resources\""),
        "no empty state marker for an application without resources\n{html}"
    );
    assert!(
        html.contains("No managed resources"),
        "the empty state has no heading\n{html}"
    );
    assert!(
        html.contains("An application that has never synced"),
        "the empty state does not explain itself\n{html}"
    );
    assert!(
        !html.contains("data-resource-rows"),
        "an empty application still renders a resource table\n{html}"
    );
    // The facts still render: an empty resource list is not an empty page.
    assert!(
        html.contains(">practice<"),
        "drilldown lost the project\n{html}"
    );
    assert!(
        html.contains("1e0c4bd"),
        "drilldown lost the revision\n{html}"
    );
}
