# WSL 远程后台（设计稿，已定稿，实施中）

目标：Windows 上的 Duolo 能把项目放进 WSL 的 Linux 发行版里跑——worktree、git、Agent、终端、测试都在 Linux 里原生运行，
界面、语音、通知、手机仍由 Windows 上的 Duolo 负责。做法是在发行版里跑一个不带界面的 `duolo serve`，桌面应用通过
`wsl.exe` 的标准输入输出和它说话。WSL 是"远程主机"的第一种，以后 SSH 主机用同一套（换成 `ssh host duolo serve --stdio`）。

**硬约束**：Mac、Linux 用户，以及不用 WSL 的 Windows 用户，体验、性能、安装包大小都不变（第六节逐条列出怎么保证、怎么验收）。

这一份只做调研和方案，不改代码。T3 Code 读的是 `pingdotgg/t3code` 的 `main`（2026-12-05，提交 `5f43964b`），
Orca 读的是 `stablyai/orca` 的 `main`（2026-12-05，提交 `1878b6fa`），路径相对于各自仓库根目录；issue 编号指各自的 GitHub 仓库。
相关的旧设计：[background-service.md](background-service.md)（独立常驻进程 `duolod` 的设计要点在它的第四节第 4 条，本稿是它的落地版）。

---

## 结论

1. **主机（Host）成为一等概念**：每个项目属于一台主机。本机这台照旧在桌面进程里（不多一个进程、不走协议）；
   WSL 的每个发行版是一台远程主机，跑一个 `duolo serve --stdio`，拥有自己的 `~/.duolo`（状态、事件、worktree 都在 Linux 文件系统里）。
2. **连接只用 `wsl.exe --exec … duolo serve --stdio` 这一根管道**，不开 TCP 端口、不用 WSL 的 localhost 转发、不取发行版 IP、不需要令牌。
   T3 Code 大部分 WSL 连接问题都出在端口和 IP 上；Orca 后来也改成了标准输入输出桥接。
3. **WSL 里不需要 Node**：`duolo` 是一个 Rust 可执行文件，由桌面下载、校验后通过管道写进发行版。T3 Code 要求发行版里有合适版本的 Node，
   必要时还要现场编译 node-pty（要 make、g++、python3）；Orca 要往发行版里下载一份固定版本的 Node。这两类问题我们都不会有。
4. **一个项目只属于一台主机，不做"搬家"**：Windows 上的项目不转成 WSL 项目，要换就在 WSL 里重新打开（克隆）。
   Orca 先做了"Windows 端通过 wsl.exe 逐条执行命令"的旧方案，后来换成发行版里的常驻进程，为此写了上百个文件的迁移（`wsl-move`），bug 一直不断。我们一开始就用最终方案。
5. **只在有证据时才提示用户用 WSL**：最强的信号是用户打开了 `\\wsl.localhost\…` 下的文件夹。没装 WSL 的电脑上从不调用 `wsl.exe`
   （Windows 11 24H2 自带的 `wsl.exe` 一调用就会弹出安装程序）。
6. 工作量约 **7 周**，分 5 步，每步都能单独合并、单独验收；前两步在 Mac 上就能开发和测试。

---

## 一、要解决的场景

- 代码、工具链（Node / Python / Rust、Docker）都在 WSL 里的 Windows 开发者。现在 Duolo 的 Agent 是 Windows 进程，
  读 `\\wsl.localhost\…` 很慢，跑的是 Windows 版工具，经常直接跑不起来。
- T3 Code 用户实测的差距（同一台电脑，见 T3 #36674、#36654、#37045）：

  | 操作 | 在 Windows 上 | 在 WSL 里 |
  |---|---|---|
  | 给一个仓库建 worktree | 29 秒（19 万个文件的仓库 118 秒） | 9 秒（39 秒） |
  | 装依赖 | 冷启动 13 分钟，热启动 3.4 分钟 | 49 秒，10 秒 |
  | `\\wsl.localhost` 上的项目，Agent 跑一轮 | 61 秒，`git status` 超时 | 8 秒 |

  反过来，WSL 里打开 `/mnt/c` 上的项目同样很慢：`git status` 41 秒，正常是 0.1 秒（T3 #36675）。**项目和执行它的系统要在同一边。**

---

## 二、T3 Code 和 Orca 怎么做的

