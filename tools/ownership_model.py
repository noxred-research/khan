#!/usr/bin/env python3
"""Gate finite ownership correspondence, cleanup witnesses, source identity, and mutant rejection.

This is tested, non-qualified evidence for the declared finite graph only.
A separately written replica of the ownership-model.md rule table must reproduce the compiled
model's denominators and give every rule M01-M10 accepted and rejected transitions.
Source hashes bind embedded build-input snapshots; they do not authenticate the build toolchain.
"""
from pathlib import Path
import argparse
import hashlib
import json
import subprocess
import sys

CORE = Path(__file__).resolve().parents[1]

# Rule identifiers of docs/spec/ownership-model.md, in table order. The independent replica below
# is written from that table and shares no code with examples/ownership_model.rs.
RULES = {
    'M01': 'Allocate', 'M02': 'Move', 'M03': 'Owner read', 'M04': 'Owner write', 'M05': 'Drop',
    'M06': 'Shared borrow', 'M07': 'Exclusive borrow', 'M08': 'Loan read', 'M09': 'Loan write',
    'M10': 'End loan',
}
# Rules of the typed model (handle tokens and returned-loan views) and of the control-flow programs.
TYPED_RULES = {
    'T01': 'Strong creation', 'T02': 'Weak creation', 'T03': 'Strong retain', 'T04': 'Strong downgrade',
    'T05': 'Weak retain', 'T06': 'Handle drop', 'V01': 'View borrow', 'V02': 'View move',
    'V03': 'View end', 'V04': 'View access',
}
CONTROL_RULES = {'J01': 'Acyclic join', 'J02': 'Returned-loan join', 'L01': 'Loop backedge'}
ALL_RULES = {**RULES, **TYPED_RULES, **CONTROL_RULES}
CANARIES = (
    ('--canary-allow-renamed-join-loans', (b'MODEL_CONTROL_MISMATCH', b'"O200"')),
    ('--canary-allow-loop-carried-replacement', (b'MODEL_CONTROL_MISMATCH', b'"O200"')),
    ('--canary-allow-retain-through-exclusive-loan', (b'TYPED_MISMATCH', b'"O101"')),
    ('--canary-allow-write-through-shared-view', (b'TYPED_MISMATCH', b'"O101"')),
    ('--canary-allow-cross-root-join', (b'MODEL_SOURCE_MISMATCH', b'expected_accept=true')),
)
PLACES = 3
LOANS = 2
STATE_CEILING = 10_000
TYPED_STATE_CEILING = 200_000
ARM_LENGTH = 2
PAIR_ARM_LENGTH = 1


def actions():
    """The 39-action alphabet as (rule, operands) pairs: operands are places, loan ids or kinds."""
    result = []
    for place in range(PLACES):
        result.append(('M01', (place,)))
        result.append(('M05', (place,)))
        result.extend(('M02', (place, to)) for to in range(PLACES))
        result.append(('M03', (place,)))
        result.append(('M04', (place,)))
        for loan in range(LOANS):
            result.append(('M06', (loan, place)))
            result.append(('M07', (loan, place)))
    for loan in range(LOANS):
        result.append(('M10', (loan,)))
        result.append(('M08', (loan,)))
        result.append(('M09', (loan,)))
    return result


def successor(state, rule, operands, canary=False):
    """Return the successor state, or None when the rule's precondition fails."""
    owners, loans = state
    on = lambda allocation: [loan for loan in loans if loan is not None and loan[0] == allocation]
    if rule == 'M01':
        if owners[operands[0]] is not None:
            return None
        free = [label for label in range(PLACES) if label not in owners]
        if not free:
            return None
        return (owners[:operands[0]] + (free[0],) + owners[operands[0] + 1:], loans)
    if rule in ('M02', 'M03', 'M04', 'M05'):
        allocation = owners[operands[0]]
        if allocation is None:
            return None
        if rule == 'M02':
            if owners[operands[1]] is not None or on(allocation):
                return None
            moved = list(owners)
            moved[operands[0]], moved[operands[1]] = None, allocation
            return (tuple(moved), loans)
        if rule == 'M03':
            return None if any(loan[1] for loan in on(allocation)) else state
        if rule == 'M04':
            return None if on(allocation) else state
        if on(allocation):
            return None
        return (owners[:operands[0]] + (None,) + owners[operands[0] + 1:], loans)
    if rule in ('M06', 'M07'):
        loan_id, place = operands
        allocation = owners[place]
        if allocation is None or loans[loan_id] is not None:
            return None
        exclusive = rule == 'M07'
        if not canary and (on(allocation) if exclusive else any(loan[1] for loan in on(allocation))):
            return None
        return (owners, loans[:loan_id] + ((allocation, exclusive),) + loans[loan_id + 1:])
    loan = loans[operands[0]]
    if loan is None or (rule == 'M09' and not loan[1]):
        return None
    if rule == 'M10':
        return (owners, loans[:operands[0]] + (None,) + loans[operands[0] + 1:])
    return state


