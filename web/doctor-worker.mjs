// Dedicated synthetic deployment probe. Do not install this worker on private application origins.
self.onmessage = async event => {
  if (event.data?.nonce !== 'khan-doctor-v1') return;
  try {
    const url = new URL(event.data.wasmUrl);
    if (url.origin !== self.location.origin) throw new Error('cross-origin probe denied');
    const response = await fetch(url, {credentials:'omit', cache:'no-store', redirect:'error', signal:AbortSignal.timeout(2000)});
    if (!response.ok) throw new Error('Wasm response failed');
    const {instance} = await WebAssembly.instantiateStreaming(response, {});
    self.postMessage({nonce:event.data.nonce,answer:instance.exports.answer()});
  } catch {
    self.postMessage({nonce:event.data.nonce,error:'WD_WORKER_WASM'});
  }
};
