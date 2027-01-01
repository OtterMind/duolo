# 发布

签名打包由 `.github/workflows/release.yml` 做：

- **推 `v*` 标签**（例如 `git tag v0.2.0 && git push origin v0.2.0`）：五个平台都打。先建一个同名的草稿 Release，
  Mac 版的 dmg、Windows 版的安装包（`.exe`）和 `.msi`、Linux 版的 `.AppImage` 和 `.deb`、Android 版的 `.apk` 都放进去，
  最后汇总写一份自动更新清单 `latest.json`；看过没问题再在 GitHub 上发布。iPhone 版传到 TestFlight（ipa 装不到别人的 iPhone 上，不放进 Release）。
- **手动运行**（Actions → Release → Run workflow）：只打勾上的，安装包在这次运行的 Artifacts 里，不建 Release、不写更新清单；
  勾上 TestFlight 时 iPhone 版直接传到 App Store Connect。

## 提交 App Store 和 Google Play

草稿正式发布后，**Release published** 工作流自动把手机版送去商店审核，更新说明取标签那个提交里的
`mobile/store/whats-new/en-US.txt` 和 `zh-Hans.txt`（**每次发版前改好**；别的语言用同语种的或英文，Google Play 每种最多 500 字）：

- `app-store`（`scripts/ci/app-store.mjs`）：等 `release.yml` 传到 TestFlight 的这个版本处理完（最多 90 分钟），建同号的 App Store 版本
  （已有就用它），选上这个构建，写更新说明，审核信息（审核账号、备注、联系人）沿用上一版，提交审核；已经提交过的不动。
  用 `APPLE_API_*` 三个 Secrets（App Manager 权限的 API Key）。
- `google-play`（`scripts/ci/google-play.mjs`）：从这个标签的 Release 运行里取 aab（`duolo-android`），上传，放到正式版轨道（审核通过后全量），
  写更新说明，提交审核。用 `GOOGLE_PLAY_SERVICE_ACCOUNT`（服务账号的 JSON 密钥），没有时跳过。

失败了在 Actions 里重跑那个任务，或者用 `workflow_dispatch` 填标签重跑整个工作流：两个脚本都能从中断的地方接着做。
本地也能跑：设好同样的环境变量，`node scripts/ci/app-store.mjs 0.2.45`、`node scripts/ci/google-play.mjs Duolo-0.2.45.aab 0.2.45`。

## Docker 镜像

草稿正式发布后，**Release published** 的 `docker` 任务发布 `ghcr.io/ottermind/duolo`（x86_64 和 ARM64），给在浏览器里用 Duolo 的人
（[guide.md](guide.md) 的"Duolo in a browser"）。它不重新编译，用 Release 里的 `duolo-<版本>-linux-<x86_64|aarch64>.tar.gz` 和
`duolo-web-<版本>.tar.gz`，核对 `.sha256` 后按 `docker/Dockerfile` 拼成镜像：

- **标签**：每个版本一个（`v1.2.3` → `1.2.3`）；最新的正式版另外更新 `latest`。预览版只有自己的版本号。
- **先试再推**：推送前先把 x86_64 的镜像跑起来，网页打得开、能发登录链接才推送；ARM64 的只构建，不试跑。
- **不用另设密钥**：用工作流自带的 `GITHUB_TOKEN`。
- **第一次发布后要手动做一次**：在 GitHub 组织的 Packages → `duolo` → Package settings 里把可见性改成 Public，否则别人拉不下来。
- **失败了**：在 Actions 里重跑 `docker` 这个任务。不影响其他渠道。

用户运行 `docker compose pull && docker compose up -d` 更新。

## 修好了哪些 issue

正式版发布后，**Release published** 的 `fixed-issues` 任务（`scripts/ci/fixed-issues.mjs`）找出上一个正式版以来合并的 PR
关闭的 issue（以及提交说明里写了 `Fixes #12` 的），在这些 issue 下回复"Fixed in vX"，并在发布说明末尾加 "Fixed" 一节。
GitHub 会通知关注这些 issue 的人，包括在 Duolo 里提反馈的人（docs/feedback.md）。要让 issue 算进去，修复的 PR 说明里写 `Fixes #12`。