| 方面 | T3 Code | Orca | Duolo（本方案） |
|---|---|---|---|
| WSL 里跑什么 | 完整的 Node 服务端（`apps/desktop/src/wsl/`，约 2,700 行，加上界面部分） | 完整的 Node 守护进程 orcad（"WSL host"），复用 SSH 主机的安装机制（`src/main/wsl/orcad/wsl-orcad-deploy.ts`）；仓库里约 680 个文件带 wsl | `duolo serve`：同一个 Rust 可执行文件，复用引擎 |
| 怎么装进去 | 把服务端运行时打成归档，装到发行版的 `~/.t3` 下（`buildWslRuntimeInstallScript`）；Node 用发行版自己的，需要时现场编译 node-pty（`NODE_PTY_BUILD_SCRIPT`） | 往发行版里装 orcad，外加固定版本的 Node 运行时（`wsl-pinned-runtime.ts`、`wsl-node-runtime-prefetch.ts`）；Linux 原生模块的 glibc 下限是 2.31 | 桌面下载对应版本的 Linux `duolo`，校验 SHA-256，经 `wsl.exe` 的标准输入写进 `~/.duolo/bin/<版本>/` |
| 怎么连 | WebSocket 走 TCP：桌面扫描空闲端口，用**发行版的 IP** 连（注释说 wslhost 的 localhost 转发不可靠）；配对加 bootstrap 令牌 | 桌面本机开一个回环 socket，每个连接起一个 `wsl.exe` 做标准输入输出桥接（`wsl-orcad-stdio-bridge.ts` 注释：避开 WSL localhost 转发，它启动时会拒绝连接、还受网络模式影响） | 一个长期存在的 `wsl.exe --exec` 子进程，协议就走它的标准输入输出 |
| 发行版保活 | 服务进程在跑 | 单独起一个"holder"进程（`wsl-distro-holder.ts`），否则 WSL 会把空闲的发行版停掉 | 连接本身就是一个挂着的 `wsl.exe`，连着就不会被停 |
| 判断装没装 WSL | `isAvailable`；曾经在没装 WSL 的电脑上弹出安装提示，修好以后又退回了（T3 #27723） | 读服务注册表 `WSLService` / `LxssManager`，不启动任何进程（`wsl-installation.ts` 注释：24H2 的 `wsl.exe` 一调用就弹安装程序；`Lxss` 键在没装 WSL 时也可能存在） | 同 Orca：只读注册表 |
| 模式 | "WSL 后端和 Windows 后端一起跑"，或者"只用 WSL"（切换要重启应用） | 设置 → 实验功能里打开；旧方案（Windows 端逐条调用 `wsl.exe`）和新方案（WSL host）并存，靠"搬家"迁移 | 不分模式：本机这台一直在，WSL 主机是额外加的，不重启 |
| 项目在哪 | 项目留在原来的文件系统上，开在哪个后端就由哪个后端跑 | 同一个项目可以从"Windows 上的 git"转成"WSL 里的 git"，带一堆阻断条件（`wsl-drive-project-copy.ts`） | 项目只属于一台主机，不转换 |
| 环境变量 | 用登录 shell 取 PATH（`wsl.exe --exec` 不读 profile） | 同样走登录 shell；输出里会混进发行版的欢迎信息，要用标记圈出来 | 复用现有的 `shell_env.rs`（本来就是为从 Dock 启动的 Mac 应用读登录 shell 环境写的，开头结尾带标记） |
| 账号 | 发行版里的账号单独登录 | 把 Windows 上的账号配置复制进发行版（`claude-profiles/wsl/`） | 每台主机各管各的账号；以后再加"把 Windows 的登录复制过去" |
| 手机 | 手机直连各个后端 | 手机通过中继连到 WSL host | 手机仍然只连桌面，桌面合并各主机的数据 |

**两家最后殊途同归**：完整的后台进程跑在发行版里，桌面只当客户端。差别在于怎么连（T3 走 TCP，Orca 走标准输入输出）、
WSL 里要不要 Node（都要），以及是不是一开始就这么做（Orca 不是，付出了迁移的代价）。

---

## 三、他们踩过的坑，和我们在设计上怎么避开

按根因归类。每一类给出代表性的 issue，再写我们的做法。都是常规做法，不靠冷门技巧。

| # | 问题 | 代表 issue | 根因 | 我们的做法 |
|---|---|---|---|---|
| 1 | 一直卡在"Connecting to WSL…"、连不上 | T3 #14393、#13738、#5211（取到了 Docker 网桥的 IP）、#26200（端口被占用）；Orca #54432 | 走 TCP：要取发行版 IP，依赖 NAT 或镜像网络、localhost 转发 | 不走网络，只用 `wsl.exe` 的标准输入输出（第四节第 3 条）。连接失败只会是"进程起不来"或者"握手失败"，两种都能给出具体原因 |
| 2 | 令牌、配对、鉴权出错 | T3 #16826、#17367、#27865、#11567；T3 #9056（UI 说"仅本机"，实际绑定在 0.0.0.0） | 网络服务就得有鉴权，而桌面和 WSL 后台之间又要互相信任 | 管道是桌面自己启动的子进程，天然只有它能连，不需要令牌，也不监听任何端口 |
| 3 | WSL 起不来时整个应用不可用 | T3 #14393（只用 WSL 模式一直在连接）、#25262、#23372（更新后 8 分钟没有窗口） | WSL 被做成了"主后端"，或者启动要等它 | 本机这台永远在进程内、先显示；WSL 主机在后台连接，出问题只影响它自己的项目，显示原因和"重试"（第四节第 5 条） |
| 4 | 界面卡死 | Orca #53572（通过 `wsl.exe` 执行 git，请求越积越多）、#20497（在 IPC 线程里同步启动子进程）、#11363 | 每条命令都起一个 `wsl.exe`（Orca 实测在低配电脑上每次约 180 毫秒），而且在主线程上等 | 不逐条调用 `wsl.exe`：git、文件、进程都由发行版里的 `duolo serve` 自己做。桌面对主机的每次调用都是异步的、带超时；沿用"不在引擎锁里做费时间的事"的规则 |
| 5 | 版本不一致、升级坏掉 | T3 #48433（装进去的二进制被截断了还标成完成，崩溃循环）、#19735（旧的服务端没退，挡住了重连）；Orca 的 incumbent / rollback 逻辑一大堆 | 后台进程和桌面各自升级，生命周期不同 | 桌面和 `serve` 必须是**同一个版本**，握手时核对；`serve` 是桌面的子进程，桌面重启它就跟着重启。安装时先写临时文件，校验 SHA-256，跑一遍 `--version`，成功了再改名（第四节第 4 条） |
| 6 | 关了应用，WSL 里的进程还在 | Orca #19316（只结束了 `wsl.exe`，Linux 里的进程留下了） | Windows 的作业对象管不到发行版里的进程 | `serve` 读到标准输入结束（EOF）就当作退出：先停所有 Agent（Linux 上用现有的 `proctree`），再退出。桌面正常退出时先发 `shutdown`，等不到回应再关管道 |
| 7 | WSL 里的命令用了 Windows 的东西 | Orca #26290（WSL 里的 Claude 跑了 Windows 的 `claude-hook.cmd`）、#48483；T3 #16365（WSL 里出现 Windows 路径） | Windows 和 WSL 共用了配置目录，或者两边路径混用 | 每台主机用自己的家目录、写自己的 hook（指向自己的 Linux `duolo`）；路径以主机为准，桌面只在"在资源管理器 / VS Code 里打开"时做转换 |
| 8 | 账号、用量在两边串了 | Orca #45251（换了账号，WSL 那边没跟上）、#48914（Windows 加 WSL 时看不到用量）；T3 #7858（同一个会话记录目录在两边各算一次，用量翻倍） | 账号是全局的，主机却有两台 | 账号和用量**按主机**算：用量表显示的是当前任务所在主机的账号；从不跨主机读会话记录 |
| 9 | 手机看不到 WSL 里的任务 | Orca #57733、#44799；T3 #16817、#13048 | 手机的数据模型只认识一台电脑 | 从第一版就把主机写进手机协议（第四节第 9 条） |
| 10 | 插件、bot 看不到 WSL 项目 | Orca #51917、#30852（插件）、#46387、#50215（bot） | 这些功能只接了本机 | 插件宿主和 bot 通过同一个"按主机转发"的接口办事（第四节第 11 条）；第一版做不到的地方明确提示，不让它悄悄失效 |
| 11 | 没装 WSL 的电脑也弹出 WSL 安装 | T3 #27723（修好后又被退回了） | 用调用 `wsl.exe` 的方式来探测 | 只读注册表，不启动进程；探测函数要有单元测试 |
| 12 | 非英文 Windows 上报错是乱码 | Orca #51600 | `wsl.exe` 的输出是 UTF-16 | 发行版列表读注册表（`HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`），不解析 `wsl.exe -l` 的输出；必须调用时加环境变量 `WSL_UTF8=1` |
| 13 | 用错版本的工具、PATH 不对 | T3 #35168（发行版的系统目录排在了登录 shell 的 PATH 前面）、#3709（Node 版本低，静默退出） | 环境是拼出来的 | 用登录 shell 读到的 PATH，原样使用；不依赖 Node |
| 14 | 自定义挂载点、ARM 版 Windows | Orca #57157（`automount root` 不是 `/mnt`）；Orca #22186 / T3（ARM64 缺少原生模块） | 写死了 `/mnt/c`；原生模块没出 ARM 版 | 路径转换交给发行版里的 `wslpath`；我们已经发布 `linux-aarch64` 版 |
| 15 | SSH 签名、gpg、凭据 | T3 #5740（`SSH_AUTH_SOCK` 没传下去）、#45720（gpg 反复弹出 pinentry）、#23603（`gh` 每调用一次就漏一个 dbus-daemon） | 后台进程的环境和用户终端不一样 | 登录 shell 的环境整份带过来（profile 里设置的 `SSH_AUTH_SOCK` 也在内）；后台的 git 读操作不触发签名；`gh` 和 dbus 的问题放进测试清单逐项验证 |
| 16 | 项目和执行它的系统不在同一边，很慢 | T3 #37045、#36675、#36674 | 用户不知道应该放在哪一边 | 第五节：发现时提示，告诉用户怎么做 |

