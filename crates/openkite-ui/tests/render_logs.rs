//! Model and render tests for the log dock.

use dioxus::prelude::*;
use openkite_ui::logs::AddMenuMode;
use openkite_ui::logs::{
    DockAction, DockTabRef, Level, LogDock, LogPane, PodChoice, FRAME_BUDGET_BYTES, PANE_CAPACITY,
};
use openkite_ui::logs_view::{
    dock_drag_action, dock_keyboard_move, parse_dock_tab_ref, Dock, ADD_MENU_POSITION_SCRIPT,
    DOCK_SHORTCUT_SCRIPT, DOCK_TAB_DRAG_SCRIPT,
};
use openkite_ui::HostCapabilities;

fn pod(name: &str) -> PodChoice {
    PodChoice::new(&format!("pod/prod/{name}"), name, "prod")
        .with_containers(&["main", "istio-proxy"])
}

fn pane() -> LogPane {
    LogPane::new(pod("api-7d9c4f8b6-2xqzt"))
}

fn lines(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| format!("10:24:{:02}.001 INFO request {i} handled", i % 60))
        .collect()
}

/// Bytes of a stream, split into lines of roughly `width` characters.
fn stream(total_bytes: usize, width: usize) -> Vec<String> {
    let per = total_bytes / width.max(1);
    (0..per)
        .map(|i| {
            let head = format!("10:24:{:02}.001 ", i % 60);
            let pad = width.saturating_sub(head.len() + 2);
            format!("{head}{}", "x".repeat(pad))
        })
        .collect()
}

#[test]
fn levels_are_read_off_the_line_text() {
    assert_eq!(
        Level::parse("2026-11-17 ERROR failed to connect"),
        Level::Error
    );
    assert_eq!(Level::parse("WARN cache miss for key"), Level::Warn);
    assert_eq!(Level::parse("INFO listening on :8080"), Level::Info);
    assert_eq!(Level::parse("DEBUG retry 2 of 5"), Level::Debug);
    assert_eq!(Level::parse("TRACE span closed"), Level::Trace);
    assert_eq!(Level::parse("just a plain line"), Level::Info);
}

#[test]
fn a_leading_timestamp_is_split_off_and_kept_verbatim() {
    let mut p = pane();
    p.ingest(&["10:24:33.451 INFO server started".to_string()]);
    let line = p.lines.front().expect("line buffered");
    assert_eq!(line.stamp.as_deref(), Some("10:24:33.451"));
    assert_eq!(line.text, "INFO server started");
    assert_eq!(line.level, Level::Info);
}

#[test]
fn a_line_without_a_stamp_keeps_its_text_whole() {
    let mut p = pane();
    p.ingest(&["no timestamp here".to_string()]);
    let line = p.lines.front().expect("line buffered");
    assert_eq!(line.stamp, None);
    assert_eq!(line.text, "no timestamp here");
}

#[test]
fn pausing_stops_reads_outright() {
    let mut p = pane();
    assert!(p.wants(), "a fresh pane follows");
    assert!(p.ingest(&lines(3)) > 0);
    let before = p.bytes_in();

    p.paused = true;
    assert!(!p.wants());
    assert_eq!(p.ingest(&lines(50)), 0, "a paused pane accepts bytes");
    assert_eq!(
        p.bytes_in(),
        before,
        "a paused pane read {p0} bytes",
        p0 = p.bytes_in() - before
    );
    assert_eq!(p.lines.len(), 3, "a paused pane buffered lines");
}

#[test]
fn stopping_follow_also_stops_reads() {
    let mut p = pane();
    p.follow = false;
    assert!(!p.wants());
    assert_eq!(p.ingest(&lines(10)), 0);
    assert!(p.lines.is_empty());
}

#[test]
fn the_pump_never_calls_the_reader_for_a_paused_pane() {
    let mut dock = LogDock::default();
    dock.open_pod(pod("api"));
    dock.open_pod(pod("worker"));
    assert_eq!(dock.readers(), 1, "a temp pane is reused, not stacked");

    let mut asked = 0;
    dock.apply(DockAction::TogglePause);
    dock.pump(|_| {
        asked += 1;
        lines(2)
    });
    assert_eq!(asked, 0, "the reader ran for a paused pane");
    assert_eq!(dock.panes[0].bytes_in(), 0);

    dock.apply(DockAction::TogglePause);
    dock.pump(|_| {
        asked += 1;
        lines(2)
    });
    assert_eq!(asked, 1);
    assert!(dock.panes[0].bytes_in() > 0);
}

#[test]
fn five_megabytes_a_second_fits_inside_one_frame_budget() {
    // 5 MB/s at 60 fps is the ticket's bar.
    let per_frame = 5_000_000 / 60;
    assert!(
        per_frame < FRAME_BUDGET_BYTES,
        "budget {FRAME_BUDGET_BYTES} cannot hold a {per_frame}-byte frame"
    );

    let mut p = pane();
    let frame = stream(per_frame, 120);
    let taken = p.ingest(&frame);
    assert_eq!(
        taken,
        frame.iter().map(String::len).sum::<usize>(),
        "a whole frame was refused"
    );
    assert!(p.bytes_in() == taken as u64);

    // A whole second of that stream, frame by frame, is fully accounted for.
    let mut total = taken;
    for _ in 0..59 {
        assert_eq!(
            p.ingest(&frame),
            taken,
            "a frame of this size must always fit"
        );
        total += taken;
    }
    assert_eq!(total, taken * 60, "the second's bytes went missing");
}

