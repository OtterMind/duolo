# 插件化设计（方案，还没实现）

目标：把 Duolo 的一部分能力做成插件，让更多开发者能在 Duolo 上做东西、做出来的东西别人能装上用。
好用的插件多了，生态才起得来，IntelliJ IDEA 就是这样做起来的。

三条原则：

1. **写一个插件要容易**：一个文件夹、一份声明、几十行代码。不用 clone Duolo、不用会 Rust，一条命令就能跑起来看效果。
2. **装一个陌生插件要放心**：装之前看得到它要做什么，权限变多时重新问，出了问题能停用、能吊销。
   用户把代码库、账号、数据库交给了 Agent，不能像 IDE 那样默认插件什么都能做。
3. **Duolo 自己的功能也用这套接口做**：第一个就是数据库。自己用过，接口才够用；外面的人也能照着内置插件抄。

Agent 现在已经是插件了（[agents.md](agents.md)），它在新设计里是 `agents` 这一种贡献点，
补齐的细节见 [agent-plugin-formats.md](agent-plugin-formats.md)。

## 参考：IDEA 和 Orca

Orca 的情况来自本机装的 1.4.256（`/Applications/Orca.app` 里编译好的代码），IDEA 的来自它公开的插件开发文档。

| | IntelliJ IDEA | Orca | Duolo 打算怎么做 |
|---|---|---|---|
| 怎么扩展 | `plugin.xml` 里的扩展点，插件实现接口 | 清单的 `contributes`，16 种贡献点，另外预留了 6 种 | 清单的 `contributes`，按 Duolo 的对象（任务、Agent、审阅、手机）来分 |
| 代码在哪运行 | 和 IDE 在同一个 JVM 里 | 单独的 Node 子进程（worker），通过 `host.call` 调宿主 | 单独的子进程，用一行一条 JSON 的 JSON-RPC 和宿主通信，什么语言写都行 |
| 分几个等级 | 不分 | 4 级：`data`、`declarative`、`sandboxed-ui`、`trusted-worker`，清单写明自己是哪一级 | 3 级：数据、程序、网页界面 |
| 权限 | 没有，靠市场审核和签名 | 11 种能力（`workspace:read`、`agent:launch`、`terminal:send`…），装的时候让用户同意，升级时权限变多要重新同意 | 学 Orca，能力按 Duolo 的对象来分，还能按任务授权 |
| 界面 | Swing，想怎么画都行 | `html`（隔离的 iframe）或 `components`（插件给组件树，Orca 用自己的控件画） | 默认用组件树，**桌面和手机都能原生画出来**；网页界面只在桌面上有 |
| 拦截流程 | 监听器 | 钩子链：`agent.prompt.before`、`agent.tool.before`、`terminal.send`…，每个插件可以改内容往下传，也可以直接给出结果 | 学 Orca，钩子按任务生命周期来设 |
| 分发 | Marketplace：审核、签名、评分、可以收费 | 从 git 仓库装、官方目录、吊销名单、发布者名字保留 | 先从文件夹和 git 装，再做官方目录和吊销名单 |
| 版本兼容 | `since-build`/`until-build`，Plugin Verifier 检查用到的 API 还在不在 | `engines.orca` 写最低版本，每种能力、每个图标都标了从哪个版本起有 | `engines.duolo` 写最低版本，`duolo plugin check` 做检查 |
| 开发体验 | Gradle 插件、模板仓库、`runIde` 开一个沙箱 IDE | 有作者检查和测试工具，带语言包 | `duolo plugin new` / `dev` / `check`，提供 TypeScript SDK |
| 自己用不用 | Git、Database Tools、Kotlin 本身都是插件 | 内置的技能、主题也走这一套 | 数据库先迁过去 |

从 IDEA 学：

- **产品本身用插件做**。IDEA 的 Database Tools、Git 都是随 IDE 发布的插件，插件 API 因此一直在用、一直够用。
- **插件可以定义自己的扩展点，给别的插件来扩展**。Database Tools 定义了驱动这个扩展点，别人就能往里加数据库。
  生态因此分了层：大插件搭平台，小插件补细节。
