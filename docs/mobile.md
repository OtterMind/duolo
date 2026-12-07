# 手机端

iOS（Swift / SwiftUI）和 Android（Kotlin / Compose）各用原生语言写，**行为由同一份契约约束**，文案和桌面端共用 `locales/*.json`。

```
mobile/
  contract/          三端共用的样例：wire.json（消息格式）、crypto.json（加密）、behavior.json（列表、时间线、配对链接、语言匹配、Agent 的话怎么分块显示）、
                     localhost.json（打开电脑本机的网页）
  ios/DuoloKit/      核心（Swift 包，不依赖界面和第三方库）
  ios/Duolo/         界面（SwiftUI，iOS 17+）；工程由 XcodeGen 从 project.yml 生成
  ios/DuoloPush/     通知扩展：解开加密的推送再显示
  android/core/      核心（纯 Kotlin，不依赖 Android）
  android/app/       界面（Compose，Android 8+）
  fonts/  scripts/   共用字体；生成图标、应用图标、iOS 授权说明的脚本
server/dev/mobile-sandbox.ts   联调沙箱：真的服务端 + 模拟电脑
```

## 现状

- 两个手机端都能配对、收发、回答、新建、审阅、断开，用沙箱端到端测过；还能打开电脑本机的网页（见下面「打开电脑上的网页」）。
- 桌面应用已经接上服务端（`crates/duolo-link`）：设置 → 手机里显示配对二维码，按下面的约定收发。和真的服务器走一遍的测试在
  `crates/duolo-link/tests/server.rs`（要本机起一台服务器）。
- 推送通知：任务在等你、做完了时提醒没开着应用的手机，内容端到端加密（见下面「推送通知」）。要在服务端配好
  APNs / FCM 的凭据、Android 构建时有 Firebase 的配置才会发；没配置时安静地不发，别的照常。
- 语音按钮点一下开始一直听，用面板上的按钮取消、先改或发送，手松开不会发出去；也可以按住说话：按稳 0.3 秒后开启麦克风并振动，松开发送、上滑先改、左滑取消，按稳前滑走不会启动录音。连接识别服务期间先缓存声音；网络慢或断了一下时，还在听就一直重连（每次最多等 10 秒），说完后还连不上才报错。
- 转交：任务菜单里"转交…"，把任务交给另一个 Agent 接着写（在这个任务里接手，或者分出一个新任务），或者请它审阅，
  和电脑端的转交对话框一样（`Handoff` 命令，规则在 `mobile/contract/behavior.json` 的 `handoff`）。
- AI 账号：设置里"AI 账号"，看这台电脑上各 Agent 的账号和额度、换现在用的账号（可以撤销）、开关用完自动切换；
  添加、删除账号还在电脑上做。任务用的账号额度到 80% 时，任务页标题旁边显示一个小圆环，点开看账号。只看这台电脑本机的，
  不含 WSL 主机。见 docs/design/mobile-notify-accounts-review.md 第 2 节。
- 改动：任务菜单第一项"改动"，看任务改了哪些文件，点一个看它的 diff（新旧行号、加的绿底、删的红底，长行折行），和电脑上
  任务页的"改动"同一套（`duolo_engine::changes`）。每次打开都重新问电脑，不存本地；WSL 主机上的任务由电脑转去问那台主机。
  电脑太旧时变灰写原因；直接在项目文件夹里运行的任务没有分支可比，也变灰。按行留言、合并、提 PR 还在电脑上做。
  界面在 `ChangesSheet.swift`、`ChangesScreen.kt`。
- 语音的"整理成指令"需要电脑端的整理命令，手机上没有。
- 语音用配对的服务器识别（`/v1/voice`，和电脑端同一个接口），带上打开着的任务的热词和对话（`VoiceHints`，
  规则和电脑端 `duolo-voice/src/hints.rs` 一样，三端测试用同一组样例）；不用系统自带的识别。

## 分层

依赖只能自上而下，界面不碰网络和数据库：

| 层 | 职责 | iOS | Android |
|---|---|---|---|
| 界面 | 显示、手势、系统能力（相机、语音、钥匙串） | `Duolo/` | `app/` |
| 界面状态 | 从本地数据推导界面要的东西 | `AppModel` | `AppModel` |
| 同步 | 连接、收发、重试、补齐 | `SyncEngine`（actor） | `SyncEngine`（单线程调度器） |
| 本地数据 | SQLite，唯一的事实来源 | `LocalStore` | `LocalStore` |
| 推导 | 列表行、时间线、文案 | `TaskRow`、`Timeline`、`Localizer` | 同名 |
| 协议 | 消息、加密、配对链接 | `Wire/` | `Wire.kt` 等 |

