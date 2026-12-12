# 第 7 步：数据库做成真正的插件

[builtin-plugins.md](builtin-plugins.md) 的第 7 步。已确认：数据库做成真正的插件，不放回内核。下面的方案四点都已确认，已经做完；和方案不同的地方见文末「实际做成的样子」。
大方向沿用 [plugin-design.md](plugin-design.md)「数据库能不能抽成插件」：宿主做出四种通用能力，数据库插件用它们实现，
之后别人写 Redis、Kafka、云日志插件，只需要写驱动和面板。这份文档把它细化到能动手的程度。

## 现在的样子

| 位置 | 做什么 | 越界 |
|---|---|---|
| `plugins/duolo.database/src/`（`duolo-db`） | 驱动：SQLite、PostgreSQL、MySQL/MariaDB，单条语句、结果上限 | 桌面应用直接依赖它 |
| `plugins/duolo.database/cli.rs` | `duolo db list/schema/query/execute` 和 `duolo db mcp`（stdio MCP） | 命令行用 `#[path]` 编进来 |
| `duolo-core/src/database.rs` | `Connection`、`Target`、`Access`、驱动目录、请求格式；写死 `duolo.database` | 插件 id 写在 core 里 |
| `duolo-core/src/model.rs` | `Project.databases`（连接和"项目里的任务默认"）、`Task.databases`（任务单独设的授权） | 数据存在 `state.json` |
| `duolo-engine/src/database.rs` | 每个写代码的进程一个令牌（`DUOLO_DB_SESSION`）、连接的增删、授权；按插件开关判断 | 9 处开关判断 |
| `duolo-app/src/database.rs` | 密码存钥匙串、执行 SQL、执行记录、`.env` 识别、本机端口（Agent 的请求从这里进来） | 桌面应用依赖驱动 |
| agent.toml 的 `database_args` | 把 `duolo_db` 这个 MCP 服务接到 Claude、Codex 上 | Agent 声明里写死数据库 |
| `app/src/plugins/database/DatabaseDialog.tsx`（961 行） | 连接设置、SQL 编辑器、结果表、授权 | 直接调用 `lib/api` |
| 侧边栏项目菜单、`task.databases` 条件、给 Agent 的说明 | 入口和提示 | 按插件 id 判断 |

## 宿主要新增的四种通用能力

### 1. 给 Agent 用的工具：`agent_tools` + Duolo 自带的 MCP 桥

插件在清单里声明工具，实现一个 `tool/call` 方法；**插件不用自己写 MCP 服务**。Duolo 自带一个通用的 MCP 桥，
把所有启用的插件的工具交给 Agent。

```toml
[[contributes.agent_tools]]
name = "db_query"                       # 交给 Agent 时加上插件前缀以免重名
description = "Run one read-only SQL statement. Use the connection ID and its native SQL dialect."
input_schema = "tools/db_query.json"    # JSON Schema 文件
```

- 每个写代码的 Agent 进程都有独立的**工具令牌**（见第 2 点）。Claude 和 Codex 通过声明中的 `mcp_http_args`
  直连桌面应用的 `http://127.0.0.1:<端口>/mcp/<插件 id>`，每个插件仍有独立的 MCP 服务名。令牌从环境变量读取，
  每次请求通过 Authorization 请求头发送。所有任务共用工具端口和工作线程。
- 只声明了 `mcp_server_args` 的 Agent 仍通过 stdio 桥（`duolo __cli tool mcp`）访问同一个端口。
  如需兼容旧版客户端，可在启动桌面应用时设置 `DUOLO_MCP_STDIO=1` 使用 stdio 声明。
- 桌面应用每次都验证令牌所属的运行中任务。执行工具时，宿主确认插件开着，调用插件的 `tool/call`，
  参数里带上任务编号和当前授权（第 3 点）。插件关了，它的工具就不出现、调用被拒。
- 命令行：`duolo tool ls`、`duolo tool call <工具> '<JSON 参数>'`，走同一条路。替代现在的 `duolo db ...`，
  给 Agent 的说明里改成提示这两个命令（说明由插件的工具描述生成，内核不再写死数据库）。
- agent.toml 的 `database_args` 换成通用的 `mcp_http_args` 和 `mcp_server_args`。
  旧字段读到就忽略（只增不改，旧版本还能用）。

