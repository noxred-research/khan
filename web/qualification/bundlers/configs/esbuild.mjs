// esbuild CLI arguments (entry file and output directory are appended by the runner). ES-module output with
// content-hashed entry names and no other option: esbuild's defaults already bundle the dist's loader graph.
export const esbuildArguments = ({entry, outdir, metafile}) => [
  entry, '--bundle', '--format=esm', '--target=es2022', '--minify', '--entry-names=assets/[name]-[hash]', `--outdir=${outdir}`, `--metafile=${metafile}`, '--log-level=info',
];
