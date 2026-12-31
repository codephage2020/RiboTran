# 开发指南

[回到首页](../README.md) · [构建](#从源码运行) · [代码结构](#代码结构) · [测试](#测试) · [本地打包](#本地打包) · [签名与发版](releasing.md)

## 从源码运行

0.1.0 将桌面端、命令行和 MCP 放在同一个可执行文件中。开发接口时可以先运行 `ribotran --json lookup --service ecdict --local-only apple` 验证内置词典。调试 HTTP、划词或截图时请启动桌面端。

使用 Git、Rust 1.94 或以上版本和 Cargo。建议使用当前稳定版工具链。下面的命令均从仓库根目录执行。

```sh
git clone https://github.com/codephage2020/RiboTran.git
cd RiboTran
```

### macOS

应用包面向 macOS 15 及以上版本。安装 Xcode 命令行工具，确认 `xcrun swiftc`、对应的 macOS SDK 和 Python 3 可用。在 Apple 芯片 Mac 上运行下面两条命令，即可启动包含原生辅助程序的应用包。

```sh
scripts/build-app.sh
open build/RiboTran.app
```

开发时，`cargo run --locked -p ribotran` 可直接运行主程序。要调试完整应用包，用 `scripts/build-app.sh debug`。打包脚本编译截图辅助程序 RiboCapture 和朗读辅助程序 RiboSpeech。SDK 含有 Foundation Models 时也会编译 RiboReading。本机 AI 还需要 macOS 26 或以上版本和可用的系统模型。

- **着色器** GPUI 启用了 `runtime_shaders`，构建时可省去单独的 Metal Toolchain。
- **OCR** 新安装默认在后台初始化内置 Rapid OCR。三个模型资源随程序编译，启动时校验内容，首次加载时短暂写入独立临时目录。来源和许可见 [NOTICE](../NOTICE)。选择系统 OCR 时，应用会用内置中英样图预热 Vision。要在签名后立即验证 Vision，运行 `RIBOTRAN_PREPARE_OCR=1 scripts/build-app.sh`。首次准备最多等待四分钟。
- **开发签名** 在本机保留原有的 `RiboTran Development` 签名身份。首次创建可参考 [Apple 钥匙串证书助理](https://support.apple.com/zh-cn/guide/keychain-access/kyca8916/mac)。构建脚本优先使用这份身份。替换使用证书签名的应用前，脚本会用旧版的[指定要求](https://developer.apple.com/library/archive/technotes/tn2206/_index.html)校验新包。签名或校验失败时保留旧包。macOS 对自签开发包还可能按可执行文件的代码目录哈希（CDHash）检查钥匙串访问权限。即使证书相同，重编译后也可能需要用户再次在系统窗口授权。请保留原有钥匙串条目。
- **隔离测试** `RIBOTRAN_CODESIGN_IDENTITY` 优先于自动选择。临时签名随二进制变化，可能触发钥匙串、辅助功能和屏幕录制的重新授权。CI 预览、正式发布和日常开发各用独立目录。首次构建缺少开发证书时，脚本会提示临时签名的影响。公开分发需要 [Developer ID 签名及公证](releasing.md#一次性签名准备)。
- **升级兼容性** 保持包标识、钥匙串服务名和账户名稳定。读取旧版服务凭据时，仅在分类型的账户缺失时查询旧名称。读取被拒绝时保留原条目和配置。模型密钥、服务字段、开放服务访问令牌分别记录读取结果。

安装 Node.js 22 或 24 后，在子 Shell 中执行以下命令，可单独验证临时签名包和桌面接口。

```sh
(
  set -e
  export RIBOTRAN_BUILD_DIR="$PWD/build/ci-local"
  RIBOTRAN_CODESIGN_IDENTITY=- scripts/build-app.sh
  python3 scripts/test-desktop.py
)
```

默认测试会打开文档、截图和翻译窗口，验证双栏文章送译顺序。使用 `python3 scripts/test-desktop.py --background` 可跳过这些窗口操作，保留整页 OCR、MCP 和 HTTP 检查。完整桌面验收使用默认模式。

### Windows

使用 Windows 10/11 x64、Visual Studio C++ 构建工具、Windows SDK 和 Rust 的 x64 MSVC 工具链。在 PowerShell 运行以下命令，启动后从系统托盘进入应用。

```powershell
cargo build --locked -p ribotran
.\target\debug\ribotran.exe
```

上面的路径使用 Cargo 默认输出目录。下载便携包后，在解压目录中运行 `.\ribotran.exe`。测试系统 OCR 时，请安装相应语言的 OCR 组件。

## 整页 OCR 验收

两端通过 Node.js 调用打包程序，对同一组页面分别检查全新配置的 Rapid OCR 和可选的系统 OCR。运行 `node --test scripts/test-ocr.cjs` 可单独验证评分规则。[样本说明](../tests/ocr/README.md)列出了测试命令、参考文本来源、阅读顺序和表格要求。Windows 便携包测试优先使用自托管运行器附带的 Node.js，也可以使用 PATH 中的 `node.exe`。

Rapid 的补读只使用本页图像。两列表格在完整网格下按横竖线恢复；只有横线时，要求整页呈“列标题 + 说明句”结构、有可辨认的表头底纹，并逐行核对分隔线，普通双栏仍按段落阅读。快捷键正文通过字形匹配与两次不同的标记替换定位符号，稀疏菜单列会在共享预算内以较低对比度补读一次，菜单还会检查多行对齐和相邻按键。回归时请同时检查浅色、深色、单独键帽、组合键、低对比修饰键和同版式的无符号对照页，记录核对前后的原文。对数字范围、网址和代码，分别核对横线种类、大小写和空白。

## 代码结构

| 目录 | 主要职责 |
| --- | --- |
| [crates/app](../crates/app) | GPUI 浮窗、设置、文档、菜单与快捷键，开放服务和命令行 |
| [crates/core](../crates/core) | 配置与密钥、翻译服务、模型协议、流式响应、文件格式、离线词典和 Rapid OCR |
| [crates/ocr-layout](../crates/ocr-layout) | 按文字框恢复多栏阅读顺序、表格行列和日志行，供 Vision、Windows OCR 和 Rapid OCR 共用 |
| [crates/macos](../crates/macos) | 辅助功能、剪贴板、按键、窗口、区域截图、Vision OCR 和朗读 |
| [crates/windows](../crates/windows) | UI Automation、剪贴板、SendInput、GDI 截图、Windows OCR、分享卡和朗读 |
| [crates/grid-compat](../crates/grid-compat) | 临时适配 Taffy 的 grid 0.18 接口，转发到上游 grid 1.0.1 或更高的 1.x 版本 |
| [packaging](../packaging) | 应用资源、Swift 辅助程序、图标、Windows 使用说明和浏览器扩展 |
| [skills/ribotran](../skills/ribotran) | 可随桌面端安装的个人技能，由 [agent.rs](../crates/app/src/agent.rs) 填入本机路径 |
| [pages](../pages) | GitHub Pages 模板、脚本、样式、实机截图，以及与内置试用台共用的请求代码 |
| [scripts](../scripts) · [工作流](../.github/workflows) | 测试、打包、运行器维护、发版与网站部署 |

[原处润色](../crates/app/src/state/improvement.rs)捕获原窗口、焦点控件、文本、范围和设置版本，生成后打开[对照页](../crates/app/src/panel/review.rs)。用户确认替换时再校验一次。校验失败保留原文，可手动复制草稿。

macOS 原生控件优先通过辅助功能直接写入。对于可编辑的网页输入框，应用先核对整框内容与 UTF-16 选区，再向原应用进程发送粘贴。每次确认只选一种写入方式，写入结果不明确时请检查原文。Windows 粘贴前会复核前台进程。两端临时使用剪贴板时都会先保存原内容，恢复时优先保留用户的新复制。Windows 面板需要前台焦点才能输入。材质、动效和平台适配见[设计规范](design.md)。

GPUI 当前依赖的 Taffy 固定使用旧版 grid 接口。[兼容包](../crates/grid-compat/src/lib.rs)只重新导出上游的 `Grid` 类型。[托管检查](../.github/workflows/verify.yml)会检查锁文件中来自注册表的实现版本。升级 GPUI 或 Taffy 时，复核 [grid 安全公告](https://github.com/advisories/GHSA-38c5-483c-4qqp)，在上游依赖支持修复版后移除适配和对应补丁。

[个人术语](../crates/core/src/glossary.rs)负责匹配、保护和还原。[批量翻译](../crates/app/src/glossary.rs)把本机结果与引擎结果按原位置合并。处理文档时，使用 `Document::translation_segments` 迭代可翻译片段，按顺序写入 `Translations` 后调用 `render_translations` 或 `save_translations`。带链接或多种样式的段落可对应多个片段。

### 开放服务的调用路径

[我的服务](../crates/app/src/settings/service_center.rs)展示用户按用途保存的默认值。[工具定义](../crates/app/src/api/tools.rs)集中定义名称、路径、参数和返回类型。[HTTP](../crates/app/src/server.rs)、[命令行](../crates/app/src/cli.rs)和 [MCP](../crates/app/src/mcp.rs) 共用[操作实现](../crates/app/src/api/operations.rs)。新增能力时请同步检查工具发现、OpenAPI、技能指南和文档示例。

[凭据读取](../crates/core/src/keychain.rs)区分条目缺失、系统拒绝与数据异常。[桌面状态](../crates/app/src/state.rs)记录受影响的模型、监听令牌和具体服务。重试时保留健康服务，验证外部示例前单独确认接收方。测试新版本请使用隔离配置和免密的本机模拟服务。`RIBOTRAN_CONFIG_DIR` 仅改变配置目录，系统凭据库仍属于当前系统账户。

## 测试

常规检查需要 rustfmt 和 Clippy。

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
python3 -B scripts/test-language.py --validate
python3 -B scripts/test-language.py --context --validate
python3 -B scripts/test-language.py --fidelity --validate
python3 -B scripts/test-language.py --appraisal --validate
```

[模型服务测试](../crates/core/tests/model_service.rs)使用本机模拟服务覆盖 SSE、普通 JSON、401 错误脱敏和上下文超限后的自动分段。

个人技能模板在 [SKILL.md](../skills/ribotran/SKILL.md)。`ribotran skill` 和桌面端安装功能共用该模板。HTTP 的 `/skill.md` 只使用公开的只读工具定义和监听地址。安装、移动和移除测试使用临时目录。

开放服务的网页客户端由 [内置试用台](../crates/app/src/server/console.js)和官网共用 [open-service.js](../pages/open-service.js)。改动内置页面后请重新编译应用，官网预览需重新运行 `python3 scripts/build-pages.py`。使用 Node.js 的测试会在临时环回端口验证 HTTP 状态、认证、请求正文、媒体文件和复制出的 cURL、Python、Node.js 示例。将 `PWSH` 指向本机 `pwsh` 可执行文件，可同时验证 PowerShell 命令。

```sh
node --test scripts/test-*.cjs
python3 scripts/test-pages.py
```

在 Mac 上构建应用包后，运行下面两项检查。扩展测试需要 Chrome，或将 `CHROME_BIN` 指向可用的 Chrome / chrome-headless-shell 可执行文件。桌面测试使用临时配置和模拟服务，检查 Agent 技能输出、本机程序路径、`/skill.md`、开放服务试用台、OpenAPI、16 个只读示例、网页分段、跨域限制、运行中切换仅限本机、术语占位符和源文件保护。输出的中位耗时和 P95 反映本机链路。

```sh
scripts/test-extension.sh
python3 scripts/test-desktop.py
```

在 Mac 上用 `RIBOTRAN_LOOKUP_REQUESTS=500 python3 scripts/test-desktop.py` 增加连续查词测试。先预热 12 次，再轮换普通词和技术短语，校验响应、用时和本机模拟服务调用数。内存为桌面主进程预热后、每 50 次及结束时采样的 RSS。模拟服务耗时、查词耗时和系统模型推理耗时分别评估。

### 工作消息回归

[语言测试](../scripts/test-language.py)使用虚构的工作消息和临时配置。`--validate` 可离线校验用例及错误对照。实际生成需要含 `RiboReading` 的 Mac 包和可用的系统模型。自定义构建目录时，将 `RIBOTRAN_BUILD_DIR` 指向包含 `RiboTran.app` 的目录。

```sh
python3 -B scripts/test-language.py --verbose
python3 -B scripts/test-language.py --context --verbose
python3 -B scripts/test-language.py --fidelity --verbose
python3 -B scripts/test-language.py --appraisal --verbose
```

分别记录首次运行、复测和人工判读。优先检查人物分工、否定、时间、数字、承诺、原文漏句与新增事实。规则可以识别已列出的偏差，流畅度和同义改写需要逐句复查。新的盲测在查看结果前锁定原文和预期，再将复现的错误加入回归。

第四组现含 79 条，其中 12 条为已评阅的多句消息，来信与回复人的意图可能冲突；另有 7 条从独立阅读结果提升为固定回归。用 `python3 -B scripts/test-language.py --appraisal --only '^long-' --verbose` 可单独复测这 12 条。与历史版本比较时，原有四组共 302 条，另列新增的 19 条，每条只计一次。首次接触的消息按冻结的要点逐条评阅，单独记录完整交付率和措辞评价。

### 命令行诊断

以下命令使用 macOS 应用包中的可执行文件。Windows 将命令开头的路径换成 `.\target\debug\ribotran.exe` 或解压后的 `.\ribotran.exe`。

```sh
./build/RiboTran.app/Contents/MacOS/ribotran --version
./build/RiboTran.app/Contents/MacOS/ribotran card --source "Hello" --result "你好" --out card.png
./build/RiboTran.app/Contents/MacOS/ribotran ocr card.png --service system --local-only
```

`ax` 查看前台应用、窗口和可读取的文本块，`ax --selection` 检查当前选区的读取路径。`check` 会向配置的模型发起一次真实请求并保存检查记录。`check --verbose` 可包含请求与响应细节。分享诊断结果前请移除私密正文、地址和凭据。

## 本地打包

输出目录为 `build/dist/`，每份包都带有独立的 `.sha256` 文件。

| 平台 | 命令 | 产物 |
| --- | --- | --- |
| macOS | `RIBOTRAN_BUILD_DIR="$PWD/build/review-macos" scripts/package-macos.sh local` | 当前架构的 `-local.dmg` 和 `RiboTran-<版本>-browser.zip` |
| Windows PowerShell | `.\scripts\package-windows.ps1 local` | `RiboTran-<版本>-Windows-x64-local.zip` |

macOS 打包还会运行格式检查和浏览器扩展测试，需要 Node.js 和 Chrome。上面的命令把测试程序放入单独的目录。可用 `RIBOTRAN_BUILD_DIR="$PWD/build/review-macos" python3 scripts/test-desktop.py` 检查打包所用的应用。Windows 打包会解压 ZIP，核对可执行文件的内容及路径脱敏结果。默认本地构建的更新入口指向 GitHub Releases。实机 `preview` 和正式构建使用 [Pages 下载区](https://codephage2020.github.io/RiboTran/#download)。

## 预览网站

在 macOS 终端运行以下命令。Windows PowerShell 可将 `python3` 换为已安装的 Python 3 命令，用 `Start-Process .\build\pages\index.html` 打开页面。

```sh
python3 -B scripts/test-pages.py
python3 -B scripts/test-release.py
node --test scripts/test-*.cjs
node --check pages/main.js
node --check pages/open-service.js
python3 scripts/build-pages.py --source-zip
open build/pages/index.html
```

本机打包后可运行 `python3 scripts/build-pages.py --local-version 0.1.0`。版本号与本机产物一致时，预览页会校验并链接 `build/dist` 内的桌面包和同版本扩展。使用 `build/pages/index.html` 打开预览，保留相邻的 `dist` 目录。

默认生成带有当前应用版本号的准备页面，主按钮打开网页体验。用 `--source-zip` 同时归档重建网站所需的脚本、图标、版本信息、示例图片和素材。`python3 scripts/build-pages.py --repository codephage2020/RiboTran` 会查询线上稳定版。已有稳定版时，构建器匿名下载三份分发包并验证 SHA-256。网站目录只收录 HTML、样式、脚本、图标、截图和许可声明。部署和签名步骤见[实机测试与发版](releasing.md)。
