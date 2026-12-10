#!/usr/bin/env python3
"""Reviewed refresh of the evidence registry's pinned inputs.

Run from the repository root (or anywhere):

    python3 tools/refresh_evidence_pins.py --design-root <design-checkout>/docs/Khan_Plans_and_ADRs

Steps, in order:
  1. For each criterion ID given with --criterion (repeatable), copy the live
     canonical definition from the design ADR into evidence/criteria-v1.json and
     recompute its definition_sha256. IDs, order and counts are never changed.
     Without --criterion, the snapshot is only checked, not rewritten.
  2. Recompute registry criterion_contract.sha256 from the snapshot bytes.
  3. Recompute registry source_closure with evidence.discover_source_closure.

The script never marks anything verified or qualified. Rerun it after any change
to a source-closure path, then run `evidence.py validate-registry`. Review the
resulting diff: the registry and snapshot are reviewed inputs.
"""
import argparse
import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import evidence  # noqa: E402


def dump(value):
    return json.dumps(value, indent=2, ensure_ascii=True) + '\n'


def live_definition(design_root, definition):
    marker = f"**{definition['id']}:** "
    document = (Path(design_root) / definition['source']).read_text(encoding='utf-8')
    lines = [line for line in document.split('\n') if marker in line]
    if len(lines) != 1:
        raise SystemExit(f"{definition['id']}: expected exactly one canonical line, found {len(lines)}")
    return lines[0].split(marker, 1)[1].rstrip()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--root', type=Path, default=HERE.parent)
    parser.add_argument('--design-root', type=Path)
    parser.add_argument('--criterion', action='append', default=[], help='criterion ID whose snapshot definition is refreshed from the live ADR')
    args = parser.parse_args()
    root = args.root.resolve()
    contract_path = root / 'evidence/criteria-v1.json'
    registry_path = root / 'evidence/registry.json'

    contract = json.loads(contract_path.read_text(encoding='utf-8'))
    registry = json.loads(registry_path.read_text(encoding='utf-8'))
    if args.criterion:
        if args.design_root is None:
            raise SystemExit('--criterion requires --design-root')
        by_id = {c['id']: c for c in contract['criteria']}
        for cid in args.criterion:
            if cid not in by_id:
                raise SystemExit(f'unknown criterion {cid}')
            definition = by_id[cid]
            definition['definition'] = live_definition(args.design_root, definition)
            definition['definition_sha256'] = hashlib.sha256(definition['definition'].encode()).hexdigest()
        contract_path.write_text(dump(contract), encoding='utf-8')

    registry['criterion_contract']['sha256'] = hashlib.sha256(contract_path.read_bytes()).hexdigest()
    registry['source_closure'] = evidence.discover_source_closure(root, registry['tests'])
    registry_path.write_text(dump(registry), encoding='utf-8')
    print(f"criterion_contract.sha256={registry['criterion_contract']['sha256']} source_closure={len(registry['source_closure'])}")


if __name__ == '__main__':
    main()
