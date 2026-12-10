import test from 'node:test';
import assert from 'node:assert/strict';
import {BufferPoolModel, PoolError} from '../gpu-pool.mjs';

const code = fn => { try { fn(); } catch (error) { if (error instanceof PoolError) return error.code; throw error; } return 'ok'; };

test('a row leaves a lease only through proven release or destruction, and never by time', () => {
  const pool = new BufferPoolModel({capacity: 2});
  const a = pool.checkout();
  assert.deepEqual([a.row, a.fresh], [0, true]);
  assert.equal(code(() => pool.release(a, {completion: 'unknown', wiped: true})), 'POOL_EVIDENCE');
  assert.equal(code(() => pool.release(a, {completion: 'known', wiped: false})), 'POOL_EVIDENCE');
  assert.equal(code(() => pool.release(a, {})), 'POOL_EVIDENCE');
  assert.equal(code(() => pool.release(a)), 'POOL_EVIDENCE');
  assert.equal(code(() => pool.release({row: 0, lease: 999}, {completion: 'known', wiped: true})), 'POOL_LEASE');
  assert.equal(code(() => pool.release({row: 7, lease: 1}, {completion: 'known', wiped: true})), 'POOL_ROW');
  pool.release(a, {completion: 'known', wiped: true});
  assert.equal(code(() => pool.release(a, {completion: 'known', wiped: true})), 'POOL_LEASE', 'a stale lease cannot release twice');
  const again = pool.checkout();
  assert.deepEqual([again.row, again.fresh, again.lease > a.lease], [0, false, true]);
  const b = pool.checkout();
  assert.equal(code(() => pool.checkout()), 'POOL_EXHAUSTED');
  pool.destroy(b);
  assert.equal(code(() => pool.destroy(b)), 'POOL_LEASE');
  assert.equal(pool.snapshot().destroyed, 1);
  const c = pool.checkout();
  assert.equal(c.row, 2, 'a destroyed row is never reused; its capacity slot is');
  assert.equal(code(() => new BufferPoolModel({capacity: 0})), 'POOL_CAPACITY');
  assert.equal(Object.hasOwn(pool, 'tick') || 'reclaim' in pool, false, 'there is no time-based reclaim entry point');
  assert.deepEqual(pool.snapshot().rows.map(r => r.state), ['leased', 'destroyed', 'leased']);
});

/** A tiny shadow of GPU state: what each row holds and whether work on it is still running. */
function simulate(makePool, seed, steps, {timestamped = false} = {}) {
  let state = (seed * 2654435761 >>> 0) || 1;
  const next = n => { state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0; return state % n; };
  const pool = makePool();
  const data = new Map(), inflight = new Set(), wiped = new Set();
  const held = new Map(); // lease -> {row}
  let clock = 0;
  for (let step = 0; step < steps; step++) {
    const op = next(7);
    const leases = [...held.keys()];
    const pick = list => list.length ? list[next(list.length)] : undefined;
    if (op === 0) {
      let taken;
      try { taken = pool.checkout(clock); } catch (error) { if (error instanceof PoolError && error.code === 'POOL_EXHAUSTED') continue; throw error; }
      const bytes = data.get(taken.row) ?? new Uint8Array(8);
      data.set(taken.row, bytes);
      if (taken.fresh) { bytes.fill(0); wiped.add(taken.lease); }
      // The invariants a pool must keep: no work in flight on a handed-out row, contents zero, one lease per row.
      const holders = [...held.values()].filter(entry => entry.row === taken.row);
      if (inflight.has(taken.row)) return {violation: 'handed out while GPU work was in flight', step, seed};
      if (bytes.some(b => b !== 0)) return {violation: 'handed out holding a previous lease\'s data', step, seed};
      if (holders.length) return {violation: 'row leased twice', step, seed};
      held.set(taken.lease, {row: taken.row, lease: taken});
    } else if (op === 1) {
      const lease = pick(leases.filter(l => !inflight.has(held.get(l).row)));
      if (lease === undefined) continue;
      const row = held.get(lease).row; inflight.add(row); data.get(row).fill(1 + next(250)); wiped.delete(lease);
    } else if (op === 2) {
      const row = pick([...inflight]); if (row !== undefined) inflight.delete(row);
    } else if (op === 3) {
      const lease = pick(leases.filter(l => !inflight.has(held.get(l).row)));
      if (lease === undefined) continue;
      data.get(held.get(lease).row).fill(0); wiped.add(lease);
    } else if (op === 4) {
      const lease = pick(leases); if (lease === undefined) continue;
      const entry = held.get(lease);
      const evidence = {completion: inflight.has(entry.row) ? 'unknown' : 'known', wiped: wiped.has(lease)};
      try { pool.release(entry.lease, evidence); held.delete(lease); }
      catch (error) { if (!(error instanceof PoolError)) throw error; if (evidence.completion === 'known' && evidence.wiped) return {violation: 'refused a proven release', step, seed}; }
    } else if (op === 5) {
      const lease = pick(leases); if (lease === undefined) continue;
      const entry = held.get(lease);
      try { pool.destroy(entry.lease); } catch (error) { if (!(error instanceof PoolError)) throw error; }
      held.delete(lease); inflight.delete(entry.row);
    } else clock += 1 + next(40);
  }
  return null;
}

