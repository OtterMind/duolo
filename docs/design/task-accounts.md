# 多个任务并行时额度稳定：换号看得见、用完等额度、任务指定账号（方案）

状态（2026-12-09）：两个阶段都已实现，见 docs/agents.md「额度用完换账号」。实现时的调整：
- 指定的账号记在 `Task.account`（带着 Agent 种类），不在 `AgentSpec` 上：换写代码的 Agent、开新会话时不用一路带着。
- 指定的账号被删了直接退回这种 Agent 选的账号，不另记事件。
- 「重试」「现在就试」用 `Command::RestartAgent`（功能 `restart_agent`），手机和桌面都有；按钮只在任务的等待项还在时显示。
- 换号事件在手机对话里不带邮箱（timeline 里拿不到账号列表）；桌面的提示条按文件夹找到邮箱。
- 命令行 `--account` 认 `default`、设置里的编号或邮箱。基于 origin/main `4b99e136`。手机端的命令和"等你处理的事"按
docs/design/mobile-architecture-rules.md 的五条规则来，冲突时以那份为准。

## 为什么做

Orca 和 T3 Code 的社区里，并行多个 Agent 的用户反复碰到同一类问题："已切换""正在运行""还有额度"这几个状态和实际情况对不上，
用户只好一个个打开终端确认。具体例子：Orca 有用户一次切号后，10 个会话只恢复了 9 个（stablyai/orca#50242）；
有用户的十几个定时 Bot 把紧急修复要用的额度吃掉了（stablyai/orca#47954）；T3 Code 有用户报告手机通知说做完了，
后台的作业其实还在跑（pingdotgg/t3code#25585）。

Duolo 在机制上已经领先：额度用完由 Agent 自己报告，只处理报告的那个任务，换号后接着原来的会话做，
上下文大时开新会话省新账号的额度；手机上也能看账号、切账号，看到任务用的是哪个账号。
但用户还是会看不到换号、看不到卡住、也管不了哪个任务用哪个账号，"任务稳定地接着做"这句话现在说不出口。
本方案补上这三处。

## 现状（已核对代码）

- `crates/duolo-engine/src/accounts.rs`：账号按 **Agent 种类**全局选（`settings.json` 的 `accounts`），每个 Agent 启动时定下
  用哪个（`used`），之后不变。`agent_failed` 收到额度用完 → `ran_out` 选下一个账号（跳过一小时内用完过的）→ `restart_after_limit`
  停下、重启、发"继续"（上下文大时 `fresh_session`）。
- 换号成功、走接回原会话这条路时，**不记任何事件**；补发的"继续"被 `handoff::said_by_duolo` 认成 Duolo 自己的话，从对话里滤掉了。
  只有开新会话时记 `FreshSession`。
- `self.spawn(key, false).is_ok()` 失败时**什么也不做**：Agent 停着，没有事件，没有提醒。
- 所有账号都用完（`ran_out` 返回 None），或没开自动换时：直接 return，任务停着，**没有任何提示**，也不会在额度恢复后接着做。
- `exhausted` 存的是 `Instant`，只在内存里，固定按一小时算，没有用额度查询已经拿到的 `resets_at`。
- 任务（`AgentSpec`）、定时任务（`Automation`）、新建任务的选项（`TaskOptions`、`Command::CreateTask`）里**都没有账号**。
- 手机已有：账号页（`AccountsView.swift`、`AccountsScreen.kt`）、`TaskOverview.account`（任务实际用的账号）、切号命令。
- docs/design/mobile-notify-accounts-review.md 第 1 节 (h) 已经设计了 `AccountSwitched`、`NoAccountLeft` 两个事件和 `reason: quota`
  的推送，还没做。本方案沿用那里的命名，补上细节，并把它提到第一阶段。

## 一、换号要看得见（第一阶段）

### 事件

`duolo-core/src/event.rs` 的 `EventKind` 加：

