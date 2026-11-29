//! Port-forward registry: the host-owned set of forwards that outlives the view listing them.
//!
//! Each forward binds a loopback listener and proxies every accepted connection to the pod over
//! the kube port-forward protocol. The registry, not the pane, owns the listener and the
//! sessions, so switching views cannot drop a forward; stopping it (or closing its tab) is what
//! takes the socket down.
use std::collections::BTreeMap;
use std::future::Future;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, Portforwarder};
use kube::Client;
use openkite_api::portforward::ForwardEntry;
use tokio::io::{copy_bidirectional, AsyncRead, AsyncWrite, DuplexStream, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, Mutex};
use tokio::task::JoinHandle;

use super::error::DriverError;
use crate::portforward::PortForwardSession;

/// What one forward reaches: a pod port in a namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardTarget {
    /// Namespace of the forwarded pod.
    pub namespace: String,
    /// Pod the forward reaches.
    pub pod: String,
    /// Port on the pod.
    pub remote_port: u16,
}

impl PortForwardTarget {
    /// A forward from the loopback interface into `remote_port` of `pod`.
    pub fn new(namespace: impl Into<String>, pod: impl Into<String>, remote_port: u16) -> Self {
        Self {
            namespace: namespace.into(),
            pod: pod.into(),
            remote_port,
        }
    }
}

/// A pod-side byte stream with whatever task feeds it.
pub trait ForwardStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T> ForwardStream for T where T: AsyncRead + AsyncWrite + Send + Unpin {}

/// The future one [`PortForwardOpener`] call returns.
pub type OpenStream<'a> =
    Pin<Box<dyn Future<Output = Result<Box<dyn ForwardStream>, DriverError>> + Send + 'a>>;

/// Opens one pod-side stream per accepted loopback connection.
pub trait PortForwardOpener: Send + Sync {
    /// Opens a stream to the target's remote port.
    fn open<'a>(&'a self, target: &'a PortForwardTarget) -> OpenStream<'a>;
}

/// Opens port-forward streams against a live cluster client.
pub struct KubePortForwardOpener {
    client: Client,
}

impl KubePortForwardOpener {
    /// Opens streams with `client`.
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

impl PortForwardOpener for KubePortForwardOpener {
    fn open<'a>(&'a self, target: &'a PortForwardTarget) -> OpenStream<'a> {
        Box::pin(async move {
            let pods: Api<Pod> = Api::namespaced(self.client.clone(), &target.namespace);
            let mut forwarder = pods.portforward(&target.pod, &[target.remote_port]).await?;
            let stream = forwarder
                .take_stream(target.remote_port)
                .ok_or(DriverError::MissingPortStream(target.remote_port))?;
            let stream: Box<dyn ForwardStream> = Box::new(KubeForwardStream { stream, forwarder });
            Ok(stream)
        })
    }
}

/// A forwarded stream plus the forwarder task feeding it; dropping it closes the websocket.
struct KubeForwardStream {
    stream: DuplexStream,
    forwarder: Portforwarder,
}

impl Drop for KubeForwardStream {
    fn drop(&mut self) {
        self.forwarder.abort();
    }
}

impl AsyncRead for KubeForwardStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for KubeForwardStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_shutdown(cx)
    }
}

/// The live forwards a host owns: start, list, restart and stop.
///
/// Dropping the registry stops every forward and closes their sockets, which is what a host that
/// is shutting down wants; a view going away never drops it.
pub struct PortForwardRegistry {
    opener: Arc<dyn PortForwardOpener>,
    next_id: AtomicU64,
    forwards: Mutex<BTreeMap<u64, Forward>>,
}

