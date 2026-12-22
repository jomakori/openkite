//! Render proof for the shell: the markup a browser receives, not just a compile.

use dioxus::prelude::*;
use openkite_ui::nav::{build_nav, coverage_gaps, entry_path, CATALOGUE, VIEWS};
use openkite_ui::shell::HistoryEntry;
use openkite_ui::{AppShell, AppShellProps, Connection, Counts, NavLayout, SearchOrb};

fn render(active: &str, counts: Counts) -> String {
    render_with(active, counts, Vec::new())
}

fn render_with(
    active: &str,
    counts: Counts,
    resources: Vec<openkite_ui::search_sheet::Resource>,
) -> String {
    render_state(
        active,
        counts,
        resources,
        NavLayout::Nested,
        Connection::Live,
        Vec::new(),
    )
}

fn render_state(
    active: &str,
    counts: Counts,
    resources: Vec<openkite_ui::search_sheet::Resource>,
    layout: NavLayout,
    connection: Connection,
    history: Vec<HistoryEntry>,
) -> String {
    let mut dom = VirtualDom::new_with_props(
        AppShell,
        AppShellProps {
            counts,
            active_path: active.to_string(),
            cluster: "prod-east".to_string(),
            connection,
            kinds: None,
            resources,
            on_settings: None,
            initial_settings: None,
            system: openkite_ui::Appearance::Dark,
            initial_nav_layout: layout,
            initial_history: history,
            on_settings_change: None,
            on_nav_layout_change: None,
            on_history_change: None,
            on_navigate: None,
            on_overview_customize: None,
            dock: rsx! {},
            children: rsx! { div { class: "page-body-stub", "page" } },
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn tag_containing<'a>(html: &'a str, needle: &str) -> &'a str {
    let at = html
        .find(needle)
        .unwrap_or_else(|| panic!("missing markup {needle} in {html}"));
    let start = html[..at].rfind('<').expect("tag opens before attribute");
    let end = html[at..].find('>').expect("tag closes") + at;
    &html[start..=end]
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

    // Closed by default: trigger announces state from the script (markup leaves it off so a
    // rerender cannot reset an open menu), clear and menu hidden.
    let btn = html.split(r#"id="nsPillBtn""#).nth(1).unwrap();
    let btn_tag = &btn[..btn.find('>').unwrap()];
    assert!(
        !btn_tag.contains("aria-expanded"),
        "the menu script owns aria-expanded: {btn_tag}"
    );
    let clear = html.split(r#"id="nsPillClear""#).nth(1).unwrap();
    assert!(clear[..clear.find('>').unwrap()].contains("hidden"));
    let menu = html.split(r#"id="nsMenu""#).nth(1).unwrap();
    assert!(menu[..menu.find('>').unwrap()].contains("hidden"));
    assert!(html.contains(r#"aria-checked="false""#));
}

#[test]
fn the_mobile_drawer_ships_the_hooks_its_script_drives() {
    let html = render("/overview", Counts::new());

    // The toggle is a disclosure: the script owns aria-expanded (seeded false on load and
    // after hydration), so a Dioxus rerender cannot hand it a hardcoded "false" mid-open.
    let toggle = html
        .split("class=\"icon-btn menu-toggle\"")
        .nth(1)
        .expect("a menu toggle");
    let toggle = &toggle[..toggle.find('>').unwrap_or(toggle.len())];
    assert!(
        !toggle.contains("aria-expanded"),
        "the drawer script owns aria-expanded: {toggle}"
    );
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

    // The filter box, its trigger and its popup menu must be gone entirely. The
    // `nav-controls` row stays: it now holds the Tree/Tree-grid switch.
    for anchor in [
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
        let row = format!(r#"data-nav-group="{group}""#);
        assert_eq!(
            html.matches(&row).count(),
            1,
            "expected exactly the nav section for {group} (no filter-menu row): {html}"
        );
    }
}

#[test]
fn sidebar_layout_switch_defaults_to_tree_grid_and_persists_the_choice() {
    let default_html = render_state(
        "/workloads/pods",
        Counts::new(),
        Vec::new(),
        NavLayout::default(),
        Connection::Live,
        Vec::new(),
    );
    assert_eq!(NavLayout::default(), NavLayout::Grid);
    let controls = tag_containing(&default_html, r#"class="seg-icons""#);
    assert!(controls.contains(r#"role="group""#));
    assert!(controls.contains(r#"aria-label="Menu layout""#));
    let tree = tag_containing(&default_html, r#"data-layout="tree""#);
    let grid = tag_containing(&default_html, r#"data-layout="grid""#);
    assert!(tree.contains(r#"aria-label="Tree layout""#), "{tree}");
    assert!(tree.contains(r#"aria-pressed="false""#), "{tree}");
    assert!(grid.contains(r#"aria-label="Tree-grid layout""#), "{grid}");
    assert!(grid.contains(r#"aria-pressed="true""#), "{grid}");
    assert!(default_html.contains("#i-tree"), "tree icon");
    assert!(default_html.contains("#i-treegrid"), "tree-grid icon");
    assert!(
        default_html.contains(r#"class="nav-cards""#),
        "the default layout renders compact tiles"
    );

    let nested_html = render_state(
        "/workloads/pods",
        Counts::new(),
        Vec::new(),
        NavLayout::Nested,
        Connection::Live,
        Vec::new(),
    );
    let tree = tag_containing(&nested_html, r#"data-layout="tree""#);
    let grid = tag_containing(&nested_html, r#"data-layout="grid""#);
    assert!(tree.contains(r#"aria-pressed="true""#), "{tree}");
    assert!(grid.contains(r#"aria-pressed="false""#), "{grid}");
    assert!(
        nested_html.contains(r#"class="nav-items""#),
        "Tree renders the row list"
    );
}

#[test]
fn shell_controls_cover_the_cluster_menu_breadcrumbs_and_theme_split() {
    let html = render("/workloads/pods", Counts::new());

    let cluster_btn = tag_containing(&html, r#"id="clusterBtn""#);
    for attr in [
        r#"aria-haspopup="menu""#,
        r#"aria-controls="clusterMenu""#,
        r#"data-menu-trigger="clusterMenu""#,
    ] {
        assert!(
            cluster_btn.contains(attr),
            "cluster trigger lost {attr}: {cluster_btn}"
        );
    }
    assert!(
        !cluster_btn.contains("aria-expanded"),
        "the menu script owns aria-expanded: {cluster_btn}"
    );
    let cluster_menu = tag_containing(&html, r#"id="clusterMenu""#);
    assert!(cluster_menu.contains(r#"role="menu""#), "{cluster_menu}");
    assert!(
        cluster_menu.contains(r#"data-menu-pop="clusterBtn""#),
        "{cluster_menu}"
    );
    assert!(cluster_menu.contains("hidden"), "{cluster_menu}");
    for anchor in [
        r#"data-cluster-search"#,
        r#"data-cluster-filter="prod-east Watching cluster""#,
        r#"data-cluster-empty"#,
        "Open cluster overview",
        "Manage kubeconfig paths",
    ] {
        assert!(html.contains(anchor), "cluster menu missing {anchor}");
    }
    let item = tag_containing(&html, r#"data-cluster="prod-east""#);
    assert!(item.contains(r#"role="menuitemradio""#), "{item}");
    assert!(item.contains(r#"aria-checked="true""#), "{item}");
    assert!(
        !html.contains("Add cluster…"),
        "dead mockup action stays out"
    );
    assert!(
        !html.contains("Emma Kline"),
        "no fabricated account identity"
    );
    assert!(
        !html.contains("staging-eu-west-1"),
        "no fabricated clusters"
    );

    let crumb_cluster = tag_containing(&html, r#"id="crumbCluster""#);
    for attr in [
        r#"aria-haspopup="menu""#,
        r#"aria-controls="clusterMenu""#,
        r#"data-menu-trigger="clusterMenu""#,
    ] {
        assert!(crumb_cluster.contains(attr), "cluster crumb lost {attr}");
    }
    for trigger in ["crumbSectionBtn", "crumbCurrentBtn"] {
        let tag = tag_containing(&html, &format!(r#"id="{trigger}""#));
        assert!(tag.contains(r#"aria-haspopup="menu""#), "{tag}");
        assert!(tag.contains(r#"aria-controls="crumbMenu""#), "{tag}");
        assert!(tag.contains(r#"data-menu-trigger="crumbMenu""#), "{tag}");
    }
    let crumb_menu = tag_containing(&html, r#"id="crumbMenu""#);
    assert!(crumb_menu.contains(r#"role="menu""#), "{crumb_menu}");
    assert!(
        crumb_menu.contains(r#"data-menu-pop="crumbSectionBtn""#),
        "{crumb_menu}"
    );
    let section = tag_containing(&html, r#"data-crumb-section="Workloads""#);
    assert!(section.contains(r#"href="/workloads/pods""#), "{section}");
    assert!(section.contains(r#"aria-checked="true""#), "{section}");
    let current = tag_containing(&html, r#"data-crumb-current="Pods""#);
    assert!(current.contains(r#"href="/workloads/pods""#), "{current}");
    assert!(current.contains(r#"aria-checked="true""#), "{current}");

    let split = tag_containing(&html, r#"class="theme-split topbar-extra""#);
    assert!(split.contains(r#"role="group""#), "{split}");
    assert!(split.contains(r#"aria-label="Theme""#), "{split}");
    let flip = tag_containing(&html, r#"id="themeFlip""#);
    assert!(flip.contains(r#"data-theme-flip="true""#), "{flip}");
    assert!(
        flip.contains(r#"aria-label="Switch to light mode""#),
        "default System resolves Dark on this build: {flip}"
    );
    let toggle = tag_containing(&html, r#"id="themeToggle""#);
    for attr in [
        r#"data-theme-toggle="true""#,
        r#"aria-haspopup="dialog""#,
        r#"aria-controls="themeMenu""#,
        r#"aria-label="Choose a theme""#,
        r#"data-menu-trigger="themeMenu""#,
    ] {
        assert!(
            toggle.contains(attr),
            "theme chooser trigger lost {attr}: {toggle}"
        );
    }
    assert!(
        !toggle.contains("aria-expanded"),
        "the menu script owns aria-expanded: {toggle}"
    );
    let theme_menu = tag_containing(&html, r#"id="themeMenu""#);
    assert!(theme_menu.contains(r#"role="dialog""#), "{theme_menu}");
    assert!(
        theme_menu.contains(r#"data-menu-pop="themeToggle""#),
        "{theme_menu}"
    );
    for mode in ["system", "light", "dark"] {
        assert!(
            html.contains(&format!(r#"data-tm-mode="{mode}""#)),
            "theme mode {mode}"
        );
    }
    assert!(html.contains("tm-seg"), "mode segmented control");
    assert!(html.contains(r#"data-tm-pal="frost"#), "light palette row");
    assert!(
        html.contains(r#"data-tm-pal="frost-dark"#),
        "dark palette row"
    );
}

#[test]
fn topbar_back_is_disabled_at_the_start_and_names_its_destination() {
    let fresh = render("/workloads/pods", Counts::new());
    let back = tag_containing(&fresh, r#"id="navBack""#);
    assert!(
        back.contains("disabled"),
        "fresh history disables Back: {back}"
    );
    assert!(back.contains("hidden"), "fresh history hides Back: {back}");
    assert!(back.contains(r#"aria-label="Back""#), "{back}");
    assert!(back.contains(r#"title="Back (Alt+←)""#), "{back}");
    assert!(back.contains(r#"data-back-path="""#), "{back}");

    let html = render_state(
        "/workloads/pods",
        Counts::new(),
        Vec::new(),
        NavLayout::Grid,
        Connection::Live,
        vec![HistoryEntry::new("/overview", "Overview")],
    );
    let back = tag_containing(&html, r#"id="navBack""#);
    assert!(!back.contains("disabled"), "history enables Back: {back}");
    assert!(!back.contains("hidden"), "history shows Back: {back}");
    assert!(back.contains(r#"aria-label="Back to Overview""#), "{back}");
    assert!(
        back.contains(r#"title="Back to Overview (Alt+←)""#),
        "{back}"
    );
    assert!(back.contains(r#"data-back-path="/overview""#), "{back}");
}

#[test]
fn offline_connection_is_visible_in_the_cluster_menu_without_fake_rows() {
    let html = render_state(
        "/workloads/pods",
        Counts::new(),
        Vec::new(),
        NavLayout::Grid,
        Connection::Offline,
        Vec::new(),
    );
    assert!(
        html.contains(r#"<small id="clusterMeta">Disconnected</small>"#),
        "offline label reaches the cluster button: {html}"
    );
    assert!(html.contains(r#"class="dot err""#), "offline tone");
    let item = tag_containing(&html, r#"data-cluster="prod-east""#);
    assert!(
        item.contains(r#"data-cluster-filter="prod-east Disconnected""#),
        "{item}"
    );
    assert!(item.contains(r#"aria-checked="true""#), "{item}");
    assert!(
        !html.contains("staging-eu-west-1"),
        "no mockup cluster fixture"
    );
    for cluster in ["prod-ap-south-1", "dev-kind", "minikube"] {
        assert!(!html.contains(cluster), "unexpected fake cluster {cluster}");
    }
}
