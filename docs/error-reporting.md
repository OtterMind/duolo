# 错误报告

用户那边出了错，我们要能查到原因，又不拿走用户的代码、路径和对话，也不打扰用户。

状态：**四步都已实现**。上线前还要做的见文末「上线前」。

## 原则

- **两层**：自动上报的只有结构化的错误记录；日志原文只在用户主动发送诊断包时才传。
- **白名单，不靠脱敏**：自动上报的记录只含 Duolo 构建时就定下来的东西（源码位置、函数名、地址、版本、错误码）。
  错误原文可能带着路径、分支名、文件片段，一律不进记录，只写进本机的 `duolo.log`。
- **不传 minidump**：里面是进程内存，可能有源码、对话和令牌。
- **不弹窗**：默认开启，在设置里关；不提示，也不因为出错打断用户。

## 第 1 步：本地捕获（已完成）

`duolo_core::errors` 把记录写进 `~/.duolo/logs/errors.log`，一行一条：UTC 时间、空格、JSON（`Record`）。超过 1 MB 换到 `errors.log.1`。
一直运行的程序启动后调 `write_behind`：除了崩溃，写日志和存报告都在单独的线程上做，因为很多错误是拿着引擎的锁时报的。
Rust panic 会先尝试同步写入本地日志，再尝试获取待发队列的文件锁。如果锁正被占用，就跳过这次入队，避免崩溃线程等待自己释放锁。
退出前调 `settle` 等它写完。要扔掉还没发的报告时用 `errors::forget`，不直接 `Reports::clear`：排队的也得一起扔掉。

| 来源 | 怎么收 | 记录里有什么 |
|---|---|---|
| Rust panic | `errors::install` 装的 panic hook，桌面应用、命令行、`duolo serve`、内置插件自己的进程都装 | 源码位置、每一帧的模块名和模块内偏移；panic 信息只有在源码里就是固定字符串时才记，拼出来的只留系统错误码（`os error 32`） |
| 界面异常 | `app/src/lib/errorReport.ts`：`error`、`unhandledrejection`、`ErrorBoundary` | 错误类型、堆栈和组件栈里属于 Duolo 自己脚本的位置 |
| 命令失败 | `app/src/lib/invoke.ts`：界面调用的命令返回错误时；`errors::failed` 用于后台（写不进文件、Agent 起不来、更新装不上……）、手机发来的命令、命令行的内部错误 | 命令名、`UserError` 错误码；内部错误另记类别（`io.NotFound`），不记原文；用户能处理的错误也带类别（`git.worktree` 是哪个 git 子命令失败）；`plugin_call` 只有内置插件记插件和命令名，装的插件记成 `plugin_call.installed`；主机没连上（`hostNotConnected`）不算命令失败，不记；往已经退出的 Agent 的终端里输入（`write`、`newline` 返回 `agentNotRunning`）也不记；Tauri 自己拒绝的（参数对不上）记成 `internal` / `refused` |
| Agent 启动失败、聊天中断 | `duolo-engine/src/start_log.rs`：Agent 的进程启动了，随后自己带着错误退出（终端里 10 秒内，聊天模式任何时候）。它不是 Duolo 的命令失败，上一行收不到 | `agent.start.<Agent>` 或 `agent.exit.<Agent>`（用户自己加的 Agent 记成 `custom`），退出码和启动方式（`exit_255.program`；还有 `npm_shim`、`batch`、`through_cmd`）。插件的 `[start].exit_reasons` 认得的原因（断网、它自己的配置写错）用错误码 `agentCantStart`，后面加上原因（`exit_1.program.network`），只计数、不告警；用户手动添加的 Agent 认不出原因时也用这个错误码；从 ACP Registry 添加的由 Duolo 下载和生成启动命令，认不出原因时仍用 `internal`（会告警）。它最后说的几行只写进本机的 `duolo.log` |
| 保管进程没能启动终端 | `duolo-pty/src/holder/client.rs`：Agent 改在 Duolo 自己的进程里启动，能用，但会跟着 Duolo 退出 | `agent.hold`，原因是 `holder_silent`（保管进程没反应）或 `start_too_slow`（有反应，但 30 秒没启动完），带 `waited_ms`、`paused_ms`（期间电脑睡眠或 Duolo 没在运行的时间）、`starting`（同时在启动的其他终端数）、`holder`（`silent` / `answers`）。启动成功但超过 5 秒的用错误码 `slowStart`，只计数、不告警，原因是最慢的一步（`console` / `program` / `holder`），带 `console_ms`、`program_ms`。每次启动各步的耗时在 `hold-starts.log` 里 |
| 审阅失败 | `Engine::poll_reviews`：审阅没有得出结论（用户自己停的不算） | `review.<Agent>`，原因是固定的词（`timed_out`、`no_output`、`agent_error`、`not_started`……），错误码 `reviewFailed`，只计数、不告警 |
| 内置插件 | 插件运行出错由宿主记（`plugin.<id>`，原因是 `crashed.<怎么出的错>`：`exited` 自己退出、`call_timed_out` 调用超时后被停掉、`stopped_reading`、`hooks_timed_out`、`initialize`、`not_started`）；插件自己用 `errors::failure` 记失败的类别 | 固定的名字和类别，如 `plugin.duolo.database.connect`、`mysql.timed_out`；多半是我们的问题的用 `internal`（会告警），密码错、连不上的用 `plain`（只计数） |
| 原生崩溃 | `duolo-app/src/crashes.rs`：下次启动时读系统写的崩溃报告（macOS 的 `.ips`、Windows 的 `Report.wer`） | 信号或异常码、每一帧的模块名和偏移（Windows 只有出错的那一个地址） |
| 没有正常退出 | `duolo-app/src/uptime.rs` 发现上次没有正常退出，又找不到系统的崩溃报告（Linux 总是这样） | 只有这件事本身；断电、强制退出也算 |

