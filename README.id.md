<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Semua agen coding di komputer Anda, dikendalikan dari satu tempat.</b><br>Agen CLI apa pun dan agen ACP apa pun: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, dan lainnya, berdampingan, dengan langganan yang sudah Anda bayar.<br>Satu menulis, satu lagi meninjau, dan Duolo Bot membuat setiap tugas terus berjalan.<br>Rust native, bukan Electron: ukurannya sepertujuh atau kurang, sepertiga memori, dan separuh CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Rilis" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lisensi: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=id">Situs web</a> · <a href="#instalasi">Instalasi</a> · <a href="#mengapa-duolo">Mengapa Duolo</a> · <a href="#duolo-dibandingkan-dengan-orca">Duolo dibandingkan dengan Orca</a> · <a href="docs/guide.md">Panduan (bahasa Inggris)</a> · <a href="#komunitas">Komunitas</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <b>Bahasa Indonesia</b></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Seluruh jendela Duolo: empat tugas berdampingan, Claude Code sedang menulis, Codex menunggu persetujuan Anda, perubahan Gemini CLI sedang ditinjau, dan tinjauan Claude Code yang menemukan dua masalah"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot di iPhone: Anda bilang apa yang harus dikerjakan, ia memberi tahu apa yang menunggu Anda">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo di iPhone: tugas dari semua proyek, dua di antaranya menunggu Anda">
</p>

