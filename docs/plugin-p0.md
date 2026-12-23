# 插件 P0：地基和外观

整体设计见 [plugin-design.md](plugin-design.md)。这里写 P0 具体做什么、放在哪、按什么顺序做。

## 范围

P0 做两件事：

- **地基**：插件能被发现、校验、启用和停用；带程序的插件能在单独的进程里运行，通过公开接口读任务、听事件、发命令、注册命令和两个改写钩子；
  有能力授权、安全模式、日志；有 TypeScript SDK 和 `duolo plugin` 命令。
- **外观**：整个 Duolo 的配色由主题决定，桌面界面、终端、手机一起换；有壁纸、提示音、VS Code 主题导入。
- **任务工具栏**：终端上方那一排按钮改成插件槽位。P0 先让按钮能运行命令；打开面板、把改动和终端迁成插件在 P1、P2。

做完的标志：

1. 外面的人照着文档，半小时内写出一个"任务做完发到飞书"的插件，`duolo plugin dev` 能跑起来。
2. 不改 Duolo 的代码，写一个文件夹就能做出一套浅色主题，桌面、终端、手机一起换；VS Code 主题一条命令转过来。
3. 一个插件能在终端上方加一个按钮（例如"在编辑器里打开"），按条件显示；用户能隐藏按钮、调换顺序。
4. 把所有第三方插件删掉，或者用安全模式启动，Duolo 和现在完全一样。

**不在 P0**：浮层、面板（所以按钮还不能打开面板）、把改动和终端迁成插件、用量、凭据、密码保存、任务来源、拦截钩子、从 git 安装、官方目录、自定义 CSS、把内置功能迁成插件。
接口里给它们预留名字，但不实现。

## 新增和改动的代码

```
crates/
  duolo-plugin-api/        新：公开接口。清单、能力、协议消息；命令、事件、总览从 duolo-core 转出来
  duolo-plugin-host/       新：插件宿主。加载、校验、授权、进程、事件分发、钩子、定时、日志。不依赖引擎
sdk/runner/                新：第三方 JS 插件的运行器（一个进程，每个插件一个 worker 线程），随 Duolo 发布
  duolo-app/               改：实现宿主要的 Host trait，接上快照循环；外观和插件的命令；duolo-plugin:// 协议
  duolo-cli/               改：duolo plugin …、duolo theme import、--safe
  duolo-core/              改：Settings 加外观字段；wire::Overview 加主题（给手机）
app/src/
  lib/theme.ts             新：把主题的颜色写到页面上、通知终端换色、预览
  lib/terminals.ts         改：终端配色从当前主题读，不再写死
  styles.css               改：写死的颜色全部换成变量
  components/AppearanceSettings.tsx   新：设置 → 外观
  components/PluginSettings.tsx       新：设置 → 插件
  components/PluginConsent.tsx        新：启用插件时的授权确认
  components/TaskToolbar.tsx          新：终端上方的工具栏，按登记的按钮画（从 TaskView.tsx 拆出来）
  lib/when.ts                         新：按钮的显示条件（when 表达式）
plugins/                   新：随 Duolo 发布的内置插件（P0 只有 duolo.theme-dark、duolo.theme-light 两个主题）
sdk/typescript/            新：@duolo/plugin，类型从 duolo-plugin-api 生成
sdk/templates/             新：duolo plugin new 用的模板（data、program）
mobile/ios、mobile/android 改：按总览里的主题换颜色
mobile/contract/wire.json  改：加上主题的样例
locales/*.json             改：新文案，14 种语言
```

依赖方向：

```
duolo-core ◀─ duolo-plugin-api ◀─ duolo-plugin-host ◀─ duolo-app
                     ▲                                  │
                     └──────── 插件（SDK 生成的类型）      └─ duolo-engine
```

`duolo-plugin-host` 不依赖 `duolo-engine`，和 `duolo-link` 一样：它要的数据和动作由桌面应用通过一个 trait 给（见下文）。
这样宿主能单独测试，以后搬进守护进程 `duolod` 也不用改。

## 一、`duolo-plugin-api`

只放类型，不放逻辑。依赖只有 `duolo-core`、`serde`。这是唯一的公开接口：版本化、只加不改，规则和 `duolo-core/src/wire.rs` 一样
（字段只增不改；不认识的 `type` 忽略，不报错）。

| 模块 | 内容 |
|---|---|
| `version` | `API_VERSION = (1, 1)`。加方法、加字段时升小版本；改了已有的意思才升大版本 |
| `manifest` | 清单类型和校验。支持主题、终端配色、声音、字体、图标、局部样式、面板、小部件、工具栏、钩子、定时器和额度来源。实际可声明的字段以 `duolo-plugin-api/src/manifest.rs` 为准，原生扩展由随应用编译的插件提供。 |
| `capability` | 能力的枚举、每个能力从哪个版本起有、给用户看的说明对应的文案键 |
| `protocol` | 宿主和插件之间的消息（下文） |
| `theme` | 颜色变量表（下文「外观」）：变量名、哪些必填、怎么推导、对比度要求 |
| `when` | 按钮显示条件的语法和能用的字段（下文「任务工具栏」），Rust 和 TypeScript 各实现一份，用同一组样例测 |
| 转出 | `duolo_core::{Command, CommandResult, TaskEvent, EventKind, TaskId}`、`duolo_core::wire::Overview` |

**为什么用手机端的 `Overview` 当查询结果**：它本来就是给外部客户端的，字段只增不改，里面只有数据不放句子，
三端已经有样例和测试（`mobile/contract/wire.json`）。插件看到的任务和手机看到的一样，不用再设计一套。