每条记录还带最近 20 个界面命令的名字（`errors::action`），不带参数，命令行带的是运行的那条命令（`cli.automation.ls`）；以及系统版本（`system`，如 `15.2`、`10.0.26100`、`ubuntu 22.04`，
取自 `duolo_core::system`），只收数字和 Linux 发行版的 ID。不收机型：它更容易让人认出是谁。

和 Agent 有关的记录另带几项事实（`facts`，`Engine::agent_facts`）：是哪个 Agent、它的版本、终端还是聊天、怎么启动的（`launch`）、`node` 来自哪个版本管理器
（`node`，如 `nvmd`、`volta`，认不出的是 `other`）、有没有会话、运行了多久、有没有输出；系统错误带错误号（`os_error`）。
启动失败、列不出模型时，另从它最后说的话里认出原因（`reason`，`errors::REASONS` 里固定的词，如 `config_invalid`、`syntax_error`）和 Node 的版本
（`node_version`），原文不进记录。列模型的命令失败时原因是 `exit_<退出码>`；能运行但一个模型都没有（多半没登录）记成 `plain` / `no_models`，只计数；
有输出却认不出模型（多半是新版本换了格式）记成 `internal` / `unreadable`。
内置插件出错时带退出码（`exit`，如 `0xC0000005`、`signal_11`）、运行了多久、卡在哪个协议方法（`method`）、当时在用什么（`doing`，插件用
`native::doing` 说的固定的词，如 `oracle`）：原生库崩溃时进程来不及自己报告，只能提前说。
每项只能是 40 个字以内的字母、数字和 `_.:+-`，不合格的整项丢掉，所以放不进路径和句子。
旧的服务端不认识 `facts`，会拒绝整条：客户端被拒绝后去掉它再发一次。自己部署时先更新服务端，再发新版客户端。

本机的 `duolo.log` 写得更全，用户发来日志就能看出问题在哪：启动时的系统和处理器；每次启动 Agent（版本、方式、程序的位置、参数个数和长度，不写参数内容）；
每次退出（退出码、运行了多久）；启动失败时屏幕上（聊天模式是 stderr）最后 20 行；列不出模型时它的 stderr 最后 20 行（列表本身不写，里面可能有用户自己配的密钥）；内置插件每次出错的上述事实；命令失败和审阅失败的错误原文（同一个命令的同一种错误 5 分钟写一次）。

