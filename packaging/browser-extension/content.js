// Injected on demand by the popup. Translates the page's text blocks in small batches,
// filling them in as answers arrive. The originals are kept so 还原 puts the page back.

(() => {
  if (window.__ribotranPage) {
    return;
  }
  window.__ribotranPage = true;

  const BLOCKS =
    "p, li, h1, h2, h3, h4, h5, h6, blockquote, dd, dt, figcaption, caption, td, th, summary";
  const INLINE = new Set([
    "A", "SPAN", "EM", "STRONG", "B", "I", "U", "S", "SMALL", "CODE", "BR", "IMG",
    "SUP", "SUB", "MARK", "TIME", "ABBR", "KBD", "Q", "CITE", "WBR",
  ]);
  const MATH = "math, [role=math], .mwe-math-element, .katex, .MathJax, .MathJax_Display, mjx-container";
  const LITERAL = MATH + ", code, kbd, samp, var, sub, sup, .sig-object, .notranslate";
  const EDITABLE = "input, textarea, select, [contenteditable]:not([contenteditable='false' i]), " +
    "[role='textbox' i], [role='searchbox' i]";
  const SKIP = LITERAL +
    ", script, style, noscript, pre, svg, canvas, .ribotran-translation, " + EDITABLE;
  const CHUNK = 32;
  const CALL = /\b(?:[a-z_]\w*\.)*[a-z_]\w*\(\)/gi;
  const SLOT = /⟦(\d+)⟧/g;

  const touched = new Set();
  let status = null;
  let stopWaiting;
  let generation = 0;
  // Popups disappear on focus loss. Keep only the current operation's UI state
  // in this tab, never the source text or a cross-tab translation history.
  let pageState = null;

  function visible(element) {
    const style = getComputedStyle(element);
    if (style.display === "none" || style.visibility === "hidden") {
      return false;
    }
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function usable(element) {
    // Replacing a whole block would also discard any protected inline text.
    if (touched.has(element) || !element.translate || element.closest(SKIP) || element.isContentEditable ||
        element.querySelector(EDITABLE + ", button, pre, [translate='no' i]")) {
      return false;
    }
    return visible(element);
  }

  // Give the translator a whole sentence, keeping code and typeset expressions
  // in the tab. Two sentences can share a translation but have different slots.
  function passage(element) {
    const original = (element.innerText || "").trim();
    if (!original || original.includes("⟦")) return null;
    const slots = [];
    const protect = value => "⟦" + (slots.push(value) - 1) + "⟧";
    function read(node) {
      if (node.nodeType === Node.TEXT_NODE) return node.data.replace(CALL, protect);
      if (node.nodeType !== Node.ELEMENT_NODE || node.matches("script, style, noscript")) return "";
      if (node.matches("br")) return "\n";
      const style = getComputedStyle(node);
      if (style.display === "none" || style.visibility === "hidden") return "";
      if (node.matches(LITERAL)) return protect(node);
      return [...node.childNodes].map(read).join("");
    }
    const text = element.querySelector(LITERAL)
      ? read(element).replace(/[\s\u2060]+/g, " ").trim()
      : original.replace(CALL, protect);
    if (!/\p{L}/u.test(text.replace(SLOT, ""))) return null;
    return { element, original, text, slots };
  }

  // Keep the live formula and its listeners in place. Show only presentation
  // MathML in the note, isolated from the page's IDs, scripts and styles.
  function display(value) {
    if (typeof value === "string") return value;
    const math = value.matches("math") ? value : value.querySelector("math");
    if (!math && value.matches("sub, sup")) {
      const script = document.createElement(value.localName);
      script.textContent = value.innerText;
      return script;
    }
    if (!math) return value.innerText || value.textContent;
    function copy(node, parent) {
      if (node.nodeType === Node.TEXT_NODE) {
        parent.append(node.data);
      } else if (node.namespaceURI === "http://www.w3.org/1998/Math/MathML" &&
          /^(math|m(?:row|style|i|n|o|frac|sqrt|root|text|sub|sup|subsup|over|under|underover|table|tr|td|space|padded|phantom|fenced)|semantics)$/.test(node.localName)) {
        const part = document.createElementNS(node.namespaceURI, node.localName);
        for (const attr of ["displaystyle", "scriptlevel", "stretchy", "mathvariant"]) {
          if (node.hasAttribute(attr)) part.setAttribute(attr, node.getAttribute(attr));
        }
        for (const child of node.childNodes) copy(child, part);
        parent.appendChild(part);
      }
    }
    const host = document.createElement("span");
    copy(math, host.attachShadow({ mode: "open" }));
    return host;
  }

  function collect() {
    // Read each candidate once and keep duplicates together for just this operation.
    const groups = new Map();
    if (!document.body) return groups;
    function add(element, minLength) {
      if (!usable(element)) return;
      const entry = passage(element);
      if (!entry || entry.original.length < minLength) return;
      if (!groups.has(entry.text)) groups.set(entry.text, []);
      groups.get(entry.text).push(entry);
    }
    for (const element of document.body.querySelectorAll(BLOCKS)) {
      if (!element.querySelector(BLOCKS)) add(element, 2);
    }
    // Pages built from divs and spans have no paragraphs at all. Take a div whose children
    // are inline only, so navigation, buttons and card chrome stay as they are.
    for (const element of document.body.querySelectorAll("div")) {
      if ([...element.children].some(child => !INLINE.has(child.tagName) && !child.matches(LITERAL))) {
        continue;
      }
      if (!element.parentElement?.closest(BLOCKS)) add(element, 24);
    }
    return groups;
  }

  function applyBatch(groups, sources, translations, mode) {
    // Check for edits and read layout for the whole batch before the first DOM
    // write. Interleaving innerText reads and writes forces a layout per paragraph.
    const changes = [];
    sources.forEach((source, index) => {
      const text = String(translations[index] ?? "").trim();
      if (!text) return;
      for (const { element, original, slots } of groups.get(source) || []) {
        if (!element.isConnected || !usable(element) || element.innerText.trim() !== original ||
            slots.some(value => typeof value !== "string" && !element.contains(value))) {
          continue;
        }
        // Translate a standalone link in place. Keep mixed content usable beside its translation.
        const link = element.querySelector("a");
        const standalone = link && link.childElementCount === 0 && element.children.length === 1 &&
          element.firstElementChild === link && link.innerText.trim() === source;
        const annotate = mode === "bilingual" || slots.length || (link && !standalone) || element.querySelector("img, svg, canvas");
        changes.push({ element, text, slots, target: annotate ? null : (link || element) });
      }
    });

    let count = 0;
    for (const { element, text, slots, target } of changes) {
      if (!element.isConnected) continue;
      if (!target) {
        let note = element.__ribotranNote;
        if (!note) {
          note = document.createElement("div");
          note.className = "ribotran-translation";
          note.translate = false;
          note.style.cssText =
            "margin:0.35em 0 0.9em;padding:0.25em 0.65em;border-radius:0.6em;" +
            "background:rgba(200,90,50,0.09);color:inherit;font-family:Georgia,serif;line-height:1.65;";
          if (["TD", "TH", "LI"].includes(element.tagName)) {
            element.appendChild(note);
          } else {
            element.insertAdjacentElement("afterend", note);
          }
          element.__ribotranNote = note;
        }
        if (slots.length) {
          note.replaceChildren(...text.split(SLOT).map((part, i) => i % 2 ? display(slots[part]) : part));
        } else {
          note.textContent = text;
        }
      } else {
        // Keep live nodes, including their event listeners, for restoration.
        const replacement = document.createTextNode(text);
        element.__ribotranOriginal = { target, nodes: [...target.childNodes], replacement, text };
        target.replaceChildren(replacement);
      }
      touched.add(element);
      count++;
    }
    return count;
  }

  function restore() {
    generation++;
    const pending = pageState?.busy;
    const changed = Boolean(pending || touched.size);
    pageState = null;
    if (pending) {
      try {
        chrome.runtime.sendMessage({ type: "ribotran-page-stop" }).catch(() => {});
      } catch {
        // An extension reload may have invalidated this document's channel.
      }
    }
    clearStatus();
    for (const element of touched) {
      element.__ribotranNote?.remove();
      element.__ribotranNote = null;
      const saved = element.__ribotranOriginal;
      if (saved && saved.replacement.parentNode === saved.target && saved.replacement.data === saved.text) {
        saved.replacement.replaceWith(...saved.nodes);
      }
      element.__ribotranOriginal = null;
    }
    touched.clear();
    return changed;
  }

  // Browsers may retain the document in their back/forward cache.
  window.addEventListener("pagehide", restore);

  function showStatus(text, dots) {
    if (!status) {
      status = document.createElement("div");
      status.className = "ribotran-status";
      status.setAttribute("role", "status");
      status.setAttribute("aria-live", "polite");
      const opaque = matchMedia("(prefers-reduced-transparency: reduce), (prefers-contrast: more)").matches;
      status.style.cssText =
        "position:fixed;top:16px;right:16px;z-index:2147483647;padding:9px 15px;" +
        "display:flex;align-items:center;gap:9px;border:1px solid #ffffff70;border-radius:24px;" +
        "box-shadow:inset 0 1px #ffffff30,0 4px 14px #24192344;color:#fff9f0;" +
        "font:500 13px/1.4 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;" +
        "pointer-events:none;" + (opaque ? "background:#191613;" :
          "background:linear-gradient(145deg,#46414df5,#191613eb);backdrop-filter:blur(16px) saturate(135%);");
      document.documentElement.appendChild(status);
    }
    status.textContent = text;
    if (dots) status.appendChild(dots);
  }

  function clearStatus() {
    stopWaiting?.();
    stopWaiting = undefined;
    status?.remove();
    status = null;
  }

  async function request(texts, options) {
    const response = await chrome.runtime.sendMessage({ type: "ribotran-page", texts, ...options });
    if (!response?.ok) {
      const error = new Error(response?.message || "翻译失败，请在扩展中重新测试连接。");
      error.disconnected = response?.disconnected;
      throw error;
    }
    if (!Array.isArray(response.data) || response.data.length !== texts.length ||
        response.data.some(text => typeof text !== "string")) {
      throw new Error("返回的译文数量不对");
    }
    return response.data;
  }

  // Some engines drop or translate delimiters. Only for affected sentences,
  // retry the prose between slots and put the literals back in source order.
  async function translateBatch(sources, job, options) {
    const answers = await request(sources, options);
    const retry = new Map();
    const pieces = new Map();
    sources.forEach((source, i) => {
      const expected = source.match(SLOT);
      if (!expected) return;
      const signature = expected.join();
      const complete = text => signature === (text?.match(SLOT) || []).join();
      if (complete(answers[i])) return;
      // A few engines simplify ⟦0⟧ to [0]. Only recover it when the source
      // has no numbered references and the entire set of slots matches.
      const brackets = /[\[［【]\s*(\d+)\s*[\]］】]/g;
      if (!source.match(brackets)) {
        const recovered = answers[i]?.replace(brackets, "⟦$1⟧");
        if (complete(recovered)) {
          answers[i] = recovered;
          return;
        }
      }
      const parts = source.split(SLOT);
      retry.set(i, parts);
      parts.forEach((part, n) => {
        if (n % 2 === 0 && /\p{L}/u.test(part)) pieces.set(part.trim(), "");
      });
    });
    const texts = [...pieces.keys()];
    for (let i = 0; i < texts.length; i += CHUNK) {
      if (generation !== job) return [];
      const slice = texts.slice(i, i + CHUNK);
      const values = await request(slice, options);
      slice.forEach((part, n) => {
        const translated = values[n].trim();
        pieces.set(part, translated && !translated.includes("⟦") ? translated : part);
      });
    }
    for (const [i, parts] of retry) {
      answers[i] = parts.map((part, n) => n % 2 ? "⟦" + part + "⟧" :
        part.replace(part.trim(), () => pieces.get(part.trim()) || part.trim())).join("");
    }
    return answers;
  }

  async function translatePage(mode, options) {
    restore();
    const job = generation;
    let count = 0;
    const groups = collect();
    if (groups.size === 0) {
      return { ok: false, message: "这个页面上没有找到可以翻译的文字。" };
    }
    const texts = [...groups.keys()];
    // A fast page never needs an overlay. Once a batch lands, the real count
    // takes the place of the dots, even if it arrived during the initial delay.
    let start = 0;
    const progress = () => `翻译中　${start} / ${texts.length}`;
    stopWaiting = ribotranWait(dots => {
      if (start) showStatus(progress());
      else showStatus("翻译中", dots);
    });
    try {
      for (; start < texts.length; start += CHUNK) {
        const slice = texts.slice(start, start + CHUNK);
        if (status && start) {
          stopWaiting?.();
          stopWaiting = undefined;
          showStatus(progress());
        }
        const translations = await translateBatch(slice, job, options);
        if (job !== generation) return { ok: false, cancelled: true };
        count += applyBatch(groups, slice, translations, mode);
      }
      clearStatus();
      return { ok: true, count };
    } catch (error) {
      if (job !== generation) return { ok: false, cancelled: true };
      clearStatus();
      return { ok: false, message: String(error?.message || error), disconnected: error?.disconnected };
    }
  }

  chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
    if (message?.type === "ribotran-page-status") {
      sendResponse(pageState);
      return false;
    }
    if (message?.type === "ribotran-page-translate") {
      const mode = message.mode === "bilingual" ? "bilingual" : "translation";
      // Keep retries and later batches on the same port and processing scope,
      // even if the popup is closed or another tab changes its preferences.
      const options = { port: message.port, localOnly: message.localOnly !== false };
      const pending = translatePage(mode, options);
      const state = { mode, busy: true, ...options };
      pageState = state;
      pending.then((result) => {
        if (pageState === state) pageState = { mode, busy: false, result };
        sendResponse(result);
      });
      return true;
    }
    if (message?.type === "ribotran-page-restore") {
      sendResponse({ ok: true, restored: restore() });
    }
    return false;
  });
})();