数据单向流动：服务器 → `SyncEngine` → `LocalStore` → `AppModel` → 界面。界面的操作反过来只经过 `SyncEngine.submit`。

## 消息

明文格式在 `crates/duolo-core/src/wire.rs`，每条带 `v: 1`。字段只增不改；**不认识的 `type` 忽略，不认识的事件原样存下来**，新旧版本可以互通。

手机 → 电脑：

| `type` | 用途 |
|---|---|
| `sync { rev? }` | 要最新总览。前台心跳每 15 秒带上手机已保存的版本号，电脑只在版本不同时回传；刚连接或回到前台时直接要完整总览 |
| `fetch { task, after }` | 要任务第 `after` 条之后的事件 |
| `command { id, at, command }` | 执行命令（`event.rs` 的 `Command`） |
| `accounts { force? }` | 要 AI 账号和额度；`force` 要电脑重新向服务商查一次（下拉刷新） |
| `changes { task }` | 要任务改了哪些文件（相对任务分出来的地方，含没提交的改动和新文件）。电脑带 `changes` 功能才发 |
| `file_diff { task, from, to, path, oldPath? }` | 要一个文件的 diff；`from`、`to` 是 `changes` 回答里的原样交回 |

电脑 → 手机：

| `type` | 用途 |
|---|---|
| `overview { rev, projects, tasks, … }` | 列表页的全部内容，整份替换；`rev` 比手机上的旧就忽略。每个任务带着电脑算好的 `state`（见下一节）。电脑连着 WSL 主机时，那边的项目和任务也在里面：带可选的 `host`（主机名，如 `Ubuntu`），任务编号是电脑给的（主机号 × 2³² + 主机上的编号，不会和本机的撞），项目 id 是 `主机 + \u001f + id`；手机原样用这些编号发命令，电脑转给对应的主机。列表上显示 `label`（"shop · Ubuntu"） |
| `events { task, events, latest }` | 任务的事件，编号连续；`latest` 是电脑上最后一条 |
| `review { task, finishedAt, output }` | 最近一次审阅的全文，`fetch` 时一起发 |
| `result { id, result }` | 命令的结果 |
| `accounts { at, autoSwitch, agents }` | AI 账号和额度，回 `accounts` 各两次：先马上回已知的，查完再回一次；手机按 `at` 留新的。账号的 `id` 是电脑上账号目录的哈希（默认账号为空），手机用它发 `choose_account`，不知道路径。邮箱只在这里，不进推送 |
| `changes { task, changes?, error? }` | 改了哪些文件，或者读不了的错误码（如 `needsGit`、`hostNotResponding`）。放不进一条消息的文件记在 `more` 里 |
| `file_diff { task, path, to, diff?, error? }` | 一个文件的 diff。太长的从后面截掉、标 `truncated`，一行超过 1000 字节的截短；`path`、`to` 是手机问的，用来对上 |
| `notify { task, project, title, untitled, state, issues, text }` | 推送通知的内容，只放在推送里，不走转发的连接（见「推送通知」） |

电脑端要遵守的：

1. **只给在线的手机推送**。离线的手机上线后自己会要，不往离线信箱里堆（推送通知只发给不在线的，见「推送通知」）。
2. **同一个命令编号只执行一次**，再来就回同样的结果。执行过的编号至少记 8 天（信箱存 7 天）；手机时钟快时按 `at` 算，
   记到命令过期以后。还在执行时重发到的不另回，执行完回一次结果。开始执行前先把编号记成"执行中"并保存（`link.json`
   的 `running`，存不下就不执行）：电脑执行到一半退出、手机重发时，新建任务照任务上记的命令编号（`Task.origin`）
   找回已经登记的，没登记的按新的再建一次（新编号、新路径；做到一半留下的工作树不动）。别的命令（发消息、回答……）不知道有没有到 Agent 那里，回 `commandUnconfirmed`，不再做一遍。
   任务登记了、但 Agent 没启动起来的，结果里照样带上任务编号（`ok: false`、`task`），手机打开它，不再建一个。
3. **太晚的不执行**：`Command::is_expired`，回 `commandExpired`。
4. **回答要核对提示**：`Answer.prompt` 不是现在这条、或者没有这个选项，回 `promptChanged`（`Engine::answer` 已经这样做）。手机发来的 `Answer` 没带 `prompt` 一律拒绝。
   认不出要选什么时（没有 `prompt`），总览里的任务带着终端底部的画面 `screen`，手机显示它和一排按键（画面上的数字编号、↑ ↓ 回车 Esc），
   发 `press_keys { task, keys, screen }`：只认 `duolo_core::screen_key` 里的键，`screen` 和电脑上现在的不一样、或者已经不在等用户，
   回 `promptChanged`（`Engine::press_keys`）。和 `Answer` 一样不排队。