## 安装脚本依赖的文件

部署站点上的一行安装（`server/site/install.sh`、`install.ps1`，见 [install-channels.md](install-channels.md)）从 Release 里下载
`latest.json`（取版本号）、`Duolo.app.tar.gz`、`Duolo_<版本>_amd64.AppImage` 和 `Duolo_<版本>_x64-setup.exe`，用旁边的 `<文件>.sha256` 校验
（Mac、Linux 任务上传时生成，Windows 的在签名复核后由 **Verify signed Windows release** 生成）。改这些文件名要同时改安装脚本。
Linux 的 ARM 版是 `Duolo_<版本>_aarch64.AppImage`。草稿正式发布后，**Release published** 工作流把安装脚本挂到 Release 上、在发布说明里写好安装命令，
并通知 Homebrew 和 winget（见 install-channels.md）。
发布说明中的安装地址默认读取 `config/public-url.txt`，可通过 GitHub 仓库变量 `DUOLO_PUBLIC_URL` 覆盖。

## Mac 版

Developer ID Application 证书签名，再交给苹果公证，下载后能直接打开。签名后系统强制开启加固运行时，
`crates/duolo-app/Entitlements.plist` 里声明了麦克风（按住说话要用）。打的是通用二进制，一个 dmg 同时支持 Apple 芯片和 Intel。

### 自动更新

已装的 Duolo 用 Tauri 的更新插件（tauri-plugin-updater）更新：启动半分钟后和以后每 6 小时在后台查一次
国内镜像 `https://dl.ottermind.cn/updater/latest.json`，镜像取不到时查
`https://github.com/OtterMind/duolo/releases/latest/download/latest.json`（没查成、没下载成的半小时后再试，设置的"关于"里能关掉），
查到新版本就在后台下载，用 `tauri.conf.json` 里 `plugins.updater.pubkey` 的公钥校验签名，存到 `~/.duolo/updates/`；
存好了才在侧边栏底部的齿轮旁边多一个小图标，打开窗口时问要不要重启。运行中绝不自动重启（Agent 可能在干活）：
用户点了才结束所有 Agent、安装、重启并接回；否则下次启动时（开着自动更新）先装上存好的版本再启动，完全退出时也顺便装上。
代码在 `crates/duolo-app/src/updater.rs`，检查的节奏在 `duolo_engine::UpdateSchedule`。

- 推标签时版本号取标签（`v1.2.3` → `1.2.3`，传给 `tauri build --config`），新旧按它比，所以**每次发版都要打新的标签**。
- 有 `TAURI_SIGNING_PRIVATE_KEY` 时打包会多出自动更新用的包和它的签名 `.sig`：Mac 是 `Duolo.app.tar.gz`（通用二进制，
  `darwin-aarch64` 和 `darwin-x86_64` 指向同一个包），Windows 是 NSIS 安装包本身（`windows-x86_64`），Linux 是 AppImage 本身（`linux-x86_64`）。
  标签构建先汇总 Mac 和 Linux 条目。Windows 签名通过后，收尾任务补入 Windows 条目并上传完整的 `latest.json`。
  Mac 或 Linux 的任务失败后重跑时，收尾可能已经跑过：重跑的汇总看到草稿里已有清单，会把新条目合并进去再上传。
  **草稿发布之后** `releases/latest` 才指向它，已装的 Duolo 才会收到。
- `tauri.conf.json` 里 `bundle.createUpdaterArtifacts` 是 `false`：本地和 CI 的试打包没有私钥也能通过，只有发布时打开。
- 更新包的签名私钥一旦丢了，已经装好的版本就再也收不到自动更新（只能让用户手动下载装一次带新公钥的版本），私钥要备份好。
- 清单里没有的情况查不到更新包，设置的"关于"里退回到按 GitHub 最新版本提示、打开下载页：Linux 用 deb 装的
  （只有 AppImage 能自动更新）、Windows 用 msi 装的（自动更新换的是 NSIS 安装包）。
- 开发版（debug 构建）不检查也不安装，免得把开发中的程序换成发布版。

### 自动更新的国内镜像

