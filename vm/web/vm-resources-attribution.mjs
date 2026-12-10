// Per-process attribution of the sampled browser process group (P012-T02, P013-T05). The recorded system Firefox 160 miss summed PSS over the
// whole process group; Firefox's parent process, its spare content processes and its helper processes change size on their own while the page
// idles. This module splits a group-sum change into the processes that own it and names the process that hosted the page's Workers.
// Pure functions over the `stages` objects the runner records (each stage has `by_pid`: pid, ppid, comm, role, pss_kb, cpu_ms).

export const STAGES = Object.freeze(['warm-done', 'cycles-begin', 'cycles-end', 'idle-end']);
// Processes that can run page JavaScript and module Workers: Chromium `renderer`; Gecko `tab` processes named Web Content or Isolated Web Content
// (the other `tab` children, WebExtensions and Privileged Content, run browser code, not a loopback page).
export const GECKO_CONTENT_COMMS = Object.freeze(['Web Content', 'Isolated Web Co']);
export const isContentProcess = row => row.role === 'renderer' || (row.role === 'tab' && GECKO_CONTENT_COMMS.includes(row.comm));
// The host must have used at least this many times the CPU of the next candidate during the cycle stage; otherwise the attribution is refused.
export const HOST_CPU_DOMINANCE = 3;

const byPid = stage => new Map((stage?.by_pid ?? []).map(row => [row.pid, row]));

/**
 * Change of group-sum PSS between two stages, split into processes present at both (`persisting`, per role), processes that appeared in between
 * (`spawned`) and processes that exited in between (`exited`). The three parts add up to the group-sum change by construction.
 */
export function splitGrowth(from, to) {
  if (!from?.by_pid || !to?.by_pid) throw new RangeError('both stages need per-process rows (by_pid)');
  const a = byPid(from), b = byPid(to);
  const roles = {};
  const entry = role => (roles[role] ??= { persisting_growth_kb: 0, persisting: 0, spawned_kb: 0, spawned: 0, exited_kb: 0, exited: 0 });
  for (const [pid, row] of b) {
    const before = a.get(pid);
    if (before) { const e = entry(row.role); e.persisting_growth_kb += row.pss_kb - before.pss_kb; e.persisting += 1; }
    else { const e = entry(row.role); e.spawned_kb += row.pss_kb; e.spawned += 1; }
  }
  for (const [pid, row] of a) if (!b.has(pid)) { const e = entry(row.role); e.exited_kb += row.pss_kb; e.exited += 1; }
  const sum = key => Object.values(roles).reduce((total, e) => total + e[key], 0);
  const persisting = sum('persisting_growth_kb'), spawned = sum('spawned_kb'), exited = sum('exited_kb');
  const total = to.pss_kb - from.pss_kb;
  if (persisting + spawned - exited !== total) throw new RangeError(`per-process parts (${persisting + spawned - exited}) do not add up to the group change (${total}): the group sum and by_pid disagree`);
  return { group_growth_kb: total, persisting_growth_kb: persisting, spawned_kb: spawned, exited_kb: exited, by_role: Object.fromEntries(Object.entries(roles).sort()) };
}

/**
 * The process that hosted the page's Workers: among content-role processes present at every stage, the one with the largest CPU time in the
 * cycle stage, accepted only when it used at least HOST_CPU_DOMINANCE times the next candidate's CPU. Returns `{unmeasured: reason}` otherwise;
 * a process is never picked by default.
 */
export function identifyHost(stages) {
  const present = STAGES.map(name => stages[name]);
  if (present.some(stage => !stage?.by_pid)) return { unmeasured: 'a stage sample with per-process rows is missing' };
  const maps = present.map(byPid);
  const candidates = [...maps[0].keys()].filter(pid => maps.every(m => m.has(pid)) && isContentProcess(maps[0].get(pid)));
  if (candidates.length === 0) return { unmeasured: 'no content process was present at every stage' };
  const cpu = pid => maps[2].get(pid).cpu_ms - maps[1].get(pid).cpu_ms;
  const ranked = candidates.map(pid => ({ pid, cpu_ms: cpu(pid) })).sort((x, y) => y.cpu_ms - x.cpu_ms);
  if (!(ranked[0].cpu_ms > 0)) return { unmeasured: 'no content process used CPU time in the cycle stage', ranked };
  if (ranked.length > 1 && ranked[0].cpu_ms < HOST_CPU_DOMINANCE * ranked[1].cpu_ms) return { unmeasured: `the busiest content process (${ranked[0].cpu_ms} ms) is not ${HOST_CPU_DOMINANCE}x the next (${ranked[1].cpu_ms} ms)`, ranked };
  const pid = ranked[0].pid;
  const row = name => maps[STAGES.indexOf(name)].get(pid);
  return { pid, role: row('idle-end').role, cycle_cpu_ms: ranked[0].cpu_ms, next_cpu_ms: ranked[1]?.cpu_ms ?? null, candidates: ranked,
    pss_kb: Object.fromEntries(STAGES.map(name => [name, row(name).pss_kb])), growth_kb: row('idle-end').pss_kb - row('warm-done').pss_kb };
}

/** Attribution record stored in a receipt: the group split from warm-done to idle-end and the identified host process. */
export function attribute(stages) {
  return { interval: { from: 'warm-done', to: 'idle-end' }, split: splitGrowth(stages['warm-done'], stages['idle-end']), host: identifyHost(stages) };
}
