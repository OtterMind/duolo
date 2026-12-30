# 架构

## Crate 划分

| Crate | 职责 | 依赖 |
|---|---|---|
| `duolo-core` | 领域模型（项目、任务、Agent）、配置、`state.json` 持久化、文本工具 | 无 UI、无进程 |
| `duolo-agent` | Agent 插件：每种 Agent 怎么启动、恢复、审阅，画面怎么认，会话记录怎么读（见 [agents.md](agents.md)） | core |
| `duolo-plugin-api` | 插件的公开接口：清单 `duolo-plugin.toml` 和检查、能力、协议消息、颜色变量表、工具栏按钮的 `when` 条件（见 [plugin-p0.md](plugin-p0.md)） | core |
| `duolo-plugin-host` | 插件宿主：发现和校验插件、`plugins.json`（开关、同意过的能力）、运行插件程序（JSON-RPC；第三方 JS 插件共用一个 Node 运行器进程，其他的各自一个进程）、能力检查、事件队列、存储、日志、崩溃重启。不依赖引擎，桌面应用通过 `Desk` trait 提供数据和命令 | core、agent、plugin-api |
| `duolo-git` | git 命令行封装：仓库定位、worktree、改动统计 | git |
| `duolo-chat` | 聊天模式：不开终端，通过 Agent 的结构化协议（ACP、Claude 的 stream-json、Codex 的 app-server）对话，交出对话、问题和正在写的话 | core |
| `duolo-pty` | 在 PTY 里运行 Agent CLI，VT 解析维护屏幕，按输出节奏和屏幕内容识别状态（规则由插件给） | portable-pty、vt100 |
| `duolo-voice` | 语音：录麦克风发给 Duolo 服务器识别（要的话顺便整理）、生成热词和对话提示 | core |
| `duolo-engine` | 调度：任务生命周期、worktree、Agent 启动与恢复、会话管理 | core、agent、chat、git、pty、automations（定时任务的时间表计算） |
| `duolo-host` | 主机不需要窗口的部分：持有引擎、手机连接、插件宿主和工具网关，生成快照（`view.rs`）并运行方案、定时任务、巡检和额度循环；主机命令（`commands.rs`）、命令的错误、从登录 shell 读环境变量（`shell_env.rs`）。本机由桌面进程直接调用，WSL、SSH 等远程主机在 `duolo serve` 里运行同一份命令（见 [design/wsl-host.md](design/wsl-host.md)、[design/ssh-host.md](design/ssh-host.md)） | core、engine、git、link、plugin-host、pty、ssh |
| `duolo-ssh` | 在 SSH 主机上跑一条命令：内置客户端（`russh`）和系统的 `ssh` 两套，按用户的 ssh 配置选；`known_hosts`、登录时要问用户的事 | core、russh、tokio |
| `duolo-app` | 桌面应用后端（Tauri）：装配宿主，提供界面命令、窗口、菜单和系统通知；连接远程主机（`hosts.rs`） | host、engine、voice、tauri |
| `app/` | 桌面应用界面（React + xterm.js）：侧边栏、首页、任务页、语音 | 只通过 Tauri 命令访问后端 |
| `duolo-tui` | 终端界面（`duolo tui`，适合 SSH）：自己做 VT 合成 | engine、voice、ratatui |
| `duolo-cli` | `duolo` 命令行入口，默认打开桌面应用 | 以上全部 |
| `duolo-console` | Windows 上的 `duolo.exe`：把输入输出交给 `Duolo.exe __cli`（窗口程序经 cmd.exe 拿不到） | 无 |

依赖只能自上而下：`core` 不依赖任何人，`engine` 不依赖 UI。

## 数据安全

- **只有一条改状态的路**：`Engine::update`。它独占 `state.json.lock`，在锁里重新读一遍 `state.json`，改完保存再放开，
  所以桌面应用、终端界面和 `duolo new` 同时运行也不会互相覆盖。闭包里只改状态，不做 git 操作，也不嵌套调用。
  界面定期调用 `Engine::sync` 读进别的进程的修改；别处关掉的任务，这里的 Agent 一并结束。
- **写文件**：先写临时文件、落盘，再改名。`state.json` 每次另存一份 `.bak`；损坏时把坏文件改名成
  `state.json.damaged-<时间>` 留着，用备份恢复。`config.toml` 写错时用默认配置，文件不动。
  这些情况放在 `Engine::take_notices` 里，桌面应用弹窗、命令行写 stderr、终端界面显示在底部。
- **编辑用户的文件**（「文件」标签和笔记，`duolo_engine::edit_file`）：读的时候记下内容的哈希，保存前再读一遍比对，不一样就回 `fileChanged`，
  由用户选对比、重新读取还是覆盖。编码、BOM、换行符原样写回；写不回原样的只能看。`store::replace_document` 用临时文件改名并保留权限，
  硬链接等不能换文件的才原地写。没保存的内容存在界面的 localStorage（`app/src/lib/unsaved.ts`），重启不丢；删除一律进系统的废纸篓。
- **关闭任务**：停 Agent → `duolo_git::save_worktree` 把没提交的改动提交到当前分支（不在任何分支上时新建 `duolo/<编号>-saved`）→
  worktree 改名成同一层的 `.closing-*` → 再保存一次刚好写进来的 → 删登记 → 后台删文件。任何一步失败，任务和目录都留着：
  里面有嵌套仓库，或者子模块有改动、没推送的提交、暂存（git 存不下它们的内容）时报 `nestedRepo`；文件一直在变时报 `stillChanging`。
  `assume-unchanged` / `skip-worktree` 藏起来的改动、rebase 自动暂存的改动也会保存。被 git 忽略的文件会删除，确认框里说明了。
  目录已经不是 worktree（主仓库没了）时不删，告诉用户留在哪里。
- **git 是可选的**：项目里没有 git 仓库、或者仓库还没有提交时，任务直接在那个文件夹里运行（`Task.in_place`）：
  不建分支和 worktree，关闭时什么都不动，信任记录也留着；看改动、审阅、合并、提 PR、分出新任务回 `needsGit`。
  同一个文件夹里的几个任务会改同一批文件。
- **新建任务可以不建 worktree**（设置 → 通用，`settings.json` 的 `worktree_for_new_tasks`，没设置过时开着）：关掉后，有提交的仓库里的新任务也按上面的 `in_place` 走——
  直接在仓库当前分支的工作目录里运行，不建分支和 worktree，不跑项目的初始化命令（`NewTask::skip_setup`）；只影响之后新建的任务。
  这时用户填的分支名、基准分支和另外几个仓库都不生效，`ops::create_task` 也不去取远端基准分支。
- **合并进基准分支**（`duolo_git::merge_into_base`，任务页的"改动"面板和 `duolo merge`）：基准分支检出在用户自己的工作目录里，
  先查一遍再动：那里有未提交的改动（包括 `assume-unchanged` 藏起来的）、正在合并或 rebase、合并要新建的文件已经在那里
  （没加进 git 的或被忽略的，git 会直接盖掉被忽略的）、`git merge-tree` 试合并有冲突，任何一项都什么不改、报错说明。
  不能快进时先问用户要不要建合并提交。基准分支没检出在任何地方时不碰工作目录，在 git 里算好再 `update-ref`（带原来的值）。
  看改动（`duolo_git::changed_files` / `file_diff`）用临时暂存区写出 worktree 现在的 tree 对象来比，不动暂存区。