`Command` 不是全部开放给插件。P0 开放的：

| 命令 | 要的能力 | 说明 |
|---|---|---|
| `CreateTask` | `task:create` | |
| `StartReview`、`SwitchWriter`、`SetReviewer` | `task:write` | |
| `CloseTask` | `task:write` | 照常先保存改动（内核的保存检查） |
| `SendMessage`、`Interrupt` | `agent:send` | 高风险：P0 没有官方审核，只给开发模式（`duolo plugin dev`）的插件 |
| `Answer`、`PressKeys`、`ApprovePlan`、`DiscardPlan`、`DecideFinding` | 不开放 | 这些是替用户做决定，P0 不给任何插件 |
| `OpenBot`、`SetAutomationEnabled`、`RunAutomation` | 不开放 | 等这些功能迁成插件时再定 |

## 二、协议

JSON-RPC 2.0，一行一条，走插件进程的标准输入输出（标准错误进日志）。和 `duolo-chat` 的 `rpc.rs` 同样的写法，可以共用读写线程的代码。
第三方 JS 插件共用一个进程（见下文「进程」），这时每条消息多一个 `plugin` 字段，由运行器填；单独一个进程的插件不用带。下面的方法对两种都一样。
单条消息最大 1 MB；每个插件同时最多 16 个没回复的请求。

**启动**：

1. 宿主 → 插件 `initialize`：`{ api: [1,0], duolo: "0.9.0", plugin: "acme.feishu", locale: "zh-CN", capabilities: [...], dataDir: "..." }`
2. 插件回复：`{ commands: ["send-test"], hooks: ["task.create.before"], events: ["task.status"] }`，说明自己处理哪些
3. 宿主 → 插件 `initialized`（通知）。之后才投递事件。

**宿主 → 插件**：

| 方法 | 类型 | 说明 |
|---|---|---|
| `event` | 通知 | 一批任务或额度事件；任务内沿用事件编号。额度事件订阅需要 `usage:read`，可订阅的类型和字段见 docs/plugin-design.md「用量统计做成插件」 |
| `command/run` | 请求 | 用户在 ⌘K 或 `duolo <插件> <命令>` 里运行了它的命令，带参数 |
| `hook/run` | 请求 | `{ hook, payload }`，回复 `{ decision: "continue", payload }`；P0 只有改写，没有拦截 |
| `schedule/fire` | 请求 | 到点了，带这次唤醒的编号 |
| `locale/changed` | 通知 | 用户换了语言 |
| `shutdown` | 请求 | 要停了，1 秒后不退出就结束整棵进程树 |

**插件 → 宿主**（每个方法属于一种能力，没被授予的回错误 `capabilityDenied`）：

| 方法 | 能力 | 说明 |
|---|---|---|
| `overview` | `task:read` | 和手机看到的一样的总览 |
| `events/since` | `task:read` | 某个任务第几条之后的事件 |
| `execute` | 看命令（见上表） | 执行一条命令，带幂等编号（和手机发的命令一样，`execute_from` 记住编号，重发不会执行两次） |
| `storage/get`、`set`、`delete`、`keys` | `storage:own` | 插件自己的键值存储，每个插件 5 MB |
| `notify` | `notify` | 系统通知（标题、正文、点开去哪个任务） |
| `log` | 不用 | 写插件日志 |

错误码和 `UserError` 一样用字符串（`capabilityDenied`、`unknownMethod`、`tooLarge`、`busy`、`invalidParams`、
`commandFailed:<错误码>`）。插件拿到的错误不带句子，SDK 按语言显示。

## 三、插件宿主 `duolo-plugin-host`

### 桌面应用给宿主的东西

照 `duolo-link` 的 `Host` trait 写：

```rust
pub trait Desk: Send + Sync + 'static {
    fn overview(&self) -> Overview;                          // 复用 phone.rs 生成总览的代码
    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent>;
    fn execute(&self, id: &str, command: Command) -> CommandResult;   // ops::execute_from，自己拿锁
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>);
}
```

宿主自己从不拿引擎的锁。事件由桌面应用的快照循环送过来：`spawn_snapshot_loop` 里 `engine.poll_events()` 拿到事件、
**放开锁以后** `host.deliver(events)`，宿主放进各插件的队列就返回。

钩子要在引擎做事的半路调用，所以引擎这边加一个口子：`Engine::set_prompt_hook(Box<dyn Fn(...)>)`。
引擎在**锁外**调用它（`ops::create_task` 的"准备 → 干活 → 登记"里，"干活"那一步），超时了就用原来的内容。

### 各个部分

