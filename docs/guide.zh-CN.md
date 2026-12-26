# Duolo 使用指南

Duolo 的全部功能、各种安装方式、快捷键和设置。Duolo 是什么、为什么用它，见 [README](../README.zh-CN.md)。[English](guide.md)

## 安装

**macOS 和 Linux**，在终端里运行：

```sh
site=${DUOLO_PUBLIC_URL:-https://duolo.ottermind.cn}
curl -fsSL "${site%/}/install.sh" | sh
```

**Homebrew**（macOS）：

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**，在 PowerShell 里运行：

```powershell
$site = if ($env:DUOLO_PUBLIC_URL) { $env:DUOLO_PUBLIC_URL.TrimEnd('/') } else { 'https://duolo.ottermind.cn' }
irm "$site/install.ps1" | iex
```

脚本按你的系统挑安装包，校验 SHA-256（Windows 上还校验签名），装好应用，并把 `duolo` 命令加到 PATH。Mac 上把 `Duolo.app` 装进「应用程序」（Apple 芯片或 Intel，macOS 12+）；Linux 上把 AppImage（x86_64 或 ARM）放在 `~/.local/share/duolo`，并加进应用菜单；Windows 上运行安装程序，只给当前用户装，不需要管理员权限。再运行一次就更新到最新版。macOS 和 Linux 的选项写在 `sh -s --` 后面：`--version 0.2.15` 装指定版本，`--uninstall` 卸载（`~/.duolo` 里的任务和设置保留），`--help` 看其他选项。Windows 上要装指定版本，先运行 `$env:DUOLO_VERSION = '0.2.15'` 再运行安装命令；卸载用 `& ([scriptblock]::Create((irm "$site/install.ps1"))) -Uninstall`，或者在「设置 → 应用」里卸载。

