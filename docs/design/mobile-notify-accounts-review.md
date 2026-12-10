# 手机端：消息通知、账号、审阅、转交（方案）

状态（2026-12-07）：
- 已实现：第一阶段（通知补齐、审阅）和第二阶段（账号、转交），以及第三轮审阅后按 docs/design/mobile-architecture-rules.md
  五条规则做的修正（决定走实时通道、意图按编号重发、主机是身份的一部分、"等你处理的事"只由电脑算、保存成功才算数）。
- 还没做：锁屏上的操作（第 1 节 (e)）、电脑前有人时不推（(f)）、每台手机自己的推送偏好（(g)）、新的提醒种类（(h)）。
  这几节仍是方案，实现前按规则文档再核一遍。
第三轮审阅后定下的跨功能做法见 docs/design/mobile-architecture-rules.md，和这里冲突时以那份为准。基于 origin/main `fe2d9444`（2026-12-06）。

四项能力分别是：消息通知补齐、查看和切换账号、在手机上发起审阅、在手机上转交任务。每一项依次写现状（附文件路径）、
差距、协议变更、电脑端实现、iOS 和 Android 的界面入口、安全考虑、工作量。最后给出分阶段计划和需要拍板的决策。

工作量按"熟悉代码的一个人"估，单位是人日，包括三端测试、契约样例和 14 种语言的文案。

---

## 0. 四项共用的基础

### 0.1 现在怎么判断电脑新旧

- 手机发了电脑不认识的 `command`，电脑回 `computerTooOld`（`crates/duolo-link/src/desk.rs` 的 `unreadable_command`），
  手机在顶上提示（`AppModel.swift`、`AppModel.kt` 里处理发件箱失败的地方）。
- 它只认 `type: "command"`。新增的 **非命令** 消息（例如下面的"要账号列表"）发给旧电脑时，旧电脑直接忽略，手机等不到回复。
- 旧电脑会 **默默忽略** 已有命令里新增的字段（serde 默认不拒绝未知字段）。所以不能靠"给已有命令加字段"来加功能，
  例如给 `SwitchWriter` 加上 `request`，旧电脑会照常换人，但把用户写的说明丢掉。

### 0.2 新增：总览带上电脑支持的功能

`Overview` 加一个字段（只增不改）：

```rust
/// What this computer can do beyond the first version, by name; phones hide or explain what's missing. Old computers
/// don't send it.
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub features: Vec<String>,
```

本方案用到的名字：`accounts`、`review_with`、`send_findings`、`cancel_review`、`handoff`、`push_prefs`、`push_actions`。
手机的规则写进 `contract/behavior.json` 的新段落 `features`，三端测试共用：

- 有这个功能：照常显示入口。
- 没有：入口还在，但置灰，下面一行小字说明 `mobile.needsNewerComputer`（"电脑上的 Duolo 版本太旧，更新后才能用"）。
  不藏起来，免得用户不知道有这个功能。
- 万一还是发出去了（总览还没到），照旧靠 `computerTooOld` 兜底。

### 0.3 新增功能尽量做成 `Command`

做成 `Command` 的好处是现成的：发件箱（断线不丢）、同一个编号只执行一次、`at` 过期检查、`computerTooOld`、
WSL 主机上的任务按 `command_on` 转给对应主机（`crates/duolo-host/src/phone.rs`）。
只有"要一份数据"这种查询才新增 `PhoneMessage` / `DesktopMessage`。

---

## 1. 消息通知

### 1.1 现状

链路（`docs/mobile.md`「推送通知」）：

```
engine 快照（250ms，duolo-host/src/lib.rs spawn_snapshot_loop）
  → 每个任务的 TaskState 交给插件（reminders::task_states → plugins.deliver_states）
  → 内置插件 duolo.notifications 判断什么时候提醒（plugins/duolo.notifications/src/policy.rs，Watcher）
  → notify/task 回到宿主（duolo-host/src/plugins.rs task_notice → state.pending）
  → 下一次快照：电脑的系统通知（duolo-app/src/alerts.rs Alerts::show）
                手机推送（duolo-host/src/phone.rs notices → duolo-link/src/lib.rs Link::notify / push）
  → 加密成 DesktopMessage::Notify(Notice)，POST /v1/push（server/src/app.ts）
  → APNs（mutable-content，iOS 通知扩展解开）/ FCM（只有 data，Android 应用解开）
```

注意：任务里提到的 `crates/duolo-engine/src/notify.rs` 已经不存在了。提醒规则已经搬进内置插件 `duolo.notifications`，
推送的拼装在 `duolo-host`（`reminders.rs`、`phone.rs`），截短在 `duolo-link/src/notify.rs`。

**会推送的**（`policy.rs` 的 `notice_kind`，状态先要稳定一段时间：要你处理的 2 秒，做完了 8 秒；同一个任务的同一类提醒 60 秒内只发一次）：

| 变化 | 类别 | 推送正文 |
|---|---|---|
| 任何状态 → 等你确认（`needs_you`） | NeedsYou | 提示的问题（`digest.prompt`） |
| 在写 / 在审 / 等你 → 异常退出（`crashed`） | NeedsYou | 最后一句 |
| 在审 → 审阅失败 | NeedsYou | 审阅摘要 |
| 在写 → 写完了 | Done | 最后一句 |
| 在写 / 在审 → 通过 / 审出问题 / 审完了 | Done | 审阅摘要 |
| Duolo Bot 有方案待批准、或者在问你（Bot 任务算作 `needs_you`） | NeedsYou | `notify.botPlan` / `notify.botAsk` |
| WSL 主机上的任务，规则同上 | 同上 | 只有最后一句（`reminders::remote_notice`） |

**不会推送的：**

1. 定时任务建的任务做完了（交给 Bot 汇总，`duolo.notifications/src/lib.rs`）。
2. Duolo 刚启动时就已经是这个状态的任务。
3. **一分钟内同一个任务的第二个问题**：从手机回答以后，Agent 半分钟后又问，冷却时间还没过，不推送。
   手机锁屏 5 秒后就断开连接，这时正好收不到。
4. **Bot 已经在等你时又来了一个方案或问题**：状态一直是 `needs_you`，没有变化，不推送。
5. **审阅等你定**：写代码的 Agent 对某一条回复"不改"，要你决定"不改也行 / 还是要改"。它在"N 件待你确认"里
   （`contract/behavior.json` 的 `pending`，`review-<任务>`），但任务状态不变，不推送。
6. 额度用完：自动换账号、所有账号都用完了，都不推送（`engine/src/accounts.rs` 的 `agent_failed` 只记事件给插件）。
7. 定时任务连续失败、被自动暂停。
8. 手机的通知偏好：电脑设置里"等你时 / 做完时提醒"的开关（`Settings::notify_needs_you/notify_done`）
   **只管电脑的系统通知**，手机推送不看它们（`lib.rs` 里 `phone::notices(&due)` 没有过滤）。手机上也没有任何通知设置。
9. 你正在电脑前用：电脑只对"正在看的那个任务"不弹系统通知（`alerts.rs` 的 `due_here`），手机照样推送。
   服务器只看手机在不在线（`hub.isOnline`）。
10. 应用刚退到后台的 5 秒里，连接还在、服务器认为在线，这期间的提醒不推送。窗口很小，记下不处理。

**两端显示：**

| | iOS（`mobile/ios/DuoloPush/NotificationService.swift`） | Android（`mobile/android/app/.../Push.kt`） |
|---|---|---|
| 解密 | 通知扩展从共用钥匙串读密钥（`PushKeychain`，`AfterFirstUnlockThisDeviceOnly`，锁屏时也能解开） | `PushService.onMessageReceived` → `AppModel.showNotification` |
| 解不开 | 显示服务器给的 `mobile.push.fallback` | 同上，编号用 0，几条解不开的互相顶替 |
| 分组 | `threadIdentifier = 电脑-任务` | 没有分组；同一个任务用同一个通知编号，新的顶替旧的 |
| 级别 | 默认（`active`），没有 Time Sensitive | 只有一个渠道 `tasks`，`IMPORTANCE_HIGH` |
| 锁屏 | 跟系统"显示预览"走 | 没设 `publicVersion` |
| 锁屏上的按钮 | 没有（没有 category） | 没有 |
| 点击 | 打开那台电脑的那个任务；Bot 的提醒打开"待你确认"（`openNotification`） | 同 iOS |
| 去重 | 没有：每条都是新通知 | 同一个任务顶替 |
| 角标 | 申请了 `.badge`，但从来没设过数字 | 系统自带的圆点 |
| 前台 | `willPresent` 返回 `[]`，不弹 | 服务器不推（在线） |
| 权限 | 配好对后问一次；拒绝后再没有入口 | Android 13 起配好对后问一次 |

