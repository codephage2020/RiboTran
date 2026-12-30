"use strict";

/* ==========================================================================
   1. Platform detection, theme, hero preview, and shortcut platform toggle
   ========================================================================== */
function desktopOS({ userAgentData, platform, userAgent, maxTouchPoints }) {
  if (userAgentData?.mobile || /Android|iPhone|iPad|iPod|Windows Phone/i.test(userAgent)) return;
  const os = userAgentData?.platform || platform || userAgent;
  if (/^Win|Windows NT/i.test(os)) return "win";
  // iPadOS can identify itself as a Mac when requesting the desktop site.
  if (/^Mac|Macintosh/i.test(os) && (maxTouchPoints ?? 0) <= 1) return "mac";
}

const desktop = desktopOS(navigator);
const desktopPackage = desktop && document.getElementById("package-" + desktop);
if (desktopPackage) {
  const name = desktopPackage.querySelector("strong").textContent;
  const installer = desktopPackage.querySelector("a[download]");
  const primary = document.querySelector(".intro .primary");
  const detail = document.querySelector(".intro small span");
  const other = document.getElementById("other-platforms");
  if (installer) {
    primary.querySelector("span").textContent = "下载 " + name + " 版";
    primary.href = installer.href;
    primary.download = installer.download;
    detail.textContent = desktopPackage.querySelector("small").textContent;
    if (other) other.hidden = false;
  }
}

const themeBtn = document.querySelector("#theme");
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
const expand = document.querySelector("#expand");
const preview = document.querySelector("#preview");
const servicePreview = document.getElementById("service-preview");
const serviceImage = servicePreview.querySelector("img");
const dialog = document.querySelector("dialog");
const zoom = dialog.querySelector("img");

function showPreview(button) {
  if (!button) return;
  const prefix = document.documentElement.dataset.theme === "dark" ? "dark-" : "";
  const src = "./" + prefix + button.dataset.image + ".png";
  expand.closest(".stage").dataset.view = button.dataset.image;
  expand.href = src;
  expand.setAttribute("aria-label", "放大查看" + button.textContent.trim() + "截图");
  preview.alt = button.dataset.alt;
  preview.src = src;
  if (dialog.open && dialog.dataset.view !== "services") {
    dialog.dataset.view = button.dataset.image;
    zoom.src = src;
    zoom.alt = preview.alt;
  }
}

function applyTheme(value) {
  document.documentElement.dataset.theme = value;
  const serviceSrc = value === "dark" ? "./dark-services.png" : "./services.png";
  servicePreview.href = serviceImage.src = serviceSrc;
  if (dialog.open && dialog.dataset.view === "services") zoom.src = serviceSrc;
  themeBtn.setAttribute("aria-label", value === "dark" ? "切换为浅色" : "切换为深色");
  showPreview(document.querySelector('#views [aria-pressed="true"]'));
}
let preferredTheme;
try {
  const saved = localStorage.getItem("ribotran-theme");
  if (saved === "dark" || saved === "light") preferredTheme = saved;
} catch {}
applyTheme(preferredTheme || (darkQuery.matches ? "dark" : "light"));
darkQuery.addEventListener("change", () => {
  if (!preferredTheme) applyTheme(darkQuery.matches ? "dark" : "light");
});
themeBtn.addEventListener("click", () => {
  preferredTheme = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
  applyTheme(preferredTheme);
  try { localStorage.setItem("ribotran-theme", preferredTheme); } catch {}
});
themeBtn.hidden = false;

function segmented(id, activate, attr = "aria-pressed") {
  const group = document.getElementById(id);
  if (!group) return [];
  const buttons = [...group.querySelectorAll("button")];
  for (const [index, button] of buttons.entries()) {
    button.addEventListener("click", event => {
      if (event.detail > 0) button.focus({ preventScroll: true });
      for (const other of buttons) other.setAttribute(attr, String(button === other));
      activate(button);
    });
    button.addEventListener("keydown", event => {
      const last = buttons.length - 1;
      const to = { ArrowLeft: index === 0 ? last : index - 1, ArrowRight: index === last ? 0 : index + 1, Home: 0, End: last };
      if (!Object.hasOwn(to, event.key)) return;
      event.preventDefault();
      const next = buttons[to[event.key]];
      next.focus();
      next.click();
    });
  }
  group.hidden = false;
  return buttons;
}

segmented("views", showPreview);
for (const link of [expand, servicePreview]) {
  link.addEventListener("click", event => {
    if (!dialog.showModal || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    const image = link.querySelector("img");
    dialog.dataset.view = link === servicePreview ? "services" : link.closest(".stage").dataset.view;
    zoom.src = image.src;
    zoom.alt = image.alt;
    dialog.showModal();
  });
}
dialog.addEventListener("click", event => {
  if (event.target === dialog) dialog.close();
});

const shortcuts = Array.from(document.querySelectorAll(".keys dd"), row => ({
  row, mac: Array.from(row.children, key => key.textContent)
}));
const platforms = segmented("platforms", button => {
  for (const { row, mac } of shortcuts) {
    const names = button.dataset.os === "mac" ? mac :
      ["Ctrl", "Alt", ...(mac.includes("⇧") ? ["Shift"] : []), mac.at(-1)];
    row.replaceChildren(...names.map(name => {
      const key = document.createElement("kbd");
      key.textContent = name;
      if (name === "⌥" || name === "⇧") key.setAttribute("aria-label", name === "⌥" ? "Option" : "Shift");
      return key;
    }));
  }
});
if (platforms.length) platforms[desktop === "win" ? 1 : 0].click();

/* ==========================================================================
   2. Utilities: clipboard feedback, Web Speech TTS, streaming helper
   ========================================================================== */
async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.cssText = "position:fixed;opacity:0;pointer-events:none";
    document.body.append(area);
    area.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch {}
    area.remove();
    return ok;
  }
}

function flashButton(btn, label) {
  if (!btn) return;
  if (btn.dataset.flashTimer) clearTimeout(Number(btn.dataset.flashTimer));
  const orig = btn.dataset.origLabel ?? btn.textContent;
  btn.dataset.origLabel = orig;
  btn.classList.add("copied", "is-done");
  if (label && !btn.classList.contains("icon-btn")) btn.textContent = label;
  btn.dataset.flashTimer = String(setTimeout(() => {
    btn.classList.remove("copied", "is-done");
    if (label && !btn.classList.contains("icon-btn")) btn.textContent = orig;
  }, 1400));
}

function speakText(text, langHint, onEnd) {
  if (!("speechSynthesis" in window) || !text.trim()) {
    onEnd?.();
    return false;
  }
  window.speechSynthesis.cancel();
  const utter = new SpeechSynthesisUtterance(text);
  const langMap = { "zh-CN": "zh-CN", "zh-TW": "zh-TW", en: "en-US", ja: "ja-JP", ko: "ko-KR" };
  utter.lang = langMap[langHint] || (/[\u4e00-\u9fff]/.test(text) ? "zh-CN" : "en-US");
  utter.rate = 1.0;
  utter.onend = () => onEnd?.();
  utter.onerror = () => onEnd?.();
  window.speechSynthesis.speak(utter);
  return true;
}

/* ==========================================================================
   3. Built-in Offline Demo Engine + Optional Live Local RiboTran Connection
   ========================================================================== */
const LIVE = { session: null, panelRequest: null };

const MINI_DICT = {
  friday: { pos: "n.", zh: "星期五", ipa: "/ˈfraɪdeɪ/" },
  lunch: { pos: "n.", zh: "午餐", ipa: "/lʌntʃ/" },
  noon: { pos: "n.", zh: "正午，中午十二点", ipa: "/nuːn/" },
  join: { pos: "v.", zh: "加入，一起参加", ipa: "/dʒɔɪn/" },
  latency: { pos: "n.", zh: "延迟，响应耗时", ipa: "/ˈleɪtənsi/" },
  streaming: { pos: "n./adj.", zh: "流式传输的，逐字输出的", ipa: "/ˈstriːmɪŋ/" },
  sandbox: { pos: "n.", zh: "沙箱，隔离运行环境", ipa: "/ˈsændbɒks/" },
  rollback: { pos: "n.", zh: "回滚，恢复到上一版本", ipa: "/ˈrəʊlbæk/" },
  protocol: { pos: "n.", zh: "协议，通信规范", ipa: "/ˈprəʊtəkɒl/" },
  clipboard: { pos: "n.", zh: "剪贴板", ipa: "/ˈklɪpbɔːd/" },
  keychain: { pos: "n.", zh: "钥匙串（系统凭据库）", ipa: "/ˈkiːtʃeɪn/" },
  token: { pos: "n.", zh: "令牌，凭证；词元", ipa: "/ˈtəʊkən/" },
  offline: { pos: "adj./adv.", zh: "离线的，本机运行的", ipa: "/ˌɒfˈlaɪn/" },
  draft: { pos: "n./v.", zh: "草稿；起草", ipa: "/drɑːft/" },
  terminology: { pos: "n.", zh: "专业术语", ipa: "/ˌtɜːmɪˈnɒlədʒi/" },
  debounce: { pos: "v./n.", zh: "防抖（合并连续触发）", ipa: "/diːˈbaʊns/" },
  fallback: { pos: "n.", zh: "回退方案，兜底机制", ipa: "/ˈfɔːlbæk/" },
  timeout: { pos: "n.", zh: "超时", ipa: "/ˈtaɪmaʊt/" },
  verified: { pos: "adj.", zh: "已校验，已验证", ipa: "/ˈverɪfaɪd/" },
};