#[test]
fn a_burst_past_the_budget_is_refused_rather_than_buffered() {
    let mut p = pane();
    let burst = stream(FRAME_BUDGET_BYTES * 2, 200);
    let taken = p.ingest(&burst);
    assert!(
        taken <= FRAME_BUDGET_BYTES,
        "took {taken} bytes in one frame"
    );
    let all: usize = burst.iter().map(String::len).sum();
    assert!(taken < all);
}

#[test]
fn the_ring_evicts_from_the_front_and_counts_it() {
    let mut p = pane();
    let many: Vec<String> = (0..PANE_CAPACITY + 250)
        .map(|i| format!("10:00:00.000 INFO line {i}"))
        .collect();
    for chunk in many.chunks(1_000) {
        p.ingest(chunk);
    }
    assert_eq!(p.lines.len(), PANE_CAPACITY);
    assert_eq!(p.dropped(), 250);
    assert!(p
        .lines
        .back()
        .unwrap()
        .text
        .contains(&format!("line {}", PANE_CAPACITY + 249)));
}

#[test]
fn the_search_filters_on_text_and_level() {
    let mut p = pane();
    p.ingest(&[
        "10:00:00.000 INFO started".to_string(),
        "10:00:01.000 ERROR boom".to_string(),
        "10:00:02.000 WARN slow".to_string(),
    ]);
    p.filter = "error".to_string();
    let visible: Vec<&str> = p.visible().map(|l| l.text.as_str()).collect();
    assert_eq!(visible, vec!["ERROR boom"]);

    p.filter = "WARN".to_string();
    assert_eq!(p.visible().count(), 1);
    p.filter = String::new();
    assert_eq!(p.visible().count(), 3);
    assert_eq!(p.problems(), 2, "warn and error both count as problems");
}

#[test]
fn switching_container_drops_the_old_lines() {
    let mut p = pane();
    p.ingest(&lines(5));
    p.set_container("istio-proxy");
    assert_eq!(p.container, "istio-proxy");
    assert!(p.lines.is_empty());
    assert_eq!(p.bytes_in(), 0);
}

#[test]
fn opening_a_second_pod_keeps_one_pane_and_retargets_it() {
    let mut dock = LogDock::default();
    dock.open_pod(pod("api"));
    dock.open_pod(pod("worker"));
    assert_eq!(dock.panes.len(), 1);
    assert_eq!(dock.panes[0].pod.name, "worker");
    assert!(dock.open);
}

#[test]
fn split_gives_two_panes_and_merge_returns_one() {
    let mut dock = LogDock::default();
    dock.set_choices(vec![pod("api"), pod("worker")]);
    dock.open_pod(pod("api"));
    assert!(dock.apply(DockAction::Split));
    assert!(dock.split());
    assert_eq!(dock.panes.len(), 2);
    assert_eq!(dock.focused, 1);
    assert!(
        !dock.apply(DockAction::Split),
        "a third pane would break the layout"
    );

    assert!(dock.apply(DockAction::Merge));
    assert_eq!(dock.panes.len(), 1);
    assert_eq!(dock.focused, 0);
}

#[test]
fn the_picker_retargets_the_focused_pane() {
    let mut dock = LogDock::default();
    let api = pod("api");
    let worker = pod("worker");
    dock.set_choices(vec![api.clone(), worker.clone()]);
    dock.open_pod(api);
    assert!(dock.apply(DockAction::PickPod(worker.id.clone())));
    assert_eq!(dock.panes[0].pod.name, "worker");
    assert!(
        !dock.apply(DockAction::PickPod("pod/missing".to_string())),
        "unknown pod accepted"
    );
    assert_eq!(dock.panes[0].pod.name, "worker");
}

#[test]
fn focus_moves_between_panes_and_is_refused_out_of_range() {
    let mut dock = LogDock::default();
    dock.open_pod(pod("api"));
    dock.apply(DockAction::Split);
    assert!(dock.apply(DockAction::Focus(0)));
    assert_eq!(dock.focused, 0);
    assert!(!dock.apply(DockAction::Focus(9)));
    assert_eq!(dock.focused, 0);
}

#[test]
fn the_toggle_opens_and_closes_the_dock() {
    let mut dock = LogDock::default();
    assert!(!dock.open);
    dock.apply(DockAction::Toggle);
    assert!(dock.open);
    dock.apply(DockAction::Close);
    assert!(!dock.open);
}

// ---- render

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    dock: LogDock,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_action = use_callback(|_: DockAction| {});
    // Log panes only: the host still has to be named, and these tests render where the
    // terminal is real so nothing here silently exercises the escape hatch.
    rsx! { Dock { dock: props.dock.clone(), host: HostCapabilities::desktop(), on_action } }
}

