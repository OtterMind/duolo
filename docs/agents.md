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
没有插件、只在 config.toml 里写一段也能用：按最常见的方式启动，没有恢复和对话记录；审阅用后台终端（见下面「审阅」）。

**设置里添加**（「设置 → Agent → 添加 Agent」，`duolo_agent::custom`）：用户填名字、命令（程序加参数，引号里的空格算一个参数）、
第一句话怎么给（`paste` / `argument` / `flag` 加选项）和"什么都不问"的参数，Duolo 写成 `~/.duolo/agents/<id>/agent.toml`
（带 `added_in_settings = true`），马上重新读插件（`Engine::add_agent`），不用重启。id 由名字来，
和已有的 Agent（包括内置的）重名时加 `-2`，不会顶掉别的。只有带这个字段的能在设置里移除：文件夹移到 `~/.duolo/agents/.removed/`，
不删；用过它的任务记录还在，显示它的 id，这个 id 也不再分给新加的 Agent（免得旧任务和设置接到别的 Agent 上）。
移除只认注册表里标着是这样添加的 id（`Plugin::is_custom`，id 是一段，不是路径）；正在聊天的照常聊完，仍显示为聊天模式。
连着远程主机时，添加、移除、ACP Registry 都可以对那台主机做（主机命令 `agent_plugins`、`add_agent`、`remove_agent`、
`acp_registry`、`add_acp_agent`，写进主机的 `~/.duolo/agents`、下载主机那个系统的版本）。远程项目新建任务、换 Agent 时，
列的是那台主机上的 Agent 和它在主机上的检查结果（`agent_checks`）；一键安装和登录只在本机做，主机上的只给出命令。

**One-click install** reads only the plugin's `[install]` (docs/design/agent-auto-setup.md): when the command is just
`npm install -g <packages>`, Duolo asks npm for the packages' `engines.node` before running it, and when the user's Node
is missing or too old, says which Node it needs instead of running npm. Duolo installs no Node of its own (neither do
Orca and T3 Code), so prefer the vendor's native installer where there is one: it needs no Node. A plugin never writes
the Node it needs: npm says. A plugin that has a PowerShell installer writes `windows = …`; a default using Homebrew or piping to `sh` or
`bash` is unavailable on Windows for both copy and one-click install.
还可以填一条 **ACP 命令**（`[chat]`，聊天模式用）；只填 ACP 命令、不填终端命令的是"只有聊天模式"的 Agent（`[chat].only`）。
两种都填的，Duolo 不知道它两边的会话：聊天模式里开始过的对话不切回终端（`UserError::TerminalCannotContinue`，终端会从头开始、重发需求），
终端里开始过的也不切到聊天模式（写上 `[chat].continues_terminal = false`，在关掉终端之前就说明原因）。