def invariant(state):
    owners, loans = state
    live = [owner for owner in owners if owner is not None]
    held = [loan for loan in loans if loan is not None]
    return (len(live) == len(set(live))
            and all(allocation in live for allocation, _ in held)
            and all(not exclusive or sum(1 for other, _ in held if other == allocation) == 1
                    for allocation, exclusive in held))


def cleanup_reaches_empty(state):
    """M10 for every loan, then M05 for every owner, each step admitted by its own rule."""
    for loan in range(LOANS):
        if state[1][loan] is not None:
            state = successor(state, 'M10', (loan,))
            if state is None:
                return False
    for place in range(PLACES):
        if state[0][place] is not None:
            state = successor(state, 'M05', (place,))
            if state is None:
                return False
    return state == ((None,) * PLACES, (None,) * LOANS)


_REPLICA = None


def replica():
    """Independent breadth-first exploration; per-rule accepted/rejected denominators."""
    global _REPLICA
    if _REPLICA is not None:
        return _REPLICA
    alphabet = actions()
    initial = ((None,) * PLACES, (None,) * LOANS)
    depth = {initial: 0}
    witness = {initial: ()}
    queue = [initial]
    rules = {rule: {'accepted': 0, 'rejected': 0} for rule in RULES}
    cleanup_states = 0
    for state in queue:
        if not invariant(state):
            raise ValueError(f'independent model invariant failure: {state}')
        if not cleanup_reaches_empty(state):
            raise ValueError(f'independent model cleanup failure: {state}')
        cleanup_states += 1
        for rule, operands in alphabet:
            following = successor(state, rule, operands)
            if following is None:
                rules[rule]['rejected'] += 1
                continue
            rules[rule]['accepted'] += 1
            if not invariant(following):
                raise ValueError(f'independent model preservation failure: {rule} {operands}')
            if following not in depth:
                if len(depth) >= STATE_CEILING:
                    raise ValueError('independent model state ceiling reached before closure')
                depth[following] = depth[state] + 1
                witness[following] = witness[state] + (_as_action(rule, operands),)
                queue.append(following)
    # Negative control: dropping the loan-conflict guard reaches a state violating I3.
    mutant_violation = False
    for state in queue:
        for rule, operands in alphabet:
            if rule in ('M06', 'M07'):
                following = successor(state, rule, operands, canary=True)
                if following is not None and not invariant(following):
                    mutant_violation = True
    _REPLICA = {
        'states': len(queue), 'actions_per_state': len(alphabet),
        'accepted_transitions': sum(entry['accepted'] for entry in rules.values()),
        'rejected_transitions': sum(entry['rejected'] for entry in rules.values()),
        'maximum_witness_length': max(depth.values()),
        'cleanup_progress_checked_states': cleanup_states,
        'rules': rules, 'canary_violates_invariant': mutant_violation,
        'witnesses': list(witness.values()),
    }
    return _REPLICA


def _as_action(rule, operands):
    """Straight-line action tuple of the control-flow replica for a rule/operand pair."""
    if rule == 'M01':
        return ('alloc', operands[0])
    if rule == 'M05':
        return ('drop', operands[0])
    if rule == 'M02':
        return ('move', operands[0], operands[1])
    if rule in ('M03', 'M04'):
        return ('access', operands[0], rule == 'M04')
    if rule in ('M06', 'M07'):
        return ('borrow', operands[0], operands[1], rule == 'M07')
    if rule == 'M10':
        return ('endloan', operands[0])
    return ('loanaccess', operands[0], rule == 'M09')


# ---------------------------------------------------------------------------------------------
# Typed model replica. A cell is None (empty), (kind, label) for an owner of kind 'H' heap, 'S'
# strong or 'W' weak token, or ('V', loan) for the view place of a loan. A loan is
# (target label, exclusive, view-backed). Written from the rules T01-T06 and V01-V04.

