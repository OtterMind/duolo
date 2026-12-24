# 内置插件重构到位

插件化设计（[plugin-design.md](plugin-design.md)）说"一切都是插件、内置插件只通过 `duolo-plugin-api` 和内核打交道"。
review 发现现在做到的只是"编译进来、带开关的功能模块"：

- 内核反过来依赖插件：`duolo-engine` 依赖 `duolo-automations`、`duolo-naming`、`duolo-github-issues` 三个插件 crate，
  还用 `#[path]` 把 `plugins/duolo.dispatch/dispatch.rs`、`plugins/duolo.notifications/policy.rs` 直接编进引擎；
  `duolo-app`、`duolo-cli`、`duolo-account-plugins` 也是同样的写法。
- 内核里到处判断插件开没开：`bundled_enabled("…")` / `require_bundled_plugin` 在引擎、桌面应用、终端界面、命令行里有 100 多处，
  `"duolo.terminal"` 这样的 id 写死在内核里。
- 界面这边，`app/src/plugins/` 下 7 个内置插件直接 `import` `lib/api.ts`，用的是整个后端，不是插件接口。
- 所以插件接口本身没有被真实使用验证过；停用一个内置插件，要靠每一处都记得加判断。

这份文档写怎么改到"内核不认识任何插件、内置插件和第三方插件走同一套接口"。方案已确认（四点都按建议）：P0 做到第 5 步，第 6–8 步放到 P1，调度 bot 评估后可能留在内核。

## 目标和边界规则

改完之后，下面几条由测试检查（`crates/duolo-engine/src/conformance.rs` 扩展，加上一个前端的构建检查）：

1. 内核 crate（core、engine、agent、chat、git、pty、link、tui、cli 的非插件部分、app 的非插件部分）**不依赖** `plugins/` 下的任何 crate，
   也不用 `#[path]` 引用 `plugins/` 下的文件。
2. 内核代码里**不出现** `duolo.` 开头的插件 id 字符串（主题默认值这类数据除外，单独列白名单）。
3. 内置插件 crate **只依赖** `duolo-plugin-api`（以及 `duolo-core` 里纯数据、纯工具的部分，如 `text`、`i18n`），
   不依赖 engine、app、plugin-host。
4. `app/src/plugins/**` **不 import** `lib/api.ts` 和 `components/` 下的业务组件，只用注入进来的插件上下文和公共 UI 组件库。
   （后来收紧成白名单：除了只导入类型和自己目录里的文件，只能 import `PUBLIC_UI` 里的公共模块和几个包；
   也不能自己构造别的插件的上下文。见 `boundary.rs`，往白名单里加模块要过 review。）
5. 停用任意一个内置插件，对应功能整体消失，其余功能不受影响；这条用一组"逐个停用"的集成测试覆盖。
   （`crates/duolo-builtins/tests/turn_off_each.rs`：逐个关掉每个内置插件，它的视图、原生贡献、菜单项、按钮、
   给 Agent 的工具、小组件都消失，别的插件都开着、贡献不变；起名、任务来源、提醒这几个有代码的插件，做的事也跟着停。）

## 技术方案

### 一、进程内插件接口（Rust）

在 `duolo-plugin-api` 里加一个 trait，和 JSON-RPC 协议**同构**：方法、参数类型、错误码都是协议里那一套，只是不经过序列化。

```rust
pub trait NativePlugin: Send + Sync {
    fn activate(&self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError>;
    fn event(&self, batch: EventParams) {}
    fn command(&self, params: CommandRunParams) -> Result<Value, PluginError>;
    fn hook(&self, params: HookRunParams) -> Result<HookDecision, PluginError>;
    fn schedule(&self, params: ScheduleFireParams) -> Result<(), PluginError>;
    fn deactivate(&self) {}
}

/// 插件能调用的宿主功能，和协议里 plugin → host 的方法一一对应。
pub trait HostApi: Send + Sync {
    fn overview(&self) -> Result<Overview, PluginError>;
    fn execute(&self, id: &str, command: Command) -> Result<CommandResult, PluginError>;
    fn storage(&self) -> &dyn Storage;
    fn notify(&self, n: NotifyParams) -> Result<(), PluginError>;
    // …以及下面"要新增的接口"一节里的方法
}
```

- 宿主（`duolo-plugin-host`）给每个内置插件一个 `HostApi` 实现，**走和外部插件同一个能力检查**（`gate::authorize`）。
- 每次调用插件都在宿主的线程上进行，套 `catch_unwind` 和超时：内置插件 panic 或卡住，和外部插件一样按崩溃处理（退避、停用、通知用户），
  不会拖垮内核。
- 内置插件的注册表 `BUILTIN` 从"清单文本"变成"清单文本 + `fn() -> Box<dyn NativePlugin>`"。
  `duolo-app` 在启动时把它们交给宿主；内核其余部分不知道它们存在。

### 二、要新增的接口（协议和 trait 同时加）

现在的内置功能用到了很多插件接口里还没有的能力。按"内核暴露扩展点、插件实现功能"的原则，需要新增：

