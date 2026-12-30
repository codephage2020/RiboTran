"use strict";

// Static examples are an exact lookup. A partial selection or a custom message
// must never become an invented translation, reply or API result.
const READING_SCENES = {
  email: {
    title: "Friday lunch", meta: "Maya · 邀请邮件",
    lines: [
      {
        source: "Can you join us on Friday?",
        translations: {
          "zh-CN": "周五能和我们一起吗？", "zh-TW": "週五能和我們一起嗎？",
          ja: "金曜日にご一緒できますか？", ko: "금요일에 같이 하실 수 있나요?",
        },
        explain: [
          ["join us", "这里是邀请你一起吃午饭。结合邮件主题，也可以译成「周五一起吃个饭吗？」"],
          ["on Friday", "说到具体的星期几，英语常用介词 on。"],
        ],
        rewrites: { concise: "周五一起吗？", formal: "请问您周五方便一同用餐吗？", casual: "周五一块儿吃个饭吗？" },
      },
      {
        source: "We’re meeting at noon near the south gate.",
        translations: {
          "zh-CN": "我们中午十二点在南门附近碰头。", "zh-TW": "我們中午十二點在南門附近碰面。",
          ja: "正午に南門の近くで待ち合わせます。", ko: "정오에 남문 근처에서 만나기로 했습니다.",
        },
        explain: [
          ["We’re meeting", "现在进行时也能表示已经约好的见面安排。"],
          ["at noon", "指中午十二点。钟点前常用介词 at。"],
        ],
        rewrites: { concise: "正午，南门附近见。", formal: "我们定于中午十二时在南门附近会合。", casual: "中午十二点南门那儿见。" },
      },
    ],
    replies: {
      accept: "Friday at noon works for me. See you then!",
      details: "Could you share a few more details?",
      later: "Let me check my schedule and get back to you.",
      decline: "Thanks for inviting me. I’m afraid I can’t make it this time.",
    },
  },
  release: {
    title: "Developer notes", meta: "技术文档节选",
    lines: [
      {
        source: "A size limit keeps malformed data from exhausting memory.",
        translations: {
          "zh-CN": "限制数据大小可以避免异常数据耗尽内存。", "zh-TW": "限制資料大小能避免異常資料耗盡記憶體。",
          ja: "サイズ制限により、不正なデータがメモリを使い切るのを防ぎます。", ko: "크기를 제한하면 잘못된 데이터로 인한 메모리 고갈을 방지할 수 있습니다.",
        },
        explain: [["keep … from", "表示阻止某件事发生，from 后接动词的 -ing 形式。"], ["exhausting memory", "指程序消耗完可用的内存。"]],
        rewrites: { concise: "限制大小，避免异常数据耗尽内存。", formal: "限制数据大小可防止异常数据耗尽内存。", casual: "给数据设个大小上限，就能防止异常数据占满内存。" },
      },
      {
        source: "Store credentials in the system keychain.",
        translations: {
          "zh-CN": "把访问凭据保存在系统钥匙串中。", "zh-TW": "將存取憑證儲存在系統鑰匙圈。",
          ja: "認証情報はシステムのキーチェーンに保存してください。", ko: "인증 정보는 시스템 키체인에 저장하세요.",
        },
        explain: [["credentials", "用于验证身份的信息，如密钥或令牌。"], ["keychain", "这里指操作系统用来保管凭据的钥匙串。"]],
        rewrites: { concise: "凭据存入系统钥匙串。", formal: "请将访问凭据保存至系统钥匙串。", casual: "把凭据放进系统钥匙串吧。" },
      },
    ],
  },
  essay: {
    title: "On quiet software", meta: "阅读笔记",
    lines: [
      {
        source: "Good tools recede into the margin until the exact second you hesitate over a phrase.",
        translations: {
          "zh-CN": "好工具会安静地退到页边，直到你在某个短语前停顿的那一刻才出现。",
          "zh-TW": "好工具會安靜地退到頁邊，直到你在某個片語前停頓的那一刻才出現。",
          ja: "優れた道具は普段は余白に退き、言葉に迷った瞬間にだけそっと現れます。",
          ko: "좋은 도구는 평소 여백에 물러나 있다가, 표현 앞에서 멈칫하는 순간에만 나타납니다.",
        },
        explain: [["recede into the margin", "把工具放在页边的画面，用来比喻工具平时很少占用读者的注意力。"], ["hesitate over a phrase", "读到某个短语，拿不准它的意思，于是停了下来。"]],
        rewrites: { concise: "好工具隐于页边，只在你读到难处时出现。", formal: "好的工具平时隐于页边，在读者因某个短语而迟疑时出现。", casual: "好工具平时待在一旁，等你读到哪儿卡住了，它就出现了。" },
      },
    ],
    words: ["margin", "hesitate", "phrase"],
  },
};

const GLOSSARY = {
  friday: "n. 星期五", lunch: "n. 午餐", noon: "n. 正午，中午十二点", join: "v. 加入，一起参加",
  meeting: "n. 会议，也可作动词 meet 的现在分词", gate: "n. 大门", keychain: "n. 钥匙串",
  credentials: "n. 凭据", memory: "n. 内存", malformed: "adj. 格式有误的",
  margin: "n. 页边空白", hesitate: "v. 犹豫，迟疑", phrase: "n. 短语",
};

function readingExample(scene, source) {
  const line = scene.lines.find(item => item.source === source);
  if (line) return line;
  const word = source.toLowerCase().replace(/[.,?!]$/, "");
  if (Object.hasOwn(GLOSSARY, word)) return { source: word, definition: GLOSSARY[word] };
}

function replyExample(scene, source, intent) {
  if (scene.replies && Object.hasOwn(scene.replies, intent) && scene.lines.some(line => line.source === source)) {
    return scene.replies[intent];
  }
}

function localTranslator(catalog) {
  const translators = catalog.translate.filter(item => item?.local === true && typeof item.id === "string"
    && !item.id.endsWith("dict") && item.ready === true);
  return translators.find(item => item.default) ?? translators.find(item => item.id === "qwen3");
}

