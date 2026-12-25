//! Drift gate for the add-tab menu: the frozen mockup JS, the rendered dock
//! markup and the generated stylesheet have to agree on the same contract.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use openkite_ui::logs::{AddMenuMode, DockAction, LogDock, PodChoice};
use openkite_ui::logs_view::{Dock, ADD_MENU_POSITION_SCRIPT};
use openkite_ui::HostCapabilities;

const MOCKUP_JS: &str = "docs/reference/opendesign-console/openkite-console.js";
const MOCKUP_CHARTS_CSS: &str = "docs/reference/opendesign-console/openkite-charts.css";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crate sits under crates/")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    fs::read_to_string(root().join(rel)).unwrap_or_else(|error| panic!("read {rel}: {error}"))
}

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    dock: LogDock,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_action = use_callback(|_: DockAction| {});
    rsx! { Dock { dock: props.dock.clone(), host: HostCapabilities::web(), on_action } }
}

fn render(dock: LogDock) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { dock });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn choice(name: &str, containers: &[&str]) -> PodChoice {
    PodChoice::new(&format!("pod/demo/{name}"), name, "demo").with_containers(containers)
}

fn workload_choice(kind: &str, workload: &str, pod: &str) -> PodChoice {
    PodChoice::new(&format!("deployment/demo/{workload}"), pod, "demo")
        .with_containers(&["app"])
        .with_workload(kind, workload)
        .with_subtitle(&format!("demo \u{00b7} {pod}"))
        .with_status("2/2")
}

fn open_menu() -> LogDock {
    let mut dock = LogDock::for_context("fixtures", "demo");
    dock.open = true;
    dock.set_choices(vec![
        choice("api-7d9c4f8b6-2xqzt", &["app"]),
        choice("worker-6b8f7d5c4-zz2lt", &["app"]),
        workload_choice("Deployments", "api", "api-7d9c4f8b6-2xqzt"),
    ]);
    assert!(dock.apply(DockAction::OpenAddMenu));
    dock
}

/// Class tokens from the frozen JS string literals inside the add-menu functions.
fn mockup_class_names(sections: &[&str]) -> BTreeSet<String> {
    let open = "class=\"";
    let close = "\"";
    let mut names = BTreeSet::new();
    for section in sections {
        let mut rest = *section;
        while let Some(at) = rest.find(open) {
            let after = &rest[at + open.len()..];
            let Some(end) = after.find(close) else {
                break;
            };
            let value = &after[..end];
            if !value.contains('\'') && !value.contains('+') {
                for token in value.split_whitespace() {
                    if token
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    {
                        names.insert(token.to_string());
                    }
                }
            }
            rest = &after[end..];
        }
    }
    names
}

