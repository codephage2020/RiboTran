"use strict";

const $ = id => document.getElementById(id);
const connection = { base: location.origin, embedded: true, token: "" };
const groups = [
  ["文字与词典", ["lookup", "detect", "translate", "page_translate", "compare"]],
  ["写作", ["action", "explain", "rewrite", "reply"]],
  ["图片与文档", ["ocr_recognize", "ocr_translate", "qr", "document_translate"]],
  ["语音与分享", ["tts", "card"]],
  ["接入", ["services"]]
];
const labels = {
  text: "原文", result: "译文", texts: "段落", from: "原文语言", to: "目标语言", lang: "朗读语言",
  service: "服务", translate_service: "翻译服务", services: "对照引擎", action: "写作动作",
  draft: "已有译文", source: "来信原文（仅本机模型参考）", selection: "选词", style: "改写风格", instruction: "改写要求", content: "文档内容",
  format: "文件格式", bilingual: "双语对照导出", image_base64: "图片", check: "检查本机模型与声线"
};
const onlyLocal = new Set(["/detect", "/qr", "/card", "/services"]);
const options = { brief: "精简", formal: "正式", casual: "口语", custom: "自定义" };
const windows = /Win/.test(navigator.platform);
const shortcut = /Mac/.test(navigator.platform) ? "⌘" : "Ctrl + ";
const drafts = new Map();
let catalog, tools, tool, args, pending, feedback, mediaURL;
let readingFile = null;
let code = "", result = "", original = "", fileName = "";

function element(tag, text, className) {
  const el = document.createElement(tag);
  if (text !== undefined) el.textContent = text;
  if (className) el.className = className;
  return el;
}

function notify(message) {
  $("feedback").textContent = message;
  clearTimeout(feedback);
  feedback = setTimeout(() => { $("feedback").textContent = ""; }, 2600);
}

async function copy(text, message = "已复制到剪贴板") {
  try {
    await navigator.clipboard.writeText(text);
    notify(message);
  } catch {
    notify("复制失败，请检查浏览器的剪贴板权限。");
  }
}

function abort() {
  pending?.abort();
  pending = null;
  $("run").hidden = false;
  $("stop").hidden = true;
}

function output(showResult) {
  $("code-tab").setAttribute("aria-pressed", !showResult);
  $("result-tab").setAttribute("aria-pressed", showResult);
  $("code-view").hidden = showResult;
  $("result-view").hidden = !showResult;
  $("copy-output").querySelector("span").textContent = showResult ? "复制结果" : "复制代码";
  $("copy-output").disabled = showResult ? !result && !original : !code;
}

function clearResult() {
  abort();
  original = result = "";
  if (mediaURL) URL.revokeObjectURL(mediaURL);
  mediaURL = null;
  $("save").removeAttribute("href");
  $("preview").replaceChildren();
  $("recovery").replaceChildren();
  $("preview").className = "";
  $("response").textContent = "";
  $("raw").textContent = "查看 JSON";
  $("result-tab").disabled = $("raw").hidden = $("save").hidden = $("response").hidden = true;
  $("preview").hidden = false;
  output(false);
}

function status(text, kind) {
  $("status").textContent = text;
  $("status").className = kind;
  $("result-tab").disabled = false;
  output(true);
}

function problem(message = "") {
  $("problem").textContent = message;
  $("problem").hidden = !message;
}

function disconnected(message, needsToken) {
  clearResult();
  connection.token = "";
  $("token").value = "";
  $("address").classList.remove("connected");
  $("workspace").hidden = $("handoff").hidden = $("spec").hidden = $("lock").hidden = true;
  $("gate").hidden = false;
  $("connection").textContent = needsToken ? "输入访问令牌" : "暂时无法连接";
  $("reason").textContent = message;
  $("auth").hidden = !needsToken;
  $("retry").hidden = needsToken;
  if (needsToken) $("token").focus();
}