fn render(dock: LogDock) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { dock });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn button_html<'a>(html: &'a str, needle: &str) -> &'a str {
    let start = html
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle}: {html}"));
    let end = html[start..]
        .find("</button>")
        .map(|at| start + at)
        .unwrap_or(html.len());
    &html[start..end]
}

fn button_containing<'a>(html: &'a str, needle: &str) -> &'a str {
    let at = html
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle}: {html}"));
    let start = html[..at].rfind("<button").unwrap_or(0);
    let end = html[at..]
        .find("</button>")
        .map(|offset| at + offset)
        .unwrap_or(html.len());
    &html[start..end]
}

fn running_dock() -> LogDock {
    let mut dock = LogDock::default();
    let mut p = LogPane::new(pod("api-7d9c4f8b6-2xqzt"));
    p.ingest(&[
        "10:24:31.001 INFO server started on :8080".to_string(),
        "10:24:33.451 WARN upstream slow (412ms)".to_string(),
        "10:24:35.220 ERROR dial tcp 10.0.3.7:5432: connect: refused".to_string(),
        "10:24:36.010 DEBUG retry 1 of 5".to_string(),
        "10:24:37.900 TRACE span closed".to_string(),
    ]);
    dock.panes.push(p);
    dock.open = true;
    dock
}

#[test]
fn a_collapsed_dock_renders_its_bar_only() {
    let html = render(LogDock::default());
    assert!(html.contains("data-act=\"toggle\""), "{html}");
    assert!(!html.contains("class=\"dock open\""), "{html}");
    assert!(!html.contains("log-body"), "{html}");
    assert!(html.contains("class=\"dock-handle\""), "{html}");
    assert!(!html.contains("handle-badge"), "{html}");
}

#[test]
fn the_dock_has_exactly_one_toggle() {
    let html = render(LogDock::default());
    assert_eq!(
        html.matches("data-act=\"toggle\"").count(),
        1,
        "two toggles would leave the user guessing which one closes it: {html}"
    );
    assert!(
        html.contains("id=\"dockHandle\""),
        "the floating handle opens the closed dock: {html}"
    );
    assert!(
        html.contains("title=\"Show logs &#38; terminal (Ctrl+`)\""),
        "the handle carries its shortcut tooltip: {html}"
    );
}

#[test]
fn dock_handle_badge_counts_extra_tabs_and_hides_on_an_open_dock() {
    let mut dock = running_dock();
    dock.panes[0].pinned = true;
    dock.open_pod(pod("worker-6b8f7d5c4-zz2lt"));
    assert_eq!(dock.dock_handle_badge(), 2);

    let open = render(dock.clone());
    assert!(open.contains("aria-pressed=\"true\""), "{open}");
    assert!(
        open.contains("aria-label=\"Hide logs and terminal\""),
        "{open}"
    );
    assert!(
        !open.contains("handle-badge"),
        "an open dock must not duplicate the tab badge on its handle: {open}"
    );

    dock.open = false;
    let closed = render(dock);
    assert!(closed.contains("aria-pressed=\"false\""), "{closed}");
    assert!(
        closed.contains("aria-label=\"Show logs and terminal\""),
        "{closed}"
    );
    assert!(closed.contains("class=\"handle-badge\""), "{closed}");
    assert!(closed.contains(">2</span>"), "{closed}");
}

#[test]
fn dock_shortcut_script_guards_editable_terminal_and_clicks_handle() {
    let html = render(LogDock::default());
    assert!(
        html.contains("id=\"dockHandle\"") || html.contains("id='dockHandle'"),
        "the shortcut clicks the live handle, which the dock markup carries: {html}"
    );
    assert!(
        html.contains("class=\"dock-handle\""),
        "the handle identifies the same toggle path as the pointer: {html}"
    );

    let script = DOCK_SHORTCUT_SCRIPT;
    assert!(
        script.contains("window.__okDockShortcut"),
        "the document listener must install once across re-renders: {script}"
    );
    assert!(
        script.contains("document.getElementById('ok-shell-root')"),
        "resolve the live hydrated root, not the retired SSR copy: {script}"
    );
    assert!(
        script.contains("input, textarea, select"),
        "editable fields must own their keys: {script}"
    );
    assert!(
        script.contains("isContentEditable") && script.contains("[contenteditable]"),
        "contenteditable regions must own their keys: {script}"
    );
    assert!(
        script.contains(".dpane.term")
            && script.contains("[data-testid=\"term-pane\"]")
            && script.contains(".term-prompt")
            && script.contains(".xterm"),
        "terminal panes must keep the chord: {script}"
    );
    assert!(
        script.contains("root.querySelector('.dock-handle')") && script.contains("handle.click()"),
        "the shortcut uses the handle's real click path: {script}"
    );
    assert!(
        script.contains("(event.key !== '`' && event.code !== 'Backquote')"),
        "the chord matches Backquote by key or code: {script}"
    );
    assert_eq!(
        script.matches("preventDefault").count(),
        1,
        "preventDefault happens once, only on the guarded path: {script}"
    );
    let guard = script
        .find("terminal(event.target)")
        .expect("terminal guard precedes preventDefault");
    let prevent = script
        .find("event.preventDefault()")
        .expect("guarded shortcut prevents the default");
    let click = script
        .find("handle.click()")
        .expect("guarded shortcut clicks the handle");
    assert!(
        guard < prevent && prevent < click,
        "guard, then preventDefault, then the real toggle click: {script}"
    );
}

