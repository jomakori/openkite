//! Small scripts the console shell needs at every width.
//!
//! The shell is server-rendered and never hydrated — only the page body is — so the
//! mobile drawer is wired by an inline script rather than a Dioxus handler. It toggles
//! the classes the stylesheet already defines: `.sidebar.open` slides the rail in and
//! `.sidebar-backdrop.show` paints the scrim behind it. The same script collapses nav
//! groups, since `aria-expanded` on a `.nav-group` is a claim a dead button cannot make.

/// `<script>` that opens and closes the mobile navigation drawer.
pub fn shell_script() -> String {
    r#"<script id="openkite-shell">
(function () {
  var sidebar = document.querySelector('.sidebar');
  var backdrop = document.querySelector('.sidebar-backdrop');
  var toggle = document.querySelector('.menu-toggle');
  if (!sidebar || !toggle) return;

  function setOpen(open) {
    sidebar.classList.toggle('open', open);
    if (backdrop) backdrop.classList.toggle('show', open);
    toggle.setAttribute('aria-expanded', open ? 'true' : 'false');
  }

  toggle.setAttribute('aria-expanded', 'false');
  toggle.addEventListener('click', function (event) {
    event.preventDefault();
    setOpen(!sidebar.classList.contains('open'));
  });
  if (backdrop) backdrop.addEventListener('click', function () { setOpen(false); });

  // Nav groups: the header is a button carrying aria-expanded, the grid follows it.
  // Collapsing hides the grid, which the sheet styles as .nav-grid[hidden]{display:none}.
  sidebar.querySelectorAll('.nav-group').forEach(function (group) {
    var grid = group.nextElementSibling;
    if (!grid || !grid.classList.contains('nav-grid')) return;
    group.addEventListener('click', function () {
      var closed = group.getAttribute('aria-expanded') !== 'false';
      group.setAttribute('aria-expanded', closed ? 'false' : 'true');
      grid.hidden = closed;
    });
  });
  document.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') setOpen(false);
  });
  sidebar.addEventListener('click', function (event) {
    if (event.target.closest && event.target.closest('a')) setOpen(false);
  });
  window.addEventListener('resize', function () {
    if (window.innerWidth > 1024) setOpen(false);
  });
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
        assert!(script.contains("aria-expanded"));
    }

    #[test]
    fn the_script_collapses_nav_groups_through_the_attributes_the_sheet_keys_off() {
        let script = shell_script();
        assert!(script.contains("querySelectorAll('.nav-group')"));
        assert!(script.contains("classList.contains('nav-grid')"));
        assert!(script.contains("grid.hidden = closed"));
    }
}
