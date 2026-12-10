import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {compilerFixture, packageFor} from './collective-dag-fixture.mjs';
import {loadCollectiveDagPackage, collectiveDagPackageData} from '../collective-dag-package.mjs';
import {loadCollectivePackage, collectivePackageData} from '../collective-package.mjs';
import {kernelPackageData} from '../kernel-package.mjs';

const sha = input => createHash('sha256').update(input).digest('hex');
const encode = value => new TextEncoder().encode(JSON.stringify(value) + '\n');
async function rejectBytes(input, code = 'COLLECTIVE_DAG_SCHEMA') {
  await assert.rejects(loadCollectiveDagPackage(input, {sha256: sha(input)}), {code});
}
async function mutateFixture(operation, length, mutate) {
  const fixture = await compilerFixture(operation, length);
  const parsed = JSON.parse(new TextDecoder().decode(fixture.bytes));
  mutate(parsed);
  await rejectBytes(encode(parsed));
}

// These tests consume actual Rust artifacts, never a second reflection/shader fixture implementation.
test('compiler boundary packages admit exact deterministic schedules and full reserved peaks', async () => {
  for (const operation of ['reduce', 'scan']) {
    for (const length of [0, 1, 63, 64, 65, 4095, 4096, 4097, 262145]) {
      const artifact = await compilerFixture(operation, length);
      const handle = await loadCollectiveDagPackage(artifact.bytes, {sha256: artifact.sha256});
      const {reflection: r, codes, shaders, entryPoints} = collectiveDagPackageData(handle);
      assert.equal(r.operation, operation); assert.equal(r.logicalLength, length);
      assert.equal(r.outputLength, operation === 'reduce' ? 1 : length);
      assert.equal(handle.snapshot().sha256, sha(artifact.bytes));
      const scratch = r.resources.filter(resource => resource.role === 'scratch');
      assert.equal(r.scratchBytes, scratch.reduce((sum, resource) => sum + resource.elements * 4, 0));
      const fillOnly = operation === 'reduce' && length === 0;
      assert.equal(r.privateBytes, r.passes.length === 0 ? 0 : fillOnly ? 12 : r.scratchBytes + 24 + r.outputLength * 4);
      assert.equal(r.privateResources, r.passes.length === 0 ? 0 : fillOnly ? 3 : scratch.length + 4);
      const writers = new Map(), first = new Map(), last = new Map();
      for (const p of r.passes) {
        assert.equal(p.id, r.passes.indexOf(p));
        assert.equal(p.groups, p.kind === 'fill' ? 1 : Math.ceil(p.length / 64));
        const expected = [...new Set([...p.reads, ...p.writes].map(a => writers.get(a.resource)).filter(id => id !== undefined))].sort((a, b) => a - b);
        assert.deepEqual(p.dependencies, expected);
        for (const access of [...p.reads, ...p.writes]) {
          assert.equal(access.start, 0);
          assert.equal(access.count, r.resources[access.resource].elements);
          if (!first.has(access.resource)) first.set(access.resource, p.id);
          last.set(access.resource, p.id);
        }
        for (const write of p.writes) writers.set(write.resource, p.id);
      }
      for (const resource of r.resources) {
        assert.equal(resource.firstPass, first.get(resource.id) ?? null);
        assert.equal(resource.lastPass, last.get(resource.id) ?? null);
      }
      assert.deepEqual(r.faultProtocol.sites, []); assert.equal(r.faultProtocol.keyCount, 0);
      if (operation === 'reduce') {
        assert.equal(r.passes.at(-1).output, 1);
        assert.equal(r.passes.at(-1).kind, length === 0 ? 'fill' : 'reduce');
        assert.ok(r.passes.every(p => p.kind === 'reduce' || p.kind === 'fill'));
      } else if (length === 0) {
        assert.equal(r.passes.length, 0); assert.equal(scratch.length, 0);
      } else {
        const top = r.passes.filter(p => p.kind === 'scanTop');
        assert.equal(top.length, 1); assert.equal(top[0].groups, 1); assert.equal(top[0].totals, null);
        assert.equal(r.passes.filter(p => p.kind === 'scan').length, r.passes.filter(p => p.kind === 'offset').length);
        assert.ok(r.passes.filter(p => p.kind === 'scan').every(p => p.groups > 1 && p.totals !== null));
        assert.equal(r.passes.at(-1).output, 1);
      }
    }
  }
});

test('loader owns input before hashing and exposes deeply frozen private-branded data', async () => {
  const fixture = await compilerFixture('scan', 4097);
  const input = new Uint8Array(fixture.bytes);
  const loading = loadCollectiveDagPackage(input, {sha256: fixture.sha256});
  input.fill(0);
  const handle = await loading, data = collectiveDagPackageData(handle);
  assert.equal(handle.code, undefined); assert.equal(handle.reflection, undefined);
  function frozen(value) {
    if (value && typeof value === 'object') {
      assert.ok(Object.isFrozen(value));
      for (const child of Object.values(value)) frozen(child);
    }
  }
  frozen(data); frozen(handle); frozen(handle.snapshot());
  assert.throws(() => { data.reflection.passes[0].groups = 1; }, TypeError);
  for (const fake of [{...handle}, Object.create(handle), {}, null, undefined]) {
    assert.throws(() => collectiveDagPackageData(fake), {code: 'COLLECTIVE_DAG_PACKAGE'});
  }
  assert.throws(() => collectivePackageData(handle), {code: 'COLLECTIVE_PACKAGE'});
  assert.throws(() => kernelPackageData(handle), {code: 'KERNEL_PACKAGE'});
  await assert.rejects(loadCollectivePackage(fixture.bytes, {sha256: fixture.sha256}), {code: 'COLLECTIVE_SCHEMA'});
});