#[test]
fn the_bar_carries_the_picker_and_the_split_control() {
    let mut dock = running_dock();
    dock.set_choices(vec![
        pod("api-7d9c4f8b6-2xqzt"),
        pod("worker-6b8f7d5c4-zz2lt"),
    ]);
    let html = render(dock);
    assert!(html.contains("data-pick=\"pod\""), "{html}");
    assert!(html.contains("prod/worker-6b8f7d5c4-zz2lt"), "{html}");
    assert!(html.contains("data-act=\"split\""), "{html}");
    assert!(html.contains("data-act=\"close\""), "{html}");
}

#[test]
fn every_level_gets_its_own_class_and_column() {
    let html = render(running_dock());
    for level in ["info", "warn", "error", "debug", "trace"] {
        assert!(
            html.contains(&format!("log-level {level}")),
            "missing level {level}: {html}"
        );
    }
    assert!(
        html.contains("log-msg error"),
        "error text not highlighted: {html}"
    );
    assert!(html.contains("log-time"), "timestamps missing: {html}");
    assert!(html.contains("data-lvl=\"error\""), "{html}");
}

#[test]
fn turning_timestamps_off_drops_the_column_but_not_the_text() {
    let mut dock = running_dock();
    dock.panes[0].timestamps = false;
    let html = render(dock);
    assert!(!html.contains("log-time"), "{html}");
    assert!(html.contains("server started on :8080"), "{html}");
}

#[test]
fn a_paused_pane_says_so_and_shows_resume() {
    let mut dock = running_dock();
    dock.panes[0].paused = true;
    let html = render(dock);
    assert!(html.contains("data-paused=\"true\""), "{html}");
    assert!(html.contains(">Resume<"), "{html}");
    assert!(html.contains("log-body paused"), "{html}");
    assert!(html.contains("not read while paused"), "{html}");
}

#[test]
fn the_split_renders_both_panes_with_the_focused_one_marked() {
    let mut dock = running_dock();
    dock.apply(DockAction::Split);
    let html = render(dock);
    assert_eq!(html.matches("class=\"dpane log").count(), 2, "{html}");
    assert!(html.contains("dpane log focused"), "{html}");
    assert!(html.contains("dock-body split"), "{html}");
}

#[test]
fn an_empty_pane_explains_itself() {
    let mut dock = LogDock::default();
    dock.open_pod(pod("idle"));
    let html = render(dock);
    assert!(html.contains("No log lines yet."), "{html}");
}

#[test]
fn a_search_with_no_hits_says_so_instead_of_showing_a_blank_pane() {
    let mut dock = running_dock();
    dock.panes[0].filter = "needle".to_string();
    let html = render(dock);
    assert!(html.contains("No lines match the search."), "{html}");
    assert!(html.contains("0 of 5 lines match"), "{html}");
}

#[test]
fn tab_strip_renders_close_pin_temporary_and_number_badges() {
    let mut dock = LogDock {
        open: true,
        ..LogDock::default()
    };
    dock.set_choices(vec![pod("api"), pod("worker")]);
    dock.open_pod(pod("api"));
    dock.apply(DockAction::NewTerminal);
    dock.apply(DockAction::Split);
    dock.apply(DockAction::FocusTab(openkite_ui::logs::DockTabRef::Log(0)));
    let before_pin = render(dock.clone());
    assert!(
        before_pin.contains("dock-tab active focused temporary"),
        "{before_pin}"
    );
    assert!(
        before_pin.contains("data-act=\"close-tab\""),
        "{before_pin}"
    );
    assert!(before_pin.contains("data-act=\"pin\""), "{before_pin}");
    assert!(before_pin.contains("tab-badge"), "{before_pin}");
    assert!(
        before_pin.contains("aria-label=\"Close tab\""),
        "{before_pin}"
    );
    dock.apply(DockAction::TogglePin);
    let after_pin = render(dock);
    assert!(
        after_pin.contains("class=\"dock-tab active focused\""),
        "{after_pin}"
    );
    assert!(
        !after_pin.contains("dock-tab active focused temporary"),
        "{after_pin}"
    );
    assert!(after_pin.contains("tab-btn pinned"), "{after_pin}");
}

fn workload_pod() -> PodChoice {
    PodChoice::new("pod/prod/checkout-7f-abc", "checkout-7f-abc", "prod")
        .with_workload("Deployments", "checkout")
        .with_subtitle("prod · checkout-7f-abc")
        .with_status("Running")
}