## 不卡住、不留尾巴

- **引擎的锁只在改状态时拿**：界面的按键、快照循环的每一轮都要这把锁。建 worktree、关任务这类要几秒的事放在
  `duolo_engine::ops`，分成"准备（拿锁）→ 干活（不拿锁）→ 登记（拿锁）"；改动统计在后台线程算（`diffs.rs`），
  调用方只取最近一次的结果。写终端由 `duolo-pty` 的写线程做，Agent 不读输入也不会卡住调用方。
- **主线程从不等引擎的锁**：界面命令都排到 `duolo-app/src/in_order.rs` 的线程上（终端输入一条、每台远程主机一条、其他命令一条），
  所以就算有人拿着锁不放，最多是命令回得慢，窗口照样能动、能退出。`held::watch_window_thread` 盯着主线程，等了就记日志。
- **结束进程就结束整棵树**：`duolo_core::proctree`。npm 装的 `codex` 外面包着一层 node，Claude Code 给每条命令开新的会话，
  只结束主进程会留下真正干活的。macOS / Linux 按父进程、会话、进程组一起找；Windows 用作业对象，有窗口的程序
  （Agent 打开的编辑器、浏览器）不动。后台命令用 `process::spawn_tree` 或 `process::Prompted` 启动；终端里的用 `Session::stop`。
- **读线程不能死**：`duolo-pty` 的读线程一停，就没人读 Agent 的输出，Agent 写满缓冲区后一直卡住。
  VT 解析器 panic 时换一个同样大小的空白解析器接着读（`process_or_reset`），画面等 Agent 下次重绘时回来。
- **带提示词的命令**用 `process::Prompted`：提示词一般是最后一个参数；Windows 的 `.cmd` 不能带换行，改从标准输入给。
- **替用户发消息**用 `Engine::submit`，不直接粘贴加回车：Agent 停在对话框上（信任目录、是否升级、是否允许）时，
  回车会变成替用户选。这时先排队，等画出输入框（打开括号粘贴）、没有在等用户选什么之后才发。
- **改动从哪里算**：`duolo_git::fork_point`，任务从基准分支分出来（或最近一次合并它）的提交；评审被 squash 或 rebase 合并后，从它合并时的最后一个提交算起（记在这个 worktree 自己的引用 `refs/worktree/duolo/merged/<基准分支>` 里）；统计和审阅都相对它，包括新文件。
  只看基准分支和它的远程分支（本地的可能是旧的），不看仓库的默认分支：改动就是合并进基准分支时会带进去的东西，
  和合并、审阅看到的一致。想只看提 PR 到 main 时的改动，就在改动面板里把基准换成 main（`ops::set_base`）。
  任务列表上的统计（`diff_stat`）和改动列表（`changed_files`）是同一个算法：都比到 worktree 现在的样子（`snapshot_tree`），
  认得出改名，两处的数一样。
- **退出**：`request_quit` 请界面处理，3 秒没有回应（界面崩溃、卡死）就用系统弹窗问。
- **环境变量**：macOS / Linux 从登录 shell 读（`shell_env.rs`），PATH 用 shell 的，其他的只补没有的。桌面应用不等它就开窗口
  （参考 Orca、T3 Code）：先用上次缓存的（`shell-env.json`，只存找程序和语言用的变量，不存密钥、代理），在后台读 shell，
  读到的交给之后启动的进程（`duolo_core::process::set_shell_env`，不改本进程的环境变量）；启动 Agent、终端的命令先等第一次读完，
  最多 5 秒（`await_shell_env`，不拿着引擎的锁）。第一次没读到就马上再读一次（最多 30 秒），重启后自动恢复的 Agent
  会等到这一次有结果（`await_shell_env_to_resume`），免得缺了代理、密钥。没有缓存（第一次启动）也一样，只是先用启动时的环境和常见安装位置。
  读 shell 时带 `DUOLO_SHELL_ENV_PROBE=1`，shell 配置可以据此跳过提示符这类慢的东西。`duolo serve` 仍然先读完再开始。

## 数据流

桌面应用：

```
xterm.js 按键 ─▶ invoke("write") ─▶ Engine::write ─▶ PTY ─▶ claude / codex
                                                        │
xterm.js 画面 ◀─ Channel（原始字节）◀─ Session::attach ◀─┤ 读线程
侧边栏 ◀─ "snapshot" 事件 ◀─ 有变化时生成快照，变化才推送 ◀─ vt100 解析器（状态识别）
```

- Agent 的原始输出原样交给 xterm.js 渲染；`attach` 先重放已有输出再实时推送，两者在同一把锁内完成，不丢不重。
- 每个 Agent 在界面里有一个常驻的 xterm 实例，切换任务只是挂到另一个位置，历史和光标都保留。
- 每次启动进程都有新的会话编号（`AgentView.session`），界面看到编号变化就重新订阅。
- 关闭窗口只隐藏，Agent 继续运行。退出时（`⌘Q`、Windows / Linux 上关窗口）可以选在后台继续运行：窗口和 Dock 图标收起，
  菜单栏 / 托盘里留一个图标（`duolo-app/src/background.rs`），进程、Agent、手机连接都照常。
  也可以真的退出而让终端里的 Agent 接着跑：终端由一个单独的保管进程拿着，更新和崩溃也不打断，再次打开时接回。
  选"停止 Agent 并退出"才结束所有进程。见 [design/background-service.md](design/background-service.md)、
  [design/agents-outlive-app.md](design/agents-outlive-app.md)。
- **网页**：HTML 预览由 `duolo-app/src/pages.rs` 在 `127.0.0.1` 上提供，每个文件夹一个端口（来源互相独立），路径以猜不到的令牌
  开头；放在沙箱 iframe 里运行脚本。`duolo-preview://` 在 Tauri 眼里是应用自己的来源，能调用后端命令，**绝不能在它上面运行脚本**。
  「浏览器」标签（`BrowserPane.tsx`）也是 iframe。Windows 的 WebView2 会把调用后端的钥匙注入每个子框架，所以那里的页面没有自己的
  来源（`pageSandbox`），也不提供「浏览器」标签。
- 从 Dock 启动的应用拿不到 shell 的 PATH，从登录 shell 读取，不挡着开窗口（`shell_env.rs`，见上面"环境变量"）。

终端界面：

```
键盘 ─▶ input::handle ─▶ App 操作 ─▶ Engine ─▶ Session.write ─▶ PTY ─▶ claude / codex
                                                                     │
画面 ◀─ ui::render ◀─ Session.with_screen ◀─ vt100::Parser ◀─ 读线程 ◀┘
                                                   └─ OutputHook ─▶ 标记需要重绘
```

- 每个 Agent 一个 `Session`：后台读线程把输出喂给 VT 解析器，并记录最近输出时间。
- 界面按需重绘：有新输出、有按键，或者每 250ms 刷新一次转圈图标和用时。
- 语音的转写和整理在后台线程执行，结果通过 channel 回到界面线程。

## 状态识别

