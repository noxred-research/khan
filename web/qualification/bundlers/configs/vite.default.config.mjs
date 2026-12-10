import {resolve} from 'node:path';

// Probe only: vite build with no options beyond root and the output directory.
export default {root: process.env.KHAN_BUNDLER_STAGE, build: {outDir: resolve(process.env.KHAN_BUNDLER_OUT), emptyOutDir: true}};
