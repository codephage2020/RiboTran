<h1 align="center">
  <img src="packaging/icons/RiboTran.svg" width="72" height="72" alt=""><br>
  RiboTran
</h1>

<p align="center"><strong>读懂这一句，写好下一句。</strong></p>

<p align="center">
  在 macOS 和 Windows 上划词翻译、解读短语、起草外语回复。<br>
  在 RiboTran 配好服务，Agent 和你的应用就能沿用同一套设置。
</p>

<p align="center">
  <a href="https://codephage2020.github.io/RiboTran/#playground">在线体验</a> ·
  <a href="docs/releases/0.1.0.md">0.1.0 版本说明</a> ·
  <a href="https://codephage2020.github.io/RiboTran/#download">下载与校验</a> ·
  <a href="docs/usage.md">使用指南</a> ·
  <a href="docs/integrations.md">开放服务</a> ·
  <a href="https://github.com/codephage2020/RiboTran/issues">反馈问题</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="pages/dark-translate.png">
    <img src="pages/translate.png" width="400" alt="划词翻译浮窗显示中文译文，下方可朗读、改写、起草回复或复制">
  </picture>
</p>

## 开始使用

[下载区](https://codephage2020.github.io/RiboTran/#download)列出 macOS 15 及以上（Apple 芯片）、Windows 10 / 11 x64 和 Chrome / Edge 扩展。安装包准备期间，可以[体验示例](https://codephage2020.github.io/RiboTran/#playground)或[从源码运行](docs/development.md#从源码运行)。

1. 从首次打开的浮窗点「试译周五的邀请」或「离线试查」。内置英汉词典可以直接查 `code review`。在「设置 → 翻译」选好语言、引擎和个人术语。
2. 选中一句外语，点划词条上的翻译图标，或按 `⌥A` / `Ctrl+Alt+A`。Mac 首次读取选区时需要[辅助功能权限](docs/usage.md#权限与故障排查)。
3. 点「帮我回」或按 `⌘R` / `Ctrl+R`，选择回复意图，或用中文写下大意。核对草稿后复制到原应用。自定义回复需要可用的写作模型。

## 开放服务

**服务和密钥在 RiboTran 里管理。** 新配置默认关闭 HTTP。使用浏览器扩展或 HTTP 客户端时，在「设置 → 开放服务」开启，默认端口 `60828`。在「设置 → 开放服务 → 我的服务」按用途选择默认翻译、查词、写作、图片识别和朗读服务，也可以设置生词本。点「验证」检查当前选择。外发示例会先显示内容和接收方。

从菜单栏或系统托盘点 **复制给 Agent**，把说明粘贴到能使用本机工具的 Agent，再写上任务。下面这条可以直接试用。

> 给我的阅读器加上离线查词。选中英文单词后，在原文旁显示中文释义。用 apple 验证。

常用 Codex 或 Claude Code，可在「开放服务 → 接入与权限」安装个人技能。在新对话里就能让 Agent 识别截图或翻译字幕。只发送接入说明时，Agent 会先用内置词典查 `apple`，验证本机接入。

| 想做什么 | 推荐入口 |
| --- | --- |
| 让 Agent 按需使用工具 | [MCP](docs/integrations.md#mcp) 默认提供 16 个本机只读工具。 |
| 处理本机文件 | [命令行](docs/integrations.md#命令行)接收文件路径，可用 `--json` 读取结果。 |
| 在应用或脚本里接入 | [HTTP](docs/integrations.md#http-快速接入) 提供工具清单、OpenAPI 和调用示例。 |

省略服务 ID，下一次调用会跟随 RiboTran 中保存的选择。MCP 和命令行可独立运行。HTTP 客户端与浏览器扩展需要桌面端开启监听。

## 快捷键

| 操作 | macOS | Windows |
| --- | --- | --- |
| 翻译选中的文字 | `⌥A` | `Ctrl+Alt+A` |
| 框选屏幕并翻译 | `⌥S` | `Ctrl+Alt+S` |
| 对照润色草稿，确认后替换选区 | `⌥F` | `Ctrl+Alt+F` |
| 原处翻译指针下的段落 | `⌥D` | `Ctrl+Alt+D` |
| 原处翻译整个窗口 | `⇧⌥D` | `Ctrl+Alt+Shift+D` |

在对照页按 `⌘Enter` / `Ctrl+Enter` 确认替换，按 `Esc` 保留原文。选区无法核实时可复制草稿。在「设置 → 触发」里可以改键。要临时切换目标语言，在浮窗按 `⌘L` 或 `Ctrl+L`。更多操作见[浮窗和设置快捷键](docs/usage.md#快捷键)。

## 内容与隐私

- **截图识别**　新安装默认用内置 Rapid OCR，首次识别即可离线完成。升级保留原有选择。在「设置 → 翻译 → 截图」可切换为系统 OCR。截图翻译会把识别出的文字交给所选翻译服务。
- **本机处理**　在「设置 → 触发」开启「仅限本机处理」，浮窗、文档、浏览器扩展和 Agent 共用这一限制。内置词典、二维码识别和系统朗读也可在本机运行。还可以按需准备 [Qwen3、TranslateGemma、GLM-OCR 等本机模型](docs/integrations.md#本机模型)。
- **外部服务**　在线翻译会收到待译文字，并行翻译会发给多个服务。云端 OCR 和图片翻译会收到截图。单次调用也可收紧范围。CLI 使用 `--local-only`，HTTP 和 MCP 请求使用 `"local_only": true`。
- **密钥与权限**　服务商密钥保存在 macOS 钥匙串或 Windows 凭据管理器。升级后如遇系统授权提示，请核对访问请求。开放服务访问令牌与服务商密钥分别管理。[查看权限和故障排查](docs/usage.md#权限与故障排查)。

## 文档

[翻译文件](docs/usage.md#翻译文件) · [浏览器扩展](docs/usage.md#浏览器扩展) · [Agent 接入](docs/integrations.md#交给-agent) · [服务目录](docs/integrations.md#服务目录) · [开发与测试](docs/development.md) · [设计规范](docs/design.md) · [签名与发版](docs/releasing.md)

请通过 [Issues](https://github.com/codephage2020/RiboTran/issues) 提交系统版本、应用版本和复现步骤。公开日志或截图前，请遮挡密钥、账户、个人路径和私人内容。

RiboTran 采用 [Apache-2.0](LICENSE) 许可。界面图标来自 [Kubai Line](https://icons.kubai.design/docs/guides/line/)。第三方许可见 [NOTICE](NOTICE)。
