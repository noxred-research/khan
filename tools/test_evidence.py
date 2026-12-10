"""Evidence-admission tests use temporary synthetic records, never claimed runs."""
import copy
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
import unittest.mock
import shutil
import shlex
import os
import subprocess
import sys
import evidence

ROOT = Path(__file__).resolve().parents[1]


class EvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='khan-evidence-unit-')
        self.addCleanup(self.temp.cleanup)
        self.store = evidence.BlobStore(Path(self.temp.name))
        self.registry = evidence.load_registry(ROOT / 'evidence/registry.json', ROOT)

    def record(self):
        suite = self.registry['suites'][0]
        entries = {entry['id']: entry for entry in self.registry['tests']}
        results = []
        for test_id in suite['test_ids']:
            item = entries[test_id]
            selector = item['selector']
            discovery = self.store.put(f'{selector}: test\n\n1 test, 0 benchmarks\n'.encode())
            execution = self.store.put(f'running 1 test\ntest {selector} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n'.encode())
            empty = self.store.put(b'')
            results.append({'id':test_id,'outcome':'passed','discovered':True,
                            'discovery':{'stdout':discovery,'stderr':empty,'exit_code':0,'termination':'exited'},
                            'execution':{'stdout':execution,'stderr':empty,'exit_code':0,'termination':'exited'},
                            'vacuity':'manual-partial-review','commands':[['cargo','test','--test',item['test_target'],selector,'--','--exact']]})
        return {'schema_version':1,'kind':'khan-evidence-run','run_id':'unit-fixture-not-production',
                'registry_sha256':self.registry['_sha256'],'suite_id':suite['id'],
                'environment':{'class':'host-native','profile_id':'unit-fixture','os':'test','arch':'test','toolchain':[],'browser':None,'adapter':None,'source_root':'/project','working_directory':'/project'},
                'evidence_class':'E-exec','claim_class':'tested','security_statement_class':'executed-negative-test',
                'selected_test_ids':list(suite['test_ids']),'results':results,
                'counts':{'discovered':len(results),'executed':len(results),'passed':len(results),'failed':0,'skipped':0,'vacuous':0},
                'inputs':[],'canaries':[],'claims':[], 'publication_authorized':False}

    def test_registry_rejects_duplicate_reused_unlinked_and_unknown_ids(self):
        original = json.loads((ROOT/'evidence/registry.json').read_text())
        for mutate in [lambda value:value['tests'].append(copy.deepcopy(value['tests'][0])),
                       lambda value:value['tests'][0].update(criterion_id='K999-AC01'),
                       lambda value:value['tests'][0].update(selector='a_different_test')]:
            data=copy.deepcopy(original);mutate(data)
            with self.assertRaises(evidence.EvidenceError):evidence.validate_registry(data,ROOT)
        data=copy.deepcopy(original);data['criteria'][0]['test_ids']=['KSEC-missing-999']
        with self.assertRaises(evidence.EvidenceError):evidence.validate_registry(data,ROOT)

    def test_run_counts_zero_skip_vacuous_class_and_boolean_literal_rejection(self):
        record=self.record()
        admitted=evidence.admit(record,self.registry,self.store.root,require_canaries=False)
        self.assertEqual(admitted['admission'],'validated-control-record')
        self.assertEqual(admitted['criterion_state'],'not-qualified')
        for mutate in [lambda r:r['counts'].update(passed=999),
                       lambda r:r.update(verified=True),
                       lambda r:r['environment'].update(**{'class':'real-browser-hw'}),
                       lambda r:r['results'][0].update(outcome='vacuous'),
                       lambda r:r['results'][0].update(outcome='skipped'),
                       lambda r:r.update(results=[],selected_test_ids=[]),
                       lambda r:r.update(evidence_class='E-model')]:
            bad=copy.deepcopy(record);mutate(bad)
            with self.assertRaises(evidence.EvidenceError):evidence.admit(bad,self.registry,self.store.root,require_canaries=False)

    def test_raw_output_digest_and_framework_counts_are_required(self):
        record=self.record();record['results'][0]['execution']['stdout']['sha256']='0'*64
        with self.assertRaisesRegex(evidence.EvidenceError,'digest'):evidence.admit(record,self.registry,self.store.root,require_canaries=False)
        with self.assertRaises(evidence.EvidenceError):evidence.parse_rust_execution('PASS\n', 'anything')
        with self.assertRaises(evidence.EvidenceError):evidence.parse_rust_execution('test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;', 'anything')

    def test_proof_requires_checker_input_assumptions_and_forbids_nonclaims(self):
        record=self.record()
        for claim in [{'kind':'constant-time','claim_class':'tested','premises':[]},
                      {'kind':'theorem','claim_class':'proved','premises':[]},
                      {'kind':'theorem','claim_class':'proved','premises':[], 'proof':{'verified':True}}]:
            bad=copy.deepcopy(record);bad['claims']=[claim]
            with self.assertRaises(evidence.EvidenceError):evidence.admit(bad,self.registry,self.store.root,require_canaries=False)
        record['claims']=[{'kind':'argument','claim_class':'argued','id':'KARG-confidential','text':'GPU VRAM is confidential','premises':[self.store.put(b'assertion is not supporting evidence')]}]
        with self.assertRaises(evidence.EvidenceError):
            evidence.admit(record,self.registry,self.store.root,require_canaries=False)

    def test_model_or_native_evidence_cannot_satisfy_real_browser_hardware(self):
        with self.assertRaisesRegex(evidence.EvidenceError,'environment'):
            evidence.admit(self.record(),self.registry,self.store.root,require_canaries=False,required_environment='real-browser-hw')

    def test_seeded_mutations_are_rejected_by_actual_admission_code(self):
        result=evidence.record_canaries(self.record(),self.registry,self.store.root,seed=29)
        self.assertGreaterEqual(len(result),5)
        self.assertTrue(all(item['outcome']=='killed' for item in result))
        self.assertEqual(result,evidence.record_canaries(self.record(),self.registry,self.store.root,seed=29))

    def test_known_vacuous_assertion_canary_is_caught_without_claiming_completeness(self):
        findings=evidence.lint_text('assert!(true);\nassert_eq!(1, 1);\n')
        self.assertGreaterEqual(len(findings),2)
        self.assertEqual(evidence.lint_text('assert_eq!(compile(source).unwrap_err().code, "E0205");'),[])

    def test_blob_paths_are_confined_and_boolean_verified_is_rejected_recursively(self):
        record=self.record();record['results'][0]['execution']['stdout']['path']='../outside'
        with self.assertRaises(evidence.EvidenceError):evidence.admit(record,self.registry,self.store.root,require_canaries=False)
        record=self.record();record['environment']['verified']=False
        with self.assertRaisesRegex(evidence.EvidenceError,'verified'):evidence.admit(record,self.registry,self.store.root,require_canaries=False)

    def test_canaries_require_a_valid_control_record(self):
        record=self.record();record['counts']['passed']=999
        with self.assertRaises(evidence.EvidenceError):
            evidence.record_canaries(record,self.registry,self.store.root,seed=29)

    def test_malformed_json_duplicate_fields_and_oversize_are_rejected(self):
        path=self.store.root/'input.json'
        for raw in (b'{"x":1,"x":2}', b'{"x":NaN}', b' '* (evidence.MAX_BYTES+1)):
            path.write_bytes(raw)
            with self.assertRaises(evidence.EvidenceError):evidence.read_json(path)

    def test_frozen_identity_cannot_be_reused_after_digest_recomputed(self):
        original=json.loads((ROOT/'evidence/registry.json').read_text())
        changed=copy.deepcopy(original)
        changed['tests'][0]['oracle_class']='accounting-contract'
        changed['tests'][0]['identity_sha256']=evidence.digest(evidence.canonical({k:changed['tests'][0][k] for k in evidence.IDENTITY_FIELDS}))
        with self.assertRaisesRegex(evidence.EvidenceError,'reused'):
            evidence.validate_registry(changed,ROOT,original)

    def test_shim_version_and_missing_production_inputs_are_rejected(self):
        record=self.record()
        with self.assertRaisesRegex(evidence.EvidenceError,'pinned inputs'):
            evidence.admit(record,self.registry,self.store.root)
        with self.assertRaisesRegex(evidence.EvidenceError,'tool version'):
            evidence.validate_tool_version('rustc',b'rustup 1.28.2\n')
        evidence.validate_tool_version('rustc',b'rustc 1.97.1 (hash date)\n')

    def test_snapshot_validates_in_standalone_compiler_tree_and_detects_drift(self):
        exported=self.store.root/'standalone'
        original=json.loads((ROOT/'evidence/registry.json').read_text())
        paths=set(original['source_closure'])
        for relative in paths:
            target=exported/relative;target.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(ROOT/relative,target)
        self.assertEqual(len(evidence.load_registry(exported/'evidence/registry.json',exported)['criteria']),144)
        with (exported/'evidence/criteria-v1.json').open('ab') as stream:stream.write(b' ')
        with self.assertRaisesRegex(evidence.EvidenceError,'contract digest'):
            evidence.load_registry(exported/'evidence/registry.json',exported)

    def test_honestly_reported_required_skip_and_failed_execution_are_unsupported(self):
        for outcome,marker,summary,exit_code in [('skipped','ignored','0 passed; 0 failed; 1 ignored',0),('failed','FAILED','0 passed; 1 failed; 0 ignored',101)]:
            record=self.record();result=record['results'][0]
            selector=self.registry['tests'][0]['selector']
            result['outcome']=outcome
            result['execution']['stdout']=self.store.put(f'test {selector} ... {marker}\n\ntest result: {"FAILED" if outcome=="failed" else "ok"}. {summary}; 0 measured; 0 filtered out;\n'.encode())
            result['execution']['exit_code']=exit_code
            record['counts']['passed']-=1;record['counts'][outcome]+=1
            if outcome=='skipped':record['counts']['executed']-=1
            with self.assertRaisesRegex(evidence.EvidenceError,'unsupported'):
                evidence.admit(record,self.registry,self.store.root,require_canaries=False)

    def test_malformed_nested_record_is_a_diagnostic_not_an_api_crash(self):
        for field,value in [('environment',None),('counts',[]),('results',[None]),('claims',[None])]:
            record=self.record();record[field]=value
            with self.assertRaises(evidence.EvidenceError):
                evidence.admit(record,self.registry,self.store.root,require_canaries=False)

    def test_cargo_overrides_and_project_configuration_are_rejected(self):
        with unittest.mock.patch.dict('os.environ',{'RUSTC':'/unrelated/compiler'}):
            with self.assertRaisesRegex(evidence.EvidenceError,'override'):
                evidence.require_unconfigured_environment(ROOT)
        project=self.store.root/'project';(project/'.cargo').mkdir(parents=True)
        (project/'.cargo/config.toml').write_text('[build]\nrustc="/other/compiler"\n')
        with self.assertRaisesRegex(evidence.EvidenceError,'configuration'):
            evidence.require_unconfigured_environment(project)

    def test_production_inventory_and_exact_commands_are_bound(self):
        record=self.record()
        with self.assertRaisesRegex(evidence.EvidenceError,'source closure'):
            evidence.production_inputs(record,self.registry['suites'][0],{t['id']:t for t in self.registry['tests']},self.store,self.registry)
        item=self.registry['tests'][0]
        correct=['/pinned/cargo','test','--offline','--locked','--manifest-path','/project/Cargo.toml','--test',item['test_target'],item['selector'],'--','--exact','--list']
        evidence.validate_command(correct,item,'/pinned/cargo','--list')
        for bad in [['/unrelated/tool',item['selector'],'--exact'],correct[:-1]+['--nocapture']]:
            with self.assertRaises(evidence.EvidenceError):evidence.validate_command(bad,item,'/pinned/cargo','--list')
        moved=list(correct);moved[5]='/other/Cargo.toml'
        with self.assertRaises(evidence.EvidenceError):
            evidence.validate_command(moved,item,'/pinned/cargo','--list',source_root='/project')

    def test_source_inventory_includes_real_embedded_khan_examples(self):
        self.assertIn('examples/buffers.kh',self.registry['source_closure'])
        self.assertIn('examples/saxpy.kh',self.registry['source_closure'])
        for source in ['rust-toolchain.toml','src/cuda.rs','tests/cuda.rs','tests/nvptx.rs','tools/ci.py','tools/test_ci.py','ci/policy.json','ci/workflows/correctness.yml','tools/benchmark_thresholds.json']:
            self.assertIn(source,self.registry['source_closure'])
        changed=copy.deepcopy(self.registry)
        changed['source_closure'].remove('tools/benchmark_thresholds.json')
        with self.assertRaisesRegex(evidence.EvidenceError,'closure'):
            evidence.validate_registry(changed,ROOT)

    def test_registry_pins_reviewed_toolchain_separately_from_discovered_bytes(self):
        for field,value in [('sha256','0'*64),('version','1.98.0')]:
            changed=copy.deepcopy(self.registry)
            changed['toolchain_contract'][field]=value
            with self.assertRaises(evidence.EvidenceError):
                evidence.validate_registry(changed,ROOT)

    def test_compiled_native_fixture_cannot_be_omitted_from_evidence_inputs(self):
        fixture='runtime/canonical-fixture.bin'
        self.assertIn(fixture,self.registry['source_closure'])
        self.assertIn('runtime/test_allocator.rs',self.registry['source_closure'])
        changed=copy.deepcopy(self.registry)
        changed['source_closure'].remove(fixture)
        with self.assertRaisesRegex(evidence.EvidenceError,'closure'):
            evidence.validate_registry(changed,ROOT)
        record=self.record()
        record['inputs']=[item for item in record['inputs'] if item['path']!=fixture]
        with self.assertRaisesRegex(evidence.EvidenceError,'pinned inputs'):
            evidence.admit(record,self.registry,self.store.root)

    def test_run_coverage_keeps_mapped_but_unexecuted_criteria_uncovered(self):
        verdict=evidence.admit(self.record(),self.registry,self.store.root,require_canaries=False)
        self.assertNotIn('K020-AC02',verdict['registry_unmapped_criteria'])
        self.assertIn('K020-AC02',verdict['run_uncovered_criteria'])
        self.assertEqual(verdict['contributing_criteria'],['K002-AC01','K004-AC01'])
        self.assertEqual(verdict['criterion_state'],'not-qualified')

    def test_web_protocol_dependencies_cannot_escape_pinned_inputs(self):
        for source in ['web/partial-buffer-runtime.mjs','web/owner-namespace.mjs','web/wasm-binary.mjs','web/test/partial-wasm.test.mjs','web/test/fixtures/partial-records/multi.kh']:
            self.assertIn(source,self.registry['source_closure'])
            changed=copy.deepcopy(self.registry)
            changed['source_closure'].remove(source)
            with self.assertRaisesRegex(evidence.EvidenceError,'closure'):
                evidence.validate_registry(changed,ROOT)
        record=self.record()
        record['inputs']=[item for item in record['inputs'] if item['path']!='web/owner-namespace.mjs']
        with self.assertRaisesRegex(evidence.EvidenceError,'pinned inputs'):
            evidence.admit(record,self.registry,self.store.root)

    def test_vm_execution_dependencies_cannot_be_omitted_from_evidence(self):
        for source in ['vm/Cargo.toml', 'vm/Cargo.lock', 'vm/src/runtime.rs',
                       'vm/src/wire.rs', 'vm/schema/instructions.json',
                       'vm/generated/cpu.rs', 'vm/reference_runtime.py']:
            changed=copy.deepcopy(self.registry)
            changed['source_closure'].remove(source)
            with self.assertRaisesRegex(evidence.EvidenceError,'closure'):
                evidence.validate_registry(changed,ROOT)

    def test_registry_pins_the_browser_contract_and_matrix_and_refuses_unpinned_or_stale_evidence(self):
        self.assertEqual(set(self.registry['browser_matrix']),{'contract','matrix'})
        evidence.validate_registry(copy.deepcopy(self.registry),ROOT)
        for mutate in [lambda r:r.pop('browser_matrix'),
                       lambda r:r['browser_matrix']['contract'].update(sha256='0'*64),
                       lambda r:r['browser_matrix']['matrix'].update(sha256='0'*64),
                       lambda r:r['browser_matrix']['matrix'].update(path='evidence/web/environments-v1.json')]:
            changed=copy.deepcopy(self.registry);mutate(changed)
            with self.assertRaises(evidence.EvidenceError):evidence.validate_registry(changed,ROOT)

    def test_browser_tests_never_satisfy_a_hardware_criterion_through_a_software_class(self):
        by_id={t['id']:t for t in self.registry['tests']}
        self.assertEqual(by_id['KSEC-browser-wgsl-001']['environment_class'],'real-browser-hw')
        self.assertEqual(by_id['KSEC-browser-wgsl-002']['environment_class'],'real-browser-sw')
        self.assertEqual(by_id['KSEC-browser-cpu-001']['environment_class'],'real-browser-sw')
        record=self.record()
        with self.assertRaisesRegex(evidence.EvidenceError,'environment'):
            evidence.admit(record,self.registry,self.store.root,require_canaries=False,required_environment='real-browser-sw')

    @unittest.skipUnless(hasattr(os,'mkfifo'),'POSIX FIFO regression')
    def test_fifo_blob_is_rejected_without_blocking(self):
        folder=self.store.root/'sha256';folder.mkdir(exist_ok=True)
        os.mkfifo(folder/('0'*64))
        script='import sys,evidence; s=evidence.BlobStore(sys.argv[1]);\ntry:s.read({"path":"sha256/"+"0"*64,"sha256":"0"*64,"size_bytes":0})\nexcept evidence.EvidenceError:sys.exit(0)\nelse:sys.exit(1)'
        completed=subprocess.run([sys.executable,'-c',script,str(self.store.root)],cwd=Path(__file__).parent,timeout=1,capture_output=True)
        self.assertEqual(completed.returncode,0,completed.stderr.decode())


