# Agent 插件：补齐会话记录、钩子、信任的写法（方案，还没实现）

整体的插件化设计见 [plugin-design.md](plugin-design.md)，这里是其中 `agents` 贡献点的细节。目标：**加一种新的 Agent 只写插件，不改 Duolo 的代码、不等 Duolo 发新版本**。
现在的插件格式见 [agents.md](agents.md)，这里只写还差什么、打算怎么补。

## 现状

一个插件是 `agent.toml` 加 `icon.svg`。启动、恢复、审阅、安装、登录、画面上的字、按键、环境变量，
都已经能在声明里写清楚，用户放进 `~/.duolo/agents/<id>/` 就能用。

但有四块只能按名字引用写在 Rust 里的实现，声明里写不出来：

| 部分 | 声明里的写法 | 实现在哪 | 现有的实现 |
|---|---|---|---|
| 会话记录 | `[transcript] format` | `duolo-agent/src/transcript/` 的 `Format` | claude、codex、pi、grok |
| 钩子 | `[hooks] format` | `duolo-agent/src/hooks.rs` 的 `Format` | claude |
| 信任文件夹 | `[trust] format` | `duolo-agent/src/trust.rs` 的 `Store` | claude、codex、antigravity |
| 聊天协议 | `[chat] protocol` | `duolo-chat` 的 `Driver` | acp、claude、codex |

所以用户自己写的插件，只要会话记录、钩子、信任的写法和已有的不一样，就只能不要这几项：
手机上看不到对话、认不出会话编号、启动时停在"信任这个文件夹吗"上。这几个名字也是产品名，
`only_plugins_know_product_names` 只好给 `duolo-agent`、`duolo-chat` 开了口子。

## 思路

分三层，能用前一层的就不用后一层：

1. **声明**：大部分 Agent 的写法差别只是"文件在哪、字段叫什么"，用声明描述，Duolo 用一份通用的代码执行。
2. **外部程序**：声明写不出来的（路径要编码、要跳过后台会话、要拼文件名），插件带一个小程序，
   Duolo 用一行一条 JSON 问它。
3. **内置代码**：协议本身（ACP、stream-json、app-server）和对正确性要求高、已经写好的格式，留在 Rust 里，
   仍然按名字引用。新的 Agent 不再往这里加，聊天一律走 ACP。

不做的：

- **动态库**（`.dylib`/`.dll`/`.so`）：ABI 跟着 Rust 版本变，三个系统各编一份，崩了带着整个应用一起崩。
- **WASM**：要带一个运行时，插件作者要会编 WASM；读文件、列目录还得再开一套权限。
  外部程序能做到同样的事，用什么语言写都行，作者最容易上手。
- **从项目目录读插件**：和现在一样，只读内置的和 `~/.duolo/agents/`。外部程序也是用户自己装的命令，
  和 `command` 一样，没有多给权限。

## 一、声明

### 会话记录 `[transcript]`

不写 `format`、改写 `layout` 和 `entries` 时用通用的读法。

```toml
[transcript]
home = ".toy"
home_env = "TOY_HOME"
dated = true                         # 每行有 timestamp；没有时靠读到的位置区分新旧

[transcript.layout]
# 会话文件在数据目录下的哪里。{cwd} 是任务目录，按 slug 的规则换成目录名；* 是任意一段，从新到旧找
path = "sessions/{cwd}/*.jsonl"
slug = "dashes"                      # raw（原样）、dashes（去掉开头的分隔符，分隔符和 : 换成 -）、
                                     # alnum（字母数字和 - 以外的都换成 -）、url（URL 编码）
cwd_field = "/cwd"                   # 只在 path 里没有 {cwd} 时用：文件开头几行里这个字段是工作目录
session_id = { line = 1, field = "/id" }   # 会话编号：第一行的字段；或者 { file_name = "_(?<id>[^.]+)\\.jsonl$" }
skip = { "/entrypoint" = { prefix = "sdk" } }   # 文件开头几行有这样的，是后台运行（审阅、起名）留下的，不算

[[transcript.entries]]               # 一行里能读出什么，按顺序试，第一条对得上的算
when = { "/type" = "message", "/message/role" = "user" }
user = "/message/content"            # 字符串，或者 [{type:"text",text:…}] 这样的数组都认

[[transcript.entries]]
when = { "/type" = "message", "/message/role" = "assistant" }
agent = "/message/content"
tools = { list = "/message/content", when = { "/type" = "toolCall" }, name = "/name", input = "/arguments" }
```