5. 一条消息加密后不超过服务器的上限（默认 256 KB）：`events` 分页，一次最多 200 条，超长的正文截断。
6. 收到解不开的消息：确认掉，不处理。

## 打开电脑上的网页

Agent 起的开发服务器（`http://localhost:3000`）在手机上也能看：任务对话里的本机地址点一下，或者在任务的菜单里输入端口，
在应用内的网页视图里打开。手机的网页视图发出的每个请求都经端到端加密的通道交给电脑，电脑请求它本机的这个端口，
把响应分段发回；服务器只转发密文。

| `type` | 方向 | 用途 |
|---|---|---|
| `http_request { id, at, port, method, path, headers, body }` | 手机 → 电脑 | 一个请求。只有端口和路径（带查询串），没有主机；`body` 是 base64，最多 96 KB；`at` 是发出的时间（Unix 毫秒） |
| `http_response { id, part, last, status?, headers?, error?, body }` | 电脑 → 手机 | 响应的一段（每段正文 96 KB），第 0 段带状态码和头，或者错误码（`error.localhost*`）；`last` 是最后一段的序号，可能乱序到达 |

- **只到本机**：电脑只连 `127.0.0.1`（没人听再试 `::1`），`Host` 写 `localhost:端口`；路径必须以 `/` 开头，不跟随重定向，
  不用系统代理。手机只认 `localhost`、`127.0.0.1`、`0.0.0.0`、`[::1]` 这几种地址，跟重定向也只跟到这几种，别的网站交给系统浏览器。
- **只有配好对的手机**：能解开消息的才到得了这里。电脑设置 → 手机里可以关掉，**默认开着**：配好对的手机本来就能让 Agent
  在这台电脑上运行命令，这个开关不多给权限。关掉时回 `localhostOff`。
- **防重放**：服务器看不懂内容，但能把截下的请求再发一遍（再提交一次表单）。电脑只处理 `at` 和自己的时间相差 10 分钟以内的
  （超出回 `localhostTimeout`），同一台手机的同一个编号 20 分钟内只处理一次（重复的不回）。旧版本的手机不带 `at`，只按编号去重。
- **有上限**：一个响应最多 8 MB，一次最多 6 个请求在跑、32 个在排队（再多回 `localhostBusy`），等本机 20 秒，手机等 30 秒。
- **不进离线信箱**：这两种消息发送时带 `transient: true`，服务器不存，对方不在线直接回 `{ type: "error", code: "offline", id }`；
  旧版服务器不认这个字段，照常存进信箱，晚到的响应手机认不出编号，直接忽略。
- **网页视图**：iOS 用 `WKURLSchemeHandler`，页面地址是 `duolo-local://localhost:端口/…`，相对链接、样式、脚本、图片都走隧道；
  页面里写死的 `http://localhost:…` 链接点了会换成隧道的地址，但写死的子资源加载不了。Android 照常加载 `http://localhost:端口/…`，
  在 `shouldInterceptRequest` 里拦下所有发往本机地址的请求；系统不给拦下的请求的正文，表单的 POST 发出去是空的。
  网页视图处理不了应用给的重定向：网页本身的重定向回一个马上跳转的小页面，子资源的由核心库跟着走（最多 5 次）。
- **不支持 WebSocket**：开发服务器的热更新连不上，改了代码点刷新。
- 代码：电脑端 `crates/duolo-link/src/localhost.rs`，手机端 `DuoloKit/Localhost/`、`SyncEngine+Localhost.swift`、`core/Localhost.kt`，
  界面 `LocalhostView.swift`、`LocalhostScreen.kt`。规则和样例在 `contract/localhost.json`，三端的测试都读它。

## 和电脑端保持一致

- **任务状态只算一次**：`duolo-core/src/wire.rs` 的 `TaskState::of` 把写代码的 Agent 的状态和审阅结论合成一个状态，
  桌面快照（`view.rs` 的 `TaskView.state`）和发给手机的总览都带着它，电脑侧边栏和两个手机端都不自己推导。
  规则的样例在 `contract/behavior.json` 的 `rows`，由 Rust 的测试核对；手机端的测试只核对分组和第二行。
- **颜色的意思相同**：琥珀色只表示等你确认；红色是要你处理的问题（审出问题、审阅失败、异常退出）；
  绿色只表示审阅通过；蓝色在写，紫色在审；灰色是没有下一步（写完了、审完了、已结束）。
