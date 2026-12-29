<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>パソコンにあるすべてのコーディングエージェントを、一か所から動かす。</b><br>あらゆる CLI エージェントと ACP エージェントに対応：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot などを並べて、すでに払っているサブスクリプションのまま使えます。<br>ひとつが書き、もうひとつがレビューし、Duolo Bot がすべてのタスクを前に進めます。<br>Electron ではなくネイティブの Rust：サイズは 7 分の 1 以下、メモリは 3 分の 1、CPU は半分。</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="リリース" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="ライセンス：MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=ja">公式サイト</a> · <a href="#インストール">インストール</a> · <a href="#なぜ-duolo-なのか">なぜ Duolo なのか</a> · <a href="#orca-との比較">Orca との比較</a> · <a href="docs/guide.md">ガイド（英語）</a> · <a href="#コミュニティ">コミュニティ</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <b>日本語</b> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Duolo のウィンドウ全体：4 つのタスクが並び、Claude Code が書き、Codex があなたの承認を待ち、Gemini CLI の変更がレビュー中で、Claude Code のレビューが 2 件の問題を見つけている"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="iPhone の Duolo Bot：やりたいことを伝えると、あなた待ちのものを教えてくれる">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="iPhone の Duolo：すべてのプロジェクトのタスク、うち 2 つがあなた待ち">
</p>

