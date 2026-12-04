//! Render proof for OKT-311: the popup menu shell and the table column menu.
//!
//! The fixtures build serves server-rendered markup without wasm, so every behaviour the
//! ticket asks for is pinned here at the level the server owns: which classes exist, what
//! `hidden`/`aria-expanded` say, which cells a toggle hides, and what reordering and Reset
//! do to the header and the menu rows.

use dioxus::prelude::*;
use openkite_ui::menu::PopupMenu;
use openkite_ui::table::{columns, Row, TableState};
use openkite_ui::table_view::ResourceTable;

fn pod(name: &str, namespace: &str, status: &str, age: &str, restarts: &str) -> Row {
    Row::new(name, name)
        .with_namespace(namespace)
        .with_cell("status", status)
        .with_cell("age", age)
        .with_cell("restarts", restarts)
}

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    rows: Vec<Row>,
    state: TableState,
    kind: String,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_open = use_callback(|_: String| {});
    let on_state = use_callback(|_: TableState| {});
    let on_scroll = use_callback(|_: f64| {});
    rsx! {
        ResourceTable {
            kind: props.kind.clone(),
            label: "Pods".to_string(),
            rows: props.rows.clone(),
            state: props.state.clone(),
            namespaces: vec![("default".to_string(), 2usize)],
            on_open,
            on_state,
            scroll_top: 0.0,
            on_scroll,
        }
    }
}

fn render(rows: Vec<Row>, state: TableState, kind: &str) -> String {
    let mut dom = VirtualDom::new_with_props(
        Harness,
        HarnessProps {
            rows,
            state,
            kind: kind.to_string(),
        },
    );
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn sample() -> Vec<Row> {
    vec![
        pod("api-7d9", "default", "Running", "3d", "0"),
        pod("web-1c2", "default", "Pending", "1h", "2"),
    ]
}

/// The whole tag that encloses `marker`, so attribute assertions cannot leak across
/// neighbouring elements.
fn tag_for<'a>(html: &'a str, marker: &str) -> &'a str {
    let at = html
        .find(marker)
        .unwrap_or_else(|| panic!("no {marker} in {html}"));
    let start = html[..at].rfind('<').expect("tag start");
    let end = html[at..].find('>').map(|i| at + i).expect("tag end");
    &html[start..=end]
}

fn header_order(html: &str) -> Vec<String> {
    let head =
        &html[html.find("<thead").expect("thead")..html.find("</thead>").expect("thead end")];
    attr_values(head, "data-col")
}

fn attr_values(html: &str, attr: &str) -> Vec<String> {
    let needle = format!("{attr}=\"");
    html.match_indices(&needle)
        .map(|(at, _)| {
            let rest = &html[at + needle.len()..];
            rest[..rest.find('"').expect("closing quote")].to_string()
        })
        .collect()
}

fn menu_order(html: &str) -> Vec<String> {
    let start = html.find("data-col-list").expect("col-list");
    attr_values(&html[start..], "data-col-row")
}

fn cells<'a>(html: &'a str, column: &str) -> Vec<&'a str> {
    let needle = format!("data-col=\"{column}\"");
    html.match_indices(&needle)
        .map(|(at, _)| {
            let start = html[..at].rfind('<').expect("tag start");
            let end = html[at..].find('>').map(|i| at + i).expect("tag end");
            &html[start..=end]
        })
        .collect()
}

fn menu_toggle<'a>(html: &'a str, column: &str) -> &'a str {
    let needle = "role=\"menuitemcheckbox\"";
    html.match_indices(needle)
        .map(|(at, _)| {
            let start = html[..at].rfind('<').expect("tag start");
            let end = html[at..].find('>').map(|i| at + i).expect("tag end");
            &html[start..=end]
        })
        .find(|tag| tag.contains(&format!("data-col=\"{column}\"")))
        .unwrap_or_else(|| panic!("no menuitemcheckbox for {column} in {html}"))
}

#[test]
fn column_menu_emits_every_parity_class() {
    let html = render(sample(), TableState::default(), "pods");
    for class in ["menu-pop", "menu-scrim", "col-menu", "col-list", "col-move"] {
        assert!(html.contains(class), "missing {class} in {html}");
    }
    let trigger = tag_for(&html, "id=\"colBtn\"");
    assert!(trigger.contains("aria-haspopup=\"menu\""), "{trigger}");
    assert!(trigger.contains("aria-controls=\"colMenu\""), "{trigger}");
    let panel = tag_for(&html, "id=\"colMenu\"");
    assert!(panel.contains("role=\"menu\""), "{panel}");
    assert!(panel.contains("aria-label=\"Columns\""), "{panel}");
    assert!(panel.contains("hidden"), "{panel}");
}

