# 让 Agent 自己装好、用起来：先自己修，再让本机的 AI 修，最后才让用户用 AI 修（方案）

状态（2026-12-17）：已实现，基于 origin/main `00179a17`。实现过程中用户定了：**参考 Orca 和 T3 Code，它们没有的就不做，
做简单一点**（两家都不替用户装 Node，也不换镜像、不按报错自动修复）。所以第一级只剩"找得到"和"说清楚"，下面 1.2、1.3 里
"Duolo 自带 Node""换镜像重试""认出错误后自动修"都**没有做**（做过，已删掉）。现在的做法：

- **找得到**（1.1）：Windows 从注册表重读 PATH，加上常见安装位置（npm、pnpm、Yarn、Scoop、Volta、fnm、mise、Bun、nvm-windows、
  winget）；macOS、Linux 的兜底目录补上了 fnm 的 XDG 位置、nvm 的默认版本、macOS 的 `~/Library/pnpm`。插件的 `bin_dirs`
  可以写 `{LOCALAPPDATA}`：Codex、Antigravity、Qwen、oh-my-pi 官方 Windows 安装器的目录（和官方脚本核对过）。
- **客户端里自带的 CLI**（1.1 最后一条，改成做了，和 Orca 一样）：插件声明 `[install].bundled`（客户端里这个命令的完整路径），
  只有 PATH 和兜底目录里都找不到时才用，只用来找这一个命令，不把客户端的文件夹加进任何 PATH（`process::set_fallback`）。
  Windows 商店版用 `{package:<包系列名>}` 从注册表查安装位置（`process::store_package_root`）。现在只有 codex 写了
  （Codex、ChatGPT 客户端，路径按 Orca 的）：装了客户端就能直接用 Codex。和 Orca 一样在找命令时才查、结果信 30 秒：
  商店版的文件夹名带版本号，Duolo 开着时客户端升级或新装都能跟上。客户端带的太旧时，"升级"是装一份用户自己的 CLI
  （排在客户端的前面，Orca 也这样），不在客户端的只读目录里运行升级命令。
- **找 nvm 的默认版本**：顺着别名找到底（`default` → `lts/*` → `lts/jod` → 版本号），和 nvm 自己一样。
- **能不用 npm 就不用**：有官方原生安装脚本的改用脚本（OpenCode、Copilot、oh-my-pi），不再受 Node 版本影响。
- **装之前查 Node**（1.2 第一条）：npm 装的插件，装之前查包的 `engines.node`，用户没有 Node 或者太旧时不运行 npm，
  直接说"需要 Node.js X，到 nodejs.org 装好再试"。
- **失败时说清楚**（1.3 的识别规则还在，只用来说原因）：没装 Node、Node 太旧、没权限、连不上网，各一句话；不自动重试。
  只看 npm 的报错，不看警告（依赖的 `npm warn EBADENGINE` 不是失败的原因）。发给 AI 的安装输出最多 60 行、4000 个字符
  （本机 Agent 从命令行拿到它，Windows 上经过 `cmd.exe` 时最长 8191 个字符）；查 Node 时就停下的，写上需要哪个版本。
- **第二级、第三级照旧**：让本机另一个 Agent 在同一个安装窗口里帮你装（在 Duolo 自己的空文件夹 `~/.duolo/setup-help`
  里启动，提前记下信任）；或者"复制给你的 AI"，装了客户端的再给一个"打开 X"按钮。Windows 上提示词里不说 sudo、shell 配置。
- Windows 的终端（ConPTY）按"屏幕是空的"从左上角开始画：安装命令启动前，Duolo 先把自己说过的几行推进回滚区。
- 安装命令本来就用 `-ExecutionPolicy Bypass` 运行，PowerShell 执行策略那条规则不需要。
- Windows 上的 ChatGPT 和 Codex 客户端是微软商店版：用 `Packages` 下的文件夹认出装了，用 App 执行别名
  （`WindowsApps/chatgpt-desktop.exe`）打开，在真机上核实过。其他客户端的路径
  （`{LOCALAPPDATA}/Programs/<名字>/<名字>.exe`，Electron 应用的默认安装位置）还没在真机上逐个核实；写错了只是少一条提示。

下面是讨论稿原文，留作记录。

## 为什么做

