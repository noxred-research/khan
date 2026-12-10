// expect: TS2353
import {init} from '../../generated/scalar/scalar.mjs';
declare const bytes: Uint8Array;
await init({bytes, memory: 1});
