/**
 * One schema for host packing, WGSL structure and the offset/size reflection table (P010-T02, Proposed).
 *
 * `khan-layout-v1` describes host-shareable data made of 32-bit scalars (`f32`, `i32`, `u32`), vectors, `f32` matrices,
 * fixed arrays, one trailing runtime-sized array (storage only) and nested structs. From one validated schema this
 * module derives the WGSL declarations (with explicit `@align`/`@size` where the uniform address space needs them), the
 * byte layout table, a host packer/unpacker and a canonical digest, so the three can never be written separately.
 * Offsets follow the WGSL "alignment and size" rules of the structure layout section; the uniform address space uses
 * the stricter required alignment and the 16-byte array-stride rule, never relying on a newer relaxed-layout language
 * feature. A real-GPU roundtrip (`web/qualification/run-webgpu-layout.mjs`) and Naga/Tint validation compare these
 * offsets with what the shader compiler actually uses; this file alone proves nothing about a device.
 *
 * Non-claims: no 8-byte scalar, `bool`, `f16`, pointer, atomic or texture type is admitted (each rejects with a typed
 * code); a zero-length array is not a type (a runtime array of zero elements is a buffer-size fact, see
 * `runtimeArray` in the table); this is not the compiler's kernel ABI, which stays `elementwise-wgsl-0` scalars.
 */
export const LAYOUT_SCHEMA_VERSION = 'khan-layout-v1';

export class LayoutError extends Error {
  constructor(code, message) { super(message); this.name = 'LayoutError'; this.code = code; }
}
const fail = (code, message) => { throw new LayoutError(code, message); };

const SCALARS = Object.freeze({f32: 'f32', i32: 'i32', u32: 'u32'});
const WIDE = new Set(['f64', 'i64', 'u64']);
const SMALL = new Set(['f16', 'i8', 'u8', 'i16', 'u16']);
// WGSL keywords and reserved words that cannot name a struct or member; names starting with `__` are reserved too.
const RESERVED = new Set(`alias break case const const_assert continue continuing default diagnostic discard else enable false fn for if let loop override requires return struct switch true var while
  array atomic bool f16 f32 i32 u32 mat2x2 mat2x3 mat2x4 mat3x2 mat3x3 mat3x4 mat4x2 mat4x3 mat4x4 ptr sampler vec2 vec3 vec4 bitcast
  NULL Self abstract active alignas alignof as asm asm_fragment async attribute auto await become binding_array cast catch class co_await co_return co_yield coherent column_major common compile compile_fragment concept const_cast
  consteval constexpr constinit crate debugger decltype delete demote demote_to_helper do dynamic_cast enum explicit export extends extern external fallthrough filter final finally friend from fxgroup get goto groupshared highp impl implements
  import inline instanceof interface layout lowp macro macro_rules match mediump meta mod module move mut mutable namespace new nil noexcept noinline nointerpolation noperspective null nullptr of operator package packoffset partition pass patch
  pixelfragment precise precision premerge priv protected pub public readonly ref regardless register reinterpret_cast require resource restrict self set shared sizeof smooth snorm static static_assert static_cast std subroutine super target template
  this thread_local throw trait try type typedef typeid typename typeof union unless unorm unsafe unsized use using varying virtual volatile wgsl where with writeonly yield`.split(/\s+/));
const IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;
export const LAYOUT_LIMITS = Object.freeze({maxStructs: 64, maxMembers: 64, maxDepth: 8, maxBytes: 1 << 20, maxLeaves: 2048, maxArrayCount: 65536});

const roundUp = (alignment, value) => Math.ceil(value / alignment) * alignment;

function checkName(name, what) {
  if (typeof name !== 'string' || !IDENTIFIER.test(name) || name.startsWith('__') || RESERVED.has(name) || name.length > 64) fail('LAYOUT_NAME', `Invalid ${what} name`);
}

/** Natural WGSL size/alignment of a scalar or vector shape (the rules for `vecN<scalar>`). */
const VECTOR = Object.freeze({2: {size: 8, align: 8}, 3: {size: 12, align: 16}, 4: {size: 16, align: 16}});

