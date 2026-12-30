// Offline GitHub API fixtures exercise the exact two native upload steps.
'use strict';
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {test} = require('node:test');
const stage = require('./stage-release.cjs');

const sha = 'a'.repeat(40);
const hash = data => createHash('sha256').update(data).digest('hex');
const site = 'RiboTran-0.1.0-site-preview.zip';
const exe = 'RiboTran-0.1.0-Windows-x64.zip';
const dmg = 'RiboTran-0.1.0-macOS-arm64.dmg';
const browser = 'RiboTran-0.1.0-browser.zip';

function fixture(t, mode = 'preview') {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ribotran-release-'));
  t.after(() => fs.rmSync(root, {recursive: true, force: true}));
  const state = {private: true, head: sha, drafts: [], uploads: new Map()};
  const context = {repo: {owner: 'codephage2020', repo: 'RiboTran'}, ref: 'refs/heads/main',
    actor: 'codephage2020', eventName: 'workflow_dispatch', sha,
    payload: {repository: {private: true}, inputs: {mode}, sender: {id: 39155160}}};
  const env = {HOME: root, LOCALAPPDATA: root, GITHUB_WORKSPACE: root,
    GITHUB_TRIGGERING_ACTOR: context.actor, RIBOTRAN_RELEASE_REPO: 'codephage2020/RiboTran', RELEASE_MODE: mode};
  const write = (name, data) => {
    fs.mkdirSync(path.dirname(name), {recursive: true});
    fs.writeFileSync(name, data);
  };
  write(path.join(root, 'build', site), 'offline site');
  write(path.join(root, 'build', site + '.sha256'), hash('offline site') + '  ' + site + '\n');
  function receipt(win, names) {
    const folder = win ? 'release-aaaaaaaa-64990f20-b61f-4263-996e-cd126d85971a' : 'release-0.1.0-aaaaaaaa.XYZ123';
    const dir = path.join(root, win ? '' : 'Library', 'RiboTran-CI', 'artifacts', folder);
    write(path.join(dir, 'commit.txt'), sha + (win ? '\r\n' : '\n'));
    const files = {};
    for (const file of names) {
      const name = mode === 'preview' && file !== browser ? file.replace(/\.[^.]+$/, '-local$&') : file;
      write(path.join(dir, name), name);
      files[name] = hash(name);
      write(path.join(dir, name + '.sha256'), (win ? files[name].toUpperCase() : files[name]) + '  ' + name + '\n');
    }
    return {folder, sha, mode, files};
  }
  const mac = {...receipt(false, [dmg, browser]), version: '0.1.0'};
  const windows = receipt(true, [exe]);
  const repos = {
    get: async () => ({data: {private: state.private, id: 1431741099, owner: {id: 39155160},
      full_name: 'codephage2020/RiboTran', has_pull_requests: state.prs ?? false, default_branch: 'main'}}),
    listReleases: () => state.drafts,
    createRelease: async params => {
      assert(params.draft && params.prerelease && params.target_commitish === sha);
      const data = {...params, id: 7, assets: [], html_url: 'https://example.invalid/draft'};
      state.drafts.push(data);
      return {data};
    },
    getRelease: async ({release_id}) => {
      assert.equal(release_id, 7);
      return {data: state.drafts[0]};
    },
    uploadReleaseAsset: async ({name, data, headers, release_id}) => {
      assert.equal(release_id, 7);
      assert(!state.uploads.has(name));
      assert.equal(headers['content-length'], data.length);
      if (name === state.fail) throw Object.assign(new Error('interrupted'), {status: 502});
      state.uploads.set(name, data);
      state.drafts[0].assets.push({name, state: 'uploaded', size: data.length, digest: 'sha256:' + hash(data)});
      state.afterUpload?.(state.drafts[0], name);
      if (name === state.lost) throw new Error('response lost');
    },
    updateRelease: async params => {
      assert.equal(params.draft, true);
      assert.equal(params.tag_name, state.drafts[0].tag_name);
      assert.equal(params.target_commitish, sha);
      Object.assign(state.drafts[0], params);
    }
  };
  const git = {getRef: async ({ref}) => {
    if (ref === 'heads/main' || state.tag) return {data: {object: {sha: state.head}}};
    throw Object.assign(new Error('absent'), {status: 404});
  }};
  const github = {rest: {repos, git}, paginate: fn => fn()};
  const core = {info() {}, summary: {
    addLink() {return this;}, addEOL() {return this;}, addTable() {return this;}, async write() {}
  }};
  async function run(win = false) {
    const result = await stage({github, context, core}, {...env, RUNNER_OS: win ? 'Windows' : 'macOS',
      MAC_RECEIPT: JSON.stringify(mac), WINDOWS_RECEIPT: JSON.stringify(windows)});
    if (!win) env.PRIVATE_DRAFT = JSON.stringify(result);
  }
  return {state, context, env, mac, windows, run};
}

