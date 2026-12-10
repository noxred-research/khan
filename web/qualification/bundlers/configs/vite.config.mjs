import {resolve} from 'node:path';

// Vite `vite build`, base './'. KHAN_BUNDLER_STAGE is the Vite root (index.html, src/, public/); the relocated web-dist
// reaches the output through the publicDir mechanism (public/static/moved/v9 -> <out>/static/moved/v9).
export default {
  root: process.env.KHAN_BUNDLER_STAGE,
  base: './',
  logLevel: 'info',
  build: {
    outDir: resolve(process.env.KHAN_BUNDLER_OUT),
    emptyOutDir: true,
    target: 'es2022',
    minify: true,
    sourcemap: false,
  },
};