同一天收到的三个反馈，结果都是"一个 Agent 都用不了"，用户只看到一句看不懂的提示：

1. **Windows，装了 Qoder 和 Codex，切换不了 Agent。** 截图里所有 Agent 都没检测到，连 claude 也报"无法启动 claude，请确认已安装并在 PATH 中"。
   Windows 上 Duolo 只用自己启动时继承的 PATH，不像 macOS、Linux 那样会重读登录 shell 的 PATH（`shell_env` 只在 unix 上有）。
   所以 Duolo 开着的时候装了 Node 或者 CLI，点"重试"也没用；关掉窗口后 Duolo 还在托盘里运行，PATH 也一直是旧的。
   另外，任务栏上是 Claude 桌面版，用户装的可能是客户端而不是 CLI。
2. **Mac，装的是 ChatGPT、Antigravity 等客户端，没装 CLI。** 新建任务的菜单里全是"未安装"。
   只有 claude、codex 两个插件写了 `[account].apps`，其他的认不出用户已经有账号；菜单里也只写"未安装"，
   不会说"你装了 ChatGPT，一键装上 Codex 就能用"。
3. **Mac，一键安装 DeepSeek Harness 报 `npm error code ETARGET No matching version found for @deepseek-ai/dsh@*`。**
   已复现：`@deepseek-ai/dsh` 只有预发布版本，`latest`（0.3.0-rc.3）要求 Node `^24.22.3 || >=26.13.1`。
   用户的 Node 不满足要求时，npm 跳过 `latest`，又找不到别的正式版，就报"没有这个版本"。真正的原因是 Node 太旧，提示里一个字都没提。

## 原则

按顺序走，前一级修不了才走下一级：

1. **Duolo 自己修**：找得到的命令就用，缺什么就自己补（Node、PATH、镜像），不让用户看到问题。
2. **让本机的 AI 修**：本机只要有一个能用的 Agent，就让它带着完整的情况去修，用户看着、在需要时批准。
3. **让用户用 AI 修**：本机一个能用的 Agent 都没有，就给用户一段写好的话，复制到他自己的 AI（ChatGPT、Claude 客户端、网页版都行）。
   正好这类用户大多装了客户端（反馈 2）。只有这一级才需要用户自己动手。

每一级都要遵守：

- 不写死 Agent 产品：按 Agent 区分的写进插件声明（`crates/duolo-agent/agents/<id>/`）。识别错误的规则只针对通用工具
  （npm、node、curl、PowerShell、权限、网络），不针对某个 Agent。
- 不动用户的系统：不用 sudo，不升级用户自己的 Node，不改用户全局的 npm 配置和 shell 配置。Duolo 补的东西放在 `~/.duolo/` 下面。
- 修完自动重新检查，不让用户自己去点"重新检查"。

## 第一级：Duolo 自己修

### 1.1 找得到已经装好的

- **Windows 重读 PATH**：从注册表读用户和系统的 `Path`（`HKCU\Environment`、`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`，
  展开里面的 `%VAR%`），合并进 `process::add_search_dirs`。在三个时机读：启动时、一键安装成功后、启动 Agent 报找不到命令时。
  和 unix 上的 `shell_env::refresh_path` 是对称的，放在 `duolo-app/src/platform.rs` 或 `shell_env` 旁边的 Windows 实现里。
- **Windows 常见安装位置**：和 unix 的 `install_dirs` 一样，补上 `%APPDATA%\npm`、`%LOCALAPPDATA%\pnpm`、`~\.local\bin`、
  `~\scoop\shims`、`%LOCALAPPDATA%\Volta\bin`，以及 nvm-windows 和 fnm 当前用的那个版本。
- **用户换过的全局目录**：`npm config set prefix D:\…` 之后命令装在那里，npm 不会把它加进 PATH。读 `~/.npmrc`、Node 旁边的 `etc\npmrc`
  里的 `prefix`（pnpm 的 `global-bin-dir`），以及注册表里的 `NPM_CONFIG_PREFIX`、`PNPM_HOME`、`VOLTA_HOME`、`BUN_INSTALL`、`SCOOP`、`UV_TOOL_BIN_DIR`。
  只读文件和注册表，不运行 `npm prefix -g`（Windows 上要几百毫秒到一秒）。
