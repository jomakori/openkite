//! Small scripts the console shell needs at every width.
//!
//! The shell is server-rendered and never hydrated — only the page body is — so the
//! mobile drawer is wired by an inline script rather than a Dioxus handler. It toggles
//! the classes the stylesheet already defines: `.sidebar.open` slides the rail in and
//! `.sidebar-backdrop.show` paints the scrim behind it. The same script collapses nav
//! groups, since `aria-expanded` on a `.nav-group` is a claim a dead button cannot make.
//!
//! Wiring is **delegated from `document`**, not bound per node. The script is inline in
//! the server HTML, so it runs before the wasm client hydrates; a listener bound to the
//! nodes that exist at that moment is bound to the `#ok-shell` copies that hydration
//! removes, and the button goes dead. Every handler below resolves the toggle, the rail
//! and the scrim from `event.target` at event time, always inside the trigger's own
//! root (`#ok-shell-root` once the client has rendered, `document` before that), so the
//! live copies are the ones driven and the two trees can never be mixed.
//!
//! Drawer contract, matching the prototype: the toggle opens and closes, the scrim both
//! covers the page and closes on click, Escape closes, focus moves into the rail on open
//! and back to the toggle on close, the toggle carries `aria-expanded`, the body is
//! scroll-locked while the rail is out, and a horizontal drag on the rail (its grip or
//! any non-interactive part of it, or the dimmed page) dismisses once it crosses a
//! distance threshold. The prototype's sheet slides on Y because it hangs from the top;
//! this rail slides on X, so the drag follows the axis the rail actually moves on.

