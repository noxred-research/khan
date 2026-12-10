# AArch64 Linux (musl) cross-compiled native differential — EMULATED, NOT HARDWARE-QUALIFIED

Task P002-T02 / P002-T03 (nothing verified). `khan build <file> --experimental-llvm --target
aarch64-unknown-linux-musl` builds the checked scalar/resource LLVM with the same Rust runtime for
AArch64 Linux: runtime compiled with `rustc --target`, program compiled by Clang 22.1.8, static
non-PIE link by LLD against the musl objects inside the active Rust toolchain's `self-contained`
directory. `edges-sample.aarch64.target.json` is the build record published next to every such
executable (target, tools, every sysroot object with bytes and SHA-256, artifact digests;
`qualification: not-qualified`, `execution: not executed by this build`). The 6 MB executable it
describes is not retained: it is reproducible (two builds in different directories are byte
identical) and the record carries its digest.

`differential-report.json` (`tools/cross_native.py`) built every `required` native cell of the
production corpus (`conformance/fixtures.json`: 43 cases, 29 required native cells, 14 not
applicable) for the host and for AArch64, ran the host executable natively and the AArch64 one
under `qemu-aarch64-static` 10.2.2 invoked by path (not binfmt), and required each to match the
corpus golden output, exit status and diagnostic codes, and each other: **29 of 29 passed**, no
required failure. The executor is a user-mode emulator on an x86-64 host. It is not native AArch64
execution; gap-map B-ARM (native execution on an AArch64 Linux CPU) stays open, and no profile is
qualified.

## What is not covered, exactly
- **glibc AArch64** (`aarch64-unknown-linux-gnu`): `rust-std` for it is installed but there is no
  AArch64 glibc sysroot (crt1.o, libc.so, loader) or cross linker on this host; the Flatpak runtime's
  aarch64 library directory is empty. Unmeasured, refused with `unsupported target`.
- **RISC-V**: `qemu-riscv64` is registered but the active Rust toolchain has no riscv64 standard
  library, so the runtime archive cannot be built. No plan declares a RISC-V target.
- **Physical AArch64 CPU**: none available (B-ARM).
- Scope: scalar/resource programs only; language profiles, C ABI, views, shared ownership, CPU
  feature levels (`--cpu-baseline` is x86-64 only) and GPU kernels are refused with `B011`.
  The AArch64 baseline is LLVM's generic default; no feature level was named or dispatched.
- The pinned LLVM SDK (`llvm22-source-sdk`) has no CPU backends; AArch64 code generation is done by
  the Fedora Clang 22.1.8 build (identity recorded), and `rustc` 1.97.1 embeds LLVM 22.1.6 for the
  runtime archive. Neither is the pinned SDK's `llc`.

## Reproduce
```sh
cargo build --manifest-path khan/Cargo.toml --bin khan
python3 khan/tools/cross_native.py --khan <target>/debug/khan --output <new-report.json>
cargo test --manifest-path khan/Cargo.toml --test cross_target_cli   # KHAN_REQUIRE_EMULATOR=1 to forbid skips
```
