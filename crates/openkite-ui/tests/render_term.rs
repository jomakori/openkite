//! Render and behaviour tests for the dock terminal pane.
//!
//! The behaviour half drives the pane through a stubbed engine runner: the real runner lives in
//! `openkite-web::term_api` and needs a cluster, so what is proven here is everything the pane
//! itself decides — echo, append, recall, clear, cancel and the failure line.

use dioxus::prelude::*;
use openkite_ui::logs::{DockAction, DockTab, LogDock};
use openkite_ui::logs_view::Dock;
use openkite_ui::term::{TermAction, TermKind, TermLine, TermOutcome, TermPane};
use openkite_ui::term_view::TerminalPane;
use openkite_ui::terminal::TerminalSession;
use openkite_ui::HostCapabilities;

// ---- harness

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    dock: LogDock,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_action = use_callback(|_: DockAction| {});
    rsx! { Dock { dock: props.dock.clone(), host: HostCapabilities::desktop(), on_action } }
}

fn render_dock(dock: LogDock) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { dock });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

#[derive(Props, Clone, PartialEq)]
struct PaneProps {
    pane: TermPane,
}

#[allow(non_snake_case)]
fn PaneHarness(props: PaneProps) -> Element {
    let on_action = use_callback(|_: TermAction| {});
    rsx! { TerminalPane { pane: props.pane.clone(), on_action } }
}