- 后台失败只写 `eprintln!` 的话，我们收不到：不该发生的，旁边再加一行 `errors::failed("<名字>", &err)`。网络不通这类平常的事不加。
- 下载更新失败（`update.download`）先重试，三次都不行才记，原因是 `timed_out`、`dns`、`io.<类别>`、`connect`、`cut_short`、`http_<状态码>`、`signature` 等（`duolo-app/src/updater.rs` 的 `download_failure`）。证书不对、404、签名不符不重试，第一次就记。
  连不上、超时、连接中断或数据损坏是用户的网络问题，用错误码 `downloadFailed`，只计数、不告警，用户点更新时（`install_update`）也一样；
  服务器返回的错误（包括 5xx）、证书不对、签名不符用 `internal`，会告警。镜像完全连不上时不会告警，只能从统计里看出来。
  磁盘满了或配额用完、存不下更新包（`update.save`）用错误码 `diskFull`，只计数、不告警。
- 同一类错误在一次运行的 `errors.log` 里只写一行。进程最多记 100 类，崩溃优先。已接纳的错误每次都计数，重复的命令失败和界面异常约每秒合并落盘，发送和正常退出前再刷新。
- 命令失败会带上能确定的 `host`（本机、WSL、SSH、其他远端或 Web）、`host_os`（已连接时的远端系统）、`stage`、`os_error` 和桌面端测到的 `elapsed_ms`。
  `site` 是进入错误处理时的 Duolo 模块和行号，如 `duolo-host.commands:123`。底层库抛错的位置可能更深。
  例如远端看文件时，`request` 表示请求主机，`read` 表示读文件，`decode` 表示解析响应，`fetch` 表示取回图片。
- Agent 报告用 `stage` 区分启动、恢复和运行。重新启动前先处理已观察到的上次退出。终端运行超过启动期或用户已经输入后，非零退出用 `agentExited` 计数，跳过常见中断和退出信号，不读终端画面，不发启动告警。
- Web 会话的命令失败和界面异常由 `duolo serve` 记录。浏览器异常只保留已知异常类型和脚本位置。独立运行的 Web 主机不直接向官方服务投递，报告要由连接它的桌面端转交。
- 抛出的不是 `Error`（命令返回的错误对象、字符串）时不记，只写日志：没有堆栈，内容又不能要。

### 还原堆栈

发布版的程序剥离了符号，界面脚本是压缩过的。`release.yml` 把符号文件单独存成 Artifacts（`symbols-*`，保留 90 天），不放进安装包：

| 系统 | 符号文件 | 还原 |
|---|---|---|
| macOS | `duolo-app-<架构>.dSYM.tar.gz` | `atos -o <dSYM 里的 DWARF 文件> -l 0x100000000 <0x100000000 + offset>` |
| Linux | `Duolo.debug`、`duolo-cli.debug`（`scripts/ci/split-symbols.sh`） | `addr2line -Cfie <文件> <offset>` |
| Windows | `duolo_app.pdb` | `llvm-symbolizer --relative-address --obj=<exe> <offset>`，pdb 放在 exe 旁边 |
| iOS | `symbols-ios` 里的 `Duolo.app.dSYM` | 同 macOS |
| Android | `symbols-android` 里的 `mapping.txt` | 写成 `at <name>(<file>:<line>)` 一行一帧，交给 SDK 的 `retrace mapping.txt <文件>`；`file` 里的 `r8-map-id-…` 和 `mapping.txt` 开头的 `pg_map_id` 对得上才是同一次构建 |
| 界面 | `sourcemaps/` | 用任意 source map 工具查 `file:line:column` |

`offset` 是十进制的，已经减过 1，指向调用本身。模块名对应哪个文件：`Duolo` / `duolo-app` 是桌面应用，`duolo` 是命令行；系统库的帧不用管。
仓库是开源的，符号文件不含秘密；分开存只是为了安装包小。

## 第 2 步：自动上报（已完成）

- **排队**（`duolo_core::reports`）：按版本、系统、程序、错误和 UTC 日期分别累计在 `~/.duolo/reports/pending/`。不同进程更新时使用同一把文件锁。最多等候 50 条，满时高优先级错误可以挤掉低优先级的记录。
- **发送**（`duolo_host::reports`）：只有桌面应用发。启动 45 秒后第一次，之后每 15 分钟看一次；没有待发的不联网；
  失败后加倍等待，最长 6 小时。同一统计日的同一条记录每天最多发送一次，每天最多发送 20 条，崩溃先于命令失败。
  同一错误跨多个 UTC 日发生时，每天各占一个待发位置。离线三天的同一错误在恢复后会占三个位置，若当天全部补发，就用掉当日 20 条额度中的三条。这样每一天的次数仍可单独核对。
