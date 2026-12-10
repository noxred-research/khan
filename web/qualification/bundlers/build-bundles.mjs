import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync} from 'node:fs';
import {join, relative, resolve} from 'node:path';
import {fileURLToPath} from 'node:url';
import {validateWebManifest, verifyWebAssets} from '../../web-manifest.mjs';
import {esbuildArguments} from './configs/esbuild.mjs';
import {BUNDLERS, RELOCATED_PATH} from './scenario-catalog.mjs';

/**
 * Stage and build the fixture app with each bundler. For one real web-dist:
 *   <work>/original/                      the dist as built by the production CLI (the build INPUT: its loader is bundled)
 *   <work>/<bundler>/src/                 app.mjs, scenario-catalog.mjs and the generated loader-entry.mjs (the loader name is hashed)
 *   <work>/<bundler>/out/                 the bundler output: assets/<hashed bundle>, index.html and static/moved/v9/ (the relocated dist)
 * `relocateDist` is the one documented harness step that puts the dist at static/moved/v9/. It is identical for the three
 * bundlers; Vite reaches it through its publicDir (the copy happens before `vite build`, which then emits it into the output).
 * Copying is not what is under test: the Node-side re-verification below proves each output holds an intact dist.
 */
const here = fileURLToPath(new URL('.', import.meta.url));
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

export function relocateDist(original, destination) {
  mkdirSync(destination, {recursive: true});
  cpSync(original, destination, {recursive: true});
}

export function walk(root, prefix = '') {
  return readdirSync(join(root, prefix), {withFileTypes: true}).flatMap(entry => (entry.isDirectory() ? walk(root, `${prefix}${entry.name}/`) : [`${prefix}${entry.name}`])).sort();
}

const html = (name, entry) => `<!doctype html>\n<meta charset="utf-8">\n<title>khan bundler fixture (${name})</title>\n<script type="module" src="./${entry}"></script>\n`;

function loaderEntrySource(dist) {
  const manifest = JSON.parse(readFileSync(join(dist, 'khan.web.json'), 'utf8'));
  const webManifest = manifest.files.find(entry => /^js\/web-manifest\.[0-9a-f]{12}\.mjs$/.test(entry.path)).path;
  return `// generated: the dist's loader and manifest module, bundled into the app\nexport {loadWebPackage} from '../../original/${manifest.package.loader}';\nexport {validateWebManifest, verifyWebAssets} from '../../original/${webManifest}';\n`;
}

function run(command, args, options) {
  const result = spawnSync(command, args, {encoding: 'utf8', ...options});
  return {status: result.status, output: `${result.stdout ?? ''}${result.stderr ?? ''}`};
}

/** Build one bundler; returns the build record. Throws with the tool output when the build fails. */
export function buildOne(name, {work, root, original}) {
  const stage = join(work, name);
  const out = join(stage, 'out');
  rmSync(stage, {recursive: true, force: true});
  mkdirSync(join(stage, 'src'), {recursive: true});
  cpSync(join(here, 'fixtures/app.mjs'), join(stage, 'src/app.mjs'));
  cpSync(join(here, 'scenario-catalog.mjs'), join(stage, 'src/scenario-catalog.mjs'));
  writeFileSync(join(stage, 'src/loader-entry.mjs'), loaderEntrySource(original));
  const bin = tool => join(root, 'node_modules/.bin', tool);
  const env = {...process.env, KHAN_BUNDLER_STAGE: stage, KHAN_BUNDLER_OUT: out, NODE_ENV: 'production'};
  let command;
  if (name === 'esbuild') {
    command = ['esbuild', ...esbuildArguments({entry: 'src/app.mjs', outdir: out, metafile: join(stage, 'metafile.json')})];
    const built = run(bin('esbuild'), command.slice(1), {cwd: stage, env});
    if (built.status !== 0) throw new Error(`esbuild failed:\n${built.output}`);
    var log = built.output;
    const entry = Object.keys(JSON.parse(readFileSync(join(stage, 'metafile.json'), 'utf8')).outputs).map(path => relative(out, resolve(stage, path))).find(path => path.endsWith('.js'));
    writeFileSync(join(out, 'index.html'), html(name, entry));
    relocateDist(original, join(out, RELOCATED_PATH));
  } else if (name === 'webpack') {
    command = ['webpack', '--config', join(here, 'configs/webpack.config.mjs')];
    const built = run(bin('webpack'), command.slice(1), {cwd: stage, env});
    if (built.status !== 0) throw new Error(`webpack failed:\n${built.output}`);
    log = built.output;
    const entry = walk(out).find(path => /^assets\/app\.[0-9a-f]{12}\.js$/.test(path));
    writeFileSync(join(out, 'index.html'), html(name, entry));
    relocateDist(original, join(out, RELOCATED_PATH));
  } else {
    writeFileSync(join(stage, 'index.html'), `<!doctype html>\n<meta charset="utf-8">\n<title>khan bundler fixture (vite)</title>\n<script type="module" src="./src/app.mjs"></script>\n`);
    relocateDist(original, join(stage, 'public', RELOCATED_PATH));
    command = ['vite', 'build', '--config', join(here, 'configs/vite.config.mjs')];
    const built = run(bin('vite'), command.slice(1), {cwd: stage, env});
    if (built.status !== 0) throw new Error(`vite failed:\n${built.output}`);
    log = built.output;
  }
  return {name, stage, out, command: command.map(part => part.replace(work, '<work>').replace(here, 'qualification/bundlers/')), log: log.replaceAll(work, '<work>').replaceAll(here, 'qualification/bundlers/')};
}

