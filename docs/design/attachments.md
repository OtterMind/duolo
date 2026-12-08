# 发图片：手机和桌面对话模式

目标：在手机上和桌面的对话模式里，都能给 Agent 发截图、照片。Agent 收到的是真的图片，不只是一段文字说明。
两端对话里都能看到发过的图。

**已决定**（2026-12-07）：
- 手机传图用新的加密上传接口，不切片走消息通道。
- 手机和桌面一起做。
- 上限按建议：一条消息 9 张，单张 10 MB；这次只做图片。
- 手机向电脑要图（桌面上发的图在手机上显示）放到第二期，现在手机上只显示占位（2026-12-08）。
- 终端模式的 `image_in_worktree` 先不做，遇到只能读工作区里文件的 Agent 再加。

## 现在的问题

- **手机发不了图**：输入框只有打字和语音。`send_message` 命令只有 `task` 和 `text` 两个字段。服务器转发的一条消息最大
  256 KB（`MAX_MESSAGE_BYTES`），手机照片放不进去。
- **桌面对话模式发不了图**：ChatView 的输入框没有附件按钮，也不能粘贴或拖进图片。只有新建任务面板能附加文件，做法是往需求里插
  一段 `@/路径`。
- **内核只认文字**：
  - `Engine::submit`、排队的消息（`live.pending`）、聊天会话的发送队列都只放字符串。
  - 三种对话协议发出去的都只有 `{"type":"text"}`：`duolo-chat` 的 `claude.rs`、`codex.rs`、`acp.rs`。

三种协议本身都能带图片：
- Claude 的 stream-json 可以带 `image` 内容块；
- Codex 的 app-server 可以带 `localImage`（本地文件路径）；
- ACP 在 Agent 握手时声明 `promptCapabilities.image` 后，可以带 `image` 内容块。

## 整体流程

```
手机：选图 → 压缩 → 随机密钥加密 → PUT /v1/blobs/<id>（服务器只存密文）
     → send_message { text, images: [{ id, key, sha256, … }] }（端到端加密，走原来的通道）
电脑：收到命令 → 下载 → 解密、校验 → 存进附件目录 → 删掉服务器上的副本
     → Engine 把文字和图片一起交给 Agent → 任务事件里记下图片
两端：对话里那条消息下面显示缩略图
```

桌面对话模式少了上传这一步：粘贴、拖进或选好的图片直接存进附件目录，后面一样。

## 协议（先改 `mobile/contract/`）

### 命令

`send_message` 和 `create_task` 各加一个可选字段 `images`：

```jsonc
{ "type": "send_message", "task": 3, "text": "这里报错了",
  "images": [{ "id": "q3Zt…", "mime": "image/jpeg", "width": 1536, "height": 2048, "bytes": 412345,
               "sha256": "…", "key": "…" }] }
```

- `id`：手机生成的随机编号（16 字节，base64url），同时是服务器上那份密文的编号和电脑上的文件名。
- `key`：这张图的密钥（32 字节，base64）。只出现在端到端加密的命令里，服务器拿不到。
- `sha256`：明文的哈希，电脑解密后再校验一遍。
- 字段可以不带，规则不变：新字段带 `#[serde(default)]`，图片列表为空时不写出来。旧电脑不认这个字段，会只收到文字，
  所以手机只在电脑支持时才显示选图按钮（见下面的 `images` 功能）。
- 只有图片、没有文字的消息也要能发。现在 `send_message_from` 遇到空文字就直接返回，要改。
- 一条消息最多 9 张图。

### 功能开关

`wire::feature` 加一个 `IMAGES = "images"`，写进总览的 `features`。电脑不支持时，手机不显示选图按钮。

### 任务事件

`EventKind::Message` 加 `images: Vec<ImageRef>`（`id`、`mime`、`width`、`height`），只放编号和尺寸，不放图片本身。
任务事件照常同步到手机，不会因为图片变大。

### 手机向电脑要图

桌面上粘贴的图片，手机上没有。手机在用户点开这张图时才去要：

- 手机发 `PhoneMessage::Image { task, id }`；
- 电脑把图片缩小到长边 1280 像素，用新密钥加密后上传；
- 电脑回 `DesktopMessage::Image { id, key, sha256 }`，手机下载、解密，存进自己的缓存。

只在电脑有 `images` 功能时才发。

## 加密

在 `mobile/contract/crypto.json` 里加图片密文的样例，三端用同一份样例测试。

- 每张图一把随机密钥，不复用配对时算出的方向密钥。这样手机→电脑、电脑→手机用的是同一套做法。
- 密文格式和消息一样：`1 | nonce | 密文 | 标签`，ChaCha20-Poly1305。附加数据是 `duolo/blob/v1\n<id>`：服务器把两张图的
  编号对调，解密就会失败。
