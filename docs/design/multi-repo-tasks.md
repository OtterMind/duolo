# 一个任务改多个仓库（方案）

状态（2026-12-18）：第一、二阶段基本完成。交互和 Orca 的 Multi-Repo Project 对齐，性能按 docs/performance.md 的规矩做得比它省。
- 任务：`Task.root / companions`；新建面板勾选其他仓库、每个仓库单独选基准分支（`TaskOptions.bases`）；命令行 `--repo` 可以写多次；
  worktree 并行建、全有或全无；同一分支名；链接 `AGENTS.md` 等；改动、文件 diff、改分支名、合并（先全部检查）、关闭（先全部保存）；
  每个仓库开 PR 并互相链接，可以开草稿（`--draft`）；fork；审阅提示和交接说明里写上每个仓库的 `git -C` 命令；顶栏和侧边栏的 `+N`；
  `duolo status --json` 的 `folder` / `checkouts`；手机端把仓库写成「api +1」（复用 `repo` 字段，两端不用改）。
- 项目：`Project.extra_repos`（从别处加的仓库）；新建面板仓库菜单里「克隆一个仓库到项目里」（项目本身是仓库时放在旁边）、
  「添加这台电脑上的仓库」、移除；添加项目时克隆多个到一个文件夹（逐个克隆、可取消）、勾选找到的几个仓库加成一个项目。
- 推送远端：每个仓库各自按基准分支跟踪的远端，没有就用 `origin`（和单仓库一样），没有单独的设置。
- 第三轮（对照 Orca 的做法）：改动面板的仓库筛选（Orca 的 `TaskFolderRepoFilterBar`：全部 / 单个仓库，带文件数）；
  PR 汇总标记（Orca 的 `TaskFolderPrStatusBadge`：「N/M 个 PR」，图标是检查结果里最差的，点开列出每个仓库的 PR；
  和 Orca 一样只在打开和点刷新时问，一个仓库一次 `gh pr list --json statusCheckRollup`，并行，不拿引擎的锁）；
  审阅副本照任务文件夹的样子放所有仓库，审阅者在副本的总文件夹里运行，改动文件每个仓库一节（Orca 没有独立的审阅者，它的 Agent
  都在总文件夹里，我们照这个思路做）；调度 bot 方案里的 `repos`，`duolo status --json` 列出项目的仓库。
- 还没做：随手项目和定时任务的项目合并。两者语义不同（定时任务的项目会 `git init`），Orca 也没有对应的东西，暂不合并。

## 为什么做

常见的需求要同时改两个仓库：后端加接口、前端接上；SDK 和用它的应用；服务和部署配置。现在只能拆成两个任务，
两个 Agent 互相看不到对方的改动，接口对不上要用户来回传话。Orca 用 Multi-Repo Project 解决：一个任务一个总文件夹，
里面每个仓库一个 worktree、分支名相同，Agent 在总文件夹里启动，一个会话跨仓库读写。

## 现状（已核对代码）

- 项目已经可以是「装了几个仓库的文件夹」：`Engine::repos_of` / `repos_in`（`duolo-engine/src/engine.rs`）往下找两层。
- 任务只对应一个仓库：`Task.repo / branch / base / worktree`（`duolo-core/src/model.rs`），新建任务面板单选（`NewTaskPanel.tsx` 的 `useRepos`）。
- 用到这几个字段的地方分两类：
  - **Agent 在哪儿干活**（按文件夹认）：启动和恢复会话、`trust_folder`、`live.rs` 的 `folder_sessions` / `watch_transcript`、
    `ops/history.rs` 的会话历史和导入、`usage.rs` 的 token 来源、`accounts.rs` 的上下文大小、`chat.rs`、调度 bot 的说明、
    命令行 `current_task`（按当前目录找任务）。
  - **git 操作**（按仓库认）：建 worktree（`NewTask::check_out`）、改动统计（`counted_diff`、`diffs.rs`）、git 信号
    （`outside_stamp` 的 `refs_paths`）、`changes.rs`（改动、文件 diff、基准分支、合并、PR）、审阅（`start_review_as`、`fork_of`、
    `session_spec` 里审阅者的提示）、交接说明（`handoff_text`）、换 Agent 和分出任务（`switch.rs`）、改分支名（`rename_branch`、
    `name_task_with_prompt`）、关闭（`begin_close` / `remove_worktree`）、自动归档和巡检（`automation.rs`、`patrol.rs`、`actions.rs`）。

