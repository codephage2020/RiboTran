#!/bin/sh
# Run the content script in an isolated, offline browser with a controlled translator.
set -eu
cd "$(dirname "$0")/.."
chrome=${CHROME_BIN:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
run_dom_test() {
  profile=$1
  budget=$2
  page=$3
  status=0
  "$chrome" --headless --disable-background-networking --disable-extensions --disable-sync \
    --disable-component-update --disable-gpu --no-first-run \
    --user-data-dir="$profile" --virtual-time-budget="$budget" --dump-dom "file://$page" \
    > "$tmp/output" || status=$?
  if ! grep -q '<body data-result="passed"' "$tmp/output" || ! grep -q '</html>' "$tmp/output"; then
    grep -o '<body[^>]*>' "$tmp/output" || true
    head -8 "$tmp/output"
    [ "$status" -ne 0 ] || status=1
    exit "$status"
  fi
}
cp packaging/browser-extension/content.js packaging/browser-extension/waiting.js "$tmp/"
cat > "$tmp/test.html" <<'HTML'
<!doctype html><meta charset="UTF-8">
<p id="source"><a id="link">Hello world</a></p>
<p contenteditable="plaintext-only">Draft</p>
<p><input value="private">Form</p>
<section translate="no"><p>Protected text</p></section>
<p>Mixed <span translate="no">product name</span></p>
<p hidden>Hidden paragraph</p>
<script>
let receive, respond, clicks = 0;
const source = document.querySelector("#source");
const original = document.querySelector("#link");
original.onclick = () => clicks++;
window.chrome ??= {};
window.chrome.runtime = {
  onMessage: {addListener(fn) { receive = fn; }},
  sendMessage({texts}) {
    if (texts.length !== 1 || texts[0] !== "Hello world") throw Error("unexpected text");
    return new Promise(resolve => { respond = () => resolve({ok:true,data:["你好"]}); });
  }
};
</script>
<script src="waiting.js"></script>
<script src="content.js"></script>
<script>
const translate = mode => new Promise(resolve => receive({type:"ribotran-page-translate",mode}, {}, resolve));
const restore = () => receive({type:"ribotran-page-restore"}, {}, () => {});
const statusOfPage = () => new Promise(resolve => receive({type:"ribotran-page-status"}, {}, resolve));
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const pageIndicator = () => document.querySelector(".ribotran-status");
function check(value) { if (!value) throw Error("assertion failed"); }
(async () => {
  let job = translate(); respond();
  check((await job).count === 1 && source.textContent === "你好");
  check(source.firstChild === original);
  original.click();
  check(clicks === 1);
  restore();
  source.firstChild.click();
  check(source.firstChild === original && clicks === 2);
  job = translate();
  check((await statusOfPage()).busy);
  await wait(250);
  check(!pageIndicator());
  restore();
  await wait(150);
  check(!pageIndicator());
  check(await statusOfPage() === null);
  respond();
  check((await job).cancelled && source.firstChild === original);
  job = translate();
  const stale = respond;
  await wait(400);
  const dots = pageIndicator().querySelector(".ribotran-dots");
  check(pageIndicator().getAttribute("role") === "status" && dots.getAttribute("aria-hidden") === "true");
  check(dots.childElementCount === 2);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
  check([...dots.children].every(dot => dot.getAnimations().length === (reduced ? 0 : 1)));
  const fresh = translate("bilingual");
  check(!pageIndicator() && !dots.isConnected);
  stale(); check((await job).cancelled);
  check((await statusOfPage()).mode === "bilingual" && (await statusOfPage()).busy);
  respond(); check((await fresh).count === 1 && source.nextElementSibling.textContent === "你好");
  check(!(await statusOfPage()).busy && (await statusOfPage()).result.count === 1);
  restore(); check(!document.querySelector(".ribotran-translation"));
  const duplicate = document.createElement("p");
  duplicate.textContent = "Hello world";
  document.body.append(duplicate);
  job = translate(); respond();
  check((await job).count === 2 && duplicate.textContent === "你好");
  restore(); duplicate.remove();
  job = translate(); source.textContent = "Updated"; respond();
  check((await job).count === 0 && source.textContent === "Updated");
  source.remove();
  const mixed = document.createElement("p");
  mixed.innerHTML = "Hello <a href='#more'>world</a>";
  document.body.append(mixed);
  const anchor = mixed.querySelector("a");
  job = translate(); respond();
  check((await job).count === 1 && mixed.querySelector("a") === anchor);
  check(mixed.nextElementSibling.textContent === "你好");
  restore();
  check(!document.querySelector(".ribotran-translation"));
  mixed.innerHTML = "<a href='#more'><strong>Hello</strong> <span role='img'>world</span></a>";
  const badge = mixed.querySelector("span");
  job = translate(); respond();
  check((await job).count === 1 && badge.isConnected);
  check(mixed.nextElementSibling.textContent === "你好");
  restore();
  check(badge.isConnected && !document.querySelector(".ribotran-translation"));
  mixed.remove();
  const technical = document.createElement("section");
  technical.innerHTML =
    "<p><math><msqrt><mi>x</mi></msqrt></math></p>" +
    "<p><a href='#api'><code>accumulate()</code></a></p><p>chain()</p>" +
    "<p class='sig-object'>itertools.count(start=0)</p>" +
    "<p>Call <code>accumulate()</code> now.</p><p>Call chain() now.</p>" +
    "<p>Use <math id='eq'><mfrac><mi>a</mi><msqrt><mi>b</mi></msqrt></mfrac></math> here.</p>" +
    "<p>Compare <math><mi>x</mi></math> and <math><mi>y</mi></math>.</p>" +
    "<p>Press <kbd>Ctrl</kbd> once.</p>";
  document.body.append(technical);
  const before = technical.innerHTML;
  const formula = technical.querySelector("#eq");
  for (const mode of ["translation", "bilingual"]) {
    const sent = [];
    chrome.runtime.sendMessage = async ({texts}) => {
      sent.push(...texts);
      return {ok:true, data:texts.map(t => ({
        "Call ⟦0⟧ now.": mode === "bilingual" ? "立即调用 [0]。" : "立即调用 ⟦0⟧。",
        "Use ⟦0⟧ here.": "在此使用 ⟦0⟧。",
        "Compare ⟦0⟧ and ⟦1⟧.": "比较 ⟦1⟧ 与 ⟦0⟧。",
        "Compare": "比较", "and": "与",
        "Press ⟦0⟧ once.": "坏占位符 ⟦1⟧。",
        "Press": "按下", "once.": "一次。",
      })[t])};
    };
    check((await translate(mode)).count === 5);
    check(sent.join("|") ===
      "Call ⟦0⟧ now.|Use ⟦0⟧ here.|Compare ⟦0⟧ and ⟦1⟧.|Press ⟦0⟧ once." +
      "|Compare|and|Press|once.");
    const notes = technical.querySelectorAll(".ribotran-translation");
    check(notes[0].textContent === "立即调用 accumulate()。");
    check(notes[1].textContent === "立即调用 chain()。");
    check(notes[2].querySelector("span").shadowRoot.querySelector("mfrac msqrt mi").textContent === "b");
    const compared = notes[3].querySelectorAll("span");
    check(compared[0].shadowRoot.textContent === "x" && compared[1].shadowRoot.textContent === "y");
    check(notes[4].textContent === "按下 Ctrl 一次。");
    check(formula.isConnected && technical.querySelectorAll("math").length === 4);
    restore();
    check(technical.innerHTML === before && formula === technical.querySelector("#eq"));
  }
  technical.remove();
  const lines = Array.from({length:33}, (_, i) => "Paragraph " + i);
  const paragraphs = lines.map(text => {
    const p = document.createElement("p");
    p.textContent = text;
    document.body.append(p);
    return p;
  });
  const batches = [];
  chrome.runtime.sendMessage = async ({texts}) => {
    if (!batches.length) {
      check(!pageIndicator());
      await wait(400);
    }
    const status = pageIndicator();
    check(status.getAttribute("role") === "status");
    check(status.childElementCount === (batches.length ? 0 : 1));
    check(status.textContent === (batches.length ? "翻译中　32 / 33" : "翻译中"));
    batches.push(texts.length);
    return {ok:true,data:texts.map(t => "译文 " + t)};
  };
  check((await translate()).count === 33 && batches.join() === "32,1");
  check(!pageIndicator());
  check(paragraphs.every((p,i) => p.textContent === "译文 " + lines[i]));
  paragraphs[0].textContent = "Edited";
  restore();
  check(paragraphs[0].textContent === "Edited" && paragraphs[32].textContent === lines[32]);
  let countedWithoutDots = false;
  chrome.runtime.sendMessage = async ({texts}) => {
    if (texts.length === 32) return {ok:true,data:texts};
    await wait(400);
    countedWithoutDots = pageIndicator()?.textContent === "翻译中　32 / 33" && !pageIndicator().childElementCount;
    return {ok:true,data:[]};
  };
  check(!(await translate()).ok && countedWithoutDots && !pageIndicator());
  document.body.dataset.result = "passed";
})().catch(e => document.body.dataset.error = String(e));
</script>
HTML
run_dom_test "$tmp/profile" 6000 "$tmp/test.html"
sleep 1
# Run the shipped popup with isolated browser APIs, including a failed restore.
cp packaging/browser-extension/popup.js packaging/browser-extension/icon-128.png "$tmp/"
sed '/<script src="popup.js"/,$d' packaging/browser-extension/popup.html > "$tmp/popup.html"
cat >> "$tmp/popup.html" <<'HTML'
<script>
window.chrome ??= {};
let result = {ok: true, count: 5}, savedMode, finishRead;
window.fetch = async () => ({json: async () => ({code: 200, data: "RiboTran"})});
Object.assign(chrome, {
  storage: {local: {get: () => new Promise(resolve => { finishRead = resolve; }), set: x => savedMode = x.mode}},
  tabs: {query: async () => [{id:1,url:"https://example.test/"}], sendMessage: async () => result},
  scripting: {executeScript: async () => {}}
});
</script>
<script src="popup.js"></script>
<script>
document.addEventListener("DOMContentLoaded", async () => {
  const check = ok => {if (!ok) throw Error("popup assertion failed")};
  const modes = [...document.querySelectorAll(".mode")];
  await Promise.resolve();
  check(modes[0].getAttribute("aria-pressed") === "true");
  check(document.querySelector(".modes").getAttribute("aria-label") === "显示方式");
  check(document.body.scrollWidth <= document.body.clientWidth);
  modes[1].click();
  check(savedMode === "bilingual" && modes[1].getAttribute("aria-pressed") === "true");
  finishRead({mode:"translation"});
  await Promise.resolve();
  check(modes[1].getAttribute("aria-pressed") === "true");
  check(document.documentElement.dataset.ready === "true");
  const job = translatePage();
  check($("go").disabled && modes.every(b => b.disabled) && !$("restore").disabled);
  check($("go").textContent === "翻译中" && !$("go").querySelector(".ribotran-dots"));
  check($("go").querySelector("svg") && $("restore").querySelector("svg"));
  check($("go").getAttribute("aria-busy") === "true" && $("restore").textContent === "停止并还原");
  const translationIcon = $("go").querySelector("svg");
  check(translationIcon.getClientRects().length);
  await job;
  check(!$("go").querySelector(".ribotran-dots") && translationIcon.getClientRects().length);
  check($("state").textContent === "已连接" && $("hint").textContent === "已翻译 5 段。");
  check(!$("go").disabled && modes.every(b => !b.disabled));
  check($("go").getAttribute("aria-busy") === "false" && $("restore").textContent === "还原原文");
  const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
  await wait(400);
  check(!$("go").querySelector(".ribotran-dots"));
  setBusy(true);
  await wait(400);
  const dots = $("go").querySelector(".ribotran-dots");
  check(dots?.childElementCount === 2 && dots.getAttribute("aria-hidden") === "true");
  check(dots.getBoundingClientRect().right < $("go").getBoundingClientRect().right);
  check(dots.getBoundingClientRect().width === 26 && !translationIcon.getClientRects().length);
  check($("go").textContent === "翻译中");
  setBusy(true);
  check(dots.isConnected);
  setBusy(false);
  check(!dots.isConnected && !$("go").disabled);
  check(translationIcon.getClientRects().length && $("go").textContent === "翻译此页");
  for (result of [{ok:false}, undefined]) {
    await restorePage();
    check($("hint").textContent === "当前页面无法还原，请刷新页面。");
  }
  result = {ok:true};
  await restorePage();
  check($("hint").textContent === "已还原原文。");
  window.fetch = async () => { throw new Error("offline"); };
  await checkConnection();
  check($("state").textContent === "未连接" && !$("state").classList.contains("on"));
  check($("hint").textContent.includes("设置 → 开放服务"));
  check($("hint").textContent.includes("60828") && document.body.scrollWidth <= document.body.clientWidth);
  document.body.dataset.result = "passed";
});
</script>
</body></html>
HTML
run_dom_test "$tmp/popup-profile" 3000 "$tmp/popup.html"
echo "Extension browser tests passed"