/// Renders the pane component itself: the dock's terminal tab no longer mounts it, because a
/// real shell session replaced the console, but a host that still runs `/api/term` renders this.
fn render_pane(pane: TermPane) -> String {
    let mut dom = VirtualDom::new_with_props(PaneHarness, PaneProps { pane });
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

/// Stands in for the engine exec path: records what was asked and answers from a table.
#[derive(Default)]
struct StubEngine {
    seen: Vec<String>,
}

impl StubEngine {
    /// Submits `line` and answers it with `answer`, as the async runner would on completion.
    fn run(
        &mut self,
        pane: &mut TermPane,
        line: &str,
        answer: impl FnOnce(&str) -> TermOutcome,
    ) -> TermOutcome {
        pane.apply(TermAction::Input(line.to_string()));
        let request = pane
            .submit()
            .unwrap_or_else(|| panic!("{line:?} should have been submittable"));
        self.seen.push(request.command.clone());
        let outcome = answer(&request.command);
        assert!(
            pane.finish(request.id, outcome.clone()),
            "the pane must accept the result of the run it is waiting for"
        );
        outcome
    }
}

fn texts(pane: &TermPane) -> Vec<String> {
    pane.lines().iter().map(|line| line.text.clone()).collect()
}

// ---- render

#[test]
fn the_terminal_pane_emits_the_console_classes() {
    let html = render_pane(terminal_dock().term);

    assert!(html.contains("class=\"dpane term\""), "{html}");
    assert!(html.contains("class=\"term-out\""), "{html}");
    assert!(html.contains("class=\"term-prompt\""), "{html}");
    assert!(html.contains("class=\"term-ps\""), "{html}");
    assert!(
        html.contains("autocomplete=\"off\"")
            && html.contains("autocapitalize=\"none\"")
            && html.contains("spellcheck=\"false\""),
        "the mockup suppresses the browser's own completion on the command line: {html}"
    );
}

#[test]
fn the_prompt_comes_from_the_console_context_not_from_the_view() {
    let html = render_pane(terminal_dock().term);
    assert!(html.contains("prod-us-east-1:payments$"), "{html}");

    let mut switched = terminal_dock();
    switched.set_context("staging-eu-west-1", "checkout");
    let html = render_pane(switched.term);
    assert!(html.contains("staging-eu-west-1:checkout$"), "{html}");
}

#[test]
fn the_terminal_tab_opens_the_dock_and_renders_the_pane() {
    let mut dock = LogDock::for_context("prod-us-east-1", "payments");
    assert!(!dock.open);
    assert!(dock.apply(DockAction::ShowTerminal));
    assert!(dock.open);
    assert_eq!(dock.tab, DockTab::Terminal);

    let html = render_dock(dock);
    assert!(html.contains("data-tab=\"term\""), "{html}");
    assert!(
        !html.contains("class=\"term-prompt\""),
        "the tab must not mount the retired console prompt: {html}"
    );
    assert!(
        html.contains("data-testid=\"term-idle\""),
        "with no session yet the tab says what it is doing: {html}"
    );
}

#[test]
fn a_live_session_renders_what_the_pty_said_and_nothing_else() {
    let mut dock = terminal_dock();
    dock.start_shell(
        "openkite-shell-1a2b3c4d",
        TerminalSession::new("payments", "openkite-shell-1a2b3c4d", 80, 24),
    );
    if let Some(session) = dock.shell.as_mut() {
        session.apply_output("$ kubectl get pods\n");
        session.apply_output("api-0   Running\n");
    }

    let html = render_dock(dock);
    assert!(html.contains("$ kubectl get pods"), "{html}");
    assert!(html.contains("api-0   Running"), "{html}");
    assert!(
        !html.contains("term-prompt"),
        "no invented prompt advances on top: {html}"
    );
    assert!(!html.contains("prod-us-east-1:payments$"), "{html}");
}

// ---- behaviour, driven through a stubbed engine

#[test]
fn a_submitted_command_is_echoed_and_its_output_appended() {
    let mut pane = TermPane::new("prod-us-east-1:payments$");
    let mut engine = StubEngine::default();

    engine.run(&mut pane, "kubectl get pods", |command| {
        TermOutcome::ok(format!("NAME READY\n{command}-pod 1/1"))
    });

    assert_eq!(engine.seen, vec!["kubectl get pods".to_string()]);
    assert_eq!(
        pane.lines()[0],
        openkite_ui::term::TermLine::new(
            TermKind::Command,
            "prod-us-east-1:payments$ kubectl get pods"
        )
    );
    assert_eq!(
        texts(&pane),
        vec![
            "prod-us-east-1:payments$ kubectl get pods",
            "NAME READY",
            "kubectl get pods-pod 1/1",
        ]
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>()
    );
    assert!(!pane.busy(), "the prompt is usable again once the run ends");
    assert!(pane.input().is_empty(), "the submitted line is consumed");
}

#[test]
fn a_second_enter_cannot_stack_a_run_behind_a_busy_prompt() {
    let mut pane = TermPane::new("$");
    let mut engine = StubEngine::default();

    pane.apply(TermAction::Input("sleep 5".to_string()));
    let first = pane.submit().expect("first submission runs");
    assert!(pane.busy());
    engine.seen.push(first.command.clone());

    pane.apply(TermAction::Input("uname -a".to_string()));
    assert!(
        pane.submit().is_none(),
        "input is disabled while a command runs; a queued second run would surprise the user"
    );
    assert!(pane.finish(first.id, TermOutcome::ok("")));
    assert!(!pane.busy());
    assert_eq!(
        pane.input(),
        "uname -a",
        "the pending line survives the run"
    );
}

#[test]
fn history_recall_walks_back_and_forward_over_submitted_lines() {
    let mut pane = TermPane::new("$");
    let mut engine = StubEngine::default();

    engine.run(&mut pane, "kubectl get pods", |_| TermOutcome::ok(""));
    engine.run(&mut pane, "kubectl get svc", |_| TermOutcome::ok(""));

    pane.apply(TermAction::Input("kubectl de".to_string()));
    assert!(pane.apply(TermAction::HistoryPrev));
    assert_eq!(pane.input(), "kubectl get svc");
    assert!(pane.apply(TermAction::HistoryPrev));
    assert_eq!(pane.input(), "kubectl get pods");
    assert!(
        !pane.apply(TermAction::HistoryPrev),
        "the oldest entry is the end of the history, not a wrap"
    );
    assert_eq!(pane.input(), "kubectl get pods");

    assert!(pane.apply(TermAction::HistoryNext));
    assert_eq!(pane.input(), "kubectl get svc");
    assert!(pane.apply(TermAction::HistoryNext));
    assert_eq!(
        pane.input(),
        "kubectl de",
        "walking past the newest entry restores the draft it replaced"
    );
    assert!(!pane.apply(TermAction::HistoryNext));
}

#[test]
fn ctrl_l_clears_the_pane_but_keeps_history() {
    let mut pane = TermPane::new("$");
    let mut engine = StubEngine::default();
    engine.run(&mut pane, "kubectl get pods", |_| {
        TermOutcome::ok("pod-a 1/1")
    });
    assert!(!pane.lines().is_empty());

    assert!(pane.apply(TermAction::Clear));
    assert!(pane.lines().is_empty());
    assert_eq!(pane.history(), ["kubectl get pods"]);

    assert!(
        !pane.apply(TermAction::Clear),
        "clearing an empty pane changes nothing"
    );
    assert!(pane.apply(TermAction::HistoryPrev));
    assert_eq!(pane.input(), "kubectl get pods");
}

#[test]
fn a_failed_command_shows_the_exit_code_and_stderr_instead_of_a_blank_pane() {
    let mut pane = TermPane::new("$");
    let mut engine = StubEngine::default();

    let outcome = engine.run(&mut pane, "kubectl get nope", |_| {
        TermOutcome::completed(
            1,
            "",
            "error: the server doesn't have a resource type \"nope\"",
        )
    });
    assert_eq!(
        outcome.failure_line().as_deref(),
        Some("exit code 1: error: the server doesn't have a resource type \"nope\"")
    );

    let rendered = texts(&pane);
    assert!(
        rendered.contains(&"error: the server doesn't have a resource type \"nope\"".to_string()),
        "{rendered:?}"
    );
    let last = pane
        .lines()
        .back()
        .expect("a failure line is always written");
    assert_eq!(last.kind, TermKind::Error);
    assert_eq!(
        last.text,
        "exit code 1: error: the server doesn't have a resource type \"nope\""
    );
}

#[test]
fn a_command_that_never_ran_says_why() {
    let mut pane = TermPane::new("$");
    let mut engine = StubEngine::default();

    engine.run(&mut pane, "kubectl get pods", |_| {
        TermOutcome::failed("no cluster connection")
    });

    assert_eq!(
        pane.lines().back().map(|line| line.text.as_str()),
        Some("command failed: no cluster connection")
    );
}

#[test]
fn ctrl_c_cancels_and_drops_output_that_arrives_late() {
    let mut pane = TermPane::new("$");
    pane.apply(TermAction::Input("kubectl logs -f api".to_string()));
    let run = pane.submit().expect("submission runs");
    assert!(pane.busy());

    assert!(pane.apply(TermAction::Cancel));
    assert!(!pane.busy());
    assert_eq!(
        pane.lines().back().map(|line| line.text.as_str()),
        Some("^C")
    );
    assert!(
        !pane.finish(run.id, TermOutcome::ok("late line")),
        "output from the cancelled run must not land in a prompt the user took back"
    );
    assert!(!texts(&pane).contains(&"late line".to_string()));
    assert!(
        !pane.apply(TermAction::Cancel),
        "cancelling an idle prompt is not an event"
    );
}

/// The served console prints what `/api/term` answered, verbatim, so it lands through
/// `finish_lines` rather than a re-derived outcome — the same id gate must hold there.
#[test]
fn server_lines_that_arrive_after_a_cancel_are_dropped() {
    let mut pane = TermPane::new("$");
    pane.apply(TermAction::Input("get pods".to_string()));
    let run = pane.submit().expect("submission runs");

    assert!(pane.apply(TermAction::Cancel));
    assert!(
        !pane.finish_lines(run.id, [TermLine::new(TermKind::Error, "exit code 127")]),
        "a cancelled run must not print the answer that was already in flight"
    );
    assert!(!texts(&pane).contains(&"exit code 127".to_string()));

    pane.apply(TermAction::Input("ls /".to_string()));
    let next = pane.submit().expect("submission runs");
    let lines = [
        TermLine::new(TermKind::Output, "bin"),
        TermLine::new(TermKind::Output, "etc"),
    ];
    assert!(pane.finish_lines(next.id, lines));
    assert_eq!(
        texts(&pane).iter().filter(|text| **text == "etc").count(),
        1,
        "the server's lines are appended as they came"
    );
    assert!(
        !pane.busy(),
        "the pane is free again once its answer landed"
    );
}

#[test]
fn the_input_locks_and_is_marked_busy_while_a_command_runs() {
    let mut dock = terminal_dock();
    dock.term
        .apply(TermAction::Input("kubectl get pods".to_string()));
    let run = dock.term.submit().expect("the terminal runs a command");

    let html = render_dock(dock.clone());
    let pane_html = render_pane(dock.term.clone());
    let prompt = prompt_markup(&pane_html);
    // The dock body no longer mounts the console, so its chrome is all this test may ask of it.
    assert!(
        term_tab(&html).contains("tab-pin"),
        "the tab marks the run: {html}"
    );
    // `readonly` keeps the field focusable: a `disabled` input swallows the Ctrl-C that cancels
    // the run, which is the one key the pane must still hear while busy.
    assert!(prompt.contains("readonly"), "{prompt}");
    assert!(
        prompt
            .match_indices("disabled")
            .all(|(at, _)| prompt[..at].ends_with("aria-")),
        "no `disabled` attribute: it would swallow the Ctrl-C that cancels the run: {prompt}"
    );
    assert!(
        prompt.contains("aria-disabled=\"true\""),
        "the shut prompt is announced as such: {prompt}"
    );
    assert!(pane_html.contains("data-busy=\"true\""), "{pane_html}");
    assert!(
        pane_html.contains("aria-busy=\"true\""),
        "the pane reports the run to assistive tech: {pane_html}"
    );
    assert!(
        pane_html.contains(">running<"),
        "a visible busy state: {pane_html}"
    );
    assert!(
        pane_html.contains("running…"),
        "the input says why it is shut: {pane_html}"
    );

    assert!(dock.term.finish(run.id, TermOutcome::ok("pod-a 1/1")));
    let html = render_dock(dock.clone());
    let pane_html = render_pane(dock.term.clone());
    assert!(
        !term_tab(&html).contains("tab-pin"),
        "the marker goes: {html}"
    );
    let prompt = prompt_markup(&pane_html);
    assert!(!prompt.contains("readonly"), "{prompt}");
    assert!(pane_html.contains("data-busy=\"false\""), "{pane_html}");
    assert!(pane_html.contains(">ready<"), "{pane_html}");
}

// ---- busy, driven the way the live dock drives it (`DockAction`, not the pane directly)

#[test]
fn the_dock_marks_the_terminal_tab_while_a_run_is_in_flight() {
    let mut dock = terminal_dock();
    assert!(
        !term_tab(&render_dock(dock.clone())).contains("tab-pin"),
        "an idle tab has nothing to pin"
    );

    dock.apply(DockAction::Term(TermAction::Input("sleep 5".to_string())));
    assert!(
        dock.apply(DockAction::Term(TermAction::Submit)),
        "the dock hands Enter to the pane, which echoes and goes busy"
    );

    let html = render_dock(dock.clone());
    assert!(
        term_tab(&html).contains("class=\"tab-pin\""),
        "the Terminal tab must say a command is running: {html}"
    );
    assert!(
        prompt_markup(&render_pane(dock.term.clone())).contains("readonly"),
        "{html}"
    );

    assert!(dock.term.finish(1, TermOutcome::ok("pod-a 1/1")));
    let html = render_dock(dock);
    assert!(
        !term_tab(&html).contains("tab-pin"),
        "the marker goes when the answer lands: {html}"
    );
}

#[test]
fn a_second_enter_through_the_dock_starts_nothing_while_a_run_is_in_flight() {
    let mut dock = terminal_dock();
    dock.apply(DockAction::Term(TermAction::Input("sleep 5".to_string())));
    assert!(dock.apply(DockAction::Term(TermAction::Submit)));
    let echoed = dock.term.lines().len();

    assert!(
        !dock.apply(DockAction::Term(TermAction::Submit)),
        "a second Enter while busy must not start a run"
    );
    assert_eq!(dock.term.lines().len(), echoed, "and must not echo twice");
    assert!(dock.term.busy(), "the run in flight is untouched");
    assert_eq!(dock.term.history(), ["sleep 5"]);
}

#[test]
fn ctrl_c_through_the_dock_clears_busy_and_the_tab_marker() {
    let mut dock = terminal_dock();
    dock.apply(DockAction::Term(TermAction::Input(
        "kubectl logs -f api".to_string(),
    )));
    assert!(dock.apply(DockAction::Term(TermAction::Submit)));
    assert!(term_tab(&render_dock(dock.clone())).contains("tab-pin"));

    assert!(dock.apply(DockAction::Term(TermAction::Cancel)));
    assert!(!dock.term.busy(), "the prompt is the user's again");

    let html = render_dock(dock.clone());
    let pane_html = render_pane(dock.term.clone());
    assert!(
        !term_tab(&html).contains("tab-pin"),
        "the marker goes with the run: {html}"
    );
    assert!(pane_html.contains("data-busy=\"false\""), "{pane_html}");
    assert!(
        !prompt_markup(&pane_html).contains("readonly"),
        "{pane_html}"
    );

    // The answer was already on the wire when Ctrl-C landed: it must not resurrect either state.
    assert!(!dock
        .term
        .finish_lines(1, [TermLine::new(TermKind::Error, "exit code 130")]));
    assert!(!dock.term.busy());
    assert!(!texts(&dock.term).contains(&"exit code 130".to_string()));
}

/// The Terminal tab button, where the "a command is running" pin lives.
fn term_tab(html: &str) -> &str {
    let at = html
        .find("data-tab=\"term\"")
        .unwrap_or_else(|| panic!("no terminal tab in {html}"));
    let rest = &html[at..];
    &rest[..rest.find("data-tab=\"log\"").unwrap_or(rest.len())]
}

/// The `.term-prompt` element onward: the dock's own chrome has a permanently disabled Split
/// button, so "is the command input disabled" has to be asked of the prompt, not the page.
fn prompt_markup(html: &str) -> &str {
    let at = html
        .find("class=\"term-prompt\"")
        .unwrap_or_else(|| panic!("no terminal prompt in {html}"));
    &html[at..]
}

// ---- layout

#[test]
fn output_wraps_instead_of_widening_the_page() {
    // The wrap contract is the stylesheet's, and it only applies because the pane emits
    // `.term-out` inside `.dpane-main`: assert both halves so a rename cannot silently
    // reintroduce a horizontal scrollbar.
    let css = include_str!("../assets/console.css");
    let rule = css
        .split('}')
        .find(|part| part.contains(".term-out") && part.contains("white-space"))
        .unwrap_or_else(|| panic!("no .term-out rule in the console stylesheet"));
    assert!(rule.contains("white-space:pre-wrap"), "{rule}");
    assert!(rule.contains("overflow-wrap:anywhere"), "{rule}");
    assert!(rule.contains("overflow:auto"), "{rule}");

    let mut dock = terminal_dock();
    dock.term
        .apply(TermAction::Input("printf '%s' \"$LONG\"".to_string()));
    let run = dock.term.submit().expect("submission runs");
    let long = "kubectl get pods -o wide ".repeat(20);
    assert!(dock.term.finish(run.id, TermOutcome::ok(long)));
    let pane_html = render_pane(dock.term.clone());
    let html = render_dock(dock);

    assert!(pane_html.contains("dpane-main"), "{pane_html}");
    assert!(
        !pane_html.contains("nowrap"),
        "nothing may opt out of wrapping: {pane_html}"
    );
    assert!(
        !html.contains("nowrap"),
        "the dock chrome may not opt out of wrapping either: {html}"
    );
    assert!(
        !pane_html.contains("style=\"width"),
        "no inline width may widen the pane: {pane_html}"
    );
    assert!(
        !pane_html.contains("<pre"),
        "a <pre> block reintroduces horizontal overflow: {pane_html}"
    );
}