function rejectScalar(name) {
  if (WIDE.has(name)) fail('LAYOUT_SCALAR_64', `${name} is an 8-byte scalar that WGSL cannot expose to shaders`);
  if (name === 'bool') fail('LAYOUT_NOT_HOST_SHAREABLE', 'bool is not host-shareable');
  if (SMALL.has(name)) fail('LAYOUT_UNSUPPORTED_SCALAR', `${name} is not admitted by ${LAYOUT_SCHEMA_VERSION}`);
  fail('LAYOUT_UNKNOWN_TYPE', `Unknown scalar type ${String(name)}`);
}

/** Validate a schema and return its closed, canonical form. Throws `LayoutError` with a stable code. */
export function layoutOf(schema) {
  if (schema === null || typeof schema !== 'object' || Array.isArray(schema)) fail('LAYOUT_SCHEMA', 'Schema must be an object');
  const allowed = new Set(['schema', 'space', 'root', 'structs']);
  for (const key of Object.keys(schema)) if (!allowed.has(key)) fail('LAYOUT_SCHEMA', `Unknown schema field ${key}`);
  if (schema.schema !== LAYOUT_SCHEMA_VERSION) fail('LAYOUT_VERSION', `Unsupported layout schema version ${String(schema.schema)}`);
  if (schema.space !== 'uniform' && schema.space !== 'storage') fail('LAYOUT_SPACE', 'Address space must be uniform or storage');
  const space = schema.space;
  if (!Array.isArray(schema.structs) || schema.structs.length === 0 || schema.structs.length > LAYOUT_LIMITS.maxStructs) fail('LAYOUT_SCHEMA', 'A schema needs between one and 64 structs');
  const structs = new Map();
  const out = [];
  let leafCount = 0;

  const describe = (type, depth, position) => {
    if (depth > LAYOUT_LIMITS.maxDepth) fail('LAYOUT_DEPTH', 'Type nesting is too deep');
    if (typeof type === 'string') {
      if (!Object.hasOwn(SCALARS, type)) rejectScalar(type);
      return {kind: 'scalar', scalar: type, size: 4, align: 4, wgsl: type, leaves: 1};
    }
    if (type === null || typeof type !== 'object' || Array.isArray(type)) fail('LAYOUT_UNKNOWN_TYPE', 'Type must be a scalar name or a type object');
    const keys = Object.keys(type);
    if ('vec' in type) {
      if (keys.some(key => key !== 'vec' && key !== 'of')) fail('LAYOUT_UNKNOWN_TYPE', 'Unknown vector type field');
      if (!Object.hasOwn(VECTOR, type.vec)) fail('LAYOUT_UNKNOWN_TYPE', 'Vector width must be 2, 3 or 4');
      if (typeof type.of !== 'string' || !Object.hasOwn(SCALARS, type.of)) rejectScalar(type.of);
      const shape = VECTOR[type.vec];
      return {kind: 'vec', width: type.vec, scalar: type.of, size: shape.size, align: shape.align, wgsl: `vec${type.vec}<${type.of}>`, leaves: type.vec};
    }
    if ('mat' in type) {
      if (keys.some(key => key !== 'mat')) fail('LAYOUT_UNKNOWN_TYPE', 'Unknown matrix type field');
      if (!Array.isArray(type.mat) || type.mat.length !== 2 || !type.mat.every(n => Number.isInteger(n) && n >= 2 && n <= 4)) fail('LAYOUT_UNKNOWN_TYPE', 'Matrix shape must be [columns, rows] in 2..4');
      const [columns, rows] = type.mat; const column = VECTOR[rows];
      return {kind: 'mat', columns, rows, scalar: 'f32', size: columns * roundUp(column.align, column.size), align: column.align, stride: roundUp(column.align, column.size), wgsl: `mat${columns}x${rows}<f32>`, leaves: columns * rows};
    }
    if ('array' in type) {
      if (keys.some(key => key !== 'array' && key !== 'count')) fail('LAYOUT_UNKNOWN_TYPE', 'Unknown array type field');
      const element = describe(type.array, depth + 1, 'element');
      if (element.kind === 'array') fail('LAYOUT_NESTED_ARRAY', 'Arrays of arrays are not admitted; wrap the inner array in a struct');
      if (type.count === null) {
        if (position !== 'last-root-member' || space !== 'storage') fail(space === 'uniform' ? 'LAYOUT_RUNTIME_ARRAY_UNIFORM' : 'LAYOUT_RUNTIME_ARRAY_POSITION', 'A runtime-sized array is only the last member of the root struct of a storage layout');
        const stride = roundUp(element.align, element.size);
        return {kind: 'array', element, count: null, stride, size: stride, align: element.align, wgsl: `array<${element.wgsl}>`, leaves: 0, runtime: true};
      }
      if (!Number.isInteger(type.count) || type.count < 1 || type.count > LAYOUT_LIMITS.maxArrayCount) fail('LAYOUT_ARRAY_COUNT', 'Array count must be an integer in 1..65536 (a zero-length array is not a type)');
      const stride = roundUp(element.align, element.size);
      if (space === 'uniform' && stride % 16 !== 0) fail('LAYOUT_UNIFORM_ARRAY_STRIDE', `A uniform array element stride must be a multiple of 16 (this one is ${stride}); use vec4 elements or wrap the element in a struct`);
      return {kind: 'array', element, count: type.count, stride, size: stride * type.count, align: element.align, wgsl: `array<${element.wgsl}, ${type.count}>`, leaves: element.leaves * type.count};
    }
    if ('struct' in type) {
      if (keys.some(key => key !== 'struct')) fail('LAYOUT_UNKNOWN_TYPE', 'Unknown struct reference field');
      const found = structs.get(type.struct);
      if (!found) fail('LAYOUT_UNDEFINED_STRUCT', `Struct ${String(type.struct)} is not defined before use`);
      return {kind: 'struct', name: type.struct, size: found.size, align: found.align, wgsl: type.struct, leaves: found.leaves, definition: found};
    }
    return fail('LAYOUT_UNKNOWN_TYPE', 'Unrecognized type object');
  };
  // Alignment a member must have in this address space (uniform rounds struct and array alignment up to 16).
  const required = shape => space === 'uniform' && (shape.kind === 'struct' || shape.kind === 'array') ? roundUp(16, shape.align) : shape.align;

  schema.structs.forEach((definition, index) => {
    if (definition === null || typeof definition !== 'object' || Array.isArray(definition)) fail('LAYOUT_SCHEMA', 'Struct definition must be an object');
    if (Object.keys(definition).some(key => key !== 'name' && key !== 'members')) fail('LAYOUT_SCHEMA', 'Unknown struct field');
    checkName(definition.name, 'struct');
    if (structs.has(definition.name)) fail('LAYOUT_DUPLICATE', `Duplicate struct ${definition.name}`);
    if (!Array.isArray(definition.members) || definition.members.length === 0) fail('LAYOUT_EMPTY_STRUCT', `Struct ${definition.name} needs at least one member`);
    if (definition.members.length > LAYOUT_LIMITS.maxMembers) fail('LAYOUT_SCHEMA', 'Too many members');
    const isRoot = definition.name === schema.root;
    const names = new Set();
    let cursor = 0, align = 1, leaves = 0, runtimeArray = null;
    const members = definition.members.map((member, memberIndex) => {
      if (member === null || typeof member !== 'object' || Array.isArray(member) || Object.keys(member).some(key => key !== 'name' && key !== 'type')) fail('LAYOUT_SCHEMA', 'Member must be {name, type}');
      checkName(member.name, 'member');
      if (names.has(member.name)) fail('LAYOUT_DUPLICATE', `Duplicate member ${member.name}`);
      names.add(member.name);
      const last = memberIndex === definition.members.length - 1;
      const shape = describe(member.type, 1, last && isRoot ? 'last-root-member' : 'member');
      if (shape.kind === 'struct' && shape.definition.runtimeArray) fail('LAYOUT_RUNTIME_ARRAY_POSITION', 'A struct containing a runtime-sized array cannot be nested');
      const memberAlign = required(shape);
      const offset = roundUp(memberAlign, cursor);
      const memberSize = space === 'uniform' && shape.kind === 'struct' ? roundUp(16, shape.size) : shape.size;
      const attributes = {};
      // Uniform aggregates always carry an explicit @align: the structure's own alignment is then stated at the use site
      // instead of depending on how a validator derives AlignOf(S) from member attributes (Naga 30.0.0 ignores them).
      if (memberAlign > shape.align || space === 'uniform' && (shape.kind === 'struct' || shape.kind === 'array')) attributes.align = memberAlign;
      if (memberSize > shape.size) attributes.size = memberSize;
      cursor = offset + memberSize;
      align = Math.max(align, memberAlign);
      leaves += shape.leaves;
      if (shape.runtime) runtimeArray = {offset, stride: shape.stride, element: shape.element.wgsl};
      return {name: member.name, type: shape.wgsl, kind: shape.kind, offset, size: memberSize, naturalSize: shape.size, align: memberAlign, ...(Object.keys(attributes).length ? {attributes} : {}), shape};
    });
    const size = roundUp(align, cursor);
    if (space === 'uniform' && size > cursor) {
      // State the trailing padding in the last member so every validator sees the same structure size.
      const last = members.at(-1);
      last.size += size - cursor; last.attributes = {...last.attributes, size: last.size};
    }
    if (size > LAYOUT_LIMITS.maxBytes) fail('LAYOUT_SIZE', 'Layout exceeds the byte bound');
    leafCount += leaves;
    if (leafCount > LAYOUT_LIMITS.maxLeaves * 4) fail('LAYOUT_SIZE', 'Layout has too many scalar leaves');
    const record = {name: definition.name, size, align, members, leaves, runtimeArray};
    structs.set(definition.name, record); out.push(record);
    if (index === schema.structs.length - 1 && !isRoot) fail('LAYOUT_ROOT', 'The root must be the last struct');
  });
  if (!structs.has(schema.root)) fail('LAYOUT_ROOT', 'Root struct is not defined');
  const root = structs.get(schema.root);
  if (root !== out.at(-1)) fail('LAYOUT_ROOT', 'The root must be the last struct');
  if (space === 'uniform' && root.size > 65536) fail('LAYOUT_SIZE', 'A uniform root cannot exceed the 64 KiB default uniform binding limit');
  const used = new Set();
  const walk = (record) => { if (used.has(record.name)) return; used.add(record.name); for (const m of record.members) if (m.shape.kind === 'struct') walk(m.shape.definition); else if (m.shape.kind === 'array' && m.shape.element.kind === 'struct') walk(m.shape.element.definition); };
  walk(root);
  if (used.size !== out.length) fail('LAYOUT_UNUSED_STRUCT', 'Every struct must be reachable from the root');
  return Object.freeze({version: LAYOUT_SCHEMA_VERSION, space, root: root.name, structs: out, size: root.size, align: root.align, // WebGPU's minimum binding size counts the runtime array as one element and rounds to the structure alignment.
    minBindingSize: root.runtimeArray ? roundUp(root.align, root.runtimeArray.offset + root.runtimeArray.stride) : root.size, runtimeArray: root.runtimeArray, leaves: root.leaves});
}