function requestError(error) {
  if (error.status === 401) {
    const prefix = connection.token ? "令牌已失效或填写有误。" : "";
    disconnected(prefix + "在「开放服务 → 连接与安全」复制已保存的令牌。令牌仅在本页内存中使用。", true);
    return true;
  }
  return false;
}

async function connect() {
  clearResult();
  const task = pending = new AbortController();
  $("workspace").inert = true;
  $("refresh-tools").disabled = $("auth").querySelector("button").disabled = true;
  $("run").disabled = true;
  try {
    const { json } = await RiboService.request({ ...connection, signal: task.signal }, "/v1/services", {});
    if (pending !== task) return;
    catalog = json.data;
    tools = catalog.endpoints.filter(entry => entry.path !== "/collect");
    $("gate").hidden = true;
    $("workspace").hidden = $("handoff").hidden = $("spec").hidden = false;
    $("lock").hidden = !connection.token;
    $("token").value = "";
    $("address").classList.add("connected");
    $("query").value = "";
    buildMenu();
    const next = tools.find(entry => entry.path === "/" + location.hash.slice(1))
      || tools.find(entry => entry.path === "/lookup");
    selectTool(next);
  } catch (error) {
    if (pending === task && !requestError(error)) disconnected(error.message, false);
  } finally {
    if (pending === task) pending = null;
    $("refresh-tools").disabled = $("auth").querySelector("button").disabled = false;
    $("workspace").inert = false;
  }
}

function buildMenu() {
  $("tool-choice").replaceChildren();
  $("tools").replaceChildren();
  const filter = $("query").value.trim().toLowerCase();
  for (const [title, ids] of groups) {
    const group = element("optgroup");
    group.label = title;
    const buttons = [];
    for (const id of ids) {
      const entry = tools.find(item => item.path === "/" + id);
      if (!entry) continue;
      group.append(new Option(entry.label, entry.path));
      if (![entry.path, entry.name, entry.label].some(text => text.includes(filter))) continue;
      const button = element("button", entry.label);
      button.title = entry.path;
      button.dataset.path = entry.path;
      button.setAttribute("aria-current", entry.path === tool?.path);
      button.onclick = () => {
        if (entry.path !== tool?.path) selectTool(entry);
        if (filter) {
          $("query").value = "";
          buildMenu();
          $("tools").querySelector('[aria-current="true"]')?.focus({ preventScroll: true });
        }
      };
      buttons.push(button);
    }
    $("tool-choice").append(group);
    if (buttons.length) $("tools").append(element("h2", title), ...buttons);
  }
  if (tool) $("tool-choice").value = tool.path;
  if (!$("tools").childElementCount) $("tools").append(element("p", "换个名称或接口路径试试。"));
}

function selectTool(entry, reset = false) {
  if (reset) drafts.delete(entry.path);
  else if (tool) drafts.set(tool.path, {
    args, fileName, local: $("local").checked, json: $("json").hidden ? null : $("json").value
  });
  readingFile = null;
  clearResult();
  tool = entry;
  $("json").hidden = true;
  history.replaceState(null, "", "#" + tool.path.slice(1));
  document.title = tool.label + " · RiboTran 开放服务";
  $("title").textContent = tool.label;
  $("summary").textContent = tool.summary;
  $("tool-name").textContent = tool.name;
  $("tool-choice").value = tool.path;
  $("endpoint").querySelector("code").textContent = "/v1" + tool.path;
  $("tools").querySelectorAll("button").forEach(button => {
    button.setAttribute("aria-current", button.dataset.path === tool.path);
  });
  const draft = drafts.get(tool.path);
  if (draft) {
    args = draft.args;
    fileName = draft.fileName;
  } else {
    args = RiboService.localExample(tool, catalog);
    fileName = "";
  }
  $("local").disabled = onlyLocal.has(tool.path) && tool.path !== "/services";
  $("local").checked = draft?.local ?? args.local_only;
  mode(draft?.json != null, draft?.json);
}

