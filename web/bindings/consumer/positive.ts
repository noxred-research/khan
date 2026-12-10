import {BINDING_INFO, ERROR_TABLE, KhanError, init, liveHandleCount, type ErrorKind, type InitConfig, type ScalarModule} from '../generated/scalar/scalar.mjs';
import {unsafeAccess, type UnsafeAccess} from '../generated/scalar/scalar.unsafe.mjs';

export interface Outcome {
  readonly squared: bigint;
  readonly both: boolean;
  readonly output: string;
  readonly trap: {readonly code: number; readonly kind: ErrorKind; readonly recoverable: boolean; readonly partial_effects: boolean; readonly diagnostic: string | null};
  readonly stateAfterTrap: ScalarModule['state'];
  readonly liveInside: number;
}

/** Type-checked consumer of the generated scalar API: BigInt in/out, typed errors, `using` disposal. */
export async function run(bytes: Uint8Array): Promise<Outcome> {
  let output = '';
  const config: InitConfig = {bytes, output: (text) => { output += text; }, maxOutputBytes: 4096};
  let trap: Outcome['trap'] | undefined;
  let squared = 0n;
  let both = false;
  let stateAfterTrap: ScalarModule['state'] = 'ready';
  let liveInside = 0;
  {
    using scalar = await init(config);
    squared = scalar.square(7n);
    both = scalar.both(true, false);
    scalar.main();
    liveInside = liveHandleCount();
    try {
      scalar.fail();
    } catch (error) {
      if (!(error instanceof KhanError)) throw error;
      trap = {code: error.code, kind: error.kind, recoverable: error.recoverable, partial_effects: error.partial_effects, diagnostic: error.diagnostic};
      stateAfterTrap = scalar.state;
    }
  }
  if (trap === undefined) throw new Error('fail() must trap');
  return {squared, both, output, trap, stateAfterTrap, liveInside};
}

export function kinds(): readonly ErrorKind[] {
  return ERROR_TABLE.map((entry) => entry.kind);
}

export function exportNames(): readonly string[] {
  return BINDING_INFO.exports;
}

export async function rawView(bytes: Uint8Array): Promise<UnsafeAccess['memory']> {
  const scalar = await init({bytes, output: () => undefined});
  try {
    return unsafeAccess(scalar).memory;
  } finally {
    scalar.dispose();
  }
}
