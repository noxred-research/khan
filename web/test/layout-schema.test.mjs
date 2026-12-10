import test from 'node:test';
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {
  LAYOUT_SCHEMA_VERSION, arrayLengthFor, bindingSizeFor, LayoutError, canonicalJson, generateSchema, layoutArtifact, layoutOf, layoutTable, leavesOf, packLayout, probeShader, sampleValue, unpackLayout, wgslStructs,
} from '../layout-schema.mjs';

const schema = (space, structs, root = structs.at(-1).name) => ({schema: LAYOUT_SCHEMA_VERSION, space, root, structs});
const table = (s) => layoutTable(layoutOf(s));
const member = (t, struct, name) => table(t).structs.find(x => x.name === struct).members.find(m => m.name === name);
const code = (fn) => { try { fn(); } catch (error) { if (error instanceof LayoutError) return error.code; throw error; } return 'ok'; };

test('offsets, sizes and alignments match hand-computed WGSL structure layout', () => {
  // Every expected number below is worked out from the WGSL alignment/size rules, not read from the module.
  const g1 = schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}, {name: 'b', type: {vec: 3, of: 'f32'}}, {name: 'c', type: 'f32'}]}]);
  assert.deepEqual(table(g1).structs[0].members.map(m => m.offset), [0, 16, 28]);
  assert.deepEqual([table(g1).size, table(g1).align], [32, 16]);

  const g2 = schema('storage', [{name: 'S', members: [{name: 'a', type: 'u32'}, {name: 'b', type: {vec: 2, of: 'f32'}}, {name: 'c', type: {vec: 3, of: 'i32'}}, {name: 'd', type: 'f32'}, {name: 'e', type: {array: {vec: 3, of: 'f32'}, count: 2}}]}]);
  assert.deepEqual(table(g2).structs[0].members.map(m => [m.offset, m.size]), [[0, 4], [8, 8], [16, 12], [28, 4], [32, 32]]);
  assert.equal(table(g2).size, 64);

  // Nested struct: tightly packed in storage, 16-aligned and 16-sized in uniform (explicit @align/@size emitted).
  const inner = {name: 'Inner', members: [{name: 'a', type: 'f32'}, {name: 'b', type: 'f32'}]};
  const outer = {name: 'Outer', members: [{name: 'x', type: 'f32'}, {name: 'in', type: {struct: 'Inner'}}, {name: 'y', type: 'f32'}]};
  assert.deepEqual(table(schema('storage', [inner, outer])).structs[1].members.map(m => m.offset), [0, 4, 12]);
  assert.equal(table(schema('storage', [inner, outer])).size, 16);
  const uniform = table(schema('uniform', [inner, outer])).structs[1];
  // The trailing 12 bytes of padding are stated on the last member, so every validator sees a 48-byte struct.
  assert.deepEqual(uniform.members.map(m => [m.offset, m.size]), [[0, 4], [16, 16], [32, 16]]);
  assert.deepEqual(uniform.members[2].attributes, {size: 16});
  assert.deepEqual(uniform.members[1].attributes, {align: 16, size: 16});
  assert.equal(table(schema('uniform', [inner, outer])).size, 48);
  assert.match(wgslStructs(layoutOf(schema('uniform', [inner, outer]))), /@align\(16\) @size\(16\) in: Inner,/);

  // Matrices: column stride is the column vector alignment rounded size.
  const mats = schema('storage', [{name: 'M', members: [{name: 'm3', type: {mat: [3, 3]}}, {name: 't', type: 'f32'}, {name: 'm2', type: {mat: [2, 2]}}, {name: 'm43', type: {mat: [4, 3]}}]}]);
  assert.deepEqual(table(mats).structs[0].members.map(m => [m.offset, m.size, m.align]), [[0, 48, 16], [48, 4, 4], [56, 16, 8], [80, 64, 16]]);

  // Runtime array: offset by element alignment; the minimum binding holds one element.
  const dynamic = layoutOf(schema('storage', [{name: 'D', members: [{name: 'n', type: 'u32'}, {name: 'items', type: {array: {vec: 4, of: 'f32'}, count: null}}]}]));
  assert.deepEqual(dynamic.runtimeArray, {offset: 16, stride: 16, element: 'vec4<f32>'});
  assert.equal(dynamic.minBindingSize, 32);
  // The minimum binding rounds the one-element size up to the structure alignment (16): offset 4 + stride 4 -> 16.
  const narrow = layoutOf(schema('storage', [{name: 'N', members: [{name: 'v', type: {vec: 4, of: 'f32'}}, {name: 'xs', type: {array: 'u32', count: null}}]}]));
  assert.deepEqual([narrow.runtimeArray.offset, narrow.runtimeArray.stride, narrow.minBindingSize], [16, 4, 32]);
  assert.deepEqual([bindingSizeFor(narrow, 0), bindingSizeFor(narrow, 4), bindingSizeFor(narrow, 20), arrayLengthFor(narrow, 32)], [32, 32, 96, 4]);
  // Array stride rounds the element size up to its alignment.
  const strided = table(schema('storage', [{name: 'A', members: [{name: 'v', type: {array: {vec: 3, of: 'f32'}, count: 3}}, {name: 'w', type: {array: 'u32', count: 3}}]}]));
  assert.deepEqual(strided.structs[0].members.map(m => [m.offset, m.size]), [[0, 48], [48, 12]]);
});

