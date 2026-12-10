.PHONY: check lint test compiler ownership-model ownership-proof rule-fixtures web-doctor-browser editors bootstrap vm vm-wasm vm-gpu browser-compiler quickjs conformance wgsl web web-shared tooling docs

# Cargo build products land in CARGO_TARGET_DIR when it is set; scratch output stays under target.
CARGO_OUT := $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR),target)

# Optional checkout of the design-record repository (a private repository, not public). Set KHAN_DESIGN_ROOT to
# validate threshold and criterion statements against the live design documents; unset, the tools use pinned snapshots.
DESIGN_ROOT_FLAG := $(if $(KHAN_DESIGN_ROOT),--design-root $(KHAN_DESIGN_ROOT),)

# The CI preflight pins an exact Python (ci/policy.json). KHAN_PINNED_PYTHON_BIN selects the directory holding that
# interpreter as python3; unset, the ambient python3 must already be the pinned version.
PINNED_PATH := $(if $(KHAN_PINNED_PYTHON_BIN),PATH="$(KHAN_PINNED_PYTHON_BIN):$$PATH" ,)
check: test docs

# The formatting and Clippy steps of the hosted CI (.github/workflows/ci.yml); bootstrap/rust-capi needs the LLVM SDK and is linted by `make bootstrap`.
lint:
	cargo fmt --manifest-path Cargo.toml -- --check
	cargo fmt --manifest-path vm/Cargo.toml -- --check
	cargo fmt --manifest-path browser-compiler/Cargo.toml -- --check
	cargo fmt --manifest-path bootstrap/rust-capi/Cargo.toml -- --check
	rustfmt --edition 2024 --check runtime/native.rs runtime/shared_kernel.rs
	cargo clippy --locked --offline --all-targets -- -D warnings
	cargo clippy --locked --offline --manifest-path vm/Cargo.toml --all-targets --no-default-features -- -D warnings
	cargo clippy --locked --offline --manifest-path vm/Cargo.toml --all-targets --features source,mutations -- -D warnings
	cargo clippy --locked --offline --manifest-path browser-compiler/Cargo.toml --all-targets -- -D warnings

test: compiler ownership-model rule-fixtures vm vm-wasm vm-gpu browser-compiler quickjs conformance wgsl web tooling

rule-fixtures:
	python3 verification/check_rule_fixtures.py
	python3 -m unittest discover -s verification -p 'test_*.py'

compiler:
	cargo fmt --manifest-path Cargo.toml -- --check
	rustfmt --edition 2024 --check runtime/native.rs
	rustfmt --edition 2024 --check runtime/shared_kernel.rs
	cargo test --locked --offline --manifest-path Cargo.toml
	mkdir -p target
	rustc --test --edition 2024 runtime/native.rs -o target/runtime-unit-tests
	target/runtime-unit-tests
	cargo clippy --locked --offline --manifest-path Cargo.toml --all-targets -- -D warnings

ownership-model:
	cargo build --locked --offline --manifest-path Cargo.toml --example ownership_model
	python3 tools/ownership_model.py --binary $(CARGO_OUT)/debug/examples/ownership_model

ownership-proof:
	@: "$${KHAN_LEAN:?Select the exact pinned Lean executable}" "$${KHAN_LEAN_SDK_MANIFEST:?Select the independently pinned SDK identity manifest}" "$${KHAN_PROOF_OUTPUT:?Select a new private proof evidence directory}"
	python3 tools/check_ownership_proof.py --lean "$${KHAN_LEAN}" --sdk-manifest "$${KHAN_LEAN_SDK_MANIFEST}" --output "$${KHAN_PROOF_OUTPUT}"

editors:
	cargo build --locked --offline --manifest-path Cargo.toml
	python3 editors/tests/run.py --khan $(CARGO_OUT)/debug/khan --vim-lsp "$${KHAN_VIM_LSP:?Set KHAN_VIM_LSP to the explicitly reviewed client source directory}"

bootstrap:
	@: "$${KHAN_MLIR_PREFIX:?Set KHAN_MLIR_PREFIX to an explicitly reviewed LLVM23.1.7/MLIR SDK}"
	@: "$${KHAN_MLIR_CANDIDATE_PREFIX:?Set KHAN_MLIR_CANDIDATE_PREFIX to the registered upgrade candidate prefix, e.g. the previous-pin LLVM22.1.8 SDK}"
	env -u CARGO_BUILD_TARGET LD_LIBRARY_PATH= cargo build --locked --offline --manifest-path Cargo.toml --bins
	cargo fmt --manifest-path bootstrap/rust-capi/Cargo.toml -- --check
	@mkdir -p target; build_root=$$(mktemp -d target/bootstrap-check-XXXXXX); \
	env -u CARGO_BUILD_TARGET LD_LIBRARY_PATH= MLIR_SYS_230_PREFIX="$${KHAN_MLIR_PREFIX}" MLIR_SYS_LINK_SHARED=1 cargo clippy --locked --offline --manifest-path bootstrap/rust-capi/Cargo.toml --target-dir "$$build_root/lint-target" --all-targets -- -D warnings && \
	python3 bootstrap/run.py --khan $(CARGO_OUT)/debug/khan --mlir-prefix "$${KHAN_MLIR_PREFIX}" --cc "$${KHAN_MLIR_PREFIX}/bin/clang" --cxx "$${KHAN_MLIR_PREFIX}/bin/clang++" --out "$$build_root/comparison" && \
	python3 bootstrap/test_consumers.py --cpp "$$build_root/comparison/bootstrap-cpp" --rust "$$build_root/comparison/rust-target/$$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["rust_host"])' "$$build_root/comparison/receipt.json")/release/bootstrap-rust" --mlir-prefix "$${KHAN_MLIR_PREFIX}" --receipt "$$build_root/security.json" && \
	python3 bootstrap/upgrade.py verify-baseline --toolchain llvm-23.1.7-source-x86_64 --prefix "$${KHAN_MLIR_PREFIX}" --cc "$${KHAN_MLIR_PREFIX}/bin/clang" --khan $(CARGO_OUT)/debug/khan --out "$$build_root/upgrade-baseline" && \
	KHAN_UPGRADE_CANDIDATE_PREFIX="$${KHAN_MLIR_CANDIDATE_PREFIX}" KHAN_BIN=$(CARGO_OUT)/debug/khan python3 bootstrap/test_upgrade.py

