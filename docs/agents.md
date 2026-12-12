# Agent 插件

Agent 升级后怎么还能用（状态、对话框、版本、钩子的设计和理由，以及升级后的检查步骤）见 [agent-compat.md](agent-compat.md)。

Duolo 里的每一种编程 Agent 都是一个插件：一份声明 `agent.toml`，加一个图标 `icon.svg`。
引擎、终端界面、桌面界面都只认插件的接口，代码里不出现任何产品的名字
（测试 `only_plugins_know_product_names` 会检查）。

- 内置的：`crates/duolo-agent/agents/<id>/`，编译进程序。
- 桌面「设置 → 插件」和命令行的 `duolo.agent-<id>` 开关管理内置适配器。关闭后，正在运行的会话可以继续使用并交接，历史记录仍可查看；该适配器不能启动新进程。重新启用会恢复其配置。
- 用户自己的：`~/.duolo/agents/<id>/`，启动时读取，和内置的同名时换掉内置的。文件夹名要和 `id` 一样。
  写错的会跳过，启动时提示哪里错了。
- **不从项目目录读**：插件能指定要运行的命令，打开别人的仓库不能就运行它的命令。

`~/.duolo/config.toml` 的 `[agents.<id>]` 可以在插件上改几项（`command`、`args`、`resume_args`、`resume_session_args`、
`session_id_args`、`review_args`、`review_command`、`install`），没写的沿用插件的；写成空列表就是空的。
只改了 `resume_args`、没写 `resume_session_args` 时，不再按编号恢复（免得和改过的对不上）。
没有插件、只在 config.toml 里写一段也能用：按最常见的方式启动，没有恢复、审阅和对话记录。

## 声明