- **列表的一行相同**：左边写代码的模型图标（没有底块），中间两行：第一行任务名，第二行分支和 `+N −M`
  （电脑和手机都用事件摘要里记下的统计，不现跑 git；直接在项目文件夹里运行的没有分支，写状态名），右边是状态图标。
- **状态图标相同**：纯色圆底加白色 Octicons 图标，放在行尾；底色两个主题一样（`StateFill` / `.state-badge`），
  进行中只有一个圈、一段弧线在转，等你确认是琥珀色感叹号，审出问题时圆里写问题数，未启动是灰色实心圆。
  列表上不写状态名（读屏和悬停提示里有）。电脑上有审阅时点状态图标看审阅。
- **颜色跟着电脑的主题**：电脑上选了主题时，总览带着 `theme`（浅色、深色各一份颜色表，名字就是 `Palette` 里的），
  两端用同名的颜色替换自带的；设置里"跟随电脑的主题"关掉就用自带的。规则见 [plugin-p0.md](plugin-p0.md) 五.6，
  样例在 `contract/wire.json` 第一个 `overview`；不是对象的 `theme`（`3`、`"x"`）当作没有主题，颜色的读法和这些情况在同一文件的 `theme` 里，
  两端的测试都读它。主题变了只重画用到颜色的地方，不重建界面（iOS 的 `ThemeColors`、Android 的 Compose），导航和草稿不丢。
- **文案相同**：状态名都是 `state.<code>`，"N 个任务在等你确认"都是 `sidebar.waiting`，都叫"项目"。
- **项目和排序**：项目的顺序以电脑为准：默认是你在侧边栏拖好的顺序（新加的在最前），设置里可以改成按你最近动过的排；
  电脑排好了发给手机，手机的项目下拉照这个顺序，不自己重排。任务都按状态分组（要处理 → 进行中 → 完成），组内的顺序两边不同：
  电脑侧边栏按你最近一次发消息（没发过按新建）的时间，Agent 自己的动静不让它换位置，正在看的任务也不挪；
  手机的任务列表默认看全部项目的任务，按最近有更新的排（`behavior.json` 的 `sort`），一眼看到哪个任务有新进展。
  电脑上没有任务在做、也没有在等你的项目自动收起。任务列表的标题是"全部"或正在看的项目，点了下拉选项目。
- **首页底部三格：Duolo Bot、任务、设置**（设计稿 https://claude.ai/artifact/3VpvksxVNhrmGkCxMV4jaG ；Bot 对话本身的
  设计稿 https://claude.ai/artifact/KAnd4V86ig1z9W3dyTwQet ，参考 Grok Bot）。天天用的只有和 Bot 说话、看任务，各占一格；
  电脑、定时任务、AI 账号、语言外观通知都收进设置，不再有左上的菜单。打开应用停在 Bot 对话最新一条。
  `HomeView.swift`、`HomeScreen.kt` 决定首页放什么，底栏、导航、通知跳转都在那里。
  - **底栏**：图标在上、字在下，选中的是主题绿（`greenText`），没选中是灰；Bot 的图标是 Duolo 的标志（单色的 `DuoloGlyph`）。
    只有第一格带数字：Bot 上是"N 件待你确认"（和输入框上方同一个数，琥珀色）；关掉了 Bot 时任务排第一，数字是要处理的任务数。
    设置上只在有定时任务要你看时亮一个琥珀点。键盘弹出时收起底栏。任务从底栏上面打开、盖住底栏，返回回到原来那一格；
    切换时每一格的草稿、搜索都还在。
  - **标题栏**中间是"Duolo Bot"，说过话以后右上角多一支笔：开个新对话（方案、任务、跟进和 Bot 的记忆都还在，
    见 [dispatch-bot.md](dispatch-bot.md) 的"新对话"）。之前的对话不显示，最上面"之前的对话"点了才显示（`Timeline.earlier`）。
  - **标题下一行小字说手上的任务**（`BotHomeHeader`）：有在写、在审的就是"2 个在干活"（前面一个转的小圈），没有时是"1 个要处理"
    （琥珀点），再没有是"刚做完 3 个"（灰点），一个都没有时不显示；规则在 `behavior.json` 的 `crew.summaries`。点标题打开
    "最近的任务"（`CrewSheet`）：按要处理、进行中、完成分组，每行是写代码的 Agent、任务名、第二行（和任务列表一样）、状态图标，
    点一个打开任务；最下面"全部任务"切到任务这一格（看全部项目）。放哪些、什么顺序见 `behavior.json` 的 `crew`
    （要处理和进行中的都放，完成的只留一天，顺序同 `sort`）。对话区不再放一排头像：占地方，头像大多一样，编号也看不出是什么。
  - **对话还空着时**：按时间问候（早上好、下午好、晚上好，分界在 `behavior.json` 的 `greeting`）、一句自我介绍、四行能做什么；
    输入框上方是电脑发来的快捷入口（`botHome.quick`，和电脑上 Bot 首页的快捷入口同一份，插件也能加），完整的一句点了直接发，
    要补充的先填进输入框。能做什么的其余部分、巡检、待跟进都在输入框左边的 +，首页不放。电脑上还没建好 Bot 时也是这一屏：
    第一句话让电脑建好 Bot 再发给它（`BotIntent.say`），等的时候这句话淡淡地显示在输入框上方；建不成时放回输入框，不会丢。
  - **任务**：标题是"全部"或正在看的项目，点了下拉选项目；右边是搜索和新任务。点了任务的通知在首页上面打开任务，返回回到原来那一格。
  - **设置**：电脑（点一台换过去，下面"连接另一台电脑"）；定时任务和 AI 账号（右边写有几个要你看、或者为什么看不了）；
    通用（语言、外观、跟随电脑的主题）、通知、断开这台电脑、隐私政策和开源许可。选中的值用普通文字色，不用绿色。
  - **电脑上关掉了 Duolo Bot**（总览的 `dispatchDisabled`）时没有 Bot 这一格，打开停在任务。电脑上关掉了定时任务时设置里没有这一行。
  - 设置里的"定时任务"列出每个定时任务的时间表、下一次和最近几次的结果，能暂停、恢复、立即运行；定时任务建的任务在列表上名字后面带一个时钟。
  和 Duolo Bot 的对话只有对话：要你处理的事（等批准的方案、Bot 在问你、任务在等你选、审阅等你定，Bot 派的和你自己开的任务都算，
  规则在 `contract/behavior.json` 的 `pending`，和电脑侧栏同一份）从输入框上方的"N 件待你确认"打开，这是唯一的入口；先是分组列表，点一件进它的表单（方案逐项勾选后批准、
  改一改、不要；等你选的点一个选项发送）；输入框左边的 + 是能做什么（电脑发来的 `botHome`，图标按 `botIcons` 换成手机上有的）、
  待跟进（能取消，`cancel_wake`）和需求记录（点开看那份方案的进度）。界面在 `BotSheets.swift`、`BotSheets.kt`，见 [mobile-bot.md](mobile-bot.md)。
  任务行左滑关闭（先确认），在等你选时右滑回答。
  任务改的是项目里的某个仓库时，两边都显示仓库标签（`repo`）。
