# Bootstrap dependency choices

The compiler uses exact `sha2 = "=0.11.3"`, `libc = "=0.2.191"`, `serde = "=1.0.230"` and `serde_json = "=1.0.157"`, with registry checksums and transitive versions in Cargo.lock. The shared digest wrapper accepts bytes and exposes no filesystem, process, clock, environment or network authority. Hashes identify content; they do not authenticate a package publisher or prove source semantics.

Two primary-source candidates were inspected for package SHA-256: RustCrypto sha2 and ring. RustCrypto supplies the required SHA-256 API in pure Rust and declares MIT OR Apache-2.0; ring supplies a broader digest/crypto interface with native implementation/build and a more extensive license inventory. The selected small wrapper needs only SHA-256, so sha2 avoids introducing ring's broader native build boundary. This is a dependency decision, not a cryptographic audit or security certification. Sources: [sha2 API](https://docs.rs/sha2/0.11.0/sha2/), [sha2 manifest](https://github.com/RustCrypto/hashes/blob/master/sha2/Cargo.toml), [ring repository and license files](https://github.com/briansmith/ring), [ring manifest](https://github.com/briansmith/ring/blob/main/Cargo.toml).

The observed sha2 0.11.3 source requires Rust1.88; the compiler's current enforced experimental minimum is Rust1.100.1. Its default CPU feature dispatch chooses implementation paths, without changing the required SHA-256 output. No constant-time, FIPS, confidentiality or GPU authenticity claim follows from these uses. Known answers and independently checked host SHA-256 exercise the actual wrapper, not a handwritten replacement.

The [current machine inventory](dependencies/rust-inventory-v2.json) records exact locked package versions, registry checksums, resolved features/edges and declared licenses from actual offline Cargo metadata. Optional upstream declarations are recorded separately from resolved dependencies. The [earlier inventory](dependencies/rust-inventory-v1.json) describes the earlier two-dependency checkpoint. All resolved crate source was already cached locally; no installer, unpinned download, vendoring or external source modification was performed. Normal builds/tests use `--locked --offline`. Adding or changing dependencies requires refreshed lock, metadata, tests and source/profile identities.

The declared upstream grants are recorded for review. The [license bundle](dependencies/license-bundle-v1.json) now pins the exact license/notice bytes (content-addressed under `dependencies/licenses/`) of every component the release redistributes (the locked crates linked into the binaries, the Rust standard library, the vendored QuickJS tarball and AMD fixture notice, and the project license texts) and inventories the build tools (rustc, LLVM source, OpenSSL) as non-redistributed; `release.py package` blocks when any shipped component lacks pinned bytes, and the release SBOM is CycloneDX 1.5 validated by the validator pinned in [sbom-validator-pin-v1.json](dependencies/sbom-validator-pin-v1.json). The project's counsel redistribution review (B-LEGAL), the copyright holder (C-PUBLICATION), full transitive build-input reproducibility, advisory audit and the real release signer remain open under P007-T05/P016; the bundle is an inventory of observed licenses, not legal clearance. Native CUDA/toolkit/assembler redistribution remains a separate obligation, and no NVIDIA driver/toolkit is bundled.

The exact libc platform binding supplies documented Linux file flags and the descriptor-bound link operation for new package outputs. It was already present in the resolved cache/lock graph before becoming a direct dependency. This does not widen source-package build authority or bundle a driver.

Serde supplies the maintained JSON syntax implementation for the experimental stdio language server. A Khan-owned visitor enforces byte/depth/token ceilings and rejects duplicate decoded keys before accepting a value. It exposes no filesystem, process or execution capability. Tests exercise actual JSON syntax, Unicode, duplicate keys and quota rejection; these are parser regression evidence, not a protocol or sandbox proof. Source: [serde_json API](https://docs.rs/serde_json/1.0.157/serde_json/) and locally cached manifests reflected in the inventory. Shared parsing avoids a second hand-written JSON implementation; the compiler's language parser remains separate.

The separate, unpublished [Rust-C-API inventory](dependencies/rust-capi-inventory-v1.json)
records 27 registry dependencies from its actual locked Cargo metadata, including
exact `mlir-sys = 230.0.2` and generated bindings. Its build selects an explicit
LLVM23.1.7/MLIR SDK; it does not bundle that SDK, select the compiler architecture
or link a Khan C++ printing adapter. The [bootstrap pins](bootstrap/pins.json)
record the exact upstream tag, commit and downloaded archive identity, separately
from the earlier signature-verified Fedora SDK experiment. Source bootstrap and consumer
boundaries are documented in the [MLIR experiment](docs/spec/mlir.md).

On 2026-10-14, actual `cargo audit --json --no-fetch` runs checked the compiler,
Rust-C-API, browser-compiler and VM lockfiles against the cached 1,310-advisory
RustSec database. Each reported zero known vulnerabilities and no warnings.
These reports do not cover LLVM, QuickJS, npm, CUDA, malicious build scripts,
license compliance or undisclosed vulnerabilities. The no-fetch JSON reports
omit database commit/time; their raw commands/results remain in private recovery
evidence. This scoped advisory observation does not close the broader dependency,
legal, reproducibility or release gates.
