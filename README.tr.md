<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Bilgisayarınızdaki tüm kodlama ajanları, tek bir yerden yönetilir.</b><br>Her CLI ajanı ve her ACP ajanı: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot ve diğerleri, yan yana, zaten ödediğiniz aboneliklerle.<br>Biri yazar, diğeri inceler, Duolo Bot da her görevi ilerletir.<br>Electron değil, yerel Rust: boyutun yedide biri ya da daha azı, belleğin üçte biri ve CPU'nun yarısı.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Sürüm" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lisans: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=tr">Web sitesi</a> · <a href="#kurulum">Kurulum</a> · <a href="#neden-duolo">Neden Duolo</a> · <a href="#duolo-orca-ve-t3-code-karşılaştırması">Duolo, Orca ve T3 Code karşılaştırması</a> · <a href="docs/guide.md">Kılavuz (İngilizce)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <b>Türkçe</b> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: kenar çubuğunda görevler ve durumları, ana bölmede Claude Code ve değişikliklerinin Codex tarafından incelenmesi"></p>

Duolo, kodlama ajanlarını paralel çalıştırmak için bir masaüstü uygulamasıdır. Her görevin kendi git dalı ve worktree'si vardır, içinde ajanın gerçek CLI'ı çalışır. İkinci bir model işi inceler ve tüm bunları tek bir bot sizin yerinize yürütebilir. Her şey sizin bilgisayarınızda, sizin hesaplarınızla çalışır. macOS, Windows ve Linux, ayrıca [iPhone](https://apps.apple.com/tr/app/duolo/id6839929556) ve [Android](https://play.google.com/store/apps/details?id=io.duolo.app) uygulamaları.

## Neden Duolo

### Tüm ajanlarınız tek bir yerde

- **Her CLI ajanı ve her ACP ajanı, gerçeğiyle.** 43 tanesi yerleşik: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp ve daha fazlası. Diğer komut satırı ajanları Ayarlar → Ajanlar bölümünde komutlarıyla ya da [tek bir dosyayla](docs/agents.md) eklenir. [Agent Client Protocol](https://agentclientprotocol.com) konuşan her ajan da orada, komutuyla ya da ACP Registry'den tek tıkla eklenir. Her biri kendisi olarak, kendi terminalinde ya da aynı oturumun sohbet görünümünde çalışır.
- **Tüm görevler yan yana.** Her görevin kendi dalı ve worktree'si olduğu için ajanlar birbirinin ayağına basmaz, sizin çalışma kopyanıza da dokunmaz. Aynı anda altıya kadar izleyin.
- **Tek satır kimin sizi beklediğini söyler.** Ajanlar durumlarını kendileri bildirir, bu yüzden Duolo'nun ekrandan tahmin etmesi gerekmez. Her görevin satırı çalışıyor, sizi bekliyor, bitti ya da başarısız der; `⌥↓` sizi bekleyen bir sonrakine atlar. Ajanlar güven veya güncelleme sorularında takılmadan başlar.
- **Tek görevde birden çok ajan.** Claude yazar, Codex inceler, yarı yolda Gemini devralır. Bir görevi çatallayıp iki ajanın paralel denemesini de sağlayabilirsiniz. Geri dönün, her ajan kendi konuşmasına kaldığı yerden devam eder.
- **Her yerden yönetin.** Masanızdan, telefonunuzdan, sesle, `duolo` komut satırından ya da SSH üzerinden bir terminal arayüzünden. Hepsi aynı görevlerle çalışır.

### Biri yazar, diğeri inceler

Her diff'i kendiniz okumak zorunda değilsiniz. Herhangi bir ajan, commit edilmemiş değişiklikleri de içeren geçici bir kopyada başka bir ajanın işini inceleyebilir. Bulgular P0'dan (birleştirilince bozulur) P2'ye kadar numaralanır ve tek tıkla yazana geri gider. Yazan her birini yanıtlar: düzeltildi ya da değiştirilmeyecek ve nedeni. Reddettiklerine siz karar verirsiniz. Sonraki tur düzeltmeleri ve o zamandan beri değişenleri kontrol eder, çözülmüş olanı yeniden açmaz. Memnun kaldığınızda aynı pencereden birleştirin ya da pull request açın.

### Tüm görevleriniz için tek bir bot

Kenar çubuğunun en üstüne sabitlenmiş Duolo Bot, başlangıç noktanızdır. Tüm projelerinizde ne istediğinizi ona söyleyin. İşi görevlere böler, birbirine bağlı adımları tek görevde tutar, ajanları seçip başlatır ve kimin neyi aldığını tek satırda söyler. Sonra takip eder: kendine hatırlatıcılar kurar, görevler durduğunda onlara bakar ve yalnızca bir karar gerektiğinde size döner. Büyük planlar onayınızı bekler. Birleştirme, push, pull request ve eklenti kurma her zaman bekler; bu kural bota bırakılmaz, kodla zorunlu kılınır. Nasıl çalışmayı sevdiğinizi düzenleyebileceğiniz bir `memory.md` dosyasında hatırlar ve telefonunuzda gördüğünüz ilk ekran odur.

### Açık bırakacak kadar hafif

Duolo, sistemin kendi WebView'ını kullanan bir Tauri kabuğu içinde Rust çekirdeğidir; telefon uygulamaları yerel Swift ve Kotlin'dir. Bu da onu Electron ve React Native ile yapılmış araçların boyutunun küçük bir kesri yapar: Mac'te 33 MB, Windows'ta 12 MB indirme, iPhone'da 10,5 MB ve Android'de 4,5 MB. On Claude Code görevi açıkken 160–370 MB bellek kullanır; bu, aynı görevler için Orca'nın kullandığının üçte biri ile altıda biri arasıdır ve CPU'su da onunkinin yaklaşık yarısıdır. Boşta duran görevler neredeyse hiçbir şeye mal olmaz. Pencere gizlendiğinde animasyonlar, zamanlayıcılar ve ekran güncellemeleri durur; bir görevin değişiklikleri yalnızca bir şey onları değiştirmiş olabilecekse yeniden sayılır, böylece CPU ve GPU ajanlarınıza kalır. Derleme çıktısı diskte yer kaplayan görev klasörlerini bulmak gibi arka plan kontrolleri sıradan koddur ve token harcamaz.

### Dahası

- **Kodunuzu bilen ses girişi.** `⌥Space`'e basın ve konuşun. Tanıma, görevin dosya adlarını ve kod adlarını bilir, parça parça söylenen adları birleştirir ("use state" → `useState`). Telefonda da çalışır.
- **Kullanım sınırında durmaz.** Birden çok Claude veya ChatGPT hesabıyla giriş yapın. Biri tükenince görev bir sonrakine geçer ve aynı konuşmayı sürdürür.
- **Hiçbir şey kaybolmaz.** Bir görevi kapatmak önce commit edilmemiş değişikliklerini kendi dalına commit eder. Birleştirme, bir şey kaybettirebilecekse kendi çalışma kopyanıza asla dokunmaz.
- **Telefonunuz, uçtan uca şifreli.** Görevleri takip edin, ajanlara yanıt verin, yenilerini başlatın ve geliştirme sunucunuzun sayfasını açın. Duolo sunucusu yalnızca okuyamadığı mesajları iletir.
- **Otomasyonlar.** İşleri bir takvime göre çalıştırın. Bir ajana sadece "her iş günü saat 9'da, …" da diyebilirsiniz.
- Uygulamada, komut satırında, terminal arayüzünde ve telefon uygulamalarında **14 dil**.

Tüm özellikler, kısayollar ve ayarlar [Kılavuz](docs/guide.md)'da (İngilizce).

## Duolo, Orca ve T3 Code karşılaştırması

[Orca](https://github.com/stablyai/orca) ve [T3 Code](https://github.com/pingdotgg/t3code) iyi açık kaynak araçlardır ve geçiş yapmak ucuzdur. Üçü de ajanların gerçek CLI'larını kendi aboneliklerinizle, git worktree'lerinde çalıştırır ve bir telefon uygulamaları vardır. Duolo, Orca'da zaten giriş yaptığınız hesapları kullanabilir ve denerken ikisini de kurulu tutabilirsiniz. Duolo'nun önde olduğu yerler: boyutları onlarınkinin küçük bir kesridir, belleğin üçte birini ve CPU'nun yarısını kullanır, ajanların etrafındaki işin daha fazlasını sizin yerinize yapar.

### Boyutun küçük bir kesri

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| İndirme, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| İndirme, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Mac'te kurulu boyut | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| iPhone uygulaması | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| Android uygulaması | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| Masaüstü uygulamasının temeli | Rust ve sistem WebView'ı | Electron | Electron |
| Telefon uygulamasının temeli | Yerel Swift ve Kotlin | React Native | React Native |

Farkın nedeni: bir Electron uygulaması kendi Chromium ve Node.js kopyasını taşır ve penceresini bunların içinde çalıştırır. Duolo'nun çekirdeği Rust'tır ve penceresi sistemde zaten bulunan WebView'ı kullanır (macOS ve Linux'ta WebKit, Windows'ta WebView2). Telefonda bir React Native uygulaması bir JavaScript motoru, React Native çalışma zamanı ve yerel modüllerini taşır; Android'de ise dört CPU türünün her biri için yerel parçaların bir kopyasını. Duolo'nun uygulamaları sade Swift ve Kotlin'dir.

### Çalışırken daha az bellek ve CPU

Aynı Mac'te, aynı Claude Code görevleriyle Orca'ya karşı (T3 Code'u ölçmedik):

| | Duolo | Orca |
|---|---|---|
| Bellek, 10–16 görev | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, görevler boşta, ortalama | **%1,3** | %2,6 (2×) |
| CPU, üç ajan çalışırken | **%3,5** | %9,9 (2,8×) |
| GPU, görevler boşta | **%0** | %0–1 |
| Açılıştan görevlerin ekrana gelmesine | **1,0 sn** | 1,6 sn |

Duolo hiçbir şey değişmezken sessiz kalır: pencereyi sabit bir tempoyla değil, bir ajan yazdığında ya da bir görevin durumu değiştiğinde günceller ve bir görevin değişikliklerini yalnızca bir şey onları değiştirmiş olabilecekse yeniden sayar.

### Aynı temeller, üstüne daha fazlası

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Temeller** | | | |
| Ajanların gerçek CLI'ları, kendi aboneliklerinizle | ✓ | ✓ | ✓ |
| Görev başına bir git worktree, paralel görevler | ✓ | ✓ | ✓ |
| Birçok ajan ve sizinkilere yer | ✓ her CLI ajanı ve her ACP ajanı (43 yerleşik) | ✓ her CLI ajanı | ✓ her ACP ajanı |
| Diff, birleştirme ve pull request | ✓ | ✓ | ✓ |
| Telefon uygulaması | ✓ yerel | ✓ | ✓ |
| **Duolo'nun daha fazlasını yaptığı yerler** | | | |
| İkinci bir model değişikliği inceler, bulgular tek tıkla geri gider | ✓ turlar halinde, çözülene kadar | Diff'i siz inceler, satırlara yorum yazarsınız | Diff'i siz incelersiniz |
| Tüm projelerinizdeki görevleri yürüten tek bot | ✓ takip eder, bir şey bilgisayarınızdan çıkmadan önce sorar | Bir orkestratör ajan işi çalışanlara böler | – |
| Görevin kod adlarını bilen ses girişi | ✓ otomatik | Sizin tuttuğunuz bir kelime listesiyle dikte | – |
| Görevi yarı yolda konuşmasıyla birlikte başka bir ajana devretmek | ✓ aynı klasörde ya da çatallanıp yan yana | – | ✓ bir başlıkta model değiştirme |
| Kullanım sınırında sonraki hesaba geçiş, aynı konuşma | ✓ | Kullanım takibi ve hesap değiştirme | – |
| Aynı oturumun terminal ve sohbet görünümleri | ✓ | ✓ | – |
| Zamanlanmış otomasyonlar | ✓ | ✓ | – |
| Terminal arayüzü ve komut satırı | ✓ | Komut satırı | – |
| **Onların daha fazlasını yaptığı yerler** | | | |
| Uzak makinelerde ajanlar | – | SSH sunucuları, uzak sunucu, bulut VM'leri | Yerel ağ, Tailscale, T3 Connect |
| Slack, GitHub ve Linear'da botlar | – | ✓ | – |
| Web istemcisi | – | – | ✓ |

İndirme boyutları Duolo 0.2.30 (Apple silicon ve Intel için tek Mac sürümü), Orca 1.4.309 ve T3 Code 0.1.16 (Apple silicon Mac sürümleri) içindir. Kurulu boyutlar, Apple silicon bir Mac'te Duolo 0.2.32, Orca 1.4.301 ve T3 Code 0.1.16'dır. Bellek, CPU, GPU ve başlatma süresi Apple silicon bir Mac'te [scripts/measure-resources.py](scripts/measure-resources.py) ile ölçüldü: Duolo 0.2.34'e karşı Orca 1.4.301, her biri boş bir veri klasörüyle sıfırdan başlatıldı ve birer mesaja yanıt vermiş on Claude Code görevi çalıştırıldı. Her sayı, ajanlar hariç, uygulamanın kendi süreçlerinin ve çalıştırdığı git komutlarının 60 saniyesidir; pencere öndeyken, örtülüyken ya da gizliyken ölçüldü. Duolo'nun belleği açık görev yokken 160 MB, bir görevin terminali ekrandayken 320–370 MB'tır (16 görev); Orca'nınki penceresi ne gösterirse göstersin 940–1.060 MB'ta kaldı. Boştaki CPU, Duolo için on dakikanın (çoğu dakikada %0,3–0,5, değişiklikleri yeniden saydığı dakikada yaklaşık %4), Orca için beş dakikanın (çoğu dakikada %1,3–2,2, en fazla %6,7) ortalamasıdır. "Çalışırken", pencereler gizliyken her biri saniyede bir satır yazdıran bir komut çalıştıran üç ajan demektir. Başlatma süresi beş açılışın ortancasıdır; o sırada başlatılan bir ajan, terminalde olduğu gibi oturum açma kabuğunuzun değişkenlerini de bekler. Telefon boyutları App Store boyutu ve GitHub'daki evrensel APK'dır (Google Play yalnızca telefonunuza uygun kısmı indirir; React Native uygulamalarında bu daha küçüktür). Özellikler her projenin Aralık 2026'daki README'sinden ve web sitesinden alınmıştır; "–" orada bulamadığımız anlamına gelir. Hızlı ilerliyorlar, en güncel bilgi için sitelerine bakın.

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

**Telefon:** Duolo'yu [App Store](https://apps.apple.com/tr/app/duolo/id6839929556) veya [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app)'den (ya da en son sürümdeki `.apk` ile) yükleyin, ardından bilgisayarınızda Ayarlar → Telefon'daki QR kodunu taratın.

Ayrıca git ve en az bir ajan CLI'ı gerekir. Duolo, Claude Code ve Codex'i sizin için kurabilir ve Claude veya ChatGPT hesabınızla giriş yapmanızı sağlayabilir. Kurulum seçenekleri, tüm paketler, sunucular için yalnızca komut satırı kurulumu ve kaynaktan derleme [Kılavuz](docs/guide.md#install)'da (İngilizce).

## Hızlı başlangıç

1. **Proje ekleyin** (`⌘O`): bir klasör açın, GitHub'dan klonlayın ya da Duolo'nun bilgisayarınızda bulduğu bir depoyu seçin.
2. **Görevi anlatın** (`⌘N`): ne istediğinizi yazın ya da söyleyin ve Enter'a basın. Duolo bir dal ve worktree oluşturur ve ajanı başlatır. Ya da Duolo Bot'a söyleyin, görevleri sizin için o başlatsın.
3. **İnceleyin** (`⌘⇧R`): ikinci bir ajan değişikliği inceler, siz de bulgularını geri gönderirsiniz. Sonra dalı birleştirmek ya da pull request oluşturmak için Değişiklikler'i açın.

Komut satırından:

```sh
cd ~/code/shop
duolo                                                          # Duolo'yu bu depoyla aç
duolo new "Siparişleri CSV olarak dışa aktar, tarihe göre filtrele"   # uygulamayı açmadan görev oluştur
duolo new --issue 123                                          # GitHub issue #123'ten görev oluştur
duolo review 3 -r codex                                        # 3. görevi Codex'e incelet
duolo handoff 3 --to gemini --fork                             # Gemini yeni bir görevde dener; 3. görev devam eder
duolo pr 3                                                     # 3. görevin dalını push'la ve pull request aç
duolo tui                                                      # terminal arayüzü, SSH üzerinden kullanışlı
```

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

[MIT](LICENSE). Claude ve Claude Code, Anthropic'in ticari markalarıdır; Codex, OpenAI'ın ticari markasıdır. Duolo bağımsız bir projedir ve bu şirketlerin hiçbiriyle, ayrıca Orca veya T3 Code ile bağlantılı değildir.
