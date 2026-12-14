//! Cluster shell state: one pod exec session rendered as a terminal pane.
//!
//! This mirrors `logs.rs`'s split between state and render: nothing here touches a socket.
//! A caller feeds it `ExecEvent`s already read off the bridge and drains the `ExecCommand`s
//! this emits back out onto the wire.

use openkite_api::exec::{
    ExecCommand, ExecEvent, ExecExitCode, ExecOpen, ExecResize, ShellChannel,
};

/// Lifecycle of a shell pane's session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStatus {
    /// Open request sent, no output yet.
    Connecting,
    /// The bridge is streaming.
    Open,
    /// The remote command ended; `Code(0)` is success.
    Exited(ExecExitCode),
    /// The bridge reported an error; the pane shows it and stops accepting input.
    Errored(String),
    /// The shell detached and the bridge tore the session down.
    Closed,
}

/// One rendered chunk of terminal output, tagged by channel so stderr can be styled apart
/// from stdout without re-parsing bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalChunk {
    pub channel: ShellChannel,
    pub text: String,
}

/// Who draws the characters the user types.
///
/// A tty echoes them back, so the pane must not draw them again; without a tty nothing comes
/// back and the pane has to show the keystroke itself or the field looks dead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Echo {
    /// The remote shell echoes; drawing the keystroke here would print every character twice.
    #[default]
    Remote,
    /// Nothing comes back, so the pane echoes locally.
    Local,
}

/// One pod exec pane: what it is attached to, its live buffer, and whether it is still open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSession {
    pub namespace: String,
    pub pod: String,
    pub container: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub status: TerminalStatus,
    pub chunks: Vec<TerminalChunk>,
    /// Set by the caller when it knows whether the remote side echoes input.
    pub echo: Echo,
    pub dropped: u64,
    /// Lifetime of the backing shell pod, from `POST /api/shell`; `None` when unknown.
    pub ttl_seconds: Option<u64>,
    /// Whether the shell runs with cluster-admin reach; `None` when unknown.
    pub admin: Option<bool>,
}

/// Newest bytes of output a pane keeps; older bytes are dropped and counted.
pub const MAX_OUTPUT_BYTES: usize = 200_000;

impl TerminalSession {
    /// A pane about to open a command in `pod`, sized to `cols`x`rows`.
    pub fn new(namespace: impl Into<String>, pod: impl Into<String>, cols: u16, rows: u16) -> Self {
        Self {
            namespace: namespace.into(),
            pod: pod.into(),
            container: None,
            cols,
            rows,
            status: TerminalStatus::Connecting,
            chunks: Vec::new(),
            echo: Echo::Remote,
            dropped: 0,
            ttl_seconds: None,
            admin: None,
        }
    }

    /// Records the lifecycle limits the server created this shell under.
    #[must_use]
    pub fn with_limits(mut self, ttl_seconds: Option<u64>, admin: Option<bool>) -> Self {
        self.ttl_seconds = ttl_seconds;
        self.admin = admin;
        self
    }

    /// Header chip text for the shell's lifecycle, or `None` when neither limit is known.
    #[must_use]
    pub fn limits_label(&self) -> Option<String> {
        let ttl = self.ttl_seconds.map(|ttl| format!("ttl {ttl}s"));
        let role = self
            .admin
            .map(|admin| if admin { "admin" } else { "restricted" }.to_owned());
        match (ttl, role) {
            (Some(ttl), Some(role)) => Some(format!("{ttl} · {role}")),
            (Some(ttl), None) => Some(ttl),
            (None, Some(role)) => Some(role),
            (None, None) => None,
        }
    }

    /// Targets a container other than the pod's sole one.
    #[must_use]
    pub fn with_container(mut self, container: impl Into<String>) -> Self {
        self.container = Some(container.into());
        self
    }

    /// Appends text a transport read as-is, marking the pane open.
    ///
    /// The chunked `/api/shell` body carries no channel tag, so everything it yields is stdout.
    pub fn apply_output(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        self.status = TerminalStatus::Open;
        self.append_output(ShellChannel::Stdout, text);
        true
    }

