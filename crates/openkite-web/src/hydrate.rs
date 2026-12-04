//! wasm32 browser client entry point.
//!
//! Mount strategy: a dedicated **`#ok-shell-root`** container, emitted empty
//! by the server next to the SSR chrome (see `lib.rs::html_document`),
//! rather than hydrating the existing chrome in place. `dioxus_web`'s
//! `Config::hydrate(true)` rehydrates a tree the *same* component produced
//! on the server; here the client re-renders the shell chrome from the wire
//! [`crate::wire::ShellProps`] mirror while the page body stays untouched
//! SSR HTML (`shell_root.rs`'s whole point), so there is nothing dioxus's
//! hydration path can line up against. A plain launch into a fresh sibling
//! container is the smaller, safer option: the SSR markup underneath is
//! never mutated or replaced, so it still renders correctly if the mount
//! never runs.
//!
//! A failed mount (missing props script, bad JSON, missing `#page-body`)
//! must never blank the page: every early return in [`mount`] happens
//! before anything is touched in the DOM, so the server-rendered markup the
//! browser already painted is left exactly as it arrived. Once the live tree
//! has painted, [`retire_ssr_shell`] removes the SSR chrome so the two trees
//! never coexist and no id is duplicated.

use dioxus::prelude::*;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Event};

use crate::shell_root::{ShellRoot, ShellRootProps};
use crate::wire::ShellProps;

/// Mounts the hydration client.
///
/// Reads [`ShellProps`] out of the `#openkite-props` script tag
/// `lib.rs::html_document` emits and the server-rendered body out of
/// `#page-body`, then launches [`ShellRoot`] into the empty
/// `#ok-shell-root` sibling container. On success, [`retire_ssr_shell`] removes
/// the now-redundant `#ok-shell` SSR chrome and marks `<html data-hydrated="true">`
/// so CSS (a later slice) can key off it.
pub fn mount() -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document on window")?;

    let props = read_props(&document)?;
    let body_html = read_page_body(&document)?;
    let overview_json = read_overview_json(&document);
    let table_json = read_table_json(&document);
    if document.get_element_by_id("ok-shell-root").is_none() {
        return Err("missing #ok-shell-root mount container".to_owned());
    }

    let vdom = VirtualDom::new_with_props(
        ShellRoot,
        ShellRootProps {
            props,
            body_html,
            overview_json,
            table_json,
        },
    );
    let config = dioxus_web::Config::new().rootname("ok-shell-root");
    dioxus_web::launch::launch_virtual_dom(vdom, config);

    // `launch_virtual_dom` spawns the render as a local future rather than painting
    // synchronously, so the live tree is not in the document yet at this point.
    hide_ssr_shell(&document);
    retire_ssr_shell(document, 0);

    Ok(())
}

/// How many 50 ms slices [`retire_ssr_shell`] waits for the client tree to appear.
///
/// Generous on purpose: a cold wasm start on a slow link can take seconds, and until
/// the swap happens `#ok-shell` must stay reachable as the page.
const RETIRE_ATTEMPTS: u32 = 200;

/// Hides the server-rendered chrome the moment the mount is launched.
///
/// The two trees render the same chrome, so hiding one costs no flash — and doing it
/// here, before the first paint, is what stops that one frame from showing both.
fn hide_ssr_shell(document: &Document) {
    if let Some(chrome) = document.get_element_by_id("ok-shell") {
        let _ = chrome.set_attribute("hidden", "");
    }
}

/// Removes the server-rendered chrome once the live tree is actually in the document.
///
/// `launch_virtual_dom` renders from a `spawn_local` task, so the rebuild lands in a
/// microtask behind [`mount`] — not synchronously, and not reliably before any given
/// `requestAnimationFrame` (a background or headless tab never fires one, which would
/// leave both trees in place forever). A timer poll is used instead: it runs in every
/// tab, hidden or not, and it only retires the SSR node once `#ok-shell-root` has
/// children. Removing `#ok-shell` rather than hiding it is the point — it drops the ids
/// it duplicated (`page-body`, `colBtn`, `colMenu`, `wlTable`, …) so any script that
/// looks a node up by id can only find the live one.
///
/// If the client never renders, the poll gives up and the SSR chrome stays hidden but
/// present: a failed mount leaves the reader with their page, not a blank screen.
fn retire_ssr_shell(document: Document, attempt: u32) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let mounted = document
        .get_element_by_id("ok-shell-root")
        .map(|root| root.child_element_count() > 0)
        .unwrap_or(false);
    if mounted {
        finish_hydration(&document);
        return;
    }
    if attempt >= RETIRE_ATTEMPTS {
        return;
    }
    let next = document.clone();
    let callback = Closure::once_into_js(move || retire_ssr_shell(next, attempt + 1));
    let delay = if attempt == 0 { 0 } else { 50 };
    if window
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback.unchecked_ref(), delay)
        .is_err()
    {
        // No timers at all: leave the page as it is rather than guess.
        web_sys::console::error_1(&JsValue::from_str(
            "openkite hydration: no timers, SSR chrome left in place",
        ));
    }
}

/// Marks the document hydrated, retires `#ok-shell` and announces it.
///
/// The `ok:hydrated` event is what the menu script listens for to re-point the column
/// picker at the live table and drop anything opened against the SSR copy.
fn finish_hydration(document: &Document) {
    if let Some(html) = document.document_element() {
        let _ = html.set_attribute("data-hydrated", "true");
    }
    if let Some(chrome) = document.get_element_by_id("ok-shell") {
        chrome.remove();
    }
    if let Ok(event) = Event::new("ok:hydrated") {
        let _ = document.dispatch_event(&event);
    }
}

/// Parses `#openkite-props`'s JSON text content into [`ShellProps`].
fn read_props(document: &Document) -> Result<ShellProps, String> {
    let element = document
        .get_element_by_id("openkite-props")
        .ok_or("missing #openkite-props script")?;
    let text = element.text_content().unwrap_or_default();
    serde_json::from_str(&text).map_err(|error| format!("bad #openkite-props JSON: {error}"))
}

/// Reads the server-rendered page body out of `#page-body`'s innerHTML.
fn read_page_body(document: &Document) -> Result<String, String> {
    let element = document
        .get_element_by_id("page-body")
        .ok_or("missing #page-body element")?;
    Ok(element.inner_html())
}

/// Reads the raw JSON text of `#openkite-overview`, if present. Missing tag is not
/// an error here (most routes never emit it) — `ShellRoot` treats `None` the same
/// as an unparseable payload and falls back to `body_html`.
fn read_overview_json(document: &Document) -> Option<String> {
    let element = document.get_element_by_id("openkite-overview")?;
    Some(element.text_content().unwrap_or_default())
}

/// Reads the raw JSON text of `#openkite-table`, if present. Missing tag is not an
/// error here (only the pods routes emit it) — `ShellRoot` treats `None` the same
/// as an unparseable payload and falls back to `body_html`.
fn read_table_json(document: &Document) -> Option<String> {
    let element = document.get_element_by_id(crate::wire_table::TABLE_SCRIPT_ID)?;
    Some(element.text_content().unwrap_or_default())
}

/// wasm entry point. A failed [`mount`] logs to the browser console (via
/// `web_sys::console`, no `js_sys` glue needed) and leaves the SSR markup on
/// screen exactly as the server sent it — a hydration bug must never blank
/// the page.
#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    if let Err(error) = mount() {
        web_sys::console::error_1(&JsValue::from_str(&format!(
            "openkite hydration mount failed: {error}"
        )));
    }
    Ok(())
}