const KNOWN_PHRASES = {
  "Can you join us on Friday?": {
    "zh-CN": "周五能和我们一起吗？",
    "zh-TW": "週五能和我們一起嗎？",
    en: "Can you join us on Friday?",
    ja: "金曜日にご一緒できますか？",
    ko: "금요일에 같이 하실 수 있나요?",
    deepseek: "这周五你有空一起来吗？",
    ecdict: "join (v. 加入，参与) · Friday (n. 星期五) — 常见口语邀请句型。",
    explain: [
      { term: "join us", note: "表示「加入我们 / 和我们一起」，在聚餐、会议邀约中比 come with us 更自然。" },
      { term: "on Friday", note: "具体到星期几前使用介词 on。" },
      { term: "更自然的中文表达", note: "视熟稔程度可译作「周五方便一起来吗？」或「周五一起吃个饭？」。" },
    ],
    rewrites: {
      concise: "周五一起吗？",
      formal: "请问您周五方便出席吗？",
      casual: "周五有空一块儿吗？",
    },
    replies: {
      accept: "Sure, I’d love to join on Friday at noon. See you then.",
      decline: "Thanks for the invite. I have a conflict this Friday, so let’s catch up next week.",
      time: "Friday works for me. Does 12:30 work, or are we sticking to noon?",
      later: "Thanks for reaching out. Let me check my Friday schedule and get back to you shortly.",
    },
  },
  "We’re meeting at noon near the south gate.": {
    "zh-CN": "我们中午十二点在南门附近碰头。",
    "zh-TW": "我們中午十二點在南門附近碰面。",
    en: "We’re meeting at noon near the south gate.",
    ja: "正午に南門の近くで待ち合わせます。",
    ko: "정오에 남문 근처에서 만나기로 했습니다.",
    deepseek: "我们打算中午 12 点在南门附近集合。",
    ecdict: "noon (n. 正午 12:00) · south gate (南门) · be meeting (现在进行时表已定安排)。",
    explain: [
      { term: "We’re meeting", note: "英语常用现在进行时表达已经敲定的近期安排，不必硬译为「正在见面」。" },
      { term: "at noon", note: "固定搭配，指中午 12:00 整。" },
    ],
    rewrites: {
      concise: "中午十二点，南门见。",
      formal: "我们定于中午十二时在南门附近会合。",
      casual: "中午十二点南门那儿见哈。",
    },
    replies: {
      accept: "Got it, I’ll see everyone at the south gate at noon.",
      decline: "I won’t be able to make it to the south gate at noon, sorry about that.",
      time: "Could we push it to 12:15? I’m wrapping up a call right at noon.",
      later: "Noted. I’ll confirm before 11 a.m. whether I can make noon.",
    },
  },
  "Streaming responses stay bounded so a malformed upstream line can never exhaust memory.": {
    "zh-CN": "流式响应设有上限，即使上游返回异常超长行也不会耗尽内存。",
    "zh-TW": "串流回應設有上限，即使上游回傳異常超長行也不會耗盡記憶體。",
    en: "Streaming responses stay bounded so a malformed upstream line can never exhaust memory.",
    ja: "ストリーミング応答には上限があり、不正な上流行でメモリが枯渇することはありません。",
    ko: "스트리밍 응답에 상한이 있어 잘못된 업스트림 라인으로 메모리가 고갈되지 않습니다.",
    deepseek: "流式返回做了内存边界保护，上游发来畸形数据行时也不会把内存打满。",
    ecdict: "bounded (adj. 有界的) · malformed (adj. 格式异常的) · exhaust memory (耗尽内存)。",
    explain: [
      { term: "stay bounded", note: "工程语境中指「保持在明确上界内」，对应单行/单事件字节配额。" },
      { term: "malformed upstream line", note: "指上游服务端发送的缺少换行或畸形的 SSE 数据行。" },
    ],
    rewrites: {
      concise: "流式响应有上限，异常数据不会耗尽内存。",
      formal: "系统对流式响应实施严格容量限制，可防止异常上游数据导致内存耗尽。",
      casual: "流式输出加了大小上限，对面乱发数据也不会撑爆内存。",
    },
    replies: {
      accept: "Makes sense. Bounding both line and event buffers is a solid safeguard.",
      decline: "We may need a higher cap for batch document streams—let’s review the limit.",
      time: "Can we verify the 2 MiB line cap in staging before cutting the release?",
      later: "Good catch. I’ll review the buffer limits and follow up in the PR.",
    },
  },
  "Credentials stay in the system keychain and never touch portable config files.": {
    "zh-CN": "密钥只保存在系统钥匙串中，绝不写入可迁移的配置文件。",
    "zh-TW": "金鑰只保存在系統鑰匙圈中，絕不寫入可攜式設定檔。",
    en: "Credentials stay in the system keychain and never touch portable config files.",
    ja: "認証情報はシステムキーチェーンに保管され、設定ファイルには一切書き込まれません。",
    ko: "자격 증명은 시스템 키체인에만 저장되며 설정 파일에는 기록되지 않습니다.",
    deepseek: "所有密钥均托管于系统凭据库，不会落盘到可同步的 JSON 配置文件。",
    ecdict: "credentials (n. 凭据/密钥) · keychain (n. 钥匙串) · portable (adj. 可移植的)。",
    explain: [
      { term: "never touch", note: "地道技术写作表达，意为「绝不写入 / 绝不落入」。" },
      { term: "portable config files", note: "指可在多台设备间同步的 `config.json`，不含敏感密钥。" },
    ],
    rewrites: {
      concise: "密钥仅存系统钥匙串，不写入配置文件。",
      formal: "所有访问凭据均安全存储于操作系统密钥库，不随配置文件导出。",
      casual: "API Key 都放系统钥匙串里，配置文件里干干净净。",
    },
    replies: {
      accept: "Great—keeping config.json secret-free makes syncing across machines painless.",
      decline: "For headless CI we’ll still need an explicit opt-in path without keychain prompts.",
      time: "Does Windows Credential Manager mirror the exact same account naming?",
      later: "Thanks for confirming. I’ll double-check the migration path on Windows.",
    },
  },
  "Good tools recede into the margin until the exact second you hesitate over a phrase.": {
    "zh-CN": "好的工具会安静地退回页边，直到你在某个短语前停顿的那一刻才出现。",
    "zh-TW": "好的工具會安靜地退回頁邊，直到你在某個片語前停頓的那一刻才出現。",
    en: "Good tools recede into the margin until the exact second you hesitate over a phrase.",
    ja: "優れた道具は普段は余白に退き、言葉に迷った瞬間にだけそっと現れます。",
    ko: "좋은 도구는 평소 여백에 물러나 있다가, 표현 앞에서 멈칫하는 순간에만 나타납니다.",
    deepseek: "趁手的工具平日隐于页边，只在你对着一句外文微微迟疑的那一秒浮现。",
    ecdict: "recede (v. 退去，隐退) · margin (n. 页边空白) · hesitate over (在…上犹豫/停顿)。",
    explain: [
      { term: "recede into the margin", note: "比喻工具不抢占视线、隐退在阅读的页边空白处。" },
      { term: "hesitate over a phrase", note: "准确捕捉阅读外文时因某个短语卡壳而停顿的微妙动作。" },
    ],
    rewrites: {
      concise: "好工具隐于页边，只在你卡壳时出现。",
      formal: "优秀的工具在日常保持克制，仅在读者产生理解停顿时即时响应。",
      casual: "好用的工具平时完全不打扰，等你正好卡住那一下才冒出来。",
    },
    replies: {
      accept: "That captures the philosophy well—ambient when idle, instant on selection.",
      decline: "Some first-time users still need a gentle hint before they discover shortcuts.",
      time: "Should we highlight this line in the release post as well?",
      later: "Love this phrasing. Let’s refine the opening paragraph together later today.",
    },
  },
};

function isMostlyChinese(text) {
  const cjk = (text.match(/[\u4e00-\u9fff]/g) || []).length;
  return cjk >= Math.max(1, text.replace(/\s+/g, "").length * 0.25);
}

function demoTranslate(source, targetLang, engine) {
  const clean = source.trim();
  const known = KNOWN_PHRASES[clean];
  if (known) {
    if (engine === "deepseek" && targetLang === "zh-CN") return known.deepseek;
    if (engine === "ecdict") return known.ecdict;
    return known[targetLang] || known["zh-CN"];
  }
  const single = clean.toLowerCase().replace(/^[^a-z]+|[^a-z]+$/g, "");
  if (single && MINI_DICT[single]) {
    const entry = MINI_DICT[single];
    if (engine === "ecdict") return `${single} ${entry.ipa}  ${entry.pos} ${entry.zh}`;
    if (targetLang === "en") return single;
    return `${entry.zh}（${entry.pos} ${entry.ipa}）`;
  }
  // Word-by-word glossary lookup for arbitrary English phrases in offline demo mode
  const tokens = clean.match(/[A-Za-z]+/g) || [];
  const hits = tokens
    .map(w => ({ w, d: MINI_DICT[w.toLowerCase()] }))
    .filter(item => item.d);

  if (isMostlyChinese(clean)) {
    if (targetLang === "en") {
      return `Drafted in English: "${clean}" — connect local RiboTran for full model translation.`;
    }
    if (targetLang === "ja") return `日本語プレビュー：「${clean}」（接続すると本機モデルで全文翻訳されます）`;
    if (targetLang === "ko") return `한국어 미리보기: "${clean}" (로컬 RiboTran 연결 시 전체 번역)`;
    return clean;
  }
  if (engine === "ecdict") {
    if (hits.length) {
      return hits.map(h => `${h.w} ${h.d.ipa} ${h.d.pos} ${h.d.zh}`).join("  ·  ");
    }
    return `离线词典演示已识别英文选区「${clean}」。下载桌面端后内置完整 ECDICT 词库，可离线秒查 77 万词条。`;
  }
  if (hits.length) {
    const glossary = hits.map(h => `${h.w}（${h.d.zh}）`).join("、");
    return `示例词典找到了 ${glossary}。要翻译整句，请在桌面端选择翻译服务。`;
  }
  const langNames = { "zh-CN": "简体中文", "zh-TW": "繁體中文", en: "English", ja: "日本語", ko: "한국어" };
  return `这句话暂时没有${langNames[targetLang] || targetLang}示例。试试选中邮件里的完整句子，或在桌面端翻译自己的文本。`;
}

function demoExplain(source) {
  const clean = source.trim();
  if (KNOWN_PHRASES[clean]?.explain) return KNOWN_PHRASES[clean].explain;
  const words = [...new Set((clean.match(/[A-Za-z]{3,}/g) || []).map(w => w.toLowerCase()))];
  const matched = words.filter(w => MINI_DICT[w]).slice(0, 3);
  if (matched.length) {
    return matched.map(w => ({
      term: `${w} ${MINI_DICT[w].ipa}`,
      note: `${MINI_DICT[w].pos} ${MINI_DICT[w].zh}`,
    }));
  }
  return [
    { term: "语境拆解", note: `已识别选区长度 ${clean.length} 字符，语言方向自动判定为${isMostlyChinese(clean) ? "中文 → 英文" : "英文 → 中文"}。` },
    { term: "自然表达提示", note: "桌面端会优先调用本机 AI 进行零外发自动解读，给出更贴合上下文的地道译法。" },
  ];
}

function demoRewrite(source, tone, customInstruction) {
  const clean = source.trim();
  if (!customInstruction && KNOWN_PHRASES[clean]?.rewrites?.[tone]) {
    return KNOWN_PHRASES[clean].rewrites[tone];
  }
  const base = demoTranslate(clean, "zh-CN", "local");
  if (customInstruction) {
    return `按「${customInstruction}」改写：${base}`;
  }
  const prefix = { concise: "精简版：", formal: "正式版：", casual: "口语版：" }[tone] || "";
  return prefix + base;
}