**为什么不让插件自己带 MCP 服务**：自带的 MCP 服务是 Agent 启动的子进程，宿主管不到它连哪、用了什么授权；
走 Duolo 的桥，每次调用都先经过宿主的任务识别和授权检查，插件开关立刻生效，插件作者也少写一层。
现成的 `mcp.json` 第三方服务（`mcp_servers` 贡献点）以后单独做，不在这一步。

### 2. 工具令牌

现在的 `DUOLO_DB_PORT` / `DUOLO_DB_SESSION` 改成通用的 `DUOLO_TOOLS_PORT` / `DUOLO_TOOLS_SESSION`：
每个写代码的 Agent 进程一个令牌，进程退出就作废；任务关掉时一起清掉。本机端口的监听从 `duolo-app/src/database.rs`
挪到一个通用的"工具网关"，请求格式是 `{session, tool, arguments}`，不再认识数据库。

### 3. 按任务授权插件的资源

数据库连接是"插件的资源"的一种。授权沿用现在的规则：项目里的任务默认能怎么用，加上任务单独设置；默认不能用。

- 存在 `state.json`，新增字段（带 `#[serde(default)]`）：
  - `Project.plugin_grants`：插件 id → 资源 id → 默认级别；
  - `Task.plugin_grants`：插件 id → 资源 id → 单独设的级别（`null` 表示单独设成"不能用"）。
- 级别是插件自己定义的字符串，按从低到高的顺序在清单里声明（数据库是 `["read", "write"]`）。宿主只负责存、合并、
  在 `tool/call` 里交给插件；插件自己判断"写操作要 `write`"。
- 接口：`grants/get`（某个任务或项目的授权）、`grants/set`、`grants/inherit`，能力是新的 `grants:own`，
  只能读写自己插件的授权。删掉项目、任务时宿主一起清掉。
- 设置授权的界面是插件自己的面板（数据库对话框里现有的那部分），由用户点击触发。
- 工具栏条件 `task.databases > 0` 换成通用的 `task.grants > 0`：这个任务被授权使用了这个插件的几个资源，
  按按钮所属的插件分别计算。

### 4. 插件的密码：`secrets:own`

`secrets/get`、`secrets/set`、`secrets/delete`，存进系统凭据库，服务名 `io.duolo.plugin.<插件 id>`，
按插件隔开，插件之间看不到。值不进日志、不进 `plugins.json`。设了 `DUOLO_HOME`（测试、多开一份）的 Duolo
服务名后面带上数据目录（`io.duolo.plugin.<插件 id> (<目录>)`），在那边清理不会删掉正式的那份用的密码。

## 数据库插件本身

- crate 仍是 `plugins/duolo.database`（`duolo-db`），加上 `NativePlugin` 入口，和其他内置插件一样在 Duolo 进程里跑。
  只依赖 `duolo-plugin-api` 和 `duolo-core` 里纯工具的部分。
- `Connection`、`Target`、驱动目录从 `duolo-core` 挪进插件；core 里的 `database.rs` 删掉。
- **连接存在插件自己的存储**（`storage:own`，按项目分键），密码用 `secrets:own`。
- 命令（`command/run`，给自己的面板用）：连接的列表、添加（先试连再保存）、删除、运行 SQL、执行记录、`.env` 识别、驱动目录。
- 工具（`tool/call`，给 Agent 用）：`db_list_connections`、`db_describe`、`db_query`、`db_execute`，和现在的 MCP 工具同名同参数。
- 执行记录放在插件内存里，和现在一样只留最近 100 条、不落盘。
- 界面：`DatabaseDialog` 改用插件上下文（第 4 步的终端、改动、审阅面板当时也这样，后来挪回了 Duolo 本体），不再 import `lib/api`。
  项目菜单里的"数据库"入口改用新的贡献点 `project_menu`（动作 `panel:database`，带上项目）。

## 迁移（老用户无感）

- **连接和授权**：插件第一次启动时，如果自己的存储里还没有迁移标记，就从旧字段读一遍：
  - 连接：`state.json` 的 `Project.databases` → 插件存储；
  - 授权：`Connection.default_access` → `Project.plugin_grants`，`Task.databases` → `Task.plugin_grants`（经 `grants/set`）。

  旧字段保留、不再写（只增不改，旧版本还能读到原来的连接）。读旧字段要读 `state.json`，宿主为此提供一个只读的
  `legacy/state` 方法，只给内置插件；内核不需要知道是谁在读。
