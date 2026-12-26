# 第 7 步：数据库做成真正的插件

[builtin-plugins.md](builtin-plugins.md) 的第 7 步。已确认：数据库做成真正的插件，不放回内核。下面的方案四点都已确认，已经做完；和方案不同的地方见文末「实际做成的样子」。
大方向沿用 [plugin-design.md](plugin-design.md)「数据库能不能抽成插件」：宿主做出四种通用能力，数据库插件用它们实现，
之后别人写 Redis、Kafka、云日志插件，只需要写驱动和面板。这份文档把它细化到能动手的程度。

## 现在的样子

| 位置 | 做什么 | 越界 |
|---|---|---|
| `plugins/duolo.database/src/`（`duolo-db`） | 驱动：SQLite、PostgreSQL、MySQL/MariaDB、Oracle、SQL Server、Db2、达梦、DuckDB、ClickHouse 等，单条语句、结果上限 | 桌面应用直接依赖它 |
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
  `legacy/state` 方法，只给内置插件；内核不需要知道是谁在读。（迁移删掉后，它只返回项目列表 `{"projects": [{"id": …}]}`，
  插件启动时用它清掉已删除项目的关联。以前返回整个 `state.json`：超过一条消息的上限 1 MiB 时插件收不到回答，启动超时，
  连着几次就被自动关掉。）
- **密码**（这一段迁移后来删掉了，同上）：旧密码存在服务名 `io.duolo.database` 下。插件第一次用到某个连接时，新位置没有就去旧位置读一次、写到新位置。
  这一段迁移代码在插件里，直接用凭据库，只对内置插件可行，文档里写明。旧位置本机所有 Duolo 共用，所以只有用户自己
  删除连接时才连旧位置一起删；自动清理（项目已经删掉的连接）只删自己的那份。
- **清理**：每次启动时，项目已经不在的连接连同密码一起忘掉（有了连接库以后改成只去掉关联，见「连接库和项目关联」）。拿不到项目列表时（`state.json` 读不出来）什么都不删：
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
- **迁移**（有了连接库以后删掉了：插件化之前还没有用户，见「连接库和项目关联」）：插件启动时读一次旧字段，搬进自己的存储和授权，打上标记；以后每次启动顺便清掉已经不存在的项目的连接和密码
  （删除项目时内核不再管数据库的密码）。旧密码第一次用到时从 `io.duolo.database` 复制到新位置，旧的那份留着，旧版本照样能用。
  密码的键仍是"连接 id + 目标地址的哈希"，手改连接文件不会把密码发到别的服务器。
- **错误**：插件说明失败原因（`commandFailed`）时，宿主原样转给界面（错误码 `plain`）或 Agent，不再包成"插件出错了"。
- **工具栏条件**：新增 `task.grants`（这个任务能用按钮所属插件的几个资源），`task.databases` 作为旧名字保留，值相同。
- 连接测试和 SQL 执行通过插件的后台作业处理。审批请求立即返回，等待用户期间不占用执行线程。
- **客户端库**（`src/client.rs`）：Oracle、Db2、DuckDB 三家共用一套查找、下载、校验和安装，每家一个 `Client`，命令带 `kind`；下面以 Oracle 为例。驱动是 `oracle` crate（ODPI-C），第一次连接时才加载 Oracle Instant Client，一个进程只加载一次。
  查找顺序：用户选的文件夹（`plugin-data/duolo.database/oracle-client/location`）→ 系统已有的 → Duolo 装的（`oracle-client/client/`）。
  命令 `client` 返回状态（顺便尝试加载）；`installClient` 从三种来源安装（`download`、`file`、`folder`）并立即返回，
  下载和解压在单独的线程里进行（插件调用有 30 秒超时），面板在安装期间每 0.7 秒查一次进度。下载的是写死版本的 Basic 包，
  按 Oracle 公布的大小和 SHA-256 校验；Basic Light 不支持 ZHS16GBK 等字符集，所以不用它。macOS 的包是 dmg，用 `hdiutil` 只读挂载后拷出来。
  Linux 的库文件之间按名字互相引用（没有 RUNPATH，`libnnz.so` 也没有 SONAME），只能从系统的库搜索路径里找到，
  所以要用 sudo 把客户端目录写进 `/etc/ld.so.conf.d/duolo-oracle.conf` 并运行 `ldconfig`，缺 `libaio`（或 Ubuntu 24.04 只有改了名的 `libaio.so.1t64`）
  时也给出命令；glibc 一个进程只读一次库缓存，所以改完要重启 Duolo。用户点按钮时插件用 `message/send`（`agent:send` 能力）把命令交给窗口所属任务的写代码 Agent。
  macOS 签名开了加固运行时，`Entitlements.plist` 加了 `com.apple.security.cs.disable-library-validation`，否则不能加载 Oracle 签名的库。