function mode(json, restored) {
  problem();
  if (json) {
    $("json").value = restored ?? JSON.stringify(args, null, 2);
  } else if (!$("json").hidden) {
    try {
      const next = current(true);
      if (args.image_base64 !== next.image_base64 || args.content !== next.content) fileName = "";
      args = next;
    } catch (error) { problem(error.message); return; }
  }
  readingFile = null;
  $("form-tab").setAttribute("aria-pressed", !json);
  $("json-tab").setAttribute("aria-pressed", json);
  $("json").hidden = !json;
  $("fields").hidden = json;
  if (!json) renderForm();
  updateCode();
}

function parseJSON() {
  let body;
  try { body = JSON.parse($("json").value); }
  catch { throw new Error("JSON 格式有误，请检查引号、逗号和括号。"); }
  if (!body || typeof body !== "object" || Array.isArray(body)) throw new Error("请输入 JSON 对象。");
  if (body.local_only !== undefined && body.local_only !== $("local").checked) {
    throw new Error("local_only 与下方选择不同，请用「仅本机处理」切换范围。");
  }
  return { ...body, local_only: $("local").checked };
}

function current(editing = false) {
  const body = $("json").hidden ? args : parseJSON();
  const { properties, required } = tool.inputSchema;
  if (!editing) for (const name of required) {
    if (!Object.hasOwn(body, name)) throw new Error("请填写" + labels[name] + "（" + name + "）。");
  }
  for (const [name, value] of Object.entries(body)) {
    if (!Object.hasOwn(properties, name)) throw new Error("请移除未知参数 " + name + "。");
    const field = properties[name], label = labels[name] || name;
    if (field.type === "array") {
      if (!Array.isArray(value) || value.some(item => typeof item !== "string")) throw new Error(label + "应为字符串数组。");
      if (name === "services" && value.length > field.maxItems) throw new Error("对照翻译最多选择四个引擎。");
      if (editing) continue;
      if (value.length < field.minItems || value.length > field.maxItems) {
        throw new Error(`${label}需要 ${field.minItems} 到 ${field.maxItems} 项。`);
      }
      if (field.items.minLength && value.some(item => !item.trim())) throw new Error("请选好每个对照引擎。");
      if (field.items.maxLength && value.some(text => Array.from(text).length > field.items.maxLength)) {
        throw new Error(`每段最多 ${field.items.maxLength} 个字符。`);
      }
      if (field.uniqueItems && new Set(value).size !== value.length) throw new Error("请选择不同的翻译引擎。");
    } else if (typeof value !== field.type || (!editing && field.type === "string" && !value.trim())) {
      throw new Error(`请检查${label}（${name}）。`);
    } else if (!editing && field.maxLength && Array.from(value).length > field.maxLength) {
      throw new Error(`${label}最多 ${field.maxLength} 个字符。`);
    } else if (field.enum && !field.enum.includes(value)) {
      throw new Error(`${label} 可选 ${field.enum.join("、")}。`);
    }
  }
  if (editing) return body;
  if (body.instruction && body.style && body.style !== "custom") throw new Error("使用改写要求时请选择「自定义」。");
  if (body.style === "custom" && !body.instruction) throw new Error("请填写改写要求。");
  if (body.selection && !body.text.includes(body.selection)) throw new Error("选词需与原文中的短语完全一致。");
  if (binaryDocument(body) && body.encoding === "utf8") {
    throw new Error("请上传文件，或在 JSON 中将 encoding 设为 base64 并填入编码后的内容。");
  }
  if (body.local_only) {
    for (const key of ["service", "translate_service", "services"]) {
      if (!body[key]) {
        if (properties[key] && key !== "services" && tool.path !== "/reply" &&
            RiboService.defaultService(catalog, tool.path, key)?.local === false) {
          throw new Error("桌面默认服务在外部。请指定本机服务，或确认处理范围后关闭「仅本机处理」。");
        }
        continue;
      }
      const ids = key === "services" ? body[key] : [body[key]];
      if (!ids.every(id => serviceList(key).some(item => item.id === id && item.local))) {
        throw new Error("请选择本机服务，或确认处理范围后关闭「仅本机处理」。");
      }
    }
  }
  return body;
}