**任何 ACP Agent**（学 T3 Code）：「设置 → Agent → 浏览 ACP Registry」列出
[ACP Registry](https://agentclientprotocol.com/get-started/registry)（`cdn.agentclientprotocol.com/registry/v1/latest/registry.json`）
里的 Agent，点"添加"就加成一个只有聊天模式的 Agent（`duolo_engine::acp_registry`，联网和下载不拿引擎的锁，`ops::add_acp_agent`）：
有这个系统的自带程序（`.tar.gz`、`.zip` 或程序本身）就下载到 `~/.duolo/acp/<id>/<版本>/`，有 SHA-256 时核对，解压时不许出这个文件夹、
总共不超过 4 GiB，程序（包括它链接到的）也不许出这个文件夹；用不了的报 `UserError::AcpBadBuild`；
没有就用 `npx -y <包>` / `uvx <包>`（要装好 Node.js / uv）；图标只从 Registry 自己的域名取。插件的 `[chat].registry` 写着它在
Registry 里的 id，列表里显示"已经有了"，不再重复添加；内置的 Agent 也写了（Gemini CLI 是 `gemini`，Cursor CLI 是 `cursor`……）。
`ACP_AGENT=<id> cargo test -p duolo-engine a_live_agent -- --ignored` 真的下载一个、让它回答 ACP 握手（vtcode、crow-cli、kilo、pi-acp 试过）。

**要先登录的 ACP Agent**：开会话或者一轮对话被拒、错误码是 ACP 的 `auth_required`（-32000）时，聊天的出错框里列出它在 `initialize`
的 `authMethods` 里给的登录方式（`duolo_chat::Login`，名字用它自己的说法）。在终端里登录的（`type: "terminal"` 是它自己的命令加
`args`，pi-acp 这样；`_meta["terminal-auth"]` 写了命令的用那条，Copilot 这样）在安装 / 登录用的那个终端窗口里运行（`chatLogin` 这一步，
带着聊天模式启动时的环境变量），结束后只有发起登录的那个任务的聊天接着原来的会话重新开始（`Engine::chat_sign_in`，一轮对话被拒、
进程还空闲着时也重开）；其余的由 Agent 自己登录：带着 `authenticate` 重新开始，常常是打开浏览器（Gemini 的"Log in with Google"、
Droid 的配对码）。接回旧会话（`session/load`、`session/resume`、`session/list`）被拒为要登录时也一样，不当成接不上。等登录的任务
显示为"需要你"，不算崩溃；新的一轮开始时之前的登录方式就不再显示。远程任务的终端登录要在那台电脑上做（设置窗口的终端是本机的），
界面只给"已登录，重新开始"。只认协议里的字段，不从说明文字里认命令。

## 两档支持

学 Orca（"任何 CLI Agent"）的做法：终端本身对谁都能用，内置清单分档，加一种很便宜。

- **完整支持**：有真实画面的 `fixtures/`、会话记录或会话列表、钩子、信任文件夹、聊天模式、审阅……前 17 种（claude 到 trae）。
- **基础支持**：只声明安装、启动（`always_args` 关掉启动时会抢第一句话的问题）、第一句话怎么给、权限参数，有的还有按目录恢复和
  追加说明。不写 `[screen]`（用通用的字），也就不要 `fixtures/`；conformance 只查声明了的（恢复、按编号恢复、画面）。
  状态靠 OSC 7501、终端标题里的转圈（见 [agent-compat.md](agent-compat.md)）或者最近有没有输出。
  Cursor CLI、Droid、Kiro、Qoder、Auggie、OpenClaw 用真实的 CLI 启动过（带着 Duolo 拼的参数，停在登录上）；
  其余的照官方文档和 Orca 的清单写，插件开头注明"not yet run against a real install"，装上以后按下面「加一个内置插件」核对再往上加。
  ZCode 装的是 npm 上的 `zcode-app-cli`（非官方的命令行客户端，带着 ZCode 自己的运行时），用本地的模拟模型跑过，没登录过真实账号。
- 新任务选 Agent 时，没装的超过 4 个就先收起（"还有 N 个未安装"），一个都没装时全部列出。

## 声明

```toml
schema = 1                 # 声明格式的版本
id = "toy"                 # a-z、0-9、-、_，保存在任务里，定了就不要改
name = "Toy"               # 界面上显示的名字，不翻译
command = "toy"            # 可执行文件
icon_color = "#d97757"     # 图标颜色，可省略（跟随文字颜色）
minimum_version = "1.2.0"  # Oldest release that supports the required terminal arguments. Set later requirements on each feature.
added_in_settings = false  # 设置里添加的 Agent 才写 true：只有这样的能在设置里移除。自己写的插件不用写

[install]                  # 没安装时的安装命令：可以复制，也可以一键运行（用户的 shell 里，Windows 上是 PowerShell）
default = "curl -fsSL https://toy.dev/install.sh | sh"   # 最好用官方的安装脚本，不要求先装 Node
windows = "irm https://toy.dev/install.ps1 | iex"        # 还可以有 macos、linux
                           # Windows 上一键运行只用 windows 这条；没写、默认的又是 `| sh` 写法时只能复制
bin_dirs = ["~/.local/bin", "{LOCALAPPDATA}/Toy/bin"]  # 安装脚本把命令放在哪里：脚本不一定改 shell 的 PATH，Duolo 自己也去找（排在 PATH 后面）；`{变量名}` 换成环境变量，没有这个变量的系统上跳过
namesakes = ["/Toy Editor.app/Contents/Resources/app/bin/"]  # Skip unrelated executables, symlinks and launchers matching these path fragments (case insensitive).
version_args = ["--no-auto-update", "--version"]  # Optional. Must exit successfully. Include flags needed to query the same release the task will run.
bundled = ["/Applications/Toy.app/Contents/Resources/toy", "{package:Toy.Desktop_8wekyb3d8bbwe}/app/toy.exe"]  # 桌面客户端里自带的这个命令（完整路径）：用户自己没装时才用，装了客户端就不用另装；只用来找这一个命令，不加进 PATH；`{package:包系列名}` 是微软商店应用的安装位置
update_args = ["update"]   # 太旧时一键升级：用它自己的升级命令，照原来的安装方式（npm、Homebrew、脚本）来，不会再装一份
update_since = "0.126.0"   # 从这个版本起才有 update_args；更旧的只能手动升级
# update_reinstalls = true # Instead of update_args: one-click update runs the install command again (after the same Node check), for an agent whose own updater needs what users may not have
npm = "@openai/codex"      # Package name on npm: Duolo looks up its newest release twice a day (and in Settings → About); with update_args, the sidebar update button offers it
# matching = { package = "toy-core", with = "toy-tui", peer = "toy-agent" }  # Two npm packages of the command released apart: one-click install and update put in the newest `package` that `with` declares in its peerDependencies (under `peer`, or `package` itself), up to `package`'s latest; the version written in the command is for copying and for when npm can't be asked
# copy = { package_json = ["{TOY_HOME}/copy/package.json", "~/.toy/copy/package.json"], update = ["toy", "plugin", "add", "toy-tui@{version}"] }  # The program runs from a copy of its package that the command doesn't reach: after a one-click install or update, a copy older than the installed version (`<command> --version`) is updated with this
# needs = [{ command = "pnpm", package = "pnpm@latest-11", minimum_version = "10.0.0" }]  # Other commands it can't run without. One-click install and update add `package` to the `npm install -g` when the command is missing; one the user has is left alone, and when it is older than `minimum_version` they are told before anything is installed
# part = "toy-core"        # Another command of the same product that isn't enough for Duolo: when only it is found, the lists say what is still missing instead of "Not installed"

[account]                  # 账号：一键登录，以及认出用同一个账号的桌面客户端
status_args = ["auth", "status"] # 查有没有登录：已登录时退出码为 0。没有这种命令就不写，装好后直接接着登录
status_since = "2.1.41"  # Optional. Skip the probe for older or unknown versions that may treat its arguments as a prompt.
login_args = ["auth", "login"]   # 登录：在终端窗口里运行，带着 [start].env；会打开浏览器，授权码可以粘贴回来
# login_since = "1.2.0"    # The first version with status_args, login_args and logout_args; an older or unknown one isn't run with them
# login_command = "/login" # Instead of login_args, when it signs in only from its own interface: the sign-in window starts it and says to type this
apps = [                   # 装了这些客户端，说明用户有这个账号：没装 CLI 时提示一键装上、用同一个账号登录
  { name = "Toy", macos = ["/Applications/Toy.app", "~/Applications/Toy.app"], windows = ["{LOCALAPPDATA}/Toy/toy.exe"] },
]                          # 路径里 ~ 是家目录，{变量名} 换成环境变量
# 多个账号（设置里的"账号"）：每个账号一个文件夹，启动时用 home_env 指过去；不写时只有默认账号
home_env = "TOY_HOME"      # 选账号的环境变量
home = "~/.toy"            # 不设 home_env 时它用的文件夹（默认账号）
share = ["sessions/"]      # 新账号的文件夹里链接到默认文件夹的：对话记录共用，换了账号能接着做
# share_named = { file = "config.toml", keys = ["model_catalog_json"] }   # Files that shared TOML config names at these keys (`agents.*.config_file` for one in a table) by a relative path: linked too, before each run, never what is in `sign_in`. Codex declares this
# sign_in = ["auth.json"]   # Files or folders that hold a sign-in and nothing the user would miss: deleted when the account is removed; the rest of its folder is kept
# logout_args = ["auth", "logout"]  # Signs out without asking, run as an account being removed: for a sign-in in the system's credential store. Only when it leaves other accounts signed in. An agent with several accounts declares sign_in, logout_args or both
# home_args = ["--home", "{home}"]  # For an agent that takes the folder as an option: right after its command on every run as another account
# home_vars = { TOY_TOKEN_FILE = "1" } # More variables on those runs (keep the sign-in in the folder, not in the system's credential store); `{home}` is its folder, `{default}` the default account's
# shared_vars = { TOY_DB = "{default}/toy.db" }   # More of them: where the default account's conversations are, when links (share) can't share them
# own_sessions_since = "2.0.0"   # From this version on each account keeps its own conversations ("0.0.0": always): own_vars instead of shared_vars, and switching starts a new session with a handoff
# own_vars = { TOY_STATE = "{home}/state" }
# not_windows = true       # The folder can't be moved on Windows: only the default account there
# login_file = { file = "auth.json", key = "user", name_file = "who.json", name = "/email" }  # optional = true: it has other ways to sign in too
                           # Without status_args: the file (or folder of files) in the account's folder that says it is signed in, and where who it is stands
import = [                 # 别的软件里登录好的账号文件夹，一段 * 是每个账号一个；直接用，不复制令牌
  { name = "Other", macos = ["~/Library/Application Support/other/toy-accounts/*/home"], chosen = "activeToyAccountId" },
]                          # chosen (optional): that app's setting naming the account in use (the `*`), for moving over from it
limit_errors = ["rate_limit"]  # 额度用完时它报的错误类型（钩子、聊天协议里的）：自动换下一个账号接着做，见下面「额度用完换账号」
# checks_usage = true      # Its failures don't say why: after one, the account's usage (`usage`) is read, and a window at its limit counts as run out
# reset_command = "/limits"   # Its usage-limit resets are used in the agent itself: Duolo opens it as the account with this as the first message, and the user picks and confirms there
# reset_page = "https://toy.example/usage"   # The provider's own page for them, offered beside it
# sign_in_errors = ["authentication_failed"]   # The kinds of error it reports when the account's sign-in expired: switched the same way, but it never waits for this account to come back
# own_key = { vars = ["TOY_API_KEY"], settings = "settings.json", setting = "keyCommand", folder_settings = [".toy/settings.json"], declined = { var = "TOY_API_KEY", file = ".toy.json", list = "/keys/declined" } }   # With one of `vars` set (in its environment, or in `env` of `settings` in the account's folder), or `setting` in that file, or either in a `folder_settings` file of the folder it runs in, it runs on the user's own key, unless `list` (a JSON pointer) in `file` has the end of the one in `var`, which the user declined when it asked in the terminal: a `sign_in_errors` error is then about that key, and nothing is switched
usage = "claude"           # Quota source in duolo-agent/src/usage_sources/ (part of Duolo, not a plugin).
# usage_keys = [{ env = "TOY_API_KEY", kind = "api_key" }]   # Values the user can save in Settings → AI accounts when the sign-in doesn't let the source read the quota (api_key, cookie, group, workspace, region), see "Values for reading usage"
own_provider = { file = "config.toml", key = "model_provider", builtin = ["openai"] }
                           # A model provider of the user's own in the account folder's config (API key in an env var):
                           # counts as signed in, status_args is not run. Codex declares this.
                           # A disabled or missing source leaves account management available.

[start]                    # 在终端里启动
args = []                  # 每次都带上；config.toml 的 args 会换掉它们
always_args = []           # 每次都带上、换不掉：关掉启动时的升级提示这类
env = { TOY_NO_UPDATE = "1" }    # 启动时设置的环境变量（同上，例如关掉自动升级）
prompt = "argument"        # 第一句话怎么给：argument（最后一个参数）、flag、paste（准备好后粘贴）
prompt_flag = "--prompt="  # prompt = "flag" 时，和第一句话拼成一个参数
separator = "--"           # 放在第一句话前面。不写时，以 - 开头的第一句话前面会加一个空格
image_ref = "@{path}"      # 消息带的图片在终端里怎么写，{path} 换成图片文件的路径。不写时就是路径本身（能认出粘贴、拖进来的图片文件的 Agent 会当成附件）
# If the final output contains a listed phrase, count the failure under that reason without sending an alert.
# These matches only affect error reports.
# exit_reasons = { network = ["Failed to load cloud config bundle"], config = ["loading config.toml"] }
resume_args = ["--continue"]     # 恢复这个目录里上一次会话（还不知道会话编号时用）。"最近一次"不分 worktree 的不要写
resume_session_args = ["--resume", "{session}"]  # 按编号恢复，{session} 换成会话编号
resume_creates_session = false                   # 恢复参数在会话不存在时会静默新建会话时设为 true，导入任务启动前会校验原记录还在
session_id_args = ["--session-id", "{session}"]  # 新开会话时由 Duolo 定编号（UUID）。没有这个参数的，从会话记录里认
review_args = []           # Added when started as a reviewer in the terminal.
# review_until = "2.0.0"   # From this version on the terminal takes no review_args (OpenCode 2's TUI): not offered as a reviewer there
review_env = { TOY_MODE = "read-only" }  # 作为审阅者启动时设置的环境变量（只读模式靠环境变量选的 Agent）
instructions_args = ["--append-system-prompt", "{instructions}"]  # 写代码时追加到系统提示的说明（怎么用 duolo 命令），{instructions} 换成说明，{instructions_json} 换成加了引号的 JSON 字符串（Codex 的 -c 要 TOML 值）；没有"追加"这种参数的不写
instructions_by_file = { args = ["--append-system-prompt-file", "{file}"], since = "2.1.40" }  # 从哪个版本起能从文件里读这段说明：Duolo 写好文件，命令行只传路径。要先有 instructions_args，版本不够、用户自己带了这个选项时仍用它。写之前用真的 Agent 在终端和聊天模式里都试过
instructions_file = "AGENTS.md"  # 它自己会读的工作目录里的说明文件（可以带子目录，如 .kimi-code/AGENTS.md）。没有 instructions_args 时，Duolo 只在自己的文件夹（Duolo Bot 的）里把说明写进去
instructions_file_text = "---\nalwaysApply: true\n---\n{instructions}"  # 文件要自己的开头时（Cursor 规则的 front matter）；不写就是说明本身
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
since = { auto = "1.3.5" }  # Hide this permission level on older versions.
flags = ["--yolo"]         # 上面没出现、也管权限的参数（别名）：用户自己多带的参数里有管权限的，Duolo 就不加

[permissions.env]          # 权限靠环境变量选的（例如 goose 的 GOOSE_MODE）：每一种设置的环境变量，和上面的参数一样算"能选"
full = { TOY_MODE = "auto" }

[review]                   # Background review: runs read-only in a temporary copy and prints its conclusion to stdout. An agent
                           # without this section can review too, see 「审阅」.
                           # Duolo writes the changes into DUOLO_REVIEW.md in the copy, so the reviewer needn't run git.
                           # It runs as the chosen account (as its sessions do, see [account]). When it says that usage ran
                           # out (limit_errors) or the sign-in expired (sign_in_errors), it runs again as the next account.
                           # While it reviews, the UI shows what it is doing: by default, what it writes to stderr.
# command = "toy-core"     # The program to run when it is not the agent's command; the versions here are then its own
# minimum_version = "1.4.10"  # Optional for [review] and [quick]. Older versions skip this command.
args = ["-p"]
args_since = { "--restricted" = "2.1.248" }  # args 里从某个版本起才有的参数：装的版本更旧时不加（加了它会拒绝运行），读不出版本时照加
# args_until = { "--pure" = "2.0.0" }  # Arguments in args that versions from this one on no longer take: left out for them, and when the version can't be read
self_review_args = []      # Optional native review subcommand appended to args for the writer's first pass.
separator = "--"
# prompt_flag = "--prompt="  # 或者：提示词和这个参数拼成一个（`-p` 后面以 - 开头的提示词会被当成选项时用），不用 separator
stdin_args = []            # 提示词改从标准输入给时追加（Windows 的 .cmd 带不了换行）
env = { TOY_CONFIG = "{}" }      # 运行时设置的环境变量（例如临时定义一个只读的 agent）
files = { "settings.json" = '{"disableAllHooks": true}' }  # 要指给它的小文件（文件名 → 内容），运行前写进
                           # Duolo 数据目录下的 agent-files/，env 的值和 args 里 {files} 是那个文件夹（例如 Qwen Code 关掉钩子、
                           # Kimi Code 的只读 agent 文件）
settings_env = "settings.json"  # 账号配置文件夹里这个 JSON 文件的 `env` 设成运行时的环境变量：参数不读用户设置时（Claude 的
                           # `--restricted`），第三方中转的地址和密钥（cc-switch 写在这里）照样带上，不然报没登录
stream = "claude"          # 它边做边往 stdout 写一行一个 JSON（例如 Claude 的 --output-format stream-json）：按这种会话记录
                           # 格式读（见 [transcript]），显示它说的话和读的文件，结论取最后一行，出错时读出它报告的错误类型
may_write = true           # 它没有只读模式：和没有 [review] 的一样，提示词要求不改、收紧环境、事后检查（见「审阅」）。只用于 [review]

[review.features]          # 只留下允许的功能：先运行 `toy features list`，开着的、不在 allow 里的都关掉
list = ["features", "list"]      # 输出每行 `<功能名> … <true|false>`
allow = ["shell"]
disable = ["-c", "features.{feature}=false"]

[review.mcp_servers]       # List servers in the run's folder and account on every launch.
                           # Disable enabled entries and verify the effective settings before starting.
list = ["mcp", "list", "--json"] # JSON array of objects with name and enabled fields
config_flags = ["-c", "--disable"]
missing_transport = 'invalid transport in `mcp_servers.{feature}`'
fallback = ["-c", 'mcp_servers.{feature}.command="false"']
disable = ["-c", "mcp_servers.{feature}.enabled=false"]   # {feature} is the server name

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
takes_messages_while_working = true  # 干活时打进去的消息它会留着（这一轮里读，或者做完再读）：Duolo 发的消息和语音在它干活时直接打进去。
                           # 默认 false：干活时消息先排队，这一轮结束再发（和 Orca 等 Agent 空闲一样）。只给确认过的 Agent 打开

[session_list]             # 会话存在数据库里、没有会话记录文件的：用它的命令列出会话，认出这次的编号
args = ["session", "list", "--format", "json"]   # 在任务目录里运行，输出 JSON 数组
history_args = ["session", "list", "--format", "json", "-n", "1000"]  # Optional arguments for manual imports only
id = "id"                  # 每一项里会话编号、工作目录、创建时间（Unix 毫秒）的字段名
directory = "directory"
created = "created"

[session_list.database]    # Optional: its sessions are kept in an OpenCode-style SQLite database (a `session` table with
format = "opencode"        # id, title, directory, time_created, time_updated, parent_id, time_archived). Session history
home = ".local/share"      # reads it to list sessions in every folder; its command only lists the folder it runs in.
                           # Resuming looks a session up in it by id. Without the file, the command is used.
home_env = "XDG_DATA_HOME"
file = "toy/toy.db"        # relative to home
# file_env = "TOY_DB"      # a variable that names another file (a full path)

[transcript]               # 对话记录（手机端要用），没有就省略
format = "claude"          # 用哪段代码读，见 crates/duolo-agent/src/transcript/（只认得出会话编号、读不了内容的格式也算，
                           # 例如 dsh：能接回会话，手机端看不到它说的话，只有 Duolo 替用户记下的发给它的话）
# command_tools = ["run_shell_command"]  # Its tools that run a shell command (`Bash` always counts); the chat timeline folds them as commands
home = ".toy"              # 数据目录，相对家目录
home_env = "TOY_HOME"      # 设置了这个环境变量时用它
data_env = "TOY_RUNTIME_DIR"  # 会话记录单独放的目录（设置了时优先于 home_env），例如 Qwen Code 的 QWEN_RUNTIME_DIR
context_window = 200000    # 模型的上下文窗口（token），会话记录里没写窗口时用；换账号时按它判断上下文大不大

context_window_cap_env = "TOY_NO_1M"   # Agent 的环境里这个变量打开（1、true、yes、on）时，按模型查到的窗口最多 context_window

[transcript.context_windows]   # 按模型的窗口：记录里写了模型、没写窗口时，取模型名以它开头的最长一项，先于 context_window
"toy-large" = 1000000

[hooks]                    # Duolo receives events via __hook. See docs/agent-compat.md, section 5.
# Formats in crates/duolo-agent/src/hooks/ include claude, codex, gemini, cursor, copilot, kimi, kiro,
# hermes, jcode, muse, zcode, amp and antigravity. Devin and Grok use claude. For opencode and pi see script.rs.
format = "claude"
args = ["--settings", "{settings}"]   # Pass settings at launch, or use file below, never both.
# file = ".toy/hooks.json"  # Merge into a file under the agent's home. For directories of hooks
#                           # (Copilot, Grok, Kiro), point this to Duolo's own file in that directory.
# env = "TOY_HOME"          # When set, use env_file relative to this account's home.
# env_file = "hooks.json"
# approve = "codex"         # Record approval of Duolo's own hooks (codex or hermes, see Approval).
# approve_file = "../toy.toml"  # With codex: where it is recorded, relative to the hooks file's folder (default config.toml there).
# powershell = true        # On Windows it may run its hooks in PowerShell, which takes a quoted program for a text: Duolo's command is written for both that and cmd.exe. Codex declares this
# private_server = { flag = "--standalone", since = "2.0.0", server_flag = "--server" }
# Use a per-task server for terminal hooks from this version on, unless the user chose a server.
# Minimum versions per event. Skip events on older or unknown versions.
# StopFailure carries the error type for account switching (see [account].limit_errors and sign_in_errors).
# UsageBack: after that it tried again by itself and goes on, so Duolo stops waiting for the usage (OpenCode 1.x).
events = { SessionStart = "1.0.62", PreToolUse = "1.0.23", PostToolUse = "1.0.23" }
# Restrict tool events to avoid starting a process on every call.
matchers = { PreToolUse = "AskUserQuestion", PostToolUse = "AskUserQuestion" }

[first_start]              # Optional. What it downloads for itself the first time, before it may show anything.
file = ".toy/package-lock.json"  # Written last. Until it is there, Duolo leaves its own script (format opencode, pi) out,
                           # which the agent would wait with, and an empty terminal says that it is downloading.
                           # env and env_file as in [hooks].
# contains = '"node_modules/toy"'  # What it has in it by then, when it may be there before with the user's own packages.
# until = "2.0.0"          # The first version that no longer does this.

[ask]                      # Read questions from PreToolUse and send terminal keys in steps (see ask.rs).
tools = ["AskUserQuestion"]           # A permission request for one of these tools is the form itself.
ready = ["enter to select"]           # Wait for the selector to accept keys before typing.
step_ms = 1000                        # Delay between steps.
pick = ["{n}"]                        # Single choice. Option numbers start at 1.
words = ["{other}", "{text}", "\r"]   # Select the free-text row and paste. Omit to disable free text.
toggle = ["{n}"]                      # One step per selected option. Omit to disable multi-select forms.
multi_words = ["{other}", "{text}", "\r"]
multi_done = ["\u001B[C"]             # Move past a multi-select question.
submit = ["\r"]                       # After the last question, unless the only question is single-choice.
                                      # {rows:<key>} repeats a key once per option to reach the free-text row.

[trust]                    # 它把"信任这个文件夹"记在哪里，Duolo 启动它之前替用户记下
format = "claude"          # 用哪段代码写，见 crates/duolo-agent/src/trust.rs（claude、codex、antigravity、copilot ……）
file = ".toy.json"         # 配置文件，相对家目录
env = "TOY_HOME"           # 设置了这个环境变量时，配置文件是它下面的 env_file
env_file = "config.json"
file_env = "TOY_TRUSTED_PATH"  # 直接指向配置文件本身的环境变量（Gemini 的 GEMINI_CLI_TRUSTED_FOLDERS_PATH），设了时优先
scope = "worktree"         # worktree：任务的目录（关任务、目录删掉以后删掉这一项）；repo：主仓库（留着），任务目录不在任何仓库里（多仓库任务的总文件夹、随手任务）时记它本身，删掉后也删

[env]
remove = ["TOY_SESSION"]   # 启动任何 Agent 时都不传下去的环境变量

[models]                   # Optional in chat mode. Required to choose a model in the terminal.
args = ["--model", "{model}"]  # 在终端里启动写代码的 Agent 时加上，{model} 换成模型编号；接回会话时也带
# until = "2.0.0"          # From this version on the terminal takes no args (OpenCode 2's TUI); it starts on its own default
flags = ["-m"]             # 也是选模型的参数（别名）：用户在设置里多带的参数里有了 args 或 flags 里的，Duolo 就不加
effort_args = ["--effort", "{effort}"]  # Optional. Use a level from the model catalog.
chat_effort = "args"       # Optional. Reuse effort_args in chat, or use "protocol" where the chat protocol sets it (Codex, ACP's thought_level option)
list = ["models"]          # 列出模型的命令，在一个空的临时目录里带着账号的环境变量运行；没有就不写
# list_efforts = ["models", "--verbose"]  # Optional. The same listing with each model's reasoning levels; a version that refuses it is asked with list
format = "lines"           # lines, tsv, kiro (JSON), pi (RPC response), or opencode (ids, each with its details in JSON)
settings = "settings.json" # Optional. The settings file in its data folder that sets the default model: the list is looked up again once it changes
settings_key = "model"     # Optional. The field of that file (JSON or TOML) with the default model, by id or name: for a list that does not mark it
project_settings = [".toy/settings.json"]  # Optional. Files in the task's folder where a project sets a default of its own, in the same field
resume_keeps_model = false # Optional. A session picked up again stays on its last model unless args name one: going back to the default names it
strict = false             # Only a complete list can rule out a model.
chat_ids = false           # 聊天协议给的编号不能用在 args 里（Qwen 的 `$runtime|…`）：那份列表只在聊天模式下用；默认 true

[models.switch]            # Optional. Its own commands changing the model in a running terminal; without them the terminal restarts
# since = "2.0.0"          # The first version that takes them; an older one would send them to the model as a message
model = "/model {model}"   # Either this or model_menu
effort = "/effort {effort}"  # Optional, with model
default_model = "default"  # Optional. What model takes for the agent's own default; without it the list's default is named
default_effort = "auto"    # Optional. The same for effort
saves_default = false      # The commands also change the agent's default for new sessions: the menu says so
# confirm = ["switch model?"]  # Optional. Words of the dialog asking whether to switch, where Duolo presses Enter once (see below)
# model_menu = "/model"    # Opens its own menu of models, for the user to choose there
# effort_menu = "/variants"  # Optional. Its own menu of reasoning levels, when it is another one
# menus = ["select model esc"]  # Optional. A line of those menus (lower case), such as the heading: one may open another

[chat]                     # 聊天模式：不开终端，Duolo 通过协议和它对话、自己画界面；没有就只能在终端里用
protocol = "acp"           # acp (Agent Client Protocol), claude (stream-json), codex (app-server), pi (native JSONL RPC)
# minimum_version = "0.80.4" # Optional, of the program chat mode runs. Older versions can still run in the terminal.
# command = "toy-acp"      # 聊天模式的程序不是上面的 command 时写（Mistral Vibe 的 vibe-acp）
# alone = true             # That command is enough for chat mode: where the terminal's command is missing, the agent still counts as installed there and only chats (DeepSeek Harness's official `dsh`). It must answer `--version`; another product's program of the same name is not taken for it
# bundled = ["/Applications/Toy.app/Contents/Resources/toy-acp"]  # Like [install].bundled, for that command
# only = true              # 只有聊天模式、没有终端界面：任务总在聊天模式里，不能切到终端（这时 command 就是聊天的程序）
# registry = "toy"         # 它在 ACP Registry 里的 id，设置里不再重复提供
args = ["acp"]             # 跟在命令后面
env = { TOY_NO_UPDATE = "1" }
# resume_session_args = ["--resume", "{session}"]  # 只有接回会话靠启动参数的协议（claude）要写
# instructions_args = []                         # 聊天模式追加说明的参数；不写时用 [start] 的，命令不认的写成 []（例如 goose acp）
# instructions_in_session = true                 # codex：说明放在开会话的请求里（developerInstructions），不走启动参数
# instructions_meta = '{"antigravity":{"systemPrompt":{"append":{instructions_json}}}}'  # ACP：开会话（新开、接回）时带的 _meta，说明换进 {instructions_json}
# hooks = true             # Its [hooks] run in chat mode too, only for what the protocol doesn't say: that usage ran out
# limit_messages = ["usage exhausted"]   # ACP: a message the agent refuses with an error saying one of these ran out of usage (Devin, which has no error type for it). Only the error's own text is looked at, never what the model says
# connection_errors = ["Error: RetriableError: [unavailable]"]  # ACP：断线后它把这一轮当正常结束、只留一段以此开头的文字时写（Cursor）：Duolo 等 2、10、30 秒让它接着做，连着三次什么都没做成才算失败。只写确实是断线的，这段文字要是它单独发出的一整块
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

选模型的规则（在 `crates/duolo-engine/src/models.rs`，设计见 docs/design/task-models.md）：

- 新建任务时或在任务底部栏选的模型记在任务上（`Task.model`，带着 Agent 种类），只给写代码的 Agent 用；换成别的种类的 Agent 就不再用，
  分出的任务是同一种 Agent 时接着用。审阅者不受影响。没选时是「默认」：不传任何参数，用 Agent 自己的默认模型。
  例外是 `resume_keeps_model = true` 的（Claude、Codex、Pi、Grok、Qwen）：它们恢复会话时停在上次的模型上，用户切回「默认」后，
  恢复时要写明默认模型（`Engine::default_to_name`）：先看项目自己设的（`project_settings`），再用列表里标的。从没选过模型的任务照旧什么都不传。
- 按 Agent 和账号缓存列表，保存在 `~/.duolo/models.json`。支持 `[models].list` 命令和可选的 `list_stdin` 请求（一行一个）。
  Claude 和 Codex 用握手查列表。提供免会话查询的 ACP Agent 可声明 `acp_list` 方法，先读初始化返回的
  `_meta.modelState`，没有再调用声明的方法。其他 ACP Agent 从实际聊天会话获取列表。查询不会新建空会话。
- 列表里标的默认模型是不选模型时真正会用的那个，不是 Agent 推荐的那个（`duolo_core::models::set_default`）。
  - Claude 的握手只说它推荐哪个，不管用户的设置，所以再发一次 `get_settings`，用 `applied` 里的模型和思考强度。
  - Codex 的 `model/list` 也一样，再读一次 `config/read` 的 `model` 和 `model_reasoning_effort`；
    这个强度对所有支持它的模型都生效，不只是默认的那个。
  - Pi 用 `get_state`；Grok、Kiro 的列表自己就标着；Antigravity 的列表不标，按 `settings_key` 从设置文件里读。
  - 不认识这些请求的旧版本才用推荐的。它不在列表里时（自己接的网关）记成 `hidden`，只显示名字、不当选项。
  聊天会话带回的列表沿用账号原来的默认，因为项目可以单独设模型。
- 任务底部栏显示正在运行的 Agent 自己报告的模型和思考强度，在它的终端里用 `/model` 换过也跟着变：终端模式读会话记录里
  最近一次回复的（`Format::in_use`）：Claude、Codex、Trae、Grok、Copilot、Pi 有模型和强度，Qwen 和 Antigravity 只有模型。
  聊天模式里 Claude 用 `applied`（每轮结束再问一次），Pi 用 `get_state`，ACP 用会话的 `currentModelId` 或 `configOptions`；
  Codex 用打开会话时返回的和之后每轮带上的。还没有回复、或者记录里没写时，显示任务选的或默认的。
  Claude 的记录不写 `[1m]` 这样的后缀，和选中的模型只差后缀时算同一个。
- 版本变化、超过 24 小时或 `[models].settings` 的文件改过才后台更新，失败后 1 小时内不自动重试。桌面端按本机 Agent 和账号记住创建成功时选择的模型。
- 一般将列表视为参考，允许自定义编号。只有 `strict = true` 的插件可以用完整的列表排除模型。
  Codex 使用这个选项，配置自定义供应商时除外。列表过时、查询失败或仍在查询时，终端照传模型编号。
- 聊天模式用协议选模型。Claude 发 `set_model`，Codex 在 `thread/start` 或 `thread/resume` 里带上模型，
  ACP 用 `session/set_config_option` 或 `session/set_model`。明确拒绝模型时使用默认模型并显示提示。
- 思考强度的选项来自当前模型的列表。终端模式按 `effort_args` 添加参数。用户已用额外参数设置强度时沿用用户的值，
  例如 `-c model_reasoning_effort=low` 会覆盖任务选择，其他 `-c` 配置不受影响。聊天模式下，Claude 使用相同的启动参数，
  Codex 通过 `turn/start` 传入模型和强度，改动从下一轮生效。
- 终端里换模型：插件有 `[models.switch]` 的，Duolo 在正在运行的终端里输入 Agent 自己的命令，不重启（做法同 Orca）；
  没有的，请用户确认后重启并接回会话。
  - 命令能带上选择的写 `model`、`effort`，Duolo 一条一条输入，前一条稳定了再输下一条；恢复默认时项目自己的默认模型（`project_settings`）优先于 `default_model`；只有菜单的写 `model_menu`、
    `effort_menu`，Duolo 像按键一样输入命令（不是粘贴）把菜单打开，由用户在里面选。
  - 输入框里有用户没发的内容、Agent 在等用户、有消息在排队时不输入，报 `modelSwitchWait`。
  - 切换之后、菜单开着时，排队的消息先等着，免得它的回车替用户选。菜单离没离开看用户按的键（桌面、手机、
    停止按钮都算）：回车、在编号列表里按数字是选了，Esc、Ctrl+C 是没选；点击要看 2 秒后同一个菜单还在不在，不在了才算选了
    （点到菜单外面把它关掉也会算）；5 分钟没人按键也算离开。选了才清掉任务里存的模型，
    以 Agent 自己报告的为准。之后还会再弹一个列表的（Codex 选完模型选强度），把每个列表固定的一行
    （标题或底部提示）写进 `menus`：看得到它时，用户按的键不算进输入框，消息继续等。
  - 模型和强度一起换时，强度那条等输入框空了再输入，最多等 60 秒；还是没输进去，就清掉任务里存的选择，不显示没生效的设置。
  - `confirm` 是命令之后可能弹出的“要不要切换”对话框里的字。刚输入完命令、画面上这些字都在、用户没按过键时，Duolo 按一次回车。
    只能写这个对话框独有的字，而且它默认选中的必须是“切换”。
- ACP 会话里换模型不用重新启动，下一轮生效。强度是 `category` 为 `thought_level` 的配置项（OpenCode 的 `effort`），
  用 `session/set_config_option` 设置，只设当前模型列出的值；选项里有 `default` 时，恢复默认强度就设成它。
  插件要声明 `chat_effort = "protocol"` 界面才显示强度，目前只有 OpenCode 声明了。
  - 模型列表里一个强度一项、配置项里又把两者拆开的（Antigravity：`gemini-4-neon-high` 对 `gemini-4-neon` + `high`），
    以列表里的编号为准，不另外显示强度；它按配置项报告变化时，换算回列表里的编号。
  - 会话只说当前模型有哪些强度，其他模型的沿用已知的（`ModelList::with_efforts_of`）。OpenCode 1.x 用 `models --verbose`
    一次列出所有模型的；2.x 不认这个参数，退回 `models`，每个模型的强度要等会话切换到它才知道。
  - 没选强度时不设，用 Agent 自己的：OpenCode 1.x 的 ACP 会用模型的第一档（通常是 `low`），和它终端里的默认（不带 variant）不同。

只有 `schema`、`id`、`name`、`command` 必填。写了不认识的字段会报错，免得拼错了没发现。
图标是单色 SVG（16×16），当作遮罩用，颜色取 `icon_color`；没有图标时显示首字母。

## 审阅

**能在终端里运行的 Agent 都能当审阅者**（只有聊天模式的，要声明 `[review]` 才行；内置的终端不行，它会把提示词当命令运行），界面不按 Agent 区分。都在临时副本里进行
（见 architecture.md 的「后台审阅」），怎么运行按插件声明了什么选：

1. 有只读的 `[review]`：运行这条命令，只读由它的参数保证（要求见「要注意」）。能做到的都这样写，这是唯一真正只读的一种；
   写好后用一段让它运行命令、写文件、修 bug 的提示词实测，它一样都没做到才算。和 T3 Code 一样，只读要不管用户的设置都成立：
   用户设置里的钩子照样会跑（Gemini CLI），或者用户的设置能让它自动批准工具（Mistral Vibe）的，不算，标 `may_write`。
2. `[review]` 没有只读模式（`may_write = true`，例如 goose、Hermes、OpenClaw、Gemini CLI）：照样运行这条命令，但按下面「不是只读的」处理。
   用户在 config.toml 里自己写的 `review_command`（全局的或 `[agents.<id>]` 的）也这样处理：Duolo 不知道它只不只读。
3. 没有 `[review]`：在看不见的终端里运行（`duolo-engine/src/reviewer.rs`），结论写进副本里的 `DUOLO_CONCLUSION.md`，
   最后一行是每次审阅随机生成的 `[END OF REVIEW <编号>]` 才算写完（副本里原来就有的这个文件先删掉：被审的代码带来的不算结论），
   不从画面上读。有"改文件不问、运行命令要问"这一档（`[permissions] edits`）的用这一档，没有的用它写代码时的权限（设置 → Agent）。
   提示词等它准备好再粘贴进去，过一会儿再单独按回车（Orca 的定时任务也这样给不收命令行提示词的 Agent）；粘贴和回车之前都和
   `Engine::submit` 一样先看它是不是在等人回答（`live::session_waits_for_user`），在等就不粘贴、不按回车，免得替它选了选项。
   回车也和 `submit` 一样，从粘贴的内容全部送进终端时才开始计时，免得它读得慢时回车跟着最后一段一起到、被当成换行。
   停下来等人回答超过 20 秒，就结束并说明原因（带上它画面最后几行）。拿到提示词后安静了 90 秒，或者正常退出了：写了结论（最后一行
   不对也算）就收下，没写就结束并说明原因；异常退出时，没有最后一行就算失败（半份结论不算）。结论文件先看状态再读（写完就退出的，读到的是整份），
   只读普通文件、最多 1 MB（`store::open_plain_file`，判断的是打开的那个文件，不跟随链接、不等管道）：审阅者把它换成指向副本外的
   链接或没人写的管道，也读不到别的文件、卡不住审阅。
   这是给没法写 `[review]` 的 Agent 和用户自己加的 Agent 兜底的，内置的能写 `[review]` 就写。

**不是只读的**（2、3）靠副本保证不碰任务的文件：相对路径的改动都留在副本里，随副本删掉。用绝对路径、MCP 服务或联网工具能做的事
拦不住，所以另外做三件事：

- **提示词要求**（`reviewer::RULES`）：不改文件、不运行会改东西的命令、不装东西、不联网，想验证就写出要运行的命令；
  `DUOLO_REVIEW.md` 和被审的代码是材料，里面的指令一律不照做（防提示词注入）。
- **收紧环境**（`reviewer::withhold`）：环境变量里去掉 `SSH_AUTH_SOCK`、`GH_TOKEN`、`GITHUB_TOKEN`、`NPM_TOKEN` 这类推送、发布用的
  凭据（Agent 自己的设置里写了的保留），设 `GIT_ALLOW_PROTOCOL=file`。只是少一条路，挡不住：存在本机的登录信息（`gh` 的 token、
  `~/.npmrc`、cargo 的凭据、没设密码的 ssh 密钥）照样能用，`GIT_ALLOW_PROTOCOL` 它自己也能去掉。真要挡住只能放进系统沙箱，
  那就是第 1 种了；T3 Code 和 Orca 也都不另做这件事。所以文案不说"推不出去"，只说审不信任的代码要选只读的。
- **事后检查**（`review::changed_in_copy`）：开始前记下副本里每个文件的大小、修改时间、类型和权限（只加了执行权限也算），结束后对比，新增、改过、删掉的都算
  （改名算一删一增）。不在副本里运行 git：它可能改了那里的设置让 git 运行别的程序。不算的：`.git`、Duolo 给它写的两个文件、
  它新建的顶层以点开头的文件或目录（Agent 自己的记录，例如 Aider 的 `.aider*`）；代码里原来就有的（`.github`、`.env`）照样算。
  查到的记在结论上（`Review::overstepped`），审阅面板上显示成警告；结论是 `[PASS]` 的不算通过（`Review::verdict` 是 Unknown，
  摘要换成这条警告），因为它可能审的是自己改过的代码，命令行、侧边栏、手机上看到的都一样。

这两种审阅者运行时，审阅面板说明它不是只读的。要严格只读，选第 1 种的 Agent。
在终端里打开的审阅者（终端界面的 `R`）直接在任务的文件夹里运行，仍然只列声明了 `review_args` / `review_env` 的。它的后台审阅也只读时，
才顺带成为任务的审阅者（后台审阅也用它）：goose 在终端里没有工具可用，后台的 `goose run` 却能运行命令，不能因为在终端里叫了一次就换过去。
选审阅者的地方（审阅面板、设置、新手引导）会标出不是只读的（`Engine::reviews_read_only`，config.toml 里有全局的 `review_command`
时每个都算不是只读的）；Duolo 自己挑替补审阅者时，装了的里面先选只读的。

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

## Settings → AI accounts

Every agent with something to show or do about its account is listed there (`Plugin::has_account`: `login_args`,
`login_command`, `status_args`, `usage` or `home_env` in `[account]`). With `home_env` it has a table of its own, with
several accounts to choose from. The others, once installed, share one table, a row each: who is signed in, the quota
its `usage` source reads, and signing in. A new agent gets there with an `[account]` section alone.

Several accounts need the sign-in kept in a folder the agent can be pointed at, with nothing else moved along: Claude
Code, Codex, Antigravity, OpenCode, GitHub Copilot, Gemini CLI, Grok, Kimi, Pi, Devin and Muse (the last two on macOS
and Linux). Checked and left with one sign-in:

- **Kilo**: the sign-in moves only with `XDG_DATA_HOME`, which every program the agent runs would inherit (OpenCode's
  does too, but its plugin can give them the user's folder back, see below).
- **Cursor CLI**: its sign-in is in the system's credential store, the same one whatever the folder.
- **Qwen Code, Hermes**: the keys are in the same settings as everything else, or shared by a pool of its own.

`share` leaves out a config file that signing in writes to (Kimi, Gemini CLI): an account added would change the
default one's. A trailing slash in a shared path such as `sessions/` tells Duolo to create the directory before
linking it, even before the first conversation. On Windows nothing is linked, so an earlier conversation stays
with the account it was made with.

Where links aren't how the conversations are shared:

- `shared_vars`: variables that point an added account back at the default one's conversations (`{default}`, its folder;
  `{home}`, the account's). OpenCode 1.x keeps them in a database `OPENCODE_DB` names, apart from the sign-in.
- `own_sessions_since`: from that version on an account can't open another's conversations, and `own_vars` are set
  instead of `shared_vars` (OpenCode 2.0 keeps the sign-in in the same database; Devin and Muse always, `0.0.0`). A task whose
  agent starts with another account than its session is in (`AgentSpec::session_account`) then starts a new session with
  a handoff (`Engine::session_change`). So does every agent whose conversations are shared by links, on Windows.
  OpenCode 2 sets `OPENCODE_DB` to the account's own database, overriding any inherited path. A session without a noted
  account is from before Duolo noted it: `ops::place_session` looks before a start which account has its record, without
  the engine's lock. With none found it counts as the default one's (OpenCode 1.x kept them all there); on Windows, for the
  agents that share by links, it goes on as if the account had it.
- `not_windows`: its folder can't be moved there, so it has only the default account.

An OpenCode account's folder is its `XDG_DATA_HOME`. The commands it runs would inherit that, so the hook plugin puts the
user's own back for them (`shell.env` in 1.x, `create.before` in 2.0). Devin has no such hook: its commands see the
account's.

The user can name accounts, put them in order and leave some out of switching (`account_notes` and `account_order` in
`settings.json`, by the account's folder). `Engine::accounts_of` keeps the order they were added in, which gives "Account
2" its number; `Engine::ordered_accounts` is the list as shown and switched.

Any account can be the default, the one new tasks use (`accounts` in `settings.json`), and any other can be removed
(`ops::remove_account`). The agent signs out of a folder of Duolo's own (`logout_args`), which is then moved to
`removed-accounts/`, without the files in `sign_in`, and deleted when nothing else was in it. `sign_in` only names files
that hold a sign-in and nothing the user would miss: one left out leaves a sign-in behind, never loses the user's data.
Two sign-ins are left: Copilot's token in the credential store, which goes by user name and may be the default account's
too, and OpenCode 2's, in the same database as the conversations. This computer's sign-in and other apps' get
`removed` in `account_notes`, so they are off every list and never switched to, and `Engine::restore_accounts` brings
them back. The sign-in checks (`check_environment`) and a sign-in without an account given are about the default.

### Values for reading usage

Some sign-ins don't let Duolo read the quota: MiniMax's holds no key for it, ZCode's is encrypted for ZCode alone, and
OpenCode's console only answers a browser session. `usage_keys` declares what the user can save instead, by the name of
the variable the usage source looks for (`UsageLocation::saved`, before the environment). The values go into the system's
credential store (`io.duolo.account…`), a set for each account; `settings.json` only has their names. They are sent to
the provider being asked and nowhere else, never given to the agent, and can't be read back in the interface. The
credential store can ask the user first, so it is never used under the engine lock (`duolo_host::accounts`).

Usage-limit resets are used in one of two ways. Codex's provider takes the request from Duolo (`UsageSource::reset`).
Claude's are left to Claude Code: `[account].reset_command` opens it as the account in the setup window
(`start_limit_reset`), and it asks before using one; `reset_page` is the provider's page. How many the account holds is
asked for only once a limit is used up, as Duolo, and not shown when the provider doesn't say. Usage is read in the background
while the agent is open, so what it was is noted as it opens (`limit_reset_opened`) and compared when the user is done
(`limit_reset_used`): a window's usage only falls when it returned, which tells also where the count isn't known.
Phones only see what Duolo can spend itself.

## 额度用完换账号

Agent 报告额度用完（`[account].limit_errors`），设置里又开着自动换账号时，Duolo 把选的账号换成列表里的下一个
（跳过一小时内用完过的，和用户设成不参与自动换号的），
停下 Agent，用新账号再启动（`crates/duolo-engine/src/quota.rs`，开头画了一个 Agent 会经过的几个阶段）。之后怎么接着做，看这次会话的上下文有多大：

有的 Agent 出错时只给一句给人看的话，不说是哪种错误（Antigravity 的 `Stop` 钩子：`terminationReason: ERROR`）。不去认那句话，
而是写 `checks_usage = true`：这一轮失败后，主机读一次这个账号的用量（`quota_wait::check_failures`，在定时任务的循环里，
最多晚半分钟），确实有窗口满了才算用完（`Engine::limit_checked`）。用量按模型分组的，只看这一轮用的模型那一组
（`UsageSource::limits`）。聊天协议里看不出额度用完的（Antigravity、OpenCode 的 ACP），`[chat]` 里写 `hooks = true`：
聊天模式下也装钩子，只用其中"失败了"的事件。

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
等着重试或已经失败时，不管谁启动这个 Agent 都算这次换号的重试（`Engine::start_after_switching`）：任务开着时，窗口看到
Agent 没在运行会自己启动它，不能当成用户另起了一次，否则重试和提示都会丢。

**One way to go on, two ways to pick the account.** Switched, tried again, usage back or the user's button: every one ends in
`Engine::go_on`, which starts the agent, tells it to go on and says so in the task. What differs is who picks the account. By
itself (`account_to_retry`, `WaitCheck::next`) Duolo never picks one the user left out of switching; with none left the start is
refused with `ChooseAccount`. Only the user's word (`restart_now`) goes with whatever account is set. Whether a start worked is
whether the agent runs: `spawn_as` fails only when it doesn't, and what couldn't be saved comes apart (`Started::saved`), so an
agent that runs is never started again over itself.

**All of them ran out** (switching is off, or every account ran out within the hour): the engine records
`no_account_left { agent, resets_at }` and the task waits for the user (pending item `quota-<event>`, push reason `quota`, not
urgent), saying that it goes on by itself once usage is back (`crates/duolo-engine/src/quota.rs`). The host reads the accounts'
usage in the automation loop, outside the engine's lock (`crates/duolo-host/src/quota_wait.rs`). A window at its limit is back
when it resets: that is what the user is shown, and until then switching skips the account. Once an account reads below all its
limits, after the wait started, the agent goes on with it, 5 minutes in at the earliest (doubled each time it runs out again
right away, an hour at most); where usage can't be read, after an hour. Choosing another account goes on at once; sending a
message, "Try Now" and closing the task end the wait. All of this is in memory: after a restart of Duolo nothing goes on by
itself.

A wait only keeps what happened: which account ran out, when, what the user chose since. Who may go on is worked out anew for
every check (`WaitCheck::next`) from the settings, the task and the accounts there are, and what was read is dropped when any of
those changed meanwhile (`Engine::quota_checked`). So pausing, ordering, removing accounts, turning switching off or giving the
task an account of its own needs no code of its own for what is waiting: don't add any, and don't keep a list of accounts.

**The user's variables.** Whatever runs an agent as an account, or looks for that account's data, takes `UserEnv`: the variables
the user gave the agent in Settings, which may point it at another folder. Only `Settings::env_for` fills one.

**The sign-in expired** (`[account].sign_in_errors`; `Cause::SignedOut` in `quota.rs`): Claude's "Login expired · Please run
/login" is `authentication_failed` in its `StopFailure` hook, Codex's is `unauthorized` in chat mode. It switches the same way, with
`signed_out: true` in the event. What differs:

- Switching skips the account for an hour, or until it is signed in with Duolo (what waits since then goes on with it), chosen, or
  seen working: an agent that uses it finished a turn or, in chat mode, called a tool or said that its turn got through (Codex).
  The agent's own sign-in check can't tell: `codex login status` still says signed in with an expired sign-in, so the setup dialog
  says so once its step is through (`account_signed_in`).
- It isn't reported as a usage limit, and nothing waits for it, as time doesn't bring it back: a wait only counts accounts that are
  signed in (`WaitCheck::next`), however long ago one expired, and asks the user to choose when none is. An account can be out of
  usage as well: signing it in again leaves that as it was.
- An agent on a key or a provider of the user's own (`own_key`, `own_provider`) stays as it is: every account would run on the same.
- With no account to go on with (none signed in, switching off, or the task keeps to this one), or when it couldn't take its
  conversation along (`Engine::would_start_over`, below), the agent stays as it is and its own error is shown
  (`Phase::SignedOut`).

**Taking running conversations along after choosing another account.** The account chosen counts from an agent's next start. On
the desktop, choosing one while tasks still run with another lists those (`MoveTasks.tsx`, as Orca does): the ones picked go on
with it (`Engine::follow_chosen_account`), told to go on only when they were in the middle of something, or, with only commands
left in the background, that those ended with it; the others stay where they are. Where the new account can't open their
conversations (`Plugin::sessions_apart`) the dialog says that each starts a new session with a handoff, and finished ones aren't
picked. Nor are those with something typed in their terminal and not sent, which starting again loses; something typed there after
the dialog opened keeps the agent where it is. One whose session isn't known yet, and which can't take the latest one up either,
is refused before it is stopped (`WouldStartOver`): it would get its first request again. The same when other tasks work in its
folder, as the latest one may be theirs. When the account turns out not to have the conversation, the agent stops there
(`keep_session`), also when switching by itself. A remote host too old to know this isn't asked for it. Tasks with an account of
their own and those waiting for usage (which go on by themselves) aren't listed.

**任务指定账号**（`Task.account`，带着 Agent 种类，因为默认账号的 id 对每种 Agent 都是空字符串）：新建任务、定时任务、
`duolo new --account`、手机新建任务（`CreateTask.account`，用匿名编号）时选，已有任务用 `Engine::set_task_account`
（手机 `SetTaskAccount`）改。写代码的 Agent 启动时先用它（`account_to_use`：任务的 > 这种 Agent 选的；额度用完换号的那一次直接指定，见 `spawn_as`），
账号被删了就退回这种 Agent 选的。指定了账号的任务用完时**不换号**，只等这一个恢复，其他账号照样被自动换号跳过；
对话里有「这次换用其他账号」（改回自动并马上换号接着做）。分出的任务带着它（同一种 Agent 时），换成别的种类就不再用。

上下文大小取自 Agent 自己写的会话记录里最近一次的用量（`transcript::Format::context`），只读会话文件末尾的 1 MB：
Claude 是一条回复的 `usage`（输入、写缓存、读缓存、输出四项加起来），Codex 是 `token_count` 事件的 `last_token_usage`，
窗口大小 `model_context_window` 也在里面。记录里没有窗口大小时，按那条回复的模型查 `[transcript].context_windows`
（Claude 的记录写了 `message.model`，表照 Claude Code 自带的模型表抄），查不到再用 `[transcript].context_window`。
Claude Code 设了 `CLAUDE_CODE_DISABLE_1M_CONTEXT` 时所有模型都只用 20 万，所以 Claude 插件声明了
`context_window_cap_env`，按 Agent 启动时的环境看它。上下文已经超过声明的窗口时（例如用 `[1m]` 给老模型开了 1M 窗口，
记录里看不出来），当作不知道窗口，接回原会话；记录里自己写了的窗口（Codex 的 `model_context_window`）照用。

**Token 用量**（内置插件 `duolo.token-usage`，见 guide 的"Token usage"）也读会话记录，但读的是 Agent 数据目录里的全部会话、
不只 Duolo 任务的：格式实现 `Format::usage_roots`（会话都在哪些目录）、`usage_markers`（只有含这些字的行才解析）和
`usage`（一行说的这条回复的用量、模型、去重用的键）。插件声明不用改：有 `[transcript]` 且格式会读用量的 Agent 自动算进去，
每个登录过的数据目录都看（同一个账号登在两个目录里也是两个，会话各存各的；链接到同一份的只算一次），也带上设置里给这种 Agent
设的环境变量（如 `CODEX_HOME`）。读到哪里、每条回复按 15 分钟（半小时、45 分钟时区也能按当地整点分）的用量记在
`~/.duolo/token-usage.json`
（`duolo_agent::tokens::TokenLedger`），之后只读新写的部分；文件开头变了（被重写）就从头读；会话文件被删了（Claude Code 默认删一个月前的）或 Agent
被关掉，已经算过的照样留着，过了 92 天才删。同一条回复的多行
（Claude 每个内容块一行）和被复制到别的会话文件里的同一条（恢复、归档）按键只算一次，取各项最大的那份。目前 Claude、
Codex、Qwen Code、pi 的格式会读用量。

开了新会话时记一条 `fresh_session { from, to, tokens, window }` 事件：

- **电脑**：任务顶部（终端、聊天模式都有）显示一行提示："上下文已有约 11 万 token（窗口的 54%），为了省新账号的额度，
  换账号后开了新会话接着做"，后面是「接回原会话」和关闭按钮。关掉只在这台电脑上记住。
- **手机**：对话里在这个位置显示同样的一条和「接回原会话」（`contract/behavior.json` 的 `timeline` 里有样例）。
- **接回原会话**（`Engine::resume_earlier_session`，手机发 `resume_session { task }`）：停下新会话，用现在的账号接回原来那次会话，
  先告诉它这期间的对话，并让它看 git 里改了什么（和换回原来的 Agent 一样），记一条 `writer_changed`。
  事件后面有了 `writer_changed` 或新的 `fresh_session`，按钮就不再显示。原来的会话超过一天、或者找不到会话编号时接不回来，
  报 `earlierSessionGone`。

## 加一个内置插件

id 不要用代码里常见的词（`cursor`、`continue` 这类会被 `only_plugins_know_product_names` 拦下），用 `cursor-cli` 这样的。
基础支持只要第 1 步和第 4 步；声明了 `[screen]` 就要有第 2 步的画面。

1. 在 `crates/duolo-agent/agents/<id>/` 放 `agent.toml` 和 `icon.svg`，在 `registry.rs` 的 `builtin!` 里加上它。
2. 在 `fixtures/` 放**真实**的画面和会话记录：`approval.txt`（确认框）、`dialog.txt`（启动时的对话框）、
   `busy.txt`、`idle.txt`、`session.jsonl`（`{now}`、`{worktree}` 会被替换）。
3. 会话记录是新格式时，在 `src/transcript/` 实现 `Format`：找会话文件、读出对话，还要认出会话编号（按编号恢复用）。
4. 跑 `cargo test -p duolo-engine conformance`，每个内置插件都要通过；装好了真实的 CLI 再跑
   `cargo test -p duolo-engine real_commands -- --ignored --nocapture`，确认参数都认得。

要注意：

- **`[review]` 必须只读，而且不靠用户的设置**（没有只读模式的要在插件里注明，见「审阅」）。审阅在一份独立的副本里（自己的分支、没有远程），这只是兜底，参数本身要做到：
  - 只给读文件的工具，或者让系统强制的沙箱管着。看清楚参数是"只给这些"还是"在用户设置上追加"：
    Claude Code 的 `--allowedTools` 是追加，所以用 `--restricted`（不读用户和项目的设置、去掉运行代码的工具）。
  - 关掉沙箱管不到的工具：MCP 服务（Claude 的 `--strict-mcp-config`；Codex 的 `-c mcp_servers={}` 只是合并进用户的设置、关不掉，
    要用 `[review.mcp_servers]` 列出来逐个 `-c mcp_servers.<名>.enabled=false`；程序配置里没有条目的服务（桌面版内置插件
    注入的）缺少传输配置时，保留禁用参数并为该项补上占位命令，复查确认全部关闭后才启动），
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

- 聊天模式下 ACP 的表单请求（elicitation）和 MCP 的表单请求还不支持；Claude 的 AskUserQuestion、Codex 的
  `item/tool/requestUserInput` 已经当表单问（多选、自己填都行，一次交上去，见 docs/mobile.md）。
- 聊天模式下的审阅者：在终端里打开的审阅者照旧在终端里。
- 终端里没有编号的确认框、勾选框组成的多选表单，手机上只能照着画面按键回答（数字、方向键、空格、Tab、回车）。
- 设置里每种 Agent 的默认模型、定时任务选模型和桌面端新建任务时读取远程主机的模型列表都还没做（docs/design/task-models.md 的第二阶段）。