**他们一直没解决、我们要正面处理的用户问题**：
- **"放在哪一边"没人告诉用户**：两家都是用户自己踩到慢了才知道。我们在打开文件夹时就判断（第五节）。
- **两套后端、两种模式，用户搞不清**：T3 有"WSL 后端"和"只用 WSL"两个开关，切换要重启；Orca 有实验开关、旧方案、新方案和搬家。我们只有一种：主机列表里多一台。
- **WSL 那边的功能总是缺一块**：插件、bot、用量、手机都缺过。我们把"按主机转发"做成唯一的路径，新功能自然覆盖 WSL；做不到的地方在界面上明说。

---

## 四、方案

### 1. 主机

- `HostId`：`local`（本机），`wsl:<发行版名>`；以后加 `ssh:<名字>`。
- 主机列表存在桌面这边的 `~/.duolo/hosts.json`（新文件，Windows 上才会出现）。`state.json` 和 `Project` **一个字段都不加**：
  WSL 主机上的项目记在 WSL 自己的 `~/.duolo/state.json` 里，每台主机的状态还是原来的格式，各管各的。
- 任务编号**在每台主机内部**递增（和现在一样），所以对外的身份是"主机 + 任务编号"。本机的任务不带主机字段，等于 `local`。

**没选的方案**：在桌面上把远程任务映射成一个全局编号，这样界面和手机都不用改。但 WSL 里的 `duolo` 命令（Agent 和 hook 都会调用它）
用的是 WSL 自己的编号，两套编号会对不上，到处要转换。T3（environmentId）和 Orca（hostId）都是显式带主机的，我们也这样做。

### 2. 什么在哪边跑

| 在 WSL 主机（`duolo serve`） | 在桌面（Windows） |
|---|---|
| 引擎、`state.json`、事件流、worktree（`~/.duolo/wt`，ext4 文件系统） | 窗口、托盘、菜单、快捷键、设置 |
| Agent 进程（终端模式的 PTY、聊天模式）、hook、会话记录、信任设置 | 语音（录音和识别；热词向主机要文件名、代码名） |
| git、改动统计、合并、PR（主机上的 `gh`） | 系统通知、任务栏角标（规则仍由主机上的 `notify.rs` 判断，桌面只负责显示） |
| 这台主机上项目的定时任务、巡检 | 手机连接（`duolo-link`），合并各主机的数据 |
| Agent 的安装、账号和用量 | 更新、下载 Linux 版 `duolo` |
| 用户在任务里开的终端 | 打开网址、在资源管理器 / VS Code 里打开（主机发请求，桌面执行） |

原则（和 T3 的 "Ownership boundaries" 一致）：**执行留在拥有工作目录的那台机器上**。WSL 那边从不直接调用 Windows 程序，需要时请桌面去做。
这样也不受 WSL interop 的问题影响：Orca 专门写了 `wsl-interop-health.ts`，修 systemd 发行版停止时把 interop 注册清掉的 bug。

### 3. 连接和协议

- **启动**：`%SystemRoot%\System32\wsl.exe -d <发行版> --exec /home/<用户>/.duolo/bin/<版本>/duolo serve --stdio`。
  - 用绝对路径调用 `wsl.exe`（Orca #45172：从 PATH 找的话，可能在当前目录里找到一个假的）。
  - 用 `--exec`，不走 `--`：`--` 会让 `wsl.exe` 展开参数里的 `$变量`、改坏引号（Orca 的 `cross-platform-support.md`、T3 `runWslShell` 的注释都踩过）。
  - `--exec` 不读 profile，所以 `serve` 启动时自己读一遍登录 shell 的环境，复用 `shell_env.rs`（现在只在 macOS 上用，改成所有 unix 都能用）。