    /// Appends text on `channel` and trims the buffer to the newest [`MAX_OUTPUT_BYTES`].
    fn append_output(&mut self, channel: ShellChannel, text: &str) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.channel == channel => chunk.text.push_str(text),
            _ => self.chunks.push(TerminalChunk {
                channel,
                text: text.to_owned(),
            }),
        }
        self.trim_output();
    }

    /// Drops the oldest bytes past the cap at a UTF-8 boundary and counts them as dropped.
    fn trim_output(&mut self) {
        let total: usize = self.chunks.iter().map(|chunk| chunk.text.len()).sum();
        let mut excess = total.saturating_sub(MAX_OUTPUT_BYTES);
        if excess == 0 {
            return;
        }
        let mut dropped = 0usize;
        while excess > 0 {
            let Some(front) = self.chunks.first_mut() else {
                break;
            };
            if front.text.len() <= excess {
                excess -= front.text.len();
                dropped += front.text.len();
                self.chunks.remove(0);
            } else {
                let mut cut = excess;
                while cut < front.text.len() && !front.text.is_char_boundary(cut) {
                    cut += 1;
                }
                front.text.drain(..cut);
                dropped += cut;
                excess = 0;
            }
        }
        self.dropped += dropped as u64;
    }

    /// Records a transport or server failure verbatim.
    ///
    /// The server already words its refusals for a reader, so the pane repeats them instead of
    /// inventing a line: what went wrong is exactly what the shell route said.
    pub fn fail(&mut self, message: &str) {
        self.status = TerminalStatus::Errored(message.to_owned());
        self.chunks.push(TerminalChunk {
            channel: ShellChannel::Stderr,
            text: format!("{message}\n"),
        });
    }

    /// Marks the session over, keeping the output the pane already shows.
    pub fn close(&mut self) {
        self.status = TerminalStatus::Closed;
    }

    /// Turns typed keystrokes into the payload `POST /api/shell/{id}/input` takes.
    ///
    /// `None` once the pane is no longer live, so a keystroke typed after exit cannot be sent.
    pub fn input(&mut self, typed: &str, enter: bool) -> Option<String> {
        if !self.is_live() {
            return None;
        }
        let mut payload = typed.to_owned();
        if enter {
            payload.push('\n');
        }
        if self.echo == Echo::Local && !payload.is_empty() {
            match self.chunks.last_mut() {
                Some(chunk) if chunk.channel == ShellChannel::Stdout => {
                    chunk.text.push_str(&payload)
                }
                _ => self.chunks.push(TerminalChunk {
                    channel: ShellChannel::Stdout,
                    text: payload.clone(),
                }),
            }
        }
        Some(payload)
    }

    /// The size still owed to the server, or `None` when it already has this one.
    ///
    /// The gate lives here because the caller sees a resize event per frame while a window is
    /// dragged; only the settled size is a request.
    pub fn request_size(&mut self, cols: u16, rows: u16) -> Option<(u16, u16)> {
        if cols == 0 || rows == 0 || (cols, rows) == (self.cols, self.rows) {
            return None;
        }
        self.cols = cols;
        self.rows = rows;
        Some((cols, rows))
    }

    /// The open request this pane needs sent to start its session.
    pub fn open_request(&self, command: Vec<String>) -> ExecOpen {
        let mut open = ExecOpen::new(self.namespace.clone(), self.pod.clone(), command)
            .with_tty(self.cols, self.rows);
        open.container = self.container.clone();
        open
    }

    /// Whether the pane will still accept typed input.
    pub fn is_live(&self) -> bool {
        matches!(
            self.status,
            TerminalStatus::Connecting | TerminalStatus::Open
        )
    }

    /// Applies one bridge event, returning whether the pane's rendered state changed.
    pub fn apply_event(&mut self, event: ExecEvent) -> bool {
        match event {
            ExecEvent::Output { channel, bytes, .. } => {
                self.status = TerminalStatus::Open;
                let text = String::from_utf8_lossy(&bytes).into_owned();
                self.append_output(channel, &text);
                true
            }
            ExecEvent::Dropped { count, .. } => {
                self.dropped += count;
                true
            }
            ExecEvent::Exit(code) => {
                self.status = TerminalStatus::Exited(code);
                true
            }
            ExecEvent::Error(message) => {
                self.status = TerminalStatus::Errored(message);
                true
            }
            ExecEvent::Closed => {
                self.status = TerminalStatus::Closed;
                true
            }
        }
    }

    /// Turns one line of typed input into a `Stdin` command. `None` once the pane is no
    /// longer live, so a stale keystroke after exit/detach cannot be sent.
    pub fn send_line(&self, line: &str) -> Option<ExecCommand> {
        if !self.is_live() {
            return None;
        }
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        Some(ExecCommand::Stdin(bytes))
    }

    /// A resize command for a new size, updating the pane's own record of it.
    pub fn resize(&mut self, cols: u16, rows: u16) -> ExecCommand {
        self.cols = cols;
        self.rows = rows;
        ExecCommand::Resize(ExecResize { cols, rows })
    }

    /// Detaches the pane: marks it closed locally and returns the wire command to send.
    pub fn detach(&mut self) -> ExecCommand {
        self.status = TerminalStatus::Closed;
        ExecCommand::Detach
    }

    /// Plain concatenated text across every chunk, in arrival order -- what the pane renders.
    pub fn text(&self) -> String {
        self.chunks
            .iter()
            .map(|chunk| chunk.text.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_tags_the_session_tty_sized_to_the_pane() {
        let session = TerminalSession::new("ns", "pod", 120, 32);
        let open = session.open_request(vec!["sh".to_owned()]);
        assert!(open.tty);
        assert_eq!((open.cols, open.rows), (120, 32));
    }

    #[test]
    fn output_events_move_the_pane_into_open_and_append_text() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        assert_eq!(session.status, TerminalStatus::Connecting);
        session.apply_event(ExecEvent::Output {
            channel: ShellChannel::Stdout,
            sequence: 0,
            bytes: b"hi".to_vec(),
        });
        assert_eq!(session.status, TerminalStatus::Open);
        assert_eq!(session.text(), "hi");
    }

    #[test]
    fn same_channel_output_coalesces_into_one_chunk() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.apply_event(ExecEvent::Output {
            channel: ShellChannel::Stdout,
            sequence: 0,
            bytes: b"a".to_vec(),
        });
        session.apply_event(ExecEvent::Output {
            channel: ShellChannel::Stdout,
            sequence: 1,
            bytes: b"b".to_vec(),
        });
        assert_eq!(session.chunks.len(), 1);
        assert_eq!(session.text(), "ab");
    }

    #[test]
    fn channel_switch_starts_a_new_chunk() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.apply_event(ExecEvent::Output {
            channel: ShellChannel::Stdout,
            sequence: 0,
            bytes: b"out".to_vec(),
        });
        session.apply_event(ExecEvent::Output {
            channel: ShellChannel::Stderr,
            sequence: 1,
            bytes: b"err".to_vec(),
        });
        assert_eq!(session.chunks.len(), 2);
        assert_eq!(session.chunks[1].channel, ShellChannel::Stderr);
    }

    #[test]
    fn dropped_events_accumulate_without_touching_text() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.apply_event(ExecEvent::Dropped {
            channel: ShellChannel::Stdout,
            count: 3,
        });
        session.apply_event(ExecEvent::Dropped {
            channel: ShellChannel::Stdout,
            count: 2,
        });
        assert_eq!(session.dropped, 5);
        assert_eq!(session.text(), "");
    }

    #[test]
    fn exit_error_and_closed_stop_the_pane_accepting_input() {
        let mut exited = TerminalSession::new("ns", "pod", 80, 24);
        exited.apply_event(ExecEvent::Exit(ExecExitCode::Code(0)));
        assert!(!exited.is_live());

        let mut errored = TerminalSession::new("ns", "pod", 80, 24);
        errored.apply_event(ExecEvent::Error("boom".to_owned()));
        assert!(!errored.is_live());
        assert_eq!(errored.status, TerminalStatus::Errored("boom".to_owned()));

        let mut closed = TerminalSession::new("ns", "pod", 80, 24);
        closed.apply_event(ExecEvent::Closed);
        assert!(!closed.is_live());
    }

    #[test]
    fn send_line_appends_a_newline_and_wraps_stdin() {
        let session = TerminalSession::new("ns", "pod", 80, 24);
        let command = session.send_line("ls").expect("live pane sends");
        assert_eq!(command, ExecCommand::Stdin(b"ls\n".to_vec()));
    }

    #[test]
    fn send_line_is_a_noop_once_the_pane_is_no_longer_live() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.apply_event(ExecEvent::Closed);
        assert!(session.send_line("ls").is_none());
    }

    #[test]
    fn output_past_the_cap_keeps_the_newest_bytes_and_counts_the_dropped() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        let huge = "a".repeat(MAX_OUTPUT_BYTES + 50_000);
        assert!(session.apply_output(&huge));
        assert_eq!(session.text().len(), MAX_OUTPUT_BYTES);
        assert_eq!(session.dropped, 50_000);

        session.apply_output("tail");
        assert_eq!(session.text().len(), MAX_OUTPUT_BYTES);
        assert!(session.text().ends_with("tail"));
        assert_eq!(session.dropped, 50_004);
    }

    #[test]
    fn trimming_output_lands_on_a_utf8_boundary() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.apply_output(&"a".repeat(MAX_OUTPUT_BYTES - 1));
        session.apply_output("éé");
        let text = session.text();
        assert!(text.len() <= MAX_OUTPUT_BYTES);
        assert!(text.chars().all(|c| c == 'a' || c == 'é'));
        assert!(session.dropped >= 2);
    }

    #[test]
    fn limits_label_names_the_ttl_and_the_role() {
        let session = TerminalSession::new("ns", "pod", 80, 24);
        assert_eq!(session.limits_label(), None);
        let admin = session.clone().with_limits(Some(3600), Some(true));
        assert_eq!(admin.limits_label().as_deref(), Some("ttl 3600s · admin"));
        let restricted = session.with_limits(Some(900), Some(false));
        assert_eq!(
            restricted.limits_label().as_deref(),
            Some("ttl 900s · restricted")
        );
    }

    #[test]
    fn resize_updates_the_panes_own_size_and_emits_the_command() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        let command = session.resize(133, 41);
        assert_eq!(
            command,
            ExecCommand::Resize(ExecResize {
                cols: 133,
                rows: 41
            })
        );
        assert_eq!((session.cols, session.rows), (133, 41));
    }

    #[test]
    fn detach_closes_the_pane_locally_and_emits_the_command() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        let command = session.detach();
        assert_eq!(command, ExecCommand::Detach);
        assert_eq!(session.status, TerminalStatus::Closed);
    }

    #[test]
    fn streamed_text_opens_the_pane_and_appends_in_order() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        assert!(session.apply_output("$ "));
        assert!(session.apply_output("ls\n"));
        assert_eq!(session.status, TerminalStatus::Open);
        assert_eq!(session.text(), "$ ls\n");
    }

    #[test]
    fn empty_output_does_not_touch_the_pane() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        assert!(!session.apply_output(""));
        assert_eq!(session.status, TerminalStatus::Connecting);
        assert!(session.chunks.is_empty());
    }

    #[test]
    fn a_failure_keeps_the_servers_own_words_and_stops_input() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.fail("no shell pod openkite-shell-abc in openkite");
        assert_eq!(
            session.status,
            TerminalStatus::Errored("no shell pod openkite-shell-abc in openkite".to_owned())
        );
        assert!(session
            .text()
            .contains("no shell pod openkite-shell-abc in openkite"));
        assert!(session.input("ls", true).is_none());
    }

    #[test]
    fn a_remote_echoing_shell_never_prints_the_keystroke_twice() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        assert_eq!(session.echo, Echo::Remote);
        assert_eq!(session.input("ls", true).as_deref(), Some("ls\n"));
        assert_eq!(session.text(), "");
        session.apply_output("ls\n");
        assert_eq!(session.text(), "ls\n");
    }

    #[test]
    fn a_local_echo_pane_shows_what_was_typed() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.echo = Echo::Local;
        session.input("pwd", true);
        assert_eq!(session.text(), "pwd\n");
    }

    #[test]
    fn input_is_a_noop_once_the_session_closed() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        session.close();
        assert_eq!(session.status, TerminalStatus::Closed);
        assert!(session.input("ls", true).is_none());
        assert_eq!(session.text(), "");
    }

    #[test]
    fn only_a_settled_size_becomes_a_request() {
        let mut session = TerminalSession::new("ns", "pod", 80, 24);
        assert_eq!(session.request_size(80, 24), None);
        assert_eq!(session.request_size(0, 0), None);
        assert_eq!(session.request_size(120, 40), Some((120, 40)));
        assert_eq!(session.request_size(120, 40), None);
        assert_eq!(session.request_size(121, 40), Some((121, 40)));
    }
}