- **密码**：旧密码存在服务名 `io.duolo.database` 下。插件第一次用到某个连接时，新位置没有就去旧位置读一次、写到新位置。
  这一段迁移代码在插件里，直接用凭据库，只对内置插件可行，文档里写明。旧位置本机所有 Duolo 共用，所以只有用户自己
  删除连接时才连旧位置一起删；自动清理（项目已经删掉的连接）只删自己的那份。
- **清理**：每次启动时，项目已经不在的连接连同密码一起忘掉。拿不到项目列表时（`state.json` 读不出来）什么都不删：
  "没有列表"不等于"没有项目"。
- 以前在插件页关掉数据库的，关着的状态照旧（插件 id 没变，开关还在插件页）。

## 做完以后

- 边界名单里数据库相关的条目全部去掉（core 写死的 id、桌面应用依赖 `duolo-db`、命令行 `#[path]`、
  9 处开关判断、界面直接调用后端），约少 12 条。
- 插件 SDK 多出 `agent_tools`、`grants`、`secrets` 三组接口和 TypeScript 类型；`sdk/examples/` 加一个最小的示例插件
  （一个工具、一个资源），证明第三方不改 Duolo 就能给 Agent 加工具。

## 分几次提交

1. 通用能力：`agent_tools` + MCP 桥 + 工具网关 + 令牌、`mcp_server_args`、`grants`、`secrets`，带测试。数据库暂时照旧。
2. 数据库插件改用这些能力，迁移连接、授权和密码；删掉 core、引擎、桌面应用、命令行里的数据库代码。
3. 界面改用插件上下文、`project_menu`、`task.grants`；文档和 SDK 示例。

## 需要你确认的

1. 给 Agent 的工具走 Duolo 自带的 MCP 桥（`agent_tools`），而不是让插件自己带 MCP 服务。
2. 授权存在 `state.json` 的新通用字段里（和任务一起删、一起备份），级别由插件定义。
3. 命令行 `duolo db ...` 换成通用的 `duolo tool ls` / `duolo tool call`，不保留 `duolo db` 的别名。
4. 迁移时内置插件可以通过只读的 `legacy/state` 读旧数据，旧密码由插件自己从旧位置搬一次。

## 实际做成的样子

- **通用能力**（`6173a22`）：`agent_tools` + `tool/call`、Duolo 的 MCP 桥 `duolo __cli tool mcp <插件 id>`、工具网关和令牌
  （`DUOLO_TOOLS_PORT` / `DUOLO_TOOLS_SESSION`）、`grants:own`（`Project.plugin_grants`、`Task.plugin_grants`）、`secrets:own`
  （服务名 `io.duolo.plugin.<插件 id>`）、只给内置插件的 `legacy/state`。插件接口版本 1.2。
- **工具不加前缀**：每个提供工具的插件是一个单独的 MCP 服务，服务名由插件 id 而来（`duolo.database` → `duolo_database`），
  所以工具名在服务里不会重名，不用加前缀。命令行 `duolo tool call` 按名字找，重名时用 `--plugin`。
- **数据库插件**：执行方式改成 `program`（内置插件，在 Duolo 进程里跑），能力 `task:read`、`storage:own`、`grants:own`、`secrets:own`。
  core 里的 `database.rs`、引擎和桌面应用里的数据库代码、命令行的 `duolo db` 都删了；`Project.databases`、`Task.databases`
  两个旧字段保留（只增不改），只给插件迁移时读。
- **迁移**：插件启动时读一次旧字段，搬进自己的存储和授权，打上标记；以后每次启动顺便清掉已经不存在的项目的连接和密码
  （删除项目时内核不再管数据库的密码）。旧密码第一次用到时从 `io.duolo.database` 复制到新位置，旧的那份留着，旧版本照样能用。
  密码的键仍是"连接 id + 目标地址的哈希"，手改连接文件不会把密码发到别的服务器。
- **错误**：插件说明失败原因（`commandFailed`）时，宿主原样转给界面（错误码 `plain`）或 Agent，不再包成"插件出错了"。
- **工具栏条件**：新增 `task.grants`（这个任务能用按钮所属插件的几个资源），`task.databases` 作为旧名字保留，值相同。
- 插件的命令一次处理一个：一条很慢的 SQL 会让别的任务的数据库工具排队等它（最长 15 秒超时）。