草稿正式发布后，**Mirror updater to OSS** 工作流（`.github/workflows/mirror-oss.yml`）把 `latest.json` 和它指向的安装包传到阿里云 OSS
（桶 `duolo` 的 `updater/`，CDN 域名 `dl.ottermind.cn`），只改清单里的下载地址，包和签名不变：

- 只同步 GitHub 当前的 latest 正式版；预览版和旧版本跳过，不报错。
- 先传安装包，确认公网能下载，再传清单。失败不影响 GitHub 上的发布；镜像会停在上一个版本，已装的 Duolo 也就暂时查不到新版本，
  所以要重跑：Actions → Mirror updater to OSS → Run workflow，填标签。发布后又改过 `latest.json`（例如晚补 Windows 条目）、撤回了版本时也要重跑。
- 用 `OSS_KEY_ID`、`OSS_KEY_SECRET` 两个 Secrets：一个 RAM 用户的 AccessKey，能写 `updater/*`、设置文件的读写权限（`oss:PutObjectAcl`）、
  刷新 CDN（`cdn:RefreshObjectCaches`）。
- 桶是私有的，只有传上去的文件设成公共读，所以这个桶的"阻止公共访问"要关着。

## Windows 版

推送主分支上某个提交的版本标签（如 `v1.2.3`）后，Windows 构建会生成 `duolo-windows-to-sign`。签名 Mac 登录、联网且 USB Key 可用时，每分钟查一次草稿 Release。
后台服务按源构建和产物 ID 下载，校验 GitHub 的 SHA-256，用公司硬件 Key 签署 NSIS 安装包和 MSI，添加 RFC 3161 时间戳并验签，然后上传到对应草稿。

发布者在 Actions 中等 **Release** 和 **Verify signed Windows release** 成功，再点 **Publish release**。
后者在 Windows 上验证发布者证书、时间戳和两个安装包的完整性，给最终 EXE 生成 Tauri 更新签名，最后上传 `latest.json`。
GitHub 网页允许有权限的维护者提前点击发布，草稿发布前请核对这两项状态。普通分支的手动 Windows 构建仍提供未签名测试产物。
当前签名范围是 EXE 和 MSI 安装包。安装包中的应用主程序如需单独签名，应在 Windows 打包前接入签名步骤。

### 签名机与其他产品

- 服务安装在 `~/Library/Application Support/Duolo Windows Signer/`。当前用户的 LaunchAgent 是 `io.duolo.windows-signing`。
  查看状态用 `launchctl print gui/$(id -u)/io.duolo.windows-signing`，日志在安装目录的 `listener.log`。两次轮询之间显示未运行是正常的。
- 在新的 Mac 上先配置能访问对应仓库的 `gh`（Actions 读写、Contents 读写），以及 Python 3.9+、Java、Jsign、硬件驱动、openssl、curl 和 osslsigncode。
  在安装目录创建私有的可执行文件 `hardware/sign`：它接收一个绝对文件路径，通过本机硬件签 SHA-256 并原地写回。后台服务负责另加时间戳。
  如果系统的 CA 包缺少颁发机构，可在 `hardware/ca-bundle.pem` 放入受信任的 CA 包及已验证的交叉证书。密钥、PIN、驱动配置都留在签名机上。
  运行 `python3 deploy/windows-signing/install.py` 安装或更新服务。签名机只执行本地安装的代码。
- **接入其他产品**：在安装目录的 `products/` 增加独立 JSON，参考仓库中的 `deploy/windows-signing/duolo.json`。指定仓库、受信任发布分支、构建工作流文件名、待签产物名、证书指纹和 ZIP 内允许的文件路径。
  文件路径支持 `{version}`（如 `1.2.3`）和 `{tag}`（如 `v1.2.3`）。该产品的标签构建需先建同名草稿，通过一个 Actions artifact 提供配置中列出的 EXE/MSI。
  可选的 `ready_artifact` 用于等待同一构建生成其它发布所需文件。
  `finalizer` 指定产品自己的 `workflow_dispatch` 工作流。监听服务以发布标签为 ref，传入 `run_id`、`artifact_id`、`digests`（安装包文件名到 `sha256:…` 的 JSON 映射）。该工作流负责独立验签和产品自己的更新清单。
  新配置在下一轮生效。不同项目共用硬件 Key，各自记录已上传文件和回传进度。
