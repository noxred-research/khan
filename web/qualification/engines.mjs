import {spawn, spawnSync} from 'node:child_process';
import {existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} from 'node:fs';
import {arch, homedir, release, tmpdir} from 'node:os';
import {join} from 'node:path';

/**
 * Locally installed browser engines and a launcher shared by every qualification runner. A page served from a
 * loopback server posts its report back, so no browser-automation dependency is needed; non-loopback traffic is routed
 * to a dead proxy so it fails closed. An engine that cannot be launched is recorded as `unmeasured` with the observed
 * reason; nothing is inferred for engines that were not run.
 */
const playwright = join(homedir(), '.cache/ms-playwright');
const latest = prefix => readdirSync(playwright).filter(name => name.startsWith(`${prefix}-`)).sort((a, b) => Number(a.split('-')[1]) - Number(b.split('-')[1])).at(-1);

export function engines() {
  const chromium = latest('chromium');
  const firefox = latest('firefox');
  const webkit = latest('webkit');
  return [
    {id: 'system-chrome', family: 'chromium', source: 'system package', path: '/usr/bin/google-chrome'},
    {id: 'system-edge', family: 'chromium', source: 'system package (Microsoft Edge for Linux)', path: '/usr/bin/microsoft-edge'},
    {id: 'system-epiphany', family: 'webkit', source: 'system package (GNOME Web on the system WebKitGTK)', path: '/usr/bin/epiphany', arguments: ['--private-instance']},
    {id: 'system-firefox', family: 'gecko', source: 'system package', path: '/usr/bin/firefox'},
    {id: `playwright-${chromium}`, family: 'chromium', source: `Playwright cache ${chromium}`, path: join(playwright, chromium, 'chrome-linux64/chrome')},
    {id: `playwright-${firefox}`, family: 'gecko', source: `Playwright cache ${firefox}`, path: join(playwright, firefox, 'firefox/firefox')},
    {id: `playwright-${webkit}`, family: 'webkit', source: `Playwright cache ${webkit} (WebKitGTK MiniBrowser)`, path: join(playwright, webkit, 'minibrowser-gtk/MiniBrowser')},
  ];
}

/** `gpu: true` keeps the GPU process (no `--disable-gpu`); the caller supplies any WebGPU enabling flags through `extra` and they are recorded. */
export function launchArguments(engine, url, profile, {headed = false, extra = [], gpu = false} = {}) {
  if (engine.family === 'chromium') {
    // --no-sandbox is recorded as a flag: the Playwright/system builds run as an unprivileged user in a container-like environment.
    return {flags: [...(headed ? [] : ['--headless=new']), ...(gpu ? [] : ['--disable-gpu']), '--no-first-run', '--no-default-browser-check', ...(extra.some(flag => flag.startsWith('--load-extension=')) ? [] : ['--disable-extensions']), '--disable-sync', '--disable-background-networking',
      // Non-loopback traffic fails closed at a dead proxy; the page and assets come from the loopback server only.
      '--proxy-server=http://127.0.0.1:9', '--proxy-bypass-list=<-loopback>;127.0.0.1', `--user-data-dir=${profile}`, ...extra], args: [url]};
  }
  if (engine.family === 'gecko') {
    writeFileSync(join(profile, 'user.js'), [
      'user_pref("browser.shell.checkDefaultBrowser", false);', 'user_pref("browser.startup.homepage_override.mstone", "ignore");',
      'user_pref("datareporting.policy.dataSubmissionEnabled", false);', 'user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);',
      'user_pref("app.update.enabled", false);', 'user_pref("app.update.auto", false);', 'user_pref("browser.aboutwelcome.enabled", false);',
      'user_pref("network.captive-portal-service.enabled", false);', 'user_pref("extensions.autoDisableScopes", 15);',
      'user_pref("network.proxy.type", 1);', 'user_pref("network.proxy.http", "127.0.0.1");', 'user_pref("network.proxy.http_port", 9);',
      'user_pref("network.proxy.ssl", "127.0.0.1");', 'user_pref("network.proxy.ssl_port", 9);', 'user_pref("network.proxy.no_proxies_on", "127.0.0.1, localhost");',
    ].join('\n'));
    return {flags: [...(headed ? [] : ['--headless']), '--no-remote', '--profile', profile, ...extra], args: [url]};
  }
  return {flags: [], args: [url]};
}

