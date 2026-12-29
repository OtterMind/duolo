<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Mọi agent lập trình trên máy tính của bạn, điều khiển từ một nơi.</b><br>Mọi agent CLI và mọi agent ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot và những agent khác, chạy song song, với các gói đăng ký bạn đang trả tiền.<br>Một agent viết, một agent khác review, còn Duolo Bot giữ cho mọi tác vụ tiếp tục tiến lên.<br>Rust gốc, không phải Electron: kích thước chỉ bằng một phần bảy hoặc ít hơn, một phần ba bộ nhớ và một nửa CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Phiên bản" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Giấy phép: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=vi">Trang web</a> · <a href="#cài-đặt">Cài đặt</a> · <a href="#vì-sao-chọn-duolo">Vì sao chọn Duolo</a> · <a href="#so-sánh-duolo-với-orca">So sánh Duolo với Orca</a> · <a href="docs/guide.md">Hướng dẫn (tiếng Anh)</a> · <a href="#cộng-đồng">Cộng đồng</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <b>Tiếng Việt</b> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Toàn bộ cửa sổ Duolo: bốn tác vụ cạnh nhau, Claude Code đang viết, Codex đang chờ bạn phê duyệt, thay đổi của Gemini CLI đang được review và một bản review của Claude Code tìm ra hai vấn đề"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot trên iPhone: bạn nói việc cần làm, nó cho bạn biết những gì đang chờ bạn">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo trên iPhone: tác vụ của mọi dự án, hai trong số đó đang chờ bạn">
</p>

