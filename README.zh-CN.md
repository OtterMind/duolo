<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>电脑上所有的编程 Agent，在一个地方指挥。</b><br>支持所有命令行 Agent 和所有 ACP Agent：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot……并排干活，用的是你已经在付费的订阅。<br>一个写，一个审；Duolo Bot 推着每个任务往前走。<br>原生 Rust，不是 Electron：体积不到同类 Electron 工具的七分之一，内存约三分之一，CPU 约一半。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="许可证：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=zh-CN">官网</a> · <a href="#安装">安装</a> · <a href="#为什么选-duolo">为什么选 Duolo</a> · <a href="#对比-orca">对比 Orca</a> · <a href="docs/guide.zh-CN.md">使用指南</a> · <a href="#社区">社区</a></p>

<p align="center"><a href="README.md">English</a> · <b>简体中文</b> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Duolo 的完整窗口：四个任务并排，Claude Code 在写代码，Codex 等你同意执行命令，Gemini CLI 的改动在审阅，Claude Code 的审阅发现了两个问题"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="iPhone 上的 Duolo Bot：你说要做什么，它告诉你哪些在等你">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="iPhone 上的 Duolo：所有项目的任务，其中两个在等你">
</p>

Duolo 是一个并行运行编程 Agent 的桌面应用。每个任务有自己的 git 分支和 worktree，里面跑的是 Agent 原生的 CLI。写完由另一个模型审阅，这些事也可以全交给一个 Bot 去安排。一切都在你自己的电脑或服务器上、用你自己的账号运行。支持 macOS、Windows、Linux，还有 [iPhone](https://apps.apple.com/cn/app/duolo/id6839929556) 和 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 应用。

## 设计理念

- **用起来简单，背后不简单。** 三栏：任务、Agent、审阅和改动。没有新手引导，没有要点掉的弹窗。复杂的事藏在一个按钮后面：启动时的信任和升级提示提前处理掉，状态由 Agent 自己报告，合并不会丢你的改动，额度用完换下一个账号。
- **内核很小，其余都是插件。** 内核只管任务、Agent、终端和 git。数据库、社区、GitHub issue、通知、Token 统计、主题都是插件，和第三方插件走同一套接口，关掉谁，谁就整体消失。Agent 也只是一份声明，加一个新的不用改内核。
- **Agent 是一个团队。** 一个写，一个审，做到一半另一个接手；Duolo Bot 负责派活和跟进。
- **人在中间。** Agent 跑的是原生命令行，看得见、随时能接手。合并、推送、提 PR、写数据库、清理磁盘，都要你点头，这条写在代码里。

## 为什么选 Duolo

### 所有 Agent，都在一个地方

- **所有命令行 Agent、所有 ACP Agent，跑的都是它本身。** 内置 45 种：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp 等等。别的命令行 Agent 在「设置 → Agent」里填上命令就能加，或者写[一个文件](docs/agents.md)。支持 [Agent Client Protocol](https://agentclientprotocol.com) 的 Agent 也在那里加：填它的命令，或者在 ACP Registry 里点一下。每个都按它自己的样子运行，可以用它自己的终端，也可以切到同一个会话的聊天视图；模型按任务挑。
- **所有任务并排跑。** 每个任务有自己的分支和 worktree，Agent 之间互不干扰，也不碰你自己那份代码。最多同时看六个。
- **任务大小随活走。** 一个任务可以同时改几个仓库，都在同一个分支上，合并、提 PR 也一次覆盖全部。临时的小活用快速任务：不要项目也不要 git，它有自己的空文件夹，以后想留下来也能转成项目。
- **接着上次的做。** 在 Duolo 之外开的会话，不管是哪个已安装的 Agent、在哪个文件夹，都能导入进来，原地接着它自己的历史继续。
- **一行就知道谁在等你。** 状态由 Agent 自己报告，Duolo 不用去认屏幕上的字。每个任务一行，写着在跑、在等你、做完了还是出错了，`⌥↓` 跳到下一个要你处理的。Agent 启动时也不会卡在"信任这个文件夹吗""要更新吗"的提示上。
- **一个任务里换着用。** Claude 写，Codex 审，做到一半交给 Gemini 接手；也可以把任务分叉出去，让两个 Agent 同时试。换回来时，每个 Agent 都接着自己原来的对话。
- **在哪儿都能指挥。** 电脑前、手机上、浏览器里、动动嘴，或者用 `duolo` 命令行、通过 SSH 用终端界面，操作的都是同一批任务。

### 一个写，一个审

不用你自己一行行看 diff。任何 Agent 都能审阅另一个的改动，在一份包含没提交改动的临时副本里进行。发现的问题逐条编号，从 P0（合并后会出错）到 P2，一键交回给写代码的 Agent。写的一方逐条回应：改了，或者不改和理由。它说不改的，由你来定。下一轮核对修好没有、看上次以来的改动，已经定下来的不再重提。满意了，就在同一个窗口里合并或者提 PR。

### 一个 Bot 管所有任务

Duolo Bot 置顶在侧边栏最上面，是你开始干活的地方。告诉它要做什么，可以跨所有项目。它把活拆成任务（前后有依赖的放在同一个任务里），挑好 Agent 派出去，用一句话告诉你谁接了什么。之后它会跟进：给自己设提醒，任务停下来时去看一眼，只有需要你拍板时才来找你。大方案等你批准；合并、推送、提 PR、装插件永远先问你，这条规矩写在代码里，不靠 Bot 自觉。它跑在你挑的任意一个 Agent 上，把你的工作习惯记在一份你能改的 `memory.md` 里，手机上打开第一屏就是它。

### 放在自己的服务器上，用浏览器打开

Agent 不一定要跑在你的笔记本上。添加一台能用 SSH 登录的 Linux 服务器，它上面的项目、Agent 和终端就和本机的一起显示在桌面应用里，合上笔记本它们照样干活。也可以在服务器上运行 `duolo serve --web`（直接装，或者用 [Docker Compose](docker/compose.yml)），用任何浏览器打开 Duolo，手边的电脑什么都不用装：建任务、和 Agent 对话、审阅、合并、提 PR 都行。桌面应用和浏览器里看到的是同一批任务。它是你自己部署、只给你一个人用的；在你通过 SSH、Tailscale 或 HTTPS 开通访问之前，只有服务器本机能连上。

### 轻到可以一直开着

Duolo 是 Rust 写的内核加 Tauri 外壳，用系统自带的 WebView；手机端是原生的 Swift 和 Kotlin。所以它的体积只是 Electron、React Native 做的同类工具的零头：安装包 Mac 上 33 MB、Windows 上 12 MB，iPhone 版 10.5 MB、Android 版 4.5 MB。开着 10 个 Claude Code 任务时，内存 160–370 MB，是同样的任务下 Orca 的三分之一到六分之一，CPU 约为它的一半。闲着的任务几乎不花资源：窗口收起来后，动画、定时刷新和画面更新都会停下；任务的改动只在可能有变化时才重新统计。CPU 和 GPU 留给 Agent。后台的检查（比如找出构建产物占磁盘的任务目录）用的是固定代码，不花 token。

### 还有

- **GitHub 和 GitLab，从 issue 一路到合并。** 从 issue 或者还没合并的 PR / MR 开始一个任务，在任务旁边看检查结果和评论，把失败的检查和意见交给 Agent，好了就合并。自建的 GitLab 也支持。
- **做到一半也能改主意。** 聊天视图里，Agent 干活时你可以接着写，Claude Code 和 Codex 会马上读到。用这两个 Agent 时，还能回到之前的某条消息，文件也可以一起退回去。
- **听得懂代码的语音输入。** 按 `⌥Space` 说话。识别时认得任务里的文件名和代码里的名字，拆开说的名字会拼回去（"use state" → `useState`）。手机上也一样。
- **指给 Agent 看的，就是你想说的那个。** 在 Chat 里打 `@`，或在终端里按 `⌘⇧U`，就能附上文件、任务的改动、分支、数据表，或者查询结果里你选中的那几行。Agent 收到的就是你选的内容，当作数据而不是指令；你不发送，什么都不会发出去。
- **Agent 能查你的数据库。** 给项目添加数据库连接，支持 20 种（SQLite、PostgreSQL、MySQL、SQL Server、Oracle、Db2、ClickHouse、DuckDB、TiDB、达梦等），需要时可以经过 SSH 跳板机，再按任务决定权限：只读、每次写入都要你确认、或者可读可写。Agent 权限不够时会来问你；任务旁边能看到它跑过的每条查询，结果可以看表格也可以看图表。密码存在系统的凭据库里。
- **文件和笔记就在任务旁边。** 打开、编辑、搜索文件，有语法高亮，Markdown 和 HTML 能预览；还可以记笔记，直接交给 Agent。
- **插件。** 从插件目录里装，或者让 Duolo Bot 给你做一个。要运行代码的插件，你同意它能做什么之前一直是关着的。
- **额度用完不停工。** 可以登录多个 Claude 或 ChatGPT 账号，一个用完，任务换到下一个，接着原来的对话做。
- **token 花在哪儿一目了然。** 一个页面列出 Agent 最近一天、一周、最多 90 天用了多少 token，按 Agent 和模型分开，在 Duolo 之外跑的会话也算进去。
- **什么都不会丢。** 关闭任务前先把没提交的改动提交到它的分支；合并时只要可能丢东西，就不碰你自己那份代码。
- **手机端端到端加密。** 看任务进度、回答 Agent、新建任务、合并或提 PR，还能打开电脑上开发服务器的网页。任何 Agent 的终端都能在手机上照原样看到，也能直接往里打字。Duolo 服务器只转发它看不懂的消息。
- **定时任务。** 按时间表做事，也可以直接跟 Agent 说"每个工作日 9 点……"。
- **14 种语言**：应用、命令行、终端界面和手机端都支持。

全部功能、快捷键和设置见[使用指南](docs/guide.zh-CN.md)。

## 对比 Orca

**Orca 能做的都能做，安装包是它的八分之一，内存三分之一，CPU 一半，还自带审阅、接力和 Bot。**

两者都跑 Agent 原生的命令行、用你自己的订阅、每个任务一个 git worktree，都能看 diff、合并、提 PR，都有手机端、定时任务，以及同一个会话的终端和聊天视图。Duolo 能直接用你在 Orca 里登录好的账号，试用期间两个都装着也没关系。

### 体积和速度

| | Duolo | Orca |
|---|---|---|
| 技术栈 | Rust + 系统 WebView | Electron |
| 安装包，macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Mac 上装好后 | **75 MB** | 650 MB |
| 手机 App，iPhone / Android | **10.5 MB / 4.5 MB**，原生 Swift 和 Kotlin | 37.6 MB / 127 MB，React Native |
| 内存，10–16 个任务 | **160–370 MB** | 940–1,060 MB |
| CPU，任务空闲 / 三个 Agent 在干活 | **1.3% / 3.5%** | 2.6% / 9.9% |
| 从打开到看见任务 | **1.0 秒** | 1.6 秒 |

Electron 应用自带一份 Chromium 和 Node.js；Duolo 的窗口用的是系统现成的 WebView。而且没有变化就不干活：Agent 有输出、任务状态变了才更新窗口，窗口收起来就全部停下。

### 不一样的地方

| | Duolo | Orca |
|---|---|---|
| 另一个模型审阅，问题一键交回 | ✓ 按轮次核对，直到收敛 | 自己看 diff |
| 做到一半换 Agent，带着对话接力 | ✓ | – |
| 额度用完换下一个账号，接着原来的对话 | ✓ 自动 | 手动切换 |
| 一个 Bot 跨项目派活 | ✓ 会跟进，出电脑的事先问你 | 总控 Agent 把活分给几个 worker |
| Agent 查数据库，按任务授权 | ✓ | – |
| 每日巡检占磁盘的任务目录 | ✓ 不花 token | – |
| 认得代码名字的语音输入 | ✓ 自动 | 听写，词表要自己维护 |
| 通过 SSH 用的终端界面 | ✓ | – |
| 在远程机器上跑 Agent | ✓ SSH 服务器 | ✓ SSH 主机、远程服务器、云虚拟机 |
| 在浏览器里用，跑在自己的服务器上 | ✓ 直接装或用 Docker Compose | ✓ `orca serve` |
| Slack、GitHub、Linear 里的机器人 | – | ✓ |

在 Apple 芯片 Mac 上用 [scripts/measure-resources.py](scripts/measure-resources.py) 测量：Duolo 0.2.34 对 Orca 1.4.301，各开 10 个 Claude Code 任务，统计应用自身的进程和它启动的 git，不含 Agent。安装包是 Duolo 0.2.30 和 Orca 1.4.309；手机是 App Store 显示的大小和通用 APK。Orca 的功能依据它 2026 年 12 月的 README 和官网，"–"表示我们在那里没有找到。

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

**手机**：扫电脑上 设置 → 手机 里的下载二维码，或者从 [App Store](https://apps.apple.com/cn/app/duolo/id6839929556)、[Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) 安装（也可以用最新发布里的 `.apk`）。然后扫同一处的配对二维码完成配对。

**装在 Linux 服务器上，用浏览器打开：**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # 一直运行，直到你停掉它
duolo web link      # 另开一个终端：打印让浏览器登录的链接
```

它在服务器的 `127.0.0.1:7420` 上监听。怎么从别处访问、怎么用 systemd 和 Docker，见[使用指南](docs/guide.zh-CN.md#在浏览器里用-duolo)。

还需要 git，以及至少一个 Agent CLI。Duolo 可以替你装好 Claude Code 和 Codex，并用你的 Claude 或 ChatGPT 账号登录。安装选项、各个安装包、服务器上只装命令行、从源码构建，见[使用指南](docs/guide.zh-CN.md#安装)。

## 快速上手

1. **添加项目**（`⌘O`）：打开文件夹、从 GitHub 或 GitLab 克隆一个或几个仓库，或选一个 Duolo 在你电脑上找到的仓库。不想建项目的临时活，按 `⌘⌥N` 开快速任务。
2. **描述任务**（`⌘N`）：打字或说出你要做什么，按回车。Duolo 建好分支和 worktree，启动 Agent。也可以直接告诉 Duolo Bot，它替你把任务派出去。
3. **审阅**（`⌘⇧R`）：另一个 Agent 审阅改动，你把问题交回去。然后打开「改动」合并分支或提 PR。

命令行：

```sh
cd ~/code/shop
duolo                                              # 打开 Duolo，当前仓库自动加入项目
duolo new "订单导出 CSV，支持按日期筛选"           # 不打开界面直接建任务
duolo new --issue 123                              # 从 GitHub 或 GitLab issue #123 建任务
duolo new --repo api --repo web "把 userId 改名"   # 一个任务同时改两个仓库
duolo new --no-project "把这些 CSV 转成 JSON"      # 快速任务，不要项目也不要 git
duolo review 3 -r codex                            # 让 Codex 审阅 3 号任务
duolo handoff 3 --to gemini --fork                 # Gemini 在新任务里试一版，3 号任务照旧
duolo pr 3                                         # 推送 3 号任务的分支，提 PR
duolo tui                                          # 在终端里打开（适合 SSH 远程）
duolo serve --web                                  # 在浏览器里用 Duolo，跑在自己的服务器上
```

## 社区

- **就在 Duolo 里。** 点侧边栏顶部的人像按钮，社区就在任务旁边打开。有 bug、有需求、有问题直接在里面提，修好了也在里面回复你，不用切出去。
- **Duolo 共建群（微信）。** 想第一时间试新版本、一起定接下来做什么，欢迎用微信扫码进群。群二维码 7 天有效，过期了在 Duolo 的社区里一样能找到我们。
- **GitHub。** [issue](https://github.com/OtterMind/duolo/issues) 我们也都会看。

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Duolo 共建群微信二维码"></p>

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

[MIT](LICENSE)。Claude、Claude Code 是 Anthropic 的商标，Codex 是 OpenAI 的商标；Duolo 是独立的项目，和这两家公司没有隶属关系，和 Orca 也没有关系。
