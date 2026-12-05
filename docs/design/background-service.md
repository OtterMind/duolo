# 后台常驻服务（设计稿，待定稿）

目标：关掉 Duolo 的桌面界面后，手机照样能看任务、发消息、回答"等你选"、批准方案、新建和关闭任务；
定时任务、调度 bot 照常运行。做法参考 T3 Code：把 Agent 的运行和对外服务放进一个常驻进程，桌面界面、
命令行、终端界面、手机都是它的客户端。

这一份只做调研和方案，不改代码。文中 T3 Code 的路径相对于它的仓库根目录（https://github.com/pingdotgg/t3code ，
读的是 2026-12-05 的 `main`，提交 `435d6f0`）；Duolo 的路径相对于本仓库。

---

## 一、T3 Code 是怎么做的

### 1. 服务端和界面怎么拆

- **服务端 `apps/server`** 是一个 Node 进程，管 Agent 进程（它叫 provider）、终端、git、检查点、持久化的状态和项目文件。
  界面不碰这些，只通过带鉴权的 RPC 控制它。见 `docs/internals/01_architecture.md` 的 "Ownership boundaries"。
- **客户端**有三种：网页 `apps/web`（React/Vite，也挂在公共域名 app.t3.codes 上）、桌面 `apps/desktop`（Electron 壳，
  里面是同一份网页）、手机 `apps/mobile`（React Native）和 `apps/mobile-nitro`。连接、重连、缓存这些各端共用的逻辑在
  `packages/client-runtime`（`docs/internals/09_connection-runtime.md`）。
- **协议**集中在 `packages/contracts`（Effect Schema），服务端和各客户端独立发版，靠它对齐。
- 原则写在 `docs/internals/01_architecture.md` 第一段：执行留在拥有工作目录的那台机器上，远程客户端不能拿自己的文件系统、
  凭据顶替服务端的。桌面应用自带一个服务端，它的界面也守同一条边界。

### 2. 服务端怎么启动、怎么常驻

有三种跑法，都是同一个程序：

| 跑法 | 怎么启动 | 关掉界面以后 |
|---|---|---|
| 桌面应用自带 | Electron 主进程把服务端当子进程启动、等它就绪（`apps/desktop/src/backend/DesktopBackendManager.ts`、`DesktopBackendPool.ts`） | **跟着停**。退出时 `before-quit` 先停后端再退（`apps/desktop/src/app/DesktopLifecycle.ts` 的 `handleBeforeQuit`，最多等 `BACKEND_QUIT_STOP_TIMEOUT`）。用户文档明说"关掉桌面应用的最后一个窗口会停掉本地服务，无人值守请用后台服务"（`docs/user/remote-access.md` 第 9 行） |
| 前台命令 | `t3 serve`（`apps/server/src/cli/server.ts`），入口 `apps/server/src/bin.ts` | 关终端就停 |
| **后台服务** | `t3 service install` / `t3 up`（`apps/server/src/cli/service.ts`、`cli/up.ts`），注册成系统服务：Linux 用 systemd 用户服务（`Restart=always`，要开 linger）、macOS 用 LaunchAgent（`RunAtLoad` + `KeepAlive`，`~/Library/LaunchAgents/com.t3tools.t3code.service.plist`）、Windows 用计划任务（`apps/server/src/cloud/bootService.ts`） | **一直在**，登录即启动、崩溃自动拉起。见 `docs/user/background-service.md` |

- 后台服务里还隔了一层**稳定的启动器**（`apps/server/src/serviceLauncher.ts`，`bin.ts` 里的 `__service-launcher`）：
  系统服务启动的是启动器，启动器再启动真正的服务端子进程，升级时只换子进程。启动器和子进程之间有自己的协议版本
  （`apps/server/src/cloud/serviceProtocol.ts` 的 `SERVICE_LAUNCHER_PROTOCOL = 4`，兼容 3）。
- **一个数据目录只能有一个服务端**：启动时独占 `server-owner.sqlite` 里的一个事务当锁（`apps/server/src/serverOwnership.ts`），
  并写 `server-runtime.json`（pid、端口、是否系统服务）。
- **桌面应用遇到后台服务时不会接上它，而是报错退出**：桌面启动本地服务前看锁（`apps/desktop/src/backend/DesktopHomeOwner.ts`），
  被后台服务占着就弹窗"这个 T3 目录不可用"，让用户停掉服务、或换一个 `T3CODE_HOME` 再把桌面当远程客户端配对过去
  （`apps/desktop/src/app/DesktopApp.ts` 第 238–252 行，`docs/user/remote-access.md` 的 "Desktop app as a remote only"）。
  也就是说 T3 Code 里"桌面自带服务"和"后台服务"是两套，桌面应用想用后台服务得关掉本地环境、按远程机器的方式连。
- 命令行找正在运行的服务端靠 `server-runtime.json`，以本机用户身份直接在库里签一个两分钟的会话，再走 HTTP 接口
  （`apps/server/src/cli/runningServer.ts`）。
- 防睡眠：有活干时 macOS 用 `caffeinate -i -w <pid>`、Linux 用 `systemd-inhibit`（`apps/server/src/background/KeepAwake.ts`）。

### 3. Agent 会话由谁持有、生命周期

- **全部在服务端进程里**：`apps/server/src/orchestration-v2/ProviderSessionManager.ts` 管每个线程的 provider 会话，
  各家 Agent 的协议差异藏在适配器后面（`packages/provider-*`、`apps/server/src/provider/`，`docs/internals/03_providers.md`）。
  终端也在服务端：`apps/server/src/terminal/Manager.ts`（node-pty，`BoundedTerminalHistory` 保留有限的历史供重连回放）。
