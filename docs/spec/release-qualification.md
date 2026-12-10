# Private release candidate flow: reproducibility, signed manifest, install and policy (P008-T04, P016-T03)

This documents and records the local, private-period release flow: two clean builds compared bit for bit, a release
manifest that describes bytes only and is signed with a key, a verifier, offline install/uninstall/upgrade/rollback into
scratch prefixes with migration fixtures, a clean-container run of AOT output, and the workflow policy scan. It
qualifies no profile, authorizes no publication and accepts no ADR. Nothing here uploads, tags, pushes or deploys.

## What is implemented

| Piece | File | Role |
|---|---|---|
| Contracts | `khan/schemas/v1/khan-{release-manifest,detached-signature,trust-store}.schema.json` (byte-identical copies of the `infrastructure` producer schemas, equality tested), `khan-install-state.schema.json` (khan-owned) | exact schemas; closed JSON-schema subset validator in `tools/release_contract.py` with the same format rules as `infrastructure/src/contracts.mjs` |
| Canonical bytes and signatures | `tools/release_contract.py` | frozen compact JSON bytes identical to `infrastructure` `freezeContract`; Ed25519 detached signatures through the OpenSSL CLI (3.5.9); signatures made in Python verify in the `infrastructure` Node verifier and vice versa (tested) |
| Reproducible builds | `tools/release_repro.py`, `tools/release.py repro` | two builds from `git archive <commit> khan` under different environments, byte comparison, diffoscope-style explanation |
| Packaging | `tools/release.py package` | refuses unless both builds are identical; writes the store, SBOM, notices, provenance, docs-example report, manifest and signature |
| Verifier | `tools/release_verify.py`, `release.py verify` | signature, role, validity window, revocation, schema, canonical form, every artifact and referenced file; fail-closed on unknown manifest versions |
| Installer | `tools/release_install.py`, `release.py install|upgrade|rollback|uninstall|doctor` | scratch-prefix install with staging, atomic pointer swap, install record schema 2 and schema 1 migration |
| Clean-container check | `tools/release_clean_run.py` | K012-AC01 local form |
| Policy scan | `tools/release_policy.py`, `release.py policy` | tag-triggered publish, publication triggers, SHA-pinned actions and release-workflow requirements across every workflow file |

## Reproducible-build method

Each build starts from `git archive <commit> khan`, vendors the locked crates into its own directory
(`cargo vendor --locked --offline`, identical `.cargo/config.toml`) and runs `cargo build --release --locked --offline`
for `khan` and `khan-macro-worker` with `SOURCE_DATE_EPOCH` set to the commit time, `-C debuginfo` unchanged, and
`--remap-path-prefix` for the checkout and the Rust toolchain. The two builds differ in checkout and target path (depth
and name), `HOME`, `USER`, `LOGNAME`, `TMPDIR`, `TZ` (UTC versus America/Los_Angeles), locale, `CARGO_BUILD_JOBS` (4
versus 16), wall-clock time (the second starts 45 s later) and effective uid (the second runs in a user namespace as uid
0 through `unshare --user --map-root-user`; there is only one real account, so this is not a second user). Same host,
kernel, glibc and Rust toolchain: reproducibility is measured for this profile only.

When bytes differ, `diff_report` explains them without an external tool (diffoscope is not installed): ELF section
table, per-section digest, exact differing ranges, and the printable strings inside them.

## Signing and trust: external gates

The manifest is signed with a **private-period test key** created by `release.py keygen` under
`/buildspace/workspace/khan-offline-toolchains-2026-10-14/release-test-keys/` (outside the repository, mode 0600;
`keygen` refuses a destination inside the repository). Only the public key appears in the committed trust store
`khan/release/trust/private-test-trust-store.json`. LICENSING_AND_GOVERNANCE records the decision as "Key-based
release-manifest signature; Proposed; exact signer and recovery procedure still to qualify". These remain **external
gates** that this tooling cannot close: the real signer and key custody, the recovery and rotation procedure, the
independent delivery of the trust root (a key fetched beside the archive does not authenticate it) and key
compromise/revocation drills. The verifier reads trust only from a separately supplied trust store, and refuses a store
containing the same public key under two roles, a revoked key, or a key outside its validity window.

A checksum or signature shows that bytes match what the holder of a trusted key signed. It does not establish who that
holder is, whether the build was isolated, or that the artifact is safe.

## Manifest scope

The release manifest is produced from the repository state (`khan` producer) and **describes bytes only**: artifact
names, object keys (`releases/<id>/<target>/<name>@sha256-<digest>`), sizes, digests, declared SPDX identifiers, the
locked-dependency digest, toolchain pins (rustc, cargo, OpenSSL, and the LLVM `llvmorg-23.1.7` tag, commit and
archive digest from `khan/bootstrap/pins.json`) and references to SBOM, provenance and install notes by digest. It carries no
claim of performance, support or qualification: `claims` is empty, the single target is `experimental`, and
`qualification.open_release_blockers` is the count of registry criteria not marked `covered` in
`khan/evidence/registry.json`.

