//! The settings sheet: it renders the picker, applies density, and a switch
//! changes the tokens the surfaces below it paint with — without a reload.

use dioxus::prelude::*;
use openkite_ui::settings::{
    builtin_themes, parse_zed_theme, Appearance, Density, Preference, Settings,
};
use openkite_ui::settings_view::{SettingsSheet, ThemeScope};
use openkite_ui::{NavLayout, Range};

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    settings: Settings,
    system: Appearance,
    open: bool,
    import_text: String,
    import_error: Option<String>,
    namespace: Option<String>,
    nav_layout: NavLayout,
}

#[component]
fn Harness(props: HarnessProps) -> Element {
    rsx! {
        ThemeScope { settings: props.settings.clone(), system: props.system,
            SettingsSheet {
                open: props.open,
                settings: props.settings.clone(),
                system: props.system,
                themes: builtin_themes(),
                import_text: props.import_text.clone(),
                import_error: props.import_error.clone(),
                namespaces: vec!["default".to_string(), "prod".to_string()],
                namespace: props.namespace.clone(),
                nav_layout: props.nav_layout,
                on_theme: move |_id: String| {},
                on_preference: move |_preference: Preference| {},
                on_density: move |_density: Density| {},
                on_import_text: move |_text: String| {},
                on_import: move |_| {},
                on_add_kubeconfig: move |_path: String| {},
                on_remove_kubeconfig: move |_path: String| {},
                on_namespace: Some(EventHandler::new(|_namespace: Option<String>| {})),
                on_nav_layout: Some(EventHandler::new(|_layout: NavLayout| {})),
                on_range: Some(EventHandler::new(|_range: Range| {})),
                on_overview_customize: Some(EventHandler::new(|_| {})),
                on_close: move |_| {},
            }
        }
    }
}

fn render(settings: Settings, open: bool) -> String {
    render_with(settings, Appearance::Dark, open)
}