- **服务端**（`server/src/reports.ts`）：`POST /v1/reports`，有不认识的字段就整个拒绝（格式的样例见 `mobile/contract/reports.json`，
  桌面、服务端、两个手机端的测试都读它）。不带账号、设备 ID、安装 ID；按地址限流只在内存里；应用和 Nginx 不为这些接口记录地址；
  国内那套的 APISIX 和别的业务共用，它的访问日志仍有 IP、时间和接口路径（不含内容），隐私政策里写明了。
  保留 30 天。
- **聚合和告警**：同一个错误归为一组（`groupOf`）。没见过的、一小时内突然变多的发到 `REPORTS_WEBHOOK_URL`（飞书机器人收到卡片，其他收到 `{ text }`，见 `server/src/alert.ts`；
  带类型、程序、系统和处理器、版本、时间、24 小时内的数量和分布、出错前的操作、代码位置），同一组一天最多一次；
  用户自己能处理的错误（有 `UserError` 错误码的）和“没有正常退出”只计数，不告警。
  命令按名称、错误码、类别和已知的 Agent、阶段、主机类型、原因、插件操作、退出码、系统错误号等分组。缺少类别时还用代码位置区分。耗时、最近的操作和 Agent 版本保留在样本里。
  服务端按版本区分失败分组规则。旧编号对应的组还在时，新样本沿用原组和告警冷却时间，详情仍保留新字段。全新错误或原组过期后再次出现的错误使用细分规则。
  报告和待发通知在同一事务里写入。飞书确认接收后才更新 `alerted_at`，限流或发送失败会保留待发记录。服务每 30 秒检查一次，失败后逐步延长间隔，最长一小时。
- **查看**：`GET /v1/reports/groups` 和 `/v1/reports/groups/<编号>`，带 `REPORTS_ADMIN_TOKEN`。
- **什么时候不发**（`reports::State`）：关掉了；设了 `DO_NOT_TRACK` 或在 CI 里；
  用的不是官方服务器；开发版本（连 `http://localhost` 时除外，用来调试）。
- **设置**：默认开着，不提示。0.2.53 会先在角落里提示一次，用户没回应过的，那一版留下的记录直接扔掉。设置文件损坏时当作关掉，读不了时先不发。设置 → 关于里能关，能看到发送过的原文。
  关着的时候发生的事，重新打开后也不发：开和关都清掉等着的记录，远程主机上的取回来扔掉。

## 第 3 步：诊断日志（已完成）

- 入口：设置 → 关于、出错页面、反馈窗口的“附上日志”（反馈是公开的 GitHub issue，里面只放编号）。
- 预览包含 `errors.log`、`duolo.log`、`link.log`、`hold.log`、`hold-starts.log`、`serve.log` 和各远程主机连接日志的末尾，合计最多 1 MB。
  打开预览时还会向已连接的 SSH 主机请求 `serve.log` 的末尾。主机先脱敏，桌面再处理一次。超时、未连接、没有空间时跳过，不会自动上传。
  内置插件记的警告和错误也在 `duolo.log` 里（`plugin <id>: …`）；其他插件的日志不收。
- 脱敏（`duolo_core::redact`）：写日志时去掉密钥和令牌；打包时再去掉路径、网址、邮箱、IP，以及这台电脑上的项目、任务、分支、主机名和用户名。
  靠规则不可能找全，所以用户先看到全部文字，可以改，**发送的就是框里的文字**。
- `POST /v1/diagnostics` 返回编号（`D-` 加 10 位）和删除用的钥匙，钥匙只留在用户电脑上。服务器保留 14 天，用户在设置里可以提前删除。
- 用自托管服务器时不能发送，只能复制。

## 第 4 步：扩展（已完成）

- **原生崩溃**：见第 1 步的表。
- **远程主机**会用 `offer_error_reports` 暂存一批待发记录。桌面按批次记下已保存的记录，全部保存后才发 `acknowledge_error_reports`，断线可重试。
  桌面队列满且没有更低优先级的记录可替换时，桌面暂不确认这一批。下次交接仍会先取这批，跳过已经保存的记录。
  在旧批次确认前，这台主机后续产生的错误会留在主机上，即使是崩溃也要等待。桌面发送或清理旧记录腾出位置后，后续轮次才会继续交接。
  批次号只用于主机和桌面之间交接，不随报告上传。主机设了 `DO_NOT_TRACK` 就不交接。关闭上报或重新开启时用旧接口清空已连接主机的队列。
