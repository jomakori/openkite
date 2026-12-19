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

  // YAML_HIGHLIGHT_START
  // Mirrors openkite_ui::manifest_edit::highlight_line token for token so the Manifest
  // pane's pre.yaml gets the same y-k/y-q/y-n/y-b/y-z/y-a/y-c/y-d classes the manifest
  // editor's CSS already styles, instead of a plain unhighlighted text node. The markers
  // around this block let the test module below extract and run the exact same JS in
  // node, rather than re-implementing the tokenizer a second time in Rust.
  var YAML_WORDS = { 'true': 'y-b', 'false': 'y-b', 'yes': 'y-b', 'no': 'y-b', 'on': 'y-b', 'off': 'y-b', 'null': 'y-z', '~': 'y-z' };
  var YAML_BLOCK_SCALARS = ['|', '>', '|-', '>-', '|+', '>+'];

  function escapeHtml(text) {
    return String(text).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  }

  function yamlSplitKey(text) {
    var inSingle = false, inDouble = false;
    for (var i = 0; i < text.length; i++) {
      var ch = text.charAt(i);
      if (ch === "'" && !inDouble) inSingle = !inSingle;
      else if (ch === '"' && !inSingle) inDouble = !inDouble;
      else if (ch === ':' && !inSingle && !inDouble) {
        var after = text.slice(i + 1);
        if (after === '' || after.charAt(0) === ' ') return [text.slice(0, i), after];
      }
    }
    return null;
  }

  function yamlSplitComment(text) {
    var inSingle = false, inDouble = false;
    for (var i = 0; i < text.length; i++) {
      var ch = text.charAt(i);
      if (ch === "'" && !inDouble) inSingle = !inSingle;
      else if (ch === '"' && !inSingle) inDouble = !inDouble;
      else if (ch === '#' && !inSingle && !inDouble && i > 0 && text.charAt(i - 1) === ' ') {
        return [text.slice(0, i), text.slice(i)];
      }
    }
    return [text, ''];
  }

  function yamlLooksNumeric(text) {
    if (text === '') return false;
    if (/^[+-]?(inf|infinity|nan)$/i.test(text)) return true;
    return /^[+-]?(\d+\.\d*|\.\d+|\d+)([eE][+-]?\d+)?$/.test(text);
  }

  function yamlPushValue(segments, text) {
    if (text === '') return;
    var split = yamlSplitComment(text);
    var value = split[0];
    var comment = split[1];
    var trimmed = value.replace(/^\s+/, '');
    if (value === '') {
      segments.push({ cls: '', text: value });
    } else if (trimmed.charAt(0) === '"' || trimmed.charAt(0) === "'") {
      segments.push({ cls: 'y-q', text: value });
    } else if (trimmed.charAt(0) === '&' || trimmed.charAt(0) === '*') {
      var lead = value.length - trimmed.length;
      var rest = trimmed.slice(1);
      var spaceIndex = rest.indexOf(' ');
      var nameEnd = spaceIndex === -1 ? rest.length : spaceIndex + 1;
      var anchorEnd = lead + nameEnd;
      segments.push({ cls: 'y-a', text: value.slice(0, anchorEnd) });
      if (anchorEnd < value.length) segments.push({ cls: '', text: value.slice(anchorEnd) });
    } else if (Object.prototype.hasOwnProperty.call(YAML_WORDS, value.trim())) {
      segments.push({ cls: YAML_WORDS[value.trim()], text: value });
    } else if (yamlLooksNumeric(value.trim())) {
      segments.push({ cls: 'y-n', text: value });
    } else if (YAML_BLOCK_SCALARS.indexOf(value.trim()) !== -1) {
      segments.push({ cls: 'y-d', text: value });
    } else {
      segments.push({ cls: '', text: value });
    }
    if (comment !== '') segments.push({ cls: 'y-c', text: comment });
  }

  function yamlHighlightLine(line) {
    var segments = [];
    var indentMatch = line.match(/^[ \t]*/);
    var indent = indentMatch ? indentMatch[0].length : 0;
    if (indent > 0) segments.push({ cls: '', text: line.slice(0, indent) });
    var body = line.slice(indent);
    if (body === '') return segments;
    if (body.charAt(0) === '#') {
      segments.push({ cls: 'y-c', text: body });
      return segments;
    }
    var bodyNoCr = body.charAt(body.length - 1) === '\r' ? body.slice(0, -1) : body;
    if (bodyNoCr === '---' || bodyNoCr === '...') {
      segments.push({ cls: 'y-d', text: body });
      return segments;
    }
    var rest = body;
    if (rest.slice(0, 2) === '- ') {
      segments.push({ cls: 'y-d', text: '- ' });
      rest = rest.slice(2);
    }
    var keySplit = yamlSplitKey(rest);
    if (keySplit) {
      var key = keySplit[0];
      var afterColon = keySplit[1];
      var keyClass = (key.charAt(0) === '"' || key.charAt(0) === "'") ? 'y-q' : 'y-k';
      segments.push({ cls: keyClass, text: key });
      segments.push({ cls: 'y-d', text: ':' });
      yamlPushValue(segments, afterColon);
    } else {
      yamlPushValue(segments, rest);
    }
    return segments;
  }

  function manifestYamlHtml(text) {
    var lines = String(text).split('\n');
    var html = '';
    for (var i = 0; i < lines.length; i++) {
      if (i > 0) html += '\n';
      var segments = yamlHighlightLine(lines[i]);
      for (var j = 0; j < segments.length; j++) {
        var segment = segments[j];
        var escaped = escapeHtml(segment.text);
        html += segment.cls ? ('<span class="' + segment.cls + '">' + escaped + '</span>') : escaped;
      }
    }
    return html;
  }
  // YAML_HIGHLIGHT_END

  function detailSection(title, text, mono) {
    var section = document.createElement('div');
    section.className = 'def-detail-section';
    var heading = document.createElement('div');
    heading.className = 'insp-eyebrow';
    heading.textContent = title;
    section.appendChild(heading);
    if (mono) {
      var pre = document.createElement('pre');
      pre.className = 'yaml';
      pre.innerHTML = manifestYamlHtml(text);
      section.appendChild(pre);
    } else {
      var content = document.createElement('p');
      content.textContent = text;
      section.appendChild(content);
    }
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    /// Pulls the browser's YAML tokenizer out of the embedded `<script>` by its start/end
    /// markers. Running the exact same JS the page ships (rather than a second, drifting
    /// Rust reimplementation of it) is the only way these tests can fail the moment the
    /// script stops matching `openkite_ui::manifest_edit::highlight_line`.
    fn yaml_highlighter_js() -> String {
        let script = definitions_script();
        let start = script
            .find("// YAML_HIGHLIGHT_START")
            .expect("YAML_HIGHLIGHT_START marker present in the script");
        let end = script
            .find("// YAML_HIGHLIGHT_END")
            .expect("YAML_HIGHLIGHT_END marker present in the script");
        script[start..end].to_owned()
    }

    /// Runs `manifestYamlHtml(text)` through Node on stdin and returns the HTML it produced.
    /// Node is already on PATH wherever the workspace test suite runs (`actions` runners ship
    /// it, and the hydration bundle builds through `wasm-bindgen --target web`), so running
    /// the shipped tokenizer needs no browser or DOM.
    fn render_manifest_html(manifest: &str) -> String {
        let js = yaml_highlighter_js();
        let payload = serde_json::to_string(manifest).expect("manifest string serializes");
        let script = format!("{js}\nprocess.stdout.write(manifestYamlHtml({payload}));");

        let mut child = Command::new("node")
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("node must be on PATH to exercise the embedded tokenizer");
        let mut stdin = child.stdin.take().expect("node stdin is piped");
        stdin
            .write_all(script.as_bytes())
            .expect("write the harness to node");
        drop(stdin);
        let output = child.wait_with_output().expect("collect node output");

        assert!(
            output.status.success(),
            "node failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("node prints UTF-8 HTML")
    }

    fn escape_html_text(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                _ => out.push(ch),
            }
        }
        out
    }

    /// The manifest editor's tokenizer, rendered to the exact HTML shape the popup builds.
    /// Comparing the browser script against this locks the two tokenizers together so a
    /// rule change in one surfaces here instead of leaving the popup drifting.
    fn rust_highlight_html(manifest: &str) -> String {
        let mut html = String::new();
        for segment in openkite_ui::manifest_edit::highlight_verbatim(manifest) {
            let text = escape_html_text(&segment.text);
            if segment.class.is_empty() {
                html.push_str(&text);
            } else {
                html.push_str(&format!("<span class=\"{}\">{text}</span>", segment.class));
            }
        }
        html
    }

    const MANIFEST: &str = "---\napiVersion: v1\nkind: Pod\nmetadata:\n  name: api-7f9c\n  # a comment\nspec:\n  replicas: 3\n  paused: true\n  note: null\n  image: \"<script>v1</script>\"\n  base: &anchor  # keep\n  alias: *anchor  # keep\n";

    #[test]
    fn the_manifest_pane_highlights_keys_values_and_comments() {
        let html = render_manifest_html(MANIFEST);
        assert_eq!(
            html,
            rust_highlight_html(MANIFEST),
            "browser tokenizer must match openkite_ui::manifest_edit::highlight_line"
        );
        assert!(
            html.contains("<span class=\"y-d\">---</span>"),
            "document markers must carry y-d: {html}"
        );
        assert!(
            html.contains("<span class=\"y-k\">kind</span>"),
            "keys must carry y-k: {html}"
        );
        assert!(
            html.contains("<span class=\"y-d\">:</span>"),
            "the key separator must carry y-d: {html}"
        );
        assert!(
            html.contains("</span> v1"),
            "plain scalars must stay uncoloured text: {html}"
        );
        assert!(
            html.contains("<span class=\"y-q\">"),
            "quoted values must carry y-q: {html}"
        );
        assert!(
            html.contains("<span class=\"y-n\"> 3</span>"),
            "numbers must carry y-n: {html}"
        );
        assert!(
            html.contains("<span class=\"y-b\"> true</span>"),
            "booleans must carry y-b: {html}"
        );
        assert!(
            html.contains("<span class=\"y-z\"> null</span>"),
            "null must carry y-z: {html}"
        );
        assert!(
            html.contains("<span class=\"y-a\"> &amp;anchor</span>"),
            "anchors must carry y-a: {html}"
        );
        assert!(
            html.contains("<span class=\"y-a\"> *anchor</span>"),
            "aliases must carry y-a: {html}"
        );
        assert!(
            html.contains("<span class=\"y-c\"># a comment</span>"),
            "comment lines must carry y-c: {html}"
        );
        assert!(
            html.contains("<span class=\"y-c\"># keep</span>"),
            "trailing comments must carry y-c: {html}"
        );
        assert!(
            html.contains("\n  <span class=\"y-k\">name</span>"),
            "indentation and newlines must be preserved: {html}"
        );
    }

    #[test]
    fn special_characters_are_escaped_not_emitted_as_raw_markup() {
        let html = render_manifest_html(MANIFEST);
        assert!(
            !html.contains("<script>v1</script>"),
            "a manifest value must never inject raw markup into the popup: {html}"
        );
        assert!(
            html.contains("&lt;script&gt;v1&lt;/script&gt;"),
            "the angle brackets in a quoted value must be escaped: {html}"
        );
        assert!(
            html.contains("&amp;anchor"),
            "ampersands in anchors must be escaped: {html}"
        );
        // The YAML is highlighted, not a plain text node: a plain-text render of this
        // manifest would never contain a <span>, nor differ from its escaped text.
        assert!(
            html.contains("<span class=\"y-k\">"),
            "the manifest must render as tagged spans, not plain text: {html}"
        );
        assert_ne!(
            html,
            escape_html_text(MANIFEST),
            "the manifest must not be emitted as raw escaped text"
        );
    }

    #[test]
    fn non_yaml_detail_sections_stay_plain_text() {
        // Events/Containers panes pass `mono = false`; the script must still branch on it
        // so that path keeps using `textContent` instead of ever reaching the highlighter.
        let script = definitions_script();
        assert!(script.contains("detailSection('Manifest', detail.yaml, true)"));
        assert!(script.contains("pre.className = 'yaml';"));
        assert!(script.contains("if (mono) {"));
        assert!(script.contains("pre.innerHTML = manifestYamlHtml(text);"));
        assert!(script.contains("content.textContent = text;"));
    }
}