test('every rejection has a stable code, including 8-byte scalars', () => {
  const one = (type, space = 'storage') => schema(space, [{name: 'S', members: [{name: 'a', type}]}]);
  assert.equal(code(() => layoutOf(one('f64'))), 'LAYOUT_SCALAR_64');
  assert.equal(code(() => layoutOf(one('i64'))), 'LAYOUT_SCALAR_64');
  assert.equal(code(() => layoutOf(one('u64'))), 'LAYOUT_SCALAR_64');
  assert.equal(code(() => layoutOf(one({vec: 2, of: 'f64'}))), 'LAYOUT_SCALAR_64');
  assert.equal(code(() => layoutOf(one('bool'))), 'LAYOUT_NOT_HOST_SHAREABLE');
  for (const small of ['f16', 'i8', 'u8', 'i16', 'u16']) assert.equal(code(() => layoutOf(one(small))), 'LAYOUT_UNSUPPORTED_SCALAR');
  assert.equal(code(() => layoutOf(one('string'))), 'LAYOUT_UNKNOWN_TYPE');
  assert.equal(code(() => layoutOf(one({vec: 5, of: 'f32'}))), 'LAYOUT_UNKNOWN_TYPE');
  assert.equal(code(() => layoutOf(one({mat: [1, 4]}))), 'LAYOUT_UNKNOWN_TYPE');
  assert.equal(code(() => layoutOf(one({array: 'f32', count: 0}))), 'LAYOUT_ARRAY_COUNT');
  assert.equal(code(() => layoutOf(one({array: 'f32', count: 70000}))), 'LAYOUT_ARRAY_COUNT');
  assert.equal(code(() => layoutOf(one({array: {array: 'f32', count: 2}, count: 2}))), 'LAYOUT_NESTED_ARRAY');
  assert.equal(code(() => layoutOf(one({array: 'f32', count: 3}, 'uniform'))), 'LAYOUT_UNIFORM_ARRAY_STRIDE');
  assert.equal(code(() => layoutOf(one({array: {vec: 2, of: 'f32'}, count: 3}, 'uniform'))), 'LAYOUT_UNIFORM_ARRAY_STRIDE');
  assert.equal(code(() => layoutOf(one({array: 'f32', count: null}, 'uniform'))), 'LAYOUT_RUNTIME_ARRAY_UNIFORM');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: [{name: 'a', type: {array: 'f32', count: null}}, {name: 'b', type: 'f32'}]}]))), 'LAYOUT_RUNTIME_ARRAY_POSITION');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'In', members: [{name: 'a', type: {array: 'f32', count: null}}]}, {name: 'S', members: [{name: 'x', type: {struct: 'In'}}]}]))), 'LAYOUT_RUNTIME_ARRAY_POSITION');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: []}]))), 'LAYOUT_EMPTY_STRUCT');
  for (const name of ['struct', 'array', 'vec3', '__x', '1a', 'a-b', 'f32', 'x'.repeat(65)]) assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: [{name, type: 'f32'}]}]))), 'LAYOUT_NAME', name);
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}, {name: 'a', type: 'f32'}]}]))), 'LAYOUT_DUPLICATE');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: [{name: 'a', type: {struct: 'Later'}}]}, {name: 'Later', members: [{name: 'b', type: 'f32'}]}], 'Later'))), 'LAYOUT_UNDEFINED_STRUCT');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'Unused', members: [{name: 'a', type: 'f32'}]}, {name: 'S', members: [{name: 'b', type: 'f32'}]}]))), 'LAYOUT_UNUSED_STRUCT');
  assert.equal(code(() => layoutOf(schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}]}], 'Nope'))), 'LAYOUT_ROOT');
  assert.equal(code(() => layoutOf({...schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}]}]), schema: 'khan-layout-v0'})), 'LAYOUT_VERSION');
  assert.equal(code(() => layoutOf({...schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}]}]), space: 'workgroup'})), 'LAYOUT_SPACE');
  assert.equal(code(() => layoutOf({...schema('storage', [{name: 'S', members: [{name: 'a', type: 'f32'}]}]), extra: 1})), 'LAYOUT_SCHEMA');
  assert.equal(code(() => layoutOf(null)), 'LAYOUT_SCHEMA');
  assert.equal(code(() => layoutOf(schema('uniform', [{name: 'S', members: [{name: 'a', type: {array: {vec: 4, of: 'f32'}, count: 5000}}]}]))), 'LAYOUT_SIZE');
});