| 新接口 | 给谁用 | 能力 | 说明 |
|---|---|---|---|
| `git/diff`、`git/fileDiff`、`git/status` | 改动面板 | `git:read`（新） | 只读；写操作（提交、合并）仍是 `Command` |
| `review/start`、`review/decide`（已有 `Command`） | 审阅 | `task:write` | 审阅流程本身留在内核，插件只提供界面 |
| `terminal/*`（已有） | 终端面板 | `terminal:open` | 现在只允许写自己开的终端；内置终端插件需要"任务的 shell"，加一个 `terminal/shell` |
| `notify` + 事件流（已有） | 提醒规则 | `notify`、`task:read` | 规则移进插件；内核只发状态事件 |
| `task.create.before` 钩子（已有） | 起名 | `hooks:transform` | naming 改成钩子插件，内核里 `suggest_branch` 删掉 |
| `schedule` + `execute(CreateTask)`（已有） | 定时任务 | `schedule`、`task:create` | 见下文数据迁移 |
| `usage/provide`（已有）+ `credentials/read`（新） | Claude、Codex 额度 | `usage:provide`、`credentials:<agent>`（新，高风险） | 宿主代读凭据、只把请求结果交给插件，令牌不出宿主（plugin-design.md "宿主代管凭据"） |
| `account/switch`（新） | 自动换账号 | `account:switch`（新） | 换号的动作留在内核，策略在插件 |
| `database/*`（新） | 数据库 | `db:query`（新） | 连接管理和驱动现在在 `duolo-db`/`duolo.database` 里，整体移成插件，内核只留"任务有几个数据库"这个字段给 `when` 用 |
| `issues/*` | GitHub issue | `net:api.github.com` + `gh` | 已经基本独立，只需去掉内核的引用 |
| `sidebar_items` / 调度 bot | 调度 bot | 见下 | 最大的一块，单独评估 |

每个新接口都要：协议常量、参数类型、`method_capability` 映射、`fixtures/protocol.json` 样例、SDK 类型（`generate.mjs` 自动生成）、能力的 14 种语言说明。

### 三、前端插件上下文

- `app/src/plugins/<id>/` 的组件改成接收一个 `ctx: PluginContext` 参数，里面是这个插件**被允许用**的方法
  （等同 SDK 的 `api`，外加面板/按钮/小组件的 UI 槽位）。`ctx` 由宿主按插件的能力构造，没申请的方法不存在。
- 公共 UI（按钮、菜单、图标、Markdown、格式化）抽到 `app/src/ui/`，插件可以用；业务组件（`TaskToolbar`、`AgentMenu`）不可以。
- 构建检查（加进 `pnpm build`）：`app/src/plugins/**` 不准 import `lib/api`、`components/`、`App`。
- 以后第三方的网页插件（iframe）拿到的是同一个 `ctx` 的 postMessage 版本，接口不变。

### 四、数据迁移

- **定时任务**：定义现在存在引擎的 `state.json` 里。迁到插件自己的存储（`plugin-data/duolo.automations/`）：
  第一次启动新版本时插件读旧字段、写进自己的存储，旧字段保留不删（只增不改），旧版本还能读。
- **数据库连接**：同上，从 `state.json` 迁到插件存储；密码仍在系统钥匙串，不移动。
- **调度 bot 的计划**：同上。
- 其余插件没有自己的持久化数据。

## 迁移顺序

从小到大，每一步都单独可合并、可回退，每一步结束时边界测试多拦一类：

| 步 | 插件 | 难度 | 主要工作 |
|---|---|---|---|
| 0 | — | 小 | `NativePlugin` / `HostApi` trait、宿主侧的线程 + `catch_unwind` + 超时、边界测试（先以"允许名单"的方式记下现有违规，只许减不许增） |
| 1 | notifications、naming | 小 | 验证 trait：一个只听事件 + `notify`，一个只用钩子 |
| 2 | monitor、music、puzzle、usage-meter、theme-* | 小 | 数据插件 / 小组件，去掉内核引用 |
| 3 | github-issues、voice | 中 | 已基本独立的 crate，改成只依赖 plugin-api |
| 4 | terminal、changes、review | 中 | 前端改用 `ctx`；新增 `git:read`、`terminal/shell` |
| 5 | usage-claude、usage-codex、account-switch | 中 | 宿主代读凭据（`credentials/read`）、`account/switch` |
| 6 | automations | 大 | 数据迁移、改用 `schedule` + `execute`（实际：放回内核，见文末） |
| 7 | database | 大 | 连接管理整体移出内核、`db:query`（详细方案见 [plugin-database.md](plugin-database.md)） |
| 8 | dispatch（调度 bot） | 最大 | bot 任务、计划、`ApprovePlan`；需要先单独出一份设计 |

第 0–5 步完成后，内核对插件的依赖只剩 automations、database、dispatch 三处，边界测试的允许名单只剩这三项。

## 风险和取舍

- **工作量大**：第 0–5 步预计和整个 P0 相当；6–8 步各自都是一个中等功能的重写。可以分批合并，中间状态都能用。
- **行为回归**：每迁一个插件，先写"迁移前后行为一致"的测试（现有测试大多是对内核函数的，要改成对插件接口的）。
- **性能**：（方案时的设想）进程内调用不经过序列化。实际做成的是消息照样编成 JSON 行交给插件的线程，好让超时、卡死检测
  和程序插件共用一套代码；提醒、起名这类调用频率很低，这点开销可以忽略。
- **调度 bot 可能不适合做成插件**：它和任务模型耦合很深（bot 任务、计划、批准）。第 8 步之前单独评估，
  结论可能是"它是内核功能，不是插件"，那就把它从 `plugins/` 移回内核并在文档里写明。

## 需要你确认的

1. 按上面的边界规则和迁移顺序做，分步合并（每步完成、测试全过后合进 `duolo/62-task`）。
2. 新增能力的命名：`git:read`、`db:query`、`account:switch`、`credentials:<agent>`（高风险）。
3. 第 6–8 步（定时任务、数据库、调度 bot）是否放到 P1，P0 先做到第 5 步。
4. 调度 bot 是否接受"可能最终留在内核"这个结论。

## 第 0 步实际做成的样子

- `duolo-plugin-api/src/native.rs`：`NativePlugin`（宿主 → 插件）、`HostApi` / `HostApiExt`（插件 → 宿主）、`NativeEntry`，
  以及把一条协议消息交给 `NativePlugin` 的 `dispatch`。`HostApi` 只有一个 `call(method, params)`，就是协议本身；类型化的
  `overview`、`execute`、`notify`、`log` 是在它上面的默认方法。