服务器：每台电脑 10 分钟最多推 30 次（超了就丢，`app.ts`）；加密后的正文最多 2 KB（`PUSH_MAX_BODY`），
现在明文不到 1.4 KB（`duolo-link/src/notify.rs` 的测试）。

### 1.2 改法

#### (a) 补上漏推：哪件事等你，用"等你的东西"来判断，不只看状态

一个任务可能同时等你好几件事（Bot 可以同时有两个待批的方案和一个提问），所以用一组键，不用一个。
给插件看的 `TaskStateEntry`（`duolo-plugin-api/src/protocol.rs`）加一个字段（只增不改）：

```rust
/// Everything the task waits on the user for, one key per thing (`prompt-<seq>`, `plan-<id>`, `ask-<at>`,
/// `review-<round>-<item>`); empty when nothing waits. Old hosts don't send it.
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub waiting: Vec<String>,
```

`notify/task` 的参数 `TaskNoticeParams` 也加一个字段，说清楚是哪几件事触发的这次提醒：

```rust
/// The `waiting` keys that are new and prompted this reminder; empty for a plain state change.
#[serde(default, skip_serializing_if = "Vec::is_empty")]
pub keys: Vec<String>,
```

- 宿主（`duolo-host/src/reminders.rs` 的 `task_states`）按 `contract/behavior.json` 的 `pending` 规则填它。
  这套规则现在只在 Swift / Kotlin / 桌面界面里有，要先搬一份 Rust 实现到 `duolo-core`，用同一组样例测试。
  内核只知道"有东西在等你"，不知道哪个插件用它，符合"内核不认识内置插件"。
- `policy.rs`：每个任务记着上次看到的键集合，**新出现的键**（和上次的差集）触发提醒（类别 NeedsYou），
  并放进 `keys`。这种提醒不受 60 秒冷却限制，但同一个键只提醒一次；键消失后又出现（同一个提示编号）不再提醒。
  这样能补上第 3、4、5 条。保留旧方案、再加一个新方案时，差集里只有新方案的键，照样会提醒。
- `phone.rs` 的 `notices` 按 `keys` 写正文，不再用 `bot_waiting`（它只返回最早的方案，新方案会被盖住）：
  `plan-<id>` 写那个方案的标题，`ask-*` 写问题，`prompt-*` 写提示，`review-*` 用 `notify.reviewDecide`
  （新文案："{agent} 有 {count} 条不打算改，等你决定"）。一次有好几个键时写第一个，再加"等 N 件"。
- **WSL 主机上的任务**：电脑拿到的 `StatesReport::TaskStatus`（`duolo-host/src/live.rs`）只有状态和最后一句，没有提示编号、
  待决条目和审阅轮次，电脑自己算不出这些键。所以由主机用同一个 Rust 函数算好，`TaskStatus` 加
  `#[serde(default)] waiting: Vec<String>`，再加 `#[serde(default)] text: String`（主机按上面的规则写好的正文）。
  `reminders::task_states` 把它原样放进 `TaskStateEntry`，`remote_notice` 按 `keys` 和 `text` 写推送。
  主机还是旧版本时这两个字段为空，远程任务仍然只按状态提醒，连续提问照样会漏，在主机更新后才补上。

#### (b) 推送内容加几个字段（全部 `#[serde(default)]`，旧手机忽略）

`wire::Notice` 加：

```rust
/// Why: `prompt`, `plan`, `ask`, `decide`, `crashed`, `reviewFailed`, `written`, `reviewed`, `quota`; phones pick the
/// level, the buttons and where a tap goes by it. Empty from old computers: phones go by `state`.
#[serde(default, skip_serializing_if = "String::is_empty")]
pub reason: String,
/// The plan waiting for approval (`reason` = `plan`), for the Approve button and to open it.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub plan: Option<u64>,
/// Every item of the plan is an action whose risk is `read` or `reversible`: no task to create or continue, no
/// automation to add or remove, no unknown action. Only such a plan may be approved from the lock screen.
#[serde(default, skip_serializing_if = "std::ops::Not::not")]
pub plan_safe: bool,
/// How many things wait for the user on this computer, for the app icon.
#[serde(default, skip_serializing_if = "Option::is_none")]
pub badge: Option<u32>,
/// When the computer wrote it (Unix milliseconds): the newest count per computer wins.
#[serde(default, skip_serializing_if = "is_zero_u64")]
pub at: u64,
/// The round of the review this is about (`reason` = `reviewed` / `decide`), for the "send back" button.
#[serde(default, skip_serializing_if = "is_zero")]
pub round: u32,
```

**体积按字节算，不按字符算**：服务器收的 `body` 最多 2 048 个字符，`body = base64(1 + 12 字节 nonce + 明文 + 16 字节校验)`，
所以明文（序列化后的整条 `notify` 消息）最多 `2048 / 4 × 3 − 29 = 1 507` 字节，留点余量按 1 500 算。
现在的 `notify::shorten` 按字符数截（标题 120、正文 240），四字节的字符、JSON 转义（引号、控制字符写成 `\u001f`）、
很长的项目编号（WSL 的项目编号是"主机 + \u001f + id"）都可能超过。改成：

- 先序列化整条消息，超出预算就依次截短 `text`、`title`（按字符边界，每次截掉超出的字节数再多一点），直到放得下；
- `project` 不截（手机用它找项目），超过 256 字节时置空，手机只按任务编号打开；
- 测试用最坏的情况（全是四字节字符、全是要转义的字符、超长的项目编号、所有新字段都有值），断言**加密后 `body` 的长度**不超过 2 048。

#### (c) 级别、分组、去重

- **iOS Time Sensitive**：主应用的 entitlements 加 `com.apple.developer.usernotifications.time-sensitive`；
  通知扩展解开后按 `reason` 设 `content.interruptionLevel`：`prompt` / `plan` / `ask` / `crashed` 用 `.timeSensitive`，
  `decide` / `reviewFailed` / `reviewed` / `written` 用 `.active`，`quota` 用 `.passive`（默认值见决策 D3）。
  服务器保持什么都不知道。**要在真机上验证**扩展里改的级别是否生效；不生效的话，退一步让电脑在 `/v1/push` 带一个
  `urgent: bool`，服务器写进 aps 的 `interruption-level`。这样服务器会多知道一位信息（"这条是要你处理的"），需要你同意。
- **Android 渠道**拆成三个：`needs_you`（高，横幅和声音）、`done`（默认）、`info`（低，账号、定时任务）。
  用户能在系统设置里分别调。旧的 `tasks` 渠道删掉（`deleteNotificationChannel`），用户对它的自定义设置会丢，只发生一次。
- **分组**：iOS 继续按"电脑-任务"分线程，加上 `summaryArgument = 任务名`；Android 加 `setGroup(电脑)` 和一条汇总通知，
  多台电脑时分开显示。
- **同一个任务只留最新一条**：`/v1/push` 加可选的 `collapse`（不超过 64 字符），服务器**只用在 APNs** 上，写进
  `apns-collapse-id`。值由电脑算：`base64url(HMAC-SHA256(推给手机的密钥, "collapse/" + 任务编号))` 取前 22 个字符，
  服务器看不出是哪个任务。旧服务器的 zod 校验会去掉不认识的字段，不会出错。
  **FCM 不用 `collapse_key`**：FCM 对每个设备最多只保留 4 个不同的折叠键，手机离线时有 5 个任务要提醒，就会有任务连最后一条都被丢掉。
  Android 继续靠本地的通知编号（"电脑 + 任务"）顶替已经显示的那条，效果一样。
- **处理过的通知收起来**：手机回到前台、收到新的总览时，把已经不在等你的任务的通知撤掉
  （iOS 用 `getDeliveredNotifications` 按 userInfo 里的任务过滤后 `removeDeliveredNotifications`，Android 用 `cancel(id)`）。
  应用没打开时不能可靠地撤掉（iOS 的静默推送会被限流），这一点不做，可作为第 4 阶段的可选项。
- **角标**：一条推送只知道一台电脑的数，不能直接写进角标（会盖掉别的电脑的数）。iOS 主应用和扩展共用一个 App Group 的存储，
  按电脑存"最新的数和它的 `at`"：扩展收到推送时，`at` 比存着的新才更新，然后把所有电脑的数加起来设 `content.badge`；
  应用在前台时按本地数据重算一遍，用 `setBadgeCount`（iOS 17 起有这个接口）。解除配对时删掉那台电脑的记录并重算。
  Android 用系统自带的圆点，不用管。
