// Shared physical namespaces across legacy and partial profiles. Issued or
// reserved namespaces are permanent, including after all resources retire.
// The monotonic counter means upper legacy domains cannot precede later lower
// partial domains. A constant-size conservative frontier reserves every upper
// partner through the greatest partial owner, avoiding an unbounded registry.
const PARTNER_BIT = 1n << 31n;
let nextOwner = 1n;
let highestPartialOwner = 0n;
export function allocateOwner(partial = false) {
  const maximum = (1n << (partial ? 31n : 32n)) - 1n;
  let candidate = nextOwner;
  if (!partial && candidate > PARTNER_BIT && candidate <= PARTNER_BIT + highestPartialOwner) {
    candidate = PARTNER_BIT + highestPartialOwner + 1n;
  }
  if (candidate > maximum) {
    throw Object.assign(new Error('R105: resource owner identifiers exhausted'), {code:'R105'});
  }
  // Compute all fallible/arithmetic results before committing either counter.
  const following = candidate + 1n;
  const reserved = partial ? candidate : highestPartialOwner;
  highestPartialOwner = reserved;
  nextOwner = following;
  return candidate;
}
export function validOwner(owner, partial = false) {
  return typeof owner === 'bigint' && owner > 0n && owner <= (1n << (partial ? 31n : 32n)) - 1n;
}