- **服务端重启 = Agent 进程跟着没了**。重启后先把绑定在旧进程上的副作用作废，再按持久化的"重启续接"意图接着跑
  （`orchestration-v2/RestartContinuation.ts`、`ProviderRuntimeRecoveryService.ts`）；同一轮连续崩溃有上限；
  已归档、用户停掉的、在等用户批准/回答的不自动续（`docs/internals/07_server-updates.md` 的 "Recovering interrupted threads"）。
- Linux 上 Agent 的优先级比服务端低，可选 `t3 service protect` 让 OOM 先杀 Agent（`docs/user/background-service.md`）。

### 4. 客户端和服务端之间的协议、事件持久化和回放

- **WebSocket 上跑 Effect RPC**（`apps/server/src/ws.ts` 用 `effect/rpc` 的 `RpcServer`），请求/响应和订阅流都在一条连接上；
  命令行走同一套方法的 HTTP 版（`EnvironmentHttpApi`）。
- **订阅是流**：侧边栏是 `subscribeShell`，单个线程是 `subscribeThread`，另有命令输出、git 状态等十几种（`ws.ts` 第 2521 行起）。
- **事件溯源 + SQLite**：`Orchestrator.ts` 串行处理命令、只做决定不做 I/O；`EventSink.ts` 在**一个事务**里写事件、投影、
  命令回执和待执行的副作用（outbox），提交后再通知订阅者；`EffectWorker.ts` 在提交后执行副作用，结果再作为命令回来。
  所以"命令被确认"只表示意图已落盘（`docs/internals/01_architecture.md` 的 "Durable intent and side effects"）。
  存储在 `apps/server/src/persistence/`（`OrchestrationEventStore.ts`、`OrchestrationCommandReceipts.ts`）。
- **回放**：客户端带着"我有到第几条"（`afterSequence`）订阅，差得不多就补事件，差太多或字节太大就直接给一份当前快照
  （`orchestration-v2/ThreadStream.ts` 的 `decideThreadResume`）。事件日志只保留有限窗口，不能从头重建投影。

### 5. 断线重连和多客户端

- 每个环境在客户端只有一个连接主人，重试只有一处（`packages/client-runtime/src/connection/supervisor.ts`）：
  退避加抖动；回到前台、网络变化时先探测已有连接，探测失败才换新连接；手机从挂起恢复时新旧连接并行、谁先答谁赢。
- 注册表按环境区分连接，意外断开时保留缓存（`connection/registry.ts`）；缓存可以离线看，但不能冒充在线、不能盖掉更新的数据。
- **断线后不自动重放修改类请求**，重试和幂等由每个操作自己负责（服务端有命令回执去重）。
- 服务端每 20 秒发一次心跳帧，防止反向代理 60 秒无数据就断（`apps/server/src/socketHeartbeat.ts`）。
- 多个客户端同时看同一个线程是常态（`orchestration-v2/ThreadViewers.ts` 记谁在看）；状态以服务端为准，客户端不自己推导。

### 6. 远程和手机访问

- **默认只监听本机**；`t3 up --lan` 或 `T3CODE_HOST` 才监听局域网/Tailscale 地址（`docs/user/background-service.md`，
  `apps/server/src/startupAccess.ts`）。
- **鉴权由服务端自己做**（`docs/internals/04_environment-auth.md`）：`t3 pair` 生成一次性配对链接/二维码
  （`apps/server/src/cli/pair.ts`、`auth/PairingGrantStore.ts`），换成带权限范围（scope）的会话（`auth/SessionStore.ts`），
  可绑定客户端密钥（DPoP，`auth/dpop.ts`）；WebSocket 用短期票据，每个 RPC 各自检查权限（`auth/RpcAuthorization.ts`）。
- **到达方式**：局域网直连、Tailscale（`packages/tailscale`、桌面的 `tailscaleEndpointProvider.ts`）、SSH（`packages/ssh/src/tunnel.ts`，
  桌面替你在远端起服务并转发端口）、**T3 Connect**：云端中继只做身份、配对代签和分配 cloudflared 隧道，数据直接经隧道到服务端，
  不经过中继（`docs/internals/06_t3-connect.md`，`apps/server/src/cloud/ManagedEndpointRuntime.ts`、`CloudLink.ts`）。
- 手机推送通知要登录 T3 Connect（`docs/user/mobile-notifications.md`）。

### 7. 桌面应用退出时服务端是否继续

- 桌面自带的服务端：**不继续**（见第 2 节）。
- 后台服务：**继续**，和桌面应用无关；桌面应用只能当它的远程客户端。
- 升级：后台服务由启动器换子进程，先记下待升级、给 SQLite 做快照、新版本试启动到"准备好"再提交，失败就回滚
  （`docs/internals/07_server-updates.md`）。客户端和服务端版本不必一致，靠服务端声明的能力协商（`docs/internals/05_remote.md` 最后一节）。

---

## 二、Duolo 现状

### 1. Agent 进程由谁启动和持有

- **桌面应用进程**。`crates/duolo-app/src/main.rs` 在 `main` 里打开 `Engine`（第 177 行），放进 Tauri 的 `AppState`（`Mutex<Engine>`）。
  `Engine` 持有所有在跑的 Agent：终端模式的 `sessions: HashMap<AgentKey, Session>`、聊天模式的 `chats: HashMap<AgentKey, Chat>`、
  审阅 `reviews`（`crates/duolo-engine/src/engine.rs` 第 214–216 行）。