#[test]
fn add_tab_menu_renders_mockup_modes_search_groups_and_footer() {
    let mut dock = LogDock {
        open: true,
        ..LogDock::default()
    };
    dock.set_choices(vec![pod("api"), pod("worker"), workload_pod()]);
    dock.apply(DockAction::OpenAddMenu);
    let html = render(dock.clone());
    assert!(html.contains("id=\"addTab\""), "{html}");
    assert!(html.contains("row-menu add-menu"), "{html}");
    assert!(
        !html.contains("position:fixed;right:12px;bottom:64px"),
        "menu must be placed by the position script: {html}"
    );
    assert!(
        html.contains("placeholder=\"Search pods, deployments, jobs…\""),
        "{html}"
    );
    assert!(
        html.contains("aria-label=\"Search workloads for logs\""),
        "{html}"
    );
    assert!(html.contains("role=\"combobox\""), "{html}");
    assert!(html.contains("aria-controls=\"amList\""), "{html}");
    assert!(html.contains("autocomplete=\"off\""), "{html}");
    assert!(html.contains("spellcheck=\"false\""), "{html}");
    assert!(html.contains("class=\"am-modes\""), "{html}");
    assert!(html.contains("aria-label=\"Open as\""), "{html}");
    let logs = button_containing(&html, "data-mode=\"logs\"");
    assert!(logs.contains("class=\"chip active\""), "{logs}");
    assert!(logs.contains("aria-pressed=\"true\""), "{logs}");
    let shell = button_containing(&html, "data-mode=\"shell\"");
    assert!(shell.contains("class=\"chip\""), "{shell}");
    assert!(!shell.contains("active"), "{shell}");
    assert!(shell.contains("aria-pressed=\"false\""), "{shell}");
    assert!(html.contains("class=\"am-list\""), "{html}");
    assert!(html.contains("id=\"amList\""), "{html}");
    assert!(html.contains("class=\"menu-group\""), "{html}");
    assert!(html.contains("Pods"), "{html}");
    assert!(html.contains("Deployments"), "{html}");
    assert!(html.contains("class=\"am-row\""), "{html}");
    let first = button_containing(&html, "id=\"am0\"");
    assert!(first.contains("role=\"option\""), "{first}");
    assert!(first.contains("data-i=\"0\""), "{first}");
    assert!(first.contains("aria-selected=\"true\""), "{first}");
    assert!(first.contains("class=\"am-main\""), "{first}");
    assert!(first.contains("class=\"am-l\""), "{first}");
    assert!(first.contains("class=\"am-s\""), "{first}");
    let deployed = button_containing(&html, "id=\"am2\"");
    assert!(deployed.contains("checkout"), "{deployed}");
    assert!(deployed.contains("prod · checkout-7f-abc"), "{deployed}");
    assert!(deployed.contains("class=\"pill success\""), "{deployed}");
    assert!(deployed.contains("class=\"dot ok\""), "{deployed}");
    assert!(deployed.contains("Running"), "{deployed}");
    assert!(!deployed.contains("aria-selected=\"true\""), "{deployed}");
    for forbidden in [
        "am-pod",
        "am-group",
        "data-container=",
        "Shell ·",
        "Logs ·",
        "data-add=",
    ] {
        assert!(
            !html.contains(forbidden),
            "old add-menu markup {forbidden}: {html}"
        );
    }
    assert!(html.contains("class=\"am-foot\""), "{html}");
    let footer = button_containing(&html, "data-new=\"term\"");
    assert!(footer.contains("class=\"cm-act\""), "{footer}");
    assert!(footer.contains("New terminal"), "{footer}");
    assert_eq!(
        html.matches("data-mode=\"").count(),
        2,
        "exactly two mode chips: {html}"
    );

    assert!(dock.apply(DockAction::SetAddMenuQuery("zzz".to_string())));
    let empty = render(dock.clone());
    assert!(empty.contains("class=\"muted-note am-empty\""), "{empty}");
    assert!(
        empty.contains("No pod or workload matches “zzz”."),
        "{empty}"
    );

    dock.apply(DockAction::SetAddMenuMode(AddMenuMode::Shell));
    let shell_mode = render(dock);
    let logs = button_containing(&shell_mode, "data-mode=\"logs\"");
    assert!(logs.contains("aria-pressed=\"false\""), "{logs}");
    assert!(!logs.contains("active"), "{logs}");
    let shell = button_containing(&shell_mode, "data-mode=\"shell\"");
    assert!(shell.contains("class=\"chip active\""), "{shell}");
    assert!(shell.contains("aria-pressed=\"true\""), "{shell}");
}

#[test]
fn add_tab_menu_status_pill_dot_and_tone_follow_ready_over_desired() {
    let choice = |name: &str, status: &str| {
        PodChoice::new(
            &format!("deployment/prod/{name}"),
            &format!("{name}-7f-abc"),
            "prod",
        )
        .with_workload("Deployments", name)
        .with_subtitle(&format!("prod · {name}-7f-abc"))
        .with_status(status)
    };
    let mut dock = LogDock {
        open: true,
        ..LogDock::default()
    };
    dock.set_choices(vec![
        choice("full", "2/2"),
        choice("partial", "1/2"),
        choice("down", "0/2"),
    ]);
    assert!(dock.apply(DockAction::OpenAddMenu));
    let html = render(dock);
    for (at, tone, dot, text) in [
        (0, "success", "ok", "2/2"),
        (1, "warn", "warn", "1/2"),
        (2, "danger", "err", "0/2"),
    ] {
        let row = button_containing(&html, &format!("id=\"am{at}\""));
        assert!(
            row.contains(&format!("class=\"pill {tone}\"")),
            "row {at} pill tone must be {tone}: {row}"
        );
        assert!(
            row.contains(&format!("class=\"dot {dot}\"")),
            "row {at} pill dot must be {dot}: {row}"
        );
        assert!(
            row.contains(&format!(">{text}<")),
            "row {at} keeps the ready/desired text {text}: {row}"
        );
    }
}

