//! The namespace filter shared by the table chips and the settings pane.
//!
//! One selection reaches every surface that scopes rows by namespace, so the
//! settings control and the table chips cannot disagree.

use dioxus::prelude::*;

/// Selected namespace, or `None` for all namespaces.
pub static NAMESPACE_FILTER: GlobalSignal<Option<String>> = Signal::global(|| None);

/// Current shared namespace selection.
pub fn namespace_filter() -> Option<String> {
    NAMESPACE_FILTER()
}

/// Replaces the shared namespace selection.
pub fn set_namespace_filter(namespace: Option<String>) {
    NAMESPACE_FILTER.signal().set(namespace);
}
