# Install notes (private candidate)

Verify with `khan/tools/release.py verify` against a separately delivered trust store, then install into a scratch prefix with
`release.py install --prefix P --store S --release-id ID --trust T`. Installation is offline. `khan` locates its source checkout for the shared Wasm runtime
build through `KHAN_SOURCE_ROOT`; the installed binary does not embed the build checkout path. No network access and no compiler
or LLVM library is needed to run AOT output (see docs/spec/release-qualification.md).
