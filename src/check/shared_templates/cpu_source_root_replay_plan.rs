// The causal plan that rebinds an original sealed root's semantic events to
// actual caller Values. Issuing one requires the source-issued completed
// RootReplay finalizer, which no kernel producer installs (see
// `ResourceCursor::verify_symbolic_cpu_source_roots`, which fails closed with
// O107 after its genuine binding checks). The plan is therefore uninhabited:
// no value can be constructed from a schema, final state or RootKey, and every
// replay consumer below it is statically unreachable until a genuine producer
// adds a variant with real state.