- **一下子很多条**：电脑在 10 秒内要给一台手机推 4 条以上时，合成一条"3 个任务做完了，1 个在等你"（`task: 0`、`reason: summary`），
  免得超过服务器的限流被丢掉。**只发给说过自己认识汇总的手机**：旧手机不认识 `reason`，点了会去找不存在的任务 0。
  手机的能力和电脑的 `features` 反过来：`PhoneMessage::Sync` 加 `#[serde(default)] features: Vec<String>`（旧电脑忽略这个字段），
  新手机每次同步都带上（例如 `summary`、`taskless`），电脑存进 `link.json` 的 `PhoneRecord.features`。没说过的手机照旧一条一条推，
  每条都带真实的任务编号；被限流丢掉的，手机打开应用后从总览里也能看到。同样，没有任务的提醒（`taskless`，例如定时任务被暂停）
  只发给认识它的手机。

#### (d) 锁屏内容

- 手机设置里新增"锁屏显示内容"，三档：任务名、状态和第一句（现在的样子）；只显示任务名和状态；只显示"有任务更新了"。默认值见决策 D2。
  这个设置只在手机上：iOS 写进共用钥匙串里的 `PushKeys`（多一个字段，读不到时按第一档），扩展按它截内容；Android 直接读。
- 不管选哪档，系统的"显示预览：解锁时"都照常生效。iOS 给 category 设 `hiddenPreviewsBodyPlaceholder`（"有任务需要你"）；
  Android 设 `VISIBILITY_PRIVATE`，加一个只有"Duolo · 有任务需要你"的 `publicVersion`。

#### (e) 在锁屏上直接操作

| 提醒 | 按钮 | 发的命令 | 要不要先解锁 |
|---|---|---|---|
| 方案待批准，并且 `plan_safe` | 批准、查看 | `ApproveSafePlan { plan }` | 要（iOS `.authenticationRequired`） |
| 其他方案（要建任务、接着做已有任务、改定时任务、有 `hard` / `external` 或不认识的动作） | 只有查看 | — | — |
| Agent 在等你选（权限、问题） | 只有打开 | —（建议不在锁屏上回答，见决策 D4） | — |
| 审出问题 | 交回修改、查看 | `SendFindings { task, round }`（见第 3 节） | 要 |
| 写完了 | 审阅、查看 | `StartReview { task }` | 要 |
| 异常退出、审阅失败 | 打开 | — | — |

**只批准"不会动代码"的方案**：`ApprovePlan` 会建任务、启动 Agent、给已有任务发指令、增删定时任务，这些都不能在没看清的情况下批准。
所以 `plan_safe` 只在方案**只有动作、并且每个动作的风险都明确是 `read` 或 `reversible`** 时才为真；有任何任务条目、定时任务条目、
`hard` / `external` 或不认识的动作都不算。电脑**执行时再查一遍**：锁屏使用独立实时命令 `ApproveSafePlan`（协议类型 `approve_safe_plan`），电脑核验时效并按同样的规则重新判断（方案在通知发出后可能被 Bot 改过），不满足就拒绝，回新的错误码 `planNeedsReview`
（"这个方案要打开看过再批准"）。只有带 `push_actions` 的电脑才会收到这种命令，旧电脑无法解码这个命令类型。

**命令发给哪台电脑**：两端现在的 `submit` 都用"当前选中的电脑"，而任务和方案编号只在各自的电脑里唯一。锁屏按钮**不能**用当前选中的电脑：
通知扩展解开后把来源电脑（推送里的 `from`，解密成功才算数）写进 userInfo，按钮的处理代码按它找到那台电脑的同步引擎和发件箱
（`AppModel` 加 `submit(_:to computer:)`，只换投递目标，不切换界面上选中的电脑）。那台电脑已经解除配对时，什么都不发，提示已解除。
测试要覆盖"当前选中的是 A，点了 B 的通知上的按钮"：命令进 B 的发件箱，发到 B，A 收不到。

**锁屏操作是"决定"，只走实时通道**（docs/design/mobile-architecture-rules.md 规则 1）。批准方案、交回修改、开始审阅都针对用户
此刻在通知里看到的东西，晚到就可能作用在别的状态上，所以不进离线信箱，也不留在发件箱里重发：

- 按钮按下时电脑不在线，什么都不发，发一条本地通知"电脑不在线，打开 Duolo 再处理"。
- 发出后最多等 25 秒。收到结果就照结果说（成功不打扰；失败发一条本地通知说原因）；没等到结果时说"不确定有没有做成，打开 Duolo 查看"。
- 电脑照决定的规则处理：发出超过 5 分钟才到的不执行；`ApproveSafePlan` 的方案再按同样的规则判断一遍，不满足回 `planNeedsReview`。
  这些按钮只在电脑的 `features` 里有 `push_actions` 时才放，旧电脑不会收到。
- 这台电脑连着的 WSL 主机上的方案、任务，第一版在通知里只有"查看"（规则 3：方案编号只在各自的主机里唯一，
  验证过的来源电脑也分不出是桌面还是它的 WSL 主机）。电脑给 WSL 主机任务的推送不带 `plan`、`plan_safe`
  （`reminders::remote_notice`），手机因此不放批准按钮。以后要在锁屏上批准 WSL 主机的方案，推送和批准命令都要带上主机名，
  由电脑按主机转发。

- **iOS**：启动时注册几个固定的 category（`plan`、`issues`、`written`、`open`），扩展按 `reason` 设 `categoryIdentifier`。
  按钮不带 `.foreground`，点了在后台执行：`AppDelegate.userNotificationCenter(_:didReceive:)` 按上面的规则投递和等待。
- **Android**：按钮的 `PendingIntent` 打开一个透明的 `NotificationActionActivity`（不设 `showWhenLocked`，系统会先要求解锁），
  在里面按上面的规则提交命令后关闭。不用 `BroadcastReceiver`，因为它不能要求先解锁。
- 电脑旧（总览里没有 `push_actions`）时，扩展只放"查看"按钮。

#### (f) 电脑前有人在用时不推送

- **判断有没有人**：`duolo-app/src/platform.rs` 新增 `idle_seconds() -> Option<u64>`。macOS 用
  `CGEventSourceSecondsSinceLastEventType`，Windows 用 `GetLastInputInfo`，Linux 的 X11 用 XScreenSaver 扩展，
  Wayland 拿不到时返回 `None`，当作不知道。最近 2 分钟有键盘鼠标操作，就算"有人"。
  不要求 Duolo 窗口在前台：人在用别的程序时，电脑的系统通知照样会弹，手机就不用再响了。
  但如果电脑设置里关掉了这一类系统通知，就照常推手机。
- **接口**：`duolo_host::Ui` 加一个有默认实现的方法 `fn presence(&self) -> Presence { Presence::Unknown }`，桌面应用实现它。
  后台服务（`serve.rs`，没有界面）用默认值，照常推送。
- **规则**放进 `duolo-host` 新增的 `push_gate.rs`（纯函数，带测试），**按每台手机分别决定**，不在挑收件手机之前就丢掉或压住提醒：
  1. 先从 `duolo-link` 拿到每台手机的偏好（`Link::push_prefs() -> Vec<(phone, PushPrefs)>`，见 (g)）；
  2. 对每一条提醒、每一台手机，按那台手机的 `when_at_computer` 和关掉的 `reason` 算出"马上发 / 压一会儿 / 不发"；
  3. 压着的按"手机 + 提醒"排队，到时间再看一次，也没人打开过这个任务才发：带键的提醒看键还在不在；不带键的（异常退出、
     审阅失败、做完了）看任务的状态还是不是提醒时的那个、对应的运行（审阅运行编号、写作者的轮转计数）有没有换；
  4. 最后用 `Link::push_to(phone, notice)` 发给那一台。现在的 `Link::notify(Vec<Notice>)` 保留给没有偏好的旧路径。
  `when_at_computer` 的三种取值：
  - `delay`（默认，见决策 D5）：有人在用并且正在看这个任务时不发；有人在用时 `Done` 类不发，`NeedsYou` 类压 3 分钟；没人或者不知道时马上发。
  - `always`：不管有没有人，马上发。
  - `skip`：有人在用时都不发。

#### (g) 每台手机自己的推送偏好

iOS 的通知扩展不能不显示一条推送（需要苹果单独批准的 filtering 权限），所以过滤只能在电脑上做。

