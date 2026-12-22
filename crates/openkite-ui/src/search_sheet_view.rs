//! The search sheet's markup: one dialog that is always in the DOM, shown by `aria-hidden`.
//!
//! Rendering always — rather than mounting on open — is what makes Cmd/Ctrl-K instant and
//! keeps the input's value inside the document, so the hydrated app and the server-rendered
//! shell agree on what the sheet looks like closed.
//!
//! Interaction state lives in [`crate::search_sheet::Sheet`]; this module only translates
//! DOM events into that model's vocabulary ([`Key`], scope, query, accept).

use dioxus::prelude::*;

use crate::search_sheet::{Chip, Group, Key, Row, Scope};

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

/// Empty the field in the DOM and hand focus back to it after a clear.
///
/// The X button is a clear, not a close: focus was on the button the pointer pressed, so
/// without this the next keystroke would go nowhere and the sheet would look dismissed.
pub const CLEAR_FOCUS: &str = "(() => {
  const sheet = window.__okSheet;
  if (!sheet) return;
  const input = sheet.input();
  if (input) input.value = '';
  sheet.focusIn(4);
})()";

/// Keep the active row visible when the keyboard walks past the scroll viewport.
fn scroll_active(id: &str) -> String {
    sheet_script(&format!(
        "(() => {{ const el = window.__okSheet.live('#{}'); if (el) el.scrollIntoView({{ block: 'nearest' }}); }})()",
        id.replace('\'', "")
    ))
}

/// Cmd/Ctrl-K toggles the live sheet from anywhere; installed once per document.
///
/// The listener clicks the real controls rather than reaching into state, so there is one
/// open/close path whether the shortcut, the topbar button or the backdrop started it —
/// but both controls and the dialog are resolved through `window.__okSheet`, so the
/// server-rendered copy of the sheet can never answer instead of the live one.
const SHORTCUT: &str = "(() => {
  if (window.__okSheetShortcut) return;
  window.__okSheetShortcut = 1;
  const typing = (node) => !!node && (node.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(node.tagName || ''));
  const covers = () => !!document.querySelector('.dlg-scrim:not([hidden]), .sidebar-backdrop.show');
  document.addEventListener('keydown', (event) => {
    if (!window.__okSheet) return;
    const sheet = window.__okSheet.sheet();
    if (!sheet) return;
    const open = sheet.classList.contains('open');
    if ((event.metaKey || event.ctrlKey) && (event.key === 'k' || event.key === 'K')) {
      event.preventDefault();
      const target = window.__okSheet.live(open ? '[data-search-close]' : '[data-search-open]');
      if (target) target.click();
      return;
    }
    // `/` is the mockup's quick search: a bare slash anywhere that is not a field, with no
    // dialog already painted over the page, opens the sheet on an empty query. A slash typed
    // into the field, or into any other input, must stay a slash.
    if (event.key !== '/' || typing(event.target) || event.ctrlKey || event.metaKey || event.altKey) return;
    if (open || covers()) return;
    event.preventDefault();
    const target = window.__okSheet.live('[data-search-open]');
    if (target) target.click();
  });
})()";

