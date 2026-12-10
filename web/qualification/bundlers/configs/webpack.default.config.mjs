import {resolve} from 'node:path';

// Probe only: webpack with no options beyond the entry and the output directory, to record what the loader's module
// graph needs from a configuration (see build-bundles.mjs `probeDefaults`). Not used for the qualification build.
export default {mode: 'production', context: process.env.KHAN_BUNDLER_STAGE, entry: './src/app.mjs', output: {path: resolve(process.env.KHAN_BUNDLER_OUT), filename: 'app.js'}};
