//! Log dock model: panes, the follow/pause gate and the per-frame read budget.
//!
//! Rendering lives in [`crate::logs_view`]. Nothing here touches the DOM or a socket: a pane
//! accepts whatever the caller already read from its log stream, which is what makes "pause
//! stops reads" checkable — a paused pane reports zero bytes accepted, so a caller that honours
//! [`LogPane::wants`] never drains its stream at all.

use std::collections::{BTreeSet, VecDeque};

use crate::term::{TermAction, TermPane};

/// Severity parsed out of the line's own text; drives the colour of the level column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// Lowercase CSS token: `error`, `warn`, `info`, `debug`, `trace`.
    pub fn id(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        }
    }

    /// Uppercase column label.
    pub fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    /// Guesses a level from a raw line, defaulting to `Info`.
    ///
    /// Pods are inconsistent about where the level sits, so this looks for the usual tokens
    /// anywhere in the line rather than assuming a column position.
    pub fn parse(line: &str) -> Level {
        let upper = line.to_ascii_uppercase();
        if upper.contains("ERROR")
            || upper.contains("FATAL")
            || upper.contains("PANIC")
            || upper.contains("EXCEPTION")
        {
            Level::Error
        } else if upper.contains("WARN") {
            Level::Warn
        } else if upper.contains("DEBUG") {
            Level::Debug
        } else if upper.contains("TRACE") {
            Level::Trace
        } else {
            Level::Info
        }
    }
}

/// Splits a leading `HH:MM:SS(.mmm)` token off a line, as kubelet writes it.
///
/// Returns the stamp and the remainder. Lines without a leading stamp keep their text whole.
fn split_stamp(line: &str) -> (Option<String>, &str) {
    let stamp_len = {
        let bytes = line.as_bytes();
        let mut at = 0;
        let mut digits = 0;
        let mut colons = 0;
        let mut dot = false;
        while at < bytes.len() {
            match bytes[at] {
                b'0'..=b'9' => digits += 1,
                b':' if colons < 2 && !dot => colons += 1,
                b'.' if colons == 2 && !dot => dot = true,
                b' ' if colons == 2 && digits >= 6 => break,
                _ => return (None, line),
            }
            at += 1;
        }
        if colons == 2 && digits >= 6 && at < bytes.len() {
            at
        } else {
            return (None, line);
        }
    };
    (
        Some(line[..stamp_len].to_string()),
        line[stamp_len..].trim_start(),
    )
}

/// One rendered log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// Monotonic id, so the view can key rows across eviction.
    pub seq: u64,
    /// Timestamp column, already formatted by the caller; `None` hides it.
    pub stamp: Option<String>,
    pub level: Level,
    pub text: String,
}

/// A pod the dock can follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodChoice {
    pub id: String,
    pub name: String,
    pub namespace: String,
    pub containers: Vec<String>,
    /// Mockup workload kind label used as the add-menu group heading.
    pub workload_kind: String,
    /// Workload name shown in the add-menu row and non-pod tab label.
    pub workload_name: String,
    /// Add-menu sub-line; empty falls back to the namespace.
    pub subtitle: String,
    /// Optional status pill text in the add-menu row.
    pub status: Option<String>,
}

impl PodChoice {
    /// A pod with a single container.
    pub fn new(id: &str, name: &str, namespace: &str) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            namespace: namespace.to_string(),
            containers: vec!["main".to_string()],
            workload_kind: "Pods".to_string(),
            workload_name: name.to_string(),
            subtitle: String::new(),
            status: None,
        }
    }

    /// Replaces the container list.
    pub fn with_containers(mut self, containers: &[&str]) -> Self {
        self.containers = containers.iter().map(|c| c.to_string()).collect();
        self
    }

    /// Sets the workload kind label and display name offered by the add-tab menu.
    pub fn with_workload(mut self, kind: &str, name: &str) -> Self {
        self.workload_kind = kind.to_string();
        self.workload_name = name.to_string();
        self
    }

    /// Sets the add-menu sub-line (for example `namespace · node`).
    pub fn with_subtitle(mut self, subtitle: &str) -> Self {
        self.subtitle = subtitle.to_string();
        self
    }

    /// Sets the optional add-menu status pill text.
    pub fn with_status(mut self, status: &str) -> Self {
        self.status = Some(status.to_string());
        self
    }

    /// Dock tab label: the workload name for non-pod kinds, the pod name otherwise.
    pub fn tab_label(&self) -> String {
        let kind = self.workload_kind.trim();
        if kind.is_empty() || kind == "Pods" || self.workload_name.is_empty() {
            self.name.clone()
        } else {
            self.workload_name.clone()
        }
    }
}

/// Bytes a pane may absorb in one frame.
///
/// 128 KiB leaves better than 50% headroom over the 5 MB/s the ticket requires at 60 fps
/// (5 MB/s ÷ 60 = 85,334 B per frame), so a burst cannot push a frame past its budget.
pub const FRAME_BUDGET_BYTES: usize = 128 * 1024;

/// Lines a pane keeps before it evicts from the front.
pub const PANE_CAPACITY: usize = 5_000;

/// One log pane: a pod, a container, and the toggles that decide whether it reads at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPane {
    pub pod: PodChoice,
    pub container: String,
    /// Temps panes are replaced by the next pod the user opens; pinned panes stay.
    pub pinned: bool,
    pub follow: bool,
    pub paused: bool,
    pub timestamps: bool,
    pub filter: String,
    /// Whether the "Previous" tool is pressed. The app only holds the live tail, so this is
    /// display state for the view; it never edits the buffer.
    pub previous: bool,
    /// Selected search hit (line sequence number), moved by [`Self::previous_hit`] /
    /// [`Self::next_hit`].
    pub hit: Option<u64>,
    /// Highlight-lines mode: clicks on lines toggle [`Self::highlighted`].
    pub highlight_mode: bool,
    /// Sequence numbers of lines marked in highlight-lines mode.
    pub highlighted: BTreeSet<u64>,
    pub lines: VecDeque<LogLine>,
    /// Last stream failure shown in the pane; cleared by the next successful read.
    pub error: Option<String>,
    /// Last complete logical tail observed from a tail-polling response.
    ///
    /// `/api/logs` has no cursor, so recognizing lines already shown relies on retaining the
    /// previous response and diffing the next one against it.
    observed_tail: Vec<String>,
    bytes_in: u64,
    dropped: u64,
    next_seq: u64,
}

/// Returns the part of `current` that extends `previous` in a bounded tail-poll stream.
///
/// `/api/logs` returns the last N logical lines with no cursor, so the only continuity signal is
/// the overlap between the two tails. The longest suffix of `previous` that is also a prefix of
/// `current` is treated as already seen and skipped. This keeps repeated identical log lines in a
/// newly arriving suffix (for example `["a"]` followed by `["a", "a"]` appends one `"a"`), while a
/// repeated response returns no lines. When no overlap exists — the log was truncated, the
/// container restarted, or more than a full tail arrived — `current` is treated as a fresh tail
/// and returned in full. An empty response returns empty and callers should keep their previous
/// baseline.
pub fn new_tail_lines<'a>(previous: &[String], current: &'a [String]) -> &'a [String] {
    if current.is_empty() {
        return current;
    }
    let max = previous.len().min(current.len());
    for overlap in (1..=max).rev() {
        if previous[previous.len() - overlap..] == current[..overlap] {
            return &current[overlap..];
        }
    }
    current
}

impl LogPane {
    /// A following, timestamped pane for `pod`'s first container.
    pub fn new(pod: PodChoice) -> Self {
        let container = pod.containers.first().cloned().unwrap_or_default();
        Self {
            pod,
            container,
            pinned: false,
            follow: true,
            paused: false,
            timestamps: true,
            filter: String::new(),
            previous: false,
            hit: None,
            highlight_mode: false,
            highlighted: BTreeSet::new(),
            lines: VecDeque::with_capacity(256),
            error: None,
            observed_tail: Vec::new(),
            bytes_in: 0,
            dropped: 0,
            next_seq: 0,
        }
    }

    /// Whether the caller should read from this pane's stream before the next frame.
    ///
    /// Paused panes and panes that are not following return `false`: there is no point reading
    /// bytes that would only be thrown away.
    pub fn wants(&self) -> bool {
        self.follow && !self.paused
    }

    /// Bytes this pane has accepted since it opened; a paused pane leaves this untouched.
    pub fn bytes_in(&self) -> u64 {
        self.bytes_in
    }

    /// Lines evicted from the front to stay inside [`PANE_CAPACITY`].
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Accepts already-read lines, keeping at most [`FRAME_BUDGET_BYTES`] of them.
    ///
    /// Returns the bytes taken. A paused or non-following pane takes nothing, and lines past the
    /// budget are refused rather than buffered — the ring in the engine is the only buffer.
    pub fn ingest(&mut self, lines: &[String]) -> usize {
        self.ingest_budgeted(lines).0
    }

    fn ingest_budgeted(&mut self, lines: &[String]) -> (usize, usize) {
        if !self.wants() {
            return (0, 0);
        }
        let mut taken = 0usize;
        let mut count = 0usize;
        for line in lines {
            let size = line.len();
            if taken + size > FRAME_BUDGET_BYTES {
                break;
            }
            taken += size;
            count += 1;
            self.push(line);
        }
        self.bytes_in += taken as u64;
        (taken, count)
    }

    fn push(&mut self, line: &str) {
        let (stamp, text) = split_stamp(line);
        self.lines.push_back(LogLine {
            seq: self.next_seq,
            stamp,
            level: Level::parse(text),
            text: text.to_string(),
        });
        self.next_seq += 1;
        while self.lines.len() > PANE_CAPACITY {
            self.lines.pop_front();
            self.dropped += 1;
        }
    }

    /// Lines that survive the search filter, newest last.
    pub fn visible(&self) -> impl Iterator<Item = &LogLine> {
        let needle = self.filter.trim().to_lowercase();
        self.lines.iter().filter(move |line| {
            needle.is_empty()
                || line.text.to_lowercase().contains(&needle)
                || line.level.label().to_lowercase().contains(&needle)
        })
    }

    /// How many visible lines carry a warning or worse — the dock's badge.
    pub fn problems(&self) -> usize {
        self.lines
            .iter()
            .filter(|line| line.level >= Level::Warn)
            .count()
    }

    /// Switches container, dropping lines that belong to the old one.
    pub fn set_container(&mut self, container: &str) {
        if self.container == container {
            return;
        }
        self.container = container.to_string();
        self.lines.clear();
        self.error = None;
        self.observed_tail.clear();
        self.dropped = 0;
        self.bytes_in = 0;
        self.hit = None;
        self.highlighted.clear();
    }

    /// Points this pane at another pod, keeping its toggles and filter.
    pub fn retarget(&mut self, pod: PodChoice) {
        self.container = pod.containers.first().cloned().unwrap_or_default();
        self.pod = pod;
        self.lines.clear();
        self.error = None;
        self.observed_tail.clear();
        self.dropped = 0;
        self.bytes_in = 0;
        self.hit = None;
        self.highlighted.clear();
    }

    /// Drops buffered lines without touching the stream or the counters.
    pub fn clear(&mut self) {
        self.lines.clear();
        self.error = None;
        self.observed_tail.clear();
        self.hit = None;
        self.highlighted.clear();
    }

    /// Whether a buffered line survives the search filter.
    pub fn matches_filter(&self, line: &LogLine) -> bool {
        let needle = self.filter.trim().to_lowercase();
        needle.is_empty()
            || line.text.to_lowercase().contains(&needle)
            || line.level.label().to_lowercase().contains(&needle)
    }

    /// Sequence numbers of buffered lines matching a non-empty search filter, oldest first.
    pub fn search_hits(&self) -> Vec<u64> {
        if self.filter.trim().is_empty() {
            return Vec::new();
        }
        self.lines
            .iter()
            .filter(|line| self.matches_filter(line))
            .map(|line| line.seq)
            .collect()
    }

