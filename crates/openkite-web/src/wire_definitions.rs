//! Inline script for the Definitions page: star toggles, instance drill-down popup and
//! the sidebar filter (starred CRDs plus the drilled CRD).

/// `<script>` that wires the Definitions page.
pub fn definitions_script() -> String {
    r#"
<script id="openkite-definitions">
(function () {
  var POPUP_ID = 'definitions-popup';
  var stars = new Set();
  var current = { crd: null, api: null, instances: null };
  var seq = 0;
  var observer = null;

  var LIVE_ROOT = '#ok-shell-root';
  function rootOf(node) { return (node && node.closest(LIVE_ROOT)) || document; }
  function qsa(sel) { return [].slice.call(document.querySelectorAll(sel)); }
  function isDefinitions() { return !!rootOf(null).querySelector('#definitions-table'); }
  function existingPopup(node) { return rootOf(node).querySelector('#' + POPUP_ID); }

  function sidebarSections() {
    return qsa('.nav-section[data-nav-group="Definitions"]');
  }

  function sidebarNames() {
    var names = [];
    stars.forEach(function (name) { names.push(name); });
    if (current.crd && names.indexOf(current.crd) < 0) names.push(current.crd);
    names.sort();
    return names;
  }

  function navIcon() {
    var svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('class', 'icon');
    var use = document.createElementNS('http://www.w3.org/2000/svg', 'use');
    use.setAttribute('href', '#i-projects');
    svg.appendChild(use);
    return svg;
  }

  function updateSidebar() {
    if (observer) observer.disconnect();
    var names = sidebarNames();
    sidebarSections().forEach(function (section) {
      var container = section.querySelector('.nav-items, .nav-cards');
      if (!container) return;
      var cards = container.classList.contains('nav-cards');
      var existing = [].slice.call(container.querySelectorAll('[data-crd-nav]'));
      var have = existing.map(function (node) { return node.getAttribute('data-crd-nav'); });
      if (have.join('\u0000') !== names.join('\u0000')) {
        existing.forEach(function (node) { node.remove(); });
        names.forEach(function (name) {
          var link = document.createElement('a');
          link.className = (cards ? 'nav-card' : 'nav-item') + (name === current.crd ? ' active' : '');
          link.href = '/custom-resources/crds?open=' + encodeURIComponent(name);
          link.setAttribute('data-crd-nav', name);
          link.setAttribute('data-swap-kind', '');
          link.setAttribute('data-swap-label', name);
          if (cards) link.setAttribute('data-nav-card', 'true');
          if (name === current.crd) link.setAttribute('aria-current', 'page');
          link.appendChild(navIcon());
          var label = document.createElement('span');
          if (cards) label.className = 'nc-l';
          label.textContent = name;
          link.appendChild(label);
          container.appendChild(link);
        });
      }
      [].slice.call(container.querySelectorAll('[data-crd-nav]')).forEach(function (link) {
        var active = link.getAttribute('data-crd-nav') === current.crd;
        var next = (cards ? 'nav-card' : 'nav-item') + (active ? ' active' : '');
        if (link.className !== next) link.className = next;
        if (active && link.getAttribute('aria-current') !== 'page') link.setAttribute('aria-current', 'page');
        if (!active && link.hasAttribute('aria-current')) link.removeAttribute('aria-current');
      });
    });
    if (observer) observe();
  }

  function applyStarButtons() {
    qsa('.star-toggle[data-star]').forEach(function (button) {
      var name = button.getAttribute('data-star');
      var on = stars.has(name);
      var pressed = on ? 'true' : 'false';
      if (button.getAttribute('aria-pressed') !== pressed) {
        button.setAttribute('aria-pressed', pressed);
        button.classList.toggle('on', on);
        var glyph = button.querySelector('.star-glyph');
        if (glyph) glyph.textContent = on ? '★' : '☆';
        var label = (on ? 'Unstar ' : 'Star ') + name;
        button.setAttribute('aria-label', label);
        button.title = label;
      }
    });
  }

  function fetchStars() {
    return fetch('/api/stars', { credentials: 'same-origin', headers: { 'Accept': 'application/json' } })
      .then(function (response) { return response.json(); })
      .then(function (data) {
        if (data && data.ok && Array.isArray(data.stars)) {
          stars = new Set(data.stars);
          applyStarButtons();
          updateSidebar();
        }
      })
      .catch(function () {});
  }

  function toggleStar(name, button) {
    if (!name || button.disabled) return;
    button.disabled = true;
    var want = !stars.has(name);
    fetch('/api/stars', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
      body: JSON.stringify({ name: name, starred: want })
    })
      .then(function (response) { return response.json(); })
      .then(function (data) {
        if (data && data.ok && Array.isArray(data.stars)) {
          stars = new Set(data.stars);
        }
        button.disabled = false;
        applyStarButtons();
        updateSidebar();
      })
      .catch(function () { button.disabled = false; });
  }

  function popup() {
    var node = existingPopup(null);
    if (node) return node;
    node = document.createElement('aside');
    node.id = POPUP_ID;
    node.className = 'def-popup';
    node.hidden = true;
    node.setAttribute('aria-label', 'Custom resource instances');
    var head = document.createElement('div');
    head.className = 'def-popup-head';
    var back = document.createElement('button');
    back.type = 'button';
    back.className = 'def-back';
    back.setAttribute('aria-label', 'Back to instances');
    back.hidden = true;
    back.textContent = '←';
    var title = document.createElement('div');
    title.className = 'def-popup-title';
    var strong = document.createElement('b');
    strong.className = 'def-title';
    var sub = document.createElement('small');
    sub.className = 'def-sub';
    title.appendChild(strong);
    title.appendChild(sub);
    var close = document.createElement('button');
    close.type = 'button';
    close.className = 'def-close';
    close.setAttribute('aria-label', 'Close');
    close.textContent = '×';
    head.appendChild(back);
    head.appendChild(title);
    head.appendChild(close);
    var body = document.createElement('div');
    body.className = 'def-popup-body';
    node.appendChild(head);
    node.appendChild(body);
    document.body.appendChild(node);
    back.addEventListener('click', function (event) { event.stopPropagation(); backToInstances(); });
    close.addEventListener('click', function (event) { event.stopPropagation(); closePopup(); });
    return node;
  }

  function setHead(title, sub, showBack) {
    var node = popup();
    node.querySelector('.def-title').textContent = title;
    node.querySelector('.def-sub').textContent = sub;
    var back = node.querySelector('.def-back');
    if (back.hidden !== !showBack) back.hidden = !showBack;
  }

  function body() { return popup().querySelector('.def-popup-body'); }

  function terminalNote(text) {
    var p = document.createElement('p');
    p.className = 'def-note';
    p.textContent = text;
    return p;
  }

  function showPopup() {
    var node = popup();
    if (node.hidden) node.hidden = false;
  }

  function closePopup() {
    var node = popup();
    node.hidden = true;
    current = { crd: null, api: null, instances: null };
    updateSidebar();
    if (window.history && window.history.replaceState) {
      window.history.replaceState(null, '', window.location.pathname);
    }
  }

  function renderInstances() {
    var node = popup();
    showPopup();
    var api = current.api || {};
    setHead(current.crd, (current.instances || []).length + ' instances', false);
    var container = body();
    container.textContent = '';
    var instances = current.instances || [];
    if (!instances.length) {
      container.appendChild(terminalNote('No instances found.'));
      return;
    }
    var list = document.createElement('div');
    list.className = 'def-instance-list';
    instances.forEach(function (instance) {
      var button = document.createElement('button');
      button.type = 'button';
      button.className = 'def-instance';
      button.setAttribute('data-instance-name', instance.name);
      if (instance.namespace) button.setAttribute('data-instance-namespace', instance.namespace);
      var label = instance.namespace ? instance.namespace + '/' + instance.name : instance.name;
      button.textContent = label;
      list.appendChild(button);
    });
    container.appendChild(list);
  }

  function backToInstances() {
    if (!current.api) return;
    current.drilled = null;
    renderInstances();
  }

  function openCrd(name) {
    if (!name) return;
    current = { crd: name, api: null, instances: null };
    updateSidebar();
    showPopup();
    setHead(name, 'Loading instances…', false);
    body().textContent = 'Loading…';
    var mine = ++seq;
    fetch('/api/crd-instances', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
      body: JSON.stringify({ name: name })
    })
      .then(function (response) { return response.json(); })
      .then(function (data) {
        if (mine !== seq) return;
        if (!data || !data.ok) {
          setHead(name, 'Unavailable', false);
          body().textContent = '';
          body().appendChild(terminalNote((data && data.error) || 'Could not read this definition.'));
          return;
        }
        current.api = data.api;
        current.instances = data.instances || [];
        renderInstances();
      })
      .catch(function () {
        if (mine !== seq) return;
        setHead(name, 'Unavailable', false);
        body().textContent = '';
        body().appendChild(terminalNote('Could not reach the server.'));
      });
  }

  function detailSection(title, text, mono) {
    var section = document.createElement('div');
    section.className = 'def-detail-section';
    var heading = document.createElement('div');
    heading.className = 'insp-eyebrow';
    heading.textContent = title;
    section.appendChild(heading);
    var content = document.createElement(mono ? 'pre' : 'p');
    content.textContent = text;
    section.appendChild(content);
    return section;
  }

  function openInstance(namespace, name) {
    var api = current.api;
    if (!api) return;
    var sub = api.kind + (namespace ? ' · ' + namespace : '');
    setHead(name, sub, true);
    body().textContent = 'Loading…';
    var mine = ++seq;
    fetch('/api/detail', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'Accept': 'application/json' },
      body: JSON.stringify({
        group: api.group,
        kind: api.plural,
        namespace: namespace || null,
        name: name,
        range: '1h'
      })
    })
      .then(function (response) { return response.json(); })
      .then(function (data) {
        if (mine !== seq) return;
        var container = body();
        container.textContent = '';
        if (!data || !data.ok || !data.detail) {
          container.appendChild(terminalNote((data && data.error) || 'Could not read this object.'));
          return;
        }
        var detail = data.detail;
        if (detail.note) container.appendChild(terminalNote(detail.note));
        if (detail.yaml) container.appendChild(detailSection('Manifest', detail.yaml, true));
        if (detail.events && detail.events.length) {
          var text = detail.events.map(function (event) {
            return (event.reason || event.kind || '') + ' · ' + (event.message || '');
          }).join('\n');
          container.appendChild(detailSection('Events', text, false));
        }
        if (detail.containers && detail.containers.length) {
          var names = detail.containers.map(function (container) { return container.name; }).join(', ');
          container.appendChild(detailSection('Containers', names, false));
        }
      })
      .catch(function () {
        if (mine !== seq) return;
        body().textContent = '';
        body().appendChild(terminalNote('Could not reach the server.'));
      });
  }

  document.addEventListener('click', function (event) {
    var star = event.target.closest('.star-toggle[data-star]');
    if (star) {
      event.preventDefault();
      event.stopPropagation();
      toggleStar(star.getAttribute('data-star'), star);
      return;
    }
    var nav = event.target.closest('[data-crd-nav]');
    if (nav) {
      var name = nav.getAttribute('data-crd-nav');
      if (isDefinitions()) {
        event.preventDefault();
        openCrd(name);
      }
      return;
    }
    var row = event.target.closest('tr[data-crd]');
    if (row) {
      if (event.target.closest('a, button')) return;
      openCrd(row.getAttribute('data-crd'));
      return;
    }
    var instance = event.target.closest('.def-instance');
    if (instance) {
      event.preventDefault();
      openInstance(
        instance.getAttribute('data-instance-namespace'),
        instance.getAttribute('data-instance-name')
      );
      return;
    }
  });

  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      var node = existingPopup(event.target);
      if (node && !node.hidden) closePopup();
      return;
    }
    if (event.key !== 'Enter' && event.key !== ' ') return;
    var row = event.target.closest && event.target.closest('tr[data-crd]');
    if (row) {
      event.preventDefault();
      openCrd(row.getAttribute('data-crd'));
    }
  });

  function observe() {
    if (!observer) {
      observer = new MutationObserver(function () {
        applyStarButtons();
        updateSidebar();
      });
    }
    observer.observe(document.body, { childList: true, subtree: true });
  }

  function boot() {
    popup();
    applyStarButtons();
    updateSidebar();
    observe();
    fetchStars();
    if (isDefinitions()) {
      var open = new URLSearchParams(window.location.search).get('open');
      if (open) openCrd(open);
    }
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
</script>
"#
    .to_owned()
}