| 部分 | 做什么 |
|---|---|
| 发现 | 读三处：内置的（`plugins/` 编译进程序）、`~/.duolo/plugins/<id>/`、开发模式登记的目录。同名时开发模式 > 用户装的 > 内置的。不从项目目录读 |
| 校验 | 清单格式、`id` 和文件夹名一致、`engines.duolo` 满足、贡献点没超出 `execution` 等级、预留贡献点是空的、资源文件在插件目录里（不能 `../`）、文件大小上限。写错的跳过，`UserError::PluginInvalid` 告诉用户哪里错了（和现在 `AgentPluginInvalid` 一样） |
| 状态 | `~/.duolo/plugins.json`：每个插件启用没有、授予了哪些能力、授权时清单的指纹、开发模式的目录、崩溃次数。用 `store::save_json` 原子写 |
| 授权 | 启用一个要能力的插件时，界面弹确认框列出能力（文案在 `plugin.capability.*`）。清单的能力变多了（指纹变了），停用并请用户重新确认。只有数据的插件不用确认 |
| 进程 | 内置插件在 Duolo 的进程里，不另开。第三方 JS 插件共用一个运行器进程（`sdk/runner/`，随 Duolo 发布），每个插件一个 worker 线程，堆内存上限 256 MB；非 JS 插件、把运行器弄崩过的、开发模式的、申请了高风险能力的单独一个进程（共享进程不是安全边界，见 plugin-design.md）。发给插件的事件一次一批，上一批读完才发下一批；30 秒什么都不读、或钩子连续 3 次超时，按卡死处理（结束并算一次崩溃）。有激活事件才启动插件的线程：收到它订阅的事件、它的命令被运行、它的钩子被调用、定时到点。5 分钟没事做就结束它的线程，运行器里没有线程了就关掉进程。用 `duolo_core::process` 启动，`ProcessTree` 结束 |
| Node | 用户的 Node 版本够新（P0 定为 20 以上）就用它；没有就在第一次启用 JS 插件时下载指定版本到 `~/.duolo/runtime/node-<版本>/`，校验哈希，下载前告诉用户要下多大 |
| 崩溃 | 一个插件的线程出错或卡住（调用超时）：结束这个线程，按 1、2、4、8…秒（最多 60 秒）重启；10 分钟内 5 次就停用，通知用户，插件页显示"因为反复崩溃停用了"。整个运行器进程崩了：重启它，崩溃时正在干活的插件以后单独开进程 |
| 事件分发 | 每个插件一个队列，最多 1000 条；满了丢最旧的，并在下一批里带上 `dropped: n`。一批最多 200 条（和手机一样的 `PAGE`） |
| 钩子 | 按插件加载顺序串起来，每个插件 1 秒，整条 2 秒，超时或出错就跳过这个插件、用上一步的内容接着走，记日志 |
| 定时 | 插件在清单里写 `[[contributes.schedules]] cron = "0 9 * * 1-5"`。只有桌面应用执行，上次到点的时间记在插件数据目录里；应用没开时错过的只补最近一次（12 小时内），和定时任务的规则一样 |
| 日志 | `~/.duolo/plugin-data/<id>/logs/`，按天滚动，留 7 天。插件的 `log`、标准错误、宿主记的事（启动、崩溃、钩子超时、被拒绝的调用）都在这里 |
| 资源 | 每 10 秒看一次：运行器里按线程统计（事件循环的忙碌程度、堆大小），单独的进程按进程树统计 CPU 和内存；持续超过（CPU 50%、内存 500 MB）就在插件页标出来，P0 不自动停 |
| 安全模式 | `duolo --safe` 或启动时按住 ⇧：不加载内置以外的插件，主题回到默认。界面顶上一条提示和"正常重启"按钮 |

### 两个改写钩子

P0 只开放改写，不开放拦截：

- `task.create.before`：`{ project, prompt, title?, branch? }` → 可以改需求、标题、分支名。例如在需求后面加上团队规范。
- `agent.prompt.before`：`{ task, agent, text }` → 可以改要发给 Agent 的话。用户在界面上看到的仍是原话，改过的会在事件里记一条（谁改的）。

`task.create.before` 要 `hooks:transform` 能力；`agent.prompt.before` 要 `hooks:prompt`，它和 `agent:send` 一样是高风险能力，P0 里只对开发模式的插件生效。改写后的文字不能带换行和制表符以外的控制字符（防止替用户按键）。

## 四、清单（P0 能写的）

```toml
schema = 1
id = "acme.feishu"                  # 发布者.名字，小写字母、数字、-；duolo. 开头的留给内置
name = "Feishu notifications"       # 不翻译；要翻译的用 %键%
description = "%description%"
version = "0.1.0"
engines = { duolo = ">=0.1.0" }
execution = "program"
capabilities = ["task:read", "notify", "storage:own"]
activation = ["event:status", "command:send-test"]   # 不写时按贡献点推导

[main]
command = "node"
args = ["dist/main.js"]
# windows = { command = "node.exe", args = ["dist/main.js"] }

[[contributes.commands]]
id = "send-test"
title = "%commands.sendTest%"

[[contributes.schedules]]
id = "daily"
cron = "0 18 * * 1-5"
```

文案：插件文件夹里的 `locales/<语言>.json`，键在插件内部，宿主按 `<插件 id>/<键>` 查，和 Duolo 自己的文案分开，不会撞名。
找不到当前语言就用插件的 `en.json`，再没有就显示键本身。`duolo plugin check` 列出缺了哪些语言、哪些键。

## 五、外观

### 1. 颜色变量表

把现在 `styles.css` 的 `:root` 变量整理成公开的表，**原来的名字不改**（`--bg`、`--side`、`--text`…），只是补全、写进文档：

| 组 | 变量 | 必填 | 没写时怎么来 |
|---|---|---|---|
| 底色 | `bg` | ✓ | |
| | `side` | | 从 `bg` 往 `text` 方向走，走到和 `bg` 的对比度 1.26:1 为止（所有主题同一个台阶，量的是 ChatGPT 桌面端侧栏和主区的差） |
| | `raised`、`hover`、`active` | | 从 `bg` 往 `text` 方向依次调亮（深色）或调暗（浅色） |
| | `side-*`（`side-raised`、`side-line`、`side-muted`…） | | 侧栏、停靠面板这些画在 `--side` 上的区域里用的同一套：每个颜色按 `bg` → `side` 的差整体平移，面板里的线、hover、菜单才不会被面板底色吃掉 |
| | `line`、`line-strong` | | 同上，再多一档 |
| 文字 | `text` | ✓ | |
| | `muted`、`dim`、`faint` | | `text` 和 `bg` 之间按比例取 |
| 强调 | `accent` | ✓ | 现在叫 `--focus`，两个名字都认 |
| 状态 | `need`、`danger`、`ins`、`del`、`write`、`review` | | 用基础主题（`base`）的值。和手机的 `wait`、`bad`、`write`、`review` 对上 |
| 品牌 | `brand` | | `#07c160`（手机的主色，现在 `styles.css` 里写死了 8 处） |
| 遮罩和阴影 | `backdrop`、`shadow` | | 按 `base` |
| 终端 | `term-foreground`、`term-cursor`…`term-bright-white`（xterm 的 23 项，背景透明、由外层画）；主题里写在 `[terminal]` 表，去掉 `term-` 前缀（`foreground = "…"`） | | 从上面的颜色推导；ANSI 16 色用基础主题的 |
| 形状和字体 | `radius`、`sans`、`mono` | | 默认值 |