- **进程**：桌面用 `duolo_core::process` 启动它，放进作业对象，和别的子进程一样管理。标准错误写进桌面的日志文件 `~/.duolo/logs/host-wsl-<发行版>.log`。
- **格式**：一行一条 JSON-RPC 2.0（和 MCP 的 stdio 传输、我们插件宿主的协议同一种）。
  - 请求和响应：方法名沿用 `commands.rs` 里的命令名，参数结构不变。
  - 主机主动推送：`snapshot`（`view.rs` 的快照，带 `rev`，只在变化时推）、`task-events`、`terminal-output`、`notify`、`open-url` 等。
  - 终端输出用 base64 放在通知里，按 16 毫秒合并一批再发。先这么做，测完吞吐量再决定要不要改成二进制帧。
- **顺序**：命令各在自己的线程上跑，互不等待；终端输入（`duolo_host::in_order::COMMANDS`）例外，两端都按到达的先后一条条
  处理，否则连着按的两个键会乱序。桌面只排"发出去"，不等回复；要几秒的（等插件钩子的发送消息和口述、换 Agent）只排开始，不挡住后面的按键。
- **握手**：连上后第一条是 `hello { version, protocol, os, arch, glibc, distro }`。版本和桌面不同时直接断开，重新安装对应版本（见下一条）。
- **断线**：修改类的请求不自动重发；幂等沿用 `link.json` 里命令编号去重的做法（和手机一样）。已经连上的主机意外断开后，
  按 2、5、15、30、60 秒自动重连（`duolo_host::hosts::RETRY_AFTER`），要用户处理的错误（版本不一致、处理器不支持）不重试，
  用户自己断开的不重连。
- **超时**：桌面对主机的每个调用都有超时：界面的命令最多等 5 分钟（合并、提 PR），桌面自己的循环、手机、插件最多 10 秒，
  超时报"主机没有响应"；快照循环从不直接等主机（手机要的那部分总览在后台取）。主机卡住只影响它自己。
- **安装中**：第一次连接或升级后要下载、安装 `duolo` 时，状态是"正在安装 Duolo…"，不让人以为卡在"连接中"。

### 4. 把 `duolo` 装进 WSL、升级

- 二进制：发版时已经有 `duolo-<版本>-linux-<x86_64|aarch64>.tar.gz`，旁边带 `.sha256`。
- 安装流程（桌面在后台执行，全程有进度显示）：
  1. 桌面从 GitHub Release 下载（用 Windows 的网络和代理设置。WSL 里的网络经常因为公司代理、DNS 不通，所以不在 WSL 里下载），在 Windows 上校验 SHA-256。
  2. 通过 `wsl.exe --exec sh -c 'cat > ~/.duolo/bin/.<版本>.tmp'` 把文件从标准输入写进去（不经过 `\\wsl$` 的文件共享，也不需要 WSL 能上网）。
  3. 在发行版里 `chmod +x`，跑一遍 `--version`，确认能运行、版本对，再改名成 `~/.duolo/bin/<版本>/duolo`，写一个 `ready` 标记。
  4. 只保留当前和上一个版本，其余的删掉（T3 的 `sweepStale` 也是这么做的）。
- **桌面下载到新版本时**，顺便把对应的 Linux 版准备好、写进发行版，这样重启后不用等。
- **能不能在发行版里跑**：原来 Linux 版 `duolo` 动态链接了 `libasound`（语音：`duolo-tui` → `duolo-voice` → `cpal`）、
  `libssl`（数据库插件的 `native-tls`）和 `libdbus`（`dbus-secret-service`）。WSL 自带的 Ubuntu 是最小安装，很可能没有 `libasound2`，
  `duolo` 会直接起不来；对 `install.sh --cli-only` 的服务器用户也是同样的问题。实际做法（比原先设想的 rustls 改动小，行为不变）：
  - 语音做成 feature（`duolo-cli` 默认开），单独的 Linux 版用 `--no-default-features` 编译，不带语音（远程终端本来就没有麦克风），
    按 ⌃Space 时提示"这个 duolo 命令不带语音输入"；
  - `native-tls` 和 `keyring` 在 Linux 上打开 `vendored`，OpenSSL 和 libdbus 编译进程序；证书仍用系统的（`native-tls` 会去找），
    钥匙串照常可用（WSL 里没有的话和以前一样报错）；
  - 只依赖 glibc，下限 2.31：在 Ubuntu 20.04 的容器里编译（`scripts/ci/build-linux-cli.sh`，CI 和发版共用），Ubuntu 20.04、
    Debian 11 起都能用（2026-12-06 改：原先在 22.04 上编译要 2.35，内网 Windows 上实测 Ubuntu 20.04 装不上；Orca 的下限也是 2.31）。
    装之前探测发行版的 C 库，太旧或者是 musl（Alpine）时在下载前就说明（`wslGlibcTooOld`、`wslNoGlibc`）；
  - CI 的 `linux-cli` 任务：`scripts/ci/check-linux-deps.sh` 检查链接的库和最高 `GLIBC_` 版本，
    `scripts/ci/remote-host-containers.sh` 在干净的 `ubuntu:22.04`、`ubuntu:24.04`、`debian:bookworm-slim` 容器里，
    用桌面端自己的安装脚本和连接代码（`docker exec` 代替 `wsl.exe`）装上、启动 `serve`、跑命令、断开，确认没有进程留下；
    `wsl` 任务在 Windows 上装一个真的 Ubuntu 发行版，WSL 2 和 WSL 1 各一次（GitHub 的 Windows 机器现在能跑 WSL 2），从注册表检测到通过 `wsl.exe` 跑完同样的流程。
  - musl 完全静态链接留作以后的选项。

### 5. 生命周期