## 设计

### 1. 数据：一个主仓库加几个伴随仓库

和 Orca 给「项目本身是 git 仓库」的做法一样：一个主仓库（anchor）加几个伴随仓库（companion）。

```rust
pub struct Task {
    // 原有字段不变：repo / branch / base / worktree / in_place 继续描述主仓库。
    /// The folder the task's agents run in when it spans several repositories; None for a one-repository task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// The other repositories the task changes, each checked out under `root`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companions: Vec<Checkout>,
}

pub struct Checkout {
    pub repo: PathBuf,      // main checkout the worktree is made from
    pub name: String,       // folder name under `root`, unique in the task
    pub branch: String,
    pub base: String,
    pub worktree: PathBuf,  // = root/name
}

impl Task {
    /// Where agents and terminals run: `root`, or the worktree.
    pub fn folder(&self) -> &Path;
    /// Every checkout, the main one first.
    pub fn checkouts(&self) -> impl Iterator<Item = CheckoutRef<'_>>;
    pub fn spans_repos(&self) -> bool { !self.companions.is_empty() }
}
```

磁盘上的样子：

```
worktrees/<项目>/<编号>-<名字>/      ← root，Agent 和终端在这里
├── api/      ← 主仓库的 worktree（task.worktree）
├── web/      ← 伴随仓库的 worktree
├── AGENTS.md ← 项目文件夹里的说明文件，链接过来
└── CLAUDE.md
```

为什么选「主仓库 + 伴随仓库」，不改成一个统一的列表：

- **旧版本读到新数据不出事。** 旧版本只认 `worktree`，看到的是主仓库的 worktree：Agent 在 `api/` 里启动（能用，只是看不到 `web/`），
  看改动、合并、关闭都只管主仓库。关闭时伴随仓库的 worktree 原样留在磁盘上，改动不会丢。
  反过来，如果把 `worktree` 指向 root，旧版本会对一个不是仓库的文件夹跑 git。
- **现有的每条路径都不会断。** 不改动的代码自然只作用在主仓库上，改一处多一个仓库的支持，可以分阶段上线。
- 只有一个仓库的任务 `root` 为 None、`companions` 为空，和现在完全一样。

### 2. 每条现有逻辑怎么处理

替换的规则只有两条：**按文件夹认的用 `task.folder()`，按仓库认的对 `task.checkouts()` 逐个做。**