    /// Selects the search hit immediately before the current one.
    ///
    /// With no current hit this selects the newest hit. When there is no earlier hit the current
    /// selection is kept and `None` is returned, so a view can leave a "Previous" control disabled.
    pub fn previous_hit(&mut self) -> Option<u64> {
        let hits = self.search_hits();
        let Some(&last) = hits.last() else {
            self.hit = None;
            return None;
        };
        match self.hit {
            None => {
                self.hit = Some(last);
                Some(last)
            }
            Some(current) => {
                let next = hits.iter().rev().copied().find(|&seq| seq < current);
                if let Some(seq) = next {
                    self.hit = Some(seq);
                }
                next
            }
        }
    }

    /// Selects the search hit immediately after the current one; symmetric to [`Self::previous_hit`].
    pub fn next_hit(&mut self) -> Option<u64> {
        let hits = self.search_hits();
        let Some(&first) = hits.first() else {
            self.hit = None;
            return None;
        };
        match self.hit {
            None => {
                self.hit = Some(first);
                Some(first)
            }
            Some(current) => {
                let next = hits.iter().copied().find(|&seq| seq > current);
                if let Some(seq) = next {
                    self.hit = Some(seq);
                }
                next
            }
        }
    }

    /// Whether a buffered line is marked in highlight-lines mode.
    pub fn is_highlighted(&self, seq: u64) -> bool {
        self.highlighted.contains(&seq)
    }

    /// Toggles one buffered line's highlight mark. Returns `true` when the mark changed.
    pub fn toggle_highlight(&mut self, seq: u64) -> bool {
        if !self.lines.iter().any(|line| line.seq == seq) {
            return false;
        }
        if !self.highlighted.remove(&seq) {
            self.highlighted.insert(seq);
        }
        true
    }

    /// The buffered log lines as downloadable plain text, one line each, oldest first.
    pub fn download_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| match line.stamp.as_deref() {
                Some(stamp) => format!("{stamp} {} {}", line.level.label(), line.text),
                None => format!("{} {}", line.level.label(), line.text),
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Suggested filename for [`Self::download_text`] (`<pod>-<container>.log`).
    pub fn download_filename(&self) -> String {
        format!(
            "{}-{}.log",
            filename_slug(&self.pod.name),
            filename_slug(&self.container)
        )
    }

    /// Renders one line for the log body with search matches wrapped in `<mark>`.
    pub fn display_text(&self, line: &LogLine) -> String {
        mark_matches(&line.text, &self.filter)
    }

    /// Whether the line sequence is the selected search hit.
    pub fn is_hit(&self, seq: u64) -> bool {
        self.hit == Some(seq)
    }

    /// Records a tail poll: clears the error and appends only lines not already shown.
    ///
    /// `/api/logs` returns a bounded tail rather than a cursor, so each response is diffed
    /// against the previous one with [`new_tail_lines`]. An empty response leaves the previous
    /// tail in place, and a response that does not continue the previous tail (truncation or a
    /// container restart) is treated as a fresh tail and appended in full.
    pub fn observe(&mut self, lines: &[String]) -> usize {
        self.error = None;
        if lines.is_empty() || !self.wants() {
            return 0;
        }
        let fresh = new_tail_lines(&self.observed_tail, lines);
        let (taken, count) = self.ingest_budgeted(fresh);
        if count == fresh.len() {
            self.observed_tail = lines.to_vec();
        } else {
            // Only remember what was actually accepted so the rest is retried next poll.
            let overlap = lines.len() - fresh.len();
            let end = (overlap + count).min(lines.len());
            self.observed_tail = lines[..end].to_vec();
        }
        taken
    }

    /// Records why the last stream read failed and keeps buffered lines.
    pub fn fail(&mut self, error: impl Into<String>) {
        self.error = Some(error.into());
    }
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Escapes `text` and wraps every case-insensitive, non-overlapping match of `query` in `<mark>`.
///
/// An empty or whitespace-only query returns the escaped text unchanged. Matching works on
/// characters, so non-ASCII text is never split through the middle of a codepoint.
pub fn mark_matches(text: &str, query: &str) -> String {
    let query = query.trim();
    if query.is_empty() {
        return escape_html(text);
    }
    let lowered = |ch: char| ch.to_lowercase().next().unwrap_or(ch);
    let hay: Vec<char> = text.chars().collect();
    let needle: Vec<char> = query.chars().map(lowered).collect();
    if needle.is_empty() || needle.len() > hay.len() {
        return escape_html(text);
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut at = 0;
    while at < hay.len() {
        let found = at + needle.len() <= hay.len()
            && (0..needle.len()).all(|offset| lowered(hay[at + offset]) == needle[offset]);
        if found {
            out.push_str("<mark>");
            for ch in &hay[at..at + needle.len()] {
                out.push_str(&escape_html(&ch.to_string()));
            }
            out.push_str("</mark>");
            at += needle.len();
        } else {
            out.push_str(&escape_html(&hay[at].to_string()));
            at += 1;
        }
    }
    out
}

fn filename_slug(name: &str) -> String {
    name.chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

/// A tab in the bottom dock: the cluster terminal, an extra shell, or a log pane.
///
/// Terminal indices are `0` for the primary (cluster) terminal and `1..=extra_terms.len()` for
/// extra real terminals. Log indices are positions in [`LogDock::panes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockTabRef {
    Terminal(usize),
    Log(usize),
}

/// One extra terminal tab (a new shell or a shell attached to a pod).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockTerminal {
    /// Label shown on the tab, e.g. `Terminal 2` or `sh · api`.
    pub label: String,
    /// The real terminal model, independent of the primary terminal.
    pub pane: TermPane,
    /// The pod this shell belongs to, if it was opened for a pod; `None` for a plain new terminal.
    pub pod: Option<String>,
    /// The container this shell targets, when it was opened from a per-container menu entry.
    pub container: Option<String>,
}

/// View-ready state for one tab strip entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockTabInfo {
    pub id: DockTabRef,
    pub tab: DockTab,
    pub label: String,
    /// This is the dock's active tab (its pane receives toolbar/keyboard actions).
    pub active: bool,
    /// This tab is currently shown in the dock body (in a split, two tabs are shown).
    pub shown: bool,
    /// The focused pane's tab; equals `active` today, kept explicit for pane styling.
    pub focused: bool,
    /// A log pane that is not pinned: the next open replaces it.
    pub temporary: bool,
    /// A pinned log pane; terminals are never pinned/temporary.
    pub pinned: bool,
    /// The terminal tab (primary or extra) has a run in flight.
    pub busy: bool,
    /// The tab shows its own close control.
    pub closable: bool,
    /// 1-based pane number when split across two visible panes.
    pub pane_number: Option<usize>,
}

/// Which kind of entry the add-tab menu will insert.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AddMenuMode {
    /// Add a log pane tab.
    #[default]
    Logs,
    /// Add a shell terminal tab for the chosen pod.
    Shell,
}

/// One real, selectable workload entry in the add-tab menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddMenuRow {
    /// Stable choice id.
    pub id: String,
    /// Id of the target pod choice opened for logs or shell.
    pub pod_id: String,
    /// Mockup kind label heading the group (`Pods`, `Deployments`, ...).
    pub group: String,
    /// Display name: workload name, or pod name for pod rows.
    pub label: String,
    /// Secondary line: subtitle, or namespace when no subtitle is set.
    pub detail: String,
    /// Optional status pill text.
    pub status: Option<String>,
    pub namespace: String,
    pub containers: Vec<String>,
}

/// Add-tab menu state. Kept in [`LogDock`] so filter, mode and selection survive re-renders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddTabMenu {
    pub open: bool,
    /// Search text; matches pod name, namespace, container, group and detail, case-insensitively.
    pub query: String,
    pub mode: AddMenuMode,
    /// Index into the currently filtered rows; reset to 0 when the query or mode changes.
    pub selected: usize,
}

/// Keys the add-tab menu understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddMenuKey {
    Up,
    Down,
    Enter,
    Escape,
    Tab,
}

/// Result of one add-tab menu key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddMenuOutcome {
    /// The key moved the selection.
    Moved,
    /// Tab toggled Logs/Shell mode.
    ToggleMode,
    /// Escape closed the menu.
    Close,
    /// Enter chose a real workload row.
    Pick(AddMenuRow),
    /// Nothing changed (e.g. Enter on an empty filtered list).
    Ignore,
}

impl AddTabMenu {
    /// Replaces the filter text and resets the selection to the first matching row.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
        self.selected = 0;
    }

    /// Sets Logs/Shell mode, resetting the selection when mode actually changes.
    pub fn set_mode(&mut self, mode: AddMenuMode) {
        if self.mode != mode {
            self.mode = mode;
            self.selected = 0;
        }
    }

    /// Toggles between Logs and Shell modes.
    pub fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            AddMenuMode::Logs => AddMenuMode::Shell,
            AddMenuMode::Shell => AddMenuMode::Logs,
        };
        self.selected = 0;
    }

    /// Real entries from `choices`, grouped by workload kind label.
    ///
    /// Group order follows first appearance in `choices`; an empty query caps each group at four
    /// rows, while a query filters case-insensitively with no cap. No fake rows are synthesized.
    pub fn rows(&self, choices: &[PodChoice]) -> Vec<AddMenuRow> {
        let needle = self.query.trim().to_lowercase();
        let mut groups: Vec<(String, Vec<AddMenuRow>)> = Vec::new();
        for choice in choices {
            let kind = choice.workload_kind.trim();
            let group = if kind.is_empty() {
                "Pods".to_string()
            } else {
                kind.to_string()
            };
            let label = if choice.workload_name.trim().is_empty() {
                choice.name.clone()
            } else {
                choice.workload_name.clone()
            };
            let detail = if choice.subtitle.is_empty() {
                choice.namespace.clone()
            } else {
                choice.subtitle.clone()
            };
            let row = AddMenuRow {
                id: choice.id.clone(),
                pod_id: choice.id.clone(),
                group: group.clone(),
                label,
                detail,
                status: choice.status.clone(),
                namespace: choice.namespace.clone(),
                containers: choice.containers.clone(),
            };
            let haystack = format!(
                "{} {} {} {} {} {}",
                row.label,
                choice.name,
                row.namespace,
                row.group,
                row.detail,
                row.containers.join(" ")
            )
            .to_lowercase();
            if !needle.is_empty() && !haystack.contains(&needle) {
                continue;
            }
            match groups.iter_mut().find(|(heading, _)| *heading == group) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((group, vec![row])),
            }
        }
        groups
            .into_iter()
            .flat_map(|(_, rows)| {
                if needle.is_empty() {
                    rows.into_iter().take(4).collect::<Vec<_>>()
                } else {
                    rows
                }
            })
            .collect()
    }

    /// The currently selected real row, if the filtered list is non-empty.
    pub fn selected_row(&self, choices: &[PodChoice]) -> Option<AddMenuRow> {
        self.rows(choices).into_iter().nth(self.selected)
    }

    /// Applies one keyboard action over the filtered rows.
    ///
    /// Up/Down wrap around the filtered rows; Enter picks the selected row (or ignores on an
    /// empty list); Escape closes the menu; Tab toggles Logs/Shell mode.
    pub fn handle_key(&mut self, key: AddMenuKey, choices: &[PodChoice]) -> AddMenuOutcome {
        let rows = self.rows(choices);
        match key {
            AddMenuKey::Up => {
                if rows.is_empty() {
                    return AddMenuOutcome::Ignore;
                }
                self.selected = if self.selected == 0 {
                    rows.len() - 1
                } else {
                    self.selected.min(rows.len() - 1) - 1
                };
                AddMenuOutcome::Moved
            }
            AddMenuKey::Down => {
                if rows.is_empty() {
                    return AddMenuOutcome::Ignore;
                }
                let last = rows.len() - 1;
                self.selected = if self.selected >= last {
                    0
                } else {
                    self.selected + 1
                };
                AddMenuOutcome::Moved
            }
            AddMenuKey::Enter => match rows.get(self.selected).cloned() {
                Some(row) => AddMenuOutcome::Pick(row),
                None => AddMenuOutcome::Ignore,
            },
            AddMenuKey::Escape => {
                self.open = false;
                AddMenuOutcome::Close
            }
            AddMenuKey::Tab => {
                self.toggle_mode();
                AddMenuOutcome::ToggleMode
            }
        }
    }
}