## 支持哪些数据库

主流数据库的数量很多，协议没有几种。`src/model.rs` 的 `DRIVERS` 是驱动目录：每个数据库一行，写名字、协议、默认端口、参数写法、
标识符引号和连接地址的 scheme；界面、`.env` 识别、命令行和 Agent 工具都从这里读。协议相同的数据库只加一行，
再用 `tests/drivers.rs` 的 `any_server` 对着真实的库跑通（建表、参数、类型、只读拦截、结构查询、分页、截断）；跑不通的不放进目录。

全部在真实的库上跑过 `any_server` 或自己的测试（括号里是实测的版本）：

| 协议 | 数据库 | 只读靠什么 |
|---|---|---|
| PostgreSQL | PostgreSQL、CockroachDB、YugabyteDB、Greenplum（6、7）、人大金仓 KingbaseES（V8R6、V9） | 只读事务 |
| PostgreSQL，登录方式不同 | GaussDB（503.1）、openGauss（7.0） | 只读事务 |
| MySQL | MySQL、MariaDB、OceanBase（MySQL 模式） | 只读事务 |
| MySQL | TiDB | 没有只读事务：预编译保证只有一条语句，再检查它只读 |
| MySQL，文本协议 | StarRocks（3.4）、Doris（4.0） | 切词后只放行一条只读语句 |
| TDS | SQL Server（2012 及以上，实测的是 2022） | 见下 |
| 达梦自己的 | 达梦 DM8 | 只读登录，且只接受一条 `SELECT` / `WITH` |
| IBM 的客户端库 | Db2（11.1 及以上，实测的是 12.1） | 只接受一条 `SELECT` / `WITH`，执行后回滚 |
| HTTP | ClickHouse | `readonly=1`；账号本身只读时不能带设置，改由账号自己的 `readonly` 保证 |
| Oracle | Oracle（12c 及以上） | 只读事务，且只接受 `SELECT` / `WITH` |
| 文件 | SQLite | 只读打开 |
| 文件，DuckDB 的库 | DuckDB（2.0） | 只读打开，并禁止访问别的文件和网络 |

Supabase、Neon、TimescaleDB、Aurora、RDS 就是 PostgreSQL / MySQL，Azure SQL 就是 SQL Server，选对应的类型，不单独列；这些没有逐个实测。

还没做的：

| 数据库 | 缺什么 |
|---|---|
| Redshift | 说 PostgreSQL 协议，但系统表和参数有差异；要有真实的账号测 |
| Snowflake、BigQuery、Databricks | 各自的 HTTP 接口，登录用令牌或密钥文件，表单要能放；要有真实的账号测 |
| SAP HANA | 有纯 Rust 的驱动 `hdbconnect`；要有真实的库测 |
| MongoDB、Redis、Elasticsearch | 不是 SQL，查询、权限判断和结果都是另一种样子，适合做成各自的插件，不塞进这里 |

- **PostgreSQL 的只读**（`src/guard.rs` 的 `reaches_out`）：只读事务挡得住改数据（包括写在函数里的），挡不住有别的副作用的函数，
  例如 `pg_read_file`、`dblink_exec`、`pg_terminate_backend`。所以只读查询里出现这类函数的调用就拒绝，字符串和注释里的也算
  （字符串可能被拿去执行）。名单不可能列全，靠得住的是只有读取权限的账号，所以测试连接时发现是超级用户会提醒。
- **PostgreSQL 的类型**（`src/pg.rs`）：驱动只给二进制结果。常用类型自己转，其余的（数组、区间、`interval`、自定义类型、
  `infinity` 日期等）把原来的字节作为参数发回去，让服务器写成文字；写入语句在提交之后才做这一步，失败了只是显示成十六进制。
  JSON 原样显示，不解析，否则大数会丢精度。