test('only the offline page and checksum reach the preview draft, even on rerun', async t => {
  const {state, run} = fixture(t);
  for (let i = 0; i < 2; i++) {
    await run();
    if (!i) assert.deepEqual([...state.uploads.keys()], [site]);
    await run(true);
    assert.equal(state.drafts.length, 1);
    assert.deepEqual([...state.uploads.keys()], [site, site + '.sha256']);
    assert.equal(state.uploads.get(site + '.sha256').toString(), hash('offline site') + '  ' + site + '\n');
    assert(state.drafts[0].draft && state.drafts[0].prerelease);
    assert.equal(state.drafts[0].tag_name, 'v0.1.0-preview.aaaaaaaaaaaa');
  }
});

test('six release files, native checksums, still a draft after the Windows step', async t => {
  const {state, run} = fixture(t, 'draft');
  await run();
  assert.equal(state.uploads.size, 4);
  assert(state.drafts[0].prerelease);
  await run(true);
  assert.equal(state.uploads.size, 6);
  assert(state.drafts[0].draft && !state.drafts[0].prerelease);
  assert.equal(state.drafts[0].tag_name, 'v0.1.0');
  for (const name of [exe, dmg, browser]) {
    const checksum = name === exe ? hash(name).toUpperCase() : hash(name);
    assert.equal(state.uploads.get(name + '.sha256').toString(), checksum + '  ' + name + '\n');
  }
});

test('a prepared v0.1.0 draft accepts verified packages without a new release', async t => {
  const {state, run} = fixture(t, 'draft');
  const body = stage.releaseNotes('0.1.0');
  assert.match(body, /复制给 Agent/);
  assert.match(body, /Windows 10/);
  assert.doesNotMatch(body, /已通过 Apple 公证/);
  assert.throws(() => stage.releaseNotes('../README'));
  state.drafts.push({id: 7, draft: true, prerelease: true, target_commitish: sha,
    name: 'RiboTran 0.1.0 · 待签名与校验', tag_name: 'v0.1.0', body, assets: [],
    html_url: 'https://example.invalid/draft'});
  await run();
  await run(true);
  assert.equal(state.drafts.length, 1);
  assert.equal(state.drafts[0].name, 'RiboTran 0.1.0');
  assert.equal(state.drafts[0].body, body);
  assert.equal(state.drafts[0].draft, true);
  assert.equal(state.drafts[0].assets.length, 6);
});

test('partial upload resumes on the original draft and a lost reply is verified', async t => {
  const {state, run} = fixture(t, 'draft');
  state.fail = browser;
  await assert.rejects(run(), /Upload failed/);
  assert.equal(state.uploads.size, 2);
  state.fail = null;
  state.lost = browser;
  await run();
  await run(true);
  assert.equal(state.drafts.length, 1);
  assert.equal(state.uploads.size, 6);
});

test('public releases require explicit approval of the exact main SHA and remain drafts', async t => {
  const {context, state, run} = fixture(t, 'draft');
  state.private = context.payload.repository.private = false;
  await assert.rejects(run(), /Review the exact/);
  context.payload.inputs.revision = 'b'.repeat(40);
  await assert.rejects(run(), /Review the exact/);
  context.payload.inputs.revision = context.sha;
  await run();
  state.prs = true;
  await assert.rejects(run(true), /pull request policy/);
  state.prs = false;
  await run(true);
  assert.equal(state.uploads.size, 6);
  assert.equal(state.drafts[0].draft, true);
});

