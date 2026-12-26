//! Phone-only presentation for the inspector scrim and drag-to-dismiss.
//!
//! Both the object inspector and the metric pane render `.inspector` plus `.inspector-scrim`;
//! this script shows the scrim below the shell's 1024 px breakpoint and closes a pane on a
//! scrim tap, Escape, right swipe, or pointer drag. Handlers resolve nodes at event time
//! because hydration replaces the server-rendered tree.

/// `<script>` that dims the page behind the inspector on phone widths only and wires drag.
pub fn inspector_script() -> String {
    r#"
<script id="openkite-inspector">
(function () {
  var LIVE_ROOT = '#ok-shell-root';
  // The shell's own drawer threshold (wire_shell: `window.innerWidth > 1024`).
  var NARROW = 1024;

  // Before hydration the panel lives in the server tree; after it, in the live root.
  function rootOf() { return document.querySelector(LIVE_ROOT) || document; }
  function isNarrow() { return window.innerWidth <= NARROW; }

  // `.inspector[data-open]` is the panel's own truth; markup never carries `show`.
  function sync() {
    var root = rootOf();
    var panel = root.querySelector('.inspector');
    var scrim = root.querySelector('.inspector-scrim');
    if (!scrim) return;
    var open = !!panel && panel.getAttribute('data-open') === 'true';
    scrim.classList.toggle('show', open && isNarrow());
    if (!open) {
      scrim.style.transition = '';
      scrim.style.opacity = '';
      if (panel) {
        panel.style.transition = '';
        panel.style.transform = '';
      }
    }
  }

  var queued = false;
  function schedule() {
    if (queued) return;
    queued = true;
    var run = function () { queued = false; sync(); };
    // A click that opens the panel cannot see the class it is about to change.
    if (window.requestAnimationFrame) window.requestAnimationFrame(run);
    else window.setTimeout(run, 16);
  }

  // Clicks flip the panel: a row activation, a scrim tap, the close button, the metric pane.
  document.addEventListener('click', function (event) {
    var node = event.target;
    if (!node || !node.closest) return;
    if (!node.closest('.inspector, .inspector-scrim, [data-open="inspector"]')) return;
    schedule();
  });

  // Escape closes the panel and Enter/Space open it from a focused row: same class change.
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape' || event.key === 'Enter' || event.key === ' ') schedule();
  });

  // Escape from anywhere on the page closes the metric inspector too.
  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    var pane = rootOf().querySelector('.metric-inspector');
    var close = pane && pane.querySelector('[data-part="close"]');
    if (!close) return;
    event.preventDefault();
    close.click();
  });

  // Pointer drag: a rightward drag follows the pointer, then closes past 30% width or on a
  // quick flick; vertical movement leaves scrolling to the page.
  var SKIP = 'button,a,input,textarea,select,label,summary,pre.yaml,.yaml-ed,.table-wrap,.table-scroll,.chart-wrap,.chart-svg,[contenteditable],tr';
  var drag = null;

  function clearInline(panel, scrim) {
    if (panel) {
      panel.style.transition = '';
      panel.style.transform = '';
    }
    if (scrim) {
      scrim.style.transition = '';
      scrim.style.opacity = '';
    }
  }

  document.addEventListener('pointerdown', function (event) {
    if (event.isPrimary === false) return;
    if (event.pointerType === 'mouse' && event.button !== 0) return;
    var node = event.target;
    if (!node || !node.closest) return;
    var panel = node.closest('.inspector[data-open="true"]');
    if (!panel) return;
    if (node.closest(SKIP) && !node.closest('.insp-handle')) return;
    if (event.pointerType === 'mouse' && !node.closest('.inspector-header, .insp-handle')) return;
    drag = {
      panel: panel,
      pointerId: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      width: panel.getBoundingClientRect().width || 1,
      started: Date.now(),
      mode: null,
      dx: 0
    };
  });

  document.addEventListener('pointermove', function (event) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    if (drag.mode === 'abort') return;
    var dx = event.clientX - drag.x;
    var dy = event.clientY - drag.y;
    if (drag.mode !== 'drag') {
      if (Math.abs(dy) > 12 && Math.abs(dy) > Math.abs(dx)) {
        drag.mode = 'abort';
        return;
      }
      if (dx > 10 && Math.abs(dx) > Math.abs(dy) * 1.3) {
        drag.mode = 'drag';
        drag.panel.style.transition = 'none';
        try { drag.panel.setPointerCapture(event.pointerId); } catch (err) { /* not supported */ }
      } else {
        return;
      }
    }
    if (event.cancelable) event.preventDefault();
    drag.dx = Math.max(0, dx);
    drag.panel.style.transform = 'translateX(' + drag.dx + 'px)';
    var scrim = rootOf().querySelector('.inspector-scrim');
    if (scrim) {
      scrim.style.transition = 'none';
      scrim.style.opacity = String(Math.max(0, 1 - drag.dx / drag.width));
    }
  }, { passive: false });

  function endDrag(event, cancelled) {
    if (!drag || event.pointerId !== drag.pointerId) return;
    var state = drag;
    drag = null;
    if (state.mode !== 'drag') return;
    var panel = state.panel;
    var scrim = rootOf().querySelector('.inspector-scrim');
    var elapsed = Date.now() - state.started;
    if (!cancelled && (state.dx > state.width * 0.3 || (elapsed < 280 && state.dx > 50))) {
      panel.style.transition = 'transform 0.2s ease';
      panel.style.transform = 'translateX(105%)';
      if (scrim) {
        scrim.style.transition = 'opacity 0.2s ease';
        scrim.style.opacity = '0';
      }
      window.setTimeout(function () {
        var close = panel.querySelector('[data-part="close"]');
        if (close) close.click();
        clearInline(panel, scrim);
      }, 200);
      return;
    }
    panel.style.transition = 'transform 0.2s ease';
    panel.style.transform = '';
    if (scrim) {
      scrim.style.transition = 'opacity 0.2s ease';
      scrim.style.opacity = '';
    }
    window.setTimeout(function () { clearInline(panel, scrim); }, 200);
  }

  document.addEventListener('pointerup', function (event) { endDrag(event, false); });
  document.addEventListener('pointercancel', function (event) { endDrag(event, true); });

  // Fallback for engines without Pointer Events: a rightward sweep still closes the pane.
  if (!window.PointerEvent) {
    var swipe = null;
    document.addEventListener('touchstart', function (event) {
      var node = event.target;
      if (!node || !node.closest) return;
      if (!node.closest('.inspector, .inspector-scrim')) return;
      var t = event.touches && event.touches[0];
      if (!t) return;
      swipe = { x: t.clientX, y: t.clientY, scrim: !!node.closest('.inspector-scrim') };
    }, { passive: true });

    document.addEventListener('touchend', function (event) {
      if (!swipe) return;
      var t = event.changedTouches && event.changedTouches[0];
      var start = swipe;
      swipe = null;
      if (!t) return;
      var dx = t.clientX - start.x;
      var dy = t.clientY - start.y;
      if (dx < 70 || Math.abs(dx) < Math.abs(dy)) return;
      var root = rootOf();
      if (start.scrim) {
        var scrim = root.querySelector('.inspector-scrim');
        if (scrim) scrim.click();
        return;
      }
      var panel = root.querySelector('.inspector[data-open="true"]');
      var close = panel && panel.querySelector('[data-part="close"]');
      if (close) close.click();
    }, { passive: true });
  }

  // Crossing the breakpoint while the panel is open flips presentation; hydration swaps tree.
  window.addEventListener('resize', schedule);
  document.addEventListener('ok:hydrated', schedule);
  schedule();
})();
</script>
"#
    .to_string()
}