/// Which element currently owns keyboard focus, for the global dock shortcut guard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockFocus {
    #[default]
    Elsewhere,
    Input,
    Textarea,
    Editable,
    Terminal,
}

impl DockFocus {
    /// Editable fields and terminal panes own Ctrl+` themselves (or swallow it).
    pub fn swallows_dock_shortcut(self) -> bool {
        !matches!(self, DockFocus::Elsewhere)
    }
}

/// Whether Ctrl+` should toggle the dock for this focus.
pub fn dock_toggle_allowed(focus: DockFocus) -> bool {
    !focus.swallows_dock_shortcut()
}

/// Whether a keyboard event is the dock's Ctrl+` shortcut (control + backquote, no other modifiers).
///
/// Shift is tolerated because some layouts report the backquote key with Shift for `~`, while
/// Alt/Meta chords stay reserved for the desktop. Matching accepts either the logical key or the
/// physical code so both browser and desktop event shapes work.
pub fn is_dock_toggle_key(ctrl: bool, key: &str, code: &str) -> bool {
    ctrl && (key == "`" || code == "Backquote")
}

/// Whether a keyboard event should toggle the dock: the Ctrl+` chord and a non-editable,
/// non-terminal focus target.
pub fn dock_toggle_shortcut(ctrl: bool, key: &str, code: &str, focus: DockFocus) -> bool {
    is_dock_toggle_key(ctrl, key, code) && dock_toggle_allowed(focus)
}

/// Moves `from` to `to` inside `items`, clamping `to` to the last position; returns whether the
/// list changed. Pure drag-reorder primitive shared by tabs and panes.
pub fn reorder_item<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if items.len() < 2 || from >= items.len() {
        return false;
    }
    let to = to.min(items.len() - 1);
    if from == to {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

/// Target index for a keyboard tab move (Left/Right or Arrow keys), or `None` at the edge.
pub fn keyboard_move_target(at: usize, len: usize, backwards: bool) -> Option<usize> {
    if at >= len || len < 2 {
        return None;
    }
    if backwards {
        at.checked_sub(1)
    } else {
        (at + 1 < len).then_some(at + 1)
    }
}

/// Final index for dropping the tab at `from` on the tab at `target` (`after` = its trailing half).
///
/// Returns `None` when the tab would not move. [`LogDock::move_tab`] takes this final index, so
/// the drop-before/drop-after hints and the actual insertion agree.
pub fn reorder_destination(from: usize, target: usize, after: bool, len: usize) -> Option<usize> {
    if from >= len || target >= len || from == target {
        return None;
    }
    let to = if from < target && !after {
        target - 1
    } else if from > target && after {
        target + 1
    } else {
        target
    };
    (to != from).then_some(to.min(len.saturating_sub(1)))
}

/// Rewrites stored tab refs after `removed` is deleted. Log indices and extra terminal indices
/// collapse down by one; the primary terminal (`Terminal(0)`) is only dropped, because extras keep
/// their numbering relative to it.
fn remap_removed_tab(refs: &[DockTabRef], removed: DockTabRef) -> Vec<DockTabRef> {
    let mut out = Vec::new();
    for id in refs {
        let mapped = match (*id, removed) {
            (DockTabRef::Log(j), DockTabRef::Log(at)) if j == at => None,
            (DockTabRef::Log(j), DockTabRef::Log(at)) if j > at => Some(DockTabRef::Log(j - 1)),
            (DockTabRef::Terminal(j), DockTabRef::Terminal(at)) if j == at && at > 0 => None,
            (DockTabRef::Terminal(j), DockTabRef::Terminal(at)) if j > at && at > 0 => {
                Some(DockTabRef::Terminal(j - 1))
            }
            (id, _) => Some(id),
        };
        if let Some(mapped) = mapped {
            if !out.contains(&mapped) {
                out.push(mapped);
            }
        }
    }
    out
}

/// Browser session-storage key under which the dock serializes its tab order.
pub const DOCK_TAB_ORDER_KEY: &str = "openkite.dock.tab_order";

/// Encodes tab refs as a stable, comma-separated session-storage value (`t0,l2`).
pub fn encode_tab_order(tabs: &[DockTabRef]) -> String {
    tabs.iter()
        .map(|id| match id {
            DockTabRef::Terminal(index) => format!("t{index}"),
            DockTabRef::Log(index) => format!("l{index}"),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Decodes [`encode_tab_order`]; malformed entries make the whole value `None` so a bad stored
/// value falls back to natural tab order instead of partially reshuffling the strip.
pub fn decode_tab_order(raw: &str) -> Option<Vec<DockTabRef>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let mut order = Vec::new();
    for part in raw.split(',') {
        let (tag, digits) = part.split_at(part.len().min(1));
        let index = digits.parse::<usize>().ok()?;
        let id = match tag {
            "t" => DockTabRef::Terminal(index),
            "l" => DockTabRef::Log(index),
            _ => return None,
        };
        if !order.contains(&id) {
            order.push(id);
        }
    }
    Some(order)
}

/// Index a log tab occupies after `reorder_item(items, from, to)` moved it.
fn log_index_after_move(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < to && index > from && index <= to {
        index - 1
    } else if to < from && index >= to && index < from {
        index + 1
    } else {
        index
    }
}

/// Which surface the dock body shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DockTab {
    /// The pod log panes.
    #[default]
    Logs,
    /// The terminal pane.
    Terminal,
}

/// What a dock control asks the caller to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockAction {
    Toggle,
    Close,
    Focus(usize),
    ToggleFollow,
    TogglePause,
    ToggleTimestamps,
    TogglePin,
    SetFilter(String),
    SetContainer(String),
    Clear,
    Split,
    Merge,
    PickPod(String),
    /// Add a log pane for a pod from the picker without replacing the focused pane.
    AddPane(String),
    /// Close the pane at this index; closing the last log pane closes the dock.
    ClosePane(usize),
    /// Swap the two split panes (or the focused pane with its neighbour).
    SwapPanes,
    /// Move a pane from one tab position to another.
    MovePane {
        from: usize,
        to: usize,
    },
    /// Show the log panes.
    ShowLogs,
    /// Show the terminal, opening the dock if it is shut.
    ShowTerminal,
    /// Close the terminal tab: clear the terminal and return to the log panes.
    CloseTerminal,
    /// A terminal control intent.
    Term(TermAction),
    /// Make a tab active (click on the tab strip). In a split, a tab not already visible replaces
    /// the focused split slot, matching the mockup's `showTab`.
    FocusTab(DockTabRef),
    /// Close one tab from the strip. Closing the last tab closes the dock.
    CloseTab(DockTabRef),
    /// Close one visible split pane without removing its tab from the strip.
    CloseSplitPane(DockTabRef),
    /// Move a tab from one strip position to another; indices are into [`LogDock::tabs`].
    MoveTab {
        from: usize,
        to: usize,
    },
    /// Add a new real terminal tab (primary cluster terminal stays tab 0).
    NewTerminal,
    /// Add or focus a real shell terminal for this pod id from the choices.
    OpenShell(String),
    /// Add or focus a real shell terminal targeting one specific container of this pod.
    OpenShellIn {
        pod_id: String,
        container: String,
    },
    /// Drop a dragged tab onto one half of the dock body (0 = start half, 1 = end half).
    /// Splits when one pane is visible, swaps/replaces the slot when split.
    DropTabOnPane {
        tab: DockTabRef,
        zone: usize,
    },
    /// Restores the strip order read from browser session storage.
    RestoreTabOrder(Vec<DockTabRef>),
    OpenAddMenu,
    CloseAddMenu,
    SetAddMenuQuery(String),
    SetAddMenuMode(AddMenuMode),
    AddMenuKey(AddMenuKey),
    /// Pick the filtered add-menu row at this index (mouse click).
    PickAddMenuRow(usize),
    /// Move the add-menu selection to this filtered row index (pointer hover).
    SelectAddMenuRow(usize),
    /// Toggle the "Previous" log tool on the focused pane.
    TogglePrevious,
    /// Move the search-hit selection one hit older.
    PreviousHit,
    /// Move the search-hit selection one hit newer.
    NextHit,
    /// Toggle highlight-lines mode on the focused pane.
    ToggleHighlightMode,
    /// Toggle the highlight mark on a buffered line (used while highlight mode is on).
    HighlightLine(u64),
}

/// The dock: one or two visible panes plus the state that decides which of them is being edited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogDock {
    pub open: bool,
    pub panes: Vec<LogPane>,
    /// Index of the pane the toolbar acts on; always in range while `panes` is non-empty.
    pub focused: usize,
    /// Pods offered by the picker, in the order the caller supplied them.
    pub choices: Vec<PodChoice>,
    /// Log panes or the terminal.
    pub tab: DockTab,
    /// The primary (cluster) terminal pane, independent of the log panes' focus.
    pub term: TermPane,
    /// Extra real terminals opened from the add-tab menu (tab refs `Terminal(1..=len)`).
    pub extra_terms: Vec<DockTerminal>,
    /// Index into terminal tabs: `0` = primary terminal, `n` = `extra_terms[n - 1]`.
    pub focused_term: usize,
    /// Explicit tab order; empty means natural order (primary, extras, logs). Kept normalized by
    /// [`Self::tabs`] — removed tabs are dropped and new tabs append at the end.
    pub tab_order: Vec<DockTabRef>,
    /// Two visible tabs when split across arbitrary tabs (e.g. terminal + log). Empty means the
    /// legacy log-pane split (`panes.len() > 1`) or the single active tab.
    pub split_view: Vec<DockTabRef>,
    /// Whether the primary terminal tab was closed via [`DockAction::ShowTerminal`] / close. It is
    /// restored by showing the terminal again.
    pub primary_closed: bool,
    /// Add-tab menu state (open/query/mode/selection).
    pub add_menu: AddTabMenu,
    /// Monotonic counter for `Terminal N` labels.
    pub terminal_seq: u32,
}

impl LogDock {
    /// A dock whose terminal prompt names the console's own cluster context and namespace.
    ///
    /// The caller already holds both for the dock header, so the prompt is derived from the same
    /// values instead of being written here.
    pub fn for_context(context: &str, namespace: &str) -> Self {
        let mut dock = Self::default();
        dock.set_context(context, namespace);
        dock
    }

    /// Re-derives the terminal prompt after the console switches context or namespace.
    pub fn set_context(&mut self, context: &str, namespace: &str) {
        let prompt = format!("{context}:{namespace}$");
        self.term.set_prompt(prompt.clone());
        for extra in &mut self.extra_terms {
            extra.pane.set_prompt(prompt.clone());
        }
    }

    /// Default log pane used when the dock has none: the picker's first pod, or a placeholder.
    fn default_log_pane(&self) -> LogPane {
        LogPane::new(
            self.choices
                .first()
                .cloned()
                .unwrap_or_else(|| PodChoice::new("pod/", "-", "-")),
        )
    }

