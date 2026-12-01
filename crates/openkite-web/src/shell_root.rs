//! `ShellRoot`: re-renders the shell chrome (sidebar, nav, topbar, cluster and
//! connection chrome) around a page body that stays plain server-rendered
//! HTML. A hydration client only ever sees the wire [`crate::wire::ShellProps`]
//! mirror, never the native `openkite-ui` page prop types, so this component
//! takes the wire type and converts it back at the boundary.

use dioxus::prelude::*;
use openkite_ui::AppShell;

use crate::wire::{connection_from_label, to_counts, to_kinds, ShellProps};

/// Inputs for [`ShellRoot`]: the shell chrome props plus the page body,
/// already rendered to HTML by the server (or, on the client, left over from
/// the SSR response the hydration script read out of the DOM).
#[derive(Props, Clone, PartialEq)]
pub struct ShellRootProps {
    pub props: ShellProps,
    pub body_html: String,
}

/// Wraps `body_html` in a live `AppShell`, so the chrome can re-render on
/// client-side state changes (nav, settings, cluster switch) without the
/// page body itself becoming a Dioxus tree.
#[allow(non_snake_case)]
pub fn ShellRoot(props: ShellRootProps) -> Element {
    let ShellRootProps { props, body_html } = props;
    let counts = to_counts(&props.counts);
    let kinds = to_kinds(&props.kinds);
    let connection = connection_from_label(&props.connection);
    rsx! {
        AppShell {
            counts,
            active_path: props.active_path.clone(),
            kinds: Some(kinds),
            cluster: props.cluster.clone(),
            connection,
            children: rsx! {
                div { dangerous_inner_html: "{body_html}" }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn props() -> ShellProps {
        let mut counts = BTreeMap::new();
        counts.insert("pods".to_owned(), 3);
        ShellProps {
            counts,
            kinds: crate::wire::kinds(openkite_ui::CATALOGUE),
            active_path: "/workloads/pods".to_owned(),
            cluster: "prod-east".to_owned(),
            connection: "live".to_owned(),
        }
    }

    #[test]
    fn shell_root_wraps_the_body_html_untouched() {
        let mut dom = VirtualDom::new_with_props(
            ShellRoot,
            ShellRootProps {
                props: props(),
                body_html: "<div class=\"page-body-stub\">page</div>".to_owned(),
            },
        );
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("page-body-stub"));
        assert!(html.contains("sidebar"));
        assert!(html.contains("prod-east"));
    }
}
