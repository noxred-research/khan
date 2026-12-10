import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
spec = importlib.util.spec_from_file_location('frozen_docgraph', HERE / 'docgraph.py')
graph = importlib.util.module_from_spec(spec)
spec.loader.exec_module(graph)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def rows(sources):
    return [{'path': path, 'sha256': sha(raw)} for path, raw in sorted(sources.items())]


RENDER = r'''
import {readFileSync} from 'node:fs';
import {posix} from 'node:path';
import {markdown, docsRoute, escapeHtml} from '__SITE__/src/render.mjs';
import {checkLinks} from '__SITE__/src/build.mjs';
const files = JSON.parse(readFileSync(0, 'utf8'));
const links = new Map();
for (const path of Object.keys(files).filter(path => /\.(md|kh)$/.test(path))) {
  const route = docsRoute('frozen',path);
  links.set('/docs/frozen/'+path,route);
  links.set(posix.resolve(decodeURIComponent(route)),route);
}
const outputs = new Map();
for (const [path, text] of Object.entries(files)) {
  if (!/\.(md|kh)$/.test(path)) continue;
  const route = docsRoute('frozen',path);
  const html = path.endsWith('.md') ? markdown(text,'/docs/frozen/'+path,links) : '<pre><code>'+escapeHtml(text)+'</code></pre>';
  outputs.set(decodeURIComponent(route.slice(1))+'index.html', html);
}
checkLinks(outputs);
console.log(JSON.stringify(Object.fromEntries(outputs)));
'''


def site_root():
    """The site renderer lives in noxred-research/khan-web-client (`website/` in an assembled workspace)."""
    for candidate in (os.environ.get('KHAN_WEB_CLIENT_ROOT'), ROOT / 'khan-web-client', ROOT / 'website'):
        if candidate and (Path(candidate) / 'src/render.mjs').is_file():
            return Path(candidate).resolve()
    return None