    /// Makes sure the dock has at least one log pane, returning whether one was added.
    fn ensure_log_pane(&mut self) -> bool {
        if !self.panes.is_empty() {
            return false;
        }
        let pane = self.default_log_pane();
        self.panes.push(pane);
        self.focused = 0;
        true
    }

    /// Clears the terminal and settles the dock on the log tab.
    fn close_terminal(&mut self) {
        self.term.reset();
        self.focused_term = 0;
        self.tab = DockTab::Logs;
    }

    /// Switches the dock body, returning whether the visible surface changed.
    fn show_tab(&mut self, tab: DockTab) -> bool {
        if self.tab == tab {
            return false;
        }
        self.tab = tab;
        true
    }

    /// Whether two panes are on screen; the ticket caps the visible split at two.
    pub fn split(&self) -> bool {
        !self.split_view.is_empty() || (self.tab == DockTab::Logs && self.panes.len() > 1)
    }

    /// The pane the toolbar and keyboard act on, if any.
    pub fn focused_pane(&self) -> Option<&LogPane> {
        self.panes.get(self.focused)
    }

    /// Mutable form of [`Self::focused_pane`].
    pub fn focused_pane_mut(&mut self) -> Option<&mut LogPane> {
        let at = self.focused;
        self.panes.get_mut(at)
    }

    /// The terminal pane keyboard/terminal actions currently target.
    pub fn active_terminal(&self) -> &TermPane {
        if self.focused_term == 0 {
            &self.term
        } else {
            self.extra_terms
                .get(self.focused_term - 1)
                .map(|extra| &extra.pane)
                .unwrap_or(&self.term)
        }
    }

    /// Mutable form of [`Self::active_terminal`].
    pub fn active_terminal_mut(&mut self) -> &mut TermPane {
        let at = self.focused_term;
        if at == 0 {
            &mut self.term
        } else if let Some(extra) = self.extra_terms.get_mut(at - 1) {
            &mut extra.pane
        } else {
            &mut self.term
        }
    }

    fn tab_valid(&self, id: DockTabRef) -> bool {
        match id {
            DockTabRef::Terminal(0) => !self.primary_closed,
            DockTabRef::Terminal(index) => index <= self.extra_terms.len(),
            DockTabRef::Log(index) => index < self.panes.len(),
        }
    }

    fn natural_tabs(&self) -> Vec<DockTabRef> {
        let mut tabs = Vec::new();
        if !self.primary_closed {
            tabs.push(DockTabRef::Terminal(0));
        }
        for index in 1..=self.extra_terms.len() {
            tabs.push(DockTabRef::Terminal(index));
        }
        for index in 0..self.panes.len() {
            tabs.push(DockTabRef::Log(index));
        }
        tabs
    }

    /// Every tab in strip order, normalized against the live panes/terminals.
    pub fn tabs(&self) -> Vec<DockTabRef> {
        if self.tab_order.is_empty() {
            return self.natural_tabs();
        }
        let mut tabs: Vec<DockTabRef> = Vec::new();
        for id in &self.tab_order {
            if self.tab_valid(*id) && !tabs.contains(id) {
                tabs.push(*id);
            }
        }
        for id in self.natural_tabs() {
            if !tabs.contains(&id) {
                tabs.push(id);
            }
        }
        tabs
    }

    fn materialize_tabs(&mut self) -> Vec<DockTabRef> {
        let order = self.tabs();
        self.tab_order = order.clone();
        order
    }

    /// The tab whose pane is active/focused, if any.
    pub fn active_tab(&self) -> Option<DockTabRef> {
        match self.tab {
            DockTab::Terminal => {
                let at = self.focused_term;
                if at == 0 {
                    (!self.primary_closed).then_some(DockTabRef::Terminal(0))
                } else if at <= self.extra_terms.len() {
                    Some(DockTabRef::Terminal(at))
                } else {
                    None
                }
            }
            DockTab::Logs => {
                (self.focused < self.panes.len()).then_some(DockTabRef::Log(self.focused))
            }
        }
    }

    /// Tabs currently shown in the dock body: two when split, otherwise the active tab.
    pub fn visible_tabs(&self) -> Vec<DockTabRef> {
        if !self.split_view.is_empty() {
            let mut shown = Vec::new();
            for id in &self.split_view {
                if self.tab_valid(*id) && !shown.contains(id) {
                    shown.push(*id);
                }
            }
            if !shown.is_empty() {
                return shown;
            }
        }
        if self.tab == DockTab::Logs && self.panes.len() > 1 {
            if self.panes.len() == 2 {
                return (0..self.panes.len()).map(DockTabRef::Log).collect();
            }
            let active = DockTabRef::Log(self.focused.min(self.panes.len() - 1));
            let other = (0..self.panes.len())
                .map(DockTabRef::Log)
                .find(|id| *id != active)
                .unwrap_or(active);
            return vec![active, other];
        }
        self.active_tab().into_iter().collect()
    }

    /// View-ready tab strip: labels, active/focused/temp styles, pane numbers and close hints.
    pub fn tab_strip(&self) -> Vec<DockTabInfo> {
        let active = self.active_tab();
        let visible = self.visible_tabs();
        let pane_count = visible.len();
        self.tabs()
            .into_iter()
            .map(|id| {
                let (tab, label, temporary, pinned, busy) = match id {
                    DockTabRef::Terminal(0) => (
                        DockTab::Terminal,
                        "Terminal".to_string(),
                        false,
                        false,
                        self.term.busy(),
                    ),
                    DockTabRef::Terminal(index) => {
                        let extra = &self.extra_terms[index - 1];
                        (
                            DockTab::Terminal,
                            extra.label.clone(),
                            false,
                            false,
                            extra.pane.busy(),
                        )
                    }
                    DockTabRef::Log(index) => {
                        let pane = &self.panes[index];
                        (
                            DockTab::Logs,
                            pane.pod.tab_label(),
                            !pane.pinned,
                            pane.pinned,
                            false,
                        )
                    }
                };
                let is_active = active == Some(id);
                let pane_number = if pane_count > 1 {
                    visible
                        .iter()
                        .position(|shown| *shown == id)
                        .map(|at| at + 1)
                } else {
                    None
                };
                DockTabInfo {
                    id,
                    tab,
                    label,
                    active: is_active,
                    shown: visible.contains(&id),
                    focused: is_active,
                    temporary,
                    pinned,
                    busy,
                    closable: true,
                    pane_number,
                }
            })
            .collect()
    }

    /// Number of tabs in the strip.
    pub fn tab_count(&self) -> usize {
        self.tabs().len()
    }

    /// Tabs beyond the first, shown as the dock handle's count badge.
    pub fn extra_tab_count(&self) -> usize {
        self.tab_count().saturating_sub(1)
    }

    /// Badge count for the floating dock handle.
    pub fn dock_handle_badge(&self) -> usize {
        self.extra_tab_count()
    }

    /// Real filtered rows offered by the add-tab menu.
    pub fn add_menu_rows(&self) -> Vec<AddMenuRow> {
        self.add_menu.rows(&self.choices)
    }

    /// The add-tab menu's selected real row.
    pub fn selected_add_row(&self) -> Option<AddMenuRow> {
        self.add_menu.selected_row(&self.choices)
    }

    fn activate_tab(&mut self, id: DockTabRef) -> bool {
        if !self.tab_valid(id) {
            return false;
        }
        let was_open = self.open;
        let was_tab = self.tab;
        let was_focused = self.focused;
        let was_term = self.focused_term;
        match id {
            DockTabRef::Terminal(index) => {
                self.tab = DockTab::Terminal;
                self.focused_term = index;
            }
            DockTabRef::Log(index) => {
                self.tab = DockTab::Logs;
                self.focused = index;
            }
        }
        self.open = true;
        was_open != self.open
            || was_tab != self.tab
            || was_focused != self.focused
            || was_term != self.focused_term
    }

    /// Focuses a tab; when split, a tab not already shown takes the focused split slot.
    pub fn focus_tab(&mut self, id: DockTabRef) -> bool {
        if !self.tab_valid(id) {
            return false;
        }
        if !self.split_view.is_empty() && !self.split_view.contains(&id) {
            if let Some(old) = self.active_tab() {
                if let Some(slot) = self.split_view.iter().position(|shown| *shown == old) {
                    self.split_view[slot] = id;
                } else {
                    self.split_view[0] = id;
                }
            } else {
                self.split_view[0] = id;
            }
        }
        self.activate_tab(id)
    }

    fn remap_order_after_remove(&mut self, removed: DockTabRef) {
        if !self.tab_order.is_empty() {
            self.tab_order = remap_removed_tab(&self.tab_order, removed);
        }
        if !self.split_view.is_empty() {
            self.split_view = remap_removed_tab(&self.split_view, removed);
            if self.split_view.len() < 2 {
                self.split_view.clear();
            }
        }
    }

    fn close_log_pane(&mut self, at: usize) -> bool {
        if at >= self.panes.len() {
            return false;
        }
        self.panes.remove(at);
        self.remap_order_after_remove(DockTabRef::Log(at));
        if self.panes.is_empty() {
            self.focused = 0;
            self.split_view.clear();
            // Closing the last log tab while the primary terminal tab is active must leave the
            // dock open on that terminal; only an actively-closed dock resets the terminal.
            if self.tab == DockTab::Terminal && !self.primary_closed {
                return true;
            }
            if self.extra_terms.is_empty() {
                self.open = false;
                self.tab = DockTab::Logs;
                self.focused_term = 0;
                self.term.reset();
            } else {
                self.open = true;
                self.tab = DockTab::Terminal;
                self.focused_term = if self.primary_closed { 1 } else { 0 };
            }
        } else {
            self.focused = self.focused.min(self.panes.len() - 1);
        }
        true
    }