`duolo-pty::detect::classify` 按以下顺序判断：

1. 进程已退出 → 已结束；
2. 屏幕底部出现插件声明的确认文字（`[screen] approval`）→ 等你确认；
3. 出现插件声明的忙碌文字（`[screen] busy`），或最近 1.5 秒有输出 → 运行中；
4. 否则 → 等待输入。

## 扩展点

- **守护进程 `duolod`**：把 `Engine` 搬进常驻进程，桌面应用和 TUI 通过 Unix socket 调用同样的方法；`duolo-pty` 无需改动。
  拆分后退出应用，手机端也能连接、定时任务照常（Agent 不断已由保管进程做到，见上）。`duolo-host/src/view.rs` 的快照格式就是以后的协议基础。
- **网页端**：用浏览器连自己的 Linux 服务器，复用 `duolo serve` 和 `app/` 的界面，见 [design/web-client.md](design/web-client.md)。
- **手机端**：iOS 和 Android 各用原生语言写，在 `mobile/`，见 [mobile.md](mobile.md)。
- **对话和工具调用**：`duolo-agent` 的 `Watch` 在后台线程跟着 Agent 自己写的会话记录，引擎只取结果；
  画面识别保留为兜底。以后可以再加 Claude hooks 这样的结构化来源。
- **新的 Agent CLI**：写一个插件，见 [agents.md](agents.md)。
- **语音识别**：换识别服务只改服务器（`server/src/voice.ts`）；整理成指令也在服务器上（`server/src/organize.ts`，OpenAI 兼容的模型接口）。
- **多端协议**：`duolo-core` 的模型类型只增不改，作为以后守护进程与客户端协议的基础。

## 多语言

所有文案只有一份，在仓库根目录的 `locales/*.json`：桌面界面用 `t()`，菜单、命令行和终端界面用 `duolo_core::{t, tf}`，后端错误以 `UserError` 错误码交给界面翻译。详见 [i18n.md](i18n.md)。

## 后台审阅和内置语音

- 审阅：`duolo-engine/src/review.rs` 先用 `duolo_git::snapshot` 把任务现在的样子（包括没提交的改动和新文件）
  检出到临时副本 `~/.duolo/review/<开始时间>-<任务>-<序号>`：一个 `git clone --shared`（对象借用原仓库，
  分支、配置是自己的，去掉了远程，不跑钩子），再把从分出来的提交开始的改动写进副本里的 `DUOLO_REVIEW.md`
  （`duolo_git::changes_report`），审阅者不用自己运行 git。然后在副本里运行审阅 Agent 的命令（插件的 `[review]`；
  没有的用看不见的终端，`duolo-engine/src/reviewer.rs`，见 agents.md 的「审阅」），
  结束后删掉副本；没删掉的下次启动时清理。
  有 `[review]` 的，只读靠审阅命令本身（只给读文件的工具或系统沙箱，关掉 MCP 和云端连接，见 agents.md），副本再兜一层：
  在里面改文件、删分支都碰不到原仓库；审阅期间写代码的 Agent 继续改也不影响。
  结论里的副本路径换回任务的 worktree，保存在 `Task.review`，界面一键交给写代码的 Agent。
  10 万个文件的仓库，检出副本要 8 秒左右（审阅本身要一两分钟）。
- 审阅怎么收敛（设计见 [design/review-convergence.md](design/review-convergence.md)）：结论是 `[PASS]` / `[ISSUES n]` / `[REWORK]`，
  问题分 P0 / P1 / P2，默认只交回没交过的 P0（`Engine::findings_to_send`，交过的记 `Finding.sent_at`），可以交给别的 Agent
  接手修（`ops::send_findings` 的 `fixer` 走 `switch_writer`）。每轮记下快照提交（`Review.commit`）；复审在 `DUOLO_REVIEW.md`
  前面加上次以来的改动（`duolo_git::changes_since_report`，快照被回收了就审整个改动），提示词带上之前每轮定了不改的问题，
  不许再提，除非作为新的 P0 并引用原来那条。
- 换 Agent：`duolo-engine/src/switch.rs`。换写代码的：原来的记进 `Task.retired`（事件里的编号还对得上），
  连同离开时的事件编号和代码快照（`AgentSpec.left`，`duolo_git::snapshot_commit`，不拿着引擎的锁做）；
  新的 `AgentSpec` 用新编号、带着交接说明（`AgentSpec.prompt`，内容见 agents.md「交接说明」）。
  一天之内换回原来的那种 Agent 时接回它原来的会话，恢复后先发 `AgentSpec.resume_note`（这期间的对话、对照快照看改动）；
  接不回来就带着交接说明重新开始。换审阅的只改 `Task.reviewer`。
- 换人只改状态，谁跑着 Agent 谁负责执行：`Engine::adopt`（每次读到新状态都会走）发现这个进程里跑着的 Agent
  已经不在任务里了，就停掉它，没发出去的消息交给接手的。所以命令行（`duolo switch`）、手机都能换；
  接手的由打开任务的界面启动（手机发来的命令直接启动）。
- Agent 升级后还能用的整体做法见 [agent-compat.md](agent-compat.md)。
- 钩子：`--settings` 交给 Agent 一份设置文件，钩子命令是 Duolo 自己的程序（`__hook`，`duolo-core/src/hook.rs`），
  事件写成 `~/.duolo/hooks/<任务>-<Agent>/` 里的文件，引擎（`live.rs` 的 `poll_hooks`）读了就删。
- Agent 的状态：先看它自己报告的（OSC 7501，`duolo-pty/src/status.rs` 回答询问、读报告），
  没报告过的（不支持，或者还停在启动时的对话框上）再看画面上的字（插件的 `[screen]`）。
  启动前替用户信任任务的目录（插件的 `[trust]`，`duolo-agent/src/trust.rs`）、关掉升级提示（`always_args`、`env`），
  启动时的对话框基本不会出现。测试里 Agent 的家目录换成临时目录（`DUOLO_AGENT_HOME`），不会改到真的配置文件。
- 会话编号：存在 `AgentSpec.session`，恢复时用插件的 `resume_session_args`。插件有 `session_id_args` 的（Claude Code），
  新开会话时由 Duolo 定好编号；没有的（Codex）从会话记录里认，同一个目录里别的 Agent 已经认领的会话不会认成它的。
- 一个文件夹属于哪个项目只在 `ops/belongs.rs` 判断，历史列表、导入会话、从 Orca 迁移都用它：在项目的文件夹里，或者在项目的某个仓库
  （文件夹里的，或从别处加进来的 `extra_repos`）或它的 worktree 里（从仓库自己的 `.git/worktrees` 记录里找，不起 git）。
  列表从项目往外找，不去碰会话所在的文件夹；只在需要时才翻项目文件夹，每个项目在自己的线程里翻、最多等 2 秒，各 Agent 的列表共用一次结果。
  裸仓库的 worktree 各算各的；Duolo 自己的 worktree 不算。
