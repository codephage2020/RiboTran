# 开放服务、MCP、命令行与本机模型

[回到首页](../README.md) · [交给 Agent](#交给-agent) · [HTTP](#http-快速接入) · [MCP](#mcp) · [命令行](#命令行) · [本机模型](#本机模型) · [服务目录](#服务目录) · [兼容范围](#兼容范围)

RiboTran 0.1.0 让同一台电脑上的用户、Agent 和项目共享服务配置。服务商、模型、地址与服务商密钥在桌面端管理。接入方只需知道如何启动程序或访问本机 HTTP 服务。调用时传任务和内容即可。

| 场景 | 接入方法 | 运行条件 |
| --- | --- | --- |
| 让 Agent 完成一次任务 | 桌面端点「复制给 Agent」，附上任务 | 客户端有本机工具权限 |
| 在 Codex 或 Claude Code 里经常使用 | 在「接入与权限」安装个人技能 | 使用本机命令行或已有 MCP 连接 |
| 客户端自动发现工具 | `ribotran mcp`，通过标准输入输出连接 | 默认仅本机，16 个只读工具 |
| 处理文件或脚本任务 | `ribotran --json` 加子命令 | 可独立运行，敏感任务加 `--local-only` |
| 常驻应用、网页或服务 | 读取 `/skill.md` 或 `/openapi.json` | 桌面端已开启 HTTP，按配置提供访问令牌 |

## 开放服务

在 **开放服务 → 我的服务** 点击服务名切换默认值。点「管理」修改该服务的配置，点「验证」用内置示例检查当前选择。外发前会显示目的地并请求一次性授权。验证结果只对应当时的配置，生词本验证采用权限提示，实际写入需要单独授权。

客户端通常只传任务和内容。省略 `service`（图片翻译的翻译步骤省略 `translate_service`）时，HTTP、CLI 和已连接的 MCP 都按本次请求读取桌面默认值。指定服务 ID 只影响这次请求。更换查词词典只影响 `lookup`，整句、批量和文档翻译继续使用默认翻译引擎。

### 默认值与权限

- **查词和翻译**　按 `lookup_default` 选择词典。翻译、批量翻译和文档翻译跟随整句翻译引擎。对照翻译由调用方明确提供 2 至 4 个服务 ID。
- **写作**　`default` 表示动作所用服务，`assistant_default` 表示解读、改写和回复所用服务。选择「自动」时，两者可能不同。
- **本机范围**　客户端读取 `requires_remote`，向用户解释哪项任务需要外发。获得授权后再使用指定的外部服务，或由用户在桌面端改用本机服务。选择本机监听限制连接来源，`local_only` 限制处理内容的服务。
- **读取失败**　系统拒绝提供凭据时，在「我的服务」重试对应项。已保存的模型、地址和默认选择会保留。HTTP 访问令牌用于访问 RiboTran，服务商密钥由 RiboTran 自行读取。

### 交给 Agent

在「我的服务」、菜单栏或系统托盘选择 **复制给 Agent**。粘贴到具备本机工具权限的 Agent 对话里，附上你的任务，例如「在这个项目里接入离线查词，用 apple 检查结果」。说明里包含当前程序的实际路径。HTTP 服务运行时还包含本机技能地址，使用当前端口。单独发出说明时，Agent 会用内置词典查 `apple`。这一步能确认词典可用，翻译和写作还需要对应的引擎。

长期使用时，在 **开放服务 → 接入与权限** 选择客户端，点 **安装技能**。安装只写入所选客户端的个人技能文件。打开新对话后，直接描述任务，或按下表显式指定技能。

| 客户端 | 个人技能文件 | 调用示例 |
| --- | --- | --- |
| [Codex](https://learn.chatgpt.com/docs/build-skills) | `~/.agents/skills/ribotran/SKILL.md` | `$ribotran 用内置词典查一下 orbit` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `~/.claude/skills/ribotran/SKILL.md` | `/ribotran 识别这张截图里的中英文` |

技能用命令行或已连接的 MCP，可在 HTTP 监听关闭时工作。Agent 的执行和文件权限由客户端控制。移动 RiboTran 后，回到安装处点「更新路径」。同名文件、手动编辑过的内容和符号链接会保留。点「移除」仅删除与当前生成内容完全一致的技能文件。

其他客户端可运行 `ribotran skill` 取得命令行指南。只支持 HTTP 时，从「接入与权限 → 更多接入方式」复制技能地址，交给与 RiboTran 在同一台电脑上的 Agent。开启令牌保护后，给客户端单独配置 `RIBOTRAN_TOKEN` 环境变量，复制的说明仅引用变量名。

### 手动调试

从菜单栏或系统托盘选择 **开放服务… → 连接与安全**。在设置窗口也可以按 `⌘4`，Windows 按 `Ctrl+4`，再选择「连接与安全」。

1. 确认顶部显示「运行中」，点击 **打开试用台**。默认地址是 `http://127.0.0.1:60828/console`，使用自定义端口时按钮会跟随当前设置。
2. 在「查词」里保留 `apple`，点 **试运行** 或按 `⌘Enter` / `Ctrl+Enter`。内置英汉词典可直接查出音标和释义。试用台随应用提供，离线可用。
3. 用 `/` 搜索工具名、路径或 MCP 名称。用「参数」填写表单，或切到「JSON」编辑请求。各工具在当前页面保留草稿，点「恢复示例」重置当前工具。
4. 选择「调用代码」，复制 cURL、Python、Node.js、PowerShell、MCP 参数或 JSON。运行后可复制结果、查看完整响应，下载文档、音频或图片。

也可以在「开放服务 → 工具与示例」选择工具，确认标注的本机服务后点击「运行示例」，或从所选工具打开试用台。试用台只提供 16 个只读工具。图片和文档可拖入，点击试运行才会提交。停止等待后，已发出的请求可能仍在处理。

| 场景 | 推荐入口 |
| --- | --- |
| 接入 Agent 或本机脚本 | 在「接入与权限 → 更多接入方式」复制 MCP 配置、Codex 命令或 CLI 示例，自动使用本机程序路径。MCP 和 CLI 可在 HTTP 关闭时运行。 |
| 接入自己的应用 | 在「接入与权限 → 更多接入方式」复制清单地址或 OpenAPI 地址，或在试用台下载完整的 OpenAPI 文件。 |
| 测试本机模型 | 在「接入与权限」检查本机模型与声线，或运行试用台里的「服务清单」。Qwen3 等模型需要先安装并启动相应运行时。 |
| 对照翻译 | 按顺序选择 2 到 4 个服务。一次请求返回各项译文或错误，保留成功项。 |
| 调用外部引擎 | 在试用台关闭「仅本机处理」，选择已配置的外部服务，确认请求内容后再试运行。 |

### 连接与安全

- **监听地址**　默认监听 `127.0.0.1:60828`，浏览器扩展固定使用 `60828`。端口被占用时，在「连接与安全」点「选择空闲端口」并保存，再更新客户端的连接地址。局域网模式监听 `0.0.0.0`，要求启用访问令牌。HTTP 明文传输，仅在可信网络使用。试用台始终从本机环回地址打开。
- **访问令牌**　在「连接与安全」启用访问令牌，点「生成并复制」后保存。令牌保存在系统凭据库。客户端使用 `Authorization: Bearer <令牌>` 或 `X-RiboTran-Token: <令牌>`。试用台仅在当前页面内存中使用令牌。复制的调用代码从 `RIBOTRAN_TOKEN` 环境变量读取令牌。
- **网页来源**　内置试用台可直接连接。第三方网页和官网的「连接本机」模式需要把可信页面的完整来源逐行添加到「网页来源」并保存，例如 `http://localhost:3000`。来源由协议、主机和端口组成，路径和通配符会被拒绝。浏览器可能另行询问本地网络访问权限。
- **本机处理**　监听地址决定谁可以连接。请求中的 `"local_only":true` 要求每个步骤都通过内置本机服务完成，包括图片识别后的翻译。试用台默认勾选这项，官网的本机示例始终启用。普通 HTTP 调用省略此参数时可使用已配置的外部服务。
- **写入权限**　在「开放服务 → 工具与示例 → 生词本」单独启用 HTTP 写入，并在「动作」选择生词本。每次写入都需要 `"save":true`。MCP 有独立的启动参数。

官网的[接入示例](https://codephage2020.github.io/RiboTran/#agent-example)默认使用示例数据。「连接本机」仅适用于已授权的网页来源。自定义端口、令牌或关闭监听后，推荐使用桌面端的「复制给 Agent」。浏览器扩展通过本机专用的网页翻译路径处理段落，使用桌面默认引擎。

### HTTP 快速接入

默认端口下，以下命令能验证应用身份、进行一次离线查词，再取得本机服务和模型状态。已启用令牌时，给后两条命令加上 `-H "Authorization: Bearer $RIBOTRAN_TOKEN"`。

```sh
curl -fsS http://127.0.0.1:60828/

curl -fsS http://127.0.0.1:60828/v1/lookup \
  -H 'Content-Type: application/json' \
  -d '{"text":"apple","service":"ecdict","local_only":true}'

curl -fsS 'http://127.0.0.1:60828/v1/services?local_only=true&check=true'
```

下面三条命令跟随默认翻译、图片识别和朗读服务。选用外部服务时，`local_only` 会阻止调用。把 `note.png` 换成自己的文件。

```sh
curl -fsS http://127.0.0.1:60828/v1/translate \
  -H 'Content-Type: application/json' \
  -d '{"text":"Can you join us on Friday?","to":"zh","local_only":true}'

python3 -c 'import base64,json; print(json.dumps({"image_base64":base64.b64encode(open("note.png","rb").read()).decode(),"local_only":True}))' |
  curl -fsS http://127.0.0.1:60828/v1/ocr_recognize \
    -H 'Content-Type: application/json' --data-binary @-

curl -fsS http://127.0.0.1:60828/v1/tts \
  -H 'Content-Type: application/json' \
  -d '{"text":"Good morning.","lang":"en","local_only":true}' \
  --output speech.wav
```

在 Windows PowerShell 中可以直接运行离线查词示例。

```powershell
$body = @{ text = 'apple'; service = 'ecdict'; local_only = $true } | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:60828/v1/lookup' `
  -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body))
```

### 服务发现与返回值

`GET /` 返回 `{"code":200,"data":"RiboTran"}`，用于确认端口和应用身份。`GET /v1/services` 返回服务 ID、默认值、动作和 `endpoints`。每项都附带 `name`、`path`、`methods`、`inputSchema`、`example` 和 `response`。在 `path` 前加 `/v1` 即可使用版本化接口。`check=true` 会检查本机运行时和已安装模型。

`translate` 中的 `default` 标记默认翻译，词典的 `lookup_default` 标记默认查词。顶层 `lookup_default` 返回可见的默认词典 ID。仅本机请求遇到外部默认时，`requires_remote` 会列出受限的用途（如 `translate` 或 `lookup`）。默认词典受限时，顶层 `lookup_default` 为 `null`。由用户在桌面切换服务或明确授权外发后再重试。

`GET /skill.md` 返回精简的 Markdown 指南，列出当前服务地址、16 个只读工具、必填字段和离线查词验证方法。该接口遵循 HTTP 令牌与网页来源设置。文档省略本地程序路径、令牌、用户配置和图片样例。

`GET /openapi.json` 直接返回 OpenAPI 3.1.1 文档，包含当前服务地址、POST 操作、请求示例和响应格式。启用保护后，下载时也需要令牌。文档只声明认证方式，导入后在客户端填写令牌。允许 HTTP 写入时文档会列出 `/collect`，试用台始终只运行只读工具。

**新接入推荐使用 `/v1/` 路径。** JSON 请求成功时返回 HTTP 200 和 `{"code":200,"data":...}`，错误响应为 `{"code":...,"message":...}`。兼容路径省略 `/v1`，部分错误沿用 HTTP 200 和 `code:400`，请同时检查 `code`。音频和图片成功时直接返回文件字节，失败时返回 JSON。

| 路径 | 方法 | 请求和返回内容 |
| --- | --- | --- |
| `/v1/services` | GET、POST | 可选 `check` 和 `local_only`，返回可用服务与工具清单 |
| `/v1/lookup` | POST | `text` 为单词，跟随默认词典（初始为 `ecdict`），可选 `service` 和 `to` |
| `/v1/detect` | POST | 本机检测 `text`，返回语言代码和建议目标语言 |
| `/v1/translate` | GET、POST | `text` 必填，可选 `from`、`to`、`service`、`local_only` |
| `/v1/page_translate` | POST | `texts` 为 1 到 2,000 段字符串，可选 `to`、`service`、`local_only`，保留顺序、空串和重复项 |
| `/v1/compare` | POST | `text` 和 `services` 数组，单项错误见 `data.results[].error` |
| `/v1/action` | POST | `text` 和可选动作 `action`，支持 `improve`、`summarize`、`proofread`、`email` 和已保存动作 ID |
| `/v1/explain` | POST | 解释 `text` 中的短语，可选 `selection`、`draft` 和 `service` |
| `/v1/rewrite` | POST | 按 `brief`、`formal`、`casual` 或 `custom` 改写 `text`，自定义要求放在 `instruction` |
| `/v1/reply` | POST | `text` 填回复大意或 `accept`、`details`、`later`、`decline`，返回草稿 |
| `/v1/document_translate` | POST | `format`、`content` 和可选的 `encoding`。支持 TXT、MD、SRT、VTT、DOCX、EPUB 和 PDF，返回目标格式与编码 |
| `/v1/ocr_recognize` | POST | `image_base64` 接收 PNG/JPEG 的 Base64 或 Data URL，可选 `service` 与 `local_only` |
| `/v1/ocr_translate` | POST | 同上，可选 `translate_service` 与 `to`，一次完成识别和翻译 |
| `/v1/qr` | POST | 本机解码 `image_base64` 中的二维码，返回原始载荷 |
| `/v1/tts` | POST | `text` 必填，可选 `lang`、`service`、`local_only`，返回 `audio/wav` 或 `audio/mpeg` |
| `/v1/card` | POST | `text` 与成稿 `result` 生成 `image/png` 双语分享卡 |
| `/v1/collect` | POST | `text`、`result` 与 `save:true` 写入生词本，需单独授权 |

请求体上限为 16 MiB。图片解码后上限为 11 MiB、2400 万像素，文档上限为 8 MiB。文本可用 UTF-8，DOCX、EPUB 和 PDF 使用 Base64。PDF 译文保存为 Markdown。

另有几个仅限本机的桌面接口。`GET /config` 返回端口、服务 ID、语言和开关等摘要。`POST /selection_translate` 翻译前台选区，`POST /input_translate` 把 `text` 交给浮窗。需要交互截图时，本机应用应向 OCR 接口明确提交 `{"screenshot":true}`。试用台接收用户选取的图片。旧版未加 `/v1` 的 OCR 路径仍兼容空对象触发截图和 `image` 字段。

## MCP

`ribotran mcp` 直接通过标准输入输出提供 Model Context Protocol，客户端启动进程后即可复用 RiboTran 的能力，桌面端可以处于关闭状态。它支持新版无初始化的协议发现，也兼容 `2025-11-25` 起的握手流程。

默认提供与试用台一致的 16 个本机只读工具。返回值包含结构化 JSON 或原生图像、音频块。在试用台把示例格式切到「MCP」，复制结果即可用作 `tools/call` 的 `params`。

在「接入与权限 → 更多接入方式」中可以复制完整 MCP 配置或 Codex 注册命令，也可以手动启动。

```sh
ribotran mcp
```

调用已配置的云端服务时，加上 `--allow-remote`。

```sh
ribotran mcp --allow-remote
```

要启用独立的 `ribotran_collect` 工具，请同时传入两项授权。

```sh
ribotran mcp --allow-remote --allow-collection
```

每次写入仍须提交 `save:true`。`--allow-remote` 表示客户端可以选择 RiboTran 中已经配置的远程服务。请求内的 `local_only:true` 仍可把单次调用收紧到本机。

## 命令行

同名的 `ribotran` 可执行文件提供稳定的 JSON 命令行。加 `--json` 后，脚本可以直接解析标准输出。文字输入可来自参数或 UTF-8 标准输入。普通命令可使用配置的外部服务，`--local-only` 将本次处理限制在本机。`ocr` 默认跟随桌面截图识别设置，`--service system` 固定使用系统 OCR。

`ribotran --json skill` 返回 `name`、`markdown` 和 `configured_http`。后者只包含本机地址 `base_url` 和保护开关 `auth_required`。服务关闭或配置不可读时，该字段为 `null`。地址来自已保存的设置，调用前请用 `GET /` 核对在线状态。

```sh
ribotran skill
ribotran --json lookup --local-only apple
ribotran --json services --local-only --check
ribotran --json translate --to zh --local-only 'Good morning.'
printf 'Good morning.\n' | ribotran --json translate --service translategemma --to zh --local-only
ribotran --json action --action proofread --local-only 'please send the report'
ribotran --json ocr note.png --local-only
ribotran --json tts --lang en --local-only --out speech.wav 'Good evening.'
ribotran --json document notes.md --out notes-zh.md --to zh --local-only
```

命令行与 HTTP、MCP 使用同一套服务 ID 和参数校验。退出码 `0` 表示成功，`64` 表示配置或参数问题，`69` 表示本机模型或服务检查失败，`74` 表示输入输出错误。完整命令清单可通过 `ribotran --help` 查看。

## 本机模型

模型和运行时由用户主动下载或启动。桌面端会在翻译、动作和朗读详情页显示准备状态；“开放服务 → 接入与权限 → 检查可选模型”可以集中检查安装结果、端口和当前声线。下载入口只接受内置模型 ID，实际地址固定为本机 Ollama 或 Kokoro-FastAPI。

| 模型 | 用途 | 运行方式 | 体积与说明 |
| --- | --- | --- | --- |
| Qwen3 1.7B | 日常翻译、语境解读、写作 | 本机 Ollama `qwen3:1.7b` | 约 1.4 GB，综合能力较完整 |
| Qwen3 0.6B | 短句翻译、校对和快速动作 | 本机 Ollama `qwen3:0.6b` | 约 523 MB，时间与否定语气建议复核 |
| TranslateGemma 4B | 专用翻译 | 本机 Ollama `translategemma:4b` | 约 3.3 GB |
| Rapid OCR | 截图与图片文字识别 | 应用内置推理与 PP-OCRv6 Tiny | 首次使用由用户下载约 6 MB 模型 |
| GLM-OCR | 复杂版面文字识别 | 本机 Ollama `glm-ocr:q8_0` | 约 1.8 GB |
| Kokoro 82M | 多语语音合成 | 本机 Kokoro-FastAPI | 默认端口 `8880`，可选声线与 `0.5–2` 语速 |
| Phonon 31M | 英文语音合成 | 本机 Ollama `phonon` | 约 113 MB，支持默认、Zoey、Easton 声线 |

本机系统语音、macOS Vision、Windows.Media.Ocr 和二维码识别随系统或应用提供。`local_only:true` 会检查服务是否属于内置本机类别；自定义兼容模型地址仍可能代理到远程主机，因此不会被当作本机服务。模型运行时只连接 `127.0.0.1` 上配置的端口，并拒绝会重定向到其他主机的响应。

安装 Ollama 后也可以直接拉取模型：

```sh
ollama pull qwen3:0.6b
ollama pull qwen3:1.7b
ollama pull translategemma:4b
ollama pull glm-ocr:q8_0
ollama pull phonon
```

Kokoro 使用本机 Kokoro-FastAPI。启动后，在「设置 → 朗读」中把端口设为服务实际端口，选择 `auto` 或已安装声线并检查。日语需要 Kokoro 环境安装 UniDic；中文可以继续使用系统语音或 Kokoro。

## 服务目录

在「翻译」页切换「引擎」与「截图」。大模型、离线英汉词典、系统 OCR、Rapid OCR、二维码和系统语音常驻各自的列表。其余项目通过「添加服务」选入，在详情页可移除。点「设为默认翻译」或「设为默认词典」后，勾号分别标记两个用途的选择。

| 用途 | 支持的服务 |
| --- | --- |
| 翻译 | Qwen3 1.7B、Qwen3 0.6B、TranslateGemma 4B、OpenAI/Anthropic 兼容服务、Google、微软翻译（Azure）、DeepL、百度、有道、彩云、腾讯、腾讯交互、火山、阿里、小牛、Yandex、Lingva、Gemini、智谱 AI |
| 查词 | 离线英汉词典、Bing 词典、剑桥词典 |
| 本机识别 | macOS Vision、Windows.Media.Ocr、Rapid OCR、GLM-OCR、二维码 |
| 云端识别 | 百度与腾讯的普通和高精度 OCR、火山、讯飞、Simple LaTeX、OCR.Space |
| 图片翻译 | 百度、腾讯。服务一次返回识别文字和译文 |
| 朗读 | 系统语音、Kokoro 82M、Phonon 31M、Lingva 语音 |
| 收藏 | AnkiConnect、欧路词典、自定义接口 |

- **微软翻译** 原 Bing 翻译用户可迁移到 Azure Translator，填写资源密钥和区域。全局单服务资源的区域留空。
- **DeepL** 的 `free` 模式需要以 `:fx` 结尾的 API Free 密钥。`api` 模式按密钥选择 Free 或 Pro，`deeplx` 模式使用自建地址。
- **Lingva** 的翻译和语音分别填写可信的实例地址。请求路径中包含原文或朗读文本。腾讯交互翻译也支持自建兼容地址。

## 兼容范围

开放服务沿用 [pot-desktop](https://github.com/pot-app/pot-desktop) 的默认端口和常用调用路径。迁移配置时，请在 RiboTran 中重新选择服务和密钥。服务随桌面端编译，外部 `.potext` 插件、Tesseract 和旧翻译历史库不在当前支持范围。桌面端支持 macOS 和 Windows，界面语言为中文。

### 服务请求与认证

调试第三方服务时，可以核对[服务字段](../crates/core/src/service.rs)、[翻译实现](../crates/core/src/translate.rs)、[识别实现](../crates/core/src/recognize.rs)和[语音实现](../crates/core/src/tts.rs)。

| 服务 | 请求约定 |
| --- | --- |
| 百度翻译 | MD5(`appid + query + salt + secret`) |
| 百度图片翻译 | MD5(`appid + MD5(图片字节) + salt + "APICUID" + "mac" + secret`)，表单上传图片 |
| 有道 | SHA-256，`signType=v3` |
| 腾讯云、火山引擎 | 分别使用 TC3-HMAC-SHA256 和 Volcengine HMAC-SHA256 |
| 阿里云 | HTTPS POST，参数经百分号编码和排序后使用 HMAC-SHA1 |
| 讯飞 OCR | 使用 HMAC-SHA256 签署主机、日期和请求行，经 Base64 编码的鉴权信息随查询参数发送 |
| 智谱 | HS256 JWT |
| Lingva | 翻译路径为 `/api/v1/{source}/{target}/{text}`，语音路径为 `/api/v1/audio/{lang}/{text}` |