| 时机 | 行为 |
|---|---|
| Duolo 启动 | 先显示窗口和本机的项目。**有打开的任务或启用的定时任务**的 WSL 主机在后台连接；其余的等用户展开或打开它的项目时再连（连接会启动发行版，Orca 的注释也强调"不是用户操作就不要启动发行版"） |
| 连接中、失败 | 这台主机的项目行显示状态："正在连接 Ubuntu…"、"Ubuntu 没有启动成功：<原因>"，带"重试"和"查看日志"按钮；按指数退避自动重试。本机的项目照常可用 |
| 运行中 | 一直挂着的 `wsl.exe` 让发行版保持运行，不需要额外的 holder 进程 |
| 界面隐藏、在后台运行 | 和本机一样，连接和 Agent 都保持着（后台运行已经在 [background-service.md](background-service.md) 里实现） |
| 退出 Duolo | 先给 `serve` 发 `shutdown`，`serve` 结束所有 Agent 后退出；5 秒内没退就关管道，`serve` 读到 EOF 后照样清理 |
| 桌面崩溃 | 管道断开，`serve` 读到 EOF，清理后退出 |
| 重启后 | 和本机一样，按记下的会话编号接回（复用 background-service 第 2.5 条做的接回逻辑） |
| `wsl --shutdown`、发行版被停 | 当作断线处理：项目显示"已停止"，提供"启动"按钮；不自动重新拉起，免得和用户的操作对着干 |

和 T3 不同：我们没有"WSL 里的后台进程比桌面活得更久"这种模式。好处是升级、版本、两边各有一个后台进程这些问题统统不存在；
代价是退出 Duolo 后，WSL 里的 Agent 也会停（现在本机就是这样）。想让 Agent 一直跑，用已有的"在后台继续运行"。
等以后独立的 `duolod` 做出来，WSL 主机也换成常驻的那一种。

### 6. 路径

- 主机上的路径一律是 Linux 路径。桌面把它当成**不透明的字符串**来显示，从不自己拼接。
- 只有这几处需要转换，全部放在 `platform.rs` 的一个纯函数模块里，配单元测试：
  - 在资源管理器里打开：`\\wsl.localhost\<发行版>\home\…`；
  - 在 VS Code 里打开：`code --remote wsl+<发行版> <Linux 路径>`；
  - 用户把 `\\wsl.localhost\<发行版>\…` 拖进来、或者在文件夹选择框里选中：转换成"WSL 主机 + Linux 路径"（第五节）；
  - 终端里的 Windows 路径链接（比如 `C:\…`）：请主机用 `wslpath` 转换后再打开（T3 #16365）。
- 粘贴图片或文件：桌面先把文件写到主机的 `~/.duolo/tmp/paste/`，再把 Linux 路径交给 Agent（现在交的是 Windows 上的临时文件路径，WSL 里的 Agent 读不到）。

### 7. Agent、账号、hook

- **安装 Agent**：复用现有的"Duolo 帮你装 Claude Code 和 Codex"流程，在 WSL 主机上执行 Linux 版的步骤。
  Claude Code 和 Codex 都有不依赖 Node 的官方安装方式；npm 方式要求有 Node，没有的话在提示里写清楚。
- **登录**：主机发 `open-url`，由桌面在 Windows 浏览器里打开。登录回调要访问 WSL 里的回环端口，依赖 WSL 的 localhost 转发
  （T3 #10907 在这里出过问题），**要在 NAT 和镜像两种网络模式下都实测**；不通的话，退回到 CLI 自带的"复制授权码粘贴"方式。
- **多账号和自动换号**：按主机分开，各自存在各自的 `~/.duolo` 下。第一版在 WSL 里单独登录；第二版加"把 Windows 上已登录的账号复制到 WSL"，要用户确认（Orca 现在就是这么做的）。
- **hook、信任设置**：`serve` 写的是 WSL 家目录下的 `~/.claude/settings.json`、`~/.claude.json`、`~/.codex/config.toml`，
  hook 指向 `~/.duolo/bin/<版本>/duolo`。Agent 的环境变量里把这个目录放进 PATH，这样 Agent 能直接调用 `duolo`；**不改用户的 shell 配置文件**。

### 8. 界面

- **界面里怎么指代远程任务**（`app/src/lib/hosts.ts`）：后端和协议里任务显式带主机（决策 2）；界面里为了不改动几十个组件，
  远程任务的编号映射成 `主机号 × 2³² + 主机上的编号`（主机号是主机 id 的 FNV 哈希，重启后不变，存下来的窗格布局仍然对得上），
  远程项目的 id 是 `主机 + \u001f + 主机上的 id`。`api.ts` 的 `invoke` 只有一个入口：参数里的任务、项目属于远程主机时，
  换回主机上的编号，改走 `host_call`；新建、复制出的任务编号再映射回来。本机的任务编号远小于 2³²，走的还是原来的调用，
  没有远程主机时快照原样使用（单元测试守着）。
- 只有一台主机时（所有 Mac 用户、不用 WSL 的 Windows 用户），界面和现在**完全一样**。
- 有多台时：
  - 侧边栏的项目名旁边加一个小标识（企鹅图标加发行版名，悬停提示经过翻译）；不多加一层分组。
  - 任务顶栏显示主机；用量表显示的是当前任务所在主机的账号。
  - 添加项目（`⌘O`）多一个"位置"：本机 / WSL: Ubuntu / …；新建文件夹、克隆、查找本机的仓库，都在选定的主机上执行。
  - 设置里加一个"WSL"页（只在 Windows 上有）：列出发行版和它们的状态、Duolo 版本、连接 / 断开、日志、"保持连接"开关。
- 所有文案先加进 `locales/en.json`，再补齐 14 种语言；命令本身（如 `wsl --install`）不翻译，作为占位符放进句子。

### 9. 手机

