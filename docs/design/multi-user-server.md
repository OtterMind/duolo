# 多用户常驻远程服务（实施计划）

## 一、目标与范围

在一台共享系统环境（编译器、语言运行时、PATH、已安装的 Agent CLI）的远程主机上运行常驻 `duolo serve` 服务，支持：

1. **多项目并行打开**：单客户端可同时挂载本地与多台远端 Duolo Server，每个用户在远端可同时打开多个项目、跨项目 6 格分屏并行操控。
2. **常驻 Server-Client 远程操控**：客户端通过 WebSocket（`ws://` / `wss://`）连接远端 `duolo serve`；客户端关闭或断网后，服务端上的 Agent、PTY 终端、定时任务持续运行，重连或多台客户端同时在线时实时同步快照、事件流与终端输出缓冲。
3. **多用户逻辑与工作区隔离**：不同用户凭各自 Token 连接同一台 Duolo Server：
   - 用户 A 只看到用户 A 开启的项目与任务（独立 `state.json`、`wt/` worktrees、`events/`、`agent-home`、独立语言上下文）；
   - 用户 B 只看到用户 B 开启的项目与任务；
   - 每个用户可配置默认工作区路径（如 `/data/userA`、`/data/userB`），新建项目、克隆仓库、自动发现仓库与远程目录浏览默认定位到各自工作区，同时不强制锁死路径；
   - 第一阶段不介入复杂的按用户 Git 身份/SSH 密钥动态改写，共享服务端系统工具链环境。

---

## 二、分层架构与实施步骤

```mermaid
flowchart TD
    subgraph Desktop["桌面客户端 (duolo-app + app/)"]
        UI["React UI: Settings → Servers / AddProject 远端目录浏览 / Sidebar"]
        Hosts["duolo_host::hosts::Hosts (Launch::Remote + Launch::Wsl)"]
        RemoteClient["duolo_host::client::Remote (TransportRead / TransportWrite)"]
        UI --> Hosts --> RemoteClient
    end

    subgraph Wire["网络传输层 (WebSocket JSON-RPC 2.0)"]
        WS["ws:// 或 wss:// (Authorization: Bearer <token> + hello 握手)"]
    end

    subgraph ServerDaemon["远端常驻服务 (duolo serve --listen / --config)"]
        WsListener["server::ws::WsServer (TcpListener + HTTP /healthz + WS 升级)"]
        TenantRouter["server::Server (StaticAuth / SingleUserAuth 鉴权 + 租户池)"]
        HostA["ManagedHost (userA)\nPaths: <data>/users/userA/duolo\nWorkspace: /data/userA"]
        HostB["ManagedHost (userB)\nPaths: <data>/users/userB/duolo\nWorkspace: /data/userB"]
        SharedOS["共享系统环境 (shell_env, git, claude/codex, Rust/Node/Python)"]
        WsListener --> TenantRouter
        TenantRouter --> HostA
        TenantRouter --> HostB
        HostA --> SharedOS
        HostB --> SharedOS
    end

    RemoteClient <--> WS <--> WsListener
```

### Step 1：Server 核心层抽象（已完成）
- **文件**：`crates/duolo-core/src/i18n.rs`、`crates/duolo-pty/src/session.rs`、`crates/duolo-engine/src/engine.rs`、`crates/duolo-host/src/state.rs`、`crates/duolo-host/src/commands.rs`、`crates/duolo-host/src/server/{mod,auth,instance,transport}.rs`、`crates/duolo-host/src/serve.rs`。
- **内容**：
  - 线程级语言作用域 `i18n::with_locale`，消除单进程多租户语言互相覆盖。
  - PTY 多订阅者 `Session::subscribe` / `unsubscribe`，支持同一用户的多客户端同时观看同一终端、断开互不干扰。
  - `HostState` 支持非强制 `workspace` 与独立 `locale`；新增主机命令 `list_folders` 用于远程浏览服务器目录。
  - 抽出 `TransportRead` / `TransportWrite`、`ManagedHost`（`Persistent` 常驻保活 vs `Ephemeral` 父子进程退出清理）及多租户路由器 `Server`；原 `duolo serve --stdio` 重构为 `ManagedHost` 薄封装。

### Step 2：WebSocket 全双工网络层与服务端配置（`duolo-host`）
- **文件**：`crates/duolo-host/Cargo.toml`、`crates/duolo-host/src/server/ws.rs`、`crates/duolo-host/src/server/config.rs`。
- **内容**：
  - 基于工作区现有的 `tungstenite` + `rustls` 实现全双工 `WsReader` / `WsWriter`：
    - 服务端与明文 `ws://` 客户端利用 `TcpStream::try_clone` + 帧级原子写锁（`Mutex<TcpStream>`）实现 **零轮询、0% 空闲 CPU、亚毫秒级双向收发**，且不丢失 HTTP 101 升级预读缓冲；
    - `wss://`（TLS）客户端通过专用非阻塞/短超时双工驱动循环兼容 HTTPS 反向代理。
  - 支持 HTTP `GET /healthz` 探针返回 `200 OK`，WebSocket 升级时提取 `Authorization: Bearer <token>` 头（同时也兼容在首条 `hello` JSON-RPC 请求中传 `token`）。
  - 实现 `ServerFileConfig`（TOML 解析）：
    ```toml
    listen = "0.0.0.0:7500"
    data_dir = "/var/lib/duolo-server"

    [[users]]
    id = "userA"
    name = "User A"
    token = "tok_a_..."
    workspace = "/data/userA"
    ```
  - **安全守卫**：当监听非本机回环地址（如 `0.0.0.0`）时，强制要求配置有效 Token（多用户 `[[users]]` 或单用户 `--token`），拒绝无鉴权裸奔暴露到公网/局域网。

