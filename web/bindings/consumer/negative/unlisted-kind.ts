// expect: TS2367
import {KhanError} from '../../generated/scalar/scalar.mjs';
declare const error: KhanError;
if (error.kind === 'made-up-kind') error.detail;
