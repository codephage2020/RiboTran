"use strict";

// Exercise the browser client and the actual commands people copy. No desktop
// process, third-party packages or external network are required.
const test = require("node:test");
const assert = require("node:assert/strict");
const http = require("node:http");
const { once } = require("node:events");
const fs = require("node:fs");
const path = require("node:path");
const { tmpdir } = require("node:os");
const { spawn } = require("node:child_process");
const { Script } = require("node:vm");
const service = require("../pages/open-service.js");

const token = "rt_test_token";
const image = Buffer.from("89504e470d0a1a0a00ff", "hex");
const text = "Let's try '中文' 🌎\n\\file \"$HOME\" $(echo literal) `echo text`";
const body = { text, local_only: true };

test("agent handoff targets the chosen local listener and omits credentials", () => {
  const base = service.address("41817");
  const prompt = service.agentPrompt(base, false);
  assert.match(prompt, /http:\/\/127\.0\.0\.1:41817\/skill\.md/);
  assert.match(prompt, /apple/);
  assert.match(prompt, /省略 service 和 translate_service/);
  assert.match(prompt, /"local_only": true/);
  assert.match(prompt, /外发或写入生词本前/);
  assert.doesNotMatch(prompt, /TOKEN|60828/);
  const protectedPrompt = service.agentPrompt(base, token);
  assert.match(protectedPrompt, /RIBOTRAN_TOKEN/);
  assert.ok(!protectedPrompt.includes(token));
  for (const invalid of ["https://127.0.0.1", "http://example.com", "http://token@localhost",
    "http://localhost?key=value", "http://localhost/#text", "http://localhost\nextra"]) {
    assert.throws(() => service.agentPrompt(invalid, true));
  }
});

async function fixture(t) {
  const requests = [];
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const raw = Buffer.concat(chunks).toString();
    requests.push({ path: req.url, method: req.method, headers: req.headers, raw });
    const json = (data, status = 200) => {
      res.writeHead(status, { "Content-Type": "application/json; charset=utf-8" });
      res.end(JSON.stringify(data));
    };
    switch (req.url) {
      case "/": return json({ code: 200, data: "RiboTran" });
      case "/openapi.json": return json({ openapi: "3.1.1", paths: {} });
      case "/v1/card": res.setHeader("Content-Type", "image/png"); return res.end(image);
      case "/v1/tts": res.setHeader("Content-Type", "audio/wav"); return res.end();
      case "/translate": return json({ code: 400, message: "bad" });
      case "/v1/translate": return json({ code: 401, message: "locked" }, 401);
      case "/v1/redirect": res.writeHead(302, { Location: "/" }); return res.end();
      case "/v1/lookup": return json({ code: 200, data: "ok" });
      default: res.end("unexpected");
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => {
    server.close();
    server.closeAllConnections();
  });
  return { base: service.address(server.address().port), requests };
}

test("both entry points parse and use the shared client", () => {
  for (const file of ["../crates/app/src/server/console.js", "../pages/main.js"]) {
    const js = fs.readFileSync(path.join(__dirname, file), "utf8");
    new Script(js, { filename: file });
    assert.match(js, /RiboService\.request/);
    assert.match(js, /RiboService\.agentPrompt/);
  }
});

test("web trials accept only loopback and refuse redirects and malformed payloads", async t => {
  for (const value of [0, 65536, "1.5", "7e3", "60828/", "80@host"]) {
    assert.throws(() => service.address(value));
  }
  assert.equal(service.address("60828"), "http://127.0.0.1:60828");
  const { base, requests } = await fixture(t);
  await assert.rejects(service.request({ base: "https://example.org" }, "/"), /本机地址/);
  await assert.rejects(service.request({ base, token }, "//example.org/"), /本机地址/);
  await assert.rejects(service.request({ base, token: "a\nb" }, "/v1/lookup", body), /访问令牌/);
  await assert.rejects(service.request({ base }, "/v1/lookup", []), /JSON 对象/);
  await assert.rejects(service.request({ base, signal: AbortSignal.abort() }, "/"));
  assert.equal(requests.length, 0);
  await assert.rejects(service.request({ base, token }, "/v1/redirect", body));
  assert.deepEqual(requests.map(r => r.path), ["/v1/redirect"]);
});

test("health is anonymous, console calls authenticate, media and both error styles survive", async t => {
  const { base, requests } = await fixture(t);
  assert.equal((await service.request({ base, token }, "/")).json.data, "RiboTran");
  assert.equal(requests[0].headers.authorization, undefined);
  assert.equal(requests[0].method, "GET");
  const connection = { base, token, embedded: true };
  const media = await service.request(connection, "/v1/card", body);
  assert.equal(service.filename(media.blob.type), "card.png");
  assert.deepEqual(Buffer.from(await media.blob.arrayBuffer()), image);
  assert.equal(requests[1].headers.authorization, "Bearer " + token);
  assert.equal(requests[1].headers["x-ribotran-console"], "1");
  assert.equal(requests[1].method, "POST");
  assert.deepEqual(JSON.parse(requests[1].raw), body);
  assert.equal((await service.request(connection, "/openapi.json")).json.openapi, "3.1.1");
  await assert.rejects(service.request(connection, "/v1/tts", body), /空文件/);
  await assert.rejects(service.request(connection, "/translate", body), { status: 200, code: 400, message: "bad" });
  await assert.rejects(service.request(connection, "/v1/translate", body), { status: 401, message: "locked" });
  await assert.rejects(service.request(connection, "/unexpected"), /不符/);
});

