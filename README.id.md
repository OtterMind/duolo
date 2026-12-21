<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Semua agen coding di komputer Anda, dikendalikan dari satu tempat.</b><br>Agen CLI apa pun dan agen ACP apa pun: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, dan lainnya, berdampingan, dengan langganan yang sudah Anda bayar.<br>Satu menulis, satu lagi meninjau, dan Duolo Bot membuat setiap tugas terus berjalan.<br>Rust native, bukan Electron: ukurannya sepertujuh atau kurang, sepertiga memori, dan separuh CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Rilis" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lisensi: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=id">Situs web</a> · <a href="#instalasi">Instalasi</a> · <a href="#mengapa-duolo">Mengapa Duolo</a> · <a href="#duolo-dibandingkan-dengan-orca-dan-t3-code">Duolo dibandingkan dengan Orca dan T3 Code</a> · <a href="docs/guide.md">Panduan (bahasa Inggris)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <b>Bahasa Indonesia</b></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: tugas-tugas beserta statusnya di bilah samping, Claude Code di panel utama, dan tinjauan Codex atas perubahannya"></p>

Duolo adalah aplikasi desktop untuk menjalankan agen coding secara paralel. Setiap tugas mendapat branch git dan worktree sendiri, dengan CLI asli agen di dalamnya. Model kedua meninjau hasil kerjanya, dan satu bot bisa menjalankan semuanya untuk Anda. Semuanya berjalan di komputer Anda, dengan akun Anda sendiri. macOS, Windows, dan Linux, plus aplikasi untuk [iPhone](https://apps.apple.com/id/app/duolo/id6839929556) dan [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Mengapa Duolo

### Semua agen Anda, di satu tempat

- **Agen CLI apa pun dan agen ACP apa pun, yang asli.** 43 agen sudah tersedia: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp, dan lainnya. Agen baris perintah lain ditambahkan di Pengaturan → Agen dengan perintahnya, atau dengan [satu file](docs/agents.md). Agen apa pun yang mendukung [Agent Client Protocol](https://agentclientprotocol.com) juga ditambahkan di sana, dengan perintahnya atau sekali klik dari ACP Registry. Masing-masing berjalan sebagai dirinya sendiri, di terminalnya sendiri atau di tampilan obrolan dari sesi yang sama.
- **Semua tugas berdampingan.** Setiap tugas punya branch dan worktree sendiri, jadi agen tidak pernah saling mengganggu atau menyentuh salinan kerja Anda. Pantau hingga enam sekaligus.
- **Satu baris memberi tahu siapa yang menunggu Anda.** Agen melaporkan statusnya sendiri, jadi Duolo tidak perlu menebak dari layar. Baris setiap tugas menunjukkan berjalan, menunggu Anda, selesai, atau gagal, dan `⌥↓` melompat ke tugas berikutnya yang membutuhkan Anda. Agen dimulai tanpa berhenti di pertanyaan kepercayaan atau pembaruan.
- **Beberapa agen dalam satu tugas.** Claude menulis, Codex meninjau, dan Gemini mengambil alih di tengah jalan. Anda juga bisa mencabangkan tugas agar dua agen mencobanya secara paralel. Beralih kembali dan setiap agen melanjutkan percakapannya sendiri.
- **Kendalikan dari mana saja.** Dari meja Anda, dari ponsel, dengan suara, dari baris perintah `duolo`, atau dari antarmuka terminal lewat SSH. Semuanya bekerja dengan tugas yang sama.

### Satu menulis, satu lagi meninjau

Anda tidak perlu membaca setiap diff sendiri. Agen mana pun bisa meninjau pekerjaan agen lain di salinan sekali pakai yang mencakup perubahan yang belum di-commit. Temuan diberi nomor, dari P0 (rusak setelah di-merge) hingga P2, dan dikembalikan ke penulis dengan sekali klik. Penulis menjawab masing-masing: sudah diperbaiki, atau tidak diubah dan alasannya. Anda memutuskan yang ditolaknya. Putaran berikutnya memeriksa perbaikan dan apa yang berubah sejak itu, tanpa membuka kembali yang sudah beres. Jika sudah puas, merge atau buka pull request dari jendela yang sama.

### Satu bot untuk semua tugas Anda

Disematkan di bagian atas bilah samping, Duolo Bot adalah tempat Anda memulai. Katakan apa yang Anda inginkan, di semua proyek Anda. Bot membagi pekerjaan menjadi tugas, menjaga langkah yang saling bergantung dalam satu tugas, memilih agen dan memulainya, lalu memberi tahu dalam satu baris siapa mendapat apa. Setelah itu ia menindaklanjuti: memasang pengingat untuk dirinya sendiri, memeriksa tugas saat berhenti, dan hanya kembali kepada Anda ketika ada keputusan yang diperlukan. Rencana besar menunggu persetujuan Anda. Merge, push, pull request, dan pemasangan plugin selalu menunggu, dan aturan ini ditegakkan oleh kode, bukan diserahkan kepada bot. Ia mengingat cara kerja yang Anda sukai di `memory.md` yang bisa Anda edit, dan di ponsel, itulah layar pertama yang Anda lihat.

### Cukup ringan untuk dibiarkan menyala

Duolo adalah inti Rust dalam cangkang Tauri yang memakai WebView bawaan sistem, dan aplikasi ponselnya adalah Swift dan Kotlin native. Karena itu ukurannya hanya sebagian kecil dari alat yang dibangun dengan Electron dan React Native: unduhan 33 MB di Mac dan 12 MB di Windows, 10,5 MB di iPhone, dan 4,5 MB di Android. Dengan sepuluh tugas Claude Code terbuka, ia memakai 160–370 MB memori, sepertiga hingga seperenam dari yang dipakai Orca untuk tugas yang sama, dan sekitar separuh CPU-nya. Tugas yang menganggur hampir tidak memakan apa-apa. Saat jendela disembunyikan, animasi, pengatur waktu, dan pembaruan layar berhenti, dan perubahan sebuah tugas hanya dihitung ulang ketika sesuatu mungkin telah mengubahnya, sehingga CPU dan GPU tersedia untuk agen Anda. Pemeriksaan latar belakang, seperti mencari folder tugas yang hasil build-nya memakan ruang disk, adalah kode biasa dan tidak memakai token.

### Dan masih banyak lagi

- **Suara yang memahami kode Anda.** Tekan `⌥Space` dan bicara. Pengenalan suara mengetahui nama file dan nama dalam kode tugas, dan menyatukan nama yang diucapkan terpisah-pisah ("use state" → `useState`). Juga berfungsi di ponsel.
- **Tidak berhenti di batas penggunaan.** Masuk ke beberapa akun Claude atau ChatGPT. Ketika satu habis, tugas pindah ke akun berikutnya dan melanjutkan percakapan yang sama.
- **Tidak ada yang hilang.** Menutup tugas akan meng-commit perubahan yang belum di-commit ke branch-nya terlebih dahulu. Merge tidak pernah menyentuh salinan kerja Anda jika hal itu bisa menghilangkan sesuatu.
- **Ponsel Anda, terenkripsi end-to-end.** Pantau tugas, jawab agen, mulai tugas baru, dan buka halaman server pengembangan Anda. Server Duolo hanya meneruskan pesan yang tidak bisa dibacanya.
- **Otomatisasi.** Jalankan sesuatu sesuai jadwal. Anda juga cukup bilang ke agen "setiap hari kerja jam 9, …".
- **14 bahasa** di aplikasi, baris perintah, antarmuka terminal, dan aplikasi ponsel.

Semua fitur, pintasan, dan pengaturan ada di [Panduan](docs/guide.md) (bahasa Inggris).

## Duolo dibandingkan dengan Orca dan T3 Code

[Orca](https://github.com/stablyai/orca) dan [T3 Code](https://github.com/pingdotgg/t3code) adalah alat open source yang bagus, dan berpindah hanya butuh sedikit usaha. Ketiganya menjalankan CLI asli agen dengan langganan Anda sendiri, di git worktree, dengan aplikasi ponsel. Duolo bisa memakai akun yang sudah Anda masuki di Orca, dan Anda bisa tetap memasang keduanya selama mencoba. Di mana Duolo unggul: ukurannya hanya sebagian kecil dari mereka, memakai sepertiga memori dan separuh CPU, dan mengerjakan lebih banyak pekerjaan di sekitar agen untuk Anda.

### Sebagian kecil ukurannya

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Unduhan, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Unduhan, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Terpasang di Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| Aplikasi iPhone | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| Aplikasi Android | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| Aplikasi desktop dibangun dengan | Rust dan WebView sistem | Electron | Electron |
| Aplikasi ponsel dibangun dengan | Swift dan Kotlin native | React Native | React Native |

Mengapa selisihnya besar: aplikasi Electron membawa salinan Chromium dan Node.js sendiri dan menjalankan jendelanya di dalamnya. Inti Duolo adalah Rust, dan jendelanya memakai WebView yang sudah ada di sistem (WebKit di macOS dan Linux, WebView2 di Windows). Di ponsel, aplikasi React Native membawa mesin JavaScript, runtime React Native, dan modul native-nya, dan di Android satu salinan bagian native untuk masing-masing dari empat jenis CPU; aplikasi Duolo hanyalah Swift dan Kotlin biasa.

### Lebih hemat memori dan CPU saat berjalan

Dibandingkan dengan Orca di Mac yang sama, dengan tugas Claude Code yang sama (kami belum mengukur T3 Code):

| | Duolo | Orca |
|---|---|---|
| Memori, 10–16 tugas | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, tugas menganggur, rata-rata | **1,3%** | 2,6% (2×) |
| CPU, tiga agen bekerja | **3,5%** | 9,9% (2,8×) |
| GPU, tugas menganggur | **0%** | 0–1% |
| Dari membuka aplikasi hingga tugas tampil di layar | **1,0 dtk** | 1,6 dtk |

Duolo tetap tenang selama tidak ada yang berubah: ia memperbarui jendela ketika agen menulis atau status tugas berubah, bukan dengan ritme tetap, dan menghitung ulang perubahan tugas hanya ketika sesuatu mungkin telah mengubahnya.

### Dasar yang sama, dan lebih banyak lagi

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Dasar** | | | |
| CLI asli agen, dengan langganan Anda sendiri | ✓ | ✓ | ✓ |
| Satu git worktree per tugas, tugas paralel | ✓ | ✓ | ✓ |
| Banyak agen, dan ruang untuk agen Anda sendiri | ✓ agen CLI apa pun dan agen ACP apa pun (43 tersedia) | ✓ agen CLI apa pun | ✓ agen ACP apa pun |
| Diff, merge, dan pull request | ✓ | ✓ | ✓ |
| Aplikasi ponsel | ✓ native | ✓ | ✓ |
| **Di mana Duolo berbuat lebih** | | | |
| Model kedua meninjau perubahan, temuan dikembalikan sekali klik | ✓ dalam putaran, sampai beres | Anda meninjau diff dan mengomentari baris | Anda meninjau diff |
| Satu bot yang menjalankan tugas di semua proyek Anda | ✓ menindaklanjuti, bertanya sebelum apa pun keluar dari komputer Anda | Agen orkestrator membagi pekerjaan ke beberapa pekerja | – |
| Input suara yang mengetahui nama dalam kode tugas | ✓ otomatis | Dikte dengan kosakata yang Anda kelola | – |
| Menyerahkan tugas ke agen lain di tengah jalan, beserta percakapannya | ✓ di folder yang sama, atau dicabangkan untuk berjalan berdampingan | – | ✓ ganti model dalam thread |
| Akun berikutnya saat mencapai batas, percakapan yang sama | ✓ | Pelacakan penggunaan dan pergantian akun | – |
| Tampilan terminal dan obrolan dari sesi yang sama | ✓ | ✓ | – |
| Otomatisasi terjadwal | ✓ | ✓ | – |
| Antarmuka terminal dan baris perintah | ✓ | Baris perintah | – |
| **Di mana mereka berbuat lebih** | | | |
| Agen di mesin jarak jauh | – | Host SSH, server jarak jauh, VM cloud | Jaringan lokal, Tailscale, T3 Connect |
| Bot di Slack, GitHub, dan Linear | – | ✓ | – |
| Klien web | – | – | ✓ |

Ukuran unduhan adalah untuk Duolo 0.2.30 (satu build Mac untuk Apple silicon dan Intel), Orca 1.4.309, dan T3 Code 0.1.16 (build Mac Apple silicon). Ukuran terpasang adalah Duolo 0.2.32, Orca 1.4.301, dan T3 Code 0.1.16 di Mac Apple silicon. Memori, CPU, GPU, dan waktu mulai diukur di Mac Apple silicon dengan [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 melawan Orca 1.4.301, masing-masing dimulai dari awal dengan folder data kosong dan sepuluh tugas Claude Code yang telah menjawab satu pesan. Setiap angka adalah 60 detik dari proses aplikasi itu sendiri dan perintah git yang dijalankannya, tanpa agen, dengan jendela di depan, tertutup, atau tersembunyi. Memori Duolo 160 MB tanpa tugas terbuka dan 320–370 MB dengan terminal sebuah tugas di layar (16 tugas); memori Orca tetap di 940–1.060 MB apa pun yang ditampilkan jendelanya. CPU saat menganggur adalah rata-rata sepuluh menit untuk Duolo (0,3–0,5% di sebagian besar menit, sekitar 4% di menit saat ia menghitung ulang perubahan) dan lima menit untuk Orca (1,3–2,2% di sebagian besar menit, hingga 6,7%). "Bekerja" berarti tiga agen masing-masing menjalankan perintah yang mencetak satu baris per detik, dengan jendela tersembunyi. Waktu mulai adalah median dari lima kali pembukaan; agen yang dimulai saat itu juga menunggu variabel login shell Anda, seperti di terminal. Ukuran ponsel adalah ukuran di App Store dan APK universal di GitHub (Google Play hanya mengunduh bagian untuk ponsel Anda, yang lebih kecil untuk aplikasi React Native). Fitur diambil dari README dan situs web setiap proyek pada Desember 2026; "–" berarti kami tidak menemukannya di sana. Mereka berkembang cepat, jadi periksa situs mereka untuk informasi terbaru.

## Instalasi

**macOS dan Linux**, di terminal:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, di PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

Skrip memilih build untuk sistem Anda, memeriksanya, memasang aplikasi, dan menaruh perintah `duolo` di PATH Anda. Anda juga bisa mengunduh paket (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) dari [rilis terbaru](https://github.com/OtterMind/duolo/releases/latest). Duolo memperbarui dirinya sendiri.

**Ponsel:** pasang Duolo dari [App Store](https://apps.apple.com/id/app/duolo/id6839929556) atau [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (atau `.apk` di rilis terbaru), lalu pindai kode QR di Pengaturan → Ponsel di komputer Anda.

Anda juga memerlukan git dan setidaknya satu CLI agen. Duolo bisa memasang Claude Code dan Codex untuk Anda dan memasukkan Anda dengan akun Claude atau ChatGPT. Opsi instalasi, semua paket, instalasi khusus baris perintah untuk server, dan build dari kode sumber ada di [Panduan](docs/guide.md#install) (bahasa Inggris).

## Mulai cepat

1. **Tambahkan proyek** (`⌘O`): buka folder, clone dari GitHub, atau pilih repositori yang ditemukan Duolo di komputer Anda.
2. **Jelaskan tugasnya** (`⌘N`): ketik atau ucapkan apa yang Anda inginkan lalu tekan Enter. Duolo membuat branch dan worktree lalu memulai agen. Atau beri tahu Duolo Bot, dan ia akan memulai tugas untuk Anda.
3. **Tinjau** (`⌘⇧R`): agen kedua meninjau perubahan dan Anda mengirim balik temuannya. Lalu buka Perubahan untuk me-merge branch atau membuat pull request.

Dari baris perintah:

```sh
cd ~/code/shop
duolo                                                          # buka Duolo dengan repositori ini
duolo new "Ekspor pesanan sebagai CSV, filter berdasarkan tanggal"   # buat tugas tanpa membuka aplikasi
duolo new --issue 123                                          # buat tugas dari GitHub issue #123
duolo review 3 -r codex                                        # minta Codex meninjau tugas 3
duolo handoff 3 --to gemini --fork                             # Gemini mencoba di tugas baru; tugas 3 tetap berjalan
duolo pr 3                                                     # push branch tugas 3 dan buka pull request
duolo tui                                                      # antarmuka terminal, praktis lewat SSH
```

## Berkontribusi

Issue dan pull request sangat diterima. Cara kode diatur ada di [docs/architecture.md](docs/architecture.md) (bahasa Mandarin). Sebelum mengirim, jalankan:

```sh
(cd app && pnpm build)          # pemeriksaan tipe dan file bahasa
(cd app && pnpm test)           # tes tata letak berjalan di WebKit: sekali saja pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # jika Anda mengubah server; jalankan docker compose up -d terlebih dahulu
```

Konvensi ada di [AGENTS.md](AGENTS.md): semua teks yang terlihat oleh pengguna harus tersedia dalam ke-14 bahasa, dan aplikasi desktop harus berjalan di ketiga sistem.

## Lisensi

[MIT](LICENSE). Claude dan Claude Code adalah merek dagang Anthropic, dan Codex adalah merek dagang OpenAI. Duolo adalah proyek independen dan tidak berafiliasi dengan kedua perusahaan tersebut, maupun dengan Orca atau T3 Code.
