# Agent 升级后还能用：版本适配的做法

目标：Claude Code、Codex 这些 Agent 升级后，Duolo 不用大改就能继续用；最坏的情况只改插件的声明
（`crates/duolo-agent/agents/<id>/agent.toml`，写法见 [agents.md](agents.md)），不改代码。

一句话：**不依赖 Agent 的画面长什么样，依赖它官方提供的接口；接口做不到的，提前避免，而不是事后去认。**

## 升级时会坏在哪里

都是真遇到过的：

| 会变的 | 例子 | 后果 |
|---|---|---|
| 画面上的字 | "esc to interrupt"、"1. Yes"、"enter to confirm" | 认错状态，在对话框上替用户按回车 |
| 新冒出来的对话框 | Codex 启动时的"有新版本"，默认选项是"现在升级" | 发消息时的回车把 Agent 升级了 |
| 信任文件夹的提示 | 每个新任务的目录都问一次 | 任务卡在启动上 |
| 参数 | 新版加的选项旧版不认（`unknown option`） | 启动失败 |
| 无界面运行时的工具 | Codex 新加的云端连接（部署网站、改设置……）不受只读沙箱管 | "只读审阅"不再只读 |
| 工作目录 | OpenCode 按 `PWD` 环境变量找项目，不看进程真正的工作目录 | 去看 Duolo 自己被启动时所在的目录（别的项目） |
| 会话记录 | 文件放在哪里、路径是不是解析过链接 | 读不到对话、恢复错会话 |

## 参考：Orca 是怎么做的