| 功能 | 多仓库任务里的行为 | 改哪里 |
|---|---|---|
| 新建任务 | 先检查完所有仓库（分支名合法、没被占用、基准分支），再动手；不合格的什么都不建。worktree **并行建**，在锁外做 | `check_task`、`prepare_task`、`NewTask::check_out` |
| 分支名 | 所有仓库用同一个名字；自动起的名字要在每个仓库里都没被占用（`unique_branch` 对每个仓库都检查） | `prepare_task`、`rename_branch`、`name_task_with_prompt` |
| `.env` 等被 git 忽略的文件 | 每个仓库从自己的主仓库复制，各自按自己的 `.worktreeinclude` | `copy_ignored` |
| 项目的初始化命令 | 在 root 里运行一次（命令可以写 `cd api && pnpm i`）；以后可以给每个仓库单独设 | `shells.rs` |
| 启动和恢复 Agent、会话历史、导入会话 | 用 `folder()`。Claude 和 Codex 的会话按目录存，root 就是会话的目录 | `session_spec`、`live.rs`、`ops/history.rs` |
| 信任文件夹 | 给 root 记信任；Codex 按仓库记的信任对每个仓库各记一次。关闭任务时都删掉 | `trust_folder`、`finish_close` |
| 侧边栏和顶栏的 +/- 统计 | 各仓库加起来 | `counted_diff`、`diffs.rs` |
| 改动面板 | 按仓库分组，路径带仓库前缀（`api/src/x.ts`），这正好是相对于 root 的路径；可以筛选「全部仓库 / 某一个」 | `changes.rs`、`ChangesPanel.tsx` |
| 行评论发给 Agent | 路径相对于 root，Agent 就在 root 里，直接能用 | `comments_message` |
| 基准分支 | 每个仓库一个；顶栏的基准分支选择按仓库列出 | `set_base`、`task_branches` |
| 审阅 | 审阅者在 root 里运行；提示里按仓库列出 `api/` 的 fork 点、`web/` 的 fork 点；写到文件里的 diff 是几个仓库合并起来的，路径带前缀 | `review_prompt_for`、`start_review_as`、`fork_of` |
| 交接说明、换 Agent | 交接说明里按仓库写提交记录；换 Agent 在同一个 root 里换 | `handoff_text`、`switch.rs` |
| 分出新任务（fork） | 每个仓库都做快照，新任务包含同样的这几个仓库 | `switch.rs` 的 `prepare_switch`、`add_worktree_like` |
| 合并 | 先检查完每个仓库（能不能合、有没有冲突），全部能合才动手；某个仓库合到一半失败，报出哪些已经合了 | `changes.rs::merge_task` |
| 开 PR | 每个仓库一个 PR，PR 说明里互相链接；已经开过 PR 的仓库跳过 | `changes.rs::pull_request`、`PublishDialogs.tsx` |
| 从 issue 建的任务 | issue 属于主仓库；主仓库的 PR 写 `Fixes #123`，其他仓库的 PR 写 `Part of owner/repo#123` | `issues`、`default_pr_text` |
| 关闭、归档、移除项目 | 先检查完每个仓库都能保存（包括有嵌套仓库的情况）再动手：每个仓库都先改名到一边，任何一个保存失败就全部改回来，任务保持原样。最后删 root 时**先删链接本身，不跟进链接**，再删文件夹 | `begin_close`、`remove_worktree`、`automation.rs` |
| 清理构建产物、巡检、空闲自动归档 | 对每个仓库都做；「有没有改动、多久没动」按所有仓库合起来算 | `actions.rs`、`patrol.rs`、`automation.rs` |
| 调度 bot 的方案 | 方案里的任务可以写 `"repos": ["api", "web"]`；说明里加一句什么时候该用一个跨仓库任务、什么时候拆开 | `dispatch.rs`、`PlanTask` |
| 命令行 | `duolo new --repo api --repo web`；`duolo status` 显示分支加「+1 个仓库」，`--json` 带 `checkouts` 数组；`current_task` 按当前目录在 root 或任意一个仓库的 worktree 里都能找到任务 | `duolo-cli` |
| TUI | 顶栏显示分支和仓库数 | `duolo-tui` |
| 界面数据 | `TaskView` 加 `checkouts: CheckoutView[]`（名字、分支、基准分支、+/-、PR）；`branch` / `base` 仍然是主仓库的，旧界面照样能显示 | `view.rs`、`api.ts` |
| 手机 | 列表显示「api +1」，详情按仓库列出；先改 `mobile/contract`，iOS 和 Android 两端一起改，字段可以缺省 | `phone.rs`、`mobile/` |
| 插件 `task.create.before` | 改的分支名对所有仓库生效；事件里加一个可以缺省的仓库列表（只加字段） | `duolo-plugin-api` |
| 远程主机（WSL 等） | 引擎在主机上运行，路径都是主机上的，不需要额外处理 | — |

没有提交的仓库（没法建 worktree）：新建任务时不能勾选，悬停提示说明原因。Orca 支持把不是 git 的文件夹链接进来，放到第三阶段。

### 3. 项目：建的时候就能选多个仓库，建好了也能再加

现状（已核对代码）：
- 「从 GitHub 克隆」只接受一个地址，克隆到 `~/DuoloProjects/<仓库名>`，这个仓库就是项目（`duolo-app/src/commands.rs::clone_project`）。
  取消用的是一个全局开关 `clone_cancel`，同时只能克隆一个。
- 「这台电脑上找到的仓库」点一个加一个，每个都成了单独的项目。
- 只有「打开一个装着几个仓库的文件夹」才能得到多仓库的项目。
- **项目本身是 git 仓库时，没法再加第二个仓库**：`repos_in` 只返回它自己；`add_repo` 只能新建空仓库，而在仓库里面建又会变成嵌套仓库。
  用户最常见的起点恰好就是「已经有一个单仓库项目，现在要加上前端仓库」。

数据：项目可以记下不在它文件夹里的仓库。

```rust
pub struct Project {
    // ...
    /// Repositories of the project outside its folder (added from elsewhere, or cloned next to a project that is
    /// itself a repository). The folder's own repositories are still found by scanning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_repos: Vec<PathBuf>,
}
```

