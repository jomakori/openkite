//! One dock, two hosts: the descriptor alone decides whether the terminal is a control or an
//! explanation.
//!
//! Nothing here is compiled twice. The same `Dock` component is handed a host's descriptor each
//! time, and the assertion is that everything outside the dock body is byte-identical — the shells
//! differ in what they declare, not in which components they render.
//!
//! Both shipped hosts can run a command (the browser posts the line to the server, which uses the
//! same pod exec path), so the escape hatch is proved against a descriptor that genuinely lacks
//! the terminal rather than against the browser host pretending to.

use dioxus::prelude::*;
use openkite_ui::logs::{DockAction, LogDock};
use openkite_ui::logs_view::Dock;
use openkite_ui::HostCapabilities;
use openkite_ui::HostCapability;

// ---- harness

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    dock: LogDock,
    host: HostCapabilities,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_action = use_callback(|_: DockAction| {});
    rsx! { Dock { dock: props.dock.clone(), host: props.host.clone(), on_action } }
}

fn render(dock: LogDock, host: HostCapabilities) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { dock, host });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

/// A dock showing the terminal, with the prompt the console derives from its own context.
fn terminal_dock() -> LogDock {
    let mut dock = LogDock::for_context("prod-us-east-1", "payments");
    dock.open = true;
    let _ = dock.apply(DockAction::ShowTerminal);
    dock
}

/// A host that can do everything except run a command — the only kind that must explain itself.
///
/// Built here rather than taken from a shell, because neither shipped host is in this state: the
/// escape hatch still has to be proved to render for a descriptor that asks for it.
fn host_without_exec() -> HostCapabilities {
    HostCapabilities {
        terminal: HostCapability::missing("this host has no exec channel"),
        ..HostCapabilities::desktop()
    }
}

/// The dock body split into what comes before it, its own markup, and what follows it.
/// `<div>` nesting is walked rather than searched for the first `</div>`, because the body holds
/// the pane's own divs. This is what lets the test say "only the body differs" instead of
/// eyeballing two whole documents.
fn dock_body(html: &str) -> (&str, &str, &str) {
    let at = html
        .find("class=\"dock-body\"")
        .unwrap_or_else(|| panic!("no dock body in {html}"));
    let open_end = at + html[at..].find('>').expect("unterminated dock body tag") + 1;
    let mut depth = 1usize;
    let mut cursor = open_end;
    while depth > 0 {
        let next_open = html[cursor..].find("<div").map(|offset| cursor + offset);
        let next_close = html[cursor..].find("</div>").map(|offset| cursor + offset);
        match (next_open, next_close) {
            (Some(open), Some(close)) if open < close => {
                depth += 1;
                cursor = open + "<div".len();
            }
            (_, Some(close)) => {
                depth -= 1;
                cursor = close + "</div>".len();
                if depth == 0 {
                    return (&html[..at], &html[open_end..close], &html[cursor..]);
                }
            }
            _ => panic!("unbalanced dock body in {html}"),
        }
    }
    unreachable!("the loop returns when the body closes")
}

// ---- the descriptor, rendered

#[test]
fn the_browser_host_descriptor_matches_what_the_page_can_do() {
    let web = HostCapabilities::web();
    assert!(
        web.terminal.is_available(),
        "the browser host runs commands server-side and must keep its terminal"
    );
    assert!(
        !web.port_forward.is_available() && web.port_forward.reason().is_some(),
        "a tab cannot bind localhost, so port-forward is missing for a stated reason"
    );
}

#[test]
fn one_dock_renders_the_control_where_exec_exists_and_the_hatch_where_it_does_not() {
    let web = render(terminal_dock(), HostCapabilities::web());
    let desktop = render(terminal_dock(), HostCapabilities::desktop());
    let no_exec = render(terminal_dock(), host_without_exec());

    // Both shipped hosts answer the terminal, from the same component: the tab renders the
    // one-shot terminal pane instead of explaining it away.
    for (name, html) in [("web", &web), ("desktop", &desktop)] {
        assert!(
            html.contains("data-testid=\"term-pane\""),
            "the {name} host offers no terminal pane on the terminal tab: {html}"
        );
        assert!(
            !html.contains("data-term-hatch=\"true\""),
            "the {name} host explains a terminal it has: {html}"
        );
    }

    // A descriptor without the ability gets the explanation, in the ticket's words, built from
    // the descriptor's own reason.
    assert!(
        no_exec.contains("terminal needs the desktop app, because this host has no exec channel"),
        "the dock ignored a descriptor that has no terminal: {no_exec}"
    );
    assert!(
        no_exec.contains("data-term-hatch=\"true\""),
        "the explanation is not marked as the escape hatch: {no_exec}"
    );
    assert!(
        !no_exec.contains("class=\"term-prompt\""),
        "a host with no exec channel still renders a prompt it cannot serve: {no_exec}"
    );

    // The claim in "no forked components": the chrome around the dock body is the same markup in
    // every render, so the hosts differ in the descriptor and in nothing else they render.
    let (before_web, body_web, after_web) = dock_body(&web);
    let (before_hatch, body_hatch, after_hatch) = dock_body(&no_exec);
    assert_eq!(
        before_web, before_hatch,
        "the two hosts render different dock chrome above the terminal"
    );
    assert_eq!(
        after_web, after_hatch,
        "the two hosts render different dock chrome below the terminal"
    );
    assert_ne!(
        body_web, body_hatch,
        "the dock body ignored the descriptor entirely"
    );
}

#[test]
fn the_same_dock_asks_the_descriptor_and_not_its_build_target() {
    // A view that branches on the target it was compiled for would pass the render test above on
    // one host and silently do the wrong thing on the other, so the absence is asserted, not
    // assumed. The strings are split so this file does not match itself.
    let view = include_str!("../src/logs_view.rs");
    for needle in [
        "target_arch",
        concat!("cfg", "!("),
        "HostCapabilities::web",
        "HostCapabilities::desktop",
    ] {
        assert!(
            !view.contains(needle),
            "the dock view reaches for {needle}; only the shells may decide what a host can do"
        );
    }
    assert!(
        view.contains("props.host.capability(HostFeature::Terminal)"),
        "the dock must ask the descriptor for the terminal"
    );
}
