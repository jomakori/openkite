//! The search sheet's markup: one dialog that is always in the DOM, shown by `aria-hidden`.
//!
//! Rendering always — rather than mounting on open — is what makes Cmd/Ctrl-K instant and
//! keeps the input's value inside the document, so the hydrated app and the server-rendered
//! shell agree on what the sheet looks like closed.
//!
//! Interaction state lives in [`crate::search_sheet::Sheet`]; this module only translates
//! DOM events into that model's vocabulary ([`Key`], scope, query, accept).

use dioxus::prelude::*;

use crate::search_sheet::{Chip, Group, Key, Scope};

/// Keyboard event key, aliased so the sheet's own [`Key`] keeps the short name.
use dioxus::prelude::Key as DomKey;

/// Container the hydration client mounts the live shell tree into.
///
/// The document holds the sheet twice: once in the server-rendered chrome (`#ok-shell`)
/// and once in the hydrated tree (`#ok-shell-root`). Only the second one is wired to the
/// app, so it is the one every lookup must find.
pub const LIVE_ROOT_ID: &str = "ok-shell-root";

/// Installs `window.__okSheet`, the sheet's only way of finding its own DOM.
///
/// Both copies of the sheet carry `id="searchSheet"`, `id="sheetInput"` and
/// `[data-search-open]`/`[data-search-close]`, and `getElementById` answers with the first
/// match in document order — the server-rendered copy, whose controls belong to no app
/// state. That is why Cmd/Ctrl-K used to do nothing: the shortcut clicked a button in the
/// inert tree. Every lookup therefore starts inside [`LIVE_ROOT_ID`] and only falls back
/// to the last match in the document when that root is absent (an SSR-only document, or
/// a script running before the mount). Prepended to every script below, so a script never
/// depends on another effect having run first.
pub const PRELUDE: &str = "(() => {
  if (window.__okSheet) return;
  const live = (selector) => {
    const root = document.getElementById('ok-shell-root');
    if (root) {
      const scoped = root.querySelector(selector);
      if (scoped) return scoped;
    }
    const all = document.querySelectorAll(selector);
    return all.length ? all[all.length - 1] : null;
  };
  window.__okSheet = {
    live,
    sheet: () => live('.search-sheet'),
    input: () => live('#sheetInput'),
    invoker: null,
    focusIn(depth) {
      const input = this.input();
      if (input) {
        input.focus();
        if (document.activeElement === input) return;
      }
      if (depth > 0) requestAnimationFrame(() => this.focusIn(depth - 1));
    },
    open() {
      const active = document.activeElement;
      this.invoker = active && active !== document.body ? active : live('[data-search-open]');
      this.focusIn(4);
    },
    close() {
      const input = this.input();
      if (input) input.value = '';
      const target = this.invoker && this.invoker.isConnected ? this.invoker : live('[data-search-open]');
      this.invoker = null;
      if (target) target.focus();
    },
  };
})();";

/// Wraps a script body so it runs with [`PRELUDE`] already installed.
pub fn sheet_script(body: &str) -> String {
    format!("{PRELUDE}\n{body}")
}

/// Move focus into the field, remembering what had it so close can hand it back.
///
/// Runs from an effect, i.e. after the `open` class has been committed: the invoker is
/// still the control the user clicked, and the field is no longer `display:none`.
pub const OPEN_FOCUS: &str =
    "(() => { const sheet = window.__okSheet; if (sheet) sheet.open(); })()";

/// Hand focus back to the control that opened the sheet, and empty the field.
///
/// The model drops its draft on close, but the browser keeps the typed value because the
/// user edited it; without this reset a reopen would show stale text over an empty query.
pub const CLOSE_FOCUS: &str =
    "(() => { const sheet = window.__okSheet; if (sheet) sheet.close(); })()";

/// Keep the active row visible when the keyboard walks past the scroll viewport.
fn scroll_active(id: &str) -> String {
    sheet_script(&format!(
        "(() => {{ const el = window.__okSheet.live('#{}'); if (el) el.scrollIntoView({{ block: 'nearest' }}); }})()",
        id.replace('\'', "")
    ))
}

/// Tab from the last control in the sheet, wrapping to the first.
const TRAP_NEXT: &str = "(() => {
  const sheet = (document.activeElement && document.activeElement.closest('.search-sheet')) || window.__okSheet.sheet();
  if (!sheet) return;
  const items = [...sheet.querySelectorAll('input, button')].filter((el) => !el.disabled && el.offsetParent !== null);
  if (!items.length) return;
  const at = items.indexOf(document.activeElement);
  items[at + 1 >= items.length ? 0 : at + 1].focus();
})()";

