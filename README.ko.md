<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>컴퓨터에 있는 모든 코딩 에이전트를 한곳에서 지휘하세요.</b><br>모든 CLI 에이전트와 모든 ACP 에이전트 지원: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot 등을 나란히, 이미 결제하고 있는 구독 그대로 사용합니다.<br>하나가 쓰고, 다른 하나가 리뷰하고, Duolo Bot이 모든 작업을 계속 진행시킵니다.<br>Electron이 아닌 네이티브 Rust: 크기는 7분의 1 이하, 메모리는 3분의 1, CPU는 절반.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="릴리스" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="라이선스: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=ko">웹사이트</a> · <a href="#설치">설치</a> · <a href="#왜-duolo인가">왜 Duolo인가</a> · <a href="#orca와-비교">Orca와 비교</a> · <a href="docs/guide.md">가이드(영어)</a> · <a href="#커뮤니티">커뮤니티</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <b>한국어</b> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Duolo 전체 창: 작업 네 개가 나란히, Claude Code는 코드를 쓰고, Codex는 승인을 기다리고, Gemini CLI의 변경은 리뷰 중이며, Claude Code의 리뷰가 문제 두 개를 찾아냄"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="iPhone의 Duolo Bot: 할 일을 말하면 나를 기다리는 것을 알려 줌">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="iPhone의 Duolo: 모든 프로젝트의 작업, 그중 두 개가 나를 기다리는 중">
</p>