/// One registered forward and the task serving its listener.
struct Forward {
    entry: ForwardEntry,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl PortForwardRegistry {
    /// A registry that opens its streams through `opener`.
    pub fn new(opener: Arc<dyn PortForwardOpener>) -> Self {
        Self {
            opener,
            next_id: AtomicU64::new(0),
            forwards: Mutex::new(BTreeMap::new()),
        }
    }

    /// Binds a free loopback port and forwards it to the target.
    pub async fn start(&self, target: PortForwardTarget) -> Result<ForwardEntry, DriverError> {
        let id = self.next_id();
        self.register(id, target, None).await
    }

    /// Binds `local_port` and forwards it to the target.
    pub async fn start_on(
        &self,
        target: PortForwardTarget,
        local_port: u16,
    ) -> Result<ForwardEntry, DriverError> {
        let id = self.next_id();
        self.register(id, target, Some(local_port)).await
    }

    /// Every active forward, in the order they were started.
    pub async fn list(&self) -> Vec<ForwardEntry> {
        self.forwards
            .lock()
            .await
            .values()
            .map(|forward| forward.entry.clone())
            .collect()
    }

    /// Reopens a forward's pod-side session, keeping its id, local port and URL.
    pub async fn restart(&self, id: u64) -> Result<ForwardEntry, DriverError> {
        let forward = self
            .forwards
            .lock()
            .await
            .remove(&id)
            .ok_or(DriverError::PortForwardNotFound(id))?;
        let target = PortForwardTarget {
            namespace: forward.entry.namespace.clone(),
            pod: forward.entry.pod.clone(),
            remote_port: forward.entry.remote_port,
        };
        let local_port = forward.entry.local_port;
        retire(forward).await;
        self.register(id, target, Some(local_port)).await
    }

    /// Stops a forward: closes its listener and every socket proxied through it.
    pub async fn stop(&self, id: u64) -> Result<(), DriverError> {
        let forward = self
            .forwards
            .lock()
            .await
            .remove(&id)
            .ok_or(DriverError::PortForwardNotFound(id))?;
        retire(forward).await;
        Ok(())
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    async fn register(
        &self,
        id: u64,
        target: PortForwardTarget,
        local_port: Option<u16>,
    ) -> Result<ForwardEntry, DriverError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, local_port.unwrap_or(0)))
            .await
            .map_err(DriverError::Io)?;
        let entry = ForwardEntry {
            id,
            namespace: target.namespace.clone(),
            pod: target.pod.clone(),
            remote_port: target.remote_port,
            local_port: listener.local_addr().map_err(DriverError::Io)?.port(),
        };
        let (shutdown, stopped) = oneshot::channel();
        let task = spawn_forward(id, self.opener.clone(), target, listener, stopped);
        self.forwards.lock().await.insert(
            id,
            Forward {
                entry: entry.clone(),
                shutdown,
                task,
            },
        );
        Ok(entry)
    }
}

/// Stops a forward and waits until its listener is closed, so a restart can rebind the port.
async fn retire(forward: Forward) {
    let _ = forward.shutdown.send(());
    let _ = forward.task.await;
}

fn spawn_forward(
    id: u64,
    opener: Arc<dyn PortForwardOpener>,
    target: PortForwardTarget,
    listener: TcpListener,
    mut stopped: oneshot::Receiver<()>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut connections: Vec<JoinHandle<()>> = Vec::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                accepted = listener.accept() => {
                    let Ok((socket, _peer)) = accepted else { continue };
                    connections.retain(|connection| !connection.is_finished());
                    let opener = opener.clone();
                    let target = target.clone();
                    connections.push(tokio::spawn(async move {
                        if let Err(error) = proxy_connection(opener, &target, socket).await {
                            tracing::debug!(%error, forward = id, "port-forward connection ended");
                        }
                    }));
                }
            }
        }
        for connection in connections {
            connection.abort();
        }
    })
}

