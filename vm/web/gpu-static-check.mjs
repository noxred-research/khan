// Static structural checks over emitted common32 GPU VM WGSL (P012-T04). Pure text analysis: no GPU, no imports.
// The interpreter loop must run a uniform, uniform-buffer-bounded trip count with no collective operation, no early exit and no
// `return`, so a lane that halts or faults still executes every remaining tick as padding and never diverges at a collective.
const COLLECTIVE = /\b(?:workgroupBarrier|storageBarrier|textureBarrier|workgroupUniformLoad|subgroup[A-Za-z0-9_]*|num_subgroups|quad[A-Z][A-Za-z0-9_]*|textureSample[A-Za-z0-9_]*|textureGather[A-Za-z0-9_]*|dpdx[A-Za-z0-9_]*|dpdy[A-Za-z0-9_]*|fwidth[A-Za-z0-9_]*)\b|\bvar\s*<\s*workgroup\s*>|\benable\s+subgroups|\brequires\b/;
const EXITS = /\b(?:return|discard|break|continue)\b/;
const LOOP_HEADER = /for\s*\(\s*var\s+tick\s*=\s*0u\s*;\s*tick\s*<\s*slots\s*;\s*tick\s*\+=\s*1u\s*\)/;
const SLOTS = /let\s+slots\s*=\s*min\(\s*parameter\(7u\)\s*,\s*parameter\(6u\)\s*\)\s*;/;

export function stripComments(code) {
  return code.replace(/\/\*[\s\S]*?\*\//g, match => match.replace(/[^\n]/g, ' ')).replace(/\/\/[^\n]*/g, match => ' '.repeat(match.length));
}
function matchBrace(code, open) {
  let depth = 0;
  for (let i = open; i < code.length; i++) {
    if (code[i] === '{') depth++;
    else if (code[i] === '}' && --depth === 0) return i;
  }
  return -1;
}
function lineOf(code, index) { return code.slice(0, index).split('\n').length; }

/** Returns {ok, findings, facts}. Every finding names the rule, the 1-based line and the offending text. */
export function checkVmWgsl(source) {
  const code = stripComments(source), findings = [];
  const finding = (rule, index, text) => findings.push({rule, line: lineOf(code, index), text: text.trim().slice(0, 80)});
  const global = new RegExp(COLLECTIVE.source, 'g');
  for (const match of code.matchAll(global)) finding('collective-or-workgroup-sharing-in-module', match.index, match[0]);
  const entry = /@compute\s+@workgroup_size\(\s*1\s*\)\s*fn\s+khan_vm\s*\(/.exec(code);
  if (!entry) { finding('entry-point-shape', 0, 'expected `@compute @workgroup_size(1) fn khan_vm(`'); return {ok: false, findings, facts: {}}; }
  const entryOpen = code.indexOf('{', entry.index), entryClose = matchBrace(code, entryOpen);
  if (entryClose < 0) { finding('entry-point-shape', entry.index, 'unbalanced braces'); return {ok: false, findings, facts: {}}; }
  const entryBody = code.slice(entryOpen, entryClose + 1);
  const exits = new RegExp(EXITS.source, 'g');
  for (const match of entryBody.matchAll(exits)) finding('return-or-exit-in-entry-point', entryOpen + match.index, match[0]);
  const headers = [...entryBody.matchAll(/\bfor\s*\(\s*var\s+tick\b/g)];
  if (headers.length !== 1) finding('single-interpreter-loop', entryOpen, `found ${headers.length} tick loops`);
  const loopStart = headers[0] ? entryOpen + headers[0].index : -1;
  let loop = null;
  if (loopStart >= 0) {
    const header = LOOP_HEADER.exec(code.slice(loopStart));
    if (!header || header.index !== 0) finding('uniform-trip-count-header', loopStart, code.slice(loopStart, loopStart + 80));
    const open = code.indexOf('{', loopStart), close = matchBrace(code, open);
    if (close < 0) finding('interpreter-loop-shape', loopStart, 'unbalanced braces');
    else {
      loop = {start: lineOf(code, open), end: lineOf(code, close), body: code.slice(open, close + 1)};
      for (const match of loop.body.matchAll(exits)) finding('return-or-exit-in-interpreter-loop', open + match.index, match[0]);
      for (const match of loop.body.matchAll(global)) finding('collective-in-interpreter-loop', open + match.index, match[0]);
      if (/\b(?:loop|while)\b/.test(loop.body)) finding('nested-unbounded-loop-in-interpreter-loop', open, 'loop/while');
      const slots = SLOTS.exec(entryBody);
      if (!slots || entryOpen + slots.index > loopStart) finding('trip-count-from-launch-uniform', loopStart, 'slots must be `min(parameter(7u), parameter(6u))` before the loop');
    }
  }
  return {ok: findings.length === 0, findings, facts: {entryLine: lineOf(code, entry.index), loopLines: loop ? [loop.start, loop.end] : null, loopBodyBytes: loop?.body.length ?? 0, nestedLoops: loop ? (loop.body.match(/\bfor\s*\(/g) ?? []).length : null}};
}

/** In-memory mutations of known-good WGSL; each must be flagged. Nothing on disk is touched. */
export function staticCheckMutations(source) {
  const marker = 'let old_pc = s.header[12];';
  const header = 'for (var tick = 0u; tick < slots; tick += 1u) {';
  const insert = text => source.replace(marker, `${marker}\n${text}`);
  const expect = (id, code, rule) => ({id, code, rule});
  const out = [
    expect('barrier-in-loop', insert('workgroupBarrier();'), 'collective-in-interpreter-loop'),
    expect('storage-barrier-in-loop', insert('storageBarrier();'), 'collective-in-interpreter-loop'),
    expect('subgroup-op-in-loop', insert('let _sg = subgroupAdd(1u);'), 'collective-in-interpreter-loop'),
    expect('texture-sample-in-loop', insert('let _ts = textureSample(t, smp, vec2<f32>(0.0));'), 'collective-in-interpreter-loop'),
    expect('return-in-loop', insert('if (old_pc == 0xffffffffu) { return; }'), 'return-or-exit-in-interpreter-loop'),
    expect('break-in-loop', insert('if (old_pc == 0xffffffffu) { break; }'), 'return-or-exit-in-interpreter-loop'),
    expect('continue-in-loop', insert('if (old_pc == 0xffffffffu) { continue; }'), 'return-or-exit-in-interpreter-loop'),
    expect('discard-in-loop', insert('if (old_pc == 0xffffffffu) { discard; }'), 'return-or-exit-in-interpreter-loop'),
    expect('data-dependent-trip-count', source.replace(header, 'for (var tick = 0u; tick < s.header[17]; tick += 1u) {'), 'uniform-trip-count-header'),
    expect('early-return-before-loop', source.replace('let lane = id.x;', 'let lane = id.x;\nif (lane >= parameter(5u)) { return; }'), 'return-or-exit-in-entry-point'),
    expect('workgroup-shared-memory', `var<workgroup> shared_scratch:array<u32,4>;\n${source}`, 'collective-or-workgroup-sharing-in-module'),
    expect('subgroups-extension', `enable subgroups;\n${source}`, 'collective-or-workgroup-sharing-in-module'),
  ];
  for (const row of out) if (row.code === source) throw new Error(`static-check mutation ${row.id} did not change the source`);
  return out;
}