- 新命令 `Command::SetPushPrefs { prefs: PushPrefs }`，**按 `reason` 存**，这样能只关"方案待批准"而保留"等你选"：

  ```rust
  pub struct PushPrefs {
      /// Reasons the user turned off (`plan`, `written`, `quota`…); a reason not listed is on, so new kinds start
      /// with their default (see `contract/behavior.json` `pushLevels`).
      #[serde(default)]
      pub off: Vec<String>,
      /// Reasons that are off by default and the user turned on.
      #[serde(default)]
      pub on: Vec<String>,
      /// `delay` (default), `always`, `skip`: see (f).
      #[serde(default)]
      pub when_at_computer: String,
  }
  ```

  默认关的种类（D1 里的"自动换了账号"）由契约里的默认值决定，用户打开后从 `off` 里去掉、记进 `on`（同样是 `Vec<String>`）。
  手机的设置页按"要你处理的 / 做完了 / 账号和定时任务"分三组列出每个 `reason` 的开关。
- `duolo-link` 收到这条命令时**自己处理**，不交给 `Host::execute`：它知道是哪台手机发的，存进 `link.json` 的
  `PhoneRecord.push`（`#[serde(default)]`），通过 `Link::push_prefs()` 交给 (f) 的推送闸门，由闸门按每台手机决定发不发。
- 电脑旧（没有 `push_prefs`）时，手机上的这些开关置灰，并显示说明。

#### (h) 新的提醒种类（可选）

- **所有账号的额度都用完了**（`agent_failed` 找不到下一个账号）：任务会卡住，算 NeedsYou，`reason: quota`。
  有恢复时间时正文"{agent} 的额度都用完了，{time} 恢复"，没有时"{agent} 的额度都用完了，暂时不知道什么时候恢复"（两条新文案）。
- **自动换了账号**：只是告诉你一声，默认不推。
- **定时任务被自动暂停**：`reason: automation`，`info` 渠道。它不属于任何任务，现有的 `notify/task` 要求任务编号，
  `Automation` 也没有"被自动暂停"的事件（只有 `auto_paused` 这个状态，见 `duolo-engine/src/automation.rs`）。所以要：
  - 引擎在把定时任务改成 `auto_paused` 的同一次 `Engine::update` 里，往一个新的定时任务事件流记
    `AutomationEvent::AutoPaused { automation: AutomationId, at, failures }`，宿主像任务事件一样交给插件；
  - 插件协议加一个不带任务的提醒入口 `notify/automation { automation, kind }`（宿主不认识这个方法的旧插件不受影响），
    宿主把它写成 `task: 0`、带 `automation` 编号的推送；手机点了打开定时任务页，而不是某个任务。
- **额度的两种由引擎明确上报，不从 `QuotaEvent` 推断**：现有的 `QuotaEvent` 只描述一个账号的用量窗口，没有任务编号、
  没有换号的结果，恢复时间也可能为空。所以 `agent_failed`（`duolo-engine/src/accounts.rs`）在任务上记一条事件：
  `EventKind::AccountSwitched { agent, from, to }`（换成功了）或 `EventKind::NoAccountLeft { agent, resets_at: Option<u64> }`
  （没有能换的；`resets_at` 取这些账号里最早的恢复时间，查不到为空）。账号用匿名编号（见第 2 节），不放邮箱和路径。
  事件本身就带着任务编号，对话里也能看到；旧手机不认识的事件原样存下，不显示。
- 宿主把这两种事件交给插件（插件已经能收任务事件），`policy.rs` 据此通过 `notify/task` 提醒；定时任务被暂停走上面的
  `notify/automation`。
  `NoticeKind` 加两个值 `Quota`、`Automation`（插件发给宿主的枚举，加值是兼容的）。

#### (i) 通知权限

- 手机设置里新增一节"通知"：显示系统权限的状态（已开启 / 已关闭 / Time Sensitive 已关闭），关闭时提供按钮跳到系统设置
  （iOS `openNotificationSettingsURLString`，Android `ACTION_APP_NOTIFICATION_SETTINGS` / 渠道设置），
  下面是 (d) 的锁屏内容和 (g) 的推送偏好。
- 配对后第一次拒绝了权限：之后在"N 件待你确认"旁边出现一次提示"打开通知，任务等你时提醒你"，关掉就不再出现。

### 1.3 协议变更汇总

| 位置 | 变更 | 旧版本 |
|---|---|---|
| `wire::Notice` | 加 `reason`、`plan`、`plan_safe`、`badge`、`at`、`round` | 旧手机忽略；旧电脑不发，手机按 `state` 显示 |
| `wire::Overview` | 加 `features` | 见 0.2 |
| `PhoneMessage::Sync` | 加 `features`（手机认识什么） | 旧电脑忽略，当作旧手机 |
| `PhoneMessage::Command` | 加 `expires` | 只在电脑有 `push_actions` 时用 |
| `Command` | 加 `SetPushPrefs`；加独立的 `ApproveSafePlan` | 旧电脑回 `computerTooOld`；接收端强制核验风险和时效 |
| `EventKind` | 加 `AccountSwitched`、`NoAccountLeft` | 旧手机原样存下，不显示 |
| `POST /v1/push` | 加可选的 `collapse`（只用于 APNs） | 旧服务器忽略 |
| 插件接口 `TaskStateEntry` / `TaskNoticeParams` | 加 `waiting` / `keys` | 第三方插件忽略 |
| 插件接口 `NoticeKind` | 加 `Quota`、`Automation` | 内置插件和内核一起发版 |
| WSL 主机的 `TaskStatus` | 加 `waiting`、`text` | 旧主机不发，只按状态提醒 |
| `link.json` `PhoneRecord` | 加 `push`、`features` | `#[serde(default)]` |
| `UserError` | 加 `planNeedsReview` | 只有新电脑会回 |
| `contract/` | `behavior.json` 加 `features`、`pushLevels`（reason 对应的级别和按钮），`notifications` 加带 reason 的样例；`crypto.json` 加一条带新字段的 `notify` | — |

### 1.4 工作量

| 项 | 人日 |
|---|---|
| (a) `waiting` 键集合、`pending` 规则搬一份 Rust 实现、插件规则、WSL 主机上报和测试 | 3 |
| (b)(c) 新字段、按字节截短、iOS 级别和 category、Android 渠道和分组、collapse、撤掉旧通知、按电脑求和的角标、按手机协商的合并 | 3.5 |
| (d) 锁屏内容三档 | 1 |
| (e) 锁屏操作（按来源电脑投递、有效期、"结果未确认"、方案复核、两端在后台执行、Android 的透明 Activity） | 4 |
| (f) 三个系统取空闲时间、按每台手机决定的推送闸门 | 3 |
| (g) 按 `reason` 存的推送偏好 | 2.5 |
| (h) 额度（引擎上报的两种事件）、定时任务的提醒 | 2 |
| (i) 通知设置页 | 1 |
| 合计 | 约 20 |

---

## 2. 查看和切换账号

### 2.1 现状

- **账号是什么**：一种 Agent 可以有多个账号，每个账号是一个文件夹，启动时通过环境变量（`[account].home_env`）指过去
  （`crates/duolo-agent/src/accounts.rs`）。来源有三种：默认的、在 Duolo 里添加的（`~/.duolo/accounts/<agent>/<编号>`）、
  别的软件里登录好的。账号的 `id` 就是**文件夹的绝对路径**，默认账号是空字符串。
- **选账号、自动换**（`crates/duolo-engine/src/accounts.rs`）：`choose_account` 只影响之后启动的 Agent，正在运行的不受影响；
  `agent_failed` 收到 Agent 报告的额度用完（`[account].limit_errors`），并且开着 `auto_switch_account` 时，换下一个账号
  （跳过一小时内用完过的），停下 Agent，用新账号接回会话；上下文太大时开新会话（`fresh_session_on_switch`，见 `docs/agents.md`）。
  用完的记录（`exhausted`）只在内存里。
- **额度**（`crates/duolo-engine/src/usage.rs`）：查询代码在 `crates/duolo-agent/src/usage_sources/`，凭据只在那里读；
  结果缓存在 `UsageCache`，至少隔 3 分钟才自动再查一次，查不到时旧数据最多再显示 6 小时；`pace` 算"照这个速度什么时候用完"。
- **电脑端命令**（`crates/duolo-host/src/commands.rs`）：`agent_accounts`（逐个读钥匙串看有没有登录，并行）、
  `choose_account`、`remove_account`、`account_usage`、`agent_usage`。返回给界面的结构是 `view.rs` 的 `AccountView`、`UsageView`。
  自动换账号的开关在 `duolo-app/src/commands.rs`。