字段一律用 JSON Pointer（`/a/b/0`），不自己发明路径语法。`when`、`skip` 的值是字符串时要相等，
也可以写 `{ prefix = … }`、`{ not = … }`；整行都不要的（claude 的 `isMeta`、`isSidechain`）在 `[[transcript.entries]]`
里写一条 `ignore = true`。`input` 交给现有的 `tool_target` 认文件路径和命令，所以工具的显示和内置格式一样。
`user` 读出来的话照样过 `user_text`（去掉 Duolo 自己插进去的提示）。

拿现有的四种对一遍：

- pi：`path = "sessions/{cwd}/*.jsonl"`、`slug = "dashes"`，会话编号在会话头里。写得出来。
- claude：`path = "projects/{cwd}/*.jsonl"`、`slug = "alnum"`，会话编号是文件名，`skip` 按 `entrypoint` 的前缀。写得出来。
- codex：`path = "sessions/*/*/*/rollout-*.jsonl"`（年/月/日），`cwd_field = "/payload/cwd"`，
  `skip = { "/payload/source" = "exec" }`。写得出来，但现在的代码只看最近几天的目录，通用代码要有同样的上限
  （`recent = 3`：最外层的 `*` 从新到旧最多看几个），不然每两秒扫一遍所有历史会话。
- grok：写不出来（目录名太长时换成简称加哈希、原路径在 `.cwd` 文件里，要看 `summary.json` 跳过后台会话，
  工具参数是 JSON 字符串），留在内置或者改用外部程序。

### 信任文件夹 `[trust]`

三种现有写法其实是两类：在 JSON/TOML 里某个位置放一个值，或者往一个数组里加一项。

```toml
[trust]
file = ".toy.json"
scope = "worktree"
kind = "json"                        # json、toml
set = { path = ["projects", "{dir}", "trusted"], value = true }   # 放一个值；已经有值时不改（那是用户的决定）
# append = { path = ["trustedWorkspaces"], value = "{dir}" }      # 或者往数组里加；已经在里面时不加
```

`path` 用数组不用 JSON Pointer，因为 `{dir}` 里有 `/`。写回的规则和现在一样：读不懂不动、先写临时文件再换过去、
保留权限、只改这一项（TOML 和现在的 codex 一样只在末尾追加）。`revoke` 按 `scope` 决定：`worktree` 删掉这一项，
`repo` 不删。

### 钩子 `[hooks]`

设置文件用模板，事件用和会话记录一样的匹配写法：

```toml
[hooks]
args = ["--settings", "{settings}"]
events = { SessionStart = "1.0.62", PermissionRequest = "1.0.62" }
# 每个事件在设置文件里的样子，{event}、{command} 会被换掉；合起来放在 settings_root 下
settings_item = { "{event}" = [{ hooks = [{ type = "command", command = "{command}", timeout = 10 }] }] }
settings_root = "/hooks"

[[hooks.on]]
when = { "/hook_event_name" = "SessionStart" }
session = "/session_id"

[[hooks.on]]
when = { "/hook_event_name" = "PermissionRequest" }
approval = { tool = "/tool_name", input = "/tool_input" }
```

`HookEvent` 只有两种（会话编号、等授权），声明的输出就只能是这两种，以后加一种就在这里加一个键。

### 聊天 `[chat]`

协议不做成声明。新的 Agent 有 ACP 就写 `protocol = "acp"`；没有的只能在终端里用。
`claude`、`codex` 两个协议留在 `duolo-chat`，名字以后改成 `claude-stream-json`、`codex-app-server`
（旧名字照样认），说的是协议而不是产品。