    /// Close one tab. Closing the last remaining tab closes the dock.
    pub fn close_tab(&mut self, id: DockTabRef) -> bool {
        match id {
            DockTabRef::Log(index) if index < self.panes.len() => self.close_log_pane(index),
            DockTabRef::Terminal(0) if !self.primary_closed => {
                let active_primary = self.tab == DockTab::Terminal && self.focused_term == 0;
                self.primary_closed = true;
                self.term.reset();
                self.remap_order_after_remove(DockTabRef::Terminal(0));
                let has_logs = !self.panes.is_empty();
                let has_extras = !self.extra_terms.is_empty();
                if active_primary {
                    if has_logs {
                        self.tab = DockTab::Logs;
                        self.focused = self.focused.min(self.panes.len() - 1);
                        self.focused_term = 0;
                    } else if has_extras {
                        self.tab = DockTab::Terminal;
                        self.focused_term = 1;
                    } else {
                        self.open = false;
                        self.tab = DockTab::Logs;
                        self.focused_term = 0;
                    }
                } else if self.tab == DockTab::Terminal && self.focused_term == 0 {
                    if has_extras {
                        self.focused_term = 1;
                    } else if has_logs {
                        self.tab = DockTab::Logs;
                        self.focused = self.focused.min(self.panes.len() - 1);
                    } else {
                        self.open = false;
                        self.tab = DockTab::Logs;
                    }
                }
                true
            }
            DockTabRef::Terminal(index) if index > 0 && index <= self.extra_terms.len() => {
                self.extra_terms.remove(index - 1);
                self.remap_order_after_remove(DockTabRef::Terminal(index));
                if self.focused_term == index {
                    self.focused_term = if index > 1 {
                        index - 1
                    } else if !self.primary_closed {
                        0
                    } else if !self.extra_terms.is_empty() {
                        self.extra_terms.len()
                    } else {
                        0
                    };
                } else if self.focused_term > index {
                    self.focused_term -= 1;
                }
                if self.tab == DockTab::Terminal && self.primary_closed && self.focused_term == 0 {
                    if !self.extra_terms.is_empty() {
                        self.focused_term = 1;
                    } else if !self.panes.is_empty() {
                        self.tab = DockTab::Logs;
                        self.focused = self.focused.min(self.panes.len() - 1);
                    } else {
                        self.open = false;
                        self.tab = DockTab::Logs;
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Closes one visible split pane, keeping its tab in the strip.
    pub fn close_split_pane(&mut self, id: DockTabRef) -> bool {
        if self.split_view.is_empty() && self.tab == DockTab::Logs && self.panes.len() > 1 {
            if let DockTabRef::Log(index) = id {
                return self.close_log_pane(index);
            }
        }
        if self.split_view.len() < 2 || !self.split_view.contains(&id) {
            return false;
        }
        let other = self.split_view.iter().copied().find(|shown| *shown != id);
        let closing_active = self.active_tab() == Some(id);
        self.split_view.clear();
        if closing_active {
            if let Some(other) = other {
                self.activate_tab(other);
            }
        }
        true
    }

    /// Reorders the full tab strip by moving `from` to `to`.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        let mut order = self.materialize_tabs();
        if !reorder_item(&mut order, from, to) {
            return false;
        }
        self.tab_order = order;
        true
    }

    /// Keyboard tab reorder: moves the tab at `at` one place left/right. Returns whether it moved.
    pub fn move_tab_by_key(&mut self, at: usize, backwards: bool) -> bool {
        let Some(to) = keyboard_move_target(at, self.tabs().len(), backwards) else {
            return false;
        };
        self.move_tab(at, to)
    }

    fn push_extra_terminal(
        &mut self,
        label: String,
        pod: Option<String>,
        container: Option<String>,
    ) -> usize {
        let pane = TermPane::new(self.term.prompt().to_string());
        self.extra_terms.push(DockTerminal {
            label,
            pane,
            pod,
            container,
        });
        let index = self.extra_terms.len();
        if !self.tab_order.is_empty() && !self.tab_order.contains(&DockTabRef::Terminal(index)) {
            self.tab_order.push(DockTabRef::Terminal(index));
        }
        index
    }

    /// Opens a fresh real terminal tab and focuses it.
    pub fn new_terminal(&mut self) -> bool {
        self.terminal_seq += 1;
        let index =
            self.push_extra_terminal(format!("Terminal {}", self.terminal_seq + 1), None, None);
        self.open = true;
        self.tab = DockTab::Terminal;
        self.focused_term = index;
        true
    }

    /// Applies one add-menu pick: closes the menu and opens logs or a shell for the target pod.
    fn pick_add_menu_row(&mut self, row: &AddMenuRow) -> bool {
        let mode = self.add_menu.mode;
        self.add_menu.open = false;
        match mode {
            AddMenuMode::Logs => self.add_pane_for_id(&row.pod_id),
            AddMenuMode::Shell => self.open_shell(&row.pod_id),
        }
    }

    fn add_pane_for_id(&mut self, pod_id: &str) -> bool {
        let Some(pod) = self
            .choices
            .iter()
            .find(|choice| choice.id == pod_id)
            .cloned()
        else {
            return false;
        };
        if let Some(at) = self.panes.iter().position(|pane| pane.pod.id == pod.id) {
            return self.focus_tab(DockTabRef::Log(at));
        }
        self.panes.push(LogPane::new(pod));
        let at = self.panes.len() - 1;
        if !self.tab_order.is_empty() && !self.tab_order.contains(&DockTabRef::Log(at)) {
            self.tab_order.push(DockTabRef::Log(at));
        }
        let _ = self.focus_tab(DockTabRef::Log(at));
        true
    }

    /// The pod and optional container a focused extra terminal tab targets, if it is pod-bound.
    ///
    /// The network edge uses this to send the per-container shell to the container chosen in
    /// the add-tab menu instead of the pod's default container.
    pub fn active_terminal_choice(&self) -> Option<(PodChoice, Option<String>)> {
        if self.focused_term == 0 {
            return None;
        }
        let extra = self.extra_terms.get(self.focused_term - 1)?;
        let pod_id = extra.pod.as_deref()?;
        let choice = self
            .choices
            .iter()
            .find(|choice| choice.id == pod_id)?
            .clone();
        Some((choice, extra.container.clone()))
    }

    /// Opens (or focuses) a real shell terminal for a pod from the choices.
    pub fn open_shell(&mut self, pod_id: &str) -> bool {
        self.open_shell_in(pod_id, None)
    }

    /// Opens (or focuses) the shell for a pod, defaulting to its first container.
    pub fn open_shell_in(&mut self, pod_id: &str, container: Option<&str>) -> bool {
        let Some(pod) = self
            .choices
            .iter()
            .find(|choice| choice.id == pod_id)
            .cloned()
        else {
            return false;
        };
        let requested = container
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        if let Some(name) = &requested {
            if !pod.containers.is_empty() && !pod.containers.iter().any(|item| item == name) {
                return false;
            }
        }
        let target = requested
            .clone()
            .or_else(|| pod.containers.first().cloned());
        if let Some(pos) = self.extra_terms.iter().position(|extra| {
            extra.pod.as_deref() == Some(pod.id.as_str()) && extra.container == target
        }) {
            self.open = true;
            self.tab = DockTab::Terminal;
            self.focused_term = pos + 1;
            return true;
        }
        let label = match &requested {
            Some(name) => format!("sh · {} · {}", pod.name, name),
            None => format!("sh · {}", pod.name),
        };
        let index = self.push_extra_terminal(label, Some(pod.id), target);
        self.open = true;
        self.tab = DockTab::Terminal;
        self.focused_term = index;
        true
    }

    /// Restores a strip order, e.g. from browser session storage. Invalid-for-now refs are kept
    /// so a tab recreated later can return to its saved slot; [`Self::tabs`] still skips them.
    pub fn set_tab_order(&mut self, order: Vec<DockTabRef>) -> bool {
        let mut clean = Vec::new();
        for id in order {
            if !clean.contains(&id) {
                clean.push(id);
            }
        }
        if self.tab_order == clean {
            return false;
        }
        self.tab_order = clean;
        true
    }

    /// Drops a dragged tab onto half of the dock body: splits a single view, or swaps/replaces
    /// one slot of an existing split. Returns whether the layout changed.
    pub fn drop_tab_on_pane(&mut self, tab: DockTabRef, zone: usize) -> bool {
        if !self.tab_valid(tab) || zone > 1 {
            return false;
        }
        let zone = zone.min(1);
        if self.split() {
            let mut slots = self.visible_tabs();
            if slots.len() < 2 {
                return false;
            }
            if slots.get(zone) == Some(&tab) {
                return self.activate_tab(tab);
            }
            let before = self.split_view.clone();
            if let Some(at) = slots.iter().position(|shown| *shown == tab) {
                slots.swap(at, zone);
            } else {
                slots[zone] = tab;
            }
            self.split_view = slots.into_iter().take(2).collect();
            self.open = true;
            let activated = self.activate_tab(tab);
            return before != self.split_view || activated;
        }
        let mut other = self
            .visible_tabs()
            .into_iter()
            .find(|shown| *shown != tab)
            .or_else(|| self.tabs().into_iter().find(|shown| *shown != tab));
        if other.is_none() {
            self.new_terminal();
            other = Some(DockTabRef::Terminal(self.extra_terms.len()));
        }
        let Some(other) = other else {
            return false;
        };
        let before = self.split_view.clone();
        self.split_view = if zone == 0 {
            vec![tab, other]
        } else {
            vec![other, tab]
        };
        self.open = true;
        let activated = self.activate_tab(tab);
        before != self.split_view || activated
    }

    /// Opens `pod`, replacing an unpinned temporary pane or adding a new tab when all are pinned.
    pub fn open_pod(&mut self, pod: PodChoice) -> &mut LogPane {
        self.open = true;
        self.tab = DockTab::Logs;
        let preferred = if self
            .panes
            .get(self.focused)
            .is_some_and(|pane| !pane.pinned)
        {
            Some(self.focused)
        } else {
            self.panes.iter().position(|pane| !pane.pinned)
        };
        if let Some(at) = preferred {
            self.focused = at;
            self.panes[at].retarget(pod);
        } else {
            let previous_focus = self.focused;
            self.panes.push(LogPane::new(pod));
            let at = self.panes.len() - 1;
            if !self.tab_order.is_empty() && !self.tab_order.contains(&DockTabRef::Log(at)) {
                self.tab_order.push(DockTabRef::Log(at));
            }
            self.focused = at;
            if self.panes.len() > 2 && self.split_view.is_empty() {
                self.split_view = vec![
                    DockTabRef::Log(at),
                    DockTabRef::Log(previous_focus.min(self.panes.len() - 2)),
                ];
            }
        }
        &mut self.panes[self.focused]
    }

    /// Replaces the choices the pod picker shows.
    pub fn set_choices(&mut self, choices: Vec<PodChoice>) {
        self.choices = choices;
    }

    /// Applies a control intent, returning whether anything changed.
    pub fn apply(&mut self, action: DockAction) -> bool {
        match action {
            DockAction::Toggle => {
                if self.open {
                    self.open = false;
                    self.close_terminal();
                } else {
                    self.open = true;
                    self.ensure_log_pane();
                    self.tab = DockTab::Logs;
                }
                return true;
            }
            DockAction::Close => {
                self.open = false;
                self.close_terminal();
                return true;
            }
            DockAction::Focus(at) => {
                if at < self.panes.len() && at != self.focused {
                    self.focused = at;
                    return true;
                }
                return false;
            }
            DockAction::Split => {
                if self.split() {
                    return false;
                }
                if self.tab == DockTab::Terminal {
                    let Some(DockTabRef::Terminal(term)) = self.active_tab() else {
                        return false;
                    };
                    if self.panes.is_empty() {
                        self.ensure_log_pane();
                    }
                    let Some(log) = self.focused_pane().map(|_| DockTabRef::Log(self.focused))
                    else {
                        return false;
                    };
                    self.split_view = vec![DockTabRef::Terminal(term), log];
                    return true;
                }
                let next = self
                    .focused_pane()
                    .map(|pane| LogPane {
                        lines: VecDeque::with_capacity(64),
                        error: None,
                        observed_tail: Vec::new(),
                        bytes_in: 0,
                        dropped: 0,
                        next_seq: 0,
                        ..pane.clone()
                    })
                    .unwrap_or_else(|| {
                        LogPane::new(
                            self.choices
                                .first()
                                .cloned()
                                .unwrap_or_else(|| PodChoice::new("pod/", "-", "-")),
                        )
                    });
                self.panes.push(next);
                let at = self.panes.len() - 1;
                if !self.tab_order.is_empty() && !self.tab_order.contains(&DockTabRef::Log(at)) {
                    self.tab_order.push(DockTabRef::Log(at));
                }
                self.focused = at;
                return true;
            }
            DockAction::Merge => {
                if !self.split() {
                    return false;
                }
                if !self.split_view.is_empty() {
                    self.split_view.clear();
                    return true;
                }
                if self.panes.len() == 2 && self.panes[0].pod.id == self.panes[1].pod.id {
                    let removed = self.panes.remove(1);
                    self.panes[0].lines = removed.lines;
                    self.panes[0].next_seq = removed.next_seq;
                    self.panes[0].observed_tail = removed.observed_tail;
                    self.focused = 0;
                    if !self.tab_order.is_empty() {
                        self.tab_order = remap_removed_tab(&self.tab_order, DockTabRef::Log(1));
                    }
                    return true;
                }
                return false;
            }
            DockAction::PickPod(id) => {
                let Some(pod) = self.choices.iter().find(|c| c.id == id).cloned() else {
                    return false;
                };
                self.open_pod(pod);
                return true;
            }
            DockAction::AddPane(id) => return self.add_pane_for_id(&id),
            DockAction::ClosePane(at) => return self.close_log_pane(at),
            DockAction::SwapPanes => {
                if !self.split_view.is_empty() && self.split_view.len() >= 2 {
                    self.split_view.swap(0, 1);
                    return true;
                }
                if self.panes.len() < 2 {
                    return false;
                }
                let other = if self.focused == 0 { 1 } else { 0 };
                self.panes.swap(self.focused, other);
                if !self.tab_order.is_empty() {
                    let from_id = DockTabRef::Log(self.focused);
                    let to_id = DockTabRef::Log(other);
                    for id in &mut self.tab_order {
                        if *id == from_id {
                            *id = to_id;
                        } else if *id == to_id {
                            *id = from_id;
                        }
                    }
                }
                self.focused = other;
                return true;
            }
            DockAction::MovePane { from, to } => {
                if from >= self.panes.len() || self.panes.len() < 2 {
                    return false;
                }
                let to = to.min(self.panes.len() - 1);
                if from == to {
                    return false;
                }
                if !reorder_item(&mut self.panes, from, to) {
                    return false;
                }
                if !self.tab_order.is_empty() {
                    for id in &mut self.tab_order {
                        if let DockTabRef::Log(index) = id {
                            *index = log_index_after_move(*index, from, to);
                        }
                    }
                }
                self.focused = to;
                return true;
            }
            DockAction::ShowLogs => {
                let was_open = self.open;
                self.open = true;
                let added = self.ensure_log_pane();
                return self.show_tab(DockTab::Logs) || !was_open || added;
            }
            DockAction::ShowTerminal => {
                let was_open = self.open;
                let was_closed = self.primary_closed;
                let was_term = self.focused_term;
                self.open = true;
                self.primary_closed = false;
                self.focused_term = 0;
                return self.show_tab(DockTab::Terminal)
                    || !was_open
                    || was_closed
                    || was_term != 0;
            }
            DockAction::CloseTerminal => {
                let changed = self.tab == DockTab::Terminal
                    || !self.term.lines().is_empty()
                    || !self.term.input().is_empty();
                self.close_terminal();
                self.ensure_log_pane();
                return changed;
            }
            DockAction::Term(term) => {
                if self.tab == DockTab::Terminal && self.focused_term > 0 {
                    if let Some(extra) = self.extra_terms.get_mut(self.focused_term - 1) {
                        return extra.pane.apply(term);
                    }
                }
                return self.term.apply(term);
            }
            DockAction::NewTerminal => return self.new_terminal(),
            DockAction::OpenShell(id) => return self.open_shell(&id),
            DockAction::OpenShellIn { pod_id, container } => {
                return self.open_shell_in(&pod_id, Some(&container))
            }
            DockAction::DropTabOnPane { tab, zone } => return self.drop_tab_on_pane(tab, zone),
            DockAction::RestoreTabOrder(order) => return self.set_tab_order(order),
            DockAction::OpenAddMenu => {
                let was_default = self.add_menu.open
                    && self.add_menu.query.is_empty()
                    && self.add_menu.selected == 0
                    && self.add_menu.mode == AddMenuMode::Logs;
                self.add_menu = AddTabMenu {
                    open: true,
                    ..AddTabMenu::default()
                };
                return !was_default;
            }
            DockAction::CloseAddMenu => {
                let changed = self.add_menu.open;
                self.add_menu.open = false;
                return changed;
            }
            DockAction::SetAddMenuQuery(query) => {
                let changed = self.add_menu.query != query;
                self.add_menu.set_query(query);
                return changed;
            }
            DockAction::SetAddMenuMode(mode) => {
                let changed = self.add_menu.mode != mode;
                self.add_menu.set_mode(mode);
                return changed;
            }
            DockAction::AddMenuKey(key) => {
                let outcome = self.add_menu.handle_key(key, &self.choices);
                return match outcome {
                    AddMenuOutcome::Moved => true,
                    AddMenuOutcome::ToggleMode => true,
                    AddMenuOutcome::Close => true,
                    AddMenuOutcome::Ignore => false,
                    AddMenuOutcome::Pick(row) => self.pick_add_menu_row(&row),
                };
            }
            DockAction::PickAddMenuRow(at) => {
                let Some(row) = self.add_menu.rows(&self.choices).into_iter().nth(at) else {
                    return false;
                };
                self.add_menu.selected = at;
                return self.pick_add_menu_row(&row);
            }
            DockAction::SelectAddMenuRow(at) => {
                if self.add_menu.selected == at {
                    return false;
                }
                self.add_menu.selected = at;
                return true;
            }
            DockAction::FocusTab(id) => return self.focus_tab(id),
            DockAction::CloseTab(id) => return self.close_tab(id),
            DockAction::CloseSplitPane(id) => return self.close_split_pane(id),
            DockAction::MoveTab { from, to } => return self.move_tab(from, to),
            _ => {}
        }
        let Some(pane) = self.focused_pane_mut() else {
            return false;
        };
        match action {
            DockAction::ToggleFollow => pane.follow = !pane.follow,
            DockAction::TogglePause => pane.paused = !pane.paused,
            // The column the pane renders, not the buffer: stamps stay parsed either way.
            DockAction::ToggleTimestamps => pane.timestamps = !pane.timestamps,
            DockAction::TogglePin => pane.pinned = !pane.pinned,
            DockAction::SetFilter(text) => {
                if pane.filter != text {
                    pane.hit = None;
                }
                pane.filter = text;
            }
            DockAction::SetContainer(name) => pane.set_container(&name),
            DockAction::Clear => pane.clear(),
            DockAction::TogglePrevious => pane.previous = !pane.previous,
            DockAction::PreviousHit => {
                pane.previous_hit();
            }
            DockAction::NextHit => {
                pane.next_hit();
            }
            DockAction::ToggleHighlightMode => pane.highlight_mode = !pane.highlight_mode,
            DockAction::HighlightLine(seq) => {
                if pane.highlight_mode {
                    pane.toggle_highlight(seq);
                }
            }
            DockAction::Toggle
            | DockAction::Close
            | DockAction::Focus(_)
            | DockAction::Split
            | DockAction::Merge
            | DockAction::ShowLogs
            | DockAction::ShowTerminal
            | DockAction::CloseTerminal
            | DockAction::Term(_)
            | DockAction::PickPod(_)
            | DockAction::AddPane(_)
            | DockAction::ClosePane(_)
            | DockAction::SwapPanes
            | DockAction::MovePane { .. }
            | DockAction::FocusTab(_)
            | DockAction::CloseTab(_)
            | DockAction::CloseSplitPane(_)
            | DockAction::MoveTab { .. }
            | DockAction::NewTerminal
            | DockAction::OpenShell(_)
            | DockAction::OpenShellIn { .. }
            | DockAction::DropTabOnPane { .. }
            | DockAction::RestoreTabOrder(_)
            | DockAction::OpenAddMenu
            | DockAction::CloseAddMenu
            | DockAction::SetAddMenuQuery(_)
            | DockAction::SetAddMenuMode(_)
            | DockAction::AddMenuKey(_)
            | DockAction::PickAddMenuRow(_)
            | DockAction::SelectAddMenuRow(_) => unreachable!("handled above"),
        }
        true
    }

    /// Reads one frame's worth of lines for every pane that wants them.
    ///
    /// `read` is called only for panes that are following and not paused, which is the whole
    /// point: a paused pane costs nothing, not even the read.
    pub fn pump<F>(&mut self, mut read: F) -> usize
    where
        F: FnMut(&LogPane) -> Vec<String>,
    {
        let mut total = 0;
        for pane in &mut self.panes {
            if !pane.wants() {
                continue;
            }
            let lines = read(pane);
            total += pane.ingest(&lines);
        }
        total
    }

    /// Panes that would read on the next frame.
    pub fn readers(&self) -> usize {
        self.panes.iter().filter(|pane| pane.wants()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    #[test]
    fn tail_diff_handles_initial_repeat_continuation_duplicates_and_restart() {
        let previous = strings(&["a", "b"]);
        assert_eq!(
            new_tail_lines(&[], &strings(&["a", "b"])),
            strings(&["a", "b"]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&previous, &strings(&["a", "b"])),
            strings(&[]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&previous, &strings(&["a", "b", "c"])),
            strings(&["c"]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&strings(&["a", "b", "c"]), &strings(&["b", "c", "d"])),
            strings(&["d"]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&strings(&["a"]), &strings(&["a", "a"])),
            strings(&["a"]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&strings(&["old", "tail"]), &strings(&["new", "tail"])),
            strings(&["new", "tail"]).as_slice()
        );
        assert_eq!(
            new_tail_lines(&previous, &strings(&[])),
            strings(&[]).as_slice()
        );
    }

    #[test]
    fn observe_appends_only_the_new_tail_and_handles_empty_and_repeated_polls() {
        let mut pane = LogPane::new(PodChoice::new("id", "pod", "ns"));
        let first = strings(&["line one", "line two"]);
        pane.observe(&first);
        assert_eq!(pane.lines.len(), 2);

        pane.observe(&first);
        assert_eq!(pane.lines.len(), 2);

        pane.observe(&[]);
        assert_eq!(pane.lines.len(), 2);

        pane.observe(&strings(&["line one", "line two", "line three"]));
        assert_eq!(pane.lines.len(), 3);

        // A genuinely new line identical to the previous tail's last line must still append.
        pane.observe(&strings(&["line two", "line three", "line three"]));
        let texts: Vec<&str> = pane.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            vec!["line one", "line two", "line three", "line three"]
        );
    }

    #[test]
    fn observe_resets_baseline_on_restart_and_after_clear() {
        let mut pane = LogPane::new(PodChoice::new("id", "pod", "ns"));
        pane.observe(&strings(&["old one", "old two"]));
        assert_eq!(pane.lines.len(), 2);

        // No overlap with the previous tail: treat the response as a fresh tail.
        pane.observe(&strings(&["fresh one", "fresh two"]));
        let texts: Vec<&str> = pane.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, vec!["old one", "old two", "fresh one", "fresh two"]);

        // Clearing drops the baseline so the next poll repopulates the current tail.
        pane.clear();
        pane.observe(&strings(&["fresh one", "fresh two"]));
        let texts: Vec<&str> = pane.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, vec!["fresh one", "fresh two"]);
    }

    #[test]
    fn observe_partial_ingest_advances_baseline_to_accepted_lines() {
        let mut pane = LogPane::new(PodChoice::new("id", "pod", "ns"));
        let first = "a".repeat(FRAME_BUDGET_BYTES);
        let second = "b".to_string();
        let poll = vec![first.clone(), second.clone()];

        let taken = pane.observe(&poll);
        assert_eq!(taken, FRAME_BUDGET_BYTES);
        assert_eq!(pane.lines.len(), 1);

        // The refused tail line is retried on the next poll and appended once.
        let taken = pane.observe(&poll);
        assert_eq!(taken, 1);
        let texts: Vec<&str> = pane.lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, vec![first.as_str(), second.as_str()]);

        // A repeated poll after the full tail is accepted adds nothing.
        assert_eq!(pane.observe(&poll), 0);
        assert_eq!(pane.lines.len(), 2);
    }

    #[test]
    fn closing_the_last_log_pane_shuts_the_dock_and_reopening_adds_a_default_pane() {
        let mut dock = LogDock::default();
        let pod = PodChoice::new("id/api", "api", "prod");
        dock.set_choices(vec![pod.clone()]);
        dock.open_pod(pod);
        dock.apply(DockAction::ShowTerminal);
        dock.term.apply(TermAction::Input("ls".to_string()));
        let _ = dock.term.submit();

        assert!(dock.apply(DockAction::ClosePane(0)));
        assert!(dock.open, "terminal tab keeps the dock open");
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(dock.panes.is_empty());

        assert!(dock.apply(DockAction::CloseTab(DockTabRef::Terminal(0))));
        assert!(!dock.open);
        assert_eq!(dock.tab, DockTab::Logs);
        assert!(dock.term.lines().is_empty());
        assert_eq!(dock.term.input(), "");
        assert!(!dock.term.busy());

        assert!(dock.apply(DockAction::Toggle));
        assert!(dock.open);
        assert_eq!(dock.tab, DockTab::Logs);
        assert_eq!(dock.panes.len(), 1);
        assert_eq!(dock.focused, 0);
        assert_eq!(dock.panes[0].pod.name, "api");
    }

    #[test]
    fn closing_the_terminal_resets_the_pane_and_returns_to_logs() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.open_pod(PodChoice::new("id/api", "api", "prod"));
        dock.apply(DockAction::ShowTerminal);
        assert_eq!(dock.tab, DockTab::Terminal);
        dock.term.apply(TermAction::Input("pwd".to_string()));
        let _ = dock.term.submit();
        assert!(dock.term.busy());

        assert!(dock.apply(DockAction::CloseTerminal));
        assert_eq!(dock.tab, DockTab::Logs);
        assert!(dock.open);
        assert_eq!(dock.panes.len(), 1, "existing log pane survives");
        assert!(dock.term.lines().is_empty());
        assert_eq!(dock.term.input(), "");
        assert!(!dock.term.busy());
        assert_eq!(dock.term.prompt(), "prod:payments$");
    }

    #[test]
    fn reopening_the_dock_after_close_lands_on_logs_with_a_default_pane() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![PodChoice::new("id/api", "api", "prod")]);
        dock.apply(DockAction::ShowTerminal);
        dock.term.apply(TermAction::Input("uptime".to_string()));
        let _ = dock.term.submit();

