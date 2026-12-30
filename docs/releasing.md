# 实机测试与发版

[回到首页](../README.md) · [本地打包](development.md#本地打包) · [签名准备](#一次性签名准备) · [运行器维护](#运行器维护)

仓库所有者向 `main` 推送或手动启动[常规检查](../.github/workflows/verify.yml)时，GitHub 在 Ubuntu 上检查网页、发版脚本、运行器保护规则和锁文件中的 grid 版本。

公开仓库的常规检查还会在一次性 Windows 虚拟机上运行[真实剪贴板测试](../crates/windows/tests/clipboard.rs)。测试独占新建的非交互窗口站，在隐藏的编辑框里粘贴、撤销并恢复测试数据，核对后续复制受到保护。创建隔离环境失败、测试未执行或恢复失败都会使检查失败。

完整应用的实机验收、打包和签名在两台自托管电脑上执行。Mac mini 负责 macOS，Windows 电脑负责 Windows。仓库所有者手动发起实机工作流，两台电脑各自核验当前 `main` 上已审查的完整提交号。拉取请求保持关闭。

## 准备 0.1.0

[0.1.0 版本说明](releases/0.1.0.md)同时用于仓库和 GitHub Release。发布说明描述实际功能和安装方式，签名、公证、解压与验签结果以工作流记录为准。

```sh
python3 -B scripts/release.py version
python3 -B scripts/test-release.py
node --test scripts/test-stage-release.cjs
```

核对工作区、锁文件、Info.plist、扩展清单和版本说明中的版本号。更新[使用指南](usage.md)、[接入指南](integrations.md)、Windows 随包说明、官网和仓库简介。确认版本说明内的链接在 GitHub Release 中也能直接打开。

### 内测验收

记录候选提交、系统版本、模型、语言对和包的 SHA-256。完成[工作消息回归](development.md#工作消息回归)，逐项复核漏句、反义、数字、时间、分工和承诺。自动检查、人工判读和真机操作分别记录。

两台机器都要准备 Node.js 22 或 24，运行[整页 OCR 验收](../tests/ocr/README.md)。Windows 至少需要一个可用的系统 OCR 语言包。记录日志里的 `System OCR packs`，按实装语言报告成绩。验证中文引擎配合英文引擎复核的路径时，需要中、英文包同时可用。

用 `--compare` 分别检查默认 Rapid OCR 和系统 OCR 的逐页错误率、阅读顺序、关键字段和表格行列。默认 Rapid 每页均须 `PASS`。系统 OCR 采用相同门槛，单列准确度与 `FAIL` 明细。两份结果必须完整，`measured` 均为零，任一引擎出现空结果、崩溃、超时或其他 `ERROR` 均阻断验收。macOS 还需用默认桌面模式核对双栏全文送译，检查 HTTP 和 MCP 返回的整张发票。

#### 复验候选包

在[本地打包](development.md#本地打包)所用的仓库根目录执行，保留同批次的包和 `.sha256` 文件。Mac 的 `RIBOTRAN_BUILD_DIR` 指向生成该 DMG 的 `RiboTran.app` 所在目录。[验证脚本](../scripts/release.py)只读挂载镜像，逐项比对应用文件和执行权限，检查架构、签名、安装链接和扩展 ZIP，结束后卸载。

```sh
RIBOTRAN_BUILD_DIR="$PWD/build/review-macos" python3 -B scripts/release.py verify build/dist --mode local
```

Windows 使用已登录、解锁的 x64 桌面，准备系统 OCR 语言包和语音。用 PowerShell 5.1 或 7 验证可信的本地 ZIP。[测试脚本](../scripts/test-windows.ps1)解压后用临时配置验证本机限制、查词、术语、回复、Markdown 导出、OCR 和 WAV。最后主屏短暂出现白底与浮窗，请保持无遮挡。取景受阻时脚本会从屏幕中心移到四角，最多尝试五个位置。首个背景合格的画面用于检查浮窗内容和四角透明度。日志中的 `Panel capture` 给出取景位置序号、缩放比例和检查结果。

```powershell
.\scripts\test-windows.ps1 -Zip .\build\dist\RiboTran-0.1.0-Windows-x64-local.zip
```

复验正式包时，Mac 改用对应的构建目录、原签名身份 `RIBOTRAN_CODESIGN_IDENTITY` 和 `--mode public`，核对开发者身份、时间戳、强化运行时、公证票据和 Gatekeeper。Windows 指定去掉 `-local` 后缀的正式 ZIP，脚本会检查 Authenticode 签名和时间戳。上述复验命令只检查现有产物。

#### 真机操作

1. 在独立测试账户首次启动，一分钟内完成第一次查词或翻译。开启「仅限本机处理」，用模拟服务确认混合翻译、截图、朗读和 Agent 的外发次数为零。
2. 准备可用的写作模型。在系统文本编辑器和浏览器输入框分别写两遍 `We is ready.`，剪贴板放入测试标记。选中第一处，按 `⌥F` / `Ctrl+Alt+F`，在对照页按 `Esc`，检查原文保持完整。再次生成后按 `⌘Enter` / `Ctrl+Enter`，核对仅第一处替换一次，剪贴板标记保留。
3. 分别在生成时改选第二处、切换窗口、再次按润色键取消，并在 Mac 上用未授予辅助功能权限的环境测试。两处原文和剪贴板都应保持原状。选区无法核实时另测「复制草稿」。另存文件时核对链接、字幕时间轴和源文件校验值。
4. 在 Mac 测试账户开启 VoiceOver。按 VoiceOver 修饰键配合左右方向键浏览，配合空格激活。听取原文输入框和对照页的「原文」「改写」、风险提示、「保留原文」「替换选区」。记录实际播报和操作后的焦点。用虚构密钥确认隐藏字段只播报遮蔽信息，结束后恢复原读屏设置。
5. 重复开关浮窗、翻译长文档并中途停止，记录首次响应、P50、P95、峰值与空闲后内存。保留失败请求和复现条件。

建议邀请 20 位经常处理双语工作消息的自愿体验者连续试用两周。按参与者自愿提供的匿名计数，记录首分钟成功人数、草稿采用数与生成数、首日完成任务者中第七天仍使用的人数，以及同一周同时使用桌面和 Agent 的人数。展示人数及分母，标出失访。只收必要计数，保留消息、截图和密钥在参与者本机。另行询问购买意愿和可接受价格，将访谈反馈与实际购买分开统计。

### 预先准备发布说明

可以先保存一个 `v0.1.0` 草稿，目标指向完整的 `main` 提交号，标题为「RiboTran 0.1.0 · 待签名与校验」。勾选预发布标记，保持草稿，附件留空。正文使用下列命令输出的内容。正式上传会逐项核对提交、正文、草稿状态和附件摘要。

```sh
node -p "require('./scripts/stage-release.cjs').releaseNotes('0.1.0')"
```

正式 `draft` 工作流只接续目标提交和正文相符的草稿。六份附件校验完成后，工作流会去掉标题后缀和预发布标记，仍由维护者手动公开。`preview` 使用按提交区分的独立标签，只用于演练。

**已有草稿指向旧提交时**，先留存原草稿 ID、提交、正文和附件清单，核对新 `main` 的完整 SHA 和双机验收结果。只有同名草稿唯一、仍标记待签名和预发布、附件为空且 Git 标签尚未创建时，才由维护者确认后编辑原草稿。保留 `tag_name`、标题、`draft=true` 和 `prerelease=true`，更新 `target_commitish` 与正文。保存后回读全部字段、附件数和远端 `main`，逐项一致再运行 `draft`。已有附件或标签时保留现场，按原提交核查。

## 选择一次构建

1. 核对本地提交、依赖锁文件、构建脚本和工作流。用 `git rev-parse HEAD` 取得已审查提交的完整 40 位 SHA，核对它与远端 `main` 一致。
2. 在 [RiboTran CI and Release](https://github.com/codephage2020/RiboTran/actions/workflows/release.yml) 点 **Run workflow**。分支选 `main`，在 `revision` 粘贴完整 SHA，选择 `mode`。也可在已审查的仓库目录用下面的命令运行。
3. 在运行摘要核对双机结果及同一提交的[常规检查](https://github.com/codephage2020/RiboTran/actions/workflows/verify.yml)。公开仓库需同时通过网页与脚本、独立剪贴板、macOS 实机、Windows 实机四项检查。分支前进后请重新核对提交，再发起新任务。

```sh
gh workflow run release.yml --repo codephage2020/RiboTran --ref main -f mode=ci -f revision="$(git rev-parse HEAD)"
```

| 模式 | 运行内容 | 结果 |
| --- | --- | --- |
| `ci` | 格式、Clippy、工作区测试、打包、解包与运行检查 | 两台机器各自保存测试包 |
| `check` | 检查版本、证书、Apple 公证和 Windows 签名工具 | 绿色代表检查完成，签名就绪状态单列 |
| `preview` | 测试双平台打包、传递校验结果、上传和回读 | 预览草稿只含离线网页 ZIP 和 SHA-256，应用包留在本机 |
| `draft` | 签名、公证、时间戳和解包验签 | 正式草稿含 DMG、Windows ZIP、浏览器扩展和对应的三个 SHA-256 文件 |

工作流里的 `protect` 仅供仓库私有阶段首次部署。公开后只允许表中的四种模式。各平台签名之前和之后都会检查二进制里的用户路径。

## 发布稳定版

### 一次性签名准备

- **Mac mini**。登录运行器账户，用 Xcode 的 Accounts → Manage Certificates 创建含私钥的 [Developer ID Application](https://developer.apple.com/help/account/certificates/create-developer-id-certificates/)，或导入已有的证书与私钥。使用 [Apple 专用密码](https://support.apple.com/zh-cn/102654)，在该账户终端运行下面的命令，按提示输入专用密码。凭据保存在本机钥匙串。首次签名遇到系统授权提示时在 Mac mini 本机确认。
- **Windows**。在运行器账户安装 Windows SDK 和受信任的代码签名证书提供程序。证书与私钥关联应能在 `Cert:\CurrentUser\My` 中识别。USB 令牌或云端密钥服务需支持 [Windows SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/using-signtool-to-sign-a-file)。令牌 PIN 或签名确认在设备上完成。

```sh
xcrun notarytool store-credentials RiboTran --apple-id "你的 Apple 账号邮箱" --team-id "你的 Team ID"
```

[仓库变量](https://github.com/codephage2020/RiboTran/settings/variables/actions) 中的 `RIBOTRAN_RELEASE_REPO` 应为 `codephage2020/RiboTran`。每个平台仅有一个符合条件的证书时自动选择。多证书环境可指定 `RIBOTRAN_CODESIGN_IDENTITY` 或 `RIBOTRAN_CERT_THUMBPRINT`。Apple 公证配置名默认 `RiboTran`，可用 `RIBOTRAN_NOTARY_PROFILE` 指定。Windows 默认使用 DigiCert RFC 3161 时间戳服务，可用 `RIBOTRAN_TIMESTAMP_URL` 指定其他服务。私钥、专用密码和 PIN 留在签名设备上。草稿步骤使用 GitHub 发放的单次工作令牌。

### 复核和发布

1. 核对 `Cargo.lock`、应用版本、`packaging/Info.plist` 和 `packaging/browser-extension/manifest.json`，确认 `check` 显示双端签名就绪。用 `preview` 做一次演练，解压离线网页并打开 `index.html`。预览始终保留为草稿。
2. 用同一提交运行 `draft`。Mac mini 进行 Developer ID 签名、公证、装订和 Gatekeeper 验证。Windows 使用 SignTool 完成 Authenticode 签名、RFC 3161 时间戳和解压验签。两端只交换校验结果，再从各自机器上传已验证的附件。
3. 在 [Releases](https://github.com/codephage2020/RiboTran/releases) 复核标签 `v主版本.次版本.修订号`、提交、六件附件和校验值。中断时先核对现有草稿和 `main`，原提交及摘要一致时可重跑失败任务。带「待签名与校验」或「附件校验中」标记的草稿仍需完成校验。
4. 在干净的用户环境实测首次启动、权限、划词和回填、文件另存及扩展连接。由维护者手动发布最新稳定版。[Pages 工作流](../.github/workflows/pages.yml) 会匿名下载三份安装包并校验 SHA-256，再更新[下载区](https://codephage2020.github.io/RiboTran/#download)。修改网页后可手动运行 Pages。

### 单独验证签名包

排查某个平台的签名问题时，可在对应设备上直接运行打包脚本。以下命令会使用本机签名身份，macOS 会向 Apple 提交公证，Windows 会请求时间戳。输出保存在 `build/dist/`，上传草稿由上面的工作流完成。

macOS 正式包需要含 Foundation Models 的 macOS 26 或更新 SDK，以及 Xcode 的 `notarytool` 和 `stapler`。把示例身份替换为钥匙串中的完整证书名称。

```sh
RIBOTRAN_BUILD_DIR="$PWD/build/ci-public" \
RIBOTRAN_RELEASE_REPO=codephage2020/RiboTran \
RIBOTRAN_CODESIGN_IDENTITY="Developer ID Application: 证书名称 (TEAMID)" \
RIBOTRAN_NOTARY_PROFILE=RiboTran scripts/package-macos.sh public
```

Windows 在配置好证书和提供程序的 PowerShell 中执行。

```powershell
$env:RIBOTRAN_RELEASE_REPO = 'codephage2020/RiboTran'
.\scripts\package-windows.ps1 public
```

### 网站部署

Pages 来源为 GitHub Actions。`github-pages` 环境的分支规则允许 `main`，标签规则为 `v[0-9]*.[0-9]*.[0-9]*`。首次发布前可[离线预览](development.md#预览网站)并手动部署准备页。准备页展示应用版本、源码入口和在线示例。稳定版发布后，网站按公开标签显示版本并提供下载。

手动部署会在上传前核对远端 `main`。排队或构建期间若有新提交，旧任务会跳过上传和部署。此时请从最新 `main` 发起新任务。稳定版发布则按最新公开标签校验完整版本号、附件名称和 SHA-256。

## 运行器维护

[GitHub 的自托管运行器安全指南](https://docs.github.com/en/actions/reference/security/secure-use)说明了公开仓库使用长期在线机器的风险。作业拥有运行账户的本地权限。使用独立普通账户，限制本地文件和网络访问，签名密钥保留在设备上。新增协作者、开放拉取请求或变更仓库所有者前，先停用这两台运行器，重新评估隔离措施。

- 首次安装请从已核对的完整仓库运行 [macOS 安装脚本](../scripts/setup-mac-mini.command) 或 [Windows 安装脚本](../scripts/setup-windows.ps1)。使用[临时注册令牌](https://github.com/codephage2020/RiboTran/settings/actions/runners/new)。macOS 需要 Apple 芯片、macOS 15+ 和命令行工具。Windows 需要 x64 MSVC、Git、Rustup、Windows SDK 和至少一个系统 OCR 语言包。
- 两端在作业开始前用本地钩子验证所有者、仓库、事件、分支、提交和工作流摘要。第一步通过 GitHub API 再次检查仓库、拉取请求开关和 `main`。仓库变量 `RIBOTRAN_REQUIRE_GUARD` 设为 `true`。工作流依赖的 GitHub Actions 固定到完整提交号。
- 迁机前，在仓库 Actions Secrets 中更新 `RIBOTRAN_MASK_MAC_DEVICE`、`RIBOTRAN_MASK_MAC_DIR`、`RIBOTRAN_MASK_MAC_TEMP`、`RIBOTRAN_MASK_WIN_DEVICE`、`RIBOTRAN_MASK_WIN_DIR`。分别填写对应运行器日志中的机器名、用户主目录，以及 Mac 临时目录中该用户专属的随机目录名。首次运行后复查日志脱敏。
- 机器需联网并登录运行账户。[运行器列表](https://github.com/codephage2020/RiboTran/settings/actions/runners) 中的 **Idle** 表示空闲。最近的测试包在 Mac 的 `~/Library/RiboTran-CI/artifacts/latest` 和 Windows 的 `%LOCALAPPDATA%\RiboTran-CI\artifacts\latest`。

### Windows 运行器排障

普通账户的工作区测试运行[原生编辑控件替换与撤销](../crates/windows/tests/edit.rs)，剪贴板专项会显示 `ignored`。请单独核对同一提交的托管 Windows 作业。它必须输出 `Verified private clipboard paste, undo and restoration` 并成功退出。窗口站重名（183）后创建具名站被拒绝（5）时，保留普通账户的权限和剪贴板隔离。需要在独立测试机复验时运行以下命令，确认实际通过 1 项。

```powershell
cargo test --locked -p ribotran-windows --test clipboard -- --ignored --exact isolated_native_paste_undo_and_restore --nocapture
```

- **Offline，作业仍在排队**。在运行账户确认 `Runner.Listener` 已启动。用 `Resolve-DnsName` 检查 `github.com`、`api.github.com` 和 `raw.githubusercontent.com`，核对监听器日志中的服务主机及 HTTPS 连通性。使用代理时分别核对系统设置、进程环境和运行器 `.env`，确认代理端口可用。恢复连接后检查运行器是否上线。
- **已接单，在 Set up runner 报 GitHub workflow unavailable**。[本地钩子](../scripts/runner-guard.cjs)依次从原始文件服务和 API 读取指定提交的工作流。Windows 钩子仅在设置 `HTTPS_PROXY` 时启用 Node 环境代理。核对运行账户的代理、`NO_PROXY` 和两条 HTTPS 路径。该提示合并了连接失败和 HTTP 错误，具体原因以本机诊断为准。
- **工作流摘要变化**。保留钩子和所有者校验，按下节核准本机副本。若仅是 `main` 前进，则复核新 SHA 后重新发起。分享诊断时隐去本机路径、代理地址和凭据。

### 核准工作流变更

变更 [release.yml](../.github/workflows/release.yml) 或 [本地钩子](../scripts/runner-guard.cjs) 时，等待运行器空闲，暂停两台机器上的运行器。从已核验的仓库根目录分别执行下面的更新，再运行 `check`。本地副本放在工作目录之外，安装时保留原代理配置。

macOS

```sh
(cd "$HOME/Library/RiboTran-CI/runner" && ./svc.sh stop)
"$HOME/Library/RiboTran-CI/node/bin/node" scripts/runner-guard.cjs --install-local
(cd "$HOME/Library/RiboTran-CI/runner" && ./svc.sh start && ./svc.sh status)
```

Windows PowerShell，先在对应的运行器窗口按 Ctrl+C 停止。

```powershell
$runner = Join-Path $env:LOCALAPPDATA 'RiboTran-CI\runner'
& "$runner\externals\node24\bin\node.exe" scripts/runner-guard.cjs --install-local
if ($LASTEXITCODE -eq 0) { & "$runner\run.cmd" }
```