- **桌面界面**：左下角的用量入口（插件 `duolo.usage-meter` → `app/src/components/UsageMeter.tsx`），设置 → AI 账号
  （`AccountSettings.tsx`）。"切换"的提示文案是 `usage.switchHint`（"之后启动的 Agent 用这个账号"）。
- **给插件的**：`usage/accounts`、额度事件（`duolo-host/src/quota_events.rs`）。账号用匿名编号，不给邮箱和路径。
- **手机**：什么都没有。

### 2.2 设计

**做什么**：看每种 Agent 的账号、哪个是现在选的、登录状态、套餐、各个额度窗口（用了多少、什么时候恢复、照这个速度什么时候用完）、
超额用量；手动切换；开关"用完自动换"。

**不做什么**：在手机上添加、删除账号。添加要在电脑上用浏览器登录，删除会删掉文件夹。手机上提示"在电脑上添加"。

#### 协议

查询（新的消息，不是命令）：

```rust
// PhoneMessage
/// The agents' accounts and their usage. `force` skips the cache (the user pulled to refresh).
Accounts { #[serde(default)] force: bool },

// DesktopMessage
Accounts(Box<AccountsOverview>),
```

```rust
pub struct AccountsOverview {
    /// When it was put together (Unix milliseconds).
    pub at: u64,
    pub auto_switch: bool,
    pub fresh_session: bool,
    /// Agents that can have more than one account, in the computer's order.
    pub agents: Vec<AgentAccounts>,
}

pub struct AgentAccounts {
    pub agent: AgentOption,
    /// The remote host (a WSL distro) these are on; absent for the computer itself. Later phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Whether usage can be read for this agent.
    #[serde(default)]
    pub usage: bool,
    pub accounts: Vec<AccountOverview>,
}

pub struct AccountOverview {
    /// An opaque id, stable across restarts (see below); empty for the default account.
    pub id: String,
    /// `default`, `duolo`, or the other app's name.
    pub source: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub signed_in: Option<bool>,
    #[serde(default)]
    pub chosen: bool,
    /// Running agents that use it now.
    #[serde(default)]
    pub in_use: u32,
    /// Ran out and was switched away from, when (Unix milliseconds); skipped by auto-switch for an hour.
    #[serde(default)]
    pub exhausted_at: Option<u64>,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub windows: Vec<UsageWindowOverview>, // minutes, model, percent, resetsAt, level, runsOutAt — same as UsageWindowView
    #[serde(default)]
    pub extra: Option<ExtraUsageOverview>,
    #[serde(default)]
    pub reset_credits: Option<u32>,
    #[serde(default)]
    pub checked_at: Option<u64>,
    /// `signedOut`, `expired`, `failed`.
    #[serde(default)]
    pub problem: Option<String>,
}
```

操作（命令，有发件箱、去重、`computerTooOld`）：

```rust
/// Agents started from now on use this account (`AccountOverview::id`).
ChooseAccount { agent: String, account: String },
/// Switch accounts when usage runs out.
SetAutoSwitchAccount { on: bool },
```

- **账号编号不用路径**：路径带着用户名和目录结构，手机不需要知道。编号是 `hex(SHA-256(路径))` 的前 16 个字符，默认账号是空字符串。
  电脑收到命令时，把这种 Agent 的账号挨个算一遍找回路径（只看文件夹，很快）。找不到回 `accountNotFound`（已有的 `UserError::AccountNotFound`）。
- **为什么不放进总览**：读登录状态要读钥匙串，查额度要联网（每个最多 10 秒），总览每 250 毫秒算一次，还拿着引擎的锁，放不进去。
  额度变了也不应该让总览的 `rev` 一直往上涨。
- **怎么回**：电脑先用缓存马上回一份（`UsageCache` 里有的就用，没有的 `windows` 为空、`checked_at` 为空，手机显示"正在查"），
  同时在后台查；查完了，如果手机还在线，再主动推一份。`force: true` 时跳过 3 分钟的间隔（和桌面的"刷新"一样）。
  回复的时机不保证，手机靠 `at` 只保留最新的。
- **太旧的电脑**：总览里没有 `accounts` 时，菜单里的"AI 账号"置灰并显示 `mobile.needsNewerComputer`。
  不发 `Accounts`，因为旧电脑不会回，`unreadable_command` 也管不到它。
- **大小**：一种 Agent 三五个账号，每个几百字节，远小于 180 KB 的上限。

#### 电脑端实现

- `duolo-core/src/wire.rs`：上面的结构和两条消息；`event.rs`：两条命令；`contract/wire.json` 加样例。
- `duolo-link`：
  - `Host` trait 加 `fn accounts(&self, force: bool) -> Option<AccountsOverview> { None }`（有默认实现，别的实现不用改），
    以及 `fn on_accounts_changed(&self, send: Box<dyn Fn(AccountsOverview)>)`（或者用一个通道），用来查完后推第二份。
  - `lib.rs` 处理 `PhoneMessage::Accounts`：放到后台线程（和 `execute` 一样，不挡住收消息），回 `DesktopMessage::Accounts`。
- `duolo-host`：
  - 把 `commands.rs` 里 `agent_accounts`、`agent_usage` 的内容抽成 `accounts.rs` 里的函数，桌面命令和手机共用一份。
    它们**不拿着引擎的锁**读钥匙串、联网（现在已经是先拿到列表再放锁）。
  - `phone.rs` 的 `AppHost::accounts` 组装 `AccountsOverview`。哪些 Agent 算"有账号的"：插件声明了 `[account]`（`account_env()` 不是空）。
  - `exhausted_at`、`in_use`：引擎加一个只读方法 `account_states(kind) -> Vec<(id, in_use, exhausted_at)>`。`exhausted` 里存的是
    `Instant`，要换算成 Unix 毫秒。
- `duolo-engine/src/ops.rs` 的 `execute_from`：`ChooseAccount` 先找回路径，再调 `choose_account`；`SetAutoSwitchAccount`
  调 `set_auto_switch_account`。
- 手机切换以后，桌面界面要跟着变：`duolo_host::plugins::UiEvent` 加 `AccountChosen`，桌面应用发出 `accounts-changed`，
  `UsageMeter.tsx` 和 `AccountSettings.tsx` 收到后重新读。
- **每个任务用的是哪个账号**：`in_use` 只是个数，看不出某个任务用的是哪一个。切换默认账号后，正在运行的任务还在用原来的账号，
  任务详情里的用量环不能按"现在选的账号"显示。`TaskOverview` 加 `#[serde(default)] account: Option<String>`：写代码的 Agent 用的账号的
  匿名编号，规则和桌面的 `usage_target(task)` 一样（正在运行的用启动时定下的，没在运行的用现在选的），只看内存和文件夹，放进总览不会变慢。
  用量环按这个编号到 `AccountsOverview` 里找对应账号的额度；还没拿到账号列表时不显示环。
- WSL 主机：主机上的 Agent 用的是主机自己的账号。第一版只显示这台电脑的；以后再通过 `ask(hosts, host, "phone_accounts")`
  加上，`AgentAccounts.host` 填主机名，命令加可选的 `host` 字段（只在电脑支持时发）。

#### 界面

- **入口**：左上菜单 → "AI 账号"（和"定时任务"同一层）。任务详情里写代码的 Agent 名字旁边，**这个任务实际用的账号**
  （`TaskOverview.account`）额度到 80% 时显示一个小的用量环，点了进这个 Agent 的账号页，并定位到那个账号。
- **页面**（iOS `AccountsView.swift`，Android `AccountsScreen.kt`）：最上面是"用完自动换账号"的开关；然后每种 Agent 一组，
  每个账号一张卡片：名字（邮箱，没有时用 `account.default` / `account.unnamed`）、来源、套餐、"在用 N 个"，每个窗口一条进度条
  （颜色按 `level`，和桌面一致），下面一行"x 小时后恢复"或者"照这个速度大约 15:20 用完"，最后是"x 分钟前更新"。
  选中的账号带勾；其他账号右边是"切换"。查不到时显示 `usage.signedOut` / `usage.failed`，并提示在电脑上重新登录；令牌过期（`expired`）显示 `usage.expired`：下次运行这个 Agent 时自动更新，不用重新登录。
  下拉刷新发 `force: true`。
- 手机上算剩余时间、颜色、节奏的规则，和桌面用同一组样例（`behavior.json` 加 `usage` 段落）。
- 文案尽量用现有的 `usage.*`、`account.*`，新增 `mobile.accounts.*`（"在电脑上添加账号"、"切换后，之后启动的 Agent 用它"等）。

### 2.3 安全