fn render_with(settings: Settings, system: Appearance, open: bool) -> String {
    let props = HarnessProps {
        settings,
        system,
        open,
        import_text: String::new(),
        import_error: None,
        namespace: None,
        nav_layout: NavLayout::Nested,
    };
    let mut dom = VirtualDom::new_with_props(Harness, props);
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
fn a_closed_sheet_renders_nothing() {
    let html = render(Settings::default(), false);
    assert!(!html.contains("modal-body"), "{html}");
    assert!(!html.contains("setDlgScrim"), "{html}");
    assert!(!html.contains("Settings"), "{html}");
}

#[test]
fn the_sheet_is_a_centered_wide_modal_dialog() {
    let html = render(Settings::default(), true);
    assert!(html.contains(r#"id="setDlgScrim""#), "{html}");
    assert!(html.contains(r#"class="dlg-scrim""#), "{html}");
    assert!(html.contains(r#"class="dlg modal""#), "{html}");
    assert!(
        !html.contains(r#"id="dlgScrim""#),
        "the table confirm owns #dlgScrim"
    );
    assert!(html.contains(r#"role="dialog""#), "{html}");
    assert!(html.contains(r#"aria-modal="true""#), "{html}");
    assert!(
        !html.contains(r#"aria-label="Settings""#),
        "the heading names the dialog; no duplicate aria-label: {html}"
    );
    assert!(html.contains(r#"aria-labelledby="setDlgTitle""#), "{html}");
    assert!(html.contains("modal-head"), "{html}");
    assert!(html.contains("modal-body"), "{html}");
    assert!(html.contains("modal-actions"), "{html}");
    assert!(html.contains(r#"data-action="close-settings""#), "{html}");
    // The right-hand sheet is gone with the mockup deviation.
    assert!(!html.contains("set-pane"), "{html}");
    assert!(!html.contains("pane-head"), "{html}");
    assert!(!html.contains("pane-body"), "{html}");
    assert!(!html.contains("pane-foot"), "{html}");
}

#[test]
fn the_modal_takes_focus_so_the_keyboard_can_close_it() {
    let html = render(Settings::default(), true);
    assert!(html.contains(r#"tabindex="-1""#), "{html}");
    assert!(
        !html.contains("autofocus"),
        "focus is taken by the client effect, not an invalid div attribute: {html}"
    );
    assert!(html.contains(r#"data-settings="pane""#), "{html}");
    assert!(html.contains(r#"data-settings="scrim""#), "{html}");
    assert!(html.contains(r#"aria-label="Close settings""#), "{html}");
}

#[test]
fn all_twenty_four_themes_are_offered_in_one_list() {
    let html = render(Settings::default(), true);
    for id in [
        "frost-dark",
        "catppuccin-mocha",
        "everforest-dark",
        "dracula",
        "nord-dark",
        "gruvbox-dark",
        "tokyo-night",
        "solarized-dark",
        "monokai",
        "ayu-dark",
        "kanagawa-wave",
        "rose-pine",
    ] {
        assert!(
            html.contains(&format!(r#"data-theme-id="{id}""#)),
            "{id}: {html}"
        );
    }
    for id in [
        "frost",
        "catppuccin-latte",
        "one-light",
        "solarized-light",
        "gruvbox-light",
        "github-light",
        "ayu-light",
        "rose-pine-dawn",
        "kanagawa-lotus",
        "everforest-light",
        "quiet-light",
        "tokyo-day",
    ] {
        assert!(
            html.contains(&format!(r#"data-theme-id="{id}""#)),
            "{id}: {html}"
        );
    }
    assert_eq!(html.matches("theme-row").count(), 24, "{html}");
    assert!(!html.contains("theme-group"), "one flat list, no groups");
    // Appearance, one theme, one density, one sidebar layout, one time range.
    assert_eq!(html.matches(r#"aria-pressed="true""#).count(), 5, "{html}");
    assert!(html.contains(r#"class="theme-row on""#), "{html}");
}

#[test]
fn the_appearance_switch_offers_system_light_and_dark() {
    let html = render(Settings::default(), true);
    for option in ["system", "light", "dark"] {
        assert!(
            html.contains(&format!(r#"data-preference="{option}""#)),
            "{option}: {html}"
        );
    }
    assert!(
        html.contains(r#"data-preference="system" class="seg on""#)
            || html.contains(r#"class="seg on" data-preference="system""#),
        "{html}"
    );
}

#[test]
fn the_default_follows_the_system_and_paints_that_half_of_the_pair() {
    let dark = render_with(Settings::default(), Appearance::Dark, true);
    assert!(dark.contains(r#"data-theme="frost-dark""#), "{dark}");
    assert!(dark.contains(r#"data-appearance="dark""#), "{dark}");
    assert!(dark.contains("--bg:oklch(0.185 0.004 286)"), "{dark}");

    let light = render_with(Settings::default(), Appearance::Light, true);
    assert!(light.contains(r#"data-theme="frost""#), "{light}");
    assert!(light.contains(r#"data-appearance="light""#), "{light}");
    assert!(light.contains("--bg:oklch(0.971 0.003 286)"), "{light}");
}

#[test]
fn pinning_an_appearance_overrides_the_system_report() {
    let settings = Settings {
        preference: Preference::Light,
        ..Settings::default()
    };
    let html = render_with(settings, Appearance::Dark, true);
    assert!(html.contains(r#"data-theme="frost""#), "{html}");
    assert!(!html.contains(r#"data-theme="frost-dark""#), "{html}");
}

#[test]
fn switching_theme_changes_the_tokens_without_a_reload() {
    let mut settings = Settings::default();
    settings.set_theme("catppuccin-mocha");
    let html = render(settings, true);
    assert!(html.contains(r#"data-theme="catppuccin-mocha""#), "{html}");
    assert!(html.contains("--bg:oklch(0.243 0.030 284)"), "{html}");
    assert!(html.contains("--accent:oklch(0.766 0.111 260)"), "{html}");
}

#[test]
fn an_imported_theme_paints_its_own_colours() {
    let json =
        r##"{"themes":[{"name":"Imported","style":{"background":"#010203","text":"#fefefe"}}]}"##;
    let mut settings = Settings::default();
    settings.use_theme(parse_zed_theme(json).expect("theme"));
    let html = render(settings, true);
    assert!(html.contains(r#"data-theme="zed-imported""#), "{html}");
    assert!(html.contains("--bg:#010203"), "{html}");
    assert!(html.contains("--fg:#fefefe"), "{html}");
}

#[test]
fn compact_density_is_carried_on_the_scope() {
    let settings = Settings {
        density: Density::Compact,
        ..Settings::default()
    };
    let html = render(settings, true);
    assert!(html.contains(r#"data-density="compact""#), "{html}");
}

#[test]
fn shortcuts_are_listed_with_their_keys() {
    let html = render(Settings::default(), true);
    for action in [
        "Search and commands",
        "Toggle the log dock",
        "Refresh the view",
        "Close the overlay",
    ] {
        assert!(html.contains(action), "{action}: {html}");
    }
    assert!(html.contains("<kbd>mod+k</kbd>"), "{html}");
    assert!(html.contains("<kbd>esc</kbd>"), "{html}");
}

#[test]
fn kubeconfig_paths_are_listed_and_removable() {
    let settings = Settings {
        kubeconfig_paths: vec!["~/.kube/config".to_string(), "~/kube/prod.yaml".to_string()],
        ..Settings::default()
    };
    let html = render(settings, true);
    assert!(html.contains("~/.kube/config"), "{html}");
    assert!(html.contains("~/kube/prod.yaml"), "{html}");
    assert!(html.contains(r#"data-remove="~/kube/prod.yaml""#), "{html}");
    assert!(
        html.contains(r#"aria-label="Remove ~/kube/prod.yaml""#),
        "{html}"
    );
    assert!(
        html.contains(r#"placeholder="~/.kube/prod.yaml""#),
        "{html}"
    );
}

#[test]
fn settings_offer_the_default_time_range_and_overview_customize() {
    let html = render(Settings::default(), true);
    assert!(html.contains("set-range"), "{html}");
    assert!(html.contains("Default time range"), "{html}");
    for id in ["15m", "1h", "6h", "24h"] {
        assert!(
            html.contains(&format!(r#"data-default-range="{id}""#)),
            "missing range {id}: {html}"
        );
    }
    let hour = tag_containing(&html, r#"data-default-range="1h""#);
    assert!(hour.contains(r#"aria-pressed="true""#), "{hour}");
    let fifteen = tag_containing(&html, r#"data-default-range="15m""#);
    assert!(fifteen.contains(r#"aria-pressed="false""#), "{fifteen}");

    assert!(html.contains("set-overview"), "{html}");
    assert!(html.contains("Customize overview…"), "{html}");
    let customize = tag_containing(&html, r#"data-overview-customize="true""#);
    assert!(customize.contains("btn-primary"), "{customize}");

    let mut settings = Settings::default();
    settings.set_default_range(Range::OneDay);
    let chosen = render(settings, true);
    let day = tag_containing(&chosen, r#"data-default-range="24h""#);
    assert!(day.contains(r#"aria-pressed="true""#), "{day}");
    let hour = tag_containing(&chosen, r#"data-default-range="1h""#);
    assert!(hour.contains(r#"aria-pressed="false""#), "{hour}");
}

#[test]
fn the_import_field_and_error_are_rendered() {
    let props = HarnessProps {
        settings: Settings::default(),
        system: Appearance::Dark,
        open: true,
        import_text: "{\"themes\":[]}".to_string(),
        import_error: Some("That file carries no themes".to_string()),
        namespace: None,
        nav_layout: NavLayout::Nested,
    };
    let mut dom = VirtualDom::new_with_props(Harness, props);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains(r#"class="input mono set-import""#), "{html}");
    assert!(html.contains("Paste a Zed theme JSON file"), "{html}");
    assert!(html.contains("<h3>Zed theme</h3>"), "{html}");
    assert!(html.contains(r#"role="alert""#), "{html}");
    assert!(html.contains("That file carries no themes"), "{html}");
}

#[test]
fn every_row_previews_its_own_four_colours() {
    let html = render(Settings::default(), true);
    // Four dots per row: canvas, raised surface, ink, accent.
    assert_eq!(html.matches("class=\"theme-dot\"").count(), 96, "{html}");
    // Tokyo Night's row paints from its own tokens, not the active theme's.
    assert!(html.contains("background:oklch(0.226 0.021 280)"), "{html}");
    // The slotted presets say which slot they fill; the rest leave it blank.
    assert!(
        html.contains(r#"<span class="theme-slot">D</span>"#),
        "{html}"
    );
    assert!(
        html.contains(r#"<span class="theme-slot">L</span>"#),
        "{html}"
    );
}

#[test]
fn pinning_an_appearance_narrows_the_list_to_that_half() {
    let light = Settings {
        preference: Preference::Light,
        ..Settings::default()
    };
    let html = render(light, true);
    // Every dark preset is still listed, but dimmed and refused.
    assert!(html.contains(r#"class="theme-row off""#), "{html}");
    assert!(html.contains(r#"data-theme-mode="dark""#), "{html}");
    assert!(html.contains("disabled"), "{html}");

    let system = render(Settings::default(), true);
    assert!(!system.contains("theme-row off"), "{system}");
}

#[test]
fn the_footer_says_changes_apply_immediately() {
    let html = render(Settings::default(), true);
    assert!(html.contains("Changes apply immediately"), "{html}");
    assert!(html.contains("Done"), "{html}");
}

/// The glass is a layer, not a decoration on one panel: the same variables
/// drive the sidebar, the topbar, the settings pane and every menu, and they
/// stand down when the system asks for opacity.
#[test]
fn the_chrome_paints_from_one_glass_layer() {
    let css = include_str!("../assets/console.css");
    for variable in [
        "--glass-alpha",
        "--glass-blur",
        "--glass-edge",
        "--glass-hair",
        "--glass-shade",
    ] {
        assert!(css.contains(variable), "the glass layer defines {variable}");
    }
    for surface in [".set-pane{", ".dlg{", ".menu-pop{"] {
        let start = css.find(surface).expect("surface rule");
        let rule = &css[start..css[start..].find('}').expect("close") + start];
        assert!(
            rule.contains("backdrop-filter:var(--glass-blur)"),
            "{surface} blurs what is behind it"
        );
    }
    // A sheet that stops transmitting is an opaque panel with extra steps.
    for scope in [":root{", "  --glass:0.300 0.012 265;"] {
        let start = css.find(scope).expect("scope");
        let block = &css[start..css[start..].find('}').expect("close") + start];
        let alpha_at = block.find("--glass-alpha").expect("alpha token");
        let value = &block[alpha_at..];
        let value = &value[value.find(':').expect("colon") + 1..];
        let value = value[..value.find(';').expect("semicolon")].trim();
        let alpha: f32 = if let Some(fraction) = value.strip_prefix('.') {
            format!("0.{fraction}").parse().expect("alpha parses")
        } else {
            value.parse().expect("alpha parses")
        };
        assert!(
            alpha <= 0.6,
            "{scope} keeps the sheet under 60% paint, got {alpha}"
        );
    }
    // The sheet casts its shadow sideways, off the window: a vertical offset
    // reads as a pane floating above the content instead of beside it.
    for token in css.match_indices("--glass-drop:").map(|(i, _)| i) {
        let value = &css[token..];
        let value = &value[value.find(':').unwrap() + 1..];
        let value = value[..value.find(';').unwrap()].trim();
        assert!(
            value.starts_with('-') && value.split_whitespace().nth(1) == Some("0"),
            "the pane drop shadow is horizontal, got {value}"
        );
    }
    assert!(
        css.contains("@media (prefers-reduced-transparency: reduce)"),
        "glass falls back to an opaque surface"
    );
    assert!(
        css.contains("@media (prefers-contrast: more)"),
        "glass hands the edges to the ink colour"
    );
}

// The ladder only reads as depth while each rung outranks the one below it.
#[test]
fn the_surface_ladder_climbs_in_four_steps() {
    let css = include_str!("../assets/console.css");
    let blocks: Vec<&str> = css
        .match_indices("--fill:")
        .map(|(at, _)| {
            let open = css[..at].rfind('{').expect("block opens");
            let close = css[at..].find('}').expect("block closes") + at;
            &css[open..=close]
        })
        .collect();
    assert_eq!(blocks.len(), 2, "both appearances carry the ladder");
    for block in blocks {
        let alpha = |token: &str| -> f32 {
            let at = block.find(token).expect("token");
            let rest = &block[at + token.len()..];
            let value = &rest[..rest.find(';').expect("semicolon")];
            let painted = value.rsplit('/').next().expect("alpha");
            painted
                .trim()
                .trim_end_matches(')')
                .parse()
                .expect("alpha parses")
        };
        let (fill, surface, fill_hi, solid) = (
            alpha("--fill:"),
            alpha("--surface:"),
            alpha("--fill-hi:"),
            alpha("--surface-solid:"),
        );
        assert!(fill < surface, "fill {fill} sits under surface {surface}");
        assert!(
            surface < fill_hi,
            "fill-hi {fill_hi} lifts off surface {surface}"
        );
        assert!(
            fill_hi < solid,
            "surface-solid {solid} tops fill-hi {fill_hi}"
        );
    }
}

// One blur reads as pasted; three stacked layers read as depth.
#[test]
fn the_shadow_tiers_stack_three_layers() {
    let css = include_str!("../assets/console.css");
    for token in ["--shadow-rest:", "--shadow-hover:"] {
        let hits: Vec<&str> = css
            .match_indices(token)
            .map(|(at, _)| {
                let rest = &css[at + token.len()..];
                &rest[..rest.find(';').expect("semicolon")]
            })
            .collect();
        assert_eq!(hits.len(), 2, "{token} is defined once per appearance");
        for value in hits {
            assert_eq!(
                value.matches("rgba(").count(),
                3,
                "{token} stacks three layers: {value}"
            );
        }
    }
}

// The settings Sheet owns the third theme entry point and the navigation controls.
#[test]
fn navigation_section_lists_namespaces_and_renamed_layouts() {
    let html = render(Settings::default(), true);
    assert!(html.contains("set-navigation"), "{html}");
    assert!(html.contains(r#"data-settings="namespace""#), "{html}");
    assert!(html.contains("All namespaces"), "{html}");
    assert!(html.contains(r#"value="default""#), "{html}");
    assert!(html.contains(r#"value="prod""#), "{html}");
    assert!(html.contains(r#"data-layout="tree""#), "{html}");
    assert!(html.contains(r#"data-layout="grid""#), "{html}");
    assert!(html.contains(">Tree<"), "{html}");
    assert!(html.contains(">Tree-grid<"), "{html}");
    assert!(!html.contains(">Nested<"), "{html}");
    assert!(!html.contains(">Grid<"), "{html}");
}

#[test]
fn selected_namespace_shows_clear_and_grid_is_pressed() {
    let props = HarnessProps {
        settings: Settings::default(),
        system: Appearance::Dark,
        open: true,
        import_text: String::new(),
        import_error: None,
        namespace: Some("prod".to_string()),
        nav_layout: NavLayout::Grid,
    };
    let mut dom = VirtualDom::new_with_props(Harness, props);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("Clear namespace filter"), "{html}");
    assert!(html.contains(r#"value="prod" selected"#), "{html}");
    let grid_at = html.find(r#"data-layout="grid""#).expect("grid button");
    let tag_end = html[grid_at..].find('>').expect("grid tag close");
    let grid_tag = &html[grid_at..grid_at + tag_end];
    assert!(grid_tag.contains(r#"aria-pressed="true""#), "{grid_tag}");
}

// A card's edge is --border; the dividers inside it are hairlines.
#[test]
fn pane_dividers_are_hairlines() {
    let css = include_str!("../assets/console.css");
    for selector in [
        ".panel-head{",
        ".panel-title{",
        ".insp-tabs{",
        ".sub-tabs{",
        ".sheet-bar{",
        ".topn-head{",
    ] {
        let at = css
            .find(selector)
            .unwrap_or_else(|| panic!("{selector} exists"));
        let rule = &css[at..css[at..].find('}').expect("rule closes") + at];
        assert!(
            !rule.contains("border-bottom:1px solid var(--border)"),
            "{selector} divider is a hairline"
        );
    }
}
