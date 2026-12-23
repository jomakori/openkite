#!/usr/bin/env python3
"""Browser end-to-end check for the console dock add-tab menu, logs and shell flows."""

import os
import sys
from pathlib import Path

from playwright.sync_api import TimeoutError as PlaywrightTimeoutError
from playwright.sync_api import sync_playwright

TIMEOUT_MS = 15_000
ROOT = "#ok-shell-root"
EXPECTED_PLACEHOLDER = "Search pods, deployments, jobs\u2026"
SHELL_TAB_PREFIX = "sh \u00b7 "
DEMO_NAMESPACE = "demo"
# Deployments row picked in the Logs flow; its target pod differs from the seeded default
# (pod/demo/api-7d9f-abcde), so the /api/logs payload proves the new pane is being read.
LOGS_PICK_LABEL = "worker"
LOGS_PICK_POD = "worker-5b6c-klmno"
LOGS_PICK_CONTAINER = "app"
LOGS_PICK_DETAIL = "demo \u00b7 worker-5b6c-klmno"
# Pod row picked in the Shell flow; the tab label and /api/term body must name this pod.
SHELL_PICK_POD = "api-7d9f-abcde"
SHELL_PICK_CONTAINER = "app"


def wait_for(page, script: str, message: str) -> None:
    try:
        page.wait_for_function(script, timeout=TIMEOUT_MS)
    except PlaywrightTimeoutError as exc:
        raise AssertionError(f"{message}: {exc}") from exc


def wait_visible(locator, message: str) -> None:
    try:
        locator.wait_for(state="visible", timeout=TIMEOUT_MS)
    except PlaywrightTimeoutError as exc:
        raise AssertionError(f"{message}: {exc}") from exc


def wait_hidden(locator, message: str) -> None:
    try:
        locator.wait_for(state="hidden", timeout=TIMEOUT_MS)
    except PlaywrightTimeoutError as exc:
        raise AssertionError(f"{message}: {exc}") from exc


def class_tokens(locator) -> list:
    return (locator.get_attribute("class") or "").split()


def dump_page(page) -> None:
    if page is None:
        return
    try:
        html = page.content()
    except Exception as exc:
        print(f"(could not read the page HTML: {exc})", file=sys.stderr)
        return
    print("---- page HTML at failure ----", file=sys.stderr)
    print(html[:20000], file=sys.stderr)


def request_json(request) -> dict:
    try:
        payload = request.post_data_json
    except Exception:
        return {}
    return payload if isinstance(payload, dict) else {}


def logs_response_for(namespace: str, pod: str, container: str):
    def matches(response) -> bool:
        if not response.url.endswith("/api/logs"):
            return False
        if response.request.method != "POST":
            return False
        payload = request_json(response.request)
        return (
            payload.get("namespace") == namespace
            and payload.get("pod") == pod
            and payload.get("container") == container
        )

    return matches


def term_response_for(namespace: str, pod: str, container: str, command: str):
    def matches(response) -> bool:
        if not response.url.endswith("/api/term"):
            return False
        if response.request.method != "POST":
            return False
        payload = request_json(response.request)
        return (
            payload.get("namespace") == namespace
            and payload.get("pod") == pod
            and payload.get("container") == container
            and payload.get("command") == command
        )

    return matches