- 手机配对后本来就能让 Agent 在电脑上运行命令，切换账号不多给权限。邮箱经过端到端加密，只有这台手机能看到；**推送里永远不放邮箱**。
- 发给手机的只有解析好的用量，不发凭据、不发路径（编号是哈希）。
- 切换只影响之后启动的 Agent，可以随时换回去，所以默认不弹确认框，而是在切换后显示一条可以撤销的提示
  （"之后启动的 Claude 用 b@…，正在运行的不受影响 · 撤销"）。是否要确认见决策 D6。
- 如果以后做"立刻对这个任务生效"（停下 Agent，用新账号接回会话，和额度用完时自动换的流程一样），会打断正在做的事，必须先确认。

### 2.4 工作量

| 项 | 人日 |
|---|---|
| wire 结构、命令、契约样例、两端解析 | 1.5 |
| 电脑端：抽出共用函数、`AppHost::accounts`、后台查询后推送、执行命令、桌面界面刷新 | 2.5 |
| iOS 页面和入口 | 2 |
| Android 页面和入口 | 2 |
| 用量规则的共用样例、14 种语言 | 1 |
| 任务实际用的账号（`TaskOverview.account`） | 0.5 |
| 合计 | 约 9.5（WSL 主机的账号再加 1.5） |

---

## 3. 在手机上发起审阅

### 3.1 现状

电脑端（`crates/duolo-engine/src/engine.rs`、`review.rs`、`switch.rs`）：

- `start_review_for(id, reason)`：在临时副本里只读审阅；上一轮有逐条问题时，这一轮自动变成**复审**（把问题和写代码的 Agent 的回应交给审阅者核对）。
- `set_reviewer`、`review_with`（选审阅者，并记成以后的默认）、`cancel_review`、`reply_finding`（写代码的 Agent 用
  `duolo review reply` 回应）、`decide_finding`（你决定"不改也行 / 还是要改"，还是要改时由 `ops::decide_finding` 自动交回）。
- 桌面界面 `app/src/components/ReviewPanel.tsx`：开始、再审一次 / 复审、停止、"把 N 条交给 X"（在**界面里**拼出
  `review.handoffItems` 加上逐条内容，作为一条消息发出去）。

手机（已经有的不少）：

- 命令有 `StartReview { task }`、`SetReviewer`、`DecideFinding`（`crates/duolo-core/src/event.rs`）；手机端的 `Command`
  没有 `SetReviewer`（`DuoloKit/Wire/Messages.swift`）。
- 任务菜单里有"开始审阅 / 再审一次"，用的是任务当前的审阅者，**不能选**（`TaskView.swift` 的 `header`，Android 对应 `TaskScreen.kt`）。
- 审阅中：状态行显示"在审"，**不能停**。
- 结论：有逐条问题时用 `FindingsSection` 显示编号、严重程度、位置、回应，能逐条"不改也行 / 还是要改"，并且有"把 N 条交给 X"
  （`Dispatch.swift`、`Dispatch.kt`，同样是**在手机上拼消息**）；没有逐条问题时显示整段结论和"交给 X"（`TaskView.swift` 的 `reviewSection`）。
- "N 件待你确认"里有"审阅等你定"（`behavior.json` 的 `pending`）。

**差距**：不能选审阅者；不能停止审阅；不能告诉审阅者要重点看什么；看不到以前几轮；交回修改的消息由三端各拼一份（文案和格式可能对不上，手机拿到的全文
还可能被截过）；不能只交回其中几条；`AgentOption` 里没说这个 Agent 能不能审（桌面的 `HandoffDialog` 用 `reviews` 判断）。

### 3.2 设计

#### 协议

```rust
/// Review the task with `reviewer` (remembered as the task's and the default reviewer, like `duolo handoff --review`);
/// the task's own reviewer when absent. A re-review when the last round had findings. `reason` goes on the verdict.
ReviewWith {
    task: TaskId,
    #[serde(default)] reviewer: Option<String>,
    /// Why, recorded on the verdict (as from the bot or the CLI).
    #[serde(default)] reason: Option<String>,
    /// What the user asks the reviewer to look at; goes into the review prompt (see below).
    #[serde(default)] focus: Option<String>,
},
/// Stop the review that started with event `run` (`TaskOverview::review_run`); refused when another one runs now.
CancelReview { task: TaskId, run: u64 },
/// Send the open findings of round `round` (or only `items`) to the writer, worded by the computer
/// (`review.handoffItems`); the whole verdict (`review.handoff`) when it has no findings. Refused when the last
/// round isn't `round` any more.
SendFindings { task: TaskId, round: u32, #[serde(default)] items: Option<Vec<u32>> },
```

**命令要绑定是哪一次审阅**：命令可能在离线信箱里放一阵子，这期间电脑上可能已经开始了下一轮。不绑定的话，晚到的"停止"会停掉新的那一轮，
晚到的"交回第 2 条"会把新一轮里同编号的另一条问题交回去。所以：

- `TaskOverview` 加 `#[serde(default, skip_serializing_if = "Option::is_none")] review_run: Option<u64>`：正在进行的审阅开始时记下的
  `ReviewStarted` 事件编号（每次开始都不一样）。`CancelReview` 带上它，电脑上正在进行的不是这一次时不停，回新的错误码
  `reviewChanged`（"审阅已经换了一轮，请看最新的"）；已经结束了就什么都不做，回成功。
- `SendFindings` 带上 `round`（`ReviewOverview.round`），推送里也带着它（见 1.2 (b) 的 `Notice.round`），锁屏上的"交回修改"用推送里的轮次。
  电脑上最近一轮不是这一轮时回 `reviewChanged`，不发消息。
- 引擎的 `cancel_review` 加一个可选的"只停这一次"参数，`send_findings` 在拿着锁时核对轮次，核对和执行之间不放锁。

`AgentOption` 加 `#[serde(default)] reviews: Option<bool>`：能不能在后台审阅（`Engine::reviews_in_background`）。
旧电脑不发，手机当作"不知道"，照样列出来，选了不能审的由电脑回错误。

**兼容旧电脑**（看 `features`）：

| 手机要做的 | 新电脑 | 旧电脑 |
|---|---|---|
| 选审阅者并开始 | `ReviewWith` | 先发 `SetReviewer`，收到成功后再发 `StartReview`（两条都是旧电脑认识的命令） |
| 停止审阅 | `CancelReview` | 按钮置灰，说明电脑太旧 |
| 交回修改 | `SendFindings` | 照现在的做法，在手机上拼好再 `SendMessage`（旧电脑没法核对轮次，发之前手机自己核对一次本地的轮次） |
| 写要求 | `ReviewWith.focus` | 不显示这个输入框 |
| 看以前几轮 | `ReviewRound` | 不显示"以前几轮" |

#### 电脑端实现

- `ops::execute_from`：`ReviewWith` → 有 `reviewer` 时 `set_reviewer` 加 `set_default_reviewer`，然后开始审阅
  （和命令行的 `review_now` 一样）；`CancelReview` → 核对 `run` 后 `cancel_review`；`SendFindings` → 新函数 `ops::send_findings`。
- **补充说明去哪**：现在的 `start_review_for(id, reason)` 只把 `reason` 记在结论上，不交给审阅者；命令行的 `handoff --review`
  也不接受附加要求（`--review` 和要求互斥）。手机上的输入框是"让审阅者重点看什么"，用户会以为审阅者看得到，所以分开两个字段：
  - `reason`：为什么审，只记在结论上（和现在一样），手机上不单独提供输入框（Bot、命令行会填）；
  - `focus`：给审阅者的要求，引擎加 `start_review_with(id, reason, focus)`，把它作为用户的话接在审阅提示的最后
    （新的固定段落 `REVIEW_FOCUS`："The user asks you to pay particular attention to: …"），同时也记在结论上，界面显示"要求：…"。
  - 桌面的审阅入口和命令行要不要也加这个输入，放到实现时一起改（命令行可以去掉 `--review` 和要求的互斥）。
- **看以前几轮**：手机现在只拿得到最近一轮（`TaskOverview.review`，`fetch` 也只带最近一次的全文），历史事件里没有逐条问题和回应；
  桌面能看的以前几轮存在 `Task.earlier_reviews`（最多 `KEEP_REVIEWS` 轮）。新增一对查询消息：

  ```rust
  // PhoneMessage
  ReviewRound { task: TaskId, round: u32 },
  // DesktopMessage
  ReviewRound { task: TaskId, round: u32, review: Option<ReviewOverview>, output: String },
  ```

  `TaskOverview.review` 里加 `#[serde(default)] earlier: Vec<u32>`（还留着的以前几轮的轮次），手机据此显示"以前几轮（N）"；
  展开某一轮时先看本地有没有存过，没有就发 `ReviewRound`，收到后存进本地数据库（新表，按电脑、任务、轮次），以后不再要。
  电脑上已经删掉的轮次回 `review: None`，手机显示"这一轮已经不在电脑上了"。新配对、从来没打开过这个任务的手机走的也是这条路。