Duolo はコーディングエージェントを並列に動かすデスクトップアプリです。タスクごとに専用の git ブランチと worktree があり、その中でエージェント本来の CLI が動きます。書き上がった作業は別のモデルがレビューし、そのすべてをひとつの Bot に任せることもできます。すべてあなた自身のパソコンやサーバー上で、あなた自身のアカウントで動きます。macOS、Windows、Linux に対応し、[iPhone](https://apps.apple.com/jp/app/duolo/id6839929556) と [Android](https://play.google.com/store/apps/details?id=io.duolo.app) のアプリもあります。

## 設計の考え方

- **使うのは簡単、中身は簡単ではない。** 画面は 3 つ：タスク、エージェント、そのレビューと変更。ツアーも、閉じて回るポップアップもありません。手間はボタンひとつの裏に隠れています：信頼確認や更新の確認は先回りして答え、状態はエージェント自身が報告し、マージで作業が失われることはなく、上限に達したら次のアカウントへ。
- **コアは小さく、残りはプラグイン。** コアが知っているのはタスク、エージェント、ターミナル、git だけ。データベース、コミュニティ、GitHub issue、通知、トークン使用量、テーマは、他の誰のものとも同じ API の上で動くプラグインで、オフにすればまるごと消えます。エージェントは宣言ひとつなので、新しいエージェントを足すのにコアの変更はいりません。
- **エージェントはチーム。** ひとつが書き、もうひとつがレビューし、3 つ目が途中から引き継ぎ、Duolo Bot が仕事を割り振ってフォローします。
- **判断はあなたが握る。** エージェントは本来の CLI として動くので、いつでも様子が見えて、引き取れます。マージ、プッシュ、プルリクエスト、データベースへの書き込み、クリーンアップはあなたを待ち、それはコードで強制されています。

## なぜ Duolo なのか

### すべてのエージェントを一か所に

- **あらゆる CLI エージェントと ACP エージェントを、本物のまま。** 45 種類を内蔵：Claude Code、Codex、Gemini CLI、Cursor、GitHub Copilot、OpenCode、Grok、Qwen Code、Kimi Code、Droid、Kiro、Aider、Amp など。それ以外のコマンドラインエージェントは「設定 → Agent」でコマンドを入れるか、[ファイルひとつ](docs/agents.md)で追加できます。[Agent Client Protocol](https://agentclientprotocol.com) に対応したエージェントも同じ場所で、コマンドを入れるか ACP Registry からワンクリックで追加できます。どれもそのエージェント自身として、専用のターミナルか同じセッションのチャット表示で、タスクごとに選んだモデルで動きます。
- **すべてのタスクを並べて。** タスクごとにブランチと worktree が分かれているので、エージェント同士がぶつかることも、あなたの作業コピーに触れることもありません。最大 6 つを同時に表示できます。
- **仕事に合ったサイズのタスク。** ひとつのタスクで複数のリポジトリを同じブランチでまとめて変更でき、マージやプルリクエストもすべてに一度に適用されます。ちょっとした作業ならプロジェクトも git もいりません：専用の空フォルダーが用意され、あとからプロジェクトとして残すこともできます。
- **前回の続きから。** Duolo の外で始めたセッションを、インストール済みのどのエージェントからでも、どのフォルダーからでも取り込めて、その場で自分の履歴ごと再開します。
- **一行で、誰があなたを待っているかわかる。** 状態はエージェント自身が報告するので、Duolo が画面の文字から推測する必要はありません。各タスクの行に「実行中」「あなた待ち」「完了」「失敗」が表示され、`⌥↓` で次に対応が必要なタスクへ移れます。エージェントは信頼確認や更新の確認で止まらずに起動します。
- **ひとつのタスクで複数のエージェントを。** Claude が書き、Codex がレビューし、途中から Gemini が引き継ぐ。タスクをフォークして 2 つのエージェントに同時に試させることもできます。切り替えて戻れば、各エージェントは自分の会話の続きから再開します。
- **どこからでも操作できる。** デスクから、スマートフォンから、ブラウザーから、音声で、`duolo` コマンドから、SSH 越しのターミナル UI から。どれも同じタスクを扱います。

### ひとつが書き、もうひとつがレビューする

diff をすべて自分で読む必要はありません。どのエージェントも、未コミットの変更を含む使い捨てのコピーで、別のエージェントの作業をレビューできます。指摘には P0（マージすると壊れる）から P2 まで番号が付き、ワンクリックで書いた側に戻せます。書いた側は一件ずつ「修正した」か「変えない、その理由」で答えます。断られたものはあなたが判断します。次のラウンドでは修正と前回以降の変更を確認し、決着済みのことは蒸し返しません。納得したら、同じ画面からマージするかプルリクエストを作れます。

### すべてのタスクを、ひとつの Bot で

サイドバーの一番上に固定された Duolo Bot が出発点です。やりたいことを、プロジェクトをまたいで伝えてください。Bot は作業をタスクに分け（依存する手順はひとつのタスクにまとめ）、エージェントを選んで起動し、誰が何を担当したかを一行で知らせます。その後もフォローを続け、自分でリマインダーを設定し、タスクが止まったら様子を見に行き、判断が必要なときだけあなたに戻ってきます。大きな計画はあなたの承認を待ちます。マージ、プッシュ、プルリクエスト、プラグインのインストールは常に確認を求め、このルールは Bot 任せではなくコードで強制されています。Bot はあなたが選んだエージェントの上で動き、あなたの仕事の好みを編集できる `memory.md` に記録し、スマートフォンでは最初の画面が Bot です。

### 自分のサーバーに置いて、どのブラウザーからでも

エージェントをノートパソコンで動かす必要はありません。SSH で入れる Linux サーバーを追加すると、そのプロジェクト、エージェント、ターミナルが、デスクトップアプリに手元のものと並んで表示されます。ノートパソコンを閉じても作業は続きます。サーバーで `duolo serve --web` を動かせば（直接インストールしても、[Docker Compose](docker/compose.yml) でも）、どのブラウザーからでも Duolo を開けます。手元には何もインストールせずに、タスクの作成、エージェントとの会話、レビュー、マージ、プルリクエストの作成までできます。デスクトップアプリとブラウザーに表示されるのは同じタスクです。自分で用意して自分だけが使うもので、SSH、Tailscale、HTTPS で経路を開くまでは、サーバー自身からしか接続できません。

### つけっぱなしにできる軽さ

Duolo は Rust のコアを Tauri のシェルに収め、システム標準の WebView を使います。スマートフォンアプリはネイティブの Swift と Kotlin です。そのため Electron や React Native で作られたツールのごく一部のサイズで済みます：ダウンロードは Mac で 33 MB、Windows で 12 MB、iPhone で 10.5 MB、Android で 4.5 MB。Claude Code のタスクを 10 個開いた状態でメモリは 160–370 MB、同じタスクでの Orca の 3 分の 1 から 6 分の 1、CPU は約半分です。待機中のタスクはほとんど資源を使いません。ウィンドウを隠すとアニメーション、タイマー、画面更新が止まり、タスクの変更は変わりうるときだけ数え直すので、CPU と GPU はエージェントに回ります。ビルド成果物でディスクを使っているタスクフォルダーを探すといったバックグラウンドの確認は普通のコードで行い、トークンを消費しません。

### その他

- **GitHub と GitLab を、issue からマージまで。** issue や、開いているプルリクエスト・マージリクエストからタスクを始められます。チェックの結果とコメントをタスクの横で確認し、失敗したチェックや指摘をエージェントに渡し、準備ができたらマージします。セルフホストの GitLab にも対応しています。
- **途中で方針を変えられる。** チャット表示では、エージェントの作業中も書き続けられ、Claude Code と Codex はすぐに読みます。このふたつなら、前のメッセージまで戻り、ファイルも一緒に戻せます。
- **コードがわかる音声入力。** `⌥Space` を押して話すだけ。認識はタスク内のファイル名やコード上の名前を知っていて、分けて発音した名前もつなげます（"use state" → `useState`）。スマートフォンでも使えます。
- **指したいものを正確にエージェントへ。** チャットで `@` を入力するか、ターミナルで `⌘⇧U` を押すと、ファイル、タスクの変更、ブランチ、テーブル、クエリ結果から選んだ行を添付できます。エージェントには選んだものがデータとして渡り、あなたが送信するまで何も送られません。
- **データベースを読めるエージェント。** プロジェクトに接続を追加し（SQLite、PostgreSQL、MySQL、SQL Server、Oracle、Db2、ClickHouse、DuckDB、TiDB、Dameng など 20 種類のデータベースに対応、SSH の踏み台経由も可）、タスクごとに「読み取りのみ」「書き込みのたびに確認」「読み書き可」を選べます。権限が足りないときはエージェントが尋ね、タスクの横には実行したクエリがすべて並び、結果は表やグラフで見られます。パスワードはシステムの資格情報ストアに保管されます。
- **ファイルとメモをタスクの横に。** シンタックスハイライト付きでファイルを開いて編集・検索し、Markdown と HTML はプレビューできます。メモも残せて、そのままエージェントに渡せます。
- **プラグイン。** カタログからインストールするか、Duolo Bot に作ってもらえます。コードを実行するプラグインは、何をしてよいかにあなたが同意するまでオフのままです。
- **利用上限で止まらない。** Claude や ChatGPT のアカウントを複数登録できます。ひとつが上限に達すると、タスクは次のアカウントに移って同じ会話を続けます。
- **トークンの行き先が見える。** 1 日、1 週間、最大 90 日でエージェントが使ったトークンを、エージェント別・モデル別に 1 ページで表示します。Duolo の外で動かしたセッションも含みます。
- **何も失われない。** タスクを閉じる前に、未コミットの変更をそのブランチにコミットします。何かが失われる恐れがあるとき、マージはあなたの作業コピーに触れません。
- **スマートフォンはエンドツーエンド暗号化。** タスクの確認、エージェントへの回答、新しいタスクの作成、マージやプルリクエスト、開発サーバーのページ表示ができます。どのエージェントのターミナルもパソコン上と同じ姿で見えて、そのまま入力もできます。Duolo のサーバーは読めないメッセージを中継するだけです。
- **オートメーション。** スケジュールに沿って実行します。エージェントに「平日の毎朝 9 時に……」と頼むだけでも設定できます。
- **14 言語**に対応：アプリ、コマンドライン、ターミナル UI、スマートフォンアプリ。

すべての機能、ショートカット、設定は[ガイド](docs/guide.md)（英語）にあります。

## Orca との比較

**Orca でしていることはすべて、ダウンロードは 8 分の 1、メモリは 3 分の 1、CPU は半分で。レビュー、引き継ぎ、Bot も最初から入っています。**

どちらもエージェント本来の CLI を自分のサブスクリプションで動かし、タスクごとに git worktree を持ち、diff、マージ、プルリクエスト、スマートフォンアプリ、オートメーション、ターミナル表示とチャット表示を備えています。Duolo は Orca でサインイン済みのアカウントをそのまま使えるので、試している間は両方入れたままで構いません。

### サイズと速さ

| | Duolo | Orca |
|---|---|---|
| 基盤 | Rust とシステムの WebView | Electron |
| ダウンロード、macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Mac でのインストール後の容量 | **75 MB** | 650 MB |
| スマートフォンアプリ、iPhone / Android | **10.5 MB / 4.5 MB**、ネイティブの Swift と Kotlin | 37.6 MB / 127 MB、React Native |
| メモリ、10–16 タスク | **160–370 MB** | 940–1,060 MB |
| CPU、タスク待機中 / 3 つのエージェントが作業中 | **1.3% / 3.5%** | 2.6% / 9.9% |
| 起動からタスクが表示されるまで | **1.0 秒** | 1.6 秒 |

Electron アプリは Chromium と Node.js を丸ごと抱えていますが、Duolo のウィンドウはシステムにすでにある WebView を使います。さらに、何も変わらない間は何もしません：エージェントが出力したときやタスクの状態が変わったときだけウィンドウを更新し、ウィンドウを隠せばすべて止まります。

### 違うところ

| | Duolo | Orca |
|---|---|---|
| 別のモデルがレビューし、指摘をワンクリックで戻す | ✓ 決着するまでラウンドを重ねる | 自分で diff を見る |
| 途中で会話ごと別のエージェントに引き継ぐ | ✓ | – |
| 利用上限で次のアカウントへ、同じ会話のまま | ✓ 自動 | 自分で切り替える |
| すべてのプロジェクトのタスクを動かすひとつの Bot | ✓ フォローし、パソコンの外に出る操作の前に確認する | オーケストレーターのエージェントが作業を分配 |
| データベースを照会するエージェント、タスクごとの権限 | ✓ | – |
| ディスクを無駄に使うタスクフォルダーを毎日チェック | ✓ トークン消費なし | – |
| タスクのコード上の名前を知っている音声入力 | ✓ 自動 | 自分で語彙を管理するディクテーション |
| SSH 越しのターミナル UI | ✓ | – |
| リモートマシン上のエージェント | ✓ SSH サーバー | ✓ SSH ホスト、リモートサーバー、クラウド VM |
| 自分のサーバーで動かし、ブラウザーから使う | ✓ 直接インストールまたは Docker Compose | ✓ `orca serve` |
| Slack、GitHub、Linear のボット | – | ✓ |

Apple シリコンの Mac で [scripts/measure-resources.py](scripts/measure-resources.py) を使って計測：Duolo 0.2.34 と Orca 1.4.301 で、それぞれ Claude Code のタスクを 10 個動かし、エージェントを除くアプリ自身のプロセスとアプリが実行する git コマンドを数えました。ダウンロードサイズは Duolo 0.2.30 と Orca 1.4.309、スマートフォンのサイズは App Store の表示サイズとユニバーサル APK です。Orca の機能は 2026 年 12 月時点の README と公式サイトに基づき、「–」はそこで見つからなかったことを示します。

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

**スマートフォン：**パソコンの「設定 → スマホ」にあるダウンロード用 QR コードを読み取るか、[App Store](https://apps.apple.com/jp/app/duolo/id6839929556) または [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)（または最新リリースの `.apk`）から Duolo を入れてください。そのあと同じ場所の QR コードでペアリングします。

**Linux サーバーに入れて、ブラウザーから使う：**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # 止めるまで動き続けます
duolo web link      # 別のターミナルで：ブラウザーをサインインさせるリンクを表示
```

サーバーの `127.0.0.1:7420` で待ち受けます。ほかの場所からのアクセス、systemd、Docker については[ガイド](docs/guide.md#duolo-in-a-browser)（英語）をご覧ください。

git と、少なくともひとつのエージェント CLI も必要です。Duolo は Claude Code と Codex をインストールし、Claude または ChatGPT のアカウントでサインインさせることもできます。インストールの選択肢、各パッケージ、サーバー向けのコマンドラインのみのインストール、ソースからのビルドは[ガイド](docs/guide.md#install)（英語）にあります。

## クイックスタート

1. **プロジェクトを追加**（`⌘O`）：フォルダーを開くか、GitHub や GitLab からリポジトリをひとつ以上クローンするか、Duolo がパソコン上で見つけたリポジトリを選びます。プロジェクトのいらない単発の作業なら、`⌘⌥N` でクイックタスクを作れます。
2. **タスクを説明**（`⌘N`）：やりたいことを入力するか話して、Enter を押します。Duolo がブランチと worktree を作り、エージェントを起動します。Duolo Bot に伝えれば、タスクの起動まで任せられます。
3. **レビュー**（`⌘⇧R`）：別のエージェントが変更をレビューし、あなたが指摘を戻します。その後「変更」を開いて、ブランチをマージするかプルリクエストを作ります。

コマンドラインから：

```sh
cd ~/code/shop
duolo                                                  # このリポジトリで Duolo を開く
duolo new "注文を CSV で出力、日付で絞り込み"            # アプリを開かずにタスクを作成
duolo new --issue 123                                  # GitHub や GitLab の issue #123 からタスクを作成
duolo new --repo api --repo web "userId の名前を変更"    # 2 つのリポジトリにまたがるひとつのタスク
duolo new --no-project "この CSV を JSON に変換"         # クイックタスク、プロジェクトも git もなし
duolo review 3 -r codex                                # タスク 3 を Codex にレビューさせる
duolo handoff 3 --to gemini --fork                     # Gemini が新しいタスクで試す。タスク 3 はそのまま続く
duolo pr 3                                             # タスク 3 のブランチをプッシュしてプルリクエストを作成
duolo tui                                              # ターミナル UI（SSH 越しに便利）
duolo serve --web                                      # 自分のサーバーの Duolo をブラウザーで使う
```

## コミュニティ

- **アプリの中で。** サイドバー上部の人型アイコンのボタンを押すと、タスクの横に Duolo のコミュニティが開きます。バグの報告、機能の要望、質問への回答まで、作業を離れずにそこで済みます。
- **WeChat グループ**（中国語）。新しいビルドをいち早く試し、次に何を作るかを一緒に決めたい方は、WeChat でコードを読み取ってください。グループのコードは 7 日間有効です。期限切れの場合は、アプリ内のコミュニティで私たちを見つけられます。
- **GitHub。** [Issues](https://github.com/OtterMind/duolo/issues) も読んでいます。

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Duolo の WeChat グループの QR コード"></p>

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

[MIT](LICENSE)。Claude と Claude Code は Anthropic の商標、Codex は OpenAI の商標です。Duolo は独立したプロジェクトで、いずれの企業とも、また Orca とも提携関係はありません。
