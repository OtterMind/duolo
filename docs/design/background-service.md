# 后台常驻服务

目标：关掉 Duolo 的桌面界面后，手机照样能看任务、发消息、回答"等你选"、批准方案、新建和关闭任务；
定时任务、调度 bot 照常运行。调研参考了 T3 Code：它把 Agent 的运行和对外服务放进一个常驻进程，桌面界面、
命令行、手机都是它的客户端。

**已决定分两阶段实施。** 第一阶段由桌面进程常驻，引擎、手机连接和调度由独立的 Rust 库 `duolo-host` 持有。关窗后手机继续使用同一批会话。第二阶段把这个宿主放入本机 `duolod`，桌面程序自动连接或拉起它。八项决定见第六节。

第一至三节记录调研时的架构和差距，当前实现见第五节。文中 T3 Code 的路径相对于它的仓库根目录（https://github.com/pingdotgg/t3code ，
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
  - `spawn_snapshot_loop`（250ms）：读别的进程的修改、取新事件、生成快照推给界面，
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
| `duolo send` / bot 派活 | 话记在 `Task.inbox`，由桌面单独的线程（`live::deliver_messages`）发出 | `crates/duolo-engine/src/dispatch.rs` 的 `post_message`、`deliver_inbox`（注释"桌面应用调用"）；`lib.rs` 第 808 行起看实时状态文件判断应用开没开，文案 `cli.sentLater` "It will be sent when Duolo is open." |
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
| 自动更新 | 后台定期检查并下载到磁盘，下载好了才提示；用户点"更新并重启"后安装、结束全部 Agent、重启并接回；下次启动时先装上已下载的版本（`crates/duolo-app/src/updater.rs`） | Mac、Windows、Linux（AppImage） |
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

## 四、值不值得做：先做精简版

### 1. 能解决什么、解决不了什么

| 问题 | 现在多常见 | 精简版（同一个进程） | 独立 `duolod` |
|---|---|---|---|
| 按了 ⌘Q，Agent 全停，手机连不上 | 常见 | 解决：可以选在后台继续 | 解决 |
| 重启电脑后没打开 Duolo，手机看不到电脑、定时任务不跑 | 常见 | 解决：登录时在后台启动 | 解决 |
| `duolo send`、bot 派的活要等应用打开才发 | bot 和命令行用户会碰到 | 解决（进程一直在） | 解决 |
| 自动更新一重启，正在干活的 Agent 被打断 | 发版越勤越常见 | 基本解决：不自动重启，由用户决定时机；重启后自动接回 | 可以只重启界面 |
| 桌面界面崩溃，Agent 跟着没了 | 少见 | 不解决 | 解决 |
| 在没有图形界面的 Linux 服务器上跑 | 暂无需求证据 | 不解决 | 解决 |
| **电脑睡眠（尤其是合盖）** | 估计是手机连不上电脑最常见的原因 | 只能挡住空闲睡眠 | 一样挡不住 |

- macOS 上关窗口今天就只是隐藏，手机照常能用，所以对 Mac 用户来说，独立进程比精简版多出来的只有"界面崩溃、更新时不打断"和"无界面服务器"。
- 独立 `duolod` 的代价：第二、三阶段约 5～6 周，之后每个新功能都要跨进程、两个进程一起调试、新旧版本要兼容，
  还有 macOS 权限归属和三个平台服务管理的坑。Duolo 现在迭代很快，长期成本比一次性的开发量更值得在意。

第一阶段采用 A，在已有的桌面进程中运行服务，同时把宿主拆成库。第二阶段可沿用同一套 Agent、手机与插件代码。

### 2. 第一阶段方案

桌面负责窗口、系统集成和 Tauri 事件。`crates/duolo-host` 负责引擎、手机连接、插件宿主、工具网关、快照与后台循环。两者在同一个进程里直接调用。

#### 2.1 在后台运行，以及怎么退出

