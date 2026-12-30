"use strict";

// Keep all requests in the extension worker. A tab cannot supply a URL, call
// another API route, choose an engine or attach credentials.
const CHECK = "ribotran-page-check";
const TRANSLATE = "ribotran-page";
const STOP = "ribotran-page-stop";
const inFlight = new Map();

async function request(url, controller, payload) {
  const timer = setTimeout(() => controller.abort(), payload ? 5 * 60 * 1000 : 3500);
  try {
    const options = {
      cache: "no-store", credentials: "omit", redirect: "error", signal: controller.signal,
    };
    if (payload) {
      options.method = "POST";
      options.headers = { "Content-Type": "application/json" };
      options.body = JSON.stringify(payload);
    }
    const response = await fetch(url, options);
    let body;
    try {
      body = await response.json();
    } catch (error) {
      if (error.name !== "SyntaxError") throw error;
    }
    return { ok: response.ok, status: response.status, body };
  } finally {
    clearTimeout(timer);
  }
}

async function handleRequest({ type, port = 60828, texts, localOnly }, controller) {
  if (!Number.isInteger(port) || port < 1 || port > 65535) {
    return { ok: false, disconnected: true, message: "端口请输入 1 到 65535 之间的整数。" };
  }
  if (type === TRANSLATE && (!Array.isArray(texts) || !texts.length || texts.some(text => typeof text !== "string"))) {
    return { ok: false, message: "没有可翻译的文字。" };
  }
  const base = "http://127.0.0.1:" + port;
  // A different app could have taken this port since the popup was opened.
  // Verify the public identity again before sending each batch of page text.
  let identity;
  try {
    identity = await request(base + "/", controller);
  } catch (error) {
    return { ok: false, disconnected: true, message: error.name === "AbortError"
      ? `连接端口 ${port} 超时，请检查服务状态后重试。`
      : `无法连接端口 ${port}，请确认 RiboTran 已启动。` };
  }
  if (!identity.ok || identity.body?.code !== 200 || identity.body.data !== "RiboTran") {
    return { ok: false, disconnected: true, message: `端口 ${port} 的响应与 RiboTran 不符，请核对端口。` };
  }
  if (type === CHECK) return { ok: true };
  if (controller.signal.aborted) return { ok: false, cancelled: true };

  const payload = { texts };
  // Only an explicit opt-out delegates the decision to desktop settings.
  if (localOnly !== false) payload.local_only = true;
  try {
    const { ok, status, body } = await request(base + "/page_translate", controller, payload);
    if (ok && body?.code === 200) {
      if (Array.isArray(body.data) && body.data.length === texts.length && body.data.every(text => typeof text === "string")) {
        return { ok: true, data: body.data };
      }
      return { ok: false, message: "译文与段落对应不上，请重新翻译。" };
    }
    const message = typeof body?.message === "string" ? body.message : "";
    if (message.includes("仅限本机")) {
      return { ok: false, message: "当前仅限本机处理。请在 RiboTran「设置 → 翻译」选择本机服务后重试。" };
    }
    if ([401, 403].includes(status) || [401, 403].includes(body?.code)) {
      return { ok: false, message: "桌面端拒绝了扩展请求，请检查 RiboTran 和扩展的版本及连接设置。" };
    }
    return { ok: false, message: message || "请检查 RiboTran 的默认翻译服务，确认可用后重试。" };
  } catch (error) {
    if (error.name === "AbortError") {
      return { ok: false, message: "翻译等待已超过五分钟，请检查默认翻译服务后重试。" };
    }
    return { ok: false, disconnected: true, message: "与 RiboTran 的连接中断，请重新测试连接。" };
  }
}

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  // Only the sending document can stop its batch. Closing the popup leaves
  // the page in charge. A stop during the identity probe withholds its text.
  const key = sender.documentId ?? sender.tab?.id;
  if (message?.type === STOP) {
    inFlight.get(key)?.abort();
    inFlight.delete(key);
    sendResponse({ ok: true });
    return false;
  }
  if (message?.type !== CHECK && message?.type !== TRANSLATE) return false;
  const controller = new AbortController();
  const tracked = message.type === TRANSLATE && key !== undefined;
  if (tracked) {
    inFlight.get(key)?.abort();
    inFlight.set(key, controller);
  }
  handleRequest(message, controller).then(result => {
    if (tracked) {
      if (inFlight.get(key) === controller) inFlight.delete(key);
      else result = { ok: false, cancelled: true };
    }
    sendResponse(result);
  });
  return true;
});
