#!/usr/bin/env python3
"""Frozen production CLI conformance; local processes only, never qualification."""
from __future__ import annotations
import argparse
from collections import Counter
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from benchmark import sha256_file

ENVIRONMENTS = ('check', 'reference', 'native', 'wasm')
CODE = re.compile(r'\b(?:E\d{4}|DT\d{3}|EF\d{3}|TX\d{3}|NV\d{3}|[AROBKIGFSPMJQC]\d{3})\b')
MAX_SOURCE_BYTES = 1_048_576
MAX_CORPUS_BYTES = 8_388_608
VIEW_PROFILES = ('text-views-experiment-0', 'text-views-variants-experiment-0')
NATIVE_VIEW_CONTRACT = 'lexical-octets-native-v1'
WASM_VIEW_CONTRACT = 'lexical-octets-wasm-v1'
# These are native contract ceilings, not reference instruction budgets.
NATIVE_VIEW_CEILINGS = {
    'heap_bytes': ('--native-view-heap-bytes', 16_777_216),
    'owners': ('--native-view-owners', 4096),
    'controls': ('--native-view-controls', 1024),
    'work': ('--native-view-work', 262_144),
}
WASM_VIEW_CEILINGS = {
    'heap_bytes': ('--wasm-view-heap-bytes', 16_777_216),
    'owners': ('--wasm-view-owners', 4096),
    'controls': ('--wasm-view-controls', 1024),
    'work': ('--wasm-view-work', 262_144),
}
BRIDGE = """import {readFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
try {
 const {instantiatePackage}=await import(pathToFileURL(process.argv[2]).href);
 const manifest=JSON.parse(await readFile(process.argv[3],'utf8'));
 const bytes=await readFile(process.argv[4]);
 const runtime=await instantiatePackage(manifest,bytes,{output:text=>process.stdout.write(text)});
 runtime.call('main',[]);
} catch(error) {
 process.stderr.write(String(error.code??'HOST_ERROR')+': '+String(error.message)+'\\n');
 process.exitCode=1;
}
"""


def _kill_group(process: subprocess.Popen) -> None:
    try:
        if os.name == 'posix':
            os.killpg(process.pid, signal.SIGKILL)
        else:
            process.kill()
    except ProcessLookupError:
        pass


def run_process(command: list[str], *, timeout: float, output_limit: int, env: dict[str, str] | None = None) -> dict:
    """Capture bounded output and kill the process group on budget exhaustion."""
    if os.name != 'posix':
        raise ValueError('bounded pipe/process-group runner is currently qualified on POSIX only')
    if not 0 < timeout <= 60 or type(output_limit) is not int or not 1 <= output_limit <= 4_194_304:
        raise ValueError('invalid process time/output budget')
    start = time.monotonic()
    try:
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                   stderr=subprocess.PIPE, start_new_session=True, env=env)
    except OSError as error:
        return {'command': command, 'termination': 'process_error', 'returncode': None,
                'stdout': '', 'stderr': str(error), 'diagnostic_codes': [], 'elapsed_seconds': time.monotonic()-start}
    captured = {'stdout': bytearray(), 'stderr': bytearray()}
    termination = 'exited'
    with selectors.DefaultSelector() as selector:
        for name, pipe in [('stdout', process.stdout), ('stderr', process.stderr)]:
            os.set_blocking(pipe.fileno(), False)
            selector.register(pipe, selectors.EVENT_READ, name)
        try:
            while selector.get_map() or process.poll() is None:
                remaining = timeout - (time.monotonic() - start)
                if remaining <= 0:
                    termination = 'timeout'; _kill_group(process); break
                for key, _ in selector.select(min(remaining, .05)):
                    chunk = os.read(key.fileobj.fileno(), 4096)
                    if not chunk:
                        selector.unregister(key.fileobj); key.fileobj.close(); continue
                    available = output_limit - sum(map(len, captured.values()))
                    captured[key.data].extend(chunk[:available])
                    if len(chunk) > available:
                        termination = 'output_limit'; _kill_group(process); break
                if termination != 'exited':
                    break
            process.wait(timeout=2)
        finally:
            if process.poll() is None:
                _kill_group(process); process.wait(timeout=2)
            for pipe in [process.stdout, process.stderr]:
                if not pipe.closed: pipe.close()
    try:
        stdout = bytes(captured['stdout']).decode('utf8')
        stderr = bytes(captured['stderr']).decode('utf8')
    except UnicodeDecodeError:
        stdout = bytes(captured['stdout']).decode('utf8', errors='replace')
        stderr = bytes(captured['stderr']).decode('utf8', errors='replace')
        if termination == 'exited': termination = 'invalid_utf8'
    return {'command': command, 'termination': termination, 'returncode': process.returncode,
            'stdout': stdout, 'stderr': stderr, 'diagnostic_codes': list(dict.fromkeys(CODE.findall(stderr))),
            'stdout_sha256': hashlib.sha256(captured['stdout']).hexdigest(),
            'stderr_sha256': hashlib.sha256(captured['stderr']).hexdigest(),
            'captured_bytes': sum(map(len, captured.values())), 'elapsed_seconds': time.monotonic()-start}


