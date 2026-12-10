# Third-party notices

Khan is licensed as described in [LICENSE](LICENSE), `LICENSES/` and [REUSE.toml](REUSE.toml). This file lists the third-party material that is part of this repository. It is an inventory of observed licenses, not legal clearance.

| Material | Where | License |
| --- | --- | --- |
| QuickJS 2026-06-04 (Fabrice Bellard, Charlie Gordon) | `quickjs/quickjs-2026-06-04.tar.xz`, `quickjs/LICENSE.quickjs` | MIT |
| AMD HIP header excerpt used as a test fixture | `tests/fixtures/hip_driver.c` | MIT |
| Agent Client Protocol JSON schema snapshot (schema-v1.25.0) | `schemas/acp/` | Apache-2.0 |
| Contributor Covenant 2.1 text (adapted) | `CODE_OF_CONDUCT.md` | CC BY 4.0 |
| Rust crates linked into the binaries and the Rust standard library | `Cargo.lock`, `dependencies/` | per crate; license and notice bytes are pinned in `dependencies/license-bundle-v1.json` and stored under `dependencies/licenses/` |
| LLVM/MLIR 23.1.7, Lean, Chromium, emsdk, vim-lsp, Vimspector, dape | not in this repository | fetched by pinned, digest-verified procedures described in the specification; their licenses apply to what you download |

The exact versions, checksums and declared licenses of the Rust dependencies are in [dependencies/rust-inventory-v2.json](dependencies/rust-inventory-v2.json); see also [DEPENDENCIES.md](DEPENDENCIES.md).
