// Control Worker for vm-resources-page.mjs `?mode=null-worker`: answers once and does nothing else. No Khan code, no Wasm. It shows what the
// browser's own Worker creation and termination cost in process memory, so that cost is not charged to the CPU VM.
globalThis.postMessage('ready');
