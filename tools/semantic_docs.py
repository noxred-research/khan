#!/usr/bin/env python3
"""Generate the four consolidated semantics documents from the P008-T01 register.

Reads `.planning/implementation/semantics-audit.json` (workspace-only) and writes
`khan/docs/spec/{language-reference,memory-model,concurrency-model,gpu-ownership-model}.md`.
Each rule row repeats the register's paraphrase and status; no semantics are added.
Run from the workspace root: `python3 khan/tools/semantic_docs.py [--check | --relocate]`.
Generation refuses a register whose rows fail `validate`: duplicate ids, wrong counts, a source
pointer whose text no longer exists in the cited file, or a status without its evidence. Every
register rule appears in exactly one generated row; the status label is a fixed one-to-one map.
"""
import argparse
import collections
import hashlib
import json
import os
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REGISTER_RELATIVE = '.planning/implementation/semantics-audit.json'
SPEC_RELATIVE = 'khan/docs/spec'
ANCHOR = 200

LABEL = {
    'implemented_tested': 'tested',
    'implemented_untested': 'untested',
    'divergent': 'divergent',
    'unimplemented_claimed': 'unimplemented-claimed',
    'proposal_only': 'proposal-only',
}


def prefix(rule_id):
    if rule_id.startswith('ADR-'):
        return rule_id.split('-')[0] + '-' + rule_id.split('-')[1]
    return re.sub(r'-\d.*$', '', rule_id)


def adr_range(low, high):
    return {f'ADR-K{n:03d}' for n in range(low, high + 1)}


PLAN_P008 = 'PLAN-P008-T01 (internal design record)'
# section title -> (governing documents, set of rule-id prefixes)
LANGUAGE = [
    ('Scalar semantics, constant evaluation and printing',
     ['scalar-semantics.md', 'constant-evaluation.md', 'grammar.md'], {'SCALAR', 'CONST'}),
    ('Static diagnostics and limits', ['diagnostics.md', 'scalar-semantics.md'], {'DIAG'}),
    ('Data types, text, bytes, views and active variants',
     ['data-types.md', 'text-bytes.md', 'text-views.md', 'active-variants.md'],
     {'DATA', 'TEXT', 'VIEWS', 'ACTIVE'}),
    ('The bottom type and defined traps', ['bottom.md'], {'BOTTOM'}),
    ('Inference, generics and the ground type context',
     ['inference.md', 'generics.md', 'type-context.md'], {'INFERENCE', 'GENERICS', 'TYPECONTEXT'}),
    ('Effects', ['effects.md'], {'EFFECTS'}),
    ('Typed intermediate representation', ['kir.md'], {'KIR'}),
    ('Source-language ADR obligations',
     ['ADR-K001, ADR-K002, ADR-K003, ADR-K018 (internal design records)'],
     {'ADR-K001', 'ADR-K002', 'ADR-K003', 'ADR-K018'}),
    ('WebAssembly CPU targets, JavaScript ABI and browser host',
     ['common-vm-wasm.md', 'common-vm.md', 'wasm-feature-sets.md', 'wasm-copy-records.md',
      'web-doctor.md', 'vm-promotion.md'],
     {'COMMONVMWASM', 'COMMONVM', 'WASMFEAT', 'WASMCOPY', 'WEBDOCTOR', 'VMPROMO',
      'ADR-K019', 'ADR-K020', 'ADR-K021', 'ADR-K026'}),
    ('Authorship of this document', [PLAN_P008], {'MISSINGDOC-001'}),
]
MEMORY = [
    ('Ownership core and the finite owner/loan model',
     ['ownership-core.md', 'ownership-model.md', 'owner-loans-proof.md'],
     {'OWNCORE', 'OWNMODEL', 'OWNPROOF'}),
    ('Owning records, partial records and resources',
     ['owning-records.md', 'partial-records.md', 'resources.md'],
     {'OWNREC', 'PARTIAL', 'RESOURCES'}),
    ('Returned loans', ['returned-loans.md'], {'RLOANS'}),
    ('Dead resources and trap cleanup', ['bottom.md'], {'DEADRES'}),
    ('Native storage views', ['native-views.md'], {'NATVIEW'}),
    ('Shared ownership (strong, weak, local and atomic handles)',
     ['shared-ownership.md', 'shared-runtime.md'], {'SHAREDOWN', 'SHAREDRT'}),
    ('Ownership, memory and collector ADR obligations',
     ['ADR-K004, ADR-K005, ADR-K006 (internal design records)'],
     {'ADR-K004', 'ADR-K005', 'ADR-K006'}),
    ('Authorship of this document', [PLAN_P008], {'MISSINGDOC-002'}),
]
CONCURRENCY = [
    ('Task runtime and structured source concurrency', ['task-runtime.md'], {'TASKRT'}),
    ('Atomic numeric cells and memory orders', ['scalar-semantics.md'], {'SCALARMM'}),
    ('Worker execution and shared memory ADR obligations',
     ['ADR-K025 (internal design record)'], {'ADR-K025'}),
    ('Authorship of this document', [PLAN_P008], {'MISSINGDOC-003'}),
]
GPU = [
    ('Elementwise GPU profile and portable device semantics', ['gpu.md'], {'GPU'}),
    ('NVIDIA PTX/cubin backend and native debugging', ['nvptx.md', 'cuda.md', 'gpu-native-debug.md'],
     {'NVPTX', 'CUDA', 'GNDBG'}),
    ('MLIR and buffer backends', ['mlir.md', 'buffer-backends.md'], {'MLIR', 'BUFFER', 'BUFBACK'}),
    ('GPU ADR obligations (K007-K011, K013, K014, K016)',
     ['ADR-K007 to ADR-K016 (internal design records)'],
     adr_range(7, 16)),
    ('WebGPU, WGSL and browser GPU ADR obligations',
     ['ADR-K022 to ADR-K024 (internal design records)'], adr_range(22, 24)),
]

