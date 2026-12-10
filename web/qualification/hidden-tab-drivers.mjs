import {buildRows, checkRows, hiddenMeasurements, unmeasuredRows} from './measure-lib.mjs';
import {createMeasureServer} from './measure-server.mjs';
import {bidiTransport} from './hidden-tab-bidi.mjs';
import {cdpTransport} from './hidden-tab-cdp.mjs';

/**
 * Hidden-tab drive: tab A runs the measurement probe, a second tab B is opened and activated so A reports
 * `document.visibilityState === 'hidden'`; the same measurements run in A while visible and while hidden, then A is
 * activated again. Chromium family goes through the Chrome DevTools Protocol, Firefox through WebDriver BiDi. The drive is
 * seconds long: browser freezing/discarding of tabs hidden for minutes is NOT exercised (an unmeasured gate).
 */
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const probeExpression = call => `(async () => JSON.stringify(await window.__khanProbe.${call}))()`;

async function drive(transport, origin, loaderQuery) {
  const evaluate = async (handle, call) => JSON.parse(await transport.evaluate(handle, probeExpression(call)));
  const waitFor = async (handle, wanted, ms = 15000) => {
    const deadline = Date.now() + ms;
    for (;;) {
      const state = await evaluate(handle, 'state()');
      if (state.visibilityState === wanted) return state;
      if (Date.now() > deadline) return state;
      await sleep(100);
    }
  };
  const a = await transport.open(`${origin}/?${new URLSearchParams({mode: 'probe', ...loaderQuery})}`);
  for (let i = 0; ; i++) {
    try { if (await transport.evaluate(a, 'typeof window.__khanProbe') === 'object') break; } catch { /* page still loading */ }
    if (i > 100) throw new Error('probe page did not install window.__khanProbe');
    await sleep(100);
  }
  await evaluate(a, 'prepare()');
  const phase = async () => {
    const state_start = await evaluate(a, 'state()');
    const ticks = await evaluate(a, 'ticks(5000)');
    const spins = []; for (let i = 0; i < 3; i++) spins.push(await evaluate(a, 'workerSpin()'));
    const loads = []; for (let i = 0; i < 10; i++) loads.push(await evaluate(a, 'load()'));
    return {state_start, ticks, spins, loads, state_end: await evaluate(a, 'state()')};
  };
  const visible = await phase();
  const b = await transport.open(`${origin}/blank`);
  await transport.activate(b);
  const observedHidden = await waitFor(a, 'hidden');
  const hidden = await phase();
  await transport.activate(a);
  const observedVisible = await waitFor(a, 'visible');
  return {visible, hidden, after_reactivation: observedVisible, observed_hidden_after_activate: observedHidden, transitions: await evaluate(a, 'transitions()'), lifecycle_events: await evaluate(a, 'events()')};
}

export async function runHiddenTab(engine, {distsRoot, loaderQuery, budgets}) {
  const protocol = engine.family === 'chromium' ? 'Chrome DevTools Protocol (Target.createTarget/activateTarget, Runtime.evaluate)' : 'WebDriver BiDi (browsingContext.create/activate, script.evaluate)';
  const server = await createMeasureServer({distsRoot});
  let transport;
  try {
    transport = await (engine.family === 'chromium' ? cdpTransport : bidiTransport)(engine);
    const raw = await drive(transport, server.origin, loaderQuery);
    const {measurements, confirmed} = hiddenMeasurements(raw);
    const rows = buildRows(budgets, 'hidden-tab', measurements);
    const problems = checkRows(rows, budgets, 'hidden-tab');
    if (problems.length) throw new Error(`internal row inconsistency (hidden-tab): ${problems.join('; ')}`);
    const ticks = phaseState => ({requested_ms: phaseState.ticks.requested_ms, elapsed_ms: phaseState.ticks.elapsed_ms, ticks_of_100ms: phaseState.ticks.ticks});
    return {
      summary: {status: confirmed ? 'measured' : 'unmeasured', protocol, product: transport.product, flags: transport.flags.map(flag => flag.replace(/^--user-data-dir=.*/, '--user-data-dir=<private-profile>').replace(/^\/tmp\/khan-.*/, '<private-profile>')), headed: 'xvfb', tab_hidden_confirmed: confirmed,
        ...(confirmed ? {} : {reason: rows[0]?.reason}),
        timer_throttling: {visible: ticks(raw.visible), hidden: ticks(raw.hidden)},
        worker_spin_ms: {visible: raw.visible.spins.map(spin => spin.ms), hidden: raw.hidden.spins.map(spin => spin.ms)},
        load_package_ms: {visible: raw.visible.loads.map(load => load.ms), hidden: raw.hidden.loads.map(load => load.ms)},
        visibility_transitions: raw.transitions, lifecycle_events: raw.lifecycle_events, rows},
      raw,
    };
  } catch (error) {
    const reason = `hidden-tab drive failed: ${error.message}`;
    return {summary: {status: 'unmeasured', protocol, reason, rows: unmeasuredRows(budgets, 'hidden-tab', reason)}, raw: {error: String(error.stack ?? error)}};
  } finally { transport?.stop(); server.close(); }
}