/** What the output directory holds, outside the relocated dist, and proof that the relocated dist is intact. */
export async function describeOutput({name, out, log, command}, {original, loaderPath}) {
  const bundleFiles = walk(out).filter(path => !path.startsWith(`${RELOCATED_PATH}/`));
  const files = bundleFiles.map(path => { const bytes = readFileSync(join(out, path)); return {path, size: bytes.length, sha256: sha256(bytes)}; });
  const entryPath = /<script[^>]*\ssrc="\.\/([^"]+)"/.exec(readFileSync(join(out, 'index.html'), 'utf8'))[1];
  const entry = files.find(file => file.path === entryPath);
  const text = readFileSync(join(out, entry.path), 'utf8');
  const relocated = join(out, RELOCATED_PATH);
  const manifest = validateWebManifest(JSON.parse(readFileSync(join(relocated, 'khan.web.json'), 'utf8')));
  const inspected = await verifyWebAssets(manifest, async path => new Uint8Array(readFileSync(join(relocated, path))), {listFiles: async () => walk(relocated)});
  const original_files = walk(original);
  const identical = original_files.length === walk(relocated).length && original_files.every(path => sha256(readFileSync(join(original, path))) === sha256(readFileSync(join(relocated, path))));
  return {
    name, command, relocated_dir: `${RELOCATED_PATH}/`, output_files: files, entry: entry.path,
    entry_contains_loader_code: text.includes('khan.web.json') && text.includes('V013'),
    entry_names_the_dist_loader_file: text.includes(loaderPath.split('/').at(-1)),
    relocated_dist: {files: walk(relocated).length, verified_modules: inspected.size, identical_to_original: identical, build_id: manifest.build.build_id},
    tool_output: log.split('\n').map(line => line.trim()).filter(line => /warn|error|unresolved|externaliz/i.test(line)).slice(0, 12),
  };
}

/**
 * Probe each bundler with its default configuration (no externals, no parser options) on the same staged sources and
 * record the verbatim outcome. esbuild and Vite build with their defaults (Vite warns about both worker-runtime patterns);
 * webpack fails on them, so the qualification webpack build sets `externals` for `node:worker_threads` and
 * `module.parser.javascript.url: false`: the dist's worker-runtime module carries `import('node:worker_threads')` and
 * `new URL('./scalar-worker.mjs', import.meta.url)`.
 */
export function probeDefaults(name, {work, root}) {
  const stage = join(work, name);
  const out = join(work, `${name}-default-out`);
  rmSync(out, {recursive: true, force: true});
  const env = {...process.env, KHAN_BUNDLER_STAGE: stage, KHAN_BUNDLER_OUT: out, NODE_ENV: 'production'};
  const bin = tool => join(root, 'node_modules/.bin', tool);
  const [tool, args] = name === 'esbuild' ? ['esbuild', ['src/app.mjs', '--bundle', '--format=esm', `--outdir=${out}`, '--log-level=warning']]
    : name === 'webpack' ? ['webpack', ['--config', join(here, 'configs/webpack.default.config.mjs')]]
      : ['vite', ['build', '--config', join(here, 'configs/vite.default.config.mjs')]];
  const built = run(bin(tool), args, {cwd: stage, env});
  rmSync(out, {recursive: true, force: true});
  const lines = built.output.replaceAll(work, '<work>').replaceAll(here, 'qualification/bundlers/').split('\n').map(line => line.trim());
  return {tool, arguments: args.map(part => part.replaceAll(work, '<work>').replaceAll(here, 'qualification/bundlers/')), exit_status: built.status,
    diagnostics: lines.filter(line => /^(ERROR|Module not found|\[?WARN|warn|.*doesn't exist at build time|.*externalized|.*UnhandledSchemeError|.*Reading from)/i.test(line)).slice(0, 8)};
}

export {BUNDLERS};
