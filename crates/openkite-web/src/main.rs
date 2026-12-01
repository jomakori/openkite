//! Process entry point for the browser shell.
//!
//! wasm32 never runs this binary (the hydration client is loaded as a
//! `<script type="module">`, not spawned as a process), and `openkite_web::serve`
//! is gated out of that target entirely, so the real `main` below is native-only;
//! a stub keeps `cargo check --target wasm32-unknown-unknown` building the `[[bin]]`
//! target without reaching axum/tokio.

#[cfg(not(target_arch = "wasm32"))]
use openkite_web::serve;

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() -> std::io::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("openkite-web {}", openkite_web::version());
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(
                // `dioxus_document` logs an error whenever a component registers a stylesheet,
                // because the SSR renderer has no browser document to put it in. The markup is
                // emitted anyway; silence that one module instead of logging per request.
                |_| tracing_subscriber::EnvFilter::new("info,dioxus_document=off"),
            ),
        )
        .init();

    serve().await
}

#[cfg(target_arch = "wasm32")]
fn main() {}