- `send_findings` 把现在 `ReviewPanel.tsx` 里拼消息的逻辑搬到 Rust（`duolo-engine/src/review.rs` 旁边）。桌面界面也改成调用它，
  以后三端只有这一份。拼的时候跳过已经"还是要改"交回过的条目（和手机现在的过滤条件一样）。
- **WSL 主机上的任务**：三条命令都带 `task`，`command_on` 会转过去，但旧主机**不会**回 `computerTooOld`：
  `computerTooOld` 是手机链路的 `unreadable_command` 生成的，转给主机走的是另一条 RPC（`phone_execute`），旧主机解不出新命令时 RPC 出错，
  `remote_execute` 现在把所有 RPC 错误都当成 `hostNotConnected`，手机会误以为主机断了。改法：
  - 主机的总览本来就是 `Overview`（`phone_overview`），新主机会带上自己的 `features`；电脑在 `RemotePart` 里留着每台主机的 `features`；
  - 转发之前先查：主机没有这条命令需要的功能时不转，直接回新的错误码 `hostTooOld { host }`（"{host} 上的 Duolo 版本太旧"）；
  - 总览里给手机的 `ProjectOverview` 加 `#[serde(default)] missing: Vec<String>`（这个项目所在的主机缺的功能），手机据此把那个任务上的入口置灰；
  - `remote_execute` 把"主机回了错误"和"连不上主机"分开，前者把主机的错误码原样交给手机，只有后者才是 `hostNotConnected`。
  这条对第 4 节的 `Handoff` 和第 2 节以后的主机账号同样适用，在 0.2 里一起实现。

#### 界面

- **入口 1：任务菜单**"审阅…"（已经有审阅结论、并且有人回复过时叫"复审…"，和桌面的 `review.recheck` 一致）。
  打开一个半屏面板：
  - "谁来审"：一排 Agent（图标加名字），默认是任务现在的审阅者；不是写代码的那个 Agent 排在前面；`reviews == false` 的置灰，
    写着 `handoff.cantReview`。
  - "让审阅者重点看什么（可选）"：一行输入框，发 `focus`，审阅者看得到（见上面"补充说明去哪"）。
  - 底部说明 `handoff.reviewFoot`（"只读副本，不会碰你的代码"），按钮"开始审阅"。不需要再确认。
- **入口 2：写完的提醒**的"审阅"按钮（锁屏，见 1.2 (e)），用默认的审阅者。
- **审阅中**：状态行右边加"停止"（和"在写"时的停止按钮在同一个位置）；点了先确认："停止审阅？已经审了 x 分钟，结论不会保存"。
- **结论**：继续用 `FindingsSection`，加上：
  - 每条左边可以勾选（默认勾上所有还要处理的），按钮写"把 N 条交给 X"，发 `SendFindings { items }`；
  - 顶上的轮次可以展开看前几轮（桌面的 `review.earlier`）；
  - 点推送进来时，直接滚到结论这里。
- **没有逐条问题的结论**：保持现在的整段显示，按钮改成发 `SendFindings { items: None }`。

### 3.3 安全

- 审阅本身是只读的（只读命令加临时副本），开始审阅不需要确认。
- 停止审阅会丢掉进行中的工作，要确认。
- 交回修改就是发一条消息，不需要确认；但同一个任务有命令还在发件箱里时按钮置灰（现在已经这样），防止重复发。
- 在锁屏上"交回修改 / 开始审阅"要先解锁。

### 3.4 工作量

| 项 | 人日 |
|---|---|
| 三条命令、`reviews` 字段、`send_findings` 搬到 Rust 并让桌面也用它、轮次和审阅实例的核对、`focus` 进提示、契约 | 3 |
| 以前几轮：`ReviewRound` 查询、手机本地存储 | 1.5 |
| WSL 主机的功能检查和错误码（也给第 2、4 节用） | 1 |
| iOS：审阅面板、停止、勾选、轮次 | 1.5 |
| Android：同上 | 1.5 |
| 旧电脑的退路、测试、文案 | 1 |
| 合计 | 约 9.5 |

---

## 4. 任务转交

### 4.1 现状

- **命令行** `duolo handoff <task> --to <agent> [--fork | --review] [要求…]`（`crates/duolo-cli/src/lib.rs`）：
  - 接力（默认）：`switch_writer_with`，原来的 Agent 停下，新的在同一个文件夹里接着做；以前在这个任务里用过的 Agent 会接回它原来的会话
    （`handoff.relayBackFoot`）。
  - `--fork`：`fork_task`，把现在的代码（包括没提交的改动）复制到新分支，新任务交给指定的 Agent，原来的任务继续。
  - `--review`：`review_now`，即设审阅者、记成默认、开始审阅。
  - 三种都带同一份交接说明（需求、最近的对话、现在的改动），由引擎生成（`duolo-engine/src/switch.rs`、`handoff.rs`）。
- **桌面** `app/src/components/HandoffDialog.tsx`：选谁、做什么（接着做 / 审阅）、在哪做（这个任务里接力 / 新任务）、
  附加要求。不能交的情况：直接在项目文件夹里运行的任务（`inPlace`）不能审阅、也不能分出新任务；选的 Agent 不能审；
  接力时选的就是正在写的那个。
- **手机**：协议里有 `SwitchWriter { task, agent }`（`ops::execute_from` 会马上启动新的 Agent），但**没有附加要求**，
  手机的 `Command` 也没有它，界面上没有入口。没有分出新任务的命令。

### 4.2 设计

#### 协议

新增一条命令，和命令行的三种做法一一对应（不往 `SwitchWriter` 里加字段，原因见 0.1）：

```rust
/// Hand the task to another agent, like `duolo handoff`: `relay` (it takes over here; the writer stops), `fork` (a new
/// task on a copy of the current code; the result's `task` is the new one), or `review` (same as `ReviewWith`).
/// `request` is the user's note, added to the handoff.
Handoff {
    task: TaskId,
    to: String,
    mode: HandoffMode,
    #[serde(default)] request: String,
    /// What the user saw when confirming (`relay` only): the writer's kind and the time its current status began
    /// (`TaskOverview::since`). The computer refuses when either changed.
    #[serde(default)] seen: Option<HandoffSeen>,
},

pub struct HandoffSeen { pub writer: String, pub since: u64 }
```

**补充说明去哪**（三种做法不一样，写清楚）：`relay`、`fork` 的 `request` 接在交接说明的最后（"What the user wants you to do now:"，
`handoff::user_words`），新 Agent 看得到；`review` 的 `request` 就是第 3 节的 `focus`，进审阅提示，并记在结论上。

`TaskOverview` 加三个字段，让手机能和桌面一样判断：

- `#[serde(default)] in_place: bool`：直接在项目文件夹里运行；
- `#[serde(default)] resumable: Vec<String>`：在这个任务里用过、能接回会话的 Agent（桌面 `Task.resumable`）；
- 能不能审，用第 3 节加在 `AgentOption` 上的 `reviews`。

#### 电脑端实现

- `ops::execute_from`：
  - `relay` → 先在拿着锁时核对 `seen`：现在写代码的 Agent 不是 `seen.writer`，或者它的状态开始时间不是 `seen.since`（换过人、开始了新一轮、
    又在等你），就不换，回新的错误码 `taskChanged`（"任务刚刚有了变化，看一下再决定"），手机刷新面板上的状态，让用户重新确认。
    核对通过后 `ops::switch_writer(engine, task, kind, &request)`，再 `start_agent`（和现在的 `SwitchWriter` 一样，没人在电脑前点，直接启动）。
    `ops::switch_writer` 中间会放锁去做 git 快照，所以放锁后重新拿锁时（`switch_writer_at`）再核对一次，不一致同样回 `taskChanged`；
  - `fork` → `ops::fork_task`，再启动新任务的 Agent，`CommandResult.task` 是新任务；
  - `review` → 同 `ReviewWith`（`request` 作为 `focus`）。