- 手机还是只连桌面（端到端加密、不开端口，这些都不变）。桌面的 `AppHost` 把各主机的总览、事件合并起来，命令按主机转发。
- 手机协议（实际做法，2026-12-06）：和桌面界面一样，远程任务的编号由桌面编成 `主机号 × 2³² + 主机上的编号`
  （`duolo_host::hosts::remote_task`，和 `app/src/lib/hosts.ts` 同一个算法，两边测试钉着同一组值），项目 id 是
  `主机 + \u001f + id`；总览里的项目和任务只多一个可选的 `host`（主机名，显示用）。手机原样用这些编号发 `fetch`、命令，
  桌面按编号找到主机，换回主机上的编号转过去（`phone_events`、`phone_execute` 等主机命令），新建任务的编号再编回来。
  - 比原来设想的"命令里带 `host`"好在：编号不会撞，旧版手机 App 不认识 `host` 也照样能看、能操作 WSL 里的任务，
    不用按手机版本过滤；手机的本地数据库不用改。
  - 每台主机自己算它那部分总览（最后一句话、在等的提示、分支要在有引擎的地方算），桌面合并；主题、提醒只在桌面。
  - 提醒：主机在任务状态变化时推 `task-states`，桌面把远程任务的状态交给插件（内置的通知插件因此也提醒它们）、
    发系统通知、推到手机、算进托盘角标；推给手机的总览和事件也带上各主机的。手机的 Agent 列表并上各主机装的。
  - 定时任务：WSL 主机上的定时任务也合并进界面和手机的列表（编号和任务一样编码，项目名后面带主机名），启用、停用、
    立即运行、编辑、删除都转到它的主机；在 WSL 项目上新建的定时任务建在那台主机上。方案属于调度 bot，bot 只在桌面上，
    主机上没有方案。
  - 主机意外断开时它上面的 Agent 已经停了，重连后不会自动恢复（和本机 Duolo 崩溃后一样），要在任务里点恢复。
    定下来的（2026-12-06）：不自动恢复，免得用户不知情时又跑起一个 Agent。
  - 桌面更新重启和本机一样接回 Agent：重启前每台连着的主机标记它在跑的 Agent（`prepare_restart`，最多等 10 秒），
    主机的 `serve` 下次启动时接回，只接一次。

### 10. 命令行、bot、插件、定时任务

- **WSL 里的 `duolo` 命令**：在 WSL 主机上原样可用（`duolo review reply`、`duolo automation add` 等），因为它操作的就是 WSL 自己的 `~/.duolo`。现有的多进程协作方式（`state.json` 加锁、`adopt`）不用改。
- **定时任务**：由所在主机的 `serve` 执行。桌面开着、主机连着就会运行；错过的按现有规则补跑。
- **调度 bot**（实际做法，2026-12-06）：bot 在桌面主机上，靠 `duolo status`、`duolo send` 等命令工作。WSL 里的任务写成
  `wsl:Ubuntu/12`：
  - `duolo status`（含 `--json`）、`duolo ls` 在本机的后面接上 `hosts.json` 里每个 WSL 主机的结果，项目和任务改写成
    `wsl:<发行版>/…`，JSON 里带 `host`；问不到的主机列在 `unreachable_hosts` 里，不悄悄漏掉。
  - 带任务的命令（`send`、`answer`、`close`、`rename`、`diff`、`log`、`report --task`）遇到 `wsl:…` 时，用 `wsl.exe` 在发行版里
    执行同一条命令（换成发行版里的编号），用的是桌面装进去的那个 `duolo`，输出原样交回。没装时提示去设置 → WSL 连接一次。
  - 比原来设想的"通过桌面的工具网关转发"简单：不需要网关和鉴权，WSL 里的 `duolo` 本来就能操作自己的任务。
  - 方案（`duolo plan propose`）里出现 WSL 主机的项目或任务时，明确报"方案还不能在 WSL 主机上开工"，并说怎么做。
  - 测试：`crates/duolo-cli/tests/wsl_cli.rs` 用一个替身 `wsl.exe` 在 Mac / Linux 上跑全流程；CI 的 `wsl` 任务用真的 `wsl.exe` 再跑 `status --json`。
- **插件**：插件宿主留在桌面。`Desk` trait 里涉及任务、项目的调用，按主机转发。插件要直接读写任务目录的那部分能力，
  第一版对 WSL 项目返回明确的"暂不支持 WSL 项目"错误，并在界面上显示，不让它悄悄失效（Orca #51917 的问题就是悄悄失效）。

---

## 五、怎么判断用户需要 WSL，以及怎么告诉用户装什么、用什么命令

### 1. 判断（只在 Windows 上）

**探测的成本**：读注册表，不启动进程。
- 装没装 WSL：看服务键 `WSLService` 或 `LxssManager` 在不在。
- 有哪些发行版、各是 WSL 1 还是 2、默认是哪个：读 `HKCU\…\Lxss` 下各个子键的 `DistributionName`、`Flags`，以及 `DefaultDistribution`。
  是不是 WSL 2 看 `Flags` 的 `0x8` 位（`LXSS_DISTRO_FLAGS_VM_MODE`）；子键的 `Version` 是发行版文件系统的格式版本，新发行版不论跑在 WSL 1 还是 2 都是 2。
  Orca 读的是 `Version`，所以它按注册表判断 WSL 1 实际不起作用（CI 的 WSL 1 测试发现的）。

注册表以外的检查（会启动发行版）只在**用户自己操作**时做。

| 信号 | 强弱 | 怎么处理 |
|---|---|---|
| 用户打开、拖入、或者在选择框里选了 `\\wsl.localhost\<发行版>\…` 或 `\\wsl$\…` 下的文件夹 | **强**（证据确凿，留在 Windows 上会慢好几倍） | 弹一次选择："这个文件夹在 WSL（Ubuntu）里。在 WSL 里运行会快很多，用的也是你在 Ubuntu 里装的工具。"〔在 WSL 里运行（默认）〕〔仍在 Windows 上运行〕 |
| 新手引导时，Windows 上找不到 `claude` / `codex`，同时有**正在运行**的发行版（只读注册表加 `wsl.exe -l --running`，不会启动发行版） | 中 | 引导页多一个选项："你的 Agent 可能装在 WSL 里——在 WSL 里使用 Duolo"，不默认选中 |
| WSL 主机上打开的项目位于 `/mnt/<盘符>/…`（Windows 的盘） | **反向**的强信号 | 项目行上一条可关闭的提示："这个项目在 Windows 磁盘上，在 WSL 里读写会很慢。把它克隆到 Linux 的家目录会快很多。"〔复制克隆命令〕〔在 Windows 上运行〕 |
| 项目在 Windows 磁盘上、Windows 上能找到 Agent | 无 | **什么都不提示**。这是大多数 Windows 用户，保持原样 |
| 没装 WSL | 无 | 不主动提示；只在设置 → WSL 页里说明好处，并给出安装命令 |
| Mac、Linux | — | 这部分代码根本不会编译进去 |

