// expect: TS2305
import {unsafeAccess} from '../../generated/scalar/scalar.mjs';
console_free(unsafeAccess);
declare function console_free(value: unknown): void;
