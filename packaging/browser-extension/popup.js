"use strict";

const $ = (id) => document.getElementById(id);
let mode = "translation";
let busy = false;
let restoring = false;
let revision = 0;
let stopWaiting;
let loaded = false;
let checking = false;
let probeRevision = 0;
let verifiedPort = null;
let savedPreferences;

function paintModes() {
  for (const button of document.querySelectorAll(".mode")) {
    button.setAttribute("aria-pressed", String(button.dataset.mode === mode));
  }
}

function setHint(text) {
  $("hint").textContent = text;
}

function paintScope() {
  $("scope-note").textContent = $("local-only").checked
    ? "点「翻译此页」后，RiboTran 用本机翻译服务处理当前页文字。"
    : "点「翻译此页」后，桌面端按默认设置处理网页文字。使用在线服务时，服务商会收到文字。桌面端的仅本机限制始终生效。";
}

function updateControls() {
  const locked = busy || restoring;
  for (const button of document.querySelectorAll(".mode")) button.disabled = locked;
  $("go").disabled = locked || !verifiedPort;
  $("restore").disabled = restoring;
  $("port").disabled = $("local-only").disabled = locked || !loaded;
  $("probe").disabled = locked || !loaded || checking;
}

function setBusy(value) {
  // Reopening the popup polls the same job every 400 ms. Keep its animation running.
  if (busy && value) return;
  busy = value;
  stopWaiting?.();
  stopWaiting = undefined;
  if (!busy && savedPreferences) {
    // An older tab can still be processing under a previous preference. Show
    // the current choices again before allowing the next request.
    mode = savedPreferences.mode;
    paintModes();
    $("local-only").checked = savedPreferences.localOnly;
    paintScope();
    if (savedPreferences.port !== $("port").value) {
      $("port").value = savedPreferences.port;
      checkConnection();
    }
    savedPreferences = undefined;
  }
  updateControls();
  $("go").querySelector("span").textContent = value ? "翻译中" : "翻译此页";
  if (value) {
    setHint("关闭弹窗后翻译会继续，可点「停止并还原」。");
    stopWaiting = ribotranWait(dots => $("go").prepend(dots));
  }
  $("go").setAttribute("aria-busy", String(value));
  $("restore").querySelector("span").textContent = value ? "停止并还原" : "还原原文";
}

function portNumber() {
  const value = $("port").value.trim();
  return /^[1-9][0-9]{0,4}$/.test(value) && Number(value) <= 65535 ? Number(value) : null;
}

function connectionState(label, message, port = null) {
  verifiedPort = port;
  $("state").textContent = label;
  $("state").classList.toggle("on", !!port);
  $("connection-hint").textContent = message;
  const current = portNumber();
  $("address").textContent = current ? "127.0.0.1:" + current : "";
  $("port").setAttribute("aria-invalid", String(!current));
  updateControls();
}

function disconnected(message) {
  $("connection").open = true;
  connectionState("未连接", message);
}

async function checkConnection(save = false) {
  const ticket = ++probeRevision;
  const port = portNumber();
  if (!port) {
    disconnected("端口请输入 1 到 65535 之间的整数。");
    $("port").focus();
    return;
  }
  checking = true;
  connectionState("检查中…", "");
  let response;
  try {
    response = await chrome.runtime.sendMessage({ type: "ribotran-page-check", port });
  } catch {
    // Extension worker unavailable after an update.
  }
  if (ticket !== probeRevision) return;
  checking = false;
  if (!response?.ok) {
    disconnected(response?.message || "扩展连接失败，请重新打开扩展或更新后重试。");
    return;
  }
  connectionState("已连接", save ? "已连接到本机 RiboTran。" : "", port);
  if (save) {
    try {
      await chrome.storage.local.set({ port });
    } catch {
      if (ticket === probeRevision) $("connection-hint").textContent = "已连接。浏览器未能保存端口。";
    }
  }
}

class PageError extends Error {}

async function activeTab(action = "翻译") {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id) {
    throw new PageError("找不到当前标签页，请重新打开扩展。");
  }
  if (!/^https?:/.test(tab.url || "")) {
    throw new PageError(`请打开普通网页后再${action}。`);
  }
  return tab;
}

function showResult(response, previous = false) {
  if (response?.cancelled) return;
  if (response?.ok) {
    setHint(response.count ? `已翻译 ${response.count} 段。` : "网页文字有变化，请重新翻译。");
  } else if (response?.disconnected) {
    // The popup has already checked the current port. A result from an
    // earlier connection describes the last translation, not this listener.
    if (previous) {
      setHint("上次翻译因连接中断而停止。连接成功后可重新翻译。");
    } else {
      setHint("");
      disconnected(response.message);
    }
  } else {
    setHint(response?.message || "翻译失败，请检查桌面端的翻译服务后重试。");
  }
}