#[test]
fn add_tab_menu_picks_log_and_shell_rows_and_closes_menu() {
    let mut dock = LogDock {
        open: true,
        ..LogDock::default()
    };
    dock.set_choices(vec![pod("api"), pod("worker"), workload_pod()]);
    assert!(dock.apply(DockAction::OpenAddMenu));

    let rows = dock.add_menu_rows();
    assert_eq!(rows.len(), 3, "only real rows are offered: {rows:?}");
    assert_eq!(rows[0].group, "Pods");
    assert_eq!(rows[0].label, "api");
    assert_eq!(rows[0].namespace, "prod");
    assert_eq!(rows[0].detail, "prod");
    assert_eq!(rows[0].containers, vec!["main", "istio-proxy"]);
    assert_eq!(rows[2].group, "Deployments");
    assert_eq!(rows[2].label, "checkout");
    assert_eq!(rows[2].status.as_deref(), Some("Running"));

    let index = rows
        .iter()
        .position(|row| row.pod_id == "pod/prod/api")
        .unwrap();
    assert!(dock.apply(DockAction::PickAddMenuRow(index)));
    assert!(
        !dock.add_menu.open,
        "the menu closes after picking a log row"
    );
    assert_eq!(dock.panes.len(), 1);
    assert_eq!(dock.panes[0].pod.id, "pod/prod/api");
    let strip = dock.tab_strip();
    let tab = strip
        .iter()
        .find(|tab| tab.id == DockTabRef::Log(0))
        .expect("the picked pod opens a logs tab");
    assert_eq!(tab.label, "api");

    let deploy = dock
        .add_menu_rows()
        .iter()
        .position(|row| row.pod_id == "pod/prod/checkout-7f-abc")
        .unwrap();
    dock.apply(DockAction::OpenAddMenu);
    assert!(dock.apply(DockAction::PickAddMenuRow(deploy)));
    assert!(!dock.add_menu.open);
    assert_eq!(dock.panes.len(), 2);
    assert_eq!(dock.panes[1].pod.id, "pod/prod/checkout-7f-abc");
    let strip = dock.tab_strip();
    let tab = strip
        .iter()
        .find(|tab| tab.id == DockTabRef::Log(1))
        .unwrap();
    assert_eq!(tab.label, "checkout");

    assert!(dock.apply(DockAction::OpenAddMenu));
    assert!(dock.apply(DockAction::SetAddMenuMode(AddMenuMode::Shell)));
    assert!(dock.apply(DockAction::SetAddMenuQuery("api".to_string())));
    assert!(dock.apply(DockAction::PickAddMenuRow(0)));
    assert!(
        !dock.add_menu.open,
        "the menu closes after picking a shell row"
    );
    assert_eq!(dock.extra_terms.len(), 1);
    let (choice, container) = dock
        .active_terminal_choice()
        .expect("the picked shell is the active pod-bound terminal");
    assert_eq!(choice.id, "pod/prod/api");
    assert_eq!(choice.namespace, "prod");
    assert_eq!(container.as_deref(), Some("main"));
    assert_eq!(dock.extra_terms[0].label, "sh · api");
}

#[test]
fn add_menu_position_script_matches_place_pop() {
    for needle in [
        "#addTab",
        ".add-menu",
        "getBoundingClientRect",
        "offsetWidth",
        "offsetHeight",
        "window.innerWidth - w - 8",
        "r.left",
        "r.bottom + h + 8 > window.innerHeight",
        "r.top - h - 4",
        "r.bottom + 4",
        "#amInput",
        "matchMedia",
        "(hover:hover)",
    ] {
        assert!(
            ADD_MENU_POSITION_SCRIPT.contains(needle),
            "position script missing {needle}: {ADD_MENU_POSITION_SCRIPT}"
        );
    }
}

#[test]
fn split_panes_render_per_pane_close_and_swap_controls() {
    let mut dock = running_dock();
    dock.apply(DockAction::Split);
    let html = render(dock);
    assert!(html.contains("data-act=\"swap\""), "{html}");
    assert!(html.contains("data-act=\"close-pane\""), "{html}");
    assert!(html.contains("aria-label=\"Close pane\""), "{html}");
    assert_eq!(html.matches("data-act=\"close-pane\"").count(), 2, "{html}");
}

