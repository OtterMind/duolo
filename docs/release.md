# 发布

签名打包由 `.github/workflows/release.yml` 做：

- **推 `v*` 标签**（例如 `git tag v0.2.0 && git push origin v0.2.0`）：五个平台都打。先建一个同名的草稿 Release，
  Mac 版的 dmg、Windows 版的安装包（`.exe`）和 `.msi`、Linux 版的 `.AppImage` 和 `.deb`、Android 版的 `.apk` 都放进去，
  最后汇总写一份自动更新清单 `latest.json`；看过没问题再在 GitHub 上发布。iPhone 版传到 TestFlight（ipa 装不到别人的 iPhone 上，不放进 Release）。
- **手动运行**（Actions → Release → Run workflow）：只打勾上的，安装包在这次运行的 Artifacts 里，不建 Release、不写更新清单；
  勾上 TestFlight 时 iPhone 版直接传到 App Store Connect。

## Mac 版

Developer ID Application 证书签名，再交给苹果公证，下载后能直接打开。签名后系统强制开启加固运行时，
`crates/duolo-app/Entitlements.plist` 里声明了麦克风（按住说话要用）。打的是通用二进制，一个 dmg 同时支持 Apple 芯片和 Intel。

### 自动更新

已装的 Duolo 用 Tauri 的更新插件（tauri-plugin-updater）更新：启动半分钟后和以后每 6 小时在后台查一次
`https://github.com/OtterMind/duolo/releases/latest/download/latest.json`（没查成的半小时后再试，设置的"关于"里能关掉），
查到新版本时侧边栏底部的齿轮旁边多一个小图标；用户点了才下载，用 `tauri.conf.json` 里 `plugins.updater.pubkey` 的公钥校验签名，
装好后结束所有 Agent 并重启。代码在 `crates/duolo-app/src/updater.rs`，检查的节奏在 `duolo_engine::UpdateSchedule`。

- 推标签时版本号取标签（`v1.2.3` → `1.2.3`，传给 `tauri build --config`），新旧按它比，所以**每次发版都要打新的标签**。
- 有 `TAURI_SIGNING_PRIVATE_KEY` 时打包会多出自动更新用的包和它的签名 `.sig`：Mac 是 `Duolo.app.tar.gz`（通用二进制，
  `darwin-aarch64` 和 `darwin-x86_64` 指向同一个包），Windows 是 NSIS 安装包本身（`windows-x86_64`），Linux 是 AppImage 本身（`linux-x86_64`）。
  三个桌面版都打完后，`manifest` 任务把它们汇总成一份 `latest.json` 放进草稿 Release；哪个系统没打成就不写它。
  **草稿发布之后** `releases/latest` 才指向它，已装的 Duolo 才会收到。
- `tauri.conf.json` 里 `bundle.createUpdaterArtifacts` 是 `false`：本地和 CI 的试打包没有私钥也能通过，只有发布时打开。
- 更新包的签名私钥一旦丢了，已经装好的版本就再也收不到自动更新（只能让用户手动下载装一次带新公钥的版本），私钥要备份好。
- 清单里没有的情况查不到更新包，设置的"关于"里退回到按 GitHub 最新版本提示、打开下载页：Linux 用 deb 装的
  （只有 AppImage 能自动更新）、Windows 用 msi 装的（自动更新换的是 NSIS 安装包）。
- 开发版（debug 构建）不检查也不安装，免得把开发中的程序换成发布版。

## Windows 版

NSIS 安装包（`Duolo_<版本>_x64-setup.exe`，自动更新用它）和 `.msi`。**没有代码签名证书**：第一次打开时 SmartScreen 会提示"未知发布者"，
点"更多信息 → 仍要运行"。以后买了代码签名证书再在打包时加上签名。

## Linux 版

`.AppImage`（各发行版都能跑，自动更新用它）和 `.deb`（Debian、Ubuntu）。在 Ubuntu 22.04 上打，glibc 版本低一些，较新的系统也能运行；
需要系统里有 WebKitGTK 4.1。

## iPhone 版

手动签名：发布证书加上两个 App Store 描述文件——主应用的（`IOS_APPSTORE_PROFILE`，带推送）和通知扩展的
（`IOS_APPSTORE_PUSH_PROFILE`），导出成上架用的 ipa（`app-store-connect`）。两个目标各用各的：发布流程把 UUID 传给
`DUOLO_APP_PROFILE` / `DUOLO_PUSH_PROFILE`，`mobile/ios/project.yml` 里各自的 `PROVISIONING_PROFILE_SPECIFIER` 读它们
（本地自动签名时为空）。App ID 加了能力（例如推送）后旧的描述文件会作废，要重新生成并更新这两个 Secrets。
不用 Xcode 的自动签名：API Key 是 App Manager 权限，用不了它的"云端签名"。勾上 TestFlight 时用 API Key 上传。
0.2.2 的商店构建 117 在本地打包。后续构建号是这次运行的编号加 101，每次都比上次大；版本号取标签（`v1.2.3` → `1.2.3`，`v1.2.3-rc1` 也是 `1.2.3`，App Store 只认纯数字），手动运行时用 `mobile/ios/project.yml` 里的。

传到 TestFlight 之前，App Store Connect 里要先建好 Bundle ID 为 `io.duolo.app` 的 App。

## Android 版

用上传密钥签名的 apk 和 aab（`mobile/android/app/build.gradle.kts` 从环境变量读密钥），在这次运行的 Artifacts 里；推标签时 apk 放进 Release，
下载后能直接装到手机上（要允许"安装未知来源应用"），aab 是给 Google Play 的。首次上架时，使用 PEPK 加密导入了 GitHub 版 APK 的签名密钥。两个渠道的应用签名证书相同，较高版本可覆盖更新。
Google Play 开了"Play 应用签名"：用户装到的包由 Google 重新签名，上传密钥丢了可以在 Play Console 里申请换一把。
versionCode 是这次运行的编号加 101，versionName 取标签。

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
| `FIREBASE_APP_ID`、`FIREBASE_API_KEY`、`FIREBASE_PROJECT_ID`、`FIREBASE_SENDER_ID` | Android 版推送通知用的 Firebase 配置（取自 `google-services.json`，会打进安装包，不算机密）；没设时照常打包，只是收不到推送 |
| `APPLE_API_KEY_P8`、`APPLE_API_KEY_ID`、`APPLE_API_ISSUER` | App Store Connect API Key（App Manager）：Mac 版公证、iPhone 版传 TestFlight |
| `TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 桌面版（Mac、Windows、Linux）自动更新包的签名私钥（`tauri signer generate` 生成的文件内容原样填）和它的密码；公钥在 `tauri.conf.json` 里。没有这两项时不打自动更新包 |

证书一年到期，到期前在开发者后台新建一张，换掉对应的两项（p12 和密码）；换了发布证书，App Store 描述文件也要重新生成。这些文件和密码的本地副本由负责发布的人保管，不进仓库。