- **Agent 图标**：来自插件自带的 `icon.svg`，颜色是插件的 `icon_color`（随数据发给手机）。插件有增减时运行
  `node mobile/scripts/gen-agent-icons.mjs`；没有图标的 Agent 两边都显示首字母。代码里不写死任何 Agent。

## 端到端加密

服务器只转发密文，它换掉公钥也看不到内容、冒充不了任何一边。

1. 电脑显示二维码：`duolo://pair?v=1&server=…&code=…&key=…&secret=…`
   - `code`：服务器发的一次性配对码（10 分钟）；
   - `key`：电脑的 X25519 公钥；`secret`：32 字节随机数，**只在二维码里，不经过服务器**（都是 base64url）。
2. 手机新生成一对 X25519 密钥，用 `code` 登记公钥。服务器返回的电脑公钥和二维码里的不一样就中止。
3. 两边各算：
   `key(方向) = HKDF-SHA256(ikm = X25519 共享密钥, salt = secret, info = "duolo/v1 " + 方向 + 电脑公钥 + 手机公钥, 32 字节)`，
   方向是 `phone->desktop` 或 `desktop->phone`。共享密钥全 0 时拒绝。
4. 每条消息用 ChaCha20-Poly1305，随机 12 字节 nonce，
   附加数据是 `duolo/v1\n<消息编号>\n<发送设备>\n<接收设备>`，所以服务器不能改编号或换收件人重放。
   `body = base64(0x01 + nonce + 密文 + 16 字节校验)`。
5. 电脑第一次收到某台手机的消息时，用还没用掉的 `secret` 逐个试，能解开的就绑定给它，之后不再接受别的手机用这个 `secret`。

没有前向保密：密钥从配对起不变，重新配对才换。令牌、私钥和 `secret` 在钥匙串 / 系统密钥库里，不进备份。

链接里的服务器只接受 `https`；`http` 只许本机和局域网地址。点开链接先问用户，不直接连。

## 推送通知

服务器、苹果、谷歌都看不到通知的内容：电脑把 `notify` 消息按上面的办法加密（发送设备是电脑、接收设备是手机，
编号新生成），交给服务器的 `POST /v1/push`；服务器把 `{ id, from, body }` 原样放进推送。

