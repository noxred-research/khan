"""Independent executable oracle over a view exported by the real Rust verifier.

This consumes its immutable image identity and sealed, typed arrays. It is not a
second image parser or verifier and cannot issue host continuation authority.
"""
import hashlib
import json
import sys

MASK = (1 << 32) - 1

def signed(value):
    return value if value < (1 << 31) else value - (1 << 32)

class ReferenceContext:
    def __init__(self, program, state, memory, lane):
        self.program, self.state, self.memory, self.lane = program, state, memory, lane
        self.jumped = False

    def fault(self, code):
        if self.state['fault'] == 0:
            self.state['fault'] = code

    def put(self, destination, value, zero):
        value &= MASK
        self.state['registers'][destination] = value
        if zero:
            self.state['zero'] = int(value == 0)

    def execute_operation(self, op, kind, word, zero):
        _, x, y, z = word
        s, p = self.state, self.program
        r = s['registers']
        if op == 'nop': return
        if op == 'halt': s['halted'] = 1; return
        if op == 'trap': self.fault(7); return
        if op == 'unsupported': self.fault(6); return
        if op == 'constant': self.put(x, p['constants'][y][1], zero); return
        if op == 'move': self.put(x, r[y], zero); return
        if op == 'lane_id': self.put(x, self.lane, zero); return
        if op == 'push':
            if s['sp'] >= p['stack_limit']: self.fault(5); return
            s['stack'][s['sp']] = r[x]; s['sp'] += 1; return
        if op == 'pop':
            if s['sp'] == 0: self.fault(5); return
            s['sp'] -= 1; self.put(x, s['stack'][s['sp']], zero); return
        if op == 'jump': s['pc'] = x; self.jumped = True; return
        if op == 'branch_false':
            if r[x] == 0: s['pc'] = y; self.jumped = True
            return
        if op in ('load', 'store', 'atomic_add'):
            cls, _, base, length, stride, partitions, _ = p['regions'][y]
            offset = r[z]
            if cls == 2:
                if self.lane >= partitions or offset >= stride: self.fault(4); return
                address = base + self.lane * stride + offset
            else:
                if offset >= length: self.fault(4); return
                address = base + offset
            data = self.memory[{1:'read_only',2:'lane_partitioned',3:'atomic'}[cls]]
            if address >= len(data): self.fault(4); return
            if op == 'load': self.put(x, data[address], zero)
            elif op == 'store': data[address] = r[x]
            else: data[address] = (data[address] + r[x]) & MASK
            return
        a = r[y]
        if op in ('neg', 'bit_not', 'not'):
            value = {'neg': lambda: -a, 'bit_not': lambda: ~a, 'not': lambda: int(a == 0)}[op]()
        else:
            b = r[z]
            if op in ('div', 'rem'):
                if b == 0: self.fault(1); return
                if kind == 'I32' and a == 0x80000000 and b == MASK: self.fault(2); return
                aa, bb = (signed(a), signed(b)) if kind == 'I32' else (a, b)
                quotient = abs(aa) // abs(bb)
                if (aa < 0) != (bb < 0): quotient = -quotient
                value = quotient if op == 'div' else aa - quotient * bb
            elif op in ('shl', 'shr'):
                if b >= 32: self.fault(3); return
                value = a << b if op == 'shl' else ((signed(a) if kind == 'I32' else a) >> b)
            elif op in ('rotl', 'rotr'):
                shift = b % 32
                value = ((a << shift) | (a >> ((32 - shift) % 32))) if op == 'rotl' else ((a >> shift) | (a << ((32 - shift) % 32)))
            else:
                aa, bb = (signed(a), signed(b)) if kind == 'I32' else (a, b)
                operations = {'add': lambda:a+b, 'sub':lambda:a-b, 'mul':lambda:a*b,
                              'bit_and':lambda:a&b, 'and':lambda:a&b, 'bit_or':lambda:a|b,
                              'or':lambda:a|b, 'bit_xor':lambda:a^b, 'eq':lambda:int(a==b), 'lt':lambda:int(aa<bb)}
                if op not in operations: self.fault(6); return
                value = operations[op]()
        self.put(x, value, zero)

def main(dispatch, schema_digest):
    json.dump(run_request(json.load(sys.stdin), dispatch, schema_digest), sys.stdout)

def run_request(request, dispatch, schema_digest):
    p, launch, memory = request['verified'], request['launch'], request['memory']
    # This identity check protects transport corruption; it grants no authority.
    assert hashlib.sha256(bytes.fromhex(p['image_hex'])).hexdigest() == p['digest']
    assert p['schema_digest'] == schema_digest
    initial = request['initial']
    lanes = [dict(pc=p['entry'], sp=0, zero=0, halted=0, fault=0, fuel=launch['fuel'], executed=0, padding=0,
                  registers=([0]*len(p['register_types']) if initial is None else initial[i][:]), stack=[0]*64)
             for i in range(launch['lanes'])]
    fuel = launch['fuel']
    for refill in [0] + request['refills']:
        fuel += refill
        assert fuel <= MASK
        slots = min(fuel, launch['quantum'])
        for lane, s in enumerate(lanes):
            s['fuel'] = fuel
            for _ in range(slots):
                s['fuel'] -= 1
                if s['halted'] or s['fault']: s['padding'] += 1; continue
                s['executed'] += 1
                old_pc = s['pc']
                ctx = ReferenceContext(p, s, memory, lane)
                dispatch[p['instructions'][s['pc']//4][0]](ctx, p['instructions'][s['pc']//4])
                if not s['halted'] and not s['fault'] and not ctx.jumped: s['pc'] = old_pc + 4
        fuel -= slots
        status = 'Faulted' if any(s['fault'] for s in lanes) else 'Complete' if all(s['halted'] for s in lanes) else 'FuelExhausted' if fuel == 0 else 'Yielded'
    outputs = ([s['registers'][p['output']] for s in lanes] if p['output'] is not None else []) if status == 'Complete' else None
    return dict(status=status, fuel=fuel, executed=sum(s['executed'] for s in lanes), padding=sum(s['padding'] for s in lanes), outputs=outputs, memory=memory, lanes=lanes)