- 离线时任务保留在 GitHub，恢复后继续（依赖原始 Actions artifact 仍在保留期内）。签名或网络出错时，本机通知并在 15 分钟后重试。若驱动明确报告 PIN 错误，先检查硬件并处理 PIN，再移除安装目录的 `pin-blocked` 恢复。
  云端复核失败时，在对应的 **Verify signed Windows release** 中重跑失败任务。证书轮换时同步更新产品配置和云端工作流中的指纹。

## Linux 版

`.AppImage`（各发行版都能跑，自动更新用它）和 `.deb`（Debian、Ubuntu）。在 Ubuntu 22.04 上打，glibc 版本低一些，较新的系统也能运行；
需要系统里有 WebKitGTK 4.1。

## iPhone 版

手动签名：发布证书加上两个 App Store 描述文件——主应用的（`IOS_APPSTORE_PROFILE`，带推送和 Apple 登录）和通知扩展的
（`IOS_APPSTORE_PUSH_PROFILE`），导出成上架用的 ipa（`app-store-connect`）。两个目标各用各的：发布流程把 UUID 传给
`DUOLO_APP_PROFILE` / `DUOLO_PUSH_PROFILE`，`mobile/ios/project.yml` 里各自的 `PROVISIONING_PROFILE_SPECIFIER` 读它们
（本地自动签名时为空）。App ID 加了能力（例如推送）后旧的描述文件会作废，要重新生成并更新这两个 Secrets。
不用 Xcode 的自动签名：API Key 是 App Manager 权限，用不了它的"云端签名"。勾上 TestFlight 时用 API Key 上传。
0.2.2 的商店构建 117 在本地打包。后续构建号是这次运行的编号加 101，每次都比上次大；版本号取标签（`v1.2.3` → `1.2.3`，`v1.2.3-rc1` 也是 `1.2.3`，App Store 只认纯数字），手动运行时用 `mobile/ios/project.yml` 里的。

传到 TestFlight 之前，App Store Connect 里要先建好 Bundle ID 为 `io.duolo.app` 的 App。
App 支持 iPad，商店页面除了 iPhone 截图还要有 13 寸 iPad 的截图，缺了不能提交审核；发布过支持 iPad 的版本以后，苹果不允许再去掉。

商店图片是用 HTML 画的，不是真机截图：`node mobile/store/screenshots/render.mjs`（要装 Chrome），中英文各一套：6.9 寸和 6.3 寸 iPhone 各 9 张（同一批图，大小不同）、13 寸 iPad 10 张、iPhone Duo 外屏和内屏各 9 张，
放在 `mobile/store/screenshots/out/`（不进仓库），画完打开里面的 `preview.html` 可以一次看完。每张讲一个能力，不画设备外框。
画面在 `posters.mjs`，标题和示例内容在 `copy.mjs`，用到的应用界面在 `ui.mjs`（用应用自己的字体、图标和 `locales/` 的文案），
应用的界面改了要跟着改：苹果要求图片和应用实际的样子一致。画好后用
`node scripts/ci/app-store-screenshots.mjs --apply` 换到还没提交审核的那个版本上（不加 `--apply` 只查看，密钥和 `app-store.mjs` 的一样）。
密钥只在 GitHub 上时，用 Actions → **App Store pictures** → Run workflow 做同样的事：它重新画图再上传，不勾 apply 只查看。
iPhone Duo 的图苹果的接口还不收（4.6.1 版没有这个类型），要在 App Store Connect 网页上手动传。
外屏和内屏的图在网页上是同一组，每种语言最多 10 张：传 `duo-inner` 的 9 张，再加 `duo-outer` 的 `04-tasks.png`（内屏没有这张）。
苹果从 2027 年 4 月起要求有这两种图。
要换图就在发布 Release 之前换：发布后 `app-store.mjs` 会直接送审，送审后不能再改图。上一个版本过审后才能在 App Store Connect 里加下一个版本。

## Android 版

