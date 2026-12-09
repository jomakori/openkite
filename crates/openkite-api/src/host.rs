//! What the host process can do, as distinct from what the identity may do.
//!
//! One console, two shells: a page served to a browser and the native desktop app. They render the
//! same components, but the browser cannot hold an exec channel and cannot listen on a local port,
//! so a control it cannot honour has to be explained instead of offered. This module is the single
//! description of that difference — the views read it, the shells fill it in, and no component
//! asks what it was compiled for.
//!
//! It lives in the shared crate because that is the only crate the shells and the views may both
//! depend on: the UI may not reach into a shell, and a shell may not reach into another shell.

use serde::{Deserialize, Serialize};

/// One ability the console can offer, named so a missing one can be explained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HostFeature {
    /// An interactive terminal against a pod.
    Terminal,
    /// A local port forwarded to a pod port.
    PortForward,
    /// Saving an object's bytes to the reader's machine.
    FileDownload,
    /// Running a command and reading its output.
    Exec,
}

impl HostFeature {
    /// Every ability a host describes, in a stable order.
    pub const ALL: [HostFeature; 4] = [
        HostFeature::Terminal,
        HostFeature::PortForward,
        HostFeature::FileDownload,
        HostFeature::Exec,
    ];

    /// The word a reader would use for it, lower case so it can start a sentence's object.
    pub const fn label(self) -> &'static str {
        match self {
            HostFeature::Terminal => "terminal",
            HostFeature::PortForward => "port-forward",
            HostFeature::FileDownload => "file download",
            HostFeature::Exec => "exec",
        }
    }
}

/// Whether one ability exists on this host, and why not when it does not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapability {
    available: bool,
    /// Set exactly when `available` is false: the reason travels with the absence, so a view can
    /// explain it rather than merely drop the control.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl HostCapability {
    /// The host can do this.
    pub const fn available() -> Self {
        Self {
            available: true,
            reason: None,
        }
    }

    /// The host cannot, for `reason`.
    pub fn missing(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        debug_assert!(
            !reason.trim().is_empty(),
            "a missing capability without a reason cannot be explained"
        );
        Self {
            available: false,
            reason: Some(reason),
        }
    }

    /// Whether the control may be offered.
    pub const fn is_available(&self) -> bool {
        self.available
    }

    /// Why it is missing, when it is.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
}

/// Why neither host offers a download: the console has no surface that saves bytes yet.
const NO_DOWNLOAD_SURFACE: &str = "the console has no download surface yet";

/// Why the browser host has no port-forward: a tab cannot listen on the reader's localhost.
const NO_LOCAL_LISTENER: &str = "a browser tab cannot listen on a local port";

/// What one host can do, feature by feature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapabilities {
    pub terminal: HostCapability,
    pub port_forward: HostCapability,
    pub file_download: HostCapability,
    pub exec: HostCapability,
}

impl HostCapabilities {
    /// The browser host: a page driven from a tab.
    ///
    /// Exec and the terminal are real here — the page posts a line to the server, which runs it
    /// through the same pod exec path the shell uses, so the reader's browser holds no channel and
    /// does not need one. What a tab genuinely cannot do is bind the reader's `localhost`, so
    /// port-forward is the one ability that differs from the desktop shell.
    pub fn web() -> Self {
        Self {
            terminal: HostCapability::available(),
            port_forward: HostCapability::missing(NO_LOCAL_LISTENER),
            file_download: HostCapability::missing(NO_DOWNLOAD_SURFACE),
            exec: HostCapability::available(),
        }
    }

    /// The desktop host: the console and the cluster client share one process and one user, so
    /// the controls the browser lacks are real here.
    pub fn desktop() -> Self {
        Self {
            terminal: HostCapability::available(),
            port_forward: HostCapability::available(),
            file_download: HostCapability::missing(NO_DOWNLOAD_SURFACE),
            exec: HostCapability::available(),
        }
    }

    /// This host's answer for `feature`.
    pub fn capability(&self, feature: HostFeature) -> &HostCapability {
        match feature {
            HostFeature::Terminal => &self.terminal,
            HostFeature::PortForward => &self.port_forward,
            HostFeature::FileDownload => &self.file_download,
            HostFeature::Exec => &self.exec,
        }
    }

    /// This host's answer for `feature`, by the reader's word for it.
    pub fn capability_for(&self, label: &str) -> Option<&HostCapability> {
        HostFeature::ALL
            .iter()
            .find(|feature| feature.label() == label)
            .map(|feature| self.capability(*feature))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_host_explains_what_it_cannot_do() {
        let web = HostCapabilities::web();
        // Real on the browser host: the page's exec runs server-side.
        for feature in [HostFeature::Terminal, HostFeature::Exec] {
            assert!(
                web.capability(feature).is_available(),
                "the browser host can {} and must not hide it",
                feature.label()
            );
        }
        for feature in [HostFeature::PortForward, HostFeature::FileDownload] {
            let capability = web.capability(feature);
            assert!(
                !capability.is_available(),
                "the browser host must not claim {}",
                feature.label()
            );
            assert!(
                capability.reason().is_some(),
                "{} is missing on the browser host with no reason to show",
                feature.label()
            );
        }
        assert_eq!(
            web.port_forward.reason(),
            Some(NO_LOCAL_LISTENER),
            "the port-forward's reason is what the view quotes"
        );
    }

    #[test]
    fn the_desktop_host_offers_a_terminal_and_a_port_forward() {
        let desktop = HostCapabilities::desktop();
        for feature in [
            HostFeature::Terminal,
            HostFeature::PortForward,
            HostFeature::Exec,
        ] {
            let capability = desktop.capability(feature);
            assert!(
                capability.is_available(),
                "the desktop host can {} and must say so",
                feature.label()
            );
            assert_eq!(
                capability.reason(),
                None,
                "{} is available, so it carries no excuse",
                feature.label()
            );
        }
    }

    #[test]
    fn a_disabled_capability_always_carries_a_reason() {
        for host in [HostCapabilities::web(), HostCapabilities::desktop()] {
            for feature in HostFeature::ALL {
                let capability = host.capability(feature);
                assert_eq!(
                    capability.is_available(),
                    capability.reason().is_none(),
                    "{} on this host answers for itself in both directions",
                    feature.label()
                );
            }
        }
    }

    #[test]
    fn the_two_hosts_differ_only_in_their_capabilities() {
        let web = HostCapabilities::web();
        let desktop = HostCapabilities::desktop();
        assert_ne!(
            web, desktop,
            "the hosts must differ, or nothing is declared"
        );

        let differ: Vec<&str> = HostFeature::ALL
            .iter()
            .filter(|feature| web.capability(**feature) != desktop.capability(**feature))
            .map(|feature| feature.label())
            .collect();
        assert_eq!(
            differ,
            vec!["port-forward"],
            "the shells differ in exactly the ability a browser tab cannot hold"
        );
        assert_eq!(
            web.file_download, desktop.file_download,
            "a capability neither host offers is the same answer from both"
        );
        assert_eq!(
            web.capability_for("terminal"),
            Some(&web.terminal),
            "the label lookup and the field agree"
        );
    }

    #[test]
    fn a_descriptor_survives_the_wire() {
        let web = HostCapabilities::web();
        let json = serde_json::to_string(&web).expect("a descriptor is wire data");
        let back: HostCapabilities = serde_json::from_str(&json).expect("and reads back");
        assert_eq!(back, web);
    }
}
