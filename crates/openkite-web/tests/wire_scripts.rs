//! Gate: wire scripts must resolve DOM nodes at event time, never at script load.
//!
//! Every `wire_*.rs` script is inline in the server-rendered HTML, so it is evaluated
//! *before* the wasm client hydrates. Hydration then removes the SSR `#ok-shell` tree,
//! which silently kills any listener bound to the nodes that existed at that moment:
//! the drawer stops opening, the row menu stops opening, and nothing in the logs says
//! why. The fix is always the same shape — delegate from `document`, resolve with
//! `event.target.closest(selector)` inside the trigger's own root — so this test makes
//! the broken shape unrepresentable instead of relying on a reviewer to spot it.
//!
//! The rule is checked on the generated script text, not on the Rust source, so a new
//! `wire_*.rs` is covered the moment it emits a `<script>`.

use std::fs;
use std::path::{Path, PathBuf};

fn wire_sources() -> Vec<(PathBuf, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    for entry in fs::read_dir(&dir).expect("read src") {
        let path = entry.expect("dir entry").path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.starts_with("wire_") && name.ends_with(".rs") {
            let source = fs::read_to_string(&path).expect("read wire module");
            found.push((path, source));
        }
    }
    found.sort();
    found
}

/// Extract the contents of every Rust raw string literal in `source`.
///
/// The scripts are one raw literal each; walking literals (rather than the whole file)
/// keeps assertions from tripping over the Rust that wraps them and over test fixtures
/// that quote a needle.
fn raw_strings(source: &str) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index + 1 < bytes.len() {
        if bytes[index] == b'r' && bytes[index + 1] == b'#' {
            let mut hashes = 0;
            let mut cursor = index + 1;
            while cursor < bytes.len() && bytes[cursor] == b'#' {
                hashes += 1;
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'"' {
                let body_start = cursor + 1;
                let terminator = format!("\"{}", "#".repeat(hashes));
                if let Some(offset) = source[body_start..].find(&terminator) {
                    out.push(&source[body_start..body_start + offset]);
                    index = body_start + offset + terminator.len();
                    continue;
                }
            }
        }
        index += 1;
    }
    out
}

/// Assignments that capture a node while the script is being evaluated.
fn load_time_captures(script: &str) -> Vec<String> {
    script
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let declares =
                line.starts_with("var ") || line.starts_with("let ") || line.starts_with("const ");
            if !declares {
                return None;
            }
            let (_, initializer) = line.split_once('=')?;
            let captures = initializer.contains("document.querySelector(")
                || initializer.contains("document.getElementById(");
            captures.then(|| line.to_string())
        })
        .collect()
}

#[test]
fn wire_scripts_do_not_cache_nodes_at_load() {
    let modules = wire_sources();
    assert!(
        modules.len() >= 4,
        "expected wire_shell/wire_menu/wire_actions/wire_overview, found {:?}",
        modules.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );

    let mut scripts = 0;
    let mut wired: Vec<String> = Vec::new();
    for (path, source) in &modules {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut from_module = 0;
        for (index, literal) in raw_strings(source).iter().enumerate() {
            if !literal.contains("<script") {
                continue;
            }
            scripts += 1;
            from_module += 1;
            let where_ = format!("{name} script #{index}");

            // 1. No node is looked up by id. Ids exist in both the SSR and the live
            //    tree for the length of a hydration, so an id lookup can answer with
            //    the tree that is about to be removed.
            assert!(
                !literal.contains("document.getElementById("),
                "{where_} looks a node up by id; scope the lookup to \
                 event.target.closest('#ok-shell-root') || document instead"
            );

            // 2. No node is captured while the script is being evaluated. This is the
            //    exact shape that dies when hydration removes the SSR chrome.
            let captures = load_time_captures(literal);
            assert!(
                captures.is_empty(),
                "{where_} caches nodes at load time, so hydration removes them from \
                 under the listeners: {captures:?}. Resolve nodes inside the handler \
                 from event.target."
            );

            // 3. Any script that binds listeners must delegate and must scope to the
            //    live root, or the listener fires but drives the wrong tree.
            if literal.contains("addEventListener(") {
                assert!(
                    literal.contains("closest("),
                    "{where_} binds listeners without event.target.closest(...), \
                     which is the only way to find the node that was clicked after a \
                     tree swap"
                );
                assert!(
                    literal.contains("#ok-shell-root"),
                    "{where_} binds listeners without scoping to #ok-shell-root, so a \
                     duplicated node in the retiring SSR tree can be driven instead of \
                     the live one"
                );
            }
        }
        // A module that ships JavaScript but no `<script>` literal would slip past the
        // checks above, so it is a failure of its own.
        assert!(
            from_module > 0 || !source.contains("addEventListener("),
            "{name} contains interactive JavaScript but no <script> raw literal for this \
             gate to inspect; keep the payload in one raw string"
        );
        if from_module > 0 {
            wired.push(name);
        }
    }

    for required in ["wire_shell.rs", "wire_menu.rs", "wire_actions.rs"] {
        assert!(
            wired.iter().any(|name| name == required),
            "{required} shipped no script this gate could check (checked {wired:?})"
        );
    }
    assert!(scripts >= 3, "only found {scripts} wire scripts to check");
}