1. **什么时候提醒**：和电脑上的系统通知同一套规则，由内置插件 `plugins/duolo.notifications`（`policy.rs`，纯函数，有测试）
   决定——任务从在干活变成要你处理（等你确认、审阅失败、异常退出）稳定 2 秒，或者做完了（写完、审完）稳定 8 秒；写完马上
   开始审阅的只在审完时提醒。同一个任务的同一类提醒一分钟内只发一次；电脑端刚启动时看到的状态不提醒。
   另外每个任务带一组"等你的事"的键（`duolo_core::pending`，和手机上"N 件待你确认"同一套规则：提示的编号、Bot 的每个
   方案和提问、等你决定的审阅条目），**新出现的键**不管冷却都提醒一次，所以连续的第二个问题、Bot 已经在等你时的新方案
   不会漏。键里带着会变的版本（审阅条目带写作者回应的时间：说了"还是要改"后又被拒绝，是新的一件事）。还在的键全部记着，
   只限制已经消失的键记多少。WSL 主机上的任务由电脑按主机报来的状态和键算，正文由主机按键分别写好。
   这份键的列表就是"等你处理的事"的唯一来源（docs/design/mobile-architecture-rules.md 规则 4）：总览里每个任务带着
   `waiting`，推送带着 `keys`，角标按 `duolo_core::pending::count` 从键算（每个方案、提问各算一件，一个任务的提示或
   审阅决定算一件）。
2. **提醒谁**：配对了、现在不在线的手机。在线的开着应用，已经看到了；服务器也会再查一次。一台手机 10 秒内最多推 3 条：
   对说过自己认识汇总的手机（`sync` 带 `features: ["summary"]`），放不下的合进最后一条（`reason: summary`、`task: 0`，
   按每条的 `reason` 数出 `done` / `waiting`）；窗口已满时先攒着，跨快照攒，窗口有空位时再发。旧手机照旧一条一条推。
   推给一台手机失败不影响别的手机和别的提醒。
3. **显示什么**：标题是任务名（没有时 `task.untitled`），正文是状态名，有话时加上第一句（`mobile.push.body`，截法和列表
   第二行一样）。电脑选的话：新的等你的事是那件事本身（问题、方案、要你决定的条目），否则等你确认时是提示的问题，审阅后是
   审阅结论，再否则是最后一句。几件新事一起时每件按自己的键写，第一件说是什么，其余计数；合在一起的不能在锁屏上批准方案。
   `notify` 还带 `reason`（为什么推）、`plan`（等批准的方案）、`badge`（那台电脑上等你的事有几件）、`at`、`round`、
   `keys`（最多 8 个，放不下时先截正文，最后才去掉键）；整条消息按加密后的长度截短，保证 `body` 不超过服务器的 2 048 字符。样例在 `contract/behavior.json` 的
   `notifications` 和 `pushLevels`，加密的样例是 `contract/crypto.json` 里的 `p-1`。
4. **iOS**：推送带 `mutable-content`，通知扩展（`DuoloPush`）从和主应用共用的钥匙串（访问组 `io.duolo.shared`，
   `PushKeychain`）读密钥和界面语言，解开后换上标题和正文；解不开就显示服务器按手机语言给的 `mobile.push.fallback`。
   要你处理的（`pushLevels` 里的 `urgent`）设成 Time Sensitive，其余是普通级别；按"电脑-任务"分线程。角标按电脑分别存在
   App Group 里（`PushBadges`），加起来再显示；应用收到某台电脑的新总览时，只更新那一台，用总览里的 `badge` 和
   `badgeAt`（电脑的时间，和推送的 `at` 比谁新）。
   配好对后问一次通知权限；令牌每次回到前台重新上报（开发版带 `sandbox`，发到苹果的测试环境）。
5. **Android**：FCM 只发 data，应用（`PushService`）解开后自己显示，解不开就显示 `mobile.push.fallback`；
   同一个任务的新通知顶替旧的（本地的通知编号是"电脑 + 任务"，不用 FCM 的 `collapse_key`：一台设备最多只留 4 个）。
   两个渠道：`needs_you`（横幅和声音）和 `done`，按电脑分组。Android 13 起配好对后问一次 `POST_NOTIFICATIONS`。
6. 点通知：换到那台电脑，打开那个任务；方案的提醒直接打开那个方案。打开任务时收起它的通知；其余的等电脑发来新总览后再判断
   （手机上存的总览可能比推送旧）：带键的，键都不在了才收起，不管任务的状态（Bot 在忙时方案的提醒照样留着）；
   不带键的，任务状态变了就收起。规则在 `contract/behavior.json` 的 `withdraw`。
