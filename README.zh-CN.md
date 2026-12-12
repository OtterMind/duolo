<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>让你的编程 Agent 像团队一样干活。</b><br>在你自己的电脑上并行运行 Claude Code、Codex、Gemini CLI、GitHub Copilot、OpenCode、Grok 等十多种编程 Agent，用的是你已经在付费的订阅。<br>一个写，一个审；你在电脑前、手机上，或者动动嘴就能指挥。<br>Duolo 用 Rust 写成，不是 Electron：安装包约 15 MB，启动快、占内存少，把电脑的力气留给 Agent。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="许可证：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=zh-CN">官网</a> · <a href="https://github.com/OtterMind/duolo/releases/latest">下载 Mac 版</a> · <a href="#为什么选-duolo">为什么选 Duolo</a> · <a href="#和同类工具对比">对比</a> · <a href="#功能">功能</a> · <a href="README.md">English</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo：侧边栏是各个任务和状态，主区域是 Claude Code，下面是 Codex 对改动的审阅"></p>

Duolo 是一个并行运行编程 Agent 的桌面应用。每个任务有自己的 git 分支和 worktree，里面跑的就是原生的 Agent CLI（内置 16 种，包括 Claude Code、Codex、Gemini CLI、GitHub Copilot、OpenCode 和 Grok），可以用它自己的终端，也可以切到聊天视图。写完让另一个模型只读审阅，结论一键交回去修改。侧边栏一眼看清每个 Agent 在做什么、哪些在等你。Agent 用你自己的账号在你的电脑上运行。

## 为什么选 Duolo

- **每次改动都有另一个模型把关。** 审阅是内置的，不靠你自己看 diff：任何 Agent 都能只读审阅另一个的改动，在临时副本里、只给只读工具，审完的意见一键交回给写代码的。还可以把任务交给另一个 Agent 接手，或者分叉出去两个版本并排做，切回来时两边的对话都还在。
- **听得懂代码的语音输入。** 按 `⌥Space` 说话，`↵` 发送。每次识别都带上任务里的文件名、代码里的名字和最近的对话；拆开说的名字会拼回去（"use state" → `useState`）；产品名、库名可以加进自己的词表。还可以把说的话整理成一条清楚的指令。手机上也一样。
- **额度用完不停工。** 可以登录多个 Claude 或 ChatGPT 账号，一个额度用完，自动换下一个，接着原来的对话做。
- **显示在等你，就是真的在等你。** 状态由 Agent 自己报告，不靠认屏幕上的字；启动时也不会卡在"信任这个文件夹吗""要更新吗"的提示上。每个任务一行，哪些要你处理一眼看清，`⌥↓` 跳到下一个。
- **什么都不会丢。** 每个任务有自己的分支和 worktree。关闭任务前先把没提交的改动提交到它的分支；重新打开时接着 Agent 自己的会话。
- **本地、轻量。** Rust 写的内核加 Tauri 外壳，跑的是 Agent 原生的 CLI，用的是你自己的账号。手机和电脑之间端到端加密，Duolo 服务器只负责转发。
- **不止一个窗口。** 有 `duolo` 命令行、适合 SSH 的终端界面，还有 Agent 能替你建的定时任务。应用、命令行、终端界面和手机端都支持 **14 种语言**。

## 和同类工具对比