def typed_actions():
    result = []
    places = range(PLACES)
    for p in places:
        result += [('alloc', p), ('drop', p), ('weak', p), ('sdrop', p), ('endview', p),
                   ('access', p, False), ('access', p, True)]
        for q in places:
            result += [('move', p, q), ('new', p, q), ('retain', p, q), ('downgrade', p, q),
                       ('wretain', p, q), ('viewmove', p, q, False), ('viewmove', p, q, True)]
        result += [('foreign', h, p, (p + 1) % PLACES) for h in ('retain', 'downgrade', 'wretain')]
        for loan in range(LOANS):
            for exclusive in (False, True):
                result.append(('borrow', loan, p, exclusive))
                result += [('viewborrow', loan, p, q, exclusive) for q in places]
    for loan in range(LOANS):
        result += [('endloan', loan), ('loanaccess', loan, False), ('loanaccess', loan, True)]
    return result


def _named(loans, label):
    return any(loan is not None and loan[0] == label for loan in loans)


def _compatible(loans, label, exclusive):
    return all(loan is None or loan[0] != label or (not exclusive and not loan[1]) for loan in loans)


def _fresh(cells):
    used = {cell[1] for cell in cells if cell is not None and cell[0] != 'V'}
    return next((label for label in range(PLACES) if label not in used), None)


def _token(cells, loans, place):
    """Kind of the token a count operation may read: an unencumbered owner or a shared view of one."""
    cell = cells[place]
    if cell is None:
        return None
    if cell[0] != 'V':
        return cell[0] if _compatible(loans, cell[1], False) else None
    target, exclusive, _ = loans[cell[1]]
    if exclusive:
        return None
    return next((c[0] for c in cells if c is not None and c[0] != 'V' and c[1] == target), None)


def typed_step(state, act):
    """Return ('accept', state), ('reject',) or ('skip',)."""
    cells, loans = state
    kind = act[0]
    reject = ('reject',)

    def with_cell(place, value):
        return cells[:place] + (value,) + cells[place + 1:]

    def with_loan(loan, value):
        return loans[:loan] + (value,) + loans[loan + 1:]

    if kind == 'alloc':
        label = _fresh(cells)
        if cells[act[1]] is not None or label is None:
            return reject
        return ('accept', (with_cell(act[1], ('H', label)), loans))
    if kind == 'weak':
        label = _fresh(cells)
        if cells[act[1]] is not None or label is None:
            return reject
        return ('accept', (with_cell(act[1], ('W', label)), loans))
    if kind == 'foreign':
        return reject
    if kind == 'move':
        _, p, q = act
        cell = cells[p]
        if cell is None or cell[0] == 'V' or cells[q] is not None or _named(loans, cell[1]):
            return reject
        moved = with_cell(p, None)
        return ('accept', (moved[:q] + (cell,) + moved[q + 1:], loans))
    if kind == 'access':
        _, p, write = act
        cell = cells[p]
        if cell is None:
            return reject
        if cell[0] == 'V':
            return ('accept', state) if not write or loans[cell[1]][1] else reject
        return ('accept', state) if _compatible(loans, cell[1], write) else reject
    if kind == 'drop':
        cell = cells[act[1]]
        if cell is None or cell[0] == 'V' or _named(loans, cell[1]):
            return reject
        return ('accept', (with_cell(act[1], None), loans))
    if kind == 'sdrop':
        cell = cells[act[1]]
        if cell is None or cell[0] in ('V', 'H') or _named(loans, cell[1]):
            return reject
        return ('accept', (with_cell(act[1], None), loans))
    if kind in ('borrow', 'viewborrow'):
        loan, p = act[1], act[2]
        exclusive = act[-1]
        cell = cells[p]
        if cell is not None and cell[0] == 'V':
            return ('skip',)
        if cell is None or loans[loan] is not None or not _compatible(loans, cell[1], exclusive):
            return reject
        if kind == 'borrow':
            return ('accept', (cells, with_loan(loan, (cell[1], exclusive, False))))
        q = act[3]
        if cells[q] is not None:
            return reject
        return ('accept', (with_cell(q, ('V', loan)), with_loan(loan, (cell[1], exclusive, True))))
    if kind == 'loanaccess':
        loan = loans[act[1]]
        if loan is None or (act[2] and not loan[1]):
            return reject
        return ('accept', state)
    if kind == 'endloan':
        loan = loans[act[1]]
        if loan is None or loan[2]:
            return reject
        return ('accept', (cells, with_loan(act[1], None)))
    if kind == 'new':
        _, p, q = act
        cell = cells[p]
        if cell is None or cell[0] != 'H' or cells[q] is not None or _named(loans, cell[1]):
            return reject
        retired = with_cell(p, None)
        label = _fresh(retired)
        if label is None:
            return reject
        return ('accept', (retired[:q] + (('S', label),) + retired[q + 1:], loans))
    if kind in ('retain', 'downgrade', 'wretain'):
        _, p, q = act
        wanted = 'W' if kind == 'wretain' else 'S'
        label = _fresh(cells)
        if _token(cells, loans, p) != wanted or cells[q] is not None or label is None:
            return reject
        produced = 'S' if kind == 'retain' else 'W'
        return ('accept', (with_cell(q, (produced, label)), loans))
    if kind == 'viewmove':
        _, p, q, exclusive = act
        cell = cells[p]
        if cell is None or cell[0] != 'V' or cells[q] is not None or (exclusive and not loans[cell[1]][1]):
            return reject
        moved = with_cell(p, None)
        target = loans[cell[1]][0]
        return ('accept', (moved[:q] + (cell,) + moved[q + 1:], with_loan(cell[1], (target, exclusive, True))))
    if kind == 'endview':
        cell = cells[act[1]]
        if cell is None or cell[0] != 'V':
            return reject
        return ('accept', (with_cell(act[1], None), with_loan(cell[1], None)))
    raise ValueError(act)