/// The sheet's grip drags it up to close; the header's search orb, the top strip and a
/// downward pull on the page drag it open.
///
/// One pointer pipeline for every direction, because the gesture is the same shape throughout:
/// a pointer starts on a handle, the sheet tracks the drag, and the release decides. A drag
/// down reveals the top-anchored sheet (`-100%` to `0`); a drag up on the sheet's own grip
/// dismisses it back above the viewport (`0` to `-100%`). The threshold is a fraction of the
/// sheet's own height (`offsetHeight`, floored so a shrunken sheet cannot be dismissed by a
/// twitch), measured from the pointer origin rather than from the last move, so a slow drift
/// and a flick need the same distance.
///
/// The top strip and the page pull answer only while the real content scroller (console.css's
/// `.main`) is at its own top — otherwise a downward drag belongs to whatever the user is
/// scrolled into, exactly as a native pull-to-refresh would expect. The strip also waits out a
/// slop and a direction before it commits (the orb is a small, deliberate handle and may
/// track from the first pixel, as before): a sideways or upward finger on the full-width strip
/// must stay the page's, not this gesture's. Touch pulls from the content and wheel/trackpad
/// pulls keep the mockup's thresholds and guards. There is no visible pull bar: the orb and
/// the grip are the only handles in the DOM.
const SHEET_DRAG: &str = "(() => {
  if (window.__okSheetDrag) return;
  window.__okSheetDrag = 1;
  const PASS = 0.38;
  const TWITCH = 5;
  const SLOP = 10;
  let drag = null;
  const sheetOf = () => (window.__okSheet ? window.__okSheet.sheet() : null);
  // The scroller the app actually scrolls (console.css's `.main`); looked up by selector,
  // not walked by ancestry, because the sheet is mounted beside it, not inside it. Falls back
  // to the document's own scrolling element so a layout without `.main` still reports
  // something sane instead of always claiming the top.
  const scroller = () => (window.__okSheet ? window.__okSheet.live('.main') : document.querySelector('.main'));
  const mainScrollTop = () => {
    const main = scroller();
    if (main) return main.scrollTop;
    const root = document.scrollingElement;
    return root ? root.scrollTop : 0;
  };
  const openSheet = () => {
    const control = window.__okSheet ? window.__okSheet.live('[data-search-open]') : null;
    if (control) control.click();
  };
  const settle = () => {
    const sheet = sheetOf();
    if (!sheet) return;
    sheet.style.transition = '';
    sheet.style.transform = '';
    sheet.classList.remove('pulling');
  };
  const follow = (sheet, progress, mode) => {
    const pct = (mode === 'close' ? -progress : progress - 1) * 100;
    sheet.style.transition = 'none';
    sheet.style.transform = 'translateY(' + pct + '%)';
  };
  document.addEventListener('pointerdown', (event) => {
    if (event.button > 0 || event.isPrimary === false || !event.target.closest) return;
    const sheet = sheetOf();
    if (!sheet) return;
    const open = sheet.classList.contains('open');
    const sheetGrip = !!event.target.closest('#sheetGrip');
    const orb = !!event.target.closest('[data-search-open]');
    const pullZone = !!event.target.closest('#pullZone');
    // Open: only the sheet's own grip drags it shut. Closed: the orb and the top strip drag
    // it in — the strip is a 10px edge whose shape is easy to miss, so both answer.
    if (open ? !sheetGrip : !(orb || pullZone)) return;
    if (pullZone) {
      // The strip answers only at the scroller's top, same as a native pull-to-refresh would
      // expect; it additionally stays out of a mouse's way, since a mouse drag across the
      // page is a selection, not a pull, and the strip has no visible shape to tell a mouse
      // user otherwise.
      if (mainScrollTop() > 0) return;
      if (event.pointerType === 'mouse') return;
    }
    event.preventDefault();
    drag = {
      mode: sheetGrip ? 'close' : 'open',
      orb,
      pullZone,
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      height: Math.max(sheet.offsetHeight, 320),
      abs: 0,
      progress: 0,
      // The strip needs a slop and a direction before it commits; the sheet's own grip and
      // the orb are deliberate handles and track from the first pixel.
      pulling: !pullZone,
    };
    if (drag.pulling) sheet.classList.add('pulling');
    try { event.target.setPointerCapture(event.pointerId); } catch (error) {}
  }, { passive: false });
  document.addEventListener('pointermove', (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const sheet = sheetOf();
    if (!sheet) return;
    const dx = event.clientX - drag.x;
    const raw = event.clientY - drag.y;
    // Upward travel closes the open sheet; downward travel opens the closed one.
    const travel = drag.mode === 'close' ? -raw : raw;
    drag.abs = Math.max(Math.abs(raw), Math.abs(dx));
    if (drag.pullZone && !drag.pulling) {
      if (Math.abs(raw) < SLOP && Math.abs(dx) < SLOP) return;
      // The other direction belongs to the page, and sideways is not a pull: give up on this
      // drag entirely rather than keep checking, so the rest of the gesture is the page's.
      if (travel <= 0 || travel <= Math.abs(dx)) {
        drag = null;
        return;
      }
      drag.pulling = true;
      sheet.classList.add('pulling');
    }
    drag.progress = Math.min(Math.max(0, travel) / drag.height, 1);
    follow(sheet, drag.progress, drag.mode);
  });
  const release = (event, cancelled) => {
    if (!drag || event.pointerId !== drag.id) return;
    const state = drag;
    drag = null;
    if (cancelled) {
      settle();
      return;
    }
    const passed = state.pulling && state.progress > PASS;
    // A tap on the sheet's own grip is a close, and a tap on the orb is an open: the drag
    // listener takes the pointer, so the button's own click never arrives after a real
    // gesture and the release has to carry that case. The strip is not a tap target: it
    // only pulls.
    const tapped = state.abs < TWITCH && (state.mode === 'close' || state.orb);
    if (tapped || passed) {
      const control = window.__okSheet.live(state.mode === 'close' ? '[data-search-close]' : '[data-search-open]');
      if (control) control.click();
    }
    // After the click, so a committed drag transitions from the finger's last position
    // straight into the new state instead of flashing back through the old one.
    settle();
  };
  document.addEventListener('pointerup', (event) => release(event, false));
  document.addEventListener('pointercancel', (event) => release(event, true));
  const main = scroller();
  if (!main) return;
  // Touch on the page content: a vertical pull that starts at the scroller's top reveals the
  // sheet. Controls and live surfaces keep their own gestures, the same exclusions the mockup
  // uses. The 14px slop is measured before the sheet moves, and 1.5x vertical dominance keeps
  // a sideways swipe the page's.
  const EXCLUDE = '.menu-pop,.menu-scrim,.nav-controls,.row-menu,.chart-svg,.dock,.inspector,.ov-grip,.ov-w.dragging,.ov-w-bar,.app-card,.range-tabs,.tab-ghost,input,select,textarea';
  let touch = null;
  main.addEventListener('touchstart', (event) => {
    const sheet = sheetOf();
    if (!sheet || sheet.classList.contains('open') || event.touches.length !== 1 || main.scrollTop > 0) { touch = null; return; }
    if (event.target.closest && event.target.closest(EXCLUDE)) { touch = null; return; }
    touch = { x: event.touches[0].clientX, y: event.touches[0].clientY, active: false, progress: 0, height: Math.max(sheet.offsetHeight, 320) };
  }, { passive: true });
  main.addEventListener('touchmove', (event) => {
    if (!touch) return;
    const sheet = sheetOf();
    if (!sheet) { touch = null; return; }
    const dx = event.touches[0].clientX - touch.x;
    const dy = event.touches[0].clientY - touch.y;
    if (!touch.active) {
      if (dy < 14 || main.scrollTop > 0) { if (Math.abs(dx) > 14 || dy < -6) touch = null; return; }
      if (Math.abs(dy) < Math.abs(dx) * 1.5) { touch = null; return; }
      touch.active = true;
      sheet.classList.add('pulling');
    }
    touch.progress = Math.max(0, Math.min(1, (dy - 14) / (touch.height * 0.55)));
    follow(sheet, touch.progress, 'open');
    if (event.cancelable) event.preventDefault();
  }, { passive: false });
  const touchEnd = () => {
    const t = touch;
    touch = null;
    if (!t || !t.active) return;
    if (t.progress > 0.35) openSheet();
    settle();
  };
  main.addEventListener('touchend', touchEnd);
  main.addEventListener('touchcancel', touchEnd);
  // Wheel/trackpad: keep scrolling up once already at the top of the page to reveal the
  // sheet. A pull only counts when a gesture starts at the top, and a fresh gesture window
  // (320ms) keeps arriving at the top from a long scroll from opening search by accident.
  let wheel = null;
  let wheelTimer = 0;
  let wheelLast = 0;
  const canScrollUp = (node) => {
    for (let n = node; n && n !== main; n = n.parentElement) {
      if (n.scrollTop > 0 && n.scrollHeight > n.clientHeight && /(auto|scroll)/.test(getComputedStyle(n).overflowY)) return true;
    }
    return false;
  };
  main.addEventListener('wheel', (event) => {
    const sheet = sheetOf();
    if (!sheet) return;
    const now = Date.now();
    const fresh = now - wheelLast > 320;
    wheelLast = now;
    if (sheet.classList.contains('open') || event.ctrlKey || Math.abs(event.deltaY) < Math.abs(event.deltaX)) return;
    if (event.target.closest && event.target.closest('input,textarea,select,.menu-pop,.row-menu')) return;
    const atTop = main.scrollTop <= 1;
    if (!wheel) {
      if (!fresh || event.deltaY >= 0 || !atTop || canScrollUp(event.target)) return;
      wheel = { acc: 0, active: false, grace: 0 };
    }
    clearTimeout(wheelTimer);
    const wheelSettle = () => {
      const w = wheel;
      wheel = null;
      if (w && w.active) settle();
    };
    wheelTimer = setTimeout(wheelSettle, 260);
    if (!atTop) return wheelSettle();
    if (event.deltaY > 0) { wheel.acc = Math.max(0, wheel.acc - event.deltaY); if (!wheel.acc) return wheelSettle(); }
    else wheel.acc += -event.deltaY;
    const eff = wheel.acc - wheel.grace;
    if (!wheel.active && eff > 24) { wheel.active = true; sheet.classList.add('pulling'); }
    if (wheel.active) {
      follow(sheet, Math.max(0, Math.min(1, eff / 260)), 'open');
      event.preventDefault();
      if (eff >= 160) {
        clearTimeout(wheelTimer);
        wheel = null;
        openSheet();
        settle();
      }
    }
  }, { passive: false });
})()";