// Match the desktop examples. The static service list is a labeled excerpt.
// Edited requests are handled exclusively by the connected service.
function apiExamples({ ocr, qr }) {
  const tools = [
    ["lookup", "查词", { text: "apple", service: "ecdict" }, {
      word: "apple", service: "ecdict", text: "/'æpl/\nn. 苹果, 家伙\n[医] 苹果",
      definitions: [{ part: "", meanings: ["n. 苹果, 家伙"] }, { part: "", meanings: ["[医] 苹果"] }],
      pronunciations: [{ region: "", symbol: "/'æpl/" }],
      associations: [], sentences: [],
    }],
    ["detect", "语言识别", { text: "See you tomorrow." }, { code: "en", language: "English", target: "zh_cn" }],
    ["translate", "翻译", { text: "Good morning.", to: "zh", service: "qwen3" }, "早上好。"],
    ["page_translate", "批量翻译", { texts: ["Good morning.", "See you soon."], to: "zh", service: "qwen3" }, ["早上好。", "回头见。"]],
    ["compare", "对照翻译", { text: "Good morning.", to: "zh", services: ["qwen3", "qwen3-small"] },
      { results: [{ service: "qwen3", text: "早上好。" }, { service: "qwen3-small", text: "早安。" }] }],
    ["action", "写作动作", { text: "I has two apples.", action: "proofread", service: "qwen3" },
      { text: "I have two apples.", action: "proofread", service: "qwen3" }],
    ["explain", "语境解读", { text: "Let's circle back tomorrow.", selection: "circle back", service: "qwen3" },
      { phrase: "circle back", text: "回头再讨论", translation: null, service: "qwen3" }],
    ["rewrite", "改写", { text: "I just wanted to ask if you could send it today.", style: "brief", service: "qwen3" },
      { text: "Could you send it today?", service: "qwen3" }],
    ["reply", "回复草稿", { text: "details", to: "en" }, { text: "Could you share a few more details?", service: "preset" }],
    ["ocr_recognize", "图片识别", { service: "rapid", image_base64: ocr }, "Hello world\n你好世界"],
    ["ocr_translate", "图片翻译", { service: "rapid", translate_service: "qwen3", to: "zh", image_base64: ocr }, "你好，世界。\n你好世界"],
    ["qr", "二维码", { image_base64: qr }, "RiboTran"],
    ["document_translate", "文档与字幕", { format: "md", content: "# Hello\n\nGood morning.", to: "zh", service: "qwen3" },
      { content: "# 你好\n\n早上好。", format: "md", encoding: "utf8", to: "zh", segments: 2, service: "qwen3" }],
    ["tts", "朗读音频", { text: "你好，世界。", lang: "zh", service: "system" }, "音频文件 · audio/wav", "audio"],
    ["card", "双语分享卡", { text: "Good morning.", result: "早上好。" }, "分享卡 · image/png", "image/png"],
    ["services", "服务清单", { check: true }, { api_version: 1, local_only: true, can_collect: false,
      requires_remote: [], dictionaries: ["ecdict"], lookup_default: "ecdict",
      translate: [{ id: "ecdict", name: "离线英汉词典", local: true, default: false, lookup_default: true }],
      ocr: [{ id: "rapid", name: "Rapid OCR", local: true, default: true },
        { id: "system", name: "系统 OCR", local: true, default: false }],
      tts: [{ id: "system", name: "系统语音", local: true, default: true }],
      writing: [{ id: "qwen3", name: "Qwen3 1.7B", local: true, default: false, assistant_default: false }],
      actions: [{ id: "improve", name: "改进" }],
      document_formats: ["txt", "md", "markdown", "srt", "vtt", "docx", "epub", "pdf"] }],
  ].map(([id, label, args, data, response = "json"]) => ({
    id, path: "/" + id, label, example: { ...args, local_only: true }, data, response,
  }));
  tools.find(tool => tool.id === "services").data.endpoints = tools.map(({ path, response }) => ({
    path, response, methods: ["/services", "/translate"].includes(path) ? ["GET", "POST"] : ["POST"],
  }));
  return tools;
}

// The desktop saves a translated copy in the source format. The selected
// reading layout only changes what the reader displays.
function translatedDocument(filename, rows) {
  const markdown = filename.endsWith(".md");
  const paragraphs = rows.map(([, translation], index) =>
    (markdown && index === 0 ? "# " : "") + translation);
  return {
    name: filename.replace(/\.(md|txt)$/, ".zh_cn.$1"),
    type: markdown ? "text/markdown" : "text/plain",
    content: paragraphs.join("\n\n") + "\n",
  };
}

if (typeof module !== "undefined") module.exports = { READING_SCENES, readingExample, replyExample, localTranslator, apiExamples, translatedDocument };
if (typeof document !== "undefined") initializePage();