- 终端模式的 Agent 是 PTY 子进程（`crates/duolo-pty/src/session.rs` 的 `Session::spawn`），PTY 主端、输出缓冲（`attach` 用来回放）、
  VT 解析都在这个进程的内存里；聊天模式是 `duolo-chat` 用标准输入输出驱动的子进程。**进程一退，PTY 主端关闭，Agent 就没了**。
- 原则写在 `docs/architecture.md`："Agent 进程属于启动它的进程"；各进程通过 `state.json`（`Engine::update` 加锁读改写）和
  `~/.duolo/events/<任务>.jsonl` 协作，别的进程换掉了这里的 Agent，由这里的 `Engine::adopt` 停掉（`engine.rs` 第 507 行起）。
- 桌面进程里还跑着这些后台循环（都在 `main.rs`）：
  - `spawn_snapshot_loop`（250ms）：读别的进程的修改、`deliver_inbox`（命令行和 bot 发给任务的话）、取新事件、生成快照推给界面，
    **同时推给手机**（`link.publish`）、发推送、把事件交给插件、写实时状态文件给命令行；
  - `spawn_plan_loop`：启动 bot 不需要批准的方案；
  - `spawn_automation_loop`：定时任务、巡检、bot 的提醒（`automation::run_due`、`patrol::run_due`、`wake::run_due`）；
  - `start_link`：手机连接（`duolo-link`）；`plugins::start`：插件宿主；`tools::listen`：插件工具网关（本机回环端口，
    `crates/duolo-app/src/tools.rs`）；还有额度、更新检查、按住说话。
- `crates/duolo-engine/examples/headless.rs` 已经证明引擎可以不开界面、照桌面应用的循环跑（目前只用于测试 bot）。

### 2. 手机怎么连到电脑

- **不直接连**。电脑和手机都主动连到 Duolo 自己的服务器（`server/`），服务器只在同一账号的设备之间转发密文
  （`server/src/relay.ts`：每台设备一条 WebSocket，离线信箱、`ack` 后删除、`transient` 消息不进信箱）。
  HTTP 接口在 `server/src/app.ts`（设备登记、配对码、推送、`/v1/connect`）。
- 电脑端是 `crates/duolo-link`：后台线程连服务器、收手机的消息、回结果、推总览和事件（`lib.rs` 开头的说明），
  和引擎之间只通过 `Host` trait（`crates/duolo-link/src/desk.rs`：`overview`、`events_since`、`review`、`execute`）。
  桌面应用的实现是 `crates/duolo-app/src/phone.rs` 的 `AppHost`，它**依赖 Tauri 的 `AppHandle`** 去拿 `AppState`。
- 手机端：iOS 的 `mobile/ios/DuoloKit/Sources/DuoloKit/Net/ServerAPI.swift`（登录、设备、配对）、`Relay.swift`（转发连接），
  Android 的 `mobile/android/core/`。消息格式在 `crates/duolo-core/src/wire.rs`，约定在 `docs/mobile.md`。
- 端到端加密（X25519 + HKDF + ChaCha20-Poly1305），密钥在 `~/.duolo/link.json`（`crates/duolo-link/src/saved.rs`）。
  **电脑不监听任何端口**，没有局域网暴露、不需要隧道。
- 同一个数据目录只允许一个进程连手机：独占 `link.lock`，那个进程退出后 5 秒内别的接上（`crates/duolo-link/src/relay.rs` 第 81 行起）。
- 推送通知：电脑判断什么时候提醒（`crates/duolo-engine/src/notify.rs`），加密后交给服务器 `POST /v1/push` 发 APNs / FCM。
  **所以推送也要电脑上的 Duolo 在跑**。

### 3. 命令行和自动化哪里依赖应用常开

`duolo` 命令自己打开一个 `Engine` 改 `state.json`，但不启动 Agent，真正干活要等桌面应用来做：

| 功能 | 依赖点 | 证据 |
|---|---|---|
| `duolo new` | 只建任务和 worktree，Agent 由打开任务的界面启动 | `crates/duolo-cli/src/lib.rs` 第 664 行起；文案 `cli.taskHint` "Open it in Duolo and its agent starts automatically." |
| `duolo send` / bot 派活 | 话记在 `Task.inbox`，由桌面的快照循环 `deliver_inbox` 发出 | `crates/duolo-engine/src/dispatch.rs` 的 `post_message`、`deliver_inbox`（注释"桌面应用调用"）；`lib.rs` 第 808 行起看实时状态文件判断应用开没开，文案 `cli.sentLater` "It will be sent when Duolo is open." |
| `duolo answer` | `queue_answer` 排队，由桌面发出 | `lib.rs` 第 819 行起 |
| `duolo switch` | 只改状态，在跑的 Agent 由桌面停、在打开任务时启动新的 | `lib.rs` 第 692 行起的注释 |
| `duolo status` | 读桌面写的实时状态文件（`write_live`） | `main.rs` 的 `write_live`，`crates/duolo-engine/src/dispatch.rs` |
| `duolo tool call`、Agent 的 MCP 工具 | 请求发到桌面进程里的工具网关 | `crates/duolo-app/src/tools.rs` |
| 定时任务 | "只有桌面应用执行"，命令行的立即运行记成 `run_requested` 等桌面来做 | `docs/architecture.md` 的"定时任务"一节，`main.rs` 的 `spawn_automation_loop` |
| bot 的方案、提醒、巡检、跟进 | 都在桌面的循环里 | `spawn_plan_loop`、`spawn_automation_loop`、`Engine::follow_up_dispatched` |
| 终端界面 `duolo tui` | 自己开一个 `Engine`，自己启动和持有 Agent，退出就结束 | `lib.rs` 第 657 行 |

