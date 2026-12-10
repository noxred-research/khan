import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {spawn} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createHash} from 'node:crypto';
import {compilerPath} from './support.mjs';

// Like tests/owning_wasm.rs, pin one executable before emitting artifacts.
// KHAN_WASM_TEST_CLI supports Cargo targets outside target/debug.
export function createCliFixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'khan-partial-wasm-'));
  const source = compilerPath();
  const cli = path.join(root, 'compiler');
  try {
    const bytes = fs.readFileSync(source);
    fs.writeFileSync(cli, bytes, {mode: fs.statSync(source).mode});
    const hash = value => createHash('sha256').update(value).digest('hex');
    assert.equal(hash(fs.readFileSync(cli)), hash(bytes));
    fs.mkdirSync(path.join(root, 'artifacts'));
  } catch (error) {
    fs.rmSync(root, {recursive:true, force:true});
    throw error;
  }
  function run(compiler, args) {
    return new Promise((resolve, reject) => {
      const child = spawn(compiler, args, {cwd:root});
      let stdout = '', stderr = '', size = 0, failure;
      const timer = setTimeout(() => {
        failure = new Error('compiler fixture exceeded 30 second deadline');
        child.kill('SIGKILL');
      }, 30000);
      const collect = field => chunk => {
        size += chunk.byteLength;
        if (size > 1048576) {
          failure = new Error('compiler fixture exceeded one MiB output budget');
          child.kill('SIGKILL');
          return;
        }
        if (field === 'stdout') stdout += chunk; else stderr += chunk;
      };
      child.stdout.on('data', collect('stdout'));
      child.stderr.on('data', collect('stderr'));
      child.on('error', error => {clearTimeout(timer); reject(error);});
      child.on('close', status => {
        clearTimeout(timer);
        if (failure) reject(failure); else resolve({status, stdout, stderr});
      });
    });
  }
  return {root, cli, run, cleanup:() => fs.rmSync(root, {recursive:true, force:true})};
}