- **官方安装脚本的目录**：Windows 上的默认目录和能换目录的变量（`CODEX_INSTALL_DIR`、`KIMI_INSTALL_DIR`……）写进各插件的 `bin_dirs`。
  脚本一般会写进用户 PATH，写不成或用户不让写时靠它找到。
- **都找不到的**：用户自己选程序在哪（设置 → Agent 的文件夹图标，或安装失败的窗口里）。存在设置的 `agent_locations` 里，排在 PATH 和常见目录
  后面，按命令名找到它（`process::set_chosen`）。先核对文件名、运行一次 `--version`，选成桌面客户端或 `dsh` 时说明要选哪个。
- **装了一半的**：DeepSeek Harness 官方的 `dsh` 不带终端界面，Duolo 用的是 `dsh-tui`。只找到前者时（`[install].part`）说明还缺什么，不说"未安装"。
- **认出客户端**：给有桌面客户端的 Agent 补 `[account].apps`，写上 macOS 和 Windows 的路径
  （Antigravity、CodeBuddy、Qoder、Cursor、Kiro……，每个路径都要先核实再写）。codex 补上 Windows 上 ChatGPT、Codex 客户端的位置。
- **客户端里自带的 CLI**（以后做，要先核实）：有的客户端里带着 CLI 程序。插件可以声明 `[install].bundled = { macos = [...], windows = [...] }`，
  找不到独立安装的 CLI 时用它。默认不做：它的版本跟着客户端变，Duolo 要用的参数不一定都有。

### 1.2 装得上

- **装之前先查前提**：用 npm 装的插件已经写了 `[install].npm`（包名）。装之前先查 registry 里 `latest` 的 `engines.node`，
  和用户的 `node --version` 比较，这样插件里不用手写一个会过时的版本号（dsh 的注释写的"Node 24.9"已经过时了）。
  包里的 `dependencies` 只看第一层，也一样处理（dsh-tui 依赖 dsh）。不是 npm 的插件可以手写 `[install].requires = { node = "..." }`。
- **缺 Node 或者 Node 太旧，Duolo 自己补**：插件宿主已经能下载 Node（`duolo-plugin-host/src/node.rs`：固定版本、校验 SHA-256、
  有 npmmirror 镜像）。把它挪到内核也能用的地方（`duolo-core` 或者一个小 crate），支持下载指定大版本里最新的一版，然后用这个 Node 带的 npm
  装到 Duolo 自己的位置：`npm install -g --prefix ~/.duolo/runtime/agents/<id> <包>`。再把那个 `bin` 加进
  `add_search_dirs`；启动这个 Agent 时，把那个 Node 放在它的 PATH 最前面。用户自己的 Node 和全局 npm 都不动。
  - 这样装的 CLI 只在 Duolo 里能用，用户在自己的终端里运行不了。设置里的 Agent 页要显示"由 Duolo 管理"，以及装在哪里。
  - 用户的 Node 本来就够新的话，照旧用用户自己的 `npm install -g`，装在大家都找得到的地方。
- **Windows 上缺安装命令**：只写了 `| bash` 的插件在 Windows 上只能复制命令（`InstallSpec::runnable`）。官方有 PowerShell 安装方式的，
  补上 `windows = ...`（例如 qoder 国际版：qoder-cn 已经有 `irm https://qoder.com.cn/install.ps1 | iex`，国际版要核实对应的地址）；
  官方提供 npm 包的，Windows 上改用 npm 装；两样都没有的，插件写明不支持 Windows，菜单里显示"暂不支持 Windows"，不显示一条 bash 命令。
- **网络**：npm 下载超时或者连接被重置时，换 `--registry=https://registry.npmmirror.com` 重试一次，并在界面上说明换了镜像。
  不改用户的 npm 配置。

### 1.3 认得出错误

一键安装失败时，先用一组通用规则识别输出（安装窗口里本来就有完整的输出）。认出来的，能自动修就自动修再试一次；修不了的显示一句看得懂的话，
用 `UserError` 错误码，提示文字放在 `locales/*.json` 的 `error.*` 里：

