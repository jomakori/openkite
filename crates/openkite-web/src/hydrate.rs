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
//! browser already painted is left exactly as it arrived.

use dioxus::prelude::*;
use wasm_bindgen::prelude::*;
use web_sys::Document;

use crate::shell_root::{ShellRoot, ShellRootProps};
use crate::wire::ShellProps;

/// Mounts the hydration client.
///
/// Reads [`ShellProps`] out of the `#openkite-props` script tag
/// `lib.rs::html_document` emits and the server-rendered body out of
/// `#page-body`, then launches [`ShellRoot`] into the empty
/// `#ok-shell-root` sibling container. On success, hides the now-redundant
/// `#ok-shell` SSR chrome and marks `<html data-hydrated="true">` so CSS
/// (a later slice) can key off it.
pub fn mount() -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document on window")?;

    let props = read_props(&document)?;
    let body_html = read_page_body(&document)?;
    let overview_json = read_overview_json(&document);
    if document.get_element_by_id("ok-shell-root").is_none() {
        return Err("missing #ok-shell-root mount container".to_owned());
    }

    let vdom = VirtualDom::new_with_props(
        ShellRoot,
        ShellRootProps {
            props,
            body_html,
            overview_json,
        },
    );
    let config = dioxus_web::Config::new().rootname("ok-shell-root");
    dioxus_web::launch::launch_virtual_dom(vdom, config);

    // Best-effort cosmetics: `launch_virtual_dom` spawns the render as a
    // local future rather than painting synchronously, so these run before
    // the new tree is actually on screen. A follow-up slice that wires a
    // mounted-callback inside `ShellRoot` can move this after first paint;
    // until then a slow mount may show both chromes briefly rather than a
    // blank page, which is the failure mode this module guards against.
    if let Some(html) = document.document_element() {
        let _ = html.set_attribute("data-hydrated", "true");
    }
    if let Some(chrome) = document.get_element_by_id("ok-shell") {
        let _ = chrome.set_attribute("hidden", "");
    }

    Ok(())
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