def typed_invariant(state):
    cells, loans = state
    owners = [cell[1] for cell in cells if cell is not None and cell[0] != 'V']
    held = [loan for loan in loans if loan is not None]
    views = all(sum(1 for cell in cells if cell == ('V', loan)) == (1 if loans[loan] is not None and loans[loan][2] else 0)
                for loan in range(LOANS))
    return (len(owners) == len(set(owners)) and views
            and all(target in owners for target, _, _ in held)
            and all(not exclusive or sum(1 for other, _, _ in held if other == target) == 1
                    for target, exclusive, _ in held))


def typed_cleanup_reaches_empty(state):
    cells, loans = state
    for place, cell in enumerate(cells):
        if cell is not None and cell[0] == 'V':
            state = typed_step(state, ('endview', place))[1]
    for loan, slot in enumerate(state[1]):
        if slot is not None and not slot[2]:
            state = typed_step(state, ('endloan', loan))[1]
    for place, cell in enumerate(state[0]):
        if cell is not None:
            outcome = typed_step(state, ('drop', place))
            if outcome[0] != 'accept':
                return False
            state = outcome[1]
    return state == ((None,) * PLACES, (None,) * LOANS)


def typed_rule(act, state):
    kind = act[0]
    if kind == 'access':
        cell = state[0][act[1]]
        if cell is not None and cell[0] == 'V':
            return 'V04'
        return 'M04' if act[2] else 'M03'
    if kind in ('borrow', 'viewborrow'):
        return 'V01' if kind == 'viewborrow' else ('M07' if act[3] else 'M06')
    if kind == 'foreign':
        return {'retain': 'T03', 'downgrade': 'T04', 'wretain': 'T05'}[act[1]]
    return {'alloc': 'M01', 'move': 'M02', 'drop': 'M05', 'loanaccess': 'M09' if act[-1] else 'M08', 'endloan': 'M10',
            'new': 'T01', 'weak': 'T02', 'retain': 'T03', 'downgrade': 'T04', 'wretain': 'T05', 'sdrop': 'T06',
            'viewmove': 'V02', 'endview': 'V03'}[kind]


_TYPED = None