test("examples honor local settings without switching to external services", () => {
  const item = { path: "/ocr_translate", example: { service: "system", translate_service: "qwen3", local_only: true } };
  const preferred = { id: "qwen3-small", local: true, default: true };
  const catalog = { translate: [preferred] };
  const trial = service.localExample(item, catalog);
  assert.deepEqual(trial, { ...item.example, translate_service: preferred.id });
  preferred.id = "google";
  preferred.local = false;
  assert.deepEqual(service.localExample(item, catalog), item.example);
  assert.equal(item.example.translate_service, "qwen3");
});

test("saved dictionary, QR and speech defaults keep examples compatible and local", () => {
  const offline = { id: "ecdict", local: true };
  const cloud = { id: "bing_dict", local: false };
  const catalog = {
    translate: [offline, cloud], lookup_default: "bing_dict",
    ocr: [{ id: "qrcode", default: true, local: true }],
    tts: [{ id: "phonon", default: true, local: true }],
    endpoints: [{ path: "/qr", example: { image_base64: "QR" } }]
  };
  assert.equal(service.defaultService(catalog, "/lookup"), cloud);
  const entry = { path: "/lookup", example: { service: "ecdict", local_only: true } };
  assert.equal(service.localExample(entry, catalog).service, "ecdict");
  catalog.lookup_default = null;
  assert.equal(service.defaultService(catalog, "/lookup"), undefined);
  delete catalog.lookup_default;
  assert.equal(service.defaultService(catalog, "/lookup"), offline);
  const ocr = { path: "/ocr_recognize", example: { service: "system", image_base64: "OCR" } };
  assert.deepEqual(service.localExample(ocr, catalog), { service: "qrcode", image_base64: "QR" });
  const tts = { path: "/tts", example: { service: "system", text: "早", lang: "zh" } };
  assert.deepEqual(service.localExample(tts, catalog), { service: "phonon", text: "Good morning.", lang: "en" });
});

test("system OCR trials and copied Python requests allow for first-run preparation", () => {
  const base = service.address(60828);
  for (const endpoint of ["ocr_recognize", "ocr_translate"]) {
    const path = "/v1/" + endpoint;
    assert.match(service.pendingMessage("/" + endpoint, { service: "system" }), /首次/);
    assert.doesNotMatch(service.pendingMessage(path, { service: "rapid" }), /系统/);
    assert.match(service.snippet("python", { base, path }, body), /timeout=240/);
  }
  assert.match(service.snippet("python", { base, path: "/v1/lookup" }, body), /timeout=90/);
});

test("only code for protected HTTP requests references the environment variable", () => {
  const config = { base: service.address(60828), path: "/v1/tts", response: "audio",
    name: "ribotran_tts", token, auth: true, defaultVoice: "lingva" };
  for (const lang of ["curl", "node", "powershell", "python"]) {
    const code = service.snippet(lang, config, body);
    assert(!code.includes(token));
    assert.match(code, /RIBOTRAN_TOKEN/);
    assert.match(code, /speech\.mp3/);
    const local = service.snippet(lang, { ...config, auth: false }, { ...body, service: "system" });
    assert.doesNotMatch(local, /Authorization|RIBOTRAN_TOKEN/);
    assert.match(local, /speech\.wav/);
  }
  assert.deepEqual(JSON.parse(service.snippet("json", config, body)), body);
  assert.deepEqual(JSON.parse(service.snippet("mcp", config, body)), { name: config.name, arguments: body });
  assert.throws(() => service.snippet("curl", { ...config, path: "/v1/tts' invalid" }, body));
});

async function execute(program, args, script, cwd) {
  if (program === process.env.PWSH) {
    const file = path.join(cwd, "example.ps1");
    fs.writeFileSync(file, "$ErrorActionPreference = 'Stop'\n" + script, "utf8");
    args = ["-NoProfile", "-NonInteractive", "-File", file];
    script = "";
  }
  const proc = spawn(program, args, { cwd, timeout: 10000, env: {
    PATH: process.env.PATH, HOME: cwd, RIBOTRAN_TOKEN: token,
    NO_PROXY: "*", no_proxy: "*", PYTHONUTF8: "1",
    POWERSHELL_TELEMETRY_OPTOUT: "1", POWERSHELL_UPDATECHECK: "Off"
  } });
  let stderr = "";
  proc.stderr.on("data", data => { stderr += data; });
  proc.stdout.resume();
  const exited = once(proc, "close");
  proc.stdin.end(script + "\n");
  const [status] = await exited;
  assert.equal(status, 0, stderr);
}

test("copied commands send exact UTF-8 arguments and write binary output",
  { skip: process.platform === "win32" }, async t => {
    const { base, requests } = await fixture(t);
    const cwd = fs.mkdtempSync(path.join(tmpdir(), "ribotran-snippet-"));
    t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
    for (const [language, command, args] of [
      ["curl", "bash", []], ["python", "python3", ["-"]], ["node", process.execPath, ["--input-type=module"]],
      ...(process.env.PWSH ? [["powershell", process.env.PWSH, []]] : [])
    ]) {
      for (const binary of [false, true]) {
        const config = { base, auth: true, path: binary ? "/v1/card" : "/v1/lookup", response: binary ? "image/png" : "json" };
        const data = binary ? { ...body, result: text.repeat(220) } : body;
        await execute(command, args, service.snippet(language, config, data), cwd);
        assert.equal(requests.length, 1);
        const request = requests.pop();
        assert.equal(request.path, config.path);
        assert.equal(request.method, "POST");
        assert.equal(request.headers.authorization, "Bearer " + token);
        assert.deepEqual(JSON.parse(request.raw), data);
        if (binary) {
          const file = path.join(cwd, "card.png");
          assert.deepEqual(fs.readFileSync(file), image);
          fs.unlinkSync(file);
        }
      }
    }
  });