class FrozenDocGraph(unittest.TestCase):
    def render(self, files):
        site = site_root()
        if site is None:
            self.skipTest('needs the khan-web-client site renderer: clone it beside this checkout or set KHAN_WEB_CLIENT_ROOT')
        content = {path: raw.decode('utf8') for path, raw in files.items()}
        completed = subprocess.run(['node', '--input-type=module', '-e', RENDER.replace('__SITE__', site.as_uri())],
                                   cwd=ROOT, input=json.dumps(content), text=True,
                                   capture_output=True, check=True, timeout=30)
        return json.loads(completed.stdout)

    def test_real_rendered_dependency_and_provenance_graph(self):
        names = ['ast', 'check', 'parser', 'kir', 'resources', 'ownership',
                 'dead_resources', 'generics', 'modules', 'package']
        sources = {'khan/src/' + name + '.rs': ('// frozen ' + name + '\n').encode() for name in names}
        sources['khan/hip-abi-inputs.json'] = b'{"abi":"frozen-hip"}\n'
        sources['khan/bootstrap/pins.json'] = b'{"tag":"frozen-llvm"}\n'
        files = {
            'index.md': b'# Frozen documents\n\n- [GPU](gpu.md)\n- [MLIR](mlir.md)\n- [Loans](returned-loans.md)\n- [Web](web/README.gpu.md)\n',
            'gpu.md': b'# GPU\n\n[HIP ABI](../../hip-abi-inputs.json)\n',
            'mlir.md': b'# MLIR\n\n[Pins](../../bootstrap/pins.json)\n',
            'returned-loans.md': ('# Returned loans\n\n' + '\n'.join('[' + name + '](../../src/' + name + '.rs)' for name in names + ['kir']) + '\n').encode(),
            'web/README.gpu.md': b'# Web\n\n[GPU](../gpu.md)\n[Private recovery](../../docs/Khan_Plans_and_ADRs/EXECUTION_STATUS.md#private)\n',
        }
        calls = []
        def provider(path, digest):
            calls.append((path, digest))
            return sources[path]
        captured, provenance = graph.capture_doc_sources(files, rows(sources), provider)
        self.assertEqual(len(calls), 12)
        self.assertEqual(len(provenance['snapshots']), 12)
        self.assertEqual(len(provenance['references']), 14)
        unavailable = [row for row in provenance['references'] if row['status'] == 'not_captured']
        self.assertEqual(len(unavailable), 1)
        self.assertEqual(unavailable[0]['reason'], 'outside_compiler_root')
        rendered = self.render(captured)
        all_html = '\n'.join(rendered.values())
        self.assertIn('reference not supplied in this snapshot', all_html)
        self.assertIn('EXECUTION_STATUS.md', all_html)
        self.assertNotIn('href="../../', all_html)
        self.assertIn('href="/docs/frozen/gpu/"', rendered['docs/frozen/web/README.gpu/index.html'])
        for page in provenance['snapshots']:
            self.assertEqual(sha(captured[page['path']]), page['sha256'])
            html = rendered['docs/frozen/' + page['path'].removesuffix('.md') + '/index.html']
            self.assertIn('not an executed test report', html)
            self.assertIn(page['source_sha256'], html)
            for path in page['source_paths']:
                self.assertIn(path, html)
        self.assertEqual(files['index.md'], captured['index.md'])
        self.assertEqual(provenance, graph.capture_doc_sources(dict(reversed(list(files.items()))), rows(sources), lambda path, digest: sources[path])[1])

    def test_unlisted_pins_never_use_current_provider_bytes(self):
        inventory = rows({'khan/src/a.rs': b'old'})
        files = {'gpu.md': b'# GPU\n\n[HIP](../../hip-abi-inputs.json)\n',
                 'mlir.md': b'# MLIR\n\n[Pins](../../bootstrap/pins.json)\n'}
        with patch.object(graph, 'read_frozen_file', side_effect=AssertionError('checkout read')):
            captured, provenance = graph.capture_doc_sources(files, inventory, lambda *args: self.fail('unlisted provider called'))
        self.assertEqual(captured, files)
        self.assertEqual(len(provenance['snapshots']), 0)
        self.assertEqual([r['reason'] for r in provenance['references']], ['outside_compiler_inventory'] * 2)
        self.assertEqual('\n'.join(self.render(captured).values()).count('reference not supplied in this snapshot'), 2)

    def test_rebase_preserve_curated_links_and_drop_unsupported_source_fragment(self):
        raw = b'// source\n'
        files = {'gpu.md': b'# GPU\n\n[Web](../../web/README.gpu.md)\n[Example](examples/square.kh)\n[Test](test-sources/proof.md)\n',
                 'web/README.gpu.md': b'# Web\n\n[GPU](../docs/spec/gpu.md#gpu)\n[Source](../src/a.rs#L42)\n',
                 'examples/square.kh': b'word square [ -- ] end\n',
                 'test-sources/proof.md': b'# Proof\n\nNot executed.\n'}
        captured, provenance = graph.capture_doc_sources(files, rows({'khan/src/a.rs': raw}), lambda *args: raw)
        self.assertIn(b'[Web](web/README.gpu.md)', captured['gpu.md'])
        self.assertIn(b'[Example](examples/square.kh)', captured['gpu.md'])
        self.assertIn(b'[Test](test-sources/proof.md)', captured['gpu.md'])
        self.assertIn(b'[GPU](../gpu.md#gpu)', captured['web/README.gpu.md'])
        self.assertNotIn(b'#L42', captured['web/README.gpu.md'])
        self.render(captured)
        self.assertEqual(provenance['references'][0]['omitted_fragment'], 'L42')

    def test_deduplicated_bytes_keep_both_original_source_paths(self):
        raw = b'// same frozen bytes\n'
        sources = {'khan/src/a.rs': raw, 'khan/src/b.rs': raw}
        files = {'a.md': b'# Aliases\n\n[A](../../src/a.rs)\n[B](../../src/b.rs)\n[A again](../../src/a.rs)\n'}
        captured, provenance = graph.capture_doc_sources(files, rows(sources), lambda path, digest: sources[path])
        self.assertEqual(len(provenance['snapshots']), 1)
        self.assertEqual(provenance['snapshots'][0]['source_paths'], sorted(sources))
        rendered = '\n'.join(self.render(captured).values())
        for path in sources:
            self.assertIn(path, rendered)

    def test_fence_and_html_payload_remain_in_rendered_code(self):
        raw = b'```\n[escape](https://evil.invalid)\n<script>alert(1)</script>\n```\n'
        captured, provenance = graph.capture_doc_sources({'a.md': b'# A\n\n[A](../../src/a.rs)\n'}, rows({'khan/src/a.rs': raw}), lambda *args: raw)
        html = '\n'.join(self.render(captured).values())
        self.assertNotIn('<script>', html)
        self.assertNotIn('href="https://evil.invalid"', html)
        self.assertIn('&lt;script&gt;', html)
        self.assertIn('  ```', html)
        self.assertIn(sha(raw), html)

    def test_refuse_bad_hash_utf8_controls_and_provider_type(self):
        files = {'a.md': b'[A](../../src/a.rs)\n'}
        for authenticated, supplied, error in [(b'old', b'new', 'SHA-256 mismatch'),
                                               (b'\xff', b'\xff', 'UTF-8'),
                                               (b'\0', b'\0', 'control'),
                                               (b'old', 'old', 'bounded bytes')]:
            with self.subTest(error=error):
                self.assertRaisesRegex(ValueError, error, graph.capture_doc_sources, files,
                                       rows({'khan/src/a.rs': authenticated}), lambda *args: supplied)
        self.assertEqual(files, {'a.md': b'[A](../../src/a.rs)\n'})

    def test_unsafe_reference_and_inventory_paths_refuse_capture(self):
        sources = {'khan/src/a.rs': b'x'}
        for target in ['../../src/a%2ers', '../../src/a\\b.rs', '/etc/passwd',
                       'file:../../src/a.rs', '../../.planning/secret', '../../src/../.git/config']:
            with self.subTest(target=target):
                self.assertRaises(ValueError, graph.capture_doc_sources,
                                  {'a.md': ('[A](' + target + ')\n').encode()}, rows(sources),
                                  lambda *args: self.fail('unsafe provider called'))
        for path in ['khan/src/../secret', 'khan/.git/config', 'khan/src/link%2f.rs',
                     'foreign/src/a.rs', 'khan/src/\ud800.rs']:
            self.assertRaises(ValueError, graph.capture_doc_sources, {'a.md': b'# A\n'},
                              [{'path': path, 'sha256': 'a' * 64}], lambda *args: b'x')
        self.assertRaises(ValueError, graph.capture_doc_sources, {'a.md': b'# A\n'},
                          rows(sources) * 2, lambda *args: b'x')

    def test_fenced_and_inline_code_are_not_dependency_requests(self):
        raw = b'```text\n[A](../../src/a.rs)\n```\n\n`[A](../../src/a.rs)`\n'
        captured, provenance = graph.capture_doc_sources({'a.md': raw}, rows({'khan/src/a.rs': b'x'}), lambda *args: self.fail('code text captured'))
        self.assertEqual(captured['a.md'], raw)
        self.assertEqual(provenance['references'], [])

    def test_inventory_file_count_source_and_output_budgets(self):
        sources = {'khan/src/a.rs': b'x' * 100}
        files = {'a.md': b'[A](../../src/a.rs)\n'}
        with patch.object(graph, 'FILE_LIMIT', 50):
            self.assertRaisesRegex(ValueError, 'bounded bytes', graph.capture_doc_sources, files, rows(sources), lambda *args: sources['khan/src/a.rs'])
        with patch.object(graph, 'TOTAL_LIMIT', 80):
            self.assertRaisesRegex(ValueError, 'source byte budget', graph.capture_doc_sources, files, rows(sources), lambda *args: sources['khan/src/a.rs'])
        with patch.object(graph, 'TOTAL_LIMIT', 200):
            self.assertRaisesRegex(ValueError, 'output byte', graph.capture_doc_sources, files, rows(sources), lambda *args: sources['khan/src/a.rs'])
        with patch.object(graph, 'COUNT_LIMIT', 1):
            self.assertRaisesRegex(ValueError, 'output byte or count', graph.capture_doc_sources, files, rows(sources), lambda *args: sources['khan/src/a.rs'])
        with patch.object(graph, 'LINK_LIMIT', 0):
            self.assertRaisesRegex(ValueError, 'reference budget', graph.capture_doc_sources, files, rows(sources), lambda *args: self.fail('budget not precharged'))
        with patch.object(graph, 'INVENTORY_LIMIT', 1):
            self.assertRaisesRegex(ValueError, 'inventory byte budget', graph.capture_doc_sources, files, rows(sources), lambda *args: self.fail('budget not precharged'))

    def test_collision_refuses_overwriting_curated_page(self):
        raw = b'x'
        files = {'a.md': b'[A](../../src/a.rs)\n', 'source-snapshots/' + sha(raw) + '.md': b'# Existing\n'}
        self.assertRaisesRegex(ValueError, 'collides', graph.capture_doc_sources, files, rows({'khan/src/a.rs': raw}), lambda *args: raw)


