//! Client wiring for the row action menu.
//!
//! Kind pages are server-rendered and never hydrated, so the kebab menu is driven by
//! a small inline script rather than a Dioxus handler: the markup carries the target
//! (`data-plural`/`data-namespace`/`data-name`/`data-node`), and this script turns a
//! click into a `POST /api/actions` for the same body the API already accepts.

/// Script that opens the row menu, asks for confirmation, and posts the action.
pub fn actions_script() -> String {
    r#"<script id="openkite-actions">
(function () {
  var menu = document.getElementById('rowMenu');
  var scrim = document.getElementById('dlgScrim');
  var title = document.getElementById('dlgTitle');
  var body = document.getElementById('dlgBody');
  var ok = document.getElementById('dlgOk');
  var cancel = document.getElementById('dlgCancel');
  if (!menu || !scrim) return;
  var pending = null;
  var picker = null;

  function closeMenu() {
    menu.hidden = true;
    if (picker) picker.setAttribute('aria-expanded', 'false');
    picker = null;
  }

  function closeDialog() {
    scrim.hidden = true;
    pending = null;
  }

  function openMenu(button) {
    var plural = button.getAttribute('data-plural') || '';
    var namespace = button.getAttribute('data-namespace') || '';
    var name = button.getAttribute('data-name') || '';
    var node = button.getAttribute('data-node') || '';
    var verbs = ['delete', 'restart'];
    if (plural === 'pods' && node) verbs.push('drain');
    menu.textContent = '';
    verbs.forEach(function (verb) {
      var item = document.createElement('button');
      item.type = 'button';
      item.className = 'row-menu-item';
      item.setAttribute('role', 'menuitem');
      item.setAttribute('data-verb', verb);
      item.textContent = verb.charAt(0).toUpperCase() + verb.slice(1);
      item.addEventListener('click', function (event) {
        event.stopPropagation();
        ask(verb, plural, namespace, name, node);
      });
      menu.appendChild(item);
    });
    var rect = button.getBoundingClientRect();
    menu.style.top = (window.scrollY + rect.bottom + 4) + 'px';
    menu.style.left = (window.scrollX + rect.right - 160) + 'px';
    menu.hidden = false;
    picker = button;
    button.setAttribute('aria-expanded', 'true');
  }

  function ask(verb, plural, namespace, name, node) {
    closeMenu();
    var target = verb === 'drain' ? 'node ' + node : plural.slice(0, -1) + ' ' + name;
    title.textContent = verb.charAt(0).toUpperCase() + verb.slice(1) + ' ' + target;
    body.textContent = verb === 'drain'
      ? 'The node is cordoned and its pods are evicted; pods a controller owns are rescheduled elsewhere.'
      : 'The apiserver is asked to ' + verb + ' ' + target + '. This is applied immediately.';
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
    scrim.hidden = false;
  }

  document.addEventListener('click', function (event) {
    var button = event.target.closest ? event.target.closest('[data-row-kebab]') : null;
    if (button) {
      event.preventDefault();
      event.stopPropagation();
      openMenu(button);
      return;
    }
    if (!menu.hidden && !menu.contains(event.target)) closeMenu();
  });

  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    if (!scrim.hidden) closeDialog();
    else closeMenu();
  });

  window.addEventListener('scroll', closeMenu, { passive: true });

  cancel.addEventListener('click', closeDialog);
  scrim.addEventListener('click', function (event) {
    if (event.target === scrim) closeDialog();
  });

  ok.addEventListener('click', function () {
    if (!pending) return;
    ok.disabled = true;
    fetch('/api/actions', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(pending)
    })
      .then(function (response) {
        return response.json().then(function (data) {
          return { status: response.status, data: data };
        });
      })
      .then(function (result) {
        if (result.data && result.data.ok) {
          window.location.reload();
          return;
        }
        var reason = (result.data && (result.data.error || result.data.message)) || ('HTTP ' + result.status);
        body.textContent = reason;
        ok.disabled = false;
      })
      .catch(function (error) {
        body.textContent = String(error && error.message ? error.message : error);
        ok.disabled = false;
      });
  });
})();
</script>"#
        .to_string()
}