7. 服务器：每台电脑十分钟最多 30 次；APNs 回 410 / `BadDeviceToken`、FCM 回 `UNREGISTERED` 时删掉令牌；
   推送在苹果、谷歌那边最多等一天。电脑给每条推送带一个 `collapse`（用推给手机的密钥算出来，服务器看不出是哪个任务），
   服务器写进 `apns-collapse-id`，手机离线期间同一个任务只留最新一条。
8. 设置里的"通知"一节显示系统权限的状态，关着时给一个去系统设置的按钮。

要配的东西（都不进仓库）：

- **服务端**环境变量 `APNS_KEY_P8`、`APNS_KEY_ID`、`APNS_TEAM_ID`、`APNS_TOPIC`（`io.duolo.app`）和
  `FCM_SERVICE_ACCOUNT_JSON`，见 `server/README.zh-CN.md`、`deploy/.env.production.example`。
- **iOS**：App ID `io.duolo.app` 打开 Push Notifications，`io.duolo.app` 和 `io.duolo.app.push` 都加上钥匙串共享
  （自动签名会处理）；上架时 Xcode 把 `aps-environment` 换成正式环境。
- **Android**：从 Firebase 控制台下载 `google-services.json` 放到 `mobile/android/app/`（已被忽略），或者设环境变量
  `FIREBASE_APP_ID`、`FIREBASE_API_KEY`、`FIREBASE_PROJECT_ID`、`FIREBASE_SENDER_ID`。都没有时照常打包，只是不收推送
  （不用 google-services 插件，构建时读进 `BuildConfig`，应用启动时手动初始化 Firebase）。

## 稳定性

- **先存后确认**：收到的消息写进数据库才 `ack`。没存成（手机满了）就不确认，服务器下次补发。
- **重复、乱序、丢失都能恢复**：总览看 `rev`；事件只接连续的，缺了就 `fetch`；电脑上的编号比手机上的还小，说明那边重来过，手机上的作废重取。
- **命令分意图和决定**（docs/design/mobile-architecture-rules.md 规则 1，名单在 `mobile/contract/wire.json` 的 `commands`）：
  - 意图（新建、发消息、关闭、开 Duolo Bot、开新对话）先存进发件箱，断线、杀进程都不丢，没收到结果之前每次重连都用同一个编号再发
    （服务器收下了也再发：电脑可能从信箱取走后没回结果就退出了）。服务器说信箱满了、或者已经收下过的命令重发时出错，都不算失败，留着下次用原编号再发：前一次可能已经送到，换新编号重试会多做一次。电脑已经忘了的已发命令回 `commandExpired` 时，手机显示"不确定有没有做成"（`noReply`）。
    被拒绝的发消息、新建任务留在界面上，可以重试或放弃；别的被拒绝时顶上提示原因，然后从发件箱拿掉。
  - 决定（回答、打断、审阅、转交、批准方案、切换账号……）针对用户此刻看到的东西：电脑不在线就直接告诉用户，不排队；
    发出后等结果，界面按结果显示；15 秒没等到、或者发出后结果回来前断了线，都说"不确定有没有做成"（`noReply`），并重新同步；还没发出去就断线的才说网络错误。电脑对发出超过 5 分钟的决定不执行。
    每条决定带着它针对的东西的版本（提示编号、审阅运行编号、轮次、写作者的轮转计数……），确认框打开时就定下来。
- **电脑太旧时说清楚**：手机比电脑新、发了电脑不认识的命令时，电脑不再默默丢掉，回 `computerTooOld`（"电脑上的 Duolo 版本太旧"），
  见 `duolo-link` 的 `desk::unreadable_command`。更早的电脑还是不回，手机上没有反应。
- **晚到的转交不停掉没看到的那一轮**：在原任务里接手（`Handoff { mode: relay }`）带上手机看到的写代码的 Agent 和状态开始的时间
  （`seen`），电脑上已经换了人或者状态变了就回 `taskChanged`，不停。分出新任务是决定，不重发；等不到结果时看总览。