推导在 Rust 里做（`duolo-plugin-api::theme`），算出完整的一份再交给界面和手机，用 OKLCH 调亮度。不用 CSS 的 `color-mix()`：
Linux 上的 WebKitGTK 版本参差不齐。

**对比度检查**：`text` 对 `bg` 至少 4.5:1；`need`、`danger`、`ins`、`del` 对 `bg` 至少 3:1。达不到的换回基础主题的值，
`duolo plugin check` 报出来。主题能改得好看，但不能让人看不见"等你确认"。`side` 不参与检查：它离 `bg` 固定 1.26:1，是规则不是警告。

### 2. 清理写死的颜色

- `styles.css` 里 `:root` 之外还有 166 处颜色字面量（`#fff`、`#3fb950`、`#07c160`、`rgba(0,0,0,0.45)`…）。逐个换成变量；
  带透明度的写成变量加透明度（`rgb(from var(--danger) r g b / 0.1)` 在部分 WebView 里不支持，所以推导时多生成几个 `*-soft` 变量）。
- `lib/terminals.ts` 的 `THEME` 改成从当前主题读，换主题时更新所有 xterm 实例的 `options.theme`。
- `DuoloMark.tsx` 的标志颜色是品牌色，保留，不随主题变。
- 在 `pnpm build` 的检查里加一条（和语言包检查放在一起）：`styles.css` 的主题块以外、`components/`、`lib/` 里出现颜色字面量就报错，
  白名单只有标志。这样以后不会再有人写死颜色。

### 3. 主题怎么生效

- `Settings` 加三个字段（`#[serde(default)]`）：`theme`（主题 id，`auto` 跟随系统）、`theme_light`、`theme_dark`（跟随系统时各用哪个）。
  主题 id 写成 `<插件 id>/<主题 id>`。**没选过时仍是默认深色**（不自动跟随系统），老用户打开后看到的和以前一样；
  选的主题不在了（插件删了、关了）时退回同一明暗的内置主题。
- 推导规则写在颜色表的每一项上（`theme::Rule`）：中性灰按它在基础主题里"背景到文字之间的位置"重新混合，
  强调色系跟着 `accent` 平移，选中色在背景和 `accent` 之间混合，`tint` 按明暗取白或黑，状态色、ANSI 色、品牌色沿用基础主题。
  侧栏色 `side` 单独一档：从 `bg` 朝 `text` 走到对比度 1.26:1；画在 `--side` 上的面板用 `side-*`，即画布上的那个颜色按 `bg` → `side` 的差平移。
  内置主题只写三个颜色就能精确还原自己的整套调色板（有测试）。对比度不够时先换基础主题的颜色，还不够再换另一套的。
- 宿主算出完整的颜色表，通过 `view.rs` 发给界面；`lib/theme.ts` 写到 `document.documentElement.style`，同时设 `color-scheme`。
- 内置两个主题插件 `plugins/duolo.theme-dark`（就是现在的颜色）、`plugins/duolo.theme-light`（新做，颜色参照手机端的浅色）。
  它们是普通的数据插件，用来证明机制能用，也给作者当例子。
- **预览**：设置 → 外观里点一个主题先套用，顶上一条"保留 / 换回"，30 秒不选就换回去。

### 4. 壁纸和提示音

- 壁纸：主题里写 `[wallpaper] image = "assets/x.webp"`（或 `video`），`blur`、`opacity`、`behind = ["sidebar", "terminal"]`。
  终端的背景已经是透明的（`terminals.ts` 里"由外层元素提供底色"），壁纸垫在外层就行。图片最大 10 MB，视频最大 30 MB、静音循环，
  窗口在后台时暂停。
- 文件通过 `duolo-plugin://<插件 id>/<路径>` 给界面：在 Tauri 里注册这个协议，只能读插件目录里的文件（解析链接后再检查一遍在不在目录里），
  按扩展名给类型。P1 的网页浮层也用它。
- 提示音：`[[contributes.sounds]] event = "needs_you" | "done" | "failed"`，`file = "assets/ding.ogg"`。设置里有音量和静音。
  沿用 `notify.rs` 的规则判断什么时候响，和系统通知同一个时机。

实现时定下的细节：

- 链接：macOS、Linux 是 `duolo-plugin://localhost/<插件 id>/<路径>`，Windows 上 WebView2 要写成
  `http://duolo-plugin.localhost/<插件 id>/<路径>`，界面用 `platform.ts` 的 `pluginFileUrl` 拼，不自己写。
  路径检查是 `duolo-plugin-host/src/files.rs` 的纯函数（每一段都是普通名字、没有反斜杠，解析链接后还在插件目录里，是文件），
  内置插件没有目录，一律 404。支持 `Range`（视频要用），回 206。插件列表最多 3 秒重读一次。
