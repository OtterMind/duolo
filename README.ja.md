<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>パソコンにあるすべてのコーディングエージェントを、一か所から動かす。</b><br>あらゆる CLI エージェントと ACP エージェントに対応：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot などを並べて、すでに払っているサブスクリプションのまま使えます。<br>ひとつが書き、もうひとつがレビューし、Duolo Bot がすべてのタスクを前に進めます。<br>Electron ではなくネイティブの Rust：サイズは 7 分の 1 以下、メモリは 3 分の 1、CPU は半分。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="リリース" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="ライセンス：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=ja">公式サイト</a> · <a href="#インストール">インストール</a> · <a href="#なぜ-duolo-なのか">なぜ Duolo なのか</a> · <a href="#orcat3-code-との比較">Orca・T3 Code との比較</a> · <a href="docs/guide.md">ガイド（英語）</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <b>日本語</b> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo：サイドバーに各タスクとその状態、メインに Claude Code、その下に Codex による変更のレビュー"></p>

Duolo はコーディングエージェントを並列に動かすデスクトップアプリです。タスクごとに専用の git ブランチと worktree があり、その中でエージェント本来の CLI が動きます。書き上がった作業は別のモデルがレビューし、そのすべてをひとつの Bot に任せることもできます。すべてあなたのパソコン上で、あなた自身のアカウントで動きます。macOS、Windows、Linux に対応し、[iPhone](https://apps.apple.com/jp/app/duolo/id6839929556) と [Android](https://play.google.com/store/apps/details?id=io.duolo.app) のアプリもあります。

## なぜ Duolo なのか

### すべてのエージェントを一か所に

- **あらゆる CLI エージェントと ACP エージェントを、本物のまま。** 43 種類を内蔵：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp など。それ以外のコマンドラインエージェントは「設定 → Agent」でコマンドを入れるか、[ファイルひとつ](docs/agents.md)で追加できます。[Agent Client Protocol](https://agentclientprotocol.com) に対応したエージェントも同じ場所で、コマンドを入れるか ACP Registry からワンクリックで追加できます。どれもそのエージェント自身として、専用のターミナルか、同じセッションのチャット表示で動きます。
- **すべてのタスクを並べて。** タスクごとにブランチと worktree が分かれているので、エージェント同士がぶつかることも、あなたの作業コピーに触れることもありません。最大 6 つを同時に表示できます。
- **一行で、誰があなたを待っているかわかる。** 状態はエージェント自身が報告するので、Duolo が画面の文字から推測する必要はありません。各タスクの行に「実行中」「あなた待ち」「完了」「失敗」が表示され、`⌥↓` で次に対応が必要なタスクへ移れます。エージェントは信頼確認や更新の確認で止まらずに起動します。
- **ひとつのタスクで複数のエージェントを。** Claude が書き、Codex がレビューし、途中から Gemini が引き継ぐ。タスクをフォークして 2 つのエージェントに同時に試させることもできます。切り替えて戻れば、各エージェントは自分の会話の続きから再開します。
- **どこからでも操作できる。** デスクから、スマートフォンから、音声で、`duolo` コマンドから、SSH 越しのターミナル UI から。どれも同じタスクを扱います。

### ひとつが書き、もうひとつがレビューする

diff をすべて自分で読む必要はありません。どのエージェントも、未コミットの変更を含む使い捨てのコピーで、別のエージェントの作業をレビューできます。指摘には P0（マージすると壊れる）から P2 まで番号が付き、ワンクリックで書いた側に戻せます。書いた側は一件ずつ「修正した」か「変えない、その理由」で答えます。断られたものはあなたが判断します。次のラウンドでは修正と前回以降の変更を確認し、決着済みのことは蒸し返しません。納得したら、同じ画面からマージするかプルリクエストを作れます。

### すべてのタスクを、ひとつの Bot で

サイドバーの一番上に固定された Duolo Bot が出発点です。やりたいことを、プロジェクトをまたいで伝えてください。Bot は作業をタスクに分け（依存する手順はひとつのタスクにまとめ）、エージェントを選んで起動し、誰が何を担当したかを一行で知らせます。その後もフォローを続け、自分でリマインダーを設定し、タスクが止まったら様子を見に行き、判断が必要なときだけあなたに戻ってきます。大きな計画はあなたの承認を待ちます。マージ、プッシュ、プルリクエスト、プラグインのインストールは常に確認を求め、このルールは Bot 任せではなくコードで強制されています。あなたの仕事の好みは編集できる `memory.md` に記録され、スマートフォンでは最初の画面が Bot です。

### つけっぱなしにできる軽さ

Duolo は Rust のコアを Tauri のシェルに収め、システム標準の WebView を使います。スマートフォンアプリはネイティブの Swift と Kotlin です。そのため Electron や React Native で作られたツールのごく一部のサイズで済みます：ダウンロードは Mac で 33 MB、Windows で 12 MB、iPhone で 10.5 MB、Android で 4.5 MB。Claude Code のタスクを 10 個開いた状態でメモリは 160–370 MB、同じタスクでの Orca の 3 分の 1 から 6 分の 1、CPU は約半分です。待機中のタスクはほとんど資源を使いません。ウィンドウを隠すとアニメーション、タイマー、画面更新が止まり、タスクの変更は変わりうるときだけ数え直すので、CPU と GPU はエージェントに回ります。ビルド成果物でディスクを使っているタスクフォルダーを探すといったバックグラウンドの確認は普通のコードで行い、トークンを消費しません。

### その他

- **コードがわかる音声入力。** `⌥Space` を押して話すだけ。認識はタスク内のファイル名やコード上の名前を知っていて、分けて発音した名前もつなげます（"use state" → `useState`）。スマートフォンでも使えます。
- **利用上限で止まらない。** Claude や ChatGPT のアカウントを複数登録できます。ひとつが上限に達すると、タスクは次のアカウントに移って同じ会話を続けます。
- **何も失われない。** タスクを閉じる前に、未コミットの変更をそのブランチにコミットします。何かが失われる恐れがあるとき、マージはあなたの作業コピーに触れません。
- **スマートフォンはエンドツーエンド暗号化。** タスクの確認、エージェントへの回答、新しいタスクの作成、開発サーバーのページ表示ができます。Duolo のサーバーは読めないメッセージを中継するだけです。
- **オートメーション。** スケジュールに沿って実行します。エージェントに「平日の毎朝 9 時に……」と頼むだけでも設定できます。
- **14 言語**に対応：アプリ、コマンドライン、ターミナル UI、スマートフォンアプリ。

すべての機能、ショートカット、設定は[ガイド](docs/guide.md)（英語）にあります。

## Orca・T3 Code との比較

[Orca](https://github.com/stablyai/orca) と [T3 Code](https://github.com/pingdotgg/t3code) はよくできたオープンソースのツールで、乗り換えの手間もわずかです。3 つともエージェント本来の CLI を自分のサブスクリプションで、git worktree の中で動かし、スマートフォンアプリもあります。Duolo は Orca でサインイン済みのアカウントをそのまま使え、試している間は両方入れたままでも構いません。Duolo が優れている点：サイズはごく一部、メモリは 3 分の 1、CPU は半分で、エージェントまわりの作業もより多く引き受けます。

### サイズはごく一部

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| ダウンロード、macOS | **33 MB** | 262 MB（8 倍） | 249 MB（7.5 倍） |
| ダウンロード、Windows | **12 MB** | 208 MB（17 倍） | 415 MB（34 倍） |
| Mac でのインストール後の容量 | **75 MB** | 650 MB（9 倍） | 636 MB（8.5 倍） |
| iPhone アプリ | **10.5 MB** | 37.6 MB（3.6 倍） | 126.7 MB（12 倍） |
| Android アプリ | **4.5 MB** | 127 MB（28 倍） | 148 MB（33 倍） |
| デスクトップアプリの基盤 | Rust とシステムの WebView | Electron | Electron |
| スマートフォンアプリの基盤 | ネイティブの Swift と Kotlin | React Native | React Native |

差が出る理由：Electron アプリは Chromium と Node.js を丸ごと同梱し、その中でウィンドウを動かします。Duolo のコアは Rust で、ウィンドウにはシステムにすでにある WebView（macOS と Linux では WebKit、Windows では WebView2）を使います。スマートフォンでは、React Native アプリは JavaScript エンジン、React Native ランタイム、ネイティブモジュールを抱え、Android ではネイティブ部分を 4 種類の CPU ごとに 1 部ずつ持ちます。Duolo のアプリは素の Swift と Kotlin です。

### 動作中のメモリと CPU も少ない

同じ Mac、同じ Claude Code のタスクで Orca と比較（T3 Code は未計測）：

| | Duolo | Orca |
|---|---|---|
| メモリ、10–16 タスク | **160–370 MB** | 940–1,060 MB（3–6 倍） |
| CPU、タスク待機中の平均 | **1.3%** | 2.6%（2 倍） |
| CPU、3 つのエージェントが作業中 | **3.5%** | 9.9%（2.8 倍） |
| GPU、タスク待機中 | **0%** | 0–1% |
| 起動からタスクが表示されるまで | **1.0 秒** | 1.6 秒 |

何も変わらない間、Duolo は静かです。決まった間隔ではなく、エージェントが出力したときやタスクの状態が変わったときだけウィンドウを更新し、タスクの変更は変わりうるときだけ数え直します。

### 基本は同じ、その上にさらに

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **基本機能** | | | |
| エージェント本来の CLI を、自分のサブスクリプションで | ✓ | ✓ | ✓ |
| タスクごとの git worktree、タスクの並列実行 | ✓ | ✓ | ✓ |
| 多くのエージェント、自分のものも追加可能 | ✓ あらゆる CLI エージェントと ACP エージェント（43 種類内蔵） | ✓ あらゆる CLI エージェント | ✓ あらゆる ACP エージェント |
| diff、マージ、プルリクエスト | ✓ | ✓ | ✓ |
| スマートフォンアプリ | ✓ ネイティブ | ✓ | ✓ |
| **Duolo がより多くできること** | | | |
| 別のモデルが変更をレビューし、指摘をワンクリックで戻す | ✓ 決着するまでラウンドを重ねる | 自分で diff を見て行ごとにコメント | 自分で diff を見る |
| すべてのプロジェクトのタスクを動かすひとつの Bot | ✓ フォローし、パソコンの外に出る操作の前に確認する | オーケストレーターのエージェントが作業を分配 | – |
| タスクのコード上の名前を知っている音声入力 | ✓ 自動 | 自分で語彙を管理するディクテーション | – |
| 途中で会話ごと別のエージェントに引き継ぐ | ✓ 同じフォルダーで、またはフォークして並べて | – | ✓ スレッド内でモデルを変更 |
| 利用上限で次のアカウントへ、同じ会話のまま | ✓ | 使用量の確認とアカウント切り替え | – |
| 同じセッションをターミナルとチャットで表示 | ✓ | ✓ | – |
| スケジュール実行のオートメーション | ✓ | ✓ | – |
| ターミナル UI とコマンドライン | ✓ | コマンドライン | – |
| **相手のほうが多くできること** | | | |
| リモートマシン上のエージェント | – | SSH ホスト、リモートサーバー、クラウド VM | ローカルネットワーク、Tailscale、T3 Connect |
| Slack、GitHub、Linear のボット | – | ✓ | – |
| Web クライアント | – | – | ✓ |

ダウンロードサイズは Duolo 0.2.30（Apple シリコンと Intel 共通の Mac ビルド）、Orca 1.4.309、T3 Code 0.1.16（Apple シリコン向け Mac ビルド）のものです。インストール後の容量は Apple シリコンの Mac 上の Duolo 0.2.32、Orca 1.4.301、T3 Code 0.1.16 です。メモリ、CPU、GPU、起動時間は Apple シリコンの Mac で [scripts/measure-resources.py](scripts/measure-resources.py) を使って計測しました。Duolo 0.2.34 と Orca 1.4.301 を、それぞれ空のデータフォルダーで新たに起動し、メッセージに一度答えた Claude Code のタスクを 10 個ずつ動かしています。各数値はアプリ自身のプロセスと、アプリが実行する git コマンドの 60 秒間の値で、エージェントは含みません。ウィンドウを前面、背後に隠れた状態、非表示の状態で計測しました。Duolo のメモリはタスクを開いていないとき 160 MB、タスクのターミナルを表示しているとき 320–370 MB（16 タスク）。Orca はウィンドウに何を表示していても 940–1,060 MB でした。待機中の CPU は Duolo が 10 分間、Orca が 5 分間の平均です（Duolo はほとんどの分で 0.3–0.5%、変更を数え直す 1 分間は約 4%。Orca はほとんどの分で 1.3–2.2%、最大 6.7%）。「作業中」は 3 つのエージェントがそれぞれ毎秒 1 行出力するコマンドを実行し、ウィンドウを隠した状態です。起動時間は 5 回の中央値で、このとき起動したエージェントはターミナルと同じくログインシェルの環境変数も待ちます。スマートフォンのサイズは App Store の表示サイズと GitHub のユニバーサル APK です（Google Play ではお使いの端末向けの部分だけをダウンロードするので、React Native のアプリはそれより小さくなります）。機能は 2026 年 12 月時点の各プロジェクトの README と公式サイトに基づき、「–」はそこで見つからなかったことを示します。いずれも更新が速いので、最新情報は各公式サイトでご確認ください。

## インストール

**macOS と Linux**、ターミナルで：

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew**（macOS）：

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**、PowerShell で：

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

スクリプトがお使いのシステムに合ったビルドを選び、検証してアプリをインストールし、`duolo` コマンドを PATH に追加します。[最新リリース](https://github.com/OtterMind/duolo/releases/latest)からパッケージ（`.dmg`、`.exe`、`.msi`、`.AppImage`、`.deb`、`.rpm`）をダウンロードすることもできます。Duolo は自動でアップデートします。

**スマートフォン：**[App Store](https://apps.apple.com/jp/app/duolo/id6839929556) または [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)（または最新リリースの `.apk`）から Duolo を入れ、パソコンの「設定 → スマホ」に表示される QR コードを読み取ってください。

git と、少なくともひとつのエージェント CLI も必要です。Duolo は Claude Code と Codex をインストールし、Claude または ChatGPT のアカウントでサインインさせることもできます。インストールの選択肢、各パッケージ、サーバー向けのコマンドラインのみのインストール、ソースからのビルドは[ガイド](docs/guide.md#install)（英語）にあります。

## クイックスタート

1. **プロジェクトを追加**（`⌘O`）：フォルダーを開くか、GitHub からクローンするか、Duolo がパソコン上で見つけたリポジトリを選びます。
2. **タスクを説明**（`⌘N`）：やりたいことを入力するか話して、Enter を押します。Duolo がブランチと worktree を作り、エージェントを起動します。Duolo Bot に伝えれば、タスクの起動まで任せられます。
3. **レビュー**（`⌘⇧R`）：別のエージェントが変更をレビューし、あなたが指摘を戻します。その後「変更」を開いて、ブランチをマージするかプルリクエストを作ります。

コマンドラインから：

```sh
cd ~/code/shop
duolo                                         # このリポジトリで Duolo を開く
duolo new "注文を CSV で出力、日付で絞り込み"   # アプリを開かずにタスクを作成
duolo new --issue 123                         # GitHub の issue #123 からタスクを作成
duolo review 3 -r codex                       # タスク 3 を Codex にレビューさせる
duolo handoff 3 --to gemini --fork            # Gemini が新しいタスクで試す。タスク 3 はそのまま続く
duolo pr 3                                    # タスク 3 のブランチをプッシュしてプルリクエストを作成
duolo tui                                     # ターミナル UI（SSH 越しに便利）
```

## コントリビュート

issue とプルリクエストを歓迎します。コードの構成は [docs/architecture.md](docs/architecture.md)（中国語）にあります。提出前に次を実行してください：

```sh
(cd app && pnpm build)          # 型チェックと言語ファイルの検査
(cd app && pnpm test)           # レイアウトテストは WebKit で実行。初回のみ pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # サーバーを変更した場合。先に docker compose up -d を実行
```

規約は [AGENTS.md](AGENTS.md) にあります：ユーザーに見せる文言はすべて 14 言語で用意し、デスクトップアプリは 3 つの OS すべてで動く必要があります。

## ライセンス

[MIT](LICENSE)。Claude と Claude Code は Anthropic の商標、Codex は OpenAI の商標です。Duolo は独立したプロジェクトで、いずれの企業とも、また Orca や T3 Code とも提携関係はありません。