- **后台运行**的意思：没有窗口、（macOS）没有 Dock 图标，菜单栏/托盘里有一个图标；进程、Agent、手机连接、定时任务、bot 都照常。
- **什么时候进入后台**：
  - macOS 关窗口：和今天一样隐藏窗口，Dock 图标保留（这就是用户熟悉的行为，不改）。
  - macOS ⌘Q、菜单里的"退出"：有 Agent 在跑或者配了手机时，弹窗二选一："在后台继续运行"（默认按钮）/ "停止全部 Agent 并退出"，
    带"记住我的选择"（存 `settings.json`，设置 → 通用里能改回来）。没有活动会话、配对手机或已启用的自动化时直接退出。
  - Windows / Linux 关窗口：今天是退出，改成同样的二选一。
- **真正退出**：托盘菜单的"完全退出"，或者弹窗里选"停止全部 Agent 并退出"。走今天的流程（`RunEvent::Exit` 里停插件、`Engine::shutdown`）。
- 实现要点：`RunEvent::ExitRequested` 里按选择 `prevent_exit`；macOS 进后台时 `ActivationPolicy::Accessory`（隐藏 Dock 图标），
  恢复界面时换回 `Regular`。Tauri 2 的托盘需要打开 `tray-icon` 特性；Linux 上托盘依赖 AppIndicator，托盘宿主或指示器库不可用时改为最小化窗口，任务切换器仍能找回界面，Agent 和手机连接继续运行。
- 托盘菜单：打开 Duolo、工作中和等待输入的任务数（点击后打开主窗口）、手机连接状态、暂停手机远程控制（断开 `duolo-link`，再点恢复）、完全退出。
  macOS 菜单栏图标旁显示等待输入的任务数。

#### 2.2 恢复界面

后台时**窗口只隐藏不销毁**：恢复时立刻出现，选中的任务、草稿、终端滚动位置、分屏都原样还在，不用另做状态恢复。
代价是 WebView 一直占着内存（和今天 macOS 关窗口一样），可以接受；以后真要省内存再改成"隐藏很久后释放、恢复时重建"。

这些入口都要能把界面找回来（统一走 `main.rs` 的 `show_main_window`，在里面把 Dock 图标换回来再显示、聚焦窗口）：

| 入口 | 现在 | 要做的 |
|---|---|---|
| 点菜单栏/托盘图标，或菜单里的"打开 Duolo" | 没有托盘 | 新增 |
| 再次打开应用（Finder、启动台、Spotlight、开始菜单、桌面快捷方式） | macOS 走 `RunEvent::Reopen`；Windows / Linux 走单实例插件 | 确认 Dock 图标隐藏（`Accessory`）时 macOS 仍会发 Reopen，不发就改用 `applicationDidBecomeActive`；单实例回调里已调 `show_main_window` |
| 终端里运行 `duolo` / `duolo <目录>` | 单实例插件转给已运行的实例 | 不变，顺带打开目录 |
| 点系统通知 | `alerts::open_task` | 确认会先显示窗口再切任务 |
| 登录时以后台方式启动之后第一次打开 | — | 同"再次打开应用" |

恢复时如果有已经下载好的新版本，按 2.6 提示一次。

#### 2.3 登录时在后台启动

- 设置 → 通用加"登录时在后台启动 Duolo"，默认关；第一次配好手机后提示一次要不要打开。
- 用平台的用户登录启动机制注册（macOS 登录项、Windows 注册表 Run、Linux XDG autostart），启动参数带 `--background`：
  不显示窗口、macOS 不显示 Dock 图标，其余照常启动。
- 这是"登录后运行一个应用"，不是系统服务：没登录、退出登录时不跑，和今天一样。

#### 2.4 有 Agent 在干活时不让电脑睡

- 设置 → 通用加"有 Agent 在干活时防止电脑自动睡眠"，默认开。
- 只在有 Agent 处于运行中、或定时任务 10 分钟内要到点时生效，都停下来就放开。快照循环里已经有每个 Agent 的状态，在那里开关。
- macOS 用 `caffeinate -i -w <Duolo PID>` 抑制空闲睡眠，Windows 用 `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)`，
  Linux 用 `systemd-inhibit`（参考 T3 Code 的 `apps/server/src/background/KeepAwake.ts`）。代码放在 `platform.rs`。