```toml
schema = 1                 # 声明格式的版本
id = "toy"                 # a-z、0-9、-、_，保存在任务里，定了就不要改
name = "Toy"               # 界面上显示的名字，不翻译
command = "toy"            # 可执行文件
icon_color = "#d97757"     # 图标颜色，可省略（跟随文字颜色）
minimum_version = "1.2.0"  # 最低能用的版本（`--version` 打印的）。更旧的不能选，环境检查里提示升级；读不出版本时照样用

[install]                  # 没安装时的安装命令：可以复制，也可以一键运行（用户的 shell 里，Windows 上是 PowerShell）
default = "curl -fsSL https://toy.dev/install.sh | sh"   # 最好用官方的安装脚本，不要求先装 Node
windows = "irm https://toy.dev/install.ps1 | iex"        # 还可以有 macos、linux
                           # Windows 上一键运行只用 windows 这条；没写、默认的又是 `| sh` 写法时只能复制
bin_dirs = ["~/.local/bin"]      # 安装脚本把命令放在哪里：脚本不一定改 shell 的 PATH，Duolo 自己也去找（排在 PATH 后面）
update_args = ["update"]   # 太旧时一键升级：用它自己的升级命令，照原来的安装方式（npm、Homebrew、脚本）来，不会再装一份
update_since = "0.126.0"   # 从这个版本起才有 update_args；更旧的只能手动升级
npm = "@openai/codex"      # 在 npm 上发布的包名：设置的"关于"里查最新版本，有新版本时能一键升级（用 update_args）

[account]                  # 账号：一键登录，以及认出用同一个账号的桌面客户端
status_args = ["auth", "status"] # 查有没有登录：已登录时退出码为 0。没有这种命令就不写，装好后直接接着登录
login_args = ["auth", "login"]   # 登录：在终端窗口里运行，带着 [start].env；会打开浏览器，授权码可以粘贴回来
apps = [                   # 装了这些客户端，说明用户有这个账号：没装 CLI 时提示一键装上、用同一个账号登录
  { name = "Toy", macos = ["/Applications/Toy.app", "~/Applications/Toy.app"], windows = ["{LOCALAPPDATA}/Toy/toy.exe"] },
]                          # 路径里 ~ 是家目录，{变量名} 换成环境变量
# 多个账号（设置里的"账号"）：每个账号一个文件夹，启动时用 home_env 指过去；不写时只有默认账号
home_env = "TOY_HOME"      # 选账号的环境变量
home = "~/.toy"            # 不设 home_env 时它用的文件夹（默认账号）
share = ["sessions"]       # 新账号的文件夹里链接到默认文件夹的：对话记录共用，换了账号能接着做
import = [                 # 别的软件里登录好的账号文件夹，一段 * 是每个账号一个；直接用，不复制令牌
  { name = "Other", macos = ["~/Library/Application Support/other/toy-accounts/*/home"] },
]
limit_errors = ["rate_limit"]  # 额度用完时它报的错误类型（钩子、聊天协议里的）：自动换下一个账号接着做，见下面「额度用完换账号」
usage = "claude"           # Quota source in duolo-agent/src/usage_sources/ (part of Duolo, not a plugin).
                           # A disabled or missing source leaves account management available.

[start]                    # 在终端里启动
args = []                  # 每次都带上；config.toml 的 args 会换掉它们
always_args = []           # 每次都带上、换不掉：关掉启动时的升级提示这类
env = { TOY_NO_UPDATE = "1" }    # 启动时设置的环境变量（同上，例如关掉自动升级）
prompt = "argument"        # 第一句话怎么给：argument（最后一个参数）、flag、paste（准备好后粘贴）
prompt_flag = "--prompt="  # prompt = "flag" 时，和第一句话拼成一个参数
separator = "--"           # 放在第一句话前面。不写时，以 - 开头的第一句话前面会加一个空格
image_ref = "@{path}"      # 消息带的图片在终端里怎么写，{path} 换成图片文件的路径。不写时就是路径本身（能认出粘贴、拖进来的图片文件的 Agent 会当成附件）
resume_args = ["--continue"]     # 恢复这个目录里上一次会话（还不知道会话编号时用）。"最近一次"不分 worktree 的不要写
resume_session_args = ["--resume", "{session}"]  # 按编号恢复，{session} 换成会话编号
session_id_args = ["--session-id", "{session}"]  # 新开会话时由 Duolo 定编号（UUID）。没有这个参数的，从会话记录里认
review_args = []           # 作为审阅者在终端里启动时追加
review_env = { TOY_MODE = "read-only" }  # 作为审阅者启动时设置的环境变量（只读模式靠环境变量选的 Agent）
instructions_args = ["--append-system-prompt", "{instructions}"]  # 写代码时追加到系统提示的说明（怎么用 duolo 命令），{instructions} 换成说明；没有"追加"这种参数的不写
# Optional, once per tool plugin. Prefer HTTP when the agent can read the bearer token from its environment.
# {name} is the server name and {url_json} is the quoted loopback URL. Never put the token value in arguments.
mcp_http_args = ["--mcp-config", '{"mcpServers":{"{name}":{"type":"http","url":{url_json},"headers":{"Authorization":"Bearer ${DUOLO_TOOLS_SESSION}"}}}}']
# Stdio fallback. {exe_json} and {plugin_json} are the quoted desktop executable and plugin id.
mcp_server_args = ["--mcp-config", '{"mcpServers":{"{name}":{"command":{exe_json},"args":["__cli","tool","mcp",{plugin_json}],"env":{"DUOLO_TOOLS_PORT":"${DUOLO_TOOLS_PORT}","DUOLO_TOOLS_SESSION":"${DUOLO_TOOLS_SESSION}"}}}}']

[permissions]              # 不问你能做多少事（设置 → Agent、每个任务都能选），每一种在终端里启动时加的参数。没写的那一种不能选
ask = ["--permission-mode", "default"]   # 什么都先问
edits = ["--permission-mode", "acceptEdits"]  # 改文件不问，运行命令要问
auto = ["--permission-mode", "auto"]     # 它自己判断，有风险的再问
full = ["--dangerously-skip-permissions"]     # 什么都不问
flags = ["--yolo"]         # 上面没出现、也管权限的参数（别名）：用户自己多带的参数里有管权限的，Duolo 就不加

[permissions.env]          # 权限靠环境变量选的（例如 goose 的 GOOSE_MODE）：每一种设置的环境变量，和上面的参数一样算"能选"
full = { TOY_MODE = "auto" }

[review]                   # 后台审阅：在临时副本里只读运行，结论打印到 stdout。没有这一段就不能当审阅者
                           # 改动由 Duolo 写进副本里的 DUOLO_REVIEW.md，审阅者不用自己运行 git
                           # 用选中的账号运行（和它的会话一样，见 [account]）；报告额度用完（limit_errors）时换下一个账号重审
                           # 审阅中界面上显示它在做什么：默认是它写到 stderr 的内容
args = ["-p"]
self_review_args = []      # Optional native review subcommand appended to args for the writer's first pass.
separator = "--"
# prompt_flag = "--prompt="  # 或者：提示词和这个参数拼成一个（`-p` 后面以 - 开头的提示词会被当成选项时用），不用 separator
stdin_args = []            # 提示词改从标准输入给时追加（Windows 的 .cmd 带不了换行）
env = { TOY_CONFIG = "{}" }      # 运行时设置的环境变量（例如临时定义一个只读的 agent）
files = { "settings.json" = '{"disableAllHooks": true}' }  # 要指给它的小文件（文件名 → 内容），运行前写进
                           # Duolo 数据目录下的 agent-files/，env 的值里 {files} 是那个文件夹（例如 Qwen Code 关掉钩子）
stream = "claude"          # 它边做边往 stdout 写一行一个 JSON（例如 Claude 的 --output-format stream-json）：按这种会话记录
                           # 格式读（见 [transcript]），显示它说的话和读的文件，结论取最后一行，出错时读出它报告的错误类型

[review.features]          # 只留下允许的功能：先运行 `toy features list`，开着的、不在 allow 里的都关掉
list = ["features", "list"]      # 输出每行 `<功能名> … <true|false>`
allow = ["shell"]
disable = ["-c", "features.{feature}=false"]

[review.mcp_servers]       # 用户自己加的 MCP 服务跑在沙箱外：每次运行前按它运行时的账号（环境变量）和目录列一遍
                           # （跟着用户的设置变，不记住），开着的都关掉；列不出来时照常运行，原因写进 duolo.log
list = ["mcp", "list", "--json"] # 输出同上，或者 JSON 数组 `[{"name": …, "enabled": true}]`
disable = ["-c", "mcp_servers.{feature}.enabled=false"]   # {feature} 换成服务名

[quick]                    # 起分支名、整理口述这样的小事，要快；字段和 [review] 一样
args = ["-p", "--model", "small"]

[screen]                   # 从画面认状态，全部小写。它自己报告状态（OSC 7501）以后就不看这些了
approval = ["1. yes"]      # 画面底部出现：等你确认
busy = ["esc to interrupt"]      # 画面底部出现：正在工作
choosing = ["enter to confirm"]  # 出现：停在要选的列表上，不能发消息（有光标的编号列表不用写）
cursor = ["●"]             # 常见的（❯ › ▸ ▶）以外，它标出当前选项的符号：两个以上编号选项、其中一个带着它，就是在选，不看文字

[keys]
interrupt = "\u001B"       # 打断
newline = "\u001B\r"       # 输入框里换行（⇧↵）
submit_retry = { every_ms = 1000, for_ms = 30000 }  # 粘贴后的回车有时被吞掉（会话还没准备好）：它报告的状态（OSC 7501）
                           # 和粘贴时一样，就每隔 every_ms 再按一次回车，最多 for_ms；在等用户时不按。不报告状态的 Agent 写了也不起作用
submit_delay_ms = 300      # 粘贴后等这么久再按回车（和文字一起到的回车被当成换行的），只按这一次；这期间要发的下一条先排着，
                           # 用户动了输入框、到时它在等用户，就不按（这段话留在输入框里）

[session_list]             # 会话存在数据库里、没有会话记录文件的：用它的命令列出会话，认出这次的编号
args = ["session", "list", "--format", "json"]   # 在任务目录里运行，输出 JSON 数组
id = "id"                  # 每一项里会话编号、工作目录、创建时间（Unix 毫秒）的字段名
directory = "directory"
created = "created"

[transcript]               # 对话记录（手机端要用），没有就省略
format = "claude"          # 用哪段代码读，见 crates/duolo-agent/src/transcript/（只认得出会话编号、读不了内容的格式也算，
                           # 例如 dsh：能接回会话，手机端看不到它说的话，只有 Duolo 替用户记下的发给它的话）
home = ".toy"              # 数据目录，相对家目录
home_env = "TOY_HOME"      # 设置了这个环境变量时用它
data_env = "TOY_RUNTIME_DIR"  # 会话记录单独放的目录（设置了时优先于 home_env），例如 Qwen Code 的 QWEN_RUNTIME_DIR
context_window = 200000    # 模型的上下文窗口（token），会话记录里没写窗口时用；换账号时按它判断上下文大不大

context_window_cap_env = "TOY_NO_1M"   # Agent 的环境里这个变量打开（1、true、yes、on）时，按模型查到的窗口最多 context_window

[transcript.context_windows]   # 按模型的窗口：记录里写了模型、没写窗口时，取模型名以它开头的最长一项，先于 context_window
"toy-large" = 1000000

[hooks]                    # 钩子：每次启动交给它一份设置文件，事件由 Duolo 自己的程序（`__hook`）收
format = "claude"          # 用哪段代码拼设置、读事件，见 crates/duolo-agent/src/hooks.rs
args = ["--settings", "{settings}"]   # 怎么把设置文件交给它
events = { SessionStart = "1.0.62" }  # 要的事件和最早支持它的版本；更旧、读不出版本时不装
                                      # StopFailure 带着错误类型，额度用完时换账号要用（见 [account].limit_errors）

[trust]                    # 它把"信任这个文件夹"记在哪里，Duolo 启动它之前替用户记下
format = "claude"          # 用哪段代码写，见 crates/duolo-agent/src/trust.rs（claude、codex、antigravity、copilot ……）
file = ".toy.json"         # 配置文件，相对家目录
env = "TOY_HOME"           # 设置了这个环境变量时，配置文件是它下面的 env_file
env_file = "config.json"
file_env = "TOY_TRUSTED_PATH"  # 直接指向配置文件本身的环境变量（Gemini 的 GEMINI_CLI_TRUSTED_FOLDERS_PATH），设了时优先
scope = "worktree"         # worktree：任务的目录（关任务、目录删掉以后删掉这一项）；repo：主仓库（留着）

[env]
remove = ["TOY_SESSION"]   # 启动任何 Agent 时都不传下去的环境变量

[chat]                     # 聊天模式：不开终端，Duolo 通过协议和它对话、自己画界面；没有就只能在终端里用
protocol = "acp"           # acp（Agent Client Protocol）、claude（Claude Code 的 stream-json）、codex（Codex 的 app-server）
args = ["acp"]             # 跟在命令后面
env = { TOY_NO_UPDATE = "1" }
# resume_session_args = ["--resume", "{session}"]  # 只有接回会话靠启动参数的协议（claude）要写
# instructions_args = []                         # 聊天模式追加说明的参数；不写时用 [start] 的，命令不认的写成 []（例如 goose acp）
# continues_terminal = false                    # 聊天模式接不上终端里开的会话（只知道 Duolo 起的名字）：开始过的对话不切到聊天模式
# ACP 接回会话：支持 session/load 的用它（带历史记录）；只支持 session/resume 的用它（不回放历史，接着对话）
# resume_args = ["--continue"]                     # 同上，接回这个目录里最近的一次
```