/// Shift-Tab from the first control in the sheet, wrapping to the last.
const TRAP_PREV: &str = "(() => {
  const sheet = (document.activeElement && document.activeElement.closest('.search-sheet')) || window.__okSheet.sheet();
  if (!sheet) return;
  const items = [...sheet.querySelectorAll('input, button')].filter((el) => !el.disabled && el.offsetParent !== null);
  if (!items.length) return;
  const at = items.indexOf(document.activeElement);
  items[at <= 0 ? items.length - 1 : at - 1].focus();
})()";

/// Cmd/Ctrl-K toggles the live sheet from anywhere; installed once per document.
///
/// The listener clicks the real controls rather than reaching into state, so there is one
/// open/close path whether the shortcut, the topbar button or the backdrop started it —
/// but both controls and the dialog are resolved through `window.__okSheet`, so the
/// server-rendered copy of the sheet can never answer instead of the live one.
const SHORTCUT: &str = "(() => {
  if (window.__okSheetShortcut) return;
  window.__okSheetShortcut = 1;
  document.addEventListener('keydown', (event) => {
    if (!(event.metaKey || event.ctrlKey) || (event.key !== 'k' && event.key !== 'K')) return;
    if (!window.__okSheet) return;
    const sheet = window.__okSheet.sheet();
    if (!sheet) return;
    event.preventDefault();
    const target = sheet.classList.contains('open')
      ? window.__okSheet.live('[data-search-close]')
      : window.__okSheet.live('[data-search-open]');
    if (target) target.click();
  });
})()";

/// Every script the view evaluates, for the tests that pin the resolver contract.
///
/// A new sheet script belongs here: each one has to go through [`sheet_script`], because a
/// bare `document` lookup can land on the server-rendered copy that no app state owns.
pub fn scripts() -> Vec<String> {
    vec![
        sheet_script(SHORTCUT),
        sheet_script(TRAP_NEXT),
        sheet_script(TRAP_PREV),
        sheet_script(OPEN_FOCUS),
        sheet_script(CLOSE_FOCUS),
        scroll_active("sheet-row-1"),
    ]
}

/// Inputs for the sheet.
#[derive(Props, Clone, PartialEq)]
pub struct SearchSheetProps {
    /// Whether the sheet is showing.
    pub open: bool,
    /// What the field holds; the draft, not the committed query.
    pub query: String,
    /// Id of the active row, for `aria-activedescendant`.
    pub active_id: String,
    /// Scope chips with their counts.
    pub chips: Vec<Chip>,
    /// Grouped results.
    pub groups: Vec<Group>,
    /// Empty-state line, when there is nothing to list.
    pub empty: Option<String>,
    /// A keystroke in the field.
    pub on_input: EventHandler<String>,
    /// A scope chip was chosen.
    pub on_scope: EventHandler<Scope>,
    /// A navigation key was pressed.
    pub on_key: EventHandler<Key>,
    /// A row was accepted; carries its route.
    pub on_accept: EventHandler<String>,
    /// The sheet asked to close.
    pub on_close: EventHandler<()>,
}