function serviceList(key) {
  if (key === "translate_service") return catalog.translate;
  switch (tool.path) {
    case "/lookup": return catalog.translate.filter(item => catalog.dictionaries.includes(item.id));
    case "/tts": return catalog.tts;
    case "/ocr_recognize": case "/ocr_translate": return catalog.ocr;
    case "/action": case "/explain": case "/rewrite": case "/reply": return catalog.writing;
    default: return catalog.translate;
  }
}

function choices(key, field) {
  if (["service", "translate_service", "services"].includes(key)) {
    return serviceList(key).filter(item => !$("local").checked || item.local)
      .map(item => [item.id, `${item.name} · ${item.id}${item.local ? "" : "（外部）"}`]);
  }
  if (key === "action") return catalog.actions.map(item => [item.id, item.name + " · " + item.id]);
  if (key === "format") return field.enum.filter(ext => !["docx", "epub", "pdf"].includes(ext)).map(ext => [ext, ext.toUpperCase()]);
  return field.enum?.map(value => [value, options[value] || value.toUpperCase()]);
}

function fieldLabel(key) {
  if (key !== "text") return labels[key];
  return { "/lookup":"英文单词", "/tts":"朗读内容", "/reply":"回复大意或意图", "/rewrite":"待改写文字" }[tool.path] || labels.text;
}

function control(key, field, required) {
  const value = args[key];
  const list = choices(key, field);
  let input;
  if (list) {
    input = element("select");
    if (!required) {
      const service = ["service", "translate_service"].includes(key)
        ? RiboService.defaultService(catalog, tool.path, key) : null;
      const preset = new Option(service ? "默认 · " + service.name + (service.local ? "" : "（外部）") : "使用默认值", "");
      if (tool.path !== "/reply") preset.disabled = $("local").checked && service?.local === false;
      input.append(preset);
    }
    for (const [id, label] of list) input.append(new Option(label, id));
    if (value && !list.some(([id]) => id === value)) input.append(new Option(value + "（请重新选择）", value));
    input.value = value ?? "";
  } else if (field.type === "boolean") {
    input = element("input");
    input.type = "checkbox";
    input.checked = value === true;
  } else {
    const large = ["text", "content", "draft", "source", "instruction", "texts", "result"].includes(key) && tool.path !== "/lookup";
    input = element(large ? "textarea" : "input");
    if (large) input.rows = key === "text" || key === "texts" || key === "content" ? 4 : 2;
    input.value = Array.isArray(value) ? value.join("\n") : value ?? "";
    if (["from", "to", "lang"].includes(key)) input.setAttribute("list", "languages");
    input.placeholder = { from:"自动识别", to:tool.path === "/lookup" ? "简体中文" : "默认语言方向", lang:"自动识别", texts:"每行一段" }[key] || "";
  }
  input.id = "arg-" + key;
  input.oninput = () => {
    if (field.type === "boolean") args[key] = input.checked;
    else if (!input.value.trim() && !required) delete args[key];
    else if (key === "texts") args[key] = input.value.split("\n");
    else args[key] = input.value;
    if (key === "style") {
      if (args.style !== "custom") delete args.instruction;
      renderForm();
      $("arg-style").focus();
    }
    changed();
  };
  return input;
}