function demoReply(source, intent, gist) {
  const clean = source.trim();
  if (gist) {
    if (/开会|1点半|一点半/.test(gist)) {
      return "Friday at noon works for me! Just a quick heads-up that I have a meeting at 1:30 p.m., so I’ll need to head back a bit early.";
    }
    if (/推迟|改天|下周/.test(gist)) {
      return "Thanks for asking! My schedule is packed this week—would it be possible to move it to next week instead?";
    }
    if (/收到|谢谢|感谢/.test(gist)) {
      return "Thanks for the update! Everything looks clear on my end, and I’ll follow up once the next step is ready.";
    }
    return `Thanks for reaching out. Regarding "${gist}", I’d be happy to coordinate—please let me know what works best for you.`;
  }
  if (KNOWN_PHRASES[clean]?.replies?.[intent]) {
    return KNOWN_PHRASES[clean].replies[intent];
  }
  const fallback = {
    accept: "Sounds good to me—count me in.",
    decline: "Thanks for thinking of me, though I won’t be able to make it this time.",
    time: "That works well. What time is most convenient on your end?",
    later: "Got it, thanks! Let me double-check and get back to you shortly.",
  };
  return fallback[intent] || fallback.accept;
}

/* ==========================================================================
   4. Playground initialization & 5-mode tab controller
   ========================================================================== */
const labStage = document.getElementById("lab-stage");
const labStatus = document.getElementById("lab-status");
const labStatusText = document.getElementById("lab-status-text");

function setLabStatus(mode, text) {
  if (!labStatus || !labStatusText) return;
  labStatus.dataset.mode = mode;
  labStatusText.textContent = text;
}

let activateLabPane = () => {};