def typed_replica():
    global _TYPED
    if _TYPED is not None:
        return _TYPED
    alphabet = typed_actions()
    initial = ((None,) * PLACES, (None,) * LOANS)
    depth = {initial: 0}
    queue = [initial]
    rules = {rule: {'accepted': 0, 'rejected': 0} for rule in list(RULES) + list(TYPED_RULES)}
    accepted = rejected = skipped = 0
    for state in queue:
        if not typed_invariant(state) or not typed_cleanup_reaches_empty(state):
            raise ValueError(f'independent typed model invariant or cleanup failure: {state}')
        for act in alphabet:
            outcome = typed_step(state, act)
            if outcome[0] == 'skip':
                skipped += 1
                continue
            rule = typed_rule(act, state)
            if outcome[0] == 'reject':
                rejected += 1
                rules[rule]['rejected'] += 1
                continue
            accepted += 1
            rules[rule]['accepted'] += 1
            following = outcome[1]
            if not typed_invariant(following):
                raise ValueError(f'independent typed model preservation failure: {act}')
            if following not in depth:
                if len(depth) >= TYPED_STATE_CEILING:
                    raise ValueError('independent typed model state ceiling reached before closure')
                depth[following] = depth[state] + 1
                queue.append(following)
    _TYPED = {'states': len(queue), 'actions_per_state': len(alphabet), 'accepted_transitions': accepted,
              'rejected_transitions': rejected, 'skipped_reborrow_actions': skipped,
              'maximum_witness_length': max(depth.values()), 'cleanup_progress_checked_states': len(queue),
              'rules': rules}
    return _TYPED


# ---------------------------------------------------------------------------------------------
# Control-flow replica. Owners and loans carry the origin (block, operation index) of the operation
# that created them; a diamond joins two arms and a natural loop must return to its header state.

def _origin_step(state, act, at):
    owners, loans = state
    kind = act[0]
    if kind == 'alloc':
        return (owners[:act[1]] + (at,) + owners[act[1] + 1:], loans) if owners[act[1]] is None else None
    if kind == 'move':
        origin = owners[act[1]]
        if origin is None or owners[act[2]] is not None or any(l is not None and l[0] == origin for l in loans):
            return None
        moved = owners[:act[1]] + (None,) + owners[act[1] + 1:]
        return (moved[:act[2]] + (origin,) + moved[act[2] + 1:], loans)
    if kind == 'drop':
        origin = owners[act[1]]
        if origin is None or any(l is not None and l[0] == origin for l in loans):
            return None
        return (owners[:act[1]] + (None,) + owners[act[1] + 1:], loans)
    if kind == 'access':
        origin = owners[act[1]]
        if origin is None:
            return None
        write = act[2]
        ok = all(l is None or l[0] != origin or (not write and not l[1]) for l in loans)
        return state if ok else None
    if kind == 'borrow':
        loan, place, exclusive = act[1], act[2], act[3]
        origin = owners[place]
        if origin is None or loans[loan] is not None:
            return None
        if not all(l is None or l[0] != origin or (not exclusive and not l[1]) for l in loans):
            return None
        return (owners, loans[:loan] + ((origin, exclusive, at),) + loans[loan + 1:])
    if kind == 'loanaccess':
        slot = loans[act[1]]
        return state if slot is not None and (not act[2] or slot[1]) else None
    if kind == 'endloan':
        return (owners, loans[:act[1]] + (None,) + loans[act[1] + 1:]) if loans[act[1]] is not None else None
    raise ValueError(act)


def base_actions():
    """The 39 straight-line actions in alphabet order, as tuples."""
    result = []
    for p in range(PLACES):
        result += [('alloc', p), ('drop', p)]
        result += [('move', p, q) for q in range(PLACES)]
        result += [('access', p, False), ('access', p, True)]
        for loan in range(LOANS):
            result += [('borrow', loan, p, False), ('borrow', loan, p, True)]
    for loan in range(LOANS):
        result += [('endloan', loan), ('loanaccess', loan, False), ('loanaccess', loan, True)]
    return result


def _named_origin(state, origin):
    return any(l is not None and l[0] == origin for l in state[1])


def origin_join(a, b):
    """Diamond join of the arms in blocks 1 and 2."""
    if a[1] != b[1]:
        return None
    merged = list(a[0])
    for place in range(PLACES):
        x, y = a[0][place], b[0][place]
        if x is None and y is None:
            continue
        if x is not None and y is not None and x == y:
            continue
        if x is not None and y is not None and x[0] == 1 and y[0] == 2 \
                and not _named_origin(a, x) and not _named_origin(b, y):
            merged[place] = (255, place)
            continue
        return None
    return (tuple(merged), a[1])


def _canonical(state, block):
    owners, loans = state
    fresh = lambda origin: origin[0] == block
    o = tuple(None if x is None else (fresh(x), 0 if fresh(x) else x[1]) for x in owners)
    l = tuple(None if x is None else
              ((owners.index(x[0]) if x[0] in owners else None), x[1], fresh(x[2]), 0 if fresh(x[2]) else x[2][1])
              for x in loans)
    return (o, l)