### 4. 关窗口和退出时发生什么

| 操作 | macOS | Windows / Linux |
|---|---|---|
| 关窗口 | `prevent_close` + 隐藏窗口，**进程、Agent、手机连接都继续**，从 Dock 再打开（`main.rs` 第 264–272 行） | 当作"退出"处理，界面先确认 |
| 退出（⌘Q、菜单、确认框） | `request_quit`：界面确认"N 个 Agent 还在跑，会被停掉，下次可以接着会话"（`locales/en.json` 的 `confirm.quitBody`）；然后 `RunEvent::Exit` 里停插件、`Engine::shutdown` 结束全部 Agent（`main.rs` 第 431–437 行、第 505 行起） | 同左 |
| 应用崩溃 / 被杀 | PTY 主端关闭，Agent 收到挂断退出；手机看到电脑离线 | 同左 |
| 自动更新 | 安装后重启，等同退出再启动（`crates/duolo-app/src/updater.rs`） | 目前只发 Mac 版 |
| 电脑睡眠 | 全部暂停，手机看到离线 | 同左 |

也就是说：**macOS 上关窗口今天就能让手机继续操控**；断掉的是 ⌘Q、Windows/Linux 的关窗口、崩溃、更新、睡眠，以及开机后没打开应用的情况。
重新启动后 Agent 不会自己恢复，要等打开任务或手机发来消息时按记下的会话编号接回（`resume_session_args`）。

### 5. 桌面界面和后端之间

- 界面只通过 `app/src/lib/api.ts` 调后端（约 136 个 `invoke`），后端命令在 `crates/duolo-app/src/commands.rs`（`main.rs` 里注册了 138 个），
  推送用 Tauri 事件（`snapshot`、`task-events`）和 `Channel`（终端输出 `attach`、克隆进度）。
- 快照的数据结构在 `crates/duolo-app/src/view.rs`。`docs/architecture.md` 的"扩展点"早就写了：把 `Engine` 搬进常驻进程 `duolod`，
  桌面和 TUI 通过 Unix socket 调同样的方法，"`view.rs` 的快照格式就是以后的协议基础"。

---

## 三、对比和差距

| 方面 | Duolo 现状 | T3 Code | 差距 / 说明 |
|---|---|---|---|
| 进程拆分 | 桌面进程 = 界面壳 + 引擎 + 手机连接 + 插件宿主 + 工具网关 + 后台循环 | 服务端独立进程；桌面、网页、手机都是客户端 | **要拆**：引擎和对外服务从 Tauri 进程里拿出来 |
| 常驻方式 | 跟着桌面应用；macOS 关窗隐藏 | 系统服务（launchd/systemd/计划任务）+ 稳定启动器；桌面自带的那份随应用退出 | 缺登录自启、崩溃自拉起、无界面运行 |
| Agent 归属 | 启动它的进程（多数是桌面），PTY 在内存里 | 服务端进程 | 要迁到常驻进程 |
| 服务重启后 | 不自动恢复，等打开任务或收到消息时接回会话 | 持久化"续接意图"，就绪后自动续，有崩溃上限 | 要补"重启前在跑的，重启后接回" |
| 本地客户端协议 | Tauri IPC（进程内） | WebSocket + Effect RPC，HTTP 给命令行 | 要定义本地 RPC |
| 手机协议 | 经 Duolo 服务器转发的端到端加密消息（`wire.rs`），总览整份替换 + 按编号补事件 | 手机直连服务端（局域网/Tailscale/隧道），和桌面同一套 RPC | **Duolo 的更省事**：不开端口、不需要隧道；不用改 |
| 持久化 | `state.json`（整份 JSON，文件锁）+ 每任务事件 `jsonl`（递增编号）+ `link.json`（命令去重、执行中） | SQLite 事件溯源，事件、投影、命令回执、outbox 同一事务 | Duolo 够用；缺"副作用意图"的持久化（例如重启续接） |
| 回放 | 事件按编号 `events_since`；终端 `attach` 先回放缓冲再实时；手机总览看 `rev` | `afterSequence` 补事件，太多就给快照 | 基本对齐；终端缓冲要随 Agent 一起放进常驻进程 |
| 多客户端 | 桌面一个界面 + 手机若干 + 命令行（文件）+ TUI（各管各的 Agent） | 任意多个客户端连同一服务端 | 本地要支持多个客户端同时订阅 |
| 本地鉴权 | 无（进程内）；命令行靠能读写 `~/.duolo` | 会话 + 权限范围，每个 RPC 检查 | 本地 socket 用文件权限 + 对端用户检查就够 |
| 远程鉴权 | 扫码配对 + 端到端加密，服务器看不到内容 | 配对链接换会话，DPoP，隧道 | 不用改 |
| 网络暴露 | 无监听端口（工具网关只在回环） | 默认本机，可开局域网，或隧道 | 保持不暴露 |
| 推送通知 | 电脑判断、加密后经服务器推 | 要登录 T3 Connect | 常驻进程接手即可 |
| 桌面退出后 | 全停（macOS 关窗除外） | 桌面自带的停；后台服务继续 | **核心差距** |
| 桌面与后台服务共存 | — | 不共存：后台服务占着目录时桌面报错，只能当远程客户端 | **我们应做得更好**：桌面自动接上本机的常驻进程 |
| 升级 | Tauri 更新器装完重启，Agent 停 | 启动器换子进程，试启动、提交、回滚；能力协商 | 要有版本握手和交接 |
| 防睡眠 | 无 | `caffeinate` / `systemd-inhibit` | 要加 |
| 命令行 | 改文件，等桌面执行 | 找到运行中的服务端调 HTTP | 常驻进程接手后文件方式自动生效，以后可加 RPC 快路径 |

