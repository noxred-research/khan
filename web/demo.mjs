import { runSaxpy } from './runtime.mjs';
const run = document.querySelector('#run'), result = document.querySelector('#result');
run.addEventListener('click', async () => {
  run.disabled = true; result.textContent = 'Requesting device and executing the bounded probe…';
  try {
    const actual = await runSaxpy({ x: new Float32Array([1, 2, 3]), y: new Float32Array([4, 5, 6]), a: 2, policy: 'gpu-required' });
    const expected = [6, 9, 12];
    if (actual.values.some((value, i) => Math.abs(value - expected[i]) > 1e-6)) throw new Error('GPU result did not match the reference');
    result.textContent = JSON.stringify({ backend: actual.backend, result: [...actual.values], probe: 'passed', qualification: 'not established' }, null, 2);
  } catch (error) { result.textContent = `Probe failed: ${error.code ?? 'RESULT_MISMATCH'}\n${error.message}`; }
  finally { run.disabled = false; }
});