`repos_of` 返回「扫描到的仓库 ∪ `extra_repos`」，去掉已经不存在的。旧版本不认这个字段，只是看不到额外的仓库。
从项目里移除一个仓库，只是从列表里删掉，**不删磁盘上的文件**。

交互：

- **添加项目 → 从 GitHub 克隆**：
  - 地址框可以一行一个，填多个地址；也可以点「从我的 GitHub 选」，用 `gh repo list` 列出仓库，勾选多个（只在点开时查一次，缓存起来）。
  - 只选一个时和现在一样。选了多个时，多出一栏「项目名」（默认取第一个仓库的名字），克隆到 `~/DuoloProjects/<项目名>/<仓库名>`，
    项目就是 `<项目名>` 这个文件夹。
  - 同时最多克隆 3 个，每个仓库一行进度，可以单独取消或重试：取消开关改成每个克隆一个。
    某个仓库失败了，不影响其他的，项目照样建好，失败的那个可以在「仓库…」里重试。
- **添加项目 → 这台电脑上的仓库**：改成可以勾选。勾选多个时问一句「合成一个项目」还是「各自建项目」：
  - 都在同一个父文件夹里，且父文件夹不是家目录或磁盘根目录：项目就是那个父文件夹。父文件夹里没勾选的仓库，新任务时不默认勾选。
  - 散在不同位置：以第一个仓库为项目，其他的记进 `extra_repos`。
- **把几个文件夹一起拖进窗口**：和上面勾选多个的处理一样。
- **项目菜单 → 仓库…**（对应 Orca 的 Project Settings → Repositories & folders）：
  - 列出项目的仓库；每个仓库可以设默认的基准分支，以及新任务默认是否勾选。
  - 「添加仓库」有三种来源：从 GitHub 克隆（同上，可以多选）、选这台电脑上已有的文件夹、新建空仓库（就是现在的 `add_repo`）。
  - 克隆到哪里：项目是普通文件夹时克隆到项目文件夹里，扫描就能找到，不用记；项目本身是仓库时，克隆到它旁边
    （`~/DuoloProjects/<仓库名>`），记进 `extra_repos`，不建嵌套仓库。
  - 加仓库只影响新任务，已有的任务不变（第三阶段再做「把仓库加进这个任务」）。
- **新建任务面板**的仓库区里也有「添加仓库」，打开的就是上面这个，加完自动勾选。

这样从单仓库升级成多仓库就不需要单独的入口：在已有项目里加一个仓库就行。
Orca 要先「Upgrade to Multi-Repo Project」，我们这里不需要这一步。

### 4. 交互（和 Orca 对齐）

- **项目**：见第 3 节。装了几个仓库的文件夹本来就是多仓库项目，单仓库项目加一个仓库就变成多仓库项目，不加新概念。
- **新建任务面板**（`⌘N`）：把仓库单选改成可展开的「仓库」区，每行一个勾选框加基准分支。默认勾选这个项目上次用的那组仓库
  （现在只记一个，改成记一组）；只勾一个时和现在完全一样。分支名一栏所有仓库共用。
- **任务里面**：
  - 顶栏的分支后面加一个 `+1` 标记，点开看每个仓库的分支、基准分支和改动。
  - 改动面板按仓库分组，顶部可以切换「全部仓库 / api / web」，可以按文件、按仓库取消勾选，然后批量提交、推送。
  - 合并、PR 按钮作用在勾选的那几个仓库上；侧边栏和顶栏显示「1/2 PR」的汇总，没开的仓库可以单独补开。
- **比 Orca 多做的**：任务菜单里可以「把仓库加进这个任务」（第三阶段）。Orca 只能在新建时选，加一个仓库只是多建一个 worktree，
  Agent 下一轮就能看到；同时给 Agent 的收件箱发一句说明（用 `Engine::submit`）。

### 4.1 和 Orca 逐步对照

依据：orca.dev 的 multi-repo-projects、worktrees、first-session、review/commit-push、review/github、settings 几页文档（2026-12-18 读）。
Orca 文档没写到的地方标为「未写明」，没有在 Orca 应用里实际试过。