#[test]
fn log_tools_render_previous_next_hit_and_highlight_state() {
    let mut dock = running_dock();
    let off = render(dock.clone());
    assert!(off.contains("data-k=\"previous\""), "{off}");
    assert!(off.contains("data-k=\"next\""), "{off}");
    assert!(off.contains("aria-label=\"Previous search hit\""), "{off}");
    assert!(off.contains("aria-label=\"Next search hit\""), "{off}");
    let hl = button_html(&off, "data-k=\"hl\"");
    assert!(hl.contains("aria-pressed=\"false\""), "{hl}");
    assert!(!off.contains("hl-mode"), "{off}");

    let seq = dock.panes[0].lines[1].seq;
    dock.panes[0].filter = "slow".to_string();
    dock.panes[0].highlight_mode = true;
    assert!(dock.apply(DockAction::PreviousHit));
    assert!(dock.panes[0].toggle_highlight(seq));
    let on = render(dock);
    let hl = button_html(&on, "data-k=\"hl\"");
    assert!(hl.contains("aria-pressed=\"true\""), "{hl}");
    assert!(on.contains("log-body hl-mode"), "{on}");
    assert!(on.contains("log-line hit hl"), "{on}");
}

#[test]
fn log_search_matches_render_as_mark_and_escape_markup() {
    let mut dock = LogDock::default();
    let mut p = LogPane::new(pod("api"));
    p.ingest(&["10:24:00.000 INFO <img src=x onerror=alert(1)> alpha & beta".to_string()]);
    p.filter = "alpha".to_string();
    dock.panes.push(p);
    dock.open = true;
    let html = render(dock);
    assert!(
        html.contains("&lt;img src=x onerror=alert(1)&gt; <mark>alpha</mark> &amp; beta"),
        "{html}"
    );
    assert!(!html.contains("<img"), "raw markup leaked: {html}");
    assert_eq!(html.matches("<mark>alpha</mark>").count(), 1, "{html}");
}

#[test]
fn drag_bridge_maps_reorders_and_pane_drops_to_model_actions() {
    // Dropping before index 2 in [0, 1, 2] lands after index 0: final index 1.
    assert_eq!(
        dock_drag_action("reorder:0:2:0", 3),
        Some(DockAction::MoveTab { from: 0, to: 1 })
    );
    // Dropping the last tab after index 0 in [0, 1, 2] lands at final index 1.
    assert_eq!(
        dock_drag_action("reorder:2:0:1", 3),
        Some(DockAction::MoveTab { from: 2, to: 1 })
    );
    assert_eq!(
        dock_drag_action("reorder:1:2:1", 3),
        Some(DockAction::MoveTab { from: 1, to: 2 })
    );
    assert_eq!(
        dock_drag_action("pane:Log(0):1", 2),
        Some(DockAction::DropTabOnPane {
            tab: DockTabRef::Log(0),
            zone: 1,
        })
    );
    assert_eq!(
        dock_drag_action("pane:Terminal(2):0", 2),
        Some(DockAction::DropTabOnPane {
            tab: DockTabRef::Terminal(2),
            zone: 0,
        })
    );
    for bad in [
        "reorder:0:0:1",
        "reorder:0:3:0",
        "reorder:0:2:2",
        "reorder:x:2:0",
        "reorder:0:2",
        "reorder:0:2:0:extra",
        "reorder:3:2:0",
        "pane:Log(0):2",
        "pane:Log(0)",
        "pane:Log(x):0",
        "pane:Watch(0):1",
        "pane:Log(0):0:extra",
        "pane::1",
        "unknown:0:1",
        "",
    ] {
        assert_eq!(dock_drag_action(bad, 3), None, "{bad}");
    }
}

#[test]
fn drag_tab_ref_tokens_only_accept_known_numeric_refs() {
    assert_eq!(parse_dock_tab_ref("Log(0)"), Some(DockTabRef::Log(0)));
    assert_eq!(parse_dock_tab_ref("Log(12)"), Some(DockTabRef::Log(12)));
    assert_eq!(
        parse_dock_tab_ref("Terminal(0)"),
        Some(DockTabRef::Terminal(0))
    );
    assert_eq!(
        parse_dock_tab_ref("Terminal(7)"),
        Some(DockTabRef::Terminal(7))
    );
    for bad in [
        "Log()",
        "Log(x)",
        "Log(0",
        "Log(0))",
        "log(0)",
        "Terminal",
        "Terminal(-1)",
        "Terminal(2)x",
        "Pod(0)",
        "",
    ] {
        assert_eq!(parse_dock_tab_ref(bad), None, "{bad}");
    }
}

#[test]
fn keyboard_tab_reorder_accepts_only_shift_arrow_left_and_right() {
    assert_eq!(dock_keyboard_move(Key::ArrowLeft, true, 1, 3), Some(0));
    assert_eq!(dock_keyboard_move(Key::ArrowRight, true, 1, 3), Some(2));
    assert_eq!(dock_keyboard_move(Key::ArrowLeft, false, 1, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowRight, false, 1, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowDown, true, 1, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowUp, true, 1, 3), None);
    assert_eq!(dock_keyboard_move(Key::Home, true, 1, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowLeft, true, 0, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowRight, true, 2, 3), None);
    assert_eq!(dock_keyboard_move(Key::ArrowLeft, true, 0, 1), None);
}