DOCS = [
    {
        'file': 'language-reference.md',
        'title': 'Khan language reference (consolidation)',
        'profile': 'consolidated-language-reference',
        'sections': LANGUAGE,
        'plan': 'P001-T01..T04',
        'intro': (
            'This document is the single normative entry point for source-language rules: scalar '
            'semantics, types, inference, generics, effects, diagnostics and the target contracts '
            'that define observable program behavior. It consolidates the rules already stated in '
            'the linked specifications; every row below repeats a rule paraphrase from the P008-T01 '
            'semantics register and points at the line that states it.'
        ),
        'cross': ['memory-model.md', 'concurrency-model.md', 'gpu-ownership-model.md'],
    },
    {
        'file': 'memory-model.md',
        'title': 'Khan memory model (consolidation)',
        'profile': 'consolidated-memory-model',
        'sections': MEMORY,
        'plan': 'P001-T01 and P003-T04',
        'intro': (
            'This document is the single normative entry point for ownership, loans, resources, '
            'shared ownership, trap cleanup and storage-view rules. It consolidates the linked '
            'specifications and ADR-K004, ADR-K005 and ADR-K006 obligations; every row repeats a '
            'rule paraphrase from the P008-T01 semantics register.'
        ),
        'cross': ['language-reference.md', 'concurrency-model.md', 'gpu-ownership-model.md'],
    },
    {
        'file': 'concurrency-model.md',
        'title': 'Khan concurrency model (consolidation)',
        'profile': 'consolidated-concurrency-model',
        'sections': CONCURRENCY,
        'plan': 'P003-T03 and P003-T04',
        'intro': (
            'This document is the single normative entry point for task, channel, scope, atomic and '
            'memory-order rules. It consolidates [task-runtime.md](task-runtime.md) and the atomic '
            'numeric sections of [scalar-semantics.md](scalar-semantics.md). The implemented part is '
            'a native Rust host component; the source-language contract is admitted in the front end '
            'only under the private `cpu-concurrency-experiment-0` profile (`khan run` reports '
            '`R010`, `khan const` `CE002`, `khan build` `B008`).'
        ),
        'cross': ['memory-model.md', 'language-reference.md', 'gpu-ownership-model.md'],
    },
    {
        'file': 'gpu-ownership-model.md',
        'title': 'Khan GPU ownership model (consolidation)',
        'profile': 'consolidated-gpu-ownership-model',
        'sections': GPU,
        'plan': 'P003-T05 and P004-T04',
        'intro': (
            'This document is the single normative entry point for GPU programming-level rules, '
            'device buffer ownership, asynchronous operations, uniformity, backend contracts and the '
            'WebGPU/WGSL restricted profile. It consolidates the linked specifications and ADR-K007 '
            'to ADR-K016 and ADR-K022 to ADR-K024 obligations; every row repeats a rule paraphrase '
            'from the P008-T01 semantics register. Only the elementwise, u32 modulo reduce/scan and '
            'f32 transpose device targets exist; the reductions, matmul, softmax and subgroup '
            'semantics of the portable level are host-reference or proposal-only.'
        ),
        'cross': ['memory-model.md', 'concurrency-model.md', 'language-reference.md'],
    },
]


