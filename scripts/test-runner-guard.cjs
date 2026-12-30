'use strict';
const {test} = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {createHash} = require('node:crypto');
const {validate, verifyPublic, install} = require('./runner-guard.cjs');

const sha = 'a'.repeat(40);
const repo = {full_name: 'codephage2020/RiboTran', id: 1431741099, owner: {id: 39155160},
  private: true, has_pull_requests: false, default_branch: 'main'};
const event = {repository: repo, sender: {id: 39155160}, ref: 'refs/heads/main', after: sha};
const env = {GITHUB_SERVER_URL: 'https://github.com', GITHUB_REPOSITORY: repo.full_name,
  GITHUB_REPOSITORY_ID: '1431741099', GITHUB_REPOSITORY_OWNER_ID: '39155160',
  GITHUB_ACTOR: 'codephage2020', GITHUB_ACTOR_ID: '39155160', GITHUB_TRIGGERING_ACTOR: 'codephage2020',
  GITHUB_REF: event.ref, GITHUB_SHA: sha, GITHUB_WORKFLOW_SHA: sha, GITHUB_RUN_ID: '12',
  GITHUB_RUN_ATTEMPT: '1', GITHUB_JOB: 'preflight', GITHUB_EVENT_NAME: 'push',
  GITHUB_WORKFLOW_REF: repo.full_name + '/.github/workflows/release.yml@refs/heads/main'};
const dispatch = {...env, GITHUB_EVENT_NAME: 'workflow_dispatch'};
const publicRepo = {...repo, private: false};

test('only private owner pushes and explicitly reviewed public dispatches reach a personal runner', () => {
  assert.equal(validate(env, event), 'ci');
  assert.throws(() => validate({...env, GITHUB_RUN_ATTEMPT: '2'}, event), /stale private webhook/);
  assert.equal(validate(dispatch, {...event, inputs: {mode: 'protect'}}), 'protect');
  const publicEvent = {...event, repository: publicRepo};
  assert.throws(() => validate(env, publicEvent));
  for (const mode of ['ci', 'check', 'preview', 'draft']) {
    for (const revision of [undefined, '', 'a'.repeat(12), 'b'.repeat(40)]) {
      assert.throws(() => validate(dispatch, {...publicEvent, inputs: {mode, revision}}));
    }
    assert.equal(validate(dispatch, {...publicEvent, inputs: {mode, revision: sha}}), mode);
  }
  assert.throws(() => validate(dispatch, {...publicEvent, inputs: {mode: 'protect', revision: sha}}));
  assert.throws(() => validate({...dispatch, GITHUB_JOB: 'finish'}, {...event, inputs: {mode: 'check'}}));
  assert.equal(validate({...dispatch, GITHUB_JOB: 'finish'}, {...event, inputs: {mode: 'draft'}}), 'draft');
});

test('reject forks, PRs, untrusted re-runs, unknown jobs, changed actor IDs and non-main revisions', () => {
  for (const name of ['pull_request','pull_request_target','workflow_run','issue_comment','repository_dispatch']) {
    assert.throws(() => validate({...env, GITHUB_EVENT_NAME: name}, event));
  }
  for (const key of Object.keys(env)) assert.throws(() => validate({...env, [key]: 'other'}, event), key);
  for (const changed of [{forced: true}, {deleted: true}, {after: 'b'.repeat(40)}, {sender: {id: 0}},
    {repository: {...repo, has_pull_requests: true}}, {repository: {...repo, id: 0}},
    {repository: {...repo, private: undefined}}]) assert.throws(() => validate(env, {...event, ...changed}));
});

test('public hook verifies exact workflow bytes and fails closed when both sources are unavailable', async () => {
  const source = Buffer.from('approved workflow');
  const digest = createHash('sha256').update(source).digest('hex');
  const get = async (url, options) => {
    assert.equal(options.redirect, 'error');
    assert.equal(options.headers.Authorization, undefined);
    assert(url.includes(repo.full_name) && url.includes(sha) && url.includes('.github/workflows/release.yml'));
    return {ok: true, arrayBuffer: async () => source};
  };
  await verifyPublic(sha, digest, get);
  await verifyPublic(sha, digest, (url, options) => {
    if (url.startsWith('https://raw.')) throw new Error('offline');
    return get(url, options);
  });
  await assert.rejects(verifyPublic(sha, 'f'.repeat(64), get));
  await assert.rejects(verifyPublic(sha, digest, async () => ({ok: false})));
});

test('installation preserves runner settings, refuses to replace other hooks and can be repeated', t => {
  for (const windows of [false, true]) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ribotran-guard-'));
    t.after(() => fs.rmSync(dir, {recursive: true, force: true}));
    fs.mkdirSync(path.join(dir, 'runner'));
    const settings = path.join(dir, 'runner', '.env');
    fs.writeFileSync(settings, 'ACTIONS_RUNNER_HOOK_JOB_STARTED=existing\n');
    assert.throws(() => install(dir, process.execPath, 'a'.repeat(64), windows));
    fs.writeFileSync(settings, 'SETTING=unchanged');
    for (let i = 0; i < 2; i++) install(dir, process.execPath, 'a'.repeat(64), windows);
    const text = fs.readFileSync(settings, 'utf8');
    assert(text.startsWith('SETTING=unchanged\n'));
    assert.equal(text.split('ACTIONS_RUNNER_HOOK_JOB_STARTED=').length, 2);
    const hook = fs.readFileSync(path.join(dir, 'guard', windows ? 'check.ps1' : 'check.sh'), 'utf8');
    if (windows) {
      assert(hook.includes("$env:NODE_USE_ENV_PROXY = if ($env:HTTPS_PROXY) { '1' } else { '0' }"));
      assert(!hook.includes('$env:HTTP_PROXY'));
    }
  }
});
