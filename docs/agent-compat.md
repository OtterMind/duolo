# Agent 升级后还能用：版本适配的做法

目标：Claude Code、Codex 这些 Agent 升级后，Duolo 不用大改就能继续用；最坏的情况只改插件的声明
（`crates/duolo-agent/agents/<id>/agent.toml`，写法见 [agents.md](agents.md)），不改代码。

一句话：**不依赖 Agent 的画面长什么样，依赖它官方提供的接口；接口做不到的，提前避免，而不是事后去认。**

## 升级时会坏在哪里

都是真遇到过的：

| 会变的 | 例子 | 后果 |
|---|---|---|
| 画面上的字 | "esc to interrupt"、"1. Yes"、"enter to confirm" | 认错状态，在对话框上替用户按回车 |
| 新冒出来的对话框 | Codex 启动时的"有新版本"，默认选项是"现在升级" | 发消息时的回车把 Agent 升级了 |
| 信任文件夹的提示 | 每个新任务的目录都问一次 | 任务卡在启动上 |
| 参数 | 新版加的选项旧版不认（`unknown option`） | 启动失败 |
| 无界面运行时的工具 | Codex 新加的云端连接（部署网站、改设置……）不受只读沙箱管 | "只读审阅"不再只读 |
| 工作目录 | OpenCode 按 `PWD` 环境变量找项目，不看进程真正的工作目录 | 去看 Duolo 自己被启动时所在的目录（别的项目） |
| 会话记录 | 文件放在哪里、路径是不是解析过链接 | 读不到对话、恢复错会话 |

## 参考：Orca 是怎么做的