- **账号分两件事**：额度跟着登录走，会话跟着文件夹走。列给用户选的（`AccountReader::read`）一个登录列一次，同一登录的另一个文件夹
  正在用时才列，编号排在最后，别的编号不变；已经知道编号的用 `Engine::account_at` 按文件夹找，不管列没列出来；额度用完时把这个登录的
  所有文件夹一起标上（`same_login`），恢复时一起取消，等额度的留在它原来的文件夹里继续。别的软件的账号和默认账号共用不共用会话，
  看文件夹实际链接到哪里（`Plugin::keeps_apart`；Orca 默认都链接到 `~/.codex`、`~/.claude`，可以关掉），单独存放的，历史列表和迁移都读一遍
  （`ops/history.rs` 的 `readers`），会话在哪个账号里就用哪个继续（`AgentSpec.session_account`、`Task.account`）。
- 从 Orca 迁移：`duolo-engine/src/orca.rs` 只读它的数据（`profile-state.db`，旧版是 `orca-data.json`；字段缺了、类型不对都当没设置），
  `ops/migrate.rs` 扫描和导入。不复制、不移动文件：对话走 `import_session`，账号走插件的 `[account].import`；重复做只添加新的。
  对话留在原来的账号里继续（见上一条）。这种 Agent 在 Duolo 里还没有任务、也没选过账号时才换默认账号，否则已有的任务会找不到自己的会话。
  Orca 不会自动运行的初始化命令不带过来。
- 语音：`duolo-voice` 用 cpal 录系统当前的输入设备，转成 16 kHz 单声道 PCM，通过 WebSocket 发给服务器的 `/v1/voice`
  （协议见 `server/src/voice.ts`），服务器转给豆包流式识别。开始时带上 `hints.rs` 从任务事件里取的热词和最近的对话。
  没登录过时先领一个匿名身份（`~/.duolo/account.json`）。三个系统同一套，没有本机识别。
- 日志：从桌面打开的应用没有地方看标准错误，桌面应用启动时把它接到 `~/.duolo/logs/duolo.log`（每行带 UTC 时间，
  超过 1 MB 换到 `duolo.log.1`，`duolo_core::log`）；从终端启动时仍输出到终端。连手机的日志在 `link.log`。
  Duolo 自己的崩溃和界面异常另外在 `errors.log` 里各记一条不含错误原文的记录（`duolo_core::errors`），待发送和已发送的在 `~/.duolo/reports/`，见 [error-reporting.md](error-reporting.md)。

## 聊天模式

写代码的 Agent 可以在终端里跑它自己的命令行，也可以在聊天模式下跑（`AgentSpec.surface`），任务顶栏一键切换，
接着同一个会话（同一个会话编号，换个方式启动）。插件有 `[chat]` 才能切；上次的选择记在 `settings.json`，新任务照着用。

- **协议**：插件的 `chat.protocol` 选一种，启动 `<命令> <chat.args>`，都是一行一条 JSON 走标准输入输出，引擎看到的都是 `Chat`。
  每种协议（`Driver`）只管握手开会话、发一句话、把收到的消息换成对话的变化（`conversation`），线程、排队、问题都是共用的。
  - `acp`（Agent Client Protocol，OpenCode 等）：`initialize` → 接回（`session/load`，不知道编号时先 `session/list`
    找这个目录最近的一次）或新开（`session/new`，再发第一句话）→ 每句话一个 `session/prompt`。
    不声明读写文件、开终端的能力，Agent 自己做。
  - `claude`（Claude Code 的 stream-json，Agent SDK 用的同一套）：接回靠启动参数（`chat.resume_session_args`），
    以前的对话不重放（在终端里时已经从会话记录里记下了）；新会话的编号等它收到第一句话才说。
    授权走 `--permission-prompt-tool stdio`，也就是 `can_use_tool` 请求；打断用 `interrupt`。
  - `codex`（Codex 的 app-server，VS Code 插件用的同一套）：`thread/start` / `thread/resume`（编号和 `codex resume`
    的一样，接回时带着以前的对话）→ 每句话一个 `turn/start`，`turn/completed` 通知这一轮结束；运行命令、改文件前的授权是它发来的请求。
- **线程**：写线程、读线程、读错误输出的线程、按顺序走流程的线程；引擎只取结果（`take_updates`、`status`、`draft`、`ask`），
  拿着引擎的锁不等 Agent。
- **干活时发来的话**：能中途接话的协议直接交给正在跑的这一轮（`Driver::steer`：Claude 再写一条 `user` 消息，Codex 用
  `turn/steer`），其余的排队，这一轮结束再发。**交出去不等于读到了**（打断会让 Codex 丢掉它），所以只在 Agent 说读到了
  （Claude 的 `command_lifecycle`，Codex 带着 `clientId` 的 `userMessage`）时才算发出、记进对话；没有这种回执的旧版本照旧排队。
  还没读到的在快照的 `waiting` 里，界面显示在对话末尾，可以撤回或立即发送。停下 Agent 时没读到的都留着
  （已经交给 Claude 的用 `cancel_async_message` 要回来），见 `Chat::cancel`。"留着"记在每条消息上（`Outgoing::held`），
  换进程、换终端时跟着走；只有用户在这台电脑上点发送，或者自己再写一条（`Outgoing::in_person`）才放行，
  Duolo、别的任务、手机发来的话越过它们。手机从总览的 `unread` 看到没读到的话，可以撤回、立即发送；停下时带 `keep` 就都留着，
  旧版手机看不到它们、不带 `keep`，没读到的直接丢掉。
  没读到的话存在 `waiting.json`（`duolo-engine/src/waiting.rs`，另一个线程写），重启后读回来都是"留着"的；写到一半的话存在界面的
  localStorage（`app/src/lib/drafts.ts`）。
- **工具调用的详情**：`Tool` 事件只带调用的编号、成败和改动行数（`ToolCall`；一次改了几个文件时逐个列出），因为事件会整份读进来、也会发给手机；输入、输出、
  补丁、子 Agent 的步骤另存在 `~/.duolo/chat/<任务>.calls.jsonl`（`chat_files.rs`，同一个编号以最后一行为准，超过 32 MB 换文件，
  只留上一份），点开时才读（`ops::tool_detail`，读文件不拿引擎的锁）；还在跑的子 Agent 由 `Chat::running_detail` 直接回答。
- **命令、上下文、后台任务**：命令列表可能很长，不放快照，输入 `/` 时才问（`ops::chat_commands`）；上下文用量和后台任务在快照的
  `context`、`background` 里。Claude 的后台任务结束后它会自己再跑一轮，这一轮不算在用户那句话上（`Inner::on_its_own`，
  从它的 `system/init` 算起）；这时发的消息 Claude 要等这一轮结束才读，先当"没读到"的，停止时留着（`Link::sent_behind_own_turn`）。
- **回到之前的消息**：消息发出后，协议说得出"这里能回来"的（`Update::Place`：Claude 是消息的 uuid，用 `rewind_conversation`；
  Codex 是上一轮的编号，用 `thread/fork` 从那里分出新会话）记进 `<任务>.points.jsonl`，连同消息交给 Agent 之前给 worktree 做的快照提交
  （`Spec::keep_files`、`duolo_git::snapshot_commit`；交出去以后再做，会把 Agent 已经改的算进去。最多等 3 秒，工作中追加的消息读到时才做）。回退（`ops::rewind_chat`）先让 Agent 回退，成功了再用 `duolo_git::restore_files` 还原文件：先存下
  现在的样子（提交编号写进事件），不动分支、暂存区和现在被忽略的文件（拍快照时还没忽略的也不动）；文件没还原成，对话照样算回退了，
  单独报 `rewindFilesFailed`。回退期间发的消息等 `Rewind` 放掉（事件记下以后）才发。Codex 换了会话，更早的记录点改记到新会话上。事件流只增不删，回退记成 `Rewound { to }`，
  读对话的地方用 `duolo_core::without_rewound` 去掉中间的。直接在项目文件夹里跑的任务、一个任务多个仓库的，只回退对话。
