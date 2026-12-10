// expect: TS2322
import {init} from '../../generated/scalar/scalar.mjs';
declare const bytes: Uint8Array;
const scalar = await init({bytes});
const wrong: number = scalar.square(7n);
console_free(wrong);
declare function console_free(value: unknown): void;