/// `<script>` that opens and closes the mobile navigation drawer.
pub fn shell_script() -> String {
    r#"
<script id="openkite-shell">
(function () {
  var LIVE_ROOT = '#ok-shell-root';
  var FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
  // Share of the rail's width a drag must cover to dismiss rather than spring back.
  var DISMISS = 0.28;

  // A trigger's own root owns its rail. Before hydration that is `document`; after it
  // is `#ok-shell-root`, which is why nothing here looks a node up by id.
  function rootOf(node) {
    return (node && node.closest(LIVE_ROOT)) || document;
  }

  function appOf(node) {
    return (node && node.closest('.app')) || rootOf(node);
  }

  function drawerOf(node) { return appOf(node).querySelector('.sidebar'); }
  function backdropOf(drawer) { return appOf(drawer).querySelector('.sidebar-backdrop'); }
  function toggleOf(drawer) { return appOf(drawer).querySelector('.menu-toggle'); }
  function isOpen(drawer) { return !!drawer && drawer.classList.contains('open'); }
  function openDrawers() { return [].slice.call(document.querySelectorAll('.sidebar.open')); }

  // Drop any drag styling so the stylesheet's own transition takes over again.
  function reset(drawer) {
    drawer.style.transition = '';
    drawer.style.transform = '';
    drawer.style.opacity = '';
  }

  function setOpen(drawer, open, restoreFocus) {
    if (!drawer) return false;
    var toggle = toggleOf(drawer);
    var backdrop = backdropOf(drawer);
    reset(drawer);
    drawer.classList.toggle('open', open);
    if (backdrop) backdrop.classList.toggle('show', open);
    if (toggle) toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
    // Lock scrolling on both the document and its scrolling child: the sheet's `body`
    // rule wins on phones where the rail overlays a scrolling `.main`.
    document.body.classList.toggle('drawer-open', open || openDrawers().length > 0);
    if (open) {
      var first = drawer.querySelector(FOCUSABLE);
      if (first) first.focus();
    } else if (restoreFocus && toggle) {
      toggle.focus();
    }
    return true;
  }

  function closeAll(restoreFocus) {
    var closed = false;
    openDrawers().forEach(function (drawer) {
      if (setOpen(drawer, false, restoreFocus)) closed = true;
    });
    return closed;
  }

  document.addEventListener('click', function (event) {
    var toggle = event.target.closest('.menu-toggle');
    if (toggle) {
      event.preventDefault();
      var drawer = drawerOf(toggle);
      if (!drawer) return;
      var open = !isOpen(drawer);
      closeAll(false);
      setOpen(drawer, open, !open);
      return;
    }
    var backdrop = event.target.closest('.sidebar-backdrop');
    if (backdrop) {
      setOpen(drawerOf(backdrop), false, true);
      return;
    }
    // Nav groups: the header is a button carrying aria-expanded, the list follows it.
    // Collapsing hides the list, which the sheet styles as .nav-items[hidden]{display:none}.
    var group = event.target.closest('.nav-group');
    if (group) {
      var grid = group.nextElementSibling;
      if (grid && grid.classList.contains('nav-items')) {
        var closed = group.getAttribute('aria-expanded') !== 'false';
        group.setAttribute('aria-expanded', closed ? 'false' : 'true');
        grid.hidden = closed;
      }
      return;
    }
    // Following a link in the rail closes it, so the destination is not behind the scrim.
    var link = event.target.closest('.sidebar a[href]');
    if (link) setOpen(drawerOf(link), false, false);
  });

  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    if (closeAll(true)) event.preventDefault();
  });

  // ---- drag to dismiss ---------------------------------------------------

  var drag = null;

  // The grip, the empty part of the rail and the dimmed page all drag; a link or a
  // button inside the rail keeps its own gesture.
  function dragTarget(target) {
    var backdrop = target.closest('.sidebar-backdrop');
    if (backdrop) return drawerOf(backdrop);
    var drawer = target.closest('.sidebar');
    if (!drawer) return null;
    if (target.closest('.menu-handle')) return drawer;
    return target.closest(FOCUSABLE) ? null : drawer;
  }

  document.addEventListener('pointerdown', function (event) {
    if (event.button !== undefined && event.button !== 0) return;
    var drawer = dragTarget(event.target);
    if (!drawer || !isOpen(drawer) || window.innerWidth > 1024) return;
    drag = {drawer: drawer, x: event.clientX, y: event.clientY, dx: 0, active: false};
  });

  document.addEventListener('pointermove', function (event) {
    if (!drag) return;
    var dx = Math.min(0, event.clientX - drag.x);
    var dy = event.clientY - drag.y;
    if (!drag.active) {
      if (Math.abs(dx) < 8 && Math.abs(dy) < 8) return;
      // A mostly vertical gesture is the reader scrolling the rail, not dismissing it.
      if (Math.abs(dy) > Math.abs(dx)) { drag = null; return; }
      drag.active = true;
      drag.drawer.style.transition = 'none';
      document.body.classList.add('drawer-dragging');
    }
    drag.dx = dx;
    drag.drawer.style.transform = 'translateX(' + dx + 'px)';
    drag.drawer.style.opacity = String(Math.max(0.4, 1 + dx / (drag.drawer.offsetWidth || 320)));
  });

  function endDrag() {
    if (!drag) return;
    var d = drag;
    drag = null;
    document.body.classList.remove('drawer-dragging');
    if (!d.active) return;
    var width = d.drawer.offsetWidth || 1;
    if (d.dx <= -Math.max(64, width * DISMISS)) {
      setOpen(d.drawer, false, true);
    } else {
      reset(d.drawer);
    }
  }

  document.addEventListener('pointerup', endDrag);
  document.addEventListener('pointercancel', endDrag);

  window.addEventListener('resize', function () {
    if (window.innerWidth > 1024) closeAll(false);
  });

  // Hydration swaps the SSR chrome for the live tree, so a rail opened against the copy
  // that just left the document would keep the page scroll-locked for nothing.
  document.addEventListener('ok:hydrated', function () { closeAll(false); });
})();
</script>"#
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_drives_the_classes_the_stylesheet_defines() {
        let script = shell_script();
        assert!(script.contains("id=\"openkite-shell\""));
        assert!(script.contains("classList.toggle('open', open)"));
        assert!(script.contains("classList.toggle('show', open)"));
        assert!(script.contains("'aria-expanded'"));
    }

    #[test]
    fn the_script_collapses_nav_groups_through_the_attributes_the_sheet_keys_off() {
        let script = shell_script();
        assert!(script.contains("'.nav-group'"));
        assert!(script.contains("classList.contains('nav-items')"));
        assert!(script.contains("grid.hidden = closed"));
    }

    #[test]
    fn the_drawer_is_wired_by_delegation_not_by_load_time_nodes() {
        let script = shell_script();
        // Resolution happens against `event.target` inside the trigger's own root.
        assert!(script.contains("closest(LIVE_ROOT)"));
        assert!(script.contains("event.target.closest('.menu-toggle')"));
        assert!(script.contains("document.addEventListener('keydown'"));
        assert!(!script.contains("var toggle = document.querySelector"));
        assert!(!script.contains("document.getElementById("));
    }

    #[test]
    fn the_drawer_carries_the_prototype_contract() {
        let script = shell_script();
        for needle in [
            "'drawer-open'",     // body scroll lock
            "'drawer-dragging'", // gesture state
            "'pointerdown'",
            "'pointermove'",
            "'pointerup'",
            "'.menu-handle'", // the grip the sheet styles
            "translateX(",
            "Escape",
            "ok:hydrated", // never leave the lock on across a swap
        ] {
            assert!(script.contains(needle), "drawer script lost {needle}");
        }
    }
}
