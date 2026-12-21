//! The log dock: one or two panes, each with its tools, its status note and its lines.
//!
//! Pane state lives in [`crate::logs`]; this module only renders it and reports what the user
//! asked for. It never reads a stream, so a paused pane cannot accidentally resume here.

use dioxus::prelude::*;

use crate::logs::{
    keyboard_move_target, reorder_destination, AddMenuKey, AddMenuMode, DockAction, DockTabRef,
    Level, LogDock, LogPane,
};
use crate::term_view::TerminalPane;
use crate::{HostCapabilities, HostCapability, HostFeature};

/// Props for [`Dock`].
#[derive(Props, Clone, PartialEq)]
pub struct DockProps {
    /// Pane state plus the picker's candidates.
    pub dock: LogDock,
    /// What the host carrying this dock can do. Required: a dock that is not told which host it is
    /// on has to guess, and guessing is how the terminal ends up offered where it cannot run.
    pub host: HostCapabilities,
    /// Called with every toolbar, tab or pane intent.
    pub on_action: EventHandler<DockAction>,
}

/// The terminal, or why it is not here.
///
/// The reason comes from the host's own descriptor, so the sentence the reader gets names the
/// missing ability and the real cause instead of a generic "unavailable".
fn terminal_unavailable(capability: &HostCapability) -> Element {
    let reason = capability
        .reason()
        .unwrap_or("this host has no exec channel");
    let line = format!("terminal needs the desktop app, because {reason}");
    rsx! {
        div {
            class: "log-empty",
            role: "status",
            "data-term-hatch": "true",
            "data-testid": "term-hatch",
            "{line}"
        }
    }
}

/// Ctrl+` toggles the dock in the browser through the same live handle click the pointer uses.
///
/// Installed once per document (re-renders and remounts reuse the flag); every event resolves the
/// live root's handle at dispatch time so a retired SSR copy or an old render node can never be
/// clicked. Editable fields and terminal panes keep the chord, and the default is only prevented
/// once a guarded live handle is about to be clicked.
pub const DOCK_SHORTCUT_SCRIPT: &str = r#"(() => {
  if (window.__okDockShortcut) return;
  window.__okDockShortcut = true;
  const element = (node) => node && (node.nodeType === 1 ? node : node.parentElement);
  const editable = (node) => {
    const el = element(node);
    if (!el || !el.closest) return false;
    if (el.isContentEditable) return true;
    return !!el.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])');
  };
  const terminal = (node) => {
    const el = element(node);
    return !!(el && el.closest && el.closest('.dpane.term, .term-out, .term-prompt, .term-ps, [data-testid="term-pane"], .xterm'));
  };
  document.addEventListener('keydown', (event) => {
    if (!event.ctrlKey || (event.key !== '`' && event.code !== 'Backquote')) return;
    const root = document.getElementById('ok-shell-root');
    if (!root) return;
    const handle = root.querySelector('.dock-handle');
    if (!handle) return;
    if (editable(event.target) || editable(document.activeElement)
        || terminal(event.target) || terminal(document.activeElement)) return;
    event.preventDefault();
    handle.click();
  });
})()"#;

