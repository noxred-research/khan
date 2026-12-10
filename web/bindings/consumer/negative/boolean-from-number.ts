// expect: TS2345
import {init} from '../../generated/scalar/scalar.mjs';
declare const bytes: Uint8Array;
const scalar = await init({bytes});
scalar.both(1, 0);