- 壁纸：`opacity` 没写时 0.3，`blur` 最大 64，`behind` 没写时侧边栏和终端都垫；image 和 video 同时写或都不写时没有壁纸
  （`check` 会报）。大小上限由 `check` 管，超了插件不生效。视频静音、循环，窗口看不见（`visibilitychange`）时暂停。
  壁纸是侧边栏、终端外层里 `z-index: -1` 的一层（外层 `isolation: isolate`），颜色全用变量。
- 提示音：`crashed`、审阅失败 → `failed`，等你确认 → `needs_you`，写完、审完 → `done`；同一批里一种只响一次。
  只在系统通知会弹的时候响（同样的开关、正在看的任务不响）。同一个事件有几个插件给了声音时，先用当前主题所在插件的（主题包的声音跟着它的样子），再用排在最前的（内置在前，其余按插件 id）。
  音量、静音存在 `Settings` 末尾的 `sound_volume`（0–100，默认 60）、`sound_muted`。设置 → 外观里有试听按钮。

### 5. VS Code 主题导入

`duolo theme import <主题.json> [--name …]`：读 VS Code 主题的 `colors`，生成一个主题插件文件夹放进 `~/.duolo/plugins/`。

| VS Code | Duolo |
|---|---|
| `editor.background` | `bg` |
| `sideBar.background` | `side` |
| `editor.foreground` / `foreground` | `text` |
| `focusBorder`，没有时 `button.background` | `accent` |
| `list.hoverBackground`、`list.activeSelectionBackground` | `hover`、`active` |
| `panel.border` / `sideBar.border` | `line` |
| `terminal.ansi*`、`terminal.foreground` | 终端那 23 项（`terminal.background` 不用，终端背景跟着 `bg`） |
| `gitDecoration.addedResourceForeground`、`deletedResourceForeground` | `ins`、`del` |

`tokenColors`（语法高亮）P0 不用。主题自带的许可证文件一起拷过去，生成的插件里写明来源。

实现时定下的细节：转换在 `duolo-plugin-api/src/vscode.rs`（纯函数，能测），命令在 `duolo-cli/src/theme.rs`。
允许 JSONC（注释、末尾逗号）。插件 id 是 `imported.<名字转成小写连字符>`，描述写"Imported from the VS Code theme <文件名>"。
带透明度的颜色（`#rrggbbaa`）先叠到背景上再用。`type` 是 `light` / `dark` 时照着定 `base`，没有时按背景亮度判断；
没有可用的强调色时用这个 `base` 的默认值。缺 `editor.background` 或前景色时报错不生成。同名文件夹已存在时不覆盖。
同一文件夹或上一级里的 `LICENSE*` / `LICENCE*` 一起拷过去。生成后跑一遍 `check`，不通过就删掉生成的文件夹并报错。

### 6. 手机端

- `wire::Overview` 加一个字段 `theme`（`#[serde(default)]`，旧手机忽略）：当前主题算好的完整颜色表，浅色、深色各一份
  （主题只有一种时两份一样）。`mobile/contract/wire.json` 加样例，两端的核心库和测试一起改。
- iOS 的 `Palette`、Android 的 `Theme.kt` 改成"有主题就用主题的，没有就用现在的"。对应关系：`bg`→`bg`、`raised`→`raised`、
  `text`→`text`、`muted`→`muted`、`dim`→`dim`、`line`→`line`、`brand`→`green`、`need`→`wait`、`danger`→`bad`、`write`、`review`。
  `bubble`、`button`、`greenSoft` 这几个手机独有的，由宿主一起推导出来。
- 手机设置里加一个开关"跟随电脑的主题"，默认开。

实现时定下的细节：

- 只有用户在电脑上选过主题（`Settings::theme` 有值）才发 `theme`，没选过时手机保持自己的浅色、深色。
  跟随系统时发浅色、深色两个主题；选了一个固定的主题时两份都是它。
- 对应关系在 `duolo-plugin-host/src/themes.rs` 的 `phone_palette`：`bg`←`bg`、`raised`←`sunken`、`bubble`←`control`、
  `button`←`control-hover`、`text`、`muted`、`dim`、`line`、`green`←`brand`、`onGreen`←`on-brand`、`wait`←`need`、
  `bad`←`danger`、`write`、`review`、`gray`←`idle`；`greenText` 是 `brand`（和背景对比度不到 3 时和文字色各半混合），
  `greenSoft` 是背景里混 12% 的 `brand`。电脑在启动和改外观时重算一次，放在 `duolo-host/src/phone_theme.rs`。
- 手机只认 `#rrggbb`，不认识的名字和读不出的值忽略（用自带的颜色）；`theme` 本身坏了也不影响总览的其他内容。
  两端的核心库里是 `PhoneTheme`（`colors(dark:)`、`colors(_:follow:)`），界面的 `Palette` 按名字替换。
  iOS 的颜色换了之后整个界面重建一次（会回到首页），只在电脑换主题或切开关时发生。

### 7. 固定的界面名字

给主要的界面元素加上 `data-part`，写进公开文档，承诺不随便改。P0 先加上、先不开放自定义 CSS，到 P4 的 `styles` 直接能用：
`sidebar`、`sidebar-project`、`task-row`、`task-header`、`terminal`、`composer`、`changes`、`settings`、`dialog`、`statusbar`、`home`。

## 六、任务工具栏

### 先把现有的按钮改成登记的