所有提示每种只出现一次，可以关掉，关掉后在设置 → WSL 里还能找到。

### 2. 告诉用户装什么、用什么命令

原则：
- 能替用户做的就直接做（下载、安装 `duolo`，安装 Agent）。
- 需要管理员权限或 `sudo` 的，给出能直接复制的命令；或者**在那台主机上开一个终端，把命令填好**，用户自己按回车、输密码。Duolo 本来就有内置终端，这比让用户另开一个窗口顺手。

| 情况（怎么发现） | 提示 | 命令 |
|---|---|---|
| 没装 WSL（注册表） | 在 PowerShell（管理员）里运行下面的命令，完成后重启电脑 | `wsl --install` |
| 装了 WSL，没有发行版（`Lxss` 是空的） | 装一个 Linux 发行版，推荐 Ubuntu | `wsl --install -d Ubuntu` |
| 发行版是 WSL 1（`Flags` 没有 `0x8` 位） | 能用；第一次连接时提示限制（Agent 自带的沙箱、Docker 用不了，大仓库慢），可以转换，也可以"仍然使用" | `wsl --set-version <发行版> 2`（转换失败多半是没开虚拟化：在 BIOS 里打开，或者继续用 WSL 1） |
| WSL 太旧（`wsl.exe` 不支持 `--exec`，或者握手失败） | 更新 WSL | `wsl --update` |
| CPU 架构不支持（握手时报告的不是 x86_64 或 aarch64） | 说明不支持 | — |
| 发行版里的 glibc 比 2.31 旧，或者是 musl（Alpine） | 探测时读出 C 库，下载前就说明需要什么样的发行版 | `wsl --install -d Ubuntu`（装一个新的） |
| 发行版里没有 git（主机上检查） | 按 `/etc/os-release` 判断包管理器，给出对应的命令 | `sudo apt install -y git` / `sudo dnf install -y git` / `sudo pacman -S git` |
| 没有 `gh`（建 PR 时才检查） | 同上 | `sudo apt install -y gh`，然后 `gh auth login` |
| 发行版里没有 Agent | 〔在 Ubuntu 里安装 Claude Code〕按钮，复用现有的安装流程 | — |
| 项目在 `/mnt/c` | 见上一节 | `git clone <远程地址> ~/<名字>` |

这些检查的结果统一显示在设置 → WSL 里每个发行版的"检查"列表中（✓ / ✗ 加上修复办法）。添加主机失败时，也直接打开这份列表，不只给一句错误信息。

---

## 六、保证 Mac 和不用 WSL 的用户不受影响

**硬约束**（每一步提交都要满足）：

1. **本机仍在进程内**：本机这台不经过协议，不多一个进程。界面调用本机的命令时，走的还是今天的函数调用。
   转发层的形状是：`host` 是 `None` 或 `local` → 直接调用（就是现在的代码）；否则 → 发给对应的远程主机。
2. **WSL 代码只在 Windows 上编译**：`duolo-app` 里的 WSL 部分放在 `#[cfg(windows)]` 的模块里。`duolo serve` 子命令各平台都有（以后 SSH 主机也要用），但没人启动它就不会运行。
3. **数据格式不变**：`state.json`、`Project`、`Task` 不加字段；新信息放进新文件 `hosts.json`。`api.ts` 和 `view.rs` 只加可选字段，本机的数据里不出现这些字段。
4. **不用 WSL 的 Windows 用户**：除了读一次注册表，不启动 `wsl.exe`；界面上唯一的变化是设置里多一个 WSL 页，以及添加项目时多一个"位置"选项（只在装了 WSL 时出现）。
5. **安装包大小不变**：Linux 版 `duolo` 不打进任何安装包，用到时才下载。

**验收**（第 1 步开始就接进 CI）：

- 快照对照测试：没有远程主机时，`view.rs` 生成的快照 JSON 和改动之前逐字节相同。
- 性能基线：在 Mac 上测改动前后的冷启动到出窗口的时间、空闲 CPU、内存、250 毫秒快照循环的耗时、终端输出延迟，差距要在测量误差以内。脚本放在 `scripts/`，以后每次发版都跑。
- `cargo test --workspace` 在 Mac 和 Linux 上照常通过；第 2 步加的 `serve` 测试在 Mac 和 Linux 上也能跑（见第八节），不需要 Windows。

**验收结果**（2026-12-06）：
- 快照对照：`duolo_host::view` 的 `local_snapshot_is_unchanged` 用固定的状态生成快照，参照文件
  `crates/duolo-host/tests/golden/local-snapshot.json` 是在 `main` 上用搬迁之前的 `duolo-app` 代码、同一份状态生成的，
  两边逐字节相同；以后改动本机快照，这个测试会提醒，确认后用 `DUOLO_UPDATE_GOLDEN=1` 更新。界面这一侧，
  `hosts.test.ts` 守着"没有远程主机时快照原样使用、调用不改道"。
- 性能：同一段测量代码分别在 `main` 和这个分支上跑（Apple Silicon，release，30 个项目 × 20 个任务）：

  | | main | 这个分支 |
  |---|---|---|
  | 快照循环一次，中位数 | 1583 µs | 1598 µs（+0.9%） |
  | 快照循环一次，p95 | 1821 µs | 1809 µs（−0.6%） |
  | 序列化，中位数 | 317 µs | 313 µs |
  | 快照大小 | 451,007 字节 | 451,007 字节 |

  在测量误差以内。以后发版前跑 `scripts/perf-baseline.sh`（见 docs/release.md）；冷启动、空闲 CPU 和内存要桌面应用跑起来，放在发版的手动检查里。

---

## 七、实施计划

