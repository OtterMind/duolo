<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>電腦上所有的程式設計 Agent，在同一個地方指揮。</b><br>支援所有命令列 Agent 和所有 ACP Agent：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot……並排工作，用的是你已經在付費的訂閱。<br>一個寫，一個審；Duolo Bot 推著每個任務往前走。<br>原生 Rust，不是 Electron：體積不到同類 Electron 工具的七分之一，記憶體約三分之一，CPU 約一半。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="授權條款：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=zh-TW">官網</a> · <a href="#安裝">安裝</a> · <a href="#為什麼選-duolo">為什麼選 Duolo</a> · <a href="#與-orca-和-t3-code-比較">與 Orca 和 T3 Code 比較</a> · <a href="docs/guide.zh-CN.md">使用指南（簡體中文）</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>繁體中文</b> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo：側邊欄是各個任務和狀態，主區域是 Claude Code，下面是 Codex 對變更的審閱"></p>

Duolo 是一個平行執行程式設計 Agent 的桌面應用程式。每個任務有自己的 git 分支和 worktree，裡面跑的是 Agent 原生的 CLI。寫完由另一個模型審閱，這些事也可以全交給一個 Bot 去安排。一切都在你自己的電腦上、用你自己的帳號執行。支援 macOS、Windows、Linux，還有 [iPhone](https://apps.apple.com/tw/app/duolo/id6839929556) 和 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 應用程式。

## 為什麼選 Duolo

### 所有 Agent，都在同一個地方

- **所有命令列 Agent、所有 ACP Agent，跑的都是它本身。** 內建 43 種：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp 等等。其他命令列 Agent 在「設定 → Agent」裡填上指令就能加入，或者寫[一個檔案](docs/agents.md)。支援 [Agent Client Protocol](https://agentclientprotocol.com) 的 Agent 也在那裡加入：填它的指令，或者在 ACP Registry 裡點一下。每個都照它自己的樣子執行，可以用它自己的終端機，也可以切到同一個工作階段的聊天檢視。
- **所有任務並排跑。** 每個任務有自己的分支和 worktree，Agent 之間互不干擾，也不碰你自己那份程式碼。最多同時看六個。
- **一行就知道誰在等你。** 狀態由 Agent 自己回報，Duolo 不必去辨認螢幕上的字。每個任務一行，寫著執行中、在等你、完成了還是出錯了，`⌥↓` 跳到下一個要你處理的。Agent 啟動時也不會卡在「信任這個資料夾嗎」「要更新嗎」的提示上。
- **一個任務裡換著用。** Claude 寫，Codex 審，做到一半交給 Gemini 接手；也可以把任務分岔出去，讓兩個 Agent 同時試。換回來時，每個 Agent 都接著自己原來的對話。
- **在哪裡都能指揮。** 電腦前、手機上、動動嘴，或者用 `duolo` 命令列、透過 SSH 用終端機介面，操作的都是同一批任務。

### 一個寫，一個審

不用你自己一行行看 diff。任何 Agent 都能審閱另一個的變更，在一份包含未提交變更的暫時副本裡進行。發現的問題逐條編號，從 P0（合併後會出錯）到 P2，一鍵交回給寫程式的 Agent。寫的一方逐條回應：改了，或者不改和理由。它說不改的，由你決定。下一輪核對修好沒有、看上次以來的變更，已經定案的不再重提。滿意了，就在同一個視窗裡合併或者開 PR。

### 一個 Bot 管所有任務

Duolo Bot 釘選在側邊欄最上面，是你開始工作的地方。告訴它要做什麼，可以跨所有專案。它把工作拆成任務（前後有依賴的放在同一個任務裡），挑好 Agent 派出去，用一句話告訴你誰接了什麼。之後它會跟進：替自己設提醒，任務停下來時去看一眼，只有需要你拍板時才來找你。大方案等你核准；合併、推送、開 PR、安裝外掛永遠先問你，這條規矩寫在程式碼裡，不靠 Bot 自覺。它把你的工作習慣記在一份你能修改的 `memory.md` 裡，手機上打開第一個畫面就是它。

### 輕到可以一直開著

Duolo 是 Rust 寫的核心加上 Tauri 外殼，用系統內建的 WebView；手機端是原生的 Swift 和 Kotlin。所以它的體積只是 Electron、React Native 做的同類工具的零頭：安裝檔 Mac 上 33 MB、Windows 上 12 MB，iPhone 版 10.5 MB、Android 版 4.5 MB。開著 10 個 Claude Code 任務時，記憶體 160–370 MB，是同樣任務下 Orca 的三分之一到六分之一，CPU 約為它的一半。閒置的任務幾乎不花資源：視窗收起來後，動畫、定時更新和畫面更新都會停下；任務的變更只在可能有變化時才重新統計。CPU 和 GPU 留給 Agent。背景的檢查（例如找出建置產物佔用磁碟的任務目錄）用的是固定程式碼，不花 token。

### 還有

- **聽得懂程式碼的語音輸入。** 按 `⌥Space` 說話。辨識時認得任務裡的檔名和程式碼裡的名稱，拆開說的名稱會拼回去（"use state" → `useState`）。手機上也一樣。
- **額度用完不停工。** 可以登入多個 Claude 或 ChatGPT 帳號，一個用完，任務換到下一個，接著原來的對話做。
- **什麼都不會遺失。** 關閉任務前先把未提交的變更提交到它的分支；合併時只要可能遺失東西，就不碰你自己那份程式碼。
- **手機端端對端加密。** 看任務進度、回答 Agent、建立新任務，還能打開電腦上開發伺服器的網頁。Duolo 伺服器只轉送它看不懂的訊息。
- **排程任務。** 按時間表做事，也可以直接跟 Agent 說「每個工作日 9 點……」。
- **14 種語言**：應用程式、命令列、終端機介面和手機端都支援。

全部功能、快捷鍵和設定見[使用指南](docs/guide.zh-CN.md)（簡體中文）。

## 與 Orca 和 T3 Code 比較

[Orca](https://github.com/stablyai/orca) 和 [T3 Code](https://github.com/pingdotgg/t3code) 都是不錯的開源工具，換過來成本很低。三者都跑 Agent 原生的 CLI、用你自己的訂閱、在 git worktree 裡工作，也都有手機端。Duolo 能直接用你在 Orca 裡登入好的帳號，試用期間兩個都裝著也沒關係。Duolo 強在三點：體積只有它們的零頭，記憶體約三分之一、CPU 約一半，Agent 之外的工作也替你做得更多。

### 體積只有零頭

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| 安裝檔，macOS | **33 MB** | 262 MB（8 倍） | 249 MB（7.5 倍） |
| 安裝檔，Windows | **12 MB** | 208 MB（17 倍） | 415 MB（34 倍） |
| 安裝後在 Mac 上佔用 | **75 MB** | 650 MB（9 倍） | 636 MB（8.5 倍） |
| iPhone 版 | **10.5 MB** | 37.6 MB（3.6 倍） | 126.7 MB（12 倍） |
| Android 版 | **4.5 MB** | 127 MB（28 倍） | 148 MB（33 倍） |
| 電腦端技術 | Rust 加系統 WebView | Electron | Electron |
| 手機端技術 | 原生 Swift 和 Kotlin | React Native | React Native |

差這麼多的原因：Electron 應用程式要自帶一份 Chromium 和 Node.js，視窗跑在它們裡面；Duolo 的核心是 Rust，視窗用系統已經有的 WebView（macOS 和 Linux 上是 WebKit，Windows 上是 WebView2）。手機上，React Native 應用程式要帶上 JavaScript 引擎、React Native 執行環境和一堆原生模組，Android 上原生部分還要按四種 CPU 各放一份；Duolo 的手機端就是普通的 Swift 和 Kotlin。

### 跑起來更省記憶體和 CPU

和 Orca 在同一台 Mac 上、開同樣的 Claude Code 任務比較（T3 Code 沒有測）：

| | Duolo | Orca |
|---|---|---|
| 記憶體，10–16 個任務 | **160–370 MB** | 940–1,060 MB（3–6 倍） |
| CPU，任務都閒置，平均 | **1.3%** | 2.6%（2 倍） |
| CPU，三個 Agent 在工作 | **3.5%** | 9.9%（2.8 倍） |
| GPU，任務都閒置 | **0%** | 0–1% |
| 從開啟到看見任務列表 | **1.0 秒** | 1.6 秒 |

沒有變化時 Duolo 幾乎不做事：Agent 有輸出、任務狀態變了才更新視窗，不按固定節拍重新整理；任務的變更也只在可能有變化時才重新統計。

### 基本功能一樣，還多出不少

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **基本功能** | | | |
| 跑 Agent 原生的 CLI，用你自己的訂閱 | ✓ | ✓ | ✓ |
| 每個任務一個 git worktree，平行工作 | ✓ | ✓ | ✓ |
| 支援很多 Agent，也能加自己的 | ✓ 任何 CLI Agent 和任何 ACP Agent（內建 43 種） | ✓ 任何 CLI Agent | ✓ 任何 ACP Agent |
| 看 diff、合併、開 PR | ✓ | ✓ | ✓ |
| 手機端 | ✓ 原生 | ✓ | ✓ |
| **Duolo 做得更多的** | | | |
| 另一個模型審閱變更，意見一鍵交回 | ✓ 按輪次，直到收斂 | 你自己看 diff、逐行留言 | 你自己看 diff |
| 一個 Bot 管所有專案的任務 | ✓ 會跟進，對外的事先問你 | 一個總控 Agent 把一件事分給幾個執行者 | – |
| 語音輸入認得任務裡的程式碼名稱 | ✓ 自動 | 聽寫，詞彙表要自己維護 | – |
| 做到一半交給另一個 Agent，帶著對話 | ✓ 在同一個資料夾裡接力，或者分岔出去並排做 | – | ✓ 對話中途換模型 |
| 額度用完自動換下一個帳號，接著原來的對話 | ✓ | 看用量、切換帳號 | – |
| 同一個工作階段可以用終端機看，也可以用聊天看 | ✓ | ✓ | – |
| 排程任務 | ✓ | ✓ | – |
| 終端機介面和命令列 | ✓ | 命令列 | – |
| **它們做得更多的** | | | |
| 在遠端機器上跑 Agent | – | SSH 主機、遠端伺服器、雲端虛擬機 | 區域網路、Tailscale、T3 Connect |
| Slack、GitHub、Linear 裡的機器人 | – | ✓ | – |
| 網頁版 | – | – | ✓ |

安裝檔大小對應 Duolo 0.2.30（Apple 晶片和 Intel 共用一個 Mac 安裝檔）、Orca 1.4.309 和 T3 Code 0.1.16（Apple 晶片的 Mac 安裝檔）。安裝後的佔用是 Apple 晶片 Mac 上的 Duolo 0.2.32、Orca 1.4.301 和 T3 Code 0.1.16。記憶體、CPU、GPU 和啟動時間是在 Apple 晶片的 Mac 上用 [scripts/measure-resources.py](scripts/measure-resources.py) 量的：Duolo 0.2.34 對 Orca 1.4.301，各用一個空的資料目錄重新啟動，各開 10 個任務，每個任務裡的 Claude Code 回過一則訊息。每個數字是 60 秒內應用程式自己的行程加上它啟動的 git 指令，不算 Agent，視窗分別在最前面、被擋住和收起時量測。Duolo 沒開任務時記憶體 160 MB，開著一個任務的終端機時 320–370 MB（16 個任務）；Orca 不管視窗裡顯示什麼都在 940–1,060 MB。閒置時的 CPU 是 Duolo 十分鐘、Orca 五分鐘的平均：Duolo 大多數分鐘 0.3–0.5%，重新統計變更的那一分鐘約 4%；Orca 大多數分鐘 1.3–2.2%，最高 6.7%。「工作」是三個 Agent 各跑一個每秒輸出一行的指令，視窗都收起。啟動時間取五次的中位數；這時啟動的 Agent 還要等登入 shell 讀好你的環境變數，和在終端機裡一樣。手機端是 App Store 上的大小和 GitHub 上的通用 APK（從 Google Play 安裝只下載適合你手機的部分，React Native 的應用程式會小一些）。功能依據各專案 2026 年 12 月的 README 和官網，「–」表示我們在那裡沒找到。它們更新很快，最新情況以各自官網為準。

## 安裝

**macOS 和 Linux**，在終端機裡執行：

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew**（macOS）：

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**，在 PowerShell 裡執行：

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

腳本依你的系統挑選安裝檔、做驗證、裝好應用程式，並把 `duolo` 指令加到 PATH。也可以從[最新發布](https://github.com/OtterMind/duolo/releases/latest)下載安裝檔（`.dmg`、`.exe`、`.msi`、`.AppImage`、`.deb`、`.rpm`）。Duolo 會自己更新。

**手機**：從 [App Store](https://apps.apple.com/tw/app/duolo/id6839929556) 或 [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) 安裝（也可以用最新發布裡的 `.apk`），然後掃描電腦上「設定 → 手機」裡的 QR 碼。

還需要 git，以及至少一個 Agent CLI。Duolo 可以替你裝好 Claude Code 和 Codex，並用你的 Claude 或 ChatGPT 帳號登入。安裝選項、各個安裝檔、伺服器上只裝命令列、從原始碼建置，見[使用指南](docs/guide.zh-CN.md#安装)（簡體中文）。

## 快速上手

1. **加入專案**（`⌘O`）：打開資料夾、從 GitHub 複製，或選一個 Duolo 在你電腦上找到的儲存庫。
2. **描述任務**（`⌘N`）：打字或說出你要做什麼，按 Enter。Duolo 建好分支和 worktree，啟動 Agent。也可以直接告訴 Duolo Bot，它替你把任務派出去。
3. **審閱**（`⌘⇧R`）：另一個 Agent 審閱變更，你把問題交回去。然後打開「變更」合併分支或開 PR。

命令列：

```sh
cd ~/code/shop
duolo                                     # 打開 Duolo，目前的儲存庫自動加入專案
duolo new "訂單匯出 CSV，支援依日期篩選"   # 不打開介面直接建立任務
duolo new --issue 123                     # 從 GitHub issue #123 建立任務
duolo review 3 -r codex                   # 讓 Codex 審閱 3 號任務
duolo handoff 3 --to gemini --fork        # Gemini 在新任務裡試一版，3 號任務照舊
duolo pr 3                                # 推送 3 號任務的分支，開 PR
duolo tui                                 # 在終端機裡打開（適合 SSH 遠端）
```

## 參與開發

歡迎提 issue 和 PR。程式碼怎麼組織見 [docs/architecture.md](docs/architecture.md)（簡體中文）。提交前請執行：

```sh
(cd app && pnpm build)          # 型別檢查和語言包檢查
(cd app && pnpm test)           # 版面測試在 WebKit 裡跑，第一次先 pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # 改了伺服器端時，需要先 docker compose up -d
```

約定見 [AGENTS.md](AGENTS.md)：所有給使用者看的文字都要有 14 種語言，桌面應用程式要同時支援三個系統。

## 授權條款

[MIT](LICENSE)。Claude、Claude Code 是 Anthropic 的商標，Codex 是 OpenAI 的商標；Duolo 是獨立的專案，和這兩家公司沒有隸屬關係，和 Orca、T3 Code 也沒有關係。