### Step 3：命令行常驻服务入口（`duolo-cli`）
- **文件**：`crates/duolo-cli/src/lib.rs`、`crates/duolo-cli/Cargo.toml`。
- **内容**：
  - 扩展 `duolo serve` 参数：
    - `duolo serve --stdio`：保持原有 WSL 单连接行为不变；
    - `duolo serve --config <server.toml> [--listen <addr>]`：按配置文件启动多用户常驻 WebSocket 服务；
    - `duolo serve --listen <addr> [--token <tok>] [--workspace <dir>]`：单用户快速启动常驻远程服务。
  - 启动时加载登录 shell 环境（`shell_env::load()`），注入内置插件注册表与当前可执行文件作为 Agent `__hook` 与 `duolo` CLI 路径。

### Step 4：客户端主机管理与远程命令补齐（`duolo-host` + `duolo-app` + `duolo-core`）
- **文件**：
  - `crates/duolo-core/src/error.rs`（新增 `UserError::HostUnauthorized { host }`）
  - `crates/duolo-host/src/client.rs`（支持任意 `TransportRead` + `TransportWrite` 的 `Remote::start_transport`）
  - `crates/duolo-host/src/hosts.rs`（`Launch::Remote { url, token }`、`HostsFile::save` 设置 Unix `0600` 权限、跳过常驻主机的 `prepare_restart`、鉴权失败不盲目重试）
  - `crates/duolo-host/src/commands.rs`（新增远端 `clone_project` / `cancel_clone` 命令，克隆到该用户的 `workspace`）
  - `crates/duolo-app/src/hosts.rs`、`crates/duolo-app/src/main.rs`（新增 `host_add_remote`，扩展 `HostView` 返回主机类型、地址、已登录用户名与默认 `workspace`，绝不向前端回传明文 `token`）

### Step 5：桌面前端「远程服务器设置」与「远端目录浏览」（`app/src`）
- **文件**：
  - `app/src/lib/api.ts`、`app/src/lib/hosts.ts`、`app/src/lib/projects.ts`
  - `app/src/components/ServerSettings.tsx`（全平台可见的「设置 → 服务器」页：添加远端 Duolo Server 地址/名称/Token、查看连接状态与所属用户工作区、重连与移除）
  - `app/src/components/SettingsDialog.tsx`（挂载 `servers` 标签页）
  - `app/src/components/AddProject.tsx`（选择远程主机时，「打开文件夹」与「更改位置」切换为基于 `list_folders` 的远端服务器目录浏览器，支持从用户默认 `workspace` 逐级浏览及直接输入任意服务器路径；开放远端 Git 克隆）
  - `app/src/components/Sidebar.tsx`、`app/src/components/TaskToolbar.tsx`、`app/src/App.tsx`（区分 WSL 与远程 Server 徽标及点击跳转；对非本机/非 WSL 的远程 Server 隐藏本机 Finder / 外部系统终端菜单项）

### Step 6：14 种语言完整国际化（`locales/*.json`）
- 先在 `locales/en.json` 增加 `error.hostUnauthorized`、`settings.servers`、`server.*`、`host.remoteBadge`、`addProject.*` 新键，再同步补齐其余 13 种语言包，确保占位符与 `check-i18n.mjs` 零告警通过。

### Step 7：端到端测试与全量验证
- **自动化测试**：
  - WebSocket 真实端口多用户并发集成测试：User A（`/data/userA`）与 User B（`/data/userB`）通过 `Hosts`（`Launch::Remote`）连接同一 `WsServer`，验证项目可见性隔离、默认工作区隔离、远程目录浏览、客户端断开重连后 Agent/Shell 保活、错误 Token 返回 `hostUnauthorized` 且不死循环重试、非回环无 Token 拒绝启动。
  - 前端 `hosts.test.ts` 补充远程 `server:*` 主机状态与路由单测。
- **提交前门禁**：
  - `cd app && pnpm build`
  - `cargo fmt --all --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test --workspace`
  - 新增代码/注释纯英文检查。

---

## 三、独立后台守护模式（桌面端与无头模式通用）

为避免依赖桌面窗口缩到系统托盘，Server 进程支持作为**独立于终端和桌面进程的操作系统后台守护进程**运行：

