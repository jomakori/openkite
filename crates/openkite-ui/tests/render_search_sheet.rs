//! Render tests for the search sheet: landmarks, aria wiring, scopes, keys, empty states.

use dioxus::prelude::*;
use openkite_ui::search_sheet::{Key, Scope, Sheet, Target, EMPTY_QUERY, NO_MATCH};
use openkite_ui::search_sheet_view::{scripts, SearchSheet, CLOSE_FOCUS, OPEN_FOCUS, PRELUDE};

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
            Scope::Namespaces,
            "namespaces",
            "prod",
            "prod",
            "Namespace · prod-eks",
            "/namespaces",
        ),
        Target::new(
            Scope::Namespaces,
            "namespaces",
            "kube-system",
            "kube-system",
            "Namespace · prod-eks",
            "/namespaces",
        ),
        Target::new(
            Scope::Workloads,
            "deployments",
            "api",
            "api",
            "Workloads · prod",
            "/workloads",
        ),
        Target::new(
            Scope::Applications,
            "applications",
            "api-gitops",
            "api-gitops",
            "Argo CD · prod",
            "/argocd",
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
            on_accept: move |_: String| {},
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
fn an_empty_query_lists_every_target_grouped_by_kind() {
    let seed = Seed::opened("");
    let sheet = seed.sheet();
    let html = render(seed);
    assert!(
        !html.contains(EMPTY_QUERY),
        "empty prompt shown with rows: {html}"
    );
    for label in ["Clusters", "Namespaces", "Workloads", "Applications"] {
        assert!(
            html.contains(&format!(">{label}</span>")),
            "no group {label}: {html}"
        );
    }
    assert_eq!(sheet.rows().len(), 5, "{:?}", sheet.groups());
    assert!(html.contains(r#"role="listbox""#), "{html}");
    assert!(html.contains(r#"role="option""#), "{html}");
}

#[test]
fn scope_chips_carry_pressed_state_and_counts() {
    let seed = Seed {
        scope: Scope::Namespaces,
        ..Seed::opened("")
    };
    let sheet = seed.sheet();
    let html = render(seed);
    assert!(
        html.contains(r#"data-scope="namespaces""#) && html.contains(r#"aria-pressed="true""#),
        "active chip is not pressed: {html}"
    );
    assert!(
        html.contains(r#"id="sheet-scopes""#) || html.contains("sheet-scopes"),
        "{html}"
    );
    // The chip count is the number of targets that scope admits.
    let all = sheet
        .chips()
        .into_iter()
        .find(|chip| chip.scope == Scope::All)
        .expect("all chip");
    assert_eq!(all.count, 5);
    assert!(
        !all.active,
        "the All chip cannot be the pressed one when Namespaces is"
    );
}

#[test]
fn a_scope_filter_narrows_groups_to_one_family() {
    let seed = Seed {
        scope: Scope::Namespaces,
        ..Seed::opened("")
    };
    let sheet = seed.sheet();
    let groups = sheet.groups();
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].scope, Scope::Namespaces);
    assert_eq!(groups[0].rows.len(), 2, "{groups:?}");
    let html = render(seed);
    // Chips always list every family; only the result groups narrow.
    assert_eq!(html.matches(r#"class="sr-group""#).count(), 1, "{html}");
    assert!(!html.contains("/argocd"), "{html}");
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
    let mut sheet = Seed::opened("namespaces").sheet();
    let rows = sheet.rows();
    assert!(rows.len() >= 2, "{rows:?}");
    sheet.press(Key::Next);
    let route = sheet.press(Key::Accept);
    assert_eq!(route.as_deref(), Some(rows[1].href.as_str()), "{rows:?}");
    // Escape closes; a closed sheet accepts nothing.
    sheet.press(Key::Close);
    assert!(!sheet.is_open());
    assert!(
        sheet.press(Key::Accept).is_none(),
        "closed sheet still accepts"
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
    assert_eq!(scripts.len(), 6, "a new sheet script needs a look here");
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
