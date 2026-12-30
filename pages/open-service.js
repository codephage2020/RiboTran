"use strict";

// Used by the bundled console and the public playground. No cookies, redirects,
// persistent tokens or automatic retries. A tool can invoke a billable provider.
const RiboService = (() => {
  function address(port) {
    if (!/^\d{1,5}$/.test(port) || Number(port) < 1 || Number(port) > 65535) {
      throw new Error("请填写 1 到 65535 之间的端口号。");
    }
    return new URL("http://127.0.0.1:" + port).origin;
  }

  function failure(message, status, code) {
    return Object.assign(new Error(message), { status, code });
  }

  function payload(body) {
    if (!body || typeof body !== "object" || Array.isArray(body)) {
      throw new Error("请填写 JSON 对象，例如 {\"text\":\"apple\"}。");
    }
    const text = JSON.stringify(body);
    if (new Blob([text]).size > 16 * 1024 * 1024) throw new Error("请求超过 16 MiB，请缩小图片或拆分文档。");
    return text;
  }

  function isOCR(path) {
    return /^\/(?:v1\/)?ocr_(?:recognize|translate)$/.test(path);
  }

  function timeoutSeconds(path) {
    // A new installation can spend several minutes preparing system OCR.
    if (path === "/") return 4;
    return isOCR(path) ? 240 : 90;
  }

  function pendingMessage(path, body) {
    return isOCR(path) && body.service === "system"
      ? "正在识别图片，首次使用系统识别可能需要几分钟。"
      : "正在等待响应…";
  }

  function localURL(base, path) {
    const url = new URL(path, base);
    if (url.origin !== base || url.protocol !== "http:" ||
        !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)) {
      throw new Error("请使用 RiboTran 的本机地址。");
    }
    return url;
  }

  function agentPrompt(base, auth) {
    const guide = localURL(base, "/skill.md");
    const access = auth
      ? "本机已开启访问保护，请从环境变量 RIBOTRAN_TOKEN 读取 Bearer 令牌，仅向已确认的本机服务发送，避免输出令牌。"
      : "";
    return `请用本机 RiboTran 完成我的任务。先确认 GET ${base}/ 返回的 data 为 RiboTran，再读取 ${guide.href} 了解工具和用法。${access}`
      + '仅在本机处理，保留原文件。工具请求使用 "local_only": true。按用途跟随 RiboTran 的默认服务，省略 service 和 translate_service。外发或写入生词本前，先说明内容和去向，等我确认。若我只发了这条说明，请用离线词典 ecdict 查 apple 并告诉我释义。';
  }

  async function request({ base, token, embedded, signal }, path, body) {
    const url = localURL(base, path);
    const headers = {};
    if (body !== undefined) headers["Content-Type"] = "application/json";
    if (token && path !== "/") {
      if (!/^[\x21-\x7e]+$/.test(token)) throw new Error("请检查访问令牌，使用连续的半角可见字符。");
      headers.Authorization = "Bearer " + token;
    }
    if (embedded) headers["X-RiboTran-Console"] = "1";
    const controller = new AbortController();
    const cancel = () => controller.abort();
    const timer = setTimeout(cancel, timeoutSeconds(path) * 1000);
    signal?.addEventListener("abort", cancel, { once: true });
    try {
      if (signal?.aborted) cancel();
      const res = await fetch(url, {
        method: body === undefined ? "GET" : "POST", headers,
        body: body === undefined ? undefined : payload(body),
        signal: controller.signal, redirect: "error", credentials: "omit", cache: "no-store"
      });
      const type = res.headers.get("content-type")?.split(";")[0].trim();
      if (res.ok && ["audio/wav", "audio/mpeg", "image/png"].includes(type)) {
        const blob = await res.blob();
        if (!blob.size) throw failure("服务返回了空文件，请检查服务设置。", res.status);
        return { status: res.status, blob };
      }
      if (type !== "application/json") {
        throw failure("返回内容与 RiboTran 接口不符，请核对端口。", res.status);
      }
      const json = await res.json();
      if (res.ok && path === "/openapi.json" && json?.openapi) return { status: res.status, json };
      // Some legacy routes carry an error code in a successful HTTP response.
      if (!res.ok || json?.code !== 200 || !Object.hasOwn(json, "data")) {
        throw failure(json?.message || "请核对端口与请求参数。", res.status, json?.code);
      }
      return { status: res.status, json };
    } catch (error) {
      if (signal?.aborted) throw error;
      if (controller.signal.aborted) throw new Error("等待响应超时，请检查本机服务和模型运行状态。");
      if (error instanceof TypeError) throw failure("无法连接 RiboTran，请检查桌面端、端口和网页访问权限。", 0);
      throw error;
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener("abort", cancel);
    }
  }

  function defaultService(catalog, path, field = "service") {
    if (path === "/lookup") {
      const id = Object.hasOwn(catalog, "lookup_default") ? catalog.lookup_default : "ecdict";
      return catalog.translate?.find(item => item.id === id);
    }
    if (field === "translate_service") return catalog.translate?.find(item => item.default);
    if (path === "/tts") return catalog.tts?.find(item => item.default);
    if (path === "/ocr_recognize" || path === "/ocr_translate") return catalog.ocr?.find(item => item.default);
    if (["/action", "/explain", "/rewrite", "/reply"].includes(path)) {
      return catalog.writing?.find(item => path === "/action" ? item.default : item.assistant_default);
    }
    return catalog.translate?.find(item => item.default);
  }

  function localExample(entry, catalog) {
    const args = structuredClone(entry.example);
    for (const key of ["service", "translate_service"]) {
      if (!args[key]) continue;
      const preferred = defaultService(catalog, entry.path, key);
      if (!preferred?.local || (entry.path !== "/lookup" && preferred.id.endsWith("dict"))) continue;
      if (preferred.id === "qrcode") {
        const sample = catalog.endpoints?.find(item => item.path === "/qr")?.example?.image_base64;
        if (!sample) continue;
        args.image_base64 = sample;
      }
      if (entry.path === "/tts" && preferred.id === "phonon") {
        args.text = "Good morning.";
        args.lang = "en";
      }
      args[key] = preferred.id;
    }
    return args;
  }

  function filename(type) {
    return { "audio/wav": "speech.wav", "audio/mpeg": "speech.mp3", "image/png": "card.png" }[type];
  }

  async function fileArgs(file, document = false) {
    const ext = file.name.split(".").pop().toLowerCase();
    const limit = document ? 8 : 11;
    if (!file.size || file.size > limit * 1024 * 1024) {
      throw new Error(`请选择有内容且不超过 ${limit} MiB 的文件。`);
    }
    if (document ? !["md", "markdown", "txt", "srt", "vtt", "docx", "epub", "pdf"].includes(ext)
                 : !["png", "jpg", "jpeg"].includes(ext)) {
      throw new Error(document ? "支持 MD、TXT、SRT、VTT、DOCX、EPUB 和 PDF。" : "请选择 PNG 或 JPEG 图片。");
    }
    const data = await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result.split(",")[1]);
      reader.onerror = () => reject(new Error("文件读取失败，请重新选择。"));
      reader.readAsDataURL(file);
    });
    return document ? { content: data, format: ext, encoding: "base64" } : { image_base64: data };
  }

  // Only pass a boolean for auth. Copied snippets must never contain a live access token.
  function snippet(format, { base, auth, path, name, response, defaultVoice }, body) {
    if (!/^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d{1,5})?$/.test(base) ||
        !/^\/(?:v1\/)?[a-z_]+$/.test(path)) throw new Error("接口地址无效。");
    const url = base + path;
    const text = payload(body);
    const pretty = () => JSON.stringify(body, null, 2);
    const output = response === "audio" ? ((body.service || defaultVoice) === "lingva" ? "speech.mp3" : "speech.wav")
      : response === "image/png" ? "card.png" : "";
    if (format === "json") return pretty();
    if (format === "mcp") return JSON.stringify({ name, arguments: body }, null, 2);
    if (format === "python") {
      return [
        "import json" + (auth ? ", os" : ""),
        "from urllib.request import Request, urlopen",
        output ? "from pathlib import Path" : false, "",
        `data = '${text.replaceAll("\\", "\\\\").replaceAll("'", "\\'")}'.encode("utf-8")`,
        'headers = {"Content-Type": "application/json"}',
        auth && 'headers["Authorization"] = "Bearer " + os.environ["RIBOTRAN_TOKEN"]',
        `with urlopen(Request("${url}", data, headers), timeout=${timeoutSeconds(path)}) as res:`,
        output ? `    Path("${output}").write_bytes(res.read())` : '    print(json.load(res)["data"])'
      ].filter(line => line !== false && line !== undefined).join("\n");
    }
    if (format === "node") {
      return [
        output && 'import { writeFile } from "node:fs/promises";',
        `const res = await fetch("${url}", {`,
        '  method: "POST", redirect: "error",',
        '  headers: { "Content-Type": "application/json"' +
          (auth ? ', Authorization: "Bearer " + process.env.RIBOTRAN_TOKEN' : "") + " },",
        `  body: JSON.stringify(${pretty().replaceAll("\n","\n  ")})`,
        "});",
        'if (!res.ok) throw new Error((await res.json()).message);',
        output ? `await writeFile("${output}", new Uint8Array(await res.arrayBuffer()));` : "console.log((await res.json()).data);"
      ].filter(Boolean).join("\n");
    }
    if (format === "powershell") {
      return [
        `$json = @'\n${pretty()}\n'@`,
        "$body = [Text.Encoding]::UTF8.GetBytes($json)",
        auth && '$headers = @{Authorization = "Bearer $env:RIBOTRAN_TOKEN"}',
        `Invoke-RestMethod -Method Post -Uri '${url}' -ContentType 'application/json' -Body $body` +
          (auth ? " -Headers $headers" : "") + (output ? ` -OutFile '${output}'` : "")
      ].filter(Boolean).join("\n");
    }
    const args = [
      `curl -fsS '${url}'`,
      "-H 'Content-Type: application/json'",
      auth && '-H "Authorization: Bearer ${RIBOTRAN_TOKEN:?Set RIBOTRAN_TOKEN}"',
      output && `--output '${output}'`,
      // A single-quoted heredoc keeps large payloads out of the process argument list.
      text.length > 8192 ? `--data-binary @- <<'RIBOTRAN_JSON'\n${text}\nRIBOTRAN_JSON`
        : `--data-binary '${pretty().replaceAll("'", "'\\''")}'`
    ];
    return args.filter(Boolean).join(" \\\n  ");
  }

  return { address, agentPrompt, request, pendingMessage, defaultService, localExample, filename, fileArgs, snippet };
})();

if (typeof module !== "undefined") module.exports = RiboService;