---

## 四、推荐方案

### 1. 常驻服务的形态

三种形态对比：

| | A. 应用不退出，转菜单栏/托盘 | B. 独立守护进程 + 系统服务 | C. 独立守护进程，由桌面应用拉起 |
|---|---|---|---|
| 做法 | 退出时销毁窗口（WebView 进程跟着释放）、隐藏 Dock 图标，Tauri 进程留着；托盘菜单里"打开""完全退出"；可选登录时以后台方式启动 | `duolod` 注册成 LaunchAgent / systemd 用户服务 / 登录计划任务，登录即运行、崩溃自拉起；桌面、TUI、命令行都连它 | 同 B 的进程，但不注册系统服务：桌面启动时发现没有就拉起一个脱离的子进程，桌面退出它不退 |
| 关界面后手机能用 | 能 | 能 | 能 |
| 开机未打开应用 | 只有开了"登录时启动"才行 | 能 | 不能（要先开一次桌面） |
| 桌面崩溃 | Agent 跟着没 | 不影响 | 不影响 |
| 桌面更新 | Agent 跟着停 | 可以只重启界面 | 可以只重启界面 |
| 无界面的 Linux 服务器 / SSH | 不行 | 行（`duolo serve`） | 行（手动起） |
| 改动量 | 小（几天） | 大（本地 RPC、终端流、插件宿主搬家、系统服务安装、升级交接） | B 去掉系统服务安装 |
| 风险 | 低；托盘在部分 Linux 桌面上要 AppIndicator | macOS 权限归属（TCC）、钥匙串、系统服务在三个平台的坑 | 同 B 去掉系统服务的坑 |

**推荐：终点是 B，但分两步走，第一步先做 A 交付最小目标。**

- A 不是白做：引擎和后台循环要先从 `main.rs`、`phone.rs` 里拆成一个不依赖 Tauri 的"宿主"（下面的 `duolo-host`），这正是 B 的第一步；
  托盘图标在 B 里也保留，用来显示后台服务状态、打开界面。
- 和 T3 Code 不同，**桌面应用不再自带一份服务**：B 落地后桌面启动时先找本机的 `duolod`，没有就拉起（C 的行为），有就直接连上，
  不出现"目录被占用、请换目录配对"这种情况。系统服务（登录自启、崩溃自拉起）是 C 之上的一个开关。
- `duolod` 不另做一个程序：和现在的 `__cli`、`__hook` 一样，用同一个可执行文件加参数（`duolo serve`，桌面包里是 `duolo-app __cli serve`）。
  好处：macOS 上权限、签名、钥匙串归属都还是 Duolo.app；不用多签一个程序；Linux 服务器上直接用独立的 `duolo` 命令。

### 2. 进程和 Agent 会话的归属

- 新建 crate `duolo-host`（依赖 engine、link、plugin-host、voice 以外的东西，不依赖 Tauri），里面是：
  `Mutex<Engine>`、手机连接（`duolo_link::Link` 和现在 `phone.rs` 的 `AppHost`）、插件宿主和它的 `Desk` 实现、工具网关（`tools.rs`）、
  全部后台循环（快照、方案、定时任务/巡检/提醒、额度、实时状态文件）、推送规则、快照生成（`view.rs` 搬过来，作为协议的一部分）。
- 桌面应用（`duolo-app`）只留：窗口、原生菜单、托盘、对话框、剪贴板、按住说话和录音（麦克风和辅助功能权限跟着界面进程）、
  系统通知和 Dock 角标、自动更新的界面、一键安装 Agent 的交互。
- **Agent 一律由 `duolod` 启动和持有**，PTY 主端、输出缓冲、VT 解析都在它那里。桌面关掉、重开，只是重新 `attach`，
  现有的"先回放缓冲再实时推送、同一把锁内完成"照用。
- `duolod` 启动时要做今天桌面启动时做的事：读登录 shell 的环境变量（`shell_env.rs` 搬进宿主，launchd 启动的进程同样拿不到 PATH）、
  安装 `~/.duolo/bin/duolo` 小脚本、设钩子程序路径、注册插件宿主的动作（`duolo_cli::host_actions::register`）。
- **重启后接回**：`duolod` 正常退出（升级、用户重启服务）前，把在跑的 Agent 记进状态（新字段 `#[serde(default)]`，例如
  `AgentSpec.resume_on_start`），启动后用会话编号接回；在等用户选、用户主动停掉的不自动接，同一个 Agent 连续失败有上限。
  这对应 T3 Code 的 `RestartContinuation`，但我们只记"要接回谁"，不做事件溯源。
- 终端界面 `duolo tui` 先保持现状（自己开引擎、自己持有 Agent，和今天桌面 + TUI 同时运行一样靠 `state.json` 协作），
  第四阶段再改成客户端。