def _arm_outcomes(start, alphabet, block, length):
    seen = {}
    order = []
    frontier = [((), start)]
    for _ in range(length + 1):
        following = []
        for sequence, state in frontier:
            key = _canonical(state, block)
            if key in seen:
                continue
            seen[key] = (sequence, state)
            order.append(key)
            if len(sequence) < length:
                for act in alphabet:
                    after = _origin_step(state, act, (block, len(sequence)))
                    if after is not None:
                        following.append((sequence + (act,), after))
        frontier = following
    return [seen[key] for key in sorted(seen, key=repr)]  # order is irrelevant to the counts below


def _rule_family(act):
    kind = act[0]
    if kind == 'access':
        return (3, act[2])
    if kind == 'borrow':
        return (5, act[3])
    if kind == 'loanaccess':
        return (6, act[2])
    return ({'alloc': 1, 'move': 2, 'drop': 4, 'endloan': 7}[kind], False)


_CONTROL = None
_SOURCE = None


def source_join_replica():
    """Returned-loan join normalization (RL013) over two-parameter functions with two returning arms.

    Parameters are `in` or `inout`; the declared result names a root and a permission; each arm calls
    `view`, `read_only` or `edit` on a root. Written from the rule: both arms valid, same root and
    permission, no weaker than the declared relationship (an exclusive pair may return as shared)."""
    global _SOURCE
    if _SOURCE is not None:
        return _SOURCE
    counts = {'cases': 0, 'accepted': 0, 'rejected': 0, 'accepted_with_distinct_creators': 0}
    accessors = ('view', 'read_only', 'edit')
    for ma in (False, True):          # True = inout
        for mb in (False, True):
            modes = (ma, mb)
            for declared_root in (0, 1):
                for declared_exclusive in (False, True):
                    for root_then in (0, 1):
                        for acc_then in accessors:
                            for root_else in (0, 1):
                                for acc_else in accessors:
                                    counts['cases'] += 1
                                    arms = ((root_then, acc_then), (root_else, acc_else))
                                    valid = all(acc == 'view' or modes[root] for root, acc in arms)
                                    exclusive = [acc == 'edit' for _, acc in arms]
                                    accepted = (valid and root_then == root_else == declared_root
                                                and exclusive[0] == exclusive[1]
                                                and (not declared_exclusive or exclusive[0]))
                                    if accepted:
                                        counts['accepted'] += 1
                                        counts['accepted_with_distinct_creators'] += acc_then != acc_else
                                    else:
                                        counts['rejected'] += 1
    _SOURCE = counts
    return counts


def control_replica(model_prefixes):
    """Count diamond and loop programs over every reachable straight-line state."""
    global _CONTROL
    if _CONTROL is not None:
        return _CONTROL
    alphabet = base_actions()
    counts = dict.fromkeys(
        ('prefix_states', 'diamond_joins_accepted', 'diamond_joins_rejected', 'reconciled_fresh_owner_joins',
         'diamond_arm_rejections', 'loop_backedges_accepted', 'loop_backedges_rejected', 'loop_body_rejections'), 0)
    for prefix in model_prefixes:
        start = ((None,) * PLACES, (None,) * LOANS)
        for position, act in enumerate(prefix):
            start = _origin_step(start, act, (0, position))
        counts['prefix_states'] += 1
        families = set()
        for act in alphabet:
            if _origin_step(start, act, (1, 0)) is not None:
                continue
            family = _rule_family(act)
            if family in families:
                continue
            families.add(family)
            counts['diamond_arm_rejections'] += 2
            counts['loop_body_rejections'] += 1
        yes_arms = _arm_outcomes(start, alphabet, 1, ARM_LENGTH)
        no_arms = _arm_outcomes(start, alphabet, 2, ARM_LENGTH)
        for yes, yes_end in yes_arms:
            for no, no_end in no_arms:
                short = len(yes) <= PAIR_ARM_LENGTH and len(no) <= PAIR_ARM_LENGTH
                peer = not yes or not no or yes == no
                if not (short or peer):
                    continue
                merged = origin_join(yes_end, no_end)
                if merged is None:
                    counts['diamond_joins_rejected'] += 1
                else:
                    counts['diamond_joins_accepted'] += 1
                    if yes_end[0] != no_end[0]:
                        counts['reconciled_fresh_owner_joins'] += 1
        for body, end in no_arms:
            counts['loop_backedges_accepted' if end == start else 'loop_backedges_rejected'] += 1
    _CONTROL = counts
    return counts