def esc(text):
    return ' '.join(text.replace('|', '\\|').split())


def source(rule):
    path, _, line = rule['doc'].partition(':')
    name = os.path.basename(path)
    changed = ' (source text changed after the audit)' if rule.get('source_changed') else ''
    if path.startswith('khan/docs/spec/'):
        return f'[{name}:{line}]({name}){changed}'
    return f'`{"-".join(name.split("-")[:2])}:{line}`{changed}'


def section_prefixes(doc, title):
    for t, _, prefixes in doc['sections']:
        if t == title:
            return prefixes
    raise KeyError(title)


def in_section(rule, prefixes):
    """A section lists rule-id prefixes and, for single rules, exact ids."""
    return rule['id'] in prefixes or prefix(rule['id']) in prefixes


def render(doc, rules, counts):
    out = ['---', 'normative: true', f'language_profile: {doc["profile"]}', f'date: {doc["date"]}', '---', '',
           f'# {doc["title"]}', '']
    out.append(doc['intro'] + '\n')
    out.append(
        f'Authored by the P008-T01 audit as the consolidation of {doc["plan"]}; it introduces no '
        'semantics beyond the cited specifications. The machine-readable register with evidence, '
        'test references and reproductions is the internal semantics-audit register '
        '(kept in the private design repository, not in this one). Related consolidations: '
        + ', '.join(f'[{c}]({c})' for c in doc['cross']) + '.\n')
    out.append('## Status vocabulary\n')
    out.append('| Status | Meaning |\n|---|---|')
    out.append('| tested | Implementing code exists and an executed test or command asserts the rule. |')
    out.append('| untested | Implementing code exists; no executed test asserts the rule specifically. |')
    out.append('| divergent | Executed behavior contradicts the rule; the register holds the reproduction. |')
    out.append('| unimplemented-claimed | The source document states the rule as present but no implementation exists. |')
    out.append('| proposal-only | The source document marks the rule proposed, future or open. It is **not implemented and not claimed**. |')
    out.append('')
    out.append(
        'A status is audit evidence at the recorded commit, not qualification: no row verifies a '
        'plan task, accepts an ADR or authorizes publication. Rules marked proposal-only describe '
        'intended behavior and MUST NOT be relied on as implemented.\n')
    total = collections.Counter()
    for _, _, rows in counts:
        total.update(rows)
    out.append('## Counts\n')
    out.append('| Status | Rules |\n|---|---:|')
    for key in LABEL:
        out.append(f'| {LABEL[key]} | {total.get(key, 0)} |')
    out.append(f'| **total** | **{sum(total.values())}** |\n')
    for title, docs, rows in counts:
        out.append(f'## {title}\n')
        out.append('Governing documents: ' + ', '.join(
            f'[{d}]({d})' if d.endswith('.md') else d for d in docs) + '.\n')
        section_rules = [r for r in rules if in_section(r, section_prefixes(doc, title))]
        out.append('| Rule | Statement | Source | Status |\n|---|---|---|---|')
        for r in section_rules:
            out.append(f'| `{r["id"]}` | {esc(r["rule"])} | {source(r)} | {LABEL[r["status"]]} |')
        out.append('')
    return '\n'.join(out).rstrip('\n') + '\n'


