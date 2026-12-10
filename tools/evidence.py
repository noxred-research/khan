#!/usr/bin/env python3
"""Bounded local evidence collection/admission; never a qualification authority."""
from __future__ import annotations
import argparse
import copy
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import re
import shutil
import shlex
import stat
import sys
import tempfile
import tomllib
from datetime import datetime, timezone
from conformance import run_process

MAX_BYTES = 4_194_304
ENVIRONMENTS = {'fake-adapter', 'sw-adapter', 'native-wgpu', 'real-browser-hw', 'real-browser-sw', 'host-native'}
ORACLES = {'golden-diagnostic', 'malformed-artifact-rejection', 'seeded-record-mutation', 'accounting-contract', 'claim-contract', 'state-machine-model', 'independent-cpu-algorithm', 'independent-output-and-timing'}
IDENTITY_FIELDS = {'id', 'criterion_id', 'source', 'selector', 'entry_point', 'oracle_class', 'environment_class', 'evidence_class', 'test_target', 'method_review'}


class EvidenceError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise EvidenceError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False).encode()


def no_boolean_verified(value, depth=0):
    require(depth <= 32, 'record nesting limit')
    if isinstance(value, dict):
        for key, item in value.items():
            require(not (key == 'verified' and type(item) is bool), 'boolean verified literal forbidden')
            no_boolean_verified(item, depth + 1)
    elif isinstance(value, list):
        require(len(value) <= 4096, 'record array limit')
        for item in value:
            no_boolean_verified(item, depth + 1)


def read_bounded(path):
    require(os.name == 'posix' and hasattr(os,'O_NOFOLLOW'), 'regular-file reader requires POSIX no-follow support')
    try:
        descriptor = os.open(path,os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    except OSError as error:
        raise EvidenceError(f'cannot open regular input: {error}') from error
    try:
        require(stat.S_ISREG(os.fstat(descriptor).st_mode), 'input must be a regular file')
        with os.fdopen(descriptor,'rb',closefd=False) as stream:
            raw = stream.read(MAX_BYTES + 1)
    finally:
        os.close(descriptor)
    require(len(raw) <= MAX_BYTES, 'input size limit')
    return raw


def read_json(path):
    raw = read_bounded(path)
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, 'duplicate JSON key')
            result[key] = value
        return result
    try:
        value = json.loads(raw, object_pairs_hook=pairs, parse_constant=lambda x: (_ for _ in ()).throw(EvidenceError('nonfinite JSON')))
    except (ValueError, RecursionError) as error:
        raise EvidenceError(f'invalid JSON: {error}') from error
    no_boolean_verified(value)
    return value


def source_path(root, relative):
    require(isinstance(relative, str) and relative and '\\' not in relative, 'invalid source path')
    path = Path(relative)
    require(not path.is_absolute() and all(p not in ('.', '..') for p in path.parts), 'source path escapes root')
    target = Path(root) / path
    require(target.resolve().is_relative_to(Path(root).resolve()), 'source path escapes root')
    require(target.is_file(), f'missing source: {relative}')
    return target


def validate_registry(registry, root, previous=None, design_root=None):
    no_boolean_verified(registry)
    require(registry.get('schema_version') == 1 and registry.get('kind') == 'khan-evidence-registry', 'registry schema')
    require(registry.get('coverage') == 'partial-curated', 'registry must declare partial coverage')
    require(set(registry.get('environment_classes', [])) == ENVIRONMENTS, 'environment class registry')
    criteria = registry.get('criteria', [])
    require(len(criteria) == registry.get('canonical_criterion_count') == 144, '144 canonical criteria required')
    require(registry.get('canonical_task_count') == 96, '96 canonical tasks required')
    validate_toolchain_contract(root, registry.get('toolchain_contract'))
    contract_ref = registry.get('criterion_contract', {})
    contract_path = source_path(root, contract_ref.get('path'))
    require(digest(read_bounded(contract_path)) == contract_ref.get('sha256'), 'criterion contract digest mismatch')
    contract = read_json(contract_path)
    require(contract.get('kind') == 'khan-acceptance-criteria' and contract.get('schema_version') == 1 and contract.get('criterion_count') == 144 and contract.get('task_count') == 96, 'criterion contract schema')
    definitions = contract['criteria']
    require([c['id'] for c in criteria] == [c['id'] for c in definitions], 'criterion projection changed IDs/order')
    for definition in definitions:
        require(digest(definition['definition'].encode()) == definition['definition_sha256'], 'criterion definition digest')
        if design_root is not None:
            document = read_bounded(source_path(design_root, definition['source'])).decode()
            require(f"**{definition['id']}:** {definition['definition']}" in document, 'canonical criterion definition drift')
    ids = [c['id'] for c in criteria]
    require(len(set(ids)) == len(ids) and all(re.fullmatch(r'K\d{3}-AC\d{2}', x) for x in ids), 'duplicate or invalid criterion')
    tests = registry.get('tests', [])
    require(registry.get('source_closure') == discover_source_closure(root, tests), 'registry source closure drift')
    test_ids = [t['id'] for t in tests]
    require(len(set(test_ids)) == len(test_ids), 'duplicate test id')
    require(not set(test_ids) & set(registry.get('tombstones', [])), 'retired test id reused')
    for item in tests:
        require(re.fullmatch(r'(KSEC-[a-z][a-z0-9-]*-\d{3}|KPERF-\d{3})', item['id']), 'invalid immutable test id')
        require(set(item) == IDENTITY_FIELDS | {'identity_sha256'}, 'test fields')
        require(item['criterion_id'] in ids, 'unknown criterion')
        require(item['oracle_class'] in ORACLES, 'unknown oracle class')
        require(item['environment_class'] in ENVIRONMENTS and item['evidence_class'] in {'E-exec', 'E-model', 'E-static', 'E-asserted'}, 'test evidence class')
        require(item['method_review'] == 'manual-partial-review' and item['entry_point'], 'missing entry-point method review')
        require(digest(canonical({k: item[k] for k in IDENTITY_FIELDS})) == item['identity_sha256'], 'immutable identity digest mismatch')
        text = read_bounded(source_path(root, item['source'])).decode()
        require(item['selector'] in text, f'missing test selector: {item["id"]}')
    for criterion in criteria:
        expected = [t['id'] for t in tests if t['criterion_id'] == criterion['id']]
        require(criterion['test_ids'] == expected, 'criterion reverse links mismatch')
        require(criterion['coverage'] == ('partial' if expected else 'unimplemented'), 'criterion coverage overclaim')
    suites = registry.get('suites', [])
    require(suites and len({s['id'] for s in suites}) == len(suites), 'suite IDs required and unique')
    by_id = {t['id']: t for t in tests}
    for suite in suites:
        require(suite['runner'] in {'rust-exact','node-exact'} and suite['environment_class'] == 'host-native' and suite['evidence_class'] == 'E-exec', 'unsupported runner profile')
        require(suite['test_ids'] and len(set(suite['test_ids'])) == len(suite['test_ids']), 'empty or duplicate suite members')
        if suite['runner'] == 'node-exact':
            require(suite == node_suite(), 'Node suite contract changed')
        require(suite['adversarial'] is True and suite['canary'] == ('loader-bypass-declarations-v1' if suite['runner'] == 'node-exact' else 'compiler-ignore-source-v1'), 'adversarial canary required')
        for test_id in suite['test_ids']:
            require(test_id in by_id and (by_id[test_id]['test_target'] is None if suite['runner'] == 'node-exact' else by_id[test_id]['test_target'] in {'frontend','resources'}), 'unrunnable suite test')
            require(by_id[test_id]['environment_class'] == suite['environment_class'] and by_id[test_id]['evidence_class'] == suite['evidence_class'], 'suite test class mismatch')
    import browser_matrix
    browser_matrix.validate_browser_evidence(root, registry)
    import adversarial
    adversarial.validate_adversarial_evidence(root, registry)
    if previous:
        old = {t['id']: t for t in previous['tests']}
        for test_id, item in old.items():
            require(test_id in by_id or test_id in registry['tombstones'], 'removed ID needs tombstone')
            if test_id in by_id:
                require(by_id[test_id]['identity_sha256'] == item['identity_sha256'], 'immutable test id reused')
        require(set(previous['tombstones']) <= set(registry['tombstones']), 'tombstone removal')
    return registry


