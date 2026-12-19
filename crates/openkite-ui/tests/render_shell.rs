//! Render proof for the shell: the markup a browser receives, not just a compile.

use dioxus::prelude::*;
use openkite_ui::nav::{build_nav, coverage_gaps, entry_path, CATALOGUE, VIEWS};
use openkite_ui::{AppShell, AppShellProps, Connection, Counts, SearchOrb};

fn render(active: &str, counts: Counts) -> String {
    render_with(active, counts, Vec::new())
}

fn render_with(
    active: &str,
    counts: Counts,
    resources: Vec<openkite_ui::search_sheet::Resource>,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        AppShell,
        AppShellProps {
            counts,
            active_path: active.to_string(),
            cluster: "prod-east".to_string(),
            connection: Connection::Live,
            kinds: None,
            resources,
            on_settings: None,
            initial_settings: None,
            system: openkite_ui::Appearance::Dark,
            initial_nav_layout: openkite_ui::NavLayout::Nested,
            on_settings_change: None,
            on_nav_layout_change: None,
            dock: rsx! {},
            children: rsx! { div { class: "page-body-stub", "page" } },
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

#[test]
fn shell_renders_every_surface_anchor() {
    let html = render(
        "/workloads/pods",
        Counts::new().with("pods", 12).with("secrets", 3),
    );

    for anchor in [
        "class=\"app\"",
        "class=\"sidebar\"",
        "class=\"brand\"",
        "class=\"brand-mark\"",
        "class=\"brand-word\"",
        "class=\"cluster-btn\"",
        "class=\"nav\"",
        "class=\"nav-section\"",
        "class=\"nav-group\"",
        "class=\"nav-items\"",
        "class=\"nav-item",
        "class=\"nav-badge\"",
        "class=\"sidebar-footer\"",
        "class=\"foot-row\"",
        "class=\"foot-meta\"",
        "class=\"profile-btn\"",
        "class=\"profile-text\"",
        "class=\"version\"",
        "class=\"status-line\"",
        "class=\"bottom-nav\"",
        "class=\"bottom-tab",
        "class=\"topbar\"",
        "id=\"searchOrb\"",
        "class=\"breadcrumbs\"",
        "class=\"crumb-cluster\"",
        "class=\"crumb-trail\"",
        "class=\"dot ok\"",
        "class=\"main\"",
    ] {
        assert!(html.contains(anchor), "shell is missing {anchor}");
    }
}

#[test]
fn nav_sections_are_a_group_header_over_a_row_list() {
    let html = render("/workloads/pods", Counts::new());
    // Header button, then the grid that follows it in the markup the collapse script reads.
    let group = html
        .find("class=\"nav-group\"")
        .expect("a nav group header");
    let list = html.find("class=\"nav-items\"").expect("a nav row list");
    assert!(group < list, "the group header comes before its list");
    assert!(
        html.contains("aria-expanded=\"true\""),
        "the group header states whether it is open"
    );
    assert!(
        html.contains("#i-chevron"),
        "the group header carries the chevron the sheet rotates"
    );
}

#[test]
fn the_footer_is_two_rows_and_still_reports_the_connection() {
    let html = render("/workloads/pods", Counts::new());
    let row = html.find("class=\"foot-row\"").expect("a profile row");
    let meta = html.find("class=\"foot-meta\"").expect("a meta row");
    assert!(row < meta, "the profile row sits above the meta row");
    assert!(html.contains("class=\"avatar sm\""), "the cluster avatar");
    assert!(
        html.contains("#i-settings"),
        "the footer keeps its settings control"
    );
    assert!(
        html.contains("Watching cluster"),
        "the footer still names the watch state"
    );
    assert!(
        html.contains("class=\"dot ok\""),
        "the footer still carries the connection tone"
    );
}

#[test]
fn every_bottom_tab_pairs_an_icon_with_a_label() {
    let html = render("/workloads/pods", Counts::new());
    // One tab is a route; the second is the dock switch the mockup wires as `#dockTab`.
    let links = html.matches("<a class=\"bottom-tab").count();
    let switches = html.matches("<button class=\"bottom-tab\"").count();
    assert_eq!(
        (links, switches),
        (1, 1),
        "two tabs in the mockup's order, the last one a switch: {html}"
    );
    for label in ["Workloads", "Console"] {
        assert!(
            html.contains(&format!("<span>{label}</span>")),
            "missing tab label {label}"
        );
    }
    for icon in ["#i-workloads", "#i-dock"] {
        assert!(html.contains(icon), "missing tab icon {icon}");
    }
}

#[test]
fn shell_renders_one_nav_item_per_sidebar_catalogue_kind() {
    let html = render("/overview", Counts::new());
    for entry in build_nav(CATALOGUE, VIEWS)
        .iter()
        .flat_map(|g| g.sidebar_entries())
    {
        // The active row carries the `active` class, so accept either form of the row class.
        let plain = format!("class=\"nav-item\" href=\"{}\"", entry.path);
        let active = format!("class=\"nav-item active\" href=\"{}\"", entry.path);
        assert!(
            html.contains(&plain) || html.contains(&active),
            "missing nav item for {}",
            entry.path
        );
    }
    // Definitions kinds stay routed but collapse to the Definitions landing row in the sidebar.
    for kind in CATALOGUE.iter().filter(|kind| kind.group == "Definitions") {
        let path = entry_path(kind.group, kind.key.as_ref());
        let item = format!("class=\"nav-item\" href=\"{path}\"");
        assert_eq!(
            html.contains(&item),
            kind.key == "crds",
            "unexpected sidebar visibility for {path}"
        );
    }
}

#[test]
fn badges_come_from_counts_not_from_rows() {
    let counts = Counts::new().with("pods", 12).with("secrets", 3);
    let html = render("/workloads/pods", counts);
    assert!(html.contains(">12<"), "pod badge missing");
    assert!(html.contains(">3<"), "secret badge missing");
    // Only the nav badges are under test; the search sheet prints a real zero for a scope
    // that has nothing to show, and that zero is information rather than a missing badge.
    let mut rest = html.as_str();
    while let Some(at) = rest.find(r#"class="nav-badge""#) {
        let window = &rest[at..(at + 80).min(rest.len())];
        assert!(
            !window.contains(">0<"),
            "a kind with no count renders no badge, not a zero: {window}"
        );
        rest = &rest[at + 15..];
    }
}

#[test]
fn counts_frame_alone_keeps_nav_complete() {
    // A shell fed only counts must still show every sidebar row and route.
    let html = render("/overview", Counts::new().with("pods", 7));
    let groups = build_nav(CATALOGUE, VIEWS);
    assert!(coverage_gaps(CATALOGUE, &groups).is_empty());
    for entry in groups.iter().flat_map(|g| g.sidebar_entries()) {
        assert!(
            html.contains(entry.label.as_str()),
            "missing label {}",
            entry.label
        );
    }
    // Kinds outside the sidebar rows are still routed by the nav tree.
    let routed: std::collections::BTreeSet<&str> = groups
        .iter()
        .flat_map(|g| g.entries.iter())
        .filter_map(|e| e.badge_kind.as_deref())
        .collect();
    for kind in CATALOGUE {
        assert!(routed.contains(kind.key.as_ref()), "unrouted {}", kind.key);
    }
}

#[test]
fn active_route_is_marked_and_breadcrumbs_follow_it() {
    let html = render("/workloads/pods", Counts::new());
    assert!(
        html.contains("aria-current=\"page\""),
        "active row not marked"
    );
    assert!(html.contains(">Pods<"), "breadcrumb leaf missing");
    assert!(html.contains(">Workloads<"), "breadcrumb section missing");
}

#[test]
fn the_gear_is_the_last_control_in_the_topbar() {
    let html = render("/workloads/pods", Counts::new());
    let actions = html
        .split(r#"class="topbar-actions""#)
        .nth(1)
        .expect("the topbar has an action cluster");
    let cluster = &actions[..actions.find("</header>").unwrap_or(actions.len())];
    let gear = cluster
        .find(r#"data-action="settings""#)
        .expect("a settings button");
    let search = cluster.find(r#"id="searchOrb""#).expect("the search orb");
    assert!(gear > search, "settings sits right of search: {cluster}");
    assert!(cluster.contains(r#"aria-label="Settings""#), "{cluster}");
    assert!(cluster.contains("#i-settings"), "{cluster}");
}

#[test]
fn the_topbar_carries_the_global_namespace_filter() {
    use openkite_ui::search_sheet::Resource;

    let resources = vec![
        Resource::new("Pods", "prod", "api-1", "/workloads/pods"),
        Resource::new("Pods", "default", "web-1", "/workloads/pods"),
    ];
    let html = render_with("/workloads/pods", Counts::new(), resources);
    for anchor in [
        r#"class="ns-pill""#,
        r#"id="nsPill""#,
        r#"data-od-id="ns-filter""#,
        r#"id="nsPillBtn""#,
        r#"aria-haspopup="menu""#,
        r#"aria-controls="nsMenu""#,
        r#"data-menu-trigger="nsMenu""#,
        "#i-filter",
        ">Namespaces<",
        r#"id="nsPillClear""#,
        r#"aria-label="Clear namespace filter""#,
        r#"id="nsMenu""#,
        r#"class="menu-pop ns-menu""#,
        r#"data-menu-pop="nsPillBtn""#,
        r#"id="nsmSearch""#,
        "Search namespaces…",
        r#"data-nsm="default""#,
        r#"data-nsm="prod""#,
        "Applies to every page",
    ] {
        assert!(html.contains(anchor), "namespace filter missing {anchor}");
    }

    // Pill first, then the untouched search orb, with the gear still last.
    let actions = html
        .split(r#"class="topbar-actions""#)
        .nth(1)
        .expect("the topbar has an action cluster");
    let topbar = &actions[..actions.find("</header>").unwrap_or(actions.len())];
    let pill = topbar.find(r#"id="nsPill""#).expect("the ns pill");
    let orb = topbar.find(r#"id="searchOrb""#).expect("the search orb");
    let gear = topbar
        .find(r#"data-action="settings""#)
        .expect("a settings button");
    assert!(pill < orb && orb < gear, "topbar order drifted: {topbar}");

    // Closed by default: trigger announced as closed, clear and menu hidden.
    let btn = html.split(r#"id="nsPillBtn""#).nth(1).unwrap();
    assert!(btn[..btn.find('>').unwrap()].contains(r#"aria-expanded="false""#));
    let clear = html.split(r#"id="nsPillClear""#).nth(1).unwrap();
    assert!(clear[..clear.find('>').unwrap()].contains("hidden"));
    let menu = html.split(r#"id="nsMenu""#).nth(1).unwrap();
    assert!(menu[..menu.find('>').unwrap()].contains("hidden"));
    assert!(html.contains(r#"aria-checked="false""#));
}

#[test]
fn the_mobile_drawer_ships_the_hooks_its_script_drives() {
    let html = render("/overview", Counts::new());

    // The toggle is a disclosure: the script owns aria-expanded, the markup must start it
    // closed and advertise that a layer opens from it.
    let toggle = html
        .split("class=\"icon-btn menu-toggle\"")
        .nth(1)
        .expect("a menu toggle");
    let toggle = &toggle[..toggle.find('>').unwrap_or(toggle.len())];
    assert!(toggle.contains("aria-expanded=\"false\""), "{toggle}");
    assert!(toggle.contains("aria-haspopup=\"true\""), "{toggle}");

    // The grip is the drag affordance inside the rail, decorative for assistive tech.
    let grip = html
        .split("class=\"menu-handle\"")
        .nth(1)
        .expect("a drawer grip");
    assert!(grip.contains("aria-hidden=\"true\""), "{grip}");
    assert!(grip.contains("class=\"mh-bar\""), "{grip}");

    // The scrim is the pointer path out, so it is a real button with a name.
    let backdrop = html
        .split("class=\"sidebar-backdrop\"")
        .nth(1)
        .expect("a drawer scrim");
    assert!(
        backdrop.contains("aria-label=\"Close navigation\""),
        "{backdrop}"
    );
}

fn render_orb(open: bool) -> String {
    // The harness supplies the callback from inside a component scope: `EventHandler::new` is a
    // runtime API, so a test cannot mint one outside a render.
    #[component]
    fn Harness(open: bool) -> Element {
        rsx! {
            SearchOrb { open, on_open: move |_| {} }
        }
    }
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { open });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// The orb is a disclosure over the sheet, so it has to name the dialog it opens and report
/// whether that dialog is showing. Both states are rendered here because a button that only
/// ever says "false" looks correct in a screenshot and lies to a screen reader.
#[test]
fn the_search_orb_is_a_disclosure_over_the_search_sheet() {
    for (open, state) in [(false, "false"), (true, "true")] {
        let html = render_orb(open);
        for anchor in [
            r#"id="searchOrb""#,
            r#"class="icon-btn search-btn""#,
            r#"type="button""#,
            r#"aria-controls="searchSheet""#,
            r#"aria-label="Search. Press slash or Control K""#,
            r#"title="Search  ( / )""#,
            r#"data-search-open="true""#,
            "#i-search",
        ] {
            assert!(
                html.contains(anchor),
                "search orb is missing {anchor}: {html}"
            );
        }
        let expanded = format!("aria-expanded=\"{state}\"");
        assert!(
            html.contains(&expanded),
            "search orb must say {expanded}: {html}"
        );
    }
}

#[test]
fn nav_filter_box_is_gone_but_categories_still_render() {
    let html = render("/workloads/pods", Counts::new().with("pods", 12));

    // The filter box, its trigger and its popup menu must be gone entirely.
    for anchor in [
        "nav-controls",
        "nav-filter-btn",
        "navFilterBtn",
        "navFilterMenu",
        "nav-filter-menu",
        "Menu categories",
        "All categories",
    ] {
        assert!(
            !html.contains(anchor),
            "filter box leftover {anchor}: {html}"
        );
    }

    // Category grouping itself stays: one `nav-section` per catalogue group, each still
    // carrying its group name (other code, e.g. the Definitions star toggle, keys off it).
    let mut groups: Vec<&str> = CATALOGUE.iter().map(|kind| kind.group).collect();
    groups.sort_unstable();
    groups.dedup();
    assert!(groups.len() > 1, "the sidebar needs more than one category");
    for group in groups {
        let row = format!(r#"data-nav-group="{}""#, group);
        assert_eq!(
            html.matches(&row).count(),
            1,
            "expected exactly the nav section for {group} (no filter-menu row): {html}"
        );
    }
}