def debug_compiler():
    """Build the debug `khan` of this checkout (a no-op when current) and return its path wherever cargo puts it; a failed build fails the tests."""
    done=subprocess.run(['cargo','build','--locked','--bin','khan','--message-format=json-render-diagnostics'],cwd=ROOT,capture_output=True,text=True,timeout=1800)
    if done.returncode!=0:raise RuntimeError('cargo build --bin khan failed:\n'+done.stderr[-2000:])
    for line in reversed(done.stdout.splitlines()):
        message=json.loads(line)
        if message.get('reason')=='compiler-artifact' and message['target']['name']=='khan' and 'bin' in message['target']['kind'] and message.get('executable'):
            return Path(message['executable'])
    raise RuntimeError('cargo build did not report the khan executable')


class NodeEvidenceTests(unittest.TestCase):
    """Exercise real production loader admission; no synthetic passing runner."""
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix='khan-node-evidence-')
        cls.root = Path(cls.temp.name)/'source'
        cls.destination = Path(cls.temp.name)/'baseline'
        cls.registry = evidence.load_registry(ROOT/'evidence/registry.json',ROOT)
        for relative in cls.registry['source_closure']:
            target = cls.root/relative
            target.parent.mkdir(parents=True,exist_ok=True)
            shutil.copyfile(ROOT/relative,target)
        compiler = cls.root/'target/debug/khan'
        compiler.parent.mkdir(parents=True)
        shutil.copyfile(debug_compiler(),compiler)
        compiler.chmod(0o700)
        cls.verdict = evidence.suite_run(cls.registry,cls.root,'wasm-loader-rejection',cls.destination)
        cls.record = evidence.read_json(cls.destination/'run.json')
        cls.store = evidence.BlobStore(cls.destination)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def admit(self, record):
        return evidence.admit(record,self.registry,self.destination)

    def test_actual_node_collection_and_wrong_loader_assertion_canary(self):
        self.assertEqual(self.verdict['admission'],'accepted-local-evidence',self.verdict)
        self.assertEqual(self.verdict['counts'],{'discovered':1,'executed':1,'passed':1,'failed':0,'skipped':0,'vacuous':0})
        self.assertEqual(self.verdict['contributing_criteria'],['K020-AC02'])
        selector = next(t['selector'] for t in self.registry['tests'] if t['id']=='KSEC-wasm-001')
        for role in ('discovery','execution'):
            result = self.record['results'][0][role]
            self.assertEqual(evidence.parse_node_execution(self.store.read(result['stdout']).decode(),selector),'passed')
        mutant = self.record['canaries'][1]
        self.assertEqual(evidence.parse_node_execution(self.store.read(mutant['execution']['stdout']).decode(),selector,assertion=True),'failed')
        self.assertNotEqual(mutant['source_root'],self.record['environment']['source_root'])
        self.assertEqual(evidence.read_bounded(self.root/'web/wasm-runtime.mjs'),self.store.read(mutant['original']))

    def test_observed_node_record_rejects_forgery_and_wrong_environment(self):
        self.assertEqual(self.admit(self.record)['admission'],'accepted-local-evidence')
        mutations = [
            lambda r:r['counts'].update(passed=2),
            lambda r:r.update(selected_test_ids=[]),
            lambda r:r['results'][0]['commands'][1].__setitem__(4,'--test-name-pattern=^wrong$'),
            lambda r:r['results'][0]['commands'][1].__setitem__(4,'--test-name-pattern=^$'),
            lambda r:r['results'][0]['commands'][0].__setitem__(0,'/forged/node'),
            lambda r:r['environment'].update(**{'class':'real-browser-hw'}),
            lambda r:r.update(evidence_class='E-model'),
            lambda r:r['inputs'].pop(),
            lambda r:r['environment']['toolchain'][0].update(path='/wrong/node'),
            lambda r:r['canaries'][1].update(execution=copy.deepcopy(r['results'][0]['execution'])),
        ]
        for mutate in mutations:
            with self.subTest(mutation=mutations.index(mutate)):
                record = copy.deepcopy(self.record)
                mutate(record)
                with self.assertRaises(evidence.EvidenceError):
                    self.admit(record)
        with self.assertRaises(evidence.EvidenceError):
            evidence.admit(self.record,self.registry,self.destination,required_environment='real-browser-hw')

    def observed_process(self, script, *, timeout=5, output_limit=evidence.MAX_BYTES):
        observed = evidence.run_process([shutil.which('node'),'--test-reporter=tap','-e',script],timeout=timeout,output_limit=output_limit)
        return {'stdout':self.store.put(observed['stdout'].encode()),'stderr':self.store.put(observed['stderr'].encode()),
                'exit_code':observed['returncode'],'termination':observed['termination']}

    def test_actual_required_skip_and_zero_selection_are_rejected(self):
        selector = next(t['selector'] for t in self.registry['tests'] if t['id']=='KSEC-wasm-001')
        skip = self.observed_process("require('node:test').test("+json.dumps(selector)+",{skip:true},()=>{});")
        self.assertEqual(evidence.parse_node_execution(self.store.read(skip['stdout']).decode(),selector),'skipped')
        record = copy.deepcopy(self.record)
        record['results'][0].update(execution=skip,outcome='skipped')
        record['counts'].update(executed=0,passed=0,skipped=1)
        with self.assertRaisesRegex(evidence.EvidenceError,'unsupported'):
            self.admit(record)
        item = next(t for t in self.registry['tests'] if t['id']=='KSEC-wasm-001')
        command = evidence.node_command(shutil.which('node'),item,self.root)
        command[4] = '--test-name-pattern=^no-such-test$'
        zero = evidence.capture(command,self.store)
        record = copy.deepcopy(self.record)
        record['results'][0]['execution'] = zero
        with self.assertRaises(evidence.EvidenceError):
            self.admit(record)

    def test_actual_hung_and_oversized_children_cannot_be_admitted(self):
        for script,expected in [('setInterval(()=>{},1000)','timeout'),
                                ("process.stdout.write('x'.repeat(8192))",'output_limit')]:
            process = self.observed_process(script,timeout=.2,output_limit=1024)
            self.assertEqual(process['termination'],expected)
            record = copy.deepcopy(self.record)
            record['results'][0]['execution'] = process
            with self.assertRaisesRegex(evidence.EvidenceError,'normally'):
                self.admit(record)

    def test_real_setup_failure_does_not_kill_loader_canary(self):
        process = self.observed_process("require('node:test').test("+json.dumps(
            next(t['selector'] for t in self.registry['tests'] if t['id']=='KSEC-wasm-001'))+
            ",()=>{throw new Error('Khan fixture compilation failed');});")
        record = copy.deepcopy(self.record)
        record['canaries'][1]['execution'] = process
        with self.assertRaisesRegex(evidence.EvidenceError,'assertion'):
            self.admit(record)

    def test_effective_wasm_target_linker_is_resolved_afresh(self):
        clang = shutil.which('clang')
        actual_linker = evidence.resolve_wasm_linker(clang,self.store)
        actual_identity = evidence.node_tool_identity(actual_linker)
        with tempfile.TemporaryDirectory(prefix='khan-linker-resolution-') as temp:
            directory = Path(temp)
            tools = directory/'bin'
            tools.mkdir()
            selected = tools/'wasm-ld'
            selected.symlink_to(actual_linker)
            driver = directory/'clang'
            # Real Clang performs driver resolution. This wrapper only changes
            # its program-search directory; no canned dry-run output is used.
            driver.write_text('#!/bin/sh\nexec '+shlex.quote(clang)+' -B '+shlex.quote(str(tools))+' "$@"\n')
            driver.chmod(0o700)
            resolved = evidence.resolve_wasm_linker(str(driver),self.store)
            self.assertEqual(evidence.node_tool_identity(resolved)['path'],actual_identity['path'])
            self.assertEqual(Path(resolved),selected)
            replacement = directory/'replacement-wasm-ld'
            shutil.copyfile(actual_linker,replacement)
            replacement.chmod(0o700)
            selected.unlink()
            selected.symlink_to(replacement)
            resolved = evidence.resolve_wasm_linker(str(driver),self.store)
            self.assertEqual(Path(resolved),selected)
            self.assertEqual(evidence.node_tool_identity(resolved)['path'],str(replacement.resolve()))
            self.assertNotEqual(evidence.node_tool_identity(resolved)['path'],actual_identity['path'])

    def test_collection_rejects_actual_source_and_compiler_drift(self):
        original_capture = evidence.capture
        for relative in ['web/wasm-runtime.mjs', 'target/debug/khan']:
            target = self.root/relative
            original = target.read_bytes()
            changed = False
            def capture(command,store,env=None):
                nonlocal changed
                result = original_capture(command,store,env)
                if '--test' in command and not changed:
                    target.write_bytes(original+b'\n')
                    changed = True
                return result
            try:
                with unittest.mock.patch.object(evidence,'capture',side_effect=capture):
                    verdict = evidence.suite_run(self.registry,self.root,'wasm-loader-rejection',
                                                Path(self.temp.name)/('drift-'+target.name))
                self.assertEqual(verdict['admission'],'rejected',verdict)
            finally:
                target.write_bytes(original)