def compare(observed: dict, expected: dict) -> dict:
    mismatches = []
    if observed['termination'] != 'exited': mismatches.append(observed['termination'])
    code = observed['returncode']
    if expected['exit'] == 'zero' and code != 0: mismatches.append('expected successful exit')
    if expected['exit'] == 'nonzero' and (code is None or code <= 0): mismatches.append('expected diagnostic exit, not success/signal')
    if observed['stdout'] != expected['stdout']: mismatches.append('stdout mismatch (including output before failure)')
    if observed['diagnostic_codes'] != expected['diagnostic_codes']: mismatches.append('diagnostic code sequence mismatch')
    if not expected['diagnostic_codes'] and observed['stderr']: mismatches.append('unexpected stderr')
    return {'status': 'failed' if mismatches else 'passed', 'mismatches': mismatches}


def classify(observed: dict, cell: dict) -> dict:
    compared = compare(observed, cell['expected'])
    if cell['support'] == 'pending':
        return {'status': 'pending_support', 'observed_outcome': compared['status'],
                'counts_as_pass': False, 'reason': cell['reason'], 'mismatches': compared['mismatches']}
    return {**compared, 'counts_as_pass': compared['status'] == 'passed'}


def _verify_oracle(case: dict) -> None:
    oracle = case.get('oracle')
    if not isinstance(oracle, dict) or not isinstance(oracle.get('kind'), str):
        raise ValueError('case requires an explicit independent oracle')
    if oracle['kind'] == 'signed-wrap':
        width = oracle['width']
        if width not in (32, 64): raise ValueError('unsupported wrap width')
        results = []
        for operation in oracle['operations']:
            if operation[0] == 'add': n = operation[1] + operation[2]
            elif operation[0] == 'subtract': n = operation[1] - operation[2]
            elif operation[0] == 'negate': n = -operation[1]
            else: raise ValueError('unknown oracle operation')
            results.append(str((n + (1 << (width-1))) % (1 << width) - (1 << (width-1))))
        if results != oracle['expected_lines']: raise ValueError('independent integer oracle mismatch')
        output = '\n'.join(results)+'\n'; codes = []
    elif oracle['kind'] == 'factorial':
        if type(oracle['n']) is not int or not 0 <= oracle['n'] <= 20: raise ValueError('factorial oracle limit')
        output = f"{math.factorial(oracle['n'])}\n"; codes = []
        if oracle['expected_stdout'] != output: raise ValueError('factorial oracle mismatch')
    elif oracle['kind'] == 'contract-table':
        if not isinstance(oracle.get('basis'), str) or not oracle['basis'].strip(): raise ValueError('missing independent contract rationale')
        output, codes = oracle['expected_stdout'], oracle['diagnostic_codes']
    elif oracle['kind'] == 'static-contract':
        if not isinstance(oracle.get('basis'), str) or not oracle['basis'].strip(): raise ValueError('missing static contract rationale')
        expected = case['environments']['check']['expected']
        if expected['exit'] != 'nonzero' or expected['stdout'] != '' or not oracle['diagnostic_codes'] or expected['diagnostic_codes'] != oracle['diagnostic_codes']:
            raise ValueError('static diagnostic oracle mismatch')
        return
    elif oracle['kind'] == 'environment-contract-table':
        if not isinstance(oracle.get('basis'), str) or not oracle['basis'].strip():
            raise ValueError('missing independent environment contract rationale')
        applicable = {name: cell['expected'] for name, cell in case['environments'].items()
                      if cell['support'] != 'not_applicable'}
        if oracle.get('expected_results') != applicable:
            raise ValueError('golden result disagrees with independent environment contract')
        return
    else: raise ValueError('unknown oracle kind')
    for environment in ('reference', 'native', 'wasm'):
        cell = case['environments'][environment]
        if cell['support'] != 'not_applicable' and (cell['expected']['stdout'] != output or cell['expected']['diagnostic_codes'] != codes or cell['expected']['exit'] != ('nonzero' if codes else 'zero')):
            raise ValueError('golden output disagrees with independent oracle')