- 宿主：`Process::spawn_native` 给内置插件和程序一样的 `Connection` / `Route`，只是消息交给它自己的线程而不是管道。
  所以超时、卡死检测、崩溃退避、能力检查都是同一套代码。panic 被捕获、算一次崩溃，重启时换一个新实例；卡死的调用
  没法结束线程，宿主放弃它、换新实例。
- 内置插件一次处理一个调用，所以"超时"要分两种：正在处理的那个调用本身超过时限，才算卡死（崩溃）；排在别的调用
  后面等超时的，只是忙，调用方拿到超时错误，插件照常运行（`Process::hung`）。
- 费时间的调用（数据库查询）做成 `Job`：`command_job` / `tool_job` 交出一个任务，宿主在单独的线程上跑完再回答，
  插件的线程接着处理别的调用；每个插件同时最多 `MAX_PENDING` 个，任务里的 panic 只算这个调用出错。
- 用到 C 库的插件（数据库：SQLite、Oracle 客户端）在 `NativeEntry` 里写 `own_process: true`：`catch_unwind` 接得住 panic，
  接不住库里的内存错误，那会结束整个进程。宿主用 `HostOptions::native_program`（Duolo 自己的程序）加 `__plugin <id>` 另起一个
  进程跑这份代码（`duolo-plugin-host/src/native_program.rs`），走和外部插件一样的 stdin / stdout 协议；进程崩了只丢正在处理的调用，
  下次用到时重新启动。没给 `native_program`（单元测试）时和别的内置插件一样在线程上跑。标准输出是协议通道，插件不能往里打印；
  空闲 5 分钟会结束进程，后台还有活（下载 Oracle 客户端）时要隔一会儿写一条日志，让宿主知道它没闲着。
- 插件里调用外部命令要有自己的时限，并且比宿主等待调用的 30 秒短（`gh` 是 20 秒，超时报 `ghTimedOut`，
  连同它启动的进程一起结束）。
- 内置插件的代码由桌面应用通过 `HostOptions::natives` 交给宿主，内核别处不引用。内置插件拿到清单里申请的全部能力，
  可以用高风险能力（和开发模式的插件一样）；清单可以是 `execution = "program"` 而没有 `main`。
- 边界测试：`crates/duolo-plugin-host/tests/boundary.rs`。现存的越界（57 处）记在同目录的 `boundary-allowlist.txt`，
  只许减不许增：新增的越界、修好了却还列着的、数量变了的，都会让测试失败。看现状用 `DUOLO_BOUNDARY_WRITE=1` 重写这个文件。
- 逐个弄坏：`crates/duolo-builtins/tests/break_each.rs` 把每个内置插件的清单和代码轮流弄坏（清单读不了、创建时 panic、启动时
  panic、不回答），检查其他插件照常工作；`crates/duolo-cli/tests/plugin_process.rs` 在查询中途杀掉数据库插件的进程。
- 测试：`tests/native.rs`（命令、能力检查、事件、高风险能力、panic、卡死），`tests/boundary.rs`。

## 第 1 步实际做成的样子（提醒、起名）

- **提醒**（`plugins/duolo.notifications`，crate `duolo-notifications`）：规则（`policy.rs`，原来编进引擎）和插件代码在一起。
  桌面应用每次生成快照，把所有任务的状态作为 `task_states` 事件发给插件（队列里只留最新一份，所以插件看到的是一串
  状态流，不是每一次变化）。快照按事件生成（见 [performance.md](performance.md)）：状态变化后 4 秒内每 250 ms 一次，
  之后越来越疏，所以靠时间判断"稳定了"的插件（提醒要稳定 2 秒、做完要稳定 8 秒）会晚一两秒，不会漏；插件判断该提醒时调用 `notify/task`，图标上的数字用 `badge/set`，插件停了数字自动清掉。
  桌面应用只管渠道：系统通知（用户正看着的任务不弹、设置里关了的不弹）、手机推送、提示音、图标数字。
- **起名**（`plugins/duolo.naming`）：和方案里写的"用钩子"不同——AI 起名要好几秒，钩子只有 1 秒，而且现在的做法本来就是
  建好任务后再换分支名。所以内核只认"起名提供者"这个扩展点（清单里的 `naming_providers`），向它发 `suggest-branch`
  命令；插件用新的 `agent/ask`（能力 `agent:ask`）问用户的快速 Agent，再清理成分支名。
- **新增接口**：事件 `task_states`；方法 `notify/task`、`badge/set`（能力 `notify`）、`agent/ask`（新能力 `agent:ask`）。
  SDK 类型已重新生成。
- **注册**：`crates/duolo-builtins` 列出所有内置插件的代码，是唯一允许依赖 `plugins/` 下 crate 的地方；桌面应用把它交给宿主。
- 引擎不再依赖 `duolo-naming`，也不再用 `#[path]` 编进提醒规则；`Engine::namer()` 改名 `quick_agent()`，不再判断插件开没开。
- 边界测试修了一个漏洞（`#[cfg(test)] mod conformance;` 让整份 `lib.rs` 被跳过），因此名单里多出几条原本就有、之前没查到的
  越界（引擎里的调度 bot、`duolo.changes`、`duolo.review`）。
- 测试：两个插件各自的单元测试；`crates/duolo-builtins/tests/end_to_end.rs` 用真实的宿主跑两个插件，从任务状态到提醒和图标数字、
  从起名请求到分支名。

## 第 2 步实际做成的样子（小组件、主题）

- usage-meter、music、puzzle、两个主题在内核里本来就没有越界：用量条走 `sidebar_items` 扩展点，音乐和拼图只有界面，
  主题 id 是默认值数据。这一步只需要改 monitor。