test('the packer writes exactly the table offsets and is inverted by the unpacker', () => {
  const s = schema('storage', [
    {name: 'Inner', members: [{name: 'a', type: 'f32'}, {name: 'b', type: {vec: 3, of: 'i32'}}]},
    {name: 'P', members: [{name: 'x', type: 'u32'}, {name: 'in', type: {struct: 'Inner'}}, {name: 'm', type: {mat: [2, 3]}}, {name: 'arr', type: {array: {struct: 'Inner'}, count: 2}}, {name: 'tail', type: {array: 'u32', count: null}}]},
  ]);
  const layout = layoutOf(s);
  const value = {x: 7, in: {a: 1.5, b: [-1, 2, 3]}, m: [[1, 2, 3], [4, 5, 6]], arr: [{a: 0.25, b: [4, 5, 6]}, {a: -2, b: [7, 8, 9]}], tail: [10, 11, 12]};
  const bytes = packLayout(layout, value, {runtimeCount: 3});
  assert.equal(bytes.byteLength, bindingSizeFor(layout, 3));
  assert.equal(arrayLengthFor(layout, bytes.byteLength) >= 3, true, 'arrayLength follows the binding size, never below the element count');
  assert.deepEqual(unpackLayout(layout, bytes, {runtimeCount: 3}), value);
  const view = new DataView(bytes.buffer);
  const member = (struct, name) => layout.structs.find(x => x.name === struct).members.find(m => m.name === name);
  assert.equal(view.getUint32(member('P', 'x').offset, true), 7);
  assert.equal(view.getFloat32(member('P', 'in').offset + member('Inner', 'a').offset, true), 1.5);
  assert.equal(view.getInt32(member('P', 'in').offset + member('Inner', 'b').offset + 8, true), 3);
  // Padding stays zero.
  const used = new Set(leavesOf(layout).flatMap(leaf => [leaf.offset, leaf.offset + 1, leaf.offset + 2, leaf.offset + 3]));
  for (let at = 0; at < layout.runtimeArray.offset; at++) if (!used.has(at)) assert.equal(bytes[at], 0, `padding byte ${at}`);
  assert.equal(code(() => packLayout(layout, {...value, x: -1}, {runtimeCount: 3})), 'LAYOUT_VALUE');
  assert.equal(code(() => packLayout(layout, {...value, tail: [1]}, {runtimeCount: 3})), 'LAYOUT_VALUE');
  assert.equal(code(() => packLayout(layout, {...value, extra: 1}, {runtimeCount: 3})), 'LAYOUT_VALUE');
  assert.equal(code(() => packLayout(layout, {x: 1}, {runtimeCount: 3})), 'LAYOUT_VALUE');
});

/** An independent, deliberately differently-shaped implementation of the WGSL size/alignment rules. */
function reference(space, defs, name) {
  const align16 = (a, n) => (n + a - 1) - ((n + a - 1) % a);
  const memo = new Map();
  const typeOf = t => {
    if (typeof t === 'string') return [4, 4];
    if (t.vec) return [t.vec === 2 ? 8 : t.vec === 3 ? 12 : 16, t.vec === 2 ? 8 : 16];
    if (t.mat) { const [a, sz] = t.mat[1] === 2 ? [8, 8] : [16, t.mat[1] === 3 ? 12 : 16]; return [t.mat[0] * align16(a, sz), a]; }
    if (t.array) { const [sz, a] = typeOf(t.array); return [(t.count ?? 1) * align16(a, sz), a]; }
    return structOf(t.struct);
  };
  const structOf = n => {
    if (memo.has(n)) return memo.get(n);
    let at = 0, a = 1;
    for (const m of defs.find(d => d.name === n).members) {
      let [sz, al] = typeOf(m.type);
      const isAgg = !!(m.type.struct || m.type.array);
      if (space === 'uniform' && isAgg) al = align16(16, al);
      if (space === 'uniform' && m.type.struct) sz = align16(16, sz);
      at = align16(al, at) + sz; a = Math.max(a, al);
    }
    const result = [align16(a, at), a]; memo.set(n, result); return result;
  };
  return structOf(name);
}