- **事件**：`session/update` 拼成和终端模式一样的事件（你说的话、Agent 的回复、工具调用），工具名换成会话记录里的说法
  （`execute` → Bash）。正在写的话不记事件，放在快照的 `draft` 里，写完才记。接回会话时 Agent 会重放以前的对话，
  已经记过的（在终端里读会话记录记下的）按内容去重，没记过的补上。
- **问题**：授权请求记成 `Prompt` 事件（工具、命令或文件、选项），手机和桌面都能答；ACP 的选项名由 Agent 给，
  另外两种由 Duolo 给（翻译过的"允许""总是允许""拒绝"）。答的时候按问题的编号对，Agent 已经不在问这个了就报
  `promptChanged`。打断时在问的问题当作取消。
- **测试**：`crates/duolo-chat/tests/fixtures/` 是用真实 CLI 录下的收发（设 `DUOLO_CHAT_RECORD` 跑
  `real_<agent>` 测试录，去掉账号信息、路径换成 `/work/demo`），测试程序自己当假 Agent 照着回答
  （`duolo_chat::testing`），引擎的测试也这样跑完整的一轮。

## 跨平台

桌面应用支持 macOS、Windows、Linux，各系统不同的地方集中在：

- `duolo-app/src/platform.rs`：内置语音识别、在文件管理器 / 终端里打开目录、打开系统设置；
  系统通知（macOS 通知中心，第一次发时申请权限，点了切到任务；Windows 用 PowerShell 发 toast；Linux 用 `notify-send`）
  和 Dock / 任务栏图标上等你处理的任务数。什么时候发由 `duolo-engine/src/notify.rs` 判断（纯规则，有单元测试），
  `duolo-app/src/alerts.rs` 每次生成快照后调用；
- `duolo-app/src/voice_key.rs`：语音快捷键。三个系统都用全局快捷键（默认 ⌥Space / Alt+Space，不需要辅助功能权限），录音中 ↵、Esc 也临时注册成全局快捷键；
- `duolo-app/src/main.rs`：原生菜单只在 macOS 上用；关窗口在 macOS 上是隐藏，在 Windows / Linux 上按"退出"处理（可以选在后台继续运行）；
  登录时启动、防止睡眠在 `platform.rs`（`set_launch_at_login`、`KeepAwake`）；
- `duolo-core/src/process.rs`：按 PATH / PATHEXT 找可执行文件（Windows 上 npm 装的 `claude` 是 `claude.cmd`）、家目录；
  npm 装的命令认出 shim 后直接用 node 运行它的脚本（`npm_shim`），不经过 cmd.exe，参数里才能带换行（Agent 的补充说明）；
- Windows 的伪终端：发布的安装包在 `duolo-app.exe` 旁边放微软的 ConPTY（`conpty.dll`、`x64\OpenConsole.exe`，release.yml
  里按固定版本下载并校验），portable-pty 优先用它；Windows 自带的会重画 Agent 的输出，Claude Code 干活时画面跳、
  暗色字带黑底。粘贴之后的回车在 Windows 上至少等 300ms 再按（ConPTY 会把它和粘贴的内容一起交给 Agent）；
- `app/src/lib/platform.ts`：快捷键。统一按 macOS 写法定义，Windows / Linux 上 ⌘ 换成 Ctrl，⌘ 加字母再加 Shift，
  文案里的快捷键也自动换算（Rust 侧见 `duolo_core::i18n::pc_keys`）；
- 打包配置：`tauri.conf.json` 是公共部分，`tauri.{macos,windows,linux}.conf.json` 是各系统的安装包格式和资源。

## 定时任务

按时间表交给 Agent 一个需求（`duolo-engine/src/automation.rs`，参考了 Orca 的 Automations）。

- **在哪里做**：每次在项目里新建任务（默认）；发进一个已有的任务接着对话（`Automation.task`，像用户发消息一样用
  `Engine::send_message`）；不针对哪个项目的，放在专门的项目里（`~/DuoloProjects/Automations`，第一次用时新建，
  记在 `State.automations_project`），这些任务不混进用户的代码项目。界面上是一个单独的页面（侧边栏顶部的时钟），按在哪里做分组。
- **Agent 在对话里建**：桌面应用启动时在 `~/.duolo/bin` 放一个叫 `duolo` 的小脚本（Windows 上还有 `duolo.cmd`，安装版再加一个 `duolo.exe`，见下），带上 `__cli`
  运行桌面应用自己，命令都在 `duolo-cli` 库里；这个目录排在 Agent 的 PATH 最前面，不用另外装命令行。命令行按 `DUOLO_TASK_ID`
  （或当前目录在哪个任务的工作目录里）认出当前任务和项目，`--here` 发进当前任务，`--no-project` 不针对项目。
  Windows 的正式版是窗口程序，cmd.exe 启动窗口程序时不交给它标准输出，经 `duolo.cmd` 运行时输出进了管道或文件就丢了
  （`duolo ls > a.txt`、Agent 在 PowerShell 里读输出）。所以安装包在应用旁边带一个很小的控制台程序 `duolo-console.exe`
  （`crates/duolo-console`，不依赖别的 crate），应用启动时把它复制成 `bin/duolo.exe`，旁边的 `duolo.target` 写应用的路径；
  cmd.exe 和 PowerShell 先找 `.exe`，它把输入输出交给 `应用 __cli 参数…`，等它结束、返回它的退出码。
  插件用 `instructions_args` 把怎么用这个命令追加到 Agent 的系统提示里（Claude 是 `--append-system-prompt`，
  Codex 是 `-c developer_instructions=…`）；没有"追加"这种参数的 Agent 不写，免得换掉用户自己的设置。Codex 是例外：它的
  `developer_instructions` 是整项设置，用户自己在 config.toml 里写的会被 Duolo 的说明替换掉，和 Orca、T3 Code 一样。
  能从文件里读这段说明的版本（`instructions_by_file`：Claude 2.1.40、Pi 1.6.0、Droid 1.42.0、Auggie 1.2.3、Omp 17.0.5 起），
  说明写进 `hooks/<任务>-<Agent>.instructions.md`（只有自己能读，每次启动重写，任务关闭时删掉），命令行只传路径：不受长度和 `|` 这类字符影响。
  版本不知道、不够新，用户自己的参数里已经有这个选项，文件写不进去，或者它说不认得这个选项的，照旧把说明放进参数。
  Codex 的聊天模式不走参数：说明放在 `thread/start`、`thread/resume`、`thread/fork` 的 `developerInstructions` 里（`[chat].instructions_in_session`）。
  Windows 上经过 cmd.exe 启动的 Agent 带不了这些参数，算作没有（`process::runs_through_cmd`）：批处理文件（不是 npm 的），以及自己把参数转交给
  cmd.exe 的程序。cmd.exe 最多收 8191 个字符，还会把说明里的 `|` 当成管道。nvm-desktop 的 `node.exe` 就是这样转交的，它背后真正的 node 从它的设置里找得到，直接启动，参数照带（`behind_nvmd`）；Volta 的程序从文件就认得出。别的启动器从文件看不出来，Duolo 不猜、也不自动再启动一次（Agent 退出的原因太多，猜错会把需求做两遍）：
  终端里第一次启动就失败的可以切到聊天模式（`Engine::never_got_going`），遇到新的启动器就加进 `hands_to_cmd`。
  太长的需求在哪个系统上都不放进参数（`process::fits_an_argument`）：终端里粘贴，一次性的命令从标准输入给。
  它会自己读工作目录里某个说明文件的，写 `instructions_file`（DeepSeek Harness、OpenCode 读 `AGENTS.md`）：只在 Duolo
  自己的文件夹（Duolo Bot 的）里，Duolo 每次启动时把说明写进这个文件，带标记；你自己有同名文件时不覆盖，说明放进文件末尾
  `<!-- duolo:begin … -->` 到 `<!-- duolo:end -->` 之间，只改这一段。换成别的 Agent 时删掉带标记的旧文件，或从你的文件里去掉这一段。
  聊天模式能在 ACP 会话的 `_meta` 里收说明的（Antigravity、Grok、Kiro）写 `[chat].instructions_meta`（只用于 ACP），每个任务都带。
  这些文件只在启动 bot 写代码的 Agent 时写、清理，bot 任务里开的终端不碰；读不了的（不是 UTF-8）不覆盖，
  链接到文件夹外的（文件或路上的文件夹是链接）不碰。

