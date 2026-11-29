//! Render proof for the port-forward pane: the rows and controls a browser receives.

use dioxus::prelude::*;
use openkite_api::portforward::ForwardEntry;
use openkite_ui::portforward::{PortForwardAction, PortForwardPane};
use openkite_ui::portforward_view::PortForwards;

#[derive(Props, Clone, PartialEq)]
struct HarnessProps {
    pane: PortForwardPane,
}

#[allow(non_snake_case)]
fn Harness(props: HarnessProps) -> Element {
    let on_action = use_callback(|_: PortForwardAction| {});
    rsx! { PortForwards { pane: props.pane.clone(), on_action } }
}

fn render(pane: PortForwardPane) -> String {
    let mut dom = VirtualDom::new_with_props(Harness, HarnessProps { pane });
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn entry(id: u64, pod: &str, local_port: u16) -> ForwardEntry {
    ForwardEntry {
        id,
        namespace: "prod".to_string(),
        pod: pod.to_string(),
        remote_port: 8080,
        local_port,
    }
}

#[test]
fn an_empty_registry_renders_the_empty_state() {
    let html = render(PortForwardPane::default());

    assert!(html.contains("No active forwards."), "{html}");
    assert!(html.contains("data-forwards=\"0\""), "{html}");
    assert!(!html.contains("data-forward=\"1\""), "{html}");
}

#[test]
fn every_forward_renders_its_pod_port_and_loopback_url() {
    let html = render(PortForwardPane::new(vec![
        entry(1, "web-0", 49152),
        entry(2, "web-1", 49153),
    ]));

    assert!(html.contains("data-forwards=\"2\""), "{html}");
    for row in [
        "data-forward=\"1\"",
        "data-forward=\"2\"",
        ">web-0<",
        ">web-1<",
        "http://127.0.0.1:49152",
        "http://127.0.0.1:49153",
    ] {
        assert!(html.contains(row), "missing {row} in {html}");
    }
}

#[test]
fn a_row_carries_restart_copy_and_close_controls() {
    let html = render(PortForwardPane::new(vec![entry(7, "api-0", 49160)]));

    for control in [
        "data-act=\"restart\"",
        "data-act=\"copy-url\"",
        "data-act=\"close\"",
        "aria-label=\"Restart forward 7\"",
        "aria-label=\"Copy URL http://127.0.0.1:49160\"",
        "aria-label=\"Close forward 7\"",
        "href=\"http://127.0.0.1:49160\"",
    ] {
        assert!(html.contains(control), "missing {control} in {html}");
    }
}