[Orca](https://github.com/stablyai/orca)（MIT 开源，看的是 2026-11 的 1.4.256 和当时的源码）支持几十种 Agent，做法：

1. **状态从结构化的渠道来，有先后**：
   - 钩子优先：Agent 官方的钩子（会话开始、提交需求、调用工具、请求授权、结束……）。
     钩子脚本只有几行，把 Agent 给的原始 JSON 用 curl 发到 Orca 的本地 HTTP 服务（带令牌），解析全在 Orca 里；
     Orca 没开时先存进文件，之后补发。钩子先检查 Orca 的环境变量，平时单独用 Agent 不受影响。
   - 其次是 OSC 7501（Program Status Protocol）：Agent 自己把状态写进终端输出。
   - 最后才看 Claude 窗口标题里的 `✳`。读画面只剩"现在能不能粘贴"，而且有超时。
2. **不认对话框，让它别出现**：启动前把"这个文件夹已信任"写进 Agent 的配置；关掉启动时的升级提示
   （Claude `DISABLE_AUTOUPDATER=1`，Codex `-c check_for_update_on_startup=false`）。
   它源码里的注释："在 Codex 的升级界面按回车会选'现在升级'，装完就退出。"
3. **每个能力记下从哪个版本开始有**：可选参数、钩子事件都标了最低版本，装的版本够新才用
   （旧版 Claude 遇到不认识的钩子事件会拒绝整个设置文件）。整体只设下限（Codex 0.136.0），读不出版本时照样用。
4. **从失败中学**：`unknown option '--x'` 退出时记住这个参数不支持；按"程序的真实路径 + 修改时间 + 工作目录"记，
   Agent 自己升级后自动重新判断。
5. **支持表写在文档里**：哪个 Agent 支持什么、用哪个真实版本验证过、哪天验证的。

它的代价是量很大：Claude 的钩子装在 Orca 自己的一套 Claude 配置目录里（把用户的设置同步进去），
Codex 的钩子写进用户的 `~/.codex/hooks.json`，而 Codex 的钩子要用户批准才生效，为此有一整个模块管批准记录。

## Duolo 的做法

和 Orca 同样的原则，做法尽量简单。

### 1. 状态：Agent 自己说的为准，画面兜底

| 来源 | 在哪里 | 说明 |
|---|---|---|
| OSC 7501 | `duolo-pty/src/status.rs` | 回答 Agent 的询问 `ESC ] 7501 ; ?`，之后它报告 idle / working / done / blocked / error。收到过报告就只看报告，只有一个例外（见下） |
| 钩子 | `duolo-core/src/hook.rs`、`duolo-agent/src/hooks.rs` | 请求授权时的工具和命令、准确的会话编号（见下面第 5 节） |
| 画面上的字 | 插件的 `[screen]` | 只在它不报告、或者还没开始报告时用（启动时的对话框期间两个 Agent 都还不报告） |

例外：报告 working，画面底部却停着确认框（有 `[screen].approval` 的字样，没有 `[screen].busy` 的转圈）超过 2 秒，算在等用户；
这时也不替用户发消息（`Session::state`、`Engine::accepts_message`）。Claude Code 2.1.311 的 auto 模式拿不准、弹框问用户时
就是这样：没报 blocked，也没触发 PermissionRequest 钩子，Duolo 以为它还在干活，手机上看不到选项，发过去的消息回车会选中"1. Yes"。

### 2. 对话框：不让它出现

- 信任文件夹：插件的 `[trust]`，启动前写进 Agent 自己的配置（`duolo-agent/src/trust.rs`）。
  Claude 按文件夹的真实路径记、子文件夹不继承，所以每个任务目录记一项；
  Codex 按主仓库记，在 worktree 里启动也认主仓库，记一次就够，不删（那是用户的项目）。
  用户自己说过"不信任"的不改；配置文件不在、读不懂时什么也不做（到时候照样会问）。
  关任务时，**目录已经删掉了**才删这个目录的那一项，不管是谁记的：目录没了，记录也就没用了
  （Gemini、Qwen 只删 `TRUST_FOLDER`：以这个目录为键的 `TRUST_PARENT` 管着上一级，`DO_NOT_TRUST` 是用户说的）。
  不记"哪一项是 Duolo 加的"：那要跟着升级、用户中途改设置、换账号一起变，每种情况都是新的边界。
  目录还在（直接在项目文件夹里运行的任务）就不动。换过账号的，只清最后用的那个账号的配置，别的账号里留下的是没用的旧记录，不影响什么。
- 升级提示：`always_args`、`env`（config.toml 的 `args` 换不掉它们，用户改了参数也不会把它丢掉）。
- 实在避免不了的对话框：`[screen]` 的 `approval`、`choosing` 写全，Duolo 在这时不发消息（`Engine::submit` 排队）。
- 发出去的回车被吞掉：有的 Agent 刚启动时会话还没准备好，输入框收下文字却不理回车（DeepSeek Harness 最多 24 秒）。
  插件写 `[keys].submit_retry` 的，Duolo 数它报告 working（OSC 7501）的次数：粘贴之后多了一次就算收下了；没有，就隔一会儿再按一次回车，
  还没开始报告时等它的第一份报告（`LiveState::submitting`，`live.rs` 的 `poll_submits`）。不报告状态的 Agent 不重按。
- 回车要晚一点按：和文字一起到的回车被当成换行的（CodeBuddy），插件写 `[keys].submit_delay_ms`，整段粘贴写进终端以后隔这么久按一次，只按一次。

**一条原则：能确认才自动做，确认不了就停下，把输入框交给用户。** 输入框是用户、Duolo、Agent 共用的，
Duolo 看不到里面现在是什么。以前从画面上猜（光标那一行是不是还是这段话、草稿清没清空），每条规则都有反例，修一条冒出两条。现在：
- 不从画面上判断"这段话发出去没有"，只看 Agent 报告的状态和固定的时间。
- 用户动了输入框（打字、粘贴、换行、删字），或者 Duolo 自己那条的回车确认不了（到时它在等用户、重按的时间用完），
  Duolo 就不再往这个输入框里送东西（`Held`），排队的消息等着，直到用户自己按回车提交或者 Ctrl+C 清空，或者进程换了（Ctrl+U 只删光标前的字，算动输入框）。
  回答 Agent 正在等的选择、终端回给程序的应答（光标位置、焦点、颜色、鼠标）、左右方向键、Home/End、翻页键不算动输入框；
  上下键（会调出以前的消息）、小键盘、Delete、Alt+Backspace 和认不出的按键都算。
- 自动按回车之前，画面下方出现插件 `[screen].choosing` 里的字（例如 Gemini 中途问怎么登录）也算在等用户。
  看的总是 Agent 现在的画面，用户在终端界面里往上翻时也是。
- Duolo 自己那条留给用户、或者回车还没按时，换写代码的 Agent、换运行方式，这条放到新进程的队首；回车按过的不重发。
- 代价：偶尔要用户自己按一次回车；不报告状态的 Agent 回车被吞时也是这样。

### 2.0 切到聊天模式

关掉终端、起聊天进程，不在后台先握手（那样要处理两个进程同时在、引擎锁、令牌、权限……又是一串边界）。
接着以前的对话启动聊天模式时（从终端切过来、Duolo 重启后），**只接原来那个会话**：接不上就停下并说明原因，
不新开会话、不重发需求，会话还是这个任务的，切回终端按编号接着聊。ACP、Codex、Claude Code 三种驱动都这样（`Spec::require_session`）：
Codex 回复里的会话编号要和要接的一致，Claude Code 的接回参数要带 `{session}`。
- 聊天进程接上会话（或者第一次开好会话）以前，排队的消息和交接说明留在 Duolo 这边；没接上就还在，切回终端时交给终端。
  接上以后先发这些，再发新的；期间用户点了中断，这些也不发了。交接说明先存下"已发"再发，不会发两次。
  第一次开会话失败的，不算开过，重试时照新任务开；聊天报告会话编号时，编号和"开过"一起记下。
- 不知道会话编号、要接"这个目录里最近的一次"时，同一个文件夹（包括链接过去的）里还有别的任务、或者同一个任务里还有同种 Agent
  （审阅者）就不接，说明原因、留在终端里（已经关掉的任务不知道，不算）；
  Agent 还没说出编号就停了的，也是这样（等也等不到）。

### 2.1 Agent 的文件在哪里

会话记录、信任文件、上下文大小，都按 **Agent 启动时实际用的环境变量** 去找（`Engine::home_of`：终端或聊天模式、
用户在设置里给这种 Agent 配的、账号的，启动时存下一份），只认插件声明过的变量（`[transcript]` 的 `home_env`、`data_env`，
`[trust]` 的 `env`、`file_env`），路径按 Agent 自己的读法：`~` 是家目录，相对路径从任务目录算起。没声明的变量不去猜。
给这个 Agent 单独设了 `HOME`（Windows 上 `USERPROFILE`）时，它的家目录就是那里。

### 3. 版本

- `minimum_version`：更旧的在环境检查和选 Agent 的菜单里显示"版本太旧"，不能选；读不出版本时照样用。
- 版本号由环境检查问一次（`--version`），按程序的真实路径和修改时间记住（`duolo_core::process::probe`），
  启动 Agent 时只看记住的，不拿着锁去运行它。
- 钩子事件按版本装（见第 5 节）。
- 从失败中学：带了可有可无的选项（定会话编号的 `session_id_args`、追加说明的 `instructions_args`），却马上出错退出、
  报错的那一行说不认得这个选项的（`unknown`、`unexpected`、`unrecognized`……，只列出选项的用法说明不算），
  记住这种 Agent 这次运行里不再带它，重新开始（`Engine::retry_failed_resumes`）。

### 4. 只读审阅：只给允许的

- Claude：`--restricted`（不读用户和项目的设置、去掉运行代码的工具）+ `--strict-mcp-config` + 只给 Read、Grep、Glob。
- Codex：系统强制的只读沙箱；功能用白名单——先运行 `codex features list`，开着的、不在 `allow` 里的一律关掉
  （插件的 `[review.features]`，`duolo_core::process::FeatureGate`）。以后新加的功能默认关着。
  代价：Codex 改了运行命令要用的功能名时，审阅会读不了文件（坏得明显，不会悄悄变得不安全），把新名字补进 `allow` 就好。
- 审阅在独立的副本里（`git clone --shared`，没有远程），改动由 Duolo 写进 `DUOLO_REVIEW.md`，审阅者不用运行 git。

### 5. 钩子（简化版）

和 Orca 比，省掉了 HTTP 服务、令牌、curl、各系统的脚本、单独的配置目录和 Codex 的批准记录：

- **只装 Claude 的**。Codex 已经报告 OSC 7501，对话记录也读得到；它的钩子要用户批准，暂时不碰。
- **不改用户的配置**：每次启动生成一份设置文件 `~/.duolo/hooks/<任务>-<Agent>.settings.json`，用 `--settings` 交给它。
- **钩子命令就是 Duolo 自己的程序**：`"<Duolo 程序>" __hook`。它把标准输入里的事件写成
  `~/.duolo/hooks/<任务>-<Agent>/<纳秒>-<进程号>.json`（先写临时文件再改名），引擎读了就删。
  桌面应用和 `duolo` 命令行都认这个参数（`main` 的第一件事），Windows 上不用 shell 脚本。
- **只要两个事件**，每个写明最早的版本，读不出版本时不装：
  - `SessionStart`（1.0.62）：会话编号，清空对话（`/clear`）后的新会话也跟得上；比从会话记录里认的准。
  - `PermissionRequest`（2.0.45）：用什么工具、运行什么命令，记成 `Approval` 事件（手机上显示）。
- 还没做：在手机上直接批准或拒绝（要钩子等 Duolo 的回答，得有同步的通道）。现在回答还是往终端里按数字键。

### 6. 工作目录

Duolo 启动任何东西都同时设置工作目录和 `PWD`（`Prompted::in_dir`，终端会话在 `Session::spawn` 里）。
OpenCode 按 `PWD` 找项目：只改工作目录的话，它会去看 Duolo 被启动时所在的目录，审阅了别的项目。

### 7. 会话编号：定 > 钩子 > 认

1. 能定的由 Duolo 定（Claude `--session-id <uuid>`，插件的 `session_id_args`）。
2. 钩子说的（`SessionStart`）直接记下。
3. 都没有的从会话记录里认（`duolo-agent/src/transcript/`）：同一个目录里别的 Agent 已经认领的不算，
   换到别的文件要连续两次都看到它。
4. 会话不是文件的（存在数据库里，例如 OpenCode）：用它自己列出会话的命令（插件的 `[session_list]`），
   取这个目录里、这次启动之后建的最新一个（`duolo-agent/src/transcript/listing.rs`）。公开的命令比读它的数据库稳。
5. 都认不出来、插件又没有"恢复这个目录里最近一次"的参数时，不恢复，带着需求重新开始，免得接到别人的会话。

## 现在每种 Agent 用了什么

最后验证：2026-11-25，macOS。Claude Code 2.1.311、Codex 0.169.1、OpenCode 1.19.6、Grok 1.0.92 都跑过真实的对话；
pi 1.6.0 没登录模型服务，只验证了启动、参数、状态报告，对话记录的格式按它的文档 docs/session-format.md 写的，还没对过真的文件。

| | Claude Code | Codex | OpenCode | pi | Grok | Antigravity |
|---|---|---|---|---|---|---|
| 状态 | OSC 7501（2.1.295 起） | OSC 7501（0.163 起；空闲时不一定马上报） | 认画面（它不报告） | OSC 7501 | OSC 7501 | OSC 7501（启动时先问终端支不支持，1.5.16 实测） |
| 会话编号 | Duolo 定（`--session-id`）+ 钩子 | 从会话记录里认（`payload.id`） | 用它的命令列出会话认（`session list --format json`） | Duolo 定（`--session-id`） | Duolo 定（`--session-id`） | 从聊天协议里拿（ACP 的 `sessionId`）；终端里不知道编号 |
| 恢复会话 | `--resume <id>`，不知道编号时 `--continue` | `resume <id>`，不知道时 `resume --last` | 只按编号（`--session <id>`）：它的 `--continue` 会接到同一个仓库里别的任务的会话 | `--session-id <id>`，不知道时 `--continue` | `--resume <id>`，不知道时 `--continue` | `--conversation <id>`，不知道时 `--continue`（按工作目录分开） |
| 对话记录 | 读会话记录 | 读会话记录 | 没有（存在它的数据库里） | 读会话记录 | 读会话记录（`chat_history.jsonl`，每行没有时间，按读到的位置分新旧） | 没读（存在 `~/.gemini/antigravity-cli/conversations`，格式还没对过） |
| 信任文件夹 | `~/.claude.json`（或 `$CLAUDE_CONFIG_DIR/.claude.json`），每个任务目录 | `~/.codex/config.toml`（或 `$CODEX_HOME`），主仓库 | 不问 | 只有仓库里有 `.pi/` 的设置、扩展时问，认画面 | 不问 | `~/.gemini/antigravity-cli/settings.json` 的 `trustedWorkspaces`（或 `$GEMINI_HOME` 下），每个任务目录 |
| 升级提示 | `DISABLE_AUTOUPDATER=1` | `-c check_for_update_on_startup=false` | `OPENCODE_DISABLE_AUTOUPDATE=true` | `PI_SKIP_VERSION_CHECK=1` | 没见过启动时的升级提示 | `AGY_CLI_DISABLE_AUTO_UPDATE=1`（关掉后台自动更新） |
| 确认框 | 带编号，手机上能回答 | 带编号 | **不带编号**，按回车就是"允许一次"：认出来，不发消息；手机上回答不了 | 不要求确认 | 单选框写法 `3 (●) Yes, proceed`，编号不连续：按画面上的编号回答，手机上能答 | 还没实测（账号没通过资格检查），先靠它报告的 `blocked` 状态 |
| 只读审阅 | `--restricted`、`--strict-mcp-config`、只给读文件的工具 | 只读沙箱、关掉 MCP 和联网搜索、功能白名单 | 临时定义的 agent：工具先全关（`"*": false`），只开读文件、搜索的；写、运行命令、联网、项目外的目录一律拒绝 | `--tools read,grep,find,ls`，不连 MCP、不加载扩展和技能 | `--tools read_file,grep,list_dir`（只给这些）、`dontAsk`、关掉 MCP、子代理、联网搜索和记忆（实测写不了文件） | 不做后台审阅（`--print` 的使用条款没确认）；终端里当审阅者用 `--mode plan` |
| 钩子 | `SessionStart`、`PermissionRequest` | 不用 | 不用 | 不用 | 不用 | 不用（它的钩子写在全局的 `~/.gemini/config/hooks.json`） |
| 最低版本 | 不设（各功能有退路） | 0.136.0 | 不设 | 不设 | 1.0.92 | 1.5.16 |
| 聊天模式 | stream-json | app-server | ACP（`opencode acp`） | 没有 | ACP（`grok agent stdio`） | ACP（`agy acp`，握手和新建会话实测通过） |

Antigravity 1.5.16 要注意的（实测，2026-11-29）：
- 命令是 `agy`，装 Antigravity 桌面应用不会带上它；`gemini` 是另一个 Agent。
- 一台电脑只有一个登录（系统钥匙串），换 `GEMINI_HOME` 隔离不了账号，所以不做多账号。
- 账号没通过 Antigravity 的资格检查时，启动后显示 "Eligibility check failed" 和验证链接，不会开始干活。
- 聊天模式（`agy acp`）的登录和终端里的分开（Orca 的文档这样写），聊天里没登录时要另外登录。

OpenCode 1.19.6 要注意的（实测）：
- 按 `PWD` 找项目（见上面"工作目录"）。
- 一个工具都不给的 agent 会一直卡着不回答，所以起名用的 agent 留了一个读文件的工具。
- 模型不回答时 `opencode run` 不报错，一直等（遇到过它的某个免费模型暂时不回答）；审阅最长等 30 分钟，可以随时停。
- 同一个仓库的 worktree 算同一个项目，`--continue` 会跨任务，所以只按编号恢复。
- 无界面运行时，要问用户的权限没人回答就会一直等，所以审阅、起名用的 agent 把要问的都改成拒绝。

Grok 1.0.92 要注意的（实测）：
- Esc 打断不了，要 Ctrl+C（空闲时按一下什么也不做）；⌥↵ 和 Ctrl+J 都是换行。
- 默认的 auto-review 模式下，在工作目录里建文件、跑 `ls` 都不问；要联网之类才弹确认框。
- 第一次启动底部有"Help improve Grok [Opt out] [Opt in]"的提示，不挡输入，Duolo 不替用户选。
- 没有不留会话的参数：`grok -p`（审阅、起名）也会存会话，`summary.json` 里标着 `"session_kind": "headless"`，读对话时跳过。
- 确认框上按选项的数字键直接选中并执行，不用再按回车。

### 2026-12 新接的

最后验证：2026-12-06，macOS。参照 Orca 的接入（它的 `docs/site/content/docs/agents/*.mdx` 和源码），按用户多少的顺序接，
支持 ACP 的都接了聊天模式。除 Copilot 用 GitHub 账号外，都用 DeepSeek 的 API Key 跑过真实的对话
（`crates/duolo-chat/tests/` 里有录下来的 ACP 对话，`real_<id>` 测试可以用本机的 CLI 重跑）。

| | DeepSeek Harness | Hermes | Qwen Code | Kilo Code | goose | GitHub Copilot |
|---|---|---|---|---|---|---|
| 验证的版本 | dsh 0.2.2-rc.5、dsh-tui 0.20.2 | 0.23.6 | 0.29.5 | 7.8.40 | 1.62.0 | 1.0.121 |
| 终端里 | `dsh-tui --backend=dsh` | `hermes chat --tui`（全屏界面） | `qwen` | `kilo` | `goose session`（逐行的界面） | `copilot --no-auto-update` |
| 状态 | OSC 7501 | OSC 7501 | OSC 7501 | 认画面（它不报告） | OSC 7501 | OSC 7501 |
| 会话编号 | 从会话文件夹认（`~/.dsh/sessions/<目录>/<编号>/`） | Duolo 起名（`--continue <名字> --create-if-missing`） | Duolo 定（`--session-id`） | 用它的命令列出会话认（`session list --format json`） | 用它的命令列出会话认（`session list --format json`） | Duolo 定（`--session-id`） |
| 恢复会话 | `--resume <id>`，不知道时 `--continue` | 只按名字（`--resume`）：它的"最近一次"不分目录 | `--resume <id>`，不知道时 `--continue` | 只按编号（`--session <id>`） | 只按编号（`--resume --session-id`） | 只按编号（`--resume <id>`）：`--continue` 不分目录 |
| 对话记录 | 只认编号，不读内容 | 没读 | 读会话记录（`~/.qwen/projects/…/chats/<id>.jsonl`） | 没有（存在数据库里） | 没读 | 读事件记录（`~/.copilot/session-state/<id>/events.jsonl`，按第一条 `session.start` 事件里的 `context.cwd` 认目录） |
| 信任文件夹 | 不问 | 不问 | 不问 | 不问 | 不问 | `~/.copilot/config.json` 的 `trustedFolders`（或 `$COPILOT_HOME` 下），每个任务目录；文件开头的 `//` 注释原样留着 |
| 启动时的对话框 | 第一次启动的设置向导（登录、Key、语言）：认出来，不发消息 | 没有 | 没有 | 没有 | 第一次启动问要不要分享使用数据：认出来，不发消息 | 信任文件夹（已提前写好） |
| 确认框 | 带编号 | 带编号（双线框，`▸` 是光标） | 带编号 | 不带编号 | 不带编号，回车是"允许" | 带编号 |
| 权限怎么选 | 环境变量 `DSH_PERMISSION_MODE`（`[permissions.env]`） | `--yolo` | `--approval-mode` | `--auto` | 环境变量 `GOOSE_MODE` | `--allow-all` |
| 当审阅者（终端里） | `DSH_PERMISSION_MODE=read-only` | 不能（没有只读模式） | `--approval-mode plan` | `--agent plan` | `GOOSE_MODE=chat`（不给工具） | `--plan` |
| 后台审阅、起名 | 不做 | 不做 | 都做：plan 模式、只给读文件和搜索的工具（`--core-tools`）、不加载扩展和 MCP、不存会话 | 不做 | 不做 | 只做审阅：只给 `view,grep,glob`（`--available-tools`）、不连内置的 GitHub MCP；起名不做（每次都用掉账号的高级请求额度） |
| 最低版本 | 0.20.0 | 0.23.0 | 0.16.0 | 不设 | 不设 | 1.0.88 |
| 聊天模式 | ACP（`dsh-tui dsh --profile acp`），接回用 `session/resume`（不回放历史） | ACP（`hermes acp`） | ACP（`qwen --acp`） | ACP（`kilo acp`） | ACP（`goose acp`） | ACP（`copilot --acp`） |

要注意的（实测）：
- DeepSeek Harness 要 Node 24.9 以上；会话准备好之前回车会被吞（最多 24 秒），靠 `submit_retry` 再按。
- Hermes 在终端里用 Duolo 起的名字建会话（它的会话列表没有给程序读的格式，认不出编号），聊天模式只认编号，接不上：
  在终端里开始的对话不能切到聊天模式（`[chat].continues_terminal = false`，切换时说明原因，对话留在终端里），不会新开会话重发任务。
  goose 改为用它的会话列表认出真正的编号，终端、聊天模式都按编号接回。
  编号要启动几秒后才认得出来，在那之前不切到聊天模式（说明原因，对话留在终端里），免得新开会话重发任务；
  终端里永远认不出编号的（Antigravity）照旧由聊天模式接回这个目录里最近的一次（同一个非 Git 项目里同时开多个任务时可能接错，不处理）。
- Hermes 的确认框即使 `--yolo` 也会问（危险命令、改 AGENTS.md 这类说明文件）。
- goose 加载扩展要 20 秒左右，第一句话等它报告空闲后再粘贴（`prompt = "paste"`）。
- Copilot 的账号和 `gh` 共用；ACP 的问能不能做有"允许一次 / 总是允许 / 拒绝"三项。

后来接的四个（三个子任务并行接的，同样用真实画面和真实的 ACP 对话做测试）：

| | Gemini CLI | Kimi Code | CodeBuddy Code | Cline |
|---|---|---|---|---|
| 验证的版本 | 0.72.0 | 2.9.0 | 2.189.0 | 3.0.75（npm 上的 3.0.76 缺 macOS arm64 的程序） |
| 状态 | 认画面（它不报告） | OSC 7501 | 认画面（它不报告） | 认画面（它不报告） |
| 会话编号 | Duolo 定（`--session-id`） | 用它的命令列出会话认（`session list --json`）：它不接受别人定的编号 | Duolo 定（`--session-id`） | 用它的命令列出会话认（`history --json`，时间是 RFC 3339） |
| 恢复会话 | `--resume <id>` | `--session <id>`，不知道时 `--continue` | `--resume <id>`，不知道时 `--continue` | 只按编号（`--id`） |
| 信任文件夹 | `~/.gemini/trustedFolders.json`（或 `$GEMINI_CLI_HOME` 下）记一条 `TRUST_FOLDER`；设了 `GEMINI_CLI_TRUSTED_FOLDERS_PATH` 时写那个文件；已有规则管到这个目录（包括用户设的 `DO_NOT_TRUST`）时不加，终端、聊天都读它 | `~/.kimi-code/workspace-trust/` 下每个目录一条记录 | `~/.codebuddy/settings.json` 的 `trustedDirectories` | 不问 |
| 升级提示 | 没见过 | `KIMI_CODE_NO_AUTO_UPDATE=1` | `DISABLE_AUTOUPDATER=1` | 没见过 |
| 权限怎么选 | `--approval-mode` | `--yolo`（有风险的才问）、`--auto`（都不问） | `--permission-mode` | `--auto-approve`（它的终端界面默认什么都不问，"先问"要明说） |
| 当审阅者（终端里） | `--approval-mode plan` | `--plan` | `--permission-mode plan` | `--plan` |
| 聊天模式 | ACP（`gemini --acp`） | ACP（`kimi acp`） | ACP（`codebuddy --acp`） | ACP（`cline --acp`），只认 Cline 自己的账号登录，API Key 不行 |

要注意的（实测）：
- Gemini CLI 测试时没用 Google 账号：用一个本地的转发程序把 Gemini API 转到 DeepSeek。用户第一次要登录 Google 或设 `GEMINI_API_KEY`。
  启动时的编号提示（tips）不是问题：编号列表要有光标或单选标记的那一项才算在问用户（`prompt.rs`）。
- Kimi Code 的确认框用 `▶` 标出当前选项；第一句话等它准备好后粘贴（`-p` 是跑一次就退出）。
- CodeBuddy 和文字同一次写进去的回车会变成换行，靠 `submit_delay_ms` 晚一点按；它的选项用 `>` 标出，确认框靠 `choosing` 的字样认。
  没登录时启动停在登录页（设了 `CODEBUDDY_API_KEY` 的除外）。
- Cline 聊天模式里没登录 Cline 账号时，这一轮会被拒（JSON-RPC 错误），聊天界面回到空闲并显示它说的原因。

还没接的（要用户先登录，CLI 已经装在测试机上，ACP 握手都通了）：Cursor（`cursor-agent login`）、Droid（`droid` 里登录，
或 `FACTORY_API_KEY`）、Kiro（`kiro-cli login` 或 `KIRO_API_KEY`）、Auggie（`auggie auth login`）、Qoder（`qodercli login`）。
Devin CLI 3000.16.16 在测试机上启动后不输出任何东西（连 `--help` 也是），原因还没查清。

### 和 Orca 比

Orca 的 Agent 多（几十种），大多只是"在终端里启动"；Duolo 每接一种都要有真实的画面（空闲、确认框、忙）做成测试素材，
`conformance.rs` 检查每个插件认得出自己的画面、读得出自己的对话记录、产品名只出现在插件里。没装、没登录过的不内置。

## Agent 升级后怎么检查

1. `cargo test -p duolo-engine real_commands -- --ignored --nocapture`：用本机真实的 CLI 试一遍审阅和起名的参数。
2. 打开 Duolo 新建一个任务：不该停在任何对话框上，侧边栏的状态跟得上（运行中 / 等你确认 / 空闲）。
3. 审阅一次：结论里能看到具体的文件和行号（说明读到了改动）。Codex 的话，读不了文件多半是功能名变了，看 `codex features list`。
4. 关一个任务（目录删掉了）：`~/.claude.json` 里这个任务目录的那一项没了。
5. 有变化的话改插件的声明，更新上面这张表和日期。
