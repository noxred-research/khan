// Runs inside a real browser page served by run-cts.mjs and posts one report back. It drives the pinned WebGPU CTS
// programmatically (DefaultTestFileLoader + Logger, the same calls as src/common/runtime/cmdline.ts and wpt.ts) on the main
// thread: no worker mode and no standalone UI. Query strings come from the server (/queries.json); /cts/ is the CTS `out/`
// root so the compiled ES modules and `/cts/resources/cache` resolve. Nothing here qualifies an adapter or the language.
import {dataCache} from '/cts/common/framework/data_cache.js';
import {getResourcePath, setBaseResourcePath} from '/cts/common/framework/resources.js';
import {globalTestConfig} from '/cts/common/framework/test_config.js';
import {DefaultTestFileLoader} from '/cts/common/internal/file_loader.js';
import {Logger} from '/cts/common/internal/logging/logger.js';
import {parseQuery} from '/cts/common/internal/query/parseQuery.js';
import {version as ctsVersion} from '/cts/common/internal/version.js';
import {setDefaultRequestAdapterOptions} from '/cts/common/util/navigator_gpu.js';

const post = (path, body) => fetch(path, {method: 'POST', headers: {'content-type': 'application/json'}, body: JSON.stringify(body)});
const LOG_MESSAGES = 5, LOG_CHARS = 400;
const truncate = (text, limit) => text.length > limit ? `${text.slice(0, limit)}…[truncated ${text.length - limit} chars]` : text;
const logsOf = result => (result.logs ?? []).slice(0, LOG_MESSAGES).map(log => truncate(`${log.name ?? 'log'}: ${log.message ?? String(log)}`, LOG_CHARS));
const KNOWN_STATUS = ['pass', 'fail', 'warn', 'skip'];

async function adapterReport(options) {
  if (!navigator.gpu) return {available: false, reason: 'navigator.gpu is undefined'};
  let adapter;
  try { adapter = await navigator.gpu.requestAdapter(options); } catch (error) { return {available: false, reason: `requestAdapter threw ${error?.name}: ${error?.message}`}; }
  if (!adapter) return {available: false, reason: `requestAdapter(${JSON.stringify(options)}) resolved null`};
  const info = adapter.info ?? {};
  const limits = {};
  for (const name in adapter.limits) limits[name] = adapter.limits[name];
  return {
    available: true, requestOptions: options, isFallbackAdapter: adapter.isFallbackAdapter === true,
    vendor: info.vendor ?? '', architecture: info.architecture ?? '', device: info.device ?? '', description: info.description ?? '',
    features: [...adapter.features].sort(), limits,
  };
}

const tally = () => ({discovered: 0, executed: 0, pass: 0, fail: 0, warn: 0, skip: 0, other: 0});
function count(counts, status) { counts.executed++; counts[KNOWN_STATUS.includes(status) ? status : 'other']++; }

async function main() {
  const config = await (await fetch('/queries.json')).json();
  const {queries, adapterMode, maxCasesPerQuery} = config;
  const forceFallbackAdapter = adapterMode === 'fallback-software';
  const requestOptions = forceFallbackAdapter ? {forceFallbackAdapter: true} : undefined;
  const base = {userAgent: navigator.userAgent, ctsVersion, adapterMode, maxCasesPerQuery: maxCasesPerQuery ?? null};
  const adapter = await adapterReport(requestOptions);
  if (!adapter.available) return {...base, ok: true, ran: false, adapter, groups: [], rows: [], counts: tally()};

  globalTestConfig.compatibility = false;
  globalTestConfig.unrollConstEvalLoops = false;
  globalTestConfig.forceFallbackAdapter = forceFallbackAdapter;
  setBaseResourcePath('/cts/resources');
  if (forceFallbackAdapter) setDefaultRequestAdapterOptions({forceFallbackAdapter: true});
  dataCache.setStore({
    load: async path => {
      const response = await fetch(getResourcePath(`cache/${path}`));
      if (!response.ok) throw new Error(`data cache ${path}: ${response.status} ${response.statusText}`);
      return new Uint8Array(await response.arrayBuffer());
    },
  });

  const loader = new DefaultTestFileLoader();
  const logger = new Logger();
  const rows = [], groups = [], totals = tally();
  for (const query of queries) {
    const group = {query, ...tally(), wall_ms: 0, error: null};
    const started = performance.now();
    let leaves = [];
    try { leaves = [...await loader.loadCases(parseQuery(query))]; } catch (error) { group.error = `loadCases failed: ${error?.name}: ${error?.message}`; }
    group.discovered = leaves.length;
    const selected = Number.isInteger(maxCasesPerQuery) ? leaves.slice(0, maxCasesPerQuery) : leaves;
    for (const leaf of selected) {
      const name = leaf.query.toString();
      const [recorder, result] = logger.record(name);
      let thrown;
      try { await leaf.run(recorder, []); } catch (error) { thrown = `harness exception ${error?.name}: ${error?.message}`; }
      const status = thrown ? 'fail' : result.status;
      rows.push({query, name, status, timems: result.timems, logs: thrown ? [thrown] : logsOf(result)});
      count(group, status);
    }
    group.wall_ms = Math.round(performance.now() - started);
    groups.push(group);
    for (const key of Object.keys(totals)) totals[key] += group[key];
    // Partial progress survives a later hang or crash; the final report supersedes it.
    await post('/progress', {groups, rowsSoFar: rows.length});
  }
  return {...base, ok: true, ran: true, adapter, groups, rows, counts: totals};
}

try { await post('/report', await main()); }
catch (error) { await post('/report', {ok: false, error: `${error?.name}: ${error?.message}`, userAgent: navigator.userAgent}); }
document.getElementById('status').textContent = 'done';
