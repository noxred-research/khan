// expect: TS2339
import {init} from '../../generated/scalar/scalar.mjs';
declare const bytes: Uint8Array;
const scalar = await init({bytes});
console_free(scalar.exports);
declare function console_free(value: unknown): void;