def load_registry(path, root, design_root=None):
    value = validate_registry(read_json(path), root, design_root=design_root)
    value['_sha256'] = digest(read_bounded(path))
    return value


class BlobStore:
    def __init__(self, root):
        self.root = Path(root).resolve()
        self.root.mkdir(parents=True, exist_ok=True)

    def put(self, data):
        require(type(data) is bytes and len(data) <= MAX_BYTES, 'blob size limit')
        sha = digest(data)
        folder = self.root / 'sha256'
        require(not folder.is_symlink(), 'blob symlink forbidden')
        folder.mkdir(exist_ok=True)
        path = folder / sha
        require(not path.is_symlink(), 'blob symlink forbidden')
        if path.exists():
            require(read_bounded(path) == data, 'existing blob digest mismatch')
        else:
            with path.open('xb') as stream:
                stream.write(data)
        return {'path': f'sha256/{sha}', 'sha256': sha, 'size_bytes': len(data)}

    def read(self, ref):
        require(isinstance(ref, dict) and set(ref) == {'path', 'sha256', 'size_bytes'}, 'blob reference fields')
        require(isinstance(ref['sha256'], str) and re.fullmatch('[0-9a-f]{64}', ref['sha256']), 'blob digest syntax')
        require(ref['path'] == 'sha256/' + ref['sha256'], 'blob digest path mismatch')
        require(type(ref['size_bytes']) is int and 0 <= ref['size_bytes'] <= MAX_BYTES, 'blob size limit')
        path = self.root / ref['path']
        require(not (self.root / 'sha256').is_symlink() and not path.is_symlink(), 'blob symlink forbidden')
        try:
            raw = read_bounded(path)
        except OSError as error:
            raise EvidenceError(f'missing blob: {error}') from error
        require(len(raw) == ref['size_bytes'] and digest(raw) == ref['sha256'], 'blob digest/size mismatch')
        return raw


def parse_rust_execution(text, selector):
    summaries = re.findall(r'test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out;', text)
    require(len(summaries) == 1, 'one Rust framework summary required')
    status, passed, failed, ignored, measured, _ = summaries[0]
    passed, failed, ignored, measured = map(int, (passed, failed, ignored, measured))
    require(passed + failed + ignored == 1 and measured == 0, 'exactly one nonempty Rust test required')
    outcomes = re.findall(r'^test ' + re.escape(selector) + r' \.\.\. (ok|FAILED|ignored)(?:,.*)?$', text, re.M)
    require(len(outcomes) == 1, 'selected Rust test execution missing')
    outcome = {'ok': 'passed', 'FAILED': 'failed', 'ignored': 'skipped'}[outcomes[0]]
    require((passed, failed, ignored) == {'passed': (1,0,0), 'failed': (0,1,0), 'skipped': (0,0,1)}[outcome], 'Rust framework counts disagree')
    require(status == ('FAILED' if failed else 'ok'), 'Rust summary status mismatch')
    return outcome


def node_suite():
    return {'id':'wasm-loader-rejection','runner':'node-exact','environment_class':'host-native',
            'evidence_class':'E-exec','test_ids':['KSEC-wasm-001'],'adversarial':True,
            'canary':'loader-bypass-declarations-v1','modules':['web/wasm-runtime.mjs'],
            'fixtures':['web/test/buffer-runtime.test.mjs'],'generator':'target/debug/khan',
            'discovery_role':'executing-selection-probe'}


def node_command(node, item, root):
    selector = item['selector']
    require(isinstance(selector,str) and selector.strip(), 'nonempty named Node selector required')
    # Escape JavaScript regex metacharacters, not Python's larger escape set.
    pattern = '^' + re.sub(r'([\\^$.*+?()[\]{}|])', r'\\\1', selector) + '$'
    return [node,'--test','--test-reporter=tap','--test-concurrency=1',
            '--test-name-pattern='+pattern,str(Path(root)/item['source'])]


def validate_node_command(command, item, node, root):
    require(command == node_command(node,item,root), 'exact Node command selector/module/tool mismatch')


def parse_node_execution(text, selector, *, assertion=False):
    require(text.startswith('TAP version 13\n'), 'Node TAP header required')
    outcomes = re.findall(r'^(ok|not ok) (\d+) - (.+)$',text,re.M)
    require(len(outcomes) == 1 and outcomes[0][1] == '1', 'exactly one nonempty Node test required')
    status, _, name = outcomes[0]
    skipped = ' # SKIP' in name
    name = name.split(' # SKIP',1)[0]
    require(name == selector and selector.strip(), 'selected Node test execution missing')
    counts = {}
    for field in ('tests','suites','pass','fail','cancelled','skipped','todo'):
        values = re.findall(r'^# '+field+r' (\d+)$',text,re.M)
        require(len(values) == 1, 'one Node framework summary required: '+field)
        counts[field] = int(values[0])
    outcome = 'skipped' if skipped else ('passed' if status == 'ok' else 'failed')
    expected = {'tests':1,'suites':0,'pass':int(outcome=='passed'),'fail':int(outcome=='failed'),
                'cancelled':0,'skipped':int(outcome=='skipped'),'todo':0}
    require(counts == expected and re.findall(r'^1\.\.(\d+)$',text,re.M) == ['1'], 'Node framework counts disagree')
    if assertion:
        require(outcome == 'failed' and re.search(r"^\s+code: ['\"]?ERR_ASSERTION['\"]?\s*$",text,re.M)
                and re.search(r"^\s+failureType: ['\"]?testCodeFailure['\"]?\s*$",text,re.M)
                and re.search(r"^\s+error: ['\"]?Missing expected rejection\.['\"]?\s*$",text,re.M),
                'loader canary requires actual missing-rejection assertion failure')
    return outcome


def loader_mutation(raw):
    needle = b' const declared=validateDeclarations(owned,manifest,functions);'
    require(raw.count(needle) == 1, 'loader canary source no longer matches; review new mutation')
    return raw.replace(needle,b' const declared={}; /* Registered canary: bypass declaration validation. */',1)