- **monitor**（`plugins/duolo.monitor`，crate `duolo-monitor`）：采样代码原来用 `#[path]` 编进桌面应用，
  桌面应用里有专门的 `monitor_sample` 命令并写死了插件 id。现在采样是插件的 `sample` 命令（每个实例自己的 `System`，
  一秒内重复问返回同一份），小组件界面用 `pluginRun` 调自己插件的这个命令；`monitor_sample` 命令和桌面应用对 `sysinfo`
  的依赖删掉了。
- 边界名单少了 3 条（56 条）。
- 后来（2026-12-04）monitor、music、puzzle 三个小组件整个删掉了：用处不大。它们是仅有的"原生"小组件，
  清单里的 `widgets.native` 也一起去掉，小组件只剩 `blocks` 一种。

## 第 3 步实际做成的样子（github-issues）

- **任务来源扩展点**：内核只认清单里的 `task_sources`，向提供它的插件发 `list`（`[repo, search, mine]` → `SourceItem` 列表）和
  `fetch`（`[repo, input, note]` → `SourceDraft`，需求已经拼好）两个命令（`protocol::task_source`）。没有插件提供时报
  `noTaskSource`；插件出错时原因按用户的语言写在报错里。
- **github-issues**（`plugins/duolo.github-issues`）改成 `NativePlugin`，只依赖 `duolo-plugin-api` 和 `duolo-core`：
  `Gh`、`GitHubRepo` 从 `duolo-git` 挪进 `duolo_core::github`（不碰 git 状态，`duolo-git` 照旧导出），`origin` 的地址插件自己读。
- 分支名里 issue 的那一段变成 `IssueRef::branch_label()`（core），引擎不再依赖 issues，也不再判断插件开没开。
- **命令行**：`duolo new --issue` 临时起一个只跑内置插件、不跑定时任务的宿主取 issue，用完关掉（内置插件是进程内的线程，开销很小）。
- 边界名单少了 5 条（54 条）。

### 语音：定为内核的输入功能

语音是麦克风录音加流式转写，按住说话、终端界面、手机端设置都直接用它。做成走协议的插件要新设计一套音频输入扩展点，
终端界面还得自己起宿主，相当于重写。所以（已确认）把它当作和键盘一样的内核输入功能：

- crate 从 `plugins/duolo.voice` 挪到 `crates/duolo-voice`，没有插件清单了，插件页上不再出现。
- 开关是设置里的 `voice_enabled`（设置 → 语音输入，最上面一个开关，没设置过时是开）。以前在插件页关掉过语音插件的，
  第一次运行新版本时迁移成"关"（`Settings::migrate_voice_switch`，引擎打开时执行）。
- 引擎的 `voice_enabled()` 按设置文件的修改时间缓存（终端界面每一帧都问）；桌面应用改开关时更新菜单项、按住说话的按键监听，
  并发 `voice-switch` 事件给界面。语音关掉时按住说话报新错误 `voiceOff`。
- 边界名单少了 4 条（50 条）。

## 第 4 步实际做成的样子（终端、改动、审阅的界面）

- **面板上下文**（`app/src/ui/context.ts` 的 `PanelContext`）：面板拿到的是按插件构造的 `ctx`，里面的调用都走新命令
  `plugin_call` → `Host::ui_call`：和插件程序的请求同一个能力检查（`gate::authorize`），再交给 Desk。
  需要后端的组件（终端画面、合并 / PR 对话框、Markdown）也由 `ctx.components` 提供。构造在 `app/src/lib/pluginContext.ts`。
- **公共 UI**（`app/src/ui/`）：不碰后端的展示组件（Agent 图标、Agent 列表、弹层、状态图标、`useNow`），插件可以直接用。
- **新接口**（协议和 trait 同时加）：`git/changes`、`git/fileDiff`（新能力 `git:read`）；`comments/send`、`review/decide`、
  `message/send`（`agent:send`，高风险，内置插件可用）；`review/start`、`review/cancel`（`task:write`）；`shell/open`、
  `shell/close`（`terminal:open`）。宿主把这几个方法原样交给桌面应用的 `Desk::task_call`；出错时保留 `UserError`，界面上的提示不变。
  `message/send` 是用户在面板里点的发送，照样经过钩子（`execute` 发的算插件发的，不经过钩子）。
- 三个插件的清单改成 `execution = "web"` 并写明能力。
- 边界检查放行 `import type`（只导入类型，运行时什么都调不了）。名单少了 10 条（40 条）。
- 还没做：内核的界面（`TaskView`、设置页）仍按插件 id 判断开关、挂面板；界面的面板注册表放到后面。旧的 Tauri 命令
  （`task_changes`、`start_review` 等）内核别处还在用，保留。
- 测试：`tests/ui_call.rs`（有能力的调用交给桌面应用、没有的被拒且不会到桌面应用、错误码保留），`pluginContext.test.ts`。

## 第 5 步实际做成的样子（额度、换账号）：放回内核

和方案不同（已确认）：查额度全部放在内核，只给插件提供读结果的接口，插件负责做好看的界面。

- **额度来源**：Claude、Codex 的查询代码从 `plugins/duolo.usage-*` 挪到 `crates/duolo-agent/src/usage_sources/`，
  由 `agent.toml` 的 `[account] usage` 按名字找到（`duolo_agent::usage_source`）。凭据只在这段代码里读、只发往固定地址。
- **自动换账号**：换号规则挪进引擎（`accounts.rs` 的 `next_account`），开关就是设置里的 `auto_switch_account`。
  以前在插件页关掉过 `duolo.account-switch` 的，第一次运行新版本时迁移成"关"，并从 `plugins.json` 里去掉这一项，只迁移一次。
- 去掉了 `duolo.usage-claude`、`duolo.usage-codex`、`duolo.account-switch` 三个插件和 `duolo-account-plugins` crate；
  引擎不再需要外面注入账号扩展（`set_account_extensions` 删了）。