Duolo là ứng dụng máy tính để chạy song song các agent lập trình. Mỗi tác vụ có nhánh git và worktree riêng, bên trong là CLI thật của agent. Một mô hình thứ hai review công việc, và một bot duy nhất có thể điều phối tất cả thay bạn. Mọi thứ chạy trên máy tính hoặc máy chủ của chính bạn, bằng tài khoản của chính bạn. Hỗ trợ macOS, Windows và Linux, cùng ứng dụng cho [iPhone](https://apps.apple.com/vn/app/duolo/id6839929556) và [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Nguyên tắc thiết kế

- **Dùng thì đơn giản, bên trong thì không.** Ba khung: tác vụ, agent, bản review và thay đổi của nó. Không có hướng dẫn dạo quanh, không có cửa sổ bật lên phải đóng. Công việc ẩn sau một nút bấm: các câu hỏi tin cậy và cập nhật được trả lời trước, trạng thái do agent tự báo, merge không thể làm mất công việc của bạn, hết hạn mức thì chuyển sang tài khoản tiếp theo.
- **Lõi nhỏ, phần còn lại là plugin.** Lõi biết về tác vụ, agent, terminal và git. Cơ sở dữ liệu, cộng đồng, GitHub issue, thông báo, mức dùng token và giao diện đều là plugin trên cùng một API như của bất kỳ ai, và tắt một plugin là gỡ bỏ toàn bộ nó. Một agent chỉ là một bản khai báo, nên thêm agent mới không cần sửa lõi.
- **Agent như một đội.** Một agent viết, một agent khác review, agent thứ ba tiếp quản giữa chừng, còn Duolo Bot phân việc và theo dõi.
- **Bạn vẫn nắm quyền quyết định.** Agent chạy bằng CLI thật của chúng, nơi bạn có thể nhìn thấy và tiếp quản. Merge, push, pull request, ghi vào cơ sở dữ liệu và dọn dẹp đều chờ bạn, và điều đó được thực thi bằng mã.

## Vì sao chọn Duolo

### Mọi agent của bạn, ở cùng một nơi

- **Mọi agent CLI và mọi agent ACP, đúng bản gốc.** Tích hợp sẵn 45 agent: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp và nhiều hơn nữa. Các agent dòng lệnh khác được thêm trong Cài đặt → Agent bằng lệnh của nó, hoặc bằng [một tệp duy nhất](docs/agents.md). Mọi agent hỗ trợ [Agent Client Protocol](https://agentclientprotocol.com) cũng được thêm ở đó, bằng lệnh hoặc một cú nhấp từ ACP Registry. Mỗi agent chạy đúng như chính nó, trong terminal riêng hoặc trong chế độ xem trò chuyện của cùng phiên, với mô hình bạn chọn cho tác vụ.
- **Mọi tác vụ chạy song song.** Mỗi tác vụ có nhánh và worktree riêng, nên các agent không bao giờ giẫm chân nhau hay đụng vào bản làm việc của bạn. Theo dõi tối đa sáu tác vụ cùng lúc.
- **Tác vụ vừa với công việc.** Một tác vụ có thể sửa nhiều kho cùng lúc, tất cả trên cùng một nhánh, và merge hay mở pull request đều áp dụng cho tất cả. Tác vụ nhanh không cần dự án hay git: nó có thư mục trống riêng, và sau này bạn có thể giữ lại thành dự án.
- **Tiếp tục từ chỗ đã dừng.** Nhập một phiên bạn bắt đầu bên ngoài Duolo, từ bất kỳ agent đã cài và bất kỳ thư mục nào, và nó tiếp tục ngay tại chỗ, với lịch sử của chính nó.
- **Một dòng cho biết ai đang cần bạn.** Agent tự báo trạng thái, nên Duolo không phải đoán từ màn hình. Dòng của mỗi tác vụ cho biết đang chạy, đang chờ bạn, đã xong hay thất bại, và `⌥↓` nhảy tới tác vụ tiếp theo cần bạn. Agent khởi động mà không dừng lại ở các câu hỏi tin cậy hay cập nhật.
- **Nhiều agent trong một tác vụ.** Claude viết, Codex review, và Gemini tiếp quản giữa chừng. Bạn cũng có thể tách nhánh một tác vụ để hai agent thử song song. Chuyển lại, mỗi agent tiếp tục cuộc trò chuyện của riêng mình.
- **Điều khiển từ bất cứ đâu.** Từ bàn làm việc, từ điện thoại, từ trình duyệt, bằng giọng nói, từ dòng lệnh `duolo`, hoặc từ giao diện terminal qua SSH. Tất cả đều làm việc với cùng các tác vụ.

### Một agent viết, một agent khác review

Bạn không cần tự đọc từng diff. Bất kỳ agent nào cũng có thể review công việc của agent khác trong một bản sao dùng một lần có cả các thay đổi chưa commit. Các phát hiện được đánh số, từ P0 (hỏng sau khi merge) đến P2, và được gửi lại cho người viết chỉ bằng một cú nhấp. Người viết trả lời từng mục: đã sửa, hoặc không sửa và lý do. Bạn quyết định những mục bị từ chối. Vòng tiếp theo kiểm tra các bản sửa và những gì đã thay đổi kể từ đó, không mở lại những gì đã chốt. Khi hài lòng, hãy merge hoặc mở pull request ngay trong cùng cửa sổ.

### Một bot cho mọi tác vụ

Được ghim ở đầu thanh bên, Duolo Bot là nơi bạn bắt đầu. Hãy nói với nó điều bạn muốn, trên tất cả các dự án. Nó chia công việc thành các tác vụ, giữ các bước phụ thuộc nhau trong cùng một tác vụ, chọn agent, khởi động chúng và báo cho bạn trong một dòng ai nhận việc gì. Sau đó nó theo dõi: tự đặt lời nhắc, kiểm tra các tác vụ khi chúng dừng, và chỉ quay lại với bạn khi cần một quyết định. Kế hoạch lớn chờ bạn phê duyệt. Merge, push, pull request và cài plugin luôn chờ, và quy tắc này được thực thi bằng mã, không phó mặc cho bot. Nó chạy trên agent bạn chọn, ghi nhớ cách bạn thích làm việc trong một tệp `memory.md` bạn có thể sửa, và trên điện thoại, đó là màn hình đầu tiên bạn thấy.

### Trên máy chủ của bạn, từ bất kỳ trình duyệt nào

Agent không nhất thiết phải chạy trên laptop của bạn. Thêm một máy chủ Linux mà bạn truy cập qua SSH, và các dự án, agent, terminal của nó hiện trong ứng dụng máy tính bên cạnh những cái ở máy bạn. Đóng laptop lại, chúng vẫn làm việc. Hoặc chạy `duolo serve --web` trên máy chủ, cài trực tiếp hoặc dùng [Docker Compose](docker/compose.yml), rồi mở Duolo trong bất kỳ trình duyệt nào mà không cần cài gì ở nơi bạn đang ngồi: tạo tác vụ, trò chuyện với agent, review, merge và mở pull request. Ứng dụng máy tính và trình duyệt hiển thị cùng các tác vụ. Đây là bản của riêng bạn, chỉ dành cho bạn, và chỉ truy cập được từ chính máy chủ cho đến khi bạn mở lối vào qua SSH, Tailscale hoặc HTTPS.

### Đủ nhẹ để luôn bật

Duolo là lõi Rust trong vỏ Tauri dùng WebView sẵn có của hệ thống, còn ứng dụng điện thoại là Swift và Kotlin gốc. Nhờ đó kích thước chỉ bằng một phần nhỏ các công cụ xây dựng trên Electron và React Native: tải về 33 MB trên Mac và 12 MB trên Windows, 10,5 MB trên iPhone và 4,5 MB trên Android. Với mười tác vụ Claude Code đang mở, nó dùng 160–370 MB bộ nhớ, bằng một phần ba đến một phần sáu so với Orca cho cùng các tác vụ, và khoảng một nửa CPU. Tác vụ nhàn rỗi gần như không tốn gì. Khi cửa sổ bị ẩn, hoạt ảnh, bộ hẹn giờ và cập nhật màn hình đều dừng, và thay đổi của một tác vụ chỉ được đếm lại khi có thứ gì đó có thể đã thay đổi chúng, nên CPU và GPU dành cho agent của bạn. Các kiểm tra nền, như tìm thư mục tác vụ có kết quả build chiếm ổ đĩa, là mã thông thường và không tốn token.

### Và hơn thế nữa

- **GitHub và GitLab, từ issue đến merge.** Bắt đầu tác vụ từ một issue, hoặc từ một pull request hay merge request đang mở. Theo dõi kiểm tra và bình luận ngay bên cạnh tác vụ, gửi kiểm tra bị lỗi và góp ý cho agent, rồi merge khi đã sẵn sàng. GitLab tự lưu trữ cũng dùng được.
- **Đổi hướng giữa chừng.** Trong chế độ chat, bạn có thể viết tiếp khi agent đang làm việc; Claude Code và Codex đọc ngay. Với hai agent này, bạn còn có thể quay lại một tin nhắn trước đó và đưa cả các tệp trở lại cùng lúc.
- **Nhập giọng nói hiểu mã của bạn.** Nhấn `⌥Space` và nói. Bộ nhận dạng biết tên tệp và tên trong mã của tác vụ, và ghép lại những tên được nói rời từng phần ("use state" → `useState`). Dùng được cả trên điện thoại.
- **Chỉ cho agent đúng thứ bạn muốn nói.** Gõ `@` trong cuộc trò chuyện, hoặc nhấn `⌘⇧U` trong terminal, để đính kèm một tệp, các thay đổi của tác vụ, một nhánh, một bảng hoặc các dòng bạn chọn từ một truy vấn. Agent nhận được thứ bạn chọn dưới dạng dữ liệu, và không gì được gửi đi cho đến khi bạn gửi.
- **Agent đọc được cơ sở dữ liệu của bạn.** Thêm vào dự án kết nối đến bất kỳ loại nào trong 20 cơ sở dữ liệu được hỗ trợ (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng và nhiều loại khác), qua máy chủ trung gian SSH nếu cần, rồi quyết định cho từng tác vụ: chỉ đọc, xác nhận mỗi lần ghi, hoặc đọc và ghi. Agent sẽ hỏi khi cần thêm quyền, và bên cạnh tác vụ bạn thấy mọi truy vấn nó đã chạy, với kết quả dạng bảng hoặc biểu đồ. Mật khẩu được lưu trong kho thông tin xác thực của hệ thống.
- **Tệp và ghi chú bên cạnh tác vụ.** Mở, sửa và tìm trong tệp với tô màu cú pháp, xem trước Markdown và HTML, và giữ ghi chú để chuyển cho agent.
- **Plugin.** Cài từ danh mục, hoặc nhờ Duolo Bot làm một cái cho bạn. Plugin chạy mã sẽ tắt cho đến khi bạn đồng ý với những gì nó được phép làm.
- **Không dừng ở giới hạn sử dụng.** Đăng nhập nhiều tài khoản Claude hoặc ChatGPT. Khi một tài khoản hết hạn mức, tác vụ chuyển sang tài khoản tiếp theo và tiếp tục cùng cuộc trò chuyện.
- **Biết token đi đâu.** Một trang cho thấy số token agent của bạn đã dùng trong một ngày, một tuần hoặc tối đa 90 ngày, theo từng agent và mô hình, tính cả các phiên chạy bên ngoài Duolo.
- **Không mất gì cả.** Đóng một tác vụ sẽ commit các thay đổi chưa commit vào nhánh của nó trước. Merge không bao giờ đụng vào bản làm việc của bạn nếu việc đó có thể làm mất thứ gì.
- **Điện thoại của bạn, mã hóa đầu cuối.** Theo dõi tác vụ, trả lời agent, tạo tác vụ mới, merge hoặc mở pull request, và mở trang của máy chủ phát triển. Xem terminal của bất kỳ agent nào đúng như trên máy tính và gõ trực tiếp vào đó. Máy chủ Duolo chỉ chuyển tiếp những tin nhắn mà nó không đọc được.
- **Tự động hóa.** Chạy việc theo lịch. Bạn cũng có thể chỉ cần nói với agent "mỗi ngày làm việc lúc 9 giờ, …".
- **14 ngôn ngữ** trong ứng dụng, dòng lệnh, giao diện terminal và ứng dụng điện thoại.

Mọi tính năng, phím tắt và cài đặt đều có trong [Hướng dẫn](docs/guide.md) (tiếng Anh).

## So sánh Duolo với Orca

**Mọi việc bạn dùng Orca để làm, với dung lượng tải về chỉ bằng một phần tám, một phần ba bộ nhớ và một nửa CPU, kèm sẵn review, chuyển giao và bot.**

Cả hai đều chạy CLI thật của agent bằng gói đăng ký của bạn, mỗi tác vụ một git worktree, có diff, merge, pull request, ứng dụng điện thoại, tự động hóa, cùng chế độ xem terminal và trò chuyện. Duolo có thể dùng các tài khoản bạn đã đăng nhập trong Orca, nên bạn có thể giữ cả hai trong lúc dùng thử.

### Kích thước và tốc độ

| | Duolo | Orca |
|---|---|---|
| Xây dựng trên | Rust và WebView hệ thống | Electron |
| Tải về, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Sau khi cài trên Mac | **75 MB** | 650 MB |
| Ứng dụng điện thoại, iPhone / Android | **10,5 MB / 4,5 MB**, Swift và Kotlin gốc | 37,6 MB / 127 MB, React Native |
| Bộ nhớ, 10–16 tác vụ | **160–370 MB** | 940–1.060 MB |
| CPU, tác vụ nhàn rỗi / ba agent đang làm việc | **1,3% / 3,5%** | 2,6% / 9,9% |
| Từ lúc mở đến khi thấy tác vụ trên màn hình | **1,0 giây** | 1,6 giây |

Một ứng dụng Electron mang theo Chromium và Node.js riêng; cửa sổ của Duolo dùng WebView mà hệ thống đã có. Nó cũng không làm gì khi không có gì thay đổi: cửa sổ chỉ cập nhật khi agent ghi ra hoặc trạng thái tác vụ thay đổi, và mọi thứ dừng lại khi cửa sổ bị ẩn.

### Điểm khác biệt

| | Duolo | Orca |
|---|---|---|
| Một mô hình thứ hai review, phát hiện được gửi lại bằng một cú nhấp | ✓ theo vòng, đến khi chốt xong | Bạn tự xem diff |
| Giao tác vụ cho agent khác giữa chừng, kèm cuộc trò chuyện | ✓ | – |
| Tài khoản tiếp theo khi chạm giới hạn, cùng cuộc trò chuyện | ✓ tự động | Bạn tự chuyển tài khoản |
| Một bot điều phối tác vụ trên mọi dự án | ✓ theo dõi, hỏi trước khi bất cứ thứ gì rời khỏi máy tính của bạn | Một agent điều phối chia việc cho các agent khác |
| Agent truy vấn cơ sở dữ liệu, phân quyền theo tác vụ | ✓ | – |
| Kiểm tra hằng ngày các thư mục tác vụ lãng phí ổ đĩa | ✓ không tốn token | – |
| Nhập giọng nói biết tên trong mã của tác vụ | ✓ tự động | Đọc chính tả với bộ từ vựng bạn tự duy trì |
| Giao diện terminal qua SSH | ✓ | – |
| Agent trên máy từ xa | ✓ máy chủ SSH | ✓ máy SSH, máy chủ từ xa, máy ảo đám mây |
| Trong trình duyệt, từ máy chủ của bạn | ✓ cài trực tiếp hoặc dùng Docker Compose | ✓ `orca serve` |
| Bot trong Slack, GitHub và Linear | – | ✓ |

Đo trên máy Mac Apple silicon bằng [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 so với Orca 1.4.301, mỗi bên mười tác vụ Claude Code, tính các tiến trình riêng của ứng dụng và các lệnh git nó chạy, không tính agent. Kích thước tải về là của Duolo 0.2.30 và Orca 1.4.309; kích thước điện thoại là kích thước trên App Store và APK đa năng. Tính năng của Orca được lấy từ README và trang web của nó vào tháng 12 năm 2026; "–" nghĩa là chúng tôi không tìm thấy ở đó.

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

**Điện thoại:** quét mã QR tải về trong Cài đặt → Điện thoại trên máy tính, hoặc tải Duolo từ [App Store](https://apps.apple.com/vn/app/duolo/id6839929556) hay [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (hoặc tệp `.apk` trong bản phát hành mới nhất). Sau đó ghép đôi bằng mã QR ở cùng chỗ.

**Trên máy chủ Linux, để dùng từ trình duyệt:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # chạy cho đến khi bạn dừng
duolo web link      # ở một terminal khác: in ra liên kết để đăng nhập trình duyệt
```

Nó lắng nghe ở `127.0.0.1:7420` của máy chủ. Cách truy cập từ nơi khác, systemd và Docker có trong [Hướng dẫn](docs/guide.md#duolo-in-a-browser) (tiếng Anh).

Bạn cũng cần git và ít nhất một CLI agent. Duolo có thể cài Claude Code và Codex cho bạn và đăng nhập bằng tài khoản Claude hoặc ChatGPT. Các tùy chọn cài đặt, mọi gói, cài chỉ dòng lệnh cho máy chủ và build từ mã nguồn có trong [Hướng dẫn](docs/guide.md#install) (tiếng Anh).

## Bắt đầu nhanh

1. **Thêm dự án** (`⌘O`): mở một thư mục, clone một hoặc nhiều kho từ GitHub hoặc GitLab, hoặc chọn một kho mà Duolo tìm thấy trên máy tính của bạn. Với việc làm một lần không cần dự án, nhấn `⌘⌥N` để tạo tác vụ nhanh.
2. **Mô tả tác vụ** (`⌘N`): gõ hoặc nói điều bạn muốn rồi nhấn Enter. Duolo tạo nhánh và worktree rồi khởi động agent. Hoặc nói với Duolo Bot, nó sẽ khởi động các tác vụ thay bạn.
3. **Review** (`⌘⇧R`): một agent thứ hai review thay đổi và bạn gửi lại các phát hiện. Sau đó mở Thay đổi để merge nhánh hoặc tạo pull request.

Từ dòng lệnh:

```sh
cd ~/code/shop
duolo                                                  # mở Duolo với kho này
duolo new "Xuất đơn hàng ra CSV, lọc theo ngày"        # tạo tác vụ mà không mở ứng dụng
duolo new --issue 123                                  # tạo tác vụ từ issue #123 trên GitHub hoặc GitLab
duolo new --repo api --repo web "Đổi tên userId"       # một tác vụ trên hai kho
duolo new --no-project "Chuyển các tệp CSV này sang JSON"   # tác vụ nhanh, không dự án, không git
duolo review 3 -r codex                                # nhờ Codex review tác vụ 3
duolo handoff 3 --to gemini --fork                     # Gemini thử trong một tác vụ mới; tác vụ 3 vẫn tiếp tục
duolo pr 3                                             # push nhánh của tác vụ 3 và mở pull request
duolo tui                                              # giao diện terminal, tiện khi dùng SSH
duolo serve --web                                      # dùng Duolo trong trình duyệt, từ máy chủ của bạn
```

## Cộng đồng

- **Ngay trong ứng dụng.** Nút hình người ở đầu thanh bên mở cộng đồng Duolo ngay cạnh các tác vụ của bạn. Báo lỗi, đề xuất tính năng và nhận câu trả lời ở đó, không phải rời khỏi công việc.
- **Nhóm WeChat** (tiếng Trung). Để dùng thử bản mới trước tiên và cùng quyết định việc tiếp theo, hãy quét mã bằng WeChat. Mã nhóm có hiệu lực bảy ngày; nếu mã này đã hết hạn, bạn có thể tìm chúng tôi trong cộng đồng trong ứng dụng.
- **GitHub.** Chúng tôi cũng đọc các [issue](https://github.com/OtterMind/duolo/issues).

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Mã QR nhóm WeChat của Duolo"></p>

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

[MIT](LICENSE). Claude và Claude Code là nhãn hiệu của Anthropic, còn Codex là nhãn hiệu của OpenAI. Duolo là một dự án độc lập, không liên kết với hai công ty này, cũng như với Orca.