Duolo adalah aplikasi desktop untuk menjalankan agen coding secara paralel. Setiap tugas mendapat branch git dan worktree sendiri, dengan CLI asli agen di dalamnya. Model kedua meninjau hasil kerjanya, dan satu bot bisa menjalankan semuanya untuk Anda. Semuanya berjalan di komputer atau server Anda sendiri, dengan akun Anda sendiri. macOS, Windows, dan Linux, plus aplikasi untuk [iPhone](https://apps.apple.com/id/app/duolo/id6839929556) dan [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Prinsip desain

- **Mudah dipakai, tidak sederhana di dalamnya.** Tiga panel: tugas, agen, serta tinjauan dan perubahannya. Tanpa tur pengenalan, tanpa popup yang harus ditutup. Pekerjaan tersembunyi di balik satu tombol: pertanyaan kepercayaan dan pembaruan dijawab lebih dulu, status dilaporkan agen sendiri, merge yang tidak bisa menghilangkan pekerjaan Anda, akun berikutnya saat satu habis.
- **Inti kecil, sisanya plugin.** Inti hanya mengenal tugas, agen, terminal, dan git. Database, komunitas, issue GitHub, notifikasi, penggunaan token, dan tema adalah plugin di atas API yang sama dengan milik siapa pun, dan mematikan satu plugin menghapusnya sepenuhnya. Agen hanyalah sebuah deklarasi, jadi agen baru tidak memerlukan perubahan inti.
- **Agen sebagai tim.** Satu menulis, satu meninjau, yang ketiga mengambil alih di tengah jalan, dan Duolo Bot membagikan pekerjaan serta menindaklanjutinya.
- **Anda tetap memegang kendali.** Agen berjalan sebagai CLI aslinya, tempat Anda bisa melihat dan mengambil alih. Merge, push, pull request, penulisan ke database, dan pembersihan menunggu Anda, dan itu ditegakkan oleh kode.

## Mengapa Duolo

### Semua agen Anda, di satu tempat

- **Agen CLI apa pun dan agen ACP apa pun, yang asli.** 45 agen sudah tersedia: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp, dan lainnya. Agen baris perintah lain ditambahkan di Pengaturan → Agen dengan perintahnya, atau dengan [satu file](docs/agents.md). Agen apa pun yang mendukung [Agent Client Protocol](https://agentclientprotocol.com) juga ditambahkan di sana, dengan perintahnya atau sekali klik dari ACP Registry. Masing-masing berjalan sebagai dirinya sendiri, di terminalnya sendiri atau di tampilan obrolan dari sesi yang sama, dengan model yang Anda pilih untuk tugas itu.
- **Semua tugas berdampingan.** Setiap tugas punya branch dan worktree sendiri, jadi agen tidak pernah saling mengganggu atau menyentuh salinan kerja Anda. Pantau hingga enam sekaligus.
- **Tugas seukuran pekerjaannya.** Satu tugas bisa mengubah beberapa repositori sekaligus, semuanya di branch yang sama, dan merge atau membuka pull request mencakup semuanya. Tugas cepat tidak butuh proyek maupun git: ia mendapat folder kosong sendiri, dan nanti bisa Anda simpan sebagai proyek.
- **Lanjutkan dari terakhir kali.** Impor sesi yang Anda mulai di luar Duolo, dari agen terpasang mana pun dan folder mana pun, dan sesi itu berlanjut di tempat, dengan riwayatnya sendiri.
- **Satu baris memberi tahu siapa yang menunggu Anda.** Agen melaporkan statusnya sendiri, jadi Duolo tidak perlu menebak dari layar. Baris setiap tugas menunjukkan berjalan, menunggu Anda, selesai, atau gagal, dan `⌥↓` melompat ke tugas berikutnya yang membutuhkan Anda. Agen dimulai tanpa berhenti di pertanyaan kepercayaan atau pembaruan.
- **Beberapa agen dalam satu tugas.** Claude menulis, Codex meninjau, dan Gemini mengambil alih di tengah jalan. Anda juga bisa mencabangkan tugas agar dua agen mencobanya secara paralel. Beralih kembali dan setiap agen melanjutkan percakapannya sendiri.
- **Kendalikan dari mana saja.** Dari meja Anda, dari ponsel, dari browser, dengan suara, dari baris perintah `duolo`, atau dari antarmuka terminal lewat SSH. Semuanya bekerja dengan tugas yang sama.

### Satu menulis, satu lagi meninjau

Anda tidak perlu membaca setiap diff sendiri. Agen mana pun bisa meninjau pekerjaan agen lain di salinan sekali pakai yang mencakup perubahan yang belum di-commit. Temuan diberi nomor, dari P0 (rusak setelah di-merge) hingga P2, dan dikembalikan ke penulis dengan sekali klik. Penulis menjawab masing-masing: sudah diperbaiki, atau tidak diubah dan alasannya. Anda memutuskan yang ditolaknya. Putaran berikutnya memeriksa perbaikan dan apa yang berubah sejak itu, tanpa membuka kembali yang sudah beres. Jika sudah puas, merge atau buka pull request dari jendela yang sama.

### Satu bot untuk semua tugas Anda

Disematkan di bagian atas bilah samping, Duolo Bot adalah tempat Anda memulai. Katakan apa yang Anda inginkan, di semua proyek Anda. Bot membagi pekerjaan menjadi tugas, menjaga langkah yang saling bergantung dalam satu tugas, memilih agen dan memulainya, lalu memberi tahu dalam satu baris siapa mendapat apa. Setelah itu ia menindaklanjuti: memasang pengingat untuk dirinya sendiri, memeriksa tugas saat berhenti, dan hanya kembali kepada Anda ketika ada keputusan yang diperlukan. Rencana besar menunggu persetujuan Anda. Merge, push, pull request, dan pemasangan plugin selalu menunggu, dan aturan ini ditegakkan oleh kode, bukan diserahkan kepada bot. Ia berjalan di agen yang Anda pilih, mengingat cara kerja yang Anda sukai di `memory.md` yang bisa Anda edit, dan di ponsel, itulah layar pertama yang Anda lihat.

### Di server Anda sendiri, dari browser mana pun

Agen tidak harus berjalan di laptop Anda. Tambahkan server Linux yang Anda akses lewat SSH, dan proyek, agen, serta terminalnya tampil di aplikasi desktop di samping yang lokal. Tutup laptop, dan mereka tetap bekerja. Atau jalankan `duolo serve --web` di server, langsung atau dengan [Docker Compose](docker/compose.yml), lalu buka Duolo di browser mana pun tanpa memasang apa pun di tempat Anda berada: buat tugas, bicara dengan agen, tinjau, merge, dan buka pull request. Aplikasi desktop dan browser menampilkan tugas yang sama. Ini salinan milik Anda sendiri, hanya untuk Anda, dan hanya bisa diakses dari server itu sendiri sampai Anda membuka jalan lewat SSH, Tailscale, atau HTTPS.

### Cukup ringan untuk dibiarkan menyala

Duolo adalah inti Rust dalam cangkang Tauri yang memakai WebView bawaan sistem, dan aplikasi ponselnya adalah Swift dan Kotlin native. Karena itu ukurannya hanya sebagian kecil dari alat yang dibangun dengan Electron dan React Native: unduhan 33 MB di Mac dan 12 MB di Windows, 10,5 MB di iPhone, dan 4,5 MB di Android. Dengan sepuluh tugas Claude Code terbuka, ia memakai 160–370 MB memori, sepertiga hingga seperenam dari yang dipakai Orca untuk tugas yang sama, dan sekitar separuh CPU-nya. Tugas yang menganggur hampir tidak memakan apa-apa. Saat jendela disembunyikan, animasi, pengatur waktu, dan pembaruan layar berhenti, dan perubahan sebuah tugas hanya dihitung ulang ketika sesuatu mungkin telah mengubahnya, sehingga CPU dan GPU tersedia untuk agen Anda. Pemeriksaan latar belakang, seperti mencari folder tugas yang hasil build-nya memakan ruang disk, adalah kode biasa dan tidak memakai token.

### Dan masih banyak lagi

- **GitHub dan GitLab, dari issue sampai merge.** Mulai tugas dari issue, atau dari pull request atau merge request yang masih terbuka. Ikuti pemeriksaan dan komentarnya di samping tugas, kirim pemeriksaan yang gagal dan masukan ke agen, lalu merge saat sudah siap. GitLab yang di-hosting sendiri juga didukung.
- **Ubah arah di tengah jalan.** Di tampilan chat Anda bisa terus menulis selagi agen bekerja; Claude Code dan Codex langsung membacanya. Dengan keduanya, Anda juga bisa kembali ke pesan sebelumnya dan mengembalikan berkasnya sekaligus.
- **Suara yang memahami kode Anda.** Tekan `⌥Space` dan bicara. Pengenalan suara mengetahui nama file dan nama dalam kode tugas, dan menyatukan nama yang diucapkan terpisah-pisah ("use state" → `useState`). Juga berfungsi di ponsel.
- **Tunjukkan ke agen persis apa yang Anda maksud.** Ketik `@` di obrolan, atau tekan `⌘⇧U` di terminal, untuk melampirkan file, perubahan tugas, branch, tabel, atau baris yang Anda pilih dari hasil kueri. Agen menerima apa yang Anda pilih sebagai data, dan tidak ada yang terkirim sampai Anda mengirimnya.
- **Agen yang bisa membaca database Anda.** Tambahkan ke proyek koneksi ke salah satu dari 20 database yang didukung (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng, dan lainnya), lewat jump host SSH bila perlu, lalu tentukan per tugas: hanya baca, konfirmasi setiap penulisan, atau baca dan tulis. Agen akan bertanya bila butuh lebih, dan di samping tugas Anda melihat setiap kueri yang dijalankannya, dengan hasil berupa tabel atau grafik. Kata sandi disimpan di penyimpanan kredensial sistem.
- **Berkas dan catatan di samping tugas.** Buka, edit, dan cari di dalam berkas dengan penyorotan sintaks, lihat pratinjau Markdown dan HTML, dan simpan catatan yang bisa Anda serahkan ke agen.
- **Plugin.** Pasang dari katalog, atau minta Duolo Bot membuatkannya untuk Anda. Plugin yang menjalankan kode tetap mati sampai Anda menyetujui apa yang boleh dilakukannya.
- **Tidak berhenti di batas penggunaan.** Masuk ke beberapa akun Claude atau ChatGPT. Ketika satu habis, tugas pindah ke akun berikutnya dan melanjutkan percakapan yang sama.
- **Lihat ke mana token Anda pergi.** Satu halaman menampilkan token yang dipakai agen Anda dalam sehari, seminggu, atau hingga 90 hari, per agen dan model, termasuk sesi yang dijalankan di luar Duolo.
- **Tidak ada yang hilang.** Menutup tugas akan meng-commit perubahan yang belum di-commit ke branch-nya terlebih dahulu. Merge tidak pernah menyentuh salinan kerja Anda jika hal itu bisa menghilangkan sesuatu.
- **Ponsel Anda, terenkripsi end-to-end.** Pantau tugas, jawab agen, mulai tugas baru, merge atau buka pull request, dan buka halaman server pengembangan Anda. Lihat terminal agen mana pun persis seperti di komputer Anda dan ketik langsung di sana. Server Duolo hanya meneruskan pesan yang tidak bisa dibacanya.
- **Otomatisasi.** Jalankan sesuatu sesuai jadwal. Anda juga cukup bilang ke agen "setiap hari kerja jam 9, …".
- **14 bahasa** di aplikasi, baris perintah, antarmuka terminal, dan aplikasi ponsel.

Semua fitur, pintasan, dan pengaturan ada di [Panduan](docs/guide.md) (bahasa Inggris).

## Duolo dibandingkan dengan Orca

**Semua yang Anda kerjakan dengan Orca, dengan seperdelapan ukuran unduhan, sepertiga memori, dan separuh CPU, plus tinjauan, serah terima, dan bot bawaan.**

Keduanya menjalankan CLI asli agen dengan langganan Anda sendiri, satu git worktree per tugas, dengan diff, merge, pull request, aplikasi ponsel, otomatisasi, serta tampilan terminal dan obrolan. Duolo bisa memakai akun yang sudah Anda masuki di Orca, jadi Anda bisa tetap memasang keduanya selama mencoba.

### Ukuran dan kecepatan

| | Duolo | Orca |
|---|---|---|
| Dibangun dengan | Rust dan WebView sistem | Electron |
| Unduhan, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Terpasang di Mac | **75 MB** | 650 MB |
| Aplikasi ponsel, iPhone / Android | **10,5 MB / 4,5 MB**, Swift dan Kotlin native | 37,6 MB / 127 MB, React Native |
| Memori, 10–16 tugas | **160–370 MB** | 940–1.060 MB |
| CPU, tugas menganggur / tiga agen bekerja | **1,3% / 3,5%** | 2,6% / 9,9% |
| Dari membuka aplikasi hingga tugas tampil di layar | **1,0 dtk** | 1,6 dtk |

Aplikasi Electron membawa Chromium dan Node.js sendiri; jendela Duolo memakai WebView yang sudah ada di sistem. Ia juga tidak melakukan apa pun selama tidak ada yang berubah: jendela diperbarui ketika agen menulis atau status tugas berubah, dan semuanya berhenti saat jendela disembunyikan.

### Yang berbeda

| | Duolo | Orca |
|---|---|---|
| Model kedua meninjau, temuan dikembalikan sekali klik | ✓ dalam putaran, sampai beres | Anda meninjau diff |
| Menyerahkan tugas ke agen lain di tengah jalan, beserta percakapannya | ✓ | – |
| Akun berikutnya saat mencapai batas, percakapan yang sama | ✓ otomatis | Anda mengganti akun sendiri |
| Satu bot yang menjalankan tugas di semua proyek Anda | ✓ menindaklanjuti, bertanya sebelum apa pun keluar dari komputer Anda | Agen orkestrator membagi pekerjaan ke beberapa pekerja |
| Agen yang mengkueri database Anda, dengan izin per tugas | ✓ | – |
| Pemeriksaan harian folder tugas yang membuang ruang disk | ✓ tanpa memakai token | – |
| Input suara yang mengetahui nama dalam kode tugas | ✓ otomatis | Dikte dengan kosakata yang Anda kelola |
| Antarmuka terminal lewat SSH | ✓ | – |
| Agen di mesin jarak jauh | ✓ server SSH | ✓ host SSH, server jarak jauh, VM cloud |
| Di browser, dari server Anda sendiri | ✓ dipasang langsung atau dengan Docker Compose | ✓ `orca serve` |
| Bot di Slack, GitHub, dan Linear | – | ✓ |

Diukur di Mac Apple silicon dengan [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 melawan Orca 1.4.301, masing-masing dengan sepuluh tugas Claude Code, menghitung proses aplikasi itu sendiri dan perintah git yang dijalankannya, bukan agennya. Ukuran unduhan adalah Duolo 0.2.30 dan Orca 1.4.309; ukuran ponsel adalah ukuran di App Store dan APK universal. Fitur Orca diambil dari README dan situs webnya pada Desember 2026; "–" berarti kami tidak menemukannya di sana.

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

**Ponsel:** pindai kode QR unduhan di Pengaturan → Ponsel di komputer Anda, atau pasang Duolo dari [App Store](https://apps.apple.com/id/app/duolo/id6839929556) atau [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (atau `.apk` di rilis terbaru). Lalu pasangkan dengan kode QR di tempat yang sama.

**Di server Linux, untuk dipakai dari browser:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # terus berjalan sampai Anda menghentikannya
duolo web link      # di terminal lain: mencetak tautan untuk masuk dari browser
```

Duolo mendengarkan di `127.0.0.1:7420` pada server. Akses dari tempat lain, systemd, dan Docker ada di [Panduan](docs/guide.md#duolo-in-a-browser) (bahasa Inggris).

Anda juga memerlukan git dan setidaknya satu CLI agen. Duolo bisa memasang Claude Code dan Codex untuk Anda dan memasukkan Anda dengan akun Claude atau ChatGPT. Opsi instalasi, semua paket, instalasi khusus baris perintah untuk server, dan build dari kode sumber ada di [Panduan](docs/guide.md#install) (bahasa Inggris).

## Mulai cepat

1. **Tambahkan proyek** (`⌘O`): buka folder, clone satu atau beberapa repositori dari GitHub atau GitLab, atau pilih repositori yang ditemukan Duolo di komputer Anda. Untuk pekerjaan sekali jalan tanpa proyek, tekan `⌘⌥N` untuk tugas cepat.
2. **Jelaskan tugasnya** (`⌘N`): ketik atau ucapkan apa yang Anda inginkan lalu tekan Enter. Duolo membuat branch dan worktree lalu memulai agen. Atau beri tahu Duolo Bot, dan ia akan memulai tugas untuk Anda.
3. **Tinjau** (`⌘⇧R`): agen kedua meninjau perubahan dan Anda mengirim balik temuannya. Lalu buka Perubahan untuk me-merge branch atau membuat pull request.

Dari baris perintah:

```sh
cd ~/code/shop
duolo                                                                # buka Duolo dengan repositori ini
duolo new "Ekspor pesanan sebagai CSV, filter berdasarkan tanggal"   # buat tugas tanpa membuka aplikasi
duolo new --issue 123                                                # buat tugas dari issue #123 GitHub atau GitLab
duolo new --repo api --repo web "Ganti nama userId"                  # satu tugas di dua repositori
duolo new --no-project "Ubah CSV ini menjadi JSON"                   # tugas cepat, tanpa proyek atau git
duolo review 3 -r codex                                              # minta Codex meninjau tugas 3
duolo handoff 3 --to gemini --fork                                   # Gemini mencoba di tugas baru; tugas 3 tetap berjalan
duolo pr 3                                                           # push branch tugas 3 dan buka pull request
duolo tui                                                            # antarmuka terminal, praktis lewat SSH
duolo serve --web                                                    # pakai Duolo di browser, dari server Anda sendiri
```

## Komunitas

- **Di dalam aplikasi.** Tombol bergambar orang di bagian atas bilah samping membuka komunitas Duolo di samping tugas Anda. Laporkan bug, minta fitur, dan dapatkan jawaban di sana, tanpa meninggalkan pekerjaan.
- **Grup WeChat** (bahasa Mandarin). Untuk mencoba build baru lebih dulu dan ikut menentukan langkah berikutnya, pindai kodenya dengan WeChat. Kode grup berlaku tujuh hari; jika sudah kedaluwarsa, Anda bisa menemukan kami di komunitas dalam aplikasi.
- **GitHub.** [Issue](https://github.com/OtterMind/duolo/issues) juga kami baca.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Kode QR grup WeChat Duolo"></p>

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

[MIT](LICENSE). Claude dan Claude Code adalah merek dagang Anthropic, dan Codex adalah merek dagang OpenAI. Duolo adalah proyek independen dan tidak berafiliasi dengan kedua perusahaan tersebut, maupun dengan Orca.