/// Browser tab drag: reorder in the strip, or drop on the dock body's left/right (top/bottom on
/// narrow screens) split zones. The gesture mirrors the console mockup — 6 px pointer threshold,
/// 300 ms touch long-press with a 10 px cancel radius, pointer capture for the whole drag, a
/// `.tab-ghost` follow marker, `.drop-before`/`.drop-after` strip hints and the `.drop-hint` body
/// overlay. The final action crosses into the Rust model through the hidden `dockDragBridge`
/// input so it uses the same `MoveTab`/`DropTabOnPane` actions as the keyboard and toolbar.
///
/// Installed once per document; every event resolves the live root and bridge at dispatch time so
/// a retired SSR copy cannot receive stale drag state. Pin/close buttons are siblings of
/// `.tab-main`, and the pointerdown guard only accepts that main button, so they never start a
/// drag. A non-drag press leaves the normal click alone so focusing/closing still works.
pub const DOCK_TAB_DRAG_SCRIPT: &str = r#"(() => {
  if (window.__okDockTabDrag) return;
  window.__okDockTabDrag = true;
  let drag = null;
  let suppressClick = false;
  const root = () => document.getElementById('ok-shell-root');
  const vertical = () => window.matchMedia('(max-width: 767px)').matches;
  const emit = (value) => {
    const control = document.getElementById('dockDragBridge');
    if (!control) return;
    control.value = value;
    control.dispatchEvent(new Event('input', { bubbles: true }));
    control.value = '';
  };
  const stripOf = (r) => r && r.querySelector('.dock-tabs');
  const bodyOf = (r) => r && r.querySelector('.dock-body');
  const hintOf = (r) => {
    const body = bodyOf(r);
    if (!body) return null;
    let hint = r.querySelector('.drop-hint');
    if (!hint) {
      const parent = body.closest('.dock-stage') || body.parentElement;
      if (!parent) return null;
      hint = document.createElement('div');
      hint.className = 'drop-hint';
      hint.id = 'dropHint';
      hint.setAttribute('data-drop-hint', 'true');
      hint.setAttribute('aria-hidden', 'true');
      parent.appendChild(hint);
    }
    return hint;
  };
  const dropTarget = (x, y) => {
    const r = root();
    if (!drag || !r) return null;
    const strip = stripOf(r), body = bodyOf(r);
    if (!strip || !body) return null;
    const sr = strip.getBoundingClientRect();
    if (y >= sr.top - 6 && y <= sr.bottom + 6 && x >= sr.left && x <= sr.right) {
      const all = Array.from(strip.querySelectorAll('.dock-tab'));
      const from = all.indexOf(drag.host);
      if (from < 0) return null;
      const others = all.filter(el => el !== drag.host);
      if (!others.length) return null;
      const ref = others.find(el => {
        const rr = el.getBoundingClientRect();
        return x < rr.left + rr.width / 2;
      });
      const refEl = ref || others[others.length - 1];
      return { mode: 'reorder', from, target: all.indexOf(refEl), after: !ref, refEl };
    }
    const br = body.getBoundingClientRect();
    if (x >= br.left && x <= br.right && y >= br.top && y <= br.bottom) {
      const frac = vertical() ? (y - br.top) / br.height : (x - br.left) / br.width;
      return { mode: 'pane', zone: frac < 0.5 ? 0 : 1 };
    }
    return null;
  };
  const showHint = (tg) => {
    const r = root();
    if (!r) return;
    const strip = stripOf(r), body = bodyOf(r), hint = hintOf(r);
    if (!strip || !body || !hint) return;
    Array.from(strip.querySelectorAll('.dock-tab')).forEach(el => el.classList.remove('drop-before', 'drop-after'));
    if (!tg || tg.mode === 'reorder') {
      hint.classList.remove('show');
      delete hint.dataset.zone;
      delete hint.dataset.mode;
      if (tg) tg.refEl.classList.add(tg.after ? 'drop-after' : 'drop-before');
      return;
    }
    const vert = vertical(), zone = tg.zone;
    const split = body.classList.contains('split');
    const panes = Array.from(body.children).map(el => el.dataset.paneRef || '');
    const at = panes.indexOf(drag.id);
    hint.style.left = vert ? '0' : (zone * 50) + '%';
    hint.style.width = vert ? '100%' : '50%';
    hint.style.top = vert ? (zone * 50) + '%' : '0';
    hint.style.height = vert ? '50%' : '100%';
    hint.textContent = !split
      ? (vert ? (zone ? 'Split below' : 'Split above') : (zone ? 'Split right' : 'Split left'))
      : at === zone ? 'Already here' : at >= 0 ? 'Swap panes' : 'Open here';
    hint.dataset.zone = String(zone);
    hint.dataset.mode = split ? 'swap' : 'split';
    hint.classList.add('show');
  };
  const moveDrag = (x, y) => {
    if (!drag || !drag.started) return;
    if (drag.ghost) {
      drag.ghost.style.left = x + 'px';
      drag.ghost.style.top = y + 'px';
    }
    drag.target = dropTarget(x, y);
    showHint(drag.target);
  };
  const startDrag = () => {
    if (!drag || drag.started) return;
    drag.started = true;
    if (drag.timer) { clearTimeout(drag.timer); drag.timer = 0; }
    const ghost = document.createElement('div');
    ghost.className = 'tab-ghost';
    ghost.setAttribute('data-tab-drag-ghost', 'true');
    ghost.setAttribute('aria-hidden', 'true');
    const icon = drag.main.querySelector('.ic');
    if (icon) ghost.innerHTML = icon.innerHTML;
    const label = document.createElement('span');
    const text = drag.main.querySelector('.tab-label');
    label.textContent = text ? text.textContent : drag.id;
    ghost.appendChild(label);
    document.body.appendChild(ghost);
    drag.ghost = ghost;
    const r = root();
    if (r) {
      const dock = r.querySelector('.dock');
      if (dock) dock.classList.add('dragging');
    }
    document.body.classList.add('tab-dragging');
    drag.host.classList.add('dragging');
  };
  const endDrag = (apply) => {
    if (!drag) return;
    const d = drag;
    if (d.timer) clearTimeout(d.timer);
    drag = null;
    if (d.ghost) d.ghost.remove();
    const r = root();
    if (r) {
      const dock = r.querySelector('.dock');
      if (dock) dock.classList.remove('dragging');
      const hint = r.querySelector('.drop-hint');
      if (hint) {
        hint.classList.remove('show');
        delete hint.dataset.zone;
        delete hint.dataset.mode;
      }
      Array.from(r.querySelectorAll('.dock-tabs .dock-tab')).forEach(el => {
        el.classList.remove('drop-before', 'drop-after', 'dragging');
      });
    }
    document.body.classList.remove('tab-dragging');
    if (d.captured) {
      try {
        if (d.main.hasPointerCapture && d.main.hasPointerCapture(d.pid)) d.main.releasePointerCapture(d.pid);
      } catch (_) {}
    }
    if (!d.started) return;
    suppressClick = true;
    setTimeout(() => { suppressClick = false; }, 0);
    if (!apply || !d.target) return;
    const tg = d.target;
    if (tg.mode === 'reorder' && tg.from >= 0 && tg.target >= 0) {
      emit('reorder:' + tg.from + ':' + tg.target + ':' + (tg.after ? 1 : 0));
    } else if (tg.mode === 'pane') {
      emit('pane:' + d.id + ':' + tg.zone);
    }
  };
  document.addEventListener('click', (event) => {
    if (!suppressClick) return;
    suppressClick = false;
    const el = event.target && event.target.closest ? event.target.closest('.dock-tab') : null;
    if (!el) return;
    event.preventDefault();
    event.stopPropagation();
  }, true);
  document.addEventListener('pointerdown', (event) => {
    if (!event.target || !event.target.closest || event.button > 0 || event.isPrimary === false) return;
    const main = event.target.closest('.tab-main');
    if (!main) return;
    if (event.target.closest('button') !== main) return;
    const r = root();
    if (!r || !r.contains(main)) return;
    const strip = stripOf(r);
    if (!strip || !strip.contains(main)) return;
    const host = main.closest('.dock-tab');
    if (!host || !host.dataset.tabRef) return;
    const rect = host.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const pid = event.pointerId;
    drag = {
      main, host, id: host.dataset.tabRef,
      sx: event.clientX, sy: event.clientY,
      pid, type: event.pointerType || 'mouse',
      started: false, target: null, ghost: null, timer: 0, captured: false
    };
    try {
      main.setPointerCapture(pid);
      drag.captured = true;
    } catch (_) {}
    if (drag.type === 'touch') {
      drag.timer = setTimeout(() => {
        if (drag && !drag.started && drag.pid === pid) {
          startDrag();
          moveDrag(drag.sx, drag.sy);
        }
      }, 300);
    }
  });
  document.addEventListener('pointermove', (event) => {
    if (!drag || event.pointerId !== drag.pid) return;
    if (!drag.started) {
      const moved = Math.hypot(event.clientX - drag.sx, event.clientY - drag.sy);
      if (drag.type === 'touch') {
        if (moved > 10) endDrag(false);
        return;
      }
      if (moved < 6) return;
      startDrag();
    }
    moveDrag(event.clientX, event.clientY);
  });
  document.addEventListener('pointerup', (event) => {
    if (drag && event.pointerId === drag.pid) endDrag(true);
  });
  document.addEventListener('pointercancel', (event) => {
    if (drag && event.pointerId === drag.pid) endDrag(false);
  });
  document.addEventListener('lostpointercapture', (event) => {
    if (drag && event.pointerId === drag.pid) endDrag(false);
  });
  document.addEventListener('pointerleave', (event) => {
    if (drag && event.pointerId === drag.pid && !event.relatedTarget) endDrag(false);
  }, true);
  document.addEventListener('touchmove', (event) => {
    if (drag && drag.started) event.preventDefault();
  }, { passive: false });
  document.addEventListener('contextmenu', (event) => {
    if (drag && drag.started) event.preventDefault();
  });
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && drag && drag.started) endDrag(false);
  });
})()"#;