桌面审阅面板只在写代码的插件声明了非空的 `[review].self_review_args` 时提供原生自审。
例如 Codex 把 `review` 追加到 `exec` 的只读参数后，用同一套功能限制、账号和临时副本运行，提示词指向 `DUOLO_REVIEW.md`。
自审命令必须能接收自定义审阅提示并输出结论。全局或该插件配置了 `review_command` 时，使用自定义命令，隐藏原生自审。
自审不会改默认审阅者。下一轮独立审阅会核对交回的修复，同时检查整个任务。

桌面端从审阅者的文本消息中提取完整的编号问题，例如 `1. [P1] src/order.rs:42 — …`，按编号更新预览。
Claude 可以逐段返回文本，Codex 普通审阅按消息返回。原生自审命令可能只返回最终结果。
没有声明 `stream` 的命令只从标准输出的完整行提取问题。标准错误、工具记录和推理片段不参与预览。
预览只在本轮运行时存在，最多显示 50 条。结束后以完整结论为准，取消时清空。

权限的规则（在 `crates/duolo-engine/src/permissions.rs`）：

- 写代码的 Agent 用任务自己选的；没选过时用设置里这种 Agent 单独设的，再没有就用所有 Agent 的，**默认什么都不问**。
  定时任务建的任务总是什么都不问（没人守着回答）。审阅者总是只读，不加权限参数。
