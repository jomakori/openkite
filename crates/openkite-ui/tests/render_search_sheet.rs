//! Render tests for the search sheet: landmarks, aria wiring, scopes, keys, empty states.

use dioxus::prelude::*;
use openkite_ui::search_sheet::{
    Act, Key, Row, Scope, Sheet, Target, EMPTY_QUERY, JUMP_TO, NO_MATCH, QUICK_ACTIONS, RELOAD,
};
use openkite_ui::search_sheet_view::{scripts, SearchSheet, CLOSE_FOCUS, OPEN_FOCUS, PRELUDE};
use openkite_ui::shell::row_selector;

fn targets() -> Vec<Target> {
    vec![
        Target::new(
            Scope::Clusters,
            "clusters",
            "prod-eks",
            "prod-eks",
            "cluster · nodes",
            "/nodes",
        ),
        Target::new(
            Scope::Menu,
            "/config/configmaps",
            "ConfigMaps",
            "ConfigMaps",
            "Config · prod-eks",
            "/config/configmaps",
        ),
        Target::new(
            Scope::Menu,
            "/network/services",
            "Services",
            "Services",
            "Network · prod-eks",
            "/network/services",
        ),
        {
            // A resource target names the object: the page alone is what opened empty drawers.
            let mut target = Target::new(
                Scope::Resources,
                "Pods",
                "api-7d9",
                "api-7d9",
                "Pods · prod",
                "/workloads/pods",
            );
            target.namespace = "prod".to_owned();
            target
        },
        Target::new(
            Scope::Actions,
            "action-refresh",
            "Refresh resources",
            "Refresh resources",
            "Action",
            RELOAD,
        ),
    ]
}

/// The state a test wants, applied the way the shell applies it. Props need `PartialEq`,
/// and `Sheet` is a live index, so tests pass the intent and rebuild the sheet from it.
#[derive(Clone, PartialEq, Debug)]
struct Seed {
    open: bool,
    query: String,
    scope: Scope,
    active: usize,
    targets: usize,
}

impl Seed {
    fn closed() -> Self {
        Self {
            open: false,
            query: String::new(),
            scope: Scope::All,
            active: 0,
            targets: 5,
        }
    }

    fn opened(query: &str) -> Self {
        Self {
            open: true,
            query: query.to_owned(),
            ..Self::closed()
        }
    }

    fn sheet(&self) -> Sheet {
        let mut all = targets();
        all.truncate(self.targets);
        let mut sheet = Sheet::new(all);
        if self.open {
            sheet.open();
        }
        sheet.type_query(&self.query);
        sheet.commit_if(&self.query);
        sheet.set_scope(self.scope);
        for _ in 0..self.active {
            sheet.move_by(1);
        }
        sheet
    }
}

#[allow(non_snake_case)]
fn Harness(props: Seed) -> Element {
    let sheet = props.sheet();
    let state = &sheet;
    rsx! {
        SearchSheet {
            open: state.is_open(),
            query: state.draft().to_owned(),
            active_id: state.active_id().unwrap_or_default(),
            chips: state.chips(),
            groups: state.groups(),
            empty: state.empty_state().map(str::to_owned),
            on_input: move |_: String| {},
            on_scope: move |_: Scope| {},
            on_key: move |_: Key| {},
            on_accept: move |_: Row| {},
            on_close: move |_: ()| {},
        }
    }
}

fn render(seed: Seed) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, seed);
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

