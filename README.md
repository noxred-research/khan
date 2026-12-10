# Khan

[![License: Apache-2.0 WITH LLVM-exception](https://img.shields.io/badge/license-Apache--2.0%20WITH%20LLVM--exception-blue)](LICENSE) [![CI](https://github.com/noxred-research/khan/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/noxred-research/khan/actions/workflows/ci.yml) [![Status: experimental](https://img.shields.io/badge/status-experimental-orange)](docs/implementation-status.md) [![Rust 1.100.1](https://img.shields.io/badge/rust-1.100.1-orange?logo=rust)](rust-toolchain.toml) [![Security policy](https://img.shields.io/badge/security-policy-informational?logo=github)](SECURITY.md) [![REUSE compliant](https://img.shields.io/badge/REUSE-compliant-green)](REUSE.toml)

Khan is a statically checked, stack-based systems language with explicit ownership, targeting native CPUs, WebAssembly and GPUs from one source language. This repository holds the compiler, runtimes, the normative specification, tests and the verification data they consume.

**Status: experimental.** Khan is not released and no stability, security or support commitment is made yet. Language profiles carry `experiment` names and may change incompatibly. What works today is described, scoped to local evidence, in [docs/implementation-status.md](docs/implementation-status.md).

## What is here

| Path | Contents |
| --- | --- |
| `src/` | Compiler (parser, checker, ownership verifier, KIR, backends), CLI (`khan`) and language server |
| `runtime/` | Native runtime support linked into AOT output |
| `vm/`, `browser-compiler/` | Common32 CPU VM and the browser source compiler (Rust, built to Wasm) |
| `web/` | Wasm/WebGPU loaders, Worker scheduler and Node/browser tests |
| `quickjs/`, `editors/`, `bootstrap/` | QuickJS embedding, Vim/Emacs/LSP adapters, bootstrap comparison arms |
| `docs/spec/` | Normative language and tooling specification (start at [language-reference.md](docs/spec/language-reference.md)) |
| `docs/policy/` | Stability, support-tier, CI and release-notes policy drafts |
| `examples/`, `tests/`, `conformance/` | Example programs, Rust integration tests, frozen conformance corpus |
| `verification/`, `evidence/`, `proofs/`, `benchmarks/`, `release/` | Rule-fixture index, recorded evidence, proofs, benchmark corpus/receipts and release rehearsal records |
| `tools/`, `ci/`, `schemas/` | Python/Node tooling, CI policy and JSON contract schemas |

## Build and test

The toolchain is pinned in `rust-toolchain.toml` (Rust 1.100.1, edition 2024). Dependencies are locked.

```sh
cargo build --locked
cargo test --locked
cargo run -- check examples/square.kh
cargo run -- run examples/square.kh
cargo run -- build examples/square.kh --experimental-llvm -o target/square && target/square
```

`make` runs the repository checks (`make check`, `make test`, `make docs` and the per-area targets such as `make compiler`, `make vm`, `make web`, `make tooling`). Several targets need an explicitly selected external toolchain (LLVM/MLIR 23.1.7, Chromium, Lean, vim-lsp) and refuse to run without it; see the `Makefile` and [docs/spec/ci.md](docs/spec/ci.md).

Some tools (`tools/benchmark.py`, `tools/evidence.py`) accept `--design-root`, which points at a checkout of the private design-record repository. It is optional for building and testing and is only needed to validate registers that cross-reference design records.

### What CI runs

[`ci.yml`](.github/workflows/ci.yml) builds the compiler on a GitHub-hosted runner with the pinned toolchain, type-checks every target, runs the Rust unit tests (minus the toolchain-dependent ones listed with reasons in `ci/hosted-skip.json`), the frontend and language-server suites and the Python tooling tests that need no external toolchain, and scans the tree for host identity and secret shapes (`tools/public_hygiene.py`). Formatting (`cargo fmt --check` for every crate) and Clippy with warnings denied (the compiler, VM and browser-compiler crates) also run there and locally through `make lint`; `bootstrap/rust-capi` needs the LLVM SDK and is linted by `make bootstrap`. [`security.yml`](.github/workflows/security.yml) runs gitleaks over the full history and `cargo deny` over the four Cargo manifests. Suites that need an exact LLVM/MLIR 23.1.7 SDK, a GPU, a browser, Lean, the editor clients or the pinned CycloneDX validator install (`tools/test_release.py`) run locally only; the reason for each is in the `Makefile` and [docs/spec/ci.md](docs/spec/ci.md). Recorded evidence that names external tool locations uses neutral placeholder paths; set `KHAN_TOOLCHAINS_DIR` to the directory that holds your out-of-repository toolchains.

## Specification and documentation

- [Language reference](docs/spec/language-reference.md) — consolidated reference
- [Grammar](docs/spec/grammar.md)
- [Tooling](docs/spec/tooling.md), [CI](docs/spec/ci.md), [release qualification](docs/spec/release-qualification.md)
- [Implementation status](docs/implementation-status.md)

## Contributing, security, license

Outside contributions are not accepted yet; see [CONTRIBUTING.md](CONTRIBUTING.md) and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

Code is licensed under Apache-2.0 (with the LLVM exception where annotated); documentation prose is CC-BY-4.0. See [LICENSE](LICENSE), `LICENSES/` and [REUSE.toml](REUSE.toml). Third-party dependencies are listed in [DEPENDENCIES.md](DEPENDENCIES.md) and third-party notices in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