- **PostgreSQL 的连接池**：PgBouncer 这类不接受连接时带的参数，超时用 `SET LOCAL` 在事务里设。事务结束后服务器连接会给别人用，
  所以预编译语句在提交前都清掉（包括驱动为查类型留下的），重名时换个名字重试。
- **大结果和翻页**（`src/lib.rs` 的 `Output`）：一页最多 200 行、512 KiB，每个值最多 64 KiB，截短的值记在 `cut` 里；一页至少有一行，
  放不下就把这一行的值再截短。翻页是把同一条语句再跑一次，读的时候跳过前 `offset` 行：不改写 SQL，所有数据库和语句都适用，
  顺序也和原来一样，代价是翻得越后面越慢（单次仍受 15 秒限制）。`cell` 只取某一行某一列的值，最多 512 KiB。
  没有 `ORDER BY` 时各页可能重复或漏行，界面会提醒。不用一直开着的游标：它会占住连接和事务。
  PostgreSQL 用 portal 只取用得到的行数，不然服务器会把全部结果发完。
- **特别大的一行**：驱动要先把一整行收进内存。PostgreSQL 系列（`src/wire.rs`）和 ClickHouse 超过 32 MiB 就断开并说明原因，
  SQLite 按单个值限制。MySQL 系列没有地方插手，由服务器的 `max_allowed_packet`（默认 64 MiB）限制，实测一个 60 MB 的值占用约 230 MB。
- **MySQL 的文本**：`utf8mb4_bin` 的列和 `SHOW` 里的名称也带二进制标记，驱动又不给字符集，所以按内容判断：是没有控制字符的
  UTF-8 就当文本，否则显示十六进制。
- **GaussDB / openGauss 的登录**（`src/gauss.rs`）：密码用 SHA-256 保存时，服务器发的是 PostgreSQL 没有的认证请求（类型 10）。
  `Session` 包住连接，算出应答替驱动回答；启动报文的协议版本改成 3.51，服务器才会给出迭代次数。
- **达梦**（`src/dameng.rs`）：只用 `dm-rust` 的报文部分（固定版本，升级前先读改动，它会经手密码），连接、登录和取数自己写。
  没有「数据库」这一层，`database` 是可以不填的默认模式。
- **StarRocks / Doris**（`src/mysql_text.rs`）：StarRocks 只允许查询走预编译，所以参数由 Duolo 写进 SQL：先问服务器反斜杠是否转义，
  再切词找出字符串和注释之外的 `?`。各家对某段注释的理解不一致时（嵌套注释、`--1`、带引号的提示）直接拒绝。没有事务可以回滚，
  所以用 `query_timeout` 和 `insert_timeout` 让服务器自己结束超时的语句。
- **Db2**（`src/db2.rs`）：直接调用 IBM 的 CLI 库，不需要 unixODBC。Linux 和 macOS 上它的长度是 32 位，Windows 上是 64 位，
  统一用清零的 64 位变量接、取低 32 位。不设 `SQL_ATTR_MAX_ROWS`：库会自己往 SQL 后面加一段 `FETCH FIRST`，和已有的冲突。
  TLS 由 Duolo 自己做（本机的一个临时端口转发到 TLS 连接），用系统的证书，不需要 IBM 的 GSKit。库的查询超时管不到存储过程里的等待，
  所以语句在单独的线程里跑，到点就返回；晚到的结果不会提交（`Turn`）。Windows 上它的加密库要用随包子目录里的 C 运行库，只有 IBM 自己的程序找得到，所以加载时先把它们载入（否则登录报 SQL1042C）。
  连接串没法转义分号，含分号的密码直接拒绝。
- **DuckDB**（`src/duckdb.rs`）：官方的库比 Duolo 自己还大，所以不打进安装包，按需下载。库只能把一部分类型转成文字，
  查询外面包一层 `CAST(COLUMNS(*) AS VARCHAR)`，顺便限制行数，不会把整个大结果放进内存。
- **SQL Server 的只读**（`src/sqlserver.rs`）：它没有只读事务，一批里还可以不加分隔写几条语句（`SELECT 1 DELETE …`）。所以有两层：
  先切词，只放行一条 `SELECT` / `WITH`，出现任何会开始另一条语句的保留字就拒绝；再故意在事务里抛一个错，在 `CATCH` 里执行。
  这时事务已经「注定回滚」，服务器自己拒绝一切写入和提交（错误 3930），查询照常。写入在 `XACT_ABORT` 的事务里执行，全部成功才提交。
