//! Terminal pane render: the `.term` block the console stylesheet keys off.
//!
//! The markup is the dock pane the reference console uses — a `.dpane.term` with its own head,
//! a scrolling `.term-out` and the `.term-prompt` line holding `.term-ps` plus the input. The
//! classes are load-bearing: `.term-out` carries `flex:1; overflow:auto; white-space:pre-wrap;
//! overflow-wrap:anywhere`, which is what keeps a long line wrapping inside the dock instead of
//! widening the page.
//!
//! Keys are handled here rather than in a wire script so the behaviour travels with the pane:
//! Enter runs the line, Up/Down recall history, Ctrl-L clears, Ctrl-C cancels.

use dioxus::prelude::*;

use crate::term::{TermAction, TermPane};

/// Keeps `.term-out` pinned to its last line as output arrives.
///
/// A mutation observer, not a one-shot scroll: output is appended by re-rendering the pane, so
/// the element itself never remounts. Guarded by `dataset` because Dioxus re-runs the eval on
/// every mount and a second observer would double the work.
const FOLLOW_TAIL: &str = r"(function () {
  const out = document.querySelector('.term-out');
  if (!out || out.dataset.follow) return;
  out.dataset.follow = '1';
  const tail = function () { out.scrollTop = out.scrollHeight; };
  new MutationObserver(tail).observe(out, { childList: true, subtree: true, characterData: true });
  tail();
})();";

/// Properties of [`TerminalPane`].
#[derive(Props, Clone, PartialEq)]
pub struct TerminalPaneProps {
    /// Pane state; renders exactly what the model holds.
    pub pane: TermPane,
    /// Control intents, forwarded to [`TermPane::apply`] by the caller.
    pub on_action: EventHandler<TermAction>,
    /// Called when the pane's header close button is clicked; omitted hides the button.
    #[props(default)]
    pub on_close: Option<EventHandler<()>>,
    /// Tab label, for real extra terminal tabs; defaults to `Terminal`.
    #[props(default = None)]
    pub label: Option<String>,
    /// Whether this terminal pane is the focused split pane.
    #[props(default)]
    pub focused: bool,
}

/// The terminal pane inside the dock body.
#[component]
pub fn TerminalPane(props: TerminalPaneProps) -> Element {
    let pane = props.pane.clone();
    let on_action = props.on_action;
    let on_close = props.on_close;
    let busy = pane.busy();
    let label = props
        .label
        .clone()
        .unwrap_or_else(|| "Terminal".to_string());

    rsx! {
        div {
            class: if props.focused { "dpane term focused" } else { "dpane term" },
            "data-testid": "term-pane",
            "data-busy": if busy { "true" } else { "false" },
            // `data-busy` is what the console's checks read; `aria-busy` is what a screen reader
            // announces. Both carry the same truth and are set from the same value.
            "aria-busy": if busy { "true" } else { "false" },
            div { class: "dpane-head",
                span { class: "dpane-title",
                    span { class: "ic", dangerous_inner_html: "{icon(\"terminal\")}" }
                    span { "{label}" }
                }
                span { class: "dpane-note", role: "status", if busy { "running" } else { "ready" } }
                if let Some(on_close) = on_close {
                    button {
                        class: "dpane-x",
                        r#type: "button",
                        aria_label: "Close pane",
                        title: "Close pane",
                        onclick: move |_| on_close.call(()),
                        span { class: "ic", dangerous_inner_html: "{icon(\"close\")}" }
                    }
                }
            }
            div { class: "dpane-main",
                div {
                    class: "term-out",
                    role: "log",
                    "aria-live": "polite",
                    "aria-label": "Terminal output",
                    "data-lines": "{pane.lines().len()}",
                    onmounted: move |_| {
                        spawn(async move {
                            let _ = dioxus::document::eval(FOLLOW_TAIL).await;
                        });
                    },
                    for (at, line) in pane.lines().iter().enumerate() {
                        div { key: "{at}", class: "{line.kind.id()}", "{line.text}" }
                    }
                }
                label { class: "term-prompt",
                    span { class: "term-ps", "{pane.prompt()}" }
                    input {
                        r#type: "text",
                        autocomplete: "off",
                        autocapitalize: "none",
                        spellcheck: "false",
                        "aria-label": "Terminal command",
                        placeholder: if busy { "running…" } else { "Type a command" },
                        value: "{pane.input()}",
                        // `readonly`, not `disabled`: a disabled field receives no key events at
                        // all, and Ctrl-C has to reach the pane while a command is in flight.
                        // Typing and Enter are refused either way (the reducer drops input while
                        // busy), so the prompt still reads as shut; `aria-disabled` says the same
                        // thing to assistive tech without stealing the keys.
                        readonly: busy,
                        "aria-disabled": if busy { "true" } else { "false" },
                        oninput: move |event| on_action.call(TermAction::Input(event.value())),
                        onkeydown: move |event| {
                            let ctrl = event.modifiers().contains(Modifiers::CONTROL);
                            let action = match event.key() {
                                Key::Enter => Some(TermAction::Submit),
                                Key::ArrowUp => Some(TermAction::HistoryPrev),
                                Key::ArrowDown => Some(TermAction::HistoryNext),
                                Key::Character(ref ch) if ctrl && ch.eq_ignore_ascii_case("l") => {
                                    Some(TermAction::Clear)
                                }
                                Key::Character(ref ch) if ctrl && ch.eq_ignore_ascii_case("c") => {
                                    Some(TermAction::Cancel)
                                }
                                _ => None,
                            };
                            if let Some(action) = action {
                                event.prevent_default();
                                on_action.call(action);
                            }
                        },
                    }
                }
            }
        }
    }
}

fn icon(name: &str) -> String {
    format!("<svg class=\"icon\" aria-hidden=\"true\"><use href=\"#i-{name}\"></use></svg>")
}