Duolo는 코딩 에이전트를 병렬로 실행하는 데스크톱 앱입니다. 작업마다 자체 git 브랜치와 worktree가 있고, 그 안에서 에이전트의 실제 CLI가 실행됩니다. 완성된 작업은 다른 모델이 리뷰하며, 이 모든 일을 하나의 봇에 맡길 수도 있습니다. 모든 것이 여러분의 컴퓨터나 서버에서, 여러분의 계정으로 실행됩니다. macOS, Windows, Linux를 지원하며 [iPhone](https://apps.apple.com/kr/app/duolo/id6839929556)과 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 앱도 있습니다.

## 설계 원칙

- **쓰기는 간단하게, 속은 간단하지 않게.** 화면은 세 칸: 작업, 에이전트, 그 리뷰와 변경 사항. 둘러보기 안내도, 닫아야 할 팝업도 없습니다. 복잡한 일은 버튼 하나 뒤에 숨어 있습니다: 신뢰·업데이트 안내는 미리 처리하고, 상태는 에이전트가 직접 보고하며, 병합은 작업을 잃지 않고, 한도가 차면 다음 계정으로 넘어갑니다.
- **작은 코어, 나머지는 플러그인.** 코어는 작업, 에이전트, 터미널, git만 압니다. 데이터베이스, 커뮤니티, GitHub 이슈, 알림, 토큰 사용량, 테마는 다른 누구의 것과도 같은 API 위의 플러그인이며, 하나를 끄면 통째로 사라집니다. 에이전트는 선언 하나이므로 새 에이전트를 넣는 데 코어 변경이 필요 없습니다.
- **에이전트는 팀.** 하나가 쓰고, 다른 하나가 리뷰하고, 세 번째가 중간에 이어받으며, Duolo Bot이 일을 나눠 주고 챙깁니다.
- **결정은 여러분이.** 에이전트는 실제 CLI로 실행되므로 언제든 보고 직접 넘겨받을 수 있습니다. 병합, 푸시, 풀 리퀘스트, 데이터베이스 쓰기, 정리는 여러분을 기다리며, 이는 코드로 강제됩니다.

## 왜 Duolo인가

### 모든 에이전트를 한곳에

- **모든 CLI 에이전트와 ACP 에이전트를, 진짜 그대로.** 45종 내장: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp 등. 그 밖의 명령줄 에이전트는 설정 → Agent에서 명령을 입력하거나 [파일 하나](docs/agents.md)로 추가합니다. [Agent Client Protocol](https://agentclientprotocol.com)을 지원하는 에이전트도 같은 곳에서 명령을 입력하거나 ACP Registry에서 클릭 한 번으로 추가합니다. 각 에이전트는 자기 자신 그대로, 자체 터미널이나 같은 세션의 채팅 보기에서, 작업마다 고른 모델로 실행됩니다.
- **모든 작업을 나란히.** 작업마다 브랜치와 worktree가 따로 있어서, 에이전트끼리 부딪히거나 여러분의 체크아웃을 건드리지 않습니다. 최대 6개를 동시에 볼 수 있습니다.
- **일에 맞는 크기의 작업.** 작업 하나로 여러 저장소를 같은 브랜치에서 한꺼번에 바꿀 수 있고, 병합이나 풀 리퀘스트도 모두에 한 번에 적용됩니다. 간단한 일은 프로젝트도 git도 필요 없습니다: 전용 빈 폴더가 생기고, 나중에 프로젝트로 남길 수도 있습니다.
- **하던 곳에서 이어서.** Duolo 밖에서 시작한 세션을, 설치된 어떤 에이전트든 어떤 폴더든 가져오면 자체 기록과 함께 그 자리에서 이어집니다.
- **한 줄로 누가 나를 기다리는지 알 수 있습니다.** 상태는 에이전트가 직접 보고하므로 Duolo가 화면을 보고 추측할 필요가 없습니다. 각 작업 행에 실행 중, 응답 대기, 완료, 실패가 표시되고, `⌥↓`로 다음에 처리할 작업으로 이동합니다. 에이전트는 신뢰 확인이나 업데이트 안내에서 멈추지 않고 시작됩니다.
- **한 작업에서 여러 에이전트를.** Claude가 쓰고, Codex가 리뷰하고, 중간에 Gemini가 이어받습니다. 작업을 포크해 두 에이전트가 동시에 시도하게 할 수도 있습니다. 다시 돌아오면 각 에이전트는 자기 대화를 이어 갑니다.
- **어디서든 조작하세요.** 책상에서, 휴대폰에서, 브라우저에서, 음성으로, `duolo` 명령줄에서, SSH를 통한 터미널 UI에서. 모두 같은 작업을 다룹니다.

### 하나가 쓰고, 다른 하나가 리뷰합니다

모든 diff를 직접 읽을 필요가 없습니다. 어떤 에이전트든 커밋하지 않은 변경까지 포함한 임시 복사본에서 다른 에이전트의 작업을 리뷰할 수 있습니다. 지적 사항은 P0(병합하면 깨짐)부터 P2까지 번호가 붙고, 클릭 한 번으로 작성자에게 돌아갑니다. 작성자는 하나씩 답합니다: 고쳤음, 또는 바꾸지 않음과 그 이유. 거절한 항목은 여러분이 결정합니다. 다음 라운드에서는 수정 사항과 그 이후의 변경을 확인하고, 이미 정리된 것은 다시 꺼내지 않습니다. 만족하면 같은 창에서 병합하거나 풀 리퀘스트를 엽니다.

### 모든 작업을 하나의 봇으로

사이드바 맨 위에 고정된 Duolo Bot이 출발점입니다. 원하는 일을 모든 프로젝트에 걸쳐 말해 주세요. 봇은 일을 작업으로 나누고(서로 의존하는 단계는 한 작업에 묶고), 에이전트를 골라 시작한 뒤, 누가 무엇을 맡았는지 한 줄로 알려 줍니다. 그다음에도 계속 챙깁니다. 스스로 알림을 설정하고, 작업이 멈추면 확인하러 가고, 결정이 필요할 때만 여러분에게 돌아옵니다. 큰 계획은 여러분의 승인을 기다립니다. 병합, 푸시, 풀 리퀘스트, 플러그인 설치는 항상 승인을 기다리며, 이 규칙은 봇에게 맡기지 않고 코드로 강제됩니다. 봇은 여러분이 고른 에이전트 위에서 돌아가고, 여러분의 작업 방식은 직접 편집할 수 있는 `memory.md`에 기억하며, 휴대폰에서는 첫 화면이 바로 이 봇입니다.

### 내 서버에 두고, 어떤 브라우저에서나

에이전트를 꼭 노트북에서 실행할 필요는 없습니다. SSH로 접속하는 Linux 서버를 추가하면 그 서버의 프로젝트, 에이전트, 터미널이 데스크톱 앱에 내 컴퓨터의 것과 나란히 표시됩니다. 노트북을 닫아도 계속 일합니다. 서버에서 `duolo serve --web`을 실행하면(직접 설치하거나 [Docker Compose](docker/compose.yml)로) 어떤 브라우저에서든 Duolo를 열 수 있습니다. 앞에 있는 컴퓨터에 아무것도 설치하지 않고 작업을 만들고, 에이전트와 대화하고, 리뷰하고, 병합하고, 풀 리퀘스트를 엽니다. 데스크톱 앱과 브라우저에는 같은 작업이 표시됩니다. 직접 설치해 혼자 쓰는 것이며, SSH, Tailscale, HTTPS로 길을 열기 전에는 서버 자신에서만 접속할 수 있습니다.

### 계속 켜 둘 수 있을 만큼 가볍게

Duolo는 Rust 코어를 Tauri 셸에 담아 시스템 자체의 WebView를 사용하고, 휴대폰 앱은 네이티브 Swift와 Kotlin입니다. 그래서 Electron이나 React Native로 만든 도구의 극히 일부 크기입니다: 다운로드 크기는 Mac 33 MB, Windows 12 MB, iPhone 10.5 MB, Android 4.5 MB. Claude Code 작업 10개를 열어 두면 메모리는 160–370 MB로, 같은 작업에서 Orca가 쓰는 양의 3분의 1에서 6분의 1이며 CPU는 약 절반입니다. 쉬고 있는 작업은 자원을 거의 쓰지 않습니다. 창을 숨기면 애니메이션, 타이머, 화면 갱신이 멈추고, 작업의 변경 사항은 바뀌었을 가능성이 있을 때만 다시 세므로 CPU와 GPU는 에이전트에게 돌아갑니다. 빌드 결과물로 디스크를 차지하는 작업 폴더 찾기 같은 백그라운드 점검은 일반 코드로 처리해 토큰을 쓰지 않습니다.

### 그리고 더

- **GitHub와 GitLab, 이슈부터 병합까지.** 이슈나 열려 있는 풀 리퀘스트, 머지 리퀘스트에서 작업을 시작하세요. 작업 옆에서 검사 결과와 댓글을 보고, 실패한 검사와 피드백을 에이전트에게 보내고, 준비되면 병합합니다. 자체 호스팅 GitLab도 지원합니다.
- **도중에 방향을 바꾸세요.** 채팅 보기에서는 에이전트가 일하는 동안에도 계속 쓸 수 있고, Claude Code와 Codex는 바로 읽습니다. 이 둘은 이전 메시지로 돌아가면서 파일도 함께 되돌릴 수 있습니다.
- **코드를 아는 음성 입력.** `⌥Space`를 누르고 말하세요. 인식기가 작업의 파일 이름과 코드 이름을 알고 있어서, 나눠서 말한 이름도 합칩니다("use state" → `useState`). 휴대폰에서도 됩니다.
- **가리키는 것을 정확히 에이전트에게.** 채팅에서 `@`를 입력하거나 터미널에서 `⌘⇧U`를 누르면 파일, 작업의 변경 사항, 브랜치, 테이블, 쿼리 결과에서 고른 행을 첨부할 수 있습니다. 에이전트는 고른 것을 데이터로 받고, 여러분이 보내기 전에는 아무것도 전송되지 않습니다.
- **데이터베이스를 읽는 에이전트.** 프로젝트에 데이터베이스 연결을 추가한 뒤(SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng 등 20종 지원, 필요하면 SSH 점프 호스트 경유) 작업마다 정하세요: 읽기 전용, 쓸 때마다 확인, 읽기와 쓰기. 권한이 더 필요하면 에이전트가 묻고, 작업 옆에서 실행한 쿼리를 모두 보며 결과를 표나 차트로 볼 수 있습니다. 비밀번호는 시스템의 자격 증명 저장소에 보관됩니다.
- **작업 옆에 파일과 메모.** 구문 강조와 함께 파일을 열고, 편집하고, 검색하며, Markdown과 HTML을 미리 봅니다. 메모를 남겨 에이전트에게 바로 건넬 수도 있습니다.
- **플러그인.** 카탈로그에서 설치하거나 Duolo Bot에게 만들어 달라고 하세요. 코드를 실행하는 플러그인은 무엇을 해도 되는지 여러분이 동의할 때까지 꺼져 있습니다.
- **사용 한도에서 멈추지 않습니다.** Claude나 ChatGPT 계정을 여러 개 로그인해 두세요. 하나가 소진되면 작업이 다음 계정으로 옮겨 같은 대화를 이어 갑니다.
- **토큰이 어디에 쓰이는지.** 하루, 일주일, 최대 90일 동안 에이전트가 쓴 토큰을 에이전트별, 모델별로 한 페이지에 보여 줍니다. Duolo 밖에서 실행한 세션도 포함됩니다.
- **아무것도 잃지 않습니다.** 작업을 닫기 전에 커밋하지 않은 변경을 해당 브랜치에 먼저 커밋합니다. 무언가를 잃을 수 있다면 병합은 여러분의 체크아웃을 건드리지 않습니다.
- **휴대폰은 종단 간 암호화.** 작업 확인, 에이전트에 답하기, 새 작업 시작, 병합이나 풀 리퀘스트, 개발 서버 페이지 열기까지 됩니다. 어떤 에이전트의 터미널이든 컴퓨터에서와 똑같이 보고 바로 입력할 수 있습니다. Duolo 서버는 읽을 수 없는 메시지를 중계할 뿐입니다.
- **자동화.** 일정에 따라 실행합니다. 에이전트에게 "평일 매일 9시에…"라고 말하기만 해도 됩니다.
- 앱, 명령줄, 터미널 UI, 휴대폰 앱 모두 **14개 언어**를 지원합니다.

모든 기능, 단축키, 설정은 [가이드](docs/guide.md)(영어)에 있습니다.

## Orca와 비교

**Orca로 하던 모든 일을, 다운로드는 8분의 1, 메모리는 3분의 1, CPU는 절반으로. 리뷰, 인계, 봇까지 기본으로 들어 있습니다.**

둘 다 에이전트의 실제 CLI를 여러분의 구독으로 실행하고, 작업마다 git worktree를 쓰며, diff, 병합, 풀 리퀘스트, 휴대폰 앱, 자동화, 터미널 보기와 채팅 보기를 갖추고 있습니다. Duolo는 Orca에서 이미 로그인한 계정을 그대로 쓸 수 있으니, 써 보는 동안 둘 다 설치해 두어도 됩니다.

### 크기와 속도

| | Duolo | Orca |
|---|---|---|
| 기반 | Rust와 시스템 WebView | Electron |
| 다운로드, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Mac 설치 후 용량 | **75 MB** | 650 MB |
| 휴대폰 앱, iPhone / Android | **10.5 MB / 4.5 MB**, 네이티브 Swift와 Kotlin | 37.6 MB / 127 MB, React Native |
| 메모리, 작업 10–16개 | **160–370 MB** | 940–1,060 MB |
| CPU, 작업 대기 중 / 에이전트 세 개 작업 중 | **1.3% / 3.5%** | 2.6% / 9.9% |
| 실행부터 작업이 화면에 보이기까지 | **1.0초** | 1.6초 |

Electron 앱은 자체 Chromium과 Node.js를 싣고 다니지만, Duolo의 창은 시스템에 이미 있는 WebView를 씁니다. 또 아무것도 바뀌지 않는 동안에는 아무 일도 하지 않습니다: 에이전트가 출력하거나 작업 상태가 바뀔 때만 창을 갱신하고, 창을 숨기면 모든 것이 멈춥니다.

### 다른 점

| | Duolo | Orca |
|---|---|---|
| 다른 모델이 리뷰하고, 지적을 클릭 한 번으로 돌려보냄 | ✓ 정리될 때까지 라운드 반복 | 직접 diff를 봄 |
| 중간에 대화째로 다른 에이전트에게 넘기기 | ✓ | – |
| 사용 한도에서 다음 계정으로, 같은 대화 그대로 | ✓ 자동 | 직접 계정 전환 |
| 모든 프로젝트의 작업을 돌리는 하나의 봇 | ✓ 후속 조치를 하고, 컴퓨터 밖으로 나가는 일은 먼저 물어봄 | 오케스트레이터 에이전트가 일을 작업자들에게 나눔 |
| 데이터베이스를 조회하는 에이전트, 작업별 권한 | ✓ | – |
| 디스크를 낭비하는 작업 폴더를 매일 점검 | ✓ 토큰 사용 없음 | – |
| 작업의 코드 이름을 아는 음성 입력 | ✓ 자동 | 직접 관리하는 어휘 목록의 받아쓰기 |
| SSH를 통한 터미널 UI | ✓ | – |
| 원격 머신의 에이전트 | ✓ SSH 서버 | ✓ SSH 호스트, 원격 서버, 클라우드 VM |
| 내 서버에서 실행하고 브라우저로 사용 | ✓ 직접 설치 또는 Docker Compose | ✓ `orca serve` |
| Slack, GitHub, Linear 봇 | – | ✓ |

Apple 실리콘 Mac에서 [scripts/measure-resources.py](scripts/measure-resources.py)로 측정: Duolo 0.2.34와 Orca 1.4.301에서 각각 Claude Code 작업 10개를 실행하고, 에이전트를 제외한 앱 자체 프로세스와 앱이 실행하는 git 명령을 셌습니다. 다운로드 크기는 Duolo 0.2.30과 Orca 1.4.309, 휴대폰 크기는 App Store 표시 크기와 유니버설 APK입니다. Orca의 기능은 2026년 12월 기준 README와 웹사이트를 참고했으며, "–"는 그곳에서 찾지 못했다는 뜻입니다.

## 설치

**macOS와 Linux**, 터미널에서:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew**(macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, PowerShell에서:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

스크립트가 시스템에 맞는 빌드를 골라 검증하고, 앱을 설치하고, `duolo` 명령을 PATH에 넣습니다. [최신 릴리스](https://github.com/OtterMind/duolo/releases/latest)에서 패키지(`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`)를 내려받을 수도 있습니다. Duolo는 스스로 업데이트합니다.

**휴대폰:** 컴퓨터의 설정 → 휴대폰에 있는 다운로드 QR 코드를 스캔하거나, [App Store](https://apps.apple.com/kr/app/duolo/id6839929556)나 [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)(또는 최신 릴리스의 `.apk`)에서 Duolo를 받으세요. 그런 다음 같은 곳의 QR 코드로 페어링하세요.

**Linux 서버에 설치해 브라우저로 사용하기:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # 멈출 때까지 계속 실행됩니다
duolo web link      # 다른 터미널에서: 브라우저를 로그인시키는 링크 출력
```

서버의 `127.0.0.1:7420`에서 대기합니다. 다른 곳에서 접속하는 방법, systemd, Docker는 [가이드](docs/guide.md#duolo-in-a-browser)(영어)에 있습니다.

git과 에이전트 CLI가 하나 이상 필요합니다. Duolo가 Claude Code와 Codex를 대신 설치하고 Claude나 ChatGPT 계정으로 로그인시켜 줄 수 있습니다. 설치 옵션, 모든 패키지, 서버용 명령줄 전용 설치, 소스에서 빌드하기는 [가이드](docs/guide.md#install)(영어)에 있습니다.

## 빠른 시작

1. **프로젝트 추가**(`⌘O`): 폴더를 열거나, GitHub나 GitLab에서 저장소를 하나 이상 클론하거나, Duolo가 컴퓨터에서 찾은 저장소를 고릅니다. 프로젝트 없이 한 번만 할 일이라면 `⌘⌥N`으로 빠른 작업을 만드세요.
2. **작업 설명**(`⌘N`): 원하는 것을 입력하거나 말하고 Enter를 누릅니다. Duolo가 브랜치와 worktree를 만들고 에이전트를 시작합니다. Duolo Bot에게 말하면 작업 시작까지 맡아 줍니다.
3. **리뷰**(`⌘⇧R`): 다른 에이전트가 변경을 리뷰하고, 여러분이 지적 사항을 돌려보냅니다. 그다음 변경 사항을 열어 브랜치를 병합하거나 풀 리퀘스트를 만듭니다.

명령줄에서:

```sh
cd ~/code/shop
duolo                                                 # 이 저장소로 Duolo 열기
duolo new "주문을 CSV로 내보내기, 날짜로 필터"        # 앱을 열지 않고 작업 만들기
duolo new --issue 123                                 # GitHub 또는 GitLab 이슈 #123으로 작업 만들기
duolo new --repo api --repo web "userId 이름 바꾸기"  # 저장소 두 개에 걸친 작업 하나
duolo new --no-project "이 CSV들을 JSON으로 변환"     # 빠른 작업, 프로젝트도 git도 없이
duolo review 3 -r codex                               # Codex에게 작업 3 리뷰 맡기기
duolo handoff 3 --to gemini --fork                    # Gemini가 새 작업에서 시도, 작업 3은 계속 진행
duolo pr 3                                            # 작업 3의 브랜치를 푸시하고 풀 리퀘스트 열기
duolo tui                                             # 터미널 UI, SSH에서 편리
duolo serve --web                                     # 내 서버의 Duolo를 브라우저에서 사용
```

## 커뮤니티

- **앱 안에서.** 사이드바 위쪽의 사람 모양 버튼을 누르면 작업 옆에 Duolo 커뮤니티가 열립니다. 버그 신고, 기능 요청, 질문과 답변까지 하던 일을 떠나지 않고 할 수 있습니다.
- **WeChat 그룹**(중국어). 새 빌드를 먼저 써 보고 다음에 무엇을 만들지 함께 정하고 싶다면 WeChat으로 코드를 스캔하세요. 그룹 코드는 7일 동안 유효하며, 만료되었다면 앱 안의 커뮤니티에서 저희를 찾을 수 있습니다.
- **GitHub.** [이슈](https://github.com/OtterMind/duolo/issues)도 읽고 있습니다.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Duolo WeChat 그룹 QR 코드"></p>

## 기여하기

이슈와 풀 리퀘스트를 환영합니다. 코드 구성은 [docs/architecture.md](docs/architecture.md)(중국어)에 있습니다. 제출 전에 다음을 실행하세요:

```sh
(cd app && pnpm build)          # 타입 검사와 언어 파일 검사
(cd app && pnpm test)           # 레이아웃 테스트는 WebKit에서 실행: 처음 한 번 pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # 서버를 바꿨다면, 먼저 docker compose up -d 실행
```

규칙은 [AGENTS.md](AGENTS.md)에 있습니다: 사용자에게 보이는 모든 문구는 14개 언어로 있어야 하고, 데스크톱 앱은 세 운영체제 모두에서 동작해야 합니다.

## 라이선스

[MIT](LICENSE). Claude와 Claude Code는 Anthropic의 상표이고, Codex는 OpenAI의 상표입니다. Duolo는 독립 프로젝트이며 두 회사, 그리고 Orca와 아무런 제휴 관계가 없습니다.