- **SQL Server 的 TLS**：macOS 系统的 TLS 和 SQL Server 握手失败，所以 macOS 用 rustls（信任系统的证书），Windows 和 Linux 用系统的。
  关闭 TLS 时登录包仍然加密，但不验证证书，和微软自己的客户端一样。

## SSH 跳板机

`src/tunnel.rs`，连接的 `target.ssh` 里有跳板机时先开隧道，驱动连本机端口。对所有网络数据库都有效，驱动不知道 SSH 的存在，
只多收一个「实际连哪里」的地址；证书仍按数据库自己的主机名验证。例外：MySQL 的驱动做不到，经过隧道时只验证证书受信任、不比对主机名；Oracle 的证书由 Instant Client 验证。

- **用系统的 `ssh`，不内置 SSH 库**：`~/.ssh/config` 的别名、`ProxyJump` 多级跳转、SSH agent、硬件密钥都直接能用，主机密钥记在用户自己的
  `known_hosts` 里。第一次见到的主机自动记住（`accept-new`），密钥变了就拒绝。
- **密码和私钥口令**存在 `secrets:own`，和数据库密码分开存。`ssh` 不接受命令行密码，所以经 `SSH_ASKPASS` 交给它：程序只把环境变量
  `DUOLO_SSH_SECRET` 打印出来，不写进任何文件。选了私钥时只当口令用，不会当密码发给服务器。
  `ProxyJump` 会为中途的机器另起一个 `ssh`，它也会来问同一个程序，所以先用 `ssh -G` 查清楚配置：中途还有别的机器时，
  只回答目标跳板机的密码提问和本机私钥的口令（`Asks`）。Windows 的脚本没法安全地检查提问内容，这种情况下不提供密码，要用 SSH agent。
- **隧道复用**：每条 SQL 都是新的数据库连接，SSH 登录却要一两秒，所以同一条路的隧道留着，两分钟没人用就关。没有轮询，只有一个到点才醒的线程。
- **不留孤儿进程**：`process::spawn_tied` 让 `ssh` 随 Duolo 一起结束，崩溃也一样（macOS / Linux 靠管道关闭，Windows 靠作业对象）。
- **Windows 的 `ssh` 用 ERROR 日志级别**：它往管道里的 stderr 写过东西后，就不再执行报告就绪的 `LocalCommand`，第一次连一台跳板机必定超时。
  代价是跳板机连不到数据库时，Windows 上只有驱动自己的报错，没有 `ssh` 说的原因。
- **别名自带的端口转发**（`LocalForward` 等）会跟着一起建立，`ssh` 没有只去掉它们的办法。端口被占时，macOS / Linux 上不影响 Duolo 自己的隧道；
  Windows 上（原因同上一条）隧道会失败，报错里写着是哪个端口，这时换一个不带转发的别名。
- **换了跳板机等于换了服务器**：`localhost:3306` 在不同跳板机后面是不同的库，所以改了跳板机要重新输入数据库密码。

## 连接库和项目关联

连接不再属于某一个项目，而是存在一份全局的**连接库**里（插件存储的 `library` 键），每个连接记着关联了哪些项目
（`Connection.projects`）。只有关联了的项目，它的任务才能被授权使用这个连接；没关联任何项目的连接只能由用户自己在窗口里查询，
所有 Agent 都看不到。同一个连接可以关联多个项目，密码只存一份。

- **入口**：侧边栏顶部的数据库按钮（`sidebar.top`）打开**全部连接**，可以按项目筛选、只看未关联的。选中一个连接后，
  「关联项目」页勾选或取消项目、设项目里任务的默认权限，「任务权限 ›」跳到这个项目的权限页，左上角可以回到全部连接。
  项目菜单和任务工具栏打开的仍然是这个项目的连接，标题旁的「全部连接 ›」进入连接库。
- **关联**：项目里新建的连接只关联这个项目；在连接库里新建时自己选项目，也可以都不选。项目里的「添加连接」表单顶部列出连接库里
  还没关联的连接，点一下就关联。关联后任务默认仍是「未授权」，和新建连接一样，要用户自己放开。
