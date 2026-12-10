#!/usr/bin/env python3
"""Render a web_bench.py report as Markdown tables. Reads only the retained report; computes nothing new."""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

from vm_promotion_report import fmt_ns, fmt_ratio


def comparison_rows(env: dict, domain: str) -> list[str]:
    rows = ['| Comparison (baseline / candidate) | Workload | State | Verdict | Ratio of medians | 95% interval | Median per invocation (baseline, candidate) | CV |', '|---|---|---|---|---:|---|---|---|']
    for sid, s in env['series'].items():
        if s['kind'] != 'comparison' or s['domain'] != domain:
            continue
        shown = s['state'] + (f" (was {s['state_before_controls']})" if s.get('state_before_controls') not in (None, s['state']) else '')
        if 'ratio' in s:
            lo, hi = s['ratio']['interval95']; med = s['median_per_invocation_ns'] if 'median_per_invocation_ns' in s else {k: s['distribution_per_invocation_ns'][k]['median'] for k in ('baseline', 'candidate')}
            rows.append(f"| {sid.split('@')[0]} | {s['workload']} | {shown} | {s.get('verdict') or 'n/a'} | {fmt_ratio(s['ratio']['efficiency'])} | {fmt_ratio(lo)} .. {fmt_ratio(hi)} | "
                        f"{fmt_ns(med['baseline'])}, {fmt_ns(med['candidate'])} | {s['cv'][0]:.2f}, {s['cv'][1]:.2f} |")
        else:
            why = '; '.join(f"{x['arm']}: {x['class']}" for x in s.get('support', [])) or s.get('reason') or ', '.join(f"{f['role']}: {f['failure']}" for f in s.get('failures', [])[:2])
            rows.append(f"| {sid.split('@')[0]} | {s['workload']} | {shown} | n/a | n/a | n/a | n/a | {why} |")
    return rows


def control_rows(env: dict) -> list[str]:
    rows = ['| Control | State | Observed slowdown | 95% interval | Actual delay fraction | CV (baseline, injected) |', '|---|---|---:|---|---:|---|']
    for sid, s in env['series'].items():
        if s['kind'] == 'comparison':
            continue
        c = s.get('control')
        if not c:
            rows.append(f"| {sid} | {s['state']} | n/a | n/a | n/a | n/a |"); continue
        f = c['actual_delay_fraction']
        rows.append(f"| {sid} | {s['state']} | {fmt_ratio(c['slowdown']['efficiency'])} | {fmt_ratio(c['slowdown']['interval95'][0])} .. {fmt_ratio(c['slowdown']['interval95'][1])} | {'n/a' if f is None else f'{f:.4f}'} | {c['cv'][0]:.2f}, {c['cv'][1]:.2f} |")
    return rows


def startup_rows(env: dict) -> list[str]:
    rows = ['| Arm | Workload | State | Phases (median, ns-scaled) | Total median | Total p95 | First sample total | Module bytes |', '|---|---|---|---|---:|---:|---:|---:|']
    for key, e in env['startup'].items():
        arm, workload = key.split('|')
        if e['state'] != 'measured':
            rows.append(f"| {arm} | {workload} | {e['state']} | {'; '.join(e['failures'])[:100]} | n/a | n/a | n/a | n/a |"); continue
        phases = ', '.join(f"{k.removesuffix('_ns')} {fmt_ns(v['median'])}" for k, v in e.items() if isinstance(v, dict) and k.endswith('_ns') and k != 'total_ns')
        rows.append(f"| {arm} | {workload} | measured | {phases} | {fmt_ns(e['total_ns']['median'])} | {fmt_ns(e['total_ns']['p95_nearest_rank'])} | {fmt_ns(e['first_sample_total_ns'])} | {e.get('module_bytes') or 'n/a'} |")
    return rows