```rust
/// The agent's account ran out and it went on with another (`from`/`to`: account tokens, see `account_token`;
/// empty is the default account). `resumed`: false when it couldn't be started again with `to`.
AccountSwitched {
    agent: u32,
    from: String,
    to: String,
    #[serde(default)]
    fresh: bool,
    #[serde(default = "yes")]
    resumed: bool,
},
```

- 记在 `restart_after_limit` 里，**重启之后**记，`resumed` 是这次启动的结果；开了新会话时 `fresh: true`，
  与已有的 `FreshSession` 并存（前者说换了号，后者带"接回原会话"按钮）。
- 账号用匿名编号，不放邮箱和路径；界面按编号到账号列表里找邮箱显示。
- 旧手机不认识的事件原样存下，不显示（现有规则）。

### 重启失败

- `resumed: false` 时，引擎把这个 Agent 记进 `pending_restart`（内存，带失败次数）；宿主的额度循环 5 秒后在引擎外面再试一次
  （`duolo_engine::ops`，不拿着锁等）。第二次还失败：任务的 `waiting` 加一项 `restart:<事件编号>`，算"等你处理"，
  对话里显示"换到 {account} 后没能启动：{error}"和「重试」按钮。
  `Command::ResumeSession` 只管"开新会话后接回原会话"，不能借用；新加 `Command::RestartAgent { task }`：用这个 Agent 现在该用的账号
  接着上次的会话启动、发"继续"，同时清掉它的 `restart:`、`quota:` 等待项。总览的 `features` 加 `restart_agent`，电脑不支持时手机不显示按钮。
- 这就是 Orca "10 个只恢复 9 个"的那种失败：Duolo 不保证不发生，但保证用户看得到、点一下能补上。

### 显示

- 桌面：对话里一行系统消息"{from} 的额度用完了，已换到 {to} 接着做"（`resumed: false` 时是上面的失败文案）。
  终端模式的任务在顶部的提示条里显示同一句，和 `FreshSession` 的提示条合并成一条，不叠两条。
- 手机：timeline 里同样一行；`contract/behavior.json` 的 `timeline` 加样例（成功、开新会话、失败三种）。
- 推送：换号成功默认不推（沿用 mobile-notify 的决策 D1）；失败按"等你处理"推。

## 二、都用完了就等额度，恢复后自动接着做（第一阶段）

### 用完到什么时候

- `exhausted` 改成 `HashMap<(AgentKind, String), Exhausted { at: u64, until: Option<u64> }>`，都是 Unix 毫秒。
- `until`：用完时从 `UsageCache` 里找这个账号用到 100% 的窗口，取其中**最晚**的 `resets_at`（所有满了的窗口都恢复了才算能用）；
  查不到时为 None，按现在的规则一小时后再试。
- 用量循环（`duolo-host/src/quota_events.rs` 那条）发现某个窗口恢复（现有的 reset 判断）时调用 `Engine::limit_reset`，提前解除。
- 仍只放内存：重启 Duolo 后全部当作能用，最坏是再碰一次额度用完，代价小，不值得为它加持久化字段。

### 等额度

`ran_out` 返回 None（没开自动换，或所有账号都用完）时，不再直接 return：

- 引擎把这个 Agent 记进 `quota_wait: HashMap<AgentKey, QuotaWait { since, until: Option<u64>, account }>`，
  `until` 取各账号里最早的 `until`（第三节"只用指定账号"的任务只看它自己那个账号）。
- 任务上记 `EventKind::NoAccountLeft { agent, resets_at: Option<u64> }`，`waiting` 加 `quota:<事件编号>`：
  任务算"等你处理"（`TaskState::NeedsYou`，不加新状态，旧手机照样认得），推送 `reason: quota`。
- 对话和任务列表上的说明："{agent} 的额度都用完了，约 {time} 恢复后自动接着做"；不知道时间时
  "{agent} 的额度都用完了，恢复后自动接着做"。按钮：「添加账号」（只在电脑上）、「现在就试」（`RestartAgent`）。