/// The scrim is a phone-only presentation. Markup never carries `show` (a regression test in
/// `openkite-ui` pins that), so this script is the only writer of the class: if it stops
/// gating on the shell's narrow breakpoint, the scrim comes back over the table at desktop
/// width and the row click that should switch the panel lands on a `z-index: 65` blocker.
#[test]
fn the_inspector_scrim_is_gated_by_the_narrow_breakpoint() {
    let script = openkite_web::wire_inspector::inspector_script();

    assert!(
        script.contains("var NARROW = 1024;"),
        "the scrim must reuse the shell's drawer threshold, not invent one: {script}"
    );
    assert!(
        script.contains("classList.toggle('show'"),
        "the scrim class is toggled by this script and nothing else: {script}"
    );
    assert!(
        script.contains("getAttribute('data-open')"),
        "the panel's own data-open is the source of truth for the scrim: {script}"
    );
    assert!(
        script.contains("[data-open=\"inspector\"]"),
        "a row activation has to re-sync the scrim after it opens the panel: {script}"
    );
    assert!(
        script.contains(", .chart-card')"),
        "a chart card click has to re-sync the scrim when it opens the metric pane: {script}"
    );
    assert!(
        script.contains("'touchstart'") && script.contains("[data-part=\"close\"]"),
        "a full-bleed sheet can only be dismissed by a sweep, so the gesture has to stay: {script}"
    );
}

#[test]
fn the_inspector_script_covers_the_metric_pane_scrim_and_pointer_drag() {
    let script = openkite_web::wire_inspector::inspector_script();

    assert!(
        !script.contains(":not(.metric-inspector)"),
        "the metric pane renders its own scrim and must not be excluded: {script}"
    );
    assert!(
        script.contains("'.inspector-scrim'") && script.contains("'.inspector'"),
        "scrim sync and drag have to resolve both inspector kinds: {script}"
    );
    assert!(
        script.contains(".inspector[data-open=\"true\"]"),
        "drag targets whichever inspector is open: {script}"
    );
    assert!(
        script.contains("'pointerdown'")
            && script.contains("'pointermove'")
            && script.contains("'pointerup'")
            && script.contains("pointercancel"),
        "pointer drag has to follow the finger and settle on cancel: {script}"
    );
    assert!(
        script.contains("event.isPrimary") && script.contains("event.pointerType"),
        "drag is primary-pointer only and mouse drag is restricted to the header: {script}"
    );
    assert!(
        script.contains(".inspector-header, .insp-handle") && script.contains("Math.abs(dy) > 12"),
        "a vertical gesture must stay a scroll: {script}"
    );
    assert!(
        script.contains("translateX(")
            && script.contains("width * 0.3")
            && script.contains("elapsed < 280")
            && !script.contains("!cancelled"),
        "drag dismisses past 30% width or a quick flick on pointerup and pointercancel: {script}"
    );
}