function initializePage() {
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
    for (const button of buttons) {
      button.addEventListener("click", event => {
        if (event.detail > 0) button.focus({ preventScroll: true });
        for (const other of buttons) other.setAttribute(attr, String(button === other));
        activate(button);
      });
      button.addEventListener("keydown", event => {
        const available = buttons.filter(item => !item.hidden && !item.disabled);
        const index = available.indexOf(button);
        const last = available.length - 1;
        const to = { ArrowLeft: index === 0 ? last : index - 1, ArrowRight: index === last ? 0 : index + 1, Home: 0, End: last };
        if (!Object.hasOwn(to, event.key)) return;
        event.preventDefault();
        const next = available[to[event.key]];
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
      link.focus({ preventScroll: true });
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

  async function copyText(text) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      const previousFocus = document.activeElement;
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "");
      area.style.cssText = "position:fixed;opacity:0;pointer-events:none";
      document.body.append(area);
      area.select();
      let ok = false;
      try { ok = document.execCommand("copy"); } catch {}
      area.remove();
      previousFocus?.focus({ preventScroll: true });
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
      if (label && btn.textContent === label) btn.textContent = orig;
      delete btn.dataset.origLabel;
    }, 1400));
  }

  document.getElementById("preview-start").hidden = !!document.querySelector(".packages a[download]");

  const feedback = document.getElementById("lab-feedback");
  function announce(message) {
    feedback.textContent = message;
    clearTimeout(announce.timer);
    announce.timer = setTimeout(() => { feedback.textContent = ""; }, 2400);
  }

  async function copyResult(button, text) {
    if (!text || !await copyText(text)) {
      announce("复制失败，请选中文字后手动复制。");
      return;
    }
    flashButton(button, button.classList.contains("mini-btn") ? "已复制" : "");
    announce("已复制");
  }

  const LIVE = { session: null, panelRequest: null };
  const localOrigin = /^https?:$/.test(location.protocol) ? location.origin : "";
  let real = false;

  const labStage = document.getElementById("lab-stage");
  const labStatus = document.getElementById("lab-status");
  const labStatusText = document.getElementById("lab-status-text");
  const labTitle = document.getElementById("lab-title");
  const labIntro = labTitle.nextElementSibling;
  const apiToolsEl = document.getElementById("api-tools");
  let currentPane = "panel";
  let currentScene = "email";

  function updateStatus() {
    const local = (currentPane === "api" && real) || (currentPane === "panel" && currentScene === "custom");
    labStatus.dataset.mode = local && LIVE.session ? "local" : "demo";
    labStatusText.textContent = local ? (LIVE.session ? "已连接本机" : "等待连接本机") : "内置示例";
  }

  const introductions = {
    panel: [labTitle.textContent, labIntro.textContent],
    ocr: ["读懂图片里的字", "点选一行，查看这部分的示例原文和译文。"],
    inplace: ["在原处改好一句话", "对照原文和改写，确认后再替换示例。"],
    document: ["对照原文读文档", "切换译文、双语和并排视图，保存示例文档。"],
    api: ["让 Agent 使用开放服务", "首次使用，在桌面端点「复制给 Agent」。从本页复制接入说明时，请在「设置 → 开放服务」开启 HTTP 服务。新配置默认关闭。"],
  };
  function updateIntro() {
    const [title, intro] = introductions[currentPane];
    labTitle.textContent = title;
    labIntro.textContent = intro;
    if (currentPane === "panel") {
      if (currentScene === "custom") {
        labTitle.textContent = "翻译自己的文字";
        labIntro.textContent = "核对原文和目标语言后，手动提交给本机 RiboTran。";
      } else if (currentScene !== "email") {
        labTitle.textContent = "读懂一句外语";
        labIntro.textContent = "点高亮词句查词、看译文或解读短语。";
      }
    }
    updateStatus();
  }
  const tabButtons = segmented("lab-tabs", button => {
    if (currentPane !== button.dataset.pane) feedback.textContent = "";
    currentPane = button.dataset.pane;
    for (const tab of tabButtons) {
      const selected = button === tab;
      tab.tabIndex = selected ? 0 : -1;
      document.getElementById(tab.getAttribute("aria-controls")).hidden = !selected;
    }
    selectionBar.hidden = true;
    stopSpeech();
    updateIntro();
  }, "aria-selected");

  function activateLabPane(key, focus = false) {
    const button = tabButtons.find(tab => tab.dataset.pane === key);
    button.click();
    if (focus) button.focus({ preventScroll: true });
  }

  // Selection and translation preview
  const readingMeta = document.getElementById("reading-meta");
  const readingBody = document.getElementById("reading-body");
  const readingCanvas = document.getElementById("reading-canvas");
  const customBox = document.getElementById("custom-box");
  const customInput = document.getElementById("custom-input");
  const customLang = document.getElementById("custom-lang");
  const customScene = document.querySelector('[data-scene="custom"]');
  const panelLive = document.getElementById("panel-live");
  const selectionBar = document.getElementById("selection-bar");
  const panelEngineBadge = document.getElementById("panel-engine-badge");
  const pineWait = document.getElementById("pine-wait");
  const panelOutput = document.getElementById("panel-output");
  const panelActions = document.getElementById("panel-actions");
  const panelLang = document.getElementById("panel-lang");
  const panelNote = document.getElementById("panel-note");
  const panelConnect = document.getElementById("panel-connect");
  const versionNav = document.getElementById("version-nav");
  const verLabel = document.getElementById("ver-label");
  const prev = document.getElementById("ver-prev");
  const next = document.getElementById("ver-next");
  const actSpeak = document.getElementById("act-speak");
  const drawerButtons = [...panelActions.querySelectorAll("[aria-controls]"), document.getElementById("act-card")];
  const panelState = { source: "", versions: [], index: -1, selectedBarText: "" };
  let speaking;

  function stopSpeech() {
    if (speaking) {
      speaking.setAttribute("aria-pressed", "false");
      speaking = null;
      window.speechSynthesis.cancel();
    }
  }

  function toggleSpeech(button, text, lang) {
    const wasSpeaking = speaking === button;
    stopSpeech();
    if (wasSpeaking) return;
    if (!("speechSynthesis" in window)) {
      announce("此浏览器暂时无法朗读。");
      return;
    }
    const utterance = new SpeechSynthesisUtterance(text);
    utterance.lang = lang;
    utterance.onend = utterance.onerror = event => {
      if (speaking !== button) return;
      speaking = null;
      button.setAttribute("aria-pressed", "false");
      if (event.type === "error") announce("朗读失败，请检查浏览器语音设置。");
    };
    speaking = button;
    button.setAttribute("aria-pressed", "true");
    window.speechSynthesis.speak(utterance);
  }

  function showDrawer(active) {
    for (const button of drawerButtons) {
      const open = button === active || (active?.id === "act-card" && button.id === "act-more");
      document.getElementById(button.getAttribute("aria-controls")).hidden = !open;
      button.setAttribute("aria-expanded", String(open));
    }
    if (active?.id === "act-explain") {
      const line = readingExample(READING_SCENES[currentScene], panelState.source);
      document.getElementById("explain-body").replaceChildren(...line.explain.map(([term, note]) => {
        const row = document.createElement("div");
        row.className = "explain-item";
        const phrase = document.createElement("strong");
        phrase.lang = "en";
        phrase.textContent = term;
        const meaning = document.createElement("p");
        meaning.textContent = note;
        row.append(phrase, meaning);
        return row;
      }));
    }
    if (active?.id === "act-card") renderShareCard();
  }

  for (const button of drawerButtons) {
    button.addEventListener("click", () => {
      // Safari leaves focus outside the panel after mouse activation.
      button.focus({ preventScroll: true });
      const open = button.getAttribute("aria-expanded") === "true";
      showDrawer(open ? (button.id === "act-card" ? document.getElementById("act-more") : null) : button);
    });
  }

  function resetPanel(source, message, badge) {
    stopSpeech();
    showDrawer(null);
    panelState.source = source;
    panelState.versions = [];
    panelState.index = -1;
    versionNav.hidden = true;
    panelActions.hidden = true;
    panelEngineBadge.textContent = badge;
    panelOutput.lang = "zh-CN";
    panelOutput.classList.add("panel-message");
    panelOutput.textContent = message;
  }

  function renderVersion(index) {
    const entry = panelState.versions[index];
    if (!entry) return;
    stopSpeech();
    panelState.index = index;
    panelEngineBadge.textContent = entry.badge;
    panelOutput.classList.remove("panel-message");
    panelOutput.lang = entry.lang;
    panelOutput.textContent = entry.text;
    const count = panelState.versions.length;
    versionNav.hidden = count <= 1;
    verLabel.textContent = (index + 1) + " / " + count;
    prev.disabled = index === 0;
    next.disabled = index === count - 1;
    panelActions.hidden = false;
    const scene = READING_SCENES[currentScene];
    const line = scene && readingExample(scene, panelState.source);
    document.getElementById("act-explain").hidden = !line?.explain;
    document.getElementById("act-rewrite").hidden = !line?.rewrites;
    document.getElementById("act-reply").hidden = !scene?.replies || !line?.translations;
    document.getElementById("act-more").hidden = !line;
    actSpeak.hidden = !line;
    panelLang.closest("label").hidden = !line?.translations;
    if (entry.languageChoice) panelLang.value = entry.lang;
    for (const button of document.querySelectorAll("#reply-intents button, #rewrite-tones button")) {
      button.setAttribute("aria-pressed", String(entry.choice === button));
    }
    if (!document.getElementById("drawer-card").hidden) renderShareCard();
  }

  function pushVersion(entry) {
    const versions = panelState.versions;
    if (versions[panelState.index]?.text === entry.text && versions[panelState.index].badge === entry.badge) return;
    versions.push(entry);
    renderVersion(versions.length - 1);
  }

  function showTranslation(line) {
    if (line?.definition) {
      pushVersion({ text: line.source + "  " + line.definition, badge: "示例词义", lang: "zh-CN" });
    } else if (line?.translations) {
      pushVersion({ text: line.translations[panelLang.value], lang: panelLang.value, languageChoice: true,
        badge: "示例译文 · " + panelLang.selectedOptions[0].textContent });
    }
  }

  function previewSelection(source) {
    selectionBar.hidden = true;
    resetPanel(source, "点选高亮的完整句子或示例单词，查看预设结果。", "选区暂无示例");
    for (const button of readingBody.querySelectorAll(".pick-phrase")) {
      button.setAttribute("aria-pressed", String(button.textContent === source));
    }
    showTranslation(readingExample(READING_SCENES[currentScene], source));
  }

  function renderReadingScene(key) {
    if (key === "custom" && !LIVE.session) return;
    cancelPanelRequest();
    currentScene = key;
    updateIntro();
    const custom = key === "custom";
    selectionBar.hidden = true;
    readingMeta.hidden = readingBody.hidden = custom;
    customBox.hidden = !custom;
    panelNote.hidden = custom;
    if (custom) {
      resetCustom();
      customInput.focus({ preventScroll: true });
      return;
    }
    const scene = READING_SCENES[key];
    const title = document.createElement("strong");
    title.lang = "en";
    title.textContent = scene.title;
    const meta = document.createElement("span");
    meta.textContent = scene.meta;
    readingMeta.replaceChildren(title, meta);
    function phrase(text) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "pick-phrase";
      button.textContent = text;
      button.addEventListener("click", () => {
        const selection = window.getSelection();
        if (selection && !selection.isCollapsed && readingBody.contains(selection.anchorNode)) return;
        previewSelection(text);
      });
      return button;
    }
    readingBody.replaceChildren(...scene.lines.map(line => {
      const paragraph = document.createElement("p");
      paragraph.append(phrase(line.source));
      return paragraph;
    }));
    if (scene.words) {
      const row = document.createElement("p");
      row.className = "reading-words";
      row.append(...scene.words.map(phrase));
      readingBody.append(row);
    }
    panelLang.value = "zh-CN";
    previewSelection(scene.lines[0].source);
  }
  segmented("sample-scenes", button => renderReadingScene(button.dataset.scene));
  renderReadingScene("email");

  function updateSelectionBar() {
    const selection = window.getSelection();
    selectionBar.hidden = true;
    if (!selection || selection.isCollapsed || !selection.rangeCount || readingBody.hidden) return;
    const text = selection.toString().trim();
    const range = selection.getRangeAt(0);
    if (!text || !readingBody.contains(range.commonAncestorContainer)) return;
    const rect = range.getBoundingClientRect();
    const host = readingCanvas.getBoundingClientRect();
    panelState.selectedBarText = text;
    selectionBar.querySelector('[data-bar-act="rewrite"]').hidden =
      !readingExample(READING_SCENES[currentScene], text)?.rewrites;
    selectionBar.hidden = false;
    const barW = selectionBar.offsetWidth;
    const left = Math.max(5, Math.min(host.width - barW - 5, rect.left - host.left + (rect.width - barW) / 2));
    selectionBar.style.left = left + "px";
    selectionBar.style.top = Math.max(5, rect.top - host.top - 48) + "px";
  }
  readingBody.addEventListener("pointerup", () => requestAnimationFrame(updateSelectionBar));
  readingBody.addEventListener("keyup", updateSelectionBar);
  document.addEventListener("pointerdown", event => {
    if (!readingCanvas.contains(event.target)) selectionBar.hidden = true;
  });
  selectionBar.addEventListener("click", event => {
    const button = event.target.closest("button[data-bar-act]");
    if (!button) return;
    const action = button.dataset.barAct;
    const text = panelState.selectedBarText;
    if (action === "copy") copyResult(button, text);
    else if (action === "speak") toggleSpeech(button, text, "en");
    else {
      previewSelection(text);
      if (action === "rewrite") showDrawer(document.getElementById("act-rewrite"));
    }
  });

  panelLang.addEventListener("change", () => {
    showTranslation(readingExample(READING_SCENES[currentScene], panelState.source));
  });
  document.getElementById("rewrite-tones").addEventListener("click", event => {
    const button = event.target.closest("button[data-tone]");
    const scene = READING_SCENES[currentScene];
    if (!button || !scene) return;
    const line = readingExample(scene, panelState.source);
    const text = line?.rewrites?.[button.dataset.tone];
    if (text) pushVersion({ text, badge: "改写示例 · " + button.textContent, lang: "zh-CN", choice: button });
  });
  document.getElementById("reply-intents").addEventListener("click", event => {
    const button = event.target.closest("button[data-intent]");
    const scene = READING_SCENES[currentScene];
    if (!button || !scene) return;
    const text = replyExample(scene, panelState.source, button.dataset.intent);
    if (text) pushVersion({ text, badge: "回复示例 · " + button.textContent, lang: "en", choice: button });
  });
  prev.addEventListener("click", () => renderVersion(panelState.index - 1));
  next.addEventListener("click", () => renderVersion(panelState.index + 1));
  actSpeak.addEventListener("click", () => toggleSpeech(actSpeak, panelOutput.textContent, panelOutput.lang));
  document.getElementById("act-copy").addEventListener("click", event => {
    copyResult(event.currentTarget, panelOutput.textContent);
  });

  // Custom text lives in a separate local-only view. Editing, navigating or
  // changing the language invalidates the old result without sending anything.
  function cancelPanelRequest() {
    LIVE.panelRequest?.abort();
    LIVE.panelRequest = null;
    pineWait.hidden = true;
  }
  function resetCustom() {
    cancelPanelRequest();
    panelLive.disabled = !LIVE.session?.translator || !customInput.value.trim();
    panelLive.textContent = "发送到本机翻译";
    resetPanel("", "提交后，译文会显示在这里。", "本机翻译");
  }
  customInput.addEventListener("input", resetCustom);
  customLang.addEventListener("change", resetCustom);
  customInput.addEventListener("keydown", event => {
    if (!event.isComposing && (event.metaKey || event.ctrlKey) && event.key === "Enter") {
      event.preventDefault();
      panelLive.click();
    }
  });
  panelLive.addEventListener("click", async () => {
    const session = LIVE.session;
    const text = customInput.value.trim();
    if (!session?.translator || !text || currentScene !== "custom") return;
    if (LIVE.panelRequest) {
      resetCustom();
      panelOutput.textContent = "已停止等待。";
      return;
    }
    const task = LIVE.panelRequest = new AbortController();
    const service = session.translator.id;
    const lang = customLang.value;
    panelLive.textContent = "停止等待";
    resetPanel(text, "正在等待本机服务返回译文…", "本机翻译 · " + service);
    const timer = setTimeout(() => { pineWait.hidden = false; }, 350);
    task.signal.addEventListener("abort", () => clearTimeout(timer), { once: true });
    try {
      const { json } = await RiboService.request({ ...session, signal: task.signal }, "/v1/translate",
        { text, to: lang, local_only: true, service });
      if (task.signal.aborted) return;
      if (typeof json?.data !== "string" || !json.data.trim()) throw new Error("本机服务返回了空译文，请检查翻译设置。");
      pushVersion({ text: json.data, badge: "本机译文 · " + service, lang });
    } catch (error) {
      if (task.signal.aborted) return;
      if ([0, 401, 403].includes(error.status)) {
        disconnect({ keepDraft: true });
        openConnection(error.status === 401 ? localToken : localPort);
        localHint.textContent = "本机连接已断开，请检查端口、令牌和网页来源后重连。待译文字已保留。";
      } else {
        resetPanel(text, error.message, "本机调用失败");
      }
    } finally {
      clearTimeout(timer);
      if (LIVE.panelRequest === task) {
        LIVE.panelRequest = null;
        panelLive.textContent = "发送到本机翻译";
        pineWait.hidden = true;
      }
    }
  });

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
    ctx.fillText(panelEngineBadge.textContent, 56, 266);

    ctx.fillStyle = "#1D1D1F";
    const currentText = panelOutput.textContent;
    const tgtLines = wrapLines(currentText, w - 112, '500 34px "Songti SC", Georgia, serif').slice(0, 4);
    tgtLines.forEach((line, i) => ctx.fillText(line, 56, 316 + i * 46));

    // Footer watermark
    ctx.fillStyle = "#6F7488";
    ctx.font = '500 20px -apple-system, "PingFang SC", sans-serif';
    ctx.fillText("RiboTran · 读懂这一句，写好下一句", 56, h - 34);
  }

  document.getElementById("card-download").addEventListener("click", () => {
    renderShareCard();
    const canvas = document.getElementById("share-card-canvas");
    const link = document.createElement("a");
    link.download = "ribotran-share-card.png";
    link.href = canvas.toDataURL("image/png");
    link.click();
  });


  // Each selectable region has its own transcript. The QR image is the same
  // fixture shipped in the desktop API, with the literal payload "RiboTran".
  const captures = {
    menu: {
      title: "Coffee menu",
      regions: [
        ["Seasonal pour-over · Ethiopia Guji", "季节手冲 · 埃塞俄比亚古吉"],
        ["Jasmine, white peach and a crisp citrus finish", "茉莉花香和白桃风味，尾韵带着清爽的柑橘香。"],
        ["Hot or iced · ¥42", "热饮或冰饮 · ¥42"],
      ],
    },
    error: {
      title: "Build output",
      regions: [
        ["error[E0382]: borrow of moved value: `credentials`", "错误 [E0382]，借用了已移动的值 `credentials`。"],
        ["note: `HttpCredentials` does not implement the `Copy` trait", "提示，`HttpCredentials` 类型未实现 `Copy` 特征。"],
      ],
    },
    qr: { title: "二维码样例", regions: [["RiboTran"]] },
  };
  const ocrViewport = document.getElementById("ocr-viewport");
  const ocrQuick = document.getElementById("ocr-quick");
  const ocrRaw = document.getElementById("ocr-raw");
  const ocrTrans = document.getElementById("ocr-trans");
  let currentCapture;

  function showRegion(index) {
    const regions = currentCapture.regions;
    const visible = index == null ? regions : [regions[index]];
    ocrRaw.textContent = visible.map(([source]) => source).join("\n");
    ocrTrans.textContent = visible.map(([, translation]) => translation).join("\n");
    ocrViewport.querySelectorAll("button").forEach((button, i) =>
      button.setAttribute("aria-pressed", String(i === index)));
    ocrViewport.dataset.all = String(index == null);
    ocrQuick.disabled = index == null;
  }
  function loadCapture(key) {
    currentCapture = captures[key];
    const qr = key === "qr";
    ocrViewport.dataset.capture = key;
    ocrQuick.hidden = qr;
    document.getElementById("ocr-translation").hidden = qr;
    document.getElementById("ocr-raw-label").textContent = qr ? "二维码内容" : "示例原文";
    document.getElementById("ocr-copy-raw").textContent = qr ? "复制内容" : "复制原文";
    const title = document.createElement("strong");
    title.textContent = currentCapture.title;
    ocrViewport.replaceChildren(title);
    if (qr) {
      const image = document.createElement("img");
      image.alt = "内容为 RiboTran 的二维码";
      image.src = "data:image/png;base64," + apiToolsEl.dataset.qr;
      ocrViewport.append(image);
    } else {
      for (const [index, [text]] of currentCapture.regions.entries()) {
        const button = document.createElement("button");
        button.type = "button";
        button.lang = "en";
        button.textContent = text;
        button.addEventListener("click", () => showRegion(index));
        ocrViewport.append(button);
      }
    }
    showRegion(qr ? null : 0);
  }

  segmented("ocr-scenes", button => loadCapture(button.dataset.ocrScene));
  loadCapture("menu");
  ocrQuick.addEventListener("click", () => showRegion(null));
  document.getElementById("ocr-copy-raw").addEventListener("click", event =>
    copyResult(event.currentTarget, ocrRaw.textContent));
  document.getElementById("ocr-copy-trans").addEventListener("click", event =>
    copyResult(event.currentTarget, ocrTrans.textContent));

  // In-place writing and reading use complete, paired sample texts.
  const POLISH_SAMPLES = [
    {
      raw: "Hi, I checked the issue you sent yesterday, looks like the timeout is too short for big pdf file so we maybe should change it and retry.",
      tech: "I investigated the issue you reported yesterday. The timeout may be too short for large PDF files. I suggest increasing it and trying again.",
      polite: "Thanks for flagging this yesterday. I looked into it, and the timeout may be too short for larger PDFs. Could we try increasing it and testing again?",
      short: "I checked yesterday’s issue. Large PDFs may need a longer timeout. Let’s increase it and retry.",
    },
    {
      raw: "这个接口我们明天先发一个测试版，如果大家用了觉得没问题再正式打开默认开关。",
      tech: "该接口将于明天发布测试版，验证通过后再默认启用。",
      polite: "明天会先发布这个接口的测试版。请大家试用，确认运行正常后我们再默认启用。",
      short: "接口明天发测试版，验证通过后默认启用。",
    },
  ];
  let polishIdx = 0;
  let polishTone = "tech";
  const polishEditor = document.getElementById("polish-editor");
  const polishStatus = document.getElementById("polish-status");
  const polishUndo = document.getElementById("polish-undo");
  const polishDraft = document.getElementById("polish-draft");
  const polishRun = document.getElementById("polish-run");

  function reviewPolish() {
    polishDraft.lang = polishEditor.lang;
    polishDraft.textContent = POLISH_SAMPLES[polishIdx][polishTone];
    const applied = polishEditor.value === polishDraft.textContent;
    polishDraft.parentElement.hidden = polishRun.hidden = applied;
    const tone = document.querySelector("#polish-tones [aria-pressed=true]").textContent;
    polishStatus.textContent = applied ? "已替换为「" + tone + "」示例。" : "核对后可替换上方示例。";
  }

  function loadPolishSample(index) {
    polishIdx = index % POLISH_SAMPLES.length;
    polishUndo.hidden = true;
    polishEditor.classList.remove("is-polished");
    polishEditor.lang = polishIdx === 0 ? "en" : "zh-CN";
    polishEditor.value = POLISH_SAMPLES[polishIdx].raw;
    reviewPolish();
  }
  loadPolishSample(0);
  segmented("polish-tones", button => {
    polishTone = button.dataset.polish;
    reviewPolish();
  });
  document.getElementById("polish-next-sample").addEventListener("click", () => loadPolishSample(polishIdx + 1));
  polishRun.addEventListener("click", () => {
    polishEditor.value = polishDraft.textContent;
    polishEditor.classList.add("is-polished");
    polishUndo.hidden = false;
    reviewPolish();
    polishUndo.focus({ preventScroll: true });
  });
  polishUndo.addEventListener("click", () => {
    loadPolishSample(polishIdx);
    polishStatus.textContent = "已还原示例原文。";
    polishRun.focus({ preventScroll: true });
  });

  const paragraphs = [
    ["Select a sentence to see the translation beside it.", "选中一句话，就能在原文旁看到译文。"],
    ["Read the translation or compare each paragraph with the original.", "你可以只看译文，也可以逐段对照原文。"],
    ["In Chrome and Edge, the extension uses the translation service chosen in RiboTran.", "在 Chrome 和 Edge 里，浏览器扩展会使用你在 RiboTran 中选定的翻译服务。"],
  ];
  const layerArticle = document.getElementById("layer-article");
  const layerProgress = document.getElementById("layer-progress");
  const layerStates = paragraphs.map(() => "bilingual");
  const layerModeBtns = segmented("layer-mode", button => {
    layerStates.fill(button.dataset.layer);
    updateLayers();
  });

  function updateLayers() {
    let label = "分段显示";
    for (const button of layerModeBtns) {
      const all = layerStates.every(state => state === button.dataset.layer);
      button.setAttribute("aria-pressed", String(all));
      if (all) label = button.textContent;
    }
    layerProgress.textContent = label;
    [...layerArticle.children].forEach((paragraph, index) => {
      paragraph.dataset.state = layerStates[index];
    });
  }
  for (const [idx, [en, zh]] of paragraphs.entries()) {
    const box = document.createElement("button");
    box.type = "button";
    box.className = "layer-para";
    const source = document.createElement("span");
    source.className = "layer-orig";
    source.lang = "en";
    source.textContent = en;
    const translation = document.createElement("span");
    translation.className = "layer-zh";
    translation.textContent = zh;
    box.addEventListener("click", () => {
      const order = ["original", "bilingual", "translated"];
      layerStates[idx] = order[(order.indexOf(layerStates[idx]) + 1) % order.length];
      updateLayers();
    });
    box.append(source, translation);
    layerArticle.append(box);
  }
  updateLayers();

  const DOCS = {
    lunch: {
      rows: [
        ["Friday lunch", "周五午餐"],
        ...READING_SCENES.email.lines.map(line => [line.source, line.translations["zh-CN"]]),
        ["Please let me know if you have any dietary restrictions.", "有任何饮食禁忌，请提前告诉我。"],
      ],
    },
    notes: {
      rows: [
        ["On quiet software", "安静的软件"],
        ...READING_SCENES.essay.lines.map(line => [line.source, line.translations["zh-CN"]]),
        ["The best place for a short explanation is often next to the sentence itself.", "一句简短的解释，放在原句旁边往往最合适。"],
        ["A longer passage needs more room. A side-by-side view lets you compare paragraphs at your own pace.", "长文需要更多空间。并排阅读时，你可以按自己的节奏逐段对照。"],
      ],
    },
    spec: {
      rows: [
        ["Connecting an agent", "接入 Agent"],
        ["Choose a dictionary in RiboTran and verify it with a sample word.", "在 RiboTran 中选择词典，用示例单词验证。"],
        ["Copy the instructions into your local agent and ask it to look up a word.", "把接入说明粘贴给本机 Agent，请它查一个单词。"],
        ["Review the result before adding it to your vocabulary list.", "把释义加入生词本前，先核对结果。"],
      ],
    },
  };
  const docSelect = document.getElementById("doc-select");
  const docReader = document.getElementById("doc-reader");
  const docProgress = document.getElementById("doc-progress");
  function renderDocument() {
    const doc = DOCS[docSelect.value];
    docProgress.textContent = "示例 · " + (doc.rows.length - 1) + " 段正文";
    docReader.replaceChildren(...doc.rows.map(([source, translation], index) => {
      const wrap = document.createElement("div");
      wrap.className = "doc-row";
      const src = document.createElement(index ? "p" : "h3");
      src.className = index ? "doc-src" : "doc-heading doc-src";
      src.lang = "en";
      src.textContent = source;
      const tgt = document.createElement(index ? "p" : "h3");
      tgt.className = index ? "doc-tgt" : "doc-heading doc-tgt";
      tgt.textContent = translation;
      wrap.append(src, tgt);
      return wrap;
    }));
    docReader.scrollTop = 0;
  }
  renderDocument();
  docSelect.addEventListener("change", renderDocument);
  segmented("doc-layouts", button => { docReader.dataset.layout = button.dataset.docLayout; });
  document.getElementById("doc-export").addEventListener("click", () => {
    const file = translatedDocument(docSelect.selectedOptions[0].textContent, DOCS[docSelect.value].rows);
    const blob = new Blob([file.content], { type: file.type + ";charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = file.name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  });

  // Local HTTP console. Only the explicit connection test and submit actions issue requests.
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
  const tools = apiExamples(apiToolsEl.dataset);
  let active = tools[0];
  let probing, running, mediaUrl;
  const drafts = new Map();

  function ready() {
    apiSend.hidden = !real;
    apiSend.disabled = !LIVE.session;
    apiSend.textContent = running ? "停止等待" : "发送到本机";
    apiReqBody.readOnly = !LIVE.session;
    document.getElementById("api-reset").hidden = !LIVE.session;
    document.getElementById("api-response-label").textContent = real ? "本机响应"
      : active.id === "services" ? "示例响应 · 节选" : "示例响应";
    customScene.hidden = !LIVE.session;
    panelConnect.hidden = !localOrigin || !!LIVE.session;
    updateStatus();
    apiTip.textContent = real
      ? "仅调用本机服务。处理文件或切换其他引擎，请打开本机试用台。"
      : "这里展示固定请求和示例响应。连接本机后即可修改参数并提交。";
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
    if (!real) return active.example;
    let args;
    try { args = JSON.parse(apiReqBody.value); }
    catch { throw new Error("请检查 JSON 的双引号、逗号和括号，或点击「恢复示例」。"); }
    if (!args || typeof args !== "object" || Array.isArray(args)) throw new Error("请求体需要是 JSON 对象。");
    if (args.local_only !== true) throw new Error("请保留 local_only 为 true。切换到本机试用台可使用其他服务。");
    if (Object.hasOwn(args, "screenshot")) throw new Error("图片请求请使用 image_base64。");
    return args;
  }

  async function runApiRequest() {
    if (!real || !LIVE.session) return;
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
    active = tool;
    clearResponse();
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
    if (!real) {
      apiLatency.textContent = "静态预览";
      apiResBody.textContent = tool.response === "json"
        ? JSON.stringify({ code: 200, data: tool.data }, null, 2)
        : tool.data + "\n连接本机后可预览和下载。";
    }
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

  function disconnect({ keepDraft = false } = {}) {
    probing?.abort();
    probing = null;
    cancelPanelRequest();
    LIVE.session = null;
    if (!keepDraft) customInput.value = "";
    if (currentScene === "custom") document.querySelector('[data-scene="email"]').click();
    testedPort = "";
    consoleLink.hidden = true;
    testConnection.textContent = "测试连接";
    testConnection.disabled = !localOrigin;
    localHint.textContent = real && localOrigin ? "先测试连接，再选择工具。令牌仅用于本次连接。" : "";
    clearResponse();
  }
  function endSession() {
    localToken.value = "";
    drafts.clear();
    disconnect();
    selectTool(active);
  }

  let testedPort = "";
  const copyOrigin = document.getElementById("copy-origin");
  copyOrigin.hidden = !localOrigin;
  document.getElementById("local-guide").textContent = localOrigin
    ? `在「设置 → 开放服务」开启 HTTP 服务。信任本站后，在「连接与安全 → 网页来源」添加 ${localOrigin} 并保存。`
    : "当前页面以文件方式打开。请从桌面端的「开放服务」直接打开试用台。";
  segmented("api-conn-mode", button => {
    const next = button.dataset.conn === "local";
    if (next === real) return;
    real = next;
    localConnectBox.hidden = !real;
    endSession();
  });
  function openConnection(field) {
    activateLabPane("api");
    document.getElementById("api-debug").open = true;
    document.querySelector('[data-conn="local"]').click();
    field.focus({ preventScroll: true });
    localConnectBox.scrollIntoView({ block: "center" });
  }
  panelConnect.addEventListener("click", () => openConnection(localPort));
  document.getElementById("custom-disconnect").addEventListener("click", () => {
    endSession();
    document.querySelector('[data-scene="email"]').focus({ preventScroll: true });
    announce("已断开并清空令牌、输入和响应。");
  });
  localPort.addEventListener("input", endSession);
  localToken.addEventListener("input", () => disconnect({ keepDraft: true }));

  testConnection.addEventListener("click", async () => {
    if (LIVE.session) {
      endSession();
      localHint.textContent = "已断开并清空令牌、输入和响应。已提交的请求可能仍在处理。";
      return;
    }
    if (!real || !localOrigin) return;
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
      const { json } = await RiboService.request({ ...session, signal: task.signal }, "/v1/services",
        { local_only: true, check: true });
      if (task.signal.aborted) return;
      const catalog = json?.data;
      if (catalog?.local_only !== true || !Array.isArray(catalog.endpoints) || !Array.isArray(catalog.translate)
          || !tools.every(tool => catalog.endpoints.some(entry => entry.path === tool.path))) {
        throw new Error("请将 RiboTran 更新到支持开放服务清单的版本。");
      }
      const translator = localTranslator(catalog);
      LIVE.session = { ...session, catalog, translator };
      testConnection.textContent = "断开并清空";
      localHint.textContent = "已连接 " + base + "。可修改参数后提交。"
        + (translator ? "也可到「划词」选择「本机翻译」。" : "使用划词翻译前，请在「设置 → 翻译」选好可用的本机引擎，再重新连接。");
      document.getElementById("custom-hint").textContent = translator
        ? `文字仅提交到 ${base}，由本机的 ${translator.name || translator.id} 处理。`
        : "请在桌面端选好本机翻译服务，再重新连接。";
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
  window.addEventListener("pagehide", endSession);
  apiReqBody.addEventListener("input", () => {
    if (!LIVE.session) return;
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
      hint.textContent = "确认已在「开放服务」开启 HTTP 服务并核对端口，再粘贴到本机 Agent 对话。";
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
    if (hash === "#installation" || hash === "#browser-extension") {
      document.getElementById(hash.slice(1)).open = true;
    }
    if (hash === "#agent-example") activateLabPane("api");
    if (hash === "#playground") {
      activateLabPane("panel");
      document.querySelector('[data-scene="email"]').click();
    }
  }
  for (const link of document.querySelectorAll('a[href="#agent-example"],a[href="#playground"],a[href="#installation"],a[href="#browser-extension"]')) {
    link.addEventListener("click", event => {
      if (!event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) showLinkedPane(link.hash);
    });
  }
  window.addEventListener("hashchange", () => showLinkedPane(location.hash));
  showLinkedPane(location.hash);

  // Shortcuts open a matching example and move keyboard focus to it.
  document.querySelectorAll(".keys div[data-try]").forEach(row => {
    row.tabIndex = 0;
    row.setAttribute("role", "button");
    const trigger = () => {
      const target = row.dataset.try;
      if (target === "panel") {
        activateLabPane("panel", true);
        document.querySelector('[data-scene="email"]').click();
      } else if (target === "ocr") {
        activateLabPane("ocr", true);
        document.querySelector('[data-ocr-scene="menu"]').click();
        ocrQuick.click();
      } else {
        activateLabPane("inplace", true);
        if (target === "polish") loadPolishSample(polishIdx);
        else {
          layerStates.fill(target === "layer" ? "original" : "bilingual");
          layerStates[0] = "bilingual";
          updateLayers();
        }
      }
      const area = target.startsWith("layer") ? layerArticle.closest(".lab-surface") : document.getElementById("playground");
      area.scrollIntoView({ behavior: reducedMotion.matches ? "auto" : "smooth" });
    };
    row.addEventListener("click", trigger);
    row.addEventListener("keydown", event => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        trigger();
      }
    });
  });

  document.getElementById("playground").addEventListener("keydown", event => {
    if (event.isComposing) return;
    if (event.key === "Escape" && currentPane === "panel") {
      selectionBar.hidden = true;
      const active = drawerButtons.find(button => button.getAttribute("aria-expanded") === "true");
      if (active) {
        showDrawer(null);
        active.focus();
      }
    }
    if (event.altKey && !event.ctrlKey && !event.metaKey && /^[1-5]$/.test(event.key)) {
      event.preventDefault();
      activateLabPane(tabButtons[Number(event.key) - 1].dataset.pane, true);
    }
  });
  labStage.hidden = false;
}