        dock.apply(DockAction::Close);
        assert!(!dock.open);
        assert_eq!(dock.tab, DockTab::Logs);
        assert!(dock.term.lines().is_empty());
        assert_eq!(dock.term.input(), "");
        assert!(!dock.term.busy());

        assert!(dock.apply(DockAction::Toggle));
        assert!(dock.open);
        assert_eq!(dock.tab, DockTab::Logs);
        assert_eq!(dock.panes.len(), 1, "reopening an empty dock gets a pane");
        assert_eq!(dock.focused, 0);
        assert_eq!(dock.panes[0].pod.name, "api");
    }

    #[test]
    fn close_log_pane_keeps_dock_open_when_terminal_tab_is_active() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.open_pod(PodChoice::new("id/api", "api", "prod"));
        assert!(dock.apply(DockAction::ShowTerminal));
        dock.term.apply(TermAction::Input("uptime".to_string()));
        let _ = dock.term.submit();

        // Closing the log tab from the terminal tab leaves the terminal dock open.
        assert!(dock.apply(DockAction::CloseTab(DockTabRef::Log(0))));
        assert!(dock.open);
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(dock.panes.is_empty());

        // Closing the primary terminal tab with no other tabs closes the dock.
        assert!(dock.apply(DockAction::CloseTab(DockTabRef::Terminal(0))));
        assert!(!dock.open);
    }

    #[test]
    fn pin_keeps_panes_and_unpinned_pane_is_replaced_by_open_pod() {
        let mut dock = LogDock::default();
        dock.open_pod(PodChoice::new("id/a", "a", "prod"));
        assert!(dock.apply(DockAction::TogglePin));
        assert!(dock.panes[0].pinned);

        dock.open_pod(PodChoice::new("id/b", "b", "prod"));
        assert_eq!(dock.panes.len(), 2);
        assert_eq!(dock.panes[0].pod.id, "id/a");
        assert!(dock.panes[0].pinned);
        assert_eq!(dock.panes[1].pod.id, "id/b");
        assert!(!dock.panes[1].pinned);

        dock.open_pod(PodChoice::new("id/c", "c", "prod"));
        assert_eq!(dock.panes.len(), 2);
        assert_eq!(dock.panes[1].pod.id, "id/c");
        assert_eq!(dock.panes[0].pod.id, "id/a");

        dock.apply(DockAction::TogglePin);
        assert!(dock.panes.iter().all(|pane| pane.pinned));
        dock.open_pod(PodChoice::new("id/d", "d", "prod"));
        assert_eq!(dock.panes.len(), 3);

        dock.apply(DockAction::Focus(0));
        dock.apply(DockAction::TogglePin);
        assert!(!dock.panes[0].pinned);
        dock.open_pod(PodChoice::new("id/e", "e", "prod"));
        assert_eq!(dock.panes.len(), 3);
        assert_eq!(dock.panes[0].pod.id, "id/e");
        assert_eq!(dock.panes[1].pod.id, "id/c");
        assert_eq!(dock.panes[2].pod.id, "id/d");
    }

    #[test]
    fn extra_terminal_and_new_terminal_lifecycle() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![PodChoice::new("id/api", "api", "prod")]);
        assert!(dock.new_terminal());
        assert_eq!(dock.extra_terms.len(), 1);
        assert_eq!(dock.extra_terms[0].pane.prompt(), "prod:payments$");
        assert_eq!(dock.tab, DockTab::Terminal);
        assert_eq!(dock.focused_term, 1);
        assert!(dock.new_terminal());
        assert_eq!(dock.extra_terms.len(), 2);
        assert_eq!(dock.focused_term, 2);

        assert!(dock.open_shell("id/api"));
        assert_eq!(dock.extra_terms.len(), 3);
        assert_eq!(dock.extra_terms[2].label, "sh · api");
        assert!(dock.open_shell("id/api"));
        assert_eq!(dock.extra_terms.len(), 3);
        assert_eq!(dock.focused_term, 3);
        assert!(!dock.open_shell("missing"));

        dock.set_context("staging", "ops");
        assert_eq!(dock.extra_terms[0].pane.prompt(), "staging:ops$");
        assert_eq!(dock.extra_terms[2].pane.prompt(), "staging:ops$");

        assert!(dock.close_tab(DockTabRef::Terminal(3)));
        assert_eq!(dock.extra_terms.len(), 2);
        assert_eq!(dock.focused_term, 2);
        assert!(dock.close_tab(DockTabRef::Terminal(2)));
        assert_eq!(dock.focused_term, 1);
        assert!(dock.close_tab(DockTabRef::Terminal(1)));
        assert_eq!(dock.focused_term, 0);
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(dock.open);
    }

    #[test]
    fn add_menu_groups_by_kind_caps_empty_query_and_applies_real_rows() {
        let mut dock = LogDock::for_context("prod", "payments");
        let mut choices: Vec<PodChoice> = (0..5)
            .map(|i| {
                PodChoice::new(&format!("id/p{i}"), &format!("pod-{i}"), "prod")
                    .with_containers(&["app", "sidecar"])
            })
            .collect();
        choices.push(
            PodChoice::new("id/dep", "checkout-7f-abc", "prod")
                .with_workload("Deployments", "checkout")
                .with_subtitle("prod · checkout-7f-abc")
                .with_status("Running"),
        );
        dock.set_choices(choices);
        let mut menu = AddTabMenu::default();
        let rows = menu.rows(&dock.choices);
        assert_eq!(rows.len(), 5, "four pods capped plus one deployment");
        assert!(rows[..4].iter().all(|row| row.group == "Pods"));
        assert_eq!(rows[4].group, "Deployments");
        assert_eq!(rows[4].label, "checkout");
        assert_eq!(rows[4].detail, "prod · checkout-7f-abc");
        assert_eq!(rows[4].status.as_deref(), Some("Running"));
        assert_eq!(rows[4].pod_id, "id/dep");

        menu.set_query("sidecar");
        assert_eq!(
            menu.rows(&dock.choices).len(),
            5,
            "a non-empty query filters with no per-kind cap"
        );
        menu.set_query("deployments");
        let rows = menu.rows(&dock.choices);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pod_id, "id/dep");
        menu.set_query("pod-3");
        assert_eq!(menu.rows(&dock.choices).len(), 1);

        menu.set_query("");
        assert_eq!(
            menu.handle_key(AddMenuKey::Down, &dock.choices),
            AddMenuOutcome::Moved
        );
        assert_eq!(menu.selected, 1);
        assert_eq!(
            menu.handle_key(AddMenuKey::Up, &dock.choices),
            AddMenuOutcome::Moved
        );
        assert_eq!(menu.selected, 0);
        assert_eq!(
            menu.handle_key(AddMenuKey::Tab, &dock.choices),
            AddMenuOutcome::ToggleMode
        );
        assert_eq!(menu.mode, AddMenuMode::Shell);
        assert_eq!(menu.selected, 0);
        match menu.handle_key(AddMenuKey::Enter, &dock.choices) {
            AddMenuOutcome::Pick(row) => assert_eq!(row.pod_id, "id/p0"),
            other => panic!("expected pick, got {other:?}"),
        }
        assert_eq!(
            menu.handle_key(AddMenuKey::Escape, &dock.choices),
            AddMenuOutcome::Close
        );
        assert!(!menu.open);

        assert!(dock.apply(DockAction::OpenAddMenu));
        assert!(dock.apply(DockAction::SetAddMenuQuery("checkout".to_string())));
        assert_eq!(
            dock.selected_add_row().map(|row| row.pod_id),
            Some("id/dep".to_string())
        );
        assert!(dock.apply(DockAction::AddMenuKey(AddMenuKey::Enter)));
        assert!(!dock.add_menu.open);
        assert_eq!(dock.panes.len(), 1);
        assert_eq!(dock.panes[0].pod.id, "id/dep");
        assert_eq!(dock.panes[0].pod.tab_label(), "checkout");

        assert!(dock.apply(DockAction::OpenAddMenu));
        assert!(dock.apply(DockAction::SetAddMenuMode(AddMenuMode::Shell)));
        assert!(dock.apply(DockAction::SetAddMenuQuery("checkout".to_string())));
        assert!(dock.apply(DockAction::AddMenuKey(AddMenuKey::Enter)));
        assert_eq!(dock.extra_terms.len(), 1);
        assert_eq!(dock.extra_terms[0].pod.as_deref(), Some("id/dep"));
        assert_eq!(dock.extra_terms[0].label, "sh · checkout-7f-abc");
        assert_eq!(dock.tab, DockTab::Terminal);
    }

    #[test]
    fn split_merge_swap_include_terminal_tabs_and_focus_replaces_split_slot() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![
            PodChoice::new("id/a", "a", "prod"),
            PodChoice::new("id/b", "b", "prod"),
        ]);
        dock.apply(DockAction::AddPane("id/a".to_string()));
        dock.apply(DockAction::AddPane("id/b".to_string()));
        assert_eq!(dock.panes.len(), 2);
        assert!(dock.apply(DockAction::ShowTerminal));
        assert!(dock.apply(DockAction::Split));
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Terminal(0), DockTabRef::Log(1)]
        );
        let strip = dock.tab_strip();
        let terminal = strip
            .iter()
            .find(|tab| tab.id == DockTabRef::Terminal(0))
            .unwrap();
        let log = strip
            .iter()
            .find(|tab| tab.id == DockTabRef::Log(1))
            .unwrap();
        assert_eq!(terminal.pane_number, Some(1));
        assert_eq!(log.pane_number, Some(2));
        assert!(terminal.active);
        assert!(log.shown);

        assert!(dock.apply(DockAction::SwapPanes));
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Log(1), DockTabRef::Terminal(0)]
        );
        assert_eq!(dock.active_tab(), Some(DockTabRef::Terminal(0)));

        assert!(dock.apply(DockAction::FocusTab(DockTabRef::Log(0))));
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Log(1), DockTabRef::Log(0)]
        );
        assert_eq!(dock.tab, DockTab::Logs);
        assert_eq!(dock.focused, 0);

        assert!(dock.apply(DockAction::Merge));
        assert!(dock.split_view.is_empty());
        assert_eq!(dock.panes.len(), 2, "generic merge keeps every real tab");
    }

    #[test]
    fn close_split_pane_closes_visible_pane_and_move_tab_reorders_strip() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![PodChoice::new("id/a", "a", "prod")]);
        dock.open_pod(PodChoice::new("id/a", "a", "prod"));
        assert!(dock.apply(DockAction::ShowTerminal));
        assert!(dock.apply(DockAction::Split));
        assert!(dock.apply(DockAction::CloseSplitPane(DockTabRef::Log(0))));
        assert!(dock.split_view.is_empty());
        assert_eq!(dock.tab, DockTab::Terminal);
        assert!(dock.open);
        assert_eq!(dock.panes.len(), 1, "split-pane close keeps its tab");

        assert!(dock.apply(DockAction::AddPane("id/a".to_string())));
        assert_eq!(dock.tabs().len(), 2);
        assert!(dock.move_tab(1, 0));
        assert_eq!(
            dock.tabs(),
            vec![DockTabRef::Log(0), DockTabRef::Terminal(0)]
        );
        assert!(dock.move_tab_by_key(0, false));
        assert_eq!(
            dock.tabs(),
            vec![DockTabRef::Terminal(0), DockTabRef::Log(0)]
        );
        assert!(!dock.move_tab_by_key(0, true));
        assert!(!dock.move_tab(9, 0));

        let mut values = vec!['a', 'b', 'c'];
        assert!(reorder_item(&mut values, 0, 2));
        assert_eq!(values, vec!['b', 'c', 'a']);
        assert!(!reorder_item(&mut values, 2, 2));
        assert_eq!(keyboard_move_target(0, 3, true), None);
        assert_eq!(keyboard_move_target(2, 3, false), None);
        assert_eq!(keyboard_move_target(1, 3, true), Some(0));
    }

    #[test]
    fn dock_shortcut_guard_blocks_editors_and_terminals() {
        assert!(dock_toggle_shortcut(
            true,
            "`",
            "Backquote",
            DockFocus::Elsewhere
        ));
        assert!(is_dock_toggle_key(true, "`", ""));
        assert!(is_dock_toggle_key(true, "", "Backquote"));
        assert!(!is_dock_toggle_key(false, "`", "Backquote"));
        assert!(!dock_toggle_shortcut(
            true,
            "`",
            "Backquote",
            DockFocus::Input
        ));
        assert!(!dock_toggle_shortcut(
            true,
            "`",
            "Backquote",
            DockFocus::Textarea
        ));
        assert!(!dock_toggle_shortcut(
            true,
            "`",
            "Backquote",
            DockFocus::Editable
        ));
        assert!(!dock_toggle_shortcut(
            true,
            "`",
            "Backquote",
            DockFocus::Terminal
        ));
        assert!(!dock_toggle_shortcut(
            false,
            "x",
            "KeyX",
            DockFocus::Elsewhere
        ));
    }

    #[test]
    fn log_tools_search_hits_highlight_download_and_mark_wrapping() {
        let mut pane = LogPane::new(
            PodChoice::new("id/api", "api", "prod").with_containers(&["app", "sidecar"]),
        );
        let lines = vec![
            "2026-01-01T00:00:00Z INFO alpha one".to_string(),
            "2026-01-01T00:00:01Z ERROR alpha two".to_string(),
            "2026-01-01T00:00:02Z WARN beta three".to_string(),
        ];
        pane.ingest(&lines);
        let seqs: Vec<u64> = pane.lines.iter().map(|line| line.seq).collect();
        assert_eq!(seqs.len(), 3);
        assert!(pane.matches_filter(&pane.lines[1]));
        assert!(pane.search_hits().is_empty());

        let _ = pane.previous_hit();
        let _ = pane.next_hit();
        pane.filter = "ALPHA".to_string();
        assert_eq!(pane.search_hits(), vec![seqs[0], seqs[1]]);
        pane.hit = None;
        assert_eq!(pane.previous_hit(), Some(seqs[1]));
        assert_eq!(pane.previous_hit(), Some(seqs[0]));
        assert_eq!(pane.previous_hit(), None);
        assert_eq!(pane.hit, Some(seqs[0]));
        assert_eq!(pane.next_hit(), Some(seqs[1]));
        assert_eq!(pane.next_hit(), None);
        assert!(pane.is_hit(seqs[1]));

        assert!(pane.toggle_highlight(seqs[0]));
        assert!(pane.is_highlighted(seqs[0]));
        assert!(pane.toggle_highlight(seqs[0]));
        assert!(!pane.is_highlighted(seqs[0]));
        assert!(!pane.toggle_highlight(9999));

        let text = pane.download_text();
        assert!(text.contains("INFO alpha one"));
        assert!(text.contains("ERROR alpha two"));
        assert_eq!(text.lines().count(), 3);
        assert_eq!(pane.download_filename(), "api-app.log");
        let html = pane.display_text(&pane.lines[0]);
        assert_eq!(html, "2026-01-01T00:00:00Z INFO <mark>alpha</mark> one");
        assert_eq!(
            mark_matches("<alpha & beta>", "alpha"),
            "&lt;<mark>alpha</mark> &amp; beta&gt;"
        );
        assert_eq!(mark_matches("a<c", ""), "a&lt;c");

        let mut dock = LogDock::default();
        dock.open_pod(pane.pod.clone());
        assert_eq!(dock.dock_handle_badge(), 1);
    }

    #[test]
    fn drop_tab_on_pane_zones_split_swap_and_replace_slots() {
        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![
            PodChoice::new("id/a", "a", "prod"),
            PodChoice::new("id/b", "b", "prod"),
        ]);
        dock.apply(DockAction::AddPane("id/a".to_string()));
        dock.apply(DockAction::AddPane("id/b".to_string()));
        assert_eq!(
            dock.tabs(),
            vec![
                DockTabRef::Terminal(0),
                DockTabRef::Log(0),
                DockTabRef::Log(1)
            ]
        );
        assert!(dock.split(), "two log panes are already a split view");

        assert!(dock.drop_tab_on_pane(DockTabRef::Terminal(0), 0));
        assert!(dock.split());
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Terminal(0), DockTabRef::Log(1)]
        );
        assert_eq!(dock.active_tab(), Some(DockTabRef::Terminal(0)));

        // Dropping another tab on a split slot replaces that slot and focuses the dropped tab.
        assert!(dock.drop_tab_on_pane(DockTabRef::Log(0), 1));
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Terminal(0), DockTabRef::Log(0)]
        );
        assert_eq!(dock.active_tab(), Some(DockTabRef::Log(0)));

        // Dropping a tab that is already visible on the other half swaps the panes.
        assert!(dock.drop_tab_on_pane(DockTabRef::Log(0), 0));
        assert_eq!(
            dock.split_view,
            vec![DockTabRef::Log(0), DockTabRef::Terminal(0)]
        );
        assert!(!dock.drop_tab_on_pane(DockTabRef::Terminal(9), 0));
        assert!(!dock.drop_tab_on_pane(DockTabRef::Terminal(0), 2));
        assert_eq!(dock.tabs().len(), 3, "split drops never drop tabs");

        // A lone tab dropped on a split zone gets a real second terminal pane.
        let mut single = LogDock::for_context("prod", "payments");
        assert!(single.drop_tab_on_pane(DockTabRef::Terminal(0), 1));
        assert!(single.split());
        assert_eq!(
            single.split_view,
            vec![DockTabRef::Terminal(1), DockTabRef::Terminal(0)]
        );
        assert_eq!(single.extra_terms.len(), 1);
    }

    #[test]
    fn reorder_destination_and_tab_order_round_trip_through_encoding() {
        assert_eq!(reorder_destination(0, 2, true, 3), Some(2));
        assert_eq!(reorder_destination(0, 2, false, 3), Some(1));
        assert_eq!(reorder_destination(2, 0, true, 3), Some(1));
        assert_eq!(reorder_destination(2, 0, false, 3), Some(0));
        assert_eq!(reorder_destination(1, 2, false, 3), None);
        assert_eq!(reorder_destination(0, 0, true, 3), None);

        let order = vec![
            DockTabRef::Terminal(0),
            DockTabRef::Log(2),
            DockTabRef::Terminal(1),
        ];
        let raw = encode_tab_order(&order);
        assert_eq!(raw, "t0,l2,t1");
        assert_eq!(decode_tab_order(&raw), Some(order.clone()));
        assert_eq!(decode_tab_order(""), None);
        assert_eq!(decode_tab_order("t0,x1"), None);

        let mut dock = LogDock::for_context("prod", "payments");
        dock.set_choices(vec![PodChoice::new("id/a", "a", "prod")]);
        dock.apply(DockAction::AddPane("id/a".to_string()));
        assert!(dock.apply(DockAction::RestoreTabOrder(order)));
        assert_eq!(
            dock.tabs(),
            vec![DockTabRef::Terminal(0), DockTabRef::Log(0)],
            "refs that do not exist yet stay saved but are not shown"
        );
        assert!(dock.tab_order.contains(&DockTabRef::Terminal(1)));
        assert!(!dock.apply(DockAction::RestoreTabOrder(dock.tab_order.clone())));
        assert!(
            !dock.set_tab_order(vec![DockTabRef::Terminal(0), DockTabRef::Terminal(0)])
                || dock.tab_order.len() == 1
        );
    }

    #[test]
    fn open_shell_in_targets_specific_container_and_dedupes_per_container() {
        let mut dock = LogDock::for_context("prod", "payments");
        let api = PodChoice::new("id/api", "api", "prod").with_containers(&["app", "sidecar"]);
        dock.set_choices(vec![api, PodChoice::new("id/worker", "worker", "jobs")]);
        assert!(!dock.open_shell_in("id/api", Some("missing")));
        assert!(!dock.open_shell_in("id/missing", Some("app")));

        assert!(dock.open_shell_in("id/api", Some("sidecar")));
        assert_eq!(dock.extra_terms.len(), 1);
        assert_eq!(dock.extra_terms[0].container.as_deref(), Some("sidecar"));
        assert_eq!(dock.extra_terms[0].label, "sh · api · sidecar");
        let (choice, container) = dock.active_terminal_choice().unwrap();
        assert_eq!(choice.namespace, "prod");
        assert_eq!(choice.name, "api");
        assert_eq!(container.as_deref(), Some("sidecar"));

        assert!(dock.open_shell("id/api"));
        assert_eq!(dock.extra_terms.len(), 2);
        assert_eq!(dock.extra_terms[1].container.as_deref(), Some("app"));
        assert_eq!(dock.extra_terms[1].label, "sh · api");
        assert_eq!(dock.focused_term, 2);

        assert!(dock.open_shell_in("id/api", Some("sidecar")));
        assert_eq!(
            dock.extra_terms.len(),
            2,
            "same pod+container focuses its shell"
        );
        assert_eq!(dock.focused_term, 1);

        assert!(dock.apply(DockAction::OpenShellIn {
            pod_id: "id/worker".to_string(),
            container: String::new(),
        }));
        assert_eq!(dock.extra_terms.len(), 3);
        assert_eq!(dock.extra_terms[2].container.as_deref(), Some("main"));
    }

    #[test]
    fn changing_the_search_filter_clears_the_selected_hit() {
        let mut dock = LogDock::default();
        dock.open_pod(PodChoice::new("id/api", "api", "prod"));
        dock.apply(DockAction::SetFilter("alpha".to_string()));
        dock.panes[0].ingest(&strings(&[
            "2026-01-01T00:00:00Z INFO alpha one",
            "2026-01-01T00:00:01Z INFO alpha two",
        ]));
        assert!(dock.apply(DockAction::PreviousHit));
        assert_eq!(dock.panes[0].hit, Some(1));
        assert!(dock.apply(DockAction::SetFilter("beta".to_string())));
        assert_eq!(dock.panes[0].hit, None);
    }
}
