# Release candidate receipts (private period, 2026-11-14)

No binaries are committed (the toolchain artifacts are 26-37 MB each); their digests are in the manifests and
reproducibility reports, and the store they were built into is outside the repository.

- `reproducibility-before-fix.json`: commit `74fd71a`; the two clean builds **differ** (build path baked into `.rodata` by
  `env!("CARGO_MANIFEST_DIR")` in `src/wasm_shared.rs`; ThinLTO local-symbol suffixes). Retained failing attempt with the
  diffoscope-style section/string explanation.
- `reproducibility-after-fix.json` (commit `8be3020`) and `reproducibility-after-fix-second-commit.json` (commit `ccb9706`):
  both binaries and the deterministic source archive are bit-for-bit identical across the two builds. The builds differ
  in path, HOME, USER, TZ, locale, job count, start time (+45 s) and effective uid (user namespace, uid 0). Same host,
  kernel, glibc and Rust toolchain; one real account.
- `releases/<id>/`: signed manifest (`manifest.json`, frozen canonical bytes), detached signature, `meta/` (SBOM, notices,
  provenance, docs example report, install notes) and the verification report produced by `release.py verify` with the
  separately supplied trust store `khan/release/trust/private-test-trust-store.json`. The signing key is a private-period
  test key kept outside the repository; the real signer, custody and trust-root delivery are external gates.
- `install-rehearsal.json`: offline (no network interface) install, upgrade, rollback, uninstall of the two real releases
  plus six negative steps, each executing the installed `khan` where applicable.
- `clean-container-run.json`: K012-AC01 local form, AOT fixture in a Docker image of five files.
- `policy-scan.json`: the workflow policy scan over the whole repository (4 workflows, no violation).
