# Console captures at `b3d7d8e`

Evidence for the parity gate merged in #367: the design contract is asserted by
`crates/openkite-ui/tests/parity.rs` and the surfaces by
`crates/openkite-web/tests/parity.rs`, but neither can prove a click opens the
inspector. These captures come from a hydrated build of that merge commit
(`OPENKITE_DATA_MODE=fixtures`, wasm client bound with `wasm-bindgen --out-name
openkite`) driven over CDP.

| File | What it shows |
| --- | --- |
| `console-overview-1440.png` | overview at 1440, seeded cluster, stat row and attention list |
| `console-pods-1440.png` | pods table with the filter bar and the six seeded pods |
| `console-inspector-1440.png` | the same table after clicking `api-7d9f-abcde` — inspector open at its own name |
| `console-inspector-390.png` | the same click at 390x844: full-bleed panel, scrim shown, tabs and facts intact |

## Click path

Clicking the first row, then pressing Escape, on each surface with data:

| Surface | Rows | Click | Escape | Panel title |
| --- | --- | --- | --- | --- |
| `/cluster/namespaces` | 3 | open | closed | `argocd` |
| `/cluster/nodes` | 2 | open | closed | `demo-a` |
| `/cluster/events` | 4 | open | closed | `cache-2f1a-uvwxy.0000` |
| `/workloads/pods` | 6 | open | closed | `api-7d9f-abcde` |
| `/workloads/deployments` | 4 | open | closed | `api` |
| `/argocd` | 1 | open | closed | `demo-checkout` |
| `/custom-resources/applications` | 1 | open | closed | `demo-checkout` |

`/overview` has no table by design. `/argocd/projects` and `/argocd/repositories`
serve a denial instead of a table because the fixture scenario seeds only
`argoproj.io/applications`; that gap is tracked in OKT-313, not a claim of this
capture set.

Text in all four captures was read back with local OCR, so the labels quoted
above are what the pixels actually say.