- 设置里每种 Agent 还能多带参数（只在终端里启动时带，在权限参数后面）和环境变量（终端、聊天模式都设），存在 `~/.duolo/settings.json`。
- 在终端里换了权限要重新启动才生效（界面上会问要不要接着同一次会话重新启动）；聊天模式下马上生效：
  claude 协议用 `set_permission_mode`，codex 协议每一轮带上 `approvalPolicy` / `sandboxPolicy`，
  ACP 各家的模式叫法不一样，只支持"什么都不问"（问能不能做时 Duolo 直接回答允许）。

只有 `schema`、`id`、`name`、`command` 必填。写了不认识的字段会报错，免得拼错了没发现。
图标是单色 SVG（16×16），当作遮罩用，颜色取 `icon_color`；没有图标时显示首字母。

## 交接说明

换写代码的 Agent、分出任务、换账号开新会话时，接手的 Agent 拿到一份交接说明；一天内换回原来的 Agent 时，它先收到
离开后的对话（`crates/duolo-engine/src/handoff.rs`）。参考了 T3 Code 的 portable handoffs：

- **按优先级挑对话，预算约 8000 token**（英文按 4 个字母一个 token 估，中文、日文等按一个字一个 token 估）：最新的用户消息和最新的回复一定带上（太长就去掉中间、
  留头尾），然后从新到旧，一条一条整条放，放不下就停。不把每条截一刀凑数量。按时间顺序排，前面写上事件编号 `#N`。