[Orca](https://github.com/stablyai/orca) 和 [T3 Code](https://github.com/pingdotgg/t3code) 都是同类里不错的开源工具。三者都跑 Agent 原生的 CLI、用你自己的订阅、在各自的 git worktree 里并行，也都有手机端。不同的地方：

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| 另一个模型审阅改动，意见一键交回 | ✓ | 你自己看 diff、按行评论 | 你自己看 diff |
| 把任务交给另一个 Agent 接手或分叉 | ✓ | 一个总控 Agent 把活分给几个干活的 | ✓ |
| 语音输入带上任务里的代码名字、对话和自己的词表 | ✓ 自动 | 听写，词表要自己维护 | – |
| 手机和电脑之间端到端加密 | ✓ | 没有说明 | 没有说明 |
| 关闭任务时保存没提交的改动 | ✓ | 没有说明 | 没有说明 |
| 额度用完自动换下一个账号，接着原来的对话 | ✓ | 看用量、切换账号 | – |
| 同一个会话可以用终端看，也可以用聊天看 | ✓ | ✓ | – |
| 定时任务 | ✓ | ✓ | – |
| 终端界面和命令行 | ✓ | 命令行 | – |
| 看 diff、提交、提 PR 的按钮 | ✓ 按行留言交回给 Agent | ✓ | ✓ |
| 在远程机器上跑 Agent | – | SSH 主机、远程服务器、云虚拟机 | 局域网、Tailscale、T3 Connect |
| Slack、GitHub、Linear 里的机器人 | – | ✓ | – |
| 网页版 | – | – | ✓ |

依据是各项目 2026 年 11 月的 README、官网和更新日志，"–"和"没有说明"表示我们在那里没找到。它们更新很快，最新情况以各自官网为准。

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

脚本按你的系统挑安装包，校验 SHA-256（Windows 上还校验签名），装好应用，并把 `duolo` 命令加到 PATH。Mac 上把 `Duolo.app` 装进「应用程序」（Apple 芯片或 Intel，macOS 12+）；Linux 上把 x86_64 的 AppImage 放在 `~/.local/share/duolo`，并加进应用菜单；Windows 上运行安装程序，只给当前用户装，不需要管理员权限。再运行一次就更新到最新版。macOS 和 Linux 的选项写在 `sh -s --` 后面：`--version 0.2.15` 装指定版本，`--uninstall` 卸载（`~/.duolo` 里的任务和设置保留），`--help` 看其他选项。Windows 上要装指定版本，先运行 `$env:DUOLO_VERSION = '0.2.15'` 再运行安装命令；卸载用 `& ([scriptblock]::Create((irm "$site/install.ps1"))) -Uninstall`，或者在「设置 → 应用」里卸载。

**也可以下载安装包**，从 [duolo.ottermind.cn](https://duolo.ottermind.cn/?lang=zh-CN) 或[最新发布](https://github.com/OtterMind/duolo/releases/latest)：

| 系统 | 安装包 | 更新 |
|---|---|---|
| macOS 12+，Apple 芯片或 Intel | `Duolo_<版本>_universal.dmg`：把 Duolo 拖进「应用程序」。签名并公证过 | 自己更新 |
| Windows 10 / 11（x64） | `Duolo_<版本>_x64-setup.exe`：只给当前用户装。已签名。另有 `.msi` | 自己更新（`.msi` 不会：下载新的再装） |
| Linux x86_64 | `Duolo_<版本>_amd64.AppImage`：各发行版都能用；先 `chmod +x`，需要 FUSE 2（`libfuse2`，Ubuntu 24.04+ 是 `libfuse2t64`） | 自己更新 |
| Debian 12+ / Ubuntu 22.04+（x86_64） | `Duolo_<版本>_amd64.deb`：`sudo apt install ./Duolo_<版本>_amd64.deb` | 装新的 `.deb` |

有新版本时设置齿轮旁边会多一个小图标，点一下就更新并重启（不想让它在后台检查，可以在「设置 → 关于」里关掉）。Linux 上需要 WebKitGTK 4.1（Ubuntu 22.04+ / Debian 12+ 自带）。桌面应用启动时会把 `duolo` 命令写到 `~/.duolo/bin`；用安装包而不是脚本装的，想在自己的终端里用，把这个目录加到 PATH。

用 Homebrew 装的，`brew upgrade --cask duolo` 也能更新，`brew uninstall --cask duolo` 卸载（加 `--zap` 连 `~/.duolo` 一起删）。

**即将支持：** winget、`.rpm` 安装包、ARM 版 Linux、apt 软件源，以及给没有桌面的服务器用的独立 `duolo` 命令。在那之前，没有桌面的服务器上请从源码构建命令行（见下），通过 SSH 用 `duolo tui`。

还需要 git，以及至少一个 Agent CLI：[Claude Code](https://docs.claude.com/en/docs/claude-code)、[Codex](https://github.com/openai/codex)、[OpenCode](https://opencode.ai)、[pi](https://pi.dev)、[Grok](https://x.ai/cli)、[Antigravity](https://antigravity.google/docs/cli)、[Gemini CLI](https://github.com/google-gemini/gemini-cli)、[GitHub Copilot](https://github.com/github/copilot-cli)、[Qwen Code](https://github.com/QwenLM/qwen-code)、[DeepSeek Harness](https://deepseek-harness.github.io/deepseek-harness/)、[Hermes](https://hermes-agent.nousresearch.com/docs/)、[Kimi Code](https://www.kimi.com/code)、[Kilo Code](https://kilo.ai/docs/cli)、[goose](https://goose-docs.ai)、[CodeBuddy](https://www.codebuddy.ai/cli)、[Cline](https://docs.cline.bot/cline-cli/overview)。Duolo 可以替你一键安装 Claude Code 和 Codex，并用你已有的 Claude 或 ChatGPT 账号登录。

<details>
<summary><b>各 Agent 的安装命令，以及从源码构建</b></summary>

各 Agent 的安装命令：Claude Code `curl -fsSL https://claude.ai/install.sh | bash`，Codex `curl -fsSL https://chatgpt.com/codex/install.sh | sh`，OpenCode `npm install -g opencode-ai`，pi `npm install -g @earendil-works/pi-coding-agent`，Grok `curl -fsSL https://x.ai/cli/install.sh | bash`，Antigravity `curl -fsSL https://antigravity.google/cli/install.sh | bash`，Gemini CLI `npm install -g @google/gemini-cli`，GitHub Copilot `npm install -g @github/copilot`，Qwen Code `npm install -g @qwen-code/qwen-code`，DeepSeek Harness `npm install -g @deepseek-ai/dsh @deepseek-harness-tui/dsh-tui`（要 Node 24.9 以上）, Hermes `curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash`，Kimi Code `curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash`，Kilo Code `npm install -g @kilocode/cli`，goose `curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash`，CodeBuddy `npm install -g @tencent-ai/codebuddy-code`，Cline `npm install -g cline`（Mac 上暂时用 `npm install -g cline@3.0.75`：3.0.76 缺 Apple Silicon 的程序）。构建需要 Rust 1.89+、Node 20+ 和 pnpm。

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

## 快速上手

1. **添加项目**（`⌘O`）：打开文件夹、从 GitHub 克隆，或选一个 Duolo 在你电脑上找到的仓库。
2. **描述任务**（`⌘N`）：打字或说出你要做什么，按回车。Duolo 建好分支和 worktree，启动 Agent；第一句话自动成为任务标题，AI 据此给分支起名。
3. **审阅**（`⌘⇧R`）。发起只读审阅，把问题交回写代码的 Agent。修好后，打开「审阅改动」选另一个 Agent 独立复审。点「改动」看 diff，合并分支或提 PR。

命令行：

```sh
cd ~/code/shop
duolo                          # 打开 Duolo，当前仓库自动加入项目
duolo new "订单导出 CSV，支持按日期筛选"   # 不打开界面直接建任务
duolo new --issue 123          # 从 GitHub issue #123 建任务（用 gh）
duolo ls                       # 列出任务
duolo remove shop --yes        # 从 Duolo 移除项目（文件夹保留）
duolo setup pnpm install       # 这个项目的每个新任务都先运行它
duolo handoff 3 --to codex     # 让 Codex 接手 3 号任务
duolo handoff 3 --to pi --fork "改成游标分页"  # Pi 在新任务里接着做，3 号任务照旧
duolo diff 3 --stat            # 3 号任务改了哪些文件（不加 --stat 是完整的 diff）
duolo merge 3                  # 提交 3 号任务的改动，合并进它的基准分支
duolo pr 3                     # 推送 3 号任务的分支，用 gh 提 PR
duolo tui                      # 在终端里打开（适合 SSH 远程）
```

## 功能

- **多任务并行**：每个任务一个新分支和独立的工作目录（git worktree，放在 `~/.duolo/wt/`），互不干扰，也不碰你正在用的那份代码。
- **新任务开箱就能跑**：被 git 忽略的文件（如 `.env`、`.env.local`）会从项目复制到新任务的文件夹：默认是各层的 `.env` 和 `.env.*`，仓库根目录有 `.worktreeinclude`（写法同 .gitignore，和 Claude Code 的约定一样）时按它来。`node_modules` 这类大目录不碰，除非你写进去。项目还可以设一条初始化命令（例如 `pnpm install`）：每个新任务里另开一个终端标签运行，看得到进度和报错，Agent 照常立即启动。在项目的右键（或 ⋯）菜单「新任务的准备…」里设置，或者用 `duolo setup "pnpm install"`（`--clear` 取消）。
- **原生 CLI 嵌入**：右侧就是 Agent 本身（Claude Code、Codex、Gemini CLI、GitHub Copilot、OpenCode、Grok 等十多种），Duolo 不改变它们的任何行为，每个任务都可以换。
- **终端或聊天**：Claude Code、Codex 和支持 ACP 协议的 Agent（OpenCode、Grok、Antigravity、Gemini CLI、GitHub Copilot、Qwen Code、DeepSeek Harness、Hermes、Kimi Code、Kilo Code、goose、CodeBuddy 和 Cline）也可以在聊天模式下运行：对话、工具调用和确认按钮由 Duolo 自己画，回复边写边显示。在任务顶栏的图标上切换，接着同一个会话；新任务沿用上次的选择。
- **侧边栏看状态**：一个任务一行，左边是模型图标，右边一个状态小图标（运行中 / 等你确认 / 做完了 / 出错），审阅结果也是一个小标记；有任务等你时顶部出现提醒。搜索、折叠项目、双击改名、右键菜单。
- **系统通知**：任务停下来等你确认或回答、做完了、出错了，或者审阅做完了，发一条系统通知（macOS 是通知中心，Windows、Linux 用系统自己的通知）；点一下打开那个任务（macOS、Linux）。正在看的任务不发，状态一闪而过的不发，同一个任务一分钟内不重复发。Dock 图标上显示等你处理的任务数（Windows 任务栏图标上是个小红点）。"等你处理"和"做完了"可以在设置 → 通用里分别关掉。
- **审阅改动**。从任务顶栏或侧边栏右键菜单打开审阅面板。写代码的 Agent 支持原生代码审阅时（目前是 Codex），可以先让它自审。把问题交回去修改，确认修复结果后，选另一个 Agent 审阅全部改动并核对修复。也可以直接选其他 Agent 审阅。每次审阅都在临时只读副本里进行，包括没提交的改动和新文件。自审会保留你原来的审阅者偏好。审阅者每报告一条问题，桌面面板就会显示一条预览。审阅结束后，再从最终清单中勾选要修复的问题。终端界面按 `r` 用默认审阅者，按 `R` 自选。
- **审阅按轮次，会收敛**：打开任务，右边直接显示它的审阅；侧边栏第二行显示谁审的、到了哪一步。审阅者先给结论（通过、n 个要修，或者做法要重想），再把问题逐条编号，分 P0（合并后会出错）、P1、P2。默认只交回 P0，别的勾上也能一起发，还可以选谁来修：原来写代码的，或者让别的 Agent 接手。写代码的 Agent 先逐条判断再修，逐条回应（改了，或者不改和理由），用 `duolo review reply <编号> fixed|declined "说明"` 记下。它说不改的由你定（同意不改，或者还是要改），然后复审：审阅者核对修好没有、看上次以来的改动，之前各轮定了不改的不再提。命令行：`duolo review [任务] [-r codex] [--reason "为什么"]`，以及 `duolo review send <任务> [--items 1,3] [--to <agent>]`。
- **调度**：侧边栏最上面置顶一个调度 bot，管所有项目的任务。告诉它要做什么，它把活拆成几个任务（前后有依赖的放在一个任务里，由同一个 Agent 分步做完；只有互不相关的才并行），自己直接派出去，每个任务在自己的 worktree 里开工，并用一句话告诉你派给了谁。对话就是普通的对话：要你处理的事（等批准的方案、等你选的任务、等你定的审阅）放在 bot 的侧栏里，从输入框上方的"N 件待你确认"、顶栏的按钮或 ⌘⇧Y 打开，每件点开就地展开成表单；侧栏里还有队伍（进行中的方案、最近的需求、待跟进）和它能做什么。大方案（3 个以上新任务或跨多个项目）和对外的事等你批准。可以问它进度、让它接着在某个任务上做，或者问哪些任务可以归档。除了任务和定时任务，方案里还可以放动作，比如清理任务的构建产物、归档任务；方案等你批准时可以把不要的项勾掉。bot 能自己做多少是 设置 → 通用 → Duolo Bot 里的一个选项：每次都问、自主（默认）、放开；合并、推送、开 PR、装插件永远先问你。能做什么（输入框左边的 +，或者 ⌘K 里的"Duolo Bot 首页"）列出"做一个插件""腾磁盘空间"这样的快捷入口和每日巡检：Duolo 每天找出没在用、构建产物（`node_modules`、`target` 等被 git 忽略的构建目录）占磁盘的任务工作目录，值得处理时才告诉 bot，不花 token。插件来自插件目录：在 设置 → 插件 → 发现 里搜索、安装（或者用 `duolo plugin search`、`duolo plugin add <id 或 git 地址>`），也可以让 bot 推荐（安装是要你批准的动作，会运行程序的插件在你同意它要的权限之前保持关闭），或者让 bot 帮你做一个：它把插件建成项目、派 Agent 去写、加载好给你试，还能分享给团队或提交到[官方插件目录](https://github.com/OtterMind/duolo-plugins)。插件也能给 bot 加新的工具。bot 能给自己设提醒（到某个时间，或者等某个任务停下来）好主动跟进，还会把你的工作习惯记在一份你能改的 `memory.md` 里。bot 不写代码，它用的是 `duolo status`、`duolo plan propose`、`duolo send <任务> "一句话"`、`duolo answer <任务> <编号>`、`duolo review`、`duolo action ls|run`、`duolo patrol run` 和 `duolo wake add|ls|rm`，你也可以自己用。
- **改动、合并、提 PR**：点任务顶栏的 diff 图标打开“改动”：任务从基准分支分出来之后改过的每个文件（包括没提交的和新文件），各自的 +/−，点一个看它的 diff。点行号在这一行留言（按住 ⇧ 点可以选几行），攒几条后一起发给写代码的 Agent，带着文件路径、行号和那几行代码。“合并到基准分支”先提交没提交的改动（提交信息可以改），再合并。不会拿你自己的工作目录冒险：它有未提交的改动、正在合并或 rebase、会覆盖没加进 git 或被忽略的文件、或者合并会有冲突时，Duolo 什么都不动，告诉你为什么；基准分支有了新提交时，先问你要不要建合并提交。“提 PR”推送分支，用 GitHub 命令行（`gh`）创建 pull request，标题和说明默认是任务的标题和需求。命令行：`duolo diff`、`duolo merge`、`duolo pr`，针对当前所在的任务或者给出的任务编号。
- **交给另一个 Agent**：点任务顶栏的"交给…"（或者在侧边栏右键任务），选择由谁在同一个文件夹里接力，或者分出新任务接着做。分出的新任务把现在的代码（包括没提交的改动）复制到自己的分支，原来的 Agent 继续做原任务，两边并行。不管哪种，新的 Agent 都会拿到需求、最近的对话和你补充的一句话，并先看一遍现在的改动。一天之内换回原来的 Agent，它会接着自己原来的会话，并被告知这期间发生了什么。命令行用 `duolo handoff <任务> --to codex [--fork] [补充的话]`。终端界面里按 `t`。
- **并排看多个任务**：把侧边栏的任务拖到右边（或者 `⌘` 点它），最多同时看六个；放在某一格的边上就排在它旁边，放在中间就换掉它。项目名旁边的网格图标一键并排这个项目的全部任务，等你处理的排在前面。拖格子之间的线调大小（双击线恢复一样大），拖格子左上角的把手换位置，`⌘⇧↵` 放大一格，点格子右上角的 × 关掉这一格（任务不关）。`⌘\` 回到一格。
- **内置终端**：按 `⌃``（或者点任务顶栏的终端图标），在 Agent 下方打开终端，就在这个任务的文件夹里，用的是你自己的 shell；可以开多个标签，拖上面的线调高度。Agent 退出了（比如按了 `Ctrl+C`），底部的提示条可以接回它的会话，也可以就地打开终端。在终端里粘贴复制的图片或文件（访达里复制的、截图、网页上的图片），给 Agent 的是它的路径，Claude Code、Codex 会当成附件。任何终端输出里的链接，点一下就在浏览器里打开（拖动是选文字）。不会跳到软件外面（「⋯」菜单里还留着「在系统终端中打开」）。任务也可以不用 AI：新建任务时选「终端」，写一条命令（例如 `pnpm dev`、`cargo test`），不写就只开一个 shell。它在任务自己分支里的 shell 中运行，运行完终端还在，可以接着打字。命令行：`duolo new --writer shell "cargo test"`。
- **项目**：项目就是一个工作文件夹，可以是一个 git 仓库，也可以是装了几个仓库的文件夹。侧边栏顶部"添加项目"（`⌘O`）：打开现有文件夹、新建文件夹、从 GitHub 克隆，或者点这台电脑上找到的仓库；也可以把文件夹拖进窗口。新建和克隆默认放在 `~/DuoloProjects`。右键项目（或点它的 ⋯）可以从 Duolo 移除：先关闭它的任务，改动保存在各自的分支上，磁盘上的文件夹保留（命令行：`duolo remove <项目> --yes`）。
- **新建任务**：点项目名后面的 +（或 `⌘N`），写一句需求回车就开始。其他都有默认值，想改再点：改项目里的哪个仓库、基于哪个分支、新分支叫什么（AI 根据需求起名，比如 `feat/order-csv-export`），以及谁写、谁审（Claude / Codex，没装的会给出安装命令）。基于哪个分支的列表里也有远程的分支，打开时会去远程拉一次；选了本机没检出过的远程分支，会按远程现在的样子建一个跟踪它的本地分支。
- **从 GitHub issue 建任务**：新建任务面板里点 issue 图标，列出仓库打开着的 issue（分配给我的 / 全部），可以搜索，也可以输入 `#123` 或粘贴 issue 链接（在空的需求框里直接粘贴链接也行）。需求自动填好 issue 的标题、正文、链接和最近几条评论，可以再改；分支名带上 issue 编号（`duolo/<任务号>-issue-123-…`）。任务顶栏有 issue 的链接。Agent 只把 issue 当需求，会被告知不要自己关闭或评论 issue。用的是 [GitHub 命令行](https://cli.github.com)（先 `gh auth login` 一次）和仓库的 `origin` 远端。命令行：`duolo new --issue 123`（或链接；后面再写的话作为补充说明）。
- **定时任务**：点侧边栏顶部的闹钟打开定时任务页面，让 Duolo 按时间表做事（每天、工作日、每周、每小时，或者任意 cron）。每个定时任务选在哪里做：每次在某个项目里新建任务交给你选的 Agent、发进一个已有的任务接着对话，或者不指定项目（任务放在单独的 Automations 项目里）。也可以直接在任务里跟 Agent 说"每个工作日 9 点……"，它会用 Duolo 的 `duolo` 命令建好（目前 Claude 知道这个命令）。可以立即运行、暂停，也能看到最近几次各建了什么任务、为什么跳过。它建的任务带一个闹钟图标，标题带上运行时间。Agent 做完时报告结果和总结：发现问题、失败、等你处理的马上告诉调度 bot，正常的每天早上 9 点由 bot 汇总成一段日报。也可以让调度 bot 管理定时任务：它能直接暂停、修改、立即运行，新建和删除写进方案，等你批准。连续失败 3 次会自动暂停；结果正常又没改代码的任务过 3 天自动归档；新建时可以从常用模板开始；手机端菜单里也能看定时任务、暂停或立即运行。Duolo 开着时才执行（关掉窗口也算开着）；退出了 Duolo 的话，再次打开时补跑一次 12 小时内错过的；上一次还没做完时，这次跳过。命令行：`duolo automation add "修掉最不稳定的测试" --cron "0 9 * * 1-5"`（加 `--here` 发进当前任务、`--no-project` 不指定项目），还有 `ls`、`show`、`edit`、`run`、`pause`、`resume`、`rm`。
- **账号**：Duolo 可以替你一键安装 Claude Code 和 Codex，并用你已有的 Claude 或 ChatGPT 账号登录；发现电脑上装了 Claude 或 ChatGPT 桌面版时会主动提示。可以登录多个账号（也能直接用 Orca 里登录好的），一个账号额度用完时自动换下一个，接着原来的对话继续做。侧边栏左下角显示当前任务用的 Claude 或 ChatGPT 账号在当前 5 小时窗口和本周各用了多少额度（和 Claude Code 的 `/usage` 一样），点开看详情：套餐、每个窗口多久后重置、照现在的速度什么时候用完、超额用量或 credits、订阅续到哪天，其他账号各自的用量，可以直接切换。设置 → 账号里每个账号也显示套餐、用量和重置时间。换了账号会在任务顶部和手机的对话里说一声；所有账号都用完时，任务会等着，额度恢复后自己接着做（会发通知）。任务也可以指定账号：新建任务面板里在 Agent 旁边选（定时任务也能选，正在做的任务在用量面板里改），之后只用这一个，用完了就等它恢复，例行的定时任务就不会用掉留给急事的账号。命令行：`duolo new --account 2 "…"`（设置 → 账号里的编号、`default` 或邮箱）。
- **手机**：设置 → 手机里显示二维码，用手机上的 Duolo 扫一下，离开电脑也能看任务进度、回答 Agent 的提问、新建任务；打开就是和 Duolo Bot 的对话，标题下一行说有几个任务在干活（点开看每一个），等你处理的事都在输入框上方一个入口里，完整的任务列表在下一层；任务在等你或者做完了时手机上会收到通知。任务菜单里可以把任务转交给另一个 Agent（在原任务里接手或者分出新任务），或者请它审阅；菜单里的"AI 账号"能看各个账号的额度、换账号、开关用完自动切换。任务里出现的 `http://localhost:3000` 这种链接点一下（或者输入端口），就能在手机上打开开发服务器的网页：由电脑请求它本机的这个端口，经同一条加密连接传过来。只能访问这台电脑的 localhost，设置 → 手机里可以关掉；不会自动热更新，点刷新即可。消息和通知都在手机和电脑之间端到端加密，Duolo 服务器（[server/](server/README.zh-CN.md)）只负责转发。
- **语音输入**：按 `⌥Space`（Windows / Linux 是 `Alt+Space`）说话，`↵` 发送，再按一次 `⌥Space` 只插入不发送；除了麦克风不需要别的系统授权；识别时认得任务里的文件名和代码名字，拆开说的名字会拼回去（"use state" → `useState`），自己的词可以加在设置 → 语音里。说话时输入块变成录音条，实时出字、显示音量，没声音会提示。整理后填进 Agent 的输入框，可以换回原话或撤销。
- **启动时不停下来问**：在任务里启动 Agent 之前，Duolo 先在 Claude Code（`~/.claude.json`）和 Codex（`~/.codex/config.toml`，按仓库记）里把这个文件夹记为已信任，并关掉它们启动时的升级提示，它们就不会停下来问。Claude 的那一项在任务关闭时删掉。
- **会话恢复**：重新打开任务时按会话编号接着这个 Agent 自己的那次会话（`claude --resume <id>` / `codex resume <id>`）；没有可恢复的会话时带着原始需求重新开始。
- **不丢改动**：关闭任务时，没提交的改动先提交到任务的分支，再删除工作目录；没法完整保存（例如里面有嵌套仓库）就不关，并说明原因。被 git 忽略的文件（如 `.env`）会删除。
- **关掉界面不停工**：`⌘W` 只是收起窗口（macOS）。有 Agent 在干活、配了手机或开着定时任务时退出（`⌘Q`，Windows / Linux 上关窗口），会问要不要在后台继续运行：窗口收起，菜单栏 / 托盘里留一个图标，手机照样能操控。还可以登录时在后台启动、有 Agent 在干活时不让电脑自动睡眠（设置 → 通用）。更新等你重启时才生效，重启后 Agent 自动接着做。
- **14 种语言**：应用、命令行和终端界面都支持。

## 快捷键

下面是 macOS 的写法。Windows / Linux 上 `⌘` 换成 `Ctrl`，`⌥` 换成 `Alt`；`⌘` 加字母的再加上 `Shift`（`⌘N` → `Ctrl+Shift+N`，`⌘K` → `Ctrl+Shift+K`），因为 `Ctrl` 加字母要留给终端里的 Agent。终端里有选中文字时 `Ctrl+C` 复制，`Ctrl+V` 粘贴。界面上的提示会自动按当前系统显示。

| 按键 | 作用 |
|---|---|
| `⌘N` | 新任务（什么都不写直接回车，就开一个空白任务） |
| `⌘K` | 搜索任务 |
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

[voice]
organize = false   # 让服务器整理口头语和改口（默认不整理）
```

服务端用 `PUBLIC_URL` 设置网站和配对链接的公开地址。桌面端读取上面的 `server`，手机扫码后沿用二维码里的地址。自行打包时，修改 `config/public-url.txt` 可以同时设置桌面端和未配对手机的默认地址。

### 接入别的 Agent

每种 Agent 都是一个插件：一份说明怎么启动、恢复、审阅它的 `agent.toml`，放在 `~/.duolo/agents/<id>/`。写法见 [docs/agents.md](docs/agents.md)。Agent 升级后 Duolo 怎么还能用（状态报告、不让启动对话框出现、版本检查、钩子）见 [docs/agent-compat.md](docs/agent-compat.md)。

### 语音

语音用 Duolo 服务器识别（服务端转给豆包的流式语音识别），macOS、Windows、Linux 都一样：

- 录系统当前的输入设备，戴耳机时用耳机的麦克风。第一次使用时系统会请求麦克风权限。
- 开始录音时带上当前任务的热词（设置 → 语音里自己加的词、最近改过的文件、对话里的代码名字、分支名、项目名）和最近的对话，
  中英混说、代码里的名字更容易认对。识别结果里还拆开的名字，按同样的热词拼回去（"export CSV" → `exportCsv`）。
- 手机端用电脑上的词表和"整理成指令"的设置。
- 不用注册：第一次使用时自动在服务器上领一个匿名身份，存在 `~/.duolo/account.json`；服务器按身份每天限额。
- 声音和这些提示会发给 Duolo 服务器和识别服务；服务器连不上时语音输入不可用，会提示原因。

## 多语言

界面、菜单、系统授权弹窗、错误提示、命令行和终端界面都支持 14 种语言，默认跟随系统，可以在侧边栏左下角的设置里切换；命令行和终端界面跟着一起变。规范见 [docs/i18n.md](docs/i18n.md)，新功能都要按它支持多语言。

## 架构

见 [docs/architecture.md](docs/architecture.md)。简要来说：

```
app/（React + xterm.js 界面）
   │ Tauri 命令 / 事件 / Channel
duolo-app ─┐
duolo-tui ─┴▶ duolo-engine ─▶ duolo-pty   (PTY + 输出订阅 + 状态识别)
     │              ├───────▶ duolo-git   (worktree、改动统计)
     └▶ duolo-voice └───────▶ duolo-core  (模型、配置、持久化)
```

## 限制

- Duolo 还在早期。macOS 用得最多；Windows 和 Linux 由 CI 编译和测试，还没有在真机上完整用过。
- 没有独立的守护进程：退出会结束所有 Agent，重新打开任务时自动恢复会话。
- Agent 自己报告状态；OpenCode 还不报告，它的状态靠看画面识别，可能慢一点。
- 自动更新覆盖 Mac 版、Windows 的安装程序和 Linux 的 AppImage；用 `.msi` 或 `.deb` 装的不会自己更新，「设置 → 关于」给的是下载页；看 diff 是统一 diff 视图，没有语法高亮；提 PR 需要装 GitHub 命令行（`gh`）。iPhone 版在 App Store 审核中，Android 版正在上架 Google Play（[docs/mobile.md](docs/mobile.md)）。
- Linux 上按住说话的全局快捷键只在 X11 下有效，Wayland 下请点麦克风按钮。

## 参与开发

欢迎提 issue 和 PR。提交前请运行：

```sh
(cd app && pnpm build)          # 类型检查和语言包检查
(cd app && pnpm test)           # 排版测试在 WebKit 里跑，第一次先 pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # 改了服务端时，需要先 docker compose up -d
```

约定见 [AGENTS.md](AGENTS.md)：所有给用户看的文字都要有 14 种语言，桌面应用要同时支持三个系统。

## 许可证

[MIT](LICENSE)。Claude、Claude Code 是 Anthropic 的商标，Codex 是 OpenAI 的商标；Duolo 是独立的项目，和这两家公司没有隶属关系，和 Orca、T3 Code 也没有关系。