#[test]
fn the_sheet_keeps_its_landmarks_in_the_document_while_closed() {
    let html = render(Seed::closed());
    for landmark in [
        "search-sheet",
        "sheet-results",
        "sheet-scopes",
        "sheet-foot",
    ] {
        assert!(html.contains(landmark), "missing {landmark}: {html}");
    }
    assert!(html.contains(r#"role="dialog""#), "{html}");
    assert!(html.contains(r#"aria-modal="true""#), "{html}");
    assert!(
        html.contains(r#"aria-labelledby="searchSheetTitle""#),
        "{html}"
    );
    // Closed, but present: the shortcut can open it without a round trip.
    assert!(html.contains(r#"aria-hidden="true""#), "{html}");
}

#[test]
fn opening_flips_aria_hidden_and_marks_the_dialog_open() {
    let html = render(Seed::opened(""));
    assert!(html.contains(r#"aria-hidden="false""#), "{html}");
    assert!(html.contains("search-sheet open"), "{html}");
    assert!(html.contains(r#"aria-expanded="true""#), "{html}");
}

#[test]
fn an_empty_query_lists_quick_actions_above_the_pages() {
    let seed = Seed::opened("");
    let sheet = seed.sheet();
    let html = render(seed);
    assert!(
        !html.contains(EMPTY_QUERY),
        "empty prompt shown with rows: {html}"
    );
    for label in [QUICK_ACTIONS, JUMP_TO] {
        assert!(
            html.contains(&format!(">{label}</span>")),
            "no group {label}: {html}"
        );
    }
    // The resting list is the action plus the nav tree, not the cluster and page rows.
    assert_eq!(sheet.rows().len(), 3, "{:?}", sheet.groups());
    assert!(html.contains(r#"role="listbox""#), "{html}");
    assert!(html.contains(r#"role="option""#), "{html}");
    assert!(!html.contains(r#"/nodes"#), "cluster row listed: {html}");
}

#[test]
fn the_scope_chips_are_five_plain_labels_one_pressed() {
    let seed = Seed {
        scope: Scope::Menu,
        ..Seed::opened("")
    };
    let html = render(seed);
    for (label, key) in [
        ("All", "all"),
        ("Menu", "menu"),
        ("Resources", "res"),
        ("Clusters", "cluster"),
        ("Actions", "action"),
    ] {
        assert!(
            html.contains(&format!(r#"data-scope="{key}""#)),
            "missing chip {label}: {html}"
        );
        assert!(
            html.contains(&format!(r#">{label}</button>"#)),
            "chip {label} is not its bare label: {html}"
        );
    }
    assert!(
        html.contains(r#"data-scope="menu" aria-pressed="true""#),
        "active chip is not pressed: {html}"
    );
    // Counts belonged to the payload index; the mockup chips carry the label only.
    assert!(
        !html.contains("ns-n"),
        "a chip or heading still counts: {html}"
    );
}

#[test]
fn a_scope_filter_narrows_groups_to_one_family() {
    let seed = Seed {
        scope: Scope::Menu,
        ..Seed::opened("")
    };
    let sheet = seed.sheet();
    let groups = sheet.groups();
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].scope, Scope::Menu);
    assert_eq!(groups[0].label, "Menu");
    assert_eq!(groups[0].rows.len(), 2, "{groups:?}");
    let html = render(seed);
    // Chips always list every family; only the result groups narrow.
    assert_eq!(html.matches(r#"class="sr-group""#).count(), 1, "{html}");
    assert!(!html.contains("/nodes"), "{html}");
}

#[test]
fn keyboard_navigation_moves_the_active_id_and_home_end_jump() {
    let seed = Seed::opened("");
    let mut sheet = seed.sheet();
    let ids: Vec<String> = sheet.rows().iter().map(|row| row.id.clone()).collect();
    assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));

    let html = render(seed.clone());
    assert!(
        html.contains(&format!(r#"aria-activedescendant="{}""#, ids[0])),
        "{html}"
    );

    sheet.press(Key::Next);
    assert_eq!(sheet.active_id().as_deref(), Some(ids[1].as_str()));
    let moved = Seed {
        active: 1,
        ..seed.clone()
    };
    let html = render(moved);
    assert!(html.contains(&format!(r#"id="{}""#, ids[1])), "{html}");
    assert!(
        html.contains(&format!(r#"aria-activedescendant="{}""#, ids[1])),
        "{html}"
    );

    sheet.press(Key::Last);
    assert_eq!(
        sheet.active_id().as_deref(),
        Some(ids[ids.len() - 1].as_str())
    );
    sheet.press(Key::First);
    assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));
    // Movement clamps at the ends instead of wrapping, so holding Up never jumps to the
    // bottom of a long list.
    sheet.press(Key::Prev);
    assert_eq!(sheet.active_id().as_deref(), Some(ids[0].as_str()));
    sheet.press(Key::Last);
    sheet.press(Key::Next);
    assert_eq!(
        sheet.active_id().as_deref(),
        Some(ids[ids.len() - 1].as_str())
    );
}

#[test]
fn enter_emits_the_route_of_the_active_row() {
    let mut sheet = Seed {
        scope: Scope::Menu,
        ..Seed::opened("")
    }
    .sheet();
    let rows = sheet.rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    sheet.press(Key::Next);
    let route = sheet.press(Key::Accept).expect("the active row");
    assert_eq!(route.href, rows[1].href, "{rows:?}");
    // Escape closes; a closed sheet accepts nothing.
    sheet.press(Key::Close);
    assert!(!sheet.is_open());
    assert!(
        sheet.press(Key::Accept).is_none(),
        "closed sheet still accepts"
    );
}

/// A resource hit names the object it stands for, and accepting it opens *that row* — the
/// defect was an inspector whose header read `—ConfigMap` with no name, no namespace and no
/// selected row, because the sheet only ever handed the shell a route.
#[test]
fn a_resource_hit_selects_its_row_instead_of_opening_an_empty_inspector() {
    let seed = Seed {
        scope: Scope::Resources,
        ..Seed::opened("")
    };
    let mut sheet = seed.sheet();
    let rows = sheet.rows();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].name, "api-7d9");
    assert_eq!(rows[0].namespace, "prod");

    let accepted = sheet.press(Key::Accept).expect("the active row");
    assert_eq!(
        accepted.act(),
        Act::Inspect {
            href: "/workloads/pods".to_owned(),
            namespace: "prod".to_owned(),
            name: "api-7d9".to_owned(),
        },
        "a resource row must carry its object, not only its page"
    );
    // The shell spends that identity as a row click, and the selector is what it clicks.
    assert_eq!(
        row_selector("prod", "api-7d9"),
        r#"tbody tr[data-name="api-7d9"][data-namespace="prod"]"#
    );
}

#[test]
fn a_miss_explains_itself_instead_of_listing_nothing() {
    let seed = Seed::opened("zzzz-no-such-thing");
    let sheet = seed.sheet();
    assert!(sheet.rows().is_empty(), "{:?}", sheet.rows());
    let html = render(seed);
    assert!(html.contains(NO_MATCH), "{html}");
    assert!(html.contains(r#"class="sr-empty""#), "{html}");
    assert!(!html.contains(r#"class="sr-row""#), "{html}");
}

#[test]
fn an_empty_query_with_no_targets_prompts_instead_of_showing_a_miss() {
    let seed = Seed {
        targets: 0,
        ..Seed::opened("")
    };
    let html = render(seed);
    assert!(html.contains(EMPTY_QUERY), "{html}");
    assert!(!html.contains(NO_MATCH), "{html}");
}

/// The document carries the sheet twice once the client mounts: the server-rendered copy in
/// `#ok-shell` (the no-JS fallback, retired by the hydration client) and the live one in
/// `#ok-shell-root`. `getElementById('searchSheet')` answers with the first of the two — the
/// inert one — which is exactly why Cmd/Ctrl-K used to open nothing. The SSR copy must stay,
/// so this pins the resolver contract instead of a single-id invariant: every sheet lookup
/// starts inside `#ok-shell-root` and only falls back to the last match in the document.
///
/// The script strings are the unit; the click/focus behaviour they drive is verified in a
/// real browser, which no `cargo test` here can host.
#[test]
fn the_shortcut_resolves_the_live_sheet_not_the_ssr_copy() {
    // Two copies in one document: the duplicate this defect is about, reproduced.
    let ssr = render(Seed::closed());
    let live = render(Seed::closed());
    let document =
        format!("<div id=\"ok-shell\">{ssr}</div><div id=\"ok-shell-root\">{live}</div>");
    assert_eq!(
        document.matches(r#"id="searchSheet""#).count(),
        2,
        "the fixture must reproduce the duplicated id"
    );
    let ssr_at = document.find(r#"id="searchSheet""#).expect("SSR sheet");
    let root_at = document.find(r#"id="ok-shell-root""#).expect("live root");
    let live_at = document.rfind(r#"id="searchSheet""#).expect("live sheet");
    assert!(
        ssr_at < root_at && root_at < live_at,
        "the live sheet is not inside #ok-shell-root"
    );

    // Primary lookup: inside the live root. Fallback: last match, for an SSR-only page.
    assert!(
        PRELUDE.contains("getElementById('ok-shell-root')"),
        "{PRELUDE}"
    );
    assert!(
        PRELUDE.contains("root.querySelector(selector)"),
        "{PRELUDE}"
    );
    assert!(
        PRELUDE.contains("all[all.length - 1]"),
        "no fallback to the last match: {PRELUDE}"
    );

    // Nothing may go back to a document-wide lookup of a duplicated id or control.
    let source = include_str!("../src/search_sheet_view.rs");
    for banned in [
        "document.getElementById('searchSheet')",
        "document.getElementById('sheetInput')",
        "document.querySelector('[data-search-open]')",
        "document.querySelector('[data-search-close]')",
    ] {
        assert!(
            !source.contains(banned),
            "unscoped lookup `{banned}` resolves to the inert SSR copy"
        );
    }

    // Every script the view evaluates carries the resolver, so none can skip it.
    let scripts = scripts();
    assert_eq!(scripts.len(), 5, "a new sheet script needs a look here");
    for script in &scripts {
        assert!(
            script.starts_with(PRELUDE),
            "script without the resolver prelude: {script}"
        );
        assert!(
            script.contains("__okSheet"),
            "script never uses the resolver: {script}"
        );
    }
}

/// Opening moves focus into the field, after the state flip rather than before it: the
/// effect runs once the `open` class is committed, so the field is focusable, and the
/// control that had focus is recorded first so close can hand it back.
#[test]
fn opening_hands_focus_to_the_field_after_the_state_flip() {
    // The class flip is what makes the field focusable; it is not there while closed.
    let closed = render(Seed::closed());
    assert!(closed.contains(r#"class="search-sheet""#), "{closed}");
    assert!(!closed.contains("search-sheet open"), "{closed}");
    let opened = render(Seed::opened(""));
    assert!(opened.contains("search-sheet open"), "{opened}");
    assert!(opened.contains(r#"id="sheetInput""#), "{opened}");

    assert!(
        PRELUDE.contains("input: () => live('#sheetInput')"),
        "the field lookup is not scoped to the live tree: {PRELUDE}"
    );
    assert!(
        PRELUDE.contains("requestAnimationFrame"),
        "no retry: a focus issued before layout would be dropped: {PRELUDE}"
    );
    let recorded = PRELUDE
        .find("const active = document.activeElement")
        .expect("the invoker is captured");
    let moved = PRELUDE.find("this.focusIn(4)").expect("focus is moved");
    assert!(
        recorded < moved,
        "focus moves off the invoker before it is recorded: {PRELUDE}"
    );
    assert!(OPEN_FOCUS.contains("sheet.open()"), "{OPEN_FOCUS}");
}

/// Escape closes through the model like every other close path (backdrop click, route
/// change, the X button), so one effect returns focus to the control that opened the sheet
/// and clears the field the browser kept.
#[test]
fn closing_returns_focus_to_the_control_that_opened_the_sheet() {
    let mut sheet = Seed::opened("").sheet();
    sheet.press(Key::Close);
    assert!(!sheet.is_open(), "Escape must close the sheet");

    assert!(
        PRELUDE.contains("this.invoker.isConnected"),
        "focus could be handed back to a node that left the document: {PRELUDE}"
    );
    assert!(
        PRELUDE.contains(": live('[data-search-open]')"),
        "no fallback invoker when the trigger is gone: {PRELUDE}"
    );
    let cleared = PRELUDE
        .find("input.value = ''")
        .expect("the field is reset");
    let restored = PRELUDE.find("target.focus()").expect("focus is restored");
    assert!(
        cleared < restored,
        "focus returns before the field is cleared: {PRELUDE}"
    );
    assert!(CLOSE_FOCUS.contains("sheet.close()"), "{CLOSE_FOCUS}");
}

/// Tab is not a focus trap here: the mockup spends it on the scope chips, and Escape plus
/// the backdrop are the ways out of the dialog.
#[test]
fn tab_cycles_the_scope_rather_than_trapping_focus() {
    assert_eq!(Scope::All.cycle(false), Scope::Menu);
    assert_eq!(Scope::Actions.cycle(false), Scope::All);
    assert_eq!(Scope::All.cycle(true), Scope::Actions);
    let source = include_str!("../src/search_sheet_view.rs");
    assert!(
        source.contains("active_scope.cycle(event.modifiers().shift())"),
        "Tab no longer drives the chips"
    );
    assert!(
        !source.contains("TRAP_NEXT"),
        "the focus trap is back, and Tab cannot cycle the scope"
    );
}

/// The grip is the sheet's own handle: a named button at its lower edge that closes, with a
/// decorative bar for the drag. It ships in both states so the sheet's shape never changes
/// underneath a pointer that is already moving.
#[test]
fn the_sheet_carries_a_grip_that_closes_it() {
    for html in [render(Seed::closed()), render(Seed::opened(""))] {
        let grip = html
            .split(r#"id="sheetGrip""#)
            .nth(1)
            .expect("a sheet grip");
        let button = &grip[..grip.find("</button>").unwrap_or(grip.len())];
        assert!(button.contains(r#"class="sheet-grip""#), "{button}");
        assert!(button.contains(r#"type="button""#), "{button}");
        assert!(
            button.contains(r#"aria-label="Close search. You can also swipe up.""#),
            "{button}"
        );
        assert!(
            button.contains(r#"<span aria-hidden="true"></span>"#),
            "the drag bar is decorative: {button}"
        );

        // Lower edge, inside the sheet: after the footer row it closes, before the sheet ends.
        let foot = html.find(r#"class="sheet-foot""#).expect("the footer row");
        let grip_at = html.find(r#"id="sheetGrip""#).expect("the grip");
        let sheet_at = html.find(r#"id="searchSheet""#).expect("the sheet");
        let sheet_end = sheet_at
            + html[sheet_at..]
                .find("</section>")
                .expect("the sheet closes");
        assert!(
            foot < grip_at && grip_at < sheet_end,
            "the grip belongs under the footer, inside the sheet"
        );

        // The scrim is shown by `.search-sheet.open + .sheet-backdrop`, so it has to be the
        // sheet's immediate next sibling or the open sheet has no scrim at all.
        let rest = &html[sheet_end..];
        assert!(
            rest.starts_with("</section><div class=\"sheet-backdrop\""),
            "the scrim must follow the sheet directly: {rest:.120}"
        );
    }

    // The drag threshold is a fraction of the sheet's own height, not a pixel count that fits
    // exactly one viewport, and the release is measured from where the pointer started.
    let drag = scripts()
        .into_iter()
        .find(|script| script.contains("__okSheetDrag"))
        .expect("the drag gesture installs a listener");
    assert!(drag.contains("0.38"), "the pass fraction moved: {drag}");
    assert!(drag.contains("sheet.offsetHeight"), "{drag}");

    // The top strip is the same gesture in the other direction, so a phone can open the sheet
    // without reaching the header.
    let html = render(Seed::closed());
    assert!(html.contains(r#"id="pullZone""#), "{html}");
    assert!(html.contains(r#"class="pull-zone""#), "{html}");

    // The visible orb is a pull handle as well: on a phone the 10px strip sits in the system
    // edge swipe, and the mockup drags the sheet open from the orb itself.
    assert!(
        drag.contains("closest('[data-search-open]')"),
        "the orb does not pull the sheet open: {drag}"
    );
    let css = include_str!("../src/search_sheet.css");
    assert!(
        css.contains("#searchOrb{touch-action:none}"),
        "the orb lets the browser cancel the pull as a scroll: {css}"
    );
}

/// The pull grip is real, visible markup rendered by the sheet itself: a named button with
/// the mockup's `.pull-grip` styling, placed after the sheet and backdrop so the sibling
/// rules can hide it while the sheet is open, and kept out of the tab order on the way.
#[test]
fn the_pull_grip_is_mounted_by_the_sheet_and_hidden_when_inactive() {
    let html = render(Seed::closed());
    let grip_at = html
        .find(r#"id="pullGrip""#)
        .expect("the visible pull grip");
    let tail = &html[grip_at..];
    let button = &tail[..tail.find("</button>").expect("the grip closes")];
    assert!(button.contains(r#"type="button""#), "{button}");
    assert!(button.contains(r#"class="pull-grip""#), "{button}");
    assert!(
        button.contains(r#"aria-controls="searchSheet""#),
        "{button}"
    );
    assert!(button.contains(r#"aria-label="Search""#), "{button}");
    assert!(button.contains("pg-label"), "the visible label: {button}");
    assert!(button.contains("pg-chev"), "the pull chevron: {button}");
    assert!(button.contains(r##"href="#i-search""##), "{button}");
    assert!(button.contains(r##"href="#i-chevron""##), "{button}");

    // After the backdrop: `.search-sheet.open + .sheet-backdrop` stays adjacent, and the
    // `~` sibling rule can hide the grip while the sheet is showing.
    let backdrop_at = html.find(r#"class="sheet-backdrop""#).expect("backdrop");
    let zone_at = html.find(r#"id="pullZone""#).expect("pull zone");
    assert!(
        backdrop_at < grip_at && grip_at < zone_at,
        "the grip sits beside the sheet, not inside its result list"
    );

    let css = include_str!("../src/search_sheet.css");
    assert!(
        css.contains(".pull-grip.away"),
        "the script's away class is unstyled: {css}"
    );
    assert!(
        css.contains(".search-sheet.open ~ .pull-grip"),
        "the grip is not hidden from CSS alone while the sheet is open: {css}"
    );
    assert!(
        css.contains("visibility:hidden") && css.contains("pointer-events:none"),
        "a transparent grip would still take pointers or tab focus: {css}"
    );
    assert!(
        css.contains("@media (prefers-reduced-motion:reduce)"),
        "the grip's own motion ignores the reduced-motion preference: {css}"
    );
}

/// The pull answers at the scroller's top only. `.main` is the console's scroll box rather
/// than the page, and the grip lives beside the sheet, so the lookup is the live tree's
/// `.main`; scrolling it hides the grip until it returns, and the class observer catches
/// the sheet opening without a scroll.
#[test]
fn the_pull_grip_answers_only_while_the_main_scroller_is_at_the_top() {
    let drag = scripts()
        .into_iter()
        .find(|script| script.contains("__okSheetDrag"))
        .expect("the drag gesture installs a listener");
    assert!(
        drag.contains("live('.main')"),
        "the scroller is not the live tree's .main: {drag}"
    );
    assert!(
        drag.contains("if (main) return main.scrollTop;"),
        "the scroll top is not read from the real scroller: {drag}"
    );
    assert!(
        drag.contains("if (mainScrollTop() > 0) return;"),
        "a scrolled page can still start a pull: {drag}"
    );
    assert!(
        drag.contains(
            "document.addEventListener('scroll', updateGrip, { capture: true, passive: true })"
        ),
        "the grip never re-checks on scroll: {drag}"
    );
    assert!(
        drag.contains("new MutationObserver(updateGrip)")
            && drag.contains("attributeFilter: ['class']"),
        "opening/closing the sheet does not update the grip: {drag}"
    );
    assert!(
        drag.contains("event.isPrimary === false"),
        "a secondary touch can hijack an active drag: {drag}"
    );
    assert!(
        drag.contains("drag.pullZone && !drag.pulling")
            && drag.contains("Math.abs(raw) < SLOP && Math.abs(dx) < SLOP")
            && drag.contains("travel <= 0 || travel <= Math.abs(dx)"),
        "the top strip does not wait out a slop and reject sideways/upward drags: {drag}"
    );
}

/// The gesture arithmetic: down follows the sheet from -100% to 0 and opens past the same
/// fraction of its height; the sheet grip drags up from 0 to -100% to close; a release or
/// cancel below the threshold clears every inline trace so CSS snaps it back.
#[test]
fn pull_gesture_opens_down_closes_up_and_resets_below_the_threshold() {
    let drag = scripts()
        .into_iter()
        .find(|script| script.contains("__okSheetDrag"))
        .expect("the drag gesture installs a listener");
    assert!(drag.contains("const PASS = 0.38;"), "{drag}");
    assert!(
        drag.contains("const travel = drag.mode === 'close' ? -raw : raw;"),
        "the close drag is not the upward direction: {drag}"
    );
    assert!(
        drag.contains("const pct = (mode === 'close' ? -progress : progress - 1) * 100;"),
        "a closed drag must reveal downward and an open close drag must leave upward: {drag}"
    );
    assert!(
        drag.contains("const passed = state.pulling && state.progress > PASS;"),
        "release does not commit on the per-height threshold: {drag}"
    );
    assert!(
        drag.contains("const tapped = state.abs < TWITCH && (state.mode === 'close' || state.orb || state.pullGrip);"),
        "taps and short drags are confused: {drag}"
    );
    assert!(
        drag.contains("drag.abs = Math.max(Math.abs(raw), Math.abs(dx));"),
        "opposite-direction movement can still count as a tap: {drag}"
    );
    let settle_at = drag
        .find("sheet.style.transform = '';")
        .expect("inline transform");
    let cancel_at = drag.find("if (cancelled) {").expect("cancel path");
    assert!(
        settle_at < cancel_at,
        "cancel leaves the sheet displaced: {drag}"
    );
    assert!(
        drag[cancel_at..].starts_with("if (cancelled) {\n      settle();\n      return;\n    }"),
        "cancel does not settle before returning: {drag}"
    );
    assert!(
        drag.contains("sheet.classList.remove('pulling')")
            && drag.contains("handle.style.removeProperty('--pull')"),
        "settling leaves the pulling class or chevron rotation behind: {drag}"
    );
    assert!(
        drag.contains(
            "event.detail > 0 || !event.target.closest || !event.target.closest('#pullGrip')"
        ),
        "a pointer tap can double-fire the pull grip's keyboard click path: {drag}"
    );
}
