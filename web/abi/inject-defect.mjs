#!/usr/bin/env node
// Rewrite a Wasm file in place with one named defect from release-mutants.mjs (SIMPLE_DEFECTS). The CLI release-gate tests put a
// `clang` shim that calls this after the real link, so `khan build` is exercised on a genuinely defective linker output.
//   node web/abi/inject-defect.mjs <file.wasm> <defect>
import {readFileSync, writeFileSync} from 'node:fs';
import {SIMPLE_DEFECTS, injectDefect} from './release-mutants.mjs';

const [file, defect] = process.argv.slice(2);
if (!file || !SIMPLE_DEFECTS[defect]) { console.error(`usage: inject-defect.mjs <file.wasm> <${Object.keys(SIMPLE_DEFECTS).join('|')}>`); process.exit(2); }
writeFileSync(file, injectDefect(new Uint8Array(readFileSync(file)), defect));