def assign(rules):
    """Place every rule in exactly one consolidated document; refuse any rule that fits none or several."""
    claimed = collections.defaultdict(list)
    for rule in rules:
        owners = [d['file'] for d in DOCS if any(in_section(rule, s[2]) for s in d['sections'])]
        if len(owners) != 1:
            raise SystemExit(f'rule {rule["id"]} ({prefix(rule["id"])}) maps to {owners}')
        claimed[owners[0]].append(rule)
    return claimed


def generate(register):
    """Render the four documents; every register rule appears in exactly one row."""
    claimed = assign(register['rules'])
    outputs = {}
    for doc in DOCS:
        mine = claimed[doc['file']]
        counts = []
        for title, docs, prefixes in doc['sections']:
            rows = collections.Counter(r['status'] for r in mine if in_section(r, prefixes))
            counts.append((title, docs, rows))
        outputs[doc['file']] = render({**doc, 'date': register['generated']}, mine, counts)
    return outputs


def norm(text):
    return ' '.join(text.split())


def anchor_at(lines, number):
    """Normalized text starting at a 1-based line, long enough to identify it; empty for a blank line."""
    if not lines[number - 1].strip():
        return ''
    parts, size = [], 0
    for text in lines[number - 1:number + 5]:
        text = norm(text)
        if text:
            parts.append(text)
            size += len(text)
        if size >= 120:
            break
    return norm(' '.join(parts))[:ANCHOR]


def anchor_index(lines):
    index = collections.defaultdict(list)
    for number in range(1, len(lines) + 1):
        anchor = anchor_at(lines, number)
        if anchor:
            index[anchor].append(number)
    return index


def split_doc(pointer):
    path, _, line = pointer.partition(':')
    match = re.match(r'\d+', line)
    return path, int(match[0]) if match else 0


class Files:
    """Repository text lines read from the working tree, or from a git revision when `rev` is set."""

    def __init__(self, root, rev=None):
        self.root, self.rev, self.lines, self.anchors = root, rev, {}, {}

    def get(self, path):
        if path not in self.lines:
            if self.rev is None:
                full = os.path.join(self.root, path)
                text = open(full, encoding='utf-8', errors='replace').read() if os.path.isfile(full) else None
            else:
                done = subprocess.run(['git', '-C', self.root, 'cat-file', 'blob', f'{self.rev}:{path}'],
                                      capture_output=True)
                text = done.stdout.decode('utf-8', 'replace') if done.returncode == 0 else None
            self.lines[path] = None if text is None else text.split('\n')
        return self.lines[path]

    def code_text(self):
        """Concatenated Rust/Python/JavaScript sources of the code tree, for module-path references."""
        if not hasattr(self, 'code'):
            chunks = []
            for top in ('khan/src', 'khan/runtime', 'khan/tests', 'khan/web', 'khan/vm', 'khan/tools'):
                for base, _, names in os.walk(os.path.join(self.root, top)):
                    for name in names:
                        if name.endswith(('.rs', '.py', '.mjs')):
                            with open(os.path.join(base, name), encoding='utf-8', errors='replace') as handle:
                                chunks.append(handle.read())
            self.code = '\n'.join(chunks)
        return self.code

    def index(self, path):
        if path not in self.anchors:
            self.anchors[path] = anchor_index(self.get(path))
        return self.anchors[path]


def source_state(rule, files):
    """('ok'|'shifted'|<failure>, current line or None) for a rule's cited source."""
    path, line = split_doc(rule['doc'])
    lines = files.get(path)
    if lines is None:
        return 'missing-file', None
    anchor = rule.get('doc_anchor')
    if not anchor:
        return 'no-anchor', None
    found = files.index(path).get(anchor)
    if not found:
        return 'anchor-absent', None
    if line in found:
        return 'ok', line
    return 'shifted', min(found, key=lambda n: abs(n - line))


