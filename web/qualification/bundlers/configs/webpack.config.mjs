import {resolve} from 'node:path';

// webpack 5, production mode, content-hashed output, no extra plugins. KHAN_BUNDLER_STAGE is the staging directory
// (src/app.mjs + the generated src/loader-entry.mjs); KHAN_BUNDLER_OUT is the output directory.
const stage = process.env.KHAN_BUNDLER_STAGE;
export default {
  mode: 'production',
  context: stage,
  entry: './src/app.mjs',
  target: ['web', 'es2022'],
  devtool: false,
  output: {path: resolve(process.env.KHAN_BUNDLER_OUT), filename: 'assets/app.[contenthash:12].js', module: true, chunkFormat: 'module', clean: true},
  experiments: {outputModule: true},
  // The page loads the bundle as a module script, so import.meta.url must stay the bundle's runtime URL (webpack would
  // otherwise replace it with the build machine's file: URL), and the loader's `new URL('./x', import.meta.url)`
  // fallback in worker-runtime must not be turned into an asset module.
  module: {parser: {javascript: {importMeta: false, url: false}}},
  // The loader's Node-only branch does `await import('node:worker_threads')`; it never runs in a browser.
  externals: {'node:worker_threads': 'import node:worker_threads'},
  performance: {hints: false},
};