- **存在 `state.json`**：`State.automations`，每个记最近 20 次执行（时间、手动还是按时、结果：建了哪个任务 / 跳过的原因 / 失败的错误码）。
  时间表是 5 段 cron，按电脑的时区，用 `croner` 计算。任务上的 `automation` 记着是哪个定时任务建的。
- **只有桌面应用执行**（包括在后台运行时）：Agent 进程属于启动它的进程。桌面应用每 30 秒调一次 `automation::run_due`；终端界面和命令行只改设置，
  命令行的"立即运行"记成 `run_requested`，桌面应用下一次检查时执行。
- **领取在锁里，建任务在锁外**：`run_due` 先在 `Engine::update` 里把到点的记成"正在建任务"、把下一次往后推，同一次只会被领一次；
  再用 `ops::create_task` 建任务、启动 Agent（或者发进已有任务），最后把结果写回。建任务时应用退出了，10 分钟后记为中断。
- **错过和重叠**：错过了好几次只算最近一次；离现在超过宽限期（默认 12 小时）记为错过，不补跑。上一次建的任务
  （发进已有任务的：那个任务）还在干活（在跑或在等用户）时这次跳过，不排队。暂停期间的不补跑。
- **结果**：建的任务标题是"定时任务名 · 月-日 时:分"。Agent 的说明里要求它做完时运行 `duolo report ok|attention|failed "总结"`
  （发进已有任务的跟着需求一起发），记在这次执行的 `AutomationRun.result` 上；没报告的，桌面应用在任务从运行中停下来时
  按状态记（做完记正常、出错记失败、等你确认记等你，最后一句话当总结，见 `Engine::follow_up_automations`）。报告过的不再被覆盖。
- **和调度 bot 结合**：发现问题、失败、等你处理的，马上记进 bot 的收件箱（`tell_bot_later`，命令行里也能用，没有 bot 时先建一个）；
  正常的不打扰，每天到点（`settings.json` 的 `automation_digest_hour`，默认 9 点）把上次汇总以来的执行一起发给 bot，由它写成日报
  （`automation::send_digest`，上次汇总的时间记在 `State.automation_digest_at`）。定时任务建的任务做完不再单独发通知。
- **bot 管理定时任务**：暂停、恢复、立即运行、修改（`duolo automation edit`）直接做；新建、删除只能写进方案的 `automations`，
  批准后才生效（`approve_plan` 在任务都建好之后处理），bot 直接 `duolo automation add/rm` 会被拒绝。方案卡上列出时间表和接下来几次的时间。
- **连续失败自动暂停**：建任务失败、或任务的结果是失败，连着 3 次（`FAILURES_TO_PAUSE`，跳过的不算也不打断）就暂停、
  记 `Automation.auto_paused`（恢复时清掉），并告诉 bot。**等太久再提醒**：记成等你处理、30 分钟后 Agent 还停在那里的，
  再告诉 bot 一次（`RunResult.reminded`，每次执行只提醒一次）。两件事都在 `run_due` 里顺便检查。
- **自动归档**：定时任务建的任务，结果正常、没改代码、出结果后你没再给它发过消息、Agent 也没在干活，过 3 天
  （设置里的 `automation_archive_days`，0 表示不归档）在 `run_due` 里归档（`archive_quiet`，不拿着锁），侧边栏不被同名任务塞满。
  有问题、等你处理、改了代码的都留着。
- **模板**：电脑端新建定时任务时可以从几个常用的开始（依赖检查、夜间测试、每周总结、清理 TODO），填好需求、名字和时间表再改。
- **手机上**：总览带上定时任务和每个最近 5 次的结果（`Overview.automations`），菜单里的"定时任务"页能暂停、恢复、立即运行
  （`Command::SetAutomationEnabled`、`Command::RunAutomation`），点一次结果打开它建的任务。新建、修改让 Duolo Bot 去做。

## 调度 bot

一个全局的 Agent 任务，替你拆需求、派活、跟进、归档（`crates/duolo-engine/src/dispatch.rs`，开关在 设置 → 通用）。它不写代码，只用 `duolo` 命令：

- **用哪个 Agent**：bot 全靠说明（`bot_instructions`）干活。说明按 Agent 的声明交过去，越靠前越可靠（`InstructionsVia`）：
  开会话的请求（`[chat].instructions_in_session`，Codex）、启动参数（`instructions_args`）、ACP 会话的 `_meta`（`[chat].instructions_meta`）、它自己会读的文件（`instructions_file`，
  只写在 bot 的文件夹里），都没有时写进 `duolo-bot.md`，每次新会话的第一句话请它先读（`BOT_BRIEF`，算 Duolo 说的，不记成你的话）；
  接回会话时也再请它读一遍（文件每次启动都重写，接回的会话之前可能是用别的方式收到说明的）。
  `Plugin::bot_surface` 选说明最可靠的方式运行，一样时用聊天模式；所有装了的 Agent 都能选，只能靠对话的在设置里标出来。
  设置 → 通用 → Duolo Bot 里选（`Settings.bot_agent`），没选或选的已经卸载时用默认写代码的 Agent，它只能靠对话时用第一个装了、更可靠的。
  换 Agent（`Engine::set_bot_agent`）和"新对话"一样：上一段对话存进 `previous-conversation.md`，原来的 Agent 记进 `retired`，
  新的不带交接说明，等你下一句话；在排队、还没发出去的话转给新的 Agent。设置在换成功之后才保存；新的 Agent 启动失败也算换好了，在任务里显示。