def _validate_cell_options(case: dict, name: str, cell: dict) -> None:
    """Admit only closed, typed options; never accept executable command fragments."""
    args = cell.get('arguments', [])
    if not isinstance(args, list) or (args and (
            name != 'reference' or len(args) != 2 or args[0] != '--steps'
            or not isinstance(args[1], str) or not re.fullmatch(r'[0-9]{1,7}', args[1])
            or int(args[1]) > 1_000_000)):
        raise ValueError('only bounded reference --steps arguments permitted')
    for target, contract_key, limits_key, contract, ceilings in (
            ('native', 'native_contract', 'native_view_limits', NATIVE_VIEW_CONTRACT, NATIVE_VIEW_CEILINGS),
            ('wasm', 'wasm_contract', 'wasm_view_limits', WASM_VIEW_CONTRACT, WASM_VIEW_CEILINGS)):
        if not {contract_key, limits_key} & cell.keys():
            continue
        if name != target or cell['support'] == 'not_applicable' or case.get('language_profile') not in VIEW_PROFILES:
            raise ValueError(f'{target} view options require an applicable {target} view-profile cell')
        if contract_key in cell and cell[contract_key] != contract:
            raise ValueError(f'unsupported conformance {target} contract')
        if limits_key in cell:
            limits = cell[limits_key]
            if cell.get(contract_key) != contract:
                raise ValueError(f'{target} view ceilings require explicit {target} contract')
            if not isinstance(limits, dict) or not limits or not set(limits) <= ceilings.keys():
                raise ValueError(f'unknown or empty {target} view ceiling set')
            for key, value in limits.items():
                if type(value) is not int or not 0 <= value <= ceilings[key][1]:
                    raise ValueError(f'{target} view ceilings must be bounded nonnegative integers')
            if limits.get('controls') == 0:
                raise ValueError(f'{target} view controls must be positive')
    if 'expected_stage' in cell:
        if name not in ('native', 'wasm') or cell['support'] == 'not_applicable' or case.get('language_profile') not in VIEW_PROFILES:
            raise ValueError('view build refusal requires an applicable native or Wasm view-profile cell')
        expected = cell.get('expected', {})
        if cell['expected_stage'] != 'build' or expected.get('exit') != 'nonzero' or expected.get('stdout') != '' or not expected.get('diagnostic_codes'):
            raise ValueError('expected build refusal requires a named diagnostic and no stdout')