function comparison(field) {
  const group = element("div", undefined, "field comparison");
  group.setAttribute("role", "group");
  group.setAttribute("aria-label", labels.services);
  const title = element("span", labels.services);
  title.append(element("small", `services · 按顺序选择 ${field.minItems} 到 ${field.maxItems} 项`));
  group.append(title);
  const list = choices("services", field);
  const values = args.services || [];
  function change(next, focus) {
    args.services = next;
    renderForm();
    changed();
    $("arg-services-" + focus)?.focus({ preventScroll: true });
  }
  for (let i = 0; i < Math.max(values.length, field.minItems); i++) {
    const row = element("div", undefined, "engine");
    const input = element("select");
    input.id = "arg-services-" + i;
    input.setAttribute("aria-label", `对照引擎 ${i + 1}`);
    const value = values[i];
    const prompt = new Option("选择翻译引擎", "");
    prompt.disabled = true;
    input.append(prompt);
    for (const [id, name] of list) {
      const option = new Option(name, id);
      option.disabled = id !== value && values.includes(id);
      input.append(option);
    }
    if (value && !list.some(([id]) => id === value)) input.append(new Option(value + "（请重新选择）", value));
    input.value = value ?? "";
    input.onchange = () => {
      const next = Array.from({ length: Math.max(values.length, field.minItems) }, (_, j) => values[j] || "");
      next[i] = input.value;
      change(next, i);
    };
    row.append(input);
    if (values.length > field.minItems) {
      const remove = element("button", "移除");
      remove.setAttribute("aria-label", `移除引擎 ${i + 1}`);
      remove.onclick = () => change(values.filter((_, j) => j !== i), Math.max(0, i - 1));
      row.append(remove);
    }
    group.append(row);
  }
  if (values.length < Math.min(field.maxItems, list.length)) {
    const add = element("button", "＋ 添加引擎", "add-engine");
    add.disabled = values.length < field.minItems || values.includes("");
    add.onclick = () => change([...values, ""], values.length);
    group.append(add);
  }
  return group;
}

function binaryDocument(body) {
  return ["docx", "epub", "pdf"].includes(body.format);
}

function fileField(doc) {
  const label = element("label", undefined, "field file");
  const file = element("input");
  file.type = "file";
  file.accept = doc ? ".txt,.md,.markdown,.srt,.vtt,.docx,.epub,.pdf" : ".png,.jpg,.jpeg";
  const caption = doc ? "选择文档 · 最多 8 MiB" : "选择图片 · 最多 11 MiB";
  label.append(element("span", caption, "pick"));
  if (!doc && args.image_base64) {
    const img = element("img");
    img.alt = "待识别的图片";
    const image = args.image_base64;
    if (typeof image === "string" && /^(data:image\/(png|jpeg);base64,)?[a-zA-Z0-9+/]+=*$/.test(image)) {
      img.src = image.startsWith("data:") ? image : "data:image/png;base64," + image;
      label.append(img);
    }
  }
  const hint = element("span", fileName || (doc ? args.encoding === "base64" || binaryDocument(args) ? "已填入文件内容" :
    "可拖入 TXT、MD、SRT、VTT、DOCX、EPUB 或 PDF，也可在下方输入文本。" :
    args.image_base64 === tool.example.image_base64 ? "内置示例图片 · 可拖入文件替换" :
    "可拖入 PNG 或 JPEG 图片"), "hint");
  label.append(file, hint);
  async function load(selected) {
    if (!selected) return;
    const task = readingFile = {};
    clearResult();
    hint.textContent = "正在读取 " + selected.name;
    label.classList.add("busy");
    updateCode();
    try {
      const update = await RiboService.fileArgs(selected, doc);
      if (task !== readingFile) return;
      Object.assign(args, update);
      fileName = selected.name;
      readingFile = null;
      renderForm();
      changed();
    } catch (error) {
      if (task !== readingFile) return;
      readingFile = null;
      renderForm();
      updateCode();
      problem(error.message + " 当前仍保留原来的内容。");
    }
  }
  file.onchange = () => load(file.files[0]);
  label.ondragover = event => event.preventDefault();
  label.ondrop = event => { event.preventDefault(); load(event.dataTransfer.files[0]); };
  return label;
}

