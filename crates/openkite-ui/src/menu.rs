//! Popup menu surface: a trigger button, the scrim it dims and the `role=menu` panel.
//!
//! The console pages are server rendered and the console script owns interaction, so
//! this module fixes the markup contract instead of the behaviour: the classes the
//! sheet paints (`.menu-scrim`, `.menu-pop`) and the attributes the script keys off
//! (`data-menu-pop` names the trigger that owns a panel, `data-menu-scrim` names the
//! panel a scrim dims). Opening, placement, focus return and dismissal live in
//! `openkite-web`'s menu script.

use dioxus::prelude::*;

/// Attribute on the panel holding the id of the trigger that owns it.
pub const POPUP_ATTR: &str = "data-menu-pop";
/// Attribute on the scrim holding the id of the panel it dims.
pub const SCRIM_ATTR: &str = "data-menu-scrim";
/// Attribute naming the panel a trigger opens.
pub const TRIGGER_ATTR: &str = "data-menu-trigger";

#[derive(Props, Clone, PartialEq)]
pub struct PopupMenuProps {
    /// Panel id; the trigger points at it with `aria-controls`.
    pub id: String,
    /// Accessible name for the menu, also the trigger's default label.
    pub label: String,
    /// Trigger id. Focus returns here whenever the menu closes.
    pub trigger: String,
    /// Starts open. Server rendering always emits the closed pair; the flag exists so
    /// tests can prove `hidden` and `aria-expanded` flip together.
    #[props(default)]
    pub open: bool,
    /// Extra class on the panel, e.g. `col-menu`.
    #[props(default)]
    pub class: String,
    /// Extra class on the trigger button.
    #[props(default = "icon-btn".to_string())]
    pub trigger_class: String,
    /// Trigger tooltip; empty for none.
    #[props(default)]
    pub trigger_title: String,
    /// `#i-...` sprite reference for the trigger glyph; empty for a text trigger.
    #[props(default)]
    pub trigger_icon: String,
    /// `data-od-id` hook the prototype uses for design parity.
    #[props(default)]
    pub trigger_od_id: String,
    /// Visible text shown on the trigger before the icon; empty for an icon-only trigger
    /// (the column button). The nav category filter needs a visible label ("All
    /// categories" or the chosen group), so this is opt-in rather than folded into
    /// `trigger_title`, which is a tooltip and never shows on screen.
    #[props(default)]
    pub trigger_text: String,
    /// Rotates the trigger icon into the small sideways "dd" chevron the reference sheet
    /// styles under `.nav-filter-btn .dd` / `.crumb-btn .dd`; plain triggers (the column
    /// picker) leave this false and keep the upright glyph.
    #[props(default)]
    pub trigger_icon_dd: bool,
    pub children: Element,
}

/// Trigger, scrim and popup panel in one block. The scrim and panel are `position:
/// fixed`, so where they sit in the trigger's container has no layout effect.
#[component]
pub fn PopupMenu(props: PopupMenuProps) -> Element {
    let panel_class = if props.class.is_empty() {
        "menu-pop".to_string()
    } else {
        format!("menu-pop {}", props.class)
    };
    let expanded = if props.open { "true" } else { "false" };
    rsx! {
        button {
            class: "{props.trigger_class}",
            id: "{props.trigger}",
            r#type: "button",
            "aria-haspopup": "menu",
            "aria-expanded": "{expanded}",
            "aria-controls": "{props.id}",
            "aria-label": "{props.label}",
            "data-menu-trigger": "{props.id}",
            "data-od-id": "{props.trigger_od_id}",
            title: "{props.trigger_title}",
            if !props.trigger_text.is_empty() {
                span { "{props.trigger_text}" }
            }
            if !props.trigger_icon.is_empty() {
                svg {
                    class: if props.trigger_icon_dd { "icon dd" } else { "icon" },
                    "aria-hidden": "true",
                    use { href: "{props.trigger_icon}" }
                }
            }
        }
        button {
            class: "menu-scrim",
            r#type: "button",
            "aria-label": "Close menu",
            "data-menu-scrim": "{props.id}",
            hidden: !props.open,
        }
        nav {
            id: "{props.id}",
            class: "{panel_class}",
            role: "menu",
            "aria-label": "{props.label}",
            "data-menu-pop": "{props.trigger}",
            hidden: !props.open,
            {props.children}
        }
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct MenuItemProps {
    pub label: String,
    /// `#i-...` sprite reference, empty for a text-only row.
    #[props(default)]
    pub icon: String,
    #[props(default)]
    pub disabled: bool,
    #[props(default)]
    pub danger: bool,
    /// Extra classes for the caller's own row styling (`nf-item`, `rm-item`, ...).
    #[props(default)]
    pub class: String,
    #[props(default)]
    pub on_select: Option<EventHandler<()>>,
}

/// A plain `role=menuitem` row. The script closes the menu as soon as one fires.
#[component]
pub fn MenuItem(props: MenuItemProps) -> Element {
    let mut class = String::from("rm-item menu-item");
    if !props.class.is_empty() {
        class.push(' ');
        class.push_str(&props.class);
    }
    if props.danger {
        class.push_str(" danger");
    }
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            role: "menuitem",
            "data-menu-item": "",
            disabled: props.disabled,
            onclick: move |_| {
                if let Some(handler) = props.on_select {
                    handler.call(());
                }
            },
            if !props.icon.is_empty() {
                svg { class: "icon", "aria-hidden": "true", use { href: "{props.icon}" } }
            }
            span { class: "rm-text", "{props.label}" }
        }
    }
}
