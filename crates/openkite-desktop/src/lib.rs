//! Desktop shell: native webview over an in-process engine channel

/// What this host can do — the one place the desktop shell says it.
///
/// The console and the cluster client share this process, so the terminal, exec and port-forward
/// controls the browser host explains away are real here. Views take this descriptor; none of
/// them asks what it was compiled for.
pub fn host_capabilities() -> openkite_ui::HostCapabilities {
    openkite_ui::HostCapabilities::desktop()
}