const typeWgsl = shape => shape.wgsl;

/** The WGSL declarations (structs only) for a validated layout, in definition order. */
export function wgslStructs(layout) {
  return layout.structs.map(record => {
    const members = record.members.map(m => {
      const attributes = m.attributes ? `${m.attributes.align ? `@align(${m.attributes.align}) ` : ''}${m.attributes.size ? `@size(${m.attributes.size}) ` : ''}` : '';
      return `  ${attributes}${m.name}: ${typeWgsl(m.shape)},`;
    });
    return `struct ${record.name} {\n${members.join('\n')}\n}\n`;
  }).join('\n');
}

/** The offset/size reflection table, a pure JSON-serializable function of the layout. */
export function layoutTable(layout) {
  return {
    schemaVersion: LAYOUT_SCHEMA_VERSION, space: layout.space, root: layout.root, size: layout.size, align: layout.align, minBindingSize: layout.minBindingSize,
    runtimeArray: layout.runtimeArray, leaves: layout.leaves,
    structs: layout.structs.map(record => ({name: record.name, size: record.size, align: record.align, members: record.members.map(m => ({name: m.name, type: m.type, offset: m.offset, size: m.size, align: m.align, ...(m.attributes ? {attributes: m.attributes} : {})}))})),
  };
}

const SORT = value => value && typeof value === 'object' && !Array.isArray(value) ? Object.fromEntries(Object.keys(value).sort().map(k => [k, SORT(value[k])])) : Array.isArray(value) ? value.map(SORT) : value;
export const canonicalJson = value => JSON.stringify(SORT(value));

