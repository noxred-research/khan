import test from 'node:test';
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {loadTransposePackage, transposePackageData} from '../transpose-package.mjs';
import {compilerFixture, packageFor} from './transpose-fixture.mjs';
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const encode = value => new TextEncoder().encode(value);
async function rejectText(text) {
  const bytes = encode(text);
  await assert.rejects(loadTransposePackage(bytes, {sha256: sha(bytes)}), {code: 'TRANSPOSE_SCHEMA'});
}

test('forged public metadata cannot mint executable package authority', async () => {
  const handle = await packageFor(2, 3);
  assert.throws(() => transposePackageData({...handle}), {code: 'TRANSPOSE_PACKAGE'});
});

test('digest, canonical UTF-8 and closed compiler interface reject alternate representations', async () => {
  const {bytes, sha256} = await compilerFixture(2, 3), text = new TextDecoder().decode(bytes);
  await assert.rejects(loadTransposePackage(bytes), {code: 'TRANSPOSE_DIGEST'});
  await assert.rejects(loadTransposePackage(bytes, {sha256: '0'.repeat(64)}), {code: 'TRANSPOSE_DIGEST'});
  for (const alternate of ['\ufeff' + text, text.trim(), ' ' + text, text + '\n', text.replace('"schemaVersion":1', '"schemaVersion":1,"schemaVersion":1'), JSON.stringify(JSON.parse(text), null, 2) + '\n']) await rejectText(alternate);
  const invalidUtf8 = new Uint8Array([0xff]);
  await assert.rejects(loadTransposePackage(invalidUtf8, {sha256: sha(invalidUtf8)}), {code: 'TRANSPOSE_SCHEMA'});
  for (const mutate of [
    value => {value.extra = true;}, value => {value.reflection.profile = 'elementwise-wgsl-0';},
    value => {value.wgsl += '\n';}, value => {value.reflection.bindings[0].access = 'read_write';},
    value => {value.reflection.uniformWords[2] = 1;}, value => {value.reflection.sharedBytes = 288;},
    value => {value.reflection.requiredLimits.maxComputeWorkgroupStorageSize = 288;},
    value => {value.reflection.shape = [524281, 0];}, value => {value.reflection.shape = [1048576, 1];},
    value => {value.reflection.shape = [1025, 1024];}, value => {value.reflection.privatePeakBytes = 0;},
    value => {value.reflection.fault.decoder = 'key=output-index';}, value => {value.reflection.totalPhysicalBytes = 0;},
  ]) {const value = JSON.parse(text); mutate(value); await rejectText(JSON.stringify(value) + '\n');}
});

test('intrinsic byte admission forbids proxies, subclasses, shared storage and forged extent hooks', async () => {
  const {bytes, sha256} = await compilerFixture(2, 3);
  class Derived extends Uint8Array {}
  const shared = new Uint8Array(new SharedArrayBuffer(bytes.length)); shared.set(bytes);
  const disguisedBuffer = new SharedArrayBuffer(bytes.length);
  const disguised = new Uint8Array(disguisedBuffer); disguised.set(bytes);
  Object.setPrototypeOf(disguisedBuffer, ArrayBuffer.prototype);
  for (const value of [new Derived(bytes), new Proxy(bytes, {}), shared, disguised, Object.create(Uint8Array.prototype), bytes.buffer, [1, 2]]) {
    await assert.rejects(loadTransposePackage(value, {sha256}), {code: 'TRANSPOSE_SCHEMA'});
  }
  const huge = new Uint8Array(16385);
  Object.defineProperties(huge, {byteLength: {value: bytes.length}, buffer: {value: bytes.buffer}, byteOffset: {value: 0}});
  await assert.rejects(loadTransposePackage(huge, {sha256}), {code: 'TRANSPOSE_SCHEMA'});
});