### 3. 桌面、命令行、手机作为同一服务的客户端时的协议

**手机：不改。** `duolod` 持有 `duolo-link`，继续用 `wire.rs` 的消息、端到端加密、服务器转发。手机看到的"电脑在线"从此代表 `duolod` 在线。

**本地（桌面、以后的 TUI）：JSON-RPC 2.0，一行一条，走 Unix domain socket（Windows 命名管道）。**

- 位置：`~/.duolo/run/host.sock`（目录 0700、socket 0600）；Windows 是 `\\.\pipe\duolo-<用户 SID 的哈希>`，ACL 只给当前用户。
  另写 `~/.duolo/run/host.json`：pid、版本、协议版本、启动时间（对应 T3 Code 的 `server-runtime.json`）。
  一个数据目录只能有一个 `duolod`：独占 `host.lock`（和现在的 `link.lock` 同一种做法）。
- 为什么不用回环 WebSocket：本机端口任何本机进程都能连，还得另做令牌；socket 文件靠文件权限和对端用户检查
  （`getpeereid` / `SO_PEERCRED`）就够了，也不会被浏览器页面碰到。以后真要做网页端，再在宿主上加一个 WebSocket 入口复用同一套方法。
- 握手：客户端先发 `hello { protocol, version, client: "desktop" | "tui" | "cli" }`，回 `{ protocol, version, capabilities: [...] }`。
  不认识的方法回错误码 `hostTooOld`（和手机的 `computerTooOld` 同一思路），界面提示"后台服务版本较旧，重启后台服务以更新"。
- 方法：就是现在 `commands.rs` 里和引擎有关的那些命令，名字、参数、返回值不变（`api.ts` 的类型照用）。`api.ts` 内部把这些命令改成
  `invoke("host", { method, params })`，由 Tauri 侧原样转发到 socket；只属于界面进程的命令（录音、剪贴板、在 Finder 中显示、窗口）照旧。
  这样界面代码几乎不动，`api.ts` 仍是唯一入口。
- 服务端推送（JSON-RPC 通知）：`snapshot`（只推给订阅了的客户端，变化才推，和现在一样）、`taskEvents`、`notice`、插件的提示等。
- 终端输出：每个 `attach` 单独开一条到同一 socket 的连接，握手后切成**二进制帧**（4 字节长度 + 原始字节），不做 base64，
  键盘输入和尺寸走主连接的 `write` / `resize`。终端输出量大，单独一条连接不会把快照和命令堵在后面。
- 重连：客户端断开不影响任何 Agent；重连后重新 `hello`、要一份完整快照、按"有到第几条"补事件（`events_since`）、重新 `attach` 回放缓冲。
  和 T3 Code 一样，**断线不自动重发修改类请求**；需要幂等的（新建任务、发消息）带命令编号，宿主复用 `link.json` 现有的
  "同一个编号只执行一次"的逻辑。
- 多客户端：快照、事件广播给所有订阅者；终端尺寸按最后一次 `resize`（今天每个 Agent 已经有自己的尺寸）；
  两个桌面窗口同时打字没有额外保护，和两个人在同一个 tmux 里一样。

**命令行：第一步不改。** 它今天就是改 `state.json`、写收件箱，`duolod` 的循环会照常执行——"等应用打开才发"自动变成"马上发"。
`sentLater` 这类文案改成"后台服务没在运行"。以后可以给 `duolo send` 等加 RPC 快路径（拿到结果再返回），文件方式保留作回退。

### 4. 状态和事件的持久化

- 沿用现有的：`state.json`（`Engine::update` 加锁）、`~/.duolo/events/<任务>.jsonl`、`link.json`。它们本来就是为多进程设计的，
  `duolod` + 命令行 + TUI 同时读写没有新问题。
- 新增的都是"只增不改、带 `#[serde(default)]`"：重启要接回的 Agent、`host.json`、后台服务的设置（是否登录启动、是否防睡眠）放 `settings.json`。
- 终端缓冲只在内存：界面重开不丢（`duolod` 一直在），`duolod` 重启会丢（Agent 也是重新接回的，对话历史在事件流和 Agent 自己的会话记录里）。
- 不引入 SQLite / 事件溯源。T3 Code 那套是为它的"线程/回合/检查点"模型服务的，我们的事件流和收件箱已经覆盖了需要的部分。

### 5. 手机访问的鉴权与安全

- 远程部分不变：配对、端到端加密、服务器只见密文，电脑不监听端口。这一点比 T3 Code 的局域网/隧道方案暴露面小，建议保持，**不做局域网直连**。
- 变化在本机：以前"能控制 Agent"的是桌面进程，现在是一个常驻的 socket。保护靠：socket 文件权限 0600、目录 0700、对端用户 uid 检查；
  Windows 命名管道的 ACL。这和今天"能写 `~/.duolo/state.json` 就能让 Agent 干活"是同一个信任边界，没有放宽。
- 关了界面以后手机仍有完整权限，这是目标本身；托盘菜单里加一个"暂停手机远程控制"（断开 `duolo-link`），设置里看已配对的手机、解除配对。
- 防睡眠（建议默认开、可关）：有 Agent 在跑或有定时任务快到点时，阻止系统**空闲**睡眠（macOS `IOPMAssertion` 或 `caffeinate -i -w <pid>`，
  Linux `systemd-inhibit`，Windows `SetThreadExecutionState`）。合盖、手动睡眠拦不住，设置里写清楚。