/// Every script the view evaluates, for the tests that pin the resolver contract.
///
/// A new sheet script belongs here: each one has to go through [`sheet_script`], because a
/// bare `document` lookup can land on the server-rendered copy that no app state owns.
pub fn scripts() -> Vec<String> {
    vec![
        sheet_script(SHORTCUT),
        sheet_script(SHEET_DRAG),
        sheet_script(OPEN_FOCUS),
        sheet_script(CLOSE_FOCUS),
        sheet_script(CLEAR_FOCUS),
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
    /// The five scope chips, one per family.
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
    /// A row was accepted; carries the row, so a resource keeps its object identity.
    pub on_accept: EventHandler<Row>,
    /// The field's clear control emptied the query; the sheet stays open.
    pub on_clear: EventHandler<()>,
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
        // Read nothing reactive here, so the helpers and the listeners install once per
        // mounted app. The prelude goes first: both listeners resolve controls through it.
        let scripts = [sheet_script(SHORTCUT), sheet_script(SHEET_DRAG)];
        spawn(async move {
            for script in scripts {
                let _ = dioxus::document::eval(&script).await;
            }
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
    let clear = props.on_clear;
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
    // Tab walks the chips from whichever one is pressed now.
    let active_scope = chips
        .iter()
        .find(|chip| chip.active)
        .map(|chip| chip.scope)
        .unwrap_or_default();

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
                        // Tab cycles the scope chips, as the mockup's field handler does;
                        // Shift-Tab walks them back.
                        event.prevent_default();
                        scope_handler.call(active_scope.cycle(event.modifiers().shift()));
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
                    "aria-label": "Search pages, resources, clusters and actions",
                    placeholder: "Search pages, resources, clusters and actions…",
                    value: "{query}",
                    oninput: move |event| input_handler.call(event.value()),
                }
                button {
                    id: "sheetClear",
                    r#type: "button",
                    class: "icon-btn",
                    aria_label: "Clear search",
                    "data-search-clear": "true",
                    onclick: move |_| {
                        clear.call(());
                        // Refocus after the state flip, like open: the pointer left focus on
                        // the button, and the field must be ready for the next keystroke.
                        spawn(async move {
                            let script = sheet_script(CLEAR_FOCUS);
                            let _ = dioxus::document::eval(&script).await;
                        });
                    },
                    svg { class: "icon", use { href: "#i-close" } }
                }
                kbd { "Esc" }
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
                        "{chip.label}"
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
                            onclick: move |_| accept_handler.call(row.clone()),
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
                span { kbd { "Tab" } "scope" }
                span { kbd { "Ctrl" } kbd { "K" } "toggle" }
            }
            // The grip is the sheet's own close handle at its lower edge: a click closes, and a
            // downward drag on it closes once it passes the threshold. It is a real button so
            // the keyboard can reach the dismissal the drag only implies.
            button {
                id: "sheetGrip",
                class: "sheet-grip",
                r#type: "button",
                aria_label: "Close search. You can also swipe up.",
                "data-search-close": "true",
                onclick: move |_| close.call(()),
                span { "aria-hidden": "true" }
            }
        }
        div { class: "sheet-backdrop", onclick: move |_| close.call(()) }
        // The top strip only exists on touch pointers (the stylesheet hides it elsewhere); the
        // drag listener opens the sheet once it is pulled past the same threshold.
        div { id: "pullZone", class: "pull-zone", "aria-hidden": "true" }
    }
}
