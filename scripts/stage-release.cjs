// Run with actions/github-script only after BOTH native package jobs succeed.
// A preview exercises both uploaders with the site ZIP and its checksum.
'use strict';
const assert = require('node:assert/strict');
const {createHash} = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const digest = data => createHash('sha256').update(data).digest('hex');
const sha256 = /^[a-f0-9]{64}$/;
const repo = {owner: 'codephage2020', repo: 'RiboTran'};

// Use the same versioned copy for a pre-staged draft and signed uploads.
function releaseNotes(version) {
  assert.match(version, /^\d+\.\d+\.\d+$/);
  const source = readLocal(path.join(__dirname, '..', 'docs', 'releases'), version + '.md')
    .toString('utf8').replace(/\r\n/g, '\n').trim();
  const title = '# RiboTran ' + version + '\n\n';
  assert(source.startsWith(title) && source.length > title.length, 'Check release notes for ' + version);
  return source.slice(title.length);
}

function readLocal(dir, name) {
  const file = path.join(dir, name);
  const stat = fs.lstatSync(file);
  assert(stat.isFile() && stat.size > 0 && stat.size < 512 * 1024 * 1024, 'Unexpected local asset');
  return fs.readFileSync(file);
}

function validateReceipt(receipt, sha, mode, names) {
  assert.equal(receipt.sha, sha, 'The two package jobs must use the same revision');
  assert.equal(receipt.mode, mode);
  assert.deepEqual(Object.keys(receipt.files).sort(), [...names].sort(), 'Unexpected package or version');
  for (const name of names) assert.match(receipt.files[name], sha256);
}