def require_node_environment():
    overrides = {'NODE_OPTIONS','NODE_PATH','NODE_V8_COVERAGE','LD_PRELOAD','LD_LIBRARY_PATH',
                 'CCC_OVERRIDE_OPTIONS','COMPILER_PATH','GCC_EXEC_PREFIX'}
    overrides.update(name for name in os.environ if name.startswith('CLANG_CONFIG_FILE'))
    require(not any(name in os.environ for name in overrides), 'Node/compiler environment override unsupported')


def resolve_wasm_linker(clang, store):
    # Match the production legacy fixture driver's target and link options.
    # -### prints effective commands without compiling or linking /dev/null.
    command = [clang,'-###','--target=wasm32-unknown-unknown','-mcpu=mvp','-O2',
               '--no-wasm-opt','-nostdlib','-Wno-override-module','-Wl,--no-entry',
               '-Wl,--allow-undefined','-Wl,--initial-memory=2097152',
               '-Wl,--max-memory=16777216','-Wl,--export-all',
               '-x','ir','/dev/null','-o','/dev/null']
    process = capture(command,store)
    _, text = _process_text(process,store)
    require(process['exit_code'] == 0, 'Wasm linker resolution failed')
    commands = [shlex.split(line) for line in text.splitlines() if line.lstrip().startswith('"')]
    linkers = [args[0] for args in commands if args and Path(args[0]).name == 'wasm-ld']
    require(len(linkers) == 1, 'one effective Wasm linker command required')
    selected = linkers[0] if Path(linkers[0]).is_absolute() else shutil.which(linkers[0])
    require(selected is not None and Path(selected).is_file(), 'selected Wasm linker unavailable')
    return str(Path(selected).absolute())


def lint_text(text):
    """Only obvious literal tautologies. Absence of findings is not nonvacuity proof."""
    patterns = [r'assert!\(\s*true\s*\)', r'assert_eq!\(\s*(\d+|true|false)\s*,\s*\1\s*\)', r'assertTrue\(True\)', r'assert\.equal\(\s*(true|false|\d+)\s*,\s*\1\s*\)']
    return [{'offset': match.start(), 'kind': 'obvious-literal-tautology'} for pattern in patterns for match in re.finditer(pattern, text)]


def _process_text(process, store):
    require(isinstance(process, dict) and set(process) == {'stdout', 'stderr', 'exit_code', 'termination'}, 'process fields')
    require(process['termination'] == 'exited' and type(process['exit_code']) is int, 'process did not exit normally')
    stderr = store.read(process['stderr'])
    try:
        stdout = store.read(process['stdout'])
        require(len(stdout)+len(stderr) <= MAX_BYTES, 'combined process output size limit')
        return stdout.decode('utf8'), stderr.decode('utf8')
    except UnicodeDecodeError as error:
        raise EvidenceError('raw output must be UTF-8') from error


def _claims(claims, store):
    require(isinstance(claims, list), 'claims must be an array')
    require(not claims, 'submitted argument/proof/security claims unsupported: no registered external checker or argument review adapter')


def validate_tool_version(name, raw):
    if name == 'node':
        require(re.fullmatch(rb'v(\d+)\.\d+\.\d+\s*',raw) is not None and int(raw[1:].split(b'.')[0]) >= 24, 'Node 24 or newer required')
    elif name == 'clang':
        require(raw.startswith(b'clang version '), 'tool version does not identify selected clang')
    elif name == 'wasm-ld':
        require(raw.startswith(b'LLD '), 'tool version does not identify selected Wasm linker')
    else:
        require(raw.startswith((name + ' ').encode()), 'tool version does not identify selected tool')


def discover_source_closure(root, tests):
    root = Path(root)
    paths = {str(path.relative_to(root)) for folder in ('src','runtime','tests','examples') for path in (root/folder).rglob('*') if path.is_file() and path.suffix in ('.rs','.kh','.khan','.c','.h')}
    # Literal include_bytes! runtime fixtures participate in the compiled tests.
    paths.update(str(path.relative_to(root)) for path in (root/'runtime').rglob('*.bin') if path.is_file())
    # Loader code and its exact protocol fixtures are inputs to browser claims.
    paths.update(str(path.relative_to(root)) for path in (root/'web').rglob('*') if path.is_file() and (path.suffix in ('.mjs','.kh','.json','.bin','.wasm') or path.name.endswith('.kh.in')))
    paths.update(str(path.relative_to(root)) for path in (root/'tools').glob('*.py'))
    paths.update(str(path.relative_to(root)) for path in (root/'tools').glob('*.json'))
    paths.update(str(path.relative_to(root)) for path in (root/'ci').rglob('*') if path.is_file())
    paths.update(str(path.relative_to(root)) for path in (root/'editors').rglob('*')
                 if path.is_file() and path.suffix in ('.vim', '.el', '.py', '.json', '.md')
                 and '__pycache__' not in path.parts)
    paths.update(str(path.relative_to(root)) for path in (root/'evidence').rglob('*.json')
                 if path.is_file() and not {'target', '__pycache__'}.intersection(path.parts))
    # Conformance corpora are pinned inputs of the browser evidence matrix.
    paths.update(str(path.relative_to(root)) for path in (root/'conformance').glob('*.json') if path.is_file())
    # The optional VM's verifier, generated contract and host code contribute to
    # current execution evidence. Build products are not source inputs.
    for folder in ('vm/src', 'vm/tests', 'vm/schema', 'vm/generated', 'vm/web', 'vm/scripts', 'vm/examples'):
        paths.update(str(path.relative_to(root)) for path in (root/folder).rglob('*')
                     if path.is_file() and '__pycache__' not in path.parts
                     and path.suffix in ('.rs', '.py', '.mjs', '.json', '.kh', '.html', '.bin', '.wgsl'))
    paths.update(str(path.relative_to(root)) for path in (root/'vm').glob('*')
                 if path.is_file() and path.suffix in ('.py', '.toml', '.lock'))
    # Separate source-compiler and native embedding producers are source inputs,
    # never their generated target/build trees or a temporary installed engine.
    for folder in ('browser-compiler/src', 'browser-compiler/tests'):
        paths.update(str(path.relative_to(root)) for path in (root/folder).rglob('*.rs')
                     if path.is_file())
    paths.update(str(path.relative_to(root)) for path in (root/'browser-compiler').glob('*')
                 if path.is_file() and path.suffix in ('.py', '.toml', '.lock'))
    paths.update(str(path.relative_to(root)) for path in (root/'quickjs').glob('*')
                 if path.is_file() and (path.suffix in ('.py','.json','.c','.h','.js','.kh','.xz')
                                       or path.name == 'LICENSE.quickjs'))
    # Bootstrap alternatives are separate producers, not copies of target trees.
    for folder in ('bootstrap', 'bootstrap/cpp', 'bootstrap/rust-capi'):
        paths.update(str(path.relative_to(root)) for path in (root/folder).glob('*')
                     if path.is_file() and path.suffix in ('.py','.json','.c','.cpp','.h','.rs','.toml','.lock'))
    paths.update(str(path.relative_to(root)) for path in (root/'bootstrap/rust-capi/src').rglob('*')
                 if path.is_file() and path.suffix in ('.rs','.cpp','.h'))
    paths.update(str(path.relative_to(root)) for path in (root/'dependencies').glob('*.json')
                 if path.is_file())
    # Mechanized ownership evidence depends on exact proof and checker pin inputs.
    paths.update(str(path.relative_to(root)) for path in (root/'proofs').glob('*')
                 if path.is_file() and path.suffix in ('.lean', '.json'))
    if (root/'hip-abi-inputs.json').is_file():
        paths.add('hip-abi-inputs.json')
    paths.update({'Cargo.toml','Cargo.lock','rust-toolchain.toml','evidence/registry.json','evidence/criteria-v1.json'})
    paths.update(item['source'] for item in tests)
    return sorted(paths)


