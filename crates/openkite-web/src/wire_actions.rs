//! Client wiring for the row action menu, bulk bar, create button and dialogs.
//!
//! The script is delegated from `document`, so it works before and after wasm hydration.
//! Every node is resolved from the clicked element's own tree at event time. Actions use
//! the same `POST /api/actions` contract as the server: destructive requests carry the
//! object name in `typed` (the server's `Option<String>` confirmation field), never a
//! boolean.

/// Script that opens the per-kind row menu, create dialog and confirm/input dialogs.
pub fn actions_script() -> String {
    r##"<script id="openkite-actions">
(function () {
  var LIVE_ROOT = '#ok-shell-root';
  var ICONS = {logs:'logs', shell:'terminal', forward:'arrow', scale:'scale', restart:'refresh', trigger:'sync', cordon:'close', drain:'arrow', edit:'pencil', delete:'trash'};
  var LABELS = {logs:'Logs', shell:'Shell', forward:'Port forward', scale:'Scale', restart:'Restart', trigger:'Trigger now', cordon:'Cordon', drain:'Drain', edit:'Edit YAML', delete:'Delete'};
  var CATALOG = {
    pods:['logs','shell','forward','edit','delete'],
    deployments:['logs','scale','restart','edit','delete'],
    statefulsets:['logs','scale','restart','edit','delete'],
    daemonsets:['logs','restart','edit','delete'],
    replicasets:['logs','edit','delete'],
    jobs:['logs','edit','delete'],
    cronjobs:['trigger','edit','delete'],
    services:['forward','edit','delete'],
    nodes:['cordon','drain','edit'],
    events:[]
  };
  var ONE = {pods:'pod', deployments:'deployment', statefulsets:'statefulset', daemonsets:'daemonset', replicasets:'replicaset', jobs:'job', cronjobs:'cronjob', services:'service', nodes:'node', events:'event', namespaces:'namespace', configmaps:'configmap', secrets:'secret', pvcs:'persistentvolumeclaim', pvs:'persistentvolume', storageclasses:'storageclass', serviceaccounts:'serviceaccount', roles:'role', clusterroles:'clusterrole', rolebindings:'rolebinding', crds:'customresourcedefinition'};

  function rootOf(node) {
    return (node && node.closest(LIVE_ROOT)) || document;
  }
  function part(node, selector) {
    return rootOf(node).querySelector(selector);
  }
  function esc(value) {
    return String(value == null ? '' : value).replace(/[&<>"']/g, function (c) {
      return {'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c];
    });
  }
  function oneOf(plural) { return ONE[plural] || String(plural || 'resource').replace(/s$/, ''); }
  function pluralOf(node) { return node.getAttribute('data-plural') || ''; }
  function catalog(plural) {
    if (Object.prototype.hasOwnProperty.call(CATALOG, plural)) return CATALOG[plural];
    return ['edit', 'delete'];
  }
  function icon(verb) {
    return '<svg class="icon"><use href="#i-' + (ICONS[verb] || 'kebab') + '"></use></svg>';
  }

  var opener = null;
  var picker = null;
  var dialog = null; // {opener, onOk} for the shared modal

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
    dialog = null;
    opener = null;
    if (!scrim) return;
    scrim.hidden = true;
    var ok = scrim.querySelector('#dlgOk');
    if (ok) {
      ok.disabled = false;
      ok.className = 'btn btn-primary';
      ok.textContent = 'Confirm';
    }
    if (restoreFocus && trigger) trigger.focus();
  }

  function openDialog(button, options) {
    closeMenu(false);
    var scrim = part(button, '#dlgScrim');
    if (!scrim) return;
    var title = scrim.querySelector('#dlgTitle');
    var body = scrim.querySelector('#dlgBody');
    var ok = scrim.querySelector('#dlgOk');
    var cancel = scrim.querySelector('#dlgCancel');
    if (title) title.textContent = options.title || '';
    if (body) body.innerHTML = options.html || '';
    if (ok) {
      ok.textContent = options.ok || 'Confirm';
      ok.className = options.danger ? 'btn btn-danger' : 'btn btn-primary';
      ok.disabled = false;
    }
    opener = button;
    dialog = {opener: button, onOk: options.onOk || function () {}};
    scrim.hidden = false;
    var focus = cancel || ok;
    if (focus) focus.focus();
  }

  function payloadFor(button, verb, extra) {
    var plural = pluralOf(button);
    var name = button.getAttribute('data-name') || '';
    var body = {
      group: '',
      version: '',
      plural: plural,
      namespace: button.getAttribute('data-namespace') || null,
      name: verb === 'drain' ? (button.getAttribute('data-node') || '') : name,
      verb: verb,
      typed: verb === 'delete' ? name : null,
      replicas: null,
      propagation: null
    };
    if (extra) for (var k in extra) body[k] = extra[k];
    return body;
  }

  function postBodies(bodies, index, scrim) {
    var ok = scrim && scrim.querySelector('#dlgOk');
    var body = scrim && scrim.querySelector('#dlgBody');
    if (!scrim) return;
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
            postBodies(bodies, index + 1, scrim);
          } else {
            window.location.reload();
          }
          return;
        }
        var reason = (result.data && (result.data.error || result.data.message)) || ('HTTP ' + result.status);
        if (body) {
          var note = document.createElement('p');
          note.setAttribute('role', 'alert');
          note.className = 'action-error';
          note.textContent = reason;
          body.appendChild(note);
        }
        if (ok) ok.disabled = false;
      })
      .catch(function (error) {
        if (body) {
          var note = document.createElement('p');
          note.setAttribute('role', 'alert');
          note.className = 'action-error';
          note.textContent = String(error && error.message ? error.message : error);
          body.appendChild(note);
        }
        if (ok) ok.disabled = false;
      });
  }

  function postAction(body, button) {
    fetch('/api/actions', {
      method: 'POST',
      headers: {'content-type': 'application/json'},
      body: JSON.stringify(body)
    })
      .then(function (response) {
        return response.json().then(function (data) { return {status: response.status, data: data}; });
      })
      .then(function (result) {
        if (result.data && result.data.ok) window.location.reload();
        else showError(button, (result.data && (result.data.error || result.data.message)) || ('HTTP ' + result.status));
      })
      .catch(function (error) { showError(button, String(error && error.message ? error.message : error)); });
  }

  function showError(button, message) {
    openDialog(button, {
      title: 'Action failed',
      html: '<p role="alert">' + esc(message) + '</p>',
      ok: 'Close',
      onOk: function () { closeDialog(true); }
    });
  }

  function openMenu(button) {
    var menu = part(button, '#rowMenu');
    if (!menu) return;
    if (picker === button) { closeMenu(true); return; }
    closeMenu(false);
    var verbs = catalog(pluralOf(button));
    menu.textContent = '';
    verbs.forEach(function (verb) {
      var item = document.createElement('button');
      item.type = 'button';
      item.className = verb === 'delete' ? 'rm-item danger' : 'rm-item';
      item.setAttribute('role', 'menuitem');
      item.setAttribute('data-row-verb', verb);
      item.innerHTML = icon(verb) + LABELS[verb];
      menu.appendChild(item);
    });
    if (!verbs.length) return;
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

  function openDock(verb, button) {
    var plural = pluralOf(button);
    if (verb === 'logs' && plural !== 'pods') {
      closeMenu(false);
      var workload = button.getAttribute('data-name') || '';
      fetch('/api/workload-pod', {
        method: 'POST',
        headers: {'content-type': 'application/json'},
        body: JSON.stringify({
          plural: plural,
          namespace: button.getAttribute('data-namespace') || null,
          name: workload
        })
      })
        .then(function (response) {
          return response.json().then(function (data) { return {status: response.status, data: data}; });
        })
        .then(function (result) {
          if (result.data && result.data.ok && result.data.pod) {
            var base = window.location.pathname.replace(/\/[^/]*$/, '/pods');
            window.location.href = base + '?select=' + encodeURIComponent(result.data.namespace + '/' + result.data.pod) + '&logs=1';
          } else {
            showError(button, (result.data && (result.data.error || result.data.message)) || ('HTTP ' + result.status));
          }
        })
        .catch(function (error) { showError(button, String(error && error.message ? error.message : error)); });
      return;
    }
    var root = rootOf(button);
    var row = button.closest('tr[data-id]');
    if (row && root.querySelector) row.click();
    window.setTimeout(function () {
      var target = root.querySelector('#inspector [data-act="' + verb + '"]');
      if (!target) target = root.querySelector('[data-panel-actions] [data-act="' + verb + '"]');
      if (target) {
        target.click();
      } else {
        showError(button, 'This row has no open inspector action for ' + verb + '.');
      }
    }, 120);
  }

  function askScale(button) {
    var name = button.getAttribute('data-name') || '';
    openDialog(button, {
      title: 'Scale ' + name,
      html: '<label class="field"><span>Replicas</span><input type="number" id="scaleInput" min="0" max="50" value="1"></label>',
      ok: 'Scale',
      onOk: function (scrim) {
        var input = scrim.querySelector('#scaleInput');
        var replicas = Number(input && input.value);
        if (!Number.isFinite(replicas) || replicas < 0) {
          var body = scrim.querySelector('#dlgBody');
          if (body) body.innerHTML = '<p role="alert">Replicas must be zero or more.</p>';
          return;
        }
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies([payloadFor(button, 'scale', {replicas: Math.floor(replicas)})], 0, scrim);
      }
    });
  }

  function askForward(button) {
    var name = button.getAttribute('data-name') || '';
    var ns = button.getAttribute('data-namespace') || '';
    openDialog(button, {
      title: 'Port forward ' + name,
      html: '<label class="field"><span>Local port</span><input type="number" id="fwdPort" min="1" max="65535" value="8080"></label>' +
        '<p>Traffic to <span class="mono">localhost</span> is tunnelled to <span class="mono">' + esc(ns ? ns + '/' + name : name) + '</span>.</p>',
      ok: 'Copy kubectl command',
      onOk: function (scrim) {
        var input = scrim.querySelector('#fwdPort');
        var port = Number(input && input.value) || 8080;
        if (port < 1 || port > 65535) port = 8080;
        var cmd = 'kubectl port-forward ' + (ns ? '-n ' + ns + ' ' : '') + oneOf(pluralOf(button)) + '/' + name + ' ' + port + ':80';
        var body = scrim.querySelector('#dlgBody');
        if (body) body.innerHTML = '<p>The console does not proxy port-forward streams. Run this in a terminal:</p><pre class="mono" id="fwdCommand">' + esc(cmd) + '</pre>';
        var ok = scrim.querySelector('#dlgOk');
        if (ok) { ok.textContent = 'Close'; ok.className = 'btn btn-primary'; }
        if (dialog) dialog.onOk = function () { closeDialog(true); };
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(cmd).then(function () {
            if (body) body.insertAdjacentHTML('beforeend', '<p role="status">Copied to clipboard.</p>');
          }, function () { /* the command stays visible and selectable */ });
        }
      }
    });
  }

  function askEdit(button) {
    var plural = pluralOf(button);
    var name = button.getAttribute('data-name') || '';
    fetch('/api/detail', {
      method: 'POST',
      headers: {'content-type': 'application/json'},
      body: JSON.stringify({group: '', kind: plural, namespace: button.getAttribute('data-namespace') || null, name: name, range: '1h'})
    })
      .then(function (response) { return response.json(); })
      .then(function (reply) {
        if (!reply || !reply.ok || !reply.detail) {
          showError(button, (reply && reply.error) || 'The manifest could not be loaded.');
          return;
        }
        var yaml = reply.detail.yaml || '';
        openDialog(button, {
          title: 'Edit ' + oneOf(plural) + ' ' + name,
          html: '<label class="field"><span>Manifest (YAML)</span><textarea id="editYaml" spellcheck="false" style="min-height:240px;width:100%;font-family:var(--font-mono);font-size:12px">' + esc(yaml) + '</textarea></label>',
          ok: 'Apply changes',
          onOk: function (scrim) {
            var input = scrim.querySelector('#editYaml');
            var ok = scrim.querySelector('#dlgOk');
            if (ok) ok.disabled = true;
            postBodies([payloadFor(button, 'edit', {yaml: input ? input.value : ''})], 0, scrim);
          }
        });
      })
      .catch(function (error) { showError(button, String(error && error.message ? error.message : error)); });
  }

  function askDelete(button) {
    var plural = pluralOf(button);
    var name = button.getAttribute('data-name') || '';
    var ns = button.getAttribute('data-namespace') || '';
    openDialog(button, {
      title: 'Delete ' + oneOf(plural) + '?',
      html: '<p><span class="mono">' + esc(name) + '</span> will be removed from <span class="mono">' + esc(ns || 'the cluster') + '</span>. This can’t be undone.</p>',
      ok: 'Delete',
      danger: true,
      onOk: function (scrim) {
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies([payloadFor(button, 'delete')], 0, scrim);
      }
    });
  }

  function askRestart(button) {
    var name = button.getAttribute('data-name') || '';
    var plural = pluralOf(button);
    var ns = button.getAttribute('data-namespace') || '';
    openDialog(button, {
      title: 'Restart ' + oneOf(plural) + ' ' + name + '?',
      html: '<p>A rolling restart is requested for <span class="mono">' + esc(name) + '</span>' + (ns ? ' in <span class="mono">' + esc(ns) + '</span>' : '') + '.</p>',
      ok: 'Restart',
      onOk: function (scrim) {
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies([payloadFor(button, 'restart')], 0, scrim);
      }
    });
  }

  function askDrain(button) {
    var node = button.getAttribute('data-node') || '';
    openDialog(button, {
      title: 'Drain node ' + node + '?',
      html: '<p>The node is cordoned and its pods are evicted. Pods a controller owns are rescheduled elsewhere.</p>',
      ok: 'Drain',
      danger: true,
      onOk: function (scrim) {
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies([payloadFor(button, 'drain')], 0, scrim);
      }
    });
  }

  function askTrigger(button) {
    var name = button.getAttribute('data-name') || '';
    openDialog(button, {
      title: 'Trigger ' + name + ' now?',
      html: '<p>Create a one-off Job from <span class="mono">' + esc(name) + '</span>’s job template.</p>',
      ok: 'Trigger now',
      onOk: function (scrim) {
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies([payloadFor(button, 'trigger')], 0, scrim);
      }
    });
  }

  function ask(verb, button) {
    closeMenu(false);
    if (verb === 'delete') return askDelete(button);
    if (verb === 'edit') return askEdit(button);
    if (verb === 'scale') return askScale(button);
    if (verb === 'forward') return askForward(button);
    if (verb === 'restart') return askRestart(button);
    if (verb === 'drain') return askDrain(button);
    if (verb === 'trigger') return askTrigger(button);
    if (verb === 'logs' || verb === 'shell') return openDock(verb, button);
    if (verb === 'cordon') {
      var disabled = /SchedulingDisabled/.test(button.getAttribute('data-row-status') || '');
      return postAction(payloadFor(button, 'cordon', {unschedulable: !disabled}), button);
    }
    showError(button, 'The action "' + verb + '" is not supported on this list.');
  }

  function askBulk(button) {
    var root = rootOf(button);
    var rows = root.querySelectorAll ? root.querySelectorAll('tr[data-id]') : [];
    var bodies = [];
    for (var i = 0; i < rows.length; i++) {
      var check = rows[i].querySelector('.row-check');
      var kebab = rows[i].querySelector('[data-row-kebab]');
      if (!check || !check.checked || !kebab) continue;
      bodies.push(payloadFor(kebab, 'delete'));
    }
    if (!bodies.length) return;
    var listed = [];
    var namespaces = [];
    for (var i = 0; i < bodies.length; i++) {
      var body = bodies[i];
      if (body.namespace && namespaces.indexOf(body.namespace) < 0) namespaces.push(body.namespace);
      if (i < 3) {
        var label = body.namespace ? body.namespace + '/' + body.name : body.name;
        listed.push('<span class="mono">' + esc(label) + '</span>');
      }
    }
    var more = bodies.length > 3 ? ' and ' + (bodies.length - 3) + ' more' : '';
    var where = namespaces.length === 0
      ? 'from <span class="mono">the cluster</span>'
      : namespaces.length === 1
        ? 'from <span class="mono">' + esc(namespaces[0]) + '</span>'
        : 'from their namespaces';
    openDialog(button, {
      title: 'Delete ' + bodies.length + ' resource' + (bodies.length === 1 ? '' : 's') + '?',
      html: '<p>' + listed.join(', ') + more + ' will be removed ' + where + '. This can’t be undone.</p>',
      ok: 'Delete',
      danger: true,
      onOk: function (activeScrim) {
        var ok = activeScrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        postBodies(bodies, 0, activeScrim);
      }
    });
  }

  function askCreate(button) {
    var plural = pluralOf(button) || button.getAttribute('data-create-plural') || '';
    var one = button.getAttribute('data-create-one') || oneOf(plural);
    var namespaced = button.getAttribute('data-create-plural') &&
      button.getAttribute('data-create-namespaced') === 'true';
    var defaultImage = button.getAttribute('data-create-image') || '';
    var defaultReplicas = button.getAttribute('data-create-replicas') || '';
    var namespaces = [];
    var rows = rootOf(button).querySelectorAll('tr[data-id][data-namespace]');
    for (var i = 0; i < rows.length; i++) {
      var ns = rows[i].getAttribute('data-namespace') || '';
      if (ns && namespaces.indexOf(ns) < 0) namespaces.push(ns);
    }
    if (!namespaces.length) namespaces.push('default');
    namespaces.sort();
    var html = '<label class="field"><span>Name</span><input type="text" id="newName" placeholder="my-' + esc(one.toLowerCase()) + '" autocomplete="off" spellcheck="false"></label>';
    if (defaultImage) {
      html += '<label class="field"><span>Image</span><input type="text" id="newImage" value="' + esc(defaultImage) + '" required autocomplete="off" spellcheck="false"></label>';
    }
    if (defaultReplicas) {
      html += '<label class="field"><span>Replicas</span><input type="number" id="newReplicas" value="' + esc(defaultReplicas) + '" min="1" step="1" required></label>';
    }
    if (namespaced) {
      html += '<label class="field"><span>Namespace</span><select id="newNs">' +
        namespaces.map(function (ns) { return '<option>' + esc(ns) + '</option>'; }).join('') + '</select></label>';
    }
    openDialog(button, {
      title: 'Create ' + one,
      html: html,
      ok: 'Create',
      onOk: function (scrim) {
        var input = scrim.querySelector('#newName');
        var name = input ? String(input.value || '').trim() : '';
        var bodyEl = scrim.querySelector('#dlgBody');
        if (!name) {
          if (bodyEl) bodyEl.insertAdjacentHTML('beforeend', '<p role="alert">A name is required.</p>');
          if (input) input.focus();
          return;
        }
        var image = '';
        if (defaultImage) {
          var imageInput = scrim.querySelector('#newImage');
          image = imageInput ? String(imageInput.value || '').trim() : '';
          if (!image) {
            if (bodyEl) bodyEl.insertAdjacentHTML('beforeend', '<p role="alert">An image is required.</p>');
            if (imageInput) imageInput.focus();
            return;
          }
        }
        var replicas = null;
        if (defaultReplicas) {
          var replicasInput = scrim.querySelector('#newReplicas');
          var rawReplicas = replicasInput ? String(replicasInput.value || '').trim() : '';
          var parsedReplicas = /^\d+$/.test(rawReplicas) ? Number(rawReplicas) : NaN;
          if (!(parsedReplicas >= 1 && parsedReplicas <= 4294967295)) {
            if (bodyEl) bodyEl.insertAdjacentHTML('beforeend', '<p role="alert">Replicas must be a positive integer.</p>');
            if (replicasInput) replicasInput.focus();
            return;
          }
          replicas = parsedReplicas;
        }
        var nsInput = scrim.querySelector('#newNs');
        var namespace = namespaced && nsInput ? nsInput.value : null;
        if (bodyEl) bodyEl.insertAdjacentHTML('beforeend', '<p role="status">Creating ' + esc(one) + '…</p>');
        var ok = scrim.querySelector('#dlgOk');
        if (ok) ok.disabled = true;
        var body = {
          group: '', version: '', plural: plural, namespace: namespace, name: name,
          verb: 'create', typed: null, replicas: null, propagation: null
        };
        if (defaultImage) body.image = image;
        if (defaultReplicas) body.replicas = replicas;
        postBodies([body], 0, scrim);
      }
    });
    var input = part(button, '#newName');
    if (input) input.focus();
  }

  document.addEventListener('click', function (event) {
    var create = event.target.closest('#createBtn, [data-create-kind]');
    if (create) {
      event.preventDefault();
      event.stopPropagation();
      askCreate(create);
      return;
    }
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
    if (event.target.closest('#dlgOk')) {
      if (!dialog) return;
      event.preventDefault();
      var current = dialog;
      var scrim = part(current.opener, '#dlgScrim');
      if (scrim) current.onOk(scrim);
      return;
    }
    if (event.target.closest('#dlgCancel')) {
      event.preventDefault();
      closeDialog(true);
      return;
    }
    var scrim = event.target.closest('#dlgScrim');
    if (scrim && event.target === scrim) {
      closeDialog(true);
      return;
    }
    if (picker) {
      var menu = part(picker, '#rowMenu');
      if (!menu || !menu.contains(event.target)) closeMenu(false);
    }
  });

  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    if (dialog) closeDialog(true);
    else closeMenu(true);
  });

  window.addEventListener('scroll', function () { closeMenu(false); }, {passive: true});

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
        assert!(script.contains("event.target.closest('#createBtn, [data-create-kind]')"));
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

    #[test]
    fn delete_payload_uses_the_server_confirmation_field_not_a_boolean() {
        let script = actions_script();
        assert!(script.contains("typed: verb === 'delete' ? name : null"));
        assert!(script.contains("payloadFor(kebab, 'delete')"));
        assert!(!script.contains("typed: false"));
        assert!(!script.contains("typed:false"));
        assert!(
            script.contains("ok.className = options.danger ? 'btn btn-danger' : 'btn btn-primary'")
        );
        assert!(script.contains("ok: 'Delete'"));
        assert!(script.contains("This can’t be undone."));
    }

    #[test]
    fn workload_logs_open_the_first_pod_with_the_logs_landing() {
        let script = actions_script();
        assert!(script.contains("'/api/workload-pod'"));
        assert!(script.contains("plural !== 'pods'"));
        assert!(script.contains("'/pods'"));
        assert!(script.contains("'&logs=1'"));
        assert!(script.contains("plural: plural"));
    }

    #[test]
    fn row_menu_is_per_kind_and_never_offers_pod_drain_or_event_actions() {
        let script = actions_script();
        assert!(script.contains("pods:['logs','shell','forward','edit','delete']"));
        assert!(script.contains("deployments:['logs','scale','restart','edit','delete']"));
        assert!(script.contains("daemonsets:['logs','restart','edit','delete']"));
        assert!(script.contains("nodes:['cordon','drain','edit']"));
        assert!(script.contains("events:[]"));
        assert!(!script.contains("verbs.push('drain')"));
        assert!(!script.contains("['delete', 'restart']"));
        assert!(script.contains("var verbs = catalog(pluralOf(button))"));
    }

    #[test]
    fn create_dialog_posts_a_real_create_request() {
        let script = actions_script();
        assert!(script.contains("verb: 'create'"));
        assert!(script.contains("group: '', version: '', plural: plural"));
        assert!(script.contains("'#newName'"));
        assert!(script.contains("'#newNs'"));
        assert!(script.contains("data-create-namespaced"));
    }

    #[test]
    fn create_dialog_reads_override_attributes_and_posts_them_when_present() {
        let script = actions_script();
        assert!(script.contains("button.getAttribute('data-create-image') || ''"));
        assert!(script.contains("button.getAttribute('data-create-replicas') || ''"));
        assert!(script.contains("'#newImage'"));
        assert!(script.contains("'#newReplicas'"));
        assert!(script.contains("min=\"1\" step=\"1\""));
        assert!(script.contains("if (defaultImage) body.image = image;"));
        assert!(script.contains("if (defaultReplicas) body.replicas = replicas;"));
        assert!(script.contains("Replicas must be a positive integer."));
        assert!(script.contains("An image is required."));
    }
}
