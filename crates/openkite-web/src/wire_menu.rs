//! Popup menu behaviour: open, place, dismiss and the table column picker.
//!
//! The shell and its pages are server rendered, so the menu is markup plus this script
//! — no Dioxus handler can run. One generic menu layer (trigger, scrim, `role=menu`
//! panel, focus return) is shared; the column menu adds visibility toggles, keyboard
//! reordering, per-view session persistence and a Reset that is disabled until the view
//! is customised. Reordering mutates the real table: the header and every body cell are
//! re-appended in the new order, so `col-list` and the rendered table never disagree.
//!
//! Wiring is **delegated from `document`**, not bound per node. The script is inline in
//! the server HTML, so it runs before the wasm client hydrates; binding listeners to the
//! nodes that exist at that moment binds them to the `#ok-shell` copies that hydration
//! hides. Delegation resolves the trigger, panel and scrim at click time from
//! `event.target`, and always inside the trigger's own root (`#ok-shell-root` once the
//! client has rendered, `document` before that), so the live copies are the ones driven
//! and duplicated ids can never send a lookup to the dead tree.

/// `<script>` that wires every `[data-menu-pop]` panel, including the column menu.
pub fn menu_script() -> String {
    r#"
<script id="openkite-menu">
(function () {
  var FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
  var LIVE_ROOT = '#ok-shell-root';

  // A trigger's own root owns its panel. Before hydration that is `document`; after it
  // is `#ok-shell-root`, which is the whole reason nothing here may look a node up by id.
  function rootOf(node) {
    return (node && node.closest(LIVE_ROOT)) || document;
  }

  function isOpen(panel) {
    return !panel.hidden;
  }

  function panelOf(trigger) {
    if (!trigger.id) return null;
    return rootOf(trigger).querySelector('[data-menu-pop="' + trigger.id + '"]');
  }

  function triggerOf(panel) {
    if (!panel.id) return null;
    return rootOf(panel).querySelector('[data-menu-trigger="' + panel.id + '"]');
  }

  function scrimOf(panel) {
    if (!panel.id) return null;
    return rootOf(panel).querySelector('[data-menu-scrim="' + panel.id + '"]');
  }

  // The scrim names the panel it dims by id; resolve it inside the scrim's own root so
  // the other tree's copy of that id can never answer.
  function panelById(scrim) {
    var id = scrim.getAttribute('data-menu-scrim');
    if (!id) return null;
    return rootOf(scrim).querySelector('[data-menu-pop][id="' + id + '"]');
  }

  function openPanels() {
    return [].slice.call(document.querySelectorAll('[data-menu-pop]')).filter(isOpen);
  }

  function closePanel(panel, restoreFocus) {
    if (!isOpen(panel)) return false;
    var trigger = triggerOf(panel);
    var scrim = scrimOf(panel);
    panel.hidden = true;
    if (scrim) scrim.hidden = true;
    if (trigger) {
      trigger.setAttribute('aria-expanded', 'false');
      if (restoreFocus) trigger.focus();
    }
    return true;
  }

  function closeAll(restoreFocus) {
    var closed = false;
    openPanels().forEach(function (panel) {
      if (closePanel(panel, restoreFocus)) closed = true;
    });
    return closed;
  }

  // Hang the panel under the trigger, right-aligned, clamped to the viewport, and flip
  // above the trigger when it would overflow the bottom edge.
  function place(panel, trigger) {
    var box = trigger.getBoundingClientRect();
    panel.hidden = false;
    var width = panel.offsetWidth;
    var height = panel.offsetHeight;
    var left = Math.max(8, Math.min(box.right - width, window.innerWidth - width - 8));
    var top = box.bottom + 4;
    if (top + height + 8 > window.innerHeight) top = Math.max(8, box.top - height - 4);
    panel.style.position = 'fixed';
    panel.style.left = left + 'px';
    panel.style.top = top + 'px';
  }

  function focusFirst(panel) {
    var first = panel.querySelector('[role^="menuitem"]:not([disabled])') || panel.querySelector('[role^="menuitem"]');
    if (first) first.focus();
  }

  // Step the document tab order from `from`, skipping whatever is now hidden.
  function step(from, delta) {
    var nodes = [].slice.call(document.querySelectorAll(FOCUSABLE)).filter(function (el) {
      return !el.closest('[hidden]');
    });
    var next = nodes[nodes.indexOf(from) + delta];
    if (next) next.focus();
  }

  // ---- column menu -------------------------------------------------------

  var table = null;
  var list = null;
  var reset = null;
  var storageKey = '';
  var defaults = [];
  var labels = {};

  function columnIds() {
    if (!table) return [];
    return [].slice.call(table.querySelectorAll('thead th[data-col]')).map(function (th) {
      return th.getAttribute('data-col');
    });
  }

  function hiddenIds() {
    if (!table) return [];
    return [].slice.call(table.querySelectorAll('thead th[data-col]')).filter(function (th) {
      return th.hidden;
    }).map(function (th) {
      return th.getAttribute('data-col');
    });
  }

  function visibleCount() {
    return columnIds().length - hiddenIds().length;
  }

  function canHide(id) {
    if (id === defaults[0]) return false;
    return hiddenIds().indexOf(id) >= 0 || visibleCount() > 1;
  }

  // Re-append every row's column cells so the header and the body agree on `ids`.
  function applyOrder(ids) {
    if (!table) return;
    table.querySelectorAll('tr').forEach(function (row) {
      var kids = [].slice.call(row.children);
      var cells = kids.filter(function (cell) { return cell.hasAttribute('data-col'); });
      if (!cells.length) return;
      var byId = {};
      cells.forEach(function (cell) { byId[cell.getAttribute('data-col')] = cell; });
      var seq = ids.map(function (id) { return byId[id]; }).filter(Boolean);
      cells.forEach(function (cell) { if (seq.indexOf(cell) < 0) seq.push(cell); });
      var at = 0;
      var next = kids.map(function (cell) {
        return cell.hasAttribute('data-col') ? seq[at++] : cell;
      });
      next.forEach(function (cell) { row.appendChild(cell); });
    });
  }

  function applyHidden(ids) {
    if (!table) return;
    table.querySelectorAll('[data-col]').forEach(function (cell) {
      cell.hidden = ids.indexOf(cell.getAttribute('data-col')) >= 0;
    });
  }

  function customised() {
    var order = columnIds();
    if (hiddenIds().length) return true;
    return order.join('|') !== defaults.join('|');
  }

  function save() {
    if (!storageKey) return;
    try {
      sessionStorage.setItem(storageKey, JSON.stringify({ order: columnIds(), hide: hiddenIds() }));
    } catch (err) {
      /* private mode: the view still works, it just forgets */
    }
  }

  function icon() {
    var ns = 'http://www.w3.org/2000/svg';
    var svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('class', 'icon');
    svg.setAttribute('aria-hidden', 'true');
    var use = document.createElementNS(ns, 'use');
    use.setAttribute('href', '#i-chevron');
    svg.appendChild(use);
    return svg;
  }

  function moveButton(id, delta) {
    var button = document.createElement('button');
    button.type = 'button';
    button.className = 'icon-btn';
    button.setAttribute('data-col-move', String(delta));
    button.setAttribute('aria-label', 'Move ' + labels[id] + (delta < 0 ? ' up' : ' down'));
    button.appendChild(icon());
    return button;
  }

  function buildList() {
    if (!list || !table) return;
    var ids = columnIds();
    var hidden = hiddenIds();
    list.textContent = '';
    ids.forEach(function (id, index) {
      var row = document.createElement('div');
      row.className = 'col-row';
      row.setAttribute('data-col-row', id);

      var move = document.createElement('span');
      move.className = 'col-move';
      var up = moveButton(id, -1);
      var down = moveButton(id, 1);
      up.disabled = index === 0;
      down.disabled = index === ids.length - 1;
      move.appendChild(up);
      move.appendChild(down);
      row.appendChild(move);

      var toggle = document.createElement('button');
      toggle.type = 'button';
      toggle.className = 'rm-item nf-item';
      toggle.setAttribute('role', 'menuitemcheckbox');
      toggle.setAttribute('data-col', id);
      toggle.setAttribute('aria-checked', hidden.indexOf(id) >= 0 ? 'false' : 'true');
      toggle.disabled = !canHide(id);
      var box = document.createElement('span');
      box.className = 'nf-box';
      box.setAttribute('aria-hidden', 'true');
      var text = document.createElement('span');
      text.className = 'rm-text';
      text.textContent = labels[id] || id;
      toggle.appendChild(box);
      toggle.appendChild(text);
      row.appendChild(toggle);
      list.appendChild(row);
    });
    if (reset) reset.disabled = !customised();
  }

  // Re-read the table the column panel currently drives. Hydration swaps the whole
  // subtree, so this runs again on the first open and on `ok:hydrated`: the live
  // table's columns then seed `defaults`/`labels` and the session view is re-applied.
  function sync(panel) {
    list = panel.querySelector('[data-col-list]');
    reset = panel.querySelector('[data-col-reset]');
    var next = rootOf(panel).querySelector('[data-col-table]');
    if (!next) return;
    if (next !== table) {
      table = next;
      defaults = [];
      labels = {};
      table.querySelectorAll('thead th[data-col]').forEach(function (th) {
        var id = th.getAttribute('data-col');
        defaults.push(id);
        labels[id] = th.getAttribute('data-col-label') || th.textContent.trim();
      });
      storageKey = 'ok:cols:' + table.getAttribute('data-col-table') + ':' + location.pathname;
      restore();
    }
    buildList();
  }

  function prepare(panel) {
    if (!panel.querySelector('[data-col-list]')) return;
    sync(panel);
    applyHidden(hiddenIds());
  }

  function setColumn(id, visible) {
    if (!table) return;
    if (!visible && !canHide(id)) return;
    var hidden = hiddenIds().filter(function (other) { return other !== id; });
    if (!visible) hidden.push(id);
    applyHidden(hidden);
    save();
    buildList();
  }

  function moveColumn(id, delta) {
    if (!table) return;
    var ids = columnIds();
    var from = ids.indexOf(id);
    if (from < 1) return;
    var to = Math.max(1, Math.min(from + delta, ids.length - 1));
    if (to === from) return;
    ids.splice(to, 0, ids.splice(from, 1)[0]);
    applyOrder(ids);
    save();
    buildList();
    var row = list && list.querySelector('[data-col-row="' + id + '"]');
    var focus = row && row.querySelector('[role="menuitemcheckbox"]');
    if (focus) focus.focus();
  }

  function resetColumns() {
    if (!table) return;
    applyOrder(defaults);
    applyHidden([]);
    if (storageKey) {
      try { sessionStorage.removeItem(storageKey); } catch (err) { /* ignore */ }
    }
    buildList();
  }

  // Restore the view's column order and visibility for this session.
  function restore() {
    if (!table || !storageKey) return;
    try {
      var saved = JSON.parse(sessionStorage.getItem(storageKey) || 'null');
      if (saved && saved.order && saved.order.length) {
        var known = saved.order.filter(function (id) { return defaults.indexOf(id) >= 0; });
        defaults.forEach(function (id) { if (known.indexOf(id) < 0) known.push(id); });
        applyOrder(known);
      }
      if (saved && saved.hide && saved.hide.length) {
        applyHidden(saved.hide.filter(function (id) { return id !== defaults[0]; }));
      }
    } catch (err) {
      /* corrupt entry: fall back to the server-rendered defaults */
    }
  }

  // ---- category filter ----------------------------------------------------

  var NAV_FILTER_KEY = 'ok-nav-filter';
  var NAV_ALL = 'All categories';

  function navFilterButton() {
    return document.querySelector('.nav-filter-btn');
  }

  // Hide every group but the chosen one; an empty value is "All categories". The label
  // lives on the trigger so the reader can see the filter without opening the menu, and
  // the picked row carries `on` so the menu shows it on the next open.
  function applyNavFilter(value) {
    var selected = value && value !== NAV_ALL ? value : '';
    [].slice.call(document.querySelectorAll('.nav-section[data-nav-group]')).forEach(function (section) {
      section.hidden = !!selected && section.getAttribute('data-nav-group') !== selected;
    });
    var button = navFilterButton();
    if (button) {
      var label = button.querySelector('span');
      if (label) label.textContent = selected || NAV_ALL;
      button.classList.toggle('on', !!selected);
    }
    [].slice.call(document.querySelectorAll('.nav-filter-menu [data-nav-group]')).forEach(function (item) {
      item.classList.toggle('on', item.getAttribute('data-nav-group') === selected);
    });
    try {
      if (selected) sessionStorage.setItem(NAV_FILTER_KEY, selected);
      else sessionStorage.removeItem(NAV_FILTER_KEY);
    } catch (err) { /* storage disabled: the filter still applies for this page */ }
  }

  function restoreNavFilter() {
    var saved = '';
    try { saved = sessionStorage.getItem(NAV_FILTER_KEY) || ''; } catch (err) { /* ignore */ }
    applyNavFilter(saved);
  }

  // ---- wiring (delegated) ------------------------------------------------

  function focusItem(panel, index) {
    if (!panel) return;
    var items = [].slice.call(panel.querySelectorAll('[role^="menuitem"]:not([disabled])'));
    if (!items.length) return;
    var item = index < 0 ? items[items.length + index] : items[index];
    if (item) item.focus();
  }

  function toggle(trigger) {
    var panel = panelOf(trigger);
    if (!panel) return;
    if (isOpen(panel)) {
      closePanel(panel, true);
      return;
    }
    closeAll(false);
    prepare(panel);
    place(panel, trigger);
    var scrim = scrimOf(panel);
    if (scrim) scrim.hidden = false;
    trigger.setAttribute('aria-expanded', 'true');
    if (panel.id === 'nsMenu' && window.matchMedia && window.matchMedia('(hover:hover)').matches) {
      var search = panel.querySelector('[data-ns-search]');
      if (search) {
        search.focus();
        return;
      }
    }
    focusFirst(panel);
  }

  function onPanelClick(panel, target) {
    var navItem = target.closest('[data-nav-group]');
    if (navItem && panel.classList.contains('nav-filter-menu')) {
      applyNavFilter(navItem.getAttribute('data-nav-group'));
      closePanel(panel, true);
      return true;
    }
    var nsItem = target.closest('[data-nsm]');
    if (nsItem) {
      closePanel(panel, true);
      return true;
    }
    var toggleItem = target.closest('[role="menuitemcheckbox"]');
    if (toggleItem && toggleItem.hasAttribute('data-col')) {
      var id = toggleItem.getAttribute('data-col');
      setColumn(id, toggleItem.getAttribute('aria-checked') !== 'true');
      return true;
    }
    var move = target.closest('[data-col-move]');
    if (move) {
      var row = move.closest('[data-col-row]');
      if (row) moveColumn(row.getAttribute('data-col-row'), Number(move.getAttribute('data-col-move')));
      return true;
    }
    if (target.closest('[data-col-reset]')) {
      resetColumns();
      return true;
    }
    // Plain menu items are actions: fire once and hand focus back to the trigger.
    if (target.closest('[role="menuitem"]')) closePanel(panel, true);
    return true;
  }

  // The namespace rows are server markup; typing narrows them in place instead of
  // rerendering, so the input keeps focus and the panel stays open while filtering.
  function filterNamespaces(panel, value) {
    var q = (value || '').trim().toLowerCase();
    var shown = 0;
    [].slice.call(panel.querySelectorAll('[data-nsm]')).forEach(function (item) {
      var hit = !q || item.getAttribute('data-nsm').toLowerCase().indexOf(q) >= 0;
      item.hidden = !hit;
      if (hit) shown += 1;
    });
    var empty = panel.querySelector('[data-ns-empty]');
    if (empty) {
      empty.hidden = shown > 0;
      if (!shown) empty.textContent = q ? 'No namespace matches “' + value.trim() + '”.' : 'No namespaces on this page';
    }
  }

  document.addEventListener('input', function (event) {
    var search = event.target;
    if (!search || search.id !== 'nsmSearch') return;
    var panel = search.closest('[data-menu-pop]');
    if (panel && panel.id === 'nsMenu') filterNamespaces(panel, search.value);
  });

  document.addEventListener('click', function (event) {
    var trigger = event.target.closest('[data-menu-trigger]');
    if (trigger) {
      event.preventDefault();
      toggle(trigger);
      return;
    }
    var scrim = event.target.closest('[data-menu-scrim]');
    if (scrim) {
      var dimmed = panelById(scrim);
      if (dimmed) closePanel(dimmed, true);
      return;
    }
    var panel = event.target.closest('[data-menu-pop]');
    if (panel) onPanelClick(panel, event.target);
  });

  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      if (closeAll(true)) event.preventDefault();
      return;
    }
    // The trigger is a real button, but headless and assistive input do not always
    // synthesise a click from Enter or Space, so open explicitly and land on an item.
    var menuTrigger = event.target.closest('[data-menu-trigger]');
    if (menuTrigger) {
      var alreadyOpen = menuTrigger.getAttribute('aria-expanded') === 'true';
      if (event.key === 'Enter' || event.key === ' ' || event.key === 'Spacebar') {
        event.preventDefault();
        toggle(menuTrigger);
        if (!alreadyOpen) focusItem(panelOf(menuTrigger), 0);
        return;
      }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        if (!alreadyOpen) toggle(menuTrigger);
        focusItem(panelOf(menuTrigger), event.key === 'ArrowDown' ? 0 : -1);
        return;
      }
    }
    var panel = event.target.closest('[data-menu-pop]');
    if (!panel || !isOpen(panel)) return;
    var trigger = triggerOf(panel);
    if (event.key === 'Tab') {
      event.preventDefault();
      closePanel(panel, true);
      if (trigger) step(trigger, event.shiftKey ? -1 : 1);
      return;
    }
    if (event.altKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      var row = event.target.closest('[data-col-row]');
      if (!row) return;
      event.preventDefault();
      moveColumn(row.getAttribute('data-col-row'), event.key === 'ArrowUp' ? -1 : 1);
      return;
    }
    if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      var item = event.target.closest('[role^="menuitem"]');
      if (!item) return;
      event.preventDefault();
      var items = [].slice.call(panel.querySelectorAll('[role^="menuitem"]:not([disabled])'));
      var next = items[items.indexOf(item) + (event.key === 'ArrowDown' ? 1 : -1)];
      if (next) next.focus();
    }
  });

  // A pointer outside the panel dismisses it, but never moves focus: the click already
  // sent focus where the reader meant it to go. The scrim handles its own click.
  document.addEventListener('pointerdown', function (event) {
    if (event.target.closest('[data-menu-scrim]')) return;
    openPanels().forEach(function (panel) {
      if (panel.contains(event.target)) return;
      var trigger = triggerOf(panel);
      if (trigger && trigger.contains(event.target)) return;
      closePanel(panel, false);
    });
  }, true);

  // Route changes in this console are document loads, but a pushState navigation or a
  // hash jump must not leave a menu floating over the new view.
  window.addEventListener('popstate', function () { closeAll(false); });
  window.addEventListener('hashchange', function () { closeAll(false); });
  document.addEventListener('ok:navigate', function () { closeAll(false); });

  // Hydration replaces the SSR tree with the live one. Re-point the column panel at the
  // table that is now on screen (and re-apply the session view to it), and drop any menu
  // opened against a node that just left the document so nothing floats over the page.
  document.addEventListener('ok:hydrated', function () {
    closeAll(false);
    [].slice.call(document.querySelectorAll('[data-menu-pop]')).forEach(function (panel) {
      if (panel.querySelector('[data-col-list]')) sync(panel);
    });
    // The live tree replaced the server one, so the saved category has to be re-trimmed
    // onto the new sections or the first client route would show every group again.
    restoreNavFilter();
  });

  // Seed the column state from the server-rendered table; `sync` repeats this against
  // the live table once hydration has swapped it in.
  [].slice.call(document.querySelectorAll('[data-menu-pop]')).forEach(function (panel) {
    if (panel.querySelector('[data-col-list]')) sync(panel);
  });
  restoreNavFilter();
})();
</script>"#
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::menu_script;

    #[test]
    fn script_wires_every_dismissal_path() {
        let js = menu_script();
        for needle in [
            "data-menu-pop",
            "data-menu-scrim",
            "aria-expanded",
            "Escape",
            "pointerdown",
            "popstate",
            "hashchange",
            "ok:navigate",
            // Every dismissal that can move focus hands it back to the trigger.
            "trigger.focus()",
            "aria-expanded', 'false'",
            "trigger.setAttribute('aria-expanded', 'true')",
        ] {
            assert!(js.contains(needle), "menu script lost {needle}");
        }
    }

    #[test]
    fn script_covers_the_column_menu_contract() {
        let js = menu_script();
        for needle in [
            "data-col-list",
            "data-col-reset",
            "data-col-move",
            "menuitemcheckbox",
            "ArrowUp",
            "ArrowDown",
            "sessionStorage",
            "ok:cols:",
            "ok:hydrated",
        ] {
            assert!(js.contains(needle), "column menu script lost {needle}");
        }
    }

    #[test]
    fn script_covers_the_namespace_filter_contract() {
        let js = menu_script();
        for needle in [
            "data-nsm",
            "data-ns-empty",
            "data-ns-search",
            "nsMenu",
            "nsmSearch",
            "filterNamespaces",
            "No namespace matches",
            "toggleItem.hasAttribute('data-col')",
        ] {
            assert!(js.contains(needle), "namespace filter script lost {needle}");
        }
    }

    /// The SSR chrome and the hydrated tree share every id, so a lookup by id resolves
    /// whichever copy came first in document order — the dead one. Delegation plus a
    /// root-scoped attribute lookup is the only wiring that survives hydration.
    #[test]
    fn script_resolves_menu_nodes_without_ids_and_inside_the_live_root() {
        let js = menu_script();
        assert!(
            !js.contains("getElementById"),
            "menu script must not resolve menus by id: hydration duplicates every id"
        );
        for needle in [
            "var LIVE_ROOT = '#ok-shell-root'",
            "node.closest(LIVE_ROOT)",
            "document.addEventListener('click'",
            "event.target.closest('[data-menu-trigger]')",
            "[data-menu-pop=\"' + trigger.id + '\"]",
            "[data-menu-trigger=\"' + panel.id + '\"]",
            "[data-menu-scrim=\"' + panel.id + '\"]",
        ] {
            assert!(js.contains(needle), "menu script lost {needle}");
        }
        assert!(
            !js.contains("panels.forEach"),
            "menu script must not bind listeners per panel node: they die on hydration"
        );
    }

    #[test]
    fn script_covers_the_category_filter_contract() {
        let js = menu_script();
        for needle in [
            "NAV_FILTER_KEY = 'ok-nav-filter'",
            "applyNavFilter",
            "restoreNavFilter()",
            ".nav-section[data-nav-group]",
            "section.hidden = !!selected",
            "button.classList.toggle('on', !!selected)",
            "sessionStorage.setItem(NAV_FILTER_KEY",
            "sessionStorage.removeItem(NAV_FILTER_KEY)",
            "panel.classList.contains('nav-filter-menu')",
            "focusItem(panelOf(menuTrigger), 0)",
            "event.key === 'ArrowUp' || event.key === 'ArrowDown'",
        ] {
            assert!(js.contains(needle), "category filter script lost {needle}");
        }
        // The saved category must be re-applied both on first paint and after hydration,
        // otherwise a client-side route would reveal every group again.
        assert_eq!(
            js.matches("restoreNavFilter();").count(),
            2,
            "restore needs an initial paint call and a hydration call"
        );
    }
}
