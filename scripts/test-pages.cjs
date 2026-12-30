"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { READING_SCENES, readingExample, replyExample, localTranslator, apiExamples, translatedDocument } = require("../pages/main.js");
const html = fs.readFileSync(path.join(__dirname, "../pages/index.html"), "utf8");

test("each visible reading choice has an exact, complete example", () => {
  const languages = html.match(/<select id="panel-lang">([\s\S]*?)<\/select>/)[1];
  const targets = [...languages.matchAll(/value="([^"]+)"/g)].map(match => match[1]);
  assert.ok(targets.length);
  for (const scene of Object.values(READING_SCENES)) {
    for (const line of scene.lines) {
      assert.equal(readingExample(scene, line.source), line);
      for (const lang of targets) assert.ok(line.translations[lang]?.trim());
    }
    for (const word of scene.words || []) assert.ok(readingExample(scene, word)?.definition);
  }
});

test("Friday lunch has an explicit time and only the selected example can produce a reply", () => {
  const { email, release } = READING_SCENES;
  const source = email.lines[0].source;
  assert.equal(source, "Can you join us on Friday?");
  assert.ok(email.lines.some(line => line.source.includes("at noon")));
  const choices = [...html.matchAll(/data-intent="([^"]+)"/g)].map(match => match[1]);
  assert.deepEqual(choices.sort(), ["accept", "decline", "details", "later"]);
  assert.match(html, /data-intent="accept">周五中午可以/);
  assert.match(replyExample(email, source, "accept"), /Friday at noon works for me/);
  for (const intent of choices) {
    assert.equal(replyExample(email, source, intent), email.replies[intent]);
    assert.equal(replyExample(release, release.lines[0].source, intent), undefined);
  }
  for (const unrelated of ["周二上午十点开会，周五我休假。", "Friday at 8 pm", source + " At six?", "constructor", "__proto__"]) {
    assert.equal(readingExample(email, unrelated), undefined);
    assert.equal(replyExample(email, source, unrelated), undefined);
    assert.equal(replyExample(email, unrelated, "accept"), undefined);
  }
  assert.equal(replyExample(email, "Friday", "accept"), undefined);
  assert.doesNotMatch(html, /id="reply-input"/);
  assert.match(html, /data-scene="custom" hidden/);
});

test("custom input requires a ready local translator", () => {
  const other = [
    { id: "google", default: true, local: false, ready: true },
    { id: "ecdict", default: true, local: true, ready: true },
    { id: "qwen3", local: true, ready: false },
    { id: "qwen3-small", default: true, local: true },
  ];
  assert.equal(localTranslator({ translate: other }), undefined);
  const fallback = { id: "qwen3", local: true, ready: true };
  const preferred = { id: "qwen3-small", local: true, default: true, ready: true };
  assert.equal(localTranslator({ translate: [...other, fallback] }), fallback);
  assert.equal(localTranslator({ translate: [fallback, preferred] }), preferred);
});

test("the web demo exposes read-only local examples with the desktop sample images", () => {
  const examples = apiExamples({ ocr: "OCR", qr: "QR" });
  const byId = Object.fromEntries(examples.map(tool => [tool.id, tool]));
  assert.equal(Object.keys(byId).length, 16);
  assert.ok(!byId.collect);
  for (const tool of examples) {
    assert.equal(tool.path, "/" + tool.id);
    assert.equal(tool.example.local_only, true);
    assert.ok(tool.data);
  }
  assert.equal(byId.ocr_recognize.example.image_base64, "OCR");
  assert.equal(byId.ocr_translate.example.image_base64, "OCR");
  assert.equal(byId.qr.example.image_base64, "QR");
  assert.equal(byId.qr.data, "RiboTran");
  assert.equal(byId.detect.data.target, "zh_cn");
  assert.deepEqual(byId.lookup.data.definitions[0].meanings, ["n. 苹果, 家伙"]);
  assert.equal(byId.services.data.can_collect, false);
  assert.equal(byId.services.data.lookup_default, "ecdict");
  assert.deepEqual(byId.services.data.requires_remote, []);
  assert.deepEqual(byId.services.data.document_formats, ["txt", "md", "markdown", "srt", "vtt", "docx", "epub", "pdf"]);
  assert.deepEqual(byId.services.data.endpoints.map(item => item.path), examples.map(tool => tool.path));
  assert.deepEqual(byId.services.data.endpoints.filter(item => item.methods.includes("GET")).map(item => item.path).sort(),
    ["/services", "/translate"]);
});

test("document downloads contain the translation in the selected sample's format", () => {
  const rows = [["Lunch", "午餐"], ["On Friday.", "周五。"]];
  assert.deepEqual(translatedDocument("阅读笔记.txt", rows), {
    name: "阅读笔记.zh_cn.txt", type: "text/plain", content: "午餐\n\n周五。\n",
  });
  assert.deepEqual(translatedDocument("周五午餐.md", rows), {
    name: "周五午餐.zh_cn.md", type: "text/markdown", content: "# 午餐\n\n周五。\n",
  });
  assert.match(html, /阅读模式只影响显示/);
  assert.match(html, /PDF 提取文字后另存为 Markdown/);
});

test("installation, update and processing scope stay visible without connecting", () => {
  for (const id of ["installation", "browser-extension"]) {
    assert.ok(html.includes('href="#' + id + '"'));
    assert.ok(html.includes('<details id="' + id + '">'));
  }
  assert.match(html, /设置 → 翻译 → 术语/);
  assert.match(html, /点「替换选区」或按 ⌘Enter（Windows 用 Ctrl \+ Enter）确认写回/);
  assert.match(html, /新配置的 HTTP 服务默认关闭/);
  assert.match(html, /扩展默认勾选「仅本机处理」/);
  assert.match(html, /停止并还原/);
});