- 上传的是原始字节，不做 base64。

## 服务器

新加三个接口，都要先登录成某台设备（`requireDevice`）。

| 接口 | 谁能调 | 做什么 |
| --- | --- | --- |
| `PUT /v1/blobs/:id` | 发送方 | 存一份密文。请求头 `Duolo-To` 写收件设备，必须是同一个用户的。编号已经存在时返回 409。 |
| `GET /v1/blobs/:id` | 收件设备、发送方 | 取密文。 |
| `DELETE /v1/blobs/:id` | 收件设备、发送方 | 收件设备存好以后删掉。 |

- **存在 PostgreSQL**：新加 `blob` 表，字段是编号、发送方、收件方、用户、大小、内容（bytea）和创建时间。
  多台服务器共用一个数据库，所以任何一台都能取到，不用另外接对象存储。以后量大了再换。
- **限制**（环境变量，默认值如下）：
  - `BLOB_MAX_BYTES`：单张 10 MB；
  - `BLOB_QUOTA_MB`：每个用户还没取走的合计 200 MB，超了返回 413，手机提示先等电脑收下；
  - 每台设备每分钟最多上传 60 张。
- **保存多久**：和离线信箱一样，`MAILBOX_TTL_DAYS`（7 天）。命令在信箱里最多等 7 天，图片要等得一样久。
  电脑取走后会删掉；没人取的由 `purge` 清掉。删除设备时一起删。
- **只对这几个接口放宽请求大小**：Fastify 的 `bodyLimit` 现在是 1 MB，`deploy/remote/setup.sh` 里 Nginx 的
  `client_max_body_size` 是 2m。给 `/v1/blobs/` 单独设 12m，其他接口不变。
- `server/README.md` 和 `server/README.zh-CN.md` 都写上这几个环境变量。

## 手机端（iOS、Android 一样）

- **选图**：输入框左边加一个"图片"图标按钮，带翻译过的提示。点开可以从相册选（iOS 用 `PhotosPicker`，Android 用
  `PickVisualMedia`，都不用申请相册权限），也可以拍照（相机权限已经有了，扫码用的）。新建任务页也有这个按钮。
- **压缩**：长边最多 2048 像素，转成 JPEG（质量 0.8），去掉位置信息。HEIC 也转成 JPEG，这样 Agent 都认识。
  截图一般在 300 KB 左右。
- **待发区**：输入框上方显示缩略图，每张右上角可以删。最多 9 张。
- **发送**：
  - 和文字消息一样先进发件箱（`outbox`），所以没网时也能先发，连上后再传。
  - 先把每张图加密上传，全部传完才发命令。已经传上去的不重传。
  - 传图失败按现在的规则重试；上传接口返回 413 等用户能处理的错误时停下，提示原因。
  - 发出前，消息显示"正在上传 2/3"。
- **显示**：消息下面显示缩略图，点开看大图，可以双指缩放、保存到相册。手机自己发的图用本地留的那份；没有的显示占位，
  点开时向电脑要（见上面）。
- **缓存**：
  - iOS 放在 `Application Support/attachments/`，Android 放在应用私有目录的 `attachments/`；
  - 合计超过 200 MB 时，先删最久没看的；
  - 退出登录时清空。
- **核心库和界面分开**：压缩、加密、上传、缓存放在 DuoloKit 和 Android 的 `core/` 里，界面只调用它们，不碰网络。
  两端加同样的测试。

## 电脑端

### 收图（`duolo-link`）

命令本来就在单独的线程里执行，下载也在这个线程里做，不拿引擎的锁。

1. 命令里的图片有 `key` 时，先下载、解密、校验 `sha256`。还要检查文件头确实是 JPEG、PNG、WebP 或 GIF。
2. 存进附件目录，删掉服务器上的副本。
3. 把命令里的图片换成本地编号（去掉 `key`），再交给 `ops::execute_from`。
4. 下载或校验失败时返回新的错误码 `error.imageUnavailable`（14 种语言），手机显示原因，用户可以重发。
5. `link.log` 记下图片的编号、大小和用时，不记内容。

同一条命令重发时，已经存好的图片不再下载。

### 附件目录

- 位置是 `~/.duolo/attachments/<任务号>/<id>.<扩展名>`，路径由 `duolo_core::paths` 提供。
- 引擎只接受这个目录里的编号，编号只能是 base64url 字符。别的设备不能借这个字段让 Agent 读电脑上的任意文件。
- 任务从历史里删掉时，它的附件目录一起删掉。

### 内核（`duolo-engine`）

- 新加一个 `Outgoing { text, images: Vec<PathBuf> }`。`Engine::submit`、`send_message_as`、`live.pending` 和聊天会话的
  发送队列都改成放 `Outgoing`。旧的只传文字的调用照样能用。
