"""Generate both common32 WGSL dispatch forms from canonical instruction effects."""

def arithmetic(row):
    op, signed = row['operation'], row['value_type'] == 'I32'
    simple = {'add':'a + b', 'sub':'a - b', 'mul':'a * b', 'bit_and':'a & b',
              'and':'a & b', 'bit_or':'a | b', 'or':'a | b', 'bit_xor':'a ^ b',
              'neg':'0u - a', 'bit_not':'~a', 'not':'select(0u, 1u, a == 0u)',
              'eq':'select(0u, 1u, a == b)', 'move':'a', 'lane_id':'lane',
              'rotl':'(a << (b & 31u)) | (a >> ((32u - (b & 31u)) & 31u))',
              'rotr':'(a >> (b & 31u)) | (a << ((32u - (b & 31u)) & 31u))'}
    if op in simple: return simple[op], '0u'
    if op == 'lt':
        comparison = 'bitcast<i32>(a) < bitcast<i32>(b)' if signed else 'a < b'
        return f'select(0u, 1u, {comparison})', '0u'
    if op in ('shl', 'shr'):
        expression = 'a << (b & 31u)' if op == 'shl' else ('bitcast<u32>(bitcast<i32>(a) >> (b & 31u))' if signed else 'a >> (b & 31u)')
        return expression, 'select(0u, FAULT_SHIFT, b >= 32u)'
    if op in ('div', 'rem'):
        symbol = '/' if op == 'div' else '%'
        invalid = '(b == 0u || (a == 0x80000000u && b == 0xffffffffu))' if signed else '(b == 0u)'
        denominator = f'select(b, 1u, {invalid})'
        expression = f'bitcast<u32>(bitcast<i32>(a) {symbol} bitcast<i32>({denominator}))' if signed else f'a {symbol} {denominator}'
        fault = 'select(select(0u, FAULT_DIV_OVERFLOW, a == 0x80000000u && b == 0xffffffffu), FAULT_DIV_ZERO, b == 0u)' if signed else 'select(0u, FAULT_DIV_ZERO, b == 0u)'
        return expression, fault
    return None


def memory_effect(op):
    # Every speculative address remains inside its class and its own lane partition.
    prefix = '''let region_start = 32u + parameter(0u) + parameter(3u) * 2u + parameter(1u);
let image_last = arrayLength(&program) - 1u;
let region_word = min(region_start + min(y, max(parameter(4u), 1u) - 1u) * 8u, image_last);
let cls = select(0u, program[region_word], parameter(4u) != 0u);
let base = program[min(region_word + 2u, image_last)];
let extent = program[min(region_word + 3u, image_last)];
let stride = program[min(region_word + 4u, image_last)];
let partitions = program[min(region_word + 5u, image_last)];
let offset = s.registers[rz];
let lane_base = base + lane * stride;
let lane_address = lane_base + min(offset, max(stride, 1u) - 1u);
let shared_address = base + min(offset, max(extent, 1u) - 1u);
let scratch = arrayLength(&guest_lane) - parameter(5u) + lane;
let lane_safe = select(scratch, min(lane_address, max(arrayLength(&guest_lane) - parameter(5u), 1u) - 1u), cls == REGION_LANEPARTITIONED && lane < partitions);
let ro_safe = min(shared_address, arrayLength(&guest_ro) - 1u);
let atomic_safe = min(shared_address, arrayLength(&guest_atomic) - 1u);
let lane_valid = cls == REGION_LANEPARTITIONED && lane < partitions && offset < stride && lane_address < arrayLength(&guest_lane);
let ro_valid = cls == REGION_READONLY && offset < extent && shared_address < arrayLength(&guest_ro);
let atomic_valid = cls == REGION_ATOMICONLY && offset < extent && shared_address < arrayLength(&guest_atomic);
'''
    if op == 'load':
        return prefix + '''let loaded = select(guest_ro[ro_safe], guest_lane[lane_safe], cls == REGION_LANEPARTITIONED);
if (selected) { value = loaded; writes = true; fault = select(FAULT_BOUNDS, 0u, lane_valid || ro_valid); }
'''
    if op == 'store':
        return prefix + '''if (selected) { if (lane_valid) { guest_lane[lane_safe] = s.registers[rx]; } else { fault = FAULT_BOUNDS; } }
'''
    return prefix + '''if (selected) { if (atomic_valid) { let previous = atomicAdd(&guest_atomic[atomic_safe], s.registers[rx]); } else { fault = FAULT_BOUNDS; } }
'''


def effect(row):
    op = row['operation']
    if op in ('load', 'store', 'atomic_add'): return memory_effect(op)
    handlers = {
        'nop':'', 'halt':'s.header[15] = 1u;', 'trap':'fault = FAULT_EXPLICIT_TRAP;',
        'unsupported':'fault = FAULT_ILLEGAL_STATE;',
        'constant':'value = program[min(32u + parameter(0u) + min(y, max(parameter(3u), 1u) - 1u) * 2u + 1u, arrayLength(&program) - 1u)]; writes = true;',
        'push':'''if (s.header[13] >= parameter(2u)) { fault = FAULT_STACK; } else {
s.stack[min(s.header[13], 63u)] = s.registers[rx]; s.header[13] += 1u; }''',
        'pop':'''if (s.header[13] == 0u) { fault = FAULT_STACK; } else {
s.header[13] -= 1u; value = s.stack[min(s.header[13], 63u)]; writes = true; }''',
        'jump':'s.header[12] = x; jumped = true;',
        'branch_false':'if (s.registers[rx] == 0u) { s.header[12] = y; jumped = true; }',
    }
    if op not in handlers: raise ValueError('no WGSL semantics for gpu_legal operation: ' + op)
    return 'if (selected) { ' + handlers[op] + ' }\n'