- **给插件的接口**：新方法 `usage/accounts`（能力 `usage:read`），返回每个账号的套餐和额度窗口；账号是会话内的匿名编号，
  和额度事件里的一致（两边共用一份编号表），不给邮箱和凭据。额度事件照旧。
- `duolo.usage-meter`（左下角的入口）是界面，仍然是插件。
- 以前单独关掉某个额度来源插件的，现在那种 Agent 的额度会照常显示（这个选项没有了）。
- 边界名单少了 5 条（35 条）。

P0 计划的五步到这里做完了。名单里剩下的 35 条是 P1 的工作：定时任务、数据库、调度 bot（第 6–8 步），以及内核界面里
按插件 id 挂面板、判断开关的地方。

## 第 6 步实际做成的样子（定时任务）：放回内核

和方案不同（已确认）：定时任务和任务模型绑得很深（任务上记着 `automation`、`State` 里存定义和执行记录，Agent 用
`duolo automation` / `duolo report` 建定时任务、报告结果，结果汇总给调度 bot，还有自动归档、自动暂停、手机端），
它是 Duolo 自己的功能，不是插件。第三方要做自己的定时功能，用现有的 `schedule` + `execute(CreateTask)`。

- crate 从 `plugins/duolo.automations` 挪到 `crates/duolo-automations`，去掉了插件清单，插件页上不再出现。
- 没有开关：侧边栏的闹钟、项目菜单、命令面板、命令行、手机端、给 Agent 和 bot 的说明都不再判断插件开没开。
  不想用就不建，或者暂停已有的。
- 以前在插件页关掉过 `duolo.automations` 的，第一次运行新版本时把已有的定时任务全部暂停（而不是突然又跑起来），
  并从 `plugins.json` 里去掉这一项，只迁移一次（`automation::old_plugin_switch`，在 `Engine::open` 里）。
- 发给手机的 `automations_disabled` 字段保留（只增不改），总是不发。
- 界面：`AutomationsPage` 从 `app/src/plugins/automations/` 挪到 `app/src/components/`。
- 边界名单少了 5 条（30 条）。

## 第 7 步实际做成的样子（数据库）：真正的插件

按 [plugin-database.md](plugin-database.md) 做（四点都按建议），细节和与方案不同的地方见那份文档的文末。

- 宿主多了四种通用能力：给 Agent 的工具（`agent_tools` + Duolo 的 MCP 桥 + `duolo tool`）、按任务授权（`grants:own`）、
  密码（`secrets:own`）、只给内置插件的旧数据读取（`legacy/state`）。插件接口 1.2。
- 数据库插件只用这些接口；core、引擎、桌面应用、命令行里的数据库代码都删了。老用户的连接、授权、密码自动迁过去。
- `sdk/examples/acme.notes`：第三方不改 Duolo，就能给 Agent 加工具、让用户按任务授权。
- 边界名单从 30 条减到 22 条。

## 面板注册表（界面不再按插件 id 挂面板）

- 宿主告诉界面每种编进桌面应用的视图（`terminal`、`changes`、`review`、`database`）现在由哪个插件提供
  （`Host::views`）。任务页、侧边栏只在提供它的插件开着时显示这个视图，并以那个插件的身份调用（`useViewPlugin`）。
- 新贡献点 `project_menu`：侧边栏项目菜单（和它的任务的菜单）里的一项，打开插件的面板。目前只能打开桌面应用画的窗口
  （内置插件的 `database`），清单检查会拦下别的。数据库的入口改由它提供。
- 打开窗口统一走 `openViewFor(view, task)`（原来的 `openDatabaseFor` 删了），侧边栏按视图名挂上窗口。
- `app/src/plugins/views.tsx` 是 Duolo 自己的界面引用内置插件界面的唯一入口；边界测试新增第 5 条检查
  （`app-imports-plugin-ui`），现在没有越界。
- 界面上按插件 id 判断的只剩功能开关：起分支名（`duolo.naming`）、从 issue 建任务（`duolo.github-issues`）、
  提醒（`duolo.notifications`）、调度 bot（`duolo.dispatch`），和 Rust 那边同类的判断一起，留给第 8 步之后处理。

## 第 8 步实际做成的样子（调度 bot）：Duolo 自己的功能

评估后决定（已确认）：调度 bot 留在 Duolo 本体，不做成插件。
- 它的核心动作是替你做决定：批准方案会建任务、启动 Agent、增删定时任务，属于信任边界，插件接口也一直不许插件批准方案。
- 它和任务模型（`State.bot`、`State.plans`、`Task.plan`）、手机两端的方案界面绑得很深；定时任务（第 6 步已放回内核）还要把结果交给它。
- 第三方要做类似的助手，用事件、`agent/ask`、`execute(CreateTask)`；真有"插件提方案、你来批准"的需要时，再单独设计由
  Duolo 画确认框的接口。

做法：
- 代码从 `plugins/duolo.dispatch/dispatch.rs` 挪到 `crates/duolo-engine/src/dispatch.rs`，去掉插件清单，插件页上不再出现。
- 开关改成 设置 → 通用 里的"Duolo Bot"（`Settings.dispatch_enabled`，默认开）。关掉时侧边栏和手机上不显示，它的 Agent 停下，
  定时任务的结果不再发给它，方案都留着；用它的命令报 `dispatchOff`。
- 以前在插件页关掉过 `duolo.dispatch` 的，第一次运行新版本时迁移成"关"，并从 `plugins.json` 里去掉这一项，只迁移一次
  （`Settings::migrate_dispatch_switch`，和换账号的迁移共用一段代码）。
- 边界名单从 22 条减到 20 条（`dispatch.rs` 里原有的两处判断现在按真实路径列出）。

## 清空边界名单

边界名单（`duolo-plugin-host/tests/boundary-allowlist.txt`）从 20 条清到 0 条，按"功能属于 Duolo，面板是插件"的原则：