| 步骤 | Orca | Duolo（本方案） | 结论 |
|---|---|---|---|
| 加一个仓库 | 侧边栏 Add Repo，选本机目录 | 「添加项目」`⌘O`：打开、新建、克隆、选本机找到的仓库，或拖进窗口 | 一致，Duolo 入口更多 |
| 加装着几个仓库的父文件夹 | Add project 选父文件夹，扫描出仓库（包括被根目录 `.gitignore` 忽略的），可以选「分开导入」或「合成一组」 | 选父文件夹就是一个多仓库项目；勾选多个仓库时问「合成一个项目 / 各自建项目」 | 一致（`find_repos` 直接看有没有 `.git`，被忽略的子仓库也能找到）；**补上**：扫描只看两层，更深的仓库在「仓库…」里手动加 |
| 从 GitHub 克隆 | Add project 里没有写明；只有 Run on 远程主机时能克隆 | 一个或多个地址，或者从 `gh repo list` 勾选 | Duolo 更多 |
| 以后再加仓库 | Project Settings → Repositories & folders → Add：选已有仓库、从磁盘加仓库或普通文件夹、重新扫描 | 项目菜单 → 仓库… → 添加仓库：克隆、选已有文件夹、新建空仓库；打开时自动重新扫描 | 一致，Duolo 多克隆 |
| 每个仓库的设置 | Remote（默认 `origin`）、Base branch | 默认基准分支、新任务是否默认勾选；**补上 Remote**：`Project.repo_settings` 里按仓库记推送用的远端 | 补齐 |
| 单仓库项目升级成多仓库 | 分组菜单里 Upgrade to Multi-Repo Project | 不需要这一步：加一个仓库就是多仓库项目 | Duolo 少一步 |
| 打开新建面板 | 新建 workspace 的快捷键未写明；`⌘K` 搜不到时有「Create worktree」一行 | `⌘N`，或项目后面的 + | **补上**：`⌘K` 搜不到任务时最后一行显示「新建任务：<输入的内容>」 |
| 面板里先写什么 | 先起名字（可以关联 PR、issue），分支名从名字来 | 先写需求，标题和分支名由 AI 从需求起 | 故意不同：Duolo 写完需求就开工 |
| 选仓库 | 可以展开的 Repos 区，每个仓库设起始分支；默认选哪些未写明 | 可以展开的「仓库」区，勾选框加每个仓库的基准分支；默认是这个项目上次用的那组 | 一致 |
| 分支名 | 所有仓库相同；Advanced 里可以改；和伴随仓库重名时要用户换一个 | 所有仓库相同；可以改；自动起的名字在每个仓库里都不重名，用户自己写的名字重名时，提交前就提示 | 一致，自动起名省一步 |
| 关联 issue | 必须是这个 workspace 的仓库里的 | 属于主仓库 | 一致 |
| Agent 启动 | 选中的 Agent 作为第一个标签启动；不自动发需求（文档让你自己粘） | 自动带着需求启动 | 故意不同 |
| Agent 和终端在哪个目录 | 任务的总文件夹 | 同上 | 一致 |
| 上层的说明文件、普通文件夹 | 链接进任务文件夹，写的就是原文件 | 同上（普通文件夹放到第三阶段） | 一致 |
| 看改动 | Source Control 面板：「所有仓库 / 某一个」筛选，可以按文件、按仓库取消勾选 | 改动面板按仓库分组，同样的筛选和勾选 | 一致 |
| 提交、推送 | 暂存 → 提交（`⌘↵`，可以用 AI 写提交信息）→ 推送；有暂存的仓库只提交暂存的；不会悄悄强推 | 「合并」「提 PR」一步完成：先提交没提交的改动（提交信息可以改），再合并或推送 | 故意不同：少几步。**补上**：多仓库时一个对话框里列出勾选的仓库，提交信息默认共用，可以分开改 |
| 开 PR | 每个仓库的 Create PR：确认基准分支、标题、说明、草稿，可以用 AI 写 | 每个仓库一个 PR，说明里互相链接，一次开好勾选的几个 | Duolo 少重复操作。**补上「草稿」选项** |
| PR 汇总 | Source Control 栏里的 `2/3 PRs` 标记，带 CI 状态；点开 PR，没开的单独补开 | 侧边栏和顶栏的 `1/2 PR` 标记 | **CI 状态提前到第二阶段**（单仓库任务现在也没有 PR 状态，一起补） |
| 合并 | 在 PR 页面合并：自动合并、合并队列 | 本地合并到基准分支；PR 在 GitHub 上合并 | 现有做法不变 |
| 删除 workspace | 右键删除或 `⌘⇧⌫`，要确认；文档要求先在每个仓库里提交或 stash，git 删不掉时出现 Force Delete；没合并的分支保留并提示 Review N Branches | `⌘⇧W` 关闭：每个仓库没提交的改动自动提交到分支再删，分支保留；有一个保存不了就都不删，说明原因 | Duolo 更安全，不需要强制删除 |
| 归档 | 右键菜单里有归档，和删除有什么不同未写明；可以设归档前运行的脚本 | 归档、空闲自动归档，都先保存 | Duolo 更多 |
| 成员变化 | 只影响新任务 | 只影响新任务；第三阶段可以把仓库加进已有任务 | Duolo 更多 |

