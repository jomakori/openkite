//! Desktop entry point: launches the console shell in a native webview.
//!
//! A thin wrapper around `openkite_ui::AppShell` — no router, no second state
//! store, no argument parsing. `dioxus::launch` picks the desktop platform
//! because `openkite-ui`'s `desktop` feature turns on `dioxus/desktop` for this
//! binary's dependency graph (see `crates/openkite-ui/Cargo.toml`).

use dioxus::prelude::*;
use openkite_ui::{
    AppShell, BoardAction, Connection, Counts, Overview, OverviewData, OverviewLayout,
};

fn main() {
    dioxus::launch(app);
}

/// Root component: the console shell around the overview board, empty until the
/// engine channel slice attaches a live snapshot.
fn app() -> Element {
    rsx! {
        AppShell {
            counts: Counts::new(),
            active_path: "/overview".to_string(),
            cluster: "offline".to_string(),
            connection: Connection::Offline,
            dock: rsx! {},
            Overview {
                layout: OverviewLayout::default(),
                data: OverviewData::default(),
                namespaces: Vec::new(),
                on_action: EventHandler::new(|_: BoardAction| {}),
            }
        }
    }
}