/** Leaves in declaration order: `{path, expression(prefix), scalar, offset}` with WGSL access expressions. */
export function leavesOf(layout, {limit = LAYOUT_LIMITS.maxLeaves} = {}) {
  const byName = new Map(layout.structs.map(s => [s.name, s]));
  const out = [];
  const visit = (shape, path, expression, offset) => {
    if (out.length > limit) fail('LAYOUT_SIZE', 'Too many scalar leaves to enumerate');
    switch (shape.kind) {
      case 'scalar': out.push({path, expression, scalar: shape.scalar, offset}); break;
      case 'vec': for (let i = 0; i < shape.width; i++) out.push({path: `${path}.${'xyzw'[i]}`, expression: `${expression}.${'xyzw'[i]}`, scalar: shape.scalar, offset: offset + 4 * i}); break;
      case 'mat': for (let c = 0; c < shape.columns; c++) for (let r = 0; r < shape.rows; r++) out.push({path: `${path}[${c}][${r}]`, expression: `${expression}[${c}].${'xyzw'[r]}`, scalar: 'f32', offset: offset + c * shape.stride + 4 * r}); break;
      case 'array': if (shape.count !== null) for (let i = 0; i < shape.count; i++) visit(shape.element, `${path}[${i}]`, `${expression}[${i}]`, offset + i * shape.stride); break;
      case 'struct': for (const m of byName.get(shape.name).members) visit(m.shape, `${path}.${m.name}`, `${expression}.${m.name}`, offset + m.offset); break;
      default: fail('LAYOUT_UNKNOWN_TYPE', 'Unreachable leaf kind');
    }
  };
  const root = byName.get(layout.root);
  for (const m of root.members) visit(m.shape, m.name, m.name, m.offset);
  return out;
}