#[test]
fn popup_hidden_and_expanded_flip_together() {
    let closed = render(sample(), TableState::default(), "pods");
    assert!(tag_for(&closed, "id=\"colMenu\"").contains("hidden"));
    assert!(tag_for(&closed, "class=\"menu-scrim\"").contains("hidden"));
    assert!(tag_for(&closed, "id=\"colBtn\"").contains("aria-expanded=\"false\""));

    let mut dom = VirtualDom::new_with_props(PopupHarness, PopupHarnessProps { open: true });
    dom.rebuild_in_place();
    let open = dioxus_ssr::render(&dom);
    let panel = tag_for(&open, "id=\"colMenu\"");
    assert!(!panel.contains("hidden"), "{panel}");
    assert!(!tag_for(&open, "class=\"menu-scrim\"").contains("hidden"));
    let trigger = tag_for(&open, "id=\"colBtn\"");
    assert!(trigger.contains("aria-expanded=\"true\""), "{trigger}");
}

#[derive(Props, Clone, PartialEq)]
struct PopupHarnessProps {
    open: bool,
}

#[allow(non_snake_case)]
fn PopupHarness(props: PopupHarnessProps) -> Element {
    rsx! {
        PopupMenu {
            id: "colMenu",
            label: "Columns",
            trigger: "colBtn",
            open: props.open,
            class: "col-menu",
            trigger_class: "icon-btn col-btn",
            trigger_title: "Columns",
            trigger_icon: "#i-treegrid",
            div { class: "col-list", "rows" }
        }
    }
}

#[test]
fn toggling_a_column_hides_its_header_and_cells() {
    let mut state = TableState::default();
    assert!(state.set_column_visible("pods", "status", false));
    let html = render(sample(), state, "pods");

    let header = cells(&html, "status")
        .into_iter()
        .find(|tag| tag.starts_with("<th"))
        .expect("status header");
    assert!(header.contains("hidden"), "{header}");
    let body: Vec<&str> = cells(&html, "status")
        .into_iter()
        .filter(|tag| tag.starts_with("<td"))
        .collect();
    assert_eq!(body.len(), 2, "one cell per row: {body:?}");
    assert!(body.iter().all(|tag| tag.contains("hidden")), "{body:?}");

    let toggle = menu_toggle(&html, "status");
    assert!(toggle.contains("aria-checked=\"false\""), "{toggle}");
    assert!(
        !toggle.contains("disabled"),
        "a hidden column stays reachable: {toggle}"
    );
}

#[test]
fn last_visible_column_cannot_be_disabled() {
    let mut state = TableState::default();
    for col in columns("pods")
        .iter()
        .skip(1)
        .filter(|col| col.id != "status")
    {
        assert!(
            state.set_column_visible("pods", col.id, false),
            "{}",
            col.id
        );
    }
    // Hiding is allowed until a single column is left, so with name plus status still
    // visible the toggle works, and once status goes the guard refuses to empty the table.
    assert!(state.can_hide("pods", "status"), "{state:?}");
    assert!(state.set_column_visible("pods", "status", false));
    assert_eq!(state.visible_columns("pods").len(), 1, "{state:?}");
    assert!(
        !state.can_hide("pods", "name"),
        "the pinned column is the last one"
    );
    // Name is pinned: it never leaves either.
    assert!(!state.set_column_visible("pods", "name", false));

    let html = render(sample(), state, "pods");
    let name = menu_toggle(&html, "name");
    assert!(name.contains("disabled"), "pinned row: {name}");
    let age = menu_toggle(&html, "age");
    assert!(
        !age.contains("disabled"),
        "hidden columns can come back: {age}"
    );
}

#[test]
fn moving_a_column_reorders_the_menu_and_the_headers() {
    let mut state = TableState::default();
    let before = header_order(&render(sample(), state.clone(), "pods"));
    assert!(state.move_column("pods", "age", -1));
    let html = render(sample(), state.clone(), "pods");
    let after = header_order(&html);

    assert_eq!(before[0], after[0], "the pinned column leads");
    let from = before.iter().position(|id| id == "age").expect("age");
    assert_eq!(after[from], before[from - 1]);
    assert_eq!(after[from - 1], "age");
    assert_eq!(menu_order(&html), after, "col-list and the header agree");
}

#[test]
fn reset_restores_the_catalogue_and_disables_itself() {
    let mut state = TableState::default();
    state.move_column("pods", "age", -1);
    state.set_column_visible("pods", "status", false);
    assert!(state.columns_customised("pods"));
    let custom = render(sample(), state.clone(), "pods");
    assert!(
        !tag_for(&custom, "data-col-reset").contains("disabled"),
        "reset is live once customised"
    );

    state.reset_columns();
    assert!(!state.columns_customised("pods"));
    let html = render(sample(), state, "pods");
    let catalogue: Vec<String> = columns("pods")
        .iter()
        .map(|col| col.id.to_string())
        .collect();
    assert_eq!(header_order(&html), catalogue);
    assert_eq!(menu_order(&html), catalogue);
    let reset = tag_for(&html, "data-col-reset");
    assert!(
        reset.contains("disabled"),
        "reset is inert at defaults: {reset}"
    );
}