function renderForm() {
  const { properties, required } = tool.inputSchema;
  const fields = $("fields");
  fields.replaceChildren();
  if (tool.path === "/document_translate") {
    fields.append(fileField(true));
    if (args.encoding === "base64" || binaryDocument(args)) {
      const edit = element("button", "改为输入文本", "edit-doc");
      edit.onclick = () => {
        readingFile = null;
        fileName = "";
        delete args.encoding;
        args.content = "";
        args.format = "txt";
        renderForm();
        changed();
        $("arg-content").focus();
      };
      fields.append(edit);
    }
  }
  for (const key of ["text","result","texts","image_base64","format","content","selection","draft","source","action",
    "style","instruction","from","to","lang","services","service","translate_service","check"]) {
    if (!properties[key]) continue;
    if (key === "image_base64") { fields.append(fileField(false)); continue; }
    if (key === "services") { fields.append(comparison(properties[key])); continue; }
    if (["content", "format"].includes(key) && (args.encoding === "base64" || binaryDocument(args))) continue;
    if (key === "instruction" && args.style && args.style !== "custom") continue;
    const pair = properties.from && properties.to && ["from", "to"].includes(key);
    const label = element("label", undefined, pair ? "field pair" : "field");
    const title = element("span", fieldLabel(key));
    title.append(element("small", key + (required.includes(key) ? "" : " · 可选")));
    label.append(title, control(key, properties[key], required.includes(key)));
    if (key === "texts") label.append(element("small", "每行一段，空行会保留。"));
    if (key === "text" && tool.path === "/reply") label.append(element("small", "可填 accept、details、later、decline，或写下回复大意。"));
    fields.append(label);
  }
}

// Prepare a new request only. Switching providers never resubmits user data.
function recovery(body) {
  const fixes = $("recovery");
  if (tool.path === "/services" || onlyLocal.has(tool.path)) return;
  const services = ["service", "translate_service"].filter(key => tool.inputSchema.properties[key]);
  if (!services.length && !body.services) return;
  if (body.local_only) {
    const inspect = element("button", "检查本机服务");
    inspect.onclick = () => selectTool(tools.find(entry => entry.path === "/services"));
    fixes.append(inspect);
  }
  if (body.services) return;
  for (const key of services) {
    const service = RiboService.defaultService(catalog, tool.path, key);
    if (!service || service.id === body[key] || (!body[key] && !body.local_only)) continue;
    const label = service.local ? "改用 " + service.name : "切换到外部服务 " + service.name;
    const change = element("button", label);
    change.onclick = () => {
      args = { ...body, [key]: service.id, local_only: body.local_only && service.local };
      $("local").checked = args.local_only;
      if (!$("json").hidden) $("json").value = JSON.stringify(args, null, 2);
      else renderForm();
      changed();
      $("local").scrollIntoView({ block: "nearest" });
      notify("已更新请求。确认处理范围后，点击试运行。");
    };
    fixes.append(change);
  }
}

function shortened(text) {
  if (text.length <= 4096) return text;
  return text.slice(0, 1800) + "\n\n… 预览已折叠，复制可获取完整内容 …\n\n" + text.slice(-240);
}

function updateCode() {
  const language = $("language").value;
  const local = $("local").checked;
  $("notice").textContent = tool.path === "/services"
    ? (local ? "只列出内置本机服务。" : "列出所有已配置服务。")
    : local ? "仅允许内置本机服务处理本次请求。" : "所选服务可能把请求内容发送到外部。";
  const hints = {
    mcp: "复制到 tools/call 的 params。MCP 配置可在「接入与权限 → 更多接入方式」复制。" +
      (!local ? "使用外部服务时，MCP 进程需要 --allow-remote。" : ""),
    json: "这是完整的 POST 请求体，编码为 UTF-8。",
    python: "使用 Python 3 标准库。",
    node: "使用 Node.js 18+，保存为 .mjs 后运行。",
    powershell: "在 PowerShell 中运行。",
    curl: "在终端中使用 bash 或 zsh 运行。"
  };
  const auth = Boolean(connection.token);
  $("help").textContent = hints[language] + (auth && !["mcp", "json"].includes(language)
    ? "请先将访问令牌设为环境变量 RIBOTRAN_TOKEN。" : "");
  try {
    if (readingFile) throw new Error("正在读取文件…");
    code = RiboService.snippet(language, {
      base: connection.base, auth, path: "/v1" + tool.path, name: tool.name, response: tool.response,
      defaultVoice: catalog.tts.find(item => item.default)?.id
    }, current());
    $("code").textContent = shortened(code);
    $("run").disabled = false;
    problem();
  } catch (error) {
    code = "";
    $("code").textContent = "填好参数后会在这里生成代码。";
    $("run").disabled = true;
    problem(error.message);
  }
  if ($("result-view").hidden) $("copy-output").disabled = !code;
}