test('reject visibility changes, other actors, a moved main, existing tags and inconsistent receipts', async t => {
  for (const change of [
    f => {f.state.private = false;}, f => {f.state.tag = true;}, f => {f.state.head = 'b'.repeat(40);},
    f => {f.context.actor = 'other';}, f => {f.env.GITHUB_TRIGGERING_ACTOR = 'other';},
    f => {f.context.ref = 'refs/heads/other';}, f => {f.windows.sha = 'b'.repeat(40);},
    f => {f.windows.mode = 'preview';}, f => {f.mac.version = '0.2.0';},
    f => {f.mac.files.extra = hash('extra');}, f => {f.mac.files[dmg] = hash('tampered');},
    f => {f.mac.folder = '../other';}, f => {f.windows.folder = '../other';},
    f => {f.windows.folder = f.windows.folder.replace('aaaaaaaa', 'bbbbbbbb');},
    f => {f.mac.folder = f.mac.folder.replace('0.1.0', '0.2.0');}
  ]) {
    const f = fixture(t, 'draft');
    change(f);
    await assert.rejects(f.run(), f.state.tag ? /Tag already exists/ : {code: 'ERR_ASSERTION'});
    assert.equal(f.state.drafts.length, 0);
  }
});

test('stop on a modified draft, checksum mismatch or missing upload before sending Windows assets', async t => {
  for (const change of [
    d => {d.body = 'edited';}, d => {d.draft = false;}, d => {d.target_commitish = 'b'.repeat(40);},
    d => {d.assets[0].digest = 'sha256:' + hash('other');}, d => {d.assets.length = 0;},
    d => {d.assets[0].state = 'starter';}, d => {d.assets.push({...d.assets[0]});}
  ]) {
    const {state, run} = fixture(t);
    await run();
    change(state.drafts[0]);
    await assert.rejects(run(true), {code: 'ERR_ASSERTION'});
    assert.equal(state.uploads.size, 1);
  }
});

test('verify native checksum files on both runners and the preview sidecar before uploading', async t => {
  for (const name of [site, dmg, browser, exe]) {
    const {state, run, env, mac, windows} = fixture(t, name === site ? 'preview' : 'draft');
    if (name === exe) await run();
    const dir = name === site ? path.join(env.GITHUB_WORKSPACE, 'build') :
      path.join(env.HOME, name === exe ? '' : 'Library', 'RiboTran-CI', 'artifacts',
        name === exe ? windows.folder : mac.folder);
    fs.writeFileSync(path.join(dir, name + '.sha256'), hash(name) + '  wrong-file\n');
    await assert.rejects(run(name === exe), /Local checksum changed/);
    assert.equal(state.uploads.size, name === exe ? 4 : 0);
  }
});

test('recheck the draft, main and tag between individual asset uploads', async t => {
  for (const change of [
    (s, d) => {d.draft = false;}, (s, d) => {d.body = 'edited during upload';},
    (s, d) => {d.target_commitish = 'b'.repeat(40);}, s => {s.head = 'b'.repeat(40);},
    s => {s.tag = true;}, (s, d) => {d.assets[0].state = 'starter';}
  ]) {
    const {state, run} = fixture(t, 'draft');
    state.afterUpload = draft => change(state, draft);
    await assert.rejects(run());
    assert.deepEqual([...state.uploads.keys()], [dmg]);
  }
});

test('never repair externally removed files on a finalized draft', async t => {
  const {state, run} = fixture(t, 'draft');
  await run();
  await run(true);
  await run();
  await run(true);
  assert.equal(state.uploads.size, 6);
  state.drafts[0].assets.pop();
  await assert.rejects(run(true), /Previously verified draft lost an asset/);
  assert.equal(state.drafts[0].assets.length, 5);
});

test('stop if the commit moves during the final upload and retain the pending title', async t => {
  const {state, run} = fixture(t, 'draft');
  await run();
  state.afterUpload = (_, name) => {if (name === exe + '.sha256') state.head = 'b'.repeat(40);};
  await assert.rejects(run(true), /main advanced/);
  assert.equal(state.uploads.size, 6);
  assert(state.drafts[0].draft && state.drafts[0].prerelease);
  assert.match(state.drafts[0].name, /待签名与校验/);
});
