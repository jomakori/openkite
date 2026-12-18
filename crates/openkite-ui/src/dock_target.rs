//! The row the dock runs commands in, shared between the table and the dock.
//!
//! The dock lives in the shell root while the row is selected inside a page, so the two cannot
//! pass a prop: the table writes the selection here and the dock reads it when it needs a
//! target. That keeps the terminal's prompt on the namespace the inspector is showing.

use dioxus::prelude::*;

/// A selected resource row, as the terminal needs it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelectedRow {
    pub namespace: String,
    pub name: String,
}

/// The row the inspector is showing; `None` before the first selection.
pub static SELECTED_ROW: GlobalSignal<Option<SelectedRow>> = Signal::global(|| None);

/// Asks the dock to toggle. The shell's terminal button and the mobile Console tab bump it; the
/// dock sits outside the page and cannot be reached by a prop, so the click travels through this
/// counter instead.
pub static DOCK_REQUEST: GlobalSignal<u32> = Signal::global(|| 0);

/// Whether the dock is open. The dock owns the state and publishes it here so the mobile Console
/// tab can show `aria-pressed` and the active style, the way the mockup's bottom tab does.
pub static DOCK_OPEN: GlobalSignal<bool> = Signal::global(|| false);

/// Counter bumped by the inspector's "Logs" quick action. The dock lives in the shell root, so
/// the page asks for the tab through a counter instead of a prop.
pub static DOCK_LOGS_REQUEST: GlobalSignal<u32> = Signal::global(|| 0);

/// Counter bumped by the inspector's "Shell" quick action. Same reason as [`DOCK_LOGS_REQUEST`]:
/// opening the terminal also needs the dock's shell-creation effect to run.
pub static DOCK_TERMINAL_REQUEST: GlobalSignal<u32> = Signal::global(|| 0);