`TaskView.tsx` 的 `<header>` 里现在每个按钮一个 `if`。先拆出 `TaskToolbar.tsx`：所有按钮（内置的也一样）都是一条登记，
`{ id, icon, title, when, group, order, action }`，工具栏按登记的列表、`when` 的结果、用户的隐藏和顺序画出来。
内置按钮的 `action` 暂时指向界面里现有的函数（打开改动面板、另开终端……），**行为不变**，只是换了画法。
这一步做完，插件的按钮和内置按钮就是同一种东西，P2 把改动、终端迁成插件时只是换掉 `action` 的实现。

现有按钮的登记（`app/src/lib/toolbar.ts` 的 `BUILTIN`，画法在 `components/TaskToolbar.tsx`）。先按 group（agent → git → view → layout）、
再按 order 排；顺序和改之前完全一样：

| id | group | when | 现在的 action |
|---|---|---|---|
| `bot.history` | agent | `task.isBot` | Duolo Bot 的需求记录 |
| `bot.archive` | agent | `task.isBot` | 给 bot 发"归档" |
| `database` | agent | `task.databases > 0` | 打开数据库 |
| `review` | git | `!task.inPlace` | 审阅按钮（有自己的状态：审阅中、有结果） |
| `changes` | git | `!task.inPlace` | 打开或收起改动面板 |
| `layout.split` | view | `view.canSplit` | 在旁边再开一个任务。内核的按钮（`fixed`），用户不能隐藏、不能挪 |
| `shell` | view | 总是 | 打开或收起终端（⌃ 加反引号） |
| `layout.zoom`、`layout.unsplit` | layout | `view.inPane` | 分屏时放大、关闭这一格。内核的按钮（`fixed`） |

任务的权限、终端 / 对话切换和转交原来也是工具栏的按钮（`agent.permission`、`agent.surface`、`handoff`），现在放在任务的底栏
（`components/TaskFooter.tsx`）；保存的偏好里还有这几个 id 时直接忽略。

`layout.split` 放在 view 组、排在终端按钮前面，是为了和改之前的顺序一样。`fixed` 的按钮永远在默认的位置，
用户挪动的只是其他按钮，它们填剩下的位置。

### 插件的按钮

```toml
[[contributes.task_actions]]
id = "open-in-editor"
icon = "code"                          # Lucide 的名字，用 P0 打包进来的那一套；或者 icon = "assets/x.svg"（单色，当遮罩用）
title = "%actions.openInEditor%"
when = "!task.inPlace"
group = "view"
order = 50
action = "command:open-in-editor"      # 也可写 panel:<id> 或 widget:<id>
```

- 点了以后宿主发 `command/run`，参数里带上 `{ task, agent }`。插件的程序没在运行时先启动它。
- `when` 的语法：字段（`task.inPlace`、`task.databases`、`task.isBot`、`task.state`、`agent.kind`、`agent.surface`、`agent.role`、`agent.chat`、
  `agent.isShell`、`view.inPane`、`view.canSplit`）、字面量、`== != > < >= <=`、`&& || !`、括号。不能调函数。写错的在 `check` 和加载时报出来，那个按钮不显示。
  Rust（`duolo-plugin-api/src/when.rs`）和界面（`app/src/lib/when.ts`）各实现一份，都跑 `fixtures/when.json`（`cargo test`、`pnpm test`）。
- 按钮的角标和状态（`ui:actions` 能力的 `taskActions/setState`）P0 先做 `badge` 和 `busy` 两个。
- 按钮太多、分屏变窄时放不下的收进"更多"菜单；`task_menu` 的项直接进"更多"菜单，"关闭任务"永远在最后、由内核画。

### 用户的调整

在工具栏上点右键：每个按钮一行，可以勾掉不显示，用左移、右移按钮调换顺序；"恢复默认"。存在 `Settings.task_toolbar`
（`#[serde(default)]`）：`{ hidden: [id…], order: [id…] }`，读写用 `task_toolbar` / `set_task_toolbar` 两个命令，保存前去重、限制长度。
布局按钮不在这个列表里。`order` 里没有的按钮（新装的插件）排在用户排好的后面；插件暂时卸掉时它的 id 留在 `order` 里，装回来还在原来的位置。
几个分屏共用同一份设置，在一格里改了，其他格马上跟着变。

### 插件按钮实际做成的样子（第 7 步后半）

- **后端**：`duolo-plugin-host/src/actions.rs` 把启用中的插件的 `task_actions`、`task_menu` 整理成界面要的样子
  （`TaskActionInfo`，`view.rs` 里叫 `TaskActionView`，`api.ts` 里叫 `TaskAction`）：id 是 `plugin:<插件 id>:<按钮 id>`、
  当前语言的标题（同时是悬停提示和菜单文字）、插件名、图标（`ICONS` 里的名字，或者插件文件夹里 SVG 的内容）、`when`、group、order、
  要运行的命令、是不是菜单项。按插件 id 排，同一个插件按清单里的顺序。命令 `task_actions` 读宿主当前的插件列表。
- **刷新**：宿主每次重读插件（启用、停用、装上、删掉、命令行改了 `plugins.json`、崩溃太多被停用）都调 `Desk::plugins_changed`，
  桌面应用发 `plugins-changed` 事件，界面重新取按钮。插件停用或删掉，它的按钮马上消失。
- **界面**：`lib/toolbar.ts` 的 `registered()` 把插件的按钮接在内置按钮后面，和内置按钮一样按 group、order 排，
  一样受 `when`、右键隐藏和排序管。不在的插件的 id 留在 `Settings.task_toolbar` 里，只是匹配不到。右键菜单里插件按钮显示成"标题（插件名）"。
  `task_menu` 的项按 `when` 进"更多"菜单，放在内置项后面、"关闭任务"之前。