- **兼容性要有工具查**，不能靠作者自觉。

从 Orca 学：

- **执行等级和能力授权**。只是数据的插件（主题、Agent 声明）什么代码都不运行，可以放心装；要运行程序的才需要用户同意。
- **组件树界面**。Orca 这样做是为了安全和统一风格，Duolo 还多一个理由：手机端是原生 Swift 和 Kotlin，
  组件树可以在两端各画一遍，网页面板在手机上做不到。
- **钩子链**：`continue(改过的内容)` 或 `result(结果)`，几个插件按顺序处理同一件事。
- **预留贡献点**：清单里先占好名字、规定先留空，以后加上来时只算加字段，不用改清单格式。

不学的：

- IDEA 那样插件和应用在同一个进程里：Rust 没有稳定的 ABI，插件崩了会把整个 Duolo 带下去，也没法管权限。
- Orca 那样只认 Node：Duolo 不是 Node 应用。用子进程加 JSON-RPC（和 MCP、LSP 一样），什么语言都能写；
  首选 TypeScript，提供 SDK，同时保证 Python、Go、Rust 写起来也不难。

## 插件长什么样

```
~/.duolo/plugins/acme.linear/
  duolo-plugin.toml      # 清单
  locales/en.json …      # 自带的文案，14 种语言，缺的显示英文
  icon.svg
  dist/main.js           # 程序（有的话）
  panel/index.html       # 网页界面（有的话）
```

```toml
schema = 1
id = "acme.linear"                 # 发布者.名字；duolo. 开头的留给官方
name = "Linear"
version = "0.3.0"
engines = { duolo = ">=0.9.0" }    # 用到的能力、贡献点更新时，check 会提示要不要提高
execution = "program"              # data（只有数据）、web（网页，在沙箱里）、program（运行本机程序）

[main]                             # 程序：子进程，一行一条 JSON-RPC
command = "node"
args = ["dist/main.js"]            # 每个系统可以写不同的命令：windows = { command = …, args = … }

capabilities = ["task:create", "task:read", "secrets:own", "net:api.linear.app"]

[[contributes.task_sources]]       # 贡献点，见下文
id = "issues"
title = "%taskSources.issues.title%"   # %键% 从 locales/*.json 里取
```

现在的 `agent.toml` 不用改，照样能用。它就是只有 `agents` 一种贡献点的数据插件。

### 三个等级

| 等级 | 能放什么 | 会运行代码吗 | 装的时候 |
|---|---|---|---|
| `data` | 主题、终端主题、图标、字体、声音、壁纸、Agent 声明、提示词模板、技能、MCP 服务定义、语言包 | 不会（MCP 服务和 Agent 的命令要等用户授权给任务后才启动） | 直接装，装之前能预览 |
| `web` | 上面这些，加上网页做的浮层和面板：音乐播放器、小游戏、看板 | 只在隔离的网页里运行，**联网按声明的域名限制，管得住** | 列出要的能力和域名，用户同意后才装 |
| `program` | 上面这些，加上命令、钩子、事件、任务来源、通知，以及要读本机信息的浮层（服务器、CPU） | 会运行插件自带的程序 | 同上，同意框写明"这是本机程序" |

等级按风险从低到高排：网页插件跑在沙箱里，Duolo 能管住它；程序插件是本机进程，只能管住它调 Duolo 的那部分。
所以只要做界面的插件，优先用 `web`。清单写明自己是哪一级，贡献点超出这一级的，校验时报错。

**要说清楚的一点**：程序是用户电脑上的普通进程。能力只管它**通过 Duolo** 能做什么，比如读任务、给 Agent 发消息、拿到密码，
它自己读写文件、上网，Duolo 管不了。同意框要照实这么写。以后可以再加系统沙箱（macOS 的 `sandbox-exec`、
Linux 的 Landlock），但不能把还没有的保护写进文案。

## 贡献点

