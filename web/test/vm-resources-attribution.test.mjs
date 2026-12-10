import test from 'node:test';
import assert from 'node:assert/strict';
import {HOST_CPU_DOMINANCE, STAGES, attribute, identifyHost, isContentProcess, splitGrowth} from '../../vm/web/vm-resources-attribution.mjs';

// Pure checks of the per-process attribution used by vm-resources-run.mjs (P012-T02): synthetic stage samples with known answers, plus seeded
// defects that must refuse or leave the figure unmeasured instead of inventing one.
const proc = (pid, comm, role, pss_kb, cpu_ms) => ({pid, ppid: 1, comm, role, pss_kb, cpu_ms});
const stage = rows => ({by_pid: rows, pss_kb: rows.reduce((sum, row) => sum + row.pss_kb, 0), processes: rows.length});
const stages = ({parent, host, other = 100, cpuHost = [100, 100, 1500, 1500], cpuOther = [50, 50, 60, 60], spare = []}) => Object.fromEntries(STAGES.map((name, i) => [name, stage([
  proc(10, 'firefox', 'browser', parent[i], 5000),
  proc(11, 'Isolated Web Co', 'tab', host[i], cpuHost[i]),
  proc(12, 'Web Content', 'tab', other, cpuOther[i]),
  proc(13, 'Socket Process', 'socket', 15000, 40),
  ...(spare[i] ? [proc(20, 'Web Content', 'tab', spare[i], 20)] : []),
])]));

test('group growth splits exactly into persisting, spawned and exited processes per role', () => {
  const s = stages({parent: [300000, 320000, 400000, 420000], host: [30000, 30000, 55000, 56000], spare: [0, 0, 13000, 14000]});
  const split = splitGrowth(s['warm-done'], s['idle-end']);
  assert.equal(split.group_growth_kb, 14000 + 120000 + 26000);
  assert.equal(split.persisting_growth_kb, 120000 + 26000);
  assert.equal(split.spawned_kb, 14000);
  assert.equal(split.exited_kb, 0);
  assert.equal(split.by_role.browser.persisting_growth_kb, 120000);
  assert.equal(split.by_role.tab.spawned, 1);
  // An exited process is subtracted, and the parts still add up.
  const gone = splitGrowth(stage([proc(1, 'a', 'tab', 50, 0), proc(2, 'b', 'socket', 20, 0)]), stage([proc(2, 'b', 'socket', 25, 0)]));
  assert.deepEqual([gone.group_growth_kb, gone.persisting_growth_kb, gone.exited_kb], [-45, 5, 50]);
});

test('a group sum that disagrees with its per-process rows is refused, and missing rows are refused', () => {
  const good = stage([proc(1, 'a', 'tab', 50, 0)]);
  assert.throws(() => splitGrowth(good, {...stage([proc(1, 'a', 'tab', 70, 0)]), pss_kb: 999}), /do not add up/);
  assert.throws(() => splitGrowth({pss_kb: 1}, good), /per-process rows/);
});

test('the host is the content process with a dominant cycle-stage CPU time; its growth is its own PSS change', () => {
  const s = stages({parent: [300000, 300000, 300000, 300000], host: [30000, 30000, 55000, 54000]});
  const host = identifyHost(s);
  assert.equal(host.pid, 11);
  assert.equal(host.growth_kb, 24000);
  assert.equal(host.cycle_cpu_ms, 1400);
  assert.equal(host.next_cpu_ms, 10);
  assert.equal(attribute(s).host.pid, 11);
});

test('ambiguous, idle or absent hosts are unmeasured, never guessed', () => {
  const base = {parent: [1, 1, 1, 1], host: [30000, 30000, 30000, 30000]};
  const busyBoth = identifyHost(stages({...base, cpuHost: [0, 0, 100, 100], cpuOther: [0, 0, 100 - 1, 100 - 1]}));
  assert.match(busyBoth.unmeasured, new RegExp(`not ${HOST_CPU_DOMINANCE}x`));
  const idle = identifyHost(stages({...base, cpuHost: [100, 100, 100, 100], cpuOther: [0, 0, 0, 0]}));
  assert.match(idle.unmeasured, /no content process used CPU time/);
  const noContent = Object.fromEntries(STAGES.map(name => [name, stage([proc(10, 'firefox', 'browser', 1, 0), proc(13, 'Socket Process', 'socket', 1, 0)])]));
  assert.match(identifyHost(noContent).unmeasured, /no content process was present/);
  const missing = stages(base); delete missing['cycles-end'];
  assert.match(identifyHost(missing).unmeasured, /stage sample/);
  // A process that appeared only after warm-up cannot be the host: it was not there when the baseline was taken.
  const late = stages({...base, spare: [0, 0, 20000, 20000]});
  for (const name of ['cycles-end', 'idle-end']) late[name].by_pid.find(row => row.pid === 20).cpu_ms = 99999;
  assert.equal(identifyHost(late).pid, 11);
});

test('content processes are Chromium renderers and Gecko Web Content or Isolated Web Content, not browser or helper processes', () => {
  assert.equal(isContentProcess(proc(1, 'chrome', 'renderer', 1, 0)), true);
  assert.equal(isContentProcess(proc(1, 'Web Content', 'tab', 1, 0)), true);
  assert.equal(isContentProcess(proc(1, 'Isolated Web Co', 'tab', 1, 0)), true);
  for (const [comm, role] of [['firefox', 'browser'], ['WebExtensions', 'tab'], ['Privileged Cont', 'tab'], ['Socket Process', 'socket'], ['chrome', 'gpu-process'], ['chrome', 'utility']]) assert.equal(isContentProcess(proc(1, comm, role, 1, 0)), false, `${comm}/${role}`);
});