- **取消关联和删除**：在项目里编辑连接，底部是「从项目移除」，只取消关联：先撤销这个项目的默认权限和任务单独的设置、作废这个项目
  任务的待处理申请，再改连接库，连接和其他项目不受影响。彻底删除只在全部连接里做，确认时列出还关联着哪些项目，删除时撤销所有项目
  的授权，连同密码和收藏的查询一起删掉。
- **命令**：`library`（全部连接，带每个关联项目的默认权限）、`link`、`unlink`、`remove`（彻底删除，只要 `id`）。`run`、`test`、
  `update`、`history`、`setSavedQuery` 只要连接 `id`，不再要项目；`add` 用 `projects` 指定关联的项目。
  `list`、`grants`、`grant`、`setDefault` 和审批仍按项目，只认关联到这个项目的连接。
- **迁移**：插件化之后按项目存的连接（`connections/<项目>`）要保留；插件化之前存在 `state.json` 里的连接、任务权限和旧位置的密码
  不再迁移（那时还没有用户）。连接库这个键还不存在时，读连接库就从各项目的旧键合并出来，每个连接关联回原来的项目；第一次保存连接库
  时合并结果一次写进去，启动时会先写一次。没有单独的迁移步骤和标记，所以不会「搬到一半」：保存失败时下次保存照样包含它们，保存之后
  删掉的连接也不会再从旧键回来。连接 ID 不变，密码、收藏和授权都还对得上。不同项目里指向同一个库的连接不合并。旧键保留不删，旧版本
  还能读；读不出来的旧键记日志跳过，原样保留。
- **项目删除**：启动时只去掉已经不在的项目的关联，连接和密码留在连接库里；以前是连密码一起删掉。拿不到项目列表时照旧什么都不动。

## 任务面板与上下文

在项目菜单中管理连接和默认权限。项目配置了连接后，本地任务的工具栏就会显示数据库入口。点击后，在任务右侧切换连接和任务权限，浏览表结构、预览数据或执行只读 SQL。项目窗口仍可手动写入。任务权限约束 Agent 工具，用户自己运行的查询使用连接凭据。

Chat 和终端共享当前任务选中的引用。点击 Chat 输入框右侧的「+」、终端底栏的引用入口，或按 ⌘⇧U（Windows 和 Linux 为 Ctrl+Shift+U）打开选择器，可以选择最近使用的引用、文件路径、Git 改动和分支，以及插件提供的连接、表或查询结果。键入连接名可直接筛选，进入表列表才会读取表名。选择引用不会发送消息或授予权限。

- Chat 中也可以直接输入 `@`。点击引用名称可预览内容，表格会按实际选区显示。小引用以纯文本 JSON 附在消息末尾，桌面聊天记录将它折叠显示。本地 Chat 的引用合计超过 2 KiB 时，消息只附标签、短标识与读取工具名。排队时，快照随消息保存在内存中，尚不可读取。切换到终端或更换 Agent 时，未发送的消息会带着快照一起交接。远程 Chat 沿用内联方式。发送失败时恢复草稿和引用。
- 终端保留 Agent 原生输入框和原生 `@` 键。底部引用栏可预览、移除或插入所选项。Chat 草稿文字保留在 Chat 中。点击「插入」后，引擎再次检查会话编号、写入者身份和终端就绪状态，只把形如 `@db:Demo.device~<随机标识>` 的单行文本粘贴到当前光标位置。用户自己按回车发送。若终端忙碌、等待选择或进程已经变化，保留引用，不排队插入。
- 终端和本地 Chat 的 Agent 可通过宿主的 `duolo_context` MCP 服务或 `duolo tool call resolve_context '{"reference":"<完整短标识>"}'` 读取用户插入的内容。工具只返回该引用的快照，不执行 SQL 或授予权限。Chat 在写出消息前、终端在粘贴成功后将快照绑定到接收进程，从这时起计算有效期。宿主不提供枚举接口。引用只存在内存中，限当前任务和进程使用，最多 30 分钟，进程更换后失效。每次最多插入 12 项、共 64 KiB，宿主保留最近 128 项。Agent 读取后的内容可能进入会话记录。