### 6. 升级时新旧版本的兼容

- **协议只增不改**：方法、字段只加不删；双方都忽略不认识的字段；`hello` 里带协议版本和能力列表。
- **桌面比 `duolod` 新**（最常见：自动更新装了新版）：
  1. 没有 Agent 在跑：直接让旧的 `duolod` 退出、启动新的，用户无感；
  2. 有 Agent 在跑：先用旧的接着干活（协议向后兼容），顶部提示"后台服务有新版本"，用户点了或者 Agent 都停下来时再换：
     旧的记下要接回的 Agent → 停掉 → 新的启动后接回。
- **`duolod` 比桌面新**（例如命令行装了新版）：桌面对不认识的能力不显示入口，老方法照常用。
- 更新器替换 `Duolo.app` 时旧的 `duolod` 还在跑：macOS 上正在运行的文件被替换不影响已加载的进程；语言包和 Agent 清单都编译进了程序
  （`crates/duolo-core/src/i18n.rs`、`crates/duolo-agent/src/registry.rs` 用 `include_str!`），不会因为包被换掉读不到。插件目录在 `~/.duolo/plugins`，不受影响。
- 系统服务的定义（plist / unit）指向固定路径（`/Applications/Duolo.app/...` 或 `~/.duolo/bin/duolo`），升级不用改它。
  不做 T3 Code 那种"启动器 + 试启动 + 数据库快照回滚"：我们没有数据库迁移，状态文件只增不改。

### 7. 对现有功能的影响

| 功能 | 影响 |
|---|---|
| worktree、关闭任务、合并、审阅 | 代码不变，都在 `duolo_engine::ops`，换成在 `duolod` 里执行；"关闭任务前先保存"等数据安全规则不变 |
| 方案审批 | `approve_plan` 在 `duolod` 里执行，桌面和手机走同一个入口；`spawn_plan_loop` 搬进宿主，关界面后 bot 的方案照样启动 |
| 调度 bot | bot 本身是一个 Agent 任务，跟着进 `duolod`；它调用的 `duolo` 命令写文件，由宿主的循环执行；跟进、提醒、巡检都不再依赖界面 |
| 定时任务 | 最大受益：`docs/architecture.md` 里"只有桌面应用执行"改成"后台服务执行"；关界面、甚至没开过界面（系统服务）也按时跑 |
| 插件 | 插件宿主搬进 `duolod`（插件要在没界面时收事件、提供工具）。界面用到的部分：插件文件（`plugin_files.rs`，直接读磁盘，留在界面进程）、小组件和主题数据（改成 RPC）。**要单独设计**：插件请求用户同意、打开窗口这类交互在没有界面时怎么办（建议：排队，界面打开时再问；手机能答的转给手机） |
| 工具网关 / 数据库插件 | 跟着插件宿主进 `duolod`；"执行记录只保存在当前桌面进程的内存里"变成"后台服务的内存里" |
| 系统通知、Dock 角标 | 界面开着时照旧；界面关着时靠手机推送，`duolod` 不直接发系统通知（macOS 上无界面进程发通知的归属要另外验证，放到后面） |
| 语音 | 留在界面进程；手机的语音走服务器，不受影响 |
| 退出确认 | 文案和选项要改：有 Agent 在跑或配了手机时问"在后台继续运行 / 停止全部 Agent 并退出"，可以记住选择；14 种语言 |
| `duolo` 无参数打开应用、单实例 | 不变 |
| 一键安装 Agent / 登录 | 交互在界面，安装出的命令行由 `duolod` 下次启动 Agent 时找到（PATH 要重新读一次，见第 2 节） |
| 终端界面 | 第一到三阶段不变；第四阶段改成客户端 |

---

## 五、分阶段实施计划

### 第一阶段：后台常驻（应用不退出）＋拆出宿主 —— **做完即达成"关掉界面手机仍能操控"**

- **交付**：
  1. `duolo-host` crate：把 `main.rs` 的后台循环、`start_link`、`phone.rs`（`AppHost` 改成依赖宿主而不是 `AppHandle`）、`tools.rs`、
     插件宿主的 `Desk` 实现、`view.rs`、`shell_env.rs` 搬进去；桌面应用通过一个"界面接收端"（有界面时把快照、事件转成 Tauri 事件）接上。
     这一步行为不变，只是搬家，单独提交。
  2. 后台模式：退出（⌘Q、Windows/Linux 关窗口）时，有 Agent 在跑或配了手机就问"在后台继续 / 停止全部并退出"（可记住）；
     选后台继续时销毁窗口（释放 WebView）、macOS 隐藏 Dock 图标，`RunEvent::ExitRequested` 里不退出；托盘/菜单栏图标显示
     在跑的任务数和手机连接状态，菜单有"打开 Duolo""暂停手机远程控制""完全退出"。再打开时重建窗口，终端靠 `attach` 回放。
  3. 设置 → 通用：登录时在后台启动（Tauri autostart，带参数不开窗口）；有 Agent 在跑时防止电脑空闲睡眠。
- **涉及**：`crates/duolo-host`（新）、`crates/duolo-app`（`main.rs`、`phone.rs`、`tools.rs`、`plugins.rs`、`platform.rs`）、
  `app/src`（退出确认、设置页）、`locales/*.json`（14 种）、`docs/architecture.md`、`docs/mobile.md`。