test('a seeded corpus of nested schemas agrees with an independent layout implementation', () => {
  let accepted = 0, rejected = 0, nested = 0;
  for (const space of ['storage', 'uniform']) {
    for (let seed = 1; seed <= 400; seed++) {
      const s = generateSchema(seed, {space, allowRuntime: false});
      let layout;
      try { layout = layoutOf(s); } catch (error) {
        assert.ok(error instanceof LayoutError && ['LAYOUT_UNIFORM_ARRAY_STRIDE'].includes(error.code), `${space}/${seed}: ${error.message}`); rejected++; continue;
      }
      accepted++;
      nested += s.structs.length > 1;
      const [size, align] = reference(space, s.structs, 'Root');
      assert.deepEqual([layout.size, layout.align], [size, align], `${space}/${seed}`);
      const bytes = packLayout(layout, sampleValue(layout, seed));
      assert.equal(bytes.byteLength, layout.size);
    }
  }
  assert.ok(accepted > 600 && nested > 300 && rejected < 400, `${accepted} accepted, ${nested} nested, ${rejected} rejected`);
});

test('layout artifacts are deterministic pure functions of the schema', async () => {
  const s = generateSchema(77, {space: 'storage', allowRuntime: true});
  const a = await layoutArtifact(s), b = await layoutArtifact(structuredClone(s));
  assert.equal(a.sha256, b.sha256);
  assert.equal(canonicalJson(a.table), canonicalJson(b.table));
  assert.equal(a.wgsl, b.wgsl);
  assert.match(a.sha256, /^[0-9a-f]{64}$/);
  const changed = structuredClone(s); changed.structs.at(-1).members[0].name = 'renamed';
  assert.notEqual((await layoutArtifact(changed)).sha256, a.sha256);
  assert.equal(JSON.stringify(generateSchema(5)), JSON.stringify(generateSchema(5)));
  assert.notEqual(JSON.stringify(generateSchema(5)), JSON.stringify(generateSchema(6)));
});

const naga = spawnSync('naga', ['--version'], {encoding: 'utf8'});
const nagaAvailable = naga.status === 0;

test('Naga accepts the final bytes of every probe shader and refuses a mutant', {skip: nagaAvailable ? false : 'naga is not installed'}, () => {
  const directory = mkdtempSync(join(tmpdir(), 'khan-layout-naga-'));
  try {
    const validate = (name, text) => { writeFileSync(join(directory, name), text); return spawnSync('naga', [join(directory, name)], {encoding: 'utf8'}); };
    let checked = 0;
    for (const space of ['storage', 'uniform']) {
      for (let seed = 1; seed <= 100; seed++) {
        let layout;
        try { layout = layoutOf(generateSchema(seed, {space, allowRuntime: space === 'storage' && seed % 3 === 0})); } catch { continue; }
        const probe = probeShader(layout);
        const result = validate(`${space}-${seed}.wgsl`, probe.source);
        assert.equal(result.status, 0, `${space}/${seed}: ${result.stderr}\n${probe.source}`);
        checked++;
      }
    }
    assert.ok(checked >= 150, `${checked}`);
    const good = probeShader(layoutOf(generateSchema(3, {space: 'storage'})));
    assert.notEqual(validate('mutant.wgsl', good.source.replace('khan_out[0] =', 'khan_out[0] = vec2<u32>(0u) +')).status, 0);
    // An uniform layout without the explicit @align/@size is refused by the validator (here: a bad member offset).
    const bad = 'struct In { a: f32, b: f32 }\nstruct P { x: f32, i: In, y: f32 }\n@group(0) @binding(0) var<uniform> u: P;\n@group(0) @binding(1) var<storage, read_write> o: array<u32>;\n@compute @workgroup_size(1) fn main() { o[0] = bitcast<u32>(u.y); }\n';
    const refused = validate('bad-uniform.wgsl', bad);
    assert.notEqual(refused.status, 0, 'a nested struct member that is not 16-aligned in a uniform buffer is refused');
  } finally { rmSync(directory, {recursive: true, force: true}); }
});

test('probe shaders enumerate every leaf at the table offset', () => {
  const layout = layoutOf(generateSchema(11, {space: 'storage'}));
  const leaves = leavesOf(layout);
  assert.equal(leaves.length, layout.leaves);
  assert.equal(new Set(leaves.map(l => l.offset)).size, leaves.length, 'leaf offsets are distinct');
  assert.ok(leaves.every(l => l.offset % 4 === 0 && l.offset + 4 <= layout.size));
  const probe = probeShader(layout);
  assert.equal(probe.leafCount, leaves.length);
});