if (labStage) {
  labStage.hidden = false;
  const panes = {
    panel: document.getElementById("pane-panel"),
    ocr: document.getElementById("pane-ocr"),
    inplace: document.getElementById("pane-inplace"),
    document: document.getElementById("pane-document"),
    api: document.getElementById("pane-api"),
  };
  const labTitle = document.getElementById("lab-title");
  const labIntro = labTitle.nextElementSibling;
  const introductions = {
    panel: [labTitle.textContent, labIntro.textContent],
    ocr: ["框一下，读懂图里的字", "在示例图片上拖出选框，查看识别结果和译文。"],
    inplace: ["在原文里改好一句话", "选中文字试试润色，或把译文直接叠在原段落上。"],
    document: ["对照原文读文档", "从示例文件里选一份，在译文、双语和并排视图之间切换。"],
    api: ["让 Agent 使用开放服务", "网页接入说明使用本机 HTTP 服务。关闭监听或更改端口后，建议从桌面端复制说明。"],
  };
  const tabButtons = segmented("lab-tabs", button => {
    const target = button.dataset.pane;
    [labTitle.textContent, labIntro.textContent] = introductions[target];
    for (const [key, el] of Object.entries(panes)) {
      if (el) el.hidden = key !== target;
    }
  }, "aria-selected");

  activateLabPane = paneKey => {
    const btn = tabButtons.find(b => b.dataset.pane === paneKey);
    if (btn) btn.click();
  };

  /* ------------------------------------------------------------------------
     Mode 1: Selection Bar + Floating Translation Panel
     ------------------------------------------------------------------------ */
  const READING_SCENES = {
    email: {
      title: "Friday lunch",
      meta: "from: maya@studio.example · 11:42",
      paragraphs: [
        [
          { text: "Hi team, " },
          { phrase: "We’re meeting at noon near the south gate." },
          { text: " Let me know if you have any dietary preferences." },
        ],
        [
          { phrase: "Can you join us on Friday?" },
          { text: " Feel free to bring anyone visiting from the design group." },
        ],
      ],
    },
    release: {
      title: "RiboTran · Architecture Notes",
      meta: "docs/security.md · 本地优先设计",
      paragraphs: [
        [
          { phrase: "Streaming responses stay bounded so a malformed upstream line can never exhaust memory." },
          { text: " Each server worker also enforces a strict 30-second deadline." },
        ],
        [
          { phrase: "Credentials stay in the system keychain and never touch portable config files." },
          { text: " Loopback remains the default bind address." },
        ],
      ],
    },
    essay: {
      title: "On Quiet Software",
      meta: "reading notes · 产品随笔",
      paragraphs: [
        [
          { phrase: "Good tools recede into the margin until the exact second you hesitate over a phrase." },
          { text: " When latency stays under a blink, reading never loses its rhythm." },
        ],
        [
          { text: "Try selecting any single word like " },
          { phrase: "latency" },
          { text: ", " },
          { phrase: "keychain" },
          { text: ", or " },
          { phrase: "terminology" },
          { text: " to test offline dictionary lookup." },
        ],
      ],
    },
  };

  const readingMeta = document.getElementById("reading-meta");
  const readingBody = document.getElementById("reading-body");
  const readingCanvas = document.getElementById("reading-canvas");
  const customBox = document.getElementById("custom-box");
  const customInput = document.getElementById("custom-input");
  const selectionBar = document.getElementById("selection-bar");

  const panelSourceWrap = document.getElementById("panel-source-wrap");
  const panelSourceInput = document.getElementById("panel-source-input");
  const panelEngineBadge = document.getElementById("panel-engine-badge");
  const pineWait = document.getElementById("pine-wait");
  const pineLabel = document.getElementById("pine-label");
  const panelOutput = document.getElementById("panel-output");
  const panelParallel = document.getElementById("panel-parallel");
  const panelMore = document.getElementById("panel-more");
  const panelLang = document.getElementById("panel-lang");
  const panelEngine = document.getElementById("panel-engine");
  const versionNav = document.getElementById("version-nav");
  const verLabel = document.getElementById("ver-label");

  const drawers = {
    explain: document.getElementById("drawer-explain"),
    rewrite: document.getElementById("drawer-rewrite"),
    reply: document.getElementById("drawer-reply"),
    card: document.getElementById("drawer-card"),
  };
  const drawerBtns = {
    explain: document.getElementById("act-explain"),
    rewrite: document.getElementById("act-rewrite"),
    reply: document.getElementById("act-reply"),
  };

  const panelState = {
    source: "Can you join us on Friday?",
    targetLang: "zh-CN",
    engine: "local",
    versions: [],
    versionIndex: -1,
    streamId: 0,
    speaking: false,
    selectedBarText: "",
  };

  function closeDrawers(except) {
    for (const [k, el] of Object.entries(drawers)) {
      if (el) el.hidden = k !== except;
    }
    for (const [k, btn] of Object.entries(drawerBtns)) {
      if (btn) btn.setAttribute("aria-pressed", String(k === except));
    }
  }

  function updateVersionUI() {
    const count = panelState.versions.length;
    versionNav.hidden = count <= 1;
    if (count > 1) {
      verLabel.textContent = `${panelState.versionIndex + 1} / ${count}`;
    }
  }

  function renderVersionEntry(entry, animate = true) {
    const myStream = ++panelState.streamId;
    panelEngineBadge.textContent = entry.badge;
    panelParallel.hidden = !entry.parallel;
    if (entry.parallel) {
      panelParallel.replaceChildren(...entry.parallel.map(item => {
        const cell = document.createElement("div");
        cell.className = "parallel-cell";
        const head = document.createElement("strong");
        head.textContent = item.name;
        const body = document.createElement("p");
        body.textContent = item.text;
        cell.append(head, body);
        return cell;
      }));
    }
    if (!animate || reducedMotion.matches) {
      pineWait.hidden = true;
      panelOutput.textContent = entry.text;
      if (!drawers.card.hidden) renderShareCard();
      return;
    }
    panelOutput.textContent = "";
    pineLabel.textContent = entry.waitLabel || "正在翻译";
    pineWait.hidden = false;
    setTimeout(() => {
      if (panelState.streamId !== myStream) return;
      pineWait.hidden = true;
      const chars = Array.from(entry.text);
      let idx = 0;
      const step = Math.max(1, Math.ceil(chars.length / 18));
      const tick = () => {
        if (panelState.streamId !== myStream) return;
        idx = Math.min(chars.length, idx + step);
        panelOutput.textContent = chars.slice(0, idx).join("");
        if (idx < chars.length) {
          requestAnimationFrame(tick);
        } else if (!drawers.card.hidden) {
          renderShareCard();
        }
      };
      requestAnimationFrame(tick);
    }, 220);
  }

  function pushVersion(entry, animate = true) {
    panelState.versions.push(entry);
    panelState.versionIndex = panelState.versions.length - 1;
    updateVersionUI();
    renderVersionEntry(entry, animate);
  }

  async function runPanelTranslate(source, { animate = true, resetHistory = true } = {}) {
    const text = source.trim();
    if (!text) return;
    panelState.source = text;
    panelSourceInput.value = text;
    if (resetHistory) {
      panelState.versions = [];
      panelState.versionIndex = -1;
    }
    const langText = panelLang.options[panelLang.selectedIndex]?.textContent || "简体中文";
    const engineLabels = { local: "本机 AI", deepseek: "DeepSeek", ecdict: "离线英汉词典", parallel: "并行翻译" };

    LIVE.panelRequest?.abort();
    LIVE.panelRequest = null;

    if (panelState.engine === "parallel") {
      const primary = demoTranslate(text, panelState.targetLang, "local");
      const alt = demoTranslate(text, panelState.targetLang, "deepseek");
      const dict = demoTranslate(text, panelState.targetLang, "ecdict");
      pushVersion({
        text: primary,
        badge: `并行翻译 · ${langText}`,
        waitLabel: "并行翻译中",
        parallel: [
          { name: "DeepSeek", text: alt },
          { name: "离线英汉词典 ECDICT", text: dict },
        ],
      }, animate);
      return;
    }

    const translated = demoTranslate(text, panelState.targetLang, panelState.engine);
    pushVersion({
      text: translated,
      badge: `${engineLabels[panelState.engine]} · ${langText}`,
      waitLabel: "正在翻译",
    }, animate);
  }

  function renderExplain(source) {
    const body = document.getElementById("explain-body");
    const items = demoExplain(source);
    body.replaceChildren(...items.map(item => {
      const box = document.createElement("div");
      box.className = "explain-item";
      const strong = document.createElement("strong");
      strong.textContent = item.term;
      const p = document.createElement("p");
      p.textContent = item.note;
      box.append(strong, p);
      return box;
    }));
  }

  function renderShareCard() {
    const canvas = document.getElementById("share-card-canvas");
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    const w = canvas.width;
    const h = canvas.height;
    // Exact RiboTran share card palette from docs/design.md: #F4F0E8 paper, #1D1D1F ink
    ctx.fillStyle = "#F4F0E8";
    ctx.fillRect(0, 0, w, h);

    // Subtle light ridge at top
    const grad = ctx.createLinearGradient(0, 0, w, 0);
    grad.addColorStop(0, "rgba(77, 107, 254, 0.14)");
    grad.addColorStop(1, "rgba(246, 165, 84, 0.16)");
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, w, 12);

    const wrapLines = (text, maxWidth, font) => {
      ctx.font = font;
      const lines = [];
      let line = "";
      for (const ch of Array.from(text)) {
        const next = line + ch;
        if (ctx.measureText(next).width > maxWidth && line) {
          lines.push(line);
          line = ch;
        } else {
          line = next;
        }
      }
      if (line) lines.push(line);
      return lines;
    };

    // Source card block
    ctx.fillStyle = "#EBE6DC";
    ctx.beginPath();
    ctx.roundRect(48, 48, w - 96, 168, 22);
    ctx.fill();

    ctx.fillStyle = "#565B6E";
    ctx.font = '600 22px -apple-system, "PingFang SC", sans-serif';
    ctx.fillText("原文", 78, 92);

    ctx.fillStyle = "#1D1D1F";
    const srcLines = wrapLines(panelState.source, w - 156, '400 28px Georgia, "Songti SC", serif').slice(0, 3);
    srcLines.forEach((line, i) => ctx.fillText(line, 78, 136 + i * 38));

    // Translation block
    ctx.fillStyle = "#565B6E";
    ctx.font = '600 22px -apple-system, "PingFang SC", sans-serif';
    ctx.fillText("译文", 56, 266);

    ctx.fillStyle = "#1D1D1F";
    const currentText = panelOutput.textContent || panelState.versions[panelState.versionIndex]?.text || "";
    const tgtLines = wrapLines(currentText, w - 112, '500 34px "Songti SC", Georgia, serif').slice(0, 4);
    tgtLines.forEach((line, i) => ctx.fillText(line, 56, 316 + i * 46));

    // Footer watermark
    ctx.fillStyle = "#6F7488";
    ctx.font = '500 20px -apple-system, "PingFang SC", sans-serif';
    ctx.fillText("RiboTran · 读懂这一句，写好下一句", 56, h - 34);
  }

  function renderReadingScene(key) {
    selectionBar.hidden = true;
    const isCustom = key === "custom";
    readingMeta.hidden = isCustom;
    readingBody.hidden = isCustom;
    customBox.hidden = !isCustom;
    if (isCustom) {
      customInput.focus({ preventScroll: true });
      return;
    }
    const scene = READING_SCENES[key] || READING_SCENES.email;
    const titleEl = document.createElement("strong");
    titleEl.textContent = scene.title;
    const metaEl = document.createElement("span");
    metaEl.textContent = scene.meta;
    readingMeta.replaceChildren(titleEl, metaEl);

    let firstPhrase = null;
    const nodes = scene.paragraphs.map(parts => {
      const p = document.createElement("p");
      for (const part of parts) {
        if (part.phrase) {
          if (!firstPhrase) firstPhrase = part.phrase;
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "pick-phrase";
          btn.textContent = part.phrase;
          btn.addEventListener("click", () => {
            readingBody.querySelectorAll(".pick-phrase.is-active").forEach(el => el.classList.remove("is-active"));
            btn.classList.add("is-active");
            selectionBar.hidden = true;
            closeDrawers(null);
            runPanelTranslate(part.phrase);
          });
          p.append(btn);
        } else {
          p.append(document.createTextNode(part.text));
        }
      }
      return p;
    });
    readingBody.replaceChildren(...nodes);
    const firstBtn = readingBody.querySelector(".pick-phrase");
    if (firstBtn) firstBtn.classList.add("is-active");
    if (firstPhrase) runPanelTranslate(firstPhrase, { animate: false });
  }

  segmented("sample-scenes", button => renderReadingScene(button.dataset.scene));
  renderReadingScene("email");

  // Real drag-selection inside readingBody -> show authentic Selection Bar
  function updateSelectionBar() {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed) {
      selectionBar.hidden = true;
      return;
    }
    const text = sel.toString().trim();
    if (!text || text.length > 400) {
      selectionBar.hidden = true;
      return;
    }
    const range = sel.getRangeAt(0);
    if (!readingBody.contains(range.commonAncestorContainer)) {
      selectionBar.hidden = true;
      return;
    }
    const rect = range.getBoundingClientRect();
    const host = readingCanvas.getBoundingClientRect();
    panelState.selectedBarText = text;
    selectionBar.hidden = false;
    const barW = selectionBar.offsetWidth || 210;
    const left = Math.max(8, Math.min(host.width - barW - 8, rect.left - host.left + rect.width / 2 - barW / 2));
    const top = Math.max(8, rect.top - host.top - 48);
    selectionBar.style.left = `${left}px`;
    selectionBar.style.top = `${top}px`;
  }
  readingBody.addEventListener("mouseup", () => setTimeout(updateSelectionBar, 10));
  readingBody.addEventListener("keyup", () => setTimeout(updateSelectionBar, 10));
  document.addEventListener("mousedown", event => {
    if (!selectionBar.hidden && !selectionBar.contains(event.target) && !readingBody.contains(event.target)) {
      selectionBar.hidden = true;
    }
  });

  selectionBar.addEventListener("click", async event => {
    const btn = event.target.closest("button[data-bar-act]");
    if (!btn) return;
    const act = btn.dataset.barAct;
    const text = panelState.selectedBarText || panelState.source;
    if (act === "translate") {
      selectionBar.hidden = true;
      closeDrawers(null);
      runPanelTranslate(text);
    } else if (act === "rewrite") {
      selectionBar.hidden = true;
      panelState.source = text;
      panelSourceInput.value = text;
      closeDrawers("rewrite");
      pushVersion({
        text: demoRewrite(text, "concise", ""),
        badge: "改写 · 精简",
        waitLabel: "正在改写",
      });
    } else if (act === "speak") {
      speakText(text, isMostlyChinese(text) ? "zh-CN" : "en");
      flashButton(btn);
    } else if (act === "copy") {
      await copyText(text);
      flashButton(btn);
    }
  });

  document.getElementById("custom-run").addEventListener("click", () => {
    const val = customInput.value.trim();
    if (!val) {
      customInput.value = "We’re meeting at noon near the south gate.";
    }
    closeDrawers(null);
    runPanelTranslate(customInput.value);
  });
  document.getElementById("custom-sample").addEventListener("click", () => {
    customInput.value = "Good tools recede into the margin until the exact second you hesitate over a phrase.";
    closeDrawers(null);
    runPanelTranslate(customInput.value);
  });
  customInput.addEventListener("keydown", event => {
    if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
      event.preventDefault();
      document.getElementById("custom-run").click();
    }
  });

  // Panel bottom bar interactions
  // Live processing is an explicit action. Switching a scene, language or engine
  // in the website demo must never forward the selection to the desktop.
  const panelLive = document.getElementById("panel-live");
  panelLive.addEventListener("click", async () => {
    const session = LIVE.session;
    const text = panelState.source;
    if (!session || !text || LIVE.panelRequest) return;
    const task = LIVE.panelRequest = new AbortController();
    const version = ++panelState.streamId;
    const service = session.catalog.translate.find(item =>
      item.local && item.default && !item.id.endsWith("dict"))?.id || "qwen3";
    panelLive.disabled = true;
    pineWait.hidden = false;
    pineLabel.textContent = "本机 RiboTran 翻译中";
    try {
      const { json } = await RiboService.request({ ...session, signal: task.signal }, "/v1/translate",
        { text, to: panelLang.value, local_only: true, service });
      if (!task.signal.aborted && version === panelState.streamId) {
        pushVersion({ text: json.data, badge: "本机 RiboTran · " + service }, false);
      }
    } catch (error) {
      if (!task.signal.aborted && version === panelState.streamId) {
        panelEngineBadge.textContent = "本机调用失败";
        panelOutput.textContent = error.message;
        panelParallel.hidden = true;
      }
    } finally {
      if (LIVE.panelRequest === task) LIVE.panelRequest = null;
      if (!LIVE.panelRequest) panelLive.disabled = false;
      if (version === panelState.streamId) pineWait.hidden = true;
    }
  });
  const actSource = document.getElementById("act-source");
  actSource.addEventListener("click", () => {
    const opening = panelSourceWrap.hidden;
    panelSourceWrap.hidden = !opening;
    actSource.setAttribute("aria-pressed", String(opening));
    if (opening) panelSourceInput.focus();
  });
  document.getElementById("panel-retranslate").addEventListener("click", () => {
    runPanelTranslate(panelSourceInput.value);
  });
  panelSourceInput.addEventListener("keydown", event => {
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      runPanelTranslate(panelSourceInput.value);
    }
  });

  const actSpeak = document.getElementById("act-speak");
  actSpeak.addEventListener("click", () => {
    if (panelState.speaking) {
      window.speechSynthesis?.cancel();
      panelState.speaking = false;
      actSpeak.setAttribute("aria-pressed", "false");
      return;
    }
    const text = panelOutput.textContent.trim();
    if (!text) return;
    panelState.speaking = true;
    actSpeak.setAttribute("aria-pressed", "true");
    const started = speakText(text, panelState.targetLang, () => {
      panelState.speaking = false;
      actSpeak.setAttribute("aria-pressed", "false");
    });
    if (!started) {
      panelState.speaking = false;
      actSpeak.setAttribute("aria-pressed", "false");
    }
  });

  drawerBtns.explain.addEventListener("click", () => {
    const opening = drawers.explain.hidden;
    closeDrawers(opening ? "explain" : null);
    if (opening) renderExplain(panelState.source);
  });
  drawerBtns.rewrite.addEventListener("click", () => {
    const opening = drawers.rewrite.hidden;
    closeDrawers(opening ? "rewrite" : null);
  });
  drawerBtns.reply.addEventListener("click", () => {
    const opening = drawers.reply.hidden;
    closeDrawers(opening ? "reply" : null);
  });

  document.getElementById("rewrite-tones").addEventListener("click", event => {
    const btn = event.target.closest("button[data-tone]");
    if (!btn) return;
    for (const b of btn.parentElement.querySelectorAll("button")) b.setAttribute("aria-pressed", String(b === btn));
    const names = { concise: "精简", formal: "正式", casual: "口语" };
    pushVersion({
      text: demoRewrite(panelState.source, btn.dataset.tone, ""),
      badge: `改写 · ${names[btn.dataset.tone]}`,
      waitLabel: "正在改写",
    });
  });
  document.getElementById("rewrite-form").addEventListener("submit", event => {
    event.preventDefault();
    const input = document.getElementById("rewrite-input");
    const rule = input.value.trim();
    if (!rule) return;
    pushVersion({
      text: demoRewrite(panelState.source, "custom", rule),
      badge: "自定义改写",
      waitLabel: "正在改写",
    });
    input.value = "";
  });

  document.getElementById("reply-intents").addEventListener("click", event => {
    const btn = event.target.closest("button[data-intent]");
    if (!btn) return;
    for (const b of btn.parentElement.querySelectorAll("button")) b.setAttribute("aria-pressed", String(b === btn));
    pushVersion({
      text: demoReply(panelState.source, btn.dataset.intent, ""),
      badge: `帮我回 · ${btn.textContent}`,
      waitLabel: "正在起草回复",
    });
  });
  document.getElementById("reply-form").addEventListener("submit", event => {
    event.preventDefault();
    const input = document.getElementById("reply-input");
    const gist = input.value.trim();
    if (!gist) return;
    pushVersion({
      text: demoReply(panelState.source, "custom", gist),
      badge: "帮我回 · 英文草稿",
      waitLabel: "正在起草回复",
    });
    input.value = "";
  });

  document.getElementById("ver-prev").addEventListener("click", () => {
    if (panelState.versionIndex <= 0) return;
    panelState.versionIndex -= 1;
    updateVersionUI();
    renderVersionEntry(panelState.versions[panelState.versionIndex], false);
  });
  document.getElementById("ver-next").addEventListener("click", () => {
    if (panelState.versionIndex >= panelState.versions.length - 1) return;
    panelState.versionIndex += 1;
    updateVersionUI();
    renderVersionEntry(panelState.versions[panelState.versionIndex], false);
  });

  const actCopy = document.getElementById("act-copy");
  actCopy.addEventListener("click", async () => {
    await copyText(panelOutput.textContent.trim());
    flashButton(actCopy);
  });

  const actMore = document.getElementById("act-more");
  actMore.addEventListener("click", () => {
    const opening = panelMore.hidden;
    panelMore.hidden = !opening;
    actMore.setAttribute("aria-expanded", String(opening));
  });

  panelLang.addEventListener("change", () => {
    panelState.targetLang = panelLang.value;
    runPanelTranslate(panelState.source, { resetHistory: false });
  });
  panelEngine.addEventListener("change", () => {
    panelState.engine = panelEngine.value;
    runPanelTranslate(panelState.source, { resetHistory: false });
  });
  document.getElementById("act-retry").addEventListener("click", () => {
    runPanelTranslate(panelState.source, { resetHistory: false });
  });
  document.getElementById("act-card").addEventListener("click", () => {
    const opening = drawers.card.hidden;
    closeDrawers(opening ? "card" : null);
    if (opening) renderShareCard();
  });
  document.getElementById("card-download").addEventListener("click", () => {
    renderShareCard();
    const canvas = document.getElementById("share-card-canvas");
    const link = document.createElement("a");
    link.download = "ribotran-share-card.png";
    link.href = canvas.toDataURL("image/png");
    link.click();
  });

  document.getElementById("panel-cues")?.addEventListener("click", event => {
    const btn = event.target.closest("button[data-cue]");
    if (!btn) return;
    const cue = btn.dataset.cue;
    if (cue === "explain") {
      closeDrawers("explain");
      renderExplain(panelState.source);
    } else if (cue === "rewrite") {
      closeDrawers("rewrite");
      pushVersion({
        text: demoRewrite(panelState.source, "formal", ""),
        badge: "改写 · 正式",
        waitLabel: "正在改写",
      });
    } else if (cue === "reply") {
      closeDrawers("reply");
      pushVersion({
        text: demoReply(panelState.source, "accept", ""),
        badge: "帮我回 · 答应",
        waitLabel: "正在起草回复",
      });
    } else if (cue === "parallel") {
      panelMore.hidden = false;
      actMore.setAttribute("aria-expanded", "true");
      panelEngine.value = "parallel";
      panelState.engine = "parallel";
      closeDrawers(null);
      runPanelTranslate(panelState.source, { resetHistory: false });
    } else if (cue === "card") {
      closeDrawers("card");
      renderShareCard();
    }
  });

  /* ------------------------------------------------------------------------
     Mode 2: Screen Capture + OCR + QR Decoder
     ------------------------------------------------------------------------ */
  const OCR_SCENES = {
    error: {
      kind: "OCR 文本识别",
      raw: "error[E0382]: borrow of moved value: `credentials`\nnote: move occurs because `credentials` has type `HttpCredentials`, which does not implement the `Copy` trait",
      trans: "错误 [E0382]：借用了已移动的值 `credentials`。\n提示：`credentials` 类型为 `HttpCredentials`，未实现 `Copy` 特征，因此在前面发生了所有权转移。",
      render(container) {
        const box = document.createElement("div");
        box.className = "mock-dialog";
        const head = document.createElement("div");
        head.className = "mock-dialog-head";
        const badge = document.createElement("span");
        badge.className = "mock-badge";
        badge.textContent = "rustc";
        const title = document.createElement("span");
        title.textContent = "Build Output · crates/app/src/server.rs";
        head.append(badge, title);
        const code = document.createElement("pre");
        code.className = "mock-code";
        code.textContent = this.raw;
        box.append(head, code);
        container.replaceChildren(box);
      },
    },
    menu: {
      kind: "OCR 文本识别",
      raw: "Seasonal Pour-Over — Ethiopia Guji (Washed)\nNotes: Jasmine blossom, white peach, crisp citrus finish\nServed hot or over clear ice · ¥42",
      trans: "季节手冲 · 埃塞俄比亚古吉（水洗）\n风味描述：茉莉花香、白桃与清脆柑橘尾韵\n提供热饮或手凿冰块冷饮 · ¥42",
      render(container) {
        const box = document.createElement("div");
        box.className = "mock-dialog";
        const head = document.createElement("div");
        head.className = "mock-dialog-head";
        const title = document.createElement("span");
        title.textContent = "Roastery Menu Card";
        const badge = document.createElement("span");
        badge.className = "mock-badge";
        badge.textContent = "EN";
        head.append(title, badge);
        const grid = document.createElement("div");
        grid.className = "mock-menu-grid";
        const left = document.createElement("div");
        const name = document.createElement("strong");
        name.textContent = "Seasonal Pour-Over — Ethiopia Guji (Washed)";
        const sub = document.createElement("small");
        sub.textContent = "Notes: Jasmine blossom, white peach, crisp citrus finish · Served hot or over clear ice";
        left.append(name, sub);
        const price = document.createElement("strong");
        price.textContent = "¥42";
        grid.append(left, price);
        box.append(head, grid);
        container.replaceChildren(box);
      },
    },
    qr: {
      kind: "二维码解码",
      raw: "https://github.com/codephage2020/RiboTran\n(QR payload · 本机直接解码，无需联网)",
      trans: "已本机识别二维码链接：github.com/codephage2020/RiboTran（支持复制链接或继续翻译附带文案）。",
      render(container) {
        const box = document.createElement("div");
        box.className = "mock-qr-card";
        const svgNS = "http://www.w3.org/2000/svg";
        const svg = document.createElementNS(svgNS, "svg");
        svg.setAttribute("viewBox", "0 0 21 21");
        svg.setAttribute("class", "mock-qr-svg");
        svg.setAttribute("aria-hidden", "true");
        // Deterministic minimal finder-pattern QR matrix
        const pattern = [
          "111111101010001111111",
          "100000100101101000001",
          "101110101110101011101",
          "101110100010001011101",
          "101110101001101011101",
          "100000100100101000001",
          "111111101010101111111",
          "000000001101000000000",
          "101101110011011010110",
          "010010001100100101001",
          "110111101011011110101",
          "001001010100100011010",
          "101110111010110101101",
          "000000001001101010010",
          "111111100110101101011",
          "100000101001000110100",
          "101110101110111001011",
          "101110100011001110101",
          "101110101100101001110",
          "100000100101110110001",
          "111111101010011011101",
        ];
        pattern.forEach((row, y) => {
          for (let x = 0; x < row.length; x++) {
            if (row[x] === "1") {
              const r = document.createElementNS(svgNS, "rect");
              r.setAttribute("x", String(x));
              r.setAttribute("y", String(y));
              r.setAttribute("width", "1");
              r.setAttribute("height", "1");
              r.setAttribute("fill", "#181C2B");
              svg.append(r);
            }
          }
        });
        const info = document.createElement("div");
        const title = document.createElement("strong");
        title.textContent = "RiboTran Release Card";
        const desc = document.createElement("p");
        desc.className = "micro-hint";
        desc.textContent = "拖动框选左侧二维码，本机即时解码";
        info.append(title, desc);
        box.append(svg, info);
        container.replaceChildren(box);
      },
    },
  };

  let currentOcrScene = "error";
  const ocrViewport = document.getElementById("ocr-viewport");
  const ocrSceneRender = document.getElementById("ocr-scene-render");
  const ocrRect = document.getElementById("ocr-rect");
  const ocrEngine = document.getElementById("ocr-engine");
  const ocrMetaRow = document.getElementById("ocr-meta-row");
  const ocrRawLabel = document.getElementById("ocr-raw-label");
  const ocrRaw = document.getElementById("ocr-raw");
  const ocrTrans = document.getElementById("ocr-trans");

  function runOcrRecognition(boxInfo) {
    const scene = OCR_SCENES[currentOcrScene];
    const engineName = ocrEngine.options[ocrEngine.selectedIndex]?.textContent || "系统 OCR";
    const latency = { system: "68 ms", rapid: "112 ms", glm: "240 ms" }[ocrEngine.value] || "80 ms";
    ocrMetaRow.textContent = `${scene.kind} · ${engineName} · ${boxInfo} · 耗时 ${latency}`;
    ocrRawLabel.textContent = currentOcrScene === "qr" ? "解码内容" : "识别原文";
    ocrRaw.textContent = scene.raw;
    ocrTrans.textContent = scene.trans;
  }

  function loadOcrScene(key) {
    currentOcrScene = key;
    ocrRect.hidden = true;
    OCR_SCENES[key].render(ocrSceneRender);
    runOcrRecognition("整卡默认区域");
  }

  segmented("ocr-scenes", btn => loadOcrScene(btn.dataset.ocrScene));
  loadOcrScene("error");
  ocrEngine.addEventListener("change", () => runOcrRecognition("已切换识别引擎"));

  // Pointer drag crosshair selection
  let dragStart = null;
  ocrViewport.addEventListener("pointerdown", event => {
    const bounds = ocrViewport.getBoundingClientRect();
    dragStart = { x: event.clientX - bounds.left, y: event.clientY - bounds.top, bounds };
    ocrViewport.setPointerCapture(event.pointerId);
    ocrRect.hidden = false;
    ocrRect.style.left = `${dragStart.x}px`;
    ocrRect.style.top = `${dragStart.y}px`;
    ocrRect.style.width = "0px";
    ocrRect.style.height = "0px";
  });
  ocrViewport.addEventListener("pointermove", event => {
    if (!dragStart) return;
    const x = Math.max(0, Math.min(dragStart.bounds.width, event.clientX - dragStart.bounds.left));
    const y = Math.max(0, Math.min(dragStart.bounds.height, event.clientY - dragStart.bounds.top));
    const left = Math.min(dragStart.x, x);
    const top = Math.min(dragStart.y, y);
    const w = Math.abs(x - dragStart.x);
    const h = Math.abs(y - dragStart.y);
    ocrRect.style.left = `${left}px`;
    ocrRect.style.top = `${top}px`;
    ocrRect.style.width = `${w}px`;
    ocrRect.style.height = `${h}px`;
  });
  function finishOcrDrag() {
    if (!dragStart) return;
    const w = Math.round(parseFloat(ocrRect.style.width) || 0);
    const h = Math.round(parseFloat(ocrRect.style.height) || 0);
    dragStart = null;
    if (w < 16 || h < 16) {
      ocrRect.hidden = true;
      return;
    }
    runOcrRecognition(`框选 ${w} × ${h} px`);
  }
  ocrViewport.addEventListener("pointerup", finishOcrDrag);
  ocrViewport.addEventListener("pointercancel", finishOcrDrag);

  document.getElementById("ocr-quick").addEventListener("click", () => {
    const b = ocrViewport.getBoundingClientRect();
    const padX = Math.round(b.width * 0.1);
    const padY = Math.round(b.height * 0.16);
    ocrRect.hidden = false;
    ocrRect.style.left = `${padX}px`;
    ocrRect.style.top = `${padY}px`;
    ocrRect.style.width = `${Math.max(120, Math.round(b.width - padX * 2))}px`;
    ocrRect.style.height = `${Math.max(90, Math.round(b.height - padY * 2))}px`;
    runOcrRecognition("自动框选内容区");
  });

  document.getElementById("ocr-copy-raw").addEventListener("click", async event => {
    await copyText(ocrRaw.textContent);
    flashButton(event.currentTarget, "已复制");
  });
  document.getElementById("ocr-copy-trans").addEventListener("click", async event => {
    await copyText(ocrTrans.textContent);
    flashButton(event.currentTarget, "已复制");
  });
  document.getElementById("ocr-to-panel").addEventListener("click", () => {
    activateLabPane("panel");
    closeDrawers("explain");
    runPanelTranslate(ocrRaw.textContent);
    renderExplain(ocrRaw.textContent);
  });

  /* ------------------------------------------------------------------------
     Mode 3: In-place Polish & Layer / Browser Extension Translation
     ------------------------------------------------------------------------ */
  const POLISH_SAMPLES = [
    {
      raw: "Hi, I checked the issue you sent yesterday, looks like the timeout is too short for big pdf file so we maybe should change it and retry.",
      tech: "I investigated the issue reported yesterday. The request timeout is too short for large PDF files; increasing the deadline and adding a bounded retry resolves it.",
      polite: "Hi there, thank you for flagging this yesterday. It looks like the current timeout is a bit tight for larger PDF files—would you mind if we extend the limit and re-test?",
      short: "Checked yesterday’s issue: the timeout is too short for large PDFs. Let’s raise the limit and retest.",
    },
    {
      raw: "这个接口我们明天先发一个测试版，如果大家用了觉得没问题再正式打开默认开关。",
      tech: "该接口计划于明日先发布测试版本；待验证稳定性与兼容性符合预期后，再正式设为默认开启。",
      polite: "我们计划明天先提供该接口的测试版本供大家体验，若使用顺利、没有其他问题，再正式开启默认选项。",
      short: "明天先发测试版，验证无误后默认开启。",
    },
  ];
  let polishIdx = 0;
  let polishTone = "tech";
  let polishSavedRaw = null;
  const polishEditor = document.getElementById("polish-editor");
  const polishStatus = document.getElementById("polish-status");
  const polishUndo = document.getElementById("polish-undo");

  function loadPolishSample(idx) {
    polishIdx = idx % POLISH_SAMPLES.length;
    polishSavedRaw = null;
    polishUndo.hidden = true;
    polishEditor.classList.remove("is-polished");
    polishEditor.value = POLISH_SAMPLES[polishIdx].raw;
    polishStatus.textContent = "选中句子或直接点击右侧按钮体验原地写回";
  }
  loadPolishSample(0);

  segmented("polish-tones", btn => { polishTone = btn.dataset.polish; });
  document.getElementById("polish-next-sample").addEventListener("click", () => loadPolishSample(polishIdx + 1));

  function runPolishInPlace() {
    const current = polishEditor.value.trim();
    if (!current) return;
    if (polishSavedRaw === null) polishSavedRaw = polishEditor.value;
    const sample = POLISH_SAMPLES[polishIdx];
    const isKnown = current === sample.raw || Object.values(sample).includes(current);
    const polished = isKnown
      ? sample[polishTone]
      : (polishTone === "short" ? current.replace(/\s+/g, " ") : current + (isMostlyChinese(current) ? "（已完成语序与措辞润色）" : " (refined for clarity and natural flow)"));
    polishEditor.value = polished;
    polishEditor.classList.add("is-polished");
    polishUndo.hidden = false;
    const toneName = { tech: "清晰技术", polite: "礼貌邮件", short: "简明直接" }[polishTone];
    polishStatus.textContent = `已按「${toneName}」原地写回，可随时还原`;
  }
  document.getElementById("polish-run").addEventListener("click", runPolishInPlace);
  polishUndo.addEventListener("click", () => {
    if (polishSavedRaw !== null) {
      polishEditor.value = polishSavedRaw;
      polishSavedRaw = null;
    }
    polishUndo.hidden = true;
    polishEditor.classList.remove("is-polished");
    polishStatus.textContent = "已还原为润色前原文";
  });
  polishEditor.addEventListener("keydown", event => {
    if (event.altKey && event.key.toLowerCase() === "f") {
      event.preventDefault();
      runPolishInPlace();
    }
  });

  // Layer / Webpage translation preview
  const LAYER_PARAS = [
    {
      en: "RiboTran translates right where your eyes already are, without pulling you into a separate browser tab.",
      zh: "RiboTran 直接在你视线停留的原处给出译文，不必切到另一个网页标签页。",
    },
    {
      en: "Press Option + D to translate only the paragraph under your pointer, or Shift + Option + D for the entire window.",
      zh: "按 Option + D 只翻译指针下的这一段；按 Shift + Option + D 则一次性翻译整个窗口。",
    },
    {
      en: "In Chrome and Edge, the companion extension reuses your local Open Service on port 60828 for bilingual page annotations.",
      zh: "在 Chrome 和 Edge 中，配套扩展通过本机 60828 端口复用开放服务，提供干净的网页双语对照。",
    },
  ];
  const layerArticle = document.getElementById("layer-article");
  const layerProgress = document.getElementById("layer-progress");
  const layerStates = ["bilingual", "bilingual", "bilingual"];

  function updateLayerProgress() {
    const done = layerStates.filter(s => s !== "original").length;
    layerProgress.textContent = done === 0 ? "原文视图" : `已译 ${done} / ${layerStates.length} 段`;
  }

  function renderLayerArticle() {
    const nodes = LAYER_PARAS.map((item, idx) => {
      const box = document.createElement("div");
      box.className = "layer-para";
      box.dataset.state = layerStates[idx];
      box.tabIndex = 0;
      box.setAttribute("role", "button");
      box.setAttribute("aria-label", `切换第 ${idx + 1} 段原处翻译状态`);
      const orig = document.createElement("div");
      orig.className = "layer-orig";
      orig.textContent = item.en;
      const zh = document.createElement("div");
      zh.className = "layer-zh";
      zh.textContent = item.zh;
      const toggle = () => {
        const order = ["original", "bilingual", "translated"];
        layerStates[idx] = order[(order.indexOf(layerStates[idx]) + 1) % order.length];
        box.dataset.state = layerStates[idx];
        updateLayerProgress();
      };
      box.addEventListener("click", toggle);
      box.addEventListener("keydown", e => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          toggle();
        }
      });
      box.append(orig, zh);
      return box;
    });
    layerArticle.replaceChildren(...nodes);
    updateLayerProgress();
  }
  renderLayerArticle();

  const layerModeBtns = segmented("layer-mode", btn => {
    const mode = btn.dataset.layer;
    for (let i = 0; i < layerStates.length; i++) layerStates[i] = mode;
    renderLayerArticle();
  });

  /* ------------------------------------------------------------------------
     Mode 4: Document Translation Reader (3 layouts + local file upload)
     ------------------------------------------------------------------------ */
  const DOCS = {
    release: {
      name: "RiboTran-0.1.0-发行说明.md",
      rows: [
        {
          heading: true,
          src: "RiboTran — Local-First Reading & Writing",
          tgt: "RiboTran · 本地优先的阅读与写作助手",
        },
        {
          src: "Built for macOS and Windows with native Liquid Glass surfaces, RiboTran keeps translation, explanation, and reply drafting within a single shortcut.",
          tgt: "专为 macOS 与 Windows 打造的原生 Liquid Glass 界面，让划词翻译、语境解读与起草回复都在一次快捷键内完成。",
        },
        {
          src: "Offline dictionary lookup via ECDICT, on-device Apple Intelligence, and local Ollama models let sensitive documents stay entirely on your computer.",
          tgt: "内置 ECDICT 离线词典，并支持 Apple Intelligence 与本机 Ollama 模型，敏感文档全程留在你的电脑本地。",
        },
        {
          src: "Open Service exposes 16 read-only MCP tools and a hardened local HTTP API with optional LAN mode, keychain tokens, and explicit origin allowlists.",
          tgt: "开放服务提供 16 个只读 MCP 工具与经过加固的本地 HTTP 接口，可选局域网模式、钥匙串令牌与显式来源白名单。",
        },
      ],
    },
    paper: {
      name: "端侧翻译论文摘要.txt",
      rows: [
        {
          heading: true,
          src: "Low-Latency On-Device Neural Translation for Desktop Workflows",
          tgt: "面向桌面工作流的低延迟端侧神经机器翻译",
        },
        {
          src: "We study interactive translation latency in everyday reading tasks and find that responses arriving under 400 ms preserve comprehension flow.",
          tgt: "我们研究了日常阅读中的交互式翻译延迟，发现 400 毫秒内开始流式输出时，读者的理解连贯性几乎不受打断。",
        },
        {
          src: "By pairing compact 1.7B quantized local models with deterministic dictionary fast paths, single-word queries complete in under 2 ms.",
          tgt: "将 1.7B 量化端侧模型与确定性词典快路径结合后，单词查询可在 2 毫秒内直接返回。",
        },
        {
          src: "Users report higher trust when network boundaries and secret storage remain explicit and inspectable.",
          tgt: "当网络边界与密钥存放位置保持清晰可核查时，用户对工具的信任度显著提升。",
        },
      ],
    },
    spec: {
      name: "开放接口规范.md",
      rows: [
        {
          heading: true,
          src: "Open Service HTTP & MCP Contract",
          tgt: "开放服务 HTTP 与 MCP 契约规范",
        },
        {
          src: "The local server binds to 127.0.0.1:60828 by default and rejects cross-origin browser requests unless the exact origin appears in server_allowed_origins.",
          tgt: "本地服务默认仅监听 127.0.0.1:60828；除非精确来源已加入允许列表，否则拒绝普通网页的跨域调用。",
        },
        {
          src: "Enabling LAN mode requires a generated bearer token stored in the OS keychain and verified in constant time on every protected route.",
          tgt: "启用局域网模式时强制要求生成保存在系统钥匙串中的访问令牌，并在受保护路由上采用恒定时间校验。",
        },
        {
          src: "Every request body is streamed with a 64 KiB cap and a 30-second deadline to protect desktop responsiveness.",
          tgt: "所有请求体均按 64 KiB 上限流式读取并受 30 秒超时约束，保障桌面端始终流畅响应。",
        },
      ],
    },
  };

  let currentDoc = DOCS.release;
  const docSelect = document.getElementById("doc-select");
  const docReader = document.getElementById("doc-reader");
  const docProgress = document.getElementById("doc-progress");

  function renderDocument(doc) {
    currentDoc = doc;
    docProgress.textContent = `${doc.rows.length} / ${doc.rows.length} 段已完成`;
    const nodes = doc.rows.map(row => {
      const wrap = document.createElement("div");
      wrap.className = "doc-row";
      const src = document.createElement(row.heading ? "h3" : "p");
      src.className = row.heading ? "doc-heading doc-src" : "doc-src";
      src.textContent = row.src;
      const tgt = document.createElement(row.heading ? "h3" : "p");
      tgt.className = row.heading ? "doc-heading doc-tgt" : "doc-tgt";
      tgt.textContent = row.tgt;
      wrap.append(src, tgt);
      return wrap;
    });
    docReader.replaceChildren(...nodes);
  }
  renderDocument(DOCS.release);

  docSelect.addEventListener("change", () => {
    const key = docSelect.value;
    if (DOCS[key]) renderDocument(DOCS[key]);
  });

  segmented("doc-layouts", btn => {
    docReader.dataset.layout = btn.dataset.docLayout;
  });

  document.getElementById("doc-upload").addEventListener("change", event => {
    const file = event.target.files?.[0];
    if (!file) return;
    if (file.size > 100 * 1024) {
      docProgress.textContent = "演示模式请上传 100 KB 以内的 .md / .txt 文件";
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const raw = String(reader.result || "");
      const blocks = raw
        .split(/\r?\n\s*\r?\n/)
        .map(s => s.trim())
        .filter(Boolean)
        .slice(0, 24);
      if (!blocks.length) return;
      const rows = blocks.map(block => {
        const heading = block.startsWith("#");
        const clean = block.replace(/^#+\s*/, "");
        return { heading, src: clean, tgt: demoTranslate(clean, "zh-CN", "local") };
      });
      renderDocument({ name: file.name, rows });
      docProgress.textContent = `已导入「${file.name}」 · ${rows.length} / ${rows.length} 段`;
    };
    reader.readAsText(file, "utf-8");
    event.target.value = "";
  });

  document.getElementById("doc-export").addEventListener("click", () => {
    const layout = docReader.dataset.layout;
    const content = currentDoc.rows.map(row => {
      const prefix = row.heading ? "# " : "";
      if (layout === "translation") return prefix + row.tgt;
      return `${prefix}${row.src}\n\n${prefix}${row.tgt}`;
    }).join("\n\n");
    const blob = new Blob([content + "\n"], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = currentDoc.name.replace(/\.[^.]+$/, "") + "-ribotran.md";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  });

  /* ------------------------------------------------------------------------
     Mode 5: Open Service, MCP & 16-Tool API Console
     ------------------------------------------------------------------------ */
  const apiToolsEl = document.getElementById("api-tools");
  const apiChoice = document.getElementById("api-tool-choice");
  const apiPathEl = document.getElementById("api-path");
  const apiReqBody = document.getElementById("api-req-body");
  const apiResBody = document.getElementById("api-res-body");
  const apiMedia = document.getElementById("api-media");
  const apiLatency = document.getElementById("api-latency");
  const apiTip = document.getElementById("api-tip");
  const apiSend = document.getElementById("api-send");
  const localConnectBox = document.getElementById("local-connect");
  const localPort = document.getElementById("local-port");
  const localToken = document.getElementById("local-token");
  const localHint = document.getElementById("local-hint");
  const testConnection = document.getElementById("local-probe");
  const consoleLink = document.getElementById("open-console");
  const localOrigin = /^https?:$/.test(location.protocol) ? location.origin : "";
  // Static examples make the public site useful offline. After connecting, prefer
  // the running app's own examples. Keep the public demo strictly read-only.
  const offline = [
    ["lookup", "查词", { text: "apple", service: "ecdict" }, ({ text }) => {
      const word = text.trim().toLowerCase();
      const entry = word === "apple" ? { ipa: "/ˈæpl/", zh: "苹果", pos: "n." } : MINI_DICT[word];
      return { word, service: "ecdict", text: entry ? `${entry.ipa} ${entry.pos} ${entry.zh}` : "请连接本机查询完整词典。",
        definitions: entry ? [{ part: entry.pos, meanings: [entry.zh] }] : [],
        pronunciations: entry ? [{ region: "US", symbol: entry.ipa }] : [], associations: [], sentences: [] };
    }],
    ["detect", "语言识别", { text: "See you tomorrow." }, ({ text }) => isMostlyChinese(text)
      ? { code: "zh", language: "简体中文", target: "English" }
      : { code: "en", language: "English", target: "简体中文" }],
    ["translate", "翻译", { text: "Can you join us on Friday?", to: "zh", service: "qwen3" },
      req => demoTranslate(req.text, "zh-CN", "local")],
    ["page_translate", "批量翻译", { texts: ["Friday lunch", "Can you join us on Friday?"], to: "zh", service: "qwen3" },
      req => req.texts.map(text => demoTranslate(text, "zh-CN", "local"))],
    ["compare", "对照翻译", { text: "Can you join us on Friday?", to: "zh", services: ["qwen3", "qwen3-small"] },
      req => ({ results: req.services.map(service => ({ service, text: demoTranslate(req.text, "zh-CN", "local") })) })],
    ["action", "写作动作", { text: "I has two apples.", action: "proofread", service: "qwen3" },
      req => ({ text: req.text === "I has two apples." ? "I have two apples." : req.text, action: req.action, service: req.service })],
    ["explain", "语境解读", { text: "Let's circle back tomorrow.", selection: "circle back", service: "qwen3" },
      req => ({ phrase: req.selection, text: req.selection === "circle back" ? "回头再讨论" : demoExplain(req.text)[0].note,
        translation: null, service: req.service })],
    ["rewrite", "改写", { text: "Can you join us on Friday?", style: "formal", service: "qwen3" },
      req => ({ text: demoRewrite(req.text, req.style === "brief" ? "concise" : req.style, req.instruction), service: req.service })],
    ["reply", "回复草稿", { text: "details", to: "en" },
      req => ({ text: demoReply("", req.text, ""), service: "preset" })],
    ["ocr_recognize", "图片识别", { service: "system", image_base64: apiToolsEl.dataset.ocr }, () => "Hello world\n你好世界"],
    ["ocr_translate", "图片翻译", { service: "system", translate_service: "qwen3", to: "zh", image_base64: apiToolsEl.dataset.ocr }, () => "你好，世界。\n你好世界"],
    ["qr", "二维码", { image_base64: apiToolsEl.dataset.qr }, () => "RiboTran"],
    ["document_translate", "文档与字幕", { format: "md", content: "# Hello\n\nGood morning.", to: "zh", service: "qwen3" },
      req => ({ content: "# 你好\n\n早上好。", format: req.format, encoding: "utf8", to: req.to, segments: 2, service: req.service })],
    ["tts", "朗读音频", { text: "你好，世界。", lang: "zh", service: "system" }, null, "audio"],
    ["card", "双语分享卡", { text: "Good morning.", result: "早上好。" }, null, "image/png"],
    ["services", "服务清单", { check: true }, () => ({ api_version: 1, local_only: true, can_collect: false,
      translate: [{ id: "ecdict", local: true }], ocr: [{ id: "system", local: true }], tts: [{ id: "system", local: true }],
      writing: [], actions: [], dictionaries: ["ecdict"], document_formats: ["md", "txt", "srt", "vtt", "docx", "epub", "pdf"],
      endpoints: tools.map(({ path, label }) => ({ path, label })) })]
  ];
  const tools = offline.map(([id, label, args, mock, response = "json"]) => ({
    id, path: "/" + id, label, example: { ...args, local_only: true }, mock, response
  }));
  let active = tools[0];
  let real = false;
  let probing, running, mediaUrl;
  const drafts = new Map();

  function ready() {
    apiSend.disabled = real && !LIVE.session;
    apiSend.textContent = running ? "停止等待" : real ? "发送到本机" : "运行演示";
    panelLive.hidden = !LIVE.session;
    apiTip.textContent = real
      ? "此页仅调用本机服务。需要其他引擎、文件上传或更多代码示例，请打开本机试用台。"
      : "网页演示展示示例响应。复制的 curl 命令可在本机终端运行。";
    if (real && localToken.value.trim()) apiTip.textContent += " 命令从 RIBOTRAN_TOKEN 读取令牌。";
  }

  function clearResponse() {
    running?.abort();
    running = null;
    if (mediaUrl) URL.revokeObjectURL(mediaUrl);
    mediaUrl = null;
    apiMedia.replaceChildren();
    apiMedia.hidden = true;
    apiResBody.hidden = false;
    apiResBody.textContent = real && !LIVE.session ? "请先测试连接。" : "运行后可在这里查看结果。";
    apiLatency.textContent = "待运行";
    ready();
  }

  function showMedia(blob) {
    const name = RiboService.filename(blob.type);
    const preview = document.createElement(blob.type.startsWith("audio/") ? "audio" : "img");
    if (preview.tagName === "AUDIO") preview.controls = true;
    else preview.alt = "RiboTran 双语分享卡";
    preview.src = mediaUrl = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = mediaUrl;
    link.download = name;
    link.textContent = `下载 ${name} · ${(blob.size / 1024).toFixed(1)} KB`;
    apiMedia.replaceChildren(preview, link);
    apiResBody.hidden = true;
    apiMedia.hidden = false;
  }

  function payload() {
    let args;
    try { args = JSON.parse(apiReqBody.value); }
    catch { throw new Error("请检查 JSON 的双引号、逗号和括号，或点击「恢复示例」。"); }
    if (!args || typeof args !== "object" || Array.isArray(args)) throw new Error("请求体需要是 JSON 对象。");
    if (args.local_only !== true) throw new Error("请保留 local_only 为 true。切换到本机试用台可使用其他服务。");
    if (Object.hasOwn(args, "screenshot")) throw new Error("图片请求请使用 image_base64。");
    return args;
  }

  async function runApiRequest() {
    if (running) {
      clearResponse();
      apiLatency.textContent = "已停止等待";
      return;
    }
    clearResponse();
    const task = running = new AbortController();
    const start = performance.now();
    try {
      const body = payload();
      if (!real) {
        apiLatency.textContent = "网页演示 · 示例响应";
        apiResBody.textContent = active.mock
          ? JSON.stringify({ code: 200, data: active.mock(body) }, null, 2)
          : (active.response === "audio" ? "音频文件 · audio/wav" : "分享卡 · image/png") + "\n连接本机后可直接预览和下载。";
        return;
      }
      if (!LIVE.session) throw new Error("请先测试连接。");
      ready();
      apiLatency.textContent = "本机处理中…";
      apiResBody.textContent = RiboService.pendingMessage(active.path, body);
      const { status, json, blob } = await RiboService.request(
        { ...LIVE.session, signal: task.signal }, "/v1" + active.path, body);
      if (task.signal.aborted) return;
      apiLatency.textContent = `HTTP ${status} · ${Math.round(performance.now() - start)} ms`;
      if (json?.data?.results?.some(entry => entry.error)) apiLatency.textContent += " · 含失败项";
      if (blob) showMedia(blob);
      else apiResBody.textContent = JSON.stringify(json, null, 2);
    } catch (error) {
      if (task.signal.aborted) return;
      if (real && [0, 401, 403].includes(error.status)) disconnect();
      apiLatency.textContent = error.status ? `HTTP ${error.status} · 调用失败` : "请求失败";
      apiResBody.textContent = error instanceof TypeError ? "请核对请求字段和值的类型。" : error.message;
    } finally {
      if (task === running) { running = null; ready(); }
    }
  }

  function selectTool(tool, reset = false) {
    clearResponse();
    active = tool;
    apiPathEl.textContent = "/v1" + tool.path;
    if (reset) drafts.delete(tool.id);
    const live = LIVE.session?.catalog.endpoints.find(item => item.path === tool.path);
    const example = live?.example ? RiboService.localExample(live, LIVE.session.catalog) : tool.example;
    apiChoice.value = tool.id;
    if (testedPort) consoleLink.href = testedPort + "/console#" + tool.id;
    apiReqBody.value = drafts.get(tool.id) ?? JSON.stringify(example, null, 2);
    apiReqBody.scrollTop = 0;
    apiToolsEl.querySelectorAll("button").forEach(button =>
      button.setAttribute("aria-pressed", String(button.dataset.tool === tool.id)));
    if (!real && !drafts.has(tool.id)) runApiRequest();
  }

  apiChoice.replaceChildren(...tools.map(tool => new Option(tool.label + " · " + tool.id, tool.id)));
  apiChoice.addEventListener("change", () => selectTool(tools.find(tool => tool.id === apiChoice.value)));
  apiToolsEl.replaceChildren(...tools.map(tool => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "tool-btn";
    button.dataset.tool = tool.id;
    button.title = "POST /v1" + tool.path;
    const label = document.createElement("strong");
    label.textContent = tool.label;
    const route = document.createElement("span");
    route.textContent = tool.id;
    button.append(label, route);
    button.addEventListener("click", () => {
      if (tool !== active) selectTool(tool);
    });
    return button;
  }));

  function disconnect() {
    probing?.abort();
    probing = null;
    LIVE.panelRequest?.abort();
    LIVE.session = null;
    testedPort = "";
    consoleLink.hidden = true;
    testConnection.textContent = "测试连接";
    testConnection.disabled = !localOrigin;
    localHint.textContent = real && localOrigin ? "先测试连接，再选择工具。令牌仅用于本次连接。" : "";
    setLabStatus("demo", real ? "等待连接本机" : "内置示例");
    clearResponse();
  }

  let testedPort = "";
  const copyOrigin = document.getElementById("copy-origin");
  copyOrigin.hidden = !localOrigin;
  document.getElementById("local-guide").textContent = localOrigin
    ? `在「开放服务 → 连接与安全 → 网页来源」添加 ${localOrigin} 并保存。`
    : "当前页面以文件方式打开。请从桌面端的「开放服务」直接打开试用台。";
  segmented("api-conn-mode", button => {
    const next = button.dataset.conn === "local";
    if (next === real) return;
    real = next;
    localConnectBox.hidden = !real;
    localToken.value = "";
    drafts.clear();
    disconnect();
    selectTool(active);
  });
  localPort.addEventListener("input", () => {
    localToken.value = "";
    disconnect();
  });
  localToken.addEventListener("input", disconnect);

  testConnection.addEventListener("click", async () => {
    if (LIVE.session) {
      localToken.value = "";
      drafts.clear();
      disconnect();
      selectTool(active);
      return;
    }
    const task = probing = new AbortController();
    testConnection.disabled = true;
    localHint.textContent = "正在确认本机服务…";
    try {
      const base = RiboService.address(localPort.value);
      // A missing origin allowlist entry still permits the public identity probe.
      const identity = await RiboService.request({ base, signal: task.signal }, "/");
      if (task.signal.aborted) return;
      if (identity.json?.data !== "RiboTran") throw new Error("此端口没有运行 RiboTran，请核对端口。");
      testedPort = base;
      consoleLink.href = base + "/console#" + active.id;
      consoleLink.hidden = false;
      const session = { base, token: localToken.value.trim() };
      const { json } = await RiboService.request({ ...session, signal: task.signal }, "/v1/services", { local_only: true });
      if (task.signal.aborted) return;
      const catalog = json?.data;
      if (!Array.isArray(catalog?.endpoints) || !Array.isArray(catalog.translate)
          || !tools.every(tool => catalog.endpoints.some(entry => entry.path === tool.path))) {
        throw new Error("请将 RiboTran 更新到支持开放服务清单的版本。");
      }
      LIVE.session = { ...session, catalog };
      testConnection.textContent = "断开连接";
      localHint.textContent = "连接成功。可在此发送请求，或在划词浮窗点击「使用本机翻译」。";
      setLabStatus("local", `已连接本机 · ${base}`);
      selectTool(active);
    } catch (error) {
      if (task.signal.aborted) return;
      localHint.textContent = error.status === 401 ? "请核对访问令牌后重试。"
        : testedPort && error.status === 0 ? "已找到 RiboTran。请核对网页来源和浏览器的本地网络权限，或直接打开试用台。"
        : error.message;
    } finally {
      if (task === probing) { probing = null; testConnection.disabled = false; }
    }
  });
  window.addEventListener("pagehide", () => {
    localToken.value = "";
    drafts.clear();
    disconnect();
    selectTool(active);
  });
  apiReqBody.addEventListener("input", () => {
    drafts.set(active.id, apiReqBody.value);
    clearResponse();
  });
  apiReqBody.addEventListener("keydown", event => {
    if (!event.isComposing && (event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      apiSend.click();
    }
  });
  apiSend.addEventListener("click", runApiRequest);
  document.getElementById("api-reset").addEventListener("click", () => selectTool(active, true));

  document.getElementById("agent-copy").addEventListener("click", async event => {
    const hint = document.getElementById("agent-hint");
    const button = event.currentTarget;
    try {
      const base = RiboService.address(real ? localPort.value : "60828");
      const prompt = RiboService.agentPrompt(base, real && Boolean(localToken.value.trim()));
      if (!await copyText(prompt)) throw new Error("复制失败，请检查剪贴板权限。");
      flashButton(button, "已复制");
      hint.textContent = "粘贴到本机 Agent 对话即可。若已关闭 HTTP 服务，请从桌面端菜单选择「复制给 Agent」。";
    } catch (error) {
      hint.textContent = error.message;
    }
  });

  async function copySnippet(button, text, label) {
    if (await copyText(text)) flashButton(button, label);
    else apiLatency.textContent = "复制失败，请检查剪贴板权限。";
  }
  copyOrigin.addEventListener("click", () => copySnippet(copyOrigin, localOrigin, "已复制"));
  document.getElementById("api-copy-curl").addEventListener("click", event => {
    try {
      const command = RiboService.snippet("curl", { base: RiboService.address(real ? localPort.value : "60828"),
        auth: real && !!localToken.value.trim(), path: "/v1" + active.path, response: active.response }, payload());
      copySnippet(event.currentTarget, command, "已复制");
    } catch (error) {
      clearResponse();
      apiLatency.textContent = "请检查请求";
      apiResBody.textContent = error.message;
    }
  });
  const command = desktop === "win" ? "ribotran.exe" : "/Applications/RiboTran.app/Contents/MacOS/ribotran";
  document.getElementById("mcp-tip").textContent = (desktop === "win"
    ? "Windows 示例要求 ribotran.exe 位于 PATH 中。" : "macOS 示例使用「应用程序」中的 RiboTran。")
    + "在桌面端「接入与权限 → 更多接入方式」复制配置可自动填入实际路径。";
  document.getElementById("copy-mcp-json").addEventListener("click", event => {
    const mcp = JSON.stringify({ mcpServers: { ribotran: { command, args: ["mcp"] } } }, null, 2);
    copySnippet(event.currentTarget, mcp, "已复制 MCP");
  });
  document.getElementById("copy-codex-cmd").addEventListener("click", event => {
    copySnippet(event.currentTarget, `codex mcp add ribotran -- ${command} mcp`, "已复制命令");
  });
  selectTool(active);

  // Repeated clicks on the current fragment do not dispatch hashchange.
  function showLinkedPane(hash) {
    if (hash === "#agent-example") activateLabPane("api");
    if (hash === "#playground") activateLabPane("panel");
  }
  for (const link of document.querySelectorAll('a[href="#agent-example"],a[href="#playground"]')) {
    link.addEventListener("click", event => {
      if (!event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) showLinkedPane(link.hash);
    });
  }
  window.addEventListener("hashchange", () => showLinkedPane(location.hash));
  showLinkedPane(location.hash);

  /* ------------------------------------------------------------------------
     Shortcut rows -> Jump straight into the corresponding live playground demo
     ------------------------------------------------------------------------ */
  document.querySelectorAll(".keys div[data-try]").forEach(row => {
    row.tabIndex = 0;
    row.setAttribute("role", "button");
    const trigger = () => {
      const target = row.dataset.try;
      document.getElementById("playground").scrollIntoView({ behavior: reducedMotion.matches ? "auto" : "smooth" });
      if (target === "panel") {
        activateLabPane("panel");
        runPanelTranslate(panelState.source);
      } else if (target === "ocr") {
        activateLabPane("ocr");
        document.getElementById("ocr-quick").click();
      } else if (target === "polish") {
        activateLabPane("inplace");
        runPolishInPlace();
      } else if (target === "layer") {
        activateLabPane("inplace");
        layerStates[0] = layerStates[0] === "original" ? "bilingual" : "translated";
        renderLayerArticle();
      } else if (target === "layer-all") {
        activateLabPane("inplace");
        const bilingualBtn = layerModeBtns.find(b => b.dataset.layer === "bilingual");
        if (bilingualBtn) bilingualBtn.click();
      }
    };
    row.addEventListener("click", trigger);
    row.addEventListener("keydown", e => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        trigger();
      }
    });
  });

  /* ------------------------------------------------------------------------
     Keyboard shortcuts inside the page (Esc closes menus/drawers)
     ------------------------------------------------------------------------ */
  document.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      selectionBar.hidden = true;
      if (!panelMore.hidden) {
        panelMore.hidden = true;
        actMore.setAttribute("aria-expanded", "false");
      }
      closeDrawers(null);
    }
    if (event.altKey && !event.ctrlKey && !event.metaKey) {
      const map = { "1": "panel", "2": "ocr", "3": "inplace", "4": "document", "5": "api" };
      if (Object.hasOwn(map, event.key) && document.getElementById("playground").contains(document.activeElement)) {
        event.preventDefault();
        activateLabPane(map[event.key]);
      }
    }
  });
}
