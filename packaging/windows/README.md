# RiboTran 0.1.0 · Windows x64

在 Windows 10 或 11 上将 ZIP 完整解压到本地文件夹，双击 `ribotran.exe`。从系统托盘进入「设置 → 翻译」，选择语言和翻译服务。系统 OCR 需要安装相应的语言包。

## 阅读与写作

| 操作 | 快捷键 |
| --- | --- |
| 翻译选中的文字 | `Ctrl+Alt+A` |
| 框选屏幕并翻译 | `Ctrl+Alt+S` |
| 润色选区并写回 | `Ctrl+Alt+F` |
| 在原处翻译指针下的段落 | `Ctrl+Alt+D` |
| 在原处翻译整个窗口 | `Ctrl+Alt+Shift+D` |

在托盘菜单选「翻译文件…」，可阅读文档或翻译字幕。另存时请选择新文件名。网页翻译需另装 Chrome 或 Edge 扩展，并在桌面端开启本机 HTTP 服务，端口为 `60828`。

## 开放服务

在设置里按 `Ctrl+4` 打开「我的服务」。选择并验证词典、翻译、写作、图片识别和朗读服务。点击「复制给 Agent」，将说明粘贴到本机 Agent 并追加任务。常用 Codex 或 Claude Code 时，在「接入与权限」安装技能。移动解压目录后请在同一处更新路径。

可在程序所在目录打开 PowerShell，用内置词典验证本机接入。

```powershell
.\ribotran.exe --json lookup --local-only --service ecdict apple
```

系统凭据管理器保存服务商密钥。遇到「密钥读取失败」请在对应设置页点「重试」。在线服务会收到相应内容，处理敏感信息时请使用本机引擎并关闭并行翻译。

[使用指南](https://github.com/codephage2020/RiboTran/blob/main/docs/usage.md) · [接入指南](https://github.com/codephage2020/RiboTran/blob/main/docs/integrations.md) · [下载与校验](https://codephage2020.github.io/RiboTran/#download) · [发布记录](https://github.com/codephage2020/RiboTran/releases)