test('digest authority is explicit, external and exact', async () => {
  const {bytes, sha256} = await compilerFixture('reduce', 65);
  for (const options of [undefined, {}, {sha256: sha256.toUpperCase()}, {sha256: '0'.repeat(64)}, {sha256: 1}]) {
    await assert.rejects(loadCollectiveDagPackage(bytes, options), {code: 'COLLECTIVE_DAG_DIGEST'});
  }
  const modified = new Uint8Array(bytes); modified[0] ^= 1;
  await assert.rejects(loadCollectiveDagPackage(modified, {sha256}), {code: 'COLLECTIVE_DAG_DIGEST'});
});

test('byte ceiling and byte ownership reject spoofing before materialization', async () => {
  const oversized = new Uint8Array(65537);
  Object.defineProperty(oversized, 'byteLength', {value: 1});
  await rejectBytes(oversized);
  let iterated = false;
  const impostor = Object.create(Uint8Array.prototype);
  Object.defineProperty(impostor, 'byteLength', {value: 1});
  impostor[Symbol.iterator] = function* () { iterated = true; yield 0; };
  await assert.rejects(loadCollectiveDagPackage(impostor, {sha256: '0'.repeat(64)}), {code: 'COLLECTIVE_DAG_SCHEMA'});
  assert.equal(iterated, false);
  for (const input of [new Uint8Array(), new Uint8Array([255]), new TextEncoder().encode('{'), new Uint8Array(new SharedArrayBuffer(8))]) {
    await rejectBytes(input);
  }
});

test('package byte admission rejects prototype-swizzled non-byte typed-array brands', async () => {
  const {bytes, sha256} = await compilerFixture('reduce', 1);
  const impostor = new Uint8ClampedArray(bytes);
  Object.setPrototypeOf(impostor, Uint8Array.prototype);
  await assert.rejects(loadCollectiveDagPackage(impostor, {sha256}), {code: 'COLLECTIVE_DAG_SCHEMA'});
});

test('canonical bytes reject alternate schemas, authorities, algorithms and forged fault sites', async () => {
  const mutations = [
    p => { p.schemaVersion = 1; }, p => { p.kind = 'khan-collective-package'; },
    p => { p.extra = true; }, p => { p.reflection.extra = true; },
    p => { p.reflection.profile = 'modulo-add-u32-w64-0'; },
    p => { p.reflection.operation = 'max'; }, p => { p.reflection.logicalLength = -1; },
    p => { p.reflection.logicalLength = 0.5; }, p => { p.reflection.logicalLength = 4194241; },
    p => { p.reflection.logicalLength = 4294967295; }, p => { p.reflection.outputLength++; },
    p => { p.reflection.workgroupSize[0] = 32; },
    p => { p.reflection.resources[0].role = 'mask'; }, p => { p.reflection.resources[2].elements++; },
    p => { p.reflection.resources[0].lastPass = null; },
    p => { p.reflection.passes.reverse(); }, p => { p.reflection.passes[1].dependencies = []; },
    p => { p.reflection.passes[0].reads[0].count--; }, p => { p.reflection.passes[0].writes[0].start = 1; },
    p => { p.reflection.passes[0].groups++; }, p => { p.reflection.passes[0].kind = 'reduce'; },
    p => { p.reflection.scratchBytes = 0; }, p => { p.reflection.privateBytes--; },
    p => { p.reflection.privateResources--; }, p => { p.reflection.requiredLimits.maxStorageBuffersPerShaderStage--; },
    p => { p.reflection.faultProtocol.initialValue = 0; }, p => { p.reflection.faultProtocol.keyCount = 1; },
    p => { p.reflection.faultProtocol.sites.push({class: 'NonCanonicalMask'}); },
    p => { p.reflection.numericContract = 'float'; }, p => { p.reflection.aliasPolicy = 'in-place'; },
    p => { p.wgsl.scan += '\n'; }, p => { delete p.wgsl.scanTop; },
  ];
  for (const mutate of mutations) await mutateFixture('scan', 4097, mutate);
  const artifact = await compilerFixture('reduce', 1);
  const text = new TextDecoder().decode(artifact.bytes);
  for (const variant of [text.trimEnd(), text + '\n', text.replace('{', '{"schemaVersion":2,'), '\ufeff' + text]) {
    await rejectBytes(new TextEncoder().encode(variant));
  }
  await mutateFixture('reduce', 0, p => { p.reflection.passes = []; });
  await mutateFixture('scan', 0, p => { p.reflection.privateBytes = 24; });
  await mutateFixture('scan', 1, p => { p.reflection.passes[0].kind = 'scan'; p.reflection.passes[0].totals = 0; });
});

test('structural source and old-package labels never gain DAG authority', async () => {
  for (const kind of ['KhanKernelPackage', 'KhanCollectivePackage', 'CheckedProgram', 'KhanCollectiveDagPackage']) {
    assert.throws(() => collectiveDagPackageData(Object.freeze({kind, snapshot: () => ({})})), {code: 'COLLECTIVE_DAG_PACKAGE'});
  }
  const handle = await packageFor('reduce', 1);
  assert.equal(collectiveDagPackageData(handle).reflection.logicalLength, 1);
});