fn class_attribute_values(html: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = html;
    let marker = "class=\"";
    while let Some(at) = rest.find(marker) {
        let after = &rest[at + marker.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        values.push(after[..end].to_string());
        rest = &after[end..];
    }
    values
}

#[test]
fn mockup_js_still_generates_the_add_menu_contract() {
    let js = read(MOCKUP_JS);
    let render_at = js
        .find("function amRender")
        .unwrap_or_else(|| panic!("{MOCKUP_JS} no longer defines function amRender"));
    let render_end = js[render_at..]
        .find("function amMark")
        .map(|offset| render_at + offset)
        .expect("amRender is followed by amMark in the mockup");
    let render_src = &js[render_at..render_end];

    let open_at = js
        .find("function openAddMenu")
        .unwrap_or_else(|| panic!("{MOCKUP_JS} no longer defines function openAddMenu"));
    let open_end = js[open_at..]
        .find("addTabBtn.addEventListener")
        .map(|offset| open_at + offset)
        .expect("openAddMenu is followed by the addTab listener in the mockup");
    let open_src = &js[open_at..open_end];

    for (marker, where_) in [
        (r#"class="am-modes""#, "openAddMenu"),
        (r#"data-mode="logs""#, "openAddMenu"),
        (r#"data-mode="shell""#, "openAddMenu"),
        (
            r#"placeholder="Search pods, deployments, jobs…""#,
            "openAddMenu",
        ),
        (r#"id="amList""#, "openAddMenu"),
        (r#"role="listbox""#, "openAddMenu"),
        (r#"class="am-foot""#, "openAddMenu"),
        (r#"class="cm-act""#, "openAddMenu"),
        (r#"data-new="term""#, "openAddMenu"),
        ("New terminal", "openAddMenu"),
        (r#"class="am-row""#, "amRender"),
        (r#"role="option""#, "amRender"),
        (r#"class="menu-group""#, "amRender"),
        (r#"class="am-main""#, "amRender"),
        (r#"class="am-l""#, "amRender"),
        (r#"class="am-s""#, "amRender"),
        ("No pod or workload matches", "amRender"),
        ("matchMedia", "openAddMenu"),
        ("(hover:hover)", "openAddMenu"),
        ("inp.focus()", "openAddMenu"),
    ] {
        let section = match where_ {
            "openAddMenu" => open_src,
            _ => render_src,
        };
        assert!(
            section.contains(marker),
            "mockup {where_} no longer emits {marker}; update docs/design-surfaces.md row 21 and this drift gate"
        );
    }

    let mockup_classes = mockup_class_names(&[open_src, render_src]);
    for required in [
        "am-search",
        "search-field",
        "am-modes",
        "am-list",
        "am-foot",
        "cm-act",
        "menu-group",
        "am-row",
        "am-main",
        "am-l",
        "am-s",
    ] {
        assert!(
            mockup_classes.contains(required),
            "mockup add-menu no longer declares class {required}; classes seen: {mockup_classes:?}"
        );
    }
    assert!(
        open_src.contains(r#"class="chip"#),
        "mockup openAddMenu no longer declares the .chip mode buttons"
    );

    let css = include_str!("../assets/console.css");
    for name in mockup_classes {
        assert!(
            css.contains(&format!(".{name}")),
            "mockup add-menu class .{name} is not styled in the generated console.css"
        );
    }
    assert!(
        css.contains(".chip"),
        "mockup add-menu uses .chip but the generated console.css does not style it"
    );
}

#[test]
fn rendered_add_menu_matches_the_mockup_structure() {
    let dock = open_menu();
    let html = render(dock.clone());

    assert!(
        html.contains(r#"class="row-menu add-menu""#),
        "add-menu must render with the mockup popup classes: {html}"
    );
    assert!(
        html.contains(r#"class="am-modes""#) && html.contains(r#"aria-label="Open as""#),
        "add-menu mode group is missing: {html}"
    );
    assert_eq!(
        html.matches("data-mode=\"").count(),
        2,
        "add-menu must render exactly two mode chips: {html}"
    );
    for (mode, active) in [("logs", true), ("shell", false)] {
        let marker = format!("data-mode=\"{mode}\"");
        let at = html
            .find(&marker)
            .unwrap_or_else(|| panic!("missing mode chip {marker}: {html}"));
        let start = html[..at].rfind("<button").unwrap_or(0);
        let end = html[at..]
            .find("</button>")
            .map(|offset| at + offset)
            .unwrap_or(html.len());
        let chip = &html[start..end];
        let pressed = if active { "true" } else { "false" };
        assert!(
            chip.contains(&format!("aria-pressed=\"{pressed}\"")),
            "mode chip {mode} aria-pressed must be {pressed}: {chip}"
        );
        let classes = class_attribute_values(chip);
        let is_active = classes
            .iter()
            .any(|value| value.split_whitespace().any(|token| token == "active"));
        assert_eq!(
            is_active, active,
            "mode chip {mode} active state drifted: {chip}"
        );
    }

    assert!(
        html.contains(r#"placeholder="Search pods, deployments, jobs…""#),
        "search placeholder drifted from the mockup: {html}"
    );
    assert!(
        html.contains(r#"class="am-list""#)
            && html.contains(r#"id="amList""#)
            && html.contains(r#"role="listbox""#),
        "add-menu list must be .am-list#amList[role=listbox]: {html}"
    );
    assert!(
        html.contains(r#"class="menu-group""#),
        "add-menu rows must be grouped by .menu-group: {html}"
    );
    assert!(
        html.contains("Pods") && html.contains("Deployments"),
        "add-menu groups must include Pods and Deployments: {html}"
    );

    let first_row_at = html
        .find(r#"class="am-row""#)
        .unwrap_or_else(|| panic!("add-menu renders no .am-row: {html}"));
    let row_start = html[..first_row_at].rfind("<button").unwrap_or(0);
    let row_end = html[first_row_at..]
        .find("</button>")
        .map(|offset| first_row_at + offset)
        .unwrap_or(html.len());
    let first_row = &html[row_start..row_end];
    for marker in [
        r#"role="option""#,
        r#"class="am-main""#,
        r#"class="am-l""#,
        r#"class="am-s""#,
    ] {
        assert!(
            first_row.contains(marker),
            "add-menu row is missing {marker}: {first_row}"
        );
    }

    let deploy_row = {
        let at = html
            .find(r#"id="am2""#)
            .unwrap_or_else(|| panic!("add-menu renders no workload row: {html}"));
        let start = html[..at].rfind("<button").unwrap_or(0);
        let end = html[at..]
            .find("</button>")
            .map(|offset| at + offset)
            .unwrap_or(html.len());
        &html[start..end]
    };
    for marker in [r#"class="pill success""#, r#"class="dot ok""#, ">2/2<"] {
        assert!(
            deploy_row.contains(marker),
            "workload status pill is missing {marker}: {deploy_row}"
        );
    }

    assert!(
        html.contains(r#"class="am-foot""#)
            && html.contains(r#"class="cm-act""#)
            && html.contains(r#"data-new="term""#)
            && html.contains("New terminal"),
        "add-menu footer must offer New terminal through .am-foot .cm-act: {html}"
    );

    for stale in [
        "am-pod",
        "am-group",
        "am-mode\"",
        "Shell \u{00b7}",
        "Logs \u{00b7}",
        "data-container=",
        "position:fixed;right:12px",
    ] {
        assert!(
            !html.contains(stale),
            "old add-menu markup returned ({stale}): {html}"
        );
    }

    let mut shell_mode = dock;
    assert!(shell_mode.apply(DockAction::SetAddMenuMode(AddMenuMode::Shell)));
    let shell_html = render(shell_mode);
    let shell_at = shell_html
        .find(r#"data-mode="shell""#)
        .expect("shell chip renders");
    let shell_start = shell_html[..shell_at].rfind("<button").unwrap_or(0);
    let shell_end = shell_html[shell_at..]
        .find("</button>")
        .map(|offset| shell_at + offset)
        .unwrap_or(shell_html.len());
    assert!(
        shell_html[shell_start..shell_end].contains(r#"aria-pressed="true""#),
        "Shell mode must press the shell chip: {shell_html}"
    );

    let mut empty = open_menu();
    assert!(empty.apply(DockAction::SetAddMenuQuery("zzz".to_string())));
    let empty_html = render(empty);
    assert!(
        empty_html.contains(r#"class="muted-note am-empty""#)
            && empty_html.contains("No pod or workload matches “zzz”."),
        "empty add-menu must render the mockup note: {empty_html}"
    );
}

#[test]
fn generated_console_css_styles_the_add_menu_and_drops_the_old_rules() {
    let css = include_str!("../assets/console.css");
    for needle in [
        ".am-search{",
        ".am-modes{",
        ".am-list{",
        ".am-row{",
        ".am-main{",
        ".am-l{",
        ".am-s{",
        ".am-foot{",
        ".cm-act{",
    ] {
        assert!(
            css.contains(needle),
            "generated console.css is missing the mockup rule {needle}"
        );
    }
    for stale in [
        ".am-pod",
        ".am-mode{",
        ".add-menu{position:fixed;right:12px;bottom:64px",
    ] {
        assert!(
            !css.contains(stale),
            "generated console.css still carries the old add-menu rule {stale}"
        );
    }
    let charts = read(MOCKUP_CHARTS_CSS);
    for stale in [".am-pod", ".am-mode{"] {
        assert!(
            !charts.contains(stale),
            "reference {MOCKUP_CHARTS_CSS} still carries the old add-menu rule {stale}"
        );
    }
}

#[test]
fn add_menu_position_script_anchors_to_the_live_add_tab() {
    for needle in [
        "#addTab",
        ".add-menu",
        "getBoundingClientRect",
        "offsetWidth",
        "offsetHeight",
        "window.innerWidth - w - 8",
        "r.bottom + h + 8 > window.innerHeight",
        "r.top - h - 4",
        "#amInput",
        "matchMedia",
        "(hover:hover)",
        "inp.focus()",
    ] {
        assert!(
            ADD_MENU_POSITION_SCRIPT.contains(needle),
            "ADD_MENU_POSITION_SCRIPT no longer places the menu against #addTab ({needle})"
        );
    }
}

/// OKT-333/426 regression: IBM Plex loads asynchronously, so a box measured before the real
/// face swaps in uses fallback-font metrics and understates `offsetHeight`. The script must
/// await `document.fonts.ready` before it reads `getBoundingClientRect`/`offsetHeight`, or the
/// fixed top offset it computes is stale by the time the taller real-font box renders, and the
/// menu's bottom edge pushes down past the `#addTab` anchor it is supposed to stay above.
#[test]
fn add_menu_position_script_waits_for_fonts_before_measuring() {
    assert!(
        ADD_MENU_POSITION_SCRIPT.trim_start().starts_with("(async () =>"),
        "ADD_MENU_POSITION_SCRIPT must be an async IIFE so it can await font load: {ADD_MENU_POSITION_SCRIPT}"
    );
    assert!(
        ADD_MENU_POSITION_SCRIPT.contains("document.fonts.ready"),
        "ADD_MENU_POSITION_SCRIPT must await document.fonts.ready before measuring the menu box, \
         or a font-load reflow after the IBM Plex faces swap in grows the menu past the \
         already-fixed top offset: {ADD_MENU_POSITION_SCRIPT}"
    );
    let ready_at = ADD_MENU_POSITION_SCRIPT
        .find("document.fonts.ready")
        .expect("checked above");
    let measure_at = ADD_MENU_POSITION_SCRIPT
        .find("getBoundingClientRect")
        .expect("checked above");
    assert!(
        ready_at < measure_at,
        "document.fonts.ready must be awaited BEFORE getBoundingClientRect/offsetHeight run, \
         not after: {ADD_MENU_POSITION_SCRIPT}"
    );
}
