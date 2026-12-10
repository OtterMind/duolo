# 提需求和 bug（设计）

状态：**第 1～4 步都已完成**（见文末"进度"），还没在真的 GitHub 上走过一遍。社区聊天放在后面做，见 [readmex-community.md](readmex-community.md)；两件事互不依赖，反馈不经过 ReadmeX。

设计稿：[docs/design/community/](design/community/README.md) 里的 Feedback、Fixed 两张。

## 目标

- 一句话就能给 Duolo 提需求或 bug，不填表。
- 提上去就是 [OtterMind/duolo](https://github.com/OtterMind/duolo) 的 GitHub issue，开发者在 GitHub 上照常处理。
- 修好了，Duolo 告诉用户在哪个版本修好的。

## 用户看到的样子

1. **入口**：侧边栏底部的灯泡按钮。菜单"帮助 › 提需求或 bug"之后加；社区抽屉做好以后，抽屉顶部也放一个。
2. **写一句话**：一个输入框。下面一行写明会附上什么（Duolo 版本、平台、系统版本）。Agent 和它的版本之后再加：插件不能写死 Agent 的名字，要等内核给插件一个"装了哪些 Agent"的接口。
3. **查重**：停止输入一会儿后，在已有 issue 里找相似的，最多列 3 条。点"是这个"就不新建，记作"我也遇到了"。
4. **身份**：左下角写明这次怎么提——"用你的 GitHub 账号提交"或"由 Duolo 代你提交"。
5. **提交后**："已提交 #493，修好了会通知你"，可以点开 GitHub 看。
6. **我的反馈**：对话框里能切到"我的反馈"，列出提过的和"我也遇到了"的，每条一个状态：

   | 状态 | 什么时候 |
   |---|---|
   | 处理中 | issue 开着 |
   | 已做好，下个版本带上 | 关闭为"已完成"，还没有哪个发布的版本包含它 |
   | 已在 0.9.3 修好 | 发布的版本里包含它 |
   | 暂不做 / 重复 | 关闭为"不计划做"或"重复"，点开看 GitHub 上的说明 |

7. **修好了通知**：某条出现在最新发布的修复清单里时，发一次系统通知："『…』已在 0.9.3 修好，更新 Duolo 就能用上"
   （已经是这个版本或更新的，说"你现在用的就是这个版本"）。新版本 Duolo 自己会在后台下载，侧边栏的更新按钮负责重启，
   所以插件不需要知道下载状态，通知里也不放按钮。"暂不做/重复"也通知一次；"已做好，下个版本带上"只在列表里显示，不打扰。
   每条每种结果只通知一次（记在插件存储的 `told` 里）。

## 怎么提交

**先用用户自己的 `gh`，没有再由 Duolo 代发。**

| | 条件 | 怎么做 |
|---|---|---|
| 用户的账号 | `gh auth status` 已登录 github.com | `gh issue create -R OtterMind/duolo --title … --body-file … --label …`；"我也遇到了"用 `gh api` 给 issue 加 👍 |
| Duolo 代发 | 没装 `gh` 或没登录 | 调 Duolo 服务端 `POST /v1/feedback`，服务端用机器人账号建 issue，正文写明"来自 Duolo 用户反馈"；"我也遇到了"由服务端在 issue 下维护一条计数评论（机器人自己只能点一次 👍） |

- **标题和类型**：用 `agent:ask`（和起名插件一样，问用户已经装好的 Agent）把这句话整理成一行英文标题，判断是 bug 还是需求。Agent 不可用时，标题就用用户的原话（截到 80 字），不写类型。
- **不打标签**：不是仓库成员的人用 `gh` 建 issue 时加不了标签，所以类型写在正文末尾（`Kind: bug`），维护者看到再打标签。代发时由机器人打。
- **正文**：用户的原话原样放在最前面，下面是附加信息。固定的小标题用英文，方便开发者看：

  ```
  <用户写的话>

  ---
  Kind: bug
  Duolo 0.9.2 (macos-aarch64) · macOS 15.3
  Sent from Duolo
  ```

- **去掉隐私**：家目录换成 `~`，邮箱、像密钥和令牌的字符串（`ghp_…`、`sk-…`、32 位以上字母数字混合）换成 `[removed]`。不带代码、路径和日志。
- **截图第一版不做**（已定）：GitHub 的接口不能给 issue 传图片，要另外存（比如存在 Duolo 服务端、在正文里放链接）。第二期再做。

## 查重

- 搜 `repo:OtterMind/duolo is:issue` 加上用户这句话的关键词，按相关度取前 3 条，开着的排前面。
- 有 `gh` 走 `gh search issues`；没有就走服务端 `GET /v1/feedback/search`（GitHub 的匿名搜索每分钟只能 10 次，大家共用一个出口不够）。
- 输入停下 600 毫秒再搜；搜不到或出错就不显示这一块，不影响提交。

## 修好的版本怎么知道

GitHub 上 issue 关闭时并不知道会进哪个版本，靠发版流程补上：

1. 修复的 PR 写 `Fixes #123`，合并后 issue 自动关闭。
2. **打 `v*` 标签时**（`.github/workflows/release.yml`）：找出上一个标签到这个标签之间合并的 PR，取它们关闭的 issue（GraphQL 的 `closingIssuesReferences`），
   在上一个版本的 `fixed-issues.json` 基础上加上这一批，作为 Release 的附件上传：

   ```json
   { "version": 1, "fixed": { "493": "0.9.3", "470": "0.9.4" } }
   ```

   是累加的：用户跳过几个版本也查得到。只留最近 1000 条。
3. **草稿正式发布后**（`release-published.yml`）：在这一批 issue 下各回一句 "Fixed in v0.9.4"，并在发布说明里加"修复了"一节。草稿阶段不回，避免说了还没发的版本。
4. **Duolo**：本来每 6 小时查一次新版本，查的时候顺便读 `releases/latest/download/fixed-issues.json`，对照本机记着的 issue 编号，算出每条的状态。
   issue 本身开着还是关了、为什么关，用 GitHub 的接口查（公开仓库，匿名每小时 60 次，只查本机记着的那几条，够用）。

## 代码放哪

按"内核不认识内置插件"的规则（[builtin-plugins.md](builtin-plugins.md)），反馈是一个内置插件 `duolo.feedback`：

- `plugins/duolo.feedback/`（Rust）：组织正文、去隐私、调 `gh` 或服务端、查重、本机记录（插件自己的存储）、算状态、发提醒（`notify`）。
  能力：`agent:ask`、`notify`、`net:api.github.com`、`net:github.com`、`net:<Duolo 服务端>`。
- `app/src/plugins/feedback/`：对话框和"我的反馈"，只用注入的插件上下文。
- 停用这个插件，入口、提醒、后台检查都没有。

内核要补的（通用的，不写反馈相关的东西）：

| 需要 | 说明 |
|---|---|
| 应用级的按钮和菜单项 | 侧边栏底部按钮，打开插件自己的窗口：已做，`app_actions`（清单里写 `icon`、`title`、`action = "panel:<id>"`，窗口是 `APP_VIEWS` 里的原生视图）。"帮助"菜单里的项之后加 |
| 插件窗口打开网页 | 已做，插件上下文多了 `openUrl`（只许 `https://`） |
| 定时 | 跟着更新检查的节奏（6 小时）跑一次；已有 `schedule` 的话直接用 |

服务端（`server/src/feedback.ts`）加四个接口，不需要登录，按地址和电脑的随机编号限频（每个地址、每台电脑每天最多 10 条，整个服务每天最多 300 条）：

| 接口 | 做什么 |
|---|---|
| `POST /v1/feedback` | 代发 issue，返回编号；类型变成 `bug` / `enhancement` 标签。机器人凭据在环境变量 `FEEDBACK_GITHUB_TOKEN`：只给 OtterMind/duolo 的 Issues 读写权限的 fine-grained token（已定） |
| `POST /v1/feedback/:number/plus-one` | 记一次"我也遇到了"，每台电脑只算一次（存在数据库 `feedback_plus_one`），人数写在机器人维护的一条评论里 |
| `GET /v1/feedback/search?q=` | 代搜，五分钟缓存 |
| `GET /v1/feedback/states?numbers=` | "我的反馈"的状态，五分钟缓存；查不到的不列 |

代发的 issue 不留联系方式（已定），用户只在 Duolo 里看进度。
没有令牌时这几个接口都回 `feedbackUnavailable`，电脑端就提示装好并登录 `gh`。
开发时可以用环境变量 `DUOLO_FEEDBACK_SERVER` 让电脑端连本机的服务端。

## 语言

- 界面、提醒、状态文字走 `locales/*.json`，14 种语言。
- issue 里用户的话原样保留；小标题和"Sent from Duolo"固定英文；Agent 整理的标题用英文。

## 分步

| 步 | 内容 |
|---|---|
| 1 | 内核：应用级按钮、插件窗口打开网页 |
| 2 | `duolo.feedback`：对话框、正文和去隐私、用 `gh` 提交、查重、我的反馈、14 种语言 |
| 3 | 服务端三个接口和限频；插件在没有 `gh` 时改走服务端 |
| 4 | 发版流程：`fixed-issues.json`、发布后在 issue 下回复、发布说明"修复了"；插件读它、发"修好了"提醒 |
| 5 | 三个平台实测：有/没有 `gh` 各提一条、"我也遇到了"、打一个测试标签走完"修好了"提醒 |

第 2 步做完就能用（有 `gh` 的用户），第 3 步之后所有人都能用，第 4 步之后有"修好了"提醒。

## 进度

- 第 1 步：`app_actions` 和插件上下文的 `openUrl` 已做。原来想加的"读更新状态"不需要了（见上面第 7 条）。
- 第 2 步：`duolo.feedback` 已做。命令 `status`、`search`、`draft`、`submit`、`join`、`mine`，都在后台跑（`Job`）；
  "我的反馈"一次 GraphQL 查全部状态，有一条查不到（删了、转走了）就逐条查、跳过它。
- 第 3 步：服务端四个接口已做（`server/test/feedback.test.ts` 用假的 GitHub 测）。插件的 `status` 先看 `gh`，没有就问服务端在不在，
  把走哪条路（`via`：`gh` / `duolo`）交给窗口，之后的命令都带着它；两条都不通时提交按钮不可用，提示装好并登录 `gh`。
  上线前要在生产环境配 `FEEDBACK_GITHUB_TOKEN`（`deploy/.env.production.example`）。
- 第 4 步：发版流程（`scripts/ci/fixed-issues.mjs`，测试在同目录）：
  - 打标签时 `release.yml` 的 `fixed-issues` 任务往前找最近一个带清单的正式版（`vX.Y.Z`，不算预发布；最多找 20 个），
    找出从那以后合并的 PR 关闭的 issue（还有提交说明里写了 `Fixes #12` 的），加到那份清单上，作为 `fixed-issues.json` 放进草稿 Release。
    某一版的清单丢了也不会丢记录；都没有时（第一次）从上一个正式版算起。下载清单出了"没有这个文件"以外的错，任务失败，不悄悄从头开始。
  - 正式发布后 `release-published.yml` 的 `fixed-issues` 任务在这些 issue 下回 "Fixed in v0.9.3"，发布说明末尾加 "Fixed" 一节；重跑不会重复。
  - 插件每 6 小时（`schedules`，`17 */6 * * *`）读 `releases/latest/download/fixed-issues.json` 和 issue 状态，发通知；"我的反馈"里显示"已在 X 修好"。
- 审查后的修正：
  - "我也遇到了"每次都按数据库里的人数重写那条评论（上次失败的补上，被删的重建），同一个 issue 的请求排队（数据库咨询锁），不会建出两条。
    只有真的建成 issue 才扣限额；限额写错（不是整数）时用默认值。
  - 插件同时问 `gh` 和服务端，各自最多 10 秒；用不了 `gh` 的原因原样给窗口（没装、没登录、超时分开说）。"我的反馈"最多 25 秒。
    改存储的命令排队。去隐私不再误伤 `codex@0.175.0`、`git@github.com:…` 这类写法，句末标点保留。
  - 报告时用的版本已经包含修复（用户还是遇到了），不再通知"已修好"；已经用上修复的，通知说"你已经用上了"。
- 第二轮审阅后的修正：
  - 查重和问 Agent 标题之前先在本机去隐私（中文标点也算词的分界），提交前什么原文都不出本机。
  - 关掉窗口（取消、Esc、点外面）时 Agent 还在拟标题，就不再提交。超过 4000 字时窗口提示并禁用"提交"，插件也拒收，不悄悄截断。
  - 代发的额度存在数据库（`feedback_quota`），调 GitHub 之前一步占好、失败退回，多台服务器共用。每次提交带一个编号（`key`），
    同一个编号只建一条 issue，第一次还在 GitHub 那边时重试回 `feedbackPending`；电脑端等 25 秒，比服务端等 GitHub 的 15 秒长。
  - 发版脚本只从已经发布、不是预发布、在这个标签历史里的版本接着算；修复后又被回滚的不算（回滚再回滚的算回来）；
    清单满了先丢最老版本的记录。手动运行"Release published"时，草稿和预发布不会回复 issue。
  - 版本比较按 SemVer：`1.2.0-rc.1` 早于 `1.2.0`，在 rc 上报告、正式版修好的会收到通知。

