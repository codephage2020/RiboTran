"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const root = path.join(__dirname, "..", "packaging", "browser-extension");
const background = new vm.Script(fs.readFileSync(path.join(root, "background.js"), "utf8"));
const identity = { code: 200, data: "RiboTran" };
const translation = { code: 200, data: ["你好"] };
const page = { type: "ribotran-page", texts: ["Hello"] };

function worker(...replies) {
  let listener;
  const requests = [];
  background.runInNewContext({
    chrome: { runtime: { onMessage: { addListener(fn) { listener = fn; } } } },
    AbortController, setTimeout, clearTimeout,
    async fetch(url, options) {
      requests.push({ url, ...options });
      const reply = await replies.shift();
      if (reply instanceof Error) throw reply;
      const status = reply?.status ?? 200;
      return { status, ok: status === 200, async json() {
        if (!reply) throw new SyntaxError("invalid json");
        return reply;
      } };
    },
  });
  function send(data, sender = {}) {
    return new Promise(resolve => {
      const pending = listener(data, sender, result => resolve(structuredClone(result)));
      if (!pending) resolve(null);
    });
  }
  return { send, requests };
}

test("the manifest retains the original host and only active-tab access", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(root, "manifest.json"), "utf8"));
  assert.deepEqual(manifest.permissions.sort(), ["activeTab", "scripting", "storage"]);
  assert.deepEqual(manifest.host_permissions, ["http://127.0.0.1:60828/*"]);
  assert.ok(!manifest.content_scripts && !manifest.optional_host_permissions);
});

test("stopping one document during its identity check withholds the page and leaves other tabs running", async () => {
  let finish;
  const slowProbe = new Promise(resolve => { finish = resolve; });
  const { send, requests } = worker(slowProbe, identity, translation);
  const first = { documentId: "one", tab: { id: 111 } };
  const second = { documentId: "two", tab: { id: 112 } };
  const pending = send({ ...page, texts: ["private"] }, first);
  const continuing = send(page, second);
  assert.deepEqual(await send({ type: "ribotran-page-stop" }, first), { ok: true });
  assert.ok(requests[0].signal.aborted);
  assert.ok(!requests[1].signal.aborted);
  finish(identity);
  assert.deepEqual(await pending, { ok: false, cancelled: true });
  assert.deepEqual(await continuing, { ok: true, data: translation.data });
  assert.deepEqual(requests.filter(req => req.body).map(req => JSON.parse(req.body).texts), [page.texts]);
});

test("the probe sends no text and each batch rechecks identity on the chosen port", async () => {
  const { send, requests } = worker(identity, identity, translation, identity, translation);
  assert.deepEqual(await send({ ...page, type: "ribotran-page-check" }), { ok: true });
  assert.equal(requests.length, 1);
  assert.equal(requests[0].url, "http://127.0.0.1:60828/");
  assert.deepEqual(await send({ ...page, port: 34567, token: "ignored", service: "ignored", path: "/collect" }),
    { ok: true, data: translation.data });
  await send({ ...page, port: 34567, localOnly: false });
  assert.deepEqual(requests.slice(1).map(req => req.url), ["/", "/page_translate", "/", "/page_translate"]
    .map(route => "http://127.0.0.1:34567" + route));
  for (const req of requests) {
    assert.equal(req.redirect, "error");
    assert.equal(req.credentials, "omit");
    assert.equal(req.cache, "no-store");
    if (req.method === "POST") {
      assert.deepEqual(Object.keys(req.headers), ["Content-Type"]);
    } else {
      assert.equal(req.body, undefined);
      assert.equal(req.headers, undefined);
    }
  }
  assert.deepEqual(JSON.parse(requests[2].body), { texts: page.texts, local_only: true });
  assert.deepEqual(JSON.parse(requests[4].body), { texts: page.texts });
});

test("invalid ports, routes and payloads never reach a listener", async () => {
  const { send, requests } = worker();
  for (const port of [null, 0, -1, 7.3, 65536, "60828", "80@elsewhere", "1/path", true, {}]) {
    assert.equal((await send({ ...page, port })).ok, false);
  }
  for (const texts of [null, [], "Hello", [{ text: "Hello" }]]) {
    assert.equal((await send({ ...page, texts })).ok, false);
  }
  assert.equal(await send({ type: "ribotran-config" }), null);
  assert.deepEqual(requests, []);
});

test("a failed, mismatched or timed-out identity check withholds the page", async () => {
  for (const reply of [null, { code: 200, data: "other" }, { ...identity, status: 403 },
    new Error("offline"), new DOMException("timed out", "AbortError")]) {
    const { send, requests } = worker(reply);
    const result = await send(page);
    assert.ok(!result.ok && result.disconnected);
    assert.match(result.message, /60828/);
    assert.equal(requests.length, 1);
    assert.equal(requests[0].body, undefined);
  }
});

test("keep local-only for legacy requests and report actionable desktop errors", async () => {
  for (const [reply, pattern] of [
    [{ code: 400, message: "仅限本机处理，请指定本机翻译服务。" }, /选择本机服务/],
    [{ status: 403, code: 403 }, /拒绝/],
    [{ status: 401, message: "sensitive" }, /拒绝/],
    [{ code: 200, data: [] }, /段落/],
    [new DOMException("timed out", "AbortError"), /五分钟/],
    [new Error("offline"), /连接中断/],
  ]) {
    const { send, requests } = worker(identity, reply);
    const result = await send({ ...page, localOnly: "false" });
    assert.equal(result.ok, false);
    assert.match(result.message, pattern);
    assert.equal(JSON.parse(requests[1].body).local_only, true);
    assert.equal(requests.length, 2);
  }
});
