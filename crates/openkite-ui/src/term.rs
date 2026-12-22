//! Console terminal pane model: the line buffer, the history ring and the run gate.
//!
//! Rendering lives in [`crate::term_view`]. Nothing here spawns a process, opens a socket or
//! awaits anything: [`TermPane::submit`] hands the caller a [`TermRequest`] and marks the pane
//! busy, and [`TermPane::finish`] takes whatever the caller's runner returned for that request.
//!
//! That seam is what makes the behaviour checkable without a cluster — a test drives a stubbed
//! runner — and what keeps a late answer from a cancelled command out of the pane: every run
//! carries an id, and only the id the pane is still waiting for is accepted.

use std::collections::VecDeque;

/// Lines a pane keeps before the oldest are dropped.
pub const TERM_CAPACITY: usize = 4_000;

/// Submitted commands kept for Up/Down recall.
pub const HISTORY_CAPACITY: usize = 200;

/// What a terminal line is, which decides its class inside `.term-out`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKind {
    /// The echoed command line, including the prompt.
    Command,
    /// One line of the command's stdout.
    Output,
    /// One line of stderr, or the failure summary.
    Error,
}

impl TermKind {
    /// Class token written on the line's element; matches `.term-out .cmd` / `.term-out .err`.
    pub fn id(self) -> &'static str {
        match self {
            TermKind::Command => "cmd",
            TermKind::Output => "out",
            TermKind::Error => "err",
        }
    }
}

/// One rendered line of terminal output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermLine {
    pub kind: TermKind,
    pub text: String,
}

impl TermLine {
    /// A line of the given kind.
    pub fn new(kind: TermKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
}

/// What a runner reports back for one command.
///
/// `exit` is `None` when no status was reported at all (the session failed to open, the
/// connection dropped, there is no cluster): that is not the same as exit 1, and the pane words
/// it differently so a transport failure never reads like a failed command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TermOutcome {
    pub stdout: String,
    pub stderr: String,
    pub exit: Option<i32>,
}

impl TermOutcome {
    /// A command that ran to completion with the given status.
    pub fn completed(code: i32, stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Self {
            stdout: stdout.into(),
            stderr: stderr.into(),
            exit: Some(code),
        }
    }

    /// A command that produced output and succeeded.
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self::completed(0, stdout, "")
    }

    /// A failure that never reached a status: no cluster, no session, transport error.
    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            stdout: String::new(),
            stderr: reason.into(),
            exit: None,
        }
    }

    /// Whether the command ran and reported success.
    pub fn succeeded(&self) -> bool {
        self.exit == Some(0)
    }

    /// The one line that explains a non-zero result: exit code plus the last stderr line.
    ///
    /// The pane shows stderr in full above this line; the summary exists so a failure is never a
    /// blank pane even when the command wrote nothing. A run that reported no status *and*
    /// produced no stderr is not called a failure — kube attach sometimes drops the status, and
    /// inventing an error for a command that plainly worked would be worse than saying nothing.
    pub fn failure_line(&self) -> Option<String> {
        if self.succeeded() || (self.exit.is_none() && self.stderr.trim().is_empty()) {
            return None;
        }
        let detail = self
            .stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .or_else(|| {
                self.stdout
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
            });
        Some(match (self.exit, detail) {
            (Some(code), Some(detail)) => format!("exit code {code}: {detail}"),
            (Some(code), None) => format!("exit code {code}: no output"),
            (None, Some(detail)) => format!("command failed: {detail}"),
            (None, None) => "command failed: no output".to_string(),
        })
    }
}

/// A command handed to the caller's runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermRequest {
    /// Run id this result must be reported against.
    pub id: u64,
    /// The command line the user submitted, trimmed.
    pub command: String,
}

/// What a terminal control asks the pane to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermAction {
    /// The input's current text.
    Input(String),
    /// Enter: run the input.
    Submit,
    /// Up arrow.
    HistoryPrev,
    /// Down arrow.
    HistoryNext,
    /// Ctrl-L.
    Clear,
    /// Ctrl-C.
    Cancel,
}

/// The terminal pane: prompt, buffer, history and the run in flight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TermPane {
    prompt: String,
    lines: VecDeque<TermLine>,
    input: String,
    history: Vec<String>,
    /// Index into `history`; `history.len()` means "back on a fresh line".
    recall: usize,
    /// What the user had typed before walking back through history.
    draft: String,
    /// Id of the newest submitted run; zero before the first one.
    run: u64,
    /// Id of the run whose output is still expected; `None` when nothing runs.
    active: Option<u64>,
}