按 Duolo 自己的对象来分。打 ★ 的是第一批要做的；没做的先在清单格式里预留。

**Agent**

- ★ `agents`：编程 Agent，已经有了。
- ★ `mcp_servers`：交给 Duolo 启动的 Agent 用的 MCP 服务。按任务授权，Duolo 负责把它接到各家 Agent 上
  （各家的写法在 Agent 插件里，见下文数据库一节）。
- `skills`：技能文件，Duolo 装给它启动的 Agent。
- `prompts`：提示词模板和斜杠命令，例如"写测试""按规范提交"，新建任务时可以选。

**任务**

- ★ `task_sources`：从别处拉需求，变成任务。GitHub Issues、Linear、Jira、飞书项目、Sentry 报错都可以接。
- ★ `hooks`：拦在流程中间，可以改内容，也可以直接拦下来：
  `task.create.before`、`agent.launch.before`、`agent.prompt.before`、`agent.tool.before`（自动批准或拒绝某些操作）、
  `review.before`、`merge.before`。
- ★ `events`：只通知、不拦：任务状态变了、Agent 状态变了、审阅完了、合并了、PR 开了。
- `reviewers`：审阅时多一道检查，比如跑测试、lint、安全扫描，结果当作审阅意见交回给写代码的 Agent。
- `bot_tools`：给 Duolo Bot 用的工具，Bot 拆需求、派活时可以调用。

**界面**

- ★ `commands`：⌘K 和命令行里都能运行的命令（`duolo <插件> <命令>`）。
- ★ `panels`：任务旁边的面板，用组件树或网页做。
- `task_badges`：任务列表和标题栏上的小标记，比如 CI 状态、预览链接。
- `settings`：插件自己的设置项，在 Duolo 的设置页里统一显示。
- ★ `widgets`：浮在 Duolo 上面的浮层，里面放什么都行，详见下面「个性化」一节。
- `keybindings`：快捷键方案。

**外观**（详见「个性化」一节）

- ★ `themes`：整个 Duolo 的配色，桌面、终端、手机一起换。
- `terminal_themes`、`icon_themes`、`fonts`、`sounds`、`wallpapers`、`styles`（自定义 CSS）。

**手机**

- `mobile_cards`：任务页上的卡片，只能用组件树。两端按 `mobile/contract/` 的规则各画一遍。

**连接**

- ★ `notifiers`：任务完成、等你确认时发到飞书、钉钉、企业微信、Slack、Telegram。
- `connections`：账号登录由宿主做（OAuth 跳浏览器），插件只拿到令牌，自己不接触密码。

### 插件自己定义扩展点

学 IDEA：插件的清单里可以写 `[[extension_points]]`，别的插件声明 `depends = ["duolo.database"]` 以后，
就能往这个扩展点里加东西。例如数据库插件开一个 `drivers` 扩展点，别人就能加 ClickHouse、DuckDB、Redis。
宿主只负责按依赖顺序加载、把扩展转交给定义它的插件，不关心里面是什么。

## 个性化：外观和浮层

目标：用户想把 Duolo 改成什么样都能做到。换一套配色、挂一张壁纸、角落里放一个音乐播放器、
等 Agent 干活的时候玩一局小游戏、屏幕边上挂着服务器的 CPU 曲线，这些都应该写个插件就能实现，不用改 Duolo。

### 能改的地方

| 地方 | 贡献点 | 等级 | 举例 |
|---|---|---|---|
| 整体配色 | `themes` | data | 浅色、深色、赛博朋克、护眼、高对比、公司品牌色 |
| 终端配色 | `terminal_themes` | data | Dracula、Solarized；直接导入 iTerm2、Windows Terminal 的配色文件 |
| 壁纸 | `wallpapers`（也能写在主题里） | data | 图片或短视频垫在侧边栏和终端后面，可以调模糊和透明度 |
| 图标 | `icon_themes` | data | 状态图标（运行中、等你确认、完成）、Agent 图标换一套 |
| 字体 | `fonts` | data | 界面字体、终端等宽字体，可以带字体文件 |
| 声音 | `sounds` | data | Agent 做完、等你确认、审阅有问题时放的提示音 |
| 细节样式 | `styles` | data | 自定义 CSS：圆角、间距、隐藏不想看的按钮 |
| 浮层 | `widgets` | web / program | 音乐、游戏、服务器监控、待办、宠物、番茄钟 |
| 固定位置的小部件 | `widgets` 的 `dock` | web / program | 状态栏里的小字、侧边栏底部的卡片、任务标题栏的标记 |
| 动态换外观 | 能力 `appearance:write` | web / program | 天黑自动换深色、CI 挂了界面边框变红、专注模式 |