## Redistribution, SBOM and executable documentation

`khan/dependencies/license-bundle-v1.json` lists every component the release redistributes and the toolchain that builds
it. Each shipped component resolves to exact license or notice bytes stored content-addressed under
`khan/dependencies/licenses/<sha256>.txt`: crates.io archive files whose archive digest equals the `Cargo.lock`
checksum, the Rust standard library notices of the pinned toolchain, the vendored QuickJS and AMD fixture notices (checked
against the committed source files) and the project license texts. `release.py package` blocks when a locked crate has no
component, a shipped component has no text, a text does not hash to its pin, a text's bytes do not contain the license it
is declared to provide, or the declared SPDX expression (`AND`, `OR`, `WITH`) is not satisfied by the bundled texts.
`third-party-notices.md` embeds every text byte-for-byte between digest-bearing markers; the verifier re-hashes each block.
The SBOM is CycloneDX 1.5, generated from the same bundle (statically linked crates, the standard library, vendored
source, documentation, and the build tools rustc, LLVM source and OpenSSL as `excluded` components), and is validated by
a CycloneDX validator pinned in `khan/dependencies/sbom-validator-pin-v1.json` (installed distribution versions and the
sha256 of each wheel RECORD, with every installed file re-hashed). The SBOM names the digest of the license bundle copied to
`meta/license-bundle.json`. This is an inventory of observed licenses, not legal clearance: counsel review (B-LEGAL), the
copyright holder (C-PUBLICATION) and the real signer stay external, and the notices say so.

The packaged `khan` binary executes the declared documentation examples (`khan test <page> --doc` for every specification
page). Each Khan fence declares its handling: a bare fence (or `run`) is executed and compared with its `output` fence,
`check` only compiles, and `nonexec reason="..."` is listed as not executed with its reason; `profile=<name>` selects the
language profile. The docs example report records, per page and per example, the declared mode and the real outcome, the
digest of the executing binary, and the digest of the page bundle. `release.py verify` (without `--bytes-only`) counts the
Khan fences in the released source archive independently, requires the report to account for every example of every page,
to contain no failure, to have been produced by the manifest's `khan` artifact, and to include at least one executed example
with a compared output. Reports from earlier release candidates (schema 1) never recorded declared modes and do not verify as
complete; their retained receipts show the original failing pages (9 failed, 59 without examples, 0 passed).

`release.py verify` also requires the provenance artifact digests to equal the manifest's, the qualification summary
digest of any target that names one to equal the referenced bytes, and `qualification` remains false in the report: a
valid signature and complete notices never grant qualification. `release.py install` and `upgrade` apply the same
completeness rules by default and refuse an incomplete signed release before staging anything; `--bytes-only` is an
explicit escape for rehearsing historical candidates, prints a warning and returns the bypassed completeness failures.

## Install, upgrade, rollback, migration

All operations are offline (a test runs install and upgrade under `unshare --user --net`), verify the signed manifest and
every artifact byte first, stage into `releases/.<id>.partial`, rename, then swap the `current` relative symlink and
replace `state.json` atomically (write, fsync, rename, fsync of the directory). A failed or interrupted install leaves the
previous release current (tested with an injected failure after staging). Upgrade requires the new manifest's
`previous_release_id` to equal the installed current release and a later `created_at_utc`; replays, downgrades by install
and broken chains are refused. Rollback re-verifies the stored signed manifest and every installed file of the target before
switching. Uninstall removes the pointer, command links, releases and record.

Migration fixtures: `tools/fixtures/release/install-state-v1.json` (install record schema 1, current id and release ids
only) is migrated to schema 2 only after each stored signed manifest re-verifies and every installed file matches it;
tampered or unsigned history is refused. `manifest-future-v2.json` (a manifest declaring schema_version 2) is refused
fail-closed by the verifier and the installer; there is no best-effort read. Only manifest schema version 1 exists, so
the manifest-version migration fixtures cover the supported and the refused case, not a conversion between two real versions.

## Workflow policy

`release_policy.py` scans every `.github/workflows` and `ci/workflows` file under a root (excluding `.git`, `target`,
`node_modules`, `.planning` snapshots, `.local`, `fixtures`) and fails for: a tag trigger or tag-conditioned job/step
combined with a publish command or publish action; publication trigger events (`release`, `create`, ...); privileged
triggers; any `uses:` not pinned by a 40-hex commit (or `docker://...@sha256:`); and, because a workflow with any publish
step must be a guarded release workflow, a missing `qualification_report_sha256` workflow_dispatch input, a missing
protected-ref guard, a download without a digest or signature check in the same step, or an unpinned install. Even a fully
guarded release workflow is reported as `release-workflow: ... publishes; before P016-T05 no repository may carry a publish
step`, so the scan passes only when no repository contains one. It is a static text/structure check, additional to the
reviewed-graph check in `tools/ci.py`.