/// Interpret the hidden drag bridge value as a model action. Reorder commands carry the source
/// index, the tab currently under the pointer and whether to drop after it; the existing
/// [`reorder_destination`] helper computes the final index, so strip hints and the model always
/// agree. Pane commands carry the dragged tab's real [`DockTabRef`] debug token and zone 0/1.
pub fn dock_drag_action(command: &str, tab_len: usize) -> Option<DockAction> {
    let mut parts = command.split(':');
    match parts.next()? {
        "reorder" => {
            let from: usize = parts.next()?.parse().ok()?;
            let target: usize = parts.next()?.parse().ok()?;
            let after = match parts.next()? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            if parts.next().is_some() {
                return None;
            }
            let to = reorder_destination(from, target, after, tab_len)?;
            Some(DockAction::MoveTab { from, to })
        }
        "pane" => {
            let tab = parse_dock_tab_ref(parts.next()?)?;
            let zone: usize = parts.next()?.parse().ok()?;
            if parts.next().is_some() || zone > 1 {
                return None;
            }
            Some(DockAction::DropTabOnPane { tab, zone })
        }
        _ => None,
    }
}

/// Keyboard reorder for the tab strip: Shift+ArrowLeft/Right only. Other keys and modifiers
/// return `None`, so Shift+ArrowUp/Down/Home can still belong to the page or the focused pane.
pub fn dock_keyboard_move(key: Key, shift: bool, from: usize, tab_len: usize) -> Option<usize> {
    if !shift {
        return None;
    }
    let backwards = match key {
        Key::ArrowLeft => true,
        Key::ArrowRight => false,
        _ => return None,
    };
    keyboard_move_target(from, tab_len, backwards)
}

/// Decode the tab reference token used in drag data attributes, e.g. `Log(0)` or `Terminal(2)`.
pub fn parse_dock_tab_ref(raw: &str) -> Option<DockTabRef> {
    let inner = raw.strip_suffix(')')?;
    if let Some(index) = inner.strip_prefix("Log(") {
        index.parse().ok().map(DockTabRef::Log)
    } else if let Some(index) = inner.strip_prefix("Terminal(") {
        index.parse().ok().map(DockTabRef::Terminal)
    } else {
        None
    }
}

