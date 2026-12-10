// Top-level page served by run-bundlers.mjs. For each bundler it opens that bundler's own index.html in an iframe
// (so each bundle runs in a fresh document), collects the app's postMessage report and posts all reports to the runner.
const post = body => fetch('/report', {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const setup = await (await fetch('/__config')).json();
const reports = {};
try {
  for (const entry of setup.bundlers) {
    const frame = document.createElement('iframe');
    const query = new URLSearchParams({bundler: entry.name, base: new URL(entry.base, location.origin).href, ...setup.expect});
    const done = new Promise(resolve => {
      const listener = event => {
        if (event.origin !== location.origin || event.data?.type !== 'khan-bundler-report' || event.data.bundler !== entry.name) return;
        removeEventListener('message', listener);
        resolve(event.data);
      };
      addEventListener('message', listener);
    });
    frame.src = `${entry.index}?${query}`;
    document.body.append(frame);
    reports[entry.name] = await Promise.race([done, new Promise(resolve => setTimeout(() => resolve({ok: false, error: `no report from ${entry.name} within ${setup.perBundlerMs} ms`}), setup.perBundlerMs))]);
    frame.remove();
  }
  await post({ok: true, page: {userAgent: navigator.userAgent, crossOriginIsolated: globalThis.crossOriginIsolated, secureContext: globalThis.isSecureContext, sharedArrayBuffer: typeof SharedArrayBuffer === 'function'}, reports});
} catch (error) {
  await post({ok: false, error: String(error?.stack ?? error)});
}