def load_corpus(path: Path) -> dict:
    if path.stat().st_size > MAX_CORPUS_BYTES: raise ValueError('corpus byte limit exceeded')
    raw = path.read_bytes(); value = json.loads(raw)
    if value.get('schema_version') != 1 or value.get('kind') != 'khan-production-conformance-corpus':
        raise ValueError('unsupported corpus schema')
    cases = value.get('cases')
    if not isinstance(cases, list) or not 1 <= len(cases) <= 200: raise ValueError('corpus case-count limit')
    ids = [case.get('id') for case in cases]
    if len(set(ids)) != len(ids) or any(not isinstance(id,str) or not re.fullmatch(r'[a-z][a-z0-9-]{0,79}',id) for id in ids):
        raise ValueError('duplicate/invalid case ID')
    for case in cases:
        if 'language_profile' in case and (not isinstance(case['language_profile'], str) or case['language_profile'] not in ('legacy', 'row-effects-experiment-0', 'annotated-generics-experiment-0', 'data-types-experiment-0', 'text-bytes-experiment-0', 'active-variants-reference-v1', 'text-variants-experiment-0', *VIEW_PROFILES)):
            raise ValueError('unsupported conformance language profile')
        if not isinstance(case.get('source'),str) or len(case['source'].encode()) > MAX_SOURCE_BYTES:
            raise ValueError('source byte limit exceeded')
        if set(case.get('environments',{})) != set(ENVIRONMENTS): raise ValueError('every frozen environment must be present')
        for name, cell in case['environments'].items():
            if cell.get('support') not in ('required','pending','not_applicable'): raise ValueError('invalid support expectation')
            if cell['support'] != 'required' and not cell.get('reason'): raise ValueError('pending/excluded cells need reason')
            _validate_cell_options(case, name, cell)
            if cell['support'] == 'not_applicable': continue
            expected = cell.get('expected',{})
            if set(expected) != {'exit','stdout','diagnostic_codes'} or expected['exit'] not in ('zero','nonzero') or not isinstance(expected['stdout'],str) or len(expected['stdout'].encode()) > 1_048_576:
                raise ValueError('invalid golden result')
            if not isinstance(expected['diagnostic_codes'],list) or any(not isinstance(code,str) or not CODE.fullmatch(code) for code in expected['diagnostic_codes']):
                raise ValueError('invalid diagnostic codes')
        _verify_oracle(case)
        case['source_sha256'] = hashlib.sha256(case['source'].encode()).hexdigest()
    return {**value, 'corpus_sha256':hashlib.sha256(raw).hexdigest(), 'source_path':str(path.resolve())}


def identity(command: str) -> dict:
    path = Path(command).absolute() if Path(command).is_file() else Path(shutil.which(command) or '/nonexistent-tool')
    if not path.is_file(): return {'available':False,'requested':command,'reason':'not found'}
    resolved = path.resolve()
    probe = run_process([str(path),'--version'], timeout=3, output_limit=8192)
    result = {'available':probe['termination']=='exited' and probe['returncode']==0,'invoked_path':str(path),'resolved_path':str(resolved),'sha256':sha256_file(resolved),'version_probe':probe}
    if path.name == 'rustc' and result['available']:
        sysroot = run_process([str(path),'--print','sysroot'], timeout=3, output_limit=8192)
        if sysroot['termination']=='exited' and sysroot['returncode']==0:
            real = Path(sysroot['stdout'].strip())/'bin/rustc'
            if real.is_file():result['compiler_component']={'resolved_path':str(real.resolve()),'sha256':sha256_file(real)}
    return result