| 输出里看到的 | 原因 | 处理 |
| --- | --- | --- |
| `ETARGET` / `EBADENGINE`，而且 `engines.node` 不满足 | Node 太旧 | 1.2 的自带 Node |
| `npm`、`node` 不是可运行的命令（`command not found`、`is not recognized`） | 没装 Node | 1.2 的自带 Node |
| `EACCES`，或者权限问题出现在全局目录 | 全局目录要管理员权限 | 改装到 Duolo 自己的位置 |
| `ETIMEDOUT`、`ECONNRESET`、`ENOTFOUND`、curl 的 `(6)`/`(28)` | 网络 | 换镜像重试；还不行就提示设代理 |
| PowerShell 的 `running scripts is disabled` | 执行策略 | 用 `-ExecutionPolicy Bypass` 再运行一次（只对这一次有效） |

规则写在一张表里，每条都有测试，用的是真实的报错输出。

## 第二级：让本机的 AI 修

第一级修不了（规则认不出、自动修过还是失败），而本机又有一个能用的 Agent（已经装好、已经登录）：

- 安装窗口里出现按钮"让 {agent} 帮你装好"。点了就新建一个任务，任务名写"安装 {目标 Agent}"，用 `Engine::submit` 把情况发给它：
  要装什么、用的安装命令、完整的输出、系统、架构、Node 和 npm 的版本、PATH，以及验收标准（`<command> --version` 能运行），
  外加几条约束：不用 sudo、不改用户的 shell 配置（要改的话先问用户）、装好之后说出命令所在的路径。
- 权限用"先问"模式，不管用户默认用的是什么模式：安装要运行命令、要改系统，每一步都要用户点头。
- 这个任务结束时，Duolo 重新检查环境；它报告的路径如果不在 PATH 里，就加进 `add_search_dirs`（并记在设置里，下次启动还在）。
- 写给它的话放在 `locales/*.json`，按当前界面语言发。

## 第三级：让用户用 AI 修

本机一个能用的 Agent 都没有，或者第二级也没修好：

- 按钮"复制给你的 AI"：复制的内容和第二级发给 Agent 的一样（情况、输出、验收标准、约束），开头写一句
  "我在用 Duolo，想装上 {agent} 的命令行版，下面是装的时候的报错，请一步一步告诉我怎么做"。
- 检测到客户端（`apps`）的，按钮旁边写上"可以粘到 ChatGPT（或 Claude）里"，再加一个按钮直接打开那个客户端。
- 用户照着做完回到 Duolo 时（窗口重新获得焦点），自动重新检查一次。

## 界面上的变化

- **新建任务的"谁写代码"菜单**：检测到客户端的 Agent 排在前面，写"你装了 {app}：点一下就能装好"。一个 Agent 都没装时，
  默认选中这一个，不再停在 Claude 上。
- **Bot**：一个 Agent 都没装时不报"无法启动 claude"，改成和新建任务一样的安装说明。
- **安装窗口**：失败时按这个顺序显示：认出来的原因和"自动修好"按钮 → "让 {agent} 帮你装好" → "复制给你的 AI"。
  现在只有一句"没有完成，看看上面的输出，再试一次"。

## 不做

- 不默认用客户端里自带的 CLI（见 1.1）。
- 不替用户升级系统的 Node、不改用户全局的 npm 前缀、不用 sudo、不写用户的 shell 配置。
- 不把 Duolo 自己装的 CLI 加进用户的系统 PATH。

## 分阶段

- **P0（把这三个反馈修掉）**：Windows 重读 PATH 和常见安装位置；补 `apps`，菜单里客户端优先；装之前查 `engines.node`，
  Node 太旧时提示得清清楚楚；qoder 国际版补上 Windows 安装命令（先核实）；修正 dsh 的注释。
- **P1**：Duolo 自带 Node，装到自己的位置；失败输出的识别规则；"复制给你的 AI"。
- **P2**：让本机的 Agent 代为安装；镜像重试；客户端自带的 CLI。

## 待定

1. Duolo 自己装的 CLI 只在 Duolo 里能用，可以接受吗？（建议可以：设置里写清楚装在哪里，需要的话用户自己把它加进 PATH。）
2. 国内用户是不是一开始就用 npmmirror，而不是等超时之后再换？（Node 的下载已经是这样做的。）
3. 第二级让 Agent 代为安装时，放进一个普通任务，还是交给 Bot？（建议放普通任务：用户能看到每一步，结束后可以归档。）