### 主题

**先整理出一套公开的颜色变量**。现在 `styles.css` 的 `:root` 里已经有 `--bg`、`--side`、`--text`、`--need`、`--danger` 这些，
界面里有 531 处在用。但还有 166 处颜色是直接写死的，终端配色也单独写死在 `lib/terminals.ts` 的 `THEME` 里，而且只有深色。
所以第一步是把这些全部换成变量，整理成一张公开的变量表，写进文档。表里的变量只加不改，这就是主题的接口。

```toml
[[contributes.themes]]
id = "sakura"
label = "%themes.sakura%"
base = "light"                       # light / dark：没写的颜色照着它推导，系统控件也跟着它

[contributes.themes.colors]          # 只有 bg、text、accent 必填，其余从这三个推导
bg = "#fff5f7"
text = "#3b2a2f"
accent = "#e45c8a"                   # 选中、焦点、链接
side = "#ffe9ef"                     # 侧边栏，不写就由 bg 推导
need = "#d97706"                     # "等你确认"，不写用默认的；对比度不够时会被换回默认值

[contributes.themes.terminal]        # 不写就由上面的颜色推导
background = "#fff5f7"
foreground = "#3b2a2f"

[contributes.themes.wallpaper]
image = "assets/sakura.webp"         # 也可以是 video（短视频，循环播放、静音）
blur = 12
opacity = 0.35
```

规则，部分学 Orca：

- **只有三个颜色必填**，其余由宿主推导。这样写一个主题只要一分钟，以后新加的变量旧主题也能自动适配。
- **对比度检查**：表示状态的颜色（等你确认、出错、删掉的行）在背景上看不清时，自动换回默认值。主题能改得好看，但不能让人看不到"等你确认"。
- **直接导入 VS Code 主题**：`duolo theme import <VS Code 主题.json>` 把它的 `colors` 换算成 Duolo 的变量，生成一个主题插件。
  现成的 VS Code 主题有上万个，这样一上来就有很多可选。
- **手机端也跟着换**：主题随数据一起发给手机，iOS 和 Android 按同一张变量表映射到原生的颜色（规则写进 `mobile/contract/`）。壁纸只在桌面上有。
- **装之前能预览**：在插件页上点一下就先套用 30 秒，不喜欢自动换回去。
- **跟随系统**：一个主题插件可以同时带浅色和深色两套，跟着系统切换。

**自定义 CSS（`styles`）** 是给想改细节的人用的，Obsidian 的 CSS 片段就是靠这个做起来的。
宿主给界面的主要部分加上固定的 `data-part` 名字（`sidebar`、`task-row`、`terminal`、`composer`…），
写进公开文档，承诺不随便改，CSS 照着它们写。没写进文档的类名可能随版本变化，设置页里写明"升级后可能失效"。

### 浮层

浮层是浮在 Duolo 界面上的小窗口，内容由插件决定。

```toml
[[contributes.widgets]]
id = "player"
label = "%widgets.player%"
entry = "widget/index.html"          # 网页；也可以写 components = true，用组件树（这样手机上也能显示）
size = { width = 320, height = 120, min_width = 200, resizable = true }
placement = "float"                  # float（自由拖动）、dock:statusbar、dock:sidebar、dock:task-header
default_corner = "bottom-right"
network = ["api.music.example.com", "*.cdn.example.com"]   # 网页能连哪些地方，用 CSP 强制执行
media = ["audio"]                    # 要放声音
```