## K007-AC04 status

The pinned upstream identity (exact tag, resolved commit and source-archive SHA-256) is in `khan/bootstrap/pins.json` and
is carried into the manifest's toolchain pins. The reviewed per-pin upgrade test suite, adapter ownership, compatibility
record and the pin review at each new `.1.0` release are not provided here: K007-AC04 stays open.

## Recorded runs (2026-11-14)

Receipts: `khan/release/receipts-2026-11-14/` (README there). All timings are wall-clock on a loaded shared host.

**Reproducibility, before the fix (failed, retained).** Commit `74fd71a`, two clean builds under different paths, HOME, USER,
TZ, locale, job count (4 versus 16), start time (+30 s) and uid (second build in a user namespace). `khan` differed in
100,363 byte ranges (1,286,640 bytes) and `khan-macro-worker` in 20 ranges (362 bytes). The explanation localises it:
`khan` embeds `/tmp/rbA/src/khan` versus `/tmp/rb-other/deeper/path/rbB/src/khan` in `.rodata` (the compile-time
`env!("CARGO_MANIFEST_DIR")` in production code of `src/wasm_shared.rs`), which shifts the data that follows, and both
binaries differ in the `.strtab`/`.symtab` ThinLTO local-symbol suffixes (`.llvm.<module hash>`) and `.note.gnu.build-id`.
`remap-path-prefix` cannot reach an `env!` value.

**The fix.** `wasm_shared.rs` now locates the source checkout at run time (`KHAN_SOURCE_ROOT`, ancestors of the executable,
ancestors of the current directory); unit tests keep the manifest directory. Consequence: an installed `khan` that
compiles shared-ownership Wasm needs `KHAN_SOURCE_ROOT` (or to run inside a checkout), where previously it silently
depended on the checkout path of its build. AOT native builds of ordinary programs did not need it (the packaged binary
built and ran the K012 fixture from a scratch directory). The shared-Wasm integration tests were not re-run against this
change in isolation; the unit-test configuration is unchanged by construction.

**After the fix (identical, twice).** Commits `8be3020` and `ccb9706`: `khan` and `khan-macro-worker` are bit-for-bit
identical across the two builds, and so is the deterministic source archive (fixed mtime, owner, order, gzip mtime 0; second
archive made 1.1 s later). Build time about 3 minutes each (177 s and 185 s) with 4 and 16 jobs. Limits as in the method section: one real
account (user namespace for the second), same host, kernel, glibc and toolchain, one profile.

**Signed releases.** `khan-0.1.0-rc1-8be3020` and `khan-0.1.0-rc2-ccb9706` (`previous_release_id` chain, 3 artifacts each: the two
binaries and the source archive). Both verify (`verification-report.json`: signature, trust, every artifact and referenced file),
declare one `experimental` target, no claims and `open_release_blockers = 144`. The docs example report records
0 passed, 9 failed, 52 pages with no executable examples; the failures are the compiler's own `T020` rule about output
fences, retained, and no docs/example matching is claimed.

**Install rehearsal.** Sixteen steps under `unshare --user --net --map-root-user` (no network interface): install, run the
installed `khan` on the fixture (3816), upgrade, run, doctor, rollback, run, nothing-older refusal, non-current uninstall,
wrong-trust refusal, tampered-artifact refusal, re-install refusal, modified-file doctor failure, full uninstall and empty prefix.
All behaved as expected.

**Clean container (K012-AC01, local form).** The AOT fixture built by the packaged `khan` runs in a Docker image of exactly five
files (the binary, `libm`, `libgcc_s`, `libc` and the loader), no network, read-only root, no capabilities, output `3816`
equal to the reference evaluator; the loader trace inside the container lists only those libraries and `ldd` shows no
LLVM or Khan library. This is a local import of host glibc files, not a distribution base image, for one fixture on
x86_64 glibc.

**Policy scan.** Four repository workflows scanned, none tagged, publishing or unpinned (`policy-scan.json`); seven policy tests cover
the violating and compliant forms, including a guarded release workflow that is still reported while publication is
barred.

## Open (not closed by this work)

The real signer, key custody, recovery, rotation and compromise drills; independent delivery of the trust root; isolated or
hosted builder provenance (no SLSA level is claimed); bundled third-party license texts and a validated SBOM including native
tools; clean-environment checks for every advertised environment profile; docs/example matching (every spec page with
examples currently fails or has none); manifest conversion between two real schema versions (only version 1 exists); the
K007-AC04 upgrade suite and per-pin reviews. P008-T04 and P016-T03 are in progress, not verified.