export function missingLibraries(engine) {
  if (engine.family !== 'webkit' || engine.arguments || !existsSync(engine.path)) return undefined;
  const root = join(engine.path, '..');
  const result = spawnSync('ldd', [join(root, 'bin/MiniBrowser')], {encoding: 'utf8', env: {...process.env, LD_LIBRARY_PATH: `${root}/lib:${root}/sys/lib`}});
  return [...new Set(result.stdout.split('\n').filter(line => line.includes('not found')).map(line => line.trim().split(' ')[0]))].sort();
}

export function versionOf(engine) {
  if (engine.family === 'webkit' && !engine.arguments) return undefined;
  const result = spawnSync(engine.path, ['--version'], {encoding: 'utf8', timeout: 20000});
  return (result.stdout || result.stderr || '').trim() || undefined;
}

export function hostInfo(engine) {
  return {os: readFileSync('/etc/os-release', 'utf8').match(/^PRETTY_NAME="?(.*?)"?$/m)?.[1] ?? 'Linux', kernel: release(), arch: arch(), display: engine.family === 'webkit' ? 'xvfb (headed)' : 'headless'};
}

export function engineInfo(engine) {
  return {family: engine.family, source: engine.source, executable: engine.path.replace(homedir(), '~'), version_output: versionOf(engine), missing_shared_libraries: missingLibraries(engine)};
}

/**
 * Start one engine on `url` with a fresh private profile. `stop()` kills the whole process group and removes the profile.
 * `exited` resolves with the exit information (or the spawn error), so a launch failure is observable and never a hang.
 */
export function launchEngine(engine, url, {headed = false, extra = [], gpu = false} = {}) {
  const profile = mkdtempSync(join(tmpdir(), 'khan-qual-'));
  const {flags, args} = launchArguments(engine, url, profile, {headed, extra, gpu});
  const useDisplay = engine.family === 'webkit' || headed;
  const command = useDisplay ? 'xvfb-run' : engine.path;
  const commandArgs = useDisplay ? ['-a', engine.path, ...(engine.family === 'webkit' ? engine.arguments ?? [] : flags), ...args] : [...flags, ...args];
  const child = spawn(command, commandArgs, {stdio: ['ignore', 'pipe', 'pipe'], detached: true});
  let stderr = '';
  child.stderr.on('data', chunk => { stderr = (stderr + chunk).slice(-4000); });
  const exited = new Promise(resolve => { child.once('exit', (code, signal) => resolve({exit: code, signal})); child.once('error', error => resolve({spawnError: error.message})); });
  return {
    child, profile, exited, flags: engine.family === 'webkit' ? [] : flags,
    stderr: () => stderr.slice(-600),
    stop() {
      try { process.kill(-child.pid, 'SIGKILL'); } catch { /* already gone */ }
      rmSync(profile, {recursive: true, force: true});
    },
  };
}

/** One page load: resolves with the first `{body}` report, a launch failure, or a timeout; then stops the engine. */
export async function runPage(engine, {url, report, timeoutMs = 240000, headed = false, extra = [], gpu = false}) {
  const launched = launchEngine(engine, url, {headed, extra, gpu});
  const outcome = await Promise.race([
    report.then(body => ({body})),
    launched.exited.then(info => ({launchFailure: info})),
    new Promise(resolve => setTimeout(() => resolve({timeout: true}), timeoutMs)),
  ]);
  const stderr = launched.stderr();
  launched.stop();
  return {...outcome, stderr, flags: launched.flags};
}

export const unmeasuredReason = result => result.timeout ? 'no report within the deadline' : result.body ? `page error: ${result.body.error}` : `launch failure: ${JSON.stringify(result.launchFailure)}`;