用上传密钥签名的 apk 和 aab（`mobile/android/app/build.gradle.kts` 从环境变量读密钥），在这次运行的 Artifacts 里；推标签时 apk 放进 Release，
下载后能直接装到手机上（要允许"安装未知来源应用"），aab 是给 Google Play 的。首次上架时，使用 PEPK 加密导入了 GitHub 版 APK 的签名密钥。两个渠道的应用签名证书相同，较高版本可覆盖更新。
Google Play 开了"Play 应用签名"：用户装到的包由 Google 重新签名，上传密钥丢了可以在 Play Console 里申请换一把。
versionCode 是这次运行的编号加 101，versionName 取标签。

## 发版前的性能检查

- 在存过基线的那台机器上运行 `scripts/perf-baseline.sh`：250 毫秒快照循环（30 个项目 × 20 个任务）、快照大小、
  通过协议调用远程主机的耗时，比 `scripts/perf/baseline-<系统>-<架构>.json` 慢四分之一以上就报错。
  确认是有意的变化（比如快照里加了字段）后，用 `--update` 存成新的基线并提交。
- 桌面应用要跑起来才能测的，手动和上一个版本比：
  - 冷启动：从双击到窗口出现；
  - 空闲 30 秒后的 CPU、GPU 和内存，几个 Agent 在跑、窗口在前台（macOS 上用 `scripts/measure-resources.py Duolo`，同样的条件
    也能量别的应用；Windows 用任务管理器）。CPU 要算上主进程起的 git 这类短命子进程，活动监视器和任务管理器里看不到它们，
    脚本算上了（见 [performance.md](performance.md)）；
  - 在任务终端里 `cat` 一个大文件，看输出是否跟得上。

## 仓库里的密钥（Settings → Secrets and variables → Actions）

| 名字 | 是什么 |
|---|---|
| `APPLE_TEAM_ID` | 苹果开发者团队编号 |
| `MACOS_CERTIFICATE`、`MACOS_CERTIFICATE_PASSWORD`、`MACOS_SIGNING_IDENTITY` | Developer ID Application 证书（p12，base64）、密码、证书名 |
| `IOS_CERTIFICATE`、`IOS_CERTIFICATE_PASSWORD` | Apple Development 证书（p12，base64）和密码，装测试手机用；发布流程不用 |
| `IOS_DISTRIBUTION_CERTIFICATE`、`IOS_DISTRIBUTION_CERTIFICATE_PASSWORD` | Apple Distribution 证书（p12，base64）和密码 |
| `IOS_APPSTORE_PROFILE` | 主应用 `io.duolo.app` 的 App Store 描述文件（base64，带推送和 Apple 登录），和发布证书配对 |
| `IOS_APPSTORE_PUSH_PROFILE` | 通知扩展 `io.duolo.app.push` 的 App Store 描述文件（base64），和发布证书配对 |
| `IOS_PROVISIONING_PROFILE` | 开发描述文件（base64），装测试手机用；发布流程不用 |
| `ANDROID_UPLOAD_KEYSTORE`、`ANDROID_UPLOAD_KEYSTORE_PASSWORD`、`ANDROID_UPLOAD_KEY_ALIAS` | Google Play 上传密钥（PKCS12，base64）、密码（密钥库和密钥同一个）、别名 |
| `FIREBASE_APP_ID`、`FIREBASE_API_KEY`、`FIREBASE_PROJECT_ID`、`FIREBASE_SENDER_ID` | Android 版推送通知用的 Firebase 配置（取自 `google-services.json`，会打进安装包，不算机密）；没设时照常打包，只是收不到推送 |
| `APPLE_API_KEY_P8`、`APPLE_API_KEY_ID`、`APPLE_API_ISSUER` | App Store Connect API Key（App Manager）：Mac 版公证、iPhone 版传 TestFlight |
| `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 桌面版（Mac、Windows、Linux）自动更新包的签名私钥（`tauri signer generate` 生成的文件内容原样填）和它的密码；公钥在 `tauri.conf.json` 里。没有这两项时不打自动更新包 |

证书一年到期，到期前在开发者后台新建一张，换掉对应的两项（p12 和密码）；换了发布证书，App Store 描述文件也要重新生成。这些文件和密码的本地副本由负责发布的人保管，不进仓库。