function changed() {
  clearResult();
  updateCode();
}

function download(blob, name) {
  mediaURL = URL.createObjectURL(blob);
  $("save").href = mediaURL;
  $("save").download = name;
  $("save").hidden = false;
}

function present({ blob, json }) {
  const preview = $("preview");
  if (blob) {
    download(blob, RiboService.filename(blob.type));
    const media = element(blob.type === "image/png" ? "img" : "audio");
    media.alt = "双语分享卡";
    media.controls = true;
    media.src = mediaURL;
    preview.append(media, element("p", `${blob.type} · ${(blob.size / 1024).toFixed(1)} KiB`, "hint"));
    return;
  }
  original = JSON.stringify(json, null, 2);
  const data = json.data;
  const item = (title, text) => {
    const el = element("div", undefined, "item");
    if (title) el.append(element("span", title, "hint"));
    el.append(element("div", text, "text"));
    preview.append(el);
  };
  if (tool.path === "/services") {
    const groups = { translate:"翻译", writing:"写作", ocr:"识别", tts:"朗读" };
    for (const [key, title] of Object.entries(groups)) {
      preview.append(element("h2", title));
      for (const service of data[key]) {
        const ready = service.ready === true ? " · 已就绪" : "";
        const row = element("div", service.name + (service.lookup_default ? " · 默认查词" : service.default ? " · 默认" : "") + ready, "item");
        row.append(element("span", service.id + (service.message ? " · " + service.message : ""), "hint"));
        preview.append(row);
      }
    }
    result = original;
  } else if (tool.path === "/document_translate") {
    const bytes = data.encoding === "base64" ? Uint8Array.from(atob(data.content), c => c.charCodeAt(0)) : data.content;
    download(new Blob([bytes]), "translated." + data.format);
    result = data.encoding === "utf8" ? data.content : original;
    item(`${data.segments} 段 · ${data.service} · ${data.format}`, data.encoding === "utf8" ? shortened(result) : "文档已生成，可下载查看。");
  } else if (tool.path === "/detect") {
    result = (data.language || "语言待确认") + " → " + data.target;
    item("原文语言 → 建议目标语言", result);
  } else if (tool.path === "/compare") {
    data.results.forEach(entry => item(entry.service, entry.text || entry.error));
    result = data.results.map(entry => entry.service + " · " + (entry.text || entry.error)).join("\n");
  } else if (Array.isArray(data)) {
    data.forEach((text, index) => item(String(index + 1), text));
    result = data.join("\n");
  } else {
    result = typeof data === "string" ? data : data.text;
    const heading = [data.word || data.phrase, data.service].filter(Boolean).join(" · ");
    item(heading, result);
    if (data.translation) item("自然译法", data.translation);
  }
  $("response").textContent = shortened(original);
  $("raw").hidden = false;
}

async function run() {
  if (pending || $("run").disabled || $("workspace").hidden) return;
  let body;
  try { body = current(); }
  catch (error) { problem(error.message); return; }
  clearResult();
  const task = pending = new AbortController();
  const start = performance.now();
  $("run").hidden = true;
  $("stop").hidden = false;
  status(RiboService.pendingMessage(tool.path, body), "pending");
  if (matchMedia("(max-width:740px)").matches) $("result-view").parentElement.scrollIntoView({ block: "start" });
  try {
    const reply = await RiboService.request({ ...connection, signal: task.signal }, "/v1" + tool.path, body);
    if (pending !== task) return;
    present(reply);
    const partial = reply.json?.data?.results?.some(entry => entry.error);
    if (partial) recovery(body);
    status(`HTTP ${reply.status} · ${Math.round(performance.now() - start)} ms` + (partial ? " · 含失败项" : ""),
      partial ? "error" : "success");
  } catch (error) {
    if (pending !== task || requestError(error)) return;
    result = error.message;
    $("preview").textContent = result;
    $("preview").className = "error";
    if (error.status === 400) recovery(body);
    status(error.status ? "HTTP " + error.status + " · 调用失败" : "调用失败", "error");
  } finally {
    if (pending === task) abort();
  }
}