用户能做的：

- **拖动、改大小、贴边**，放在哪里记下来，可以按项目分别记（这个项目显示服务器监控，那个项目不显示）。
- **透明度和"鼠标穿透"**：浮层可以半透明盖在终端上，打开穿透以后点击会落到下面的终端上，适合放只看不点的东西。
- **收起成一个小圆点**，用快捷键显示或隐藏全部浮层（默认 `⌘⇧W`，Windows 和 Linux 上自动换算）。
- **固定位置**：`dock:statusbar` 放在状态栏（例如"CPU 23%"），`dock:sidebar` 放在侧边栏底部，`dock:task-header` 放在任务标题栏。

浮层能用的宿主能力（都要在清单里声明）：

- `agent:read`、`task:read`：知道 Agent 在干什么。好玩的东西大多靠这个，比如 Agent 等你确认时，游戏自动暂停并提醒你；
  Agent 做完了，宠物跳一下。
- `media`：放声音、视频。音乐插件全局一个音量，Duolo 的提示音响起时音乐自动调低。
- `storage:own`：存进度、歌单、最高分。
- `notify`：发系统通知。
- 要读本机信息的（CPU、内存、本机跑着的服务），用 `program` 级：程序读数据，网页显示，两者通过宿主转发消息。
  只看远程服务器的，网页直接连服务器的接口就行，用 `web` 级就够，权限更小。

**几个例子写起来是什么样**：

| 插件 | 等级 | 由什么组成 |
|---|---|---|
| 音乐播放器 | web | 一个网页浮层，`media = ["audio"]`，`network` 写音乐网站的域名，听 `agent.status` 在等你确认时调低音量 |
| 2048、俄罗斯方块 | web | 一个网页浮层，用 canvas 画，最高分存在 `storage`，Agent 等你确认时自动暂停 |
| 服务器监控 | web 或 program | 看远程服务器：网页直接请求 Prometheus、Grafana 的接口；看本机：程序读 CPU、内存，状态栏里放一个数字 |
| 桌面宠物 | web | 一个透明、开着鼠标穿透的浮层，按 Agent 状态换动作：干活时跑步、等你时挥手、出错时哭 |
| 番茄钟 | web | 状态栏里放倒计时，休息时间到了用 `appearance:write` 把界面调暗 |
| 今日看板 | program | 侧边栏卡片：今天开了几个任务、合并了几个、花了多少 token，用组件树画，手机上也能看 |

### 安全

浮层能盖在界面上，就可能被用来骗人点击，所以有几条规则，宿主强制执行：

- **Duolo 自己的确认框、授权框、对话框永远在浮层上面**。浮层不能盖住"批准"按钮，也不能把自己画成 Duolo 的确认框。
  这几个界面放在插件 CSS 管不到的地方（Shadow DOM），自定义 CSS 改不了它们。
- 鼠标移到浮层上时，角上显示是哪个插件的。浮层不能全屏、不能完全透明还接收点击。
- 每个插件的网页用单独的来源（`duolo-plugin://<id>/`），本地存储互相隔开，看不到 Duolo 自己的页面。
  联网按 `network` 声明的域名用 CSP 限制，这一项是真的管得住的。
- 声音要用户点过一次才能开始放，有全局静音。
- 浮层隐藏或者窗口在后台时降低刷新频率，游戏自己暂停。占用 CPU 太高的，在插件页上标出来，让用户可以停用。

### 分享一整套配置

个性化做得好的人会想把自己的配置分享出去。可以把"一组插件 + 它们的设置 + 浮层的位置"导出成一个配置包，
别人一键套用（`duolo profile export` / `import`），也可以发到官方目录里。像终端圈子分享 dotfiles 那样，
大家会互相抄配置，这件事本身就能带来新用户。

## 宿主 API 和能力

程序通过 `host.call(方法, 参数)` 调宿主。每个方法属于一种能力，没有被授予的调了会报错。