def phase_rows(env: dict) -> list[str]:
    seen = {}
    for s in env['series'].values():
        if s['kind'] != 'comparison' or 'phase_median_ns_per_invocation' not in s:
            continue
        for role in ('baseline', 'candidate'):
            seen.setdefault((s[role]['arm'], s['workload']), (s['phase_median_ns_per_invocation'][role], s['completed_work'][role]))
    rows = ['| Arm | Workload | Phase medians per invocation | Numerator | Requested -> completed | Bytes uploaded / read back (all regions) |', '|---|---|---|---|---|---|']
    for (arm, workload), (ph, work) in sorted(seen.items()):
        rows.append(f"| {arm} | {workload} | {', '.join(f'{k.removesuffix('_ns')} {fmt_ns(v)}' for k, v in ph.items())} | {work['numerator_kind']} | {work['requested']} -> {work['completed']} | "
                    f"{work.get('bytes_uploaded', 'n/a')} / {work.get('bytes_read_back', 'n/a')} |")
    return rows


def scale_rows(env: dict) -> list[str]:
    rows = ['| Arm | Workload | Median at n/2 | Median at n | Factor | Label |', '|---|---|---:|---:|---:|---|']
    for key, e in env['scale_probes'].items():
        arm, workload = key.split('|')
        rows.append(f"| {arm} | {workload} | {fmt_ns(e['median_half_ns'])} | {fmt_ns(e['median_full_ns'])} | {e['factor']:.2f} | {e['label']} |" if e['state'] == 'measured' else f"| {arm} | {workload} | n/a | n/a | n/a | {e['state']} |")
    return rows


def memory_rows(env: dict) -> list[str]:
    m = env['memory']
    rows = ['| Domain | Arm/workload | Value |', '|---|---|---|']
    for key, e in sorted(m['wasm_linear_memory'].items()):
        rows.append(f"| wasm linear memory | {key} | {e['bytes_at_bind']} bytes at bind, {e['bytes_after_schedule']} after schedule; module {e['module_bytes']} bytes |")
    for key, v in sorted(m['gpu_requested_allocation_bytes'].items()):
        rows.append(f'| GPU requested allocation (not process memory) | {key} | {v} bytes |')
    js = m['js_heap']
    rows.append(f"| JS heap ({js.get('domain')}) | whole run | " + (f"first {js['baseline_first_bytes']}, final {js['final_bytes']}, peak observed {js['peak_observed_bytes']} bytes over {js['samples']} samples; {js['method']}" if js.get('available') else f"unavailable: {js.get('reason')}") + ' |')
    rows.append(f"| process and GPU driver memory | n/a | {m['process_and_gpu_driver_memory']} |")
    return rows


def render(report: dict) -> str:
    out = [f"Report for protocol `{report['protocol_sha256']}`. Qualification: {report['qualification']}; publication authorized: {report['publication_authorized']}.", '']
    for name, env in report['environments'].items():
        probe = env['probe']
        out += [f"### Environment `{env['profile_id']}`", '', f"Timer: observed minimum positive step {fmt_ns(probe['timer']['observed_min_positive_step_ns'])}. WebGPU: "
                f"{json.dumps({k: probe['webgpu'][k] for k in probe['webgpu'] if k in ('available', 'reason', 'isFallbackAdapter', 'vendor', 'architecture')})}. Controls: {json.dumps(env['controls'])}. "
                f"Null (\"no measurable difference\") claims permitted: **{env['null_claims_permitted']}**.", '']
        if env.get('browser'):
            out += [f"Browser: {env['browser']['product']}.", '']
        out += control_rows(env) + ['', 'CPU comparisons (candidate = Khan):', ''] + comparison_rows(env, 'cpu') + ['']
        if any(s['domain'] == 'gpu' for s in env['series'].values()):
            out += ['GPU comparisons:', ''] + comparison_rows(env, 'gpu') + ['']
        out += ['Cold startup (fresh module/device/pipeline; separate from steady state):', ''] + startup_rows(env) + ['', 'Phase and completed-work breakdown (descriptive):', ''] + phase_rows(env) + ['']
        out += ['Loop-elimination probe (informational):', ''] + scale_rows(env) + ['', 'Memory domains (never substituted for each other):', ''] + memory_rows(env) + ['']
    return '\n'.join(out)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('report')
    sys.stdout.write(render(json.loads(Path(parser.parse_args(argv).report).read_text())))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
