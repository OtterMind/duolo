<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Bilgisayarınızdaki tüm kodlama ajanları, tek bir yerden yönetilir.</b><br>Her CLI ajanı ve her ACP ajanı: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot ve diğerleri, yan yana, zaten ödediğiniz aboneliklerle.<br>Biri yazar, diğeri inceler, Duolo Bot da her görevi ilerletir.<br>Electron değil, yerel Rust: boyutun yedide biri ya da daha azı, belleğin üçte biri ve CPU'nun yarısı.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Sürüm" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lisans: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=tr">Web sitesi</a> · <a href="#kurulum">Kurulum</a> · <a href="#neden-duolo">Neden Duolo</a> · <a href="#duolo-ve-orca-karşılaştırması">Duolo ve Orca karşılaştırması</a> · <a href="docs/guide.md">Kılavuz (İngilizce)</a> · <a href="#topluluk">Topluluk</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <b>Türkçe</b> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Duolo penceresinin tamamı: yan yana dört görev, yazan Claude Code, onayınızı bekleyen Codex, incelenen Gemini CLI değişikliği ve iki sorun bulan bir Claude Code incelemesi"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="iPhone'da Duolo Bot: ne yapılacağını söylersiniz, o da sizi neyin beklediğini söyler">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="iPhone'da Duolo: tüm projelerin görevleri, ikisi sizi bekliyor">
</p>

