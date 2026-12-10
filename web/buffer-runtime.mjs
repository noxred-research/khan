/** Internal resource-wasm-0 host bindings. Never expose these imports as a language API. */
const I64 = 0x7e; const I32 = 0x7f;
function signature(inputs, outputs) {
  return Object.freeze({inputs: Object.freeze(inputs), outputs: Object.freeze(outputs)});
}
export const BUFFER_IMPORT_SIGNATURES = Object.freeze({
  khan_buffer_new: signature([I64], [I64]),
  khan_buffer_move: signature([I64], [I64]),
  khan_buffer_len: signature([I64], [I64]),
  khan_buffer_get: signature([I64, I64], [I64]),
  khan_buffer_set: signature([I64, I64, I64], []),
  khan_buffer_drop: signature([I64, I32], []),
});
export const OWNING_RECORD_IMPORT_SIGNATURES = Object.freeze({
  ...BUFFER_IMPORT_SIGNATURES,
  khan_owning_record_rekey_v1: signature([I32, I64], []),
});
const MAX_I64 = (1n << 63n) - 1n;
const MAX_SEQUENCE = (1n << 31n) - 1n;
const MAX_OWNER = (1n << 32n) - 1n;
import {allocateOwner} from './owner-namespace.mjs';
function fault(code, message, cause) {
  throw Object.assign(new Error(`${code}: ${message}`, cause === undefined ? undefined : {cause}), {code});
}