## 二、外部程序

声明写不出来时，插件带一个程序（放在插件目录里，或者是 PATH 里的命令），声明里写它在哪、管哪几件事：

```toml
[adapter]
command = "toy-duolo"                # 相对插件目录，或者 PATH 里的命令
args = []
provides = ["transcript.locate", "transcript.session_id", "transcript.parse"]
```

- **怎么问**：一行一条 JSON，问 `{"id":1,"method":"transcript.locate","params":{"data":…,"worktree":…,"since":…}}`，
  答 `{"id":1,"result":[…]}`。方法和参数一一对应现在的 `Format`、`Store`、`hooks::Format` 的函数，
  `result` 的形状和声明的输出一样（`Entry`、`HookEvent`）。
- **什么时候启动**：第一次用到时启动，一直留着，Agent 的任务都结束后关掉；结束整棵进程树
  （`duolo_core::process` 的 `spawn_tree`）。不在引擎的锁里问它。
- **出错**：超时（一秒）、退出、答不上来，这一项当作没有（和现在 `format` 不认识时一样），
  环境检查里提示"插件的程序出错了"，带最后几行错误输出，文案走 `UserError`。
- **只问不改**：会话记录、钩子只读；信任要改 Agent 的配置文件，所以 `trust.grant` 交给它自己写，
  Duolo 只把路径给它（跟 Duolo 直接写比，不多也不少）。
- **和声明一起用**：`provides` 里有的问程序，没有的照声明。`transcript.parse` 可以留给声明，只把找文件交给程序，
  这样每行不用过一次进程。

## 三、内置代码

现在的 `format = "claude"` 这些照样认，作为预置的写法。能写成声明的（claude、codex、pi 的会话记录，三种信任，claude 的钩子）
改成随插件带着的声明，代码删掉；conformance 拿 fixtures 对比改之前和改之后读出来的一样。写不成声明的（grok 的会话记录）
先留在 Rust 里，名字改成说格式本身的（`grok-chat-history`），旧名字照样认。

完成以后 `only_plugins_know_product_names` 能把 `duolo-agent/src` 从白名单里去掉，只剩 `agents/` 目录和 `duolo-chat` 的协议。

## 兼容

- 现在的声明一个字不用改。新字段都可以不写；`format` 和 `layout` 同时写算写错。
- `schema` 还是 1：新字段只是加，没有改意思。旧版 Duolo 遇到新字段会报"不认识的字段"，提示用户升级 Duolo，正好。
  只有改了已有字段的意思才升到 2，到时旧版直接说"这个插件要更新的 Duolo"。
- 外部程序的问答带 `"version": 1`，以后加方法不升版本，改形状才升。

## 怎么测

- 内置插件：`cargo test -p duolo-engine conformance` 照旧，每种写法都拿 fixtures 跑一遍。
- 用户的插件：新加 `duolo agent check <目录>`（文案走 i18n），读声明、把插件目录里的 `fixtures/` 跑一遍
  （和内置插件的 fixtures 一个格式），有外部程序的就真的启动它问一遍，打印哪一项读出了什么、哪一项不对。
  作者不用会 Rust、不用 clone 仓库也能自己验证。

## 分几步做

1. 信任文件夹改成声明（最简单，三个现成的例子）。删掉 `trust.rs` 里的三种实现，换成一份通用的。
2. 钩子改成声明。
3. 会话记录的声明（`layout`、`entries`），pi、claude、codex 迁过去，grok 留着。
4. `duolo agent check`。
5. 外部程序（`[adapter]`），先只开 `transcript.*`，有人要了再开别的。
6. 聊天协议改名（只是名字）。

每一步都能单独发版，做完一步就把 [agents.md](agents.md) 的声明说明一起改了。

## 不在这次范围里

- 从仓库或 URL 安装、升级、停用插件，签名校验，设置里的插件管理界面：等格式稳定了再做。
- 插件扩展 Agent 以外的东西（命令、界面面板、外部集成）：现在没有具体需要，先不设计。