- **分出新任务也要防止重复创建，而且要覆盖做到一半的情况**：现在 `CreateTask` 只在最后登记的 `Task` 上写 `origin`。
  `check_out` 已经建好分支和 worktree、`finish_task` 还没登记任务时电脑退出，`created_by` 找不到，手机重发会再建一份。
  `CreateTask` 和 `Handoff { mode: fork }` 一起改成"先预留"：
  1. 在建 worktree **之前**，通过 `Engine::update` 在 `State` 里存一条预留记录 `PendingCreation { origin, task: TaskId, worktree, branch }`
     （新字段 `#[serde(default)] pending_creations`），任务编号在这时就分配好；
  2. `check_out`、`finish_task` 照常做，`finish_task` 登记任务的同一次 `update` 里删掉预留；
  3. 重发（`Verdict::Recover`）或电脑重启时，`created_by` 先找已登记的任务，再找预留：worktree 和分支已经在了就用预留的编号和路径接着
     `finish_task`，没建成就清掉残留后用同一个编号重来；
  4. 测试：在 `check_out` 之后、`finish_task` 之前模拟退出，重发同一个命令编号，只得到一个任务、一个 worktree、一个分支。
  `desk.rs` 判断要不要找回时把 `Handoff { mode: fork }` 也算上。
  **已废弃**：预留做了三轮，每轮都要为新的中断点补机制，最后改成只靠命令日志、没登记的按新编号重做
  （docs/design/mobile-architecture-rules.md 规则 2）。做到一半留下的工作树不自动清理，是已知代价。
- 分出新任务要用 git、要几秒，已经在 `ops::fork_task` 里不拿着锁做了；手机命令本来就在后台线程执行。
- WSL 主机上的任务：命令带 `task`，`command_on` 会转过去；新任务的编号按 `remote_execute` 换算成电脑的编号。

#### 界面

- **入口**：任务详情菜单"转交…"（`handoff.button`）。图标和桌面工具栏的"转交"一样用"向前"的意思（桌面是 `Forward`），
  手机的 Octicons 里还没有，要用 `mobile/scripts` 加一个（例如 `reply` 镜像或 `arrow-right`）。
  任务列表的行上不加：左滑已经是关闭，右滑是回答。
- **面板**（iOS 新的 `HandoffSheet.swift`，Android `HandoffSheet.kt`），结构照着桌面的 `HandoffDialog` 做，文案全部复用 `handoff.*`：
  1. **谁**：一排 Agent，默认是上次的审阅者、而且不是正在写的那个。
  2. **做什么**：接着做 / 审阅（审阅就是第 3 节的审阅面板，这里不重复做一遍）。
  3. **在哪做**（接着做时）：这个任务里接力 / 新任务。`in_place` 的任务只能接力，另一个选项置灰，写着 `error.needsGit`。
  4. **补充说明（可选）**：多行输入，可以用语音（复用输入框的语音按钮）。
  5. 底部一行说明会发生什么（`handoff.relayFoot` / `relayBackFoot` / `forkFoot`），按钮 `handoff.relayAction` / `forkAction`。
- **做完以后**：接力时留在这个任务，对话里会出现电脑记下的 `writer_changed`；分出新任务时，用 `CommandResult.task` 直接打开新任务，
  返回时回到原来的任务。
- **Duolo Bot**：Bot 的方案里已经有"接着做已有任务"（`PlanItemOverview.task`），这次不改。

### 4.3 安全

- **接力**会停下正在写的 Agent（它手上的这一轮会被打断）：写代码的 Agent 正在干活（`writing`）或在等你（`needs_you`）时，
  先确认："X 会停下，Y 在同一个文件夹里接着做"。空闲时，面板上的按钮本身就算确认。
  确认只对用户看到的那个状态有效：命令带着 `seen`，电脑发现写代码的 Agent 或它的状态变了就拒绝（`taskChanged`），
  手机重新显示当前状态，要用户再确认一次，不会停掉用户没看到的那一轮。
- **分出新任务**不影响原来的任务，不需要再确认；电脑上没有空间、git 出错时回错误码，面板上显示。
- 选了"就是它在写"的 Agent 做接力、选了不能审的 Agent 做审阅：按钮置灰，原因写在底部，和桌面一样。
- 附加要求是用户的话，按现在的规则接在交接说明的最后（`handoff::user_words`），不会被当成 Duolo 自己说的话。

### 4.4 工作量

| 项 | 人日 |
|---|---|
| `Handoff` 命令、`TaskOverview` 新字段、`seen` 核对、契约 | 1.5 |
| 新建和分出任务的预留记录、中断恢复和测试 | 1.5 |
| iOS 面板和入口 | 1.5 |
| Android 面板和入口 | 1.5 |
| 测试（含 WSL 转发、重发不会建两个任务）、文案 | 1 |
| 合计 | 约 7 |

---

## 5. 分阶段计划（按收益和成本排）

| 阶段 | 内容 | 收益 | 人日 |
|---|---|---|---|
| **1** | 0.2 `features`；**审阅**全部（第 3 节）；**通知**的 (a) 补漏推、(b) 新字段、(c) 级别、分组、去重、角标、(i) 权限状态 | 高：最常见的"等你"不再漏掉；审阅已经做了七成，补完就能在手机上走完一轮 | 约 17 |
| **2** | **转交**（第 4 节）；**账号**查看和切换（第 2 节，只做这台电脑） | 中：在外面也能换人、看额度、换号 | 约 16.5 |
| **3** | 通知的 (d) 锁屏内容、(f) 电脑前有人时不推、(g) 每台手机的偏好、(e) 锁屏操作 | 中：少打扰、少开应用；成本主要在三个系统的空闲时间和后台执行 | 约 10.5 |
| **4（可选）** | 通知的 (h) 额度和定时任务提醒；WSL 主机的账号；"立刻对这个任务生效"的换号；应用没打开时撤掉已处理的通知；锁屏直接回答 Agent 的问题 | 低到中 | 按需估 |

每个阶段单独发版。电脑端先发（只是多了能力，旧手机不受影响），手机再发。

每个阶段做完都要跑：`cargo fmt --all && cargo clippy --all-targets -- -D warnings && cargo test --workspace`、`cd app && pnpm build`、
`swift test --package-path mobile/ios/DuoloKit`、`./gradlew :core:test :app:assembleDebug`；联调用 `pnpm --dir server mobile-sandbox`
（沙箱的模拟电脑要加上新命令）。推送相关的（Time Sensitive、锁屏操作、collapse）要在真机上验证。

---

## 6. 需要你拍板的决策

| # | 问题 | 我的建议 |
|---|---|---|
| D1 | **默认推送哪些事件** | 默认开：等你选、方案待批准、Bot 在问、审阅等你定、异常退出、审阅失败、写完、审完。默认关：自动换了账号。账号全部用完：开。定时任务被自动暂停：开（低级别）。手机上按每一种（`reason`）单独开关，例如能只关"方案待批准"、保留"等你选" |
| D2 | **锁屏显示多少内容** | 默认"任务名、状态和第一句"（和现在一样），同时跟着系统的"显示预览"设置走；手机设置里能改成另外两档 |
| D3 | **哪些用 Time Sensitive**（能穿过专注模式） | 等你选、方案待批准、Bot 在问、异常退出；做完、审完用普通级别 |
| D4 | **锁屏操作的范围** | 只对"不会动代码"的方案（只有只读或可撤销的动作，没有任务和定时任务）提供锁屏批准，要先解锁（Face ID），电脑执行时再核对一遍；其他方案只能打开看；允许"交回修改"和"开始审阅"；**不允许**在锁屏上直接回答 Agent 的权限提问（选项的意思因 Agent 而异，看不到详情容易答错） |
| D5 | **电脑前有人时** | 默认"延迟"：做完了不推，要你处理的等 3 分钟还没人管再推；"有人"指最近 2 分钟有键盘鼠标操作，不要求 Duolo 窗口在前台；手机上可以改成"照常推送"或"不推" |
| D6 | **手动切换账号要不要确认** | 不弹确认框，切换后显示一条可以撤销的提示（只影响之后启动的 Agent）；第一版不做"立刻对正在运行的任务生效" |
| D7 | **手机上显示账号邮箱吗** | 显示完整邮箱（端到端加密，只有这台手机能看到）；推送里永远不放 |
| D8 | **手机上能开关"用完自动换账号"吗** | 能 |
| D9 | **手机上提供"分出新任务"吗**（会在电脑上多建一个 worktree） | 提供；接力时如果写代码的 Agent 正在干活或在等你，先确认 |
| D10 | **推送偏好存在哪** | 每台手机各自存在电脑的 `link.json`，和电脑自己的通知开关分开 |
| D11 | 如果扩展里设 Time Sensitive 不生效，**能不能让服务器知道"这条是要你处理的"** | 可以，只多知道这一位信息，不知道是哪个任务、什么内容 |