#[test]
fn dock_render_exposes_tab_drag_bridge_stage_and_pane_refs() {
    let mut dock = running_dock();
    assert!(dock.apply(DockAction::Split));
    let html = render(dock);
    assert!(html.contains("class=\"dock-stage\""), "{html}");
    assert!(html.contains("id=\"dockDragBridge\""), "{html}");
    assert!(html.contains("class=\"dock-drag-bridge\""), "{html}");
    assert!(html.contains("type=\"hidden\""), "{html}");
    assert!(html.contains("data-tab-drag-bridge=\"true\""), "{html}");
    assert!(html.contains("data-tab-ref=\"Log(0)\""), "{html}");
    assert!(html.contains("data-tab-ref=\"Log(1)\""), "{html}");
    assert!(html.contains("data-pane-ref=\"Log(0)\""), "{html}");
    assert!(html.contains("data-pane-ref=\"Log(1)\""), "{html}");
}

#[test]
fn tab_drag_script_has_threshold_capture_ghost_hints_and_cleanup() {
    let script = DOCK_TAB_DRAG_SCRIPT;
    for needle in [
        "window.__okDockTabDrag",
        "setPointerCapture",
        "releasePointerCapture",
        ".tab-main",
        "event.target.closest('button') !== main",
        "moved < 6",
        "moved > 10",
        "300",
        "pointercancel",
        "lostpointercapture",
        "pointerleave",
        "event.key === 'Escape'",
        "pointermove",
        "pointerup",
        "tab-ghost",
        "data-tab-drag-ghost",
        "drop-before",
        "drop-after",
        "drop-hint",
        "data-drop-hint",
        "dataset.zone",
        "dataset.mode",
        "tab-dragging",
        "classList.add('dragging')",
        "dockDragBridge",
        "dispatchEvent(new Event('input'",
        "'reorder:'",
        "'pane:'",
        "dataset.tabRef",
        "dataset.paneRef",
    ] {
        assert!(script.contains(needle), "missing {needle}");
    }
    assert!(
        script.contains("if (drag.type === 'touch')"),
        "touch long-press path missing"
    );
    assert!(
        script.contains("let suppressClick") && script.contains("setTimeout"),
        "post-drag click suppression missing"
    );
}

#[test]
fn log_toolbar_renders_download_control() {
    let html = render(running_dock());
    let download = button_html(&html, "data-k=\"dl\"");
    assert!(
        download.contains("aria-label=\"Download logs\""),
        "{download}"
    );
    assert!(
        download.contains("title=\"Download buffered log text\""),
        "{download}"
    );
    assert!(download.contains("Download"), "{download}");
}

#[test]
fn generated_console_css_styles_dock_handle_badge_swap_open_and_motion() {
    let css = include_str!("../assets/console.css");
    for needle in [
        ".dock-handle{position:fixed;right:20px;bottom:12px;z-index:54;",
        ".dock-handle:hover{",
        ".dock-handle:focus-visible{outline:2px solid var(--accent);outline-offset:3px}",
        "body.dock-open .dock-handle{bottom:calc(var(--dock-h) + 24px)}",
        ".dock-handle .ic .icon{width:18px;height:18px;",
        ".dock-handle .ic-dock{display:inline-flex}",
        ".dock-handle .ic-down{display:none}",
        ".dock-handle[aria-pressed=\"true\"] .ic-dock{display:none}",
        ".dock-handle[aria-pressed=\"true\"] .ic-down{display:inline-flex}",
        ".handle-badge{position:absolute;top:-4px;right:-4px;",
        ".dock-handle[aria-pressed=\"true\"] .handle-badge{display:none}",
        "body.dock-open .dock-handle{bottom:calc(74px + var(--dock-h) + 16px)}",
        ".dock-handle{display:none}",
        "@media (prefers-reduced-motion:reduce){ .dock-handle,.drop-hint{transition:none} }",
        "#dockDragBridge,.dock-drag-bridge{display:none !important}",
    ] {
        assert!(css.contains(needle), "missing CSS rule: {needle}");
    }
}

#[test]
fn generated_console_css_styles_add_menu_markup_classes_and_backdrop() {
    let css = include_str!("../assets/console.css");
    for needle in [
        ".am-modes .chip{min-height:36px}",
        ".am-list{height:min(300px,42vh);overflow-y:auto;padding:0 6px 6px;overscroll-behavior:contain}",
        ".am-row[aria-selected=\"true\"]{background:color-mix(in oklab,var(--accent) 13%, var(--mix))}",
        ".am-main{display:flex;flex-direction:column;min-width:0;flex:1;line-height:1.25}",
        ".am-foot{display:flex;flex-direction:column;padding:6px;border-top:1px solid var(--border)}",
    ] {
        assert!(css.contains(needle), "missing add-menu CSS rule: {needle}");
    }
    for stale in [
        ".am-pod",
        ".am-mode{",
        ".am-group{",
        ".add-menu-backdrop",
        "right:12px;bottom:64px",
    ] {
        assert!(
            !css.contains(stale),
            "obsolete add-menu CSS rule survived: {stale}"
        );
    }
}

#[test]
fn mobile_console_dock_trigger_remains_in_shell() {
    let shell = include_str!("../src/shell.rs");
    assert!(shell.contains("\"data-action\": \"dock-tab\""), "{shell}");
    assert!(
        shell.contains("Console"),
        "mobile Console tab label missing"
    );
}