export function createBufferRuntime({maxResourceBytes, maxResourceHandles,
  owningRecords = false, memory} = {}) {
  if (!Number.isSafeInteger(maxResourceBytes) || maxResourceBytes <= 0 || maxResourceBytes > 16777216) {
    throw new Error('invalid resource byte budget');
  }
  if (!Number.isSafeInteger(maxResourceHandles) || maxResourceHandles <= 0 || maxResourceHandles > 4096) {
    throw new Error('invalid resource handle budget');
  }
  
  if (owningRecords && typeof memory !== 'function') throw new Error('owning record runtime requires private memory authority');
  const owner = allocateOwner(); let buffers = new Map();
  let nextSequence = 1n; let liveBytes = 0; let state = 'ready';
  function ready() {if (state !== 'ready') fault('R106', 'resource table is disposed');}
  function issued(token) {
    ready();
    if (typeof token !== 'bigint' || token <= 0n || token > MAX_I64 || (token >> 31n) !== owner) {
      fault('R106', 'invalid resource owner token');
    }
    const sequence = token & MAX_SEQUENCE;
    if (sequence === 0n || sequence >= nextSequence) fault('R106', 'unknown resource owner token');
  }
  function live(token) {
    issued(token); const buffer = buffers.get(token);
    if (!buffer) fault('R106', 'resource owner is moved or destroyed');
    return buffer;
  }
  function candidate() {
    if (nextSequence > MAX_SEQUENCE) fault('R105', 'resource handle identifiers exhausted');
    return (owner << 31n) | nextSequence;
  }
  function checkedIndex(buffer, index) {
    if (typeof index !== 'bigint' || index < 0n || index >= BigInt(buffer.length)) fault('R005', 'buffer index is out of bounds');
    return Number(index);
  }
  const imports = Object.freeze({
    ...(owningRecords ? {
      khan_owning_record_rekey_v1(pointer, count) {
        ready();
        // The compiler supplies declaration-order scratch, never a public
        // aggregate ABI. Sealed KIR establishes loan/pack authority; this heap
        // validates distinct live leaf tokens and publishes one ownership event.
        if (typeof count !== 'bigint' || count < 0n || count > 4096n) fault('R106', 'invalid owning record leaf count');
        if (!Number.isInteger(pointer) || pointer < 0 || pointer > 0xffffffff || pointer % 8 !== 0) fault('R106', 'invalid owning record scratch address');
        const target = memory();
        if (!(target instanceof WebAssembly.Memory) || (typeof SharedArrayBuffer!=='undefined'&&target.buffer instanceof SharedArrayBuffer)) fault('R106', 'invalid owning record scratch memory');
        const length = Number(count), byteLength = length * 8;
        const backing = target.buffer;
        if (pointer > backing.byteLength || byteLength > backing.byteLength - pointer) fault('R106', 'owning record scratch exceeds memory');
        if (nextSequence + count - 1n > MAX_SEQUENCE) fault('R105', 'resource handle identifiers exhausted');
        let staged, tokens, moved, view;
        try {
          view = new DataView(backing, pointer, byteLength);
          tokens = new Array(length); moved = new Array(length);
          const seen = new Set();
          for (let i = 0; i < length; i++) {
            const token = view.getBigInt64(i * 8, true);
            live(token);
            if (seen.has(token)) fault('R106', 'duplicate owning record leaf');
            seen.add(token); tokens[i] = token;
            moved[i] = (owner << 31n) | (nextSequence + BigInt(i));
          }
          // Map cloning and all insertions may allocate. Failure on any leaf
          // preserves the old heap, scratch and identifier sequence exactly.
          staged = new Map(buffers);
          for (const token of tokens) staged.delete(token);
          for (let i = 0; i < length; i++) staged.set(moved[i], buffers.get(tokens[i]));
        } catch (cause) {
          if (cause?.code === 'R106' || cause?.code === 'R105') throw cause;
          fault('R105', 'owning record move reservation failed', cause);
        }
        // No user callback or guest execution occurs between validation and
        // publication; memory cannot grow or detach here. A fresh view avoids
        // retaining a view across guest memory.grow from an earlier call.
        view = new DataView(target.buffer, pointer, byteLength);
        for (let i = 0; i < length; i++) view.setBigInt64(i * 8, moved[i], true);
        buffers = staged; nextSequence += count;
      },
    } : {}),
    khan_buffer_new(length) {
      ready();
      if (typeof length !== 'bigint' || length < 0n || length > MAX_I64 || length > BigInt(Math.floor(maxResourceBytes / 8))) {
        fault('R105', 'buffer length exceeds resource byte budget');
      }
      const byteLength = Number(length) * 8;
      if (byteLength > maxResourceBytes - liveBytes || buffers.size >= maxResourceHandles) fault('R105', 'resource allocation budget exhausted');
      const token = candidate();
      try {buffers.set(token, new BigInt64Array(Number(length)));}
      catch (cause) {fault('R105', 'buffer allocation failed', cause);}
      nextSequence++; liveBytes += byteLength; return token;
    },
    khan_buffer_move(token) {
      const buffer = live(token); const moved = candidate();
      // Insert first so an allocation failure does not invalidate the old owner.
      try {buffers.set(moved, buffer);}
      catch (cause) {fault('R105', 'resource move allocation failed', cause);}
      buffers.delete(token); nextSequence++; return moved;
    },
    khan_buffer_len(token) {return BigInt(live(token).length);},
    khan_buffer_get(token, index) {const buffer = live(token); return buffer[checkedIndex(buffer, index)];},
    khan_buffer_set(token, index, value) {
      const buffer = live(token); const checked = checkedIndex(buffer, index);
      if (typeof value !== 'bigint' || value < -(1n << 63n) || value > MAX_I64) fault('R106', 'invalid i64 buffer value');
      buffer[checked] = value;
    },
    khan_buffer_drop(token, conditional) {
      if (conditional !== 0 && conditional !== 1) fault('R106', 'invalid conditional resource drop');
      issued(token); const buffer = buffers.get(token);
      if (!buffer) {
        if (conditional === 1) return;
        fault('R106', 'resource owner is moved or destroyed');
      }
      buffers.delete(token); liveBytes -= buffer.byteLength;
    },
  });
  return Object.freeze({imports,
    snapshot() {return Object.freeze({state, liveBytes, liveHandles: buffers.size});},
    dispose() {
      // Map insertion order is current ownership order: move inserts its new
      // owner before deleting the old one. Neither slot order nor initial
      // allocation order describes the remaining owners after a move.
      const owners = Array.from(buffers.keys());
      const releasedBytes = [];
      for (let i = owners.length - 1; i >= 0; i--) {
        const token = owners[i]; const bytes = buffers.get(token).byteLength;
        buffers.delete(token); liveBytes -= bytes; releasedBytes.push(bytes);
      }
      state = 'disposed';
      // Internal diagnostic observation only: at most maxResourceHandles sizes,
      // with no tokens or payloads. Public loader disposal does not return it.
      return Object.freeze(releasedBytes);
    },
  });
}
