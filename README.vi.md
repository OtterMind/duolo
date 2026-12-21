<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Mọi agent lập trình trên máy tính của bạn, điều khiển từ một nơi.</b><br>Mọi agent CLI và mọi agent ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot và những agent khác, chạy song song, với các gói đăng ký bạn đang trả tiền.<br>Một agent viết, một agent khác review, còn Duolo Bot giữ cho mọi tác vụ tiếp tục tiến lên.<br>Rust gốc, không phải Electron: kích thước chỉ bằng một phần bảy hoặc ít hơn, một phần ba bộ nhớ và một nửa CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Phiên bản" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Giấy phép: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=vi">Trang web</a> · <a href="#cài-đặt">Cài đặt</a> · <a href="#vì-sao-chọn-duolo">Vì sao chọn Duolo</a> · <a href="#so-sánh-duolo-với-orca-và-t3-code">So sánh Duolo với Orca và T3 Code</a> · <a href="docs/guide.md">Hướng dẫn (tiếng Anh)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <b>Tiếng Việt</b> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: các tác vụ và trạng thái ở thanh bên, Claude Code ở khung chính và bản review của Codex cho các thay đổi"></p>

Duolo là ứng dụng máy tính để chạy song song các agent lập trình. Mỗi tác vụ có nhánh git và worktree riêng, bên trong là CLI thật của agent. Một mô hình thứ hai review công việc, và một bot duy nhất có thể điều phối tất cả thay bạn. Mọi thứ chạy trên máy tính của bạn, bằng tài khoản của chính bạn. Hỗ trợ macOS, Windows và Linux, cùng ứng dụng cho [iPhone](https://apps.apple.com/vn/app/duolo/id6839929556) và [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Vì sao chọn Duolo

### Mọi agent của bạn, ở cùng một nơi

- **Mọi agent CLI và mọi agent ACP, đúng bản gốc.** Tích hợp sẵn 43 agent: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp và nhiều hơn nữa. Các agent dòng lệnh khác được thêm trong Cài đặt → Agent bằng lệnh của nó, hoặc bằng [một tệp duy nhất](docs/agents.md). Mọi agent hỗ trợ [Agent Client Protocol](https://agentclientprotocol.com) cũng được thêm ở đó, bằng lệnh hoặc một cú nhấp từ ACP Registry. Mỗi agent chạy đúng như chính nó, trong terminal riêng hoặc trong chế độ xem trò chuyện của cùng phiên.
- **Mọi tác vụ chạy song song.** Mỗi tác vụ có nhánh và worktree riêng, nên các agent không bao giờ giẫm chân nhau hay đụng vào bản làm việc của bạn. Theo dõi tối đa sáu tác vụ cùng lúc.
- **Một dòng cho biết ai đang cần bạn.** Agent tự báo trạng thái, nên Duolo không phải đoán từ màn hình. Dòng của mỗi tác vụ cho biết đang chạy, đang chờ bạn, đã xong hay thất bại, và `⌥↓` nhảy tới tác vụ tiếp theo cần bạn. Agent khởi động mà không dừng lại ở các câu hỏi tin cậy hay cập nhật.
- **Nhiều agent trong một tác vụ.** Claude viết, Codex review, và Gemini tiếp quản giữa chừng. Bạn cũng có thể tách nhánh một tác vụ để hai agent thử song song. Chuyển lại, mỗi agent tiếp tục cuộc trò chuyện của riêng mình.
- **Điều khiển từ bất cứ đâu.** Từ bàn làm việc, từ điện thoại, bằng giọng nói, từ dòng lệnh `duolo`, hoặc từ giao diện terminal qua SSH. Tất cả đều làm việc với cùng các tác vụ.

### Một agent viết, một agent khác review

Bạn không cần tự đọc từng diff. Bất kỳ agent nào cũng có thể review công việc của agent khác trong một bản sao dùng một lần có cả các thay đổi chưa commit. Các phát hiện được đánh số, từ P0 (hỏng sau khi merge) đến P2, và được gửi lại cho người viết chỉ bằng một cú nhấp. Người viết trả lời từng mục: đã sửa, hoặc không sửa và lý do. Bạn quyết định những mục bị từ chối. Vòng tiếp theo kiểm tra các bản sửa và những gì đã thay đổi kể từ đó, không mở lại những gì đã chốt. Khi hài lòng, hãy merge hoặc mở pull request ngay trong cùng cửa sổ.

### Một bot cho mọi tác vụ

Được ghim ở đầu thanh bên, Duolo Bot là nơi bạn bắt đầu. Hãy nói với nó điều bạn muốn, trên tất cả các dự án. Nó chia công việc thành các tác vụ, giữ các bước phụ thuộc nhau trong cùng một tác vụ, chọn agent, khởi động chúng và báo cho bạn trong một dòng ai nhận việc gì. Sau đó nó theo dõi: tự đặt lời nhắc, kiểm tra các tác vụ khi chúng dừng, và chỉ quay lại với bạn khi cần một quyết định. Kế hoạch lớn chờ bạn phê duyệt. Merge, push, pull request và cài plugin luôn chờ, và quy tắc này được thực thi bằng mã, không phó mặc cho bot. Nó ghi nhớ cách bạn thích làm việc trong một tệp `memory.md` bạn có thể sửa, và trên điện thoại, đó là màn hình đầu tiên bạn thấy.

### Đủ nhẹ để luôn bật

Duolo là lõi Rust trong vỏ Tauri dùng WebView sẵn có của hệ thống, còn ứng dụng điện thoại là Swift và Kotlin gốc. Nhờ đó kích thước chỉ bằng một phần nhỏ các công cụ xây dựng trên Electron và React Native: tải về 33 MB trên Mac và 12 MB trên Windows, 10,5 MB trên iPhone và 4,5 MB trên Android. Với mười tác vụ Claude Code đang mở, nó dùng 160–370 MB bộ nhớ, bằng một phần ba đến một phần sáu so với Orca cho cùng các tác vụ, và khoảng một nửa CPU. Tác vụ nhàn rỗi gần như không tốn gì. Khi cửa sổ bị ẩn, hoạt ảnh, bộ hẹn giờ và cập nhật màn hình đều dừng, và thay đổi của một tác vụ chỉ được đếm lại khi có thứ gì đó có thể đã thay đổi chúng, nên CPU và GPU dành cho agent của bạn. Các kiểm tra nền, như tìm thư mục tác vụ có kết quả build chiếm ổ đĩa, là mã thông thường và không tốn token.

### Và hơn thế nữa

- **Nhập giọng nói hiểu mã của bạn.** Nhấn `⌥Space` và nói. Bộ nhận dạng biết tên tệp và tên trong mã của tác vụ, và ghép lại những tên được nói rời từng phần ("use state" → `useState`). Dùng được cả trên điện thoại.
- **Không dừng ở giới hạn sử dụng.** Đăng nhập nhiều tài khoản Claude hoặc ChatGPT. Khi một tài khoản hết hạn mức, tác vụ chuyển sang tài khoản tiếp theo và tiếp tục cùng cuộc trò chuyện.
- **Không mất gì cả.** Đóng một tác vụ sẽ commit các thay đổi chưa commit vào nhánh của nó trước. Merge không bao giờ đụng vào bản làm việc của bạn nếu việc đó có thể làm mất thứ gì.
- **Điện thoại của bạn, mã hóa đầu cuối.** Theo dõi tác vụ, trả lời agent, tạo tác vụ mới và mở trang của máy chủ phát triển. Máy chủ Duolo chỉ chuyển tiếp những tin nhắn mà nó không đọc được.
- **Tự động hóa.** Chạy việc theo lịch. Bạn cũng có thể chỉ cần nói với agent "mỗi ngày làm việc lúc 9 giờ, …".
- **14 ngôn ngữ** trong ứng dụng, dòng lệnh, giao diện terminal và ứng dụng điện thoại.

Mọi tính năng, phím tắt và cài đặt đều có trong [Hướng dẫn](docs/guide.md) (tiếng Anh).

## So sánh Duolo với Orca và T3 Code

[Orca](https://github.com/stablyai/orca) và [T3 Code](https://github.com/pingdotgg/t3code) là những công cụ mã nguồn mở tốt, và chuyển đổi rất ít tốn kém. Cả ba đều chạy CLI thật của agent bằng gói đăng ký của bạn, trong git worktree, và đều có ứng dụng điện thoại. Duolo có thể dùng các tài khoản bạn đã đăng nhập trong Orca, và bạn có thể giữ cả hai trong lúc dùng thử. Duolo vượt trội ở chỗ: kích thước chỉ bằng một phần nhỏ của chúng, dùng một phần ba bộ nhớ và một nửa CPU, và làm thay bạn nhiều việc hơn xung quanh các agent.

### Kích thước chỉ bằng một phần nhỏ

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Tải về, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Tải về, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Sau khi cài trên Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| Ứng dụng iPhone | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| Ứng dụng Android | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| Ứng dụng máy tính xây dựng trên | Rust và WebView hệ thống | Electron | Electron |
| Ứng dụng điện thoại xây dựng trên | Swift và Kotlin gốc | React Native | React Native |

Vì sao chênh lệch lớn: một ứng dụng Electron mang theo bản Chromium và Node.js riêng và chạy cửa sổ bên trong chúng. Lõi của Duolo là Rust, và cửa sổ dùng WebView mà hệ thống đã có (WebKit trên macOS và Linux, WebView2 trên Windows). Trên điện thoại, một ứng dụng React Native mang theo engine JavaScript, runtime React Native và các module gốc, và trên Android còn một bản các phần gốc cho mỗi loại trong bốn loại CPU; ứng dụng của Duolo chỉ là Swift và Kotlin thuần.

### Ít bộ nhớ và CPU hơn khi chạy

So với Orca trên cùng một máy Mac, với cùng các tác vụ Claude Code (chúng tôi chưa đo T3 Code):

| | Duolo | Orca |
|---|---|---|
| Bộ nhớ, 10–16 tác vụ | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, tác vụ nhàn rỗi, trung bình | **1,3%** | 2,6% (2×) |
| CPU, ba agent đang làm việc | **3,5%** | 9,9% (2,8×) |
| GPU, tác vụ nhàn rỗi | **0%** | 0–1% |
| Từ lúc mở đến khi thấy tác vụ trên màn hình | **1,0 giây** | 1,6 giây |

Duolo im lặng khi không có gì thay đổi: nó cập nhật cửa sổ khi agent ghi ra hoặc trạng thái tác vụ thay đổi, không theo nhịp cố định, và chỉ đếm lại thay đổi của tác vụ khi có thứ gì đó có thể đã thay đổi chúng.

### Nền tảng như nhau, và nhiều hơn thế

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Nền tảng** | | | |
| CLI thật của agent, với gói đăng ký của bạn | ✓ | ✓ | ✓ |
| Mỗi tác vụ một git worktree, tác vụ chạy song song | ✓ | ✓ | ✓ |
| Nhiều agent, và chỗ cho agent của bạn | ✓ mọi agent CLI và mọi agent ACP (43 tích hợp sẵn) | ✓ mọi agent CLI | ✓ mọi agent ACP |
| Diff, merge và pull request | ✓ | ✓ | ✓ |
| Ứng dụng điện thoại | ✓ gốc | ✓ | ✓ |
| **Nơi Duolo làm nhiều hơn** | | | |
| Một mô hình thứ hai review thay đổi, phát hiện được gửi lại bằng một cú nhấp | ✓ theo vòng, đến khi chốt xong | Bạn tự xem diff và bình luận từng dòng | Bạn tự xem diff |
| Một bot điều phối tác vụ trên mọi dự án | ✓ theo dõi, hỏi trước khi bất cứ thứ gì rời khỏi máy tính của bạn | Một agent điều phối chia việc cho các agent khác | – |
| Nhập giọng nói biết tên trong mã của tác vụ | ✓ tự động | Đọc chính tả với bộ từ vựng bạn tự duy trì | – |
| Giao tác vụ cho agent khác giữa chừng, kèm cuộc trò chuyện | ✓ trong cùng thư mục, hoặc tách nhánh chạy song song | – | ✓ đổi mô hình trong một luồng |
| Tài khoản tiếp theo khi chạm giới hạn, cùng cuộc trò chuyện | ✓ | Theo dõi mức dùng và chuyển tài khoản | – |
| Chế độ xem terminal và trò chuyện của cùng phiên | ✓ | ✓ | – |
| Tự động hóa theo lịch | ✓ | ✓ | – |
| Giao diện terminal và dòng lệnh | ✓ | Dòng lệnh | – |
| **Nơi họ làm nhiều hơn** | | | |
| Agent trên máy từ xa | – | Máy SSH, máy chủ từ xa, máy ảo đám mây | Mạng cục bộ, Tailscale, T3 Connect |
| Bot trong Slack, GitHub và Linear | – | ✓ | – |
| Ứng dụng web | – | – | ✓ |

Kích thước tải về là của Duolo 0.2.30 (một bản Mac chung cho Apple silicon và Intel), Orca 1.4.309 và T3 Code 0.1.16 (bản Mac cho Apple silicon). Kích thước sau khi cài là Duolo 0.2.32, Orca 1.4.301 và T3 Code 0.1.16 trên máy Mac Apple silicon. Bộ nhớ, CPU, GPU và thời gian khởi động được đo trên máy Mac Apple silicon bằng [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 so với Orca 1.4.301, mỗi ứng dụng được khởi động mới với thư mục dữ liệu trống và mười tác vụ Claude Code đã trả lời một tin nhắn. Mỗi con số là 60 giây của các tiến trình riêng của ứng dụng và các lệnh git nó chạy, không tính agent, với cửa sổ ở phía trước, bị che hoặc bị ẩn. Bộ nhớ của Duolo là 160 MB khi không mở tác vụ nào và 320–370 MB khi terminal của một tác vụ hiện trên màn hình (16 tác vụ); của Orca giữ ở 940–1.060 MB dù cửa sổ hiển thị gì. CPU nhàn rỗi là trung bình mười phút của Duolo (hầu hết các phút 0,3–0,5%, khoảng 4% trong phút nó đếm lại thay đổi) và năm phút của Orca (hầu hết các phút 1,3–2,2%, tối đa 6,7%). "Đang làm việc" là ba agent, mỗi agent chạy một lệnh in một dòng mỗi giây, với cửa sổ bị ẩn. Thời gian khởi động là trung vị của năm lần mở; agent khởi động lúc đó cũng chờ các biến của login shell, như trong terminal. Kích thước điện thoại là kích thước trên App Store và APK đa năng trên GitHub (Google Play chỉ tải phần phù hợp với điện thoại của bạn, phần này nhỏ hơn với các ứng dụng React Native). Tính năng được lấy từ README và trang web của từng dự án vào tháng 12 năm 2026; "–" nghĩa là chúng tôi không tìm thấy ở đó. Các dự án thay đổi nhanh, hãy xem trang của họ để có thông tin mới nhất.

## Cài đặt

**macOS và Linux**, trong terminal:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, trong PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

Script chọn bản phù hợp với hệ thống của bạn, kiểm tra nó, cài ứng dụng và đưa lệnh `duolo` vào PATH. Bạn cũng có thể tải một gói (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) từ [bản phát hành mới nhất](https://github.com/OtterMind/duolo/releases/latest). Duolo tự cập nhật.

**Điện thoại:** tải Duolo từ [App Store](https://apps.apple.com/vn/app/duolo/id6839929556) hoặc [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (hoặc tệp `.apk` trong bản phát hành mới nhất), rồi quét mã QR trong Cài đặt → Điện thoại trên máy tính.

Bạn cũng cần git và ít nhất một CLI agent. Duolo có thể cài Claude Code và Codex cho bạn và đăng nhập bằng tài khoản Claude hoặc ChatGPT. Các tùy chọn cài đặt, mọi gói, cài chỉ dòng lệnh cho máy chủ và build từ mã nguồn có trong [Hướng dẫn](docs/guide.md#install) (tiếng Anh).

## Bắt đầu nhanh

1. **Thêm dự án** (`⌘O`): mở một thư mục, clone từ GitHub hoặc chọn một kho mà Duolo tìm thấy trên máy tính của bạn.
2. **Mô tả tác vụ** (`⌘N`): gõ hoặc nói điều bạn muốn rồi nhấn Enter. Duolo tạo nhánh và worktree rồi khởi động agent. Hoặc nói với Duolo Bot, nó sẽ khởi động các tác vụ thay bạn.
3. **Review** (`⌘⇧R`): một agent thứ hai review thay đổi và bạn gửi lại các phát hiện. Sau đó mở Thay đổi để merge nhánh hoặc tạo pull request.

Từ dòng lệnh:

```sh
cd ~/code/shop
duolo                                                     # mở Duolo với kho này
duolo new "Xuất đơn hàng ra CSV, lọc theo ngày"           # tạo tác vụ mà không mở ứng dụng
duolo new --issue 123                                     # tạo tác vụ từ GitHub issue #123
duolo review 3 -r codex                                   # nhờ Codex review tác vụ 3
duolo handoff 3 --to gemini --fork                        # Gemini thử trong một tác vụ mới; tác vụ 3 vẫn tiếp tục
duolo pr 3                                                # push nhánh của tác vụ 3 và mở pull request
duolo tui                                                 # giao diện terminal, tiện khi dùng SSH
```

## Đóng góp

Rất hoan nghênh issue và pull request. Cách tổ chức mã có trong [docs/architecture.md](docs/architecture.md) (tiếng Trung). Trước khi gửi, hãy chạy:

```sh
(cd app && pnpm build)          # kiểm tra kiểu và tệp ngôn ngữ
(cd app && pnpm test)           # kiểm thử bố cục chạy trong WebKit: chạy pnpm exec playwright install webkit một lần
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # nếu bạn sửa máy chủ; chạy docker compose up -d trước
```

Quy ước có trong [AGENTS.md](AGENTS.md): mọi văn bản người dùng nhìn thấy phải có đủ 14 ngôn ngữ, và ứng dụng máy tính phải chạy được trên cả ba hệ điều hành.

## Giấy phép

[MIT](LICENSE). Claude và Claude Code là nhãn hiệu của Anthropic, còn Codex là nhãn hiệu của OpenAI. Duolo là một dự án độc lập, không liên kết với hai công ty này, cũng như với Orca hay T3 Code.