- 挡不住合盖和手动睡眠，设置里的说明要写清楚："合上笔记本或手动睡眠时 Agent 会暂停，手机看到电脑离线"。
  菜单栏里可以显示"正在防止睡眠"。

#### 2.5 重启后自动接回 Agent

- 只在**我们自己发起的重启**（更新后重启、以后可能有的"重启 Duolo"）时接回；用户选了"停止全部并退出"的，下次打开不自动接，
  和今天一样等打开任务或手机发消息时再接；崩溃后也不自动接（避免反复崩溃）。
- 重启前：在 `Engine::update` 里把在跑的写代码 Agent 记下来（新字段，例如 `State.resume_after_restart: Vec<AgentKey>`，
  `#[serde(default)]`），连同当时是不是在干活；再 `Engine::shutdown`。
- 启动后：快照循环开始前逐个用会话编号接回（`resume_session_args`，走现有的恢复和 `retry_failed_resumes`），接完清掉这个字段；
  接不回来的（会话没了）留着不动，任务上照常显示可以重新开始。
- 重启时正在干活的那一轮会被打断。接回后是否自动替用户发一句"上次被重启打断了，请接着做"（新文案，经 `Engine::submit`）沿用已有的恢复行为。
  停在"等你选"上的不发，问题还在那里等用户。

#### 2.6 自动更新：不自动重启，用户决定什么时候换

原来的流程（`crates/duolo-app/src/updater.rs`）：后台定期检查，查到后通知界面；用户点"更新并重启"才下载、安装、结束 Agent、重启。
进程能在后台跑很多天之后，问题是：界面关着时用户看不到提示；点了就马上打断所有 Agent。现在的流程（已实现）：

1. **后台只检查、只下载**：查到新版本就在后台下载并校验签名，存到磁盘上（`~/.duolo/updates/`，重启、崩溃、关机都不丢），**不安装、不重启**；下载好之前界面不提示。
   不在运行中替换 `Duolo.app`，避免正在运行的程序和磁盘上的程序不一致（例如 Agent 调用的 `~/.duolo/bin/duolo` 已经是新版本）。
2. **打开界面时提示一次**：从后台恢复窗口、或启动后第一次显示窗口时，如果有下载好的新版本，弹一个提示：
   "Duolo X.Y 已准备好，重启后开始使用。重启时 N 个在干活的 Agent 会停下，重启后自动接上。" 按钮："现在重启" / "稍后"。
   - 选"现在重启"：按 2.5 记下 Agent → 安装 → 重启 → 接回。
   - 选"稍后"或直接关掉提示：这次打开不再提示，**下次打开界面时再提示**。设置 → 关于里的"重启以更新"按钮一直可用。
3. **用户自己完全退出时顺便装好**：选"完全退出"（或"停止全部 Agent 并退出"）时，如果有下载好的新版本，先安装再退出（不重启）；
   用户下次自己打开就是新版本，不再提示。安装失败就照常退出，下次打开时还是旧版本，再提示。
4. 后台运行期间绝不自动重启。
5. **下次启动时装上**：开着自动更新时，启动最先做的是看有没有下载好的新版本（版本比现在新、签名对得上），有就先装上再重启进新版本，
   这时还没有 Agent 在跑。装失败就删掉这个包照常启动（不会每次启动都卡在同一个坏包上），之后的检查会重新下载。

需要验证：Tauri 2 的 `Update::download` 和 `Update::install` 能分开调（现在的代码已经是分开调的）；下载好的包存在磁盘上，启动时用 `Updater::restore_update` 和 `Update::verify` 重新校验（签名里带版本号，对不上就不用）；
Windows 的安装程序会接管并结束进程（`on_before_exit`），"完全退出时安装"在 Windows 上要先停 Agent 再交给安装程序。

#### 2.7 记下电脑为什么离线

为了判断以后要不要做独立进程，也为了告诉用户手机为什么连不上：