- **审阅**：审阅流程是 Duolo 的，`duolo.review` 只是它的面板。引擎不再判断插件开没开；桌面、原生菜单和手机在没有插件画审阅
  视图时隐藏审阅入口（`AppState.review_view`，每次插件重新加载时更新，手机总览拿着引擎的锁也不用等宿主）。终端界面和命令行
  照常能审阅。`duolo_engine::REVIEW_PLUGIN` 删了。
- **终端**：任务里的 shell 是 Duolo 的，引擎不再判断插件。插件开的终端仍然只在有插件画终端视图时才允许（桌面应用检查
  `AppState.terminal_view`，报新错误 `noTerminalView`），保证插件的命令只在你看得到的终端里运行。
- **Agent 声明**：引擎判断"声明这个 Agent 的内置插件开没开"，插件 id 来自 Agent 声明本身；接口改名为
  `set_agent_packages` / `package_enabled`，命令行和桌面应用用同样的方式算出开着的内置插件。`Host::bundled_enabled` 删了。
- **插件界面**：issue 菜单和小组件改用插件上下文（新增 `ctx.run(命令, 字符串参数)`）和公共 UI 组件；桌面应用的
  `github_issues` 命令删了。
- 顺带修了一个问题：面板调用自己插件的命令（`command/run`）以前会先过能力检查而被拒，数据库窗口因此打不开；现在自己的命令
  不需要能力。
- 边界测试的自检改成用构造的代码行验证每条规则，因为现在的代码里已经没有越界。
- **界面上的功能开关**（之后补做）：新建任务页的"从 issue 建任务"和"AI 起分支名"改成看原生贡献点有没有插件提供
  （`Host::natives`、`useNative("task_sources", "github_issues")`），不再认插件 id；设置里的提醒渠道（系统通知、声音、手机）
  是 Duolo 自己的，一直显示，提醒插件只决定什么时候提醒。`App.tsx` 认 Agent 插件改用 Agent 声明里的包名，不再看
  `duolo.agent-` 前缀。边界测试新增第 6 条：Duolo 自己的界面不按插件 id 问开没开（`app-asks-if-plugin-on`）。

## 组件化做到哪里（2026-12-04 review 后的决定）

review 之后修掉的：方法级的高风险能力检查、原生插件"忙"被当成"卡死"（加了 `Job`）、数据库插件读不到状态时误删连接和
密码、钥匙串按数据目录区分、`gh` 的时限、插件界面改用 Duolo 给的上下文、插件界面 import 改成白名单、"逐个停用"的测试。
接着按下面几条（已确认，都按建议）做完了。

### 1. 内置插件是"可以开关的功能模块"

内核代码里没有插件 id，但内核按名字认识每种原生贡献：原生视图只有数据库窗口（`NativeView = "database"`），新建任务页认
`task_sources:github_issues` 并画 `IssueMenu`，起名认 `naming_providers:branch_names`；清单检查只许内置插件提供这些。
所以内置插件关得掉、换不掉，第三方也做不出同样的东西——这是有意的取舍，不是还没做完。

以后真有第三方要做这类面板时，再做通用的界面位置（任务下方、任务旁边、项目窗口、新建任务的"来源"菜单）：插件声明
"放在哪个位置 + 画什么"，内核按位置画、不认名字，第三方的网页插件（iframe）用同样的位置。到那时，`plugin_call` 里的插件
身份必须由宿主按来源绑定（现在是编进应用的界面自己报的，因为它们本来就是 Duolo 自己的代码）。

### 2. 审阅、改动、终端：Duolo 自己的界面

和语音、定时任务、调度 bot 一样，不再是插件（以前关掉审阅面板时，调度 bot、定时任务、命令行照样发起审阅，结果在桌面和
手机上却看不到）：

- 三个面板在 `app/src/components/`，直接调后端；工具栏按钮是内置条目，id 还是 `review`、`changes`、`shell`，
  保存过的工具栏偏好照样有效。
- 没有清单，插件页上不再出现；`plugins.json` 里它们的旧条目第一次运行新版本时去掉（`Settings::forget_panel_plugins`）。
- 审阅入口、终端菜单、插件开终端都不再看有没有视图插件：`AppState.review_view`、`terminal_view` 和错误 `noTerminalView`
  删了；发给手机的 `reviews_disabled`（只增不改）不再发。
- 面板上下文（`PanelContext`）只剩插件面板以插件身份发的调用：`call`、`command`、`run`。

### 3. 内置插件的清单列表在 `duolo-builtins`

`duolo_builtins::manifests()` 和插件代码列在一起；宿主不再 `include_str!` `plugins/` 下的文件，`Registry::load*` 要求调用方
传入 `Builtins`（桌面应用、命令行各自检查一次；宿主用 `HostOptions::builtins`）。Agent 的包仍由注册表从 Agent 声明生成
（Agent 声明是 Duolo 自己的）。边界测试不再豁免 `registry.rs`，并且也拦 `include_str!` 读 `plugins/`；`duolo-builtins`
检查 `plugins/` 下每个文件夹都列上了。

### 4. 插件自己的错误和旧密码

- `UserError` 里只给插件用的 `DatabaseAccess`、`DatabaseFailed`、`InvalidIssue`、`IssueNotFound` 拿掉了：两个插件各有
  自己的 `Refusal`（已经是用户的语言），文案键改为 `db.error.*`、`issue.error.*`，措辞不变。`gh` 的错误（`ghMissing`、
  `ghSignedOut`、`ghFailed`、`ghTimedOut`、`notGitHubRepo`）建 PR 也用，留在 Duolo。
- 旧密码经宿主的 `legacy/secret` 读、删（只给内置插件；只限 Duolo 自己的旧服务 `io.duolo.*`，不含插件的服务）。数据库插件
  不再依赖 `keyring`，边界测试第 3 条拦插件 crate 依赖 `keyring`。