test('a seeded schedule never hands out an in-flight, dirty or twice-leased row (genuine model)', () => {
  for (let seed = 1; seed <= 60; seed++) assert.equal(simulate(() => new BufferPoolModel({capacity: 4}), seed, 3000), null, `seed ${seed}`);
});

/** Mutant 1: the plan's failure, reclaiming a lease by age. A leased row older than a timeout is silently freed. */
class TimestampReclaimPool {
  rows = []; nextLease = 1;
  constructor() {}
  checkout(now = 0) {
    for (const row of this.rows) if (row.state === 'leased' && now - row.since > 60) { row.state = 'free'; }
    let row = this.rows.find(candidate => candidate.state === 'free'); const fresh = !row;
    if (!row) { if (this.rows.filter(r => r.state !== 'destroyed').length >= 4) throw new PoolError('POOL_EXHAUSTED', 'full'); row = {id: this.rows.length, state: 'free'}; this.rows.push(row); }
    row.state = 'leased'; row.since = now; row.lease = this.nextLease++;
    return {row: row.id, lease: row.lease, fresh};
  }
  release({row, lease}, evidence) { const r = this.rows[row]; if (r?.state !== 'leased' || r.lease !== lease) throw new PoolError('POOL_LEASE', 'bad'); if (evidence?.completion !== 'known' || evidence?.wiped !== true) throw new PoolError('POOL_EVIDENCE', 'no'); r.state = 'free'; }
  destroy({row, lease}) { const r = this.rows[row]; if (r?.state !== 'leased' || r.lease !== lease) throw new PoolError('POOL_LEASE', 'bad'); r.state = 'destroyed'; }
}
/** Mutant 2: releases without checking the evidence. */
class TrustingPool extends BufferPoolModel { release(lease) { return super.release(lease, {completion: 'known', wiped: true}); } }

test('the schedule rejects a reclaim-by-timestamp pool and a pool that trusts unproven release', () => {
  const timestamp = [];
  for (let seed = 1; seed <= 60; seed++) { const result = simulate(() => new TimestampReclaimPool(), seed, 3000, {timestamped: true}); if (result) timestamp.push(result); }
  assert.ok(timestamp.length >= 30, `the timestamp mutant was caught on ${timestamp.length} of 60 seeds`);
  assert.ok(timestamp.every(r => /in flight|previous lease|twice/.test(r.violation)));
  const trusting = [];
  for (let seed = 1; seed <= 60; seed++) { const result = simulate(() => new TrustingPool({capacity: 4}), seed, 3000); if (result) trusting.push(result); }
  assert.ok(trusting.length >= 30, `the trusting mutant was caught on ${trusting.length} of 60 seeds`);
});
