# Duolo 服务端

[English](README.md) · 简体中文

所有用户共用的一套服务：账号登录、设备配对，以及电脑端（Mac / Windows / Linux）和手机之间的消息转发。
代码和执行都留在用户自己的电脑上。服务端只转发消息内容，不解析；内容由客户端做端到端加密，服务端看不到代码和对话。

- Node 22 + TypeScript，Fastify（HTTP）+ `ws`（WebSocket）
- PostgreSQL
- 登录用开源的 [better-auth](https://www.better-auth.com)：邮箱验证码登录，原生客户端用 `Authorization: Bearer <令牌>`

## 现状

还在开发，不能用于生产：

- 手机应用已经接入，带端到端加密（见 [docs/mobile.md](../docs/mobile.md)）。桌面应用还没有接入；在那之前，`true mobile-sandbox` 启动服务端和一台模拟电脑。
- 没有接邮件服务，任何环境下验证码都只打印在日志里。要发真实邮件，实现 `src/mailer.ts` 里的 `Mailer` 接口，并在 `src/main.ts` 里换上。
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
| `VOICE_ORGANIZE_BASE_URL` / `VOICE_ORGANIZE_API_KEY` / `VOICE_ORGANIZE_MODEL` | 把原话整理成指令用的模型（OpenAI 兼容接口，地址到 `/v1` 为止）。有一项为空就不整理 | 空 |
| `VOICE_ORGANIZE_TIMEOUT_MS` | 整理最多等多久，超时用原话 | `4000` |
| `APNS_KEY_P8` / `APNS_KEY_ID` / `APNS_TEAM_ID` / `APNS_TOPIC` | iPhone 的推送通知：APNs 密钥（.p8 的内容，换行可以写成 `\n`）、密钥 ID、Apple 团队 ID、应用的 Bundle ID（`io.duolo.app`）。有一项为空就不给 iPhone 发 | 空 |
| `FCM_SERVICE_ACCOUNT_JSON` | Android 的推送通知：Firebase 服务账号密钥（整个 JSON 写成一行）。为空就不给 Android 发 | 空 |
| `FEEDBACK_GITHUB_TOKEN` | 没登录 GitHub CLI 的用户提的需求和 bug 由它代发：一个 fine-grained 的 GitHub 令牌，只给 `FEEDBACK_REPO` 的 Issues 读写权限，issue 以它的账号建。为空就不代发（电脑端提示用 `gh`） | 空 |
| `FEEDBACK_REPO` | 反馈的 issue 建在哪个仓库 | `OtterMind/duolo` |
| `FEEDBACK_DAILY_PER_SENDER` / `FEEDBACK_DAILY_TOTAL` | 每个地址、每台电脑每天最多代发几条，整个服务每天最多几条 | `10` / `300` |

## 接口

| 接口 | 说明 |
|---|---|
| `POST /v1/auth/email-otp/send-verification-otp` | 发验证码：`{ email, type: "sign-in" }`，邮件按 `Accept-Language` 选语言 |
| `POST /v1/auth/sign-in/email-otp` | 用验证码登录：`{ email, otp }` → `{ token, user }`，第一次登录自动注册 |
| `POST /v1/auth/sign-in/anonymous` | 不注册也能拿到一个匿名会话 → `{ token, user }`。电脑端用它做语音输入；以后用邮箱登录时合并成正式账号 |
| `POST /v1/devices` | 登记当前设备：`{ name, platform: "mac" \| "windows" \| "linux" \| "ios" \| "android", publicKey }` |
| `GET /v1/devices` | 我的设备、公钥、是否在线 |
| `DELETE /v1/devices/:id` | 解除一台设备：它的登录会话失效，连接断开 |
| `PUT /v1/devices/me/push` | 上报推送令牌：`{ kind: "apns" \| "fcm", token, sandbox?, locale? }`。`sandbox` 是 iPhone 的开发版，`locale` 用来选通用文案的语言。`DELETE` 不再推送 |
| `POST /v1/push` | 只有电脑端能调：提醒一台配对的手机，`{ to, id, body, collapse? }` → `{ sent }`。`body` 和转发的消息一样是加密的（最多 2 KB）。`collapse`（可选，最多 64 个 `A-Z a-z 0-9 _ -`）作为 `apns-collapse-id` 交给 APNs，手机上同一个任务只显示最新一条；它由电脑用服务器没有的密钥算出来。在线的手机不推，失效的令牌删掉，每台电脑十分钟最多 30 次（`rateLimited`） |
| `POST /v1/pairings` | 电脑端生成一次性配对码（10 分钟有效），放进二维码；手机调用返回 `desktopOnly` |
| `POST /v1/pairings/claim` | 手机用配对码登录同一个账号：`{ code, device }` → `{ token, device, desktop }`（含电脑端的公钥） |
| `PUT /v1/blobs/:id` | 存一张发送方加密好的图片（请求体，`application/octet-stream`），收件设备写在 `Duolo-To` 请求头里，必须是同一个用户的。解密的密钥只放在端到端加密的命令里（见 `docs/design/attachments.md`）。`id` 是 16 到 64 个 `A-Z a-z 0-9 _ -`；同一张重发没关系，编号被别的图片占了回 `exists`。单张最大 `BLOB_MAX_MB`，一个用户等着取的合计最多 `BLOB_QUOTA_MB`（`blobQuotaExceeded`），每台设备每分钟最多 60 张。和消息保存一样久（`MAILBOX_TTL_DAYS`） |
| `GET /v1/blobs/:id`、`DELETE /v1/blobs/:id` | 收件设备（或发送方）取加密的图片，存好以后删掉 |
| `GET /v1/connect` | WebSocket 转发，协议见 `src/relay.ts` |
| `GET /v1/voice` | WebSocket 语音识别，匿名会话也能用。声音连同任务的热词和最近的对话一起交给豆包识别，协议见 `src/voice.ts` |
| `POST /v1/feedback` | 由机器人代发一条需求或 bug，不用登录：`{ title, body, kind?: "bug" \| "feature", install }` → `{ number, url }`。`install` 是电脑端的随机编号；类型变成 `bug` 或 `enhancement` 标签。按地址、按电脑每天限量（`rateLimited`）；没有 `FEEDBACK_GITHUB_TOKEN` 时回 `feedbackUnavailable`。见 `docs/feedback.md` |
| `POST /v1/feedback/:number/plus-one` | "我也遇到了"：`{ install }` → `{ count }`。每台电脑只算一次；人数写在机器人维护的一条评论里。每个地址每天最多 30 次 |
| `GET /v1/feedback/search?q=` | 相似的 issue：`{ issues: [{ number, title, url, state }] }`，五分钟内重复的直接用上次的结果 |
| `GET /v1/feedback/states?numbers=1,2` | 这些 issue 的状态（最多 50 个）：`{ states: { "1": "open" \| "done" \| "declined" \| "duplicate" } }`，查不到的不列 |
| `GET /`、`/privacy`、`/terms`、`/support` | `PUBLIC_URL` 指向的网页（`src/site.ts`）。首页和支持页的文案在 `locales/` 的 `site.*`；隐私政策和使用条款是法律文本，在 `site/` 下，只有英文和简体中文 |
| `GET /install.sh`、`/install.ps1` | 一行安装脚本（`curl -fsSL $PUBLIC_URL/install.sh \| sh`、`irm $env:PUBLIC_URL/install.ps1 \| iex`），文件在 `site/` 下。文案取自 `locales/` 的 `install.*`，由 `scripts/install-messages.mjs` 写进脚本；测试在 `test/install.test.ts` |

错误统一返回错误码，例如 `{ "error": "invalidPairingCode" }`，客户端按自己的语言显示。

## 转发怎么保证送达

每条消息先存进离线信箱（`mailbox` 表），对方在线就立刻推，收到对方的 `ack` 才删除；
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
`LISTEN/NOTIFY` 通知对方连着的那台去推；在线状态、解除设备也这样转告。`transient` 消息对方连在别的实例上时，先放进 `relay_transient` 表，再通知那台取走推送（取走就删，没人取的五分钟后清掉）；新起的实例开始监听时会请别的实例把连着的设备重新报一遍在线。