def validate_toolchain_contract(root, contract):
    require(isinstance(contract,dict) and set(contract)=={'path','version','sha256'}, 'closed reviewed toolchain contract required')
    require(contract['path']=='rust-toolchain.toml' and isinstance(contract['version'],str) and re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+',contract['version']), 'exact root toolchain path/version required')
    require(isinstance(contract['sha256'],str) and re.fullmatch(r'[0-9a-f]{64}',contract['sha256']), 'reviewed toolchain digest required')
    path=Path(root).resolve()/contract['path']
    raw=read_bounded(path)
    require(digest(raw)==contract['sha256'], 'reviewed toolchain bytes changed')
    try: actual=tomllib.loads(raw.decode('utf8'))
    except (ValueError,UnicodeDecodeError) as error: raise EvidenceError('invalid reviewed toolchain TOML') from error
    require(actual=={'toolchain':{'channel':contract['version'],'profile':'minimal','components':['rustfmt','clippy']}}, 'reviewed toolchain version/configuration mismatch')
    return path


def require_unconfigured_environment(root, allowed_toolchain_contract=None):
    overrides = {'RUSTC','RUSTC_WRAPPER','RUSTC_WORKSPACE_WRAPPER','RUSTC_BOOTSTRAP','RUSTFLAGS','CARGO_ENCODED_RUSTFLAGS','RUSTUP_TOOLCHAIN','RUSTDOC','RUSTDOCFLAGS','CARGO_TARGET_DIR'}
    overrides.update(name for name in os.environ if name.startswith(('CARGO_BUILD_', 'CARGO_TARGET_')))
    require(not any(name in os.environ for name in overrides), 'Rust/Cargo environment override unsupported')
    directories = {Path.cwd(),Path(root).resolve()}
    for path in list(directories):directories.update(path.parents)
    configs = [directory/'.cargo'/name for directory in directories for name in ('config','config.toml')]
    home = Path(os.environ.get('CARGO_HOME',str(Path.home()/'.cargo')))
    configs.extend(home/name for name in ('config','config.toml'))
    require(not any(path.exists() for path in configs), 'Cargo configuration unsupported by this evidence profile')
    allowed=validate_toolchain_contract(root,allowed_toolchain_contract) if allowed_toolchain_contract is not None else None
    for directory in directories:
        for name in ('rust-toolchain','rust-toolchain.toml'):
            path=directory/name
            if path.exists() or path.is_symlink():
                require(allowed is not None and path==allowed and not path.is_symlink(), 'Rust toolchain override configuration unsupported')


def validate_command(command, item, cargo, role, source_root=None):
    require(isinstance(command,list) and len(command) == 12, 'exact Cargo command shape required')
    require(isinstance(command[5],str) and Path(command[5]).is_absolute() and Path(command[5]).name == 'Cargo.toml', 'absolute manifest path required')
    expected = [cargo,'test','--offline','--locked','--manifest-path',command[5],'--test',item['test_target'],item['selector'],'--','--exact',role]
    # The complete ordered argv, including its one manifest path, is fixed.
    require(command == expected, 'command does not bind pinned tool/target/role')
    require(source_root is None or command[5] == str(Path(source_root)/'Cargo.toml'), 'command manifest does not match source root')


def file_identity(path):
    sha = hashlib.sha256()
    size = 0
    with Path(path).open('rb') as stream:
        for chunk in iter(lambda: stream.read(1_048_576), b''):
            sha.update(chunk); size += len(chunk)
    return {'path':str(Path(path).resolve()), 'sha256':sha.hexdigest(), 'size_bytes':size}


def node_tool_identity(path):
    identity = file_identity(path)
    identity['invocation_path'] = str(Path(path).absolute())
    return identity


def production_inputs(record, suite, entries, store, registry):
    inputs = {item['source']:item['artifact'] for item in record['inputs']}
    require(len(inputs) == len(record['inputs']), 'duplicate source input')
    required = set(registry['source_closure'])
    required.update('test-binary:' + test_id for test_id in suite['test_ids'])
    require(required == set(inputs), 'source closure requires pinned inputs and tools, without omissions or additions')
    require(inputs['evidence/registry.json']['sha256'] == record['registry_sha256'], 'pinned registry bytes mismatch')
    require(inputs['evidence/criteria-v1.json']['sha256'] == registry['criterion_contract']['sha256'], 'pinned criterion contract bytes mismatch')
    require(inputs['rust-toolchain.toml']['sha256'] == registry['toolchain_contract']['sha256'], 'pinned reviewed toolchain bytes mismatch')
    if suite['runner'] == 'node-exact':
        tools = record['environment']['toolchain']
        require(sorted(t['name'] for t in tools) == ['clang','khan','node','wasm-ld'], 'actual Node/compiler/linker identities required')
        identities = {}
        for tool in tools:
            validate_tool_version(tool['name'],store.read(tool['version']))
            identity = json.loads(store.read(tool['executable']))
            require(set(identity) == {'path','invocation_path','sha256','size_bytes'}
                    and identity['invocation_path'] == tool['path']
                    and all(Path(identity[key]).is_absolute() for key in ('path','invocation_path'))
                    and re.fullmatch('[0-9a-f]{64}',identity['sha256'])
                    and type(identity['size_bytes']) is int and identity['size_bytes'] > 0, 'tool identity fields')
            identities[tool['name']] = identity
        require(identities['khan']['path'] == str(Path(record['environment']['source_root'])/suite['generator']), 'fixture generator path mismatch')
        for test_id in suite['test_ids']:
            require(json.loads(store.read(inputs['test-binary:'+test_id])) == identities['khan'], 'fixture compiler identity mismatch')
        for source in suite['modules']+suite['fixtures']:
            require(source in inputs, 'Node module/fixture source missing')
        for result in record['results']:
            require(len(result['commands']) == 2, 'selection probe and execution commands required')
            for command in result['commands']:
                validate_node_command(command,entries[result['id']],identities['node']['invocation_path'],record['environment']['source_root'])
        return inputs
    tools = record['environment']['toolchain']
    require(sorted(t['name'] for t in tools) == ['cargo','rustc'], 'actual cargo and rustc identities required')
    for tool in tools:
        version=store.read(tool['version'])
        validate_tool_version(tool['name'], version)
        require(version.startswith((tool['name']+' '+registry['toolchain_contract']['version']+' ').encode()), 'executed tool version differs from reviewed toolchain')
        identity = json.loads(store.read(tool['executable']))
        require(set(identity) == {'path','sha256','size_bytes'} and identity['path'] == tool['path'], 'tool identity fields')
        require(re.fullmatch('[0-9a-f]{64}',identity['sha256']) and type(identity['size_bytes']) is int and identity['size_bytes'] > 0, 'tool binary digest/size')
    for test_id in suite['test_ids']:
        identity = json.loads(store.read(inputs['test-binary:' + test_id]))
        require(set(identity) == {'path','sha256','size_bytes'} and re.fullmatch('[0-9a-f]{64}',identity['sha256']) and type(identity['size_bytes']) is int and identity['size_bytes'] > 0, 'test executable identity required')
    cargo = next(t['path'] for t in tools if t['name'] == 'cargo')
    for result in record['results']:
        require(len(result['commands']) == 2, 'discovery and execution commands required')
        validate_command(result['commands'][0],entries[result['id']],cargo,'--list',record['environment']['source_root'])
        validate_command(result['commands'][1],entries[result['id']],cargo,'--nocapture',record['environment']['source_root'])
        require(result['commands'][0][5] == result['commands'][1][5], 'discovery/execution manifest changed')
    return inputs


def admit(record, registry, raw_root, *, require_canaries=True, required_environment=None):
    """Return a local contribution only; normalize malformed contracts to rejection."""
    try:
        return _admit(record,registry,raw_root,require_canaries=require_canaries,required_environment=required_environment)
    except EvidenceError:
        raise
    except (KeyError,TypeError,AttributeError,IndexError,OSError,ValueError) as error:
        raise EvidenceError(f'malformed evidence contract: {error}') from error


def _admit(record, registry, raw_root, *, require_canaries=True, required_environment=None):
    no_boolean_verified(record)
    fields = {'schema_version','kind','run_id','registry_sha256','suite_id','environment','evidence_class','claim_class','security_statement_class','selected_test_ids','results','counts','inputs','canaries','claims','publication_authorized'}
    require(set(record) == fields, 'run record fields')
    require(record['schema_version'] == 1 and record['kind'] == 'khan-evidence-run', 'run schema')
    require(isinstance(record['run_id'], str) and 0 < len(record['run_id']) <= 200, 'run ID')
    require(record['registry_sha256'] == registry['_sha256'], 'registry digest mismatch')
    suite = next((s for s in registry['suites'] if s['id'] == record['suite_id']), None)
    require(suite is not None, 'unknown suite')
    environment = record['environment']
    require(set(environment) == {'class','profile_id','os','arch','toolchain','browser','adapter','source_root','working_directory'}, 'environment fields')
    require(all(isinstance(environment[k],str) and Path(environment[k]).is_absolute() for k in ('source_root','working_directory')), 'absolute source root and working directory required')
    require(environment['class'] == suite['environment_class'], 'environment class cannot be substituted')
    require(required_environment is None or environment['class'] == required_environment, 'required environment unavailable')
    require(all(isinstance(environment[k], str) and environment[k] for k in ('profile_id','os','arch')), 'environment identity required')
    require(environment['browser'] is None and environment['adapter'] is None, 'host-native evidence cannot claim browser/adapter')
    require(record['evidence_class'] == suite['evidence_class'], 'evidence class substitution')
    require(record['claim_class'] == 'tested' and record['security_statement_class'] == 'executed-negative-test', 'run claim class')
    require(record['publication_authorized'] is False, 'local-only evidence')
    require(record['selected_test_ids'] == suite['test_ids'], 'frozen denominator mismatch')
    require(isinstance(record['results'], list) and [r['id'] for r in record['results']] == suite['test_ids'], 'missing/duplicate test execution')
    store = BlobStore(raw_root)
    for ref in record['inputs']:
        require(set(ref) == {'source', 'artifact'}, 'input fields')
        store.read(ref['artifact'])
    for tool in environment['toolchain']:
        require(set(tool) == {'name','path','executable','version'}, 'toolchain fields')
        store.read(tool['executable']); store.read(tool['version'])
    entries = {t['id']: t for t in registry['tests']}
    counts = dict.fromkeys(('discovered','executed','passed','failed','skipped','vacuous'), 0)
    for result in record['results']:
        require(set(result) == {'id','outcome','discovered','discovery','execution','vacuity','commands'}, 'test result fields')
        require(result['discovered'] is True, 'required test not discovered')
        item = entries[result['id']]
        discovery, _ = _process_text(result['discovery'], store)
        require(result['discovery']['exit_code'] == 0, 'test discovery process failed')
        text, _ = _process_text(result['execution'], store)
        if suite['runner'] == 'node-exact':
            require(parse_node_execution(discovery,item['selector']) == 'passed', 'Node selection probe did not execute selected test')
            actual = parse_node_execution(text,item['selector'])
            failed_exit = 1
        else:
            require(re.findall(r'^(.+): test$', discovery, re.M) == [item['selector']], 'exact test discovery required')
            actual = parse_rust_execution(text,item['selector'])
            failed_exit = 101
        require(actual == result['outcome'], 'claimed outcome disagrees with raw execution')
        require(result['execution']['exit_code'] == (failed_exit if actual == 'failed' else 0), 'exit status disagrees with runner outcome')
        require(result['vacuity'] == 'manual-partial-review', 'vacuity review absent')
        require(isinstance(result['commands'], list) and result['commands'], 'exact command required')
        for command in result['commands']:
            if suite['runner'] == 'node-exact':
                require(isinstance(command,list) and all(isinstance(arg,str) for arg in command), 'command selector mismatch')
                validate_node_command(command,item,command[0],environment['source_root'])
            else:
                require(isinstance(command, list) and all(isinstance(arg,str) for arg in command) and item['selector'] in command and '--exact' in command, 'command selector mismatch')
        counts['discovered'] += 1
        counts['skipped' if actual == 'skipped' else 'executed'] += 1
        if actual != 'skipped': counts[actual] += 1
    require(set(record['counts']) == set(counts) and all(type(v) is int and v >= 0 for v in record['counts'].values()), 'integer counts required')
    require(record['counts'] == counts, 'run counts mismatch')
    require(counts['executed'] > 0 and not (counts['skipped'] or counts['vacuous'] or counts['failed']), 'required suite unsupported: zero/skipped/vacuous/failed')
    _claims(record['claims'], store)
    if require_canaries:
        inputs = production_inputs(record, suite, entries, store, registry)
        canaries = record['canaries']
        require(len(canaries) == 2, 'record and implementation canaries required')
        require(set(canaries[0]) == {'kind','seed','results'}, 'record canary fields')
        require(canaries[0]['kind'] == 'record-mutations' and canaries[0]['seed'] == 29, 'record mutation canary')
        expected = record_canaries(record, registry, raw_root, seed=29)
        require(canaries[0]['results'] == expected and all(c['outcome'] == 'killed' for c in expected), 'record canary survived or mismatch')
        mutant = canaries[1]
        require(set(mutant) == {'kind','seed','original','mutant','command','execution','source_root'}, 'implementation canary fields')
        require(mutant['kind'] == suite['canary'] and mutant['seed'] == 29, 'implementation canary identity')
        original, changed = store.read(mutant['original']), store.read(mutant['mutant'])
        canary_source = 'web/wasm-runtime.mjs' if suite['runner'] == 'node-exact' else 'src/lib.rs'
        require(mutant['original'] == inputs[canary_source], 'canary original does not match source input')
        mutation = loader_mutation if suite['runner'] == 'node-exact' else compiler_mutation
        require(original != changed and changed == mutation(original), 'source mutation does not match registered canary')
        raw, _ = _process_text(mutant['execution'], store)
        first = entries[suite['test_ids'][0]]
        require(isinstance(mutant['source_root'],str) and Path(mutant['source_root']).is_absolute() and mutant['source_root'] != environment['source_root'], 'canary requires distinct copied source root')
        if suite['runner'] == 'node-exact':
            node = next(t['path'] for t in environment['toolchain'] if t['name'] == 'node')
            validate_node_command(mutant['command'],first,node,mutant['source_root'])
            require(parse_node_execution(raw,first['selector'],assertion=True) == 'failed' and mutant['execution']['exit_code'] == 1, 'implementation canary survived or failed to execute')
        else:
            cargo = next(t['path'] for t in environment['toolchain'] if t['name'] == 'cargo')
            validate_command(mutant['command'],first,cargo,'--nocapture',mutant['source_root'])
            require(parse_rust_execution(raw, first['selector']) == 'failed' and mutant['execution']['exit_code'] == 101, 'implementation canary survived or failed to execute')
    contributing = {entries[result['id']]['criterion_id'] for result in record['results'] if result['outcome'] == 'passed'}
    verdict = {
        'admission': 'accepted-local-evidence' if require_canaries else 'validated-control-record',
        'criterion_state': 'not-qualified',
        'profile_state': 'experimental',
        'counts': counts,
        'method_review': 'manual-partial-review',
        'registry_unmapped_criteria': [c['id'] for c in registry['criteria'] if not c['test_ids']],
        'run_uncovered_criteria': [c['id'] for c in registry['criteria'] if c['id'] not in contributing],
        'contributing_criteria': [c['id'] for c in registry['criteria'] if c['id'] in contributing],
        'limitations': [
            'Structural/digest validation is not authentication of the runner or host.',
            'This partial registry and bounded lint do not prove every test nonvacuous.',
            'No task, hardware profile, browser criterion or full acceptance criterion is marked verified.',
        ],
    }
    if suite['runner'] == 'node-exact':
        verdict['selection_probe_counts'] = {'executed':len(record['results']),'passed':len(record['results'])}
        verdict['limitations'].append('Selection probe executes the same named test again; contribution counts include only final execution.')
        verdict['limitations'].append('The unchanged test deletes generated Wasm fixtures; retained source/generator/tool identities are not a hermetic artifact proof.')
    return verdict


def record_canaries(record, registry, raw_root, *, seed):
    admit(record, registry, raw_root, require_canaries=False)
    mutations = [('count-lie', lambda r:r['counts'].update(passed=999)), ('boolean-verified', lambda r:r.update(verified=True)), ('hardware-substitution', lambda r:r['environment'].update(**{'class':'real-browser-hw'})), ('missing-execution', lambda r:r.update(results=[])), ('zero-denominator', lambda r:r.update(selected_test_ids=[])), ('model-substitution', lambda r:r.update(evidence_class='E-model')), ('proof-without-checker', lambda r:r['claims'].append({'kind':'theorem','claim_class':'proved'}))]
    random.Random(seed).shuffle(mutations)
    results = []
    for name, mutate in mutations:
        altered = copy.deepcopy(record); mutate(altered)
        try:
            admit(altered, registry, raw_root, require_canaries=False)
            outcome = 'survived'
        except EvidenceError:
            outcome = 'killed'
        results.append({'id':name,'outcome':outcome})
    return results


def compiler_mutation(raw):
    needle = b'compile_with_limits(source, &Limits::default())'
    require(raw.count(needle) == 1, 'compiler canary source no longer matches; review new mutation')
    return raw.replace(needle, b'compile_with_limits("fn main() {}", &Limits::default())', 1)


def capture(command, store, env=None):
    result = run_process(command, timeout=60, output_limit=MAX_BYTES, env=env)
    return {'stdout':store.put(result['stdout'].encode()),'stderr':store.put(result['stderr'].encode()),'exit_code':result['returncode'],'termination':result['termination']}


def node_child_environment(compiler):
    # The Node suite resolves its fixture compiler from KHAN_WASM_TEST_CLI (web/test/support.mjs); without it the unchanged
    # test would run `cargo build` in a closure copy that has no manifest. The pinned generator is the only compiler it may use.
    environment = dict(os.environ)
    environment['KHAN_WASM_TEST_CLI'] = str(compiler)
    return environment


def node_suite_run(registry, root, suite_id, destination):
    root = Path(root).resolve()
    destination = Path(destination)
    require(not destination.exists(), 'run destination must be new')
    destination.mkdir(parents=True)
    store = BlobStore(destination)
    suite = next(s for s in registry['suites'] if s['id'] == suite_id)
    require(suite == node_suite(), 'Node suite contract changed')
    entries = {t['id']:t for t in registry['tests']}
    item = entries[suite['test_ids'][0]]
    record = {'schema_version':1,'kind':'khan-evidence-run','run_id':datetime.now(timezone.utc).isoformat(),
              'registry_sha256':registry['_sha256'],'suite_id':suite_id,
              'environment':{'class':'host-native','profile_id':'local-posix-node-exact-v1',
                             'os':platform.platform(),'arch':platform.machine(),'toolchain':[],
                             'browser':None,'adapter':None,'source_root':str(root),'working_directory':str(Path.cwd())},
              'evidence_class':'E-exec','claim_class':'tested','security_statement_class':'executed-negative-test',
              'selected_test_ids':list(suite['test_ids']),'results':[],
              'counts':dict.fromkeys(('discovered','executed','passed','failed','skipped','vacuous'),0),
              'inputs':[],'canaries':[],'claims':[],'publication_authorized':False}
    try:
        require_node_environment()
        before = {}
        for relative in registry['source_closure']:
            raw = read_bounded(source_path(root,relative))
            before[relative] = digest(raw)
            record['inputs'].append({'source':relative,'artifact':store.put(raw)})
        selected = {name:shutil.which(name) for name in ('node','clang')}
        require(all(selected.values()), 'Node or clang unavailable')
        selected['khan'] = str(root/suite['generator'])
        require(Path(selected['khan']).is_file() and not Path(selected['khan']).is_symlink(), 'actual fixture compiler unavailable')
        selected['wasm-ld'] = resolve_wasm_linker(selected['clang'],store)
        tool_before = {}
        for name,path in selected.items():
            path = str(Path(path).absolute())
            identity = node_tool_identity(path)
            tool_before[name] = identity
            version = capture([path,'--version'],store)
            require(version['termination'] == 'exited' and version['exit_code'] == 0, 'tool version failed')
            validate_tool_version(name,store.read(version['stdout']))
            record['environment']['toolchain'].append({'name':name,'path':path,
                                                        'executable':store.put(canonical(identity)),'version':version['stdout']})
        # The unchanged test creates/deletes its Wasm fixture. Pin its actual
        # generator, embedded fixture source and all modules before either run.
        record['inputs'].append({'source':'test-binary:'+item['id'],
                                 'artifact':store.put(canonical(tool_before['khan']))})
        command = node_command(tool_before['node']['invocation_path'],item,root)
        child_environment = node_child_environment(tool_before['khan']['path'])
        discovery = capture(command,store,child_environment)  # Executing selection probe, not --list.
        execution = capture(command,store,child_environment)
        discovered = False
        try:
            discovered = parse_node_execution(store.read(discovery['stdout']).decode(),item['selector']) == 'passed'
            outcome = parse_node_execution(store.read(execution['stdout']).decode(),item['selector'])
        except EvidenceError:
            outcome = 'not-executed'
        record['results'].append({'id':item['id'],'outcome':outcome,'discovered':discovered,
                                  'discovery':discovery,'execution':execution,'vacuity':'manual-partial-review',
                                  'commands':[command,list(command)]})
        record['counts']['discovered'] = int(discovered)
        if outcome in ('passed','failed'):
            record['counts']['executed'] = 1
            record['counts'][outcome] = 1
        elif outcome == 'skipped':
            record['counts']['skipped'] = 1
        admit(record,registry,destination,require_canaries=False)
        record['canaries'].append({'kind':'record-mutations','seed':29,
                                  'results':record_canaries(record,registry,destination,seed=29)})
        with tempfile.TemporaryDirectory(prefix='khan-loader-canary-') as temp:
            copied = Path(temp)
            # Copy pinned bytes, not a second unobserved read of mutable sources.
            inputs = {ref['source']:ref['artifact'] for ref in record['inputs']}
            for relative in registry['source_closure']:
                if relative.startswith('web/'):
                    target = copied/relative
                    target.parent.mkdir(parents=True,exist_ok=True)
                    target.write_bytes(store.read(inputs[relative]))
            compiler = copied/suite['generator']
            compiler.parent.mkdir(parents=True)
            shutil.copyfile(tool_before['khan']['path'],compiler)
            compiler.chmod(0o700)
            copied_identity = file_identity(compiler)
            require(all(copied_identity[key] == tool_before['khan'][key] for key in ('sha256','size_bytes')), 'copied fixture compiler changed')
            original = store.read(inputs['web/wasm-runtime.mjs'])
            mutant = loader_mutation(original)
            (copied/'web/wasm-runtime.mjs').write_bytes(mutant)
            canary_command = node_command(tool_before['node']['invocation_path'],item,copied)
            result = capture(canary_command,store,node_child_environment(compiler))
            record['canaries'].append({'kind':suite['canary'],'seed':29,'original':store.put(original),
                                      'mutant':store.put(mutant),'command':canary_command,
                                      'execution':result,'source_root':str(copied)})
        require_node_environment()
        require(all(digest(read_bounded(source_path(root,relative))) == sha for relative,sha in before.items()), 'source changed during evidence run')
        require(all(node_tool_identity(identity['invocation_path']) == identity for identity in tool_before.values()), 'tool binary changed during evidence run')
        require(all(str(Path(shutil.which(name) or '').absolute()) == tool_before[name]['invocation_path'] for name in ('node','clang')), 'tool resolution changed during evidence run')
        require(resolve_wasm_linker(selected['clang'],store) == tool_before['wasm-ld']['invocation_path'],
                'Wasm linker executable resolution changed during evidence run')
        for tool in record['environment']['toolchain']:
            current = capture([tool['path'],'--version'],store)
            require(current['termination'] == 'exited' and current['exit_code'] == 0
                    and current['stdout'] == tool['version'], 'tool version changed during evidence run')
        verdict = admit(record,registry,destination)
    except EvidenceError as error:
        verdict = {'admission':'rejected','profile_state':'unsupported','criterion_state':'not-qualified','reason':str(error)}
    (destination/'run.json').write_text(json.dumps(record,indent=2)+'\n')
    (destination/'admission.json').write_text(json.dumps(verdict,indent=2)+'\n')
    return verdict


def suite_run(registry, root, suite_id, destination):
    if next((s for s in registry['suites'] if s['id'] == suite_id),{}).get('runner') == 'node-exact':
        return node_suite_run(registry,root,suite_id,destination)
    destination = Path(destination)
    require(not destination.exists(), 'run destination must be new')
    destination.mkdir(parents=True)
    require_unconfigured_environment(root,allowed_toolchain_contract=registry['toolchain_contract'])
    store = BlobStore(destination)
    suite = next((s for s in registry['suites'] if s['id'] == suite_id), None)
    require(suite is not None, 'unknown suite')
    entries = {t['id']:t for t in registry['tests']}
    record = {'schema_version':1,'kind':'khan-evidence-run','run_id':datetime.now(timezone.utc).isoformat(),'registry_sha256':registry['_sha256'],'suite_id':suite_id,'environment':{'class':'host-native','profile_id':'local-posix-rust-exact-v1','os':platform.platform(),'arch':platform.machine(),'toolchain':[],'browser':None,'adapter':None,'source_root':str(Path(root).resolve()),'working_directory':str(Path.cwd())},'evidence_class':'E-exec','claim_class':'tested','security_statement_class':'executed-negative-test','selected_test_ids':suite['test_ids'],'results':[],'counts':dict.fromkeys(('discovered','executed','passed','failed','skipped','vacuous'),0),'inputs':[],'canaries':[],'claims':[],'publication_authorized':False}
    # Source bytes are retained, including the actual entry point and test code.
    paths = [source_path(root,relative) for relative in registry['source_closure']]
    before = {}
    for path in paths:
        raw = read_bounded(path); before[str(path)] = digest(raw)
        record['inputs'].append({'source':str(path.relative_to(root)),'artifact':store.put(raw)})
    cargo = shutil.which('cargo'); require(cargo is not None, 'cargo unavailable')
    tool_before = {}
    for name in ('cargo','rustc'):
        shim = shutil.which(name); require(shim is not None, f'{name} unavailable')
        path = Path(shim).resolve()
        if path.name == 'rustup':
            lookup = capture([str(path),'which',name],store)
            require(lookup['exit_code'] == 0, 'rustup tool resolution failed')
            path = Path(store.read(lookup['stdout']).decode().strip()).resolve()
        version = capture([str(path),'--version'], store)
        require(version['exit_code'] == 0, 'tool version failed')
        validate_tool_version(name,store.read(version['stdout']))
        require(store.read(version['stdout']).startswith((name+' '+registry['toolchain_contract']['version']+' ').encode()), 'selected executable differs from reviewed toolchain version')
        # Large executables are represented by streamed digest/size manifests.
        identity = canonical(file_identity(path))
        tool_before[str(path)] = identity
        if name == 'cargo':cargo = str(path)
        record['environment']['toolchain'].append({'name':name,'path':str(path),'executable':store.put(identity),'version':version['stdout']})
    for test_id in suite['test_ids']:
        item = entries[test_id]
        command = [cargo,'test','--offline','--locked','--manifest-path',str(Path(root,'Cargo.toml')),'--test',item['test_target'],item['selector'],'--','--exact']
        discovery = capture(command + ['--list'], store)
        execution = capture(command + ['--nocapture'], store)
        binaries = re.findall(r'Running tests/[^\n]+ \(([^\n]+)\)', store.read(execution['stderr']).decode())
        if len(binaries) == 1 and Path(binaries[0]).is_file():
            record['inputs'].append({'source':'test-binary:' + test_id,'artifact':store.put(canonical(file_identity(binaries[0])))})
        discovered = f"{item['selector']}: test" in store.read(discovery['stdout']).decode()
        try: outcome = parse_rust_execution(store.read(execution['stdout']).decode(),item['selector'])
        except EvidenceError: outcome = 'not-executed'
        record['results'].append({'id':test_id,'outcome':outcome,'discovered':discovered,'discovery':discovery,'execution':execution,'vacuity':'manual-partial-review','commands':[command+['--list'],command+['--nocapture']]})
        record['counts']['discovered'] += int(discovered)
        if outcome in ('passed','failed'):
            record['counts']['executed'] += 1; record['counts'][outcome] += 1
        elif outcome == 'skipped': record['counts']['skipped'] += 1
    try:
        admit(record, registry, destination, require_canaries=False)
        record['canaries'].append({'kind':'record-mutations','seed':29,'results':record_canaries(record,registry,destination,seed=29)})
        with tempfile.TemporaryDirectory(prefix='khan-compiler-canary-') as temp:
            copied = Path(temp)
            for folder in ('src','runtime','tests','examples'):
                shutil.copytree(Path(root,folder),copied/folder)
            for name in ('Cargo.toml','Cargo.lock','rust-toolchain.toml'):
                shutil.copyfile(Path(root,name),copied/name)
            for name in ('doctor.mjs','doctor-browser.mjs','shaders/collective-u32-w64.mjs','shaders/collective-dag-u32-w64.mjs','shaders/transpose-f32-w8.mjs'):
                target = copied/'web'/name
                target.parent.mkdir(parents=True,exist_ok=True)
                shutil.copyfile(Path(root,'web',name),target)
            path = copied/'src/lib.rs'; original = path.read_bytes(); mutant = compiler_mutation(original); path.write_bytes(mutant)
            first = entries[suite['test_ids'][0]]
            command = [cargo,'test','--offline','--locked','--manifest-path',str(copied/'Cargo.toml'),'--test',first['test_target'],first['selector'],'--','--exact','--nocapture']
            result = capture(command,store)
            record['canaries'].append({'kind':suite['canary'],'seed':29,'original':store.put(original),'mutant':store.put(mutant),'command':command,'execution':result,'source_root':str(copied)})
        require(all(digest(read_bounded(p)) == sha for p,sha in before.items()), 'source changed during evidence run')
        require_unconfigured_environment(root,allowed_toolchain_contract=registry['toolchain_contract'])
        require(all(canonical(file_identity(path)) == identity for path,identity in tool_before.items()), 'tool binary changed during evidence run')
        for tool in record['environment']['toolchain']:
            current = capture([tool['path'],'--version'],store)
            require(current['exit_code'] == 0 and current['termination'] == 'exited' and current['stdout'] == tool['version'], 'tool version changed during evidence run')
        for pinned in record['inputs']:
            if pinned['source'].startswith('test-binary:'):
                identity = json.loads(store.read(pinned['artifact']))
                require(file_identity(identity['path']) == identity, 'test binary changed during evidence run')
        verdict = admit(record,registry,destination)
    except EvidenceError as error:
        verdict = {'admission':'rejected','profile_state':'unsupported','criterion_state':'not-qualified','reason':str(error)}
    (destination/'run.json').write_text(json.dumps(record,indent=2)+'\n')
    (destination/'admission.json').write_text(json.dumps(verdict,indent=2)+'\n')
    return verdict


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root',type=Path,default=Path(__file__).resolve().parents[1])
    parser.add_argument('--registry',type=Path)
    parser.add_argument('--design-root',type=Path,help='optional live canonical design document root; standalone runs use pinned criterion snapshot')
    sub = parser.add_subparsers(dest='command',required=True)
    validate = sub.add_parser('validate-registry'); validate.add_argument('--previous',type=Path)
    run = sub.add_parser('run-suite'); run.add_argument('suite'); run.add_argument('--out',type=Path,required=True)
    sub.add_parser('refresh-browser',help='reviewed regeneration of the browser evidence matrix, registry test rows, pins and source inventory')
    sub.add_parser('run-adversarial',help='execute the adversarial families and their canaries, retain raw output, refresh registry rows and pins')
    sub.add_parser('admit-adversarial',help='re-derive the admission verdict of the retained adversarial runs')
    browser = sub.add_parser('admit-browser',help='local admission verdict over the checked-in browser evidence matrix'); browser.add_argument('--criterion'); browser.add_argument('--required-environment',choices=sorted(ENVIRONMENTS))
    admission = sub.add_parser('admit'); admission.add_argument('record',type=Path); admission.add_argument('--raw-root',type=Path,required=True); admission.add_argument('--criterion'); admission.add_argument('--required-environment',choices=sorted(ENVIRONMENTS))
    args = parser.parse_args()
    try:
        root = args.root.resolve()
        if args.command == 'refresh-browser':
            import browser_matrix
            print(json.dumps(browser_matrix.refresh_browser_evidence(root),indent=2)); return 0
        if args.command == 'run-adversarial':
            import adversarial
            adversarial.run_adversarial(root,root/adversarial.ADVERSARIAL_RUNS)
            print(json.dumps(adversarial.refresh_adversarial_registry(root),indent=2)); return 0
        registry = load_registry(args.registry or root/'evidence/registry.json',root,args.design_root)
        if args.command == 'validate-registry':
            if args.previous:validate_registry(registry,root,read_json(args.previous))
            result = {'registry':'valid','criteria':len(registry['criteria']),'tests':len(registry['tests']),'coverage':'partial-curated','qualification':'not-evaluated'}
        elif args.command == 'run-suite':result = suite_run(registry,root,args.suite,args.out)
        elif args.command == 'admit-browser':
            import browser_matrix
            result = browser_matrix.admit_browser_matrix(root,registry,required_environment=args.required_environment,criterion=args.criterion)
        elif args.command == 'admit-adversarial':
            import adversarial
            result = adversarial.validate_adversarial_evidence(root,registry)
        else:
            record = read_json(args.record)
            result = admit(record,registry,args.raw_root,required_environment=args.required_environment)
            if args.criterion:
                ids = {c['id'] for c in registry['criteria']};require(args.criterion in ids,'unknown criterion')
                included = [t['id'] for t in registry['tests'] if t['criterion_id'] == args.criterion and t['id'] in record['selected_test_ids']]
                require(included,'record has no executed test for requested criterion')
                result['criterion_id'] = args.criterion; result['contributing_test_ids'] = included
        print(json.dumps(result,indent=2)); return int(result.get('admission') == 'rejected')
    except (ValueError,OSError,KeyError,TypeError,AttributeError,IndexError) as error:
        print(json.dumps({'admission':'rejected','profile_state':'unsupported','criterion_state':'not-qualified','reason':str(error)})); return 1


if __name__ == '__main__':
    raise SystemExit(main())
