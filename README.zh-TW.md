<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>電腦上所有的程式設計 Agent，在同一個地方指揮。</b><br>支援所有命令列 Agent 和所有 ACP Agent：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot……並排工作，用的是你已經在付費的訂閱。<br>一個寫，一個審；Duolo Bot 推著每個任務往前走。<br>原生 Rust，不是 Electron：體積不到同類 Electron 工具的七分之一，記憶體約三分之一，CPU 約一半。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="最新版本" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="授權條款：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=zh-TW">官網</a> · <a href="#安裝">安裝</a> · <a href="#為什麼選-duolo">為什麼選 Duolo</a> · <a href="#與-orca-比較">與 Orca 比較</a> · <a href="docs/guide.zh-CN.md">使用指南（簡體中文）</a> · <a href="#社群">社群</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <b>繁體中文</b> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Duolo 的完整視窗：四個任務並排，Claude Code 在寫程式，Codex 等你同意執行指令，Gemini CLI 的變更在審閱，Claude Code 的審閱發現了兩個問題"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="iPhone 上的 Duolo Bot：你說要做什麼，它告訴你哪些在等你">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="iPhone 上的 Duolo：所有專案的任務，其中兩個在等你">
</p>

Duolo 是一個平行執行程式設計 Agent 的桌面應用程式。每個任務有自己的 git 分支和 worktree，裡面跑的是 Agent 原生的 CLI。寫完由另一個模型審閱，這些事也可以全交給一個 Bot 去安排。一切都在你自己的電腦或伺服器上、用你自己的帳號執行。支援 macOS、Windows、Linux，還有 [iPhone](https://apps.apple.com/tw/app/duolo/id6839929556) 和 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 應用程式。

## 設計理念

- **用起來簡單，背後不簡單。** 三欄：任務、Agent、審閱和變更。沒有新手導覽，沒有要點掉的彈窗。複雜的事藏在一個按鈕後面：啟動時的信任和更新提示提前處理掉，狀態由 Agent 自己回報，合併不會弄丟你的變更，額度用完換下一個帳號。
- **核心很小，其餘都是外掛。** 核心只管任務、Agent、終端機和 git。資料庫、社群、GitHub issue、通知、Token 統計、主題都是外掛，和第三方外掛走同一套介面，關掉哪個，哪個就整個消失。Agent 也只是一份宣告，加一個新的不用改核心。
- **Agent 是一個團隊。** 一個寫，一個審，做到一半另一個接手；Duolo Bot 負責派工和跟進。
- **人在中間。** Agent 跑的是原生命令列，看得見、隨時能接手。合併、推送、開 PR、寫資料庫、清理磁碟，都要你點頭，這條寫在程式碼裡。

## 為什麼選 Duolo

### 所有 Agent，都在同一個地方

- **所有命令列 Agent、所有 ACP Agent，跑的都是它本身。** 內建 45 種：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp 等等。其他命令列 Agent 在「設定 → Agent」裡填上指令就能加入，或者寫[一個檔案](docs/agents.md)。支援 [Agent Client Protocol](https://agentclientprotocol.com) 的 Agent 也在那裡加入：填它的指令，或者在 ACP Registry 裡點一下。每個都照它自己的樣子執行，可以用它自己的終端機，也可以切到同一個工作階段的聊天檢視；模型按任務挑。
- **所有任務並排跑。** 每個任務有自己的分支和 worktree，Agent 之間互不干擾，也不碰你自己那份程式碼。最多同時看六個。
- **任務大小隨工作走。** 一個任務可以同時改好幾個儲存庫，都在同一個分支上，合併、開 PR 也一次涵蓋全部。臨時的小事用快速任務：不要專案也不要 git，它有自己的空資料夾，以後想留下來也能轉成專案。
- **接著上次的做。** 在 Duolo 之外開的工作階段，不管是哪個已安裝的 Agent、在哪個資料夾，都能匯入進來，原地接著它自己的歷史繼續。
- **一行就知道誰在等你。** 狀態由 Agent 自己回報，Duolo 不必去辨認螢幕上的字。每個任務一行，寫著執行中、在等你、完成了還是出錯了，`⌥↓` 跳到下一個要你處理的。Agent 啟動時也不會卡在「信任這個資料夾嗎」「要更新嗎」的提示上。
- **一個任務裡換著用。** Claude 寫，Codex 審，做到一半交給 Gemini 接手；也可以把任務分岔出去，讓兩個 Agent 同時試。換回來時，每個 Agent 都接著自己原來的對話。
- **在哪裡都能指揮。** 電腦前、手機上、瀏覽器裡、動動嘴，或者用 `duolo` 命令列、透過 SSH 用終端機介面，操作的都是同一批任務。

### 一個寫，一個審

不用你自己一行行看 diff。任何 Agent 都能審閱另一個的變更，在一份包含未提交變更的暫時副本裡進行。發現的問題逐條編號，從 P0（合併後會出錯）到 P2，一鍵交回給寫程式的 Agent。寫的一方逐條回應：改了，或者不改和理由。它說不改的，由你決定。下一輪核對修好沒有、看上次以來的變更，已經定案的不再重提。滿意了，就在同一個視窗裡合併或者開 PR。

### 一個 Bot 管所有任務

Duolo Bot 釘選在側邊欄最上面，是你開始工作的地方。告訴它要做什麼，可以跨所有專案。它把工作拆成任務（前後有依賴的放在同一個任務裡），挑好 Agent 派出去，用一句話告訴你誰接了什麼。之後它會跟進：替自己設提醒，任務停下來時去看一眼，只有需要你拍板時才來找你。大方案等你核准；合併、推送、開 PR、安裝外掛永遠先問你，這條規矩寫在程式碼裡，不靠 Bot 自覺。它跑在你挑的任何一個 Agent 上，把你的工作習慣記在一份你能修改的 `memory.md` 裡，手機上打開第一個畫面就是它。

### 放在自己的伺服器上，用瀏覽器打開

Agent 不一定要跑在你的筆電上。加入一台能用 SSH 登入的 Linux 伺服器，它上面的專案、Agent 和終端機就和本機的一起顯示在桌面應用程式裡，闔上筆電它們照樣工作。也可以在伺服器上執行 `duolo serve --web`（直接安裝，或者用 [Docker Compose](docker/compose.yml)），用任何瀏覽器打開 Duolo，手邊的電腦什麼都不用裝：建立任務、和 Agent 對話、審閱、合併、開 PR 都行。桌面應用程式和瀏覽器裡看到的是同一批任務。它是你自己部署、只給你一個人用的；在你透過 SSH、Tailscale 或 HTTPS 開通存取之前，只有伺服器本機能連上。

### 輕到可以一直開著

Duolo 是 Rust 寫的核心加上 Tauri 外殼，用系統內建的 WebView；手機端是原生的 Swift 和 Kotlin。所以它的體積只是 Electron、React Native 做的同類工具的零頭：安裝檔 Mac 上 33 MB、Windows 上 12 MB，iPhone 版 10.5 MB、Android 版 4.5 MB。開著 10 個 Claude Code 任務時，記憶體 160–370 MB，是同樣任務下 Orca 的三分之一到六分之一，CPU 約為它的一半。閒置的任務幾乎不花資源：視窗收起來後，動畫、定時更新和畫面更新都會停下；任務的變更只在可能有變化時才重新統計。CPU 和 GPU 留給 Agent。背景的檢查（例如找出建置產物佔用磁碟的任務目錄）用的是固定程式碼，不花 token。

### 還有

- **GitHub 和 GitLab，從 issue 一路到合併。** 從 issue 或還沒合併的 PR / MR 開始一個任務，在任務旁邊看檢查結果和留言，把失敗的檢查和意見交給 Agent，好了就合併。自架的 GitLab 也支援。
- **做到一半也能改主意。** 聊天檢視裡，Agent 工作時你可以繼續寫，Claude Code 和 Codex 會馬上讀到。用這兩個 Agent 時，還能回到之前的某則訊息，檔案也可以一起退回去。
- **聽得懂程式碼的語音輸入。** 按 `⌥Space` 說話。辨識時認得任務裡的檔名和程式碼裡的名稱，拆開說的名稱會拼回去（"use state" → `useState`）。手機上也一樣。
- **指給 Agent 看的，就是你想說的那個。** 在聊天裡打 `@`，或在終端機裡按 `⌘⇧U`，就能附上檔案、任務的變更、分支、資料表，或者查詢結果裡你選中的那幾列。Agent 收到的就是你選的內容，當作資料而不是指令；你不送出，什麼都不會送出去。
- **Agent 能查你的資料庫。** 替專案加入資料庫連線，支援 20 種（SQLite、PostgreSQL、MySQL、SQL Server、Oracle、Db2、ClickHouse、DuckDB、TiDB、達夢等），需要時可以經過 SSH 跳板機，再按任務決定權限：唯讀、每次寫入都要你確認、或者可讀可寫。Agent 權限不夠時會來問你；任務旁邊能看到它跑過的每條查詢，結果可以看表格也可以看圖表。密碼存在系統的憑證儲存區裡。
- **檔案和筆記就在任務旁邊。** 打開、編輯、搜尋檔案，有語法突顯，Markdown 和 HTML 能預覽；還可以記筆記，直接交給 Agent。
- **外掛。** 從外掛目錄裡安裝，或者讓 Duolo Bot 替你做一個。要執行程式碼的外掛，在你同意它能做什麼之前一直是關著的。
- **額度用完不停工。** 可以登入多個 Claude 或 ChatGPT 帳號，一個用完，任務換到下一個，接著原來的對話做。
- **token 花在哪裡一目了然。** 一個頁面列出 Agent 最近一天、一週、最多 90 天用了多少 token，按 Agent 和模型分開，在 Duolo 之外跑的工作階段也算進去。
- **什麼都不會遺失。** 關閉任務前先把未提交的變更提交到它的分支；合併時只要可能遺失東西，就不碰你自己那份程式碼。
- **手機端端對端加密。** 看任務進度、回答 Agent、建立新任務、合併或開 PR，還能打開電腦上開發伺服器的網頁。任何 Agent 的終端機都能在手機上照原樣看到，也能直接往裡面打字。Duolo 伺服器只轉送它看不懂的訊息。
- **排程任務。** 按時間表做事，也可以直接跟 Agent 說「每個工作日 9 點……」。
- **14 種語言**：應用程式、命令列、終端機介面和手機端都支援。

全部功能、快捷鍵和設定見[使用指南](docs/guide.zh-CN.md)（簡體中文）。

## 與 Orca 比較

**Orca 能做的都能做，安裝檔是它的八分之一，記憶體三分之一，CPU 一半，還內建審閱、接力和 Bot。**

兩者都跑 Agent 原生的命令列、用你自己的訂閱、每個任務一個 git worktree，都能看 diff、合併、開 PR，都有手機端、排程任務，以及同一個工作階段的終端機和聊天檢視。Duolo 能直接用你在 Orca 裡登入好的帳號，試用期間兩個都裝著也沒關係。

### 體積和速度

| | Duolo | Orca |
|---|---|---|
| 技術 | Rust + 系統 WebView | Electron |
| 安裝檔，macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Mac 上安裝後 | **75 MB** | 650 MB |
| 手機 App，iPhone / Android | **10.5 MB / 4.5 MB**，原生 Swift 和 Kotlin | 37.6 MB / 127 MB，React Native |
| 記憶體，10–16 個任務 | **160–370 MB** | 940–1,060 MB |
| CPU，任務閒置 / 三個 Agent 在工作 | **1.3% / 3.5%** | 2.6% / 9.9% |
| 從開啟到看見任務 | **1.0 秒** | 1.6 秒 |

Electron 應用程式自帶一份 Chromium 和 Node.js；Duolo 的視窗用的是系統現成的 WebView。而且沒有變化就不做事：Agent 有輸出、任務狀態變了才更新視窗，視窗收起來就全部停下。

### 不一樣的地方

| | Duolo | Orca |
|---|---|---|
| 另一個模型審閱，問題一鍵交回 | ✓ 按輪次核對，直到收斂 | 自己看 diff |
| 做到一半換 Agent，帶著對話接力 | ✓ | – |
| 額度用完換下一個帳號，接著原來的對話 | ✓ 自動 | 手動切換 |
| 一個 Bot 跨專案派工 | ✓ 會跟進，離開電腦的事先問你 | 總控 Agent 把工作分給幾個執行者 |
| Agent 查資料庫，按任務授權 | ✓ | – |
| 每日巡檢佔用磁碟的任務目錄 | ✓ 不花 token | – |
| 認得程式碼名稱的語音輸入 | ✓ 自動 | 聽寫，詞彙表要自己維護 |
| 透過 SSH 使用的終端機介面 | ✓ | – |
| 在遠端機器上跑 Agent | ✓ SSH 伺服器 | ✓ SSH 主機、遠端伺服器、雲端虛擬機 |
| 在瀏覽器裡用，跑在自己的伺服器上 | ✓ 直接安裝或用 Docker Compose | ✓ `orca serve` |
| Slack、GitHub、Linear 裡的機器人 | – | ✓ |

在 Apple 晶片 Mac 上用 [scripts/measure-resources.py](scripts/measure-resources.py) 量測：Duolo 0.2.34 對 Orca 1.4.301，各開 10 個 Claude Code 任務，統計應用程式自身的行程和它啟動的 git，不含 Agent。安裝檔是 Duolo 0.2.30 和 Orca 1.4.309；手機是 App Store 顯示的大小和通用 APK。Orca 的功能依據它 2026 年 12 月的 README 和官網，「–」表示我們在那裡沒有找到。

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

**手機**：掃描電腦上「設定 → 手機」裡的下載 QR 碼，或者從 [App Store](https://apps.apple.com/tw/app/duolo/id6839929556)、[Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) 安裝（也可以用最新發布裡的 `.apk`）。然後掃描同一處的配對 QR 碼完成配對。

**裝在 Linux 伺服器上，用瀏覽器打開：**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # 一直執行，直到你停掉它
duolo web link      # 另開一個終端機：印出讓瀏覽器登入的連結
```

它在伺服器的 `127.0.0.1:7420` 上監聽。怎麼從別處存取、怎麼用 systemd 和 Docker，見[使用指南](docs/guide.zh-CN.md#在浏览器里用-duolo)（簡體中文）。

還需要 git，以及至少一個 Agent CLI。Duolo 可以替你裝好 Claude Code 和 Codex，並用你的 Claude 或 ChatGPT 帳號登入。安裝選項、各個安裝檔、伺服器上只裝命令列、從原始碼建置，見[使用指南](docs/guide.zh-CN.md#安装)（簡體中文）。

## 快速上手

1. **加入專案**（`⌘O`）：打開資料夾、從 GitHub 或 GitLab 複製一個或幾個儲存庫，或選一個 Duolo 在你電腦上找到的儲存庫。不想建專案的臨時工作，按 `⌘⌥N` 開快速任務。
2. **描述任務**（`⌘N`）：打字或說出你要做什麼，按 Enter。Duolo 建好分支和 worktree，啟動 Agent。也可以直接告訴 Duolo Bot，它替你把任務派出去。
3. **審閱**（`⌘⇧R`）：另一個 Agent 審閱變更，你把問題交回去。然後打開「變更」合併分支或開 PR。

命令列：

```sh
cd ~/code/shop
duolo                                              # 打開 Duolo，目前的儲存庫自動加入專案
duolo new "訂單匯出 CSV，支援依日期篩選"           # 不打開介面直接建立任務
duolo new --issue 123                              # 從 GitHub 或 GitLab issue #123 建立任務
duolo new --repo api --repo web "把 userId 改名"   # 一個任務同時改兩個儲存庫
duolo new --no-project "把這些 CSV 轉成 JSON"      # 快速任務，不要專案也不要 git
duolo review 3 -r codex                            # 讓 Codex 審閱 3 號任務
duolo handoff 3 --to gemini --fork                 # Gemini 在新任務裡試一版，3 號任務照舊
duolo pr 3                                         # 推送 3 號任務的分支，開 PR
duolo tui                                          # 在終端機裡打開（適合 SSH 遠端）
duolo serve --web                                  # 在瀏覽器裡用 Duolo，跑在自己的伺服器上
```

## 社群

- **就在 Duolo 裡。** 點側邊欄頂部的人像按鈕，社群就在任務旁邊打開。有 bug、有需求、有問題直接在裡面提，修好了也在裡面回覆你，不用切出去。
- **Duolo 共建群（微信，簡體中文）。** 想第一時間試新版本、一起決定接下來做什麼，歡迎用微信掃碼入群。群組 QR 碼 7 天有效，過期了在 Duolo 的社群裡一樣能找到我們。
- **GitHub。** [issue](https://github.com/OtterMind/duolo/issues) 我們也都會看。

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Duolo 共建群微信 QR 碼"></p>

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

[MIT](LICENSE)。Claude、Claude Code 是 Anthropic 的商標，Codex 是 OpenAI 的商標；Duolo 是獨立的專案，和這兩家公司沒有隸屬關係，和 Orca 也沒有關係。
