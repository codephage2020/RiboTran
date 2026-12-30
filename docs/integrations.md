# 开放服务、MCP、命令行与本机模型

[回到首页](../README.md) · [交给 Agent](#交给-agent) · [个人术语](#个人术语) · [HTTP](#http-快速接入) · [浏览器扩展](#浏览器扩展) · [MCP](#mcp) · [命令行](#命令行) · [本机模型](#本机模型) · [服务目录](#服务目录) · [兼容范围](#兼容范围)

在 RiboTran 桌面端管理模型、服务商和密钥。MCP 和命令行可独立运行。HTTP 客户端和浏览器扩展需要桌面端在「设置 → 开放服务」开启 HTTP 服务。新配置默认关闭 HTTP，升级时沿用已保存的开关和端口。

| 场景 | 接入方法 | 运行条件 |
| --- | --- | --- |
| 让 Agent 完成一次任务 | 桌面端点「复制给 Agent」，附上任务 | 客户端有本机工具权限 |
| 在 Codex 或 Claude Code 里经常使用 | 在「接入与权限」安装个人技能 | 使用本机命令行或已有 MCP 连接 |
| 客户端自动发现工具 | `ribotran mcp`，通过标准输入输出连接 | 默认仅本机，16 个只读工具 |
| 处理文件或脚本任务 | `ribotran --json` 加子命令 | 可独立运行，敏感任务给子命令加 `--local-only` |
| 常驻应用、网页或服务 | 读取 `/skill.md` 或 `/openapi.json` | 桌面端已开启 HTTP，按配置提供访问令牌 |

## 开放服务

在 **开放服务 → 我的服务** 点击服务名切换默认值。点「管理」修改该服务的配置，点「验证」用内置示例检查当前选择。外发前会显示目的地并请求一次性授权。验证结果只对应当时的配置，生词本验证采用权限提示，实际写入需要单独授权。

HTTP、CLI 和已连接的 MCP 每次调用都读取已保存的设置。省略 `service` 时跟随桌面默认值，指定服务 ID 仅影响本次请求。图片翻译的 `service` 选择识别引擎，`translate_service` 选择后续翻译引擎。

### 默认值与权限

新安装默认使用内置英汉词典 `ecdict`、内置 Rapid OCR `rapid` 和系统朗读。升级保留已选的识别服务。旧配置缺少识别设置或服务 ID 已失效时，继续使用系统 OCR `system`。在「翻译 → 截图」可切换识别服务。手动移除当前使用的自选识别服务后，默认切回 Rapid OCR。

整句、批量和文档翻译共用默认翻译引擎，初始为「大模型」。系统 AI 可用且自选模型配置尚未完成时，可使用系统 AI。写作初始为「自动」，服务清单中的 `writing[].default` 标记写作动作的默认服务，`assistant_default` 标记解读、改写和回复的默认服务。系统拒绝读取凭据时，可在「我的服务」重试对应项。

**「设置 → 触发 → 仅限本机处理」优先于客户端选项。** 此开关初始关闭。开启后，内容处理限于本机，局域网共享和 HTTP 生词本写入会关闭。调用方只能收紧处理范围。已提交的请求可能仍在处理。

| 入口 | 单次或会话范围 | 写入生词本的额外条件 |
| --- | --- | --- |
| HTTP | 默认沿用桌面设置。请求加 `"local_only":true` 可限定本机 | 在「开放服务 → 工具与示例 → 生词本」开启 HTTP 写入，每次传 `"save":true` |
| MCP | 默认仅本机。启动时加 `--allow-remote` 可使用外部服务，单次仍可传 `"local_only":true` | 启动时同时加 `--allow-remote --allow-collection`，每次传 `"save":true` |
| CLI | 默认沿用桌面设置。支持外部引擎的只读命令可加 `--local-only` | 用 `collect` 并传 `--result` 和 `--save` |

三种入口分别授权写入，均需先在桌面端「动作」选好生词本。仅本机处理期间，写入请求会被拒绝。客户端可先查服务清单的 `local_only`、`can_collect` 和 `requires_remote`，向用户说明要发送的内容和目的地，获得授权后再提交。

### 个人术语

先在「设置 → 翻译 → 术语」编辑并保存。每行写一个「原词 = 译法」，用方括号指定目标语言，省略时采用保存时的「我的语言」。最多 500 条，原词和译法各 1 至 128 个字符。

```text
[zh] code review = 代码评审
[en] 代码评审 = code review
```

翻译按目标语言匹配，同一位置优先较长的词组。原词含英文大写字母时区分大小写。整段命中时在本机返回译法。句中命中的词会先换成 `RTTERM0X` 等占位符，其余文字交给所选翻译引擎。RiboTran 校验每个编号恰好出现一次，再还原译法。编号缺失、重复或多出时会报错，可重试或切换引擎。

`lookup` 省略 `service` 时优先查个人术语，命中返回 `"service":"glossary"`，其余交给默认词典。查词的 `to` 默认是简体中文。指定 `"service":"ecdict"` 可直接查询内置英汉词典。

### 交给 Agent

在「我的服务」、菜单栏或系统托盘选择 **复制给 Agent**。粘贴到具备本机工具权限的 Agent 对话里，附上你的任务，例如「在这个项目里接入离线查词，用 apple 检查结果」。说明里包含当前程序的实际路径。HTTP 服务运行时还包含本机技能地址，使用当前端口。单独发出说明时，Agent 会用内置词典查 `apple`。这一步能确认词典可用，翻译和写作还需要对应的引擎。

长期使用时，在 **开放服务 → 接入与权限** 选择客户端，点 **安装技能**。安装只写入所选客户端的个人技能文件。打开新对话后，直接描述任务，或按下表显式指定技能。

| 客户端 | 个人技能文件 | 调用示例 |
| --- | --- | --- |
| [Codex](https://learn.chatgpt.com/docs/build-skills) | `~/.agents/skills/ribotran/SKILL.md` | `$ribotran 用内置词典查一下 orbit` |
| [Claude Code](https://code.claude.com/docs/en/skills) | `~/.claude/skills/ribotran/SKILL.md` | `/ribotran 识别这张截图里的中英文` |

技能用命令行或已连接的 MCP，可在 HTTP 监听关闭时工作。Agent 的执行和文件权限由客户端控制。移动 RiboTran 或需要升级旧版技能时，可回到安装处点击更新按钮。只有与原生成内容完全匹配的文件才会提供更新。手动编辑过的内容、其他同名文件和符号链接会保留。点「移除」仅删除与当前生成内容完全一致的技能文件。

其他客户端可运行 `ribotran skill` 取得命令行指南。只支持 HTTP 时，从「接入与权限 → 更多接入方式」复制技能地址，交给与 RiboTran 在同一台电脑上的 Agent。开启令牌保护后，给客户端单独配置 `RIBOTRAN_TOKEN` 环境变量，复制的说明仅引用变量名。

### 手动调试

从菜单栏或系统托盘选择 **开放服务… → 连接与安全**。在设置窗口也可以按 `⌘4`，Windows 按 `Ctrl+4`，再选择「连接与安全」。

1. 开启 HTTP 服务，确认顶部显示「运行中」，点击 **打开试用台**。默认地址是 `http://127.0.0.1:60828/console`，使用自定义端口时按钮会跟随当前设置。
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
| 调用外部引擎 | 桌面端允许外发时，在试用台取消勾选「仅本机处理」，选择已配置的外部服务，确认请求内容后再试运行。 |

### 连接与安全

- **监听地址**　开启 HTTP 后默认使用 `127.0.0.1:60828`。端口被占用时，在「连接与安全」点「选择空闲端口」并保存，再更新客户端的连接地址。局域网模式监听 `0.0.0.0`，要求启用访问令牌。HTTP 明文传输，仅在可信网络使用。试用台始终从本机环回地址打开。
- **访问令牌**　在「连接与安全」启用访问令牌，点「生成并复制」后保存。令牌保存在系统凭据库。客户端使用 `Authorization: Bearer <令牌>` 或 `X-RiboTran-Token: <令牌>`。试用台仅在当前页面内存中使用令牌。复制的调用代码从 `RIBOTRAN_TOKEN` 环境变量读取令牌。
- **网页来源**　内置试用台可直接连接。第三方网页和官网的「连接本机」模式需要把可信页面的完整来源逐行添加到「网页来源」并保存，例如 `http://localhost:3000`。来源由协议、主机和端口组成，路径和通配符会被拒绝。浏览器可能另行询问本地网络访问权限。
- **本机处理**　监听地址决定谁可以连接。`"local_only":true` 限制各步骤所用的服务，包括图片识别后的翻译。试用台默认勾选这项，官网连接本机后的请求始终启用。

官网的[接入示例](https://codephage2020.github.io/RiboTran/#agent-example)默认展示预设数据。展开「查看接口示例或连接本机」，选择「连接本机」，添加可信来源后测试连接。网页复制的 Agent 说明使用 HTTP。需要实际程序路径时，使用桌面端的「复制给 Agent」。

### 浏览器扩展

1. 在 Chrome 或 Edge 的扩展管理页开启开发者模式，加载解压后含 `manifest.json` 的文件夹。在 RiboTran「设置 → 开放服务」开启 HTTP 服务。
2. 打开普通网页，点扩展图标。扩展默认连接 `127.0.0.1:60828`。自定义端口时，展开「本机连接」，填入与桌面端相同的端口，点「测试连接」。验证成功后会保存该端口。
3. 扩展默认勾选「仅本机处理」。请在桌面端选好本机翻译服务。选择「译文」或「双语」，点「翻译此页」。取消勾选后由桌面端决定处理范围，使用在线服务时，服务商会收到网页文字。

扩展使用 `activeTab`、`scripting` 和 `storage` 权限，保存显示方式、端口和处理范围。点「翻译此页」后，扩展读取当前页可翻译的正文，跳过输入框和可编辑区域。每批先用 `GET /` 核对服务身份，再通过 `POST /page_translate` 发送段落，沿用桌面默认翻译服务。勾选时显式传 `"local_only":true`。本机扩展专用请求可直接使用这两个端点，免填令牌和网页来源。

### HTTP 快速接入

在「设置 → 开放服务」开启 HTTP 后，以下命令按默认端口验证应用身份、离线查词并取得本机服务和模型状态。自定义端口时替换 `60828`。启用令牌后，除 `GET /` 外，给下方的 cURL 命令加上 `-H "Authorization: Bearer $RIBOTRAN_TOKEN"`。

```sh
curl -fsS http://127.0.0.1:60828/

curl -fsS http://127.0.0.1:60828/v1/lookup \
  -H 'Content-Type: application/json' \
  -d '{"text":"apple","service":"ecdict","local_only":true}'

curl -fsS 'http://127.0.0.1:60828/v1/services?local_only=true&check=true'
```

下面的命令分别使用默认翻译、图片识别和朗读服务，并限定本机处理。请先选用本机引擎，把 `note.png` 换成自己的文件。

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

Windows PowerShell 可用下列命令离线查词。启用令牌后，给 `Invoke-RestMethod` 加上 `-Headers @{ Authorization = "Bearer $env:RIBOTRAN_TOKEN" }`。

```powershell
$body = @{ text = 'apple'; service = 'ecdict'; local_only = $true } | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:60828/v1/lookup' `
  -ContentType 'application/json' -Body ([Text.Encoding]::UTF8.GetBytes($body))
```

### 服务发现与返回值

`GET /` 返回 `{"code":200,"data":"RiboTran"}`，用于确认端口和应用身份。`GET /v1/services` 返回服务 ID、默认值、动作和 `endpoints`。每项都附带 `name`、`path`、`methods`、`inputSchema`、`example` 和 `response`。在 `path` 前加 `/v1` 即可使用版本化接口。`check=true` 会检查本机运行时和已安装模型。

`translate[].default` 标记默认翻译。`dictionaries` 列出词典 ID，顶层 `lookup_default` 返回可见的默认词典 ID，受限时为 `null`。`requires_remote` 列出受限的用途，如 `translate` 或 `lookup`。可在桌面端切换服务或明确授权外发后重试。`can_collect` 表示本次连接有写入权限，`collection` 给出已配置的生词本服务 ID。

`GET /skill.md` 返回精简的 Markdown 指南，列出当前服务地址、16 个只读工具、必填字段和离线查词验证方法。该接口遵循 HTTP 令牌与网页来源设置。文档省略本地程序路径、令牌、用户配置和图片样例。

`GET /openapi.json` 直接返回 OpenAPI 3.1.1 文档，包含当前服务地址、POST 操作、请求示例和响应格式。启用保护后，下载时也需要令牌。文档只声明认证方式，导入后在客户端填写令牌。允许 HTTP 写入时文档会列出 `/collect`，试用台始终只运行只读工具。

**新接入推荐使用 `/v1/` 路径。** JSON 请求成功时返回 HTTP 200 和 `{"code":200,"data":...}`，错误响应为 `{"code":...,"message":...}`。兼容路径省略 `/v1`，部分错误沿用 HTTP 200 和 `code:400`，请同时检查 `code`。音频和图片成功时直接返回文件字节，失败时返回 JSON。

| 路径 | 方法 | 请求和返回内容 |
| --- | --- | --- |
| `/v1/services` | GET、POST | 可选 `check` 和 `local_only`，返回可用服务与工具清单 |
| `/v1/lookup` | POST | `text` 为词或短语，可选 `to`。省略 `service` 时依次查个人术语和默认词典 |
| `/v1/detect` | POST | 本机检测 `text`，返回语言代码和建议目标语言 |
| `/v1/translate` | GET、POST | `text` 必填，可选 `from`、`to`、`service`、`local_only` |
| `/v1/page_translate` | POST | `texts` 为 1 到 2,000 段字符串，可选 `to`、`service`、`local_only`，保留顺序、空串和重复项 |
| `/v1/compare` | POST | `text` 和 2 到 4 个互异的 `services`，可选 `from`、`to`。单项错误见 `data.results[].error` |
| `/v1/action` | POST | `text` 和可选的 `service`、`action`。动作支持 `improve`、`summarize`、`proofread`、`email` 和已保存动作 ID |
| `/v1/explain` | POST | 解释 `text` 中的短语，可选原文片段 `selection`、译稿 `draft` 和 `service` |
| `/v1/rewrite` | POST | 改写 `text`，可选 `to`、`service`。`style` 可填 `brief`、`formal`、`casual` 或配有 `instruction` 的 `custom` |
| `/v1/reply` | POST | `text` 填回复大意或 `accept`、`details`、`later`、`decline`，可选来信 `source`、`to` 和 `service`，返回草稿 |
| `/v1/document_translate` | POST | `format`、`content` 和可选的 `encoding`、`to`、`service`，返回译文内容、格式和编码 |
| `/v1/ocr_recognize` | POST | `image_base64` 接收 PNG/JPEG 的 Base64 或 Data URL，可选 `service` 与 `local_only` |
| `/v1/ocr_translate` | POST | 同上，可选 `translate_service` 与 `to`，一次完成识别和翻译 |
| `/v1/qr` | POST | 本机解码 `image_base64` 中的二维码，返回原始载荷 |
| `/v1/tts` | POST | `text` 必填，可选 `lang`、`service`、`local_only`，返回 `audio/wav` 或 `audio/mpeg` |
| `/v1/card` | POST | `text` 与成稿 `result` 生成 `image/png` 双语分享卡 |
| `/v1/collect` | POST | `text`、`result` 与 `save:true` 写入生词本，需单独授权 |

以上 16 个只读接口均可传 `"local_only":true`。回复的 `source` 只供本机判断语境，外部写作服务可收到回复大意。省略 `to` 时，回复使用桌面设置的外语。比如要接受对方提议的时间，可向 `/v1/reply` 提交以下 JSON。中英文预设可在本机直接生成草稿，发送由用户决定。

```json
{"text":"accept","source":"Does Friday at noon work for you?","to":"en","local_only":true}
```

### 输入限制

- HTTP 请求体和 MCP 每行消息上限为 16 MiB。普通 `text`、`source`、`draft` 和 `texts` 每段最多 65,536 个字符。`selection` 须为原文中的连续片段，最多 38 个字符。`instruction` 最多 2,000 个字符。
- 查词最多 256 个字符，朗读最多 4,096 个字符。生词本的 `text`、`result` 各最多 4,096 个字符，分享卡各最多 8,192 个字符。
- PNG、JPEG 解码后最多 11 MiB，长边最多 16,384 像素，总计最多 2,400 万像素。
- 文档解码后最多 8 MiB。可翻译内容最多 2,000 段、262,144 个字符，导出最多 11 MiB。`txt`、`md`、`markdown`、`srt`、`vtt` 可用 `utf8` 或 `base64`。`docx`、`epub`、`pdf` 使用 `base64`。PDF 译文保存为 Markdown。接口返回的 TXT 保留原有换行，末尾缺少换行时补一个 LF。桌面另存 TXT 沿用原文件的文末换行状态。

### 桌面交互

以下接口仅限本机应用。`GET /config` 或 `POST /config` 返回端口、服务 ID、语言和开关摘要。`POST /selection_translate` 翻译前台选区。`POST /input_translate` 把 `text` 交给浮窗，沿用桌面设置。指定 `service` 或 `local_only` 时请用 `/v1/translate`。

需要交互截图时，本机应用可向 OCR 接口提交 `{"screenshot":true}`。试用台接收用户选取的图片。旧版未加 `/v1` 的 OCR 路径仍兼容空对象触发截图和 `image` 字段。

## MCP

`ribotran mcp` 通过标准输入输出提供 Model Context Protocol，桌面端可以处于关闭状态。支持 `server/discover` 和 `initialize` 两种接入流程。客户端用 `tools/list` 获取清单，再用 `tools/call` 执行工具。

默认提供与试用台一致的 16 个本机只读工具。返回值包含结构化 JSON 或原生图像、音频块。在试用台把示例格式切到「MCP」，复制结果即可用作 `tools/call` 的 `params`。

长图识别期间仍可发送 `ping`。用 `notifications/cancelled` 的 `params.requestId` 取消排队中或正在运行的工具调用。编号类型须一致，例如数字 `1` 和字符串 `"1"` 对应两个请求。收到取消通知后，排队中的调用会跳过执行，运行中的调用会在下一处可取消的步骤停止并丢弃结果。已发出的外部请求与已完成的写入仍然有效。

普通调用按接收顺序执行。接收和执行时都会检查「仅限本机处理」，任一时点开启，调用就只允许本机处理。队列最多容纳 16 条消息，等待中的消息合计最多 16 MiB。收到 `Server busy` 时请等已有请求完成后再试。关闭标准输入会让已接收的任务继续执行到结束。

在「接入与权限 → 更多接入方式」中可以复制完整 MCP 配置或 Codex 注册命令。手动启动时，根据任务选择一条命令。

```sh
ribotran mcp                                     # 仅本机
ribotran mcp --allow-remote                      # 允许调用已配置的外部服务
ribotran mcp --allow-remote --allow-collection   # 同时允许写入生词本
```

桌面设置改变后，重新请求 `tools/list` 和 `ribotran_services` 即可确认生效的权限。开启「仅限本机处理」后，已连接的客户端只会查到 16 个只读工具。工具参数中的 `"local_only":true` 可把单次调用收紧到本机。每次调用 `ribotran_collect` 还须提交 `"save":true`。

## 命令行

`ribotran` 可从参数或 UTF-8 标准输入读取文字。`--json` 直接输出结果，例如单条翻译返回含 `text` 的对象，批量翻译返回字符串数组。`ocr` 默认跟随桌面截图识别设置。单次识别可加 `--service rapid` 使用内置 Rapid OCR，或加 `--service system` 使用系统 OCR。`tts` 和 `document` 的 `--out` 需指定新文件名。命令行的 `services` 是只读调用，`can_collect` 始终为 `false`。写入需单独使用 `collect` 并明确传入 `--save`。

`ribotran --json skill` 返回 `name`、`markdown` 和 `configured_http`。后者只包含本机地址 `base_url` 和保护开关 `auth_required`。服务关闭或配置不可读时，该字段为 `null`。地址来自已保存的设置，调用前请用 `GET /` 核对在线状态。

```sh
ribotran skill
ribotran --json lookup --service ecdict --local-only apple
ribotran --json ocr note.png --service rapid --local-only
ribotran --json services --local-only --check
ribotran --json reply --source 'Does Friday at noon work for you?' --to en --local-only accept
```

以上回复示例使用本机预设。下面的自由回复、翻译、写作等示例需先配置对应的本机服务。

```sh
ribotran --json reply --source 'Are you free on Friday?' --to en --local-only '周二上午十点开会，周五我休假。'
ribotran --json translate --to zh --local-only 'Good morning.'
ribotran --json batch --to zh --local-only '["Good morning.","See you soon."]'
printf 'Good morning.\n' | ribotran --json translate --service translategemma --to zh --local-only
ribotran --json action --action proofread --local-only 'please send the report'
ribotran --json tts --lang en --local-only --out speech.wav 'Good evening.'
ribotran --json document notes.md --out notes-zh.md --to zh --local-only
```

用 `ribotran --help` 查看完整命令清单。`services --check` 检查本机运行时与模型。`ribotran check` 会尝试向自选模型发送一条 `hello`。开启「仅限本机处理」后，命令会在读取模型密钥之前退出，返回 `69` 并保留上次检查记录。脚本请先检查退出码，`0` 表示成功，`64` 表示配置或输入问题，`69` 表示服务调用或检查失败，`74` 表示输入输出错误。

`ribotran --json check --verbose` 增加请求、响应和错误详情。报告去掉地址中的用户信息、查询和片段，并遮盖已知密钥、常见认证头和凭据字段。自定义路径、普通字段、提示词和服务返回的其他内容仍可能包含隐私。请在本机检查后再分享诊断输出。

## 本机模型

Rapid OCR 随应用安装，首次识别即可离线完成。运行 `ribotran --json services --local-only --check`，查看 `ocr` 中 `id` 为 `rapid` 的项目。`ready` 表示内置模型文件是否就绪，`default` 表示当前是否选用该服务。

桌面端在翻译、动作和朗读详情页显示可选模型的准备状态。「开放服务 → 接入与权限 → 检查可选模型」可以集中检查安装结果、端口和当前声线。

| 模型 | 用途 | 运行方式 | 体积与说明 |
| --- | --- | --- | --- |
| Qwen3 1.7B | 日常翻译、语境解读、写作 | 本机 Ollama `qwen3:1.7b` | 约 1.4 GB，综合能力较完整 |
| Qwen3 0.6B | 短句翻译、校对和快速动作 | 本机 Ollama `qwen3:0.6b` | 约 523 MB，时间与否定语气建议复核 |
| TranslateGemma 4B | 专用翻译 | 本机 Ollama `translategemma:4b` | 约 3.3 GB |
| Rapid OCR | 截图与图片文字识别 | 应用内置推理与 PP-OCRv6 Tiny | 随应用安装，离线可用 |
| GLM-OCR | 复杂版面文字识别 | 本机 Ollama `glm-ocr:q8_0` | 约 1.8 GB |
| Kokoro 82M | 多语语音合成 | 本机 Kokoro-FastAPI | 默认端口 `8880`，可选声线与 `0.5–2` 语速 |
| Phonon 31M | 英文语音合成 | 本机 Ollama `phonon` | 约 113 MB，支持默认、Zoey、Easton 声线 |

系统语音、macOS Vision、Windows.Media.Ocr 和二维码识别随系统或应用提供。`"local_only":true` 仅允许内置本机类别的服务。自选兼容模型地址可能代理到远程主机，按外部服务处理。Ollama 和 Kokoro 只连接 `127.0.0.1` 上配置的端口，拒绝跨主机重定向。

安装 Ollama 后可按需拉取模型。

```sh
ollama pull qwen3:0.6b
ollama pull qwen3:1.7b
ollama pull translategemma:4b
ollama pull glm-ocr:q8_0
ollama pull phonon
```

启动本机 Kokoro-FastAPI 后，在「设置 → 朗读」中把端口设为服务实际端口，选择 `auto` 或已安装声线并检查。日语需要 Kokoro 环境安装 UniDic。中文可以使用系统语音或 Kokoro。

## 服务目录

在「翻译」页切换「引擎」「截图」和「术语」。大模型、离线英汉词典、系统 OCR、Rapid OCR、二维码和系统语音常驻各自的列表。其余项目通过「添加服务」选入，在详情页可移除。点「设为默认翻译」或「设为默认词典」后，勾号分别标记两个用途的选择。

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