def _cell(case, environment, cell, tools, work, host, timeout, output_limit):
    base = {'case_id':case['id'],'category':case['category'],'environment':environment,
            'source_sha256':case['source_sha256'],'support_expectation':cell['support'],'expected':cell.get('expected')}
    if cell['support']=='not_applicable':
        return {**base,'status':'not_applicable','counts_as_pass':False,'reason':cell['reason'],'observations':[]}
    needed = ['khan'] + (['clang','rustc'] if environment=='native' else ['clang','node'] if environment=='wasm' else [])
    missing = [name for name in needed if not tools[name]['available']]
    if missing:
        return {**base,'status':'unavailable','counts_as_pass':False,'reason':'missing tools: '+', '.join(missing),'observations':[]}
    khan = tools['khan']['invoked_path'];source = work/f"{case['id']}.kh";observations=[]
    profile_options=['--language-profile',case['language_profile']] if 'language_profile' in case else []
    if environment=='check':command=[khan,'check',str(source),*profile_options]
    elif environment=='reference':command=[khan,'run',str(source),*cell.get('arguments',[]),*profile_options]
    else:
        output=work/f"{case['id']}.{'wasm' if environment=='wasm' else 'native'}"
        target_options = []
        contract_key, limits_key, ceilings = (
            ('wasm_contract', 'wasm_view_limits', WASM_VIEW_CEILINGS) if environment == 'wasm'
            else ('native_contract', 'native_view_limits', NATIVE_VIEW_CEILINGS))
        if contract_key in cell:
            target_options = ['--wasm-contract' if environment == 'wasm' else '--native-contract', cell[contract_key]]
            for key, (flag, _) in ceilings.items():
                if key in cell.get(limits_key, {}):
                    target_options.extend([flag, str(cell[limits_key][key])])
        command=[khan,'build',str(source),*(['--target','wasm32-web'] if environment=='wasm' else ['--experimental-llvm']),*profile_options,*target_options,'-o',str(output)]
        build=run_process(command,timeout=timeout,output_limit=output_limit);observations.append({'stage':'build',**build})
        if cell.get('expected_stage') == 'build':
            result = classify(build, cell)
            if output.exists() or output.with_suffix('.web.json').exists():
                result.update(status='pending_support' if cell['support']=='pending' else 'failed', counts_as_pass=False)
                result['mismatches'].append('rejected build published an artifact or manifest')
            return {**base, **result, 'observations': observations}
        build_expected={'exit':'zero','stdout':f'built {output}\n','diagnostic_codes':[]}
        correctness=compare(build,build_expected)
        if correctness['status']!='passed':
            return {**base,'status':'pending_support' if cell['support']=='pending' else 'failed','counts_as_pass':False,
                    'observed_outcome':'build_failed','mismatches':correctness['mismatches'],'observations':observations}
        observations[-1]['artifact_sha256']=sha256_file(output)
        if environment=='native':command=[str(output)]
        else:
            package=output.with_suffix('.web.json')
            if not package.is_file():return {**base,'status':'failed','counts_as_pass':False,'reason':'missing production Wasm manifest','observations':observations}
            observations[-1]['package_manifest_sha256']=sha256_file(package)
            command=[tools['node']['invoked_path'],str(work/'wasm-host.mjs'),str(host),str(package),str(output)]
    observed=run_process(command,timeout=timeout,output_limit=output_limit);observations.append({'stage':'execute' if environment!='check' else 'check',**observed})
    return {**base,**classify(observed,cell),'observations':observations}



def host_identities(host: Path) -> dict[str, str]:
    """Conservative closure of literal relative imports in the production host."""
    root = host.parent.resolve()
    pending = [host.resolve()]
    result = {}
    imports = re.compile(r"(?:\bfrom\s*|\bimport\s*(?:\(\s*)?)(['\"])(\.[^'\"]+)\1")
    while pending:
        path = pending.pop()
        if str(path) in result:
            continue
        if not path.is_relative_to(root) or path.suffix != '.mjs' or not path.is_file():
            raise ValueError('production host import is missing or outside its module directory')
        if path.stat().st_size > MAX_SOURCE_BYTES:
            raise ValueError('production host module exceeds byte limit')
        text = path.read_text(encoding='utf8')
        result[str(path)] = sha256_file(path)
        pending.extend((path.parent / relative).resolve() for _, relative in imports.findall(text))
    return result