习惯上故意不同的只有三处：先写需求而不是先起名字、Agent 自动带着需求启动、提交合并一步完成。
这三处都是 Duolo 现在的核心体验，并且都更省步骤，所以保留。其余操作和 Orca 一致，用过 Orca 的用户找得到同样的入口。

### 5. 性能：比 Orca 省在哪儿

- **改动统计按仓库缓存，只算可能变了的。** `diffs.rs` 的缓存按（任务, 仓库）存，沿用现在按需要分级的做法（Agent 在写、用户正看着才算）。
  git 信号 `refs_paths` 对每个仓库都 stat，只有指针变了的那个仓库重算，其他的直接用缓存。
- **Agent 一轮结束时**（`Diffs::touch`）会重算这个任务的所有仓库。一个任务通常只有 2–3 个仓库，只在一轮结束时算，
  不是周期性的，仍然至少隔 3 秒；某个仓库连续几次没变就退避。代价是「每轮 × 仓库数」个 git，不是「每 N 秒 × 仓库数」。
- **看不见就停。** 改动面板只在打开时算文件级的 diff；窗口隐藏时降级，和现在一样。
- **建、关、合并都并行，并且都在锁外做**：几个仓库的 `git worktree add`、保存、删除各开一个线程（放在 `duolo_engine::ops`），
  耗时等于最慢的那个仓库，而不是加起来。
- **新建任务面板的仓库列表要缓存。** `repos_in` 往下扫两层，最多 200 个；按项目文件夹的修改时间缓存，不用每次打开面板都扫。
- **PR 状态不轮询**：只在任务页面可见时，用一次 `gh api graphql` 同时查所有仓库的 PR（一个进程），不是每个仓库各起一个。

## 数据安全

- 关闭任务时，每个仓库都按现有的「不丢改动」规则保存，而且是**全部都能保存才删**（见上表）。
- root 里链接进来的 `AGENTS.md` 等文件：删的时候只删链接。Windows 上文件用硬链接（同一个磁盘、不需要权限），不行就复制；
  文件夹用 junction。Rust 的 `remove_dir_all` 不跟进符号链接和 junction，但还是先删掉链接，再删文件夹。
- 链接进来的文件改了就是改原文件。界面上要告诉用户，和 Orca 的提示一样。

## 分阶段

1. **能用**：`Task.root / companions`、`folder()` / `checkouts()`；`Project.extra_repos` 和「仓库…」里的添加仓库
   （克隆、选已有文件夹）；添加项目时可以克隆多个、勾选多个；新建任务面板多选、命令行 `--repo` 可以写多次；Agent 在 root 里运行；
   改名、+/- 统计、改动面板分组；关闭、归档的保存和全有或全无；信任、会话历史；`view.rs` / `api.ts` 和 14 种语言的文案。
2. **对齐 Orca**：每个仓库的基准分支和推送远端、审阅、合并、PR（草稿、互相链接）和带 CI 状态的汇总标记（只在可见时查，
   单仓库任务一起有）、fork 和换 Agent、交接说明、`⌘K` 搜不到时新建任务、调度 bot 的方案、手机两端、命令行 `status`。
3. **超出 Orca**：中途把仓库加进任务、链接不是 git 的普通文件夹。

每个阶段都跑现有的测试，并加上两个仓库的测试（`engine.rs` 里已经有 `api` / `web` 两个仓库的测试数据）：
建任务失败时什么都不留、关闭时有一个仓库保存不了就全部保留、旧版本的数据照样能读、改名时分支名在每个仓库里都没被占用。
