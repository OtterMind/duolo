<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>电脑上所有的编程 Agent，在一个地方指挥。</b><br>支持所有命令行 Agent 和所有 ACP Agent：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot……并排干活，用的是你已经在付费的订阅。<br>一个写，一个审；Duolo Bot 推着每个任务往前走。<br>原生 Rust，不是 Electron：体积不到同类 Electron 工具的七分之一，内存约三分之一，CPU 约一半。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="许可证：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=zh-CN">官网</a> · <a href="#安装">安装</a> · <a href="#为什么选-duolo">为什么选 Duolo</a> · <a href="#对比-orca-和-t3-code">对比 Orca 和 T3 Code</a> · <a href="docs/guide.zh-CN.md">使用指南</a></p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo：侧边栏是各个任务和状态，主区域是 Claude Code，下面是 Codex 对改动的审阅"></p>

Duolo 是一个并行运行编程 Agent 的桌面应用。每个任务有自己的 git 分支和 worktree，里面跑的是 Agent 原生的 CLI。写完由另一个模型审阅，这些事也可以全交给一个 Bot 去安排。一切都在你自己的电脑上、用你自己的账号运行。支持 macOS、Windows、Linux，还有 [iPhone](https://apps.apple.com/cn/app/duolo/id6839929556) 和 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 应用。

## 为什么选 Duolo

### 所有 Agent，都在一个地方

- **所有命令行 Agent、所有 ACP Agent，跑的都是它本身。** 内置 43 种：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp 等等。别的命令行 Agent 在「设置 → Agent」里填上命令就能加，或者写[一个文件](docs/agents.md)。支持 [Agent Client Protocol](https://agentclientprotocol.com) 的 Agent 也在那里加：填它的命令，或者在 ACP Registry 里点一下。每个都按它自己的样子运行，可以用它自己的终端，也可以切到同一个会话的聊天视图。
- **所有任务并排跑。** 每个任务有自己的分支和 worktree，Agent 之间互不干扰，也不碰你自己那份代码。最多同时看六个。
- **一行就知道谁在等你。** 状态由 Agent 自己报告，Duolo 不用去认屏幕上的字。每个任务一行，写着在跑、在等你、做完了还是出错了，`⌥↓` 跳到下一个要你处理的。Agent 启动时也不会卡在"信任这个文件夹吗""要更新吗"的提示上。
- **一个任务里换着用。** Claude 写，Codex 审，做到一半交给 Gemini 接手；也可以把任务分叉出去，让两个 Agent 同时试。换回来时，每个 Agent 都接着自己原来的对话。
- **在哪儿都能指挥。** 电脑前、手机上、动动嘴，或者用 `duolo` 命令行、通过 SSH 用终端界面，操作的都是同一批任务。

### 一个写，一个审

不用你自己一行行看 diff。任何 Agent 都能审阅另一个的改动，在一份包含没提交改动的临时副本里进行。发现的问题逐条编号，从 P0（合并后会出错）到 P2，一键交回给写代码的 Agent。写的一方逐条回应：改了，或者不改和理由。它说不改的，由你来定。下一轮核对修好没有、看上次以来的改动，已经定下来的不再重提。满意了，就在同一个窗口里合并或者提 PR。

### 一个 Bot 管所有任务

Duolo Bot 置顶在侧边栏最上面，是你开始干活的地方。告诉它要做什么，可以跨所有项目。它把活拆成任务（前后有依赖的放在同一个任务里），挑好 Agent 派出去，用一句话告诉你谁接了什么。之后它会跟进：给自己设提醒，任务停下来时去看一眼，只有需要你拍板时才来找你。大方案等你批准；合并、推送、提 PR、装插件永远先问你，这条规矩写在代码里，不靠 Bot 自觉。它把你的工作习惯记在一份你能改的 `memory.md` 里，手机上打开第一屏就是它。

### 轻到可以一直开着

Duolo 是 Rust 写的内核加 Tauri 外壳，用系统自带的 WebView；手机端是原生的 Swift 和 Kotlin。所以它的体积只是 Electron、React Native 做的同类工具的零头：安装包 Mac 上 33 MB、Windows 上 12 MB，iPhone 版 10.5 MB、Android 版 4.5 MB。开着 10 个 Claude Code 任务时，内存 160–370 MB，是同样的任务下 Orca 的三分之一到六分之一，CPU 约为它的一半。闲着的任务几乎不花资源：窗口收起来后，动画、定时刷新和画面更新都会停下；任务的改动只在可能有变化时才重新统计。CPU 和 GPU 留给 Agent。后台的检查（比如找出构建产物占磁盘的任务目录）用的是固定代码，不花 token。

### 还有

- **听得懂代码的语音输入。** 按 `⌥Space` 说话。识别时认得任务里的文件名和代码里的名字，拆开说的名字会拼回去（"use state" → `useState`）。手机上也一样。
- **额度用完不停工。** 可以登录多个 Claude 或 ChatGPT 账号，一个用完，任务换到下一个，接着原来的对话做。
- **什么都不会丢。** 关闭任务前先把没提交的改动提交到它的分支；合并时只要可能丢东西，就不碰你自己那份代码。
- **手机端端到端加密。** 看任务进度、回答 Agent、新建任务，还能打开电脑上开发服务器的网页。Duolo 服务器只转发它看不懂的消息。
- **定时任务。** 按时间表做事，也可以直接跟 Agent 说"每个工作日 9 点……"。
- **14 种语言**：应用、命令行、终端界面和手机端都支持。

全部功能、快捷键和设置见[使用指南](docs/guide.zh-CN.md)。

## 对比 Orca 和 T3 Code

[Orca](https://github.com/stablyai/orca) 和 [T3 Code](https://github.com/pingdotgg/t3code) 都是不错的开源工具，换过来成本很低。三者都跑 Agent 原生的 CLI、用你自己的订阅、在 git worktree 里干活，也都有手机端。Duolo 能直接用你在 Orca 里登录好的账号，试用期间两个都装着也没关系。Duolo 强在三点：体积只有它们的零头，内存约三分之一、CPU 约一半，Agent 之外的活也替你干得更多。

### 体积只有零头

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| 安装包，macOS | **33 MB** | 262 MB（8 倍） | 249 MB（7.5 倍） |
| 安装包，Windows | **12 MB** | 208 MB（17 倍） | 415 MB（34 倍） |
| 装好后在 Mac 上占用 | **75 MB** | 650 MB（9 倍） | 636 MB（8.5 倍） |
| iPhone 版 | **10.5 MB** | 37.6 MB（3.6 倍） | 126.7 MB（12 倍） |
| Android 版 | **4.5 MB** | 127 MB（28 倍） | 148 MB（33 倍） |
| 电脑端技术栈 | Rust 加系统 WebView | Electron | Electron |
| 手机端技术栈 | 原生 Swift 和 Kotlin | React Native | React Native |

差这么多的原因：Electron 应用要自带一份 Chromium 和 Node.js，窗口跑在它们里面；Duolo 的内核是 Rust，窗口用系统已经有的 WebView（macOS 和 Linux 上是 WebKit，Windows 上是 WebView2）。手机上，React Native 应用要带上 JavaScript 引擎、React Native 运行时和一堆原生模块，Android 上原生部分还要按四种 CPU 各放一份；Duolo 的手机端就是普通的 Swift 和 Kotlin。

### 跑起来更省内存和 CPU

和 Orca 在同一台 Mac 上、开同样的 Claude Code 任务对比（T3 Code 没有测）：

| | Duolo | Orca |
|---|---|---|
| 内存，10–16 个任务 | **160–370 MB** | 940–1,060 MB（3–6 倍） |
| CPU，任务都闲着，平均 | **1.3%** | 2.6%（2 倍） |
| CPU，三个 Agent 在干活 | **3.5%** | 9.9%（2.8 倍） |
| GPU，任务都闲着 | **0%** | 0–1% |
| 从打开到看见任务列表 | **1.0 秒** | 1.6 秒 |

没有变化时 Duolo 几乎不干活：Agent 有输出、任务状态变了才更新窗口，不按固定节拍刷新；任务的改动也只在可能有变化时才重新统计。

### 基本功能一样，还多出不少

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **基本功能** | | | |
| 跑 Agent 原生的 CLI，用你自己的订阅 | ✓ | ✓ | ✓ |
| 每个任务一个 git worktree，并行干活 | ✓ | ✓ | ✓ |
| 支持很多 Agent，也能加自己的 | ✓ 任何 CLI Agent 和任何 ACP Agent（内置 43 种） | ✓ 任何 CLI Agent | ✓ 任何 ACP Agent |
| 看 diff、合并、提 PR | ✓ | ✓ | ✓ |
| 手机端 | ✓ 原生 | ✓ | ✓ |
| **Duolo 做得更多的** | | | |
| 另一个模型审阅改动，意见一键交回 | ✓ 按轮次，直到收敛 | 你自己看 diff、按行评论 | 你自己看 diff |
| 一个 Bot 管所有项目的任务 | ✓ 会跟进，对外的事先问你 | 一个总控 Agent 把一件事分给几个干活的 | – |
| 语音输入认得任务里的代码名字 | ✓ 自动 | 听写，词表要自己维护 | – |
| 做到一半交给另一个 Agent，带着对话 | ✓ 在同一个文件夹里接力，或者分叉出去并排做 | – | ✓ 对话中途换模型 |
| 额度用完自动换下一个账号，接着原来的对话 | ✓ | 看用量、切换账号 | – |
| 同一个会话可以用终端看，也可以用聊天看 | ✓ | ✓ | – |
| 定时任务 | ✓ | ✓ | – |
| 终端界面和命令行 | ✓ | 命令行 | – |
| **它们做得更多的** | | | |
| 在远程机器上跑 Agent | – | SSH 主机、远程服务器、云虚拟机 | 局域网、Tailscale、T3 Connect |
| Slack、GitHub、Linear 里的机器人 | – | ✓ | – |
| 网页版 | – | – | ✓ |

安装包大小对应 Duolo 0.2.30（Apple 芯片和 Intel 共用一个 Mac 包）、Orca 1.4.309 和 T3 Code 0.1.16（Apple 芯片的 Mac 包）。装好后的占用是 Apple 芯片的 Mac 上的 Duolo 0.2.32、Orca 1.4.301 和 T3 Code 0.1.16。内存、CPU、GPU 和启动时间是在 Apple 芯片的 Mac 上用 [scripts/measure-resources.py](scripts/measure-resources.py) 量的：Duolo 0.2.34 对 Orca 1.4.301，各用一个空的数据目录重新启动，各开 10 个任务，每个任务里的 Claude Code 回过一条消息。每个数是 60 秒内应用自己的进程加上它起的 git 命令，不算 Agent，窗口分别在最前面、被挡住和收起时测。Duolo 没打开任务时内存 160 MB，打开一个任务的终端时 320–370 MB（16 个任务）；Orca 不管窗口里显示什么都在 940–1,060 MB。闲着时的 CPU 是 Duolo 十分钟、Orca 五分钟的平均：Duolo 大多数分钟 0.3–0.5%，重新统计改动的那一分钟约 4%；Orca 大多数分钟 1.3–2.2%，最高 6.7%。"干活"是三个 Agent 各跑一个每秒输出一行的命令，窗口都收起。启动时间取五次的中间值；这时启动的 Agent 还要等登录 shell 读好你的环境变量，和在终端里一样。手机端是 App Store 上的大小和 GitHub 上的通用 APK（从 Google Play 装只下载适合你手机的部分，React Native 的应用会小一些）。功能依据各项目 2026 年 12 月的 README 和官网，"–"表示我们在那里没找到。它们更新很快，最新情况以各自官网为准。

## 安装

**macOS 和 Linux**，在终端里运行：

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew**（macOS）：

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**，在 PowerShell 里运行：

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

脚本按你的系统挑安装包、做校验、装好应用，并把 `duolo` 命令加到 PATH。也可以从[最新发布](https://github.com/OtterMind/duolo/releases/latest)下载安装包（`.dmg`、`.exe`、`.msi`、`.AppImage`、`.deb`、`.rpm`）。Duolo 会自己更新。

**手机**：从 [App Store](https://apps.apple.com/cn/app/duolo/id6839929556) 或 [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) 安装（也可以用最新发布里的 `.apk`），然后扫电脑上 设置 → 手机 里的二维码。

还需要 git，以及至少一个 Agent CLI。Duolo 可以替你装好 Claude Code 和 Codex，并用你的 Claude 或 ChatGPT 账号登录。安装选项、各个安装包、服务器上只装命令行、从源码构建，见[使用指南](docs/guide.zh-CN.md#安装)。

## 快速上手

1. **添加项目**（`⌘O`）：打开文件夹、从 GitHub 克隆，或选一个 Duolo 在你电脑上找到的仓库。
2. **描述任务**（`⌘N`）：打字或说出你要做什么，按回车。Duolo 建好分支和 worktree，启动 Agent。也可以直接告诉 Duolo Bot，它替你把任务派出去。
3. **审阅**（`⌘⇧R`）：另一个 Agent 审阅改动，你把问题交回去。然后打开「改动」合并分支或提 PR。

命令行：

```sh
cd ~/code/shop
duolo                                     # 打开 Duolo，当前仓库自动加入项目
duolo new "订单导出 CSV，支持按日期筛选"   # 不打开界面直接建任务
duolo new --issue 123                     # 从 GitHub issue #123 建任务
duolo review 3 -r codex                   # 让 Codex 审阅 3 号任务
duolo handoff 3 --to gemini --fork        # Gemini 在新任务里试一版，3 号任务照旧
duolo pr 3                                # 推送 3 号任务的分支，提 PR
duolo tui                                 # 在终端里打开（适合 SSH 远程）
```

## 参与开发

欢迎提 issue 和 PR。代码怎么组织见 [docs/architecture.md](docs/architecture.md)。提交前请运行：

```sh
(cd app && pnpm build)          # 类型检查和语言包检查
(cd app && pnpm test)           # 排版测试在 WebKit 里跑，第一次先 pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # 改了服务端时，需要先 docker compose up -d
```

约定见 [AGENTS.md](AGENTS.md)：所有给用户看的文字都要有 14 种语言，桌面应用要同时支持三个系统。

## 许可证

[MIT](LICENSE)。Claude、Claude Code 是 Anthropic 的商标，Codex 是 OpenAI 的商标；Duolo 是独立的项目，和这两家公司没有隶属关系，和 Orca、T3 Code 也没有关系。