- 桌面进程每分钟写一次心跳时间；两次之间隔了很久（比如超过 2 分钟）记为"睡眠"。
- 启动时留一个"运行中"标记，正常退出时删掉；下次启动发现标记还在，记为"异常退出"。
- 退出时记原因：用户退出、更新重启、关机/注销。
- 记在本机 `~/.duolo/uptime.jsonl`，只留最近 30 天。设置 → 手机里显示"最近离线：睡眠 3 次、更新 1 次"，
  睡眠多时提示打开 2.4 的开关。记录只保存在本机。

### 3. 对现有功能的影响

| 功能 | 影响 |
|---|---|
| worktree、关闭任务、合并、审阅 | 不变 |
| 方案审批、调度 bot、跟进、提醒、巡检 | 不变；在后台时照常运行（本来就在这个进程里） |
| 定时任务 | 不变；`docs/architecture.md` 里"只有桌面应用执行"补一句"在后台运行时也执行" |
| 手机 | 协议不变；在后台时照常收发、推送 |
| 命令行 | 不变；`cli.sentLater` 的"Duolo 打开时"改成"Duolo 运行时"（14 种语言），实时状态文件在后台时照常写 |
| 插件、工具网关 | 不变 |
| 系统通知 | 在后台时照常发（还是这个应用发的），点了恢复界面并打开任务；macOS 上 Dock 图标隐藏时角标看不到，数量显示在菜单栏图标上 |
| 按住说话 | 保持今天窗口隐藏时的行为 |
| 退出确认 | 文案和按钮改成 2.1 的二选一（`confirm.quit*`），加"记住我的选择" |
| 设置 | 通用：退出时的默认行为、登录时在后台启动、防止睡眠；关于：重启以更新 |
| 终端界面 | 不变 |
| 文档 | `docs/architecture.md` 的"数据流""跨平台""定时任务"几处关于退出的说法；`docs/mobile.md` 的"电脑离线"；README 两份同步 |

### 4. 第二阶段的独立 `duolod`

第二阶段复用第一阶段拆出的宿主，新增本机服务入口与客户端连接。

- **形态**：`duolo serve`，用同一个可执行文件加参数启动（和 `__cli`、`__hook` 一样），macOS 上权限、签名、钥匙串都还是 Duolo.app；
  桌面启动时找本机的 `duolod`，没有就拉起，有就接上——不像 T3 Code 那样桌面自带一份、和后台服务互斥。
  再往后可以注册成系统服务（macOS 13+ 用 `SMAppService`，Linux systemd 用户服务，Windows 登录计划任务）。
- **复用第一阶段的拆分**：把引擎、手机连接（`phone.rs`）、插件宿主、工具网关（`tools.rs`）、后台循环、`view.rs`、`shell_env.rs` 拆成不依赖 Tauri 的
  `duolo-host`；桌面只留窗口、菜单、托盘、对话框、剪贴板、语音、系统通知、更新界面。
- **协议**：手机不变（`duolod` 持有 `duolo-link`）。本机用 Unix socket（Windows 命名管道）上一行一条的 JSON-RPC，socket 0600、
  检查对端用户；方法沿用 `commands.rs` 的命令名，`api.ts` 内部改走转发；终端输出单独一条二进制连接；`hello` 握手带协议版本和能力，
  旧服务回 `hostTooOld`；断线不自动重发修改类请求，幂等沿用 `link.json` 的命令编号去重。
- **持久化**：沿用 `state.json`、事件 `jsonl`、`link.json`，不引入 SQLite。精简版的 2.5（重启接回）直接复用。
- **升级**：协议只增不改；有 Agent 在跑时先用旧服务，等用户同意或 Agent 都停下再换（和 2.6 同一个思路）。
- **风险**：136 个命令逐个分清归属；终端输出跨进程的延迟和吞吐；插件确认队列在宿主与桌面断开、重连时的交接；
  macOS 上从 `duolod` 启动的 Agent 访问文稿目录、钥匙串时权限记在谁头上。
- **工作量**：拆分和本地 RPC 约 3～4 周，系统服务和升级交接约 1.5～2 周。

---

## 五、实施计划

### 第一阶段：同进程后台常驻与宿主拆分

