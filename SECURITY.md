# Security

OpenKite handles Kubernetes credentials (kubeconfigs, tokens) — treat it as
security-sensitive.

- **No secrets in code.** Pass credentials via environment variables or a
  secret manager (e.g. Doppler).
- **Reporting a vulnerability:** open a private Plane issue (`OKT-*`) with
  `security` in the title, or contact the maintainer directly. Please do not
  disclose publicly before a fix lands.
- **Plugins run with host privileges:** review third-party plugins before
  enabling them.
- **Container images:** every pull request that changes code builds a
  `pr-<number>-<sha>` image, and the `Image Scan` job
  (`.github/workflows/image-scan.yml`) fails it on fixable HIGH or CRITICAL
  vulnerabilities.
- **Dependency advisories:** the `Audit Dependencies` job runs `cargo audit` on
  every pull request and carries the two accepted ignores — RUSTSEC-2026-0097
  (rand 0.7 through dioxus-desktop -> wry -> kuchikiki; that chain is declared
  only for Android targets, so it is lockfile-only here) and RUSTSEC-2024-0429
  (glib 0.18 `VariantStrIter` methods openkite does not call). The unmaintained
  crate advisories (RUSTSEC-2025-0057 fxhash, RUSTSEC-2024-0436 paste,
  RUSTSEC-2024-0370 proc-macro-error) are warnings rather than failures and
  clear with the dioxus-desktop 0.8 / gtk-rs 0.20 bumps.