- **自动接着做**：宿主每分钟看一次 `quota_wait`，到了 `until`（或用量循环报告恢复）就在引擎外面用 `RestartAgent`
  的同一条路径重启，发"继续"，记 `AccountSwitched`（`from` = `to` 时界面显示成"额度恢复了，接着做"）。
  `until` 不知道时每 30 分钟强制查一次用量（`force`），有窗口低于 100% 就重启。
- 期间用户切了账号、加了账号、手动发消息、关掉任务：清掉这一项，`quota:` 这个等待也一起去掉（推送随之撤回，现有机制）。
- 没开自动换的用户：同样进入等额度、同样提醒；只是不会换到别的账号。

### 不做

- 不新增 `TaskState::WaitingQuota`：旧手机解不出新的枚举值；用 `NeedsYou` + `quota:` 等待项足够区分。
- 不在锁屏上提供"换账号"操作（锁屏操作整体还没做）。

## 三、任务指定账号（第二阶段）

### 语义

新建任务时给写代码的 Agent 选账号，有两种：

- **自动**（默认，就是现在的行为）：用当前选的账号，用完了按顺序换下一个。
- **指定某个账号**：这个任务只用这个账号。用完了**不换**到别的账号，进入第二节的"等额度"，等它恢复后自动接着做；
  对话里的提示多一个「这次换用其他账号」，点了改回"自动"并立即换号重启。

"只用这一个"是为了解决 Orca #47954：把定时 Bot 指定到备用账号，它们用完了只会等，不会去吃主账号的额度。
如果"指定"也会自动换走，这个场景就保护不了。

### 数据

- `AgentSpec` 加 `#[serde(default, skip_serializing_if = "Option::is_none")] account: Option<String>`：账号的 `id`（文件夹路径，
  `state.json` 只在本机，可以存路径）。None = 自动。只在写代码的 Agent 上设，审阅者跟着全局（审阅是只读的短任务）。
- `Automation` 加同样的 `account: Option<String>`，它建任务时传进 `TaskOptions`。
- `TaskOptions` 加 `account: Option<String>`。
- `use_account`：先看 `restart_account`，再看 `AgentSpec.account`，再看全局选的。指定的文件夹没了（账号被删）时用全局选的，
  并记一条 `AccountSwitched { from: 原编号, to: 现在用的, .. }`，提示条说明"指定的账号已不在，改用 {to}"。
- `ran_out`：指定了账号的 Agent 不走轮换，直接返回 None 进入等额度。它用完时照样记进 `exhausted`，"自动"的任务轮换时会跳过它。
- 分出任务（`prepare_fork`）继承指定的账号；换写代码的 Agent 换了种类时丢掉（账号是按种类的），种类相同时保留。

### 协议（手机）

- `Command::CreateTask` 加 `#[serde(default, skip_serializing_if = "Option::is_none")] account: Option<String>`（`AccountOverview::id`，
  即编号），电脑用 `choose_account_by_token` 同样的办法找回路径，找不到回 `accountNotFound`，**不建任务**（规则 5：先检查后修改）。
- 总览的 `features` 加 `task_account`；电脑不支持时手机不显示账号选择，也不发这个字段。
- `TaskOverview` 加 `#[serde(default, skip_serializing_if = "std::ops::Not::not")] account_pinned: bool`，任务详情里用量环旁显示一个小图钉。
- `Command::SetTaskAccount { task, account: Option<String>, #[serde(default)] restart: bool }`：改任务写代码的 Agent 用的账号
  （None = 自动）；`restart: true` 时停下正在运行的 Agent、用新账号接着做（走 `restart_after_limit` 同一条路径）。
  「这次换用其他账号」就是 `{ account: None, restart: true }`。归在 `task_account` 这个功能下。
- 手机上只提供「这次换用其他账号」；在手机上任意改已有任务的账号先不做。

### 界面

