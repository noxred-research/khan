#!/usr/bin/env python3
"""Render a vm_promotion.py report as Markdown tables. Reads only the retained report; computes nothing new."""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def fmt_ns(value) -> str:
    if value is None:
        return 'n/a'
    value = float(value)
    for limit, unit, scale in ((1e9, 's', 1e9), (1e6, 'ms', 1e6), (1e3, 'us', 1e3)):
        if value >= limit:
            return f'{value / scale:.3g} {unit}'
    return f'{value:.3g} ns'


def fmt_ratio(value) -> str:
    if value is None:
        return 'n/a'
    return f'{value:.3g}'


def comparison_rows(environment: dict) -> list[str]:
    rows = ['| Comparison (baseline / candidate) | Workload | State | Ratio of medians | 95% interval | Median per invocation (baseline, candidate) | CV (baseline, candidate) |',
            '|---|---|---|---:|---|---|---|']
    for series_id, series in environment['series'].items():
        if series['kind'] != 'comparison':
            continue
        name = series_id.split('@')[0]
        shown = series['state']
        if series.get('state_before_controls') and series['state_before_controls'] != series['state']:
            shown += f" (was {series['state_before_controls']} before controls)"
        if 'ratio' in series:
            ratio = series['ratio']
            low, high = ratio['interval95']
            medians = series['median_per_invocation_ns']
            rows.append(f"| {name} | {series['workload']} | {shown} | {fmt_ratio(ratio['efficiency'])} | {fmt_ratio(low)} .. {fmt_ratio(high)} | "
                        f"{fmt_ns(medians['baseline'])}, {fmt_ns(medians['candidate'])} | {series['cv'][0]:.2f}, {series['cv'][1]:.2f} |")
        else:
            why = '; '.join(f"{s['arm']}: {s['class']}" for s in series.get('support', [])) or series.get('reason') or ', '.join(f"{f['role']}: {f['failure']}" for f in series.get('failures', [])[:2])
            rows.append(f"| {name} | {series['workload']} | {shown} | n/a | n/a | n/a | {why} |")
    return rows


def control_rows(environment: dict) -> list[str]:
    rows = ['| Control | State | Observed slowdown | 95% interval | Actual delay fraction | CV (baseline, injected) |', '|---|---|---:|---|---:|---|']
    for series_id in ('control-double', 'control-sensitivity'):
        series = environment['series'][series_id]
        control = series.get('control')
        if not control:
            rows.append(f"| {series_id} | {series['state']} | n/a | n/a | n/a | n/a |"); continue
        slow = control['slowdown']
        fraction = control['actual_delay_fraction']
        rows.append(f"| {series_id} | {series['state']} | {fmt_ratio(slow['efficiency'])} | {fmt_ratio(slow['interval95'][0])} .. {fmt_ratio(slow['interval95'][1])} | "
                    f"{'n/a' if fraction is None else f'{fraction:.4f}'} | {control['cv'][0]:.2f}, {control['cv'][1]:.2f} |")
    return rows


def startup_rows(environment: dict) -> list[str]:
    rows = ['| Arm | Workload | State | Bind/construct (median) | First invocation (median) | Total (median) | Total (p95) |', '|---|---|---|---:|---:|---:|---:|']
    for key, entry in environment['startup'].items():
        arm, workload = key.split('|')
        if entry['state'] == 'measured':
            rows.append(f"| {arm} | {workload} | measured | {fmt_ns(entry['bind_ns']['median'])} | {fmt_ns(entry['first_invoke_ns']['median'])} | "
                        f"{fmt_ns(entry['total_ns']['median'])} | {fmt_ns(entry['total_ns']['p95_nearest_rank'])} |")
        else:
            rows.append(f"| {arm} | {workload} | {entry['state']} | n/a | n/a | n/a | {'; '.join(entry['failures'])[:90]} |")
    return rows


def phase_rows(environment: dict) -> list[str]:
    """Phase medians for the first admitted series that includes each arm/workload (descriptive only)."""
    seen = {}
    for series in environment['series'].values():
        if series['kind'] != 'comparison' or 'phase_median_ns_per_invocation' not in series:
            continue
        for role in ('baseline', 'candidate'):
            key = (series[role]['arm'], series['workload'])
            seen.setdefault(key, (series['phase_median_ns_per_invocation'][role], series['completed_work'][role]))
    rows = ['| Arm | Workload | Phase medians per invocation | Completed work (requested -> completed elements; VM instructions; VM padding slots) |', '|---|---|---|---|']
    for (arm, workload), (phases, work) in sorted(seen.items()):
        phase_text = ', '.join(f"{k.removesuffix('_ns')} {fmt_ns(v)}" for k, v in phases.items())
        rows.append(f"| {arm} | {workload} | {phase_text} | {work['requested_elements']} -> {work['completed_elements']}; "
                    f"{work['vm_instructions_executed']}; {work['vm_padding_slots']} |")
    return rows


def support_rows(report: dict) -> list[str]:
    environments = report['environments']
    keys = sorted({key for env in environments.values() for key in env['support_matrix']})
    names = list(environments)
    rows = ['| Arm | Workload | ' + ' | '.join(names) + ' |', '|---|---|' + '---|' * len(names)]
    for key in keys:
        arm, workload = key.split('|')
        cells = []
        for name in names:
            entry = environments[name]['support_matrix'].get(key)
            cells.append('n/a' if entry is None else 'supported' if entry['supported'] else 'unsupported: ' + entry['reason'][:110])
        rows.append(f'| {arm} | {workload} | ' + ' | '.join(cells) + ' |')
    return rows


def render(report: dict) -> str:
    out = [f"Report for protocol `{report['protocol_sha256']}`. Qualification: {report['qualification']}; publication authorized: {report['publication_authorized']}.", '']
    out += ['### Support matrix (actual bind results; unsupported rows stay in the denominator)', ''] + support_rows(report) + ['']
    for name, environment in report['environments'].items():
        probe = environment['probe']
        out += [f"### Environment `{environment['profile_id']}`", '',
                f"Timer: `{probe['timer']['clock']}`, observed minimum positive step {fmt_ns(probe['timer']['observed_min_positive_step_ns'])}. "
                f"WebGPU: {json.dumps({k: probe['webgpu'][k] for k in probe['webgpu'] if k in ('available', 'reason', 'isFallbackAdapter', 'vendor', 'architecture')})}. "
                f"Timing controls valid: **{environment['controls_valid']}**.", '']
        if environment.get('browser'):
            out += [f"Browser: {environment['browser']['product']} (`{environment['browser']['userAgent']}`).", '']
        out += control_rows(environment) + [''] + comparison_rows(environment) + [''] + ['Startup (engine construction plus first invocation inside a running process; 60 samples per row):', ''] + startup_rows(environment) + ['']
        out += ['Phase and completed-work breakdown (descriptive):', ''] + phase_rows(environment) + ['']
    return '\n'.join(out)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('report')
    args = parser.parse_args(argv)
    sys.stdout.write(render(json.loads(Path(args.report).read_text())))
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
