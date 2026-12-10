/** Deterministic scenario lists of the WGSL tile matmul / softmax browser run (P010-T05); shared by the runner and the page. */
export const MATMUL_SHAPES = [
  [1, 1, 1, 1], [1, 1, 5, 1], [1, 1, 0, 1], [1, 0, 5, 5], [1, 5, 5, 0], [1, 7, 9, 5], [1, 8, 8, 8], [1, 9, 9, 9], [1, 16, 17, 15],
  [1, 17, 7, 33], [1, 33, 129, 31], [1, 130, 129, 131], [3, 5, 7, 9], [2, 17, 9, 10], [2, 5, 0, 6], [1, 1, 20000, 1], [1, 512, 32, 512],
  [1, 200, 199, 197], [6, 65, 66, 67], [1, 4099, 3, 5], [1, 2, 5, 4099],
];
export const MATMUL_KINDS = ['uniform', 'signed-zeros'];
export const MATMUL_FAULTS = [
  {id: 'a-nan', shape: [1, 9, 9, 9], edits: [['a', 40, 'nan']]},
  {id: 'b-inf', shape: [1, 9, 9, 9], edits: [['b', 13, 'inf']]},
  {id: 'product-overflow', shape: [1, 9, 9, 9], edits: [['a', 0, 1e30], ['b', 0, 1e30]]},
  {id: 'two-sites-minimum', shape: [1, 17, 5, 3], edits: [['b', 7, '-inf'], ['a', 80, 'nan']]},
  {id: 'batched-a-inf', shape: [3, 5, 7, 9], edits: [['a', 100, 'inf']]},
  {id: 'batched-b-nan', shape: [3, 5, 7, 9], edits: [['b', 150, 'nan']]},
  {id: 'one-by-one', shape: [1, 1, 1, 1], edits: [['a', 0, 'nan']]},
  {id: 'last-element', shape: [1, 130, 129, 131], edits: [['a', 130 * 129 - 1, 'inf'], ['b', 5000, 'nan']]},
  {id: 'sum-overflow', shape: [1, 8, 8, 8], edits: [['a', 63, 3e38], ['b', 63, 3e38]]},
];
export const SOFTMAX_SHAPES = [
  [1, 1], [1, 2], [3, 1], [5, 63], [5, 255], [5, 256], [5, 257], [3, 511], [2, 512], [2, 513], [9, 1025], [1, 4099], [1000, 3], [64, 4097],
  [1, 20000], [257, 65], [1031, 1017], [4, 262139], [1, 1048573], [1048573, 1], [0, 5], [5, 0],
];
export const SOFTMAX_KINDS = ['uniform', 'wide', 'equal', 'cutoff', 'large'];
/** One row of 600,000 zeros then -75.5: every quotient e/total is a subnormal f32, computed by the integer division. */
export const SOFTMAX_SUBNORMAL = {id: 'subnormal-quotients', shape: [1, 1000000]};
export const SOFTMAX_FAULTS = [
  {id: 'nan-first', shape: [5, 70], edits: [[0, 'nan']]},
  {id: 'inf-last', shape: [5, 70], edits: [[349, 'inf']]},
  {id: 'two-minimum', shape: [5, 70], edits: [[140, '-inf'], [71, 'nan']]},
  {id: 'difference-overflow', shape: [5, 70], edits: [[255, 3e38], [210, -3e38]]},
  {id: 'adjacent', shape: [5, 70], edits: [[69, 'nan'], [70, 'inf']]},
  {id: 'mixed-three', shape: [5, 70], edits: [[300, 'nan'], [120, 3e38], [121, -3e38]]},
];
export const matmulId = (shape, relu) => `matmul-${shape.join('x')}-${relu ? 'relu' : 'plain'}`;
export const softmaxId = shape => `softmax-${shape.join('x')}`;
export function scenarioList() {
  const out = [];
  for (const shape of MATMUL_SHAPES) for (const relu of [false, true]) out.push({id: matmulId(shape, relu), kind: 'matmul', args: [...shape, relu]});
  for (const fault of MATMUL_FAULTS) out.push({id: matmulId(fault.shape, true), kind: 'matmul', args: [...fault.shape, true]});
  for (const shape of [...SOFTMAX_SHAPES, SOFTMAX_SUBNORMAL.shape, ...SOFTMAX_FAULTS.map(f => f.shape)]) out.push({id: softmaxId(shape), kind: 'softmax', args: shape});
  const seen = new Set();
  return out.filter(entry => !seen.has(entry.id) && seen.add(entry.id));
}
