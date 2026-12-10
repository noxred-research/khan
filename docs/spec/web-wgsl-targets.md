# WGSL targets for `tensor.histogram` and `gpu.atomic.add`, the web-dist `gpu` section and WebGPU execution (P010)

Status: **experimental, Proposed semantics, nothing qualified.** The normative semantics (relaxed modulo-2^32 integer adds,
per-add bounds check, minimum-failing-index fault word, invalid outputs after a fault, no replay) are in
[gpu.md](gpu.md#wgsl-targets-for-histogram-and-gpuatomicadd-proposed); this note records what was built for the browser, how it is
tested and what was observed on real WebGPU adapters. All receipts say `qualification: "not-qualified"` and
`publication_authorized: false`.

## Pieces

| Piece | Where |
|---|---|
| `tensor.histogram` package emitter and fixed shader | `src/gpu_collective_wgsl.rs` (`emit_histogram`), `web/shaders/histogram-u32-w64.mjs`, CLI `--target webgpu-histogram --logical-length N --bins B` |
| Elementwise `gpu.atomic.add` lowering | `gpu_collective_wgsl::emit_atomic_kernel`, called from `gpu::emit`; ABI `elementwise-atomic-wgsl-0` |
| Browser consumers | `web/histogram-package.mjs`, `web/kernel-package.mjs` (atomic ABI), `web/runtime.mjs` (`submitHistogram`, atomic bindings in `submitKernel`, `histogramPackage` in `GpuRuntime.create`) |
| Web-dist `gpu` section | `src/web_dist.rs` (`DistShader`), CLI `--gpu-kernel <kernel.kh>[:<fallback entry>]`, `web/web-manifest.mjs` (`verifyShader`, `V014`), `web/web-loader.mjs` (`gpu.loadKernel`) |
| Real-browser execution | `web/qualification/run-webgpu.mjs`, `web/qualification/webgpu-page.mjs` |

## Tests

* `tests/gpu_histogram_wgsl.rs`: canonical package bytes for edge extents, Rust and web embed the same shader literal, installed Naga
  30.0.0 validates the shader (a mutant that writes a read-only binding is rejected, so the validator can fail), refusals for other
  operations/roles/types, CLI output equals the library output and inconsistent options are refused.
* `tests/gpu_atomic.rs`: WGSL emission and dispatch planning of an atomic kernel now succeed (atomic arrays, plain bindings keep the
  length rule, aliasing still refused); AMDGPU and the native-debug profile still refuse with E0503.
* `web/test/gpu-wgsl-targets.test.mjs` (9 tests): compiler bytes equal the JS reconstruction for six extent pairs; ten histogram-package
  mutants and ten atomic-reflection mutants are refused; fake-device protocol models check collisions, zero-fill, minimum fault index,
  invalidation after a fault, host-resolved zero-extent cases, role/extent/alias errors. The fake device's arithmetic models do not run
  WGSL; Naga validates the emitted shaders.
* `web/test/web-gpu-section.test.mjs` (4 tests): the producer lists every kernel and reflection as hashed assets (byte-identical to the
  standalone emission), the loader verifies and returns a kernel package, and flipped, truncated, wrong-MIME, swapped-reflection, edited-row,
  unknown-fallback, wrong-target, unlisted and missing shader mutants are refused with stable codes (`V004`, `V003`, `V013`, `V014`, `M022`,
  `M010`, `V001`, `V002`); the producer refuses unusable `--gpu-kernel` requests (`WD011`, `WD012`, `WD013`).
* `web/test/webgpu-receipts.test.mjs`: the generated case lists and the receipt consistency checks below.

## Real WebGPU execution

Rerun (about 40 seconds for all engines on this host):

```
node khan/web/qualification/run-webgpu.mjs --khan <khan binary> --out khan/evidence/web/webgpu-wgsl [--only <profile-id>]
```

The runner builds a web-dist with four `--gpu-kernel` shaders and 41 histogram packages with the CLI, serves them from a loopback server and
loads them in a page. Kernels reach the device only through the manifest-verified loader; the runtime re-verifies the returned bytes with its
own module graph. Chromium-family engines run **headed under xvfb** with `--enable-unsafe-webgpu --ignore-gpu-blocklist --enable-features=Vulkan
--use-angle=vulkan --disable-vulkan-surface --no-sandbox`, so those runs are `experimental`. Every GPU result is compared with an independent
CPU counting loop in the page. Per engine: 1 dist-load check, 55 atomic cases, 19 atomic fault cases (with a clean follow-up submission after
each), 2 comparison canaries, 37 histogram cases and 4 histogram fault cases, over five collision distributions (all lanes on one bin, two hot
bins, u^4-skewed, uniform, round-robin), 1 to 1024 bins, lengths 0 to 1,048,573, non-zero bases with 2^32 wrap-around, negative i32 payloads,
`u32::MAX` indices and three failing lanes (minimum 524,287 of 1,048,573). Fault rows check the exact minimum lane, that the output reads as
invalid afterwards and that the zero-extent cases are `hostResolved`. Typed refusals (`FEATURE_UNAVAILABLE` for an absent feature,
`INVALID_SIZE` for an impossible budget) are recorded per engine.

| Engine | Adapter observed | Result |
|---|---|---|
| Chrome 157.0.8103.78 | NVIDIA / blackwell, `isFallbackAdapter` false | 118 of 118 cells passed |
| Edge 157.0.4341.46 | NVIDIA / blackwell, false | 118 of 118 |
| Chrome for Testing 158.0.8127.18 (Playwright) | NVIDIA / blackwell, false | 118 of 118 |
| Chrome 157 with `--use-webgpu-adapter=swiftshader` (labelled `sw-adapter`) | google / swiftshader; the engine reports `isFallbackAdapter` false | 118 of 118 |
| Firefox 160, Firefox 159 (Playwright), GNOME Web (WebKitGTK) | none: `navigator.gpu` is undefined | `adapter-unavailable`; typed refusal `GPU_UNAVAILABLE` recorded, nothing counted as a pass |
| Playwright WebKitGTK | not launchable (exit 127, missing libicu 74 and libjpeg 8) | `unmeasured` |

Findings:

* The dist loader's kernel package handle is valid only in its own module graph; `loadKernel` therefore also returns the verified bytes
  (the first browser run failed with `unknown or unverified compiler kernel package` before this was added; it is why the page re-verifies).
* The software-adapter run requested via a flag reports `isFallbackAdapter: false`; it is labelled `sw-adapter` from the explicit request and
  the coarse architecture string, and the receipt says so (`adapter_label_note`).
* Timings in the rows are wall-clock milliseconds of one submission on a shared host; they are not a claim.

## Unmeasured and open

Safari, iOS, Android, Windows and macOS hosts; non-NVIDIA adapters (AMD, Intel, Apple, mobile); WebGPU in Firefox and WebKitGTK here; software
adapters other than SwiftShader; performance, contention cost and cross-adapter bit-equivalence (integer results were compared per adapter
only); device loss, out-of-memory and quota conditions on a real device; the AMDGPU lowering of `gpu.atomic.add` (still E0503); f32 atomics and
returned old values (open decisions in gpu.md); a manifest `gpu` section for the `tensor.histogram` package (only elementwise kernels are listed
by `--gpu-kernel`).

## Nested layout schema `khan-layout-v1` and final-byte compilation (P010-T02, Proposed)

Status: **Proposed**, experimental, nothing qualified. `web/layout-schema.mjs` derives the WGSL structure declarations, the offset/size/alignment
reflection table, a host packer/unpacker and a SHA-256 digest from **one** validated schema, so host packing, WGSL and reflection cannot be written separately.
The compiler's kernel ABI (`elementwise-wgsl-0`, scalars and buffers) is unchanged; the GPU source language has no aggregate kernel parameters, so this is the
packing contract for host-shareable aggregates, not an emitter change.

* **Types.** `f32`, `i32`, `u32`; `vec2/3/4`; `f32` `matCxR` (2..4); fixed arrays; structs defined before use (the root last, every struct reachable); one trailing
  runtime-sized array, root of a **storage** layout only. Offsets follow the WGSL alignment/size rules. In the uniform address space nested structs and arrays are
  16-aligned, struct members take a 16-rounded size, array strides must be multiples of 16 and the trailing padding is stated on the last member; the generator emits
  explicit `@align`/`@size` for these and never relies on the relaxed-layout language feature.
* **Refusals, each with a stable code:** `LAYOUT_SCALAR_64` (`f64`/`i64`/`u64`, the 8-byte scalars WGSL cannot expose), `LAYOUT_NOT_HOST_SHAREABLE` (`bool`), `LAYOUT_UNSUPPORTED_SCALAR`
  (`f16`, 8/16-bit integers), `LAYOUT_UNKNOWN_TYPE`, `LAYOUT_ARRAY_COUNT` (zero-length array is not a type), `LAYOUT_NESTED_ARRAY`, `LAYOUT_UNIFORM_ARRAY_STRIDE`,
  `LAYOUT_RUNTIME_ARRAY_UNIFORM`/`_POSITION`, `LAYOUT_EMPTY_STRUCT`, `LAYOUT_NAME`, `LAYOUT_DUPLICATE`, `LAYOUT_UNDEFINED_STRUCT`, `LAYOUT_UNUSED_STRUCT`, `LAYOUT_ROOT`,
  `LAYOUT_VERSION`, `LAYOUT_SPACE`, `LAYOUT_SCHEMA`, `LAYOUT_SIZE`, `LAYOUT_DEPTH`, `LAYOUT_VALUE`. The WGSL emitter independently refuses 8-byte buffers with `E0503`.
* **Zero-length handling.** A runtime array of zero elements is a buffer-size fact: the minimum binding size counts one element and is rounded up to the structure
  alignment, so the binding holds at least that and `arrayLength` reports `floor((bindingSize - offset) / stride)`, not the element count (`bindingSizeFor`,
  `arrayLengthFor`). A binding below the minimum is a WebGPU validation error. Zero-byte extents of the compiler packages stay host-resolved (see above).
* **Packing-schema version** `khan-layout-v1`; a different version, an unknown field or an unknown type rejects. The compiler's scalar parameter packing keeps its own
  `gpu-scalars-le-0`.

Evidence. Node: `web/test/layout-schema.test.mjs` (hand-computed goldens; every rejection; pack/unpack inverse with zero padding; 800 seeded nested schemas against an independently
written layout implementation; determinism; Naga 30.0.0 accepts all 150+ probe shaders and refuses a mutant and a hand-written bad uniform layout). Real browsers: `web/qualification/run-webgpu-layout.mjs`
compiles a probe shader per schema with the browser compiler and reads **every scalar leaf** back through the GPU, comparing it with the word at the table's offset. The shader
compiler computes its own offsets, so this is independent of the schema module. 240 fixed seeds (120 per space, every third storage seed with a runtime array): 226 roundtrips
and 14 expected uniform-stride refusals, 4 zero-length fixtures and 10 compiler negative controls, in headed Chrome 157, Edge 157 and Chrome for Testing 158 on the RTX 5090
and a SwiftShader software adapter (`khan/evidence/web/webgpu-layout/`). Chrome 157 lists the `uniform_buffer_standard_layout` language feature and accepts the two
legacy-invalid hand-written uniform layouts; the receipts record that observation, and the generated layouts are valid under both rules.
`web/qualification/run-webgpu-emitted.mjs` compiles the **final bytes** of 45 compiler-emitted shaders (elementwise, atomic, structured kernels at several workgroup sizes and the
histogram and transpose packages) on a device requested **with no limits** (exactly the specification defaults, checked) plus a one-token mutant control, and Naga validates the same bytes
(`khan/evidence/web/webgpu-emitted/`).

Findings. (1) Naga 30.0.0 derives a struct's alignment without its members' `@align` attributes, so an aggregate used as a uniform member needs an explicit `@align` at its use site and
stated trailing padding; the generator now emits both. (2) The first browser run showed that the minimum binding size rounds up to the structure alignment, which an early table
(offset plus one stride) understated; fixed and pinned. Not covered: aggregate parameters in the compiler's own kernel ABI, f16, a Safari/mobile/Windows/macOS compiler, other adapters,
and a seeded sweep (the emitters have no randomness).

## Real-device runtime evidence: negotiation, lifecycle stress and selection (P010-T03, T04, T06, Proposed)

The contract is in [README.gpu.md](../../web/README.gpu.md#device-negotiation-wipes-pools-recovery-and-selection-p010-t03-t04-t06--proposed-experimental). `web/qualification/run-webgpu-runtime.mjs` drives the production `GpuRuntime` through a recording wrapper
around the engine's real `navigator.gpu` in Chrome 157, Edge 157, Chrome for Testing 158 (RTX 5090) and a SwiftShader software adapter (`khan/evidence/web/webgpu-runtime/`, all `observed-all-passed`, experimental because of the
command-line flags, `qualification: "not-qualified"`). Each engine ran 73 rows: SAXPY end to end with the exact four buffers (sizes and usages), 12 balanced error scopes and the requested/granted limit log; the dispatch bound at 4,194,240 and one above;
adapter kind forced true/false/withheld; zero values of each of the six compute limits (nothing created); a device lost at creation, observer order, loss after resources; a hooked allocator widening usage; a user kernel copying a storage buffer out (the ADR-K029
non-claim); seven GPU paths each through six lifecycle cases (lease blocks host access, ignored job, cancel before submit, cancel after submit, loss then `recover` with a continued generation, foreign/disposed/destroyed handles) and fault cases for the scatter and histogram paths;
a 40-round pool of zero-initialized rows whose reuse leaked no byte (read back from the device); the engine's behaviour on a second `requestDevice`; the five selection demos (forced no adapter, hook-injected shader error with line/column diagnostics, a broken compiler package, loss at creation and mid-job, forged URL/storage/global/user-agent/probe inputs
leaving selection unchanged); and transfer-aware timing rows. Node: `runtime-limits`, `runtime-lifecycle`, `gpu-pool` (a seeded schedule that rejects a reclaim-by-timestamp pool and a pool that trusts unproven release), `implementation-selection` (every policy x declaration x outcome cell) and the receipt checks.