- 原生插件在 Duolo 进程里运行、权限等于 Duolo：能力检查和边界测试管的是"约定"，不是安全边界。

## 新功能不改内核（已做完，`feat/plugin-entries` 分支）

### 为什么要做

做"提需求和 bug"（[feedback.md](feedback.md)，内置插件 `duolo.feedback`）时，功能本身只在 `plugins/duolo.feedback/` 和
`app/src/plugins/feedback/` 里，但为了一个侧边栏按钮、一个窗口、打开一个网址，内核改了这些地方：

| 改了什么 | 原因 |
|---|---|
| 新贡献点 `app_actions`：`duolo-plugin-api` 的清单和检查、`duolo-plugin-host` 的 `actions.rs`、`view.rs`、`commands.rs`、`api.ts`、`bundledPlugins.ts`、`Sidebar.tsx` | 入口位置是一个个单独的贡献点（`task_actions`、`task_menu`、`project_menu`），侧边栏底部没有，只能新加一套 |
| `NativeView` 类型、`PROJECT_VIEWS` / `APP_VIEWS`、`plugins/views.tsx` 里加 `"feedback"` | 编进应用的窗口靠手写的名单，不会自动发现 |
| `PanelContext` 加 `openUrl` 字段 | 插件界面能用的能力是写死在上下文结构里的 |
| `Cargo.toml` 的成员和依赖、`duolo-builtins` 的两个列表、图标名单 `ICONS` 加 `lightbulb`、全局 `styles.css` | 列表都是手写的；样式只能放在全局文件 |

目标：**新增一个内置插件，只要入口放在已有的位置、用已有的能力，就只改 `plugins/<id>/`、`app/src/plugins/<id>/`
和 `locales/*.json` 里自己的文案。** 内核只在两种时候改：新增一种界面位置，或新增一种插件能力；加一次，所有插件都能用。

### 一、插件窗口自动发现（小）

- 每个内置插件的界面目录有一个 `index.tsx`，导出它画的窗口：`export const views = { feedback: FeedbackDialog }`。
- `app/src/plugins/views.tsx` 用 `import.meta.glob("./*/index.tsx")` 收集，不再手写每个插件；它仍是
  Duolo 的界面引用插件界面的唯一入口（边界检查第 5 条不变）。
- 去掉 `NativeView` 联合类型（改成 `string`）和 `PROJECT_VIEWS`、`APP_VIEWS`。清单检查改成：`panels.native` 只许内置插件
  声明；名字是否真有对应的窗口，由一个测试对照 `index.tsx` 导出的名字检查，不在清单检查里点名。
- 窗口是"整个应用的"还是"某个项目的"，由打开它的位置决定（见三），不再由名单区分。

### 二、内置插件自动登记（小）

- 工作区 `members` 改成 `plugins/*` 通配；插件 crate 的依赖由 `duolo-builtins` 的 `build.rs` 扫描 `plugins/*/duolo-plugin.toml`
  生成 `manifests!` 列表和 `natives()`（有 `Cargo.toml` 的才算有代码）。现在"`plugins/` 下每个文件夹都列上了"的检查随之去掉。
- `duolo-builtins` 本来就是规定的"内置插件列表"，内核别处仍不依赖插件 crate，边界规则第 1 条不变。

### 三、统一的界面位置（中，收益最大）

把 `task_actions`、`task_menu`、`project_menu`、`app_actions` 合成一种贡献 `entries`：放在哪个位置、图标、标题、点了做什么。

```toml
[[contributes.entries]]
id = "feedback"
slot = "sidebar.footer"
icon = "lightbulb"            # ICONS 里的名字，或插件目录里的单色 .svg（和现在的工具栏按钮一样）
title = "%feedback.title%"
action = "panel:feedback"     # panel:<id> 打开面板或窗口；command:<id> 运行命令
when = "…"                    # 可选，同现在的 `when`
order = 50                    # 可选
```

- **初始的位置**就是现在已有的四个：`task.toolbar`（任务工具栏，原 `task_actions`）、`task.more`（任务的"更多"菜单，原 `task_menu`）、
  `project.menu`（侧边栏项目菜单和它的任务的菜单，原 `project_menu`）、`sidebar.footer`（侧边栏底部按钮，原 `app_actions`）。
  以后要的位置（社区抽屉顶部、原生菜单、命令面板）每个加一次。后来加了 `sidebar.top`（侧边栏顶部一排按钮，闹钟旁边），
  反馈插件的灯泡放在这里，手机入口挪到了底部。
- 宿主只提供一个列表（`Host::entries()`：位置、插件、标题、图标、动作），界面每个位置用同一个组件按位置取、按 `order` 排，
  不认识是哪个插件。`turn_off_each` 改成检查 `entries`。
- 位置决定窗口的上下文：`project.menu` 打开的窗口拿到项目（和任务），`sidebar.footer`、`sidebar.top` 打开的拿不到。
- 兼容：四个旧贡献点名字保留为别名，读清单时换算成 `entries`，第三方插件不用改；清单格式只增不改。
- 图标：`sidebar.footer` 也允许插件自带 `.svg`，`ICONS` 不用为一个插件加名字。

### 四、插件能力走宿主的方法（小～中）

- 打开网址这类能力不再是 `PanelContext` 的字段，而是宿主的方法，经 `ctx.call(method, params)` 调用，宿主按清单里申请的能力
  检查（例如 `app/openUrl`，能力 `open:url`，只许 `https://`）。`PanelContext` 只剩 `call`、`command`、`run`，结构不再变。
- 公共的界面能力（打开网址、复制到剪贴板、选文件）放进一组 `app/*` 方法，内置插件和以后的第三方插件用同一套。

### 五、样式跟着插件走（小）

- 插件的样式放在自己目录的 `.css` 里，由它的组件 `import`，不再改全局 `styles.css`。颜色检查（`check-colors.mjs`）
  照样覆盖插件目录：只能用主题变量。