- **能独立交付**：是。手机、命令行、定时任务、bot 在界面关掉后都照常（它们本来就跟着这个进程）。
- **不解决**：应用崩溃、应用更新时 Agent 仍然会停；没登录桌面用户时不跑；Linux 服务器上不能无界面运行。
- **风险**：低。Tauri 无窗口常驻、托盘在部分 Linux 桌面需要 AppIndicator；重建窗口后界面状态（选中的任务、草稿）要从后端恢复。
- **工作量**：约 1～1.5 周（搬家 3～4 天，后台模式和托盘 3～4 天，文案和三平台验证 2 天）。

### 第二阶段：独立的 `duolod`，桌面变成客户端

- **交付**：
  1. `duolo serve`：用 `duolo-host` 跑的无界面进程；`host.lock`、`host.json`、`host.sock` / 命名管道；`hello` 握手。
  2. 本地 RPC：引擎相关的命令全部走 socket，`api.ts` 内部改走 `invoke("host", …)`，Tauri 侧转发；终端输出的二进制连接；
     快照、事件的订阅；重连逻辑（一个重试主人，退避、补齐）。
  3. 桌面启动时找 `duolod`，没有就拉起（脱离父进程：Unix 新会话，Windows `DETACHED_PROCESS`），桌面退出它不退；
     第一阶段的"后台模式"变成"关界面就是关界面"，托盘改为显示 `duolod` 的状态。
  4. 重启接回：`duolod` 正常退出前记下在跑的 Agent，启动后接回；托盘/设置里"重启后台服务"。
- **涉及**：`crates/duolo-host`（RPC 服务端）、`crates/duolo-app`（变成转发层 + 界面专属命令）、`crates/duolo-cli`（`serve` 子命令、
  `sentLater` 等文案）、`crates/duolo-core`（协议类型、新的状态字段）、`app/src/lib/api.ts`、`docs/architecture.md`（"数据流""不卡住"两节重写）。
- **能独立交付**：是。界面崩溃、界面更新都不影响 Agent。
- **风险**：中高。① 136 个命令的转发要逐个确认谁属于界面进程；② 终端输出跨进程的延迟和吞吐（要量一下大量输出时的帧率）；
  ③ 插件宿主搬进 `duolod` 后，需要界面交互的插件流程要重做（见第四节第 7 条）；④ macOS 上从 `duolod` 启动的 Agent 访问"文稿""桌面"等目录、
  钥匙串时，系统把权限记在谁头上——同一个签名程序、从 app 包里启动，预期仍是 Duolo.app，要实测。
- **工作量**：约 3～4 周。

### 第三阶段：系统服务和升级交接

- **交付**：
  1. 设置里"登录时启动后台服务"改为注册系统服务：macOS 13+ 用 `SMAppService.agent`（app 包里带 LaunchAgent plist，用户在
     "登录项"里看得到、能关），macOS 12 退回写 `~/Library/LaunchAgents` 再 `launchctl bootstrap`；Linux 写 systemd 用户服务
     （提示 linger 的取舍：不开则退出登录就停）；Windows 用登录时运行的计划任务。崩溃自动拉起，连续崩溃有上限。
  2. 升级交接：桌面发现 `duolod` 版本旧时按第四节第 6 条处理；`duolo serve` 的 `--help` 和状态命令（`duolo service status`）。
  3. 文档：`docs/` 下给用户的说明（怎么开关、日志在哪、Linux 服务器上怎么跑）。
- **涉及**：`crates/duolo-app/src/platform.rs`（各系统的注册代码集中在这里）、`crates/duolo-cli`、打包配置（`tauri.macos.conf.json` 带 plist）。
- **能独立交付**：是。开机未打开应用、桌面从没打开过时手机也能用。
- **风险**：中。三个系统各自的服务管理坑（T3 Code 的 `bootService.ts` 和 `docs/user/background-service.md` 的排错表可作清单）；
  macOS 首次注册时系统会弹"已添加后台项目"的通知。
- **工作量**：约 1.5～2 周。

### 第四阶段（按需）

- 终端界面改成 `duolod` 的客户端（不再自己持有 Agent）。
- 命令行的 RPC 快路径（`duolo send` 等拿到执行结果再返回）。
- 无界面时由 `duolod` 发系统通知。
- Linux 服务器部署说明（SSH 上 `duolo serve` + 手机配对）。

---

## 六、需要拍板的决策

1. **第一阶段先做"应用后台常驻"（A）交付最小目标，还是直接做独立 `duolod`（B/C）？** 建议先 A：一周多就能交付，拆出的宿主是 B 的第一步，不白做。
2. **退出时的默认行为**：有 Agent 在跑或配了手机时，⌘Q 弹窗二选一（建议，可记住选择），还是默认后台继续、菜单里另给"完全退出"？
3. **登录时启动**：默认关、在配对手机成功后提示一次（建议），还是默认开？
4. **防睡眠**：有 Agent 在跑时默认阻止空闲睡眠（建议开），还是默认关？
5. **本地协议**：Unix socket / 命名管道上的 JSON-RPC（建议），还是回环 WebSocket（方便以后做网页端，但要另做令牌）？
6. **是否做局域网直连 / 隧道**：建议不做，继续只走服务器转发的端到端加密通道。
7. **插件在没有界面时要用户确认的事**：排队等界面打开（建议），还是转给手机确认，还是直接拒绝？
8. **第二阶段桌面和 `duolod` 的关系**：桌面自动拉起并接上本机的 `duolod`、不再自带一份服务（建议），还是像 T3 Code 一样两套并存？