/** Smallest legal binding for a runtime-sized layout holding `count` elements: never below the one-element minimum. */
export function bindingSizeFor(layout, count) {
  if (!layout.runtimeArray) return layout.size;
  return Math.max(layout.minBindingSize, layout.runtimeArray.offset + layout.runtimeArray.stride * count);
}

/** What `arrayLength` reports for a binding of `bindingSize` bytes: the host derives it from the size, never from its element count. */
export function arrayLengthFor(layout, bindingSize) {
  return Math.floor((bindingSize - layout.runtimeArray.offset) / layout.runtimeArray.stride);
}

/** Pack a host value into exactly `layout.size` bytes (padding is zero). Runtime arrays take `runtimeCount` elements. */
export function packLayout(layout, value, {runtimeCount = 0} = {}) {
  const root = layout.structs.at(-1);
  const total = layout.runtimeArray ? bindingSizeFor(layout, runtimeCount) : layout.size;
  const bytes = new Uint8Array(total);
  const view = new DataView(bytes.buffer);
  const byName = new Map(layout.structs.map(s => [s.name, s]));
  const put = (scalar, number, at) => {
    if (scalar === 'f32') { if (typeof number !== 'number') fail('LAYOUT_VALUE', 'f32 value must be a number'); view.setFloat32(at, number, true); }
    else if (scalar === 'i32') { if (!Number.isInteger(number) || number < -2147483648 || number > 2147483647) fail('LAYOUT_VALUE', 'i32 value out of range'); view.setInt32(at, number, true); }
    else { if (!Number.isInteger(number) || number < 0 || number > 4294967295) fail('LAYOUT_VALUE', 'u32 value out of range'); view.setUint32(at, number, true); }
  };
  const write = (shape, v, offset) => {
    switch (shape.kind) {
      case 'scalar': put(shape.scalar, v, offset); break;
      case 'vec': if (!Array.isArray(v) || v.length !== shape.width) fail('LAYOUT_VALUE', 'Vector value has the wrong length'); v.forEach((x, i) => put(shape.scalar, x, offset + 4 * i)); break;
      case 'mat': if (!Array.isArray(v) || v.length !== shape.columns) fail('LAYOUT_VALUE', 'Matrix value has the wrong column count'); v.forEach((col, c) => { if (!Array.isArray(col) || col.length !== shape.rows) fail('LAYOUT_VALUE', 'Matrix column has the wrong length'); col.forEach((x, r) => put('f32', x, offset + c * shape.stride + 4 * r)); }); break;
      case 'array': {
        const expected = shape.count ?? runtimeCount;
        if (!Array.isArray(v) || v.length !== expected) fail('LAYOUT_VALUE', 'Array value has the wrong length');
        v.forEach((x, i) => write(shape.element, x, offset + i * shape.stride)); break;
      }
      case 'struct': {
        const record = byName.get(shape.name);
        if (v === null || typeof v !== 'object') fail('LAYOUT_VALUE', 'Struct value must be an object');
        for (const key of Object.keys(v)) if (!record.members.some(m => m.name === key)) fail('LAYOUT_VALUE', `Unknown member ${key}`);
        for (const m of record.members) { if (!(m.name in v)) fail('LAYOUT_VALUE', `Missing member ${m.name}`); write(m.shape, v[m.name], offset + m.offset); }
        break;
      }
      default: fail('LAYOUT_UNKNOWN_TYPE', 'Unreachable kind');
    }
  };
  write({kind: 'struct', name: root.name}, value, 0);
  return bytes;
}