### 不做的

- **第三方插件画窗口**（[plugin-design.md](plugin-design.md) 里的 iframe 网页界面或组件树）：要沙箱、`duolo-plugin://` 协议、
  postMessage 版的上下文、主题和多语言，工作量以周计；内置插件用不着，等真有第三方要做界面时再做。到那时第三方用同样的
  `entries` 位置和 `app/*` 方法，`plugin_call` 里的插件身份改由宿主按来源绑定（见上文"组件化做到哪里"第 1 条）。
- **插件自带语言包**：文案仍在 `locales/*.json`，由 `pnpm build` 的检查保证 14 种语言齐全。

### 顺序和工作量

1. 一、二、五（1～2 天）：之后新加的内置插件，入口用现有位置时不用改内核。
2. 三、四（3～5 天）：入口放哪、用哪些常用能力，都在清单里声明。建议在社区聊天开工前做，聊天抽屉的入口和把反馈入口挪进抽屉
   都会用到"位置"，不用再为聊天加一个专用贡献点。
3. 做完后把 `duolo.feedback` 改成用 `entries` 和 `app/openUrl`，`app_actions`、`openUrl` 字段随之去掉，作为验收：
   这一步只应改插件自己的两个目录。

### 已确认（都按建议）

1. 初始位置就是上面四个，原生菜单以后要时再加。
2. 旧的贡献点保留为别名（`task_actions`、`task_menu`、`project_menu`）。`app_actions` 只在反馈分支上有过、从没进过 main，
   合并前删掉，不留别名。
3. 单独的分支 `feat/plugin-entries`，先于社区聊天。反馈和插件机制一起从这个分支合进去（反馈分支不单独合，免得
   `app_actions` 进 main）。

### 实际做成的样子

- **自动登记**：`duolo-builtins` 的 `build.rs` 扫描 `plugins/*/duolo-plugin.toml`，生成 `manifests()` 和 `natives()`。
  和设计不同的一点：Cargo 要求依赖写明，所以有代码的插件仍要在 `crates/duolo-builtins/Cargo.toml` 加一行路径依赖；漏了的话
  构建会报错并说要加哪一行。工作区 `members` 只剩 `crates/*`，插件 crate 经这行依赖自动成为工作区成员（`cargo test --workspace`
  照样跑它们的测试）。
- **窗口自动发现**：`app/src/plugins/<folder>/index.tsx` 导出 `views`，`plugins/views.tsx` 用 `import.meta.glob` 收集。
- **后台循环 panic 后自动重来**：给插件分发事件的循环（`host.rs` 的 `pump`）和刷新界面的循环用 `duolo_core::keep::running` 启动，
  panic 后隔 1、2、4……最多 30 秒从头开始。
- **一个插件出错不影响 Duolo**：每个插件的界面在第一次渲染前各自加载（`loadPluginUi`），加载失败的写日志、跳过；画的时候都包着
  自己的错误边界（`components/PluginGuard.tsx`），出错只换掉这个插件的窗口，可以重试或关闭。内置的清单（插件和 Agent）写错了也只少它自己，
  调试版同样不会 panic，由测试拦住（`every_builtin_manifest_is_valid`、`built_ins_are_valid_and_start_on`）。
  窗口拿到 `PluginWindowProps`（`app/src/ui/context.ts`）：上下文，加上从项目菜单或任务打开时的项目和任务。`NativeView` 改成
  `string`，`PROJECT_VIEWS`、`APP_VIEWS` 删掉；`panels.native` 仍只许内置插件声明。
- **`entries`**：清单里的 `[[contributes.entries]]`（`EntrySpec`，位置在 `manifest::slot`）。三个旧贡献点在
  `Contributes::all_entries` 里换算成对应位置，检查和显示都只看 `all_entries`。工具栏和"更多"菜单两个位置共用一套 id
  （工具栏的设置存着它们），其余位置各自一套。宿主给界面一个列表 `Host::entries()`（`EntryInfo`，带 `slot`），任务的两个位置
  仍走 `task_actions()`，形状不变，用户自定义的工具栏不受影响。界面按位置取（`useEntries(slot)`）。数据库和反馈插件改用 `entries`。
- **`url:open`**：插件窗口用 `ctx.call("url/open", { url })` 打开网页，只许 `https://`，宿主检查能力后经 `Desk::open_url` →
  `Ui::open_url` 交给桌面应用。只接受插件窗口发来的调用（`Host::ui_call`），插件程序自己调会被拒，免得后台插件随时弹网页。
  插件接口升到 1.3。`PanelContext` 去掉了 `openUrl`，只剩 `call`、`command`、`run`。
- **样式**：数据库和反馈的样式挪到各自目录的 `database.css`、`feedback.css`；`check-colors.mjs` 也检查插件目录里的 `.css`。
- **图标**：内置插件没有自己的文件夹，用不了自带的 `.svg`，仍用 `ICONS` 里的名字；要新图标时往这个名单加一个名字（数据，不是逻辑）。
- **验收**：`duolo.feedback` 在内核的非测试代码里已经不出现，只剩 `duolo-builtins/Cargo.toml` 的一行依赖和 `ICONS` 里的
  `lightbulb`。
- **review 后补的**：用 `entries` 声明的工具栏按钮也能设角标和状态（`action_ids` 按 `all_entries` 取）；重复 id 的报错写出
  这组 id 可能来自的贡献点（"task_actions, task_menu and entries"）；项目菜单项写了图标要在名单里，写 `when`、`shortcut`
  报错。窗口名不再查名单，改由 `app/src/plugins/views.test.ts` 检查：内置清单里的每个原生窗口名都有窗口、名字不重复、
  不会有两个插件导出同名窗口。窗口的 key 带上窗口名和任务，从另一个任务打开数据库时窗口重新打开。