[Orca](https://github.com/stablyai/orca)（MIT 开源，看的是 2026-11 的 1.4.256 和当时的源码）支持几十种 Agent，做法：

1. **状态从结构化的渠道来，有先后**：
   - 钩子优先：Agent 官方的钩子（会话开始、提交需求、调用工具、请求授权、结束……）。
     钩子脚本只有几行，把 Agent 给的原始 JSON 用 curl 发到 Orca 的本地 HTTP 服务（带令牌），解析全在 Orca 里；
     Orca 没开时先存进文件，之后补发。钩子先检查 Orca 的环境变量，平时单独用 Agent 不受影响。
   - 其次是 OSC 7501（Program Status Protocol）：Agent 自己把状态写进终端输出。
   - 最后才看 Claude 窗口标题里的 `✳`。读画面只剩"现在能不能粘贴"，而且有超时。
2. **不认对话框，让它别出现**：启动前把"这个文件夹已信任"写进 Agent 的配置；关掉启动时的升级提示
   （Claude `DISABLE_AUTOUPDATER=1`，Codex `-c check_for_update_on_startup=false`）。
   它源码里的注释："在 Codex 的升级界面按回车会选'现在升级'，装完就退出。"
3. **每个能力记下从哪个版本开始有**：可选参数、钩子事件都标了最低版本，装的版本够新才用
   （旧版 Claude 遇到不认识的钩子事件会拒绝整个设置文件）。整体只设下限（Codex 0.136.0），读不出版本时照样用。
4. **从失败中学**：`unknown option '--x'` 退出时记住这个参数不支持；按"程序的真实路径 + 修改时间 + 工作目录"记，
   Agent 自己升级后自动重新判断。
5. **支持表写在文档里**：哪个 Agent 支持什么、用哪个真实版本验证过、哪天验证的。

它的代价是量很大：Claude 的钩子装在 Orca 自己的一套 Claude 配置目录里（把用户的设置同步进去），
Codex 的钩子写进用户的 `~/.codex/hooks.json`，而 Codex 的钩子要用户批准才生效，为此有一整个模块管批准记录。

## Duolo 的做法

和 Orca 同样的原则，做法尽量简单。

### 1. 状态：Agent 自己说的为准，画面兜底

| 来源 | 在哪里 | 说明 |
|---|---|---|
| OSC 7501 | `duolo-pty/src/status.rs` | 回答 Agent 的询问 `ESC ] 7501 ; ?`，之后它报告 idle / working / done / blocked / error。收到过报告就只看报告，只有一个例外（见下） |
| 钩子 | `duolo-core/src/hook.rs`、`duolo-agent/src/hooks/` | 请求授权时的工具和命令、准确的会话编号、终端里的表单（见下面第 5 节） |
| 终端标题 | `duolo-pty/src/title.rs` | 不报告 OSC 7501、但在标题里转圈（盲文点 U+2800–28FF、四分之一圆 U+25D0–25D3，和 Orca 认的一样）的程序：标题在转就是在工作，停了就是空闲，代替"最近 1.5 秒有没有输出"（停在输入框上还在重绘的 TUI 以前会一直算在工作）。转圈 3 秒没变算停了（程序退出后留下的旧标题）。没转过圈的（普通 shell）照旧按输出判断 |
| 画面上的字 | 插件的 `[screen]` | 只在它不报告、或者还没开始报告时用（启动时的对话框期间两个 Agent 都还不报告）；确认框的字比标题优先 |

例外：报告 working，画面底部却停着确认框（有 `[screen].approval` 的字样，没有 `[screen].busy` 的转圈）超过 2 秒，算在等用户；
这时也不替用户发消息（`Session::state`、`Engine::accepts_message`）。Claude Code 2.1.311 的 auto 模式拿不准、弹框问用户时
就是这样：没报 blocked，也没触发 PermissionRequest 钩子，Duolo 以为它还在干活，手机上看不到选项，发过去的消息回车会选中"1. Yes"。

另一个例外：一轮已经答完，后台还有它启动的命令（跑构建、等 CI）时，Claude Code（2.1.345）和 Copilot（1.0.121）一直报告
working，到命令结束才报 done。只看报告，侧边栏和手机会一直转圈。所以给它们装 `Stop` 和 `UserPromptSubmit` 钩子：
Claude 的 `Stop` 带着 `background_tasks`，剩下的全是命令和监控就算这一轮结束（还有子 Agent 在干活仍算在工作，同 Orca）；
Copilot 的 `Stop` 不说还剩什么，来了就算结束。下一轮开始（用户发消息，或者后台命令结束把它叫醒）时 `UserPromptSubmit` 会说，
它报告别的状态时也清掉（`Session::set_turn_over`）。同样的场景 Qwen Code 0.29.5、Kimi 2.9.0、Hermes 答完就报 done，不用处理；
Codex、Grok、Antigravity、DeepSeek Harness 还没测到。Windows 收不到 OSC 7501，按标题和画面判断，不受影响。

### 2. 对话框：不让它出现

- 信任文件夹：插件的 `[trust]`，启动前写进 Agent 自己的配置（`duolo-agent/src/trust.rs`）。
  Claude 按文件夹的真实路径记、子文件夹不继承，所以每个任务目录记一项；
  Codex 按主仓库记，在 worktree 里启动也认主仓库，记一次就够，不删（那是用户的项目）。
  用户自己说过"不信任"的不改；配置文件不在、读不懂时什么也不做（到时候照样会问）。
  关任务时，**目录已经删掉了**才删这个目录的那一项，不管是谁记的：目录没了，记录也就没用了
  （Gemini、Qwen 只删 `TRUST_FOLDER`：以这个目录为键的 `TRUST_PARENT` 管着上一级，`DO_NOT_TRUST` 是用户说的）。
  不记"哪一项是 Duolo 加的"：那要跟着升级、用户中途改设置、换账号一起变，每种情况都是新的边界。
  目录还在（直接在项目文件夹里运行的任务）就不动。换过账号的，只清最后用的那个账号的配置，别的账号里留下的是没用的旧记录，不影响什么。
- 升级提示：`always_args`、`env`（config.toml 的 `args` 换不掉它们，用户改了参数也不会把它丢掉）。
- 实在避免不了的对话框：`[screen]` 的 `approval`、`choosing` 写全，Duolo 在这时不发消息（`Engine::submit` 排队）。
- 唯一一个 Duolo 替用户按回车的对话框：用户在 Duolo 里选了模型，Duolo 输入 `/model …` 之后 Claude Code 再问一次“Switch model?”。
  用户已经选过了，它默认选中的就是切换，所以同 Orca 一样按一次回车。只认 `[models.switch].confirm` 里写的字，只在命令之后 5 秒内，
  用户按过键就不按。字改了的话认不出来，对话框留给用户，不会误选。
- 发出去的回车被吞掉：有的 Agent 刚启动时会话还没准备好，输入框收下文字却不理回车（DeepSeek Harness 最多 24 秒）。
  插件写 `[keys].submit_retry` 的，Duolo 数它报告 working（OSC 7501）的次数：粘贴之后多了一次就算收下了；没有，就隔一会儿再按一次回车，
  还没开始报告时等它的第一份报告（`LiveState::submitting`，`live.rs` 的 `poll_submits`）。不报告状态的 Agent 不重按。
- 回车要晚一点按：和文字一起到的回车被当成换行的（CodeBuddy），插件写 `[keys].submit_delay_ms`，整段粘贴写进终端以后隔这么久按一次，只按一次。

**一条原则：能确认才自动做，确认不了就停下，把输入框交给用户。** 输入框是用户、Duolo、Agent 共用的，
Duolo 看不到里面现在是什么。以前从画面上猜（光标那一行是不是还是这段话、草稿清没清空），每条规则都有反例，修一条冒出两条。现在：
- 不从画面上判断"这段话发出去没有"，只看 Agent 报告的状态和固定的时间。
- 用户动了输入框（打字、粘贴、换行、删字），或者 Duolo 自己那条的回车确认不了（到时它在等用户、重按的时间用完），
  Duolo 不会在用户打字时替他按回车（`Held`）。下一条消息和 Orca 一样接在输入框里已有的内容后面，它的回车把两者一起发出；
  Duolo 自己那条留在框里的，带着的审查意见改挂到这条上。用户自己按回车、Ctrl+C 清空，或者进程换了、退出了，也会解除
  （进程换了时，Duolo 留在输入框里的消息算没发出）。Agent 开始工作不会解除，因为后台任务、hook 也会让它开始工作。
  Ctrl+U 只删光标前的字，也算动了输入框。
  消息真正要排队的只有这几种：Agent 还没准备好收输入；屏幕上有确认框或在等用户回答（回车会替用户选）；
  Duolo 上一条的回车还没确认，或刚按过回车几秒内；以及没声明 `takes_messages_while_working` 的 Agent 正在干活。
  回答 Agent 正在等的选择、终端回给程序的应答（光标位置、焦点、颜色、鼠标、Kitty 能力查询）、左右方向键、Home/End、翻页键、
  Shift+Tab 切换模式、Ctrl+A/B/E/F/L/O/T，以及备用屏幕下未开鼠标追踪时由滚轮产生的上下方向键，都不算动输入框；
  键盘上的上下键（会调出以前的消息）、小键盘、Delete、Alt+Backspace 和认不出的按键都算。
- 每次回车（用户按的、Duolo 按的）按先后排队，Agent 报告的每一次"开始工作"只算给最早一个还在等的回车，一次只算一个
  （参考 Orca 的做法）；没有回车在等的才算"另起的一轮"。所以上一条消息迟到的工作报告不会被当成 Duolo 新粘贴的消息已发出，
  也不会解除用户新打的草稿。等了 60 秒还没有工作报告的回车不再等（比如空输入框上的回车），免得占走后面的报告。
- 带着审阅问题的消息有自己的投递编号（`Outgoing::delivery`），聊天模式送出时把编号原样带回（`Update::Sent`），
  终端里按编号对应粘贴和回车；审阅问题只跟编号走，不按文字对应（钩子可能把两条消息改成一样的字）。
  换给另一个 Agent 修时，它启动时要发的第一句话（聊天的第一条、终端里稍后粘贴的交接说明）从启动起就带编号，
  聊天握手失败、没发出去的不算已交回。聊天退出或被停止时，先读完它没读的"已送达"通知，只有它说发出去了的才算送达，其余都算没发出、可以重新交回。
  启动时的第一句话换了进程（重启、换运行方式）或启动失败时，审阅问题跟着这句话等下一次启动，下次启动用同一个编号发出，
  不会发两遍；接回会话的不再发第一句话，还排着的那句照常发，审阅问题跟着它。接回会话时（聊天、终端都一样），交接说明就是它的第一句话，同样带编号，也算 Duolo 自己的消息。
  空白任务还没启动过时，交回的审阅问题就是它的第一句话，也同样带编号。
  修的 Agent 还没发出第一句话就被换下（包括启动失败后改换别的 Agent），它的第一句话和 Duolo 给它排的说明不交给接手的，
  上面的审阅问题算没发出、可以重新交回；用户自己排的消息照常交给接手的。
- 在桌面的队列里等着送达的审阅问题会保存成"排队中"（`Finding::queued`），命令行、Duolo Bot、手机都能看到，不会再交回一遍；
  桌面按自己的队列更新这个标记，启动时清掉上次留下的；桌面自己判断时只看自己的队列，不看可能还没更新的标记。
- 排队提示条只显示、只取消用户自己排的消息。启动时 Duolo 自己排的（粘贴式 Agent 的需求和交接说明、恢复会话的说明）
  不显示也不会被取消：取消了 Agent 就拿不到任务。
- 自动按回车之前，画面下方出现插件 `[screen].choosing` 里的字（例如 Gemini 中途问怎么登录）也算在等用户。
  看的总是 Agent 现在的画面，用户在终端界面里往上翻时也是。
- Duolo 自己那条留给用户、或者回车还没按时，换写代码的 Agent、换运行方式，这条放到新进程的队首；回车按过的不重发。
- 代价：偶尔要用户自己按一次回车；不报告状态的 Agent 回车被吞时也是这样。

### 2.0 切到聊天模式

关掉终端、起聊天进程，不在后台先握手（那样要处理两个进程同时在、引擎锁、令牌、权限……又是一串边界）。
接着以前的对话启动聊天模式时（从终端切过来、Duolo 重启后），**只接原来那个会话**：接不上就停下并说明原因，
不新开会话、不重发需求，会话还是这个任务的，切回终端按编号接着聊。ACP、Codex、Claude Code 三种驱动都这样（`Spec::require_session`）：
Codex 回复里的会话编号要和要接的一致，Claude Code 的接回参数要带 `{session}`。
- 聊天进程接上会话（或者第一次开好会话）以前，排队的消息和交接说明留在 Duolo 这边；没接上就还在，切回终端时交给终端。
  接上以后先发这些，再发新的；期间用户点了中断，这些也不发了。交接说明先存下"已发"再发，不会发两次。
  终端里第一次启动就带着错误退出（10 秒内）、又没有留下会话的，也不算开过：可以切到聊天模式，照新任务开、需求重新给（`Engine::never_got_going`）。
  第一次开会话失败的，不算开过，重试时照新任务开；聊天报告会话编号时，编号和"开过"一起记下。
- 不知道会话编号、要接"这个目录里最近的一次"时，同一个文件夹（包括链接过去的）里还有别的任务、或者同一个任务里还有同种 Agent
  （审阅者）就不接，说明原因、留在终端里（已经关掉的任务不知道，不算）；
  Agent 还没说出编号就停了的，也是这样（等也等不到）。

### 2.1 Agent 的文件在哪里

会话记录、信任文件、上下文大小，都按 **Agent 启动时实际用的环境变量** 去找（`Engine::home_of`：终端或聊天模式、
用户在设置里给这种 Agent 配的、账号的，启动时存下一份），只认插件声明过的变量（`[transcript]` 的 `home_env`、`data_env`，
`[trust]` 的 `env`、`file_env`），路径按 Agent 自己的读法：`~` 是家目录，相对路径从任务目录算起。没声明的变量不去猜。
给这个 Agent 单独设了 `HOME`（Windows 上 `USERPROFILE`）时，它的家目录就是那里。

### 3. 版本

- Set `minimum_version` to the oldest release that supports the required terminal arguments. Older versions stay
  visible in the agent list with their version and the minimum required for an update.
  - Orca applies its `minimumVersions` to chat. Check terminal support separately. Antigravity, for example, can
    start in a terminal at 1.1.0 and supports chat at 1.5.0.
  - Set separate limits for `[chat]`, `[review]` and `[quick]` with `minimum_version`. Use `[permissions].since`
    for individual permission levels and declare the first supported release of each hook event.
  - Test each release with an empty home directory. Copilot can run a newer copy from `~/.copilot/pkg`.
    Use the same `--no-auto-update` flag for version checks and task launches.
- Duolo also searches npm's configured prefix and nvm's other Node installations, those after a
  copy bundled with a desktop app. In WSL it skips Windows drives during automatic discovery. A user can still give a
  command's full path there, or select a file that passes the CLI check.
- Use `[install].namesakes` to skip unrelated commands, including editor launchers and Homebrew tools with the
  same name. Check that a genuine CLI later on PATH is still selected.
- A command that fails to start, exits with 126, 127 or 9009, is ended by the system when asked its version (a
  broken signature, a missing library), or rejects an explicit `version_args` probe is shown as installed but unusable. A generic `--version` probe may fail on a working user-defined command.
- A failed sign-in probe can leave the status unknown. For a CLI that could treat the probe as a prompt, declare
  `[account].status_since` so Duolo requires a known compatible version before asking.
- 一个程序的情况（什么版本、能不能运行）只有一份记录，只在运行它时写（`duolo_core::process::ask`，记录在
  `process/known.rs`）：按调用的那个文件记（两个命令可以是同一个启动器的链接），文件变了就作废。不要另开一张表记同一件事。
  没答上来、答的是空话都不算知道：之前答过的不会被它盖掉，下次运行前再问。
- 版本是「某个任务里的某个 Agent」的，不是整台电脑的：版本管理器、自己写的启动脚本按所在文件夹挑版本
  （`process::picks_by_folder`，看是哪种文件，不看大小；npm 装出来的、原生程序不算），在任务的文件夹里问，
  记在任务上（`duolo-engine/src/release.rs`，`Engine::plugin_in`）。**决定怎么启动时用 `Engine::plugin_in` / `plugin_of`，
  不用 `agents().get()`**：后者的版本只用来事先在界面上说明，不能用来拒绝或放行。
- 所有启动都先准备（找程序、问版本，不拿锁），再拿锁启动：`ops` 里的函数都这样做，新加的入口也从那里走
  （`make_ready`、`make_kind_ready`），并加进测试 `however_an_agent_is_started_it_is_the_release_of_its_task` 的表里。
  留给任务的话、Duolo 自己会重启的 Agent 由 `ops::deliver_messages` 在单独的线程里准备。额度用完马上换账号重启的，
  用它这次启动时问到的版本。后台审阅在自己的线程、自己的副本里问，再决定怎么审（`review::Ways`）。
- 最前面的一份运行不了时用后面能运行的那份，检查环境、审阅、启动都一样（`process::settle_version`）。
- 清单里新加按版本区分的字段时，加进 `Manifest::versions()`：校验、启动前要不要问版本都看这张表。表里什么都没有的 Agent
  （用户自己加的多半如此）只确认一次能不能运行，不在每次启动前问。
- 很快就答错的（退出码不为 0、没输出）下次启动前再问；超时的一分钟内不再等（`process::slow_to_answer`），重新检查环境不受此限。
  用户自己写的审阅命令（`review_command`，全局的或某个 Agent 的）不问版本：它不是那个 Agent，也不一定认识这个参数。
- 没说版本的当最新版；只有选项已经被新版去掉的（`models.until`、`start.review_until`）当不支持。
- 原生程序写的、按项目挑版本的启动器认不出来，除非它在 `shims` 文件夹里或者是 Volta。
- 钩子事件按版本装（见第 5 节）。
- 从失败中学：带了可有可无的选项（定会话编号的 `session_id_args`、追加说明的 `instructions_args`），却马上出错退出、
  报错的那一行说不认得这个选项的（`unknown`、`unexpected`、`unrecognized`……，只列出选项的用法说明不算），
  记住这种 Agent 这次运行里不再带它，重新开始（`Engine::retry_failed_resumes`）。

### 4. 只读审阅：只给允许的

（这里说的是声明了 `[review]` 的 Agent；没声明的怎么审、能拦住什么，见 agents.md 的「审阅」。）

- Claude：`--restricted`（不读用户和项目的设置、去掉运行代码的工具）+ `--strict-mcp-config` + 只给 Read、Grep、Glob。
- Codex：系统强制的只读沙箱；功能用白名单——先运行 `codex features list`，开着的、不在 `allow` 里的一律关掉
  （插件的 `[review.features]`，`duolo_core::process::FeatureGate`）。以后新加的功能默认关着。
  代价：Codex 改了运行命令要用的功能名时，审阅会读不了文件（坏得明显，不会悄悄变得不安全），把新名字补进 `allow` 就好。
- 审阅在独立的副本里（`git clone --shared`，没有远程），改动由 Duolo 写进 `DUOLO_REVIEW.md`，审阅者不用运行 git。

### 5. 钩子（照 Orca）

和 Orca 一样给主流 Agent 装钩子；省掉了 HTTP 服务、令牌和 curl（事件写成文件）：

- **三种装法**（插件声明的 `[hooks]`，每种写法一个文件，在 `duolo-agent/src/hooks/`）：
  - 能在启动时交设置文件的（Claude Code、Droid、Qoder、CodeBuddy 的 `--settings`）：每次启动生成
    `~/.duolo/hooks/<任务>-<Agent>.settings.json`，不改用户的配置。
  - 读一个目录下所有钩子文件的（Copilot、Grok、Kiro）：在那个目录放一个 Duolo 自己的文件，用户的文件不碰。
    没有钩子命令、只有插件或扩展的（OpenCode、Pi、Amp），照 Orca 在它的插件目录放一个 Duolo 的脚本，
    脚本把它自己的事件换成同样的名字和字段写进 `DUOLO_HOOK_DIR`；同名但不是 Duolo 写的文件不动。
  - 只认自己配置的（Codex 只读配置目录里的 `hooks.json`，`-c` 传的不认）：照 Orca，把 Duolo 的钩子并进它自己的文件。
    用户自己的钩子原样保留、位置不变（Codex 按位置记批准）；Duolo 的那条已有就原地改写，没有就加在最后；
    第一次改之前把原文件存成 `hooks.json.duolo-backup`；读不懂的文件不动。
    这条钩子在 Duolo 外面也会运行，所以命令先检查 `DUOLO_HOOK_DIR`、Duolo 的程序还在不在，不在 Duolo 里只读掉输入就结束。
    JSON 以外的配置（Kimi、jcode 的 TOML，Hermes 的 YAML）按文本改：只动 Duolo 自己那几行，别的一个字不改；
    改完读不回来、写法看不懂（单行写的 `hooks:`、tab 缩进……）就不装。
- **Hermes 的批准**：它启动没批准过的钩子前会问用户，Duolo 把自己那几条命令记进 `shell-hooks-allowlist.json`。
- **装了全局钩子后 Grok 每进一个新目录都问"信任吗"**：Duolo 启动前替用户在 `$GROK_HOME/trusted_folders.toml` 记下任务目录，关任务时删掉。
- **Codex 的批准**：它的钩子要用户批准才运行，批准记在 `config.toml` 的 `[hooks.state."<文件>:<事件>:<组>:<序号>"]`，
  带着钩子内容的哈希（和 Codex 的 `discovery.rs`、Orca 算法一样，测试里用 Codex 自己写下的哈希核对）。Duolo 替用户记下自己那几条。
- **工具事件只对提问的工具**（`matchers`）：每次调用工具都起一个进程太费。
- **钩子命令就是 Duolo 自己的程序**：`"<Duolo 程序>" __hook`。它把标准输入里的事件写成
  `~/.duolo/hooks/<任务>-<Agent>/<纳秒>-<进程号>.json`（先写临时文件再改名），引擎读了就删。
  桌面应用和 `duolo` 命令行都认这个参数（`main` 的第一件事），Windows 上不用 shell 脚本。
- **每个事件写明最早的版本**，读不出版本时不装（Claude 的版本取自 Orca 整理的事件表）：
  - `SessionStart`（1.0.62）：会话编号，清空对话（`/clear`）后的新会话也跟得上；比从会话记录里认的准。
  - `PermissionRequest`（2.0.45）：用什么工具、运行什么命令，记成 `Approval` 事件（手机上显示）。
- `PreToolUse` / `PostToolUse`（只对 `[ask].tools`）：Agent 在终端里问用户的表单（Claude Code 的 AskUserQuestion、
  Codex Plan 模式的 request_user_input）。题目从钩子来，画面上的选择框能收键时（`[ask].ready`）作为表单给手机和桌面；
  用户一次答完，Duolo 照 Orca 的按键分步按进终端（`[ask]` 写明每种题按什么键，两步之间等 `step_ms`）；
  `PostToolUse` 或选择框不见了就结束。声明的按键答不了的（没有 `toggle` 的多选、带预览的选项）照旧按画面答。
  Claude Code 2.1.345、Codex 0.177.3、OpenCode 1.19.6（question）、Qwen Code 0.30.6（ask_user_question）都实测过。
  这些工具的请求授权（Qwen 提问前会先要一次）就是表单本身，不另记成授权。
  没接表单的：Copilot（默认已选一项，只认 ↑↓ 和回车）、CodeBuddy（提问时不发 PreToolUse）、
  Kimi（答完一题后还要再按一次提交，按键写法还表达不了）、Gemini、Cursor、Droid（没实测它们的表单）。
- **各家装了什么**（2026-12-18；只有声明里写了、版本够新的事件才装）：
  - Gemini CLI：并进 `~/.gemini/settings.json`（`GEMINI_CLI_HOME`），自己的写法（超时按毫秒）：SessionStart，
    Notification（ToolPermission）当请求授权；0.74.1 实测。
  - Qwen Code：并进 `~/.qwen/settings.json`（`QWEN_HOME`）：SessionStart、PermissionRequest、StopFailure，
    ask_user_question 的工具事件（0.30.6 起）接表单；0.29.5、0.30.6 实测。
  - Qoder CLI（含国内版）：`--settings`：SessionStart、PermissionRequest、StopFailure；没登录，未实测。
  - CodeBuddy：`--settings`（和用户自己的钩子并存）：SessionStart、PermissionRequest；2.189.0 实测。
  - Cursor CLI：并进 `~/.cursor/hooks.json`（桌面版也读这个文件；有它不认识的事件时整份不读，所以按版本装）：
    sessionStart；没有授权事件；没登录，未实测。
  - GitHub Copilot：`$COPILOT_HOME/hooks/duolo.json`：SessionStart，`permission_prompt` 通知当请求授权
    （只有一句"Run command: …"，按第一个": "拆成工具和对象）；1.0.121 实测。
  - Droid：`--settings`：SessionStart；没有授权事件；1.28.0 实测（没登录）。
  - Command Code：不装（只有 PreToolUse、PostToolUse、Stop，没有 Duolo 要用的）。
  - Kimi：并进 `~/.kimi-code/config.toml` 的 `[[hooks]]`：SessionStart、PermissionRequest、StopFailure；2.9.0 实测。
  - Kiro：`~/.kiro/hooks/duolo.json`：SessionStart；没登录，照 Orca，未实测。
  - Grok：`~/.grok/hooks/duolo.json`（Claude Code 的写法）：SessionStart、StopFailure；1.0.104 实测。
  - Hermes：并进 `~/.hermes/config.yaml` 的 `hooks:` 并记下批准：on_session_start、pre_approval_request
    （它自带的 smart 审批放行的不算）；0.23.6 实测。
  - DeepSeek dsh：不装（要往它的 profile 里装钩子包再加补丁，也没有授权、出错事件）。
  - Antigravity：`~/.gemini/config/hooks.json` 里 Duolo 自己的一组：SessionStart（1.6.0 实测）、
    PreToolUse 只接 ask_permission 当请求授权（未实测）。agy 1.6.0 不认 `GEMINI_HOME`，钩子只从 `$HOME/.gemini` 读。
  - Devin（并进 `~/.config/devin/config.json`，Windows 用 `%APPDATA%/devin/config.json`）、Muse（`managed_hooks_path` 指向 Duolo 自己的文件，另有 StopFailure）、
    jcode（并进 `~/.jcode/config.toml`）、Amp（插件）：照 Orca 的代码和样例，没装，未实测。
  - OpenCode：插件目录放 `duolo-hooks.js`，接收主会话开始、请求授权、执行失败和 `question` 工具的事件。
    1.x 的配置目录里没有列着它那个 npm 包的 `package-lock.json` 时，启动就要装，只要有插件就等装完才画界面
    （网络慢时 50 秒，下载源不通时一直是黑的；npm 关掉锁文件时每次启动都这样；升级 OpenCode 不会重装。1.19.6 实测）。
    Duolo 不能成为它等的原因：这个文件里列着它的包才放脚本，否则不放，放过的也先拿掉（插件声明的 `[first_start]`），
    那时靠画面和 `[session_list]`。
    同一个默认导出提供 V1（1.18.29 起）的 `server` 和 V2 的 `setup`，已在 1.19.6 和 2.6.6 实测。
    V2 终端任务装好钩子后带 `--standalone`，让运行插件的服务继承这个任务的 `DUOLO_HOOK_DIR`。
    显式指定 `--server` 时仍连接指定的服务，无法保证收到任务钩子。
  - Pi：扩展目录放 `duolo-hooks.js`：会话编号（启动、/new、/resume、/fork）；Pi 本身不请求授权、没有内置提问工具。聊天模式下扩展的提问直接走 RPC，和这个钩子无关。1.6.0 实测。
- 还没做：在手机上直接批准或拒绝（要钩子等 Duolo 的回答，得有同步的通道）。现在回答还是往终端里按数字键。
  Codex 默认模式下不阻塞的提问（request_user_input_async）还在终端里答。

### 6. 工作目录

Duolo 启动任何东西都同时设置工作目录和 `PWD`（`Prompted::in_dir`，终端会话在 `Session::spawn` 里）。
OpenCode 按 `PWD` 找项目：只改工作目录的话，它会去看 Duolo 被启动时所在的目录，审阅了别的项目。

### 7. 会话编号：定 > 钩子 > 认

1. 能定的由 Duolo 定（Claude `--session-id <uuid>`，插件的 `session_id_args`）。
2. 钩子说的（`SessionStart`）直接记下。
3. 都没有的从会话记录里认（`duolo-agent/src/transcript/`）：同一个目录里别的 Agent 已经认领的不算，
   换到别的文件要连续两次都看到它。
4. 会话不是文件的（存在数据库里，例如 OpenCode）：用它自己列出会话的命令（插件的 `[session_list]`），
   取这个目录里、这次启动之后建的最新一个（`duolo-agent/src/transcript/listing.rs`）。公开的命令比读它的数据库稳。
5. 都认不出来、插件又没有"恢复这个目录里最近一次"的参数时，不恢复，带着需求重新开始，免得接到别人的会话。

恢复时出错退出的，只有会话确实没了才带着需求重新开始（`Engine::retry_failed_resumes`）：在 Agent 自己的记录里找这个编号
（`Plugin::session_gone`，在别的线程里找），找不到才算没了。还在的话多半是断网、配置写错，保留会话，告诉用户它退出了，
再点启动还是接回它；重新开始会把做过的事再做一遍。没法找记录的 Agent（没有编号、会话不在文件里）看任务记录：它回答过、
用过工具就保留，什么都没做过才重新开始。

## 现在每种 Agent 用了什么

最后验证：2026-11-25，macOS。Claude Code 2.1.311、Codex 0.169.1、OpenCode 1.19.6、Grok 1.0.92 都跑过真实的对话；
Pi 1.6.0 在隔离目录里用真实 CLI、测试扩展和本地模拟模型验证过聊天、流式回复、接回会话和扩展对话框。
用 `cargo test -p duolo-chat --test chat real_pi_ -- --ignored` 复测，无需模型账号。
聊天模式用 `get_state` 校验会话编号，接回时再用 `get_messages` 读取历史，防止 `--session-id` 找不到会话时悄悄新建。
Pi 0.80.4 之前的版本只用终端模式。普通请求等 `agent_settled` 才结束，避免自动重试时提前发下一条。扩展命令返回 `handled` 时直接结束。
Pi 的 `ctx.ui.custom()` 不通过 RPC 发送界面，这类扩展要在终端模式下运行。

| | Claude Code | Codex | OpenCode | pi | Grok | Antigravity |
|---|---|---|---|---|---|---|
| 状态 | OSC 7501（2.1.295 起） | OSC 7501（0.163 起；空闲时不一定马上报） | 认画面（它不报告） | OSC 7501 | OSC 7501 | OSC 7501（启动时先问终端支不支持，1.5.16 实测） |
| 会话编号 | Duolo 定（`--session-id`）+ 钩子 | 从会话记录里认（`payload.id`） | 用它的命令列出会话认（`session list --format json`） | Duolo 定（`--session-id`） | Duolo 定（`--session-id`） | 从聊天协议里拿（ACP 的 `sessionId`）；终端里不知道编号 |
| 恢复会话 | `--resume <id>`，不知道编号时 `--continue` | `resume <id>`，不知道时 `resume --last` | 只按编号（`--session <id>`）：它的 `--continue` 会接到同一个仓库里别的任务的会话 | `--session-id <id>`，不知道时 `--continue` | `--resume <id>`，不知道时 `--continue` | `--conversation <id>`，不知道时 `--continue`（按工作目录分开） |
| 对话记录 | 读会话记录 | 读会话记录 | 没有（存在它的数据库里） | 读会话记录 | 读会话记录（`chat_history.jsonl`，每行没有时间，按读到的位置分新旧） | 没读（存在 `~/.gemini/antigravity-cli/conversations`，格式还没对过） |
| 信任文件夹 | `~/.claude.json`（或 `$CLAUDE_CONFIG_DIR/.claude.json`），每个任务目录 | `~/.codex/config.toml`（或 `$CODEX_HOME`），主仓库 | 不问 | 只有仓库里有 `.pi/` 的设置、扩展时问，认画面 | 装了全局钩子后问：`~/.grok/trusted_folders.toml`（或 `$GROK_HOME` 下），每个任务目录 | `~/.gemini/antigravity-cli/settings.json` 的 `trustedWorkspaces`（或 `$GEMINI_HOME` 下），每个任务目录 |
| 升级提示 | `DISABLE_AUTOUPDATER=1` | `-c check_for_update_on_startup=false` | `OPENCODE_DISABLE_AUTOUPDATE=true` | `PI_SKIP_VERSION_CHECK=1` | 没见过启动时的升级提示 | `AGY_CLI_DISABLE_AUTO_UPDATE=1`（关掉后台自动更新） |
| 确认框 | 带编号，手机上能回答 | 带编号 | **不带编号**，按回车就是"允许一次"，手机可照画面按键 | 不要求确认 | 单选框写法 `3 (●) Yes, proceed`，编号不连续：按画面上的编号回答，手机上能答 | 还没实测（账号没通过资格检查），先靠它报告的 `blocked` 状态 |
| 只读审阅 | `--restricted`、`--strict-mcp-config`、只给读文件的工具 | 只读沙箱、关掉 MCP 和联网搜索、功能白名单 | 临时定义的 agent：工具先全关（`"*": false`），只开读文件、搜索的；写、运行命令、联网、项目外的目录一律拒绝 | `--tools read,grep,find,ls`，不连 MCP、不加载扩展和技能 | `--tools read_file,grep,list_dir`（只给这些）、`dontAsk`、关掉 MCP、子代理、联网搜索和记忆（实测写不了文件） | `--print` 加 plan 模式、`--sandbox`、不读斜杠命令，`--settings` 里拒绝写文件、命令、MCP、联网，不出副本（只在用户选它当审阅者时跑）；终端里当审阅者用 `--mode plan` |
| 钩子 | `SessionStart`、`PermissionRequest`、`StopFailure`、`Stop` / `UserPromptSubmit`（一轮的结束和开始）；`PreToolUse` / `PostToolUse`（只对 AskUserQuestion，终端里的表单） | 并进 `~/.codex/hooks.json` 并记下批准：`SessionStart`、`PermissionRequest`、`PreToolUse` / `PostToolUse`（只对 request_user_input） | 插件 `duolo-hooks.js`：会话、授权、出错、question 工具（终端里的表单） | 扩展 `duolo-hooks.js`：会话编号 | `~/.grok/hooks/duolo.json`：`SessionStart`、`StopFailure` | `~/.gemini/config/hooks.json` 里 Duolo 的一组：`SessionStart`、ask_permission 当授权 |
| 最低版本 | 不设（各功能有退路） | 0.136.0 | 不设 | 不设 | 1.0.0 | 1.1.0 |
| 聊天模式 | stream-json | app-server | ACP（`opencode acp`） | 原生 RPC（`pi --mode rpc`） | ACP（`grok agent stdio`） | ACP（`agy acp`，握手和新建会话实测通过） |

Antigravity 1.5.16 要注意的（实测，2026-11-29）：
- The CLI is installed separately from Antigravity and Antigravity IDE. Some old IDE launchers are also called
  `agy`. The plugin declares their paths under `[install].namesakes`.
- The releases checked on 2026-12-28 list `--mode plan` and `--mode accept-edits` from 1.1.0,
  `--mode auto` from 1.3.5, `--settings` from 1.4.10 and `agy acp` from 1.5.0.
- 一台电脑只有一个登录（系统钥匙串），换 `GEMINI_HOME` 隔离不了账号，所以不做多账号。
- 账号没通过 Antigravity 的资格检查时，启动后显示 "Eligibility check failed" 和验证链接，不会开始干活。
- 聊天模式（`agy acp`）的登录和终端里的分开（Orca 的文档这样写），聊天里没登录时要另外登录。

OpenCode 1.19.6 要注意的（实测）：
- 按 `PWD` 找项目（见上面"工作目录"）。
- 一个工具都不给的 agent 会一直卡着不回答，所以起名用的 agent 留了一个读文件的工具。
- 模型不回答时 `opencode run` 不报错，一直等（遇到过它的某个免费模型暂时不回答）；审阅最长等 30 分钟，可以随时停。
- 同一个仓库的 worktree 算同一个项目，`--continue` 会跨任务，所以只按编号恢复。
- 无界面运行时，要问用户的权限没人回答就会一直等，所以审阅、起名用的 agent 把要问的都改成拒绝。
- `--pure` 不启动外部插件，但项目里 `.opencode/plugins` 的文件还是会被读入，顶层的代码会执行一次（`session list` 也会）。

OpenCode 2.x 要注意的（2.0.0、2.1.0、2.3.1、2.6.7 实测）：
- 官方安装脚本和 Homebrew 装的是 2.x，npm 的 `opencode-ai` 还是 1.x，两种都要能用。命令都叫 `opencode`；`opencode2` 是测试版时期的名字。
- 终端界面不认 `--model`、`--agent`，`opencode run` 不认 `--pure`：不是忽略，是报错退出。所以终端里不能选模型、不能当审阅者
  （`models.until`、`start.review_until`），后台审阅照常。
- 默认连一个共用的后台服务，Duolo 设的环境变量传不进去：审阅会报 `Agent not found: "duolo-review"`。要带 `--standalone`。
- 1.x 的 `agent`、`tools`、`permission` 写法它还认，会换成新的规则；让审阅者写文件、运行命令，都没有工具可用，
  被审阅的项目自己的 `opencode.json` 里放开权限也没用。
- 没有代替 `--pure` 的参数。项目里 `.opencode/plugins` 的插件一启动就会运行，和权限无关，`OPENCODE_CONFIG_PROJECT_DISABLE=1`
  才不加载（项目里设的模型也跟着不用了）；用户自己的全局插件用 `"plugins": ["-*", "opencode.*"]` 关掉，但文件本身还是会被读入一次。

Grok 1.0.92 要注意的（实测）：
- Esc 打断不了，要 Ctrl+C（空闲时按一下什么也不做）；⌥↵ 和 Ctrl+J 都是换行。
- 默认的 auto-review 模式下，在工作目录里建文件、跑 `ls` 都不问；要联网之类才弹确认框。
- 第一次启动底部有"Help improve Grok [Opt out] [Opt in]"的提示，不挡输入，Duolo 不替用户选。
- 没有不留会话的参数：`grok -p`（审阅、起名）也会存会话，`summary.json` 里标着 `"session_kind": "headless"`，读对话时跳过。
- 确认框上按选项的数字键直接选中并执行，不用再按回车。

### 2026-12 新接的

最后验证：2026-12-06，macOS。参照 Orca 的接入（它的 `docs/site/content/docs/agents/*.mdx` 和源码），按用户多少的顺序接，
支持 ACP 的都接了聊天模式。除 Copilot 用 GitHub 账号外，都用 DeepSeek 的 API Key 跑过真实的对话
（`crates/duolo-chat/tests/` 里有录下来的 ACP 对话，`real_<id>` 测试可以用本机的 CLI 重跑）。

| | DeepSeek Harness | Hermes | Qwen Code | Kilo Code | goose | GitHub Copilot |
|---|---|---|---|---|---|---|
| 验证的版本 | dsh 0.4.0-rc.1、dsh-tui 0.22.2 | 0.23.6 | 0.29.5 | 7.8.40 | 1.62.0 | 1.0.121 |
| 终端里 | `dsh-tui --backend=dsh` | `hermes chat --tui`（全屏界面） | `qwen` | `kilo` | `goose session`（逐行的界面） | `copilot --no-auto-update` |
| 状态 | OSC 7501 | OSC 7501 | OSC 7501 | 认画面（它不报告） | OSC 7501 | OSC 7501 |
| 会话编号 | 从会话文件夹认（`~/.dsh/sessions/<目录>/<编号>/`） | Duolo 起名（`--continue <名字> --create-if-missing`） | Duolo 定（`--session-id`） | 用它的命令列出会话认（`session list --format json`） | 用它的命令列出会话认（`session list --format json`） | Duolo 定（`--session-id`） |
| 恢复会话 | `--resume <id>`，不知道时 `--continue` | 只按名字（`--resume`）：它的"最近一次"不分目录 | `--resume <id>`，不知道时 `--continue` | 只按编号（`--session <id>`） | 只按编号（`--resume --session-id`） | 只按编号（`--resume <id>`）：`--continue` 不分目录 |
| 对话记录 | 只认编号，不读内容 | 没读 | 读会话记录（`~/.qwen/projects/…/chats/<id>.jsonl`） | 没有（存在数据库里） | 没读 | 读事件记录（`~/.copilot/session-state/<id>/events.jsonl`，按第一条 `session.start` 事件里的 `context.cwd` 认目录） |
| 信任文件夹 | 不问 | 不问 | 不问 | 不问 | 不问 | `~/.copilot/config.json` 的 `trustedFolders`（或 `$COPILOT_HOME` 下），每个任务目录；文件开头的 `//` 注释原样留着 |
| 启动时的对话框 | 第一次启动的设置向导（登录、Key、语言）：认出来，不发消息 | 没有 | 没有 | 没有 | 第一次启动问要不要分享使用数据：认出来，不发消息 | 信任文件夹（已提前写好） |
| 确认框 | 带编号 | 带编号（双线框，`▸` 是光标） | 带编号 | 不带编号 | 不带编号，回车是"允许" | 带编号 |
| 权限怎么选 | 环境变量 `DSH_PERMISSION_MODE`（`[permissions.env]`） | `--yolo` | `--approval-mode` | `--auto` | 环境变量 `GOOSE_MODE` | `--allow-all` |
| 当审阅者（终端里） | `DSH_PERMISSION_MODE=read-only` | 不能（没有只读模式） | `--approval-mode plan` | `--agent plan` | `GOOSE_MODE=chat`（不给工具） | `--plan` |
| `[review]`、起名 | 只做审阅：headless 配置加只读沙箱、从不询问（实测运行命令、写文件都被沙箱拒绝） | 只做审阅：只给文件工具（`-t file`），没有只读模式（`may_write`） | 都做：plan 模式、只给读文件和搜索的工具（`--core-tools`）、不加载扩展和 MCP、不存会话 | 只做审阅：和 OpenCode 一样的临时只读 agent（`KILO_CONFIG_CONTENT`） | 只做审阅：`goose run`，只带 developer 扩展，没有只读模式（`may_write`） | 只做审阅：只给 `view,grep,glob`（`--available-tools`）、不连内置的 GitHub MCP；起名不做（每次都用掉账号的高级请求额度） |
| 最低版本（整体 / 聊天模式） | 0.17.0 / 官方 dsh 0.2.0 | 0.21.0 / 0.23.0 | 0.13.0 / 0.16.0 | 不设 | 不设 | 1.0.52 / 1.0.88 |
| 聊天模式 | ACP（官方的 `dsh --profile acp`，不经过 dsh-tui；只装了它或桌面客户端也能聊天），接回用 `session/resume`（不回放历史） | ACP（`hermes acp`） | ACP（`qwen --acp`） | ACP（`kilo acp`） | ACP（`goose acp`） | ACP（`copilot --acp`） |

要注意的（实测）：
- DeepSeek Harness 要 Node 24.9 以上；会话准备好之前回车会被吞（最多 24 秒），靠 `submit_retry` 再按。
- Hermes 在终端里用 Duolo 起的名字建会话（它的会话列表没有给程序读的格式，认不出编号），聊天模式只认编号，接不上：
  在终端里开始的对话不能切到聊天模式（`[chat].continues_terminal = false`，切换时说明原因，对话留在终端里），不会新开会话重发任务。
  goose 改为用它的会话列表认出真正的编号，终端、聊天模式都按编号接回。
  编号要启动几秒后才认得出来，在那之前不切到聊天模式（说明原因，对话留在终端里），免得新开会话重发任务；
  终端里永远认不出编号的（Antigravity）照旧由聊天模式接回这个目录里最近的一次（同一个非 Git 项目里同时开多个任务时可能接错，不处理）；
  但终端也只能按编号接回的（Cursor CLI）不切：聊天模式接不上时终端也接不回来，在关掉终端之前就说明原因，对话留在终端里。
- Hermes 的确认框即使 `--yolo` 也会问（危险命令、改 AGENTS.md 这类说明文件）。
- goose 加载扩展要 20 秒左右，第一句话等它报告空闲后再粘贴（`prompt = "paste"`）。
- Copilot 的账号和 `gh` 共用；ACP 的问能不能做有"允许一次 / 总是允许 / 拒绝"三项。

后来接的四个（三个子任务并行接的，同样用真实画面和真实的 ACP 对话做测试）：

| | Gemini CLI | Kimi Code | CodeBuddy Code | Cline |
|---|---|---|---|---|
| 验证的版本 | 0.72.0 | 2.9.0 | 2.189.0 | 3.0.75（npm 上的 3.0.76 缺 macOS arm64 的程序） |
| 状态 | 认画面（它不报告） | OSC 7501 | 认画面（它不报告） | 认画面（它不报告） |
| 会话编号 | Duolo 定（`--session-id`） | 用它的命令列出会话认（`session list --json`）：它不接受别人定的编号 | Duolo 定（`--session-id`） | 用它的命令列出会话认（`history --json`，时间是 RFC 3339） |
| 恢复会话 | `--resume <id>` | `--session <id>`，不知道时 `--continue` | `--resume <id>`，不知道时 `--continue` | 只按编号（`--id`） |
| 信任文件夹 | `~/.gemini/trustedFolders.json`（或 `$GEMINI_CLI_HOME` 下）记一条 `TRUST_FOLDER`；设了 `GEMINI_CLI_TRUSTED_FOLDERS_PATH` 时写那个文件；已有规则管到这个目录（包括用户设的 `DO_NOT_TRUST`）时不加，终端、聊天都读它 | `~/.kimi-code/workspace-trust/` 下每个目录一条记录；在 git worktree 里运行时它问的是主仓库，所以记主仓库 | `~/.codebuddy/settings.json` 的 `trustedDirectories` | 不问 |
| 升级提示 | 没见过 | `KIMI_CODE_NO_AUTO_UPDATE=1` | `DISABLE_AUTOUPDATER=1` | 没见过 |
| 权限怎么选 | `--approval-mode` | `--yolo`（有风险的才问）、`--auto`（都不问） | `--permission-mode` | `--auto-approve`（它的终端界面默认什么都不问，"先问"要明说） |
| 当审阅者（终端里） | `--approval-mode plan` | `--plan` | `--permission-mode plan` | `--plan` |
| 聊天模式 | ACP（`gemini --acp`） | ACP（`kimi acp`） | ACP（`codebuddy --acp`） | ACP（`cline --acp`），只认 Cline 自己的账号登录，API Key 不行 |

要注意的（实测）：
- Gemini CLI 测试时没用 Google 账号：用一个本地的转发程序把 Gemini API 转到 DeepSeek。用户第一次要登录 Google 或设 `GEMINI_API_KEY`。
  启动时的编号提示（tips）不是问题：编号列表要有光标或单选标记的那一项才算在问用户（`prompt.rs`）。
- Kimi Code 的确认框用 `▶` 标出当前选项；第一句话等它准备好后粘贴（`-p` 是跑一次就退出）。
- CodeBuddy 和文字同一次写进去的回车会变成换行，靠 `submit_delay_ms` 晚一点按；它的选项用 `>` 标出，确认框靠 `choosing` 的字样认。
  没登录时启动停在登录页（设了 `CODEBUDDY_API_KEY` 的除外）。
- Cline 聊天模式里没登录 Cline 账号时，这一轮会被拒（JSON-RPC 错误），聊天界面回到空闲并显示它说的原因。

Cursor（`cursor-agent acp`）、Droid（`droid exec --output-format acp`）、Kiro（`kiro-cli acp`）、Auggie（`auggie --acp`）、
Qoder（`qodercli --acp`）的聊天模式按 ACP Registry 给的命令接上了，`real_chat_commands` 的 ACP 握手都通过；还没登录，没跑过真实的对话
（要用户先登录：`cursor-agent login`、`droid` 里登录或 `FACTORY_API_KEY`、`kiro-cli login` 或 `KIRO_API_KEY`、`auggie auth login`、
`qodercli login`）。Autohand、Muse、Mistral Vibe 没接聊天模式，要用聊天就从 ACP Registry 加。Devin 3000.14 起接了聊天模式（`devin acp`）。

Cursor 的 ACP 断线后不重试（终端里会重试）：把 `\n\nError: RetriableError: …` 作为单独一块文字发出，然后照样返回 `end_turn`
（读 2026.12.23 的包核对的，没在真实断线时跑过）。协议里没有别的信号，所以只有这一处看它说的字：`[chat].connection_errors`
写明开头，只认这一轮最后、单独成块、空一行后只有一行的那段，模型自己写的话是一小段一小段来的，不会被当成它。只写确实是断线的几种：
`RetriableError` 里还有重试也没用的（`[internal] Failed to run step`）、答完了才报的（`WritableIterable is closed`）。
认出来就从对话里拿掉，等一会儿让它先检查做到哪里再接着做（`Link::waits_to_go_on`）；用户点停止就不再自动继续，这期间来的消息
（用户的、Duolo 自己的通知）和干活时一样排到后面。连着三次什么都没做成、或者一句话里一共续了十次，算这一轮失败。
等的时候换了进程（切到终端）由新进程接着做，退出了就把原因记进对话；新开的会话不带这句话。
它改了措辞就退回到只显示那行字。等它自己会重试或返回错误，就删掉这一条。

Devin CLI 3000.16.16 在测试机上启动后不输出任何东西（连 `--help` 也是），原因还没查清；3000.18.13 正常。
它的终端没有报告出错的钩子，所以额度用完自动换账号只在聊天模式里有：消息被拒的错误里有 `[chat].limit_messages` 写的话才算
（照 Orca 的代码，没在额度真的用完时跑过）。Muse 靠 `StopFailure` 钩子（照 Orca 的代码，没登录，未实测）。

### ZCode

最后验证：2026-12-28，macOS，zcode-app-cli 4.2.1-57。没有账号：装在隔离的目录里，模型用本地的模拟服务。

- 桌面版和命令行版同名：Windows 上是安装文件夹里的 `ZCode.exe`，Linux 的安装包把 `/usr/bin/zcode` 指到 `/opt/ZCode/zcode`，
  macOS 上是 `ZCode.app/Contents/MacOS/ZCode`（不在 PATH 里，只会在设置里被手动选中）。
  当成命令行启动时它只打开（或切到）自己的窗口，什么也不输出；窗口已经开着时约 4 秒后以 0 退出（2026-12-31，Windows，桌面版 4.2.4 实测）。写在 `[install].namesakes` 里跳过。
- 实测能用：发消息、确认框（`→` 光标的编号列表）、`--mode yolo/build/edit/guarded`、`--continue`（按目录）、`--resume sess_…`。
- 第一句话用 `--prompt=<文字>`：`-p` 后面的文字以 `-` 开头时会被当成参数。
- 钩子在 `~/.zcode` 的设置里，默认整个关着：Duolo 并进自己的钩子时会把 `hooks.enabled` 打开。用户自己写了钩子又关着的，不动它，
  也就没有钩子（打开会让用户关掉的那些跑起来）。
- 新版的登录信息加密，只有它自己能读：查额度要在设置 → AI 账号里填 API Key（旧版写在 `~/.zcode/cli/config.json` 里的直接用）。
  额度接口照 Orca，没用真实账号查过。

### TRAE CLI

最后验证：2026-12-23，macOS，0.225.0。没有 TRAE 账号：装在隔离的目录里，模型用本地的模拟服务（`[model_providers]`）。
它和 Codex 的参数、配置、会话记录一样，只是文件夹和文件名不同，所以声明照 Codex 写，读会话记录、信任、批准钩子用的是同一份代码。

| | TRAE CLI |
|---|---|
| 状态 | OSC 7501（不用先问就报告；确认框报 `blocked`） |
| 会话编号 | 钩子（`SessionStart`），没有时从会话记录里认。它的 `--session-id` 只是给会话起名，不是编号，不能用 |
| 恢复会话 | `resume <id>`，不知道时 `resume --last` |
| 信任文件夹 | `~/.trae/traecli.toml`（或 `$TRAE_HOME` 下），记主仓库，worktree 里不再问 |
| 升级提示 | `-c check_for_update_on_startup=false`（用 0.224.0 对比过：不带就在后台升级） |
| 启动时的对话框 | 第一次全屏启动的介绍页会扣住第一句话，用 `--no-alt-screen` 避开；没登录时停在登录页：认出来，不发消息 |
| 钩子 | 并进 `~/.trae/cli/hooks.json`，批准记在上一级的 `traecli.toml`（`approve_file`），哈希和 Codex 的算法一样：`SessionStart`、`PermissionRequest` |
| 只读审阅 | 和 Codex 一样的只读沙箱、关掉 MCP、功能白名单（实测运行命令、`Write` 工具写文件都被拒绝） |
| 聊天模式 | ACP（`traecli acp serve`），说明用 `-c developer_instructions=…` |

还没验证的：登录、真实模型的对话、额度用完时的报错、终端里的提问表单、Windows。没做多账号：不知道登录凭据是不是跟着 `TRAE_HOME` 走。
只设了 `TRAECLI_HOME`（没设 `TRAE_HOME`）时钩子装不到它读的地方，会话编号改从会话记录里认。

### 和 Orca 比

Orca 的 Agent 多（几十种），大多只是"在终端里启动"；Duolo 每接一种都要有真实的画面（空闲、确认框、忙）做成测试素材，
`conformance.rs` 检查每个插件认得出自己的画面、读得出自己的对话记录、产品名只出现在插件里。没装、没登录过的不内置。

## Agent 升级后怎么检查

1. `cargo test -p duolo-engine real_commands -- --ignored --nocapture`：用本机真实的 CLI 试一遍审阅和起名的参数。
2. 打开 Duolo 新建一个任务：不该停在任何对话框上，侧边栏的状态跟得上（运行中 / 等你确认 / 空闲）。
3. 审阅一次：结论里能看到具体的文件和行号（说明读到了改动）。Codex 的话，读不了文件多半是功能名变了，看 `codex features list`。
4. 关一个任务（目录删掉了）：`~/.claude.json` 里这个任务目录的那一项没了。
5. 有变化的话改插件的声明，更新上面这张表和日期。
