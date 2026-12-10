/**
 * Buffer pool row state machine (P010-T04, Proposed): pure bookkeeping, no WebGPU object. A row is `free`, `leased` or
 * `destroyed`. It leaves a lease **only** through `released` (the work that used it is proven complete and its contents
 * are proven wiped) or `destroyed` (anything unproven). There is no time-based transition: a clock is never consulted,
 * so an aged lease whose GPU work might still be running cannot be reclaimed, and a row cannot be handed out twice.
 */
export class PoolError extends Error {
  constructor(code, message) { super(message); this.name = 'PoolError'; this.code = code; }
}
const fail = (code, message) => { throw new PoolError(code, message); };

export class BufferPoolModel {
  #rows = []; #capacity; #nextLease = 1;
  constructor({capacity}) {
    if (!Number.isSafeInteger(capacity) || capacity < 1 || capacity > 4096) fail('POOL_CAPACITY', 'Pool capacity must be an integer in 1..4096');
    this.#capacity = capacity;
  }
  /** Take a free row (most recently freed first) or add a new row below capacity. Returns `{row, lease, fresh}`. */
  checkout() {
    let row = [...this.#rows].reverse().find(candidate => candidate.state === 'free');
    const fresh = row === undefined;
    if (fresh) {
      if (this.#rows.filter(candidate => candidate.state !== 'destroyed').length >= this.#capacity) fail('POOL_EXHAUSTED', 'Every pool row is leased');
      row = {id: this.#rows.length, state: 'free', lease: 0, uses: 0};
      this.#rows.push(row);
    }
    row.state = 'leased'; row.lease = this.#nextLease++; row.uses++;
    return {row: row.id, lease: row.lease, fresh};
  }
  #leased(row, lease) {
    const found = this.#rows[row];
    if (!found) fail('POOL_ROW', 'Unknown pool row');
    if (found.state !== 'leased' || found.lease !== lease) fail('POOL_LEASE', 'The lease is not the row\'s current lease');
    return found;
  }
  /** `evidence` must prove both facts; neither can be inferred from elapsed time. */
  release({row, lease}, evidence) {
    const found = this.#leased(row, lease);
    if (evidence?.completion !== 'known' || evidence?.wiped !== true) fail('POOL_EVIDENCE', 'A row is released only with proven completion and a proven wipe; otherwise it must be destroyed');
    found.state = 'free'; found.lease = 0;
  }
  destroy({row, lease}) { const found = this.#leased(row, lease); found.state = 'destroyed'; found.lease = 0; }
  /** Destroy a free row, e.g. at disposal. */
  destroyFree(row) { const found = this.#rows[row]; if (!found || found.state !== 'free') fail('POOL_ROW', 'Only a free row can be destroyed here'); found.state = 'destroyed'; }
  snapshot() { return Object.freeze({capacity: this.#capacity, rows: this.#rows.map(({id, state, uses}) => Object.freeze({id, state, uses})), leased: this.#rows.filter(r => r.state === 'leased').length, free: this.#rows.filter(r => r.state === 'free').length, destroyed: this.#rows.filter(r => r.state === 'destroyed').length}); }
}
