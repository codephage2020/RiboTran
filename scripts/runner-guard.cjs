// Install a reviewed copy outside the checkout, before accepting public jobs.
// GitHub's job-start hook runs it before the first action on each native runner.
'use strict';
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {execFileSync} = require('node:child_process');
const repo = 'codephage2020/RiboTran';
const workflow = '.github/workflows/release.yml';
const sha256 = data => createHash('sha256').update(data).digest('hex');
const owner = 'codephage2020';
const modes = ['ci', 'check', 'preview', 'draft'];
const reject = reason => { throw new Error(reason); };

function validate(env, event) {
  const source = event.repository;
  if (env.GITHUB_SERVER_URL !== 'https://github.com' || env.GITHUB_REPOSITORY !== repo ||
      env.GITHUB_REPOSITORY_ID !== '1431741099' || env.GITHUB_REPOSITORY_OWNER_ID !== '39155160' ||
      source?.id !== 1431741099 || source.owner?.id !== 39155160 || source.full_name !== repo ||
      source.default_branch !== 'main' || typeof source.private !== 'boolean' ||
      source.has_pull_requests === true || event.sender?.id !== 39155160 ||
      env.GITHUB_ACTOR_ID !== '39155160' || env.GITHUB_ACTOR !== owner || env.GITHUB_TRIGGERING_ACTOR !== owner) {
    reject('unexpected origin or identity');
  }
  const sha = env.GITHUB_SHA;
  if (env.GITHUB_REF !== 'refs/heads/main' || !/^[0-9a-f]{40}$/.test(sha) ||
      env.GITHUB_WORKFLOW_REF !== repo + '/' + workflow + '@refs/heads/main' ||
      env.GITHUB_WORKFLOW_SHA !== sha || !/^\d+$/.test(env.GITHUB_RUN_ID) ||
      !/^\d+$/.test(env.GITHUB_RUN_ATTEMPT)) reject('unexpected ref or workflow');
  // A re-run retains the old webhook, including the private flag from before
  // publication. A fresh private dispatch is the only way to retry one.
  if (source.private && env.GITHUB_RUN_ATTEMPT !== '1') reject('stale private webhook');
  let mode;
  if (env.GITHUB_EVENT_NAME === 'push' && source.private && event.ref === env.GITHUB_REF &&
      event.after === sha && !event.deleted && !event.forced) {
    mode = 'ci';
  } else if (env.GITHUB_EVENT_NAME === 'workflow_dispatch') {
    mode = event.inputs?.mode;
    if (!modes.includes(mode) && !(source.private && mode === 'protect')) reject('unsupported mode');
    if ((!source.private || event.inputs.revision) && event.inputs.revision !== sha) reject('unapproved revision');
  } else {
    reject('unsupported event');
  }
  const jobs = ['preview', 'draft'].includes(mode) ?
    ['preflight', 'mac', 'windows', 'assemble', 'finish'] : ['preflight'];
  if (!jobs.includes(env.GITHUB_JOB)) reject('unsupported job');
  return mode;
}

// In public mode the hook independently checks the policy already approved on
// this machine. A workflow change requires updating the pin at the desktop.
async function verifyPublic(sha, pin, get = fetch) {
  if (!/^[0-9a-f]{64}$/.test(pin)) reject('missing workflow pin');
  // The very first step of this pinned workflow uses its short-lived job token
  // to check the live repo, PR policy and main tip before checking out code.
  const root = 'https://raw.githubusercontent.com/' + repo + '/' + sha + '/' + workflow;
  const api = 'https://api.github.com/repos/' + repo + '/contents/' + workflow + '?ref=' + sha;
  for (const url of [root, api]) {
    let bytes;
    try {
      const response = await get(url, {
        redirect: 'error', signal: AbortSignal.timeout(15000),
        headers: {Accept: 'application/vnd.github.raw+json', 'User-Agent': 'RiboTran-Runner-Guard'}
      });
      if (!response.ok) continue;
      bytes = Buffer.from(await response.arrayBuffer());
    } catch { continue; }
    if (sha256(bytes) !== pin) reject('workflow changed since local approval');
    return;
  }
  reject('GitHub workflow unavailable');
}