- **图标**：`lib/pluginIcons.ts` 把 `ICONS` 的名字对到 Lucide 的组件，测试检查两边的列表一样；不认识的名字显示一块拼图。
  插件自带的 SVG 当遮罩用（和 Agent 图标一样），颜色跟着文字，里面的脚本不会运行。
- **状态**：点了以后调 `api.pluginRun(插件, 命令, 任务, agent)`，运行中按钮变灰、闪动、不能再点；失败了用现有的报错提示显示
  （`error.pluginFailed` / `error.pluginUnavailable`），按钮变红，悬停提示写上次的错误，下次运行时清掉。插件发的
  `taskActions/setState`（`plugin-action-state` 事件）给按钮加角标，`busy` 时也不能点。规则在 `lib/pluginActions.ts`（纯函数，有测试），
  共享的数据在 `lib/usePluginActions.ts`，所有分屏共用一份。
- 当前分屏处理插件声明的 `shortcut`，按该任务和 Agent 执行。分屏缩小时，宿主测量按钮宽度，将放不下的可调按钮收入「更多」。终端、改动、审阅（Duolo 自己的按钮）和数据库按钮沿用原来的偏好设置键（`shell`、`changes`、`review`、`database`）。

## 七、命令行

都在 `duolo-cli`，帮助和输出走 `t()`：

| 命令 | 做什么 |
|---|---|
| `duolo plugin ls` | 列出插件：哪来的（内置、用户、开发）、启用没有、版本、问题 |
| `duolo plugin enable <id>` / `disable <id>` | 启用、停用。要能力的插件在命令行里启用时列出能力，要输入 `y` 确认 |
| `duolo plugin new <名字> [--template data\|program]` | 从 `sdk/templates/` 生成一个插件文件夹 |
| `duolo plugin dev <目录>` | 登记为开发模式：文件变了自动重载（程序重启、主题重算），日志直接打在这个终端里 |
| `duolo plugin dev <目录> --remove` / `--remove-id <id>` | 取消登记；文件夹已经移走、删掉时按 `duolo plugin ls` 显示的 id 取消。没有登记过的会报错 |
| `duolo plugin check <目录>` | 校验清单、能力和等级、语言包、对比度、资源文件大小；有 `fixtures/` 的话用假的事件和钩子跑一遍 |
| `duolo plugin logs <id> [-f]` | 看日志 |
| `duolo theme import <文件>` | VS Code 主题转成主题插件 |
| `duolo --safe` | 安全模式启动 |

## 八、桌面界面

- **设置 → 外观**（新）：主题列表（缩略图是用这个主题的颜色画的一个小界面）、跟随系统时浅色和深色各用哪个、壁纸的模糊和透明度、
  提示音音量、"恢复默认外观"。
- **设置 → 插件**（新）：每个插件一行，图标、名字、来源、开关。点开看能力、日志的最后几行、CPU 和内存、崩溃次数、"在文件夹中显示"。
  开发模式的插件标"开发中"。
- **授权确认框**：列出能力，照实写"这个插件会在你的电脑上运行一个程序。下面这些只管它通过 Duolo 能做什么。"
- ⌘K 里列出插件的命令，前面是插件名。
- 新的类型加到 `view.rs` 和 `lib/api.ts`，保持一致；后端命令加到 `commands.rs`，只做参数转换。

## 九、TypeScript SDK

`sdk/typescript/`，npm 包名 `@duolo/plugin`。类型从 `duolo-plugin-api` 生成（`schemars` 出 JSON Schema，再转成 `.d.ts`），
构建时检查生成的和提交的一致，接口改了 SDK 一定跟着改。

```ts
import { definePlugin } from "@duolo/plugin";

export default definePlugin({
  async activate(duolo) {
    duolo.events.on("status", async (e) => {
      if (e.status !== "idle") return;
      const task = (await duolo.overview()).tasks?.find((t) => t.id === e.task);
      const webhook = await duolo.storage.get("webhook");
      if (!task || typeof webhook !== "string") return;
      await fetch(webhook, { method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ msg_type: "text", content: { text: task.title } }) });
    });
    duolo.commands.register("send-test", async () => { /* … */ });
    duolo.hooks.on("task.create.before", (p) => ({ ...p, prompt: p.prompt + "\n\n请遵守 CONTRIBUTING.md" }));
  },
});
```

P0 只做 TypeScript。协议文档写清楚，别的语言照着就能写；示例仓库里放一个 30 行的 Python 版本证明这一点。
发布到 npm 是对外的动作，等你确认后再发。

## 十、测试

- `duolo-plugin-api`：每种协议消息、清单的样例放在 `crates/duolo-plugin-api/fixtures/`，测试序列化前后一样（和 `mobile/contract` 一样的做法）。
- `duolo-plugin-host`：用一个假的 `Desk` 和几个测试用的小插件（脚本）测：启动和激活、能力被拒绝、事件队列满了丢旧的、
  钩子超时跳过、崩溃重启和停用、清单指纹变了要重新授权、安全模式。
- 主题：推导和对比度检查的单元测试；两个内置主题过 `check`；`pnpm build` 里的颜色字面量检查。
- 工具栏：`when` 的样例放在 `crates/duolo-plugin-api/fixtures/when.json`，Rust 和 TypeScript 两边都跑；改成登记以后，每个现有按钮在原来的条件下照样出现。
- 边界：`only_plugins_know_product_names` 加一条：`duolo-engine`、`duolo-plugin-host` 不出现任何内置插件的 id。
- 真的跑一遍：`duolo-engine/examples/headless.rs` 那样起一个无界面的引擎，装上飞书示例插件，建一个任务看它收到事件。

## 十一、顺序