内置插件可在 `index.tsx` 中导出 `taskViews`，通过 `PluginTaskProps.onSource` 向当前任务提供引用选项和活动摘要。宿主提供通用输入框、右侧面板和 CSV 保存对话框。插件负责解释资源、读取结果和处理审批。没有资源的插件可撤回入口。未打开面板时，数据库插件只查看连接配置和本任务的活动摘要，不连接数据库。项目菜单仍使用 `views`。工具调用完成时宿主只推送任务和插件标识。对应面板合并短时间内的事件后刷新摘要，窗口重新显示及审批到期时也会刷新。

### 查看和引用结果

- 表列表、引用选择器和 `db_describe` 共用分页查询。每页最多 200 行，按 `truncated` 决定是否继续，`offset` 累加实际返回行数。表名搜索 `search` 使用绑定参数匹配字面片段。
- 从 Agent 的活动记录打开一个快照，不会重跑 SQL。有多个结果时可切到最新结果，当前选择会保留到切换为止。按连接保存 SQL 需要显式点击收藏，SQL 原文可能含敏感字面量，保存在本机插件存储中。单纯改名保留连接 ID。更换目标会分配新 ID，清理旧授权、收藏、历史和未发送的引用，保留对话正文。被截断或省略参数的历史 SQL 仅供查看。
- 适合绘图的结果使用第一列作标签，可切换后续数字列。拖动柱状图或在表格上点击、按 Shift 连选，再引用选中行或导出 CSV。切换标签时保留选区。最小值、平均值和最大值、CSV、面板引用与 `@` 引用使用同一选区。未选行时使用当前结果。CSV 只包含当前这一页的数据（被截短的值也是截短的），保存到新文件，不覆盖已有文件。
- 界面里的查询可以翻页（见上文「大结果和翻页」），只保留当前页；翻页和查看完整内容不另记执行记录。Agent 的查询没有翻页，限制在 200 行和 512 KiB，优先在数据库中聚合。附带的样例最多 10 行、24 列，每格最多保留 256 个字符，行数据的 JSON 最多约 6000 个字符，SQL 最多 2048 个字符。可以在发送前预览。连接和表引用只包含标识、名称、方言及所选表信息。引用 SQL、数据或报错前应检查内容是否适合交给 Agent。
- 插件内存中最多保留 100 条执行记录和 12 个 Agent 结果快照。面板的 `activity` 按任务、项目和连接目标筛选，返回最近 30 条元数据，指定记录 ID 才取结果。用户手动查询的结果留在当前界面。重启后历史和快照清空。

### 授权和审批

1. `db_list_connections` 只返回本任务已有权限的连接。调用工具可以使用连接 ID 或已授权范围内唯一的名称。缺少权限时，Agent 可通过 `db_request_access` 提供用途，并可附一条只读 SQL 和参数。用户在任务面板选择目标，可以拒绝、仅执行这一次查询或授权本任务只读。仅执行一次不会授予后续访问权限。无可用连接时返回 `no_connections`。在任务权限下拉框授权会同时办结正在展示的访问申请。
2. `read` 禁止 `db_execute`，`write` 保持已有的直接执行行为。`ask` 允许查询，写入请求进入待确认状态。面板显示目标、SQL 和由插件生成的参数原文，避免大整数经过 JavaScript 后丢失精度。批准前不试跑写入，也不估算影响行数。插件的 `resolve` 再检查任务所属项目、目标和当前权限，只执行已保存的原始操作，一次请求只能处理一次。
3. 请求返回 `pending` 和请求 ID，每个任务最多一个待处理请求。用户处理后，Agent 下次运行时可用 `db_request_status` 领取结果。审批本身不会自动给 Agent 发送消息。待处理请求和答复各保留 5 分钟，答复只可领取一次。整个插件最多同时保留 64 个申请和未领取答复，满时返回 `busy`。执行中保留答复位置，完成后再开始计时。调度失败时返回 `failed`，执行状态未知时返回 `unknown`。插件重启、超时或撤销权限可能使结果不可用，遇到这种情况应先核对历史，避免重复写入。
4. ACP 新建、加载和恢复会话时，通过 `mcpServers` 注册当前写代码 Agent 的插件 stdio 桥。桥配置只带工具端口和会话令牌。每个 Agent 进程使用自己的令牌，协议录制会遮掉令牌。其他协议沿用各自的插件声明。