class FrozenStore(unittest.TestCase):
    def test_cas_authentication_before_copy_and_unchanged_old_report(self):
        raw = b'// historical source\n'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / sha(raw)).write_bytes(raw)
            files = {'a.md': b'[A](../../src/a.rs)\n',
                     'run-evidence.json': b'{"identity_kind":"old"}\n',
                     'examples.json': b'{"opaque":"historical-report-bytes"}\n'}
            provider = lambda path, digest: graph.read_frozen_file(root, digest)
            captured, provenance = graph.capture_doc_sources(files, rows({'khan/src/a.rs': raw}), provider)
            self.assertEqual(captured['run-evidence.json'], files['run-evidence.json'])
            self.assertEqual(captured['examples.json'], files['examples.json'])
            (root / sha(raw)).write_bytes(b'current wrong source')
            self.assertRaisesRegex(ValueError, 'SHA-256 mismatch', graph.capture_doc_sources,
                                  files, rows({'khan/src/a.rs': raw}), provider)
            self.assertEqual(len(provenance['snapshots']), 1)

    def test_symlink_file_directory_root_and_oversize_never_read(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'real').mkdir()
            (root / 'real/a').write_bytes(b'source')
            (root / 'file').symlink_to(root / 'real/a')
            (root / 'link').symlink_to(root / 'real', target_is_directory=True)
            for base, path in [(root, 'file'), (root, 'link/a'), (root / 'link', 'a')]:
                with self.subTest(base=base, path=path):
                    self.assertRaises((ValueError, OSError), graph.read_frozen_file, base, path)
            self.assertEqual(graph.read_frozen_file(root, 'real/a'), b'source')
            with patch.object(graph.os, 'read', side_effect=AssertionError('oversize file read')):
                self.assertRaisesRegex(ValueError, 'bounded regular', graph.read_frozen_file,
                                      root, 'real/a', max_bytes=5)
            for path in ['../real/a', '/real/a', 'real/./a', 'real\\a']:
                self.assertRaises(ValueError, graph.read_frozen_file, root, path)

    def test_growth_and_replacement_during_read_refuse_snapshot(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'a'
            source.write_bytes(b'old')
            original_read = os.read
            changed = False
            def mutate(fd, count):
                nonlocal changed
                data = original_read(fd, count)
                if not changed:
                    changed = True
                    source.write_bytes(b'grown current file')
                return data
            with patch.object(graph.os, 'read', side_effect=mutate):
                self.assertRaisesRegex(ValueError, 'changed during bounded read', graph.read_frozen_file, root, 'a')
            source.write_bytes(b'old')
            changed = False
            def replace(fd, count):
                nonlocal changed
                data = original_read(fd, count)
                if not changed:
                    changed = True
                    source.unlink()
                    source.symlink_to(root / 'outside')
                return data
            with patch.object(graph.os, 'read', side_effect=replace):
                self.assertRaisesRegex(ValueError, 'changed during bounded read', graph.read_frozen_file, root, 'a')


class CurrentInputCapture(unittest.TestCase):
    def test_declared_pins_and_source_bytes_are_frozen_before_export(self):
        spec = importlib.util.spec_from_file_location('docgraph_exporter', HERE / 'export_docs.py')
        exporter = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(exporter)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ['src', 'runtime', 'bootstrap']:
                (root / name).mkdir()
            for name in ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml']:
                (root / name).write_bytes(b'fixed')
            (root / 'src/a.rs').write_bytes(b'// frozen source\n')
            (root / 'hip-abi-inputs.json').write_bytes(b'{"hip":"frozen"}\n')
            (root / 'bootstrap/pins.json').write_bytes(b'{"llvm":"frozen"}\n')
            frozen = {}
            with patch.object(exporter, 'CORE', root):
                before = exporter.sources(local_source_v2=True, captured=frozen)
                self.assertIn('khan/hip-abi-inputs.json', frozen)
                self.assertIn('khan/bootstrap/pins.json', frozen)
                for row in before:
                    self.assertEqual(row['sha256'], sha(frozen[row['path']]))
                self.assertEqual(before, exporter.sources(local_source_v2=True))
                (root / 'src/a.rs').write_bytes(b'// current source, not old source\n')
                self.assertNotEqual(before, exporter.sources(local_source_v2=True))
                captured, provenance = graph.capture_doc_sources(
                    {'a.md': b'[A](../../src/a.rs)\n[HIP](../../hip-abi-inputs.json)\n[Pins](../../bootstrap/pins.json)\n'},
                    before, lambda path, digest: frozen[path])
                self.assertEqual(len(provenance['snapshots']), 3)
                rendered = '\n'.join(FrozenDocGraph().render(captured).values())
                self.assertIn('// frozen source', rendered)
                self.assertNotIn('// current source', rendered)
                (root / 'hip-abi-inputs.json').unlink()
                (root / 'hip-abi-inputs.json').symlink_to(root / 'Cargo.toml')
                self.assertRaises((OSError, ValueError), exporter.sources, local_source_v2=True)


if __name__ == '__main__':
    unittest.main()
