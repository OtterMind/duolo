# Duolo 服务端

[English](README.md) · 简体中文

所有用户共用的一套服务：账号登录、设备配对，以及电脑端（Mac / Windows / Linux）和手机之间的消息转发。
代码和执行都留在用户自己的电脑上。服务端只转发消息内容，不解析；内容由客户端做端到端加密，服务端看不到代码和对话。

- Node 22 + TypeScript，Fastify（HTTP）+ `ws`（WebSocket）
- PostgreSQL
- 登录用开源的 [better-auth](https://www.better-auth.com)：邮箱验证码、Google、GitHub、Apple，原生客户端用 `Authorization: Bearer <令牌>`。手机配对前必须登录（见 [docs/design/mobile-sign-in.md](../docs/design/mobile-sign-in.md)）；电脑一直是匿名的，直到登录的手机和它配对

## 现状

还在开发，不能用于生产：

- 手机应用已经接入，带端到端加密（见 [docs/mobile.md](../docs/mobile.md)）。桌面应用还没有接入；在那之前，`true mobile-sandbox` 启动服务端和一台模拟电脑。
- 设了 `SMTP_URL` 时验证码通过 SMTP 发邮件，没设时只打印在日志里。
- 推送通知：任务在等你、做完了时，电脑端请服务端提醒没开着应用的配对手机。内容由电脑端加密，服务端只是交给 APNs / FCM（`src/push.ts`）。没配置凭据就不发。

## 本地运行

```sh
docker compose up -d      # PostgreSQL，端口 54329
pnpm install
pnpm dev                  # http://localhost:8787，启动时自动建表
pnpm test                 # 端到端测试（每次建一个临时数据库，跑完删掉）
```

## 部署

生产环境跑在 Docker 里，前面是 APISIX 和宿主机的 Nginx。部署脚本和配置见 [deploy/](../deploy/README.md)；服务器地址、密钥只放在本机不提交的文件里。

## 环境变量

| 变量 | 说明 | 默认 |
|---|---|---|
| `DATABASE_URL` | PostgreSQL 连接串 | `postgres://duolo:duolo@localhost:54329/duolo` |
| `DATABASE_TLS_CA_FILE` | 数据库 CA 文件路径。配置后，连接池和中转监听均强制使用 TLS 并验证证书和主机名，覆盖连接串里的 SSL 模式。请先在数据库端启用 TLS。 | 空 |
| `BETTER_AUTH_SECRET` | 会话签名密钥，**生产环境（`NODE_ENV=production`）必须设置** | 开发用的固定值 |
| `PUBLIC_URL` | 对外地址 | `http://localhost:8787` |
| `PORT` / `HOST` | 监听地址 | `8787` / `0.0.0.0` |
| `MAILBOX_TTL_DAYS` | 离线消息最多存几天 | `7` |
| `MAX_MESSAGE_BYTES` | 单条消息上限 | `262144` |
| `BLOB_MAX_MB` | 单张加密图片的上限 | `10` |
| `BLOB_QUOTA_MB` | 一个用户还没被取走的加密图片合计上限 | `200` |
| `RELAY_HEARTBEAT_SECONDS` | 多久 ping 一次在线设备；上一次也没回应的断开，并通知其他设备它离线了 | `30` |
| `RELAY_PRESENCE_SECONDS` | 多个实例时：每个实例隔多久向其他实例报一次自己连着的设备；某个实例三倍时间没报（崩溃了），它的设备算离线 | `30` |
| `TRUST_PROXY` | 客户端地址取 `X-Forwarded-For` 最左边的（限流用）。只在会覆盖这个头的反向代理后面打开，例如 `deploy/` 里的 Nginx | 生产环境 `true`，否则 `false` |
| `DOUBAO_ASR_API_KEY` | 语音输入用的豆包语音 API Key。为空时语音输入不可用。密钥只放在环境变量里，不要提交到仓库 | 空 |
| `DOUBAO_ASR_RESOURCE_ID` / `DOUBAO_ASR_URL` | 豆包流式语音识别的资源和地址 | `volc.seedasr.sauc.duration` / `wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async` |
| `VOICE_DAILY_MINUTES` / `VOICE_ANONYMOUS_DAILY_MINUTES` | 每个用户每天能用多少分钟语音输入（登录的 / 匿名的） | `120` / `30` |
| `REPORTS_ADMIN_TOKEN` | 开发者查看错误报告和日志的接口（`GET /v1/reports/groups`、`GET /v1/diagnostics/:id`）用的令牌。不填时这些接口返回 404 | 空 |
| `REPORTS_WEBHOOK_URL` | 第一次出现的错误、突然变多的错误会发到这里：飞书自定义机器人，或者接受 `{ "text": "…" }` 的地址（例如 Slack）。不填就不通知 | 空 |
| `REPORTS_WEBHOOK_SECRET` | 飞书机器人开了签名校验时，填它的密钥 | 空 |
| `VOICE_ORGANIZE_BASE_URL` / `VOICE_ORGANIZE_API_KEY` / `VOICE_ORGANIZE_MODEL` | 把原话整理成指令用的模型（OpenAI 兼容接口，地址到 `/v1` 为止）。有一项为空就不整理 | 空 |
| `VOICE_ORGANIZE_TIMEOUT_MS` | 整理最多等多久，超时用原话 | `4000` |
| `APNS_KEY_P8` / `APNS_KEY_ID` / `APNS_TEAM_ID` / `APNS_TOPIC` | iPhone 的推送通知：APNs 密钥（.p8 的内容，换行可以写成 `\n`）、密钥 ID、Apple 团队 ID、应用的 Bundle ID（`io.duolo.app`）。有一项为空就不给 iPhone 发 | 空 |
| `FCM_SERVICE_ACCOUNT_JSON` | Android 的推送通知：Firebase 服务账号密钥（整个 JSON 写成一行）。为空就不给 Android 发 | 空 |
| `AUTH_REQUIRED` | 手机必须登录（不能是匿名）才能配对。`false` 时和有账号之前一样，不登录也能配对 | `true` |
| `SMTP_URL` / `MAIL_FROM` | 验证码邮件走哪个 SMTP（`smtps://用户:密码@主机:465`）、发件人。`SMTP_URL` 为空时验证码只打在日志里 | 空 |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | Google 登录：OAuth 客户端，重定向地址 `$PUBLIC_URL/v1/auth/callback/google`。服务器要能访问 Google（见 `OUTBOUND_PROXY`）。为空就不提供 | 空 |
| `GITHUB_CLIENT_ID` / `GITHUB_CLIENT_SECRET` | GitHub 登录：OAuth 应用，回调地址 `$PUBLIC_URL/v1/auth/callback/github`。为空就不提供 | 空 |
| `OUTBOUND_PROXY` | HTTP 代理（`http://主机:端口`），给服务器直接访问不了的外部服务用，比如国内访问 Google。只有 `OUTBOUND_PROXY_DOMAINS` 里的域名和它们的子域名走代理 | 空 |
| `OUTBOUND_PROXY_DOMAINS` | 走 `OUTBOUND_PROXY` 的域名，逗号分隔 | `google.com,googleapis.com,github.com` |
| `APK_DIR` | 一个可写的文件夹：服务端在这里存一份最新发布的 Android `.apk`，`/download/apk` 直接从这里发，给访问不了 GitHub 的手机（国内）用。每个新版本只下载一次（GitHub 在 `OUTBOUND_PROXY_DOMAINS` 里时走代理），按发布记录的 SHA-256 校验后才换上，保留上一版。每个实例各存一份。为空时 `/download/apk` 跳到 GitHub | 空 |
| `APPLE_APP_BUNDLE_ID` | iPhone 应用里的 Apple 登录（`io.duolo.app`）：Apple 身份令牌的受众。为空就不提供 | 空 |
| `ADMIN_EMAILS` | 谁可以在 `/admin/stats` 查看使用统计：邮箱，逗号分隔。用邮件验证码登录，12 小时内有效。从名单里去掉并重启后立即失效。`REVIEW_EMAIL` 始终不能进。生产环境必须同时配置 `SMTP_URL`，否则服务端不启动。为空就没有这个页面 | 空 |
| `REVIEW_EMAIL` / `REVIEW_CODE` | 给应用审核用的账号：这个邮箱用这个 6 位验证码登录，不发邮件 | 空 |

## 接口

| 接口 | 说明 |
|---|---|
| `POST /v1/auth/email-otp/send-verification-otp` | 发验证码：`{ email, type: "sign-in" }`，邮件按 `Accept-Language` 选语言。每个邮箱每小时最多 5 次（`tooManyCodes`） |
| `POST /v1/auth/sign-in/email-otp` | 用验证码登录：`{ email, otp }` → `{ token, user }`，第一次登录自动注册 |
| `POST /v1/auth/sign-in/anonymous` | 不注册也能拿到一个匿名会话 → `{ token, user }`。电脑端用它做语音输入和配对；登录的手机和它配对时把它并入自己的账号 |
| `POST /v1/auth/sign-in/social` | iPhone 用 Apple 的身份令牌登录：`{ provider: "apple", idToken: { token, nonce } }` → `{ token, user }` |
| `GET /v1/account/options` | `{ required, methods }`：手机配对前是否必须登录、能用哪些方式（`apple`、`google`、`github`、`email`） |
| `GET /v1/account/native/start?provider&challenge` | 手机的浏览器开始用 Google 或 GitHub 登录；`challenge` 是手机留着的校验串的 SHA-256（base64url）。登录完回到 `duolo://signed-in?flow=…`（失败带 `&error=signInFailed`） |
| `POST /v1/account/native/exchange` | 手机领走浏览器登录留下的会话：`{ flow, verifier }` → `{ token }`，只能领一次 |
| `GET /v1/account`、`DELETE /v1/account` | 谁登录着；删除账号时一起删掉它的设备（电脑会重新匿名登录）、会话和数据 |
| `POST /v1/account/adopt` | 把登录前配对的电脑并入账号：`{ token }` 是手机连这台电脑用的令牌。电脑在别的账号下时回 `pairingOtherAccount` |
| `POST /v1/account/sign-out` | 结束账号会话（不能用来结束设备的会话） |
| `POST /v1/devices` | 登记当前设备：`{ name, platform: "mac" \| "windows" \| "linux" \| "ios" \| "android", publicKey }` |
| `GET /v1/devices` | 我的设备、公钥、是否在线 |
| `DELETE /v1/devices/:id` | 解除一台设备：它的登录会话失效，连接断开 |
| `PUT /v1/devices/me/push` | 上报推送令牌：`{ kind: "apns" \| "fcm", token, sandbox?, locale? }`。`sandbox` 是 iPhone 的开发版，`locale` 用来选通用文案的语言。`DELETE` 不再推送 |
| `POST /v1/push` | 只有电脑端能调：提醒一台配对的手机，`{ to, id, body, collapse? }` → `{ sent }`。`body` 和转发的消息一样是加密的（最多 2 KB）。`collapse`（可选，最多 64 个 `A-Z a-z 0-9 _ -`）作为 `apns-collapse-id` 交给 APNs，手机上同一个任务只显示最新一条；它由电脑用服务器没有的密钥算出来。手机在任意节点在线时跳过推送，失效的令牌会删除。每对电脑和手机十分钟最多尝试推送 60 次，限流时返回 HTTP 429 和 `Retry-After`。推送服务请求失败时返回 HTTP 424 和 `sent: false` |
| `POST /v1/reports` | Duolo 应用发来的错误报告，不带账号：`{ reports: [{ day, count, record }] }`，最多 20 条（样例见 `mobile/contract/reports.json`）。有不认识的字段就整个拒绝。保留 30 天。这个请求和下面诊断日志的请求都不写访问日志，也不存地址 |
| `POST /v1/diagnostics` | 用户主动发送的日志：`{ body }` → `{ id, key }`。保留 14 天 |
| `DELETE /v1/diagnostics/:id` | 删除日志，`key` 放在 `Duolo-Key` 请求头里 |
| `GET /v1/reports/groups`、`GET /v1/reports/groups/:id`、`GET /v1/diagnostics/:id` | 给开发者用，带 `Authorization: Bearer <REPORTS_ADMIN_TOKEN>`：按上报次数排列的错误、一个错误最近的报告、一个编号对应的日志 |
| `POST /v1/pairings` | 电脑端生成一次性配对码（10 分钟有效），放进二维码；手机调用返回 `desktopOnly` |
| `POST /v1/pairings/claim` | 手机用配对码配对：`{ code, device }` → `{ token, device, desktop }`（含电脑端的公钥；`token` 是手机连这台电脑专用的）。带着登录（`Authorization`）时电脑并入手机的账号；`AUTH_REQUIRED` 时不登录回 `signInRequired`；电脑在别的账号下回 `pairingOtherAccount` |
| `PUT /v1/blobs/:id` | 存一张发送方加密好的图片（请求体，`application/octet-stream`），收件设备写在 `Duolo-To` 请求头里，必须是同一个用户的。解密的密钥只放在端到端加密的命令里（见 `docs/design/attachments.md`）。`id` 是 16 到 64 个 `A-Z a-z 0-9 _ -`；同一张重发没关系，编号被别的图片占了回 `exists`。单张最大 `BLOB_MAX_MB`，一个用户等着取的合计最多 `BLOB_QUOTA_MB`（`blobQuotaExceeded`），每台设备每分钟最多 60 张。和消息保存一样久（`MAILBOX_TTL_DAYS`） |
| `GET /v1/blobs/:id`、`DELETE /v1/blobs/:id` | 收件设备（或发送方）取加密的图片，存好以后删掉 |
| `GET /v1/connect` | WebSocket 转发，协议见 `src/relay.ts` |
| `GET /v1/voice` | WebSocket 语音识别，匿名会话也能用。只将录音交给豆包识别，丢弃旧版客户端附带的热词和对话，协议见 `src/voice.ts` |
| `POST /v1/stats` | 没有关闭统计的桌面端发来的使用统计，不用登录：`{ install, version, platform, days: [{ day, opened, active, tokens: [{ agent, input, cacheRead, cacheWrite, output }] }] }`。每天发的是总数，服务端保留最大值，重复发送没有影响。见[使用统计](#使用统计) |
| `GET /`、`/privacy`、`/terms`、`/support` | `PUBLIC_URL` 指向的网页（`src/site.ts`）。首页和支持页的文案在 `locales/` 的 `site.*`；隐私政策和使用条款是法律文本，在 `site/` 下，只有英文和简体中文 |
| `GET /app` | 网站和桌面应用上的手机 App 二维码：iPhone 跳 App Store；Android 打开一页，可选 Google Play 或 `.apk`（中文或设了 `APK_DIR` 时 `.apk` 在前）；微信、QQ、钉钉、微博的内置浏览器提示在浏览器中打开；其他设备跳 `/download#phone` |
| `GET /v1/app/latest` | 最新的手机 App，手机每天问一次，用来提示更新：`{ ios: { version, url } \| null, android: { version, url, sha256? } \| null }`。`ios` 是 App Store 上的版本（每小时查一次）；`android` 是 `/download/apk` 发的那个（`APK_DIR` 里的，没有时是最新发布的）。从 Google Play 装的 Android 不看它 |
| `GET /install.sh`、`/install.ps1` | 一行安装脚本（`curl -fsSL $PUBLIC_URL/install.sh \| sh`、`irm $env:PUBLIC_URL/install.ps1 \| iex`），文件在 `site/` 下。文案取自 `locales/` 的 `install.*`，由 `scripts/install-messages.mjs` 写进脚本；测试在 `test/install.test.ts` |

错误统一返回错误码，例如 `{ "error": "invalidPairingCode" }`，客户端按自己的语言显示。

## 使用统计

除非用户关闭，桌面端会上报哪几天用过、Duolo 的任务里用了多少 Token（`src/stats.ts`、`crates/duolo-host/src/stats.rs`），保留 400 天。

管理员（`ADMIN_EMAILS`）在 `/admin/stats` 查看（`src/admin.ts`、`site/admin/`）：每天、7 天和 30 天的活跃安装数，新增安装，每天每个 Agent 的 Token，系统和版本分布，可以导出 CSV。页面只有汇总数字，没有安装编号，只做中文。也可以用 SQL 查看：

```sql
-- 每天的活跃安装数（active：用户做过操作；opened：窗口到过前台）和 Token
select * from stats_daily limit 30;
-- 每天每个 Agent 的 Token
select * from stats_daily_tokens order by day desc, total desc;
```

- 一个安装是一台电脑，不是一个人。关闭了统计的用户不计入，而且谁都能向这个接口发送数据：数字只作估算。每个地址能新增的数据有上限（`src/stats.ts`），一个安装每天最多计 200 亿 Token，不在 `site/agents/names.json` 里的 Agent 计入 `other`。
- 日期是用户当地的日期；页面上的“今天”按北京时间算。各桌面端在之后某天再次上报后，当天的 Token 才完整；断网的最多晚 30 天。
- 每套部署有自己的数据库，要把各处的数字加起来。

## 转发怎么保证送达

手机离线时，电脑把对话历史保存在本地。两端重新连上后，手机向电脑同步。任务事件和总览走即时转发，不进离线信箱。电脑仍可通过 APNs 或 FCM 单独发送加密通知，通知有效期最长 24 小时。

电脑离线时，联网的手机可将加密指令（包括输入的消息）排队等待送达，最长 7 天。电脑返回的命令结果有效期为 2 分钟。需要可靠送达的消息会以密文写入离线信箱（`mailbox` 表），接收设备在线时立即转发。收到设备的 `ack` 后，服务端删除对应记录。每小时清理一次过期记录和超期的加密附件，独立备份不在清理范围内。


对方上线时补发没确认的；同一个消息编号重复发送只存一次。超过 7 天（`MAILBOX_TTL_DAYS`）的消息自动清理。
带 `transient: true` 的消息（手机打开电脑本机网页的请求和响应）不进信箱：对方在线就推，不在线回 `offline` 错误。
发送方可以给每条消息定一个期限 `ttl`（毫秒，最长 7 天），过期的不再补发，清理时一起删掉；`ttl: 0` 等于 `transient`。
带 `collapse` 的消息，同一个发送方发给同一台设备、`collapse` 相同的，新的进信箱时删掉还没确认的旧的。
对方读得慢时（发给它、它还没读走的超过 256 KB），新来的消息先只存在信箱里，等它读到 64 KB 以下再按顺序发；
发送方不会被堵住（它的心跳照常有回应），信箱满了它会收到 `mailboxFull`。一条连接积压超过 8 MB 就断开，让它重连后从信箱取。
`ping` 一到就回，不排在之前的消息后面。

一台设备的信箱最多约 1 万条（有空位时每 100 条数一次，过期的不算），满了回 `mailboxFull` 错误；上线补发也按对方读的速度来：
一批发到 256 KB 为止，读到 64 KB 以下再发下一批；一次最多看 500 条，都发出去还没确认时，确认得差不多了再看下一批。

有几台服务器（主备切换期间）时，设备可能连在不同的实例上：消息照样存进共享的信箱，再用 PostgreSQL 的
`LISTEN/NOTIFY` 通知对方连着的那台去推；在线状态、解除设备也这样转告。`transient` 消息对方连在别的实例上时，先放进 `relay_transient` 表，再通知那台取走推送（取走就删，每小时清理一次超过五分钟仍未取走的记录）；新起的实例开始监听时会请别的实例把连着的设备重新报一遍在线。