module.exports = async function stage({github, context, core}, env = process.env) {
  const {sha} = context;
  assert.deepEqual(context.repo, repo);
  assert.equal(context.ref, 'refs/heads/main');
  assert.equal(context.actor, repo.owner);
  assert.equal(env.GITHUB_TRIGGERING_ACTOR, repo.owner);
  assert.equal(context.eventName, 'workflow_dispatch');
  assert.equal(env.RIBOTRAN_RELEASE_REPO, 'codephage2020/RiboTran');
  assert.match(sha, /^[a-f0-9]{40}$/);
  const mode = env.RELEASE_MODE;
  assert(['preview', 'draft'].includes(mode));
  const preview = mode === 'preview';
  const win = env.RUNNER_OS === 'Windows';
  assert(win || env.RUNNER_OS === 'macOS');
  const mac = JSON.parse(env.MAC_RECEIPT);
  const windows = JSON.parse(env.WINDOWS_RECEIPT);
  const v = mac.version;
  assert.match(v, /^(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}$/);
  const prefix = 'RiboTran-' + v + '-';
  const suffix = preview ? '-local' : '';
  const dmg = prefix + 'macOS-arm64' + suffix + '.dmg';
  const extension = prefix + 'browser.zip';
  const exe = prefix + 'Windows-x64' + suffix + '.zip';
  const site = prefix + 'site-preview.zip';
  validateReceipt(mac, sha, mode, [dmg, extension]);
  validateReceipt(windows, sha, mode, [exe]);

  const prior = win ? JSON.parse(env.PRIVATE_DRAFT) : null;
  const payloads = new Map();
  const hashes = new Map();
  function pair(name, checksum, dir, sendChecksum) {
    const data = dir ? readLocal(dir, name) : null;
    if (preview && data) checksum = digest(data);
    assert.match(checksum, sha256);
    const manifest = Buffer.from((name === exe ? checksum.toUpperCase() : checksum) + '  ' + name + '\n');
    if (data) {
      assert.equal(digest(data), checksum, 'Local package changed since verification');
      assert(manifest.equals(readLocal(dir, name + '.sha256')), 'Local checksum changed since verification');
      payloads.set(name, data);
    }
    hashes.set(name, checksum);
    hashes.set(name + '.sha256', digest(manifest));
    if (sendChecksum) payloads.set(name + '.sha256', manifest);
  }
  if (preview) {
    pair(site, prior?.siteDigest, win ? null : path.join(env.GITHUB_WORKSPACE, 'build'), win);
  } else {
    // Bind both native directories before the first upload on either runner.
    assert.match(mac.folder, /^release-\d+\.\d+\.\d+-[0-9a-f]{8}\.[A-Za-z0-9]{6}$/);
    assert.match(windows.folder, /^release-[0-9a-f]{8}-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
    assert(mac.folder.startsWith('release-' + v + '-' + sha.slice(0, 8) + '.') &&
      windows.folder.startsWith('release-' + sha.slice(0, 8) + '-'), 'Unexpected package directory for this revision');
    const local = win ? windows : mac;
    const root = win ? env.LOCALAPPDATA : path.join(env.HOME, 'Library');
    const dir = path.join(root, 'RiboTran-CI', 'artifacts', local.folder);
    assert(fs.lstatSync(dir).isDirectory(), 'Unexpected release directory');
    assert.equal(readLocal(dir, 'commit.txt').toString('ascii').trim(), sha);
    for (const name of [dmg, extension, exe]) {
      const localFile = (name === exe) === win;
      pair(name, (name === exe ? windows : mac).files[name], localFile ? dir : null, localFile);
    }
  }

  const tag = preview ? 'v' + v + '-preview.' + sha.slice(0, 12) : 'v' + v;
  const title = 'RiboTran ' + v + (preview ? ' · 发布页预览（待签名）' : '');
  const notes = preview ?
    '这是发布页预览草稿。请保留草稿状态。\n\nmacOS 和 Windows 已完成测试构建。下载预览 ZIP，解压后打开 `index.html`。正式版还需双平台签名、时间戳与 Apple 公证。' :
    releaseNotes(v);
  const pending = title + (preview ? ' · 附件校验中' : ' · 待签名与校验');
  const {repos, git} = github.rest;
  const {data: source} = await repos.get({...repo, headers: {'X-GitHub-Api-Version': '2026-03-10'}});
  assert(source.id === 1431741099 && source.owner?.id === 39155160 &&
    source.full_name === 'codephage2020/RiboTran' && source.has_pull_requests === false &&
    source.default_branch === 'main' && source.private === context.payload.repository.private,
    'The repository or its pull request policy changed');
  const approved = context.payload.inputs?.revision;
  if (source.private !== true || approved) assert.equal(approved, sha, 'Review the exact main revision');
  assert.equal(context.payload.inputs?.mode, mode);
  assert.equal(context.payload.sender?.id, 39155160);
  async function checkTarget() {
    assert.equal((await git.getRef({...repo, ref: 'heads/main'})).data.object.sha, sha, 'main advanced. Run Release again.');
    try {
      await git.getRef({...repo, ref: 'tags/' + tag});
      throw new Error('Tag already exists. Review the release manually.');
    } catch (error) {
      if (error.status !== 404) throw error;
    }
  }
  await checkTarget();

  let id;
  if (win) {
    id = prior.id;
    assert.equal(prior.tag, tag);
  } else {
    const releases = await github.paginate(repos.listReleases, {...repo, per_page: 100});
    const matches = releases.filter(item => item.tag_name === tag);
    assert(matches.length <= 1, 'Multiple drafts already use this tag');
    id = matches.length ? matches[0].id : (await repos.createRelease({...repo, target_commitish: sha,
      tag_name: tag, draft: true, prerelease: true, name: pending, body: notes})).data.id;
  }

  assert(Number.isSafeInteger(id) && id > 0, 'Invalid draft ID');
  const request = {...repo, release_id: id};
  async function inspect() {
    const {data} = await repos.getRelease(request);
    assert(data.id === id && data.draft === true && data.tag_name === tag && data.target_commitish === sha,
      'The existing release does not match this run');
    assert((data.name === pending && data.prerelease) || (data.name === title && data.prerelease === preview),
      'Existing draft settings changed');
    assert.equal(data.body.replace(/\r\n/g, '\n'), notes, 'Existing draft notes changed');
    const seen = new Set();
    for (const asset of data.assets) {
      assert(hashes.has(asset.name) && !seen.has(asset.name) && asset.size > 0 && asset.state === 'uploaded' &&
        asset.digest === 'sha256:' + hashes.get(asset.name), 'Unexpected or incomplete remote asset');
      seen.add(asset.name);
    }
    if (data.name === title) assert.equal(seen.size, hashes.size, 'Previously verified draft lost an asset');
    return {seen, data};
  }

  if (!win) await checkTarget();
  let result = await inspect();
  if (win) {
    for (const name of hashes.keys()) {
      if (!payloads.has(name)) assert(result.seen.has(name), 'Missing first-stage asset');
    }
  }
  for (const [name, data] of payloads) {
    if (result.seen.has(name)) continue;
    let failure;
    try {
      await repos.uploadReleaseAsset({...request, name, data, headers: {
        'content-type': 'application/octet-stream', 'content-length': data.length
      }});
    } catch (error) {
      // A lost response may follow a successful upload. Never log request bytes.
      failure = error.status || 'network error';
    }
    const previous = result.seen;
    // Stop between files if the draft was edited or published during an upload.
    await checkTarget();
    result = await inspect();
    for (const sent of previous) assert(result.seen.has(sent), 'Asset removed during staging');
    if (!result.seen.has(name)) {
      throw new Error('Upload failed for ' + name + ' (' + (failure || 'missing upload') + ')');
    }
  }
  for (const name of payloads.keys()) assert(result.seen.has(name), 'Missing uploaded file');
  if (!win) return {id, tag, siteDigest: hashes.get(site)};
  assert.equal(result.seen.size, hashes.size, 'Missing release assets');
  if (result.data.name === pending) {
    // Omitting tag_name on a draft edit can reset it to GitHub's untagged-* placeholder.
    await repos.updateRelease({...request, name: title, draft: true, prerelease: preview,
      tag_name: tag, target_commitish: sha});
    await checkTarget();
  }
  const final = await inspect();
  assert(final.data.name === title && final.seen.size === hashes.size);
  core.info('Verified ' + hashes.size + ' assets in ' + final.data.html_url);
  await core.summary.addLink(title, final.data.html_url).addEOL()
    .addTable([['附件', 'SHA-256'], ...hashes.entries()]).write();
};

module.exports.releaseNotes = releaseNotes;