def run(corpus_path: Path, khan: str, *, timeout=5, output_limit=1_048_576, wasm_host: Path | None=None) -> dict:
    corpus=load_corpus(corpus_path);tools={name:identity(command) for name,command in [('khan',khan),('clang','clang'),('rustc','rustc'),('node','node')]}
    host=(wasm_host or Path(__file__).resolve().parents[1]/'web/wasm-runtime.mjs').resolve()
    host_sources=host_identities(host)
    report={'schema_version':1,'kind':'khan-production-conformance-observations','created_at_utc':datetime.now(timezone.utc).isoformat(),
            'measurement_scope':'actual source CLI + reference execution + LLVM-native + Wasm via production host; no GPU execution or browser qualification',
            'qualification':False,'publication_authorized':False,'whole_package_qualification':False,
            'environment':{'platform':platform.platform(),'machine':platform.machine(),'python':platform.python_version()},
            'limits':{'per_process_timeout_seconds':timeout,'combined_output_byte_limit':output_limit,'source_byte_limit':MAX_SOURCE_BYTES},
            'corpus':corpus,'tools':tools,'harness_sha256':sha256_file(Path(__file__)),
            'wasm_host_sources':host_sources,'wasm_bridge_source':BRIDGE,'wasm_bridge_sha256':hashlib.sha256(BRIDGE.encode()).hexdigest(),'results':[]}
    with tempfile.TemporaryDirectory(prefix='khan-conformance-') as folder:
        work=Path(folder);(work/'wasm-host.mjs').write_text(BRIDGE)
        for case in corpus['cases']:(work/f"{case['id']}.kh").write_text(case['source'])
        for case in corpus['cases']:
            for environment in ENVIRONMENTS:
                result=_cell(case,environment,case['environments'][environment],tools,work,host,timeout,output_limit)
                for observation in result['observations']:
                    observation['command_template']=[part.replace(str(work),'${WORK_DIR}') for part in observation['command']]
                report['results'].append(result)
    changed=[]
    identities=[(str(corpus_path),corpus['corpus_sha256']),(str(Path(__file__)),report['harness_sha256']),*host_sources.items()]
    for name,tool in tools.items():
        if tool.get('available'):
            identities.append((tool['resolved_path'],tool['sha256']))
            if 'compiler_component' in tool:identities.append((tool['compiler_component']['resolved_path'],tool['compiler_component']['sha256']))
    for path,digest in identities:
        if not Path(path).is_file() or sha256_file(Path(path))!=digest:changed.append(path)
    report['identity_changes']=changed
    if changed:
        for row in report['results']:
            if row['status'] != 'not_applicable':
                row['observed_status_before_identity_check'] = row['status']
                row['status'] = 'invalid_identity'
                row['counts_as_pass'] = False
    counts=Counter(result['status'] for result in report['results'])
    report['denominator']={'frozen_cases':len(corpus['cases']),'environments_per_case':len(ENVIRONMENTS),'total_cells':len(corpus['cases'])*len(ENVIRONMENTS),'status_counts':dict(counts)}
    report['category_environment_counts']={f'{category}:{environment}':dict(Counter(r['status'] for r in report['results'] if r['category']==category and r['environment']==environment)) for category in sorted({c['category'] for c in corpus['cases']}) for environment in ENVIRONMENTS}
    required_bad=[r for r in report['results'] if r['support_expectation']=='required' and r['status']!='passed']
    report['required_failures']=[{'case_id':r['case_id'],'environment':r['environment'],'status':r['status']} for r in required_bad]
    report['status']='invalid_identity' if changed else 'failed' if required_bad else 'observed_with_pending' if counts['pending_support'] else 'observed'
    report['limitations']=['Pending backend cells remain pending even when observed output matches; corpus promotion needs explicit review.',
                           'Diagnostic code sequences and exact stdout are golden; message prose and source-location prefixes are retained but not golden.',
                           'Node Wasm execution is not real-browser or GPU evidence.',
                           'Tool executable/host hashes are recorded; not all dynamic libraries or kernel inputs are pinned.',
                           'A passing cell applies only to this exact source and environment, never all plan/ADR acceptance criteria.']
    return report


def main(argv=None):
    argv=sys.argv[1:] if argv is None else argv
    if argv and argv[0] in ('cts-wasm','numeric-selftest'):
        # Pinned CTS/numeric adapters live in their own modules; this CLI only routes to them.
        import cts_wasm, numeric_selftest
        return {'cts-wasm':cts_wasm.main,'numeric-selftest':numeric_selftest.main}[argv[0]](argv[1:])
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--corpus',type=Path,default=Path(__file__).resolve().parents[1]/'conformance/fixtures.json')
    parser.add_argument('--khan',required=True);parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--wasm-host',type=Path,help='production Wasm host module (default: this checkout web/wasm-runtime.mjs)');parser.add_argument('--timeout',type=float,default=5);parser.add_argument('--output-limit',type=int,default=1_048_576)
    args=parser.parse_args(argv)
    try:
        report=run(args.corpus,args.khan,timeout=args.timeout,output_limit=args.output_limit,wasm_host=args.wasm_host)
        with args.output.open('x') as file:json.dump(report,file,indent=2,ensure_ascii=False);file.write('\n')
        print(json.dumps({'status':report['status'],'denominator':report['denominator'],'required_failures':report['required_failures'],'qualification':False}))
        return 1 if report['required_failures'] or report['identity_changes'] else 0
    except (ValueError,OSError,KeyError,TypeError) as error:
        print(f'conformance refused: {error}',file=sys.stderr);return 1


if __name__=='__main__':raise SystemExit(main())