| 步 | 内容 | 依赖 |
|---|---|---|
| 1 | `duolo-plugin-api`：清单、能力、协议、颜色变量表的类型和校验；`duolo plugin ls/check` | 无 |
| 2 | 清理写死的颜色、颜色字面量检查、终端配色走变量 | 无，可以和 1 同时做 |
| 3 | 宿主的发现、校验、状态文件；主题的推导和生效；两个内置主题；设置 → 外观；预览 | 1、2 |
| 4 | 宿主的进程、协议、能力检查、事件分发、命令、存储、通知、日志、崩溃处理、安全模式；设置 → 插件、授权确认框 | 1 |
| 5 | 两个改写钩子、定时；TypeScript SDK、模板、`plugin new/dev`；飞书示例 | 4 |
| 6 | 壁纸、提示音、`duolo-plugin://`、VS Code 导入；手机端换主题 | 3 |
| 7 | 工具栏改成登记的（行为不变）、`when`、右键隐藏和排序；插件的 `task_actions`、`task_menu`、`taskActions/setState` | 1；插件按钮要 4 |

每一步都单独能合并、单独能发版。步骤 2 和步骤 7 的前半（改成登记的）对用户没有可见变化，可以先合。

### 第 4 步实际做成的样子

和上面写的不一样、或者上面没写到的：

- **进程**：第 4 步只做了"每个插件一个进程"这一条路，消息里的 `plugin` 字段已经认得（名字不对就不理）。第三方 JS 插件共用的运行器
  （`sdk/runner/`）和按需下载 Node 放在第 5 步，和 SDK 一起做。
- **激活**：只听事件的插件要在 `activation` 里写 `event:<类型>`，宿主才知道什么时候该启动它；启动以后它在 `initialize` 的回答里
  再要的事件类型也会送过去。只写命令的插件，用户运行命令时才启动。
- **命令行和桌面应用之间**：`duolo plugin enable/disable/dev` 只改 `~/.duolo/plugins.json`。运行中的宿主每一拍看一眼这个文件和
  `~/.duolo/plugins/` 的修改时间，变了就重读，所以在终端里打开插件，开着的 Duolo 马上能用。
- **开发模式**：`duolo plugin dev <目录>` 登记目录并跟随日志。清单、源码和翻译文件改动后会重新加载，详见下方第 5 步。开发模式的插件可使用声明的能力（包括 `agent:send`）。
- **安全模式**：`duolo --safe` 或环境变量 `DUOLO_SAFE_MODE=1`。只在 Duolo 还没在运行时有效；"启动时按住 ⇧"还没做。
- **设置 → 插件**列出内置和已安装的插件。每个内置插件都有独立开关，包括主题、额度提供方、任务工具和 Agent 适配器。用户可以在「设置 → 外观」选择已启用的主题。Duolo 自己不带小组件（原来内置的系统监视、音乐和 2048 已删掉），侧栏的小组件入口只在装了带小组件的插件时出现。
- **资源统计**（每个插件的 CPU、内存）还没做。
- **调用超时**：`command/run` 30 秒，`initialize` 10 秒；超时算一次崩溃，程序会被结束再按退避时间重启。
- **扩展点**：第 5 步的钩子和定时都走 `Host::call`，和 `run_command` 一样会先启动插件、超时算崩溃。

### 第 5 步的实现和验证

- 第三方的 `node <入口文件>` 插件共用一个 Node 进程，每个插件一个 worker。开发插件、带额外 Node 参数的程序和其他语言的程序单独启动。整个运行器意外退出时，当时加载的插件在本次宿主会话内改用独立进程。开发目录里增删或修改源码、清单、翻译文件会触发重载。程序在下次激活时加载新代码，界面重新读取主题。
- 设置 → 插件在授权前列出需要下载的 Node 版本和大小，下载中显示进度，失败可以重试。系统 Node 20 或更新版本可以直接运行；下载的版本按平台校验 SHA-256，再发布到运行时目录。
- 创建任务、桌面聊天、手机发消息和桌面显式提交文本会在引擎锁外调用钩子；在终端直接敲键和未发送的粘贴保持原有行为。会话记录收到改写后消息的回显时，消息正文保留用户原文，附带 `transform.sent` 和按顺序排列的 `transform.plugins`。定时使用桌面本地时区。
- `duolo plugin new <发布者.名字> --template program|data` 生成可直接校验的目录。程序模板自带离线 SDK。TypeScript 声明来自 Rust 的 JSON Schema，桌面构建检查是否同步。开发和运行示例见 [SDK 使用说明](../sdk/README.md)。npm 包尚未发布。
- 无界面集成测试启动真实引擎、录制协议的测试 Agent 和共享 Node 运行器，验证两个钩子、聊天记录和飞书示例接收完成事件。测试使用独立的数据目录，webhook 留空。

## 已经定下的

1. 手机跟随电脑的主题，默认开，可以在手机上关掉。
2. `agent:send`（替你给 Agent 发消息）在 P0 只给开发模式的插件，等有官方审核再放开。
3. P0 只做 TypeScript SDK，Python 只放一个示例。
4. Agent 插件仍放在 `~/.duolo/agents/`，新插件放在 `~/.duolo/plugins/`，P3 再让新插件也能带 Agent 声明。
5. 清单文件名用 `duolo-plugin.toml`。
6. 工具栏在 P0 先改成登记的、插件按钮只能运行命令；按钮打开面板、终端插件在 P1，改动面板迁成插件在 P2。
7. 平台自己的插件和 Duolo 同一个进程；第三方 JS 插件共用一个运行器进程，每个插件一个线程；Node 用用户自己的或按需下载。