**也可以下载安装包**，从 [duolo.ottermind.cn](https://duolo.ottermind.cn/?lang=zh-CN) 或[最新发布](https://github.com/OtterMind/duolo/releases/latest)：

| 系统 | 安装包 | 更新 |
|---|---|---|
| macOS 12+，Apple 芯片或 Intel | `Duolo_<版本>_universal.dmg`：把 Duolo 拖进「应用程序」。签名并公证过 | 自己更新 |
| Windows 10 / 11（x64） | `Duolo_<版本>_x64-setup.exe`：只给当前用户装。已签名。另有 `.msi` | 自己更新（`.msi` 不会：下载新的再装） |
| Linux x86_64 或 ARM | `Duolo_<版本>_amd64.AppImage` / `_aarch64.AppImage`：各发行版都能用；先 `chmod +x`，需要 FUSE 2（`libfuse2`，Ubuntu 24.04+ 是 `libfuse2t64`） | 自己更新 |
| Debian 12+ / Ubuntu 22.04+ | `Duolo_<版本>_amd64.deb` / `_arm64.deb`：`sudo apt install ./Duolo_<版本>_amd64.deb` | 装新的 `.deb` |
| Fedora、RHEL 等用 rpm 的系统 | `Duolo-<版本>-1.x86_64.rpm` / `.aarch64.rpm`：`sudo dnf install ./Duolo-<版本>-1.x86_64.rpm` | 装新的 `.rpm` |

有新版本时设置齿轮旁边会多一个小图标，点一下就更新并重启（不想让它在后台检查，可以在「设置 → 关于」里关掉）。装了的 Agent 有新版本时也显示这个图标：Duolo 每天检查两次，图标上的数字是能更新的个数。点开是一个列表：「升级」在终端窗口里运行 Agent 自己的升级命令，× 跳过这个版本。升级后版本还是没跟上的（比如 Homebrew 这类安装方式还没提供新版本），之后不再提醒这个版本。Duolo 不会自己升级 Agent；不想检查，在「设置 → Agent」里关掉「检查 Agent 更新」。这一页也列出每个 Agent 和它的版本，没装的、太旧的、没登录的点一下就能安装、升级或登录。Linux 上需要 WebKitGTK 4.1（Ubuntu 22.04+ / Debian 12+ 自带）。桌面应用启动时会把 `duolo` 命令写到 `~/.duolo/bin`；用安装包而不是脚本装的，想在自己的终端里用，把这个目录加到 PATH。

用 Homebrew 装的，`brew upgrade --cask duolo` 也能更新，`brew uninstall --cask duolo` 卸载（加 `--zap` 连 `~/.duolo` 一起删）。

**没有桌面的服务器**上可以只装 `duolo` 命令（Linux x86_64 或 ARM，glibc 2.31 以上，WSL 里也能用）：`curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only`，然后通过 SSH 用 `duolo tui`。它能建任务、用终端界面；定时任务和 Duolo Bot 只在桌面应用里运行。

**即将支持：** winget 和 apt 软件源。

还需要 git，以及至少一个 Agent CLI：[Claude Code](https://docs.claude.com/en/docs/claude-code)、[Codex](https://github.com/openai/codex)、[OpenCode](https://opencode.ai)、[pi](https://pi.dev)、[Grok](https://x.ai/cli)、[Antigravity](https://antigravity.google/docs/cli)、[Gemini CLI](https://github.com/google-gemini/gemini-cli)、[GitHub Copilot](https://github.com/github/copilot-cli)、[Qwen Code](https://github.com/QwenLM/qwen-code)、[DeepSeek Harness](https://deepseek-harness.github.io/deepseek-harness/)、[Hermes](https://hermes-agent.nousresearch.com/docs/)、[Kimi Code](https://www.kimi.com/code)、[Kilo Code](https://kilo.ai/docs/cli)、[goose](https://goose-docs.ai)、[WorkBuddy Code](https://www.codebuddy.ai/cli)（原 CodeBuddy）、[Cline](https://docs.cline.bot/cline-cli/overview)、[TRAE CLI](https://docs.trae.cn/cli)。Cursor CLI、Droid、Kiro、Qoder CLI（及 Qoder CLI CN）、Auggie、Devin、Amp、Aider、Crush、OpenClaude、oh-my-pi、MiMo Code、MiniMax Code、Mistral Vibe、Muse Code、Rovo Dev、Command Code、Continue、Codebuff、Freebuff、Ante、Autohand、Prime Agent、Reasonix、jcode 和 OpenClaw 也是内置的，属于基础支持：Duolo 负责启动、把第一句话交给它、设置权限；状态取自它自己的报告，或者终端标题里的转圈。列表外的命令行 Agent 在「设置 → Agent → 添加 Agent」里加，[ACP Registry](https://agentclientprotocol.com/get-started/registry) 里的 Agent 在那里点一下就能加。Duolo 可以替你一键安装 Claude Code 和 Codex，并用你已有的 Claude 或 ChatGPT 账号登录。

用 npm 装的 Agent，Duolo 装之前先查它要哪个版本的 Node.js：你没装或者版本太旧，就直接告诉你到 nodejs.org 装哪个版本，不让 npm 报一句看不懂的错。装不上时，Duolo 认得出原因的（没装 Node.js、Node.js 太旧、没有权限、连不上网）会直接说；还可以让电脑上已经能用的另一个 Agent 在同一个窗口里帮你装（每一步都先问你），或者把出错的情况复制下来，粘给你自己的 AI（ChatGPT、Claude 等）。回到 Duolo 时会自动重新检查。明明装了 Duolo 却找不到（免安装版、挪过文件夹）？在「设置 → Agent」里点「安装」旁边的文件夹图标，选中那个程序；Duolo 会先运行一次，确认没选错。只装了桌面客户端（ChatGPT、Claude、Cursor、Antigravity、Kiro、Qoder……）？Agent 列表会把对应的 Agent 排在前面：用的是同一个账号。装了 Codex 或 ChatGPT 客户端的，Duolo 直接用客户端里自带的 Codex 命令行，不用另外装。

<details>
<summary><b>各 Agent 的安装命令，以及从源码构建</b></summary>

各 Agent 的安装命令：Claude Code `curl -fsSL https://claude.ai/install.sh | bash`，Codex `curl -fsSL https://chatgpt.com/codex/install.sh | sh`，OpenCode `npm install -g opencode-ai`，pi `npm install -g @earendil-works/pi-coding-agent`，Grok `curl -fsSL https://x.ai/cli/install.sh | bash`，Antigravity `curl -fsSL https://antigravity.google/cli/install.sh | bash`，Gemini CLI `npm install -g @google/gemini-cli`，GitHub Copilot `npm install -g @github/copilot`，Qwen Code `npm install -g @qwen-code/qwen-code`，DeepSeek Harness `npm install -g @deepseek-ai/dsh@0.3.0-rc.2 @deepseek-harness-tui/dsh-tui`（要 Node 24.22.3 或 26.13.1 以上；dsh 固定在 dsh-TUI 支持的版本）, Hermes `curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash`，Kimi Code `curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash`，Kilo Code `npm install -g @kilocode/cli`，goose `curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash`，WorkBuddy Code `npm install -g @tencent-ai/codebuddy-code`，Cline `npm install -g cline`（Mac 上暂时用 `npm install -g cline@3.0.75`：3.0.76 缺 Apple Silicon 的程序），TRAE CLI `curl -fsSL https://trae.cn/trae-cli/install.sh | sh`。构建需要 Rust 1.89+、Node 20+ 和 pnpm。

```sh
git clone https://github.com/OtterMind/duolo.git && cd duolo
cd app && pnpm install && pnpm tauri build
cargo install --path ../crates/duolo-cli        # 可选：单独的命令行 duolo
```

打出来的安装包在 `target/release/bundle/` 下：

| 系统 | 安装包 | 说明 |
|---|---|---|
| macOS 12+ | `macos/Duolo.app` | 拷到"应用程序" |
| Windows 10 / 11 | `nsis/Duolo_*_x64-setup.exe`、`msi/*.msi` | 安装程序只给当前用户装，不需要管理员权限 |
| Linux | `deb/*.deb`、`appimage/*.AppImage` | 从源码构建先装 `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev libssl-dev` |

开发时用 `cd app && pnpm tauri dev`，界面改动会热更新。

</details>

## 功能

### 项目和任务

- **项目**：项目就是一个工作文件夹，可以是一个 git 仓库，也可以是装了几个仓库的文件夹。侧边栏顶部"添加项目"（`⌘O`）只有一个输入框：粘贴 GitHub 或 GitLab 地址就克隆（可以一次粘贴多个，一行一个，合成一个项目，默认用它们共同的 owner 或名字的共同开头作项目名，点项目名可以改）；输入名字就新建一个带 git 的空项目；也可以直接输入文件夹路径。「打开文件夹…」添加这台电脑上已有的文件夹（一个仓库，或装了几个仓库的文件夹；加了一个仓库后，「再加一个仓库…」把更多仓库放进同一个项目）；「从我的 GitHub/GitLab 选…」通过 `gh` 和 `glab` 列出自己的仓库，勾选后填入输入框。输入框下面一行写着会建什么、放在哪里，回车就建，建好后打开这个项目的新建任务面板。克隆可以「在后台继续」，侧边栏会显示它和进度，直到项目建好。把文件夹拖进窗口会打开添加项目，列出里面找到的仓库。新建和克隆默认放在 `~/DuoloProjects`。按 Esc 或点击外侧收起「添加项目」后，按 `⌘O` 可以从刚才的地方继续。添加成功或关闭窗口后，草稿会清空。右键项目（或点它的 ⋯）可以从 Duolo 移除：先关闭它的任务，改动保存在各自的分支上，磁盘上的文件夹保留（命令行：`duolo remove <项目> --yes`）。
- **新建任务**：点项目名后面的 +（或 `⌘N`），写一句需求回车就开始。项目在面板左上角，点开可以换项目、切到随手任务或「添加项目…」。需求框下面一行一项：「仓库」（项目里有几个仓库时才有：这次要改哪些，每个后面写着从哪个分支开始）、「分支」（从哪个分支开始 → 任务分支，AI 根据需求起名，比如 `feat/order-csv-export`，两个都能点开改）、「谁来写」：Agent 和它的模型（没装的会给出安装命令）；界面（终端或聊天）、权限、账号在这一行最右边，收起时写着现在的设置，展开在下面。附件、语音、从 issue 填入是左下角的图标。打开「再建一个」，开始后面板不关，可以接着建下一个任务。正在建的任务会先出现在侧边栏，写着正在准备什么，建好后换成任务本身。基于哪个分支的列表里也有远程的分支，打开时会去远程拉一次；选了本机没检出过的远程分支，会按远程现在的样子建一个跟踪它的本地分支。
- **随手任务**：不选项目、不用 git。在新建任务面板左上角的项目菜单里选「随手任务」，或者按 `⌘⌥N`（还没有项目时，`⌘N` 也直接开随手任务）。每个随手任务在 `~/DuoloProjects/Scratch` 下有一个自己的空文件夹，互相不会改到对方的文件；点「文件夹」那一行可以改成在你自己的某个文件夹里运行（家目录不行）。关闭任务时，文件夹还是空的才删掉。随手任务列在你的项目后面。想留下来的，右键选「保留为项目」：它的文件夹变成一个项目（文件夹不动，Agent 接着做），关闭时也不再删。手机上随手任务也是一个项目。命令行：`duolo new --no-project "…"`（`--dir <文件夹>` 指定文件夹）。
- **一个任务改多个仓库**：项目里有几个仓库时，点新建任务面板的「仓库」一行，勾上这个任务要改的；勾上的仓库各有一个菜单，选它从哪个分支开始。勾选的第一个是主仓库（任务的 issue 和标题跟着它），按住行首的把手拖动、或者点「放到第一个」可以换。第一次在一个项目里建任务时：项目是由几个仓库组成的（或者项目文件夹里只有不超过 4 个仓库），默认全部勾上，否则只勾第一个；以后默认上次那组。底部的「管理仓库…」打开项目的仓库设置（新建任务面板的项目菜单里也有，只有一个仓库时也能用；项目右键或 ⋯ 菜单里的「仓库…」也是它）：给每个仓库设新任务默认从哪个分支开始（新建任务面板会显示，单个任务仍可另选），用「克隆一个仓库到项目里…」（放在项目文件夹旁边）或「添加这台电脑上的仓库…」加更多，从别处加的可以再移除（文件夹保留）。自己 clone 到项目文件夹里的仓库也会被认出来，项目文件夹本身是仓库时也一样。添加项目时，可以粘贴几个地址克隆到同一个文件夹作为一个项目，也可以用「打开文件夹…」选几个仓库。任务有一个总文件夹，每个仓库的 worktree 按仓库名放在里面，分支名相同；Agent 在总文件夹里运行，可以跨仓库改，项目文件夹里的 `AGENTS.md`、`CLAUDE.md`、`GEMINI.md` 会链接进来（改它们就是改项目里的原文件）。「改动」按相对总文件夹的路径列出所有仓库的文件；合并时每个仓库合进各自的基准分支，默认接着各自推送（合并和推送先全部检查，有一个不行就都不合；合并后某个仓库仍推送失败时会说是哪个，重新推送只推还没推上去的）；「提 PR」给每个有改动的仓库各开一个 PR，并互相链接（勾「作为草稿 PR」开草稿；命令行 `duolo pr --draft`）。每个仓库推到自己的远端：基准分支跟踪的那个，没有就用 `origin`。「改动」面板里可以用仓库菜单只看一个仓库的文件；「N/M 个 PR」显示几个仓库开了 PR、检查结果里最差的一个（失败、进行中、通过），点开能看到每个仓库的 PR。「改动」面板可见时，CI 运行中每 30 秒刷新一次，空闲时逐渐降低频率。审阅在整个任务文件夹的副本里进行，每个仓库按名字放在里面，改动文件覆盖所有仓库。调度 bot 也能安排这种任务（方案里的 `"repos"`）。关闭任务时先把每个仓库的改动保存到分支，再删除。命令行：`duolo new --repo api --repo web "…"`（第一个是主仓库）。
- **从 GitHub 或 GitLab issue 建任务**：新建任务面板里点需求框下面的「从 issue 填入」，列出仓库打开着的 issue（分配给我的 / 全部），可以搜索，也可以输入 `#123` 或粘贴 issue 链接（在空的需求框里直接粘贴链接也行）。需求自动填好 issue 的标题、正文、链接和最近几条评论，可以再改；分支名带上 issue 编号（`duolo/<任务号>-issue-123-…`）。任务顶栏有 issue 的链接。Agent 只把 issue 当需求，会被告知不要自己关闭或评论 issue。Duolo 使用仓库的 `origin` 和通过 `gh` 或 `glab` 登录的账号。命令行：`duolo new --issue 123`（或链接；后面再写的话作为补充说明）。
- **多任务并行**：每个任务一个新分支和独立的工作目录（git worktree，放在 `~/.duolo/wt/`），互不干扰，也不碰你正在用的那份代码。在 设置 → 通用 里关掉「新建任务时创建 git worktree」，之后新建的任务就直接在仓库当前分支的工作目录里运行：没有自己的分支和 worktree，也没有改动、审阅、合并、提 PR 和分出新任务；已经建好的任务不受影响。
- **新任务开箱就能跑**：被 git 忽略的文件（如 `.env`、`.env.local`）会从项目复制到新任务的文件夹：默认是各层的 `.env` 和 `.env.*`，仓库根目录有 `.worktreeinclude`（写法同 .gitignore，和 Claude Code 的约定一样）时按它来。`node_modules` 这类大目录不碰，除非你写进去。项目还可以设一条初始化命令（例如 `pnpm install`）：每个新任务里另开一个终端标签运行，看得到进度和报错，Agent 照常立即启动。在项目的右键（或 ⋯）菜单「新任务的准备…」里设置，或者用 `duolo setup "pnpm install"`（`--clear` 取消）。
- **并排看多个任务**：把侧边栏的任务拖到右边（或者 `⌘` 点它），最多同时看六个；放在某一格的边上就排在它旁边，放在中间就换掉它。项目名旁边的网格图标一键并排这个项目的全部任务，等你处理的排在前面。拖格子之间的线调大小（双击线恢复一样大），拖格子左上角的把手换位置，`⌘⇧↵` 放大一格，点格子右上角的 × 关掉这一格（任务不关）。`⌘\` 回到一格。
- **内置终端**：按 `⌃``（或者点任务顶栏的终端图标），在 Agent 下方打开终端，就在这个任务的文件夹里，用的是你自己的 shell；可以开多个标签，拖上面的线调高度。Agent 退出了（比如按了 `Ctrl+C`），底部的提示条可以接回它的会话，也可以就地打开终端。在终端里粘贴复制的图片或文件（访达里复制的、截图、网页上的图片），给 Agent 的是它的路径，Claude Code、Codex 会当成附件。任何终端输出里的链接，点一下就在浏览器里打开（拖动是选文字）。点终端里的文件路径，或者 Agent 回复里链接到的文件，就在任务旁边的「文件」标签里打开，`src/main.rs:42` 这样带行号的会跳到那一行；匹配到多个文件时从菜单里选一个。文本文件（源代码、配置、日志）和图片都能在这里看，Markdown 和 HTML 默认显示预览，可以切换到源码；HTML 预览里不运行脚本。PDF、Office 文档、视频这类显示不了的，用系统默认的应用打开。`⌘` 加点击任何文件都用默认应用打开；右键可以选打开方式、在访达中显示或复制路径。想让单击就用默认应用打开，关掉「设置 → 通用 → 在侧边面板中打开文件」。不会跳到软件外面（「⋯」菜单里还留着「在系统终端中打开」）。任务也可以不用 AI：新建任务时选「终端」，写一条命令（例如 `pnpm dev`、`cargo test`），不写就只开一个 shell。它在任务自己分支里的 shell 中运行，运行完终端还在，可以接着打字。命令行：`duolo new --writer shell "cargo test"`。

### Agent

- **原生 CLI 嵌入**：右侧就是 Agent 本身（Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok 等四十多种），Duolo 不改变它们的任何行为，每个任务都可以换。
- **终端或聊天**：Claude Code、Codex、Pi 和支持 ACP 协议的 Agent（OpenCode、Grok、Antigravity、Gemini CLI、GitHub Copilot、Qwen Code、DeepSeek Harness、Hermes、Kimi Code、Kilo Code、goose、WorkBuddy Code、Cline、TRAE CLI、Cursor CLI、Droid、Kiro、Qoder CLI 和 Auggie）也可以在聊天模式下运行：对话、工具调用和确认按钮由 Duolo 自己画，回复边写边显示。命令和连续的工具调用默认收成一行，点击数量可以展开或收起明细。Agent 干活时可以接着发消息：Claude Code 和 Codex 在当前这一轮里就会读到，其他 Agent 等这一轮结束再读。读到之前，消息留在对话末尾，可以编辑、撤回，或者停下 Agent 立即发送。停下 Agent 时，它还没读到的消息会先留着，Agent 重启也不会自己发出去：可以一条条发送，或者再写一条新消息，留着的会先发。还没交给 Agent 的可以拖动调整顺序。还没读到的消息和写到一半的话，重启 Duolo 后都还在；消息会先留着，不会自己发出去。手机上也能看到 Agent 还没读到的消息，可以立即发送或撤回。在任务底栏的图标上切换（旁边的 ⚡ 是这个任务的权限），接着同一个会话；新任务沿用上次的选择。
- **交给另一个 Agent**：点任务底栏最左边的 Agent 名字（或者在侧边栏右键任务），选择由谁在同一个文件夹里接力，或者分出新任务接着做。分出的新任务把现在的代码（包括没提交的改动）复制到自己的分支，原来的 Agent 继续做原任务，两边并行。不管哪种，新的 Agent 都会拿到需求、最近的对话和你补充的一句话，并先看一遍现在的改动。一天之内换回原来的 Agent，它会接着自己原来的会话，并被告知这期间发生了什么。命令行用 `duolo handoff <任务> --to codex [--fork] [补充的话]`。终端界面里按 `t`。
- **启动时不停下来问**：在任务里启动 Agent 之前，Duolo 先在 Claude Code（`~/.claude.json`）和 Codex（`~/.codex/config.toml`，按仓库记）里把这个文件夹记为已信任，并关掉它们启动时的升级提示，它们就不会停下来问。Claude 的那一项在任务关闭时删掉。
- **导入历史会话**：在桌面端侧边栏项目的「⋯」菜单或 ⌘K 里打开。列表按时间从新到旧列出所有已安装 Agent 的会话，每个 Agent 读完就先显示。「这个项目」显示项目及其中任何文件夹里的会话；「所有文件夹」显示这台电脑（或选中的已连接主机）上所有文件夹里的会话，Duolo 自己的工作树和审阅副本除外。按标题、文件夹、Agent 或会话 ID 搜索，选中后点「导入并继续」（或按回车、双击）。建议先关掉原客户端，避免两边同时写入。Duolo 在终端里按原 ID 接着聊，直接使用原文件夹和当前分支，跳过项目初始化，不新建工作树。关闭任务会保留原文件夹和会话记录。
  - 不在 Duolo 项目里的文件夹的会话标着「新项目」：点「添加项目并继续」会先把它所在的仓库（或这个文件夹）添加为项目。家目录和磁盘根目录不能添加，可以改为复制恢复命令。已经有任务在继续的会话标着「已导入」，选中后打开那个任务。
  - 「显示选项」（滑块图标）可以选显示哪些 Agent、按最近更新或创建时间排序、按文件夹或 Agent 分组、隐藏你一句话都没说过的会话，下次打开时保留。
  - 每行的「⋯」按钮（或右键）可以复制恢复命令（`cd <文件夹> && <agent> --resume <ID>`；Windows 上是 PowerShell 的写法）、会话 ID 或日志文件路径，显示日志文件或文件夹，在那里打开终端，以及查看详情：文件夹、ID、日志文件和最近几轮对话。
  - 每个 Agent 先读最新的 1,000 个会话，点「加载全部会话」读取其余的。读过的文件在变化之前会记住，刷新很快。Claude Code、Codex、GitHub Copilot、pi 和 Grok 的记录里有每个会话的文件夹；OpenCode 和 Kilo Code 从它们的会话数据库读取（没有数据库的旧版本和 goose 一样用命令列出）。记录里没有文件夹的 Agent（以及命令只列出当前文件夹的 goose、Kimi Code 和 Cline）只在你的项目文件夹里查找；命令在所有文件夹里都失败时，这个 Agent 显示为读取失败。
  - 如果 Duolo 能读取对话，会从记录末尾的 1 MiB 中取最近最多 20 条文字消息加入任务，供交接使用。其他情况下，交给另一位 Agent 时可补充交接说明。原 Agent 仍从自己的历史记录恢复。
  - 导入的任务会固定跟踪原会话 ID，避免串到同一文件夹里其他不相关的会话（支持通过钩子主动报告会话切换的 Agent 会自动更新）。想开启全新对话时，请直接新建任务，不要在已导入的终端里执行 `/new`。
- **会话恢复**：重新打开任务时按会话编号接着这个 Agent 自己的那次会话（`claude --resume <id>` / `codex resume <id>`）；没有可恢复的会话时带着原始需求重新开始。
- **账号**：Duolo 可以替你一键安装 Claude Code 和 Codex，并用你已有的 Claude 或 ChatGPT 账号登录；发现电脑上装了 Claude 或 ChatGPT 桌面版时会主动提示。可以登录多个账号（也能直接用 Orca 里登录好的），一个账号额度用完时自动换下一个，接着原来的对话继续做。侧边栏左下角显示当前任务用的 Claude 或 ChatGPT 账号在当前 5 小时窗口和本周各用了多少额度（和 Claude Code 的 `/usage` 一样），点开看详情：套餐、每个窗口多久后重置、照现在的速度什么时候用完、超额用量或 credits、订阅续到哪天，其他账号各自的用量，可以直接切换。设置 → 账号里每个账号也显示套餐、用量和重置时间。换了账号会在任务顶部和手机的对话里说一声；所有账号都用完时，任务会等着，额度恢复后自己接着做（会发通知）。任务也可以指定账号：新建任务面板的「更多设置」里选（定时任务也能选，正在做的任务在用量面板里改），之后只用这一个，用完了就等它恢复，例行的定时任务就不会用掉留给急事的账号。命令行：`duolo new --account 2 "…"`（设置 → 账号里的编号、`default` 或邮箱）。
- **模型**。新建任务时在 Agent 旁边选择模型，也可以直接输入模型编号。Claude、Codex、OpenCode、Kilo、Antigravity、Cursor CLI、Grok、Kiro 和 Pi 能在启动会话前列出模型，部分需要先登录。Kimi、Qwen、Hermes 和 TRAE CLI 在打开聊天会话时提供列表。创建成功后，Duolo 会在这台电脑上按本机 Agent 和账号记住选择。选「默认」可重新交给 Agent 决定。Agent 升级或过了一天，列表会在后台更新，也可以在菜单里手动刷新。列表可能不完整时，Duolo 会尝试使用手动输入的编号。聊天模式下 Agent 明确拒绝时会提示并使用默认模型，终端模式下可能由 Agent 自己报错。命令行也可以用 `duolo new --model opus "…"`。
- **任务底栏的模型和思考强度**。点 Agent 旁的模型名，拖动滑杆调整思考强度，或点滑杆上方的模型名切换模型。闪电切到最低档，回转箭头恢复默认强度，模型支持持续思考时可点 ∞ 开启。不支持调节强度的模型会直接打开模型列表。更改只对当前任务生效，Codex 聊天模式下从下一轮对话起生效。如果需要重启 Agent，Duolo 会先请你确认。
- **新建任务草稿**。按 Esc 或点击面板外侧即可收起面板。按 ⌘N 继续编辑。点击其他项目的 + 号会把这份草稿连同文字和图片切换到该项目，提交前请确认目标项目。从项目菜单添加项目后，原草稿会选中新项目。重新打开面板时，Duolo 会重新检查仓库列表和自动选择的账号。任务创建成功后清空草稿。重启应用后仅保留文字和关联的 Issue。

### 审阅、合并和 PR

- **连接代码托管平台**。GitHub 运行 `gh auth login`，GitLab.com 运行 `glab auth login`。自建 GitLab（包括社区版 CE）运行 `glab auth login --hostname git.example.org:8443`，换成实例的网页域名和端口。API 地址和公司 CA 证书在 glab 中配置。用 `glab auth status --all` 确认账号。多个实例共用一个 SSH 主机时，使用完整的 HTTP(S) 克隆地址。Git 推送需要单独配置认证。Duolo 不保存这些令牌。
- **从已有评审开始**。新建任务时打开基准分支菜单，点「PR / MR」，按标题或编号选同仓库的评审。新任务会从其源分支再开一个分支。桌面端发布时会预填仓库的默认模板，保留关联的 issue 链接，发送前可以修改。
- **跟进 PR 或 MR**。打开「改动」，点评审编号。可以查 CI 日志、重跑失败的任务、把失败信息或选中的讨论交给写代码的 Agent、回复和解决讨论。「改动的文件」显示平台上的 diff：点新版本一侧的行就能评论，GitHub 上还可以勾选已看过的文件。评审人从能评审的人里挑（GitLab 只能指定一个）。还可以编辑评审、转为可评审、关闭、重开、合并，或在平台允许时开启自动合并。合并前请核对目标分支和提交。要求修复时会将 CI 日志和意见发给 Agent，发送前请确认其中没有敏感数据；修复完成后由你推送。
- **后台关注**。在评审里勾「后台关注」：检查跑完、有人评论或评审、合并或关闭时都会通知你，关掉窗口也会通知；合并或关闭后自动停止。再勾「把失败的检查交给 Agent 修（每次推送一次）」，每次推送后检查失败时交给写代码的 Agent 一次。检查运行中每分钟看一次，其他情况每 2 分钟一次，一直没有变化时逐渐放慢到每 30 分钟一次。
- **叠起来的评审**。评审的目标分支是另一个打开的评审的分支时，会显示它上下的整叠评审。在 github.com 上，新开的评审如果以另一个评审的分支为目标，也会加入 GitHub 自己的 stack，合并其中一个时会连同它下面的一起合并。一个评审合并后，叠在它上面的打开的评审会改为以它的目标分支为目标。
- **检查连接**。「改动」里评审旁边的脉搏图标（出错时点那一行也行）检查 Duolo 用的是哪个远端、哪个平台、哪个命令行工具和账号，以及服务器版本和剩余的 API 额度，并说明该怎么修。命令行：`duolo pr doctor`。
- **Issue**。新建任务面板的 issue 列表里还有「待我处理」（GitHub 上请你评审的和提到你的，GitLab 上的待办，可以标记完成）和「新建 Issue…」；在那里选一个评审会建一个只审阅、不推送也不评论的任务。从 issue 建的任务，顶栏 issue 链接旁边的菜单可以评论、关闭或重开它。
- **命令行**。用 `duolo pr status` 查看状态，`duolo pr fix` 交给 Agent 修复，`duolo pr merge` 合并（可加 `--auto`）。子命令后可加任务编号。多仓库任务修复或合并时用 `--repo 仓库名` 指定一个仓库。

- **审阅改动**。从任务顶栏或侧边栏右键菜单打开审阅面板。写代码的 Agent 支持原生代码审阅时（目前是 Codex），可以先让它自审。把问题交回去修改，确认修复结果后，选另一个 Agent 审阅全部改动并核对修复。也可以直接选其他 Agent 审阅。能在终端里运行的 Agent 都能审阅。每次审阅都在临时副本里进行，包括没提交的改动和新文件，审完就删掉。大多数 Agent 只用只读工具审；少数没法限制成只读的，会要求它们不做改动，并去掉环境变量里推送、发布用的凭据（电脑上保存的登录信息仍然能用）。审完检查它们改了什么，查到的在审阅面板上显示成警告，改了文件的审阅者给出的通过不算通过。选审阅者的地方会用盾牌图标标出它们，审阅进行时面板上也会说明。审不信任的代码时请选只读的审阅者；Duolo 自己挑替补审阅者时，也优先选只读的。自审会保留你原来的审阅者偏好。审阅者每报告一条问题，桌面面板就会显示一条预览。审阅结束后，再从最终清单中勾选要修复的问题。终端界面按 `r` 用默认审阅者，按 `R` 自选。
- **审阅按轮次，会收敛**：打开任务，右边直接显示它的审阅；侧边栏第二行显示谁审的、到了哪一步。审阅者先给结论（通过、n 个要修，或者做法要重想），再把问题逐条编号，分 P0（合并后会出错）、P1、P2。默认只交回 P0，别的勾上也能一起发，还可以选谁来修：原来写代码的，或者让别的 Agent 接手。写代码的 Agent 先逐条判断再修，逐条回应（改了，或者不改和理由），用 `duolo review reply <编号> fixed|declined "说明"` 记下。它说不改的由你定（同意不改，或者还是要改），然后复审：审阅者核对修好没有、看上次以来的改动，之前各轮定了不改的不再提。命令行：`duolo review [任务] [-r codex] [--reason "为什么"]`，以及 `duolo review send <任务> [--items 1,3] [--to <agent>]`。
- **改动、合并、提 PR**：点任务顶栏的 diff 图标打开“改动”：任务从基准分支分出来之后改过的每个文件（包括没提交的和新文件），各自的 +/−，点一个看它的 diff。点行号在这一行留言（按住 ⇧ 点可以选几行），攒几条后一起发给写代码的 Agent，带着文件路径、行号和那几行代码。“提交并合并”先提交没提交的改动（提交信息可以改），再合并进基准分支（也可以在对话框里另选一个本地分支，只这一次），默认接着推送任务分支和合并后的分支（可以取消勾选）。动手之前先查远程上的目标分支和任务分支有没有你本地没有的提交，免得合并完推不上去；合并后推送仍然失败时，合并保留着，Duolo 会说明原因，可以在对话框里重新推送。不会拿你自己的工作目录冒险：它有未提交的改动、正在合并或 rebase、会覆盖没加进 git 或被忽略的文件、或者合并会有冲突时，Duolo 什么都不动，告诉你为什么；基准分支有了新提交时，先问你要不要建合并提交。“推送并提 PR”先提交没提交的改动、推送分支，再创建 GitHub PR 或 GitLab MR。再次推送会更新同一个未关闭的评审。只能推送分支时，如果服务器返回了创建链接，Duolo 会显示这个链接。这两个也在任务底栏的右边，没有东西可合并时是灰的。Duolo 会提前在本地查合并会不会有冲突（任务的改动或基准分支变了、或者一轮做完时查）；有冲突时按钮变成交给写代码的 Agent：它把基准分支合并进来、解决冲突、跑测试并提交。命令行：`duolo diff`、`duolo merge`、`duolo pr`，针对当前所在的任务或者给出的任务编号。

### 上下文和数据库

- **附上上下文**：Chat 和终端共用这个任务选中的引用。Chat 里打 `@` 或点输入框旁边的「+」；终端里用任务底栏的引用按钮；两边都可以按 `⌘⇧U`。可以选最近用过的引用、文件、任务的改动、分支，或者插件提供的东西，比如数据库连接、数据表、查询结果里的几行。点引用的名字预览，点 × 移除。选引用不会发送任何东西，也不会授予任何权限。
- **在 Chat 里**，引用随消息一起发出，作为数据而不是指令，聊天记录里折叠显示。**在终端里**，Agent 用它自己的输入框：点「插入」在光标处粘贴一个短标识，比如 `@db:Demo.device~…`，你自己按回车发送；Agent 用 Duolo 的 `resolve_context` 工具读出它代表的内容。引用只在这个任务当前的 Agent 会话里有效，最长 30 分钟；一次最多插入 12 项，合计 64 KiB。
- **聊天模式里能看到什么**：点一次工具调用，能看到它收到什么、返回什么：命令的输出、改动的行、子 Agent 的每一步。每一轮结束后有一行汇总这轮改了哪些文件，点开看每个文件的改动。会给出思考内容的 Agent（比如 Codex），思考内容折叠显示。发送按钮旁的圆环表示 Agent 的上下文用了多少，点开看具体数字；Agent 有压缩命令时，可以在这里压缩对话。在消息开头输入 `/`（Codex 的技能用 `$`）可以选 Agent 自己的命令。Claude Code 在后台运行的子 Agent 和命令列在输入框上方：点开看进展，也可以只停下其中一个。`⌘F` 在对话中查找；鼠标移到消息上可以复制。
- **回到之前的某条消息**：在聊天模式下用 Claude Code 或 Codex 时，鼠标移到你发过的消息上，点箭头：Agent 会忘掉这条消息和之后的全部内容，这条消息放回输入框。在自己的 worktree 里运行的任务，文件也可以一起回到当时的样子。这会撤销之后这个文件夹里的所有改动，包括你自己改的；回退前的文件保存成一个 git 提交，编号写在对话里（用 `git restore --source=<提交> -- .` 找回，几周后 git 会清理这种提交）。被 git 忽略的文件不动，之后做的提交仍在分支上。只能回到这个版本之后在聊天模式里发的消息，不能回到会话的第一条之前，而且要等 Agent 停下来。
- **数据库**：在项目菜单的「数据库」里添加连接（SQLite、PostgreSQL、MySQL、MariaDB、SQL Server 2012 及以上、Oracle 12c 及以上、DuckDB、ClickHouse、IBM Db2、达梦 DM8、人大金仓 KingbaseES、GaussDB、openGauss、Greenplum、CockroachDB、YugabyteDB、TiDB、StarRocks、Apache Doris，或 MySQL 模式的 OceanBase；Oracle 填服务名，例如 `ORCLPDB1`），密码存在系统的凭据库里。然后每个任务分别决定它的 Agent 对每个连接能做什么：不能用（默认）、只读、每次写入都要确认、可读可写。任务工具栏上的数据库图标在 Agent 旁边打开面板：切换连接和权限、浏览表、预览数据、执行只读 SQL，看 Agent 跑过什么。Agent 需要权限时会在面板里申请，写明原因，也可以附一条查询；你可以拒绝、只执行这一条、或者允许这个任务读取。等你确认的写入会显示完整的 SQL。结果可以画成图表（第一列作标签）；拖动或按住 Shift 点选几行，再引用它们或导出 CSV。查询每页最多显示 200 行，可以翻页，过长的内容可以点开看（最多 512 KB）；Agent 每次最多拿到 200 行。执行记录和 Agent 的结果只存在内存里，Duolo 重启后清空。发给 Agent 的 SQL、报错和数据可能进入它的会话记录，发之前先看一眼。
  - **云上的和兼容的数据库**按协议选类型：Supabase、Neon、TimescaleDB、Amazon Aurora / RDS for PostgreSQL 选 PostgreSQL，Aurora / RDS for MySQL 选 MySQL，Azure SQL 选 SQL Server。
  - **经过跳板机**：打开「通过 SSH 跳板机连接」，填跳板机的地址，或它在 `~/.ssh/config` 里的别名；这时数据库的主机和端口填跳板机能访问到的地址。Duolo 用系统的 `ssh`，密钥、SSH agent、`ProxyJump` 和在终端里一样能用；也可以填密码，或者选私钥文件并填它的口令。密码和口令存在系统的凭据库里。第一次见到的服务器会记住，密钥变了的会拒绝连接。两分钟没有查询，隧道自动关闭。
  - **SQL Server** 用 SQL Server 的用户名和密码登录，暂不支持 Windows 和 Microsoft Entra 登录。命名实例填它的端口。很多服务器用的是自己生成的证书，TLS 会拒绝：可以安装受信任的证书，或者关闭 TLS，关闭后登录仍然加密，查询和结果不加密。
  - **ClickHouse** 走 HTTP 接口（8123，TLS 为 8443），不是原生端口 9000。参数要写明类型，例如 `{p1:String}`。
  - **达梦**不用填数据库名：默认用账号自己的模式，也可以填一个默认模式。**StarRocks 和 Doris** 没有事务，语句超过 15 秒时由服务器结束。
  - **Db2 和 DuckDB 需要客户端库**：IBM Data Server Driver（约 20 到 27 MB）和 DuckDB 自己的库（约 20 到 28 MB）。和下面的 Oracle 一样，系统里有就直接用，没有时点一下由 Duolo 下载官方的安装包。Db2 需要 Linux、Unix 或 Windows 版的 11.1 及以上。IBM 没有提供 ARM 版 Linux 的驱动；在 Linux 上它还需要 `libxml2`。在 Windows 上，IBM 的驱动会在 `C:\ProgramData\IBM\DB2` 里写自己的日志。Db2 的密码里不能有分号。别的程序正在写同一个 DuckDB 文件时，Duolo 打不开它，会显示 DuckDB 的提示。
  - **Oracle 需要 Oracle Instant Client**（Oracle 免费的客户端库）。系统里已经有的话直接用；没有时，选 Oracle 会出现一张卡片，可以一键下载 Oracle 的安装包（约 130 MB，固定版本，按 Oracle 公布的 SHA-256 校验）到 Duolo 的数据目录，不改动别的地方。离线时可以选择从 Oracle 下载的安装包，或已经装好的客户端文件夹。Linux 上有一步需要管理员权限：把客户端目录注册到系统（缺 `libaio` 时还要安装它）。Duolo 会给出在终端运行的命令，你点按钮的话也可以交给任务的 Agent 去运行，完成后重启 Duolo。Oracle 的 TLS 连接用系统的证书验证服务器。

### Duolo Bot

- **Duolo Bot**：侧边栏最上面置顶一个调度 bot，管所有项目的任务。告诉它要做什么，它把活拆成几个任务（前后有依赖的放在一个任务里，由同一个 Agent 分步做完；只有互不相关的才并行），自己直接派出去，每个任务在自己的 worktree 里开工，并用一句话告诉你派给了谁。对话就是普通的对话：要你处理的事（等批准的方案、等你选的任务、等你定的审阅）放在 bot 的侧栏里，从输入框上方的"N 件待你确认"、顶栏的按钮或 ⌘⇧Y 打开，每件点开就地展开成表单；侧栏里还有队伍（进行中的方案、最近的需求、待跟进）和它能做什么。大方案（3 个以上新任务或跨多个项目）和对外的事等你批准。可以问它进度、让它接着在某个任务上做，或者问哪些任务可以归档。除了任务和定时任务，方案里还可以放动作，比如清理任务的构建产物、归档任务；方案等你批准时可以把不要的项勾掉。bot 能自己做多少是 设置 → 通用 → Duolo Bot 里的一个选项：每次都问、自主（默认）、放开；合并、推送、开 PR、装插件永远先问你。同一处还能选 bot 用哪个 Agent：默认用你的默认 Agent。装了的 Agent 都能选：多数能把 bot 的说明放进系统提示或它会读的文件里；少数不行的标着“说明放在对话里”，每次新对话先请它读说明，可能没那么守规矩。换了以后在新 Agent 上开始新对话，bot 仍能翻看上一段对话。能做什么（输入框左边的 +，或者 ⌘K 里的"Duolo Bot 首页"）列出"做一个插件""腾磁盘空间"这样的快捷入口和每日巡检：Duolo 每天找出没在用、构建产物（`node_modules`、`target` 等被 git 忽略的构建目录）占磁盘的任务工作目录，值得处理时才告诉 bot，不花 token。插件来自插件目录：在 设置 → 插件 → 发现 里搜索、安装（或者用 `duolo plugin search`、`duolo plugin add <id 或 git 地址>`），也可以让 bot 推荐（安装是要你批准的动作，会运行程序的插件在你同意它要的权限之前保持关闭），或者让 bot 帮你做一个：它把插件建成项目、派 Agent 去写、加载好给你试，还能分享给团队或提交到[官方插件目录](https://github.com/OtterMind/duolo-plugins)。插件也能给 bot 加新的工具。bot 能给自己设提醒（到某个时间，或者等某个任务停下来）好主动跟进，还会把你的工作习惯记在一份你能改的 `memory.md` 里。bot 不写代码，它用的是 `duolo status`、`duolo plan propose`、`duolo send <任务> "一句话"`、`duolo answer <任务> <编号>`、`duolo review`、`duolo action ls|run`、`duolo patrol run` 和 `duolo wake add|ls|rm`，你也可以自己用（不是 bot 提的方案，你自己或别的任务里的 Agent 提的，都等你批准）。

### 状态、通知和数据安全

- **侧边栏看状态**：一个任务一行，左边是模型图标，右边一个状态小图标（运行中 / 等你确认 / 做完了 / 出错），审阅结果也是一个小标记；有任务等你时顶部出现提醒。搜索、折叠项目、双击改名、右键菜单。
- **系统通知**：任务停下来等你确认或回答、做完了、出错了，或者审阅做完了，发一条系统通知（macOS 是通知中心，Windows、Linux 用系统自己的通知）；点一下打开那个任务（macOS、Linux）。正在看的任务不发，状态一闪而过的不发，同一个任务一分钟内不重复发。Dock 图标上显示等你处理的任务数（Windows 任务栏图标上是个小红点）。"等你处理"和"做完了"可以在设置 → 通用里分别关掉。
- **关掉界面不停工**：`⌘W` 只是收起窗口（macOS）。有 Agent 在干活、配了手机或开着定时任务时退出（`⌘Q`，Windows / Linux 上关窗口），会问要不要在后台继续运行：窗口收起，菜单栏 / 托盘里留一个图标，手机照样能操控。还可以登录时在后台启动、有 Agent 在干活时不让电脑自动睡眠（设置 → 通用）。更新等你重启时才生效，重启后 Agent 自动接着做。
- **不丢改动**：关闭任务时，没提交的改动先提交到任务的分支，再删除工作目录；没法完整保存（例如里面有嵌套仓库）就不关，并说明原因。被 git 忽略的文件（如 `.env`）会删除。

### Token 用量

- **Token 用量**：侧边栏顶部的图表按钮（闹钟旁边；⌘K 里也能搜"Token 用量"）显示这台电脑上各 Agent 最近 24 小时、7 天、30 天或 90 天用了多少 token：总量分成输入、读缓存、写缓存、输出，每小时或每天按 Agent 叠起来，再按 Agent 和模型列出。数据来自各 Agent 自己的会话记录（支持 Claude Code、Codex、Antigravity、OpenCode、Gemini CLI、GitHub Copilot、Kimi Code、Muse Code、Qwen Code、TRAE CLI 和 pi），不在 Duolo 里运行的会话也算，算法和 T3 Code 的用量页一样；每条回复只算一次，恢复或归档的会话里复制过去的也不重复算。第一次打开要读 90 天的记录，几秒钟；之后只读新写的部分（记在 `~/.duolo/token-usage.json`，删掉会重新读）。读过的会话以后被 Agent 删掉（Claude Code 默认删一个月前的）也照样算。显示的是 token 数，不是账单：订阅收多少钱这里不算。手机上有同样的页面，在底栏里。它是内置插件"Token 用量"，在 设置 → 插件 里关掉后，按钮和手机上的入口都会消失。

### 定时任务

- **定时任务**：点侧边栏顶部的闹钟打开定时任务页面，让 Duolo 按时间表做事（每天、工作日、每周、每小时，或者任意 cron）。每个定时任务选在哪里做：每次在某个项目里新建任务交给你选的 Agent、发进一个已有的任务接着对话，或者不指定项目（任务放在单独的 Automations 项目里）。也可以直接在任务里跟 Agent 说"每个工作日 9 点……"，它会用 Duolo 的 `duolo` 命令建好（目前 Claude 知道这个命令）。列表上每个定时任务只显示状态（时间表、下一次、最近几次的小圆点），可以只看要你看的或已暂停的；点进去看它的设置和按天分组的最近 20 次执行记录，点一次执行看完整的总结和它建的任务。列表上和详情里都能立即运行、暂停。它建的任务带一个闹钟图标，标题带上运行时间。Agent 做完时报告结果和总结：发现问题、失败、等你处理的马上告诉调度 bot，正常的每天早上 9 点由 bot 汇总成一段日报。也可以让调度 bot 管理定时任务：它能直接暂停、修改、立即运行，新建和删除写进方案，等你批准。连续失败 3 次会自动暂停；结果正常又没改代码的任务过 3 天自动归档；新建时可以从常用模板开始；手机端的定时任务一格也一样列出来，点进去能暂停、立即运行、看执行记录。Duolo 开着时才执行（关掉窗口也算开着）；退出了 Duolo 的话，再次打开时补跑一次 12 小时内错过的；上一次还没做完时，这次跳过。命令行：`duolo automation add "修掉最不稳定的测试" --cron "0 9 * * 1-5"`（加 `--here` 发进当前任务、`--no-project` 不指定项目），还有 `ls`、`show`、`edit`、`run`、`pause`、`resume`、`rm`。

### 手机

- **在手机上建任务、加项目**：手机的新建任务页分成需求、「在哪改」「谁来做」三块，最上面可以切换「项目 / 随手任务」。每一项（项目、分支、Agent、模型）点开都从底部弹出单独的列表，项目多时可以搜，列表里没有的分支和模型可以直接输入；账号和审阅者收在「更多设置」里。项目里有几个仓库时，「要改的仓库」一行打开仓库列表：勾上这次要改的（至少留一个），每个仓库单独选从哪个分支开始（默认用项目设置里的），点 ↑ 把它放到第一个；任务分支名可以自己起。项目列表最下面的「添加项目」有三种方式：「电脑上的文件夹」在手机上浏览电脑里的目录，选一个仓库或文件夹直接加；「从 GitHub」填一个或几个 Git 地址（一次粘贴几行会自动拆开），几个地址会克隆进同一个项目；「从零开始」新建空文件夹。克隆的进度在手机上显示，加好后自动选中这个项目。
- **装手机 App**：设置 → 手机、侧边栏的手机面板和首次引导里，"在手机上装 Duolo"旁边有一个下载二维码。用手机相机扫：iPhone 打开 App Store；Android 打开一页，可选 Google Play 或直接下载 `.apk`（中文时 `.apk` 在前，给没有 Google Play 的手机）。在微信等聊天 App 里扫，页面会提示在浏览器中打开，因为这些 App 打不开应用商店，也下载不了安装包。在 Duolo App 里扫到它会提示这是下载码、不是配对码。有新版本时，手机 App 在底栏上方提示（可以关掉这个版本的提示），设置里也有入口：iPhone 打开 App Store，用 `.apk` 装的 Android 下载新的 `.apk`，从 Google Play 装的交给 Google Play 更新。
- **手机隐私**。在设置 → 手机中可以隐藏新通知的任务名和消息、查看手机最近活动时间、撤销访问权限。新版手机配合旧版电脑时只显示通用提醒，两端更新后可使用通知专用密钥显示详情。
- **手机**：用手机上的 Duolo 扫描设置 → 手机里的二维码，在电脑上确认授权后，离开电脑也能看任务进度、回答 Agent 的提问、新建任务；打开就是和 Duolo Bot 的对话，标题下一行说有几个任务在干活（点开看每一个），等你处理的事都在输入框上方一个入口里，完整的任务列表在下一层；任务在等你或者做完了时手机上会收到通知。Claude Code 和 Codex 在聊天模式下提问时，你可以在手机上逐题选择或填写，再一次提交。Pi 0.80.4 及以上版本的聊天模式也支持在手机上回答扩展的标准对话框。你可以确认或拒绝、单选、输入文字或编辑多行文本，Duolo 会通过 RPC 把答案直接发给 Pi。终端模式下，Claude Code、Plan 模式的 Codex、OpenCode 和 Qwen Code 也支持这种表单，电脑会依次按键提交。如果 Pi 扩展自己绘制表单，请先切到终端模式再打开表单，手机会显示终端画面。按画面提示用空格勾选、方向键或 Tab 切换，再用回车确认。任务菜单里可以把任务转交给另一个 Agent（在原任务里接手或者分出新任务），或者请它审阅；菜单里的"AI 账号"能看各个账号的额度、换账号、开关用完自动切换。任务里出现的 `http://localhost:3000` 这种链接点一下（或者输入端口），就能在手机上打开开发服务器的网页：由电脑请求它本机的这个端口，经同一条加密连接传过来。只能访问这台电脑的 localhost，设置 → 手机里可以关掉；不会自动热更新，点刷新即可。聊天模式下 Agent 没能回复时（例如没配 API key），手机的任务对话里会显示它报的错，任务写完的通知里也是这句。任务菜单里选"终端"，就能在手机上看到这个任务的终端，和电脑上一样，所有 Agent 都支持；点右上角的笔，用手机键盘和按键栏（Esc、Tab、可按住的 Ctrl 和 Alt、方向键、常用 Ctrl 组合、F 键、粘贴）在里面输入。在手机上输入和在电脑上一样会接管 Agent，电脑上的任务页会显示手机正在看这个终端。聊天模式的任务没有终端，手机会提供切换回终端。设置 → 手机里可以关掉。消息和通知都在手机和电脑之间端到端加密，Duolo 服务器（[server/](../server/README.zh-CN.md)）只负责转发。

### 社区

- **社区。** 侧边栏底部的对话气泡按钮在窗口右侧打开 Duolo 的社区，和任务并排；再点一下收起，拖左边缘可以调宽。它是 [ReadmeX](https://readmex.ai) 上的一个群聊，和 ReadmeX 网站、手机 App 里是同一个群。谁都能看；要发言，在浏览器里用 GitHub 或 Google 登录 ReadmeX，或者用 ReadmeX 发到邮箱的验证码登录（自动填上次的邮箱），再加入社区。可以回复消息、写 `@Readmex` 问 ReadmeX 的 AI、删除自己的消息；消息里的链接在浏览器里打开。面板开着、窗口在前台时每隔几秒收一次新消息，收起后完全不联网。"AI Trending"标签列出 ReadmeX 当天最热的 AI 新闻，点一条在浏览器里看。齿轮里可以改面板显示哪个 ReadmeX 社区（`readmex.ai/c/<名字>` 里的名字），也可以退出登录。登录状态存在系统钥匙串里，只发给 readmex.ai。它是内置插件"社区"：在设置 → 插件里关掉，按钮就没了。

### 语音

- **语音输入**：按 `⌥Space`（Windows / Linux 是 `Alt+Space`）说话，`↵` 发送，再按一次 `⌥Space` 只插入不发送；除了麦克风不需要别的系统授权；识别时认得任务里的文件名和代码名字，拆开说的名字会拼回去（"use state" → `useState`），自己的词可以加在设置 → 语音里。说话时输入块变成录音条，实时出字、显示音量，没声音会提示。说话时看到的文字就是发出去的内容，说完马上填进 Agent 的输入框，不再额外整理；按 `↵` 和自己打字再回车一样发出（Claude Code 和 Codex 干活时也直接收到，其他 Agent 等这一轮结束）。Agent 在等你回答屏幕上的问题时，文字只留在输入框里，不替你按回车，免得选中了某个选项。

语音用 Duolo 服务器识别（服务端转给豆包的流式语音识别），macOS、Windows、Linux 都一样：

- 录系统当前的输入设备，戴耳机时用耳机的麦克风。第一次使用时系统会请求麦克风权限。
- Duolo 使用任务里的名字和自定义词表，在设备上把识别结果里拆开的名字拼回去（"export CSV" → `exportCsv`）。
- 手机端用电脑上的词表。手机上也是说话时看到的就是发出去的内容，松开后几秒内发出，不再长时间等最终结果。
- 手机发来的消息（打字或语音）到终端里的 Agent 和你自己打字一样：输入框里有你没发出的草稿时，接在草稿后面一起发出；你正在那里打字时，等你停手 3 秒再发。Claude Code 和 Codex 在干活时也直接收到；其他 Agent 干活时可能丢掉打进去的字，等这一轮结束再发。Agent 在等你回答屏幕上的问题时，电脑先留着，等你回答后再发，免得替你选了选项，手机上会提示"你回答后才会发给 Agent"。
- 不用注册：第一次使用时自动在服务器上领一个匿名身份，存在 `~/.duolo/account.json`；服务器按身份每天限额。
- 录音经 Duolo 服务器转发给识别服务，语音识别不会上传任务热词和最近对话。服务器连不上时语音输入不可用，会提示原因。

## 快捷键

下面是 macOS 的写法。Windows / Linux 上 `⌘` 换成 `Ctrl`，`⌥` 换成 `Alt`；`⌘` 加字母的再加上 `Shift`（`⌘N` → `Ctrl+Shift+N`，`⌘K` → `Ctrl+Shift+K`），因为 `Ctrl` 加字母要留给终端里的 Agent。终端里有选中文字时 `Ctrl+C` 复制，`Ctrl+V` 粘贴。界面上的提示会自动按当前系统显示。

| 按键 | 作用 |
|---|---|
| `⌘N` | 新任务（什么都不写直接回车，就开一个空白任务） |
| `⌘K` | 搜索任务 |
| `⌘B` | 收起或展开侧边栏 |
| `⌘⌥B` | 收起或展开任务右侧边栏（改动、文件、终端、审阅及插件面板） |
| `⌘D` | 打开或收起右侧边栏的「改动」标签 |
| `⌘⇧E` | 打开或收起右侧边栏的「文件」标签 |
| `⌘⌥N` | 新建随手任务（不选项目、不用 git） |
| `⌥↓` | 跳到下一个等你确认的任务 |
| `⌘O` | 添加项目 |
| `⌘⇧R` | 开始第一轮审阅（支持时优先原生自审），或开关审阅进度和结果面板 |
| `⌃Tab` | 在当前任务的 Agent 之间切换 |
| `⌘1`–`⌘9`、`⌘⌥↑↓` | 切换任务 |
| `⌘\` | 在旁边再放一个任务 / 回到一格 |
| `⌃`` | 打开或收起任务下方的终端 |
| `⌘⌥←→` / `⌘⇧↵` | 并排时切到上一格、下一格 / 放大当前这一格 |
| `⌘⇧F` | 在 Finder（文件资源管理器）中打开工作目录 |
| `⌘⇧W` | 关闭任务（没提交的改动先提交到分支，再删除 worktree；分支保留） |
| `⌘⇧U` | 选要附上（Chat）或插入（终端）的上下文 |
| `⌘F` | 在对话中查找（聊天模式） |
| `⌥Space` | 语音输入：按一下开始说话，再按一下只插入不发送；按住说话时松开也是插入。Duolo 在后台时也有效，也可以点输入块右边的麦克风 |
| 录音中 `↵` / `Esc` | 发送 / 丢弃 |
| `⇧↵` | 在 Agent 输入框里换行 |
| `⌘W` / `⌘Q` | 收起窗口（Agent 继续运行，只有 macOS）/ 退出或在后台继续运行 |

如果 `⌥Space` 已经被别的应用占用（Alfred、Raycast、PowerToys Run），在 设置 → 语音输入 里换成 `⌃⌥Space` 或 `⌘⇧Space`，设置里也会提示。

## 配置

`~/.duolo/config.toml`，所有字段都可省略：

```toml
writer = "claude"          # 默认写代码的 Agent
reviewer = "codex"         # 默认审阅的 Agent
server = "https://duolo.ottermind.cn"  # Duolo 服务器（语音识别、手机配对和转发），写成空的表示不用

[agents.claude]            # 在内置的设置上改，没写的保持不变
command = "/opt/homebrew/bin/claude"
args = ["--model", "opus"]
```

服务端用 `PUBLIC_URL` 设置网站和配对链接的公开地址。桌面端读取上面的 `server`，手机扫码后沿用二维码里的地址。自行打包时，修改 `config/public-url.txt` 可以同时设置桌面端和未配对手机的默认地址。

### 接入别的 Agent

「设置 → Agent」里的**添加 Agent**：填名字、打开它交互界面的命令、第一句话怎么给（准备好后输入、作为最后一个参数、跟在 `--prompt=` 这样的选项后面），还可以填让它什么都不问的参数，以及聊天模式用的 ACP 命令（只填这一条的话，它只能在聊天模式下运行；两条都填的，对话在哪种模式里开始就留在哪种模式里）。加好后和内置的一样用；在那里加的也能在那里移除（文件夹移到 `~/.duolo/agents/.removed/` 留着）。**浏览 ACP Registry** 列出支持 Agent Client Protocol 的 Agent；点**添加**会把它适用于这个系统的程序下载到 `~/.duolo/acp/`（或者用 `npx`、`uvx` 运行，需要装好 Node.js 或 uv），之后它只在聊天模式下运行。Duolo 已经有的显示为"已经有了"。连着 WSL 或别的主机时，在这一页下面选加到哪里：主机有自己的 Agent，在它的项目里新建任务时列的是那台主机上的 Agent。聊天模式下的 Agent 要你先登录时，出错的地方会列出它给的登录方式：在终端里登录的会在 Duolo 的登录窗口里打开，登录完就可以接着聊；其余的由 Agent 自己登录，常常是在浏览器里。每种 Agent 都是一个插件：一份说明怎么启动、恢复、审阅它的 `agent.toml`，放在 `~/.duolo/agents/<id>/`，添加 Agent 写的就是它。写法见 [docs/agents.md](agents.md)。Agent 升级后 Duolo 怎么还能用（状态报告、不让启动对话框出现、版本检查、钩子）见 [docs/agent-compat.md](agent-compat.md)。为了知道会话、授权请求和提问，Duolo 会给它启动的 Agent 装上钩子：能在启动时交给它的就交给它；不能的，照 Orca 加进 Agent 自己的配置文件、钩子目录或插件目录，和你自己的钩子放在一起，你的不动。改动的文件第一次改之前存成 `<文件名>.duolo-backup`；不在 Duolo 里运行时，这些钩子什么都不做。

## 多语言

界面、菜单、系统授权弹窗、错误提示、命令行和终端界面都支持 14 种语言，默认跟随系统，可以在侧边栏左下角的设置里切换；命令行和终端界面跟着一起变。规范见 [docs/i18n.md](i18n.md)，新功能都要按它支持多语言。

## 架构

详见 [architecture.md](architecture.md)。

```
app/（React + xterm.js 界面）
   │ Tauri 命令 / 事件 / Channel
duolo-app ─┐
duolo-tui ─┴▶ duolo-engine ─▶ duolo-pty   (PTY + 输出订阅 + 状态识别)
     │              ├───────▶ duolo-git   (worktree、改动统计)
     └▶ duolo-voice └───────▶ duolo-core  (模型、配置、持久化)
```
