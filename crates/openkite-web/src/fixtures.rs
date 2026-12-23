//! Fixture-backed data source: boots the seeded fake apiserver in-process and points the
//! engine at it, so a preview with no cluster credential still renders a populated console.

use std::sync::OnceLock;

use tokio::runtime::Handle;
use tokio::sync::OnceCell;

use openkite_engine::Engine;
use openkite_engine_testkit::{demo, FakeApiserver};

use crate::Live;

/// Name the console shows for a fixture connection, where a kube context name would sit.
pub const CONTEXT: &str = "fixtures";

/// Whether this process should render fixtures instead of a cluster.
pub fn requested() -> bool {
    std::env::var("OPENKITE_DATA_MODE").is_ok_and(|mode| mode.eq_ignore_ascii_case("fixtures"))
}

/// The shared fixture apiserver, for the life of the process: dropping it would close
/// the port every client built against it points at.
static APISERVER: OnceCell<FakeApiserver> = OnceCell::const_new();

/// One-time fixture history bootstrap: seed history, then keep appending through the
/// same sampler the cluster path uses so every chart window stays live.
static DEMO_HISTORY: OnceCell<()> = OnceCell::const_new();

/// A handle to a dedicated, never-torn-down Tokio runtime that the apiserver's listener
/// task runs on. `#[tokio::test]` gives each test its own runtime that is dropped
/// (aborting every task spawned on it) the moment that test function returns; since
/// `APISERVER` is a single static shared across every test in the binary, starting the
/// server on whichever test's runtime happened to win the init race would strand every
/// other caller the instant that one test finished. Spawning the server on this
/// background runtime instead keeps its listener alive for the life of the process,
/// matching the `main.rs` production path where there is only ever one runtime anyway.
fn background_runtime() -> Handle {
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE
        .get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("build fixture apiserver runtime");
                tx.send(runtime.handle().clone())
                    .expect("send fixture apiserver runtime handle");
                // Parks this thread for the life of the process so the runtime (and
                // the apiserver task spawned on it) is never dropped.
                runtime.block_on(std::future::pending::<()>());
            });
            rx.recv().expect("receive fixture apiserver runtime handle")
        })
        .clone()
}

/// Returns the shared fixture apiserver, starting and seeding it on the first call.
/// `get_or_init` single-flights concurrent callers: the first one runs the init future
/// (start the server, then grant read access) while every other caller awaits that same
/// future instead of racing it to start its own server, which used to leave loser
/// servers dropped (and their sockets closed) under the old check-then-set `OnceLock`.
/// The init future runs on `background_runtime()` so the server outlives whichever
/// caller's own runtime happened to initialize it. Granting access inside the init
/// future also means no caller ever observes the server before it is fully seeded,
/// unlike the old per-connect grant loop that mutated the shared store while other
/// callers were concurrently listing against it.
async fn apiserver() -> &'static FakeApiserver {
    APISERVER
        .get_or_init(|| async {
            background_runtime()
                .spawn(async {
                    let server = FakeApiserver::start(demo::scenario()).await;

                    // The seeded store answers every access review with a denial
                    // unless a rule says otherwise, which would leave every table
                    // behind an RBAC wall. Grant read on the kinds the scenario
                    // seeds so the preview shows rows, and leave the rest denied.
                    for (group, resource) in [
                        ("", "namespaces"),
                        ("", "nodes"),
                        ("", "pods"),
                        ("", "events"),
                        ("apps", "deployments"),
                        ("argoproj.io", "applications"),
                        ("argoproj.io", "applicationsets"),
                        ("argoproj.io", "appprojects"),
                        ("apiextensions.k8s.io", "customresourcedefinitions"),
                        (demo::GADGET_GROUP, demo::GADGET_PLURAL),
                        (demo::METRICS_GROUP, "pods"),
                        (demo::METRICS_GROUP, "nodes"),
                    ] {
                        for verb in ["list", "get", "watch"] {
                            server.allow_access(verb, group, resource, None);
                        }
                    }

                    server
                })
                .await
                .expect("fixture apiserver init task panicked")
        })
        .await
}

/// Connects to the seeded cluster.
pub async fn connect() -> Live {
    let apiserver = apiserver().await;

    tracing::info!(
        base_url = apiserver.base_url(),
        namespace = demo::NAMESPACE,
        "serving fixture data"
    );
    let live = Live::from_engine(Engine::from_client(apiserver.client(), CONTEXT));
    if let Some(client) = live.client() {
        // Seed once and keep sampling on the background runtime: the sampler must
        // outlive whichever test runtime happened to connect first, matching the
        // apiserver's own lifetime.
        DEMO_HISTORY
            .get_or_init(|| async move {
                crate::live::seed_demo_history(client.clone()).await;
                drop(background_runtime().spawn(crate::live::sample_pod_metrics(client)));
            })
            .await;
    }
    live
}

/// The shared fixture apiserver's base URL. Exposed so tests can confirm that every
/// concurrent `connect()` call lands on the same instance instead of each racing to
/// start (and then drop) its own.
pub async fn base_url() -> String {
    apiserver().await.base_url().to_owned()
}