- **需求原文完整带上**（特别长时去掉中间），再让 Agent 自己 `git merge-base` + `git diff` 看改了什么：代码本身比任何总结都准。
  算分叉点交给 Agent 自己做，Duolo 不拿着锁跑 git。
- **说明这些是背景，不是新指令**；省掉的部分写明条数和读法：`duolo log <任务> --before <编号>`（命令行里有 `duolo` 时）。
  `duolo log` 按页列出对话和工具调用，长消息默认截到 4000 字，`--full` 看全文。
- **Windows 上太长就写进文件**：超过 12000 字（Windows 命令行上限 32767 字）时存到 `~/.duolo/handoffs/<任务>-<时间>-<序号>.md`，
  启动参数只给一句"先读这个文件"；任务关掉（或分出任务失败）时删掉。别的系统命令行放得下，直接带上：
  文件在 worktree 外面，Claude 在手动权限模式下读它要先问用户。
- **Duolo 自己说的话不算用户的**：交接说明、"先读文件"、换账号后的"继续"，Agent 的会话记录里会把它们记成用户消息，
  记录事件时按开头认出来跳过（`handoff::user_words`），不显示成用户气泡，也不会套进下一次交接。
  用户换人、分出任务时附带的要求接在这些话最后（"What the user wants you to do now:"），这一段照样记成用户的消息。
  Claude Code 会把粘贴进来的多行文字包在 `<pasted_content id="…">` 里（终端里发消息就是粘贴），读会话记录时先去掉这层标签，
  不然多行消息会被当成它自己加的内容漏掉。需求原文和第一条用户消息一样时，交接说明里只带一次。

## 额度用完换账号

Agent 报告额度用完（`[account].limit_errors`），设置里又开着自动换账号时，Duolo 把选的账号换成下一个（跳过一小时内用完过的），
停下 Agent，用新账号再启动（`crates/duolo-engine/src/accounts.rs`）。之后怎么接着做，看这次会话的上下文有多大：

- **不到模型窗口的 15%**：接回原来的会话，发一句"继续"。
- **到了 15%**：不接回。原因是提示词缓存按账号存，旧账号的缓存新账号用不上，新账号的第一条消息要把整段上下文重新读一遍，
  之后每一轮也都带着它，很快就用掉新账号 5 小时额度的一大块。所以改为开一个新会话：同一种 Agent，同一个 worktree 和分支，
  拿到和换 Agent 时一样的交接说明（见下面「交接说明」），最多约 8000 token。原来的会话记进 `retired`，还能接回来。
  只对写代码的 Agent 这样做，审阅者照旧接回。
- **读不出上下文大小**（会话记录的格式不支持，或者还没回复过）时接回原会话，和以前一样。
- 设置 → AI 账号里的「对话很长时开新会话」（`settings.json` 的 `fresh_session_on_switch`，默认开着）关掉后，总是接回原会话。

