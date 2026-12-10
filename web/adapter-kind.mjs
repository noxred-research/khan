/**
 * Adapter kind for implementation selection (P010-T03, Proposed). Only `isFallbackAdapter` (on the adapter or on its
 * `GPUAdapterInfo`) and the coarse `vendor` / `architecture` fields are read. `description`, `device`, `requestAdapterInfo()`
 * and every other property are never touched, so a hostile or fingerprinting-resistant adapter cannot steer selection through
 * them, and a withheld flag is reported as `withheld`, never guessed.
 */
const COARSE = /^[A-Za-z0-9._ -]{0,64}$/;
const coarse = value => typeof value === 'string' && COARSE.test(value) ? value : '';

export function adapterKind(adapter) {
  let flag;
  const direct = adapter?.isFallbackAdapter;
  if (typeof direct === 'boolean') flag = direct;
  const info = adapter?.info;
  if (flag === undefined && info && typeof info === 'object') {
    const nested = info.isFallbackAdapter;
    if (typeof nested === 'boolean') flag = nested;
  }
  const vendor = info && typeof info === 'object' ? coarse(info.vendor) : '';
  const architecture = info && typeof info === 'object' ? coarse(info.architecture) : '';
  return Object.freeze({kind: flag === true ? 'fallback' : flag === false ? 'non-fallback' : 'withheld', vendor, architecture});
}
