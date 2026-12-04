//! Client wiring for the row action menu, the bulk bar and their shared confirm dialog.
//!
//! The kebab menu is driven by a small inline script rather than a Dioxus handler so it
//! keeps working on pages that are only server-rendered and on the hydrated table alike:
//! the markup carries the target (`data-plural`/`data-namespace`/`data-name`/`data-node`),
//! and this script turns a click into a `POST /api/actions` for the same body the API
//! already accepts. The bulk bar's danger button opens that same dialog for every
//! checked row; there is no second destructive path.
//!
//! Wiring is **delegated from `document`**, not bound per node. This script is inline in
//! the server HTML, so it runs before the wasm client hydrates; the `#rowMenu` /
//! `#dlgScrim` nodes that exist at that moment are the `#ok-shell` copies hydration
//! removes, and listeners on them never fire again. Every handler resolves the menu, the
//! scrim and its title/body/buttons from the clicked node's own root at event time
//! (`#ok-shell-root` once the client has rendered, `document` before that) — never by
//! `getElementById`, which on a page that briefly held two trees could answer with the
//! dead one.

/// Script that opens the row menu, asks for confirmation, and posts the action.
pub fn actions_script() -> String {
    r##"<script id="openkite-actions">
(function () {
  var LIVE_ROOT = '#ok-shell-root';
  var VERB_ICON = {delete: 'trash', restart: 'refresh', drain: 'refresh'};

  // The clicked node's own tree owns the menu and the dialog beside it.
  function rootOf(node) {
    return (node && node.closest(LIVE_ROOT)) || document;
  }

  function part(node, selector) {
    return rootOf(node).querySelector(selector);
  }

  var pending = null;   // the body a confirm would POST, null when no dialog is open
  var picker = null;    // the kebab whose menu is open
  var opener = null;    // the kebab focus returns to when the dialog closes

  function label(verb) { return verb.charAt(0).toUpperCase() + verb.slice(1); }

  function icon(verb) {
    return '<svg class="icon"><use href="#i-' + (VERB_ICON[verb] || 'kebab') + '"></use></svg>';
  }

  function closeMenu(restoreFocus) {
    if (!picker) return;
    var trigger = picker;
    var menu = part(trigger, '#rowMenu');
    picker = null;
    if (menu) menu.hidden = true;
    trigger.setAttribute('aria-expanded', 'false');
    if (restoreFocus) trigger.focus();
  }

  function closeDialog(restoreFocus) {
    var trigger = opener;
    var scrim = trigger ? part(trigger, '#dlgScrim') : null;
    pending = null;
    opener = null;
    if (!scrim) return;
    scrim.hidden = true;
    if (restoreFocus && trigger) trigger.focus();
  }

  function openMenu(button) {
    var menu = part(button, '#rowMenu');
    if (!menu) return;
    if (picker === button) { closeMenu(true); return; }
    closeMenu(false);
    var plural = button.getAttribute('data-plural') || '';
    var node = button.getAttribute('data-node') || '';
    var verbs = ['delete', 'restart'];
    if (plural === 'pods' && node) verbs.push('drain');
    menu.textContent = '';
    verbs.forEach(function (verb) {
      var item = document.createElement('button');
      item.type = 'button';
      item.className = verb === 'delete' ? 'rm-item danger' : 'rm-item';
      item.setAttribute('role', 'menuitem');
      item.setAttribute('data-row-verb', verb);
      item.innerHTML = icon(verb) + label(verb);
      menu.appendChild(item);
    });
    menu.hidden = false;
    var rect = button.getBoundingClientRect();
    var phone = window.innerWidth < 768;
    menu.style.width = phone ? (window.innerWidth - 16) + 'px' : '';
    var width = phone ? window.innerWidth - 16 : menu.offsetWidth;
    var height = menu.offsetHeight;
    menu.style.left = Math.max(8, Math.min(window.innerWidth - width - 8, rect.right - width)) + 'px';
    menu.style.top = (rect.bottom + height + 8 > window.innerHeight
      ? Math.max(8, rect.top - height - 4)
      : rect.bottom + 4) + 'px';
    var first = menu.querySelector('.rm-item');
    if (first) first.focus();
    picker = button;
    button.setAttribute('aria-expanded', 'true');
  }

  function ask(verb, button) {
    var plural = button.getAttribute('data-plural') || '';
    var namespace = button.getAttribute('data-namespace') || '';
    var name = button.getAttribute('data-name') || '';
    var node = button.getAttribute('data-node') || '';
    closeMenu(false);
    var scrim = part(button, '#dlgScrim');
    if (!scrim) return;
    var title = scrim.querySelector('#dlgTitle');
    var body = scrim.querySelector('#dlgBody');
    var ok = scrim.querySelector('#dlgOk');
    var cancel = scrim.querySelector('#dlgCancel');
    var target = verb === 'drain' ? 'node ' + node : plural.slice(0, -1) + ' ' + name;
    if (title) title.textContent = label(verb) + ' ' + target;
    if (body) {
      body.textContent = verb === 'drain'
        ? 'The node is cordoned and its pods are evicted; pods a controller owns are rescheduled elsewhere.'
        : 'The apiserver is asked to ' + verb + ' ' + target + '. This is applied immediately.';
    }
    pending = {
      group: '',
      version: 'v1',
      plural: plural,
      namespace: namespace,
      name: verb === 'drain' ? node : name,
      verb: verb,
      typed: false,
      replicas: null,
      propagation: null
    };
    opener = button;
    if (ok) ok.disabled = false;
    scrim.hidden = false;
    var focus = cancel || ok;
    if (focus) focus.focus();
  }

  // One dialog, one body shape. `pending` is one action, or the list of checked rows.
  function postPending(bodies, index, scrim) {
    var ok = scrim.querySelector('#dlgOk');
    var body = scrim.querySelector('#dlgBody');
    fetch('/api/actions', {
      method: 'POST',
      headers: {'content-type': 'application/json'},
      body: JSON.stringify(bodies[index])
    })
      .then(function (response) {
        return response.json().then(function (data) {
          return {status: response.status, data: data};
        });
      })
      .then(function (result) {
        if (result.data && result.data.ok) {
          if (index + 1 < bodies.length) {
            postPending(bodies, index + 1, scrim);
          } else {
            window.location.reload();
          }
          return;
        }
        var reason = (result.data && (result.data.error || result.data.message)) || ('HTTP ' + result.status);
        if (body) body.textContent = reason;
        if (ok) ok.disabled = false;
      })
      .catch(function (error) {
        if (body) body.textContent = String(error && error.message ? error.message : error);
        if (ok) ok.disabled = false;
      });
  }

  function confirmAction() {
    if (!pending || !opener) return;
    var scrim = part(opener, '#dlgScrim');
    if (!scrim) return;
    var ok = scrim.querySelector('#dlgOk');
    if (ok) ok.disabled = true;
    postPending(Array.isArray(pending) ? pending : [pending], 0, scrim);
  }

  // The bulk danger button asks about every checked row through the same dialog.
  function askBulk(button) {
    var root = rootOf(button);
    var rows = root.querySelectorAll ? root.querySelectorAll('tr[data-id]') : [];
    var bodies = [];
    for (var i = 0; i < rows.length; i++) {
      var check = rows[i].querySelector('.row-check');
      var kebab = rows[i].querySelector('[data-row-kebab]');
      if (!check || !check.checked || !kebab) continue;
      bodies.push({
        group: '',
        version: 'v1',
        plural: kebab.getAttribute('data-plural') || 'pods',
        namespace: kebab.getAttribute('data-namespace') || '',
        name: kebab.getAttribute('data-name') || '',
        verb: 'delete',
        typed: false,
        replicas: null,
        propagation: null
      });
    }
    if (!bodies.length) return;
    var scrim = part(button, '#dlgScrim');
    if (!scrim) return;
    var plural = bodies[0].plural;
    var target = bodies.length === 1 ? plural.slice(0, -1) : plural;
    var title = scrim.querySelector('#dlgTitle');
    var body = scrim.querySelector('#dlgBody');
    if (title) title.textContent = 'Delete ' + bodies.length + ' ' + target;
    if (body) {
      body.textContent = 'The apiserver is asked to delete ' + bodies.length + ' selected ' + plural + '. This is applied immediately.';
    }
    var ok = scrim.querySelector('#dlgOk');
    var cancel = scrim.querySelector('#dlgCancel');
    pending = bodies;
    opener = button;
    if (ok) ok.disabled = false;
    scrim.hidden = false;
    var focus = cancel || ok;
    if (focus) focus.focus();
  }

  document.addEventListener('click', function (event) {
    var kebab = event.target.closest('[data-row-kebab]');
    if (kebab) {
      event.preventDefault();
      openMenu(kebab);
      return;
    }
    var item = event.target.closest('[data-row-verb]');
    if (item) {
      event.preventDefault();
      if (picker) ask(item.getAttribute('data-row-verb') || '', picker);
      return;
    }
    var bulk = event.target.closest('[data-bulk-delete]');
    if (bulk) {
      event.preventDefault();
      askBulk(bulk);
      return;
    }
    if (event.target.closest('#dlgOk')) { confirmAction(); return; }
    if (event.target.closest('#dlgCancel')) { closeDialog(true); return; }
    // The scrim itself closes; a click inside the sheet must not.
    var scrim = event.target.closest('#dlgScrim');
    if (scrim && event.target === scrim) { closeDialog(true); return; }
    if (picker) {
      var menu = part(picker, '#rowMenu');
      if (!menu || !menu.contains(event.target)) closeMenu(false);
    }
  });

  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    if (pending) closeDialog(true);
    else closeMenu(true);
  });

  window.addEventListener('scroll', function () { closeMenu(false); }, {passive: true});

  // Hydration replaces the SSR tree; anything opened against the removed copy would
  // float over a page it no longer belongs to.
  document.addEventListener('ok:hydrated', function () {
    closeMenu(false);
    closeDialog(false);
  });
})();
</script>"## .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_resolves_every_node_at_event_time_inside_the_trigger_root() {
        let script = actions_script();
        assert!(script.contains("closest(LIVE_ROOT)"));
        assert!(script.contains("event.target.closest('[data-row-kebab]')"));
        assert!(script.contains("event.target.closest('[data-row-verb]')"));
        assert!(script.contains("event.target.closest('[data-bulk-delete]')"));
        assert!(!script.contains("document.getElementById("));
    }

    #[test]
    fn the_script_keeps_the_action_and_focus_contract() {
        let script = actions_script();
        for needle in [
            "'/api/actions'",
            "'#rowMenu'",
            "'#dlgScrim'",
            "'#dlgTitle'",
            "'#dlgBody'",
            "'#dlgOk'",
            "'#dlgCancel'",
            "Escape",
            "trigger.focus()",
            "aria-expanded",
            "ok:hydrated",
        ] {
            assert!(script.contains(needle), "actions script lost {needle}");
        }
    }
}