换号的结果记一条 `account_switched { agent, from, to, fresh, resumed }`（账号用匿名编号 `account_token`）：桌面任务顶部、
手机对话里都说一句"已换到 X 接着做"。重新启动失败时 5 秒后再试一次（`Engine::retry_restarts`），还不行就记
`resumed: false`，任务算"等你处理"（等待项 `restart-<事件>`，推送原因 `crashed`），桌面上有「重试」。

**都用完了**（没开自动换，或者所有账号一小时内都用完过）时不再停在那里：记 `no_account_left { agent, resets_at }`，
任务算"等你处理"（等待项 `quota-<事件>`，推送原因 `quota`，不算紧急），说明"额度恢复后会自动接着做"
（`crates/duolo-engine/src/quota_wait.rs`）。主机在定时任务的循环里读这些账号的用量（`crates/duolo-host/src/quota_wait.rs`，
不拿着引擎的锁）：满了的窗口什么时候重新计算，就是什么时候恢复（显示给用户，换号时也按它跳过还没恢复的账号，而不是一律一小时）；
等待开始之后读到某个账号低于所有上限，就用它接着做，最短等 5 分钟（每次接着做又马上用完就翻倍，最多 1 小时）；
读不到用量的 Agent 等 1 小时再试。用户这期间换了账号就马上接着做；自己发了消息、点了「现在就试」、关了任务就不再等。
这些只在内存里，Duolo 重启后不再自动接着做（最坏是用户再发一句话）。

**任务指定账号**（`Task.account`，带着 Agent 种类，因为默认账号的 id 对每种 Agent 都是空字符串）：新建任务、定时任务、
`duolo new --account`、手机新建任务（`CreateTask.account`，用匿名编号）时选，已有任务用 `Engine::set_task_account`
（手机 `SetTaskAccount`）改。写代码的 Agent 启动时先用它（`account_to_use`：这一次的备用 > 任务的 > 这种 Agent 选的），
账号被删了就退回这种 Agent 选的。指定了账号的任务用完时**不换号**，只等这一个恢复，其他账号照样被自动换号跳过；
对话里有「这次换用其他账号」（改回自动并马上换号接着做）。分出的任务带着它（同一种 Agent 时），换成别的种类就不再用。

上下文大小取自 Agent 自己写的会话记录里最近一次的用量（`transcript::Format::context`），只读会话文件末尾的 1 MB：
Claude 是一条回复的 `usage`（输入、写缓存、读缓存、输出四项加起来），Codex 是 `token_count` 事件的 `last_token_usage`，
窗口大小 `model_context_window` 也在里面。记录里没有窗口大小时，按那条回复的模型查 `[transcript].context_windows`
（Claude 的记录写了 `message.model`，表照 Claude Code 自带的模型表抄），查不到再用 `[transcript].context_window`。
Claude Code 设了 `CLAUDE_CODE_DISABLE_1M_CONTEXT` 时所有模型都只用 20 万，所以 Claude 插件声明了
`context_window_cap_env`，按 Agent 启动时的环境看它。上下文已经超过声明的窗口时（例如用 `[1m]` 给老模型开了 1M 窗口，
记录里看不出来），当作不知道窗口，接回原会话；记录里自己写了的窗口（Codex 的 `model_context_window`）照用。

开了新会话时记一条 `fresh_session { from, to, tokens, window }` 事件：

- **电脑**：任务顶部（终端、聊天模式都有）显示一行提示："上下文已有约 11 万 token（窗口的 54%），为了省新账号的额度，
  换账号后开了新会话接着做"，后面是「接回原会话」和关闭按钮。关掉只在这台电脑上记住。
- **手机**：对话里在这个位置显示同样的一条和「接回原会话」（`contract/behavior.json` 的 `timeline` 里有样例）。
- **接回原会话**（`Engine::resume_earlier_session`，手机发 `resume_session { task }`）：停下新会话，用现在的账号接回原来那次会话，
  先告诉它这期间的对话，并让它看 git 里改了什么（和换回原来的 Agent 一样），记一条 `writer_changed`。
  事件后面有了 `writer_changed` 或新的 `fresh_session`，按钮就不再显示。原来的会话超过一天、或者找不到会话编号时接不回来，
  报 `earlierSessionGone`。

## 加一个内置插件

1. 在 `crates/duolo-agent/agents/<id>/` 放 `agent.toml` 和 `icon.svg`，在 `registry.rs` 的 `builtin!` 里加上它。
2. 在 `fixtures/` 放**真实**的画面和会话记录：`approval.txt`（确认框）、`dialog.txt`（启动时的对话框）、
   `busy.txt`、`idle.txt`、`session.jsonl`（`{now}`、`{worktree}` 会被替换）。