def render_wgsl(schema, schema_hash):
    assert len(schema['continuation_fields']) == 20 and len(schema['launch_fields']) == 20
    assert schema['limits']['registers'] == schema['limits']['stack'] == 64
    rows = [row for row in schema['instructions'] if row['gpu_legal']]
    constants = ''.join(f'const FAULT_{name}:u32 = {value}u;\n' for name, value in schema['faults'].items())
    constants += ''.join(f'const REGION_{name.upper()}:u32 = {value}u;\n' for name, value in schema['region_classes'].items())
    constants += f'const FORMAT_VERSION:u32 = {schema["format_version"]}u;\nconst PROFILE_ID:u32 = {schema["profile_id"]}u;\n'
    prologue = '''// Generated by generate.py from schema/instructions.json. Do not edit.
// Schema SHA256: SCHEMA_HASH
CONSTANTS
const EXPECTED_PROGRAM:array<u32,8> = array<u32,8>(@PROGRAM_DIGEST@);
struct Lane { header:array<u32,20>, registers:array<u32,64>, stack:array<u32,64>, }
struct Launch { words:array<vec4<u32>,5>, }
@group(0) @binding(0) var<storage,read> program:array<u32>;
@group(0) @binding(1) var<storage,read> guest_ro:array<u32>;
@group(0) @binding(2) var<storage,read_write> guest_lane:array<u32>;
@group(0) @binding(3) var<storage,read_write> guest_atomic:array<atomic<u32>>;
@group(0) @binding(4) var<storage,read_write> control:array<Lane>;
@group(0) @binding(5) var<uniform> launch:Launch;
fn parameter(index:u32)->u32 { return launch.words[index / 4u][index % 4u]; }
@compute @workgroup_size(1)
fn khan_vm(@builtin(global_invocation_id) id:vec3<u32>) {
let lane = id.x;
var s = control[lane];
var authenticated = s.header[0] == FORMAT_VERSION && s.header[1] == PROFILE_ID &&
    parameter(8u) == FORMAT_VERSION && parameter(9u) == PROFILE_ID &&
    s.header[2] == parameter(10u) && s.header[3] == parameter(11u) && s.header[17] == parameter(7u);
for (var i = 0u; i < 8u; i += 1u) {
    authenticated = authenticated && s.header[4u + i] == EXPECTED_PROGRAM[i] && parameter(12u + i) == EXPECTED_PROGRAM[i];
}
if (!authenticated && s.header[16] == 0u) { s.header[16] = FAULT_ILLEGAL_STATE; }
s.header[17] = parameter(7u);
let slots = min(parameter(7u), parameter(6u));
// Uniform trip count. Halted and faulted lanes spend padding fuel, without exits.
for (var tick = 0u; tick < slots; tick += 1u) {
    s.header[17] -= 1u;
    if (s.header[15] != 0u || s.header[16] != 0u) {
        s.header[19] += 1u;
    } else {
        s.header[18] += 1u;
        let old_pc = s.header[12];
        let pc_valid = old_pc % 4u == 0u && old_pc < parameter(0u);
        let safe_pc = min(old_pc / 4u, parameter(0u) / 4u - 1u) * 4u;
        let opcode = program[32u + safe_pc];
        let x = program[33u + safe_pc];
        let y = program[34u + safe_pc];
        let z = program[35u + safe_pc];
        let rx = min(x, 63u); let ry = min(y, 63u); let rz = min(z, 63u);
        let a = s.registers[ry]; let b = s.registers[rz];
        var value = 0u; var writes = false; var set_zero = false;
        var fault = select(FAULT_ILLEGAL_STATE, 0u, pc_valid);
        var jumped = false;
        if (pc_valid) {
DISPATCH
        }
        if (fault != 0u) { s.header[16] = fault; }
        if (writes && fault == 0u) {
            s.registers[rx] = value;
            if (set_zero) { s.header[14] = select(0u, 1u, value == 0u); }
        }
        if (s.header[15] == 0u && s.header[16] == 0u && !jumped) { s.header[12] = old_pc + 4u; }
    }
}
s.header[3] += 1u;
control[lane] = s;
}
'''.replace('SCHEMA_HASH', schema_hash).replace('CONSTANTS', constants)
    outputs = {}
    for form in ('switch', 'select'):
        dispatch = 'switch opcode {\n' if form == 'switch' else 'var recognized = false;\n'
        for row in rows:
            pure = arithmetic(row)
            label = f'opcode == {row["opcode"]}u'
            dispatch += f'// {row["name"]}: {row["operation"]}, flags={row["flag_effect"]}\n'
            dispatch += f'case {row["opcode"]}u: {{ let selected = true;\n' if form == 'switch' else f'{{ let selected = {label}; recognized = recognized || selected;\n'
            if pure:
                expr, fault = pure
                if form == 'switch':
                    dispatch += f'value = {expr}; fault = {fault}; writes = true;\n'
                else:
                    dispatch += f'value = select(value, {expr}, selected); fault = select(fault, {fault}, selected); writes = writes || selected;\n'
            else:
                dispatch += effect(row)
            if row['flag_effect'] == 'set_zero': dispatch += 'set_zero = set_zero || selected;\n'
            dispatch += '}\n'
        dispatch += 'default: { fault = FAULT_ILLEGAL_STATE; }\n}\n' if form == 'switch' else 'if (!recognized) { fault = FAULT_ILLEGAL_STATE; }\n'
        outputs[f'vm-{form}.wgsl'] = prologue.replace('DISPATCH', dispatch)
    return outputs
