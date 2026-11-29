//! Port-forward wire contract: the entry a host lists and a view renders.
//!
//! A forward belongs to the host, never to the view that happens to show it; this type is only
//! the snapshot a view receives, so switching views cannot take the socket with it.
use serde::{Deserialize, Serialize};

/// One active port-forward, as a host lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForwardEntry {
    /// Host-assigned identity; stable across a restart of the same forward.
    pub id: u64,
    /// Namespace of the forwarded pod.
    pub namespace: String,
    /// Pod the forward reaches.
    pub pod: String,
    /// Port on the pod.
    pub remote_port: u16,
    /// Port bound on the loopback interface.
    pub local_port: u16,
}

impl ForwardEntry {
    /// The loopback URL a browser reaches the forwarded port at.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.local_port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(local_port: u16) -> ForwardEntry {
        ForwardEntry {
            id: 1,
            namespace: "default".to_owned(),
            pod: "web-0".to_owned(),
            remote_port: 8080,
            local_port,
        }
    }

    #[test]
    fn url_points_at_the_loopback_port() {
        assert_eq!(entry(49152).url(), "http://127.0.0.1:49152");
    }
}
