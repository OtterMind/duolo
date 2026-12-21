<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>컴퓨터에 있는 모든 코딩 에이전트를 한곳에서 지휘하세요.</b><br>모든 CLI 에이전트와 모든 ACP 에이전트 지원: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot 등을 나란히, 이미 결제하고 있는 구독 그대로 사용합니다.<br>하나가 쓰고, 다른 하나가 리뷰하고, Duolo Bot이 모든 작업을 계속 진행시킵니다.<br>Electron이 아닌 네이티브 Rust: 크기는 7분의 1 이하, 메모리는 3분의 1, CPU는 절반.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="릴리스" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="라이선스: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=ko">웹사이트</a> · <a href="#설치">설치</a> · <a href="#왜-duolo인가">왜 Duolo인가</a> · <a href="#orca-t3-code와-비교">Orca, T3 Code와 비교</a> · <a href="docs/guide.md">가이드(영어)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <b>한국어</b> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: 사이드바에 작업과 상태, 메인 영역에 Claude Code, 그 아래에 변경 사항에 대한 Codex 리뷰"></p>

Duolo는 코딩 에이전트를 병렬로 실행하는 데스크톱 앱입니다. 작업마다 자체 git 브랜치와 worktree가 있고, 그 안에서 에이전트의 실제 CLI가 실행됩니다. 완성된 작업은 다른 모델이 리뷰하며, 이 모든 일을 하나의 봇에 맡길 수도 있습니다. 모든 것이 여러분의 컴퓨터에서, 여러분의 계정으로 실행됩니다. macOS, Windows, Linux를 지원하며 [iPhone](https://apps.apple.com/kr/app/duolo/id6839929556)과 [Android](https://play.google.com/store/apps/details?id=io.duolo.app) 앱도 있습니다.

## 왜 Duolo인가

### 모든 에이전트를 한곳에

- **모든 CLI 에이전트와 ACP 에이전트를, 진짜 그대로.** 43종 내장: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp 등. 그 밖의 명령줄 에이전트는 설정 → Agent에서 명령을 입력하거나 [파일 하나](docs/agents.md)로 추가합니다. [Agent Client Protocol](https://agentclientprotocol.com)을 지원하는 에이전트도 같은 곳에서 명령을 입력하거나 ACP Registry에서 클릭 한 번으로 추가합니다. 각 에이전트는 자기 자신 그대로, 자체 터미널이나 같은 세션의 채팅 보기로 실행됩니다.
- **모든 작업을 나란히.** 작업마다 브랜치와 worktree가 따로 있어서, 에이전트끼리 부딪히거나 여러분의 체크아웃을 건드리지 않습니다. 최대 6개를 동시에 볼 수 있습니다.
- **한 줄로 누가 나를 기다리는지 알 수 있습니다.** 상태는 에이전트가 직접 보고하므로 Duolo가 화면을 보고 추측할 필요가 없습니다. 각 작업 행에 실행 중, 응답 대기, 완료, 실패가 표시되고, `⌥↓`로 다음에 처리할 작업으로 이동합니다. 에이전트는 신뢰 확인이나 업데이트 안내에서 멈추지 않고 시작됩니다.
- **한 작업에서 여러 에이전트를.** Claude가 쓰고, Codex가 리뷰하고, 중간에 Gemini가 이어받습니다. 작업을 포크해 두 에이전트가 동시에 시도하게 할 수도 있습니다. 다시 돌아오면 각 에이전트는 자기 대화를 이어 갑니다.
- **어디서든 조작하세요.** 책상에서, 휴대폰에서, 음성으로, `duolo` 명령줄에서, SSH를 통한 터미널 UI에서. 모두 같은 작업을 다룹니다.

### 하나가 쓰고, 다른 하나가 리뷰합니다

모든 diff를 직접 읽을 필요가 없습니다. 어떤 에이전트든 커밋하지 않은 변경까지 포함한 임시 복사본에서 다른 에이전트의 작업을 리뷰할 수 있습니다. 지적 사항은 P0(병합하면 깨짐)부터 P2까지 번호가 붙고, 클릭 한 번으로 작성자에게 돌아갑니다. 작성자는 하나씩 답합니다: 고쳤음, 또는 바꾸지 않음과 그 이유. 거절한 항목은 여러분이 결정합니다. 다음 라운드에서는 수정 사항과 그 이후의 변경을 확인하고, 이미 정리된 것은 다시 꺼내지 않습니다. 만족하면 같은 창에서 병합하거나 풀 리퀘스트를 엽니다.

### 모든 작업을 하나의 봇으로

사이드바 맨 위에 고정된 Duolo Bot이 출발점입니다. 원하는 일을 모든 프로젝트에 걸쳐 말해 주세요. 봇은 일을 작업으로 나누고(서로 의존하는 단계는 한 작업에 묶고), 에이전트를 골라 시작한 뒤, 누가 무엇을 맡았는지 한 줄로 알려 줍니다. 그다음에도 계속 챙깁니다. 스스로 알림을 설정하고, 작업이 멈추면 확인하러 가고, 결정이 필요할 때만 여러분에게 돌아옵니다. 큰 계획은 여러분의 승인을 기다립니다. 병합, 푸시, 풀 리퀘스트, 플러그인 설치는 항상 승인을 기다리며, 이 규칙은 봇에게 맡기지 않고 코드로 강제됩니다. 여러분의 작업 방식은 직접 편집할 수 있는 `memory.md`에 기억하고, 휴대폰에서는 첫 화면이 바로 이 봇입니다.

### 계속 켜 둘 수 있을 만큼 가볍게

Duolo는 Rust 코어를 Tauri 셸에 담아 시스템 자체의 WebView를 사용하고, 휴대폰 앱은 네이티브 Swift와 Kotlin입니다. 그래서 Electron이나 React Native로 만든 도구의 극히 일부 크기입니다: 다운로드 크기는 Mac 33 MB, Windows 12 MB, iPhone 10.5 MB, Android 4.5 MB. Claude Code 작업 10개를 열어 두면 메모리는 160–370 MB로, 같은 작업에서 Orca가 쓰는 양의 3분의 1에서 6분의 1이며 CPU는 약 절반입니다. 쉬고 있는 작업은 자원을 거의 쓰지 않습니다. 창을 숨기면 애니메이션, 타이머, 화면 갱신이 멈추고, 작업의 변경 사항은 바뀌었을 가능성이 있을 때만 다시 세므로 CPU와 GPU는 에이전트에게 돌아갑니다. 빌드 결과물로 디스크를 차지하는 작업 폴더 찾기 같은 백그라운드 점검은 일반 코드로 처리해 토큰을 쓰지 않습니다.

### 그리고 더

- **코드를 아는 음성 입력.** `⌥Space`를 누르고 말하세요. 인식기가 작업의 파일 이름과 코드 이름을 알고 있어서, 나눠서 말한 이름도 합칩니다("use state" → `useState`). 휴대폰에서도 됩니다.
- **사용 한도에서 멈추지 않습니다.** Claude나 ChatGPT 계정을 여러 개 로그인해 두세요. 하나가 소진되면 작업이 다음 계정으로 옮겨 같은 대화를 이어 갑니다.
- **아무것도 잃지 않습니다.** 작업을 닫기 전에 커밋하지 않은 변경을 해당 브랜치에 먼저 커밋합니다. 무언가를 잃을 수 있다면 병합은 여러분의 체크아웃을 건드리지 않습니다.
- **휴대폰은 종단 간 암호화.** 작업 확인, 에이전트에 답하기, 새 작업 시작, 개발 서버 페이지 열기까지 됩니다. Duolo 서버는 읽을 수 없는 메시지를 중계할 뿐입니다.
- **자동화.** 일정에 따라 실행합니다. 에이전트에게 "평일 매일 9시에…"라고 말하기만 해도 됩니다.
- 앱, 명령줄, 터미널 UI, 휴대폰 앱 모두 **14개 언어**를 지원합니다.

모든 기능, 단축키, 설정은 [가이드](docs/guide.md)(영어)에 있습니다.

## Orca, T3 Code와 비교

[Orca](https://github.com/stablyai/orca)와 [T3 Code](https://github.com/pingdotgg/t3code)는 좋은 오픈 소스 도구이고, 갈아타는 비용도 적습니다. 셋 모두 에이전트의 실제 CLI를 여러분의 구독으로, git worktree 안에서 실행하며 휴대폰 앱이 있습니다. Duolo는 Orca에서 이미 로그인한 계정을 그대로 쓸 수 있고, 써 보는 동안 둘 다 설치해 두어도 됩니다. Duolo가 앞서는 점: 크기는 극히 일부, 메모리는 3분의 1, CPU는 절반이며, 에이전트 주변의 일을 더 많이 대신해 줍니다.

### 크기는 극히 일부

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| 다운로드, macOS | **33 MB** | 262 MB(8배) | 249 MB(7.5배) |
| 다운로드, Windows | **12 MB** | 208 MB(17배) | 415 MB(34배) |
| Mac 설치 후 용량 | **75 MB** | 650 MB(9배) | 636 MB(8.5배) |
| iPhone 앱 | **10.5 MB** | 37.6 MB(3.6배) | 126.7 MB(12배) |
| Android 앱 | **4.5 MB** | 127 MB(28배) | 148 MB(33배) |
| 데스크톱 앱 기반 | Rust와 시스템 WebView | Electron | Electron |
| 휴대폰 앱 기반 | 네이티브 Swift와 Kotlin | React Native | React Native |

차이가 나는 이유: Electron 앱은 Chromium과 Node.js를 통째로 싣고 그 안에서 창을 실행합니다. Duolo의 코어는 Rust이고, 창은 시스템에 이미 있는 WebView(macOS와 Linux는 WebKit, Windows는 WebView2)를 씁니다. 휴대폰에서 React Native 앱은 JavaScript 엔진, React Native 런타임, 네이티브 모듈을 함께 담고, Android에서는 네이티브 부분을 네 가지 CPU 유형마다 하나씩 담습니다. Duolo의 앱은 평범한 Swift와 Kotlin입니다.

### 실행 중에도 메모리와 CPU를 덜 씁니다

같은 Mac, 같은 Claude Code 작업으로 Orca와 비교(T3 Code는 측정하지 않음):

| | Duolo | Orca |
|---|---|---|
| 메모리, 작업 10–16개 | **160–370 MB** | 940–1,060 MB(3–6배) |
| CPU, 작업 대기 중 평균 | **1.3%** | 2.6%(2배) |
| CPU, 에이전트 세 개 작업 중 | **3.5%** | 9.9%(2.8배) |
| GPU, 작업 대기 중 | **0%** | 0–1% |
| 실행부터 작업이 화면에 보이기까지 | **1.0초** | 1.6초 |

아무것도 바뀌지 않는 동안 Duolo는 조용합니다. 고정된 주기가 아니라 에이전트가 출력하거나 작업 상태가 바뀔 때만 창을 갱신하고, 작업의 변경 사항은 바뀌었을 가능성이 있을 때만 다시 셉니다.

### 기본은 같고, 그 위에 더

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **기본 기능** | | | |
| 에이전트의 실제 CLI를 내 구독으로 | ✓ | ✓ | ✓ |
| 작업마다 git worktree, 작업 병렬 실행 | ✓ | ✓ | ✓ |
| 많은 에이전트, 직접 추가도 가능 | ✓ 모든 CLI 에이전트와 ACP 에이전트(43종 내장) | ✓ 모든 CLI 에이전트 | ✓ 모든 ACP 에이전트 |
| diff, 병합, 풀 리퀘스트 | ✓ | ✓ | ✓ |
| 휴대폰 앱 | ✓ 네이티브 | ✓ | ✓ |
| **Duolo가 더 하는 것** | | | |
| 다른 모델이 변경을 리뷰하고, 지적을 클릭 한 번으로 돌려보냄 | ✓ 정리될 때까지 라운드 반복 | 직접 diff를 보고 줄마다 댓글 | 직접 diff를 봄 |
| 모든 프로젝트의 작업을 돌리는 하나의 봇 | ✓ 후속 조치를 하고, 컴퓨터 밖으로 나가는 일은 먼저 물어봄 | 오케스트레이터 에이전트가 일을 작업자들에게 나눔 | – |
| 작업의 코드 이름을 아는 음성 입력 | ✓ 자동 | 직접 관리하는 어휘 목록의 받아쓰기 | – |
| 중간에 대화째로 다른 에이전트에게 넘기기 | ✓ 같은 폴더에서, 또는 포크해서 나란히 | – | ✓ 스레드에서 모델 변경 |
| 사용 한도에서 다음 계정으로, 같은 대화 그대로 | ✓ | 사용량 추적과 계정 전환 | – |
| 같은 세션을 터미널과 채팅으로 보기 | ✓ | ✓ | – |
| 예약 자동화 | ✓ | ✓ | – |
| 터미널 UI와 명령줄 | ✓ | 명령줄 | – |
| **상대가 더 하는 것** | | | |
| 원격 머신의 에이전트 | – | SSH 호스트, 원격 서버, 클라우드 VM | 로컬 네트워크, Tailscale, T3 Connect |
| Slack, GitHub, Linear 봇 | – | ✓ | – |
| 웹 클라이언트 | – | – | ✓ |

다운로드 크기는 Duolo 0.2.30(Apple 실리콘과 Intel 공용 Mac 빌드 하나), Orca 1.4.309, T3 Code 0.1.16(Apple 실리콘 Mac 빌드) 기준입니다. 설치 후 용량은 Apple 실리콘 Mac에서 Duolo 0.2.32, Orca 1.4.301, T3 Code 0.1.16 기준입니다. 메모리, CPU, GPU, 시작 시간은 Apple 실리콘 Mac에서 [scripts/measure-resources.py](scripts/measure-resources.py)로 측정했으며, Duolo 0.2.34와 Orca 1.4.301을 각각 빈 데이터 폴더로 새로 시작하고 메시지 하나에 답한 Claude Code 작업을 10개씩 실행했습니다. 각 수치는 에이전트를 제외한 앱 자체 프로세스와 앱이 실행하는 git 명령의 60초 값이며, 창을 앞에 둔 상태, 가려진 상태, 숨긴 상태에서 측정했습니다. Duolo의 메모리는 열린 작업이 없을 때 160 MB, 작업의 터미널이 화면에 있을 때 320–370 MB(작업 16개)였고, Orca는 창에 무엇을 표시하든 940–1,060 MB였습니다. 대기 CPU는 Duolo 10분, Orca 5분의 평균입니다(Duolo는 대부분 0.3–0.5%, 변경 사항을 다시 세는 1분은 약 4%. Orca는 대부분 1.3–2.2%, 최대 6.7%). "작업 중"은 에이전트 세 개가 각각 매초 한 줄씩 출력하는 명령을 실행하고 창을 숨긴 상태입니다. 시작 시간은 다섯 번 실행의 중앙값이며, 이때 시작된 에이전트는 터미널에서처럼 로그인 셸의 환경 변수도 기다립니다. 휴대폰 크기는 App Store 표시 크기와 GitHub의 유니버설 APK입니다(Google Play는 휴대폰에 맞는 부분만 내려받으므로 React Native 앱은 더 작습니다). 기능은 2026년 12월 기준 각 프로젝트의 README와 웹사이트를 참고했으며, "–"는 그곳에서 찾지 못했다는 뜻입니다. 변화가 빠르니 최신 정보는 각 웹사이트에서 확인하세요.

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

**휴대폰:** [App Store](https://apps.apple.com/kr/app/duolo/id6839929556)나 [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)(또는 최신 릴리스의 `.apk`)에서 Duolo를 받은 뒤, 컴퓨터의 설정 → 휴대폰에 있는 QR 코드를 스캔하세요.

git과 에이전트 CLI가 하나 이상 필요합니다. Duolo가 Claude Code와 Codex를 대신 설치하고 Claude나 ChatGPT 계정으로 로그인시켜 줄 수 있습니다. 설치 옵션, 모든 패키지, 서버용 명령줄 전용 설치, 소스에서 빌드하기는 [가이드](docs/guide.md#install)(영어)에 있습니다.

## 빠른 시작

1. **프로젝트 추가**(`⌘O`): 폴더를 열거나, GitHub에서 클론하거나, Duolo가 컴퓨터에서 찾은 저장소를 고릅니다.
2. **작업 설명**(`⌘N`): 원하는 것을 입력하거나 말하고 Enter를 누릅니다. Duolo가 브랜치와 worktree를 만들고 에이전트를 시작합니다. Duolo Bot에게 말하면 작업 시작까지 맡아 줍니다.
3. **리뷰**(`⌘⇧R`): 다른 에이전트가 변경을 리뷰하고, 여러분이 지적 사항을 돌려보냅니다. 그다음 변경 사항을 열어 브랜치를 병합하거나 풀 리퀘스트를 만듭니다.

명령줄에서:

```sh
cd ~/code/shop
duolo                                            # 이 저장소로 Duolo 열기
duolo new "주문을 CSV로 내보내기, 날짜로 필터"   # 앱을 열지 않고 작업 만들기
duolo new --issue 123                            # GitHub 이슈 #123으로 작업 만들기
duolo review 3 -r codex                          # Codex에게 작업 3 리뷰 맡기기
duolo handoff 3 --to gemini --fork               # Gemini가 새 작업에서 시도, 작업 3은 계속 진행
duolo pr 3                                       # 작업 3의 브랜치를 푸시하고 풀 리퀘스트 열기
duolo tui                                        # 터미널 UI, SSH에서 편리
```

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

[MIT](LICENSE). Claude와 Claude Code는 Anthropic의 상표이고, Codex는 OpenAI의 상표입니다. Duolo는 독립 프로젝트이며 두 회사, 그리고 Orca나 T3 Code와 아무런 제휴 관계가 없습니다.