/// Action dispatched by a shell row in the add-tab menu: container-targeted when the row names
/// one of the pod's real containers, pod-default only for the containerless entry.
pub fn add_menu_shell_action(pod_id: &str, container: Option<&str>) -> DockAction {
    match container {
        Some(container) => DockAction::OpenShellIn {
            pod_id: pod_id.to_string(),
            container: container.to_string(),
        },
        None => DockAction::OpenShell(pod_id.to_string()),
    }
}

/// The bottom log dock.
#[component]
pub fn Dock(props: DockProps) -> Element {
    let dock = props.dock.clone();
    let action = props.on_action;
    use_effect(move || {
        spawn(async move {
            let _ = dioxus::document::eval(DOCK_SHORTCUT_SCRIPT).await;
        });
    });
    use_effect(move || {
        spawn(async move {
            let _ = dioxus::document::eval(DOCK_TAB_DRAG_SCRIPT).await;
        });
    });
    let split = dock.split();
    let tabs = dock.tab_strip();
    let tab_len = tabs.len();
    let visible = dock.visible_tabs();
    let split_visible = visible.len() > 1;
    let active_id = dock.active_tab();
    let terminal = props.host.capability(HostFeature::Terminal);
    let can_terminal = terminal.is_available();
    let problems: usize = dock.panes.iter().map(|pane| pane.problems()).sum();
    let add_open = dock.add_menu.open;
    let add_rows = dock.add_menu_rows();
    let add_selected = dock.add_menu.selected;
    let add_query = dock.add_menu.query.clone();
    let add_mode = dock.add_menu.mode;
    let menu_key = move |event: KeyboardEvent| {
        let key = match event.key() {
            Key::ArrowUp => Some(AddMenuKey::Up),
            Key::ArrowDown => Some(AddMenuKey::Down),
            Key::Enter => Some(AddMenuKey::Enter),
            Key::Escape => Some(AddMenuKey::Escape),
            Key::Tab => Some(AddMenuKey::Tab),
            _ => None,
        };
        if let Some(key) = key {
            event.prevent_default();
            action.call(DockAction::AddMenuKey(key));
        }
    };

    let handle_badge = dock.dock_handle_badge();
    let handle_label = if dock.open {
        "Hide logs and terminal"
    } else {
        "Show logs and terminal"
    };
    let handle_title = if dock.open {
        "Hide logs & terminal (Ctrl+`)"
    } else {
        "Show logs & terminal (Ctrl+`)"
    };

    rsx! {
        Fragment {
            button {
                class: "dock-handle",
                id: "dockHandle",
                r#type: "button",
                aria_pressed: if dock.open { "true" } else { "false" },
                aria_label: "{handle_label}",
                title: "{handle_title}",
                "data-od-id": "dock-handle",
                onclick: move |_| action.call(DockAction::Toggle),
                span { class: "ic ic-dock", dangerous_inner_html: "{icon(\"dock\")}" }
                span { class: "ic ic-down", dangerous_inner_html: "{icon(\"chevron\")}" }
                if !dock.open && handle_badge > 0 {
                    span { class: "handle-badge", id: "dockBadge", "{handle_badge}" }
                }
            }
            section {
            class: if dock.open { "dock open" } else { "dock" },
            "data-open": "{dock.open}",
            "aria-label": "Log dock",
            div { class: "dock-bar",
                button {
                    class: "dock-toggle",
                    r#type: "button",
                    "aria-expanded": "{dock.open}",
                    "data-act": "toggle",
                    onclick: move |_| action.call(DockAction::Toggle),
                    span { class: "ic", dangerous_inner_html: "{icon(\"logs\")}" }
                    span { "Logs" }
                    if problems > 0 {
                        span { class: "chip warn", "data-problems": "{problems}", "{problems}" }
                    }
                }
                div { class: "dock-tabs", role: "tablist",
                    for (at, info) in tabs.iter().enumerate() {
                        {
                            let id = info.id;
                            let active = info.active;
                            let focused = info.focused;
                            let temporary = info.temporary;
                            let pinned = info.pinned;
                            let closable = info.closable;
                            let label = info.label.clone();
                            let busy = info.busy;
                            let pane_number = info.pane_number;
                            let is_log = matches!(id, DockTabRef::Log(_));
                            let tab_icon = icon(if is_log { "logs" } else { "terminal" });
                            let tab_class = if active && temporary {
                                "dock-tab active focused temporary"
                            } else if active {
                                "dock-tab active focused"
                            } else if focused {
                                "dock-tab focused"
                            } else if temporary {
                                "dock-tab temporary"
                            } else {
                                "dock-tab"
                            };
                            rsx! {
                                div {
                                    key: "{id:?}",
                                    class: "{tab_class}",
                                    "data-tab": if is_log { "log" } else { "term" },
                                    "data-tab-ref": "{id:?}",
                                    button {
                                        class: "tab-main",
                                        r#type: "button",
                                        role: "tab",
                                        "aria-selected": if active { "true" } else { "false" },
                                        "data-focus": "{at}",
                                        onclick: move |_| {
                                            action.call(DockAction::FocusTab(id));
                                        },
                                        onkeydown: move |event: KeyboardEvent| {
                                            if let Some(to) = dock_keyboard_move(
                                                event.key(),
                                                event.modifiers().contains(Modifiers::SHIFT),
                                                at,
                                                tab_len,
                                            ) {
                                                event.prevent_default();
                                                action.call(DockAction::MoveTab { from: at, to });
                                            }
                                        },
                                        span { class: "tab-main-inner",
                                            span { class: "ic", dangerous_inner_html: "{tab_icon}" }
                                            span { class: "tab-label", "{label}" }
                                        }
                                        if busy {
                                            span { class: "tab-pin", "aria-hidden": "true", "…" }
                                        }
                                        if let Some(number) = pane_number {
                                            span { class: "tab-badge", "{number}" }
                                        }
                                    }
                                    if is_log {
                                        button {
                                            class: if pinned { "tab-btn pinned" } else { "tab-btn" },
                                            r#type: "button",
                                            aria_label: if pinned { "Unpin tab" } else { "Pin tab" },
                                            aria_pressed: if pinned { "true" } else { "false" },
                                            "data-act": "pin",
                                            onclick: move |_| {
                                                action.call(DockAction::FocusTab(id));
                                                action.call(DockAction::TogglePin);
                                            },
                                            dangerous_inner_html: "{icon(\"pin\")}"
                                        }
                                    }
                                    if closable {
                                        button {
                                            class: "tab-btn tab-close",
                                            r#type: "button",
                                            aria_label: "Close tab",
                                            "data-act": "close-tab",
                                            onclick: move |_| action.call(DockAction::CloseTab(id)),
                                            dangerous_inner_html: "{icon(\"close\")}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    button {
                        id: "addTab",
                        class: "dock-act",
                        r#type: "button",
                        aria_label: "Add tab",
                        aria_expanded: if add_open { "true" } else { "false" },
                        onclick: move |_| {
                            if add_open {
                                action.call(DockAction::CloseAddMenu);
                            } else {
                                action.call(DockAction::OpenAddMenu);
                            }
                        },
                        dangerous_inner_html: "{icon(\"plus\")}"
                    }
                }
                div { class: "dock-actions",
                    select {
                        class: "dock-picker",
                        "aria-label": "Follow another pod",
                        "data-pick": "pod",
                        onchange: move |evt| action.call(DockAction::PickPod(evt.value())),
                        for choice in dock.choices.iter() {
                            option {
                                value: "{choice.id}",
                                selected: dock.focused_pane().map(|p| p.pod.id == choice.id).unwrap_or(false),
                                "{choice.namespace}/{choice.name}"
                            }
                        }
                    }
                    button {
                        class: "dock-act",
                        r#type: "button",
                        "data-act": if split { "merge" } else { "split" },
                        disabled: dock.panes.is_empty(),
                        onclick: move |_| action.call(if split { DockAction::Merge } else { DockAction::Split }),
                        if split { "Merge" } else { "Split" }
                    }
                    if split {
                        button {
                            class: "dock-act",
                            r#type: "button",
                            "data-act": "swap",
                            aria_label: "Swap panes",
                            onclick: move |_| action.call(DockAction::SwapPanes),
                            "Swap"
                        }
                    }
                    button {
                        class: "dock-act",
                        r#type: "button",
                        "data-act": "close",
                        "aria-label": "Close the log dock",
                        onclick: move |_| action.call(DockAction::Close),
                        span { class: "ic", dangerous_inner_html: "{icon(\"close\")}" }
                    }
                }
                if add_open {
                    div {
                        class: "add-menu-backdrop",
                        style: "position:fixed;inset:0;z-index:129;background:transparent",
                        onclick: move |_| action.call(DockAction::CloseAddMenu),
                    }
                    div { class: "add-menu", style: "position:fixed;right:12px;bottom:64px;z-index:130;background:var(--surface);border:1px solid var(--border);border-radius:var(--r-sm);box-shadow:var(--shadow-terminal)",
                        div { class: "am-search",
                            label { class: "search-field",
                                input {
                                    r#type: "search",
                                    placeholder: "Search pods…",
                                    aria_label: "Search pods for a log tab",
                                    value: "{add_query}",
                                    oninput: move |event| action.call(DockAction::SetAddMenuQuery(event.value())),
                                    onkeydown: menu_key,
                                }
                            }
                            button {
                                class: if add_mode == AddMenuMode::Shell { "am-mode active" } else { "am-mode" },
                                r#type: "button",
                                aria_pressed: if add_mode == AddMenuMode::Shell { "true" } else { "false" },
                                onclick: move |_| {
                                    let next = if add_mode == AddMenuMode::Shell {
                                        AddMenuMode::Logs
                                    } else {
                                        AddMenuMode::Shell
                                    };
                                    action.call(DockAction::SetAddMenuMode(next));
                                },
                                "Shell"
                            }
                        }
                        div { class: "am-list", role: "listbox", onkeydown: menu_key,
                            if add_rows.is_empty() {
                                p { class: "muted-note am-empty", "No pod matches this search." }
                            }
                            for (at, row) in add_rows.iter().enumerate() {
                                {
                                    let pod_id = row.pod_id.clone();
                                    let label = row.label.clone();
                                    let detail = row.detail.clone();
                                    let group = row.group.clone();
                                    let show_group = at == 0 || add_rows[at - 1].group != group;
                                    let containers = row.containers.clone();
                                    let selected_row = at == add_selected;
                                    rsx! {
                                        if show_group {
                                            div { class: "am-group", role: "presentation", "{group}" }
                                        }
                                        div {
                                            class: if selected_row { "am-pod selected" } else { "am-pod" },
                                            "data-pod": "{pod_id}",
                                            span { class: "am-main",
                                                span { class: "am-l", "{label}" }
                                                span { class: "am-s", "{detail}" }
                                            }
                                            if containers.is_empty() {
                                                button {
                                                    r#type: "button",
                                                    class: "am-row",
                                                    role: "option",
                                                    "aria-selected": if selected_row { "true" } else { "false" },
                                                    "data-add": "logs",
                                                    onclick: {
                                                        let pod_id = pod_id.clone();
                                                        move |_| {
                                                            action.call(DockAction::AddPane(pod_id.clone()));
                                                            action.call(DockAction::CloseAddMenu);
                                                        }
                                                    },
                                                    "Logs"
                                                }
                                                button {
                                                    r#type: "button",
                                                    class: "am-row",
                                                    role: "option",
                                                    "data-add": "shell",
                                                    disabled: !can_terminal,
                                                    onclick: {
                                                        let pod_id = pod_id.clone();
                                                        move |_| {
                                                            action.call(add_menu_shell_action(
                                                                &pod_id, None,
                                                            ));
                                                            action.call(DockAction::CloseAddMenu);
                                                        }
                                                    },
                                                    "Shell"
                                                }
                                            } else {
                                                for container in containers.iter() {
                                                    button {
                                                        r#type: "button",
                                                        class: "am-row",
                                                        role: "option",
                                                        "aria-selected": if selected_row { "true" } else { "false" },
                                                        "data-add": "logs",
                                                        "data-container": "{container}",
                                                        onclick: {
                                                            let pod_id = pod_id.clone();
                                                            let container = container.clone();
                                                            move |_| {
                                                                action.call(DockAction::AddPane(pod_id.clone()));
                                                                action.call(DockAction::SetContainer(container.clone()));
                                                                action.call(DockAction::CloseAddMenu);
                                                            }
                                                        },
                                                        "Logs · {container}"
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "am-row",
                                                        role: "option",
                                                        "data-add": "shell",
                                                        "data-container": "{container}",
                                                        disabled: !can_terminal,
                                                        onclick: {
                                                            let pod_id = pod_id.clone();
                                                            let container = container.clone();
                                                            move |_| {
                                                                action.call(add_menu_shell_action(
                                                                    &pod_id,
                                                                    Some(container.as_str()),
                                                                ));
                                                                action.call(DockAction::CloseAddMenu);
                                                            }
                                                        },
                                                        "Shell · {container}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        div { class: "am-foot",
                            button {
                                r#type: "button",
                                class: "menu-item",
                                "data-add": "terminal",
                                onclick: move |_| {
                                    action.call(DockAction::NewTerminal);
                                    action.call(DockAction::CloseAddMenu);
                                },
                                span { class: "ic", dangerous_inner_html: "{icon(\"terminal\")}" }
                                span { "New terminal" }
                            }
                        }
                    }
                }
            }
            input {
                id: "dockDragBridge",
                class: "dock-drag-bridge",
                r#type: "hidden",
                "data-tab-drag-bridge": "true",
                "aria-hidden": "true",
                oninput: move |event| {
                    if let Some(next) = dock_drag_action(&event.value(), tab_len) {
                        action.call(next);
                    }
                },
            }
            // The mockup keeps the panes in the DOM and hides the whole section until it is open,
            // so the terminal is still part of the served page before anyone taps the Console tab.
            div { class: "dock-stage",
            div { class: if split && split_visible { "dock-body split" } else { "dock-body" },
                if dock.open {
                    for id in visible.iter().copied() {
                        {
                            match id {
                                DockTabRef::Terminal(index) => {
                                    let selected_pane = if index == 0 {
                                        Some((dock.term.clone(), "Terminal".to_string()))
                                    } else {
                                        dock.extra_terms
                                            .get(index - 1)
                                            .map(|extra| (extra.pane.clone(), extra.label.clone()))
                                    };
                                    match selected_pane {
                                        Some((pane, label)) => {
                                            let active = active_id == Some(id);
                                            let close_action = if split_visible {
                                                DockAction::CloseSplitPane(id)
                                            } else {
                                                DockAction::CloseTab(id)
                                            };
                                            rsx! {
                                                div {
                                                    key: "{id:?}",
                                                    class: if active { "dock-pane focused" } else { "dock-pane" },
                                                    "data-pane-ref": "{id:?}",
                                                    if !can_terminal {
                                                        {terminal_unavailable(terminal)}
                                                    } else {
                                                        TerminalPane {
                                                            pane,
                                                            label,
                                                            focused: active && split_visible,
                                                            on_action: move |term| action.call(DockAction::Term(term)),
                                                            on_close: Some(EventHandler::new(move |_: ()| {
                                                                action.call(close_action.clone());
                                                            })),
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        None => rsx! {},
                                    }
                                }
                                DockTabRef::Log(index) => {
                                    if let Some(pane) = dock.panes.get(index) {
                                        let focused = split_visible && dock.focused == index;
                                        rsx! {
                                            Pane {
                                                key: "{index}",
                                                pane: pane.clone(),
                                                id,
                                                focused,
                                                split: split_visible,
                                                on_action: action,
                                            }
                                        }
                                    } else {
                                        rsx! {}
                                    }
                                }
                            }
                        }
                    }
                } else {
                    if dock.tab == crate::logs::DockTab::Logs {
                        for (at, pane) in dock.panes.iter().enumerate() {
                            Pane { key: "{pane.pod.id}-{at}", pane: pane.clone(), id: DockTabRef::Log(at), focused: split && at == dock.focused, split, on_action: action }
                        }
                    }
                    // Keep the terminal mounted in the DOM while the dock is closed so the
                    // served page already carries it before hydration.
                    if !can_terminal {
                        {terminal_unavailable(terminal)}
                    } else {
                        TerminalPane {
                            pane: dock.term.clone(),
                            on_action: move |term| action.call(DockAction::Term(term)),
                            on_close: Some(EventHandler::new(move |_: ()| {
                                action.call(DockAction::CloseTerminal);
                            })),
                        }
                    }
                }
            }
            }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct PaneProps {
    pane: LogPane,
    id: DockTabRef,
    focused: bool,
    split: bool,
    on_action: EventHandler<DockAction>,
}

#[allow(non_snake_case)]
fn Pane(props: PaneProps) -> Element {
    let pane = props.pane.clone();
    let action = props.on_action;
    let visible = pane.visible().count();
    let hidden = pane.lines.len() - visible;
    let id = props.id;
    let close_action = if props.split {
        DockAction::CloseSplitPane(id)
    } else {
        DockAction::CloseTab(id)
    };

    rsx! {
        div {
            class: if props.focused { "dpane log focused" } else { "dpane log" },
            "data-pane-ref": "{id:?}",
            "data-pod": "{pane.pod.id}",
            "data-paused": "{pane.paused}",
            div { class: "dpane-head",
                span { class: "dpane-title",
                    span { class: "ic", dangerous_inner_html: "{icon(\"logs\")}" }
                    span { "{pane.pod.namespace}/{pane.pod.name}" }
                    span { class: "dpane-ctr", "{pane.container}" }
                }
                span { class: "dpane-note", if pane.paused { "paused" } else if pane.follow { "following" } else { "stopped" } }
                button {
                    class: "dpane-x",
                    r#type: "button",
                    aria_label: "Close pane",
                    title: "Close pane",
                    "data-act": "close-pane",
                    onclick: move |_| action.call(close_action.clone()),
                    span { class: "ic", dangerous_inner_html: "{icon(\"close\")}" }
                }
            }
            div { class: "dpane-main",
                div { class: "log-tools",
                    select {
                        "aria-label": "Container",
                        "data-ctr": "container",
                        onchange: move |evt| action.call(DockAction::SetContainer(evt.value())),
                        for name in pane.pod.containers.iter() {
                            option { value: "{name}", selected: *name == pane.container, "{name}" }
                        }
                    }
                    label { class: "search-field log-search",
                        span { class: "ic", dangerous_inner_html: "{icon(\"search\")}" }
                        input {
                            r#type: "search",
                            placeholder: "Search logs",
                            "aria-label": "Search logs",
                            value: "{pane.filter}",
                            oninput: move |evt| action.call(DockAction::SetFilter(evt.value())),
                        }
                    }
                    button {
                        class: "tool-toggle",
                        r#type: "button",
                        "data-k": "previous",
                        aria_label: "Previous search hit",
                        title: "Previous search hit",
                        onclick: move |_| action.call(DockAction::PreviousHit),
                        "Previous"
                    }
                    button {
                        class: "tool-toggle",
                        r#type: "button",
                        "data-k": "next",
                        aria_label: "Next search hit",
                        title: "Next search hit",
                        onclick: move |_| action.call(DockAction::NextHit),
                        "Next"
                    }
                    button {
                        class: "tool-toggle",
                        r#type: "button",
                        "data-k": "dl",
                        aria_label: "Download logs",
                        title: "Download buffered log text",
                        onclick: {
                            let pane = pane.clone();
                            move |_| download_pane(&pane)
                        },
                        "Download"
                    }
                    Toggle { label: "Highlight lines", on: pane.highlight_mode, token: "hl", on_action: action, action: DockAction::ToggleHighlightMode }
                    Toggle { label: "Timestamps", on: pane.timestamps, token: "ts", on_action: action, action: DockAction::ToggleTimestamps }
                    Toggle { label: "Follow", on: pane.follow, token: "follow", on_action: action, action: DockAction::ToggleFollow }
                    if pane.paused {
                        button {
                            class: "tool-toggle",
                            r#type: "button",
                            "data-k": "paused",
                            "aria-pressed": "true",
                            onclick: move |_| action.call(DockAction::TogglePause),
                            "Resume"
                        }
                    } else {
                        button {
                            class: "tool-toggle icon-only",
                            r#type: "button",
                            "data-k": "paused",
                            "aria-label": "Pause stream",
                            "aria-pressed": "false",
                            title: "Pause stream",
                            onclick: move |_| action.call(DockAction::TogglePause),
                            span { class: "ic", dangerous_inner_html: "{icon(\"pause\")}" }
                        }
                    }
                    span { class: "tools-sep" }
                    button {
                        class: "tool-toggle icon-only",
                        r#type: "button",
                        "data-k": "clear",
                        "aria-label": "Clear view",
                        title: "Clear view",
                        onclick: move |_| action.call(DockAction::Clear),
                        span { class: "ic", dangerous_inner_html: "{icon(\"clear\")}" }
                    }
                }
                div { class: "dock-note show", role: "status",
                    if let Some(error) = pane.error.clone() {
                        span { class: "error", "data-log-error": "true", "Log stream error: {error}" }
                    } else if pane.paused {
                        "Paused — the stream is not read while paused, so new lines are lost rather than buffered."
                    } else if !pane.follow {
                        "Follow is off — showing what was captured before it stopped."
                    } else if hidden > 0 {
                        "{visible} of {pane.lines.len()} lines match the search."
                    } else {
                        "{pane.lines.len()} lines · {pane.bytes_in()} bytes read"
                    }
                }
                div { class: log_body_class(pane.paused, pane.highlight_mode),
                    if let Some(error) = pane.error.clone() {
                        div { class: "log-empty", role: "alert", "data-log-error": "true", "Could not read logs: {error}" }
                    } else if pane.lines.is_empty() {
                        div { class: "log-empty", "No log lines yet." }
                    } else if visible == 0 {
                        div { class: "log-empty", "No lines match the search." }
                    } else {
                        for line in pane.visible() {
                            {
                                let seq = line.seq;
                                // `display_text` escapes the buffer and only ever adds `<mark>` tags.
                                let rendered = pane.display_text(line);
                                let class = log_line_class(pane.is_hit(seq), pane.is_highlighted(seq));
                                let pick_line = move |_| action.call(DockAction::HighlightLine(seq));
                                rsx! {
                                    div {
                                        class: "{class}",
                                        "data-seq": "{seq}",
                                        "data-lvl": "{line.level.id()}",
                                        onclick: pick_line,
                                        if pane.timestamps {
                                            span { class: "log-time", "{line.stamp.clone().unwrap_or_default()}" }
                                        }
                                        span { class: level_class(line.level), "{line.level.label()}" }
                                        span { class: if line.level == Level::Error { "log-msg error" } else { "log-msg" }, dangerous_inner_html: "{rendered}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Props, Clone, PartialEq)]
struct ToggleProps {
    label: &'static str,
    on: bool,
    token: &'static str,
    on_action: EventHandler<DockAction>,
    action: DockAction,
}

#[allow(non_snake_case)]
fn Toggle(props: ToggleProps) -> Element {
    let action = props.on_action;
    let pick = props.action.clone();
    rsx! {
        button {
            class: "tool-toggle",
            r#type: "button",
            "data-k": "{props.token}",
            "aria-pressed": "{props.on}",
            onclick: move |_| action.call(pick.clone()),
            "{props.label}"
        }
    }
}

fn level_class(level: Level) -> String {
    format!("log-level {}", level.id())
}

/// Builds the browser download script for a pane's currently buffered log text.
///
/// Both the text and the filename are JSON string literals, so neither can break out of the
/// script. The model sanitizes filenames to `[A-Za-z0-9._-]` and ends them in `.log`.
fn log_download_script(text: &str, filename: &str) -> Option<String> {
    let text = serde_json::to_string(text).ok()?;
    let filename = serde_json::to_string(filename).ok()?;
    Some(format!(
        r#"(function(){{const text={text};const name={filename};const blob=new Blob([text],{{type:"text/plain;charset=utf-8"}});const url=URL.createObjectURL(blob);const a=document.createElement("a");a.href=url;a.download=name;a.style.display="none";document.body.appendChild(a);a.click();a.remove();setTimeout(function(){{URL.revokeObjectURL(url);}},0);}})();"#
    ))
}

fn download_pane(pane: &LogPane) {
    let Some(script) = log_download_script(&pane.download_text(), &pane.download_filename()) else {
        return;
    };
    spawn(async move {
        let _ = dioxus::document::eval(&script).await;
    });
}

fn log_body_class(paused: bool, highlight_mode: bool) -> &'static str {
    match (paused, highlight_mode) {
        (true, true) => "log-body paused hl-mode",
        (true, false) => "log-body paused",
        (false, true) => "log-body hl-mode",
        (false, false) => "log-body",
    }
}

fn log_line_class(hit: bool, highlighted: bool) -> String {
    let mut class = String::from("log-line");
    if hit {
        class.push_str(" hit");
    }
    if highlighted {
        class.push_str(" hl");
    }
    class
}

fn icon(name: &str) -> String {
    format!("<svg class=\"icon\" aria-hidden=\"true\"><use href=\"#i-{name}\"></use></svg>")
}