/** Inverse of `packLayout` for the same layout. */
export function unpackLayout(layout, bytes, {runtimeCount = 0} = {}) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const byName = new Map(layout.structs.map(s => [s.name, s]));
  const get = (scalar, at) => scalar === 'f32' ? view.getFloat32(at, true) : scalar === 'i32' ? view.getInt32(at, true) : view.getUint32(at, true);
  const read = (shape, offset) => {
    switch (shape.kind) {
      case 'scalar': return get(shape.scalar, offset);
      case 'vec': return Array.from({length: shape.width}, (_, i) => get(shape.scalar, offset + 4 * i));
      case 'mat': return Array.from({length: shape.columns}, (_, c) => Array.from({length: shape.rows}, (_, r) => get('f32', offset + c * shape.stride + 4 * r)));
      case 'array': return Array.from({length: shape.count ?? runtimeCount}, (_, i) => read(shape.element, offset + i * shape.stride));
      case 'struct': return Object.fromEntries(byName.get(shape.name).members.map(m => [m.name, read(m.shape, offset + m.offset)]));
      default: return fail('LAYOUT_UNKNOWN_TYPE', 'Unreachable kind');
    }
  };
  return read({kind: 'struct', name: layout.root}, 0);
}

const sha256Hex = async text => Array.from(new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', new TextEncoder().encode(text)))).map(b => b.toString(16).padStart(2, '0')).join('');

/**
 * The layout probe: a compute shader that reads every scalar leaf of a root bound at `@binding(0)` and stores its raw
 * 32-bit pattern to `@binding(1)` word `leaf-index`. It is the independent oracle for the table above, because the
 * shader compiler computes its own offsets from the declarations it is given.
 */
export function probeShader(layout) {
  const leaves = leavesOf(layout);
  const access = layout.space === 'uniform' ? 'var<uniform>' : 'var<storage, read>';
  const lines = leaves.map((leaf, index) => `  khan_out[${index}] = ${leaf.scalar === 'u32' ? `khan_in.${leaf.expression}` : `bitcast<u32>(khan_in.${leaf.expression})`};`);
  const runtime = layout.runtimeArray ? `  khan_out[${leaves.length}] = arrayLength(&khan_in.${layout.structs.at(-1).members.at(-1).name});\n` : '';
  const source = `${wgslStructs(layout)}
@group(0) @binding(0) ${access} khan_in: ${layout.root};
@group(0) @binding(1) var<storage, read_write> khan_out: array<u32>;

@compute @workgroup_size(1)
fn khan_layout_probe() {
${lines.join('\n')}
${runtime}}
`;
  return {source, leafCount: leaves.length + (layout.runtimeArray ? 1 : 0), leaves, entryPoint: 'khan_layout_probe'};
}

/** WGSL, reflection table and digest from one validated schema. The digest covers the exact WGSL and the canonical table. */
export async function layoutArtifact(schema) {
  const layout = layoutOf(schema);
  const wgsl = wgslStructs(layout);
  const table = layoutTable(layout);
  return Object.freeze({layout, wgsl, table, sha256: await sha256Hex(`${wgsl}\n${canonicalJson(table)}`)});
}

/** Seeded schema generator (xorshift64*, Khan-owned, no `Math.random`): the same seed always yields the same schema. */
export function generateSchema(seed, {space = 'storage', allowRuntime = false} = {}) {
  let state = (BigInt(seed) * 0x9e3779b97f4a7c15n + 0x1234567n) & 0xffffffffffffffffn || 1n;
  const next = () => { state ^= state >> 12n; state ^= (state << 25n) & 0xffffffffffffffffn; state ^= state >> 27n; return Number((state * 0x2545f4914f6cdd1dn & 0xffffffffffffffffn) >> 33n); };
  const pick = n => next() % n;
  const scalars = ['f32', 'i32', 'u32'];
  const type = (depth, structNames) => {
    const roll = pick(depth >= 2 ? 6 : 9);
    if (roll < 2) return scalars[pick(3)];
    if (roll < 4) return {vec: 2 + pick(3), of: scalars[pick(3)]};
    if (roll === 4) return {mat: [2 + pick(3), 2 + pick(3)]};
    if (roll === 5 || structNames.length === 0) return scalars[pick(3)];
    if (roll < 8) { const element = pick(2) ? {vec: 4, of: scalars[pick(3)]} : structNames[pick(structNames.length)]; return {array: typeof element === 'string' ? {struct: element} : element, count: 1 + pick(4)}; }
    return {struct: structNames[pick(structNames.length)]};
  };
  const structs = [];
  const count = 1 + pick(3);
  for (let s = 0; s < count; s++) {
    const names = structs.map(x => x.name);
    const members = Array.from({length: 1 + pick(5)}, (_, m) => ({name: `m${m}`, type: type(1, names)}));
    structs.push({name: `S${s}`, members});
  }
  const names = structs.map(x => x.name);
  const rootMembers = Array.from({length: 2 + pick(5)}, (_, m) => ({name: `f${m}`, type: type(0, names)}));
  if (allowRuntime && space === 'storage') rootMembers.push({name: 'tail', type: {array: pick(2) ? 'u32' : {vec: 4, of: 'f32'}, count: null}});
  structs.push({name: 'Root', members: rootMembers});
  // Structs the root never reaches are an error by design; keep only the reachable ones.
  const byName = new Map(structs.map(s => [s.name, s]));
  const reach = new Set(['Root']);
  const visit = name => { for (const m of byName.get(name).members) { const t = m.type.array ?? m.type; const ref = t?.struct; if (ref && !reach.has(ref)) { reach.add(ref); visit(ref); } } };
  visit('Root');
  const reachable = structs.filter(s => reach.has(s.name));
  return {schema: LAYOUT_SCHEMA_VERSION, space, root: 'Root', structs: reachable};
}

/** A seeded host value for a layout (finite, dyadic f32 values, full-range i32/u32): same seed, same value. */
export function sampleValue(layout, seed, {runtimeCount = 0} = {}) {
  let state = (Math.imul(seed >>> 0, 2654435761) >>> 0) || 1;
  const next = () => { state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0; return state; };
  const byName = new Map(layout.structs.map(s => [s.name, s]));
  const scalar = kind => kind === 'f32' ? ((next() % 2000) - 1000) / 8 : kind === 'i32' ? (next() | 0) : next();
  const make = shape => {
    switch (shape.kind) {
      case 'scalar': return scalar(shape.scalar);
      case 'vec': return Array.from({length: shape.width}, () => scalar(shape.scalar));
      case 'mat': return Array.from({length: shape.columns}, () => Array.from({length: shape.rows}, () => scalar('f32')));
      case 'array': return Array.from({length: shape.count ?? runtimeCount}, () => make(shape.element));
      default: return Object.fromEntries(byName.get(shape.name).members.map(m => [m.name, make(m.shape)]));
    }
  };
  return make({kind: 'struct', name: layout.root});
}