| 能力 | 能做什么 | 宿主怎么实现 |
|---|---|---|
| `project:read` | 项目列表、名字、仓库路径 | 读状态 |
| `task:read` | 任务、状态、分支、改动摘要 | 读状态 |
| `task:create` / `task:write` | 新建任务、改标题和分组 | `Engine::update`，和界面走同一条路 |
| `agent:read` | Agent 状态、对话记录（手机端看的那份） | 读状态 |
| `agent:send` | 替用户给 Agent 发消息 | `Engine::submit`，不直接往终端粘贴、按回车 |
| `terminal:read` | 读终端画面 | 只读 |
| `git:read` | 改动、提交记录 | `duolo-git`，不在引擎的锁里做 |
| `notify` | 系统通知 | 宿主 |
| `storage:own` / `secrets:own` / `settings:own` | 插件自己的数据、密码（存进系统凭据库）、设置 | 宿主，按插件隔开 |
| `appearance:write` | 运行中换主题、调亮度、改强调色 | 宿主，用户手动选过的主题优先 |
| `media` | 放声音、视频 | 网页的 iframe 权限，加上全局音量和静音 |
| `net:<域名>` | 声明会连哪些网站 | 网页插件用 CSP 强制执行；程序插件只能告诉用户，管不了（见上文） |

用户在 Duolo 里点到的地方都要能看到、能改：设置 → 插件 → 某个插件，列出它要的能力、正在用的任务授权、日志。
需要按任务授权的（MCP 服务、数据库连接）沿用数据库现在的做法：「项目里的任务默认」加上任务单独设置，默认不能用。

运行规则，都来自 AGENTS.md：

- 宿主调插件时不拿着引擎的锁。钩子有超时，`*.before` 默认一秒，超时了就当作插件没意见，接着往下走。
  例外是插件明确声明了"失败时拦下"的审批类钩子，这种超时就拦下。
- 插件程序用 `duolo_core::process` 启动、`ProcessTree` 结束；第一次用到时才启动，不用了就关掉。
- 插件显示给用户的文字一律用 `%键%` 加 `locales/*.json`，14 种语言。缺了的显示英文，`check` 会提示补齐。
- 插件的数据存在 `~/.duolo/plugins-data/<id>/`。宿主保存的字段只增不改。

## 怎么装、怎么分发

1. **本地文件夹**：`duolo plugin link <目录>` 用于开发，复制到 `~/.duolo/plugins/` 是装上。和 Agent 插件一样，**不从项目目录读**。
2. **git 仓库**：`duolo plugin add <git 地址>[#标签]`，记在锁文件里，精确到某一次提交。先给用户看要的能力，同意了才装。
   升级时能力变多要重新同意，没变多的可以自动升级。
3. **官方目录**：一个公开的仓库，加一个插件就是提一个 PR，人工看一遍。桌面上有个插件页，可以搜、装、看评分。
   另外维护一份吊销名单，有问题的插件所有客户端都停用；`duolo.` 前缀只给官方用。签名和收费以后再考虑。

## 让人愿意来写

门槛决定有多少人来。IDEA 的插件多，很大一部分是因为模板和沙箱 IDE 让第一个插件半小时就能跑起来。

- `duolo plugin new` 生成一个模板：TypeScript 加 `@duolo/plugin` SDK（带类型），可以选只有数据、带程序、带面板。
- `duolo plugin dev` 用开发模式加载：改了自动重载，日志直接看得到，可以用一份假的项目和任务试。
- `duolo plugin check` 检查清单、能力和贡献点是否超出等级、14 种语言是否补齐、`engines.duolo` 是否够新，
  再用 fixtures 把钩子和任务来源跑一遍。作用相当于 IDEA 的 Plugin Verifier。
- 一个示例仓库，每种贡献点一个能跑的例子。文档从清单的 schema 生成，不靠手写，免得和代码对不上。
- 内置插件（数据库、各家 Agent）放在仓库的 `plugins/` 目录，就是最好的参考。

## 大家能在 Duolo 上做什么