impl TermPane {
    /// A pane whose prompt is already resolved from the console's own cluster context.
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            ..Self::default()
        }
    }

    /// Prompt text written into `.term-ps`.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// Replaces the prompt, e.g. after the console switches context or namespace.
    pub fn set_prompt(&mut self, prompt: impl Into<String>) {
        self.prompt = prompt.into();
    }

    /// Clears the buffer, input, history, recall and run gate, keeping the prompt and the run
    /// counter.
    ///
    /// The counter keeps moving so a late answer for a cleared run cannot match the next one.
    pub fn reset(&mut self) {
        self.lines.clear();
        self.input.clear();
        self.history.clear();
        self.recall = 0;
        self.draft.clear();
        self.active = None;
    }

    /// Buffered lines, oldest first.
    pub fn lines(&self) -> &VecDeque<TermLine> {
        &self.lines
    }

    /// The line being edited.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Whether a command is in flight; the input is disabled while this holds.
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    /// Commands submitted so far, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Applies a control intent, returning whether anything changed.
    pub fn apply(&mut self, action: TermAction) -> bool {
        match action {
            TermAction::Input(text) => {
                if self.input == text {
                    return false;
                }
                self.input = text;
                // Typing after a recall starts a fresh draft, not a history edit.
                self.recall = self.history.len();
                true
            }
            TermAction::Submit => self.submit().is_some(),
            TermAction::HistoryPrev => self.recall_prev(),
            TermAction::HistoryNext => self.recall_next(),
            TermAction::Clear => self.clear(),
            TermAction::Cancel => self.cancel(),
        }
    }

    /// Echoes the input and hands the caller a request to run.
    ///
    /// Returns `None` — and changes nothing — for a blank line or while another command runs, so
    /// a second Enter cannot stack two runs behind one prompt.
    pub fn submit(&mut self) -> Option<TermRequest> {
        if self.busy() {
            return None;
        }
        let command = self.input.trim().to_string();
        if command.is_empty() {
            return None;
        }

        let echoed = if self.prompt.is_empty() {
            command.clone()
        } else {
            format!("{} {command}", self.prompt)
        };
        self.push(TermLine::new(TermKind::Command, echoed));

        if self.history.last() != Some(&command) {
            self.history.push(command.clone());
            if self.history.len() > HISTORY_CAPACITY {
                self.history.remove(0);
            }
        }
        self.input.clear();
        self.draft.clear();
        self.recall = self.history.len();

        self.run += 1;
        self.active = Some(self.run);
        Some(TermRequest {
            id: self.run,
            command,
        })
    }

    /// Appends one run's output and re-opens the prompt.
    ///
    /// Returns `false` when `id` is not the run the pane waits for: a cancelled command whose
    /// result arrives late must not write into a pane the user already took back.
    pub fn finish(&mut self, id: u64, outcome: TermOutcome) -> bool {
        if self.active != Some(id) {
            return false;
        }
        self.active = None;

        self.push_text(TermKind::Output, &outcome.stdout);
        self.push_text(TermKind::Error, &outcome.stderr);
        if let Some(line) = outcome.failure_line() {
            self.push(TermLine::new(TermKind::Error, line));
        }
        true
    }

    /// Appends the lines a runner described, verbatim.
    ///
    /// The served console prints what `/api/term` answered instead of re-deriving it, so a stub
    /// note or a failure summary arrives exactly as the server wrote it. Same id gate as
    /// [`TermPane::finish`]: output for a run the user cancelled is dropped.
    pub fn finish_lines(&mut self, id: u64, lines: impl IntoIterator<Item = TermLine>) -> bool {
        if self.active != Some(id) {
            return false;
        }
        self.active = None;
        for line in lines {
            self.push(line);
        }
        true
    }

    /// Ctrl-C: drops the run in flight and says so.
    pub fn cancel(&mut self) -> bool {
        if self.active.take().is_none() {
            return false;
        }
        self.push(TermLine::new(TermKind::Error, "^C"));
        true
    }

    /// Ctrl-L: empties the buffer, keeping the history and the prompt.
    pub fn clear(&mut self) -> bool {
        if self.lines.is_empty() {
            return false;
        }
        self.lines.clear();
        true
    }

    /// Up arrow: walks back through submitted commands.
    fn recall_prev(&mut self) -> bool {
        if self.history.is_empty() {
            return false;
        }
        if self.recall >= self.history.len() {
            self.draft = self.input.clone();
            self.recall = self.history.len() - 1;
        } else if self.recall > 0 {
            self.recall -= 1;
        } else {
            return false;
        }
        self.input = self.history[self.recall].clone();
        true
    }

    /// Down arrow: walks forward again, ending on the draft the user had typed.
    fn recall_next(&mut self) -> bool {
        if self.recall >= self.history.len() {
            return false;
        }
        if self.recall + 1 < self.history.len() {
            self.recall += 1;
            self.input = self.history[self.recall].clone();
        } else {
            self.recall = self.history.len();
            self.input = self.draft.clone();
        }
        true
    }

    fn push_text(&mut self, kind: TermKind, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        for line in text.lines() {
            self.push(TermLine::new(kind, line));
        }
    }

    fn push(&mut self, line: TermLine) {
        self.lines.push_back(line);
        while self.lines.len() > TERM_CAPACITY {
            self.lines.pop_front();
        }
    }
}