/// The sheet: dialog shell, scope chips, grouped results and the shortcut footer.
#[allow(non_snake_case)]
pub fn SearchSheet(props: SearchSheetProps) -> Element {
    let open = props.open;
    let sheet_class = if open {
        "search-sheet open"
    } else {
        "search-sheet"
    };
    let aria_hidden = if open { "false" } else { "true" };
    let expanded = if open { "true" } else { "false" };

    // Focus follows the dialog: the field on open, the invoker on close.
    //
    // Props are plain values, so an effect that captured `open` would never see it move:
    // these mirrors are re-written during render, and the effects read the signals, which
    // is what gives them a dependency to subscribe to.
    let mut open_signal = use_signal(|| open);
    if *open_signal.peek() != open {
        open_signal.set(open);
    }
    let mut active_signal = use_signal(|| props.active_id.clone());
    if *active_signal.peek() != props.active_id {
        active_signal.set(props.active_id.clone());
    }
    let mut was_open = use_signal(|| open);
    use_effect(move || {
        // Read nothing reactive here, so the helpers and the shortcut install once per
        // mounted app. The prelude goes first: the listener resolves the sheet through it.
        let script = sheet_script(SHORTCUT);
        spawn(async move {
            let _ = dioxus::document::eval(&script).await;
        });
    });
    use_effect(move || {
        let open = open_signal();
        let focus = if open { OPEN_FOCUS } else { CLOSE_FOCUS };
        if *was_open.peek() != open {
            // After the commit, never before: opening has to have flipped the class (so the
            // field is focusable) and closing has to have hidden the sheet (so the invoker
            // can take focus back) before either script runs.
            let script = sheet_script(focus);
            spawn(async move {
                let _ = dioxus::document::eval(&script).await;
            });
        }
        was_open.set(open);
    });
    // The results pane scrolls inside a capped height, so a row the arrows reach can sit
    // past the viewport; nudging it into view keeps the active highlight where the eye is.
    use_effect(move || {
        let id = active_signal();
        let open = open_signal();
        if open && !id.is_empty() {
            let script = scroll_active(&id);
            spawn(async move {
                let _ = dioxus::document::eval(&script).await;
            });
        }
    });

    let close = props.on_close;
    let scope_handler = props.on_scope;
    let key_handler = props.on_key;
    let accept_handler = props.on_accept;
    let input_handler = props.on_input;
    // Owned copies: rsx closures are `'static`, so the lists cannot borrow from props.
    let chips = props.chips.clone();
    let groups = props.groups.clone();
    let active_id = props.active_id.clone();
    let empty = props.empty.clone();
    let query = props.query.clone();

    rsx! {
        section {
            id: "searchSheet",
            class: "{sheet_class}",
            role: "dialog",
            "aria-modal": "true",
            "aria-hidden": "{aria_hidden}",
            "aria-labelledby": "searchSheetTitle",
            onkeydown: move |event| {
                let key = match event.key() {
                    DomKey::ArrowDown => Key::Next,
                    DomKey::ArrowUp => Key::Prev,
                    DomKey::Home => Key::First,
                    DomKey::End => Key::Last,
                    DomKey::Enter => Key::Accept,
                    DomKey::Escape => Key::Close,
                    DomKey::Tab => {
                        // Tab must stay inside the dialog while it is open.
                        event.prevent_default();
                        let script =
                            sheet_script(if event.modifiers().shift() { TRAP_PREV } else { TRAP_NEXT });
                        spawn(async move {
                            let _ = dioxus::document::eval(&script).await;
                        });
                        return;
                    }
                    _ => return,
                };
                event.prevent_default();
                key_handler.call(key);
            },
            h2 { id: "searchSheetTitle", class: "sr-only", "Search" }
            div { class: "sheet-bar",
                svg { class: "icon", use { href: "#i-search" } }
                input {
                    id: "sheetInput",
                    r#type: "search",
                    role: "combobox",
                    autocomplete: "off",
                    "aria-autocomplete": "list",
                    "aria-controls": "sheetResults",
                    "aria-expanded": "{expanded}",
                    "aria-activedescendant": "{active_id}",
                    "aria-label": "Search clusters, namespaces, workloads and applications",
                    placeholder: "Search clusters, namespaces, workloads…",
                    value: "{query}",
                    oninput: move |event| input_handler.call(event.value()),
                }
                button {
                    r#type: "button",
                    class: "icon-btn",
                    aria_label: "Close search",
                    "data-search-close": "true",
                    onclick: move |_| close.call(()),
                    svg { class: "icon", use { href: "#i-close" } }
                }
            }
            div { class: "chip-row sheet-scopes", role: "group", "aria-label": "Search scope",
                for chip in chips.into_iter() {
                    button {
                        key: "{chip.scope.key()}",
                        r#type: "button",
                        class: if chip.active { "chip flt" } else { "chip" },
                        "data-scope": "{chip.scope.key()}",
                        "aria-pressed": if chip.active { "true" } else { "false" },
                        onclick: move |_| scope_handler.call(chip.scope),
                        span { "{chip.label}" }
                        span { class: "ns-n", "{chip.count}" }
                    }
                }
            }
            div { id: "sheetResults", class: "sheet-results", role: "listbox", "aria-label": "Search results",
                if let Some(line) = empty.clone() {
                    p { class: "sr-empty", role: "status", "{line}" }
                }
                for group in groups.into_iter() {
                    div { key: "{group.scope.key()}-head", class: "sr-group", role: "presentation",
                        span { "{group.label}" }
                        span { class: "ns-n", "{group.count}" }
                    }
                    for row in group.rows.into_iter() {
                        button {
                            key: "{row.id}",
                            id: "{row.id}",
                            r#type: "button",
                            class: "sr-row",
                            role: "option",
                            tabindex: "-1",
                            "aria-selected": if row.id == active_id { "true" } else { "false" },
                            onclick: move |_| accept_handler.call(row.href.clone()),
                            svg { class: "icon", use { href: "#i-nav" } }
                            span { class: "sr-main",
                                span { class: "sr-l", "{row.title}" }
                                span { class: "sr-s", "{row.detail}" }
                            }
                            kbd { "↵" }
                        }
                    }
                }
            }
            div { class: "sheet-foot",
                span { kbd { "↑" } kbd { "↓" } "move" }
                span { kbd { "↵" } "open" }
                span { kbd { "esc" } "close" }
                span { kbd { "⌘K" } "search" }
            }
        }
        div { class: "sheet-backdrop", onclick: move |_| close.call(()) }
    }
}