$("address").querySelector("span").textContent = connection.base;
$("address").onclick = () => copy(connection.base);
$("run").querySelector("kbd").textContent = shortcut + "↵";
$("retry").onclick = $("refresh-tools").onclick = connect;
$("auth").onsubmit = event => {
  event.preventDefault();
  connection.token = $("token").value.trim();
  connect();
};
$("lock").onclick = () => location.reload();
$("handoff").onclick = () => copy(RiboService.agentPrompt(connection.base, Boolean(connection.token)), "已复制，粘贴到本机 Agent 对话即可");
$("spec").onclick = async () => {
  $("spec").disabled = true;
  try {
    const { json } = await RiboService.request(connection, "/openapi.json");
    const link = element("a");
    link.download = "ribotran-openapi.json";
    link.href = URL.createObjectURL(new Blob([JSON.stringify(json, null, 2)], { type: "application/json" }));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1500);
  } catch (error) {
    if (!requestError(error)) notify(error.message);
  } finally { $("spec").disabled = false; }
};
$("query").oninput = buildMenu;
$("query").onkeydown = event => {
  if (event.isComposing) return;
  if (event.key === "Enter") $("tools").querySelector("button")?.click();
  if (event.key === "ArrowDown") $("tools").querySelector("button")?.focus();
};
$("tools").onkeydown = event => {
  if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
  event.preventDefault();
  const buttons = Array.from($("tools").querySelectorAll("button"));
  buttons.at((buttons.indexOf(event.target) + (event.key === "ArrowDown" ? 1 : -1)) % buttons.length)?.focus();
};
$("tool-choice").onchange = event => selectTool(tools.find(t => t.path === event.target.value));
$("endpoint").onclick = () => copy(connection.base + "/v1" + tool.path);
$("reset").onclick = () => selectTool(tool, true);
$("form-tab").onclick = () => { if (!$("json").hidden) mode(false); };
$("json-tab").onclick = () => { if ($("json").hidden) mode(true); };
$("json").oninput = changed;
$("local").onchange = () => {
  if (!$("json").hidden) {
    try {
      const value = JSON.parse($("json").value);
      if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error();
      value.local_only = $("local").checked;
      $("json").value = JSON.stringify(value, null, 2);
    } catch {
      $("local").checked = !$("local").checked;
      problem("请先修正 JSON 格式。");
      return;
    }
  } else {
    args.local_only = $("local").checked;
    renderForm();
  }
  changed();
};
$("language").value = windows ? "powershell" : "curl";
$("language").onchange = updateCode;
$("code-tab").onclick = () => output(false);
$("result-tab").onclick = () => output(true);
$("copy-output").onclick = () => copy(!$("code-view").hidden ? code : $("response").hidden ? result : original);
$("raw").onclick = () => {
  const show = $("response").hidden;
  $("response").hidden = !show;
  $("preview").hidden = show;
  $("raw").textContent = show ? "查看结果" : "查看 JSON";
};
$("run").onclick = run;
$("stop").onclick = () => {
  abort();
  status("已停止等待", "");
  $("preview").textContent = "服务可能仍在处理刚才的请求。";
};
document.addEventListener("keydown", event => {
  if (event.isComposing || $("workspace").hidden) return;
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
    event.preventDefault(); run();
  }
  if (event.key === "/" && !/^(INPUT|TEXTAREA|SELECT)$/.test(event.target.tagName)) {
    event.preventDefault();
    (matchMedia("(max-width:940px)").matches ? $("tool-choice") : $("query")).focus();
  }
});
window.addEventListener("pagehide", () => {
  connection.token = $("token").value = "";
  drafts.clear();
  clearResult();
  $("workspace").hidden = true;
});
window.addEventListener("pageshow", event => {
  if (event.persisted) location.reload();
});
connect();