function install(base, node, digest, win = process.platform === 'win32') {
  const root = path.join(base, 'runner');
  const guard = path.join(base, 'guard');
  const hook = path.join(guard, win ? 'check.ps1' : 'check.sh');
  const setting = 'ACTIONS_RUNNER_HOOK_JOB_STARTED=' + hook;
  const e = path.join(root, '.env');
  const current = fs.existsSync(e) ? fs.readFileSync(e, 'utf8') : '';
  const other = current.split(/\r?\n/).filter(line => line.startsWith('ACTIONS_RUNNER_HOOK_JOB_STARTED='));
  if (other.some(line => line !== setting)) reject('another job hook is already installed');
  if (fs.lstatSync(root).isSymbolicLink() || (fs.existsSync(e) && !fs.lstatSync(e).isFile()) ||
      (fs.existsSync(guard) && !fs.lstatSync(guard).isDirectory())) reject('unexpected runner path');
  fs.mkdirSync(guard, {recursive: true, mode: 0o700});
  function replace(file, data, mode) {
    const tmp = file + '.new-' + process.pid;
    fs.writeFileSync(tmp, data, {flag: 'wx', mode});
    fs.renameSync(tmp, file);
  }
  const script = path.join(guard, 'runner-guard.cjs');
  replace(script, fs.readFileSync(__filename), 0o600);
  replace(path.join(guard, 'release.sha256'), digest + '\n', 0o600);
  // Both workflow URLs are HTTPS. On Windows, Node also tries HTTP_PROXY for
  // HTTPS when HTTPS_PROXY is absent, unlike the runner's own HTTPS client.
  const launch = win ?
    "$ErrorActionPreference = 'Stop'\r\n$env:NODE_USE_ENV_PROXY = if ($env:HTTPS_PROXY) { '1' } else { '0' }\r\n& (Join-Path $env:LOCALAPPDATA 'RiboTran-CI\\runner\\externals\\node24\\bin\\node.exe') (Join-Path $PSScriptRoot 'runner-guard.cjs')\r\nexit $LASTEXITCODE\r\n" :
    '#!/bin/bash\nset -eu\nexport NODE_USE_ENV_PROXY=1\nexec "$HOME/Library/RiboTran-CI/node/bin/node" "$HOME/Library/RiboTran-CI/guard/runner-guard.cjs"\n';
  replace(hook, launch, 0o700);
  execFileSync(node, [script, '--self-test'], {stdio: 'pipe', timeout: 10000});
  if (!other.length) replace(e, current + (current && !current.endsWith('\n') ? '\n' : '') + setting + '\n', 0o600);
}

async function main() {
  const env = process.env;
  const base = process.platform === 'win32' ? path.join(env.LOCALAPPDATA, 'RiboTran-CI') :
    path.join(os.homedir(), 'Library', 'RiboTran-CI');
  function configure() {
    const local = JSON.parse(fs.readFileSync(path.join(base, 'runner', '.runner'), 'utf8').replace(/^\uFEFF/, ''));
    if (local.gitHubUrl !== 'https://github.com/' + repo) reject('wrong runner registration');
    const yaml = fs.readFileSync(path.join(__dirname, '..', workflow), 'utf8').replaceAll('\r\n', '\n');
    install(base, process.execPath, sha256(yaml));
    console.log('Installed runner policy. Restart the runner to activate the job-start hook.');
  }
  if (process.argv[2] === '--install-local' && !env.GITHUB_ACTIONS) return configure();
  if (process.argv[2] === '--self-test') {
    const pin = fs.readFileSync(path.join(__dirname, 'release.sha256'), 'utf8').trim();
    if (!/^[a-f0-9]{64}$/.test(pin)) reject('invalid local pin');
    return;
  }
  const event = JSON.parse(fs.readFileSync(env.GITHUB_EVENT_PATH, 'utf8'));
  const mode = validate(env, event);
  if (process.argv[2] === '--check') {
    if (env.RELEASE_MODE !== mode) reject('mode mismatch');
    if (mode === 'protect') {
      if (!event.repository.private) reject('expected a registered private runner');
      configure();
    }
    console.log('Checked native runner event and owner.');
    return;
  }
  if (process.argv.length !== 2) reject('invalid hook arguments');
  if (!event.repository.private) {
    const pin = fs.readFileSync(path.join(__dirname, 'release.sha256'), 'utf8').trim();
    await verifyPublic(env.GITHUB_SHA, pin);
  }
  fs.appendFileSync(env.GITHUB_ENV, 'RIBOTRAN_ADMITTED=' + env.GITHUB_RUN_ID + '-' + env.GITHUB_RUN_ATTEMPT + '\n');
  console.log('Local runner policy accepted this job.');
}
module.exports = {validate, verifyPublic, install};
if (require.main === module) main().catch(error => {
  // Source events and filesystem errors may contain personal data.
  console.error('Runner policy rejected this job. ' +
    (/^[a-zA-Z ]+$/.test(error.message) ? error.message : 'Check the local policy and GitHub connection.'));
  process.exitCode = 1;
});