vm:
	python3 vm/generate.py --check
	cargo fmt --manifest-path vm/Cargo.toml -- --check
	cargo test --locked --offline --manifest-path vm/Cargo.toml --no-default-features
	cargo test --locked --offline --manifest-path vm/Cargo.toml --features source,mutations
	cargo clippy --locked --offline --manifest-path vm/Cargo.toml --all-targets --no-default-features -- -D warnings
	cargo clippy --locked --offline --manifest-path vm/Cargo.toml --all-targets --features source,mutations -- -D warnings

vm-wasm:
	python3 vm/build_wasm.py
	cargo run --locked --offline --manifest-path vm/Cargo.toml --no-default-features --example wasm_corpus -- vm/target/wasm-corpus.json
	node --test vm/web/test-wasm.mjs
	cargo clippy --locked --offline --manifest-path vm/Cargo.toml --no-default-features --features wasm-host --target wasm32-unknown-unknown --lib -- -D warnings

vm-gpu: vm
	cargo run --locked --offline --manifest-path vm/Cargo.toml --no-default-features --example gpu_corpus -- vm/target/gpu-vm
	naga --bulk-validate vm/target/gpu-vm/*.wgsl
	node --test vm/web/test-gpu-vm.mjs
	node --test vm/web/test-gpu-resilience.mjs

browser-compiler: compiler vm-wasm
	cargo fmt --manifest-path browser-compiler/Cargo.toml -- --check
	cargo test --locked --offline --manifest-path browser-compiler/Cargo.toml
	python3 browser-compiler/build_wasm.py
	node --test vm/web/source-test.mjs
	cargo clippy --locked --offline --manifest-path browser-compiler/Cargo.toml --all-targets -- -D warnings

quickjs: compiler
	@mkdir -p target; build_root=$$(mktemp -d target/quickjs-check-XXXXXX); \
	python3 quickjs/build.py --khan $(CARGO_OUT)/debug/khan --out "$$build_root/native" && \
	python3 quickjs/run_suite.py --build "$$build_root/native" --receipt "$$build_root/receipt.json"

conformance: compiler
	@mkdir -p target; report_dir=$$(mktemp -d target/view-conformance-XXXXXX); \
	python3 tools/conformance.py --corpus conformance/native-views-v1.json --khan $(CARGO_OUT)/debug/khan --timeout 20 --output "$$report_dir/native.json" && \
	python3 tools/conformance.py --corpus conformance/lexical-wasm-v1.json --khan $(CARGO_OUT)/debug/khan --timeout 20 --output "$$report_dir/wasm.json"

wgsl: compiler
	cargo test --locked --offline --manifest-path Cargo.toml --test gpu -- --ignored --nocapture

web: compiler
	node --test --test-isolation=none web/test/*.test.mjs

web-shared:
	python3 tools/test_shared_wasm_runtime.py

web-doctor-browser: compiler
	@: "$${KHAN_DOCTOR_BROWSER:?Set KHAN_DOCTOR_BROWSER to an explicitly selected installed Chromium executable}"
	KHAN_DOCTOR_BROWSER="$${KHAN_DOCTOR_BROWSER}" node --test web/doctor-test/*.test.mjs

tooling:
	mkdir -p target
	python3 tools/test_benchmark.py
	python3 tools/benchmark.py --validate-thresholds $(DESIGN_ROOT_FLAG)
	python3 tools/test_vm_promotion.py
	node --test vm/web/test-promotion.mjs
	python3 tools/test_web_bench.py
	python3 tools/test_gpu_sched_bench.py
	python3 tools/test_release.py
	python3 tools/test_rust_inventory.py
	python3 tools/release_policy.py . > target/release-policy-scan.json
	python3 tools/test_conformance.py
	python3 tools/test_export_docs.py
	python3 tools/test_gpu_profile_correlation.py
	python3 tools/test_source_inventory.py
	python3 tools/test_ci.py
	$(PINNED_PATH)python3 tools/ci.py inspect > target/ci-preflight.json
	python3 tools/test_evidence.py
	python3 tools/test_browser_matrix.py
	python3 tools/test_adversarial.py
	python3 tools/evidence.py $(DESIGN_ROOT_FLAG) validate-registry
	python3 tools/evidence.py admit-adversarial > target/adversarial-admission.json
	python3 tools/profile_bundle.py validate --bundles evidence/profiles/bundles-v1
	python3 tools/test_profile_bundle.py
	python3 tools/test_release_repro.py
	python3 tools/test_docgraph.py
	python3 tools/test_semantic_docs.py
	python3 tools/test_generate_web_bindings.py

docs:
	python3 tools/test_export_docs.py
	python3 tools/test_docgraph.py
	python3 tools/test_semantic_docs.py