- **方案**：`duolo plan propose` 记一份方案等你批准（`"replaces"` 撤回还没批准的旧版本）；批准后由桌面应用建任务、启动 Agent。
  bot 提的按自主程度可以直接开工；不是在 bot 的任务里提的（普通任务里的 Agent、用户的终端）一律等你批准，记成
  `Plan.by_others`，批准、取消都不告诉 bot，bot 也不跟进它建的任务。命令行认 bot 用 `run_by_bot`：`DUOLO_TASK_ID`，
  没有时看当前目录是不是在 bot 的文件夹里。
  方案里还可以放通用的**动作**（`Plan.actions`，清理构建产物、归档任务……），由动作清单（`duolo_engine::actions`）解释；
  批准时可以只勾其中几项（`approve_plan(plan, Some(编号))`），一项失败不影响别的。
- **风险等级**：每种动作有等级（只读、可撤销、难撤销、对外），设置里决定哪些等级 bot 可以不经批准直接做
  （`duolo action run`，默认都要批准，用户可以放开可撤销的）；要批准的在代码里拦下（`actionNeedsApproval`），bot 的 `duolo close` 也一样。
  直接做了的记成一份 `direct` 方案，对话里看得到。引擎自带的动作在 `Engine::actions` 里；外层（命令行、桌面应用）用
  `Engine::add_action` 加自己的，例如插件宿主的 `plugin.install`（`duolo_cli::host_actions`），引擎不依赖插件宿主。
- **插件目录和安装**（`duolo_plugin_host::catalog`、`install`）：拉一份 `index.json` 在本地搜；从目录、git 地址或文件夹装进
  `~/.duolo/plugins/<id>/`，会运行程序的装好后关着，照样经过同意框。
- **叫醒**（`duolo_engine::wake`）：bot 用 `duolo wake add` 给自己设提醒（到点，或等某个任务这一轮停下来），存在
  `State.bot_wakes`；桌面应用的后台循环到时把它写的话交给它。**记忆**是 bot 文件夹里的 `memory.md`，由它自己读写，你也能改。
- **巡检**（`duolo_engine::patrol`）：Duolo 自带、不花 token 的每日检查，第一个是工作目录清理；结果记在 `State.patrol`，
  有值得处理的才告诉 bot。**首页**（`Engine::bot_home`）的能力卡片、快捷入口也从后端来。设计见 `dispatch-bot.md`。
- **跟进**：bot 只在收到消息时干活。它派的活（批准的方案、`duolo send`）这一轮停下来时（做完、等你选、出错），
  `Engine::follow_up_dispatched` 一起告诉它，它接着审阅、交回去改、汇报。你直接在任务里说的话不算，不打扰 bot。
  收件箱里每条消息记着是不是 bot 发的（`Task.inbox_by_bot`，和 `inbox` 一一对应，旧数据没有时算不是；改 `inbox` 的代码要一起改它）：
  只有在 bot 的任务里运行的 `duolo send`、`duolo review send`（不带 `--to`）才跟进，普通任务里的 Agent 或你在终端里发的不跟。
  `duolo review send --to` 换写代码的 Agent，需求随交接说明一起交给新 Agent、不经过收件箱，命令行进程又记不进桌面应用的跟进表，
  所以不跟进。
- **单独测一遍**：`DUOLO_HOME` 指向一个空目录（项目文件夹 `DuoloProjects` 也跟着放进去，不和正式的共用），
  运行 `duolo-engine/examples/headless.rs`：它照桌面应用的后台循环跑引擎，命令从一个目录读，过程打到标准输出。
  从 Claude Code 里启动时先去掉 `CLAUDE_*`、`DUOLO_*` 环境变量。

## 事件流和远程命令（手机端的基础）

每个任务有一条事件流，电脑端界面、手机端和以后的云端同步都用它（格式在 `duolo-core/src/event.rs`）：

- **来源**：Agent 自己写的会话记录（Claude Code 的 `~/.claude/projects/…/*.jsonl`、Codex 的 `~/.codex/sessions/…`），
  变成"你说的话 / Agent 的回复 / 工具调用"；终端画面变成状态和"等你选"的提示（问题、说明、选项）；
  引擎自己记任务建好、改名、关闭、审阅、改动统计。见 `duolo-engine/src/live.rs`、`prompt.rs` 和 `duolo-agent/src/transcript/`。
- **编号**：每个任务从 1 递增，存在 `~/.duolo/events/<任务编号>.jsonl`。断线重连的客户端说"我有到第几条"，
  用 `events_since` 补齐。命令行（例如调度 bot 叫的 `duolo review`）也往同一个文件里记：记之前先读进别的进程记的，
  编号接着排，读到的和自己记的一样推给界面（`EventLog::foreign`）。事件里只有数据（文件路径、命令、状态码），不放句子，客户端按自己的语言显示。
- **状态**要稳定 1.5 秒才记（Agent 界面重绘时会在"运行中 / 空闲"间来回跳）；"等你确认"和"退出"马上记。
- **命令**（`Command`）是别的设备能对这台电脑做的事：新建任务、发消息（Agent 没运行时先启动，准备好再发）、
  回答"等你选"（发对应的数字键）、打断、开始审阅、关闭任务。统一由 `Engine::execute` 执行，失败时返回错误码。
- 桌面应用有变化时（最快每 250 毫秒一次，见 [performance.md](performance.md)）取新事件，通过 `task-events` 推给界面；`task_events`、`execute` 两个命令给界面和以后的同步用。

## 服务端（server/）

所有用户共用的一套 Node 服务（TypeScript + Fastify + PostgreSQL），只做三件事：账号（better-auth 邮箱验证码登录）、
设备配对（电脑端显示二维码，手机扫码即登录同一账号）、电脑端和手机之间的消息转发（WebSocket + 离线信箱）。
它不理解消息内容：电脑端把事件流、手机把命令都加密后再交给它。详见 `server/README.zh-CN.md`。

## 约定

- 错误用 `anyhow`，面向用户的提示用中文，说清楚原因和怎么修。
- 不允许 `unsafe`，只有调用系统接口和 C 库的地方例外（进程树、按键监听、IBM 的 Db2 客户端），带 SAFETY 注释。
- 提交前：`cargo fmt --all`、`cargo clippy --all-targets -- -D warnings`、`cargo test --workspace`。

## 任务底栏与上下文

Chat 和终端共享选中的引用。Chat 可以直接输入 `@` 引用内容，也可以点输入框右侧的「+」选择图片或上下文。已选引用显示在输入框内，点名称预览，点「×」移除。终端原生输入交给 Agent，Duolo 在任务底栏提供引用入口，点「插入」只写入短标识，用户自己按回车发送。两种模式都可以用 ⌘⇧U 打开引用选择器，预览或移除引用。

终端的 `TaskFooter` 与侧栏底部共用 34px 高度，打开下方 Shell 后仍固定在任务底部。左侧放常用工具，中间显示当前选择和对应操作，右侧显示任务动态。窄窗口优先保留操作，选中的内容可横向滚动。Chat 在输入区复用引用选择器和动态入口。

内置任务面板通过 `PluginTaskProps.onSource` 发布 `TaskSource`，可以单独提供以下任一能力。