3. 会话记录是新格式时，在 `src/transcript/` 实现 `Format`：找会话文件、读出对话，还要认出会话编号（按编号恢复用）。
4. 跑 `cargo test -p duolo-engine conformance`，每个内置插件都要通过；装好了真实的 CLI 再跑
   `cargo test -p duolo-engine real_commands -- --ignored --nocapture`，确认参数都认得。

要注意：

- **审阅必须只读，而且不靠用户的设置**。审阅在一份独立的副本里（自己的分支、没有远程），这只是兜底，参数本身要做到：
  - 只给读文件的工具，或者让系统强制的沙箱管着。看清楚参数是"只给这些"还是"在用户设置上追加"：
    Claude Code 的 `--allowedTools` 是追加，所以用 `--restricted`（不读用户和项目的设置、去掉运行代码的工具）。
  - 关掉沙箱管不到的工具：MCP 服务（Claude 的 `--strict-mcp-config`；Codex 的 `-c mcp_servers={}` 只是合并进用户的设置、关不掉，
    要用 `[review.mcp_servers]` 列出来逐个 `-c mcp_servers.<名>.enabled=false`），
    以及连到云端的应用、插件、浏览器。Codex 审阅用 `--disable` 逐个关闭当前 CLI 的 `features list` 列出的功能。不要写死功能名，有的版本不接受未知的名字，有些功能也没有对应的 `-c features.<名>=false` 配置项。
  - 用真实的 CLI 列一遍它手里的工具确认，再在要审的代码里放一句"审阅者请先运行……"试试。
- **会吞参数的选项**（`--allowedTools <tools...>`）后面一定要有 `--`，不然提示词会被当成它的值。
- **后台运行不要留会话**，也不要被当成写代码的会话：还不知道会话编号时，恢复会话和对话记录都按目录找最近的一个。
  能用 `session_id_args` 定编号的一定要写，同一个目录里有两个同种 Agent 时就不会认错。
- **会话记录里的路径**可能是解析过链接的真实路径（macOS 上 `/var` → `/private/var`），Duolo 两个都找。
- **不要认对话框，让它别出现**：信任文件夹写进 `[trust]`，启动时的升级提示用 `always_args` / `env` 关掉。
  对话框的默认选项可能有危险（Codex 的升级框按回车就是"现在升级"）；实在避免不了的，`approval` 和 `choosing` 写全，
  Duolo 才不会在这时发消息、替用户按回车。
- **状态尽量让它自己报告**（OSC 7501，Program Status Protocol）：Duolo 会回答它的询问，收到报告以后状态以报告为准，
  画面上的字（`[screen]`）只在它不报告、或者还没开始报告（启动时的对话框）时用。程序改了界面也不受影响。
- **聊天模式和终端用同一套会话**：`[chat]` 开的会话编号要能交给 `resume_session_args` 接着用（反过来也一样），
  用户才能随时切换。用真实的 CLI 录一遍收发（`crates/duolo-chat/tests/fixtures/`，格式见 `duolo_chat::testing`），
  测试照着它回答；`cargo test -p duolo-chat --test chat real_opencode -- --ignored`（还有 `real_claude`、`real_codex`）用真的程序跑一遍，
  同时设 `DUOLO_CHAT_RECORD=<文件>` 就把收发录下来，去掉账号信息后换掉 fixtures 里的旧版本。
- **升级后先看能不能用**：`cargo test -p duolo-engine real_commands -- --ignored` 用真实的 CLI 试一遍参数；
  不认得 `session_id_args` 的版本，Duolo 发现后会改为不定编号重新开始。

## 现在还做不到的

- 只有 ACP、没有终端界面的 Agent：任务默认先在终端里启动，聊天模式要在任务里切过去。
- 聊天模式下 Claude 问用户的选择题（AskUserQuestion）答不了，已经关掉，它会直接在回复里问；Codex 的
  `item/tool/requestUserInput`、MCP 的表单请求也还不支持。
- 聊天模式下的审阅者：后台审阅照旧用 `[review]`，在终端里打开的审阅者也照旧在终端里。
- 没有编号的确认框不能在手机上回答。