已有后台、登录、防睡眠、更新恢复和离线记录功能沿用主线实现。宿主拆分独立提交，后续调整单独验证。实现细节如下。

- `crates/duolo-host/src/confirmations.rs` 在进程中保留待授权插件，按插件 ID 和权限指纹去重。`app/src/components/DesktopPrompts.tsx` 在主窗口恢复时依次展示；关闭设置页不丢请求。配对成功后也通过这个入口提示登录启动，同一份偏好跨重启保存。
- 暂停手机远程控制在设置 → 手机里也能恢复（界面打开时托盘图标不显示）。
- 打开界面时提示更新，一小时内最多一次，免得频繁收起、打开窗口时反复弹。
- 登录时启动：macOS 是 `~/Library/LaunchAgents/<bundle id>.login.plist`，经 `open -g -a` 打开 app 包；Windows 是
  `HKCU\...\Run` 下的 `Duolo (<bundle id>)`；Linux 是 XDG autostart。Linux 的防睡眠用 `systemd-inhibit --what=idle`，
  桌面环境不认 systemd 的空闲抑制时不起作用。
- 本阶段在隔离的 macOS 桌面实例、真实测试转发服务、Swift DuoloKit 和测试 Agent 之间完成了整条链路的验收：桌面隐藏后从手机协议新建任务、收发消息、批准方案和调度、关闭任务；暂停和恢复远控后，客户端能看到对应的在线状态。macOS 的登录项已验证可注册和移除；用 `pmset -g assertions` 验证了临近定时任务时建立空闲睡眠断言，关闭设置后释放、重新开启后重建。
- 既有客户端验收覆盖 macOS 隐藏与恢复、iPhone 模拟器后台收发、无托盘 Linux 桌面的最小化与恢复。本次对 Linux ARM64 和 Windows x64 GNU 目标运行了桌面及宿主的 `cargo check --all-targets`。Windows 与真实 Linux 桌面的系统登录、托盘和空闲睡眠还需验收。

按提交拆开，每一步都能单独用：

| 步骤 | 内容 | 涉及 | 工作量 |
|---|---|---|---|
| 0 | 搬迁引擎所有权、手机和插件适配器、工具入口、快照、调度与额度循环。桌面实现 `duolo_host::Ui` | `duolo-host`、`duolo-app/src/host_ui.rs` | 独立提交 |
| 1 | 后台运行和恢复界面（2.1、2.2）：退出二选一、托盘菜单、Dock 图标隐藏和恢复、各个打开入口 | `crates/duolo-app/src/main.rs`、`platform.rs`、`app/src`（退出确认、设置）、`locales/*.json` | 2～3 天 |
| 2 | 登录时在后台启动、防止睡眠（2.3、2.4） | `main.rs`、`platform.rs`、`awake.rs`、设置页、`locales/*.json` | 1～1.5 天 |
| 3 | 重启后接回、更新不自动重启（2.5、2.6） | `crates/duolo-core/src/model.rs`（新字段）、`crates/duolo-engine`（记下和接回）、`updater.rs`、`app/src`（打开时的提示、关于页）、`locales/*.json` | 1.5～2 天 |
| 4 | 离线原因记录（2.7） | `main.rs` 或新的小模块、设置 → 手机 | 半天 |
| — | 文档、三个平台走一遍 | `docs/architecture.md`、`docs/mobile.md`、README 两份 | 1 天 |

**做完第 1 步就达成"关掉界面手机仍能操控"**（Windows / Linux 和 macOS 的 ⌘Q 都覆盖）；加上第 2 步，重启电脑后不打开界面也行。

风险：
- 低。行为都在现有进程里，最坏情况是退回今天的"退出即停止"。
- 需要实测：macOS 隐藏 Dock 图标后再次打开应用能否恢复窗口；Linux 各桌面的托盘；Windows 上"完全退出时安装"的顺序。
- 后台运行时间变长后，内存和句柄有没有慢慢涨（今天大多数人每天会退出一次，问题可能没暴露过）。第 4 步的记录可以顺便记进程内存。

### 第二阶段：桌面自动拉起或连接本机服务