举一些例子，也可以拿来检验贡献点够不够用：

- **需求进来**：Linear、Jira、GitHub Issues、飞书项目接进来，一个需求开一个任务；Sentry 新报错自动开任务去修，修完回帖。
- **做完通知**：在飞书、钉钉、企业微信、Slack 里通知"任务 #12 等你确认"，直接在群里点批准。
- **把关**：审阅时自动跑测试、类型检查、安全扫描（semgrep、gitleaks）；合并前检查 PR 描述、提交规范。
- **控制花费**：统计每个任务用了多少 token、花了多少钱，超了预算就暂停；给 Agent 定"不许碰 migrations 目录"这类规则（用 `agent.tool.before`）。
- **看结果**：每个任务一个预览环境（Vercel、Netlify、Docker），面板里直接看页面；前端改动自动截图，在手机上看。
- **数据和基础设施**：数据库、Redis、Kafka、Kubernetes、云日志，让 Agent 在授权范围内能查。
- **团队用法**：公司内部的提示词模板、规范、技能，打包成一个插件发给全组；各组自己的 Agent 声明，比如接内部大模型。
- **把 Duolo 变成自己的**：整套配色和壁纸、VS Code 主题一键导入、终端配色、提示音包、图标包、自定义 CSS。
- **等 Agent 的时候**：音乐播放器、小游戏（Agent 等你确认时自动暂停）、桌面宠物跟着 Agent 的状态换动作、番茄钟、
  看看今天的新闻或股票。
- **好玩的**：每天一份"昨天 Agent 帮你做了什么"日报、Agent 完成时放提示音、让两个 Agent 对同一个需求各做一版然后比一比、
  按完成的任务数给 Agent 升级的成就系统。

## 数据库能不能抽成插件

**能，而且应该做第一个内置插件**，但不能原样搬过去。现在的数据库功能分散在好几层，其中一部分其实是通用能力，只是目前只有数据库在用：

| 现在在哪 | 是什么 | 拆开以后 |
|---|---|---|
| `duolo-db`（驱动：SQLite、PostgreSQL、MySQL/MariaDB） | 执行 SQL、查表结构、结果上限 | **进插件**，作为插件的程序（Rust 写的可执行文件，随 Duolo 一起发布） |
| `duolo-core/src/database.rs`（`Target`、`DRIVERS`） | 连接的格式、驱动目录 | **进插件**；驱动改成插件自己的扩展点，别人能加 |
| `app/src/components/DatabaseDialog.tsx`（961 行） | 连接设置、SQL 编辑器、结果表 | **进插件**，做成网页面板（`web` 级）。太复杂，组件树画不了 |
| `duolo-cli/src/database.rs`（`duolo db`、`db mcp`） | 命令行和 MCP 工具 | **进插件**：命令用 `commands`，MCP 用 `mcp_servers` |
| agent.toml 里的 `database_args` | 把 `duolo_db` 这个 MCP 服务接到 Claude、Codex 上 | **留在宿主，改成通用的**：Agent 插件声明"怎么交给它一组 MCP 服务"（`mcp_args`），任何插件的 MCP 服务都能这样接上去，不再写死数据库 |
| `duolo-engine/src/database.rs`（每个写代码的进程一个令牌，`DUOLO_DB_SESSION`） | 认出是哪个任务在调 | **留在宿主，改成通用的**：每个任务、每个插件一个令牌，插件拿令牌问宿主"这是哪个任务、有什么授权" |
| 连接的 `default_access`、任务的 `databases`（`state.json`） | 按任务授权 | **留在宿主，改成通用的**："插件的资源按任务授权"，数据库连接是其中一种资源。旧字段照样读，读到以后迁过去 |
| 密码放系统凭据库 | 保存密码 | 宿主的 `secrets:own` |

这样拆完，宿主会多出四种通用能力：MCP 服务接到 Agent 上、按任务授权、任务令牌、密码保存。
这四样正是 Redis、Kafka、Kubernetes、云日志这类插件都要的。数据库插件把它们都用了一遍，接口才算定下来；
之后别人写一个"Redis 插件"，只要写驱动和面板。