def observe(binary, arguments):
    result = subprocess.run([str(binary), *arguments], capture_output=True, timeout=1800)
    if len(result.stdout) + len(result.stderr) > 1024 * 1024:
        raise ValueError("ownership model output budget exceeded")
    return result


def check(binary):
    inputs = {
        "executable_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "model_sha256": hashlib.sha256((CORE / "examples/ownership_model.rs").read_bytes()).hexdigest(),
        "verifier_sha256": hashlib.sha256((CORE / "src/ownership.rs").read_bytes()).hexdigest(),
        "gate_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
    }
    positive = observe(binary, [])
    if positive.returncode != 0:
        raise ValueError(f"ownership model failed: {positive.stderr.decode(errors='replace')}")
    report = json.loads(positive.stdout)
    if not isinstance(report, dict):
        raise ValueError("ownership model report is not an object")
    if (report.get("schema_version") != 1
            or report.get("kind") != "khan-finite-ownership-correspondence"
            or report.get("model_revision") != "heap-owner-loans-2"
            or report.get("claim_class") != "tested"
            or report.get("closed_reachable_state_graph") is not True
            or report.get("qualification") != "not-qualified"
            or report.get("publication_authorized") is not False
            or report.get("production_entrypoint") != "khan::ownership::verify"
            or report.get("bounds") != {"places": 3, "loan_ids": 2, "state_ceiling": 10_000}):
        raise ValueError("ownership model did not establish the declared bounded graph closure")
    if report.get("compiled_source_sha256") != {
            "model": inputs["model_sha256"], "verifier": inputs["verifier_sha256"]}:
        raise ValueError("ownership model executable has stale model or verifier source identities")
    for field in ("states", "actions_per_state", "accepted_transitions", "rejected_transitions",
                  "cleanup_progress_checked_states"):
        if type(report.get(field)) is not int or report[field] <= 0:
            raise ValueError(f"invalid or vacuous model denominator: {field}")
    if report["states"] > 10_000 or report["actions_per_state"] != 39:
        raise ValueError("ownership model denominator is outside the declared finite scope")
    if report["states"] * report["actions_per_state"] != report["accepted_transitions"] + report["rejected_transitions"]:
        raise ValueError("ownership model transition denominator mismatch")
    if report.get("cleanup_progress_checked_states") != report["states"]:
        raise ValueError("ownership model did not check cleanup progress at every reachable state")
    canary = observe(binary, ["--canary-allow-conflicting-loans"])
    if canary.returncode != 1 or b"MODEL_MISMATCH" not in canary.stderr or b'code: "O101"' not in canary.stderr:
        raise ValueError("ownership model conflicting-loan canary was not killed by production verification")
    independent = replica()
    for field in ('states', 'actions_per_state', 'accepted_transitions', 'rejected_transitions',
                  'maximum_witness_length', 'cleanup_progress_checked_states'):
        if independent[field] != report.get(field):
            raise ValueError(f'independent model disagrees with the compiled model: {field}')
    vacuous = sorted(rule for rule, counts in independent['rules'].items()
                     if not counts['accepted'] or not counts['rejected'])
    if vacuous or independent['canary_violates_invariant'] is not True:
        raise ValueError(f'independent model rule evidence is vacuous or its canary survived: {vacuous}')
    typed = typed_replica()
    reported_typed = report.get('typed_model')
    if (not isinstance(reported_typed, dict) or reported_typed.get('claim_class') != 'tested'
            or reported_typed.get('model_revision') != 'typed-handles-views-1'
            or reported_typed.get('bounds') != {'places': PLACES, 'loan_ids': LOANS, 'state_ceiling': TYPED_STATE_CEILING}):
        raise ValueError('typed model did not establish the declared bounded graph closure')
    for field in ('states', 'actions_per_state', 'accepted_transitions', 'rejected_transitions',
                  'skipped_reborrow_actions', 'maximum_witness_length', 'cleanup_progress_checked_states'):
        if reported_typed.get(field) != typed.get(field if field not in ('accepted_transitions', 'rejected_transitions')
                                                    else field):
            raise ValueError(f'independent typed model disagrees with the compiled typed model: {field}')
    if (reported_typed['states'] * reported_typed['actions_per_state']
            != reported_typed['accepted_transitions'] + reported_typed['rejected_transitions'] + reported_typed['skipped_reborrow_actions']):
        raise ValueError('typed model transition denominator mismatch')
    if reported_typed.get('family_symmetry') != {'atomic_sequences_accepted': 2, 'foreign_family_rejections': 6}:
        raise ValueError('typed model Atomic-family symmetry evidence is missing')
    control = control_replica(independent['witnesses'])
    reported_control = report.get('control_flow')
    if (not isinstance(reported_control, dict) or reported_control.get('claim_class') != 'tested'
            or reported_control.get('bounds') != {'diamond_blocks': 4, 'loop_blocks': 4, 'arm_length': ARM_LENGTH,
                                                  'pair_arm_length': PAIR_ARM_LENGTH}):
        raise ValueError('control-flow model did not declare its bounds')
    for field, value in control.items():
        if reported_control.get(field) != value:
            raise ValueError(f'independent control-flow model disagrees with the compiled model: {field}')
    source = source_join_replica()
    reported_source = report.get('returned_loan_joins')
    if (not isinstance(reported_source, dict) or reported_source.get('claim_class') != 'tested'
            or reported_source.get('comparison') != 'khan::compile_with_profile(ReturnedLoansExperiment0)'):
        raise ValueError('returned-loan join model did not declare its source-pipeline comparison')
    for field, value in source.items():
        if reported_source.get(field) != value:
            raise ValueError(f'independent returned-loan join model disagrees with the compiled model: {field}')
    vacuous = sorted(rule for rule, counts in typed['rules'].items() if not counts['accepted'] or not counts['rejected'])
    control_rules = {'J01': {'accepted': control['diamond_joins_accepted'], 'rejected': control['diamond_joins_rejected']},
                     'J02': {'accepted': source['accepted'], 'rejected': source['rejected']},
                     'L01': {'accepted': control['loop_backedges_accepted'], 'rejected': control['loop_backedges_rejected']}}
    vacuous += sorted(rule for rule, counts in control_rules.items() if not counts['accepted'] or not counts['rejected'])
    if vacuous:
        raise ValueError(f'independent typed or control-flow rule evidence is vacuous: {vacuous}')
    canaries = []
    for flag, markers in CANARIES:
        run = observe(binary, [flag])
        if run.returncode != 1 or any(marker not in run.stderr for marker in markers):
            raise ValueError(f'ownership model canary {flag} was not killed by production verification')
        canaries.append({'flag': flag, 'exit_code': run.returncode, 'killed': True,
                         'stderr_sha256': hashlib.sha256(run.stderr).hexdigest(),
                         'diagnostic': run.stderr.decode('utf8', 'strict')[:600]})
    current_inputs = {
        "executable_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "model_sha256": hashlib.sha256((CORE / "examples/ownership_model.rs").read_bytes()).hexdigest(),
        "verifier_sha256": hashlib.sha256((CORE / "src/ownership.rs").read_bytes()).hexdigest(),
        "gate_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
    }
    if current_inputs != inputs:
        raise ValueError("ownership model inputs changed during the gate")
    return {
        "schema_version": 1,
        "kind": "khan-finite-ownership-model-gate",
        "claim_class": "tested",
        "qualification": "not-qualified",
        "model": report,
        "independent_model": {
            "claim_class": "tested",
            "statement": "Second, separately written transition system built from the ownership-model.md rule table; "
                         "state, transition and per-rule denominators equal the compiled model's. It does not re-run production verification.",
            **{key: value for key, value in independent.items() if key != 'witnesses'},
            'typed': typed,
            'control_flow': control,
            'returned_loan_joins': source,
            'control_rules': control_rules,
        },
        "canaries": canaries,
        "canary": {
            "exit_code": canary.returncode,
            "killed": True,
            "stdout_sha256": hashlib.sha256(canary.stdout).hexdigest(),
            "stderr_sha256": hashlib.sha256(canary.stderr).hexdigest(),
            "diagnostic": canary.stderr.decode("utf8", "strict"),
        },
        "inputs": inputs,
        "publication_authorized": False,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="explicit locally built model executable")
    args = parser.parse_args()
    try:
        binary = args.binary.resolve(strict=True)
        print(json.dumps(check(binary), indent=2))
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        print(f"ownership model gate failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
