const API = "http://127.0.0.1:60828/";
const CONNECT_TIMEOUT = 3500;
const DISCONNECTED_HINT = "请打开 RiboTran，在「设置 → 开放服务」开启服务并确认端口为 60828。";

const $ = (id) => document.getElementById(id);
let mode = "translation";
let busy = false;
let revision = 0;
let stopWaiting;

function paintModes() {
  for (const button of document.querySelectorAll(".mode")) {
    button.setAttribute("aria-pressed", String(button.dataset.mode === mode));
  }
}

function setHint(text) {
  $("hint").textContent = text;
}

function setConnected(connected) {
  $("state").textContent = connected ? "已连接" : "未连接";
  $("state").classList.toggle("on", connected);
}

function setBusy(value) {
  // Reopening the popup polls the same job every 400 ms. Keep its animation running.
  if (busy && value) return;
  busy = value;
  stopWaiting?.();
  stopWaiting = undefined;
  for (const button of document.querySelectorAll(".mode")) {
    button.disabled = value;
  }
  $("go").disabled = value;
  $("go").querySelector("span").textContent = value ? "翻译中" : "翻译此页";
  if (value) {
    setHint("译文会逐段显示。");
    stopWaiting = ribotranWait(dots => $("go").prepend(dots));
  }
  $("go").setAttribute("aria-busy", String(value));
  $("restore").querySelector("span").textContent = value ? "停止并还原" : "还原原文";
}

async function checkConnection() {
  const startedAt = revision;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), CONNECT_TIMEOUT);
  try {
    const response = await fetch(API, { cache: "no-store", signal: controller.signal });
    const body = await response.json();
    if (body?.code !== 200 || body.data !== "RiboTran") {
      throw new Error();
    }
    setConnected(true);
  } catch {
    setConnected(false);
    if (!busy && revision === startedAt) {
      setHint(DISCONNECTED_HINT);
    }
  } finally {
    clearTimeout(timer);
  }
}

class PageError extends Error {}

async function activeTab(action = "翻译") {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (!tab?.id) {
    throw new PageError("找不到当前标签页");
  }
  if (!/^https?:/.test(tab.url || "")) {
    throw new PageError(`请打开普通网页后再${action}。`);
  }
  return tab;
}

function showResult(response) {
  if (response?.cancelled) return;
  if (response?.ok) {
    setConnected(true);
    setHint(`已翻译 ${response.count} 段。`);
  } else {
    setHint(response?.message || "翻译失败");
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
      mode = state.mode;
      paintModes();
      setBusy(true);
      setTimeout(() => resumePage(ticket), 400);
    } else {
      const wasBusy = busy;
      setBusy(false);
      if (state?.result) showResult(state.result);
      else if (state === null && wasBusy) setHint("已还原原文。");
    }
  } catch {
    // New tabs have no content script until the first translation.
    if (ticket === revision && busy) {
      setBusy(false);
      setHint("页面已切换，请重新翻译。");
    }
  }
}

async function translatePage() {
  if (busy) {
    return;
  }
  const ticket = ++revision;
  setBusy(true);
  try {
    const tab = await activeTab("翻译");
    await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      files: ["waiting.js", "content.js"],
    });
    const response = await chrome.tabs.sendMessage(tab.id, {
      type: "ribotran-page-translate",
      mode,
    });
    if (ticket === revision) showResult(response);
  } catch (error) {
    if (ticket === revision) {
      setHint(error instanceof PageError ? error.message : "当前页面受浏览器限制，无法翻译。");
    }
  } finally {
    if (ticket === revision) setBusy(false);
  }
}

async function restorePage() {
  if ($("restore").disabled) {
    return;
  }
  const ticket = ++revision;
  $("restore").disabled = true;
  try {
    const tab = await activeTab("操作");
    await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      files: ["waiting.js", "content.js"],
    });
    const response = await chrome.tabs.sendMessage(tab.id, { type: "ribotran-page-restore" });
    if (!response?.ok) {
      throw new Error();
    }
    if (ticket === revision) setHint("已还原原文。");
  } catch (error) {
    if (ticket === revision) {
      setHint(error instanceof PageError ? error.message : "当前页面无法还原，请刷新页面。");
    }
  } finally {
    $("restore").disabled = false;
    if (ticket === revision) setBusy(false);
  }
}

document.addEventListener("DOMContentLoaded", async () => {
  // Storage may wake up after a user has already picked a mode. Bind the
  // controls immediately and never replace a newer choice with a stale read.
  let selected = false;
  $("go").addEventListener("click", translatePage);
  $("restore").addEventListener("click", restorePage);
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
  checkConnection();
  resumePage(revision);
  try {
    const stored = await chrome.storage.local.get({ mode: "translation" });
    if (!selected && !busy && revision === 0) {
      mode = stored.mode === "bilingual" ? "bilingual" : "translation";
      paintModes();
    }
  } catch {
    // Keep the visible choice usable even if profile storage is unavailable.
  } finally {
    document.documentElement.dataset.ready = "true";
  }
});