- **重连**：1、2、4…30 秒退避加随机抖动，网络恢复和回到前台时马上重试；换了网络（Wi-Fi 和移动网络之间）时旧连接多半已经不通，直接断开重连。15 秒心跳，35 秒没有任何消息就当断了。连上之前列表是上次存下的，超过 1 秒还没连上时列表上方显示"正在更新…"。
- **两头都查连接是不是活着**：电脑每 25 秒 ping 一次服务器，60 秒什么都没收到就断开重连；服务器每 30 秒 ping 一次每条连接，上一次的也没回应的断掉并广播离线。不然网络、代理悄悄断掉时，一头还以为在线，发过去的全丢了，手机上的状态停在旧的。电脑以为手机不在线（漏了"上线"通知）时收到它的同步请求，现算一份总览给它；在线的照常由后台推送，不额外计算。
- **一个数据目录只有一个 Duolo 连手机**：同一个 `~/.duolo` 就是同一个设备身份，两个 Duolo（例如正式版和测试版）同时连会在服务器上互相顶掉，各自只知道自己启动的 Agent，报给手机的状态也对不上。连接线程先独占 `link.lock`，拿不到的不连，设置里显示另一个 Duolo 在连；那个退出后 5 秒内自动接上。
- **解除**：关闭码 4401 不再重连，提示重新配对。
- **坏数据不崩溃**：解不开的消息、读不懂的格式都跳过；数据库打不开就改名留着重建（里面只是缓存）。
- **数据库升级**只往上加，在事务里做。SQL 只用 SQLite 3.18（Android 8）就有的写法。
- 后台 5 秒后断开连接，回到前台重连并补齐；不做常驻后台，离开应用后靠推送通知提醒。
- **点进对话不等网络**：每次收到新的总览，最近有动静的 6 个任务里还没存过对话的，先要最近的一段存下来
  （`SyncEngine` 的 `warmUp`，第一次打开也只要最近 400 条）；存过的靠电脑推来的新事件跟上。打开任务时先显示本地存的，再补新的。
- **对话不空白**：任务详情只排最近 60 段，顶上"显示更早的对话"每次再加 60 段。iOS 用普通的 `VStack` 全部排出来
  （懒加载列表停在底部时，高度估不准会出现一片空白）；停在底部时有新内容跟着滚下去，自己发了话一定回到底部。
- **发完不消失**：一句话电脑回了"收到"、但它记进对话的事件还没推回来时，先按已发出的样子显示；
  对话里出现了同样的话、或者过了一分钟就不再单独显示（`AppModel` 的 `sent`）。

## 多语言

和桌面端完全一致，规范见 [i18n.md](i18n.md)：

- 语言包只有一份，`locales/*.json` 在编译时原样打包（iOS 是文件夹引用，Android 是 assets），14 种语言，默认跟随系统，设置里可以换。
- 代码里用 `t("key", …)`，不写死给用户看的句子；手机端专用的键是 `mobile.*`，能复用桌面端的就复用。
- `cd app && pnpm build` 会检查 Swift 和 Kotlin 里用到的键、占位符，以及 iOS 授权说明是不是最新的。
- 日期和时长用系统的本地化格式（`RelativeDateTimeFormatter` 等）。
- iOS 的相机、麦克风授权说明由 `node mobile/scripts/gen-ios-strings.mjs` 从 `mobile.perm.*` 生成。

## 改东西的时候

- 改消息格式：先改 `wire.rs` 和 `contract/wire.json`，三端的测试会告诉你哪里没跟上。
- 改任务状态的规则：先改 `contract/behavior.json`，再改 `wire.rs` 的 `TaskState`（电脑和手机都用它）；新状态要在
  `locales/*.json` 加 `state.<code>`，在电脑的 `StatusIcon.tsx` 和两个手机端的 `StatusStyle` 加图标和颜色。
- 改手机的排序、第二行、时间线的规则：先改 `contract/behavior.json`，再改两端。
- 两端的 `SyncEngine` 是同样的结构，改一边要同时改另一边和它的测试。
- 颜色在 `Theme.swift` / `Theme.kt`，深浅成对，两端一致。

## 运行和测试

```sh
# 联调沙箱（先 cd server && docker compose up -d && pnpm install）
pnpm --dir server mobile-sandbox

# iOS
swift test --package-path mobile/ios/DuoloKit
cd mobile/ios && xcodegen && open Duolo.xcodeproj

# Android（模拟器里连沙箱：adb reverse tcp:8787 tcp:8787）
cd mobile/android && ./gradlew :core:test :app:assembleDebug

# 和沙箱真的走一遍
DUOLO_SANDBOX=http://localhost:8788 swift test --package-path mobile/ios/DuoloKit
DUOLO_SANDBOX=http://localhost:8788 mobile/android/gradlew -p mobile/android :core:test
```

### 商店审核用的演示工作区

审核员在手机浏览器打开 https://duolo.io/review-demo ，生成链接后点连接，也可以复制到配对页。链接十分钟内可用一次。
服务端在独立的 `/demo/v1` 路径下模拟电脑，支持同步列表、查看任务、回答问题、发送消息、创建任务和审阅。每台手机拥有独立的内存会话，90 分钟后过期。
需要访问本机网页、实时运行 Agent、语音识别或推送通知时，使用正常的桌面配对流程。配对页和设置都提供隐私政策入口。
