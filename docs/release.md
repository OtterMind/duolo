# 发布

签名打包由 `.github/workflows/release.yml` 做：

- **推 `v*` 标签**（例如 `git tag v0.2.0 && git push origin v0.2.0`）：打 Mac 版、iPhone 版和 Android 版。Mac 版的 dmg（和自动更新用的包、清单）放进同名的草稿 Release，
  看过没问题再在 GitHub 上发布；iPhone 版的 ipa 在这次运行的 Artifacts 里。
- **手动运行**（Actions → Release → Run workflow）：可以只打其中一个；勾上 TestFlight 时 iPhone 版直接传到 App Store Connect。

## Mac 版

Developer ID Application 证书签名，再交给苹果公证，下载后能直接打开。签名后系统强制开启加固运行时，
`crates/duolo-app/Entitlements.plist` 里声明了麦克风（按住说话要用）。打的是通用二进制，一个 dmg 同时支持 Apple 芯片和 Intel。

### 自动更新

已装的 Duolo 用 Tauri 的更新插件（tauri-plugin-updater）更新：启动半分钟后和以后每 6 小时在后台查一次
`https://github.com/OtterMind/duolo/releases/latest/download/latest.json`（没查成的半小时后再试，设置的"关于"里能关掉），
查到新版本时侧边栏底部的齿轮旁边多一个小图标；用户点了才下载，用 `tauri.conf.json` 里 `plugins.updater.pubkey` 的公钥校验签名，
装好后结束所有 Agent 并重启。代码在 `crates/duolo-app/src/updater.rs`，检查的节奏在 `duolo_engine::UpdateSchedule`。

- 推标签时版本号取标签（`v1.2.3` → `1.2.3`，传给 `tauri build --config`），新旧按它比，所以**每次发版都要打新的标签**。
- 有 `TAURI_SIGNING_PRIVATE_KEY` 时打包会多出 `Duolo.app.tar.gz` 和它的签名 `.sig`，工作流再写一份 `latest.json`
  （通用二进制，`darwin-aarch64` 和 `darwin-x86_64` 指向同一个包），三个文件和 dmg 一起放进草稿 Release。
  **草稿发布之后** `releases/latest` 才指向它，已装的 Duolo 才会收到。
- `tauri.conf.json` 里 `bundle.createUpdaterArtifacts` 是 `false`：本地和 CI 的试打包没有私钥也能通过，只有发布时打开。
- 更新包的签名私钥一旦丢了，已经装好的版本就再也收不到自动更新（只能让用户手动下载装一次带新公钥的版本），私钥要备份好。
- 清单里没有的系统（目前 Windows、Linux 还没有发布流程）查不到更新包，设置的"关于"里退回到按 GitHub 最新版本提示、打开下载页。
  以后加 Windows 版时用 NSIS 安装包（`nsis/*.exe` 和 `.sig`），在 `latest.json` 里加 `windows-x86_64`；Linux 只有 AppImage 能自动更新。
- 开发版（debug 构建）不检查也不安装，免得把开发中的程序换成发布版。

## iPhone 版

手动签名：发布证书加上两个 App Store 描述文件——主应用的（`IOS_APPSTORE_PROFILE`，带推送）和通知扩展的
（`IOS_APPSTORE_PUSH_PROFILE`），导出成上架用的 ipa（`app-store-connect`）。两个目标各用各的：发布流程把 UUID 传给
`DUOLO_APP_PROFILE` / `DUOLO_PUSH_PROFILE`，`mobile/ios/project.yml` 里各自的 `PROVISIONING_PROFILE_SPECIFIER` 读它们
（本地自动签名时为空）。App ID 加了能力（例如推送）后旧的描述文件会作废，要重新生成并更新这两个 Secrets。
不用 Xcode 的自动签名：API Key 是 App Manager 权限，用不了它的"云端签名"。勾上 TestFlight 时用 API Key 上传。
构建号是这次运行的编号加 100，每次都比上次大；版本号取标签（`v1.2.3` → `1.2.3`，`v1.2.3-rc1` 也是 `1.2.3`，App Store 只认纯数字），手动运行时用 `mobile/ios/project.yml` 里的。

传到 TestFlight 之前，App Store Connect 里要先建好 Bundle ID 为 `io.duolo.app` 的 App。

## Android 版

用上传密钥签名的 aab（`mobile/android/app/build.gradle.kts` 从环境变量读密钥），在这次运行的 Artifacts 里。
Google Play 开了"Play 应用签名"：用户装到的包由 Google 重新签名，上传密钥丢了可以在 Play Console 里申请换一把。
versionCode 是这次运行的编号加 100，versionName 取标签。

## 仓库里的密钥（Settings → Secrets and variables → Actions）

| 名字 | 是什么 |
|---|---|
| `APPLE_TEAM_ID` | 苹果开发者团队编号 |
| `MACOS_CERTIFICATE`、`MACOS_CERTIFICATE_PASSWORD`、`MACOS_SIGNING_IDENTITY` | Developer ID Application 证书（p12，base64）、密码、证书名 |
| `IOS_CERTIFICATE`、`IOS_CERTIFICATE_PASSWORD` | Apple Development 证书（p12，base64）和密码，装测试手机用；发布流程不用 |
| `IOS_DISTRIBUTION_CERTIFICATE`、`IOS_DISTRIBUTION_CERTIFICATE_PASSWORD` | Apple Distribution 证书（p12，base64）和密码 |
| `IOS_APPSTORE_PROFILE` | 主应用 `io.duolo.app` 的 App Store 描述文件（base64，带推送），和发布证书配对 |
| `IOS_APPSTORE_PUSH_PROFILE` | 通知扩展 `io.duolo.app.push` 的 App Store 描述文件（base64），和发布证书配对 |
| `IOS_PROVISIONING_PROFILE` | 开发描述文件（base64），装测试手机用；发布流程不用 |
| `ANDROID_UPLOAD_KEYSTORE`、`ANDROID_UPLOAD_KEYSTORE_PASSWORD`、`ANDROID_UPLOAD_KEY_ALIAS` | Google Play 上传密钥（PKCS12，base64）、密码（密钥库和密钥同一个）、别名 |
| `APPLE_API_KEY_P8`、`APPLE_API_KEY_ID`、`APPLE_API_ISSUER` | App Store Connect API Key（App Manager）：Mac 版公证、iPhone 版传 TestFlight |
| `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Mac 版自动更新包的签名私钥（`tauri signer generate` 生成的文件内容原样填）和它的密码；公钥在 `tauri.conf.json` 里。没有这两项时不打自动更新包 |

证书一年到期，到期前在开发者后台新建一张，换掉对应的两项（p12 和密码）；换了发布证书，App Store 描述文件也要重新生成。这些文件和密码的本地副本由负责发布的人保管，不进仓库。