def run(page, base: str, shot: Path) -> None:
    with page.expect_response(
        lambda response: response.url.endswith("/api/dock-choices"),
        timeout=TIMEOUT_MS,
    ) as choices_info:
        page.goto(f"{base}/workloads/pods", wait_until="domcontentloaded")
    choices_response = choices_info.value
    if choices_response.status != 200:
        raise AssertionError(
            f"/api/dock-choices answered {choices_response.status}: "
            f"{choices_response.text()[:500]}"
        )
    choices_body = choices_response.json()
    choices = choices_body.get("choices") or []
    kinds = {
        str(choice.get("workload_kind", ""))
        for choice in choices
        if isinstance(choice, dict)
    }
    if choices_body.get("ok") is not True or not choices:
        raise AssertionError(
            f"/api/dock-choices returned no usable choices: {choices_body!r}"
        )
    if "Pods" not in kinds or "Deployments" not in kinds:
        raise AssertionError(
            f"/api/dock-choices must offer Pods and Deployments rows, got kinds {sorted(kinds)}"
        )
    print(f"PASS dock choices: {len(choices)} choices, groups Pods and Deployments")

    wait_for(
        page,
        f"() => document.documentElement.dataset.hydrated === 'true' "
        f"&& !!document.querySelector('{ROOT} .dock-handle')",
        "the hydrated shell root did not mount",
    )
    print("PASS hydration: #ok-shell-root mounted and the SSR chrome retired")

    # Choices must land before the dock opens: opening seeds the default log pane from them.
    wait_for(
        page,
        f"() => document.querySelectorAll('{ROOT} .dock-picker option').length >= 1",
        "the dock workload choices never reached the dock picker",
    )

    dock = page.locator(f"{ROOT} section.dock")
    if "open" not in class_tokens(dock):
        page.locator(f"{ROOT} .dock-handle").click()
    wait_for(
        page,
        f"() => {{ const dock = document.querySelector('{ROOT} section.dock'); "
        "return !!dock && dock.classList.contains('open'); }",
        "the dock did not open",
    )
    wait_visible(dock, "the open dock is not visible")
    print("PASS dock: open in the hydrated shell root")

    page.locator(f"{ROOT} #addTab").click()
    menu = page.locator(f"{ROOT} .add-menu")
    wait_visible(menu, "the add-tab menu did not open")
    wait_for(
        page,
        f"() => {{ const menu = document.querySelector('{ROOT} .add-menu'); "
        "return !!menu && menu.style.left !== '' && menu.style.top !== ''; }",
        "the add-tab menu was not positioned by the placement script",
    )
    wait_for(
        page,
        f"() => {{ const groups = Array.from("
        f"document.querySelectorAll('{ROOT} .add-menu .menu-group'))"
        ".map((node) => node.textContent.trim()); "
        f"return document.querySelectorAll('{ROOT} .add-menu .am-row').length >= 1 "
        "&& groups.includes('Pods') && groups.includes('Deployments'); }",
        "the add-tab menu did not list Pods and Deployments rows",
    )

    chips = menu.locator(".am-modes .chip")
    chip_count = chips.count()
    if chip_count != 2:
        raise AssertionError(
            f"expected 2 mode chips in .am-modes, found {chip_count}: "
            f"{chips.all_inner_texts()!r}"
        )
    chip_texts = [text.strip() for text in chips.all_inner_texts()]
    if sorted(chip_texts) != ["Logs", "Shell"]:
        raise AssertionError(f"mode chips must read Logs and Shell, got {chip_texts!r}")
    logs_chip = menu.locator('.am-modes .chip[data-mode="logs"]')
    shell_chip = menu.locator('.am-modes .chip[data-mode="shell"]')
    if logs_chip.get_attribute("aria-pressed") != "true" or "active" not in class_tokens(logs_chip):
        raise AssertionError(
            f"default Logs chip must be active and aria-pressed=true: "
            f"class={logs_chip.get_attribute('class')!r} "
            f"aria-pressed={logs_chip.get_attribute('aria-pressed')!r}"
        )
    if shell_chip.get_attribute("aria-pressed") != "false" or "active" in class_tokens(shell_chip):
        raise AssertionError(
            f"default Shell chip must be inactive and aria-pressed=false: "
            f"class={shell_chip.get_attribute('class')!r} "
            f"aria-pressed={shell_chip.get_attribute('aria-pressed')!r}"
        )
    print("PASS add-menu modes: Logs active, Shell inactive")

    search = menu.locator("#amInput")
    placeholder = search.get_attribute("placeholder")
    if placeholder != EXPECTED_PLACEHOLDER:
        raise AssertionError(
            f"search placeholder drifted: expected {EXPECTED_PLACEHOLDER!r}, got {placeholder!r}"
        )
    if menu.locator('#amList[role="listbox"]').count() != 1:
        raise AssertionError(
            "add-menu list must be .am-list with id=amList and role=listbox"
        )
    rows = menu.locator(".am-row")
    row_count = rows.count()
    if row_count < 1:
        raise AssertionError("add-menu rendered no .am-row options")
    if rows.first.get_attribute("role") != "option":
        raise AssertionError(
            f".am-row must carry role=option, got {rows.first.get_attribute('role')!r}"
        )
    print(f"PASS add-menu search/list: exact placeholder, {row_count} option rows")

    groups = [
        text.strip().title() for text in menu.locator(".menu-group").all_inner_texts()
    ]
    for group in ("Pods", "Deployments"):
        if group not in groups:
            raise AssertionError(f"add-menu group {group!r} missing; groups={groups!r}")
    if menu.locator(".am-pod").count() != 0:
        raise AssertionError("old .am-pod rows are back in the add-menu")
    nested_buttons = rows.locator("button").count()
    if nested_buttons != 0:
        raise AssertionError(
            f"per-row action buttons are back: {nested_buttons} buttons inside .am-row"
        )
    menu_text = menu.inner_text().casefold()
    for stale in ("Logs \u00b7", "Shell \u00b7"):
        if stale.casefold() in menu_text:
            raise AssertionError(f"old per-row action label {stale!r} is back in the add-menu")
    print(f"PASS add-menu groups: {groups} with no old per-row controls")

    footer = menu.locator(".am-foot .cm-act")
    if footer.count() != 1:
        raise AssertionError(f"add-menu footer must carry one .am-foot .cm-act, found {footer.count()}")
    if "New terminal" not in footer.inner_text():
        raise AssertionError(
            f"add-menu footer must read New terminal, got {footer.inner_text()!r}"
        )
    print("PASS add-menu footer: New terminal")

    rects = page.evaluate(
        f"""() => {{
      const menu = document.querySelector('{ROOT} .add-menu').getBoundingClientRect();
      const anchor = document.querySelector('{ROOT} #addTab').getBoundingClientRect();
      return {{
        menu: {{
          left: menu.left, top: menu.top, right: menu.right, bottom: menu.bottom,
          width: menu.width, height: menu.height
        }},
        anchor: {{ left: anchor.left, top: anchor.top, right: anchor.right, bottom: anchor.bottom }},
        vw: window.innerWidth,
        vh: window.innerHeight
      }};
    }}"""
    )
    box = rects["menu"]
    anchor = rects["anchor"]
    viewport_width = rects["vw"]
    viewport_height = rects["vh"]
    if box["width"] <= 0 or box["height"] <= 0:
        raise AssertionError(f"add-menu has no visible bounding box: {box}")
    if box["left"] < 7 or box["right"] > viewport_width - 7:
        raise AssertionError(
            f"add-menu is not clamped 8px inside the viewport: "
            f"left={box['left']} right={box['right']} viewport={viewport_width}"
        )
    if box["top"] < -1 or box["bottom"] > viewport_height + 1:
        raise AssertionError(
            f"add-menu is outside the viewport vertically: "
            f"top={box['top']} bottom={box['bottom']} viewport={viewport_height}"
        )
    if box["bottom"] > anchor["top"] + 2:
        raise AssertionError(
            f"add-menu must sit above the #addTab anchor: "
            f"menu.bottom={box['bottom']} anchor.top={anchor['top']}"
        )
    print(
        "PASS add-menu placement: "
        f"x {box['left']:.0f}..{box['right']:.0f}, y {box['top']:.0f}..{box['bottom']:.0f}, "
        f"anchor top {anchor['top']:.0f}"
    )

    shot.parent.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(shot))
    print(f"PASS screenshot: {shot}")

    # The mockup focuses #amInput on open for hover-capable devices, so the keyboard works
    # immediately after the + click without another click into the menu.
    def selected_row_index() -> int:
        return page.evaluate(
            f"""() => Array.from(document.querySelectorAll('{ROOT} .add-menu .am-row'))
                .findIndex((node) => node.getAttribute('aria-selected') === 'true')"""
        )

    wait_for(
        page,
        "() => { const el = document.activeElement; return !!el && el.id === 'amInput'; }",
        "the add-tab menu did not focus #amInput on open",
    )
    if selected_row_index() != 0:
        raise AssertionError(
            f"initial add-menu selection must be 0, got {selected_row_index()}"
        )
    page.keyboard.press("ArrowDown")
    wait_for(
        page,
        f"""() => Array.from(document.querySelectorAll('{ROOT} .add-menu .am-row'))
            .findIndex((node) => node.getAttribute('aria-selected') === 'true') === 1""",
        "ArrowDown did not move aria-selected to the next add-menu row",
    )
    print(
        "PASS add-menu keyboard: #amInput focused on open, ArrowDown moved aria-selected"
    )

    shell_chip = menu.locator('.am-modes .chip[data-mode="shell"]')
    logs_chip = menu.locator('.am-modes .chip[data-mode="logs"]')
    page.keyboard.press("Tab")
    wait_for(
        page,
        f"() => {{ const m = document.querySelector('{ROOT} .add-menu');"
        " if (!m) return false;"
        " const shell = m.querySelector('.chip[data-mode=\"shell\"]');"
        " const logs = m.querySelector('.chip[data-mode=\"logs\"]');"
        " return shell.getAttribute('aria-pressed') === 'true'"
        " && shell.classList.contains('active')"
        " && logs.getAttribute('aria-pressed') === 'false'"
        " && !logs.classList.contains('active'); }",
        "Tab did not toggle the add-menu mode chip to Shell",
    )
    page.keyboard.press("Shift+Tab")
    page.wait_for_timeout(250)
    if (
        shell_chip.get_attribute("aria-pressed") != "true"
        or "active" not in class_tokens(shell_chip)
        or logs_chip.get_attribute("aria-pressed") != "false"
        or "active" in class_tokens(logs_chip)
    ):
        raise AssertionError(
            "Shift+Tab must not toggle the add-menu mode chip; "
            f"shell={shell_chip.get_attribute('class')!r}/"
            f"{shell_chip.get_attribute('aria-pressed')!r} "
            f"logs={logs_chip.get_attribute('class')!r}/"
            f"{logs_chip.get_attribute('aria-pressed')!r}"
        )
    # Shift+Tab is not consumed by the app, so the browser moved focus out of #amInput.
    search.focus()
    page.keyboard.press("Tab")
    wait_for(
        page,
        f"() => {{ const m = document.querySelector('{ROOT} .add-menu');"
        " if (!m) return false;"
        " const shell = m.querySelector('.chip[data-mode=\"shell\"]');"
        " const logs = m.querySelector('.chip[data-mode=\"logs\"]');"
        " return logs.getAttribute('aria-pressed') === 'true'"
        " && logs.classList.contains('active')"
        " && shell.getAttribute('aria-pressed') === 'false'"
        " && !shell.classList.contains('active'); }",
        "Tab did not toggle the add-menu mode chip back to Logs",
    )
    page.keyboard.press("Escape")
    wait_hidden(menu, "Escape did not close the add-tab menu")
    print(
        "PASS add-menu keyboard: Tab toggles the chip, Shift+Tab does not, Escape closes"
    )

    # Reopen through + ; OpenAddMenu resets to Logs mode, empty query, first row selected.
    page.locator(f"{ROOT} #addTab").click()
    menu = page.locator(f"{ROOT} .add-menu")
    wait_visible(menu, "the add-tab menu did not reopen for the logs flow")
    wait_for(
        page,
        "() => { const el = document.activeElement; return !!el && el.id === 'amInput'; }",
        "the reopened add-tab menu did not focus #amInput",
    )
    search = menu.locator("#amInput")
    logs_chip = menu.locator('.am-modes .chip[data-mode="logs"]')
    if logs_chip.get_attribute("aria-pressed") != "true":
        raise AssertionError("the reopened add-tab menu must default to the Logs chip")

    # Pick the Deployments row `worker` by keyboard: the query narrows to pod + deployment rows.
    search.fill(LOGS_PICK_LABEL)
    wait_for(
        page,
        f"() => document.querySelectorAll('{ROOT} .add-menu .am-row').length >= 2",
        "the add-menu query did not narrow to pod and deployment rows for 'worker'",
    )
    page.keyboard.press("ArrowDown")
    wait_for(
        page,
        f"""() => Array.from(document.querySelectorAll('{ROOT} .add-menu .am-row'))
            .findIndex((node) => node.getAttribute('aria-selected') === 'true') === 1""",
        "ArrowDown did not select the Deployments row after filtering by 'worker'",
    )
    chosen = menu.locator('.am-row[aria-selected="true"]')
    chosen_label = chosen.locator(".am-l").inner_text().strip()
    chosen_detail = chosen.locator(".am-s").inner_text().strip()
    if chosen_label != LOGS_PICK_LABEL or chosen_detail != LOGS_PICK_DETAIL:
        raise AssertionError(
            f"ArrowDown selected the wrong row: label={chosen_label!r} "
            f"detail={chosen_detail!r}"
        )
    chosen_pill = chosen.locator(".pill")
    if "success" not in class_tokens(chosen_pill):
        raise AssertionError(
            "the 2/2 Deployments row must use the success pill, got class="
            f"{chosen_pill.get_attribute('class')!r}"
        )
    chosen_dot = chosen.locator(".pill .dot")
    if "ok" not in class_tokens(chosen_dot):
        raise AssertionError(
            "the 2/2 Deployments row pill must carry the mockup ok dot, got class="
            f"{chosen_dot.get_attribute('class')!r}"
        )
    if chosen_pill.inner_text().strip() != "2/2":
        raise AssertionError(
            "the Deployments row pill must keep the ready/desired text 2/2, got "
            f"{chosen_pill.inner_text()!r}"
        )

    dock_tabs = page.locator(f"{ROOT} .dock-tabs .dock-tab")
    log_tabs = page.locator(f'{ROOT} .dock-tabs .dock-tab[data-tab="log"]')
    before_tabs = dock_tabs.count()
    before_log_tabs = log_tabs.count()
    if before_tabs < 1 or before_log_tabs != 1:
        raise AssertionError(
            f"expected one seeded log tab before the pick, got tabs={before_tabs} "
            f"log_tabs={before_log_tabs}"
        )

    with page.expect_response(
        logs_response_for(DEMO_NAMESPACE, LOGS_PICK_POD, LOGS_PICK_CONTAINER),
        timeout=TIMEOUT_MS,
    ) as logs_info:
        page.keyboard.press("Enter")
    logs_response = logs_info.value
    logs_payload = request_json(logs_response.request)
    if (
        logs_payload.get("namespace") != DEMO_NAMESPACE
        or logs_payload.get("pod") != LOGS_PICK_POD
        or logs_payload.get("container") != LOGS_PICK_CONTAINER
    ):
        raise AssertionError(
            f"/api/logs request payload did not target the picked pod: {logs_payload!r}"
        )
    if logs_response.status != 200:
        raise AssertionError(
            f"/api/logs answered {logs_response.status}: {logs_response.text()[:500]}"
        )
    logs_body = logs_response.json()
    if logs_body.get("ok") is not True:
        raise AssertionError(f"/api/logs refused the picked pane: {logs_body!r}")
    lines = logs_body.get("lines")
    if not isinstance(lines, list) or not lines:
        raise AssertionError(
            f"/api/logs returned no lines for the picked pod: {logs_body!r}"
        )
    if not any(LOGS_PICK_POD in str(line) for line in lines):
        raise AssertionError(
            f"/api/logs lines do not name the picked pod {LOGS_PICK_POD}: {lines!r}"
        )
    wait_hidden(
        page.locator(f"{ROOT} .add-menu"),
        "the add-menu did not close after Enter picked the Deployments row",
    )
    active_log_tab = page.locator(f'{ROOT} .dock-tab.active[data-tab="log"]')
    wait_visible(active_log_tab, "no active log tab after picking the Deployments row")
    active_label = active_log_tab.locator(".tab-label").inner_text().strip()
    if active_label != LOGS_PICK_LABEL:
        raise AssertionError(
            f"new active log tab must be labelled with workload name {LOGS_PICK_LABEL!r}, "
            f"got {active_label!r}"
        )
    after_tabs = dock_tabs.count()
    after_log_tabs = log_tabs.count()
    if after_tabs != before_tabs + 1 or after_log_tabs != before_log_tabs + 1:
        raise AssertionError(
            "picking the Deployments row did not add one log pane/tab: "
            f"tabs {before_tabs}->{after_tabs}, "
            f"log tabs {before_log_tabs}->{after_log_tabs}"
        )
    tab_labels = [
        text.strip()
        for text in page.locator(
            f"{ROOT} .dock-tabs .dock-tab .tab-label"
        ).all_inner_texts()
    ]
    if LOGS_PICK_LABEL not in tab_labels or "api-7d9f-abcde" not in tab_labels:
        raise AssertionError(
            f"dock tabs must keep the seeded default and add {LOGS_PICK_LABEL!r}: "
            f"{tab_labels!r}"
        )
    picked_pane = page.locator(
        f'{ROOT} .dpane.log[data-pod="deployment/demo/{LOGS_PICK_LABEL}"]'
    )
    wait_visible(picked_pane, "the picked deployment has no log pane")
    wait_for(
        page,
        f"() => Array.from(document.querySelectorAll("
        f"'{ROOT} .dpane.log[data-pod=\"deployment/demo/{LOGS_PICK_LABEL}\"] .log-line'))"
        f".some((node) => (node.innerText || '').includes('{LOGS_PICK_POD}'))",
        "the picked deployment's log pane rendered no lines naming the target pod",
    )
    pane_text = picked_pane.inner_text()
    lowered = pane_text.lower()
    for bad in ("unavailable", "failed"):
        if bad in lowered:
            raise AssertionError(f"log pane shows {bad!r}: {pane_text[:500]!r}")
    if picked_pane.locator("[data-log-error]").count() != 0:
        raise AssertionError("log pane rendered an error block")
    print(
        f"PASS logs flow: picked Deployments row {LOGS_PICK_LABEL!r}, new active tab "
        f"{active_label!r}, /api/logs payload {logs_payload!r} returned {len(lines)} lines"
    )

    # Shell flow: pick the api-7d9f-abcde pod row; the tab label and /api/term payload name it.
    page.locator(f"{ROOT} #addTab").click()
    menu = page.locator(f"{ROOT} .add-menu")
    wait_visible(menu, "the add-tab menu did not reopen for the shell flow")
    shell_chip = menu.locator('.am-modes .chip[data-mode="shell"]')
    logs_chip = menu.locator('.am-modes .chip[data-mode="logs"]')
    shell_chip.click()
    if (
        shell_chip.get_attribute("aria-pressed") != "true"
        or "active" not in class_tokens(shell_chip)
    ):
        raise AssertionError("Shell chip did not become active after clicking it")
    if (
        logs_chip.get_attribute("aria-pressed") != "false"
        or "active" in class_tokens(logs_chip)
    ):
        raise AssertionError("Logs chip stayed active after switching to Shell")
    search = menu.locator("#amInput")
    search.fill(SHELL_PICK_POD)
    wait_for(
        page,
        f"() => Array.from(document.querySelectorAll('{ROOT} .add-menu .am-row .am-l'))"
        f".some((node) => (node.innerText || '').trim() === '{SHELL_PICK_POD}')",
        "the Shell add-menu did not render the picked pod row",
    )
    matches = page.evaluate(
        f"""() => Array.from(document.querySelectorAll('{ROOT} .add-menu .am-row'))
            .map((row, at) => ({{
              at,
              label: row.querySelector('.am-l') ? row.querySelector('.am-l').textContent.trim() : ''
            }}))
            .filter((row) => row.label === '{SHELL_PICK_POD}')
            .map((row) => row.at)"""
    )
    if len(matches) != 1:
        raise AssertionError(
            f"expected one Shell row labelled {SHELL_PICK_POD!r}, found {matches!r}"
        )
    menu.locator(".am-row").nth(matches[0]).click()
    wait_hidden(
        page.locator(f"{ROOT} .add-menu"),
        "the add-menu did not close after picking a shell row",
    )
    term_tab = page.locator(f'{ROOT} .dock-tab.active[data-tab="term"]')
    wait_visible(term_tab, "no active terminal tab after picking a shell row")
    label = term_tab.locator(".tab-label").inner_text().strip()
    expected_label = f"{SHELL_TAB_PREFIX}{SHELL_PICK_POD}"
    if label != expected_label:
        raise AssertionError(f"shell tab label must be {expected_label!r}, got {label!r}")
    term_pane = page.locator(f"{ROOT} .dpane.term")
    wait_visible(term_pane, "the terminal pane is not visible")
    prompt = term_pane.locator(".term-prompt input")
    wait_visible(prompt, "the terminal prompt is not visible")
    prompt.fill("echo e2e-ok")
    with page.expect_response(
        term_response_for(
            DEMO_NAMESPACE, SHELL_PICK_POD, SHELL_PICK_CONTAINER, "echo e2e-ok"
        ),
        timeout=TIMEOUT_MS,
    ) as term_info:
        prompt.press("Enter")
    term_response = term_info.value
    term_payload = request_json(term_response.request)
    if (
        term_payload.get("namespace") != DEMO_NAMESPACE
        or term_payload.get("pod") != SHELL_PICK_POD
        or term_payload.get("container") != SHELL_PICK_CONTAINER
    ):
        raise AssertionError(
            "/api/term request payload did not carry the picked pod/container: "
            f"{term_payload!r}"
        )
    if term_response.status != 200:
        raise AssertionError(
            f"/api/term answered {term_response.status}: {term_response.text()[:500]}"
        )
    term_body = term_response.json()
    if term_body.get("ok") is not True:
        raise AssertionError(f"/api/term refused the command: {term_body!r}")
    wait_for(
        page,
        f"() => {{ const out = document.querySelector('{ROOT} .dpane.term .term-out'); "
        "return !!out && (out.innerText || '').includes('e2e-ok'); }",
        "terminal output never showed e2e-ok",
    )
    print(
        f"PASS shell flow: tab {label!r} posted /api/term {term_payload!r} and showed e2e-ok"
    )


def main() -> int:
    base = os.environ.get("OPENKITE_URL", "http://127.0.0.1:8080").rstrip("/")
    shot = Path(os.environ.get("OPENKITE_E2E_SHOT", "artifacts/console-add-menu.png"))
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(headless=True)
        page = None
        try:
            context = browser.new_context(viewport={"width": 1440, "height": 900})
            page = context.new_page()
            page.set_default_timeout(TIMEOUT_MS)
            page.set_default_navigation_timeout(TIMEOUT_MS)
            run(page, base, shot)
        except AssertionError:
            dump_page(page)
            raise
        except Exception as exc:
            dump_page(page)
            raise AssertionError(f"console dock e2e failed: {exc}") from exc
        finally:
            browser.close()
    print("PASS console dock e2e")
    return 0


if __name__ == "__main__":
    sys.exit(main())