| 步骤 | 内容 | 对 Mac 的影响 | 工作量 |
|---|---|---|---|
| 1 | **拆分**：把引擎相关的命令、`view.rs`、后台循环、`shell_env.rs`，从依赖 Tauri 的 `duolo-app` 移进新 crate `duolo-host`，桌面只留窗口相关的部分。149 个命令逐个分成"主机的 / 桌面的 / 全局的"三类，列表写进本文附录。只搬代码，不改行为 | 无（重构；快照对照测试守住） | 1.5～2 周 |
| 2 | **`duolo serve --stdio` 和协议**：JSON-RPC、握手、快照和事件推送、终端输出、退出和 EOF 处理。桌面加转发层和"远程主机"的实现。测试用一个本机的 `duolo serve` 子进程当远程主机，在 Mac / Linux 的 CI 上就能跑完整流程 | 无（转发层在本机走直连） | 1.5 周 |
| 3 | **WSL 接入**（只在 Windows 上）：注册表探测、发行版列表、下载和安装 `duolo`、连接管理（状态、重试、日志）、路径转换、在资源管理器 / VS Code 里打开、粘贴文件；修好 Linux 版 `duolo` 的动态依赖（第四节第 4 条） | 无（`cfg(windows)`） | 1.5 周 |
| 4 | **界面和引导**：主机标识、添加项目时选位置、设置 → WSL 页和检查列表、第五节的提示；14 种语言 | 只有一台主机时不显示任何新东西 | 1 周 |
| 5 | **补齐周边**：手机协议加 `host`（`mobile/contract`、iOS、Android）、按主机的账号和用量、bot 能跨主机、插件按主机转发、语音热词向主机要数据 | 手机协议加了可选字段，旧数据照常能读 | 1.5 周 |

合计约 7 周。第 1、2 步完成后，**SSH 主机**只需要再写一个"用 `ssh` 启动 `serve`"的实现，加上安装和断线重连，大约 1.5 周。

---

## 八、测试

- **各平台都跑的**：`serve` 协议的集成测试，用本机子进程当远程主机：建任务、发消息、终端输入输出、关任务、EOF 清理、版本不匹配。
- **Windows 加 WSL 的 CI**：GitHub 的 Windows runner 用 `setup-wsl` action 装一个 Ubuntu（Orca 的 `.github/workflows/windows-wsl-e2e.yml` 也是这么做的），
  跑：安装 `duolo`、握手、建一个任务、跑 `git status`、退出后发行版里没有残留进程。
- **手动测试清单**（不好自动化的）：见 [wsl-host-manual-checks.md](wsl-host-manual-checks.md)，合并前在 Windows 真机上走一遍。

---

## 九、决策（2026-12-05 定稿：全部按建议）

第一步"拆分"已开始：`duolo-host` 建好，`view.rs`、`shell_env.rs`、命令的错误类型已从 `duolo-app` 移入。


1. **退出 Duolo 时，WSL 里的 Agent 停不停**：停（建议，和本机一致，靠"在后台继续运行"保持），还是像 T3 那样让 WSL 的后台进程单独常驻？
2. **任务的身份带主机**（建议，和 T3、Orca 一致），还是在桌面上把远程任务映射成全局编号（界面改得少，但 WSL 里的命令行会对不上）？
3. **Linux 版 `duolo` 去掉语音、改用 rustls、不依赖系统密钥环**，做到只依赖 glibc（建议，WSL 和 `--cli-only` 的服务器都受益），能做到的话再用 musl 静态链接？
4. **打开 `\\wsl.localhost` 下的文件夹时**，默认选"在 WSL 里运行"（建议）？
5. **WSL 里的账号**：第一版让用户单独登录（建议），第二版再做"复制 Windows 的登录"？
6. **bot 跨主机、插件转发**放在第 5 步（建议），还是第一版只做项目和任务，周边的以后再说？
7. ~~只支持 WSL 2~~ → **WSL 2 推荐、完整支持；WSL 1 允许使用**（2026-12-05 改定）：CI 在 WSL 1（Windows 最新版和
   Windows Server 2022 自带的 WSL）上跑完了全部场景，我们的程序在 WSL 1 上没有技术障碍；不支持只会把转不了 WSL 2 的人
   （云桌面、开不了虚拟化的电脑）挡在外面。发行版列表标出 WSL 1 / 2；WSL 1 第一次连接时提示限制和转换命令，
   有"仍然使用"，按发行版记住（界面在第 4 步）。
8. **以后做不做 SSH 主机**：做的话，第 2 步的协议要按"会跨网络"来设计（心跳、断线重连、输出缓冲）；不做的话可以简单一点。建议按要跨网络来设计，WSL 也能用上断线重连。

---

## 附：参考代码位置

- T3 Code：
  - `apps/desktop/src/wsl/DesktopWslEnvironment.ts`：探测、运行时安装、node-pty、登录 shell 的 PATH；
  - `apps/desktop/src/wsl/DesktopWslBackend.ts`：端口扫描、后端实例；
  - `apps/desktop/src/wsl/DesktopWslServerTree.ts`：旧的解压方式，现在只用来清理；
  - `apps/web/src/state/desktopWslState.ts`；
  - `docs/user/install.md` 的 "Windows Subsystem for Linux"。
- Orca：
  - `src/main/wsl/orcad/`：部署、标准输入输出桥接、存活检测、升级接管；
  - `src/main/wsl/discovery/`：安装探测、发行版列表、holder；
  - `src/main/wsl/execution/`：`wsl.exe` 的命令循环、interop 健康检查；
  - `src/main/persistence/moving-wsl-projects/`、`src/renderer/src/components/wsl-move/`：搬家；
  - `docs/agents-md-refs/cross-platform-support.md`。
- Duolo：
  - [background-service.md](background-service.md) 第二节（现状）、第四节第 4 条（`duolod` 要点）；
  - `crates/duolo-app/src/commands.rs`、`view.rs`、`phone.rs`、`shell_env.rs`；
  - `crates/duolo-link/src/desk.rs`（`Host` trait）；
  - `.github/workflows/release.yml` 的 Linux 命令行打包。