- **进程脱离（跨平台）**：`duolo_core::proctree::detach_command` 在 Unix 上通过 `setsid()` 进入独立会话、在 Windows 上使用 `CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`，关闭 SSH 终端或退出桌面应用都不会向后台 Server 发送挂断/终止信号。
- **单实例锁与跨平台控制面（`crates/duolo-host/src/server/daemon.rs` + `ws.rs`）**：
  - `<data_dir>/server.lock`：使用操作系统排他文件锁（`File::try_lock()`）防止重复启动，进程意外崩溃时内核自动释放锁，下次查询自动清理残留状态文件；
  - `<data_dir>/server.json`（Unix `0600` 权限）：记录 `pid`、`addr`、`url`、`startedAt`、随机 256-bit `controlToken` 与 `logFile`（`<data_dir>/server.log`）；
  - `WsServer` 同端口提供经 Bearer `controlToken` 鉴权的本机控制接口 `GET /admin/status` 与 `POST /admin/shutdown`，在 macOS / Linux / Windows 上以完全一致的方式查询运行状态与优雅关闭。
- **无头 CLI 管理命令**：
  - `duolo serve -d / --daemon [--config <server.toml> | --listen <addr> --token <tok> --workspace <dir>]`：后台脱离启动并等待就绪后返回 PID、地址与日志路径；
  - `duolo serve status [--config <server.toml>] [--json]`：查询后台服务运行状态、活跃用户数与运行中 Agent 数；
  - `duolo serve stop [--config <server.toml>]`：优雅关闭后台服务及所有活跃租户。
- **桌面端集成与退出计数修复**：
  - 「设置 → 服务器」新增「本机后台服务器」卡片（`local_server_status` / `local_server_start` / `local_server_stop`），从桌面端一键启停独立于桌面进程的后台 Server；
  - `Remote::stopping_live_agents()` 区分常驻 `Launch::Remote` 与临时 `Launch::Wsl` 主机，关闭桌面应用时不再误把常驻远程 Server 上运行的 Agent 算作将被中断的会话。

---

## 四、中继配对 Link（跨网 / NAT 穿透免配置连接）

复刻手机配对（`duolo-link`）与中继服务（`server/`）的端到端加密架构，使服务端位于内网/NAT 后且无公网 IP 时也能实现「启动即获取 Link，复制/粘贴一键连接」：

- **中继服务端扩展（`server/src/{db,store,app,relay}.ts`）**：
  - 扩展 `device.platform` 支持 `'client'`（非特权远端桌面客户端：不合并/接管主机匿名账号，不能创建配对码、删除设备、使用离线信箱/图片暂存/推送/语音，且在对等可见性与消息转发上仅与目标桌面主机互通，彼此及与手机隔离）；
  - 新增 `POST /v1/pairings/client`（同一台主机可并行保留最多 32 个未使用的客户端邀请码，并与手机配对码按 `kind` 严格隔离）与 `POST /v1/pairings/claim-client`；
  - 复用现有 `/v1/connect` WebSocket 转发并强制 `'client'` 仅发送 `transient: true`（或 `ttl: 0`）实时转发帧。
- **端到端加密中继传输（`crates/duolo-host/src/server/relay.rs` + `crates/duolo-link/src/crypto.rs`）**：
  - 复用 X25519 + HKDF-SHA256 + ChaCha20-Poly1305 加密，新增 `KeyPair::channel_as_peer`，并引入 128-bit 会话绑定（`Open { s }` + `seen_sessions`）与双向严格递增序号 `q` 防中继重放攻击；
  - 自动 DEFLATE 压缩与带上限（`MAX_PARTS`、TTL 与 32 MiB 聚合缓冲上限）的 100 KiB 分片重组，支持任意大小的 JSON-RPC 快照/diff/图片载荷穿透 256 KiB 单帧限制；
  - 邀请链接格式：`duolo://server?v=1&relay=<url>&code=<code>&key=<server_pub>&secret=<secret>&name=<name>`，客户端认领时强校验中继返回的 Host 公钥与链接内 `key` 一致（防中继 MITM）；
  - 每个一次性邀请链接在 Server 侧可绑定指定 `UserConfig`（如 `userA` + `/data/userA`），完成首包解密即以 `0600` 原子写入 `<data_dir>/relay.json`，重连与重启均自动恢复多用户隔离身份。
- **CLI、桌面端体验与自定义 `data_dir`**：
  - 无头端：`duolo serve -d --relay[=<URL>] [--data-dir <dir>]`、`duolo serve link [--user <id>] [--workspace <dir>]`、`duolo serve clients`、`duolo serve revoke <device>`；
  - 桌面端：「设置 → 服务器」默认提供「邀请链接」模式一键粘贴连接（保留「直连地址」切换），本机后台服务器卡片支持开启中继、按用户/工作区一键生成邀请链接与二维码、查看在线客户端及带二次确认的停止/吊销/移除操作；
  - 统一 5 级 `data_dir` 解析（`--data-dir` > `server.toml` `data_dir` > `settings.json` `serverDataDir` > `config.toml` `server_data_dir` > `~/.duolo/server`），并在运行期间锁定本机活跃守护进程的数据目录以防孤儿进程。