def test_ref_error(ref, files):
    """Problem with a test/evidence reference, or None.

    `path:lines::name` needs the file and the final identifier in it; a bare `path` needs the file;
    a Rust module path (`ownership::tests::name`) needs its final identifier somewhere in the code tree."""
    head = ref.split(':', 1)[0].strip()
    if re.fullmatch(r'[\w./+-]+\.(?:rs|py|mjs|json|lean|kh|md|c|h|sh|wgsl|txt|log)', head):
        if files.get(head) is None:
            return f'{head} does not exist'
        match = re.fullmatch(r'[^:\s]+:[\d,;\- ]+::((?:\w+::)*)(\w*_\w+)', ref)
        if match and match[2] not in '\n'.join(files.get(head)):
            return f'{head} has no {match[2]}'
        return None
    match = re.fullmatch(r'(?:\w+::)+(\w{8,})', ref.strip())
    if match and match[1] not in files.code_text():
        return f'no {match[1]} in the code tree'
    return None


def validate(register, files):
    """Every row resolves its source and its status evidence; counts and uniqueness are exact."""
    errors = []
    rules = register['rules']
    if register.get('kind') != 'khan-semantics-audit' or register.get('schema_version') != 1:
        errors.append('register kind/schema_version mismatch')
    ids = [r['id'] for r in rules]
    if len(set(ids)) != len(ids):
        errors.append('duplicate rule ids: ' + ', '.join(sorted(i for i, n in collections.Counter(ids).items() if n > 1)))
    if register.get('total_rules') != len(rules):
        errors.append(f'total_rules {register.get("total_rules")} != {len(rules)} rules')
    for rule in rules:
        if rule.get('status') not in LABEL:
            errors.append(f'{rule["id"]}: unknown status {rule.get("status")!r}')
    counts = collections.Counter(r['status'] for r in rules)
    if {k: counts.get(k, 0) for k in LABEL} != register.get('counts'):
        errors.append(f'counts {register.get("counts")} != recount {dict(counts)}')
    slices = collections.defaultdict(collections.Counter)
    for rule in rules:
        slices[rule['audit_agent']][rule['status']] += 1
    if {k: {s: v.get(s, 0) for s in LABEL} for k, v in slices.items()} != register.get('counts_by_audit_slice'):
        errors.append('counts_by_audit_slice differs from the rows')
    for rule in rules:
        rid, status = rule['id'], rule['status']
        state, _ = source_state(rule, files)
        if state not in ('ok', 'shifted'):
            errors.append(f'{rid}: source {rule["doc"]} {state}')
        refs = [e for e in rule['evidence'] if e['kind'] == 'test']
        if status == 'implemented_tested' and not (refs or rule.get('evidence_basis') == 'command'):
            errors.append(f'{rid}: tested without a test or command evidence')
        if status == 'divergent' and not (rule.get('repro') and rule['repro'].get('output') and rule.get('owner')):
            errors.append(f'{rid}: divergent without an executed repro and an owner')
        if status in ('divergent', 'unimplemented_claimed') and rule.get('resolution'):
            errors.append(f'{rid}: {status} carries a resolution')
        for entry in rule['evidence']:
            if entry['kind'] == 'test':
                problem = test_ref_error(entry['ref'], files)
                if problem:
                    errors.append(f'{rid}: evidence {entry["ref"]}: {problem}')
    return errors


def block_hash(lines, number):
    """Digest of the blank-line-delimited paragraph (or table/list block) containing a 1-based line."""
    start = number - 1
    while start > 0 and lines[start - 1].strip():
        start -= 1
    end = number - 1
    while end < len(lines) and lines[end].strip():
        end += 1
    return hashlib.sha256(norm(' '.join(lines[start:end])).encode()).hexdigest()


