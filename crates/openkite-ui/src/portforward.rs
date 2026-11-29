//! Port-forward pane state: the forwards a pane lists and the actions only a host can perform.
//!
//! Mirrors `terminal`'s split from its view: this file touches no socket. A forward lives in the
//! host's registry, so switching views cannot drop it; the pane only names the host action a
//! control maps to and never holds the listener itself.
use openkite_api::portforward::ForwardEntry;

/// What the pane asks its host to do with one forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortForwardAction {
    /// Reopen the pod-side session, keeping the forward's id, local port and URL.
    Restart(u64),
    /// Close the forward's socket; closing its tab is what asks for this.
    Stop(u64),
    /// Put the forward's loopback URL on the clipboard.
    CopyUrl(String),
}

/// The forwards one pane lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortForwardPane {
    forwards: Vec<ForwardEntry>,
}

impl PortForwardPane {
    /// A pane over the forwards a host last listed.
    pub fn new(forwards: Vec<ForwardEntry>) -> Self {
        Self { forwards }
    }

    /// The listed forwards, in the order the host returned them.
    pub fn forwards(&self) -> &[ForwardEntry] {
        &self.forwards
    }

    /// Whether the host holds no forwards.
    pub fn is_empty(&self) -> bool {
        self.forwards.is_empty()
    }

    /// The loopback URL of one listed forward.
    pub fn url(&self, id: u64) -> Option<String> {
        self.entry(id).map(ForwardEntry::url)
    }

    /// Restart action for a listed forward.
    pub fn restart(&self, id: u64) -> Option<PortForwardAction> {
        self.entry(id).map(|_| PortForwardAction::Restart(id))
    }

    /// Copy-URL action for a listed forward.
    pub fn copy_url(&self, id: u64) -> Option<PortForwardAction> {
        self.url(id).map(PortForwardAction::CopyUrl)
    }

    /// Closing a forward's tab: drop the row and ask the host to close the socket.
    pub fn close_tab(&mut self, id: u64) -> Option<PortForwardAction> {
        let position = self.forwards.iter().position(|entry| entry.id == id)?;
        self.forwards.remove(position);
        Some(PortForwardAction::Stop(id))
    }

    fn entry(&self, id: u64) -> Option<&ForwardEntry> {
        self.forwards.iter().find(|entry| entry.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, pod: &str, local_port: u16) -> ForwardEntry {
        ForwardEntry {
            id,
            namespace: "default".to_owned(),
            pod: pod.to_owned(),
            remote_port: 8080,
            local_port,
        }
    }

    fn pane() -> PortForwardPane {
        PortForwardPane::new(vec![entry(1, "web-0", 49152), entry(2, "web-1", 49153)])
    }

    #[test]
    fn a_pane_lists_every_forward_with_its_url() {
        let pane = pane();

        assert_eq!(pane.forwards().len(), 2);
        assert_eq!(pane.url(1).as_deref(), Some("http://127.0.0.1:49152"));
        assert_eq!(pane.url(2).as_deref(), Some("http://127.0.0.1:49153"));
        assert!(!pane.is_empty());
    }

    #[test]
    fn only_listed_forwards_produce_actions() {
        let pane = pane();

        assert_eq!(pane.restart(2), Some(PortForwardAction::Restart(2)));
        assert_eq!(
            pane.copy_url(1),
            Some(PortForwardAction::CopyUrl(
                "http://127.0.0.1:49152".to_owned()
            ))
        );
        assert_eq!(pane.restart(9), None);
        assert_eq!(pane.copy_url(9), None);
    }

    #[test]
    fn closing_a_tab_drops_its_row_and_asks_the_host_to_stop_it() {
        let mut pane = pane();

        assert_eq!(pane.close_tab(1), Some(PortForwardAction::Stop(1)));

        assert_eq!(pane.forwards().len(), 1);
        assert_eq!(pane.url(1), None);
        assert_eq!(pane.url(2).as_deref(), Some("http://127.0.0.1:49153"));
        assert_eq!(pane.close_tab(1), None, "a closed tab closes once");
    }
}