Findings and limits. A real device reports loss asynchronously, so "a lost device creates nothing" holds after the runtime observed the loss, not before (the receipt records the notice delay). Chrome coarsens timers to 100 microseconds, so the timing rows are
resolution-limited. The planned jobs invalidate outputs on abandonment/cancellation (conservative), the elementwise jobs do not; both are consistent with "partial outputs never succeed". Unmeasured: Safari/mobile/Windows/macOS, non-NVIDIA adapters, memory pressure and quota, the collective DAG path under this stress, cross-adapter equivalence, and any
secret-bearing cipher restart (no cipher exists here).

### One execution plan for CPU feature sets and GPU choice (P011-T02, Proposed)

`khan/web/execution-plan.mjs` joins the two selectors of a web package: the backend is decided by the frozen table of `implementation-selection.mjs` (cpu-only, prefer-gpu and gpu-required over the runtime's own capability probe), and when that table picks the CPU the feature set (`threads`, `simd128`, `mvp`) is chosen by `wasm-features.mjs` from the manifest's feature entries and the host's probes. `khan/web/test/execution-plan.test.mjs` runs every policy by probe outcome by declared-CPU-entry cell against real compiler dists and requires the table row, backend and reason to agree; an adapter's `isFallbackAdapter` (true, false or withheld) is not an input and cannot change a plan or a `runSaxpy` selection. Limits: the manifest declares a CPU `fallback_entry` but no semantic equivalence, so equivalence is supplied by the caller and defaults to `none`; real-device adapters of the three kinds were not compared here (the runtime comparison uses the fake device); the scheduler's Worker/CSP fallbacks (`web-manifest.mjs` `scheduler.fallbacks`) are a separate table.
