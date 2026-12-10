import {test} from 'node:test';
import assert from 'node:assert/strict';
import {pinnedToolErrors} from './support.mjs';

const policy = {tools: {clang: '23.1.7', 'wasm-ld': '23.1.7'}};
const reports = {clang: 'clang version 23.1.7 (https://github.com/llvm/llvm-project 6532c21)\nTarget: x86_64', 'wasm-ld': 'LLD 23.1.7'};

test('the pinned LLVM tools are accepted and a different version, a prefix-sharing version or a missing tool is a named prerequisite error', () => {
  assert.deepEqual(pinnedToolErrors(policy, ['clang', 'wasm-ld'], tool => reports[tool]), []);
  assert.deepEqual(pinnedToolErrors(policy, ['wasm-ld'], () => 'LLD 22.1.8'), ['wasm-ld 23.1.7 is required but `wasm-ld --version` reports: LLD 22.1.8']);
  assert.equal(pinnedToolErrors(policy, ['wasm-ld'], () => 'LLD 23.1.70').length, 1, '23.1.70 is not 23.1.7');
  assert.equal(pinnedToolErrors(policy, ['wasm-ld'], () => 'LLD 123.1.7').length, 1, '123.1.7 is not 23.1.7');
  assert.deepEqual(pinnedToolErrors(policy, ['clang'], () => undefined), ['clang 23.1.7 is required but `clang --version` could not be run']);
  assert.deepEqual(pinnedToolErrors(policy, ['lld'], () => 'x'), ['ci/policy.json pins no version for lld']);
});