class ToolchainContractTests(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='khan-toolchain-contract-')
        self.addCleanup(self.temp.cleanup)
        self.parent=Path(self.temp.name)
        previous=os.getcwd();os.chdir(self.parent);self.addCleanup(os.chdir,previous)  # the checkout's own rust-toolchain.toml must not be an ancestor of the cwd
        self.root=self.parent/'project';self.root.mkdir()
        self.path=self.root/'rust-toolchain.toml'
        self.raw=b'[toolchain]\nchannel = "1.97.1"\nprofile = "minimal"\ncomponents = ["rustfmt", "clippy"]\n'
        self.path.write_bytes(self.raw)
        self.contract={'path':'rust-toolchain.toml','version':'1.97.1','sha256':evidence.digest(self.raw)}

    def test_exact_reviewed_root_toolchain_is_allowed(self):
        evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=self.contract)
        with self.assertRaises(evidence.EvidenceError):
            evidence.require_unconfigured_environment(self.root)

    def test_changed_bytes_version_and_parent_overrides_are_rejected(self):
        for raw in [self.raw+b'\n',self.raw.replace(b'1.97.1',b'1.98.0')]:
            self.path.write_bytes(raw)
            with self.assertRaises(evidence.EvidenceError):
                evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=self.contract)
        self.path.write_bytes(self.raw)
        bad=dict(self.contract,version='1.98.0')
        with self.assertRaises(evidence.EvidenceError):
            evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=bad)
        (self.parent/'rust-toolchain.toml').write_bytes(self.raw)
        with self.assertRaises(evidence.EvidenceError):
            evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=self.contract)

    def test_approval_does_not_allow_environment_config_or_symlink_bypass(self):
        with unittest.mock.patch.dict('os.environ',{'RUSTC':'/unreviewed/compiler'}):
            with self.assertRaises(evidence.EvidenceError):
                evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=self.contract)
        for field,value in [('path','../rust-toolchain.toml'),('sha256','0'*64),('version','stable')]:
            with self.assertRaises(evidence.EvidenceError):
                evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=dict(self.contract,**{field:value}))
        saved=self.root/'saved.toml';self.path.rename(saved);self.path.symlink_to(saved)
        with self.assertRaises(evidence.EvidenceError):
            evidence.require_unconfigured_environment(self.root,allowed_toolchain_contract=self.contract)


if __name__=='__main__':unittest.main()