- `choices` 提供 `@` 菜单入口，`suggestions` 提供已知的搜索结果。例如文件、代码改动、测试报告都可以作为引用。选择引用只更新草稿。子菜单可用 `search` 按需检索，用 `more` 加载下一页。带有 `source` 和 `version` 的引用随资源版本失效而从草稿与最近使用中移除。插件可以用 `presentation` 声明表格预览。
- `activity` 提供一条可点击的摘要，点击打开对应面板。等待用户决定时设置 `attention`。已打开面板的摘要自动隐藏，其他面板优先显示待处理项，多余的折叠到「+N」。例如构建进度、审阅请求只需提供动态，无须注册引用入口。
- `cards` 是画在聊天记录里的内容，各带一个时间（毫秒），宿主按时间插到对应的消息之间；`asking` 是等用户回答的，固定在记录末尾；`control` 放在输入框里模型选择的旁边。宿主给每一个套上错误边界，不看内容。终端任务没有这些，插件应在自己的面板里也能处理。

面板没有可用内容时调用 `onSource(null)`。底栏不判断插件 ID，也不负责执行插件自己的操作。宿主在工具调用完成后发送 `TaskActivity`，只携带任务和插件标识。对应视图通过 `activityRevision` 感知变动，按需向插件读取摘要。

## 项目数据库

数据库是默认启用的内置插件 `duolo.database`。在「设置 → 插件」关闭后，项目和任务的数据库入口会收起，已打开的页面会关闭。正在运行的 Agent 的数据库请求随即被拒绝；之后启动的 Agent 不会附带数据库 MCP 配置或令牌。重新启用后可使用原来的连接和任务授权。关闭期间启动的 Agent 需要重新启动才能取得令牌。

数据库是一个页面，不是弹窗：从侧边栏顶部或项目的「⋯ → 数据库」打开时占满主区域，从任务工具栏打开时和任务左右分屏。在里面添加连接。选择 SQLite 时指定一个已有文件；其他数据库使用主机、端口、库名（Oracle 为服务名，例如 `ORCLPDB1`）和用户名连接，默认端口见驱动目录，也可以经过 SSH 跳板机。Duolo 默认验证服务器的 TLS 证书和主机名，在本机连接未启用 TLS 的开发库时可以取消 TLS。连接测试成功后才会保存。网络数据库的密码存在系统凭据库，Linux 桌面需要可用的 Secret Service。

选中保存的连接后，左边列出收藏的查询和表，打开的表、查询、执行记录各占一个标签。查询用 ⌘↵ 执行选中部分或光标所在的语句，会改数据的语句要确认或按 ⌘⇧↵；表里可以筛选、排序、直接改，保存时才执行。每次执行打开一个独立连接并运行一条 SQL。需要事务一致性的改动须放在同一条语句内。每次最多展示 200 行，结果数据预算为 512 KiB；截断会显示在结果中。MySQL 和 MariaDB 的部分 DDL 会按服务器规则隐式提交，Oracle 的 DDL 总是隐式提交，ClickHouse、StarRocks 和 Doris 没有事务。执行记录只保存在当前桌面进程的内存里。

连接和权限页的「Agent 权限」可以设置项目默认权限，初始为不可用。任务可以单独指定不可用、只读、写入前确认或读写，也可以恢复继承。授权由宿主的插件授权接口保存，撤销影响后续请求。已有的读写权限仍然允许直接执行。需要逐条批准写入时，选择「写入前确认」。数据库用户本身的权限仍然生效。

配置连接后，本地任务工具栏会显示数据库入口，可在右侧打开同一个页面，切换连接、授权、查看 Agent 最近的操作和它的申请。SQL、报错、结果样例等随消息发送后可能进入会话记录和模型上下文。详见[任务面板与上下文](plugin-database.md#任务面板与上下文)。

「只读」由 Duolo 把查询放进只读事务（SQLite 用只读方式打开并拦下 `ATTACH`、`PRAGMA`、扩展）、并要求查询返回结果列来保证，挡得住误操作；Oracle 的 DDL 会先提交、PL/SQL 块能开自治事务，只读事务拦不住，所以 Oracle 的只读查询只接受 `SELECT` 和 `WITH`。SQL Server 没有只读事务，见 [plugin-database.md](plugin-database.md) 的「支持哪些数据库」。
这些都不是数据库的权限边界：只读事务里仍能调用有副作用的函数（例如 PostgreSQL 的 `pg_terminate_backend`）；Agent 和 Duolo 以同一个用户运行，
在没有按程序区分访问的凭据库上（Linux 的 Secret Service）也能直接读出密码，项目里的 `.env` 通常也写着连接串。
真正要防住 Agent 改数据时，给这个连接配一个只有只读权限的数据库账号。

- 数据库是内置插件 `duolo.database`（`plugins/duolo.database`，见 [plugin-database.md](plugin-database.md)），只通过插件接口和内核打交道：连接存在插件自己的存储，密码用 `secrets:own`，授权用 `grants:own`。
- 桌面编辑器和任务工具共用 `duolo-db` 的执行入口。驱动目录在插件的 `DRIVERS`，每个数据库一行，注明用哪种协议；SQLite 使用 rusqlite，PostgreSQL 协议使用 postgres，MySQL 协议使用 SQLx 的 MySQL 驱动，SQL Server 使用 tiberius，ClickHouse 走 HTTP，达梦使用 `dm-rust` 的报文编解码，StarRocks 和 Doris 走 MySQL 的文本协议，Db2 和 DuckDB 直接调用运行时加载的官方 C 库，Oracle 使用 `oracle` crate（Oracle 官方的 ODPI-C，运行时才加载 Instant Client：没装也能编译、启动，只有用 Oracle 连接时才需要它；查找和安装见 `src/client.rs`）。协议已有的数据库在目录里加一行，新协议再写一个驱动，都要通过 `tests/drivers.rs` 的 `any_server`。
- 桌面进程在回环地址接受插件工具的请求（通用的工具网关，`duolo-host/src/tools.rs`），带着 Agent 进程的令牌。每次请求检查写代码的 Agent 是否仍在运行，再把任务的授权交给插件；不拿着引擎的锁等插件。
- 插件提供 `db_list_connections`、`db_describe`、`db_query`、`db_execute`、`db_request_access`、`db_request_status` 六个工具。ACP 会话使用 stdio 桥。Claude、Codex 默认通过桌面应用的本机 HTTP 接口使用 MCP，共用工具端口并按 Agent 进程验证令牌。stdio 兼容方式见 [插件工具](plugin-database.md)。写代码的 Agent 也可以运行 `duolo tool ls`，再用 `duolo tool call db_query '{"connection":"<连接ID>","sql":"SELECT $1::int","params":[42]}'` 查询 PostgreSQL。SQLite 可用 `SELECT ?1`，MySQL 和 MariaDB 用 `SELECT ?`，每个问号绑定一个值，Oracle 用 `SELECT :1 FROM dual`，SQL Server 用 `SELECT @P1`，ClickHouse 用 `SELECT {p1:String}`。手机通过原有任务对话使用桌面 Agent 的授权，连接配置和 SQL 编辑器位于桌面端。