按第四节第 4 条实现单实例服务、本地 JSON-RPC 和版本协商；桌面、CLI 连接同一个宿主。

**暂缓（2026-12-06）**：第一阶段的"在后台继续"已经做到关掉界面 Agent 照常运行、手机和命令行照常操作、唤出窗口
任务不中断（在隔离的 macOS 测试包里实测过）。第二阶段多得到的只是界面进程可以完全退出、界面崩溃或升级不影响 Agent，
代价是多进程的生命周期、版本和流量控制。

**2026-12-26 补充**：其中"Agent 不受 Duolo 退出、崩溃、更新影响"已经用一个更小的保管进程单独做了，见
[agents-outlive-app.md](agents-outlive-app.md)。第二阶段还剩下的好处是退出界面后手机和定时任务照常，仍然暂缓。

T3 Code 和 Orca 都把执行放在独立进程：T3 桌面自带的服务端随桌面退出，
要常驻得另装系统服务；Orca 的终端守护进程在正常退出后保留，为此处理了 socket 归属竞争（`src/main/daemon/AGENTS.md`）、
守护进程异步写入卡住（`docs/bug-reproductions/daemon-async-io-stall.md`）、升级后旧版守护进程留存、macOS 权限归属
（单独签名的辅助程序），以及按会话的输出水位线。

WSL 主机已经走同一套协议（`duolo serve`），先用它量转发的代价，数据记在场景测试的日志里（wsl-host-tests.md 第 47 条）：

| 测量 | 本机进程（macOS，debug） |
|---|---|
| 一次调用往返 | p50 32 µs，p95 62 µs（`scripts/perf/baseline-Darwin-arm64.json`） |
| 打字回显，没有别的输出 | p50 0.1～0.2 ms，p95 0.2～0.3 ms |
| 打字回显，另一个终端用 `yes` 刷屏（约 4.6 MB/s） | p50 0.1 ms，p95 0.2～0.3 ms，最慢约 50 ms |

做第二阶段时沿用这些场景；Orca 踩过的坑在设计时先避开：用文件锁保证单实例、不抢 socket 路径；握手核对版本、不让旧版
宿主留着；每个终端单独限流；加卡死探测。

---

## 六、已确认的八项决策

1. **第一阶段选 A**。桌面应用转入后台，继续持有 Agent。先将共享服务搬入独立的 `duolo-host` 库，以行为不变的独立提交交付。
2. **退出由用户选择**。有 Agent 运行或已配对手机时，⌘Q 弹出「在后台继续」和「停止全部并退出」，可记住选择，也可在通用设置里改回每次询问。窗口与托盘共用完全退出确认规则；当前记住「退出」后两处都直接退出。有活动 Agent 时是否加一次确认留待决定。已启用的自动化也受到退出保护。macOS 红色关窗按钮仍隐藏窗口。
3. **登录启动默认关闭**。首次新配对成功后提示一次，后台完成时等主窗口恢复。升级前已经配过手机的用户跳过提示；用户也可以在「设置 → 通用」开启或关闭。登录启动带 `--background`。
4. **防止空闲睡眠默认开启**。有 Agent 工作时保持电脑唤醒，用户可以关闭；沿用已有的审阅和即将执行的定时任务规则。合盖、手动睡眠、注销仍会中断连接。
5. **本机 RPC**。第二阶段使用 JSON-RPC，Unix 使用 Unix domain socket，Windows 使用命名管道；仅允许当前用户连接。第一阶段继续进程内调用。
6. **手机访问**。继续使用已配对设备、服务器转发和端到端加密。桌面不开放局域网直连端口，不新增远程隧道。
7. **插件确认**。需要桌面用户同意的操作保留在队列中，窗口恢复后逐项询问。后台运行本身不授予权限。已有的任务方案仍可按原手机协议审批。
8. **第二阶段选单一服务**。桌面启动时先连接已有的本机 `duolod`，缺失时自动拉起再连接。桌面和 CLI 共享同一组会话，桌面不再内嵌另一份服务。（暂缓；终端里的 Agent 改由保管进程留住，见 [agents-outlive-app.md](agents-outlive-app.md)。）