- 任务事件 `Message` 写进 `images`。
- 提示词钩子（`hooks::transform`）只改文字，图片原样带上。

### 怎么交给 Agent

**对话模式**（`duolo-chat`）。`Driver::prompt` 改成接 `&Outgoing`：

- **Claude**（stream-json）：每张图一个内容块 `{"type":"image","source":{"type":"base64","media_type":…,"data":…}}`，
  放在文字前面。
- **Codex**（app-server）：每张图一个 `{"type":"localImage","path":…}`。
- **ACP**：Agent 握手时声明了 `promptCapabilities.image`，就发 `{"type":"image","mimeType":…,"data":…}`；
  没声明时退回文字，在后面加上图片路径。
- 能不能带图片由协议和 Agent 自己报告的能力决定，内核里不写 Agent 的名字。

**终端模式**：在文字后面加上图片的引用，和新建任务面板的附件一样。

- 引用怎么写由 Agent 插件声明：`agent.toml` 的 `[start]` 里加 `image_ref`，例如 Claude 写 `"@{path}"`。
  没写时就用路径本身。
- 有的 Agent 只能读工作区里的文件。这种 Agent 声明 `image_in_worktree = true`，电脑把图片复制到工作区的
  `.duolo/attachments/` 下，并把这个目录写进 `.git/info/exclude`，免得被提交。
- 字段说明写进 `docs/agents.md`。

### 桌面界面

- **对话模式（ChatView）**：
  - 输入框左边加附件按钮，图标带翻译过的提示；
  - 支持 ⌘V 粘贴截图，也支持把图片拖进来；
  - 待发区和手机一样，最多 9 张；
  - 发送调用新的 `api.sendMessage(task, text, images)`，后端命令只做参数转换。
- **保存图片**：新命令 `save_image(task, bytes, mime)` 把图片存进附件目录，返回编号。粘贴的大图同样压到长边 2048 像素。
- **显示**：注册一个只读的 `duolo-image://<任务号>/<id>` 协议，界面用它显示缩略图，不开放整个文件系统。
- **新建任务面板**：同样支持粘贴和拖进图片，存进附件目录后照现在的样子插入 `@路径`。
- **终端模式**不动：终端里的 Agent 本来就能粘贴图片。
- `view.rs` 和 `api.ts` 里的类型同步改。

## 多语言

所有新文案先加到 `locales/en.json`，再补齐另外 13 种语言：
- 按钮提示：添加图片、拍照、移除；
- 正在上传 n/m；
- 图片太大；
- 超过 9 张；
- 服务器存不下了；
- `error.imageUnavailable`；
- 向电脑要图失败。

## 测试

- **协议**：`mobile/contract/wire.json` 加带图片的 `send_message`。`crypto.json` 加图片密文样例，Rust、Swift、Kotlin
  都跑一遍。
- **服务器**：
  - 上传、取、删；
  - 别的用户、别的设备取不到；
  - 超过大小或额度时拒绝；
  - 过期后清掉。
- **`duolo-link`**：用假服务器测下载、解密、校验失败、重发时不重下。
- **`duolo-chat`**：三种协议各录一段带图片的收发。真程序的测试（`real_claude`、`real_codex`）加一张图。
- **引擎**：
  - 只有图片的消息能发；
  - Agent 忙时图片跟着文字一起排队；
  - 终端模式按插件声明生成引用；
  - 不在附件目录里的编号被拒绝。
- **手机**：压缩（尺寸、去位置信息）、发件箱先传图再发命令、断网后恢复、缓存清理。
- **手动**：在真机上用 5G 发 3 张截图，到电脑上的 Claude 和 Codex 对话模式各发一次，再试一个终端模式的任务。

## 分步做

1. **协议和加密**：`mobile/contract`、`duolo-core` 的类型和功能开关、三端的加密样例。
2. **服务器**：`blob` 表、三个接口、限制和清理、Nginx 配置、README。
3. **电脑内核**：附件目录、`Outgoing`、三种对话协议、终端模式的引用、`duolo-link` 收图。
4. **桌面界面**：ChatView 的附件按钮、粘贴、拖进和缩略图，新建任务面板的粘贴。
5. **手机**：iOS 和 Android 一起做选图、压缩、上传、显示和向电脑要图。
6. **文档**：更新 `docs/mobile.md`、`docs/agents.md`、`docs/architecture.md`。

第 1–4 步做完，桌面对话模式就能先用。手机要等服务器部署以后才能用。

## 没定的

- 9 张和 10 MB 这两个上限。
- 要不要支持 PDF 等其他文件。这次只做图片，协议的字段名留了余地，以后可以加 `files`。
- 手机向电脑要图（桌面粘贴的图在手机上显示）也可以放到第二期，先只显示占位。