- **桌面新建任务**（`NewTaskPanel.tsx`）：在 `PermissionMenu` 旁边加 `AccountMenu`，写代码的 Agent 有两个以上账号时才显示。
  按钮是账号的首字母头像（自动时是一个循环箭头图标），悬停提示是翻译过的"这个任务用哪个账号"。菜单：
  - 「自动 · 现在是 {email}」，副标题"用完了换下一个"；
  - 每个账号一行：邮箱、最紧的那个窗口的用量条（`useAccountUsage`，颜色和 `UsageMeter` 一致）、用完的显示"{time} 恢复"；
  - 底部「管理账号」打开 设置 → AI 账号。
  - **不记住上次的选择**，每次默认"自动"，免得一次指定以后所有任务都钉在同一个账号上。
- **桌面已有任务**：任务顶部的用量环菜单里加「这个任务用的账号」，改了只影响下次启动；Agent 正在运行时多一个「现在换」，
  先确认（会打断正在做的事），确认后发 `SetTaskAccount { restart: true }`。
- **新建定时任务**：和新建任务同一个 `AccountMenu`。
- **手机新建任务**（`NewTaskView.swift`、Android 对应页面）：在"写代码的 Agent"下面加一行"账号"，选项来自已有的 `AccountsOverview`；
  电脑支持 `task_account`、这个 Agent 有两个以上账号时才显示。
- **命令行**：`duolo new --account <邮箱或编号>`、`duolo automation add --account …`；`--help` 文案走 `cli.help.*`。

## 文案（先加 `locales/en.json`，再补齐其他 13 种）

`account.switched`、`account.switchedFresh`、`account.restartFailed`、`account.quotaWait`、`account.quotaWaitUnknown`、
`account.quotaBack`、`account.tryNow`、`account.pinnedGone`、`account.auto`、`account.autoHint`、`account.pickForTask`、
`account.useOtherThisTime`、`account.changeNow`、`account.changeNowConfirm`、`cli.help.account`，以及推送的
`notify.quota`。邮箱和时间都用占位符，不拼字符串。

## 测试

- 引擎（`live.rs` 的假 Agent）：换号成功记 `AccountSwitched`；重启失败记 `resumed: false`、重试一次、第二次失败出现 `restart:` 等待项；
  全部用完记 `NoAccountLeft`、出现 `quota:` 等待项、到 `until` 后自动重启并撤掉等待项；用户切号、发消息时提前结束等待；
  指定账号用完时不轮换；指定的文件夹被删时退回全局并记事件；`exhausted.until` 取满了的窗口里最晚的恢复时间。
- 契约：`wire.json` 加两个事件、`RestartAgent`、`SetTaskAccount`、`CreateTask.account`、`account_pinned`、
  `features.restart_agent`、`features.task_account` 的样例；
  `behavior.json` 的 `timeline` 加三种换号、等额度的样例；iOS、Android 的 ContractTests 一起过。
- 桌面：`NewTaskPanel.browser.test.tsx` 加账号菜单（只有一个账号时不显示、默认自动、选了以后传给 `createTask`）。
- 真机：用一个只剩少量额度的账号跑到用完，看桌面、手机、推送三处是否一致。

## 分阶段

| 阶段 | 内容 | 人日 |
|---|---|---|
| **1** | 第一、二节：换号事件、重启失败重试和提醒、`exhausted` 用恢复时间、等额度和自动接着做、推送 | 约 5 |
| **2** | 第三节：任务和定时任务指定账号、桌面和手机的新建任务、已有任务改账号、命令行 | 约 6 |

每个阶段单独提交、单独发版；电脑端先发，手机后发。

## 需要拍板的决策

| # | 问题 | 建议 |
|---|---|---|
| T1 | 指定了账号的任务用完时，等它恢复还是换到别的账号 | 等它恢复（保护其他账号），对话里提供「这次换用其他账号」 |
| T2 | 新建任务时要不要记住上次选的账号 | 不记住，每次默认"自动" |
| T3 | 等额度算不算"等你处理"（会推送、会排进"要你处理"那一组） | 算，用户可以决定加账号或等着；恢复后自动接着做，这条随之撤回 |
| T4 | 审阅者要不要也能指定账号 | 第一版不做，跟着全局 |
| T5 | 已有任务"现在换"账号要不要确认 | 要确认，会打断正在做的事 |
