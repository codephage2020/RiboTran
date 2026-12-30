// The page talks to this worker rather than to 127.0.0.1 directly: a page's own
// Content-Security-Policy can forbid a content script's fetch, but not the extension's.

const ENDPOINT = "http://127.0.0.1:60828/page_translate";
const TIMEOUT = 5 * 60 * 1000;
const CONNECT_ERROR =
  "连不上 RiboTran。请确认应用已打开，在「设置 → 开放服务」开启服务，且端口为 60828。";

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message?.type !== "ribotran-page") {
    return false;
  }
  if (!Array.isArray(message.texts) || message.texts.length === 0) {
    sendResponse({ ok: false, message: "没有可翻译的文字。" });
    return false;
  }
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), TIMEOUT);
  const payload = { texts: message.texts };
  if (message.to) {
    payload.to = message.to;
  }
  fetch(ENDPOINT, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
    signal: controller.signal,
  })
    .then(async (response) => {
      let body = null;
      try {
        body = await response.json();
      } catch {
        // Non-JSON response (e.g. another service listening on port 60828).
      }
      if (response.ok && body?.code === 200 && Array.isArray(body.data)) {
        sendResponse({ ok: true, data: body.data });
      } else if (body?.message) {
        sendResponse({ ok: false, message: body.message });
      } else {
        sendResponse({ ok: false, message: response.ok ? "翻译失败" : CONNECT_ERROR });
      }
    })
    .catch((error) => {
      sendResponse({
        ok: false,
        message:
          error?.name === "AbortError"
            ? "RiboTran 在五分钟内没有返回，请稍后重试。"
            : CONNECT_ERROR,
      });
    })
    .finally(() => clearTimeout(timer));
  return true;
});
