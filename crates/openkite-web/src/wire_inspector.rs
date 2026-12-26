//! Phone-only presentation for the inspector scrim.
//!
//! The panel is part of the page body, so this script travels with the shell scripts and
//! runs before hydration. The stylesheet only knows `.inspector-scrim.show`; whether the
//! scrim is painted at all is a viewport question the server cannot answer, because the
//! same markup is rendered for every width. At desktop the scrim fills the viewport at
//! z-index 65 and would swallow the row click that has to switch the inspected object, so
//! it is shown only below the shell's narrow breakpoint — the same 1024 px threshold
//! `wire_shell` uses to close the drawer rail (`window.innerWidth > 1024`). The panel is an
//! overlay at every width, so 1024 is where the table stops being the page and starts being
//! the backdrop behind a sheet. Dismissing it on a phone is either a tap where the scrim
//! shows through or a sideways sweep of the sheet itself, matching the prototype's pane
//! drag; at desktop the panel is a side rail and the scrim stays out of the pointer path.
//!
//! Like the shell script, every handler resolves its nodes at event time instead of
//! caching them: hydration replaces the server-rendered tree, and a captured node would
//! drive the copy that has just been removed.

/// `<script>` that dims the page behind the inspector on phone widths only.
pub fn inspector_script() -> String {
    r#"
<script id="openkite-inspector">
(function () {
  var LIVE_ROOT = '#ok-shell-root';
  // The shell's own drawer threshold (wire_shell: `window.innerWidth > 1024`), so the scrim
  // and the rail flip together instead of at two different widths.
  var NARROW = 1024;

  // Before hydration the panel lives in the server tree; after it, in the live root. Never
  // captured at load time, or the scrim would be driven on the tree that has been replaced.
  function rootOf() { return document.querySelector(LIVE_ROOT) || document; }
  function isNarrow() { return window.innerWidth <= NARROW; }

  // `.inspector[data-open]` is the panel's own truth; markup never carries `show`, so this
  // is the only writer of the class. The temporary metric-detail pane uses the inspector
  // shell too, but it is not the object inspector and owns no scrim.
  function sync() {
    var root = rootOf();
    var panel = root.querySelector('.inspector:not(.metric-inspector)');
    var scrim = root.querySelector('.inspector-scrim');
    if (!panel || !scrim) return;
    var open = panel.getAttribute('data-open') === 'true';
    scrim.classList.toggle('show', open && isNarrow());
  }

  var queued = false;
  function schedule() {
    if (queued) return;
    queued = true;
    var run = function () { queued = false; sync(); };
    // A click handler that opens the panel cannot see the class it is about to change, so
    // re-read on the next frame instead of inside the event.
    if (window.requestAnimationFrame) window.requestAnimationFrame(run);
    else window.setTimeout(run, 16);
  }

  // Clicks flip the panel: a row activation, a scrim tap, the close button. Resolve the
  // trigger from the event's own target — the row, the panel, the scrim — and ignore the
  // rest, so typing or sorting never pays for a sync.
  document.addEventListener('click', function (event) {
    var node = event.target;
    if (!node || !node.closest) return;
    if (!node.closest('.inspector:not(.metric-inspector), .inspector-scrim, [data-open="inspector"]')) return;
    schedule();
  });

  // Escape closes the panel and Enter/Space open it from a focused row: same class change,
  // no click.
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape' || event.key === 'Enter' || event.key === ' ') schedule();
  });

  // The metric inspector lives outside the object inspector, so Escape must close it from
  // anywhere on the page, not only while focus is inside the pane.
  document.addEventListener('keydown', function (event) {
    if (event.key !== 'Escape') return;
    var pane = rootOf().querySelector('.metric-inspector');
    var close = pane && pane.querySelector('[data-part="close"]');
    if (!close) return;
    event.preventDefault();
    close.click();
  });

  // On a phone the sheet is full-bleed, so the scrim is behind it and cannot be tapped;
  // a sideways sweep is the way out, as in the prototype's pane drag. Both surfaces share
  // one gesture: a mostly-horizontal drag past the threshold dismisses, a tap already does.
  var swipe = null;
  document.addEventListener('touchstart', function (event) {
    var node = event.target;
    if (!node || !node.closest) return;
    if (!node.closest('.inspector:not(.metric-inspector), .inspector-scrim')) return;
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
    var panel = root.querySelector('.inspector:not(.metric-inspector)');
    var close = panel && panel.querySelector('[data-part="close"]');
    if (close) close.click();
  }, { passive: true });

  // Crossing the breakpoint while the panel is open flips the presentation, and hydration
  // swaps the whole tree, so both need a re-read.
  window.addEventListener('resize', schedule);
  document.addEventListener('ok:hydrated', schedule);
  schedule();
})();
</script>
"#
    .to_string()
}