async fn proxy_connection(
    opener: Arc<dyn PortForwardOpener>,
    target: &PortForwardTarget,
    mut local: TcpStream,
) -> Result<(), DriverError> {
    let stream = opener.open(target).await?;
    let mut session = PortForwardSession::new(target.remote_port, stream);
    let remote = session
        .stream_mut()
        .ok_or(DriverError::MissingPortStream(target.remote_port))?;
    copy_bidirectional(&mut local, remote)
        .await
        .map_err(DriverError::Io)?;
    session.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// Echoes every byte back, like a healthy pod service.
    struct EchoOpener;

    impl PortForwardOpener for EchoOpener {
        fn open<'a>(&'a self, _target: &'a PortForwardTarget) -> OpenStream<'a> {
            Box::pin(async {
                let (pod_side, mut peer) = tokio::io::duplex(1024);
                tokio::spawn(async move {
                    let mut buf = [0u8; 256];
                    while let Ok(read) = peer.read(&mut buf).await {
                        if read == 0 || peer.write_all(&buf[..read]).await.is_err() {
                            break;
                        }
                    }
                });
                let stream: Box<dyn ForwardStream> = Box::new(pod_side);
                Ok(stream)
            })
        }
    }

    fn registry() -> PortForwardRegistry {
        PortForwardRegistry::new(Arc::new(EchoOpener))
    }

    fn target(pod: &str) -> PortForwardTarget {
        PortForwardTarget::new("default", pod, 8080)
    }

    async fn roundtrip(port: u16) -> String {
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .expect("connect to the forwarded port");
        socket.write_all(b"ping").await.expect("write");
        let mut echoed = [0u8; 4];
        socket.read_exact(&mut echoed).await.expect("read echo");
        String::from_utf8(echoed.to_vec()).expect("utf-8")
    }

    /// Asserts the far end is gone, whether it closed with a FIN or reset the connection.
    async fn assert_closed(socket: &mut TcpStream) {
        let mut buf = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut buf))
            .await
            .expect("socket closed");
        match read {
            Ok(0) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("expected a closed socket, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn start_lists_a_forward_with_its_loopback_url() {
        let registry = registry();
        let entry = registry.start(target("web-0")).await.expect("start");
        let listed = registry.list().await;

        assert_eq!(listed, vec![entry.clone()]);
        assert_eq!(
            entry.url(),
            format!("http://127.0.0.1:{}", entry.local_port)
        );
        assert_eq!(roundtrip(entry.local_port).await, "ping");
    }

    #[tokio::test]
    async fn start_keeps_every_forward_on_its_own_port() {
        let registry = registry();
        let first = registry.start(target("web-0")).await.expect("start");
        let second = registry.start(target("web-1")).await.expect("start");

        assert_ne!(first.id, second.id);
        assert_ne!(first.local_port, second.local_port);
        assert_eq!(registry.list().await.len(), 2);
        assert_eq!(roundtrip(first.local_port).await, "ping");
        assert_eq!(roundtrip(second.local_port).await, "ping");
    }

    #[tokio::test]
    async fn start_on_pins_the_requested_local_port() {
        let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("probe");
        let port = probe.local_addr().expect("probe address").port();
        drop(probe);

        let registry = registry();
        let entry = registry
            .start_on(target("web-0"), port)
            .await
            .expect("start on a pinned port");

        assert_eq!(entry.local_port, port);
        assert_eq!(roundtrip(port).await, "ping");
    }

    #[tokio::test]
    async fn restart_keeps_the_id_and_local_url_on_a_fresh_session() {
        let registry = registry();
        let entry = registry.start(target("web-0")).await.expect("start");
        let mut open = TcpStream::connect((Ipv4Addr::LOCALHOST, entry.local_port))
            .await
            .expect("connect before restart");

        let restarted = registry.restart(entry.id).await.expect("restart");

        assert_eq!(restarted.id, entry.id);
        assert_eq!(restarted.local_port, entry.local_port);
        assert_eq!(registry.list().await, vec![restarted.clone()]);
        // The connection opened before the restart belongs to the old session and is closed.
        assert_closed(&mut open).await;
        assert_eq!(roundtrip(restarted.local_port).await, "ping");
    }

    #[tokio::test]
    async fn stop_closes_the_socket_an_open_connection_holds() {
        let registry = registry();
        let entry = registry.start(target("web-0")).await.expect("start");
        let mut open = TcpStream::connect((Ipv4Addr::LOCALHOST, entry.local_port))
            .await
            .expect("connect");
        open.write_all(b"ping").await.expect("write");
        let mut echoed = [0u8; 4];
        open.read_exact(&mut echoed).await.expect("read echo");

        registry.stop(entry.id).await.expect("stop");

        assert!(registry.list().await.is_empty());
        assert_closed(&mut open).await;
        assert!(matches!(
            registry.stop(entry.id).await,
            Err(DriverError::PortForwardNotFound(id)) if id == entry.id
        ));
    }

    #[tokio::test]
    async fn a_forward_outlives_the_listing_that_showed_it() {
        let registry = registry();
        let entry = registry.start(target("web-0")).await.expect("start");

        // A view is handed a listing, renders it, and goes away; the forward stays.
        {
            let listing = registry.list().await;
            assert_eq!(listing.len(), 1);
        }

        assert_eq!(registry.list().await, vec![entry.clone()]);
        assert_eq!(roundtrip(entry.local_port).await, "ping");
    }

    #[tokio::test]
    async fn closing_one_tab_stops_only_that_forward() {
        let registry = registry();
        let closed = registry.start(target("web-0")).await.expect("start");
        let kept = registry.start(target("web-1")).await.expect("start");

        registry.stop(closed.id).await.expect("stop the closed tab");

        assert_eq!(registry.list().await, vec![kept.clone()]);
        assert_eq!(roundtrip(kept.local_port).await, "ping");
    }
}
