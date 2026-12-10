// Probe Worker for the VM lifecycle qualification (P012-T02). It is served with the same Content-Security-Policy header as the VM
// Worker (no connect-src, no eval) and reports what this engine actually enforces inside a Worker, so a passing VM Worker under
// that policy can be read honestly: either the policy was enforced (probe blocked) or it was not (probe allowed).
const out = {};
try { const r = await fetch('/__probe/net'); out.fetch = `allowed:${r.status}`; } catch (error) { out.fetch = `blocked:${error?.name}`; }
try { out.eval = `allowed:${(0, eval)('1+1')}`; } catch (error) { out.eval = `blocked:${error?.name}`; }
try { new Function('return 1'); out.function = 'allowed'; } catch (error) { out.function = `blocked:${error?.name}`; }
try { await WebAssembly.compile(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0)); out.wasm = 'compiled'; } catch (error) { out.wasm = `blocked:${error?.name}`; }
postMessage(out);
