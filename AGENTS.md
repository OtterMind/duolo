# 给 AI Agent 和贡献者的说明

- **代码注释、git 提交信息、PR 标题和说明一律用英文**，和你跟用户对话用什么语言无关。
  - 新写的注释用英文；改到一段旧的中文注释（哪怕只改一个字），整段换成英文。没碰到的旧中文注释不用专门去改。
  - 提交前用 `git diff --cached -U0 | grep '^+' | grep -P '[\x{4e00}-\x{9fff}]'` 查一遍，新加的行里有中文注释就改掉
    （`locales/*.json` 的译文和测试多字节字符的数据除外）。
- 架构和依赖方向见 docs/architecture.md：`core` 不依赖任何 crate，`engine` 不依赖 UI。
- 新功能先想清楚放在哪一层；和进程、终端相关的放 `duolo-pty`，和任务生命周期相关的放 `duolo-engine`。
- **内核不认识内置插件**：内核代码不依赖 `plugins/` 下的 crate、不写插件 id、不判断某个插件开没开；内置插件只通过
  `duolo-plugin-api` 和内核打交道，见 docs/builtin-plugins.md。`duolo-plugin-host/tests/boundary-allowlist.txt` 只许减不许增。
- **不写死任何 Agent 产品**：按 Agent 区分的事写进插件的声明（`crates/duolo-agent/agents/<id>/`），见 docs/agents.md。
  不靠认画面上的字：状态用 Agent 自己报告的、对话框提前避免，原则见 docs/agent-compat.md。
  替用户给 Agent 发消息用 `Engine::submit`，不直接粘贴加回车（会替用户选对话框里的选项）。
- 持久化的模型字段只增不改，新增字段带 `#[serde(default)]`。
- **引擎的锁里只做两件事：查内存里的状态、登记改动。** 不跑 git、不找程序、不等进程、不联网、不扫文件夹；这些放在
  `duolo_engine::ops`，按"拿锁取数据 → 放锁做慢事 → 拿锁再确认一次、登记"来写。启动时尤其如此：循环里一次处理多个的，每个之间放一次锁。
  - 放锁期间任务可能关了、Agent 可能已经启动、Duolo 可能正在退出：登记前重新检查，不沿用放锁前的判断。
  - 新加或改动拿锁的流程，用 `held::slow_calls` 写一条测试（照 `making_and_starting_a_task_runs_nothing_slow_under_the_lock`）。
- **主线程不等引擎的锁**：它一等，整个窗口就"未响应"。界面命令默认在 `duolo-app/src/in_order.rs` 的线程上跑，只有列在 `ON_MAIN` 里、
  碰不到引擎的留在主线程；菜单、托盘的回调要用引擎时另开线程。只要路径就用 `HostState::paths`，不为它拿锁。
  日志里出现 `engine: the window waited` 就是有人破了这条。
- 周期性的工作（轮询、起 git、界面的循环动画）先算清楚"每 N 秒 × 每个任务 × 每次的代价"：只在结果可能变时做、
  没变就退避、看不见就停；循环动画只动整个元素的 transform / opacity。量的时候算上主进程回收的子进程，见 docs/performance.md。
- 启动外部命令用 `duolo_core::process`（`command`、`Prompted`、`spawn_tree`），结束时用 `ProcessTree` / `Session::stop` 结束整棵进程树。
- 修改任务、项目状态只能通过 `Engine::update`（别的进程可能同时在改）；删除用户文件前先保存，见 docs/architecture.md 的"数据安全"一节。
- **所有给用户看的文字都必须支持多语言（14 种），默认英文**，规范见 docs/i18n.md。范围包括桌面界面、原生菜单、
  系统授权弹窗、报错、命令行输出和 `--help`、终端界面、写进数据的默认值。
  - 文案只有一份：仓库根目录的 `locales/*.json`。先加到 `locales/en.json`，再补齐其他 13 种语言。
  - 代码里不写死给用户看的句子：TypeScript 用 `t()`，Rust 用 `duolo_core::{t, tf}`；用占位符，不拼字符串。
  - 用户能处理的错误用 `UserError` 错误码（文案在 `error.*`），不返回写死的句子。
  - 测试数据和默认值用英文；只有测试多字节字符处理时才用其他语言。
  - 提交前 `cd app && pnpm build` 会检查语言包是否齐全、占位符是否一致、Rust 用到的键是否存在。
- **桌面应用支持 macOS、Windows、Linux**，见 docs/architecture.md 的"跨平台"一节。
  - 系统相关的代码集中放在 `duolo-app/src/platform.rs`（Rust）和 `app/src/lib/platform.ts`（界面）；按住说话在 `fnkey.rs`，原生菜单在 `main.rs`。
  - 不写死 `open`、`$HOME`、`/bin/sh`、unix 专属的 API；启动外部命令用 `duolo_core::process::command`，家目录用 `process::home_dir`。
  - 快捷键按 macOS 写法（`⌘⇧R`）定义和写进文案，Windows / Linux 上自动换算；判断按键用 `matches` / `modKey`，不直接看 `metaKey`。
  - 只有某个系统才有的说法（Finder、Dock、Fn、系统设置的路径）要按系统显示不同的文案。
- **手机端在 `mobile/`，iOS（Swift）和 Android（Kotlin）两份实现行为一致**，见 docs/mobile.md。改消息格式、列表规则先改
  `mobile/contract/*.json`，两端的核心库和测试一起改；界面不碰网络和数据库。
- 文案说清楚发生了什么、怎么处理；能用图标的不加文字说明，图标按钮要有翻译过的悬停提示。
- 桌面界面在 `app/`，只通过 `src/lib/api.ts` 调用后端；后端命令在 `crates/duolo-app/src/commands.rs`，只做参数转换。
  发给界面的数据结构在 `crates/duolo-host/src/view.rs`，与 `api.ts` 的类型保持一致。
- 提交前运行：`cd app && pnpm build`（类型检查），以及 `cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test --workspace`。
- **在 Duolo 的任务里运行时（环境变量里有 `DUOLO_TASK_ID`），不要自己退出或重启 Duolo**：你是 Duolo 的子进程，
  Duolo 一退出你就跟着结束，对话接不回来，新打开的 Duolo 也可能缺 PATH。构建好之后告诉用户，让用户自己重启。
- `README.md`（英文，默认）另有 13 种语言的译本 `README.<语言>.md`（语言代码同 `locales/`），内容一致，改英文版时同时改全部译本；
  每份顶部的语言切换行列出全部 14 种。`docs/guide.md` 和 `docs/guide.zh-CN.md`、`server/` 下的两份也一样要同步。
  README 只讲 Duolo 是什么、为什么用、怎么装；功能细节、快捷键、配置写进 `docs/guide*.md`。