def relocate(register, now, then):
    """Point every rule at its current source line. `then` reads the audited revision, `now` the target.

    A rule with no anchor takes the text of the audited line and a digest of its audited block; rules whose
    audited pointer is out of range take the line with the greatest word overlap with their paraphrase (at
    least half of its words). A rule whose cited block differs from the audited block is marked
    `source_changed`: its status is audit evidence for the earlier text until the row is re-reviewed.
    Returns the rules whose source text no longer exists anywhere in the cited file."""
    unresolved = []
    for rule in register['rules']:
        path, line = split_doc(rule['doc'])
        if 'audit_doc' not in rule and 'doc_anchor' not in rule:
            rule['audit_doc'] = rule['doc']
            lines = then.get(path)
            if lines is not None and 1 <= line <= len(lines):
                while line < len(lines) and not lines[line - 1].strip():
                    line += 1  # a pointer at a blank line means the text that follows it
                rule['doc_anchor'] = anchor_at(lines, line)
                rule['audit_block'] = block_hash(lines, line)
        target = now.get(path)
        if target is None:
            unresolved.append(rule['id'])
            continue
        anchor = rule.get('doc_anchor')
        found = now.index(path).get(anchor) if anchor else None
        if found:
            best = min(found, key=lambda n: abs(n - line))
        else:
            best = best_overlap(rule['rule'], target)
            if best is None:
                unresolved.append(rule['id'])
                continue
            rule['doc_anchor'] = anchor_at(target, best)
            rule['doc_resolution'] = 'matched-by-text'
        rule['doc'] = f'{path}:{best}'
        if rule.get('audit_block') == block_hash(target, best):
            rule.pop('source_changed', None)
        else:
            rule['source_changed'] = True
    return unresolved


def words(text):
    return {w for w in re.findall(r'[a-z0-9_.]{4,}', text.lower())}


def best_overlap(rule_text, lines):
    """1-based line whose three-line window shares the most words with the paraphrase (at least half).

    Ties go to the line whose own text shares the most words, then to the earlier line."""
    wanted = words(rule_text)
    if not wanted:
        return None
    best, best_key = None, (0.0, 0)
    for number in range(1, len(lines) + 1):
        window = len(wanted & words(' '.join(lines[number - 1:number + 2]))) / len(wanted)
        key = (window, len(wanted & words(lines[number - 1])))
        if key > best_key:
            best, best_key = number, key
    return best if best_key[0] >= 0.5 else None


def dump(register):
    return json.dumps(register, indent=1, ensure_ascii=False)


def main(argv=None, root=ROOT):
    args = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    args.add_argument('--check', action='store_true', help='validate the register and compare the documents')
    args.add_argument('--relocate', action='store_true',
                      help='rewrite the register source pointers to the current working tree')
    args = args.parse_args(argv)
    register_path = os.path.join(root, REGISTER_RELATIVE)
    spec = os.path.join(root, SPEC_RELATIVE)
    register = json.load(open(register_path, encoding='utf-8'))
    files = Files(root)
    if args.relocate:
        unresolved = relocate(register, files, Files(root, rev=register['source_commit']))
        with open(register_path, 'w', encoding='utf-8') as handle:
            handle.write(dump(register))
        print('relocated; unresolved:', unresolved)
        return 1 if unresolved else 0
    errors = validate(register, files)
    if errors:
        for line in errors:
            print('ERROR', line)
        return 1
    outputs = generate(register)
    for name, text in outputs.items():
        path = os.path.join(spec, name)
        if args.check:
            if not os.path.exists(path) or open(path, encoding='utf-8').read() != text:
                print(f'ERROR {name} is stale; regenerate with khan/tools/semantic_docs.py')
                return 1
        else:
            with open(path, 'w', encoding='utf-8') as handle:
                handle.write(text)
    shifted = sum(1 for r in register['rules'] if source_state(r, files)[0] == 'shifted')
    print('ok', {n: t.count('\n| `') for n, t in outputs.items()}, f'{shifted} shifted source lines')
    return 0


if __name__ == '__main__':
    sys.exit(main())