- **手机**：和桌面同样的格式和开关；登录页写明登录即同意发送，两端都在同意后才发（App Store 要求征得同意），一天最多发一次，回到前台时发。iOS 用 MetricKit 收崩溃（`AppModel+Reports.swift`），
  不装信号处理函数；Android 记没人接住的异常（只记类名和位置，不记原文），并从 `ApplicationExitInfo`（Android 11 起）补上原生崩溃和无响应（`Crashes.kt`）。
  两端还会在已同意且开启上报时，记录部分命令的提交失败和发件箱从等待变为失败的情况。
  `phone.submit` 带命令名、阶段（`submit` 或 `outbox`）、连接状态和预先列出的错误码，只计数，不含对端名称或消息。队列满时优先保留崩溃。手机上没有诊断日志。

## 排查时怎样读统计

先用错误编号查看最近的报告。对照 `received_at`、UTC 统计日和版本，判断是否为离线后补报。24 小时统计按接收时间计算，报告份数不能当作人数。一份报告的次数对应这次发送的增量，后续重复可能隔天才到。

自动报告仍有边界。强制退出可能让尚未落盘的增量丢失，队列和每天的发送都有上限，错误记录超过 30 天会清理。网络超时后重试时，如果对端已接收但回复丢失，HTTP 提交和机器人通知仍可能重复。需要具体报错原文时，请用户核对并分享诊断包。

## 与 Orca 的对照

比较基于 Orca 的 `d86500bf` 版本。

| 问题 | Orca | Duolo |
|---|---|---|
| 失败发生在哪里 | [遥测字段](https://github.com/stablyai/orca/blob/d86500bf22783fb009f8ede88b921bbce64e321f/docs/site/content/docs/telemetry.mdx)区分操作阶段、失败类别、本地、WSL 和 SSH，部分场景抽样 | 用阶段、主机类别和已知原因拆分错误，保留一条样本的耗时、系统号和源码位置 |
| 同样的操作不断发生 | [崩溃前操作记录](https://github.com/stablyai/orca/blob/d86500bf22783fb009f8ede88b921bbce64e321f/src/main/crash-reporting/breadcrumbs/crash-breadcrumb-store.ts)保留最多 30 条，合并重复事件，给重要事件留位置 | 最近 20 个命令名中相邻的同名命令只出现一次。各类失败另行累计，队列满时优先保留崩溃 |
| 怎样保护上下文 | [桌面遥测](https://github.com/stablyai/orca/blob/d86500bf22783fb009f8ede88b921bbce64e321f/docs/site/content/docs/telemetry.mdx)用随机安装和会话标识串联事件。[手机崩溃报告](https://github.com/stablyai/orca/blob/d86500bf22783fb009f8ede88b921bbce64e321f/docs/site/content/docs/mobile.mdx)可预览，逐次确认发送，同版本同一崩溃只询问一次 | 自动报告沿用已有的开关和同意流程，不带安装、会话或设备标识。原文只进入本地日志和用户选择发送的诊断包 |

## 上线前

- 法务确认默认开启和隐私政策的措辞（国内、欧盟）。通不过就改成同意后开启：`reports::state_in` 和两个手机端把“没设置过”当作关，并加回征求同意的提示。
- 隐私政策（`server/site/privacy.*.html`）的生效日期改成上线那天。
- App Store 的 App Privacy 和 Google Play 的 Data safety 要加上“崩溃数据，不关联用户”。
- 先部署服务端（设好 `REPORTS_ADMIN_TOKEN`、`REPORTS_WEBHOOK_URL`，并重新运行 `deploy.sh setup` 让 Nginx 不记这些请求），再发客户端。
- 手动跑一次 Release 流程，确认各系统的符号文件都在。

## 参考

[Orca](https://github.com/stablyai/orca/tree/main/src/main/crash-reporting) 也是两层：自动上报只有固定的错误类别，堆栈和日志留在本机，
用户点了发送才上传；minidump 只在本机提取特征。Duolo 自动上报时多带清理过的堆栈，不弹窗，不设安装 ID。
