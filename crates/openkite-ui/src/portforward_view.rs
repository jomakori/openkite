//! Port-forward pane: lists the host's active forwards with restart, copy-URL and close controls.
//!
//! Mirrors `terminal_view`'s split from its state module: this file touches no socket and reads
//! only the listing the caller already took from the host's registry. Closing a row's tab is the
//! pane's way of asking the host to close that forward's socket.

use dioxus::prelude::*;
use openkite_api::portforward::ForwardEntry;

use crate::portforward::{PortForwardAction, PortForwardPane};

/// Props for [`PortForwards`].
#[derive(Props, Clone, PartialEq)]
pub struct PortForwardsProps {
    pub pane: PortForwardPane,
    pub on_action: EventHandler<PortForwardAction>,
}

/// The active port-forwards: one row per forward, each with its loopback URL and controls.
#[component]
pub fn PortForwards(props: PortForwardsProps) -> Element {
    let pane = props.pane.clone();
    let action = props.on_action;
    let count = pane.forwards().len();

    rsx! {
        section {
            class: "panel",
            "aria-label": "Port forwards",
            header { class: "panel-title",
                span { "Port forwards" }
                span { class: "chip", "data-forwards": "{count}", "{count}" }
            }
            if pane.is_empty() {
                div { class: "empty-state", "No active forwards." }
            } else {
                div { class: "kv-list",
                    for entry in pane.forwards().iter().cloned() {
                        ForwardRow { key: "{entry.id}", entry, on_action: action }
                    }
                }
            }
        }
    }
}

/// Props for one forward row.
#[derive(Props, Clone, PartialEq)]
struct ForwardRowProps {
    entry: ForwardEntry,
    on_action: EventHandler<PortForwardAction>,
}

#[component]
fn ForwardRow(props: ForwardRowProps) -> Element {
    let entry = props.entry.clone();
    let action = props.on_action;
    let url = entry.url();
    let id = entry.id;

    rsx! {
        div { class: "kv-row", "data-forward": "{id}",
            dt {
                span { class: "mono", "{entry.pod}" }
                span { class: "mono muted", "127.0.0.1:{entry.local_port}" }
            }
            dd {
                span { class: "mono muted", "pod :{entry.remote_port} → {url}" }
                div {
                    a {
                        class: "btn ic",
                        href: "{url}",
                        target: "_blank",
                        rel: "noreferrer",
                        "aria-label": "Open {url}",
                        Icon { name: "link" }
                    }
                    button {
                        class: "btn ic",
                        r#type: "button",
                        "aria-label": "Restart forward {id}",
                        "data-act": "restart",
                        onclick: move |_| action.call(PortForwardAction::Restart(id)),
                        Icon { name: "refresh" }
                    }
                    button {
                        class: "btn ic",
                        r#type: "button",
                        "aria-label": "Copy URL {url}",
                        "data-act": "copy-url",
                        onclick: {
                            let url = url.clone();
                            move |_| action.call(PortForwardAction::CopyUrl(url.clone()))
                        },
                        Icon { name: "copy" }
                    }
                    button {
                        class: "btn ic",
                        r#type: "button",
                        "aria-label": "Close forward {id}",
                        "data-act": "close",
                        onclick: move |_| action.call(PortForwardAction::Stop(id)),
                        Icon { name: "close" }
                    }
                }
            }
        }
    }
}

/// Props for one sprite icon.
#[derive(Props, Clone, PartialEq)]
struct IconProps {
    name: &'static str,
}

#[component]
fn Icon(props: IconProps) -> Element {
    let href = format!("#i-{}", props.name);
    rsx! {
        svg { class: "icon", "aria-hidden": "true", use { href: "{href}" } }
    }
}