步骤：

1. 宿主里先做出通用的四样能力，数据库照旧用，只是换成通过它们调用。这一步用户感觉不到任何变化。
2. 把 `duolo-db`、`duolo db`、MCP 工具挪成插件的程序，放在 `plugins/database/`，随应用发布。默认装上，可以停用。
3. SQL 编辑器改成网页面板。在这之前它算内置插件的特例，可以直接用桌面应用的代码。
   IDEA 的内置插件也能用内部 API，这样迁移可以分几步走，不用一次做完。
4. 开放 `drivers` 扩展点，先拿 DuckDB 或 ClickHouse 验证一遍：别人不改 Duolo 也能加一种数据库。

## 分几步做

| 阶段 | 内容 | 做完的标志 |
|---|---|---|
| P0 地基 | 清单格式和校验、加载和停用、程序运行时（JSON-RPC）、宿主 API 第一版、能力授权和同意框、`commands` / `events` / `hooks`（少量）、插件自带语言包；TypeScript SDK；`duolo plugin new/dev/check` | 外面的人半小时内写出一个"任务完成发飞书"的插件 |
| P0 外观 | 写死的颜色全部换成变量、公开变量表、`data-part` 名字；`themes`（推导、对比度检查、预览、浅色）、`terminal_themes`、`wallpapers`、`sounds`；VS Code 主题导入；手机端套用主题 | 不改 Duolo 代码就能做出一套浅色主题，桌面、终端、手机一起换 |
| P0 浮层 | `widgets`：网页浮层（单独来源、CSP、拖动、贴边、穿透、收起）、状态栏和侧边栏的固定位置、`media`、`agent:read` 事件；确认框永远在上层 | 音乐播放器、2048、服务器监控三个示例插件能跑，游戏在 Agent 等你时会暂停 |
| P1 数据库 | MCP 服务接到 Agent 上、按任务授权、任务令牌、`secrets`；数据库迁成内置插件 | 去掉数据库插件后 Duolo 照常运行，装回来功能不变 |
| P2 生态 | `task_sources`、`notifiers`、`panels`（组件树，桌面和手机）、从 git 安装和升级时重新同意；Agent 插件补齐会话记录、钩子、信任的写法 | 有 5 个以上外部插件，官方写一半 |
| P3 市场 | 官方目录和插件页（主题、浮层单独一栏，带截图和预览）、吊销名单、网页面板、`reviewers`、`bot_tools`、插件自己定义扩展点（数据库驱动）、`styles`、`icon_themes`、配置包分享 | 有人给别人的插件写扩展；有人分享自己的整套配置 |

每一步都把数据库、Agent 这些内置插件迁过去用一遍，再公开对应的接口。接口一旦公开就只加不改，
没想清楚的先在清单里预留。

## 风险

- **权限只能管到 Duolo 这一层**：程序是本机进程。官方目录要人工看一遍，同意框照实写，以后再加系统沙箱。
- **接口定得太早**：没有内置插件用过的接口不公开；公开后按 `engines.duolo` 和每项能力的起始版本管兼容。
- **钩子拖慢流程**：有超时，不在锁里调，失败了不卡住任务（审批类钩子除外）。
- **手机端两份实现**：组件只做一小套固定的（文字、列表、按钮、表格、状态标记），在 `mobile/contract/` 里定规则，两端一起测。
- **14 种语言**：插件作者很难都补齐。缺的显示英文，`check` 提示，官方目录里显示支持哪些语言。
- **主题改坏了界面**：状态色有对比度检查兜底；设置里永远有"恢复默认外观"，启动时按住 ⇧ 不加载任何主题和 CSS。
- **自定义 CSS 随升级失效**：只承诺 `data-part` 和变量表，别的写明不保证；`check` 提示用了没公开的类名。
- **浮层抢资源、骗点击**：后台降频、占用高的标出来；确认框永远在上层，插件 CSS 改不了它（见「个性化」的安全一节）。