Duolo, kodlama ajanlarını paralel çalıştırmak için bir masaüstü uygulamasıdır. Her görevin kendi git dalı ve worktree'si vardır, içinde ajanın gerçek CLI'ı çalışır. İkinci bir model işi inceler ve tüm bunları tek bir bot sizin yerinize yürütebilir. Her şey kendi bilgisayarınızda veya sunucunuzda, kendi hesaplarınızla çalışır. macOS, Windows ve Linux, ayrıca [iPhone](https://apps.apple.com/tr/app/duolo/id6839929556) ve [Android](https://play.google.com/store/apps/details?id=io.duolo.app) uygulamaları.

## Tasarım ilkeleri

- **Kullanması basit, içi basit değil.** Üç bölme: görevler, ajan, ajanın incelemesi ve değişiklikleri. Tanıtım turu yok, kapatılacak açılır pencere yok. İş tek bir düğmenin arkasında saklı: güven ve güncelleme soruları önceden yanıtlanır, durumu ajanlar kendileri bildirir, birleştirmeler işinizi kaybettiremez, bir hesap tükenince sıradakine geçilir.
- **Küçük bir çekirdek, gerisi eklenti.** Çekirdek görevleri, ajanları, terminalleri ve git'i bilir. Veritabanları, topluluk, GitHub issue'ları, bildirimler, token kullanımı ve temalar, herkesinkiyle aynı API üzerindeki eklentilerdir; birini kapatmak onu tamamen kaldırır. Bir ajan bir bildirimden ibarettir, yeni bir ajan çekirdekte değişiklik gerektirmez.
- **Ekip olarak ajanlar.** Biri yazar, diğeri inceler, üçüncüsü yarı yolda devralır; Duolo Bot da işi dağıtır ve takip eder.
- **Kontrol sizde kalır.** Ajanlar gerçek CLI'ları olarak çalışır; onları görebilir ve devralabilirsiniz. Birleştirme, push, pull request, veritabanına yazma ve temizlik sizi bekler; bu, kodla zorunlu kılınmıştır.

## Neden Duolo

### Tüm ajanlarınız tek bir yerde

- **Her CLI ajanı ve her ACP ajanı, gerçeğiyle.** 45 tanesi yerleşik: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp ve daha fazlası. Diğer komut satırı ajanları Ayarlar → Ajanlar bölümünde komutlarıyla ya da [tek bir dosyayla](docs/agents.md) eklenir. [Agent Client Protocol](https://agentclientprotocol.com) konuşan her ajan da orada, komutuyla ya da ACP Registry'den tek tıkla eklenir. Her biri kendisi olarak, kendi terminalinde ya da aynı oturumun sohbet görünümünde, görev için seçtiğiniz modelle çalışır.
- **Tüm görevler yan yana.** Her görevin kendi dalı ve worktree'si olduğu için ajanlar birbirinin ayağına basmaz, sizin çalışma kopyanıza da dokunmaz. Aynı anda altıya kadar izleyin.
- **İşin boyutunda görevler.** Tek bir görev aynı anda birden çok depoyu, hepsi aynı dalda olmak üzere değiştirebilir; birleştirme ya da pull request açma hepsini kapsar. Hızlı bir görev proje de git de istemez: kendine ait boş bir klasör alır, isterseniz sonra proje olarak saklayabilirsiniz.
- **Kaldığınız yerden devam edin.** Duolo dışında başlattığınız bir oturumu, yüklü herhangi bir ajandan ve herhangi bir klasörden içe aktarın; kendi geçmişiyle yerinde devam eder.
- **Tek satır kimin sizi beklediğini söyler.** Ajanlar durumlarını kendileri bildirir, bu yüzden Duolo'nun ekrandan tahmin etmesi gerekmez. Her görevin satırı çalışıyor, sizi bekliyor, bitti ya da başarısız der; `⌥↓` sizi bekleyen bir sonrakine atlar. Ajanlar güven veya güncelleme sorularında takılmadan başlar.
- **Tek görevde birden çok ajan.** Claude yazar, Codex inceler, yarı yolda Gemini devralır. Bir görevi çatallayıp iki ajanın paralel denemesini de sağlayabilirsiniz. Geri dönün, her ajan kendi konuşmasına kaldığı yerden devam eder.
- **Her yerden yönetin.** Masanızdan, telefonunuzdan, tarayıcıdan, sesle, `duolo` komut satırından ya da SSH üzerinden bir terminal arayüzünden. Hepsi aynı görevlerle çalışır.

### Biri yazar, diğeri inceler

Her diff'i kendiniz okumak zorunda değilsiniz. Herhangi bir ajan, commit edilmemiş değişiklikleri de içeren geçici bir kopyada başka bir ajanın işini inceleyebilir. Bulgular P0'dan (birleştirilince bozulur) P2'ye kadar numaralanır ve tek tıkla yazana geri gider. Yazan her birini yanıtlar: düzeltildi ya da değiştirilmeyecek ve nedeni. Reddettiklerine siz karar verirsiniz. Sonraki tur düzeltmeleri ve o zamandan beri değişenleri kontrol eder, çözülmüş olanı yeniden açmaz. Memnun kaldığınızda aynı pencereden birleştirin ya da pull request açın.

### Tüm görevleriniz için tek bir bot

Kenar çubuğunun en üstüne sabitlenmiş Duolo Bot, başlangıç noktanızdır. Tüm projelerinizde ne istediğinizi ona söyleyin. İşi görevlere böler, birbirine bağlı adımları tek görevde tutar, ajanları seçip başlatır ve kimin neyi aldığını tek satırda söyler. Sonra takip eder: kendine hatırlatıcılar kurar, görevler durduğunda onlara bakar ve yalnızca bir karar gerektiğinde size döner. Büyük planlar onayınızı bekler. Birleştirme, push, pull request ve eklenti kurma her zaman bekler; bu kural bota bırakılmaz, kodla zorunlu kılınır. Seçtiğiniz ajan üzerinde çalışır, nasıl çalışmayı sevdiğinizi düzenleyebileceğiniz bir `memory.md` dosyasında hatırlar ve telefonunuzda gördüğünüz ilk ekran odur.

### Kendi sunucunuzda, herhangi bir tarayıcıdan

Ajanların dizüstü bilgisayarınızda çalışması gerekmez. SSH ile ulaştığınız bir Linux sunucusu ekleyin; projeleri, ajanları ve terminalleri masaüstü uygulamasında yereldekilerin yanında görünür. Dizüstünü kapatın, onlar çalışmaya devam eder. Ya da sunucuda doğrudan veya [Docker Compose](docker/compose.yml) ile `duolo serve --web` çalıştırın ve bulunduğunuz yere hiçbir şey kurmadan Duolo'yu herhangi bir tarayıcıda açın: görev oluşturun, ajanlarla konuşun, inceleyin, birleştirin ve pull request açın. Masaüstü uygulaması ve tarayıcı aynı görevleri gösterir. Bu sizin kendi kopyanızdır, yalnızca sizin içindir ve SSH, Tailscale veya HTTPS ile bir yol açana kadar yalnızca sunucunun kendisinden erişilebilir.

### Açık bırakacak kadar hafif

Duolo, sistemin kendi WebView'ını kullanan bir Tauri kabuğu içinde Rust çekirdeğidir; telefon uygulamaları yerel Swift ve Kotlin'dir. Bu da onu Electron ve React Native ile yapılmış araçların boyutunun küçük bir kesri yapar: Mac'te 33 MB, Windows'ta 12 MB indirme, iPhone'da 10,5 MB ve Android'de 4,5 MB. On Claude Code görevi açıkken 160–370 MB bellek kullanır; bu, aynı görevler için Orca'nın kullandığının üçte biri ile altıda biri arasıdır ve CPU'su da onunkinin yaklaşık yarısıdır. Boşta duran görevler neredeyse hiçbir şeye mal olmaz. Pencere gizlendiğinde animasyonlar, zamanlayıcılar ve ekran güncellemeleri durur; bir görevin değişiklikleri yalnızca bir şey onları değiştirmiş olabilecekse yeniden sayılır, böylece CPU ve GPU ajanlarınıza kalır. Derleme çıktısı diskte yer kaplayan görev klasörlerini bulmak gibi arka plan kontrolleri sıradan koddur ve token harcamaz.

### Dahası

- **GitHub ve GitLab, issue'dan birleştirmeye.** Bir issue'dan ya da açık bir pull veya merge request'ten görev başlatın. Kontrolleri ve yorumları görevin yanında izleyin, başarısız kontrolleri ve geri bildirimleri ajana gönderin, hazır olunca birleştirin. Kendi sunucunuzdaki GitLab da desteklenir.
- **Yarı yolda yön değiştirin.** Sohbet görünümünde ajan çalışırken yazmaya devam edebilirsiniz; Claude Code ve Codex bunu hemen okur. Bu ikisiyle önceki bir mesaja dönüp dosyaları da onunla birlikte geri alabilirsiniz.
- **Kodunuzu bilen ses girişi.** `⌥Space`'e basın ve konuşun. Tanıma, görevin dosya adlarını ve kod adlarını bilir, parça parça söylenen adları birleştirir ("use state" → `useState`). Telefonda da çalışır.
- **Ajana tam olarak neyi kastettiğinizi gösterin.** Sohbette `@` yazın ya da terminalde `⌘⇧U`'ya basın; bir dosya, görevin değişiklikleri, bir dal, bir tablo ya da bir sorgudan seçtiğiniz satırları ekleyin. Ajan seçtiğinizi veri olarak alır ve siz göndermeden hiçbir şey gönderilmez.
- **Veritabanınızı okuyabilen ajanlar.** Bir projeye 20 veritabanından biri için bağlantı ekleyin (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng ve diğerleri), gerekirse bir SSH atlama sunucusu üzerinden, sonra görev başına karar verin: salt okunur, her yazmayı onayla ya da okuma ve yazma. Ajan daha fazlasına ihtiyaç duyduğunda sorar; görevin yanında çalıştırdığı her sorguyu, sonuçlarıyla birlikte tablo ya da grafik olarak görürsünüz. Parolalar sistemin kimlik bilgisi deposunda tutulur.
- **Görevin yanında dosyalar ve notlar.** Dosyaları sözdizimi vurgulamasıyla açın, düzenleyin ve içlerinde arayın, Markdown ve HTML önizlemesi görün, bir ajana verebileceğiniz notlar tutun.
- **Eklentiler.** Katalogdan kurun ya da Duolo Bot'tan sizin için bir tane yapmasını isteyin. Kod çalıştıran bir eklenti, neler yapabileceğini onaylayana kadar kapalı kalır.
- **Kullanım sınırında durmaz.** Birden çok Claude veya ChatGPT hesabıyla giriş yapın. Biri tükenince görev bir sonrakine geçer ve aynı konuşmayı sürdürür.
- **Token'ların nereye gittiğini görün.** Tek bir sayfa, ajanlarınızın bir günde, bir haftada ya da 90 güne kadar kullandığı token'ları ajan ve model bazında gösterir; Duolo dışında çalıştırılan oturumlar da dahildir.
- **Hiçbir şey kaybolmaz.** Bir görevi kapatmak önce commit edilmemiş değişikliklerini kendi dalına commit eder. Birleştirme, bir şey kaybettirebilecekse kendi çalışma kopyanıza asla dokunmaz.
- **Telefonunuz, uçtan uca şifreli.** Görevleri takip edin, ajanlara yanıt verin, yenilerini başlatın, birleştirin ya da pull request açın ve geliştirme sunucunuzun sayfasını açın. Herhangi bir ajanın terminalini bilgisayarınızdaki haliyle görün ve içine yazın. Duolo sunucusu yalnızca okuyamadığı mesajları iletir.
- **Otomasyonlar.** İşleri bir takvime göre çalıştırın. Bir ajana sadece "her iş günü saat 9'da, …" da diyebilirsiniz.
- Uygulamada, komut satırında, terminal arayüzünde ve telefon uygulamalarında **14 dil**.

Tüm özellikler, kısayollar ve ayarlar [Kılavuz](docs/guide.md)'da (İngilizce).

## Duolo ve Orca karşılaştırması

**Orca'yı ne için kullanıyorsanız hepsi; indirme boyutunun sekizde biri, belleğin üçte biri ve CPU'nun yarısıyla, üstelik inceleme, devretme ve bot yerleşik.**

İkisi de ajanların gerçek CLI'larını kendi aboneliklerinizle, görev başına bir git worktree ile çalıştırır; diff, birleştirme, pull request, telefon uygulaması, otomasyonlar ve terminal ile sohbet görünümleri sunar. Duolo, Orca'da zaten giriş yaptığınız hesapları kullanabilir; böylece denerken ikisini de kurulu tutabilirsiniz.

### Boyut ve hız

| | Duolo | Orca |
|---|---|---|
| Temeli | Rust ve sistem WebView'ı | Electron |
| İndirme, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Mac'te kurulu boyut | **75 MB** | 650 MB |
| Telefon uygulaması, iPhone / Android | **10,5 MB / 4,5 MB**, yerel Swift ve Kotlin | 37,6 MB / 127 MB, React Native |
| Bellek, 10–16 görev | **160–370 MB** | 940–1.060 MB |
| CPU, görevler boşta / üç ajan çalışırken | **%1,3 / %3,5** | %2,6 / %9,9 |
| Açılıştan görevlerin ekrana gelmesine | **1,0 sn** | 1,6 sn |

Bir Electron uygulaması kendi Chromium ve Node.js'ini taşır; Duolo'nun penceresi sistemde zaten bulunan WebView'ı kullanır. Ayrıca hiçbir şey değişmezken hiçbir şey yapmaz: pencere bir ajan yazdığında ya da bir görevin durumu değiştiğinde güncellenir, pencere gizlendiğinde her şey durur.

### Farklı olanlar

| | Duolo | Orca |
|---|---|---|
| İkinci bir model inceler, bulgular tek tıkla geri gider | ✓ turlar halinde, çözülene kadar | Diff'i siz incelersiniz |
| Görevi yarı yolda konuşmasıyla birlikte başka bir ajana devretmek | ✓ | – |
| Kullanım sınırında sonraki hesaba geçiş, aynı konuşma | ✓ otomatik | Hesabı siz değiştirirsiniz |
| Tüm projelerinizdeki görevleri yürüten tek bot | ✓ takip eder, bir şey bilgisayarınızdan çıkmadan önce sorar | Bir orkestratör ajan işi çalışanlara böler |
| Veritabanınızı sorgulayan ajanlar, görev başına izinlerle | ✓ | – |
| Diski boşa harcayan görev klasörleri için günlük kontrol | ✓ token harcamadan | – |
| Görevin kod adlarını bilen ses girişi | ✓ otomatik | Sizin tuttuğunuz bir kelime listesiyle dikte |
| SSH üzerinden terminal arayüzü | ✓ | – |
| Uzak makinelerde ajanlar | ✓ SSH sunucuları | ✓ SSH sunucuları, uzak sunucu, bulut VM'leri |
| Tarayıcıda, kendi sunucunuzdan | ✓ kurulu ya da Docker Compose ile | ✓ `orca serve` |
| Slack, GitHub ve Linear'da botlar | – | ✓ |

Apple silicon bir Mac'te [scripts/measure-resources.py](scripts/measure-resources.py) ile ölçüldü: Duolo 0.2.34'e karşı Orca 1.4.301, her birinde on Claude Code görevi; ajanlar değil, uygulamanın kendi süreçleri ve çalıştırdığı git komutları sayıldı. İndirme boyutları Duolo 0.2.30 ve Orca 1.4.309 içindir; telefon boyutları App Store boyutu ve evrensel APK'dır. Orca'nın özellikleri Aralık 2026'daki README'sinden ve web sitesinden alınmıştır; "–" orada bulamadığımız anlamına gelir.

## Kurulum

**macOS ve Linux**, bir terminalde:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, PowerShell'de:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

Betik sisteminize uygun sürümü seçer, doğrular, uygulamayı kurar ve `duolo` komutunu PATH'inize ekler. [En son sürümden](https://github.com/OtterMind/duolo/releases/latest) bir paket (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) de indirebilirsiniz. Duolo kendini günceller.

**Telefon:** bilgisayarınızda Ayarlar → Telefon'daki indirme QR kodunu taratın ya da Duolo'yu [App Store](https://apps.apple.com/tr/app/duolo/id6839929556) veya [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)'den (ya da en son sürümdeki `.apk` ile) yükleyin. Ardından aynı yerdeki QR koduyla eşleyin.

**Bir Linux sunucusunda, tarayıcıdan kullanmak için:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # siz durdurana kadar çalışır
duolo web link      # başka bir terminalde: tarayıcıda oturum açan bir bağlantı yazdırır
```

Sunucunun `127.0.0.1:7420` adresini dinler. Başka yerden erişim, systemd ve Docker [Kılavuz](docs/guide.md#duolo-in-a-browser)'da (İngilizce).

Ayrıca git ve en az bir ajan CLI'ı gerekir. Duolo, Claude Code ve Codex'i sizin için kurabilir ve Claude veya ChatGPT hesabınızla giriş yapmanızı sağlayabilir. Kurulum seçenekleri, tüm paketler, sunucular için yalnızca komut satırı kurulumu ve kaynaktan derleme [Kılavuz](docs/guide.md#install)'da (İngilizce).

## Hızlı başlangıç

1. **Proje ekleyin** (`⌘O`): bir klasör açın, GitHub'dan veya GitLab'dan bir ya da daha fazla depo klonlayın veya Duolo'nun bilgisayarınızda bulduğu bir depoyu seçin. Projesiz tek seferlik bir iş için hızlı görev açmak üzere `⌘⌥N`'ye basın.
2. **Görevi anlatın** (`⌘N`): ne istediğinizi yazın ya da söyleyin ve Enter'a basın. Duolo bir dal ve worktree oluşturur ve ajanı başlatır. Ya da Duolo Bot'a söyleyin, görevleri sizin için o başlatsın.
3. **İnceleyin** (`⌘⇧R`): ikinci bir ajan değişikliği inceler, siz de bulgularını geri gönderirsiniz. Sonra dalı birleştirmek ya da pull request oluşturmak için Değişiklikler'i açın.

Komut satırından:

```sh
cd ~/code/shop
duolo                                                                 # Duolo'yu bu depoyla aç
duolo new "Siparişleri CSV olarak dışa aktar, tarihe göre filtrele"   # uygulamayı açmadan görev oluştur
duolo new --issue 123                                                 # GitHub veya GitLab issue #123'ten görev oluştur
duolo new --repo api --repo web "userId'yi yeniden adlandır"          # iki depoya yayılan tek görev
duolo new --no-project "Bu CSV'leri JSON'a dönüştür"                  # hızlı görev, proje ve git yok
duolo review 3 -r codex                                               # 3. görevi Codex'e incelet
duolo handoff 3 --to gemini --fork                                    # Gemini yeni bir görevde dener; 3. görev devam eder
duolo pr 3                                                            # 3. görevin dalını push'la ve pull request aç
duolo tui                                                             # terminal arayüzü, SSH üzerinden kullanışlı
duolo serve --web                                                     # Duolo'yu kendi sunucunuzdan tarayıcıda kullanın
```

## Topluluk

- **Uygulamanın içinde.** Kenar çubuğunun üstündeki kişiler düğmesi, Duolo topluluğunu görevlerinizin yanında açar. Hata bildirin, özellik isteyin ve yanıt alın; işinizden ayrılmadan.
- **WeChat grubu** (Çince). Yeni sürümleri ilk deneyenlerden olmak ve sırada ne olacağına birlikte karar vermek için kodu WeChat ile taratın. Grup kodu yedi gün geçerlidir; süresi dolduysa bizi uygulama içi toplulukta bulabilirsiniz.
- **GitHub.** [Issue'lar](https://github.com/OtterMind/duolo/issues) da okunuyor.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Duolo WeChat grubunun QR kodu"></p>

## Katkıda bulunma

Issue ve pull request'ler memnuniyetle karşılanır. Kodun nasıl düzenlendiği [docs/architecture.md](docs/architecture.md)'de (Çince). Göndermeden önce şunları çalıştırın:

```sh
(cd app && pnpm build)          # tür denetimi ve dil dosyaları
(cd app && pnpm test)           # yerleşim testleri WebKit'te çalışır: bir kez pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # sunucuyu değiştirdiyseniz; önce docker compose up -d çalıştırın
```

Kurallar [AGENTS.md](AGENTS.md)'de: kullanıcıya görünen tüm metinler 14 dilin hepsinde bulunmalı ve masaüstü uygulaması üç sistemin hepsinde çalışmalıdır.

## Lisans

[MIT](LICENSE). Claude ve Claude Code, Anthropic'in ticari markalarıdır; Codex, OpenAI'ın ticari markasıdır. Duolo bağımsız bir projedir ve bu şirketlerin hiçbiriyle, ayrıca Orca ile bağlantılı değildir.