// A popup is short-lived. Resume the tab's existing job without injecting
// scripts or starting another model request when the popup is reopened.
async function resumePage(ticket) {
  if (ticket !== revision) return;
  try {
    const tab = await activeTab();
    const state = await chrome.tabs.sendMessage(tab.id, { type: "ribotran-page-status" });
    if (ticket !== revision) return;
    if (state?.busy) {
      if (!busy) {
        savedPreferences = { mode, port: $("port").value, localOnly: $("local-only").checked };
        mode = state.mode;
        paintModes();
        $("local-only").checked = state.localOnly !== false;
        paintScope();
        if (state.port && state.port !== portNumber()) {
          $("port").value = state.port;
          checkConnection();
        }
        setBusy(true);
      }
      setTimeout(() => resumePage(ticket), 400);
    } else {
      const wasBusy = busy;
      const changedPort = savedPreferences && savedPreferences.port !== $("port").value;
      setBusy(false);
      if (state?.result) showResult(state.result, !wasBusy || changedPort);
      else if (state === null && wasBusy) setHint("已还原原文。");
    }
  } catch (error) {
    // New tabs have no content script until the first translation.
    if (ticket !== revision) return;
    if (busy) {
      setBusy(false);
      setHint("页面已切换，请重新翻译。");
    } else if (error instanceof PageError) {
      setHint(error.message);
    }
  }
}

async function translatePage() {
  if (busy || restoring || !verifiedPort || portNumber() !== verifiedPort) return;
  const ticket = ++revision;
  const request = { type: "ribotran-page-translate", mode, port: verifiedPort, localOnly: $("local-only").checked };
  setBusy(true);
  try {
    const tab = await activeTab("翻译");
    if (ticket !== revision) return;
    await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      files: ["waiting.js", "content.js"],
    });
    if (ticket !== revision) return;
    const response = await chrome.tabs.sendMessage(tab.id, request);
    if (ticket === revision) showResult(response);
  } catch (error) {
    if (ticket === revision) {
      setHint(error instanceof PageError ? error.message : "当前页面受浏览器限制，请打开普通网页后重试。");
    }
  } finally {
    if (ticket === revision) setBusy(false);
  }
}

async function restorePage() {
  if (restoring) return;
  const ticket = ++revision;
  restoring = true;
  updateControls();
  try {
    const tab = await activeTab("操作");
    // Only the script which translated this page owns the original DOM nodes.
    // A freshly injected script after an extension update cannot restore them.
    const response = await chrome.tabs.sendMessage(tab.id, { type: "ribotran-page-restore" });
    if (!response?.ok) throw new Error();
    if (ticket === revision) setHint(response.restored === false ? "当前页没有需要还原的译文。" : "已还原原文。");
  } catch (error) {
    if (ticket === revision) {
      setHint(error instanceof PageError ? error.message : "当前页没有可还原的记录。刚更新过扩展时，请保存页面内容后刷新。");
    }
  } finally {
    restoring = false;
    if (ticket === revision) setBusy(false);
  }
}

document.addEventListener("DOMContentLoaded", async () => {
  // Bind mode buttons immediately. A late storage read must preserve a newer choice.
  let selected = false;
  $("go").addEventListener("click", translatePage);
  $("restore").addEventListener("click", restorePage);
  $("connect").addEventListener("submit", event => {
    event.preventDefault();
    if ($("probe").disabled) return;
    setHint("");
    checkConnection(true);
  });
  $("port").addEventListener("input", () => {
    ++probeRevision;
    checking = false;
    connectionState("待检查", portNumber() ? "测试连接后会保存本机端口。" : "端口请输入 1 到 65535 之间的整数。");
  });
  $("local-only").addEventListener("change", async () => {
    paintScope();
    setHint("");
    try {
      await chrome.storage.local.set({ localOnly: $("local-only").checked });
    } catch {
      if (!busy) setHint("本次选择已生效，浏览器未能保存处理范围。");
    }
  });
  const modeButtons = [...document.querySelectorAll(".mode")];
  for (const [index, button] of modeButtons.entries()) {
    button.addEventListener("click", async () => {
      if (busy) return;
      selected = true;
      mode = button.dataset.mode;
      paintModes();
      try {
        await chrome.storage.local.set({ mode });
      } catch {
        if (!busy) setHint("已切换显示方式，浏览器未能保存偏好。");
      }
    });
    button.addEventListener("keydown", (event) => {
      if (busy) return;
      const last = modeButtons.length - 1;
      const to = {
        ArrowLeft: index === 0 ? last : index - 1,
        ArrowRight: index === last ? 0 : index + 1,
        Home: 0,
        End: last,
      };
      if (!Object.hasOwn(to, event.key)) return;
      event.preventDefault();
      const next = modeButtons[to[event.key]];
      next.focus();
      next.click();
    });
  }
  try {
    const stored = await chrome.storage.local.get({ mode: "translation", port: 60828, localOnly: true });
    $("port").value = stored.port ?? 60828;
    $("local-only").checked = stored.localOnly !== false;
    if (!selected) mode = stored.mode === "bilingual" ? "bilingual" : "translation";
  } catch {
    setHint("浏览器未能读取偏好，本次使用默认端口和仅本机处理。");
  }
  loaded = true;
  paintModes();
  paintScope();
  checkConnection();
  if (revision === 0) resumePage(revision);
  document.documentElement.dataset.ready = "true";
});
