# One-line install of Duolo on Windows, in PowerShell:
#   irm $env:DUOLO_PUBLIC_URL/install.ps1 | iex
#   $env:DUOLO_VERSION = '0.2.15'; irm $env:DUOLO_PUBLIC_URL/install.ps1 | iex
#   & ([scriptblock]::Create((irm $env:DUOLO_PUBLIC_URL/install.ps1))) -Uninstall
#
# Downloads the signed setup program from GitHub Releases, checks its SHA-256 and Authenticode signature, runs it
# silently (it installs for the current user, no administrator rights needed), then sets up the `duolo` command:
# the same ~/.duolo/bin/duolo.cmd the app writes itself (install_cli in crates/duolo-app/src/platform.rs), added to
# the user's PATH. The app then updates itself; running this again also updates it.
#
# It runs inside the caller's PowerShell session (`iex`), so it never calls `exit` (that would close the window)
# and keeps its settings inside functions.
# User-facing text lives in locales/*.json (install.*). The "generated messages" block below is written by
# server/scripts/install-messages.mjs; don't edit it by hand.

param(
  [string]$Version = $env:DUOLO_VERSION,
  [switch]$Uninstall,
  [switch]$NoModifyPath
)

# BEGIN generated messages
$Messages = @{
  'en' = @{
    'install.cliReady' = 'The duolo command is ready: {path}'
    'install.downloading' = 'Downloading Duolo {version}…'
    'install.errChecksum' = '{file} did not download correctly (the checksum doesn''t match). Try again.'
    'install.errDownload' = 'Could not download {url}. Check your network connection and try again.'
    'install.errInstaller' = 'The installer failed (exit code {code}).'
    'install.errNoChecksum' = 'Could not get the checksum of {file}, so the download can''t be verified. Try again later.'
    'install.errOsWindows' = 'This script installs Duolo on Windows. On macOS and Linux, run: {command}'
    'install.errRunning' = 'Duolo is running. Quit it, then run the command again.'
    'install.errSignature' = 'The installer''s signature is not valid, so it was not run. Download Duolo from {url} instead.'
    'install.errVersion' = 'Duolo {version} was not found. See the available versions at {url}'
    'install.installed' = 'Installed Duolo {version} in {path}'
    'install.installing' = 'Installing Duolo {version}…'
    'install.needGit' = 'git was not found. Install it before using Duolo.'
    'install.next' = 'Open Duolo, or run duolo in a git repository.'
    'install.notInstalled' = 'Duolo is not installed.'
    'install.pathAddedWindows' = 'Added {dir} to your PATH. Open a new terminal to use the duolo command.'
    'install.pathManual' = 'To use the duolo command, add {dir} to your PATH.'
    'install.uninstalled' = 'Duolo was removed. Your tasks and settings are still in {path}; delete that folder to remove them too.'
    'install.upToDate' = 'Duolo {version} is already installed in {path}'
  }
  'de' = @{
    'install.cliReady' = 'Der Befehl duolo ist bereit: {path}'
    'install.downloading' = 'Duolo {version} wird heruntergeladen…'
    'install.errChecksum' = '{file} wurde nicht korrekt heruntergeladen (die Prüfsumme stimmt nicht). Versuche es erneut.'
    'install.errDownload' = '{url} konnte nicht heruntergeladen werden. Prüfe deine Internetverbindung und versuche es erneut.'
    'install.errInstaller' = 'Das Installationsprogramm ist fehlgeschlagen (Exit-Code {code}).'
    'install.errNoChecksum' = 'Die Prüfsumme von {file} ist nicht abrufbar, daher kann der Download nicht geprüft werden. Versuche es später erneut.'
    'install.errOsWindows' = 'Dieses Skript installiert Duolo unter Windows. Unter macOS und Linux führe aus: {command}'
    'install.errRunning' = 'Duolo läuft. Beende es und führe den Befehl dann erneut aus.'
    'install.errSignature' = 'Die Signatur des Installationsprogramms ist ungültig, daher wurde es nicht ausgeführt. Lade Duolo stattdessen von {url} herunter.'
    'install.errVersion' = 'Duolo {version} wurde nicht gefunden. Die verfügbaren Versionen findest du unter {url}'
    'install.installed' = 'Duolo {version} wurde in {path} installiert'
    'install.installing' = 'Duolo {version} wird installiert…'
    'install.needGit' = 'git wurde nicht gefunden. Installiere es, bevor du Duolo verwendest.'
    'install.next' = 'Öffne Duolo oder führe duolo in einem git-Repository aus.'
    'install.notInstalled' = 'Duolo ist nicht installiert.'
    'install.pathAddedWindows' = '{dir} wurde zu deinem PATH hinzugefügt. Öffne ein neues Terminal, um den Befehl duolo zu verwenden.'
    'install.pathManual' = 'Um den Befehl duolo zu verwenden, füge {dir} zu deinem PATH hinzu.'
    'install.uninstalled' = 'Duolo wurde entfernt. Deine Aufgaben und Einstellungen liegen weiterhin in {path}; lösche diesen Ordner, um sie ebenfalls zu entfernen.'
    'install.upToDate' = 'Duolo {version} ist bereits in {path} installiert'
  }
  'es' = @{
    'install.cliReady' = 'El comando duolo está listo: {path}'
    'install.downloading' = 'Descargando Duolo {version}…'
    'install.errChecksum' = '{file} no se descargó bien (la suma de comprobación no coincide). Vuelve a intentarlo.'
    'install.errDownload' = 'No se pudo descargar {url}. Comprueba tu conexión y vuelve a intentarlo.'
    'install.errInstaller' = 'El instalador falló (código de salida {code}).'
    'install.errNoChecksum' = 'No se pudo obtener la suma de comprobación de {file}, así que no se puede verificar la descarga. Inténtalo más tarde.'
    'install.errOsWindows' = 'Este script instala Duolo en Windows. En macOS y Linux, ejecuta: {command}'
    'install.errRunning' = 'Duolo está abierto. Ciérralo y vuelve a ejecutar el comando.'
    'install.errSignature' = 'La firma del instalador no es válida, así que no se ejecutó. Descarga Duolo desde {url}.'
    'install.errVersion' = 'No se encontró Duolo {version}. Consulta las versiones disponibles en {url}'
    'install.installed' = 'Duolo {version} instalado en {path}'
    'install.installing' = 'Instalando Duolo {version}…'
    'install.needGit' = 'No se encontró git. Instálalo antes de usar Duolo.'
    'install.next' = 'Abre Duolo o ejecuta duolo en un repositorio git.'
    'install.notInstalled' = 'Duolo no está instalado.'
    'install.pathAddedWindows' = 'Se añadió {dir} a tu PATH. Abre una terminal nueva para usar el comando duolo.'
    'install.pathManual' = 'Para usar el comando duolo, añade {dir} a tu PATH.'
    'install.uninstalled' = 'Duolo se ha eliminado. Tus tareas y ajustes siguen en {path}; borra esa carpeta para eliminarlos también.'
    'install.upToDate' = 'Duolo {version} ya está instalado en {path}'
  }
  'fr' = @{
    'install.cliReady' = 'La commande duolo est prête : {path}'
    'install.downloading' = 'Téléchargement de Duolo {version}…'
    'install.errChecksum' = '{file} n''a pas été téléchargé correctement (la somme de contrôle ne correspond pas). Réessayez.'
    'install.errDownload' = 'Impossible de télécharger {url}. Vérifiez votre connexion et réessayez.'
    'install.errInstaller' = 'L''installateur a échoué (code de sortie {code}).'
    'install.errNoChecksum' = 'Impossible d''obtenir la somme de contrôle de {file} ; le téléchargement ne peut pas être vérifié. Réessayez plus tard.'
    'install.errOsWindows' = 'Ce script installe Duolo sous Windows. Sur macOS et Linux, lancez : {command}'
    'install.errRunning' = 'Duolo est ouvert. Quittez-le, puis relancez la commande.'
    'install.errSignature' = 'La signature de l''installateur n''est pas valide, il n''a donc pas été lancé. Téléchargez plutôt Duolo depuis {url}.'
    'install.errVersion' = 'Duolo {version} est introuvable. Consultez les versions disponibles sur {url}'
    'install.installed' = 'Duolo {version} est installé dans {path}'
    'install.installing' = 'Installation de Duolo {version}…'
    'install.needGit' = 'git est introuvable. Installez-le avant d''utiliser Duolo.'
    'install.next' = 'Ouvrez Duolo, ou lancez duolo dans un dépôt git.'
    'install.notInstalled' = 'Duolo n''est pas installé.'
    'install.pathAddedWindows' = '{dir} a été ajouté à votre PATH. Ouvrez un nouveau terminal pour utiliser la commande duolo.'
    'install.pathManual' = 'Pour utiliser la commande duolo, ajoutez {dir} à votre PATH.'
    'install.uninstalled' = 'Duolo a été supprimé. Vos tâches et réglages sont toujours dans {path} ; supprimez ce dossier pour les effacer aussi.'
    'install.upToDate' = 'Duolo {version} est déjà installé dans {path}'
  }
  'id' = @{
    'install.cliReady' = 'Perintah duolo siap dipakai: {path}'
    'install.downloading' = 'Mengunduh Duolo {version}…'
    'install.errChecksum' = '{file} tidak terunduh dengan benar (checksum tidak cocok). Coba lagi.'
    'install.errDownload' = 'Tidak dapat mengunduh {url}. Periksa koneksi jaringan lalu coba lagi.'
    'install.errInstaller' = 'Pemasang gagal (kode keluar {code}).'
    'install.errNoChecksum' = 'Tidak bisa mendapatkan checksum {file}, jadi unduhan tidak dapat diverifikasi. Coba lagi nanti.'
    'install.errOsWindows' = 'Skrip ini memasang Duolo di Windows. Di macOS dan Linux, jalankan: {command}'
    'install.errRunning' = 'Duolo sedang berjalan. Tutup dulu, lalu jalankan perintahnya lagi.'
    'install.errSignature' = 'Tanda tangan pemasang tidak valid, jadi tidak dijalankan. Unduh Duolo dari {url} saja.'
    'install.errVersion' = 'Duolo {version} tidak ditemukan. Lihat versi yang tersedia di {url}'
    'install.installed' = 'Duolo {version} terpasang di {path}'
    'install.installing' = 'Memasang Duolo {version}…'
    'install.needGit' = 'git tidak ditemukan. Pasang git sebelum memakai Duolo.'
    'install.next' = 'Buka Duolo, atau jalankan duolo di repositori git.'
    'install.notInstalled' = 'Duolo tidak terpasang.'
    'install.pathAddedWindows' = '{dir} ditambahkan ke PATH. Buka terminal baru untuk memakai perintah duolo.'
    'install.pathManual' = 'Untuk memakai perintah duolo, tambahkan {dir} ke PATH.'
    'install.uninstalled' = 'Duolo telah dihapus. Tugas dan pengaturan Anda masih ada di {path}; hapus folder itu untuk menghapusnya juga.'
    'install.upToDate' = 'Duolo {version} sudah terpasang di {path}'
  }
  'it' = @{
    'install.cliReady' = 'Il comando duolo è pronto: {path}'
    'install.downloading' = 'Download di Duolo {version}…'
    'install.errChecksum' = '{file} non è stato scaricato correttamente (il checksum non corrisponde). Riprova.'
    'install.errDownload' = 'Impossibile scaricare {url}. Controlla la connessione e riprova.'
    'install.errInstaller' = 'Il programma di installazione non è riuscito (codice di uscita {code}).'
    'install.errNoChecksum' = 'Impossibile ottenere il checksum di {file}, quindi il download non può essere verificato. Riprova più tardi.'
    'install.errOsWindows' = 'Questo script installa Duolo su Windows. Su macOS e Linux esegui: {command}'
    'install.errRunning' = 'Duolo è aperto. Chiudilo, poi esegui di nuovo il comando.'
    'install.errSignature' = 'La firma del programma di installazione non è valida, quindi non è stato eseguito. Scarica Duolo da {url}.'
    'install.errVersion' = 'Duolo {version} non trovato. Vedi le versioni disponibili su {url}'
    'install.installed' = 'Duolo {version} installato in {path}'
    'install.installing' = 'Installazione di Duolo {version}…'
    'install.needGit' = 'git non trovato. Installalo prima di usare Duolo.'
    'install.next' = 'Apri Duolo, oppure esegui duolo in un repository git.'
    'install.notInstalled' = 'Duolo non è installato.'
    'install.pathAddedWindows' = '{dir} aggiunto al PATH. Apri un nuovo terminale per usare il comando duolo.'
    'install.pathManual' = 'Per usare il comando duolo, aggiungi {dir} al PATH.'
    'install.uninstalled' = 'Duolo è stato rimosso. Attività e impostazioni sono ancora in {path}; elimina quella cartella per rimuoverle.'
    'install.upToDate' = 'Duolo {version} è già installato in {path}'
  }
  'ja' = @{
    'install.cliReady' = 'duolo コマンドが使えます: {path}'
    'install.downloading' = 'Duolo {version} をダウンロードしています…'
    'install.errChecksum' = '{file} が正しくダウンロードされませんでした（チェックサムが一致しません）。やり直してください。'
    'install.errDownload' = '{url} をダウンロードできませんでした。ネットワーク接続を確認してやり直してください。'
    'install.errInstaller' = 'インストーラーが失敗しました（終了コード {code}）。'
    'install.errNoChecksum' = '{file} のチェックサムを取得できず、ダウンロードを検証できません。しばらくしてからやり直してください。'
    'install.errOsWindows' = 'このスクリプトは Windows に Duolo をインストールします。macOS と Linux では次を実行してください: {command}'
    'install.errRunning' = 'Duolo が実行中です。終了してから、もう一度コマンドを実行してください。'
    'install.errSignature' = 'インストーラーの署名が無効なため、実行しませんでした。{url} から Duolo をダウンロードしてください。'
    'install.errVersion' = 'Duolo {version} が見つかりません。利用できるバージョンは {url} を見てください'
    'install.installed' = 'Duolo {version} をインストールしました: {path}'
    'install.installing' = 'Duolo {version} をインストールしています…'
    'install.needGit' = 'git が見つかりません。Duolo を使う前にインストールしてください。'
    'install.next' = 'Duolo を開くか、git リポジトリで duolo を実行してください。'
    'install.notInstalled' = 'Duolo はインストールされていません。'
    'install.pathAddedWindows' = '{dir} を PATH に追加しました。新しいターミナルを開くと duolo コマンドが使えます。'
    'install.pathManual' = 'duolo コマンドを使うには、{dir} を PATH に追加してください。'
    'install.uninstalled' = 'Duolo を削除しました。タスクと設定は {path} に残っています。これも消すにはこのフォルダを削除してください。'
    'install.upToDate' = 'Duolo {version} はすでにインストールされています: {path}'
  }
  'ko' = @{
    'install.cliReady' = 'duolo 명령을 사용할 수 있습니다: {path}'
    'install.downloading' = 'Duolo {version} 다운로드 중…'
    'install.errChecksum' = '{file}이(가) 제대로 다운로드되지 않았습니다(체크섬 불일치). 다시 시도하세요.'
    'install.errDownload' = '{url}을(를) 다운로드할 수 없습니다. 네트워크 연결을 확인하고 다시 시도하세요.'
    'install.errInstaller' = '설치 프로그램이 실패했습니다(종료 코드 {code}).'
    'install.errNoChecksum' = '{file}의 체크섬을 가져올 수 없어 다운로드를 확인할 수 없습니다. 잠시 후 다시 시도하세요.'
    'install.errOsWindows' = '이 스크립트는 Windows에 Duolo를 설치합니다. macOS와 Linux에서는 다음을 실행하세요: {command}'
    'install.errRunning' = 'Duolo가 실행 중입니다. 종료한 뒤 명령을 다시 실행하세요.'
    'install.errSignature' = '설치 프로그램의 서명이 유효하지 않아 실행하지 않았습니다. 대신 {url}에서 Duolo를 다운로드하세요.'
    'install.errVersion' = 'Duolo {version}을(를) 찾을 수 없습니다. 사용할 수 있는 버전은 {url}에서 확인하세요'
    'install.installed' = 'Duolo {version}을(를) 설치했습니다: {path}'
    'install.installing' = 'Duolo {version} 설치 중…'
    'install.needGit' = 'git을 찾을 수 없습니다. Duolo를 쓰기 전에 설치하세요.'
    'install.next' = 'Duolo를 열거나 git 저장소에서 duolo를 실행하세요.'
    'install.notInstalled' = 'Duolo가 설치되어 있지 않습니다.'
    'install.pathAddedWindows' = '{dir}을(를) PATH에 추가했습니다. 새 터미널을 열면 duolo 명령을 쓸 수 있습니다.'
    'install.pathManual' = 'duolo 명령을 쓰려면 {dir}을(를) PATH에 추가하세요.'
    'install.uninstalled' = 'Duolo를 제거했습니다. 작업과 설정은 {path}에 남아 있습니다. 함께 지우려면 이 폴더를 삭제하세요.'
    'install.upToDate' = 'Duolo {version}이(가) 이미 설치되어 있습니다: {path}'
  }
  'pt-BR' = @{
    'install.cliReady' = 'O comando duolo está pronto: {path}'
    'install.downloading' = 'Baixando o Duolo {version}…'
    'install.errChecksum' = '{file} não foi baixado corretamente (o checksum não confere). Tente novamente.'
    'install.errDownload' = 'Não foi possível baixar {url}. Verifique sua conexão e tente novamente.'
    'install.errInstaller' = 'O instalador falhou (código de saída {code}).'
    'install.errNoChecksum' = 'Não foi possível obter o checksum de {file}, então o download não pode ser verificado. Tente mais tarde.'
    'install.errOsWindows' = 'Este script instala o Duolo no Windows. No macOS e no Linux, execute: {command}'
    'install.errRunning' = 'O Duolo está aberto. Feche-o e execute o comando novamente.'
    'install.errSignature' = 'A assinatura do instalador não é válida, então ele não foi executado. Baixe o Duolo em {url}.'
    'install.errVersion' = 'O Duolo {version} não foi encontrado. Veja as versões disponíveis em {url}'
    'install.installed' = 'Duolo {version} instalado em {path}'
    'install.installing' = 'Instalando o Duolo {version}…'
    'install.needGit' = 'O git não foi encontrado. Instale-o antes de usar o Duolo.'
    'install.next' = 'Abra o Duolo ou execute duolo em um repositório git.'
    'install.notInstalled' = 'O Duolo não está instalado.'
    'install.pathAddedWindows' = '{dir} foi adicionado ao seu PATH. Abra um novo terminal para usar o comando duolo.'
    'install.pathManual' = 'Para usar o comando duolo, adicione {dir} ao seu PATH.'
    'install.uninstalled' = 'O Duolo foi removido. Suas tarefas e configurações continuam em {path}; apague essa pasta para removê-las também.'
    'install.upToDate' = 'O Duolo {version} já está instalado em {path}'
  }
  'ru' = @{
    'install.cliReady' = 'Команда duolo готова: {path}'
    'install.downloading' = 'Загрузка Duolo {version}…'
    'install.errChecksum' = '{file} загружен с ошибками (контрольная сумма не совпадает). Повторите попытку.'
    'install.errDownload' = 'Не удалось загрузить {url}. Проверьте подключение к сети и повторите.'
    'install.errInstaller' = 'Установщик завершился с ошибкой (код выхода {code}).'
    'install.errNoChecksum' = 'Не удалось получить контрольную сумму {file}, поэтому загрузку нельзя проверить. Повторите позже.'
    'install.errOsWindows' = 'Этот скрипт устанавливает Duolo в Windows. На macOS и Linux выполните: {command}'
    'install.errRunning' = 'Duolo запущен. Закройте его и выполните команду ещё раз.'
    'install.errSignature' = 'Подпись установщика недействительна, поэтому он не был запущен. Скачайте Duolo с {url}.'
    'install.errVersion' = 'Duolo {version} не найден. Доступные версии: {url}'
    'install.installed' = 'Duolo {version} установлен в {path}'
    'install.installing' = 'Установка Duolo {version}…'
    'install.needGit' = 'git не найден. Установите его, прежде чем пользоваться Duolo.'
    'install.next' = 'Откройте Duolo или выполните duolo в git-репозитории.'
    'install.notInstalled' = 'Duolo не установлен.'
    'install.pathAddedWindows' = '{dir} добавлен в PATH. Откройте новый терминал, чтобы пользоваться командой duolo.'
    'install.pathManual' = 'Чтобы пользоваться командой duolo, добавьте {dir} в PATH.'
    'install.uninstalled' = 'Duolo удалён. Задачи и настройки остались в {path}; удалите эту папку, чтобы стереть и их.'
    'install.upToDate' = 'Duolo {version} уже установлен в {path}'
  }
  'tr' = @{
    'install.cliReady' = 'duolo komutu hazır: {path}'
    'install.downloading' = 'Duolo {version} indiriliyor…'
    'install.errChecksum' = '{file} düzgün indirilmedi (sağlama toplamı eşleşmiyor). Tekrar dene.'
    'install.errDownload' = '{url} indirilemedi. Ağ bağlantını kontrol edip tekrar dene.'
    'install.errInstaller' = 'Kurulum programı başarısız oldu (çıkış kodu {code}).'
    'install.errNoChecksum' = '{file} için sağlama toplamı alınamadı, bu yüzden indirme doğrulanamıyor. Daha sonra tekrar dene.'
    'install.errOsWindows' = 'Bu betik Duolo''yu Windows''a kurar. macOS ve Linux''ta şunu çalıştır: {command}'
    'install.errRunning' = 'Duolo çalışıyor. Kapat, sonra komutu yeniden çalıştır.'
    'install.errSignature' = 'Kurulum programının imzası geçerli değil, bu yüzden çalıştırılmadı. Duolo''yu bunun yerine {url} adresinden indir.'
    'install.errVersion' = 'Duolo {version} bulunamadı. Mevcut sürümler için: {url}'
    'install.installed' = 'Duolo {version} kuruldu: {path}'
    'install.installing' = 'Duolo {version} kuruluyor…'
    'install.needGit' = 'git bulunamadı. Duolo''yu kullanmadan önce kur.'
    'install.next' = 'Duolo''yu aç ya da bir git deposunda duolo çalıştır.'
    'install.notInstalled' = 'Duolo kurulu değil.'
    'install.pathAddedWindows' = '{dir} PATH''e eklendi. duolo komutunu kullanmak için yeni bir terminal aç.'
    'install.pathManual' = 'duolo komutunu kullanmak için {dir} klasörünü PATH''e ekle.'
    'install.uninstalled' = 'Duolo kaldırıldı. Görevlerin ve ayarların hâlâ {path} içinde; onları da silmek için bu klasörü sil.'
    'install.upToDate' = 'Duolo {version} zaten kurulu: {path}'
  }
  'vi' = @{
    'install.cliReady' = 'Lệnh duolo đã sẵn sàng: {path}'
    'install.downloading' = 'Đang tải Duolo {version}…'
    'install.errChecksum' = '{file} tải về không đúng (checksum không khớp). Hãy thử lại.'
    'install.errDownload' = 'Không tải được {url}. Hãy kiểm tra kết nối mạng rồi thử lại.'
    'install.errInstaller' = 'Trình cài đặt bị lỗi (mã thoát {code}).'
    'install.errNoChecksum' = 'Không lấy được checksum của {file} nên không thể kiểm tra bản tải về. Hãy thử lại sau.'
    'install.errOsWindows' = 'Script này cài Duolo trên Windows. Trên macOS và Linux, hãy chạy: {command}'
    'install.errRunning' = 'Duolo đang chạy. Hãy thoát rồi chạy lại lệnh.'
    'install.errSignature' = 'Chữ ký của trình cài đặt không hợp lệ nên đã không chạy. Hãy tải Duolo từ {url}.'
    'install.errVersion' = 'Không tìm thấy Duolo {version}. Xem các phiên bản có sẵn tại {url}'
    'install.installed' = 'Đã cài Duolo {version} vào {path}'
    'install.installing' = 'Đang cài Duolo {version}…'
    'install.needGit' = 'Không tìm thấy git. Hãy cài git trước khi dùng Duolo.'
    'install.next' = 'Mở Duolo, hoặc chạy duolo trong một kho git.'
    'install.notInstalled' = 'Duolo chưa được cài.'
    'install.pathAddedWindows' = 'Đã thêm {dir} vào PATH. Mở một terminal mới để dùng lệnh duolo.'
    'install.pathManual' = 'Để dùng lệnh duolo, hãy thêm {dir} vào PATH.'
    'install.uninstalled' = 'Đã gỡ Duolo. Tác vụ và cài đặt vẫn nằm trong {path}; xóa thư mục đó nếu muốn xóa luôn.'
    'install.upToDate' = 'Duolo {version} đã được cài trong {path}'
  }
  'zh-CN' = @{
    'install.cliReady' = 'duolo 命令可以用了：{path}'
    'install.downloading' = '正在下载 Duolo {version}…'
    'install.errChecksum' = '{file} 没有下载完整（校验和不一致），请再试一次。'
    'install.errDownload' = '无法下载 {url}。请检查网络后再试。'
    'install.errInstaller' = '安装程序出错了（退出码 {code}）。'
    'install.errNoChecksum' = '拿不到 {file} 的校验和，没法确认下载是否完整。请稍后再试。'
    'install.errOsWindows' = '这个脚本在 Windows 上安装 Duolo。macOS 和 Linux 上请运行：{command}'
    'install.errRunning' = 'Duolo 正在运行。请先退出，再运行一次这条命令。'
    'install.errSignature' = '安装程序的签名无效，没有运行它。请改从 {url} 下载 Duolo。'
    'install.errVersion' = '没有找到 Duolo {version}。可用的版本见 {url}'
    'install.installed' = '已安装 Duolo {version}：{path}'
    'install.installing' = '正在安装 Duolo {version}…'
    'install.needGit' = '没有找到 git。使用 Duolo 前请先安装它。'
    'install.next' = '打开 Duolo，或者在 git 仓库里运行 duolo。'
    'install.notInstalled' = '没有安装 Duolo。'
    'install.pathAddedWindows' = '已把 {dir} 加到 PATH。打开一个新终端就能用 duolo 命令。'
    'install.pathManual' = '要用 duolo 命令，请把 {dir} 加到 PATH。'
    'install.uninstalled' = '已卸载 Duolo。任务和设置还在 {path}，要一起删掉的话删除这个文件夹。'
    'install.upToDate' = 'Duolo {version} 已经装好了：{path}'
  }
  'zh-TW' = @{
    'install.cliReady' = 'duolo 指令可以用了：{path}'
    'install.downloading' = '正在下載 Duolo {version}…'
    'install.errChecksum' = '{file} 沒有下載完整（總和檢查碼不一致），請再試一次。'
    'install.errDownload' = '無法下載 {url}。請檢查網路後再試。'
    'install.errInstaller' = '安裝程式出錯了（結束代碼 {code}）。'
    'install.errNoChecksum' = '取不到 {file} 的總和檢查碼，無法確認下載是否完整。請稍後再試。'
    'install.errOsWindows' = '這個腳本在 Windows 上安裝 Duolo。macOS 和 Linux 上請執行：{command}'
    'install.errRunning' = 'Duolo 正在執行。請先結束它，再執行一次這個指令。'
    'install.errSignature' = '安裝程式的簽章無效，沒有執行它。請改從 {url} 下載 Duolo。'
    'install.errVersion' = '找不到 Duolo {version}。可用的版本見 {url}'
    'install.installed' = '已安裝 Duolo {version}：{path}'
    'install.installing' = '正在安裝 Duolo {version}…'
    'install.needGit' = '找不到 git。使用 Duolo 前請先安裝它。'
    'install.next' = '開啟 Duolo，或在 git 儲存庫裡執行 duolo。'
    'install.notInstalled' = '沒有安裝 Duolo。'
    'install.pathAddedWindows' = '已把 {dir} 加到 PATH。開啟一個新終端機就能用 duolo 指令。'
    'install.pathManual' = '要用 duolo 指令，請把 {dir} 加到 PATH。'
    'install.uninstalled' = '已解除安裝 Duolo。任務和設定還在 {path}，要一起刪掉的話刪除這個資料夾。'
    'install.upToDate' = 'Duolo {version} 已經裝好了：{path}'
  }
}
# END generated messages

$DuoloRepo = 'OtterMind/duolo'
$DuoloBase = if ($env:DUOLO_DOWNLOAD_BASE) { $env:DUOLO_DOWNLOAD_BASE } else { "https://github.com/$DuoloRepo/releases" }
$DuoloApi = if ($env:DUOLO_API_BASE) { $env:DUOLO_API_BASE } else { "https://api.github.com/repos/$DuoloRepo/releases" }
$DuoloStop = 'duolo-install-stopped'

# Language: the one picked in the app's settings (unless "auto"), then Windows' display language.
# Mapped like duolo_core::i18n::match_locale.
function Get-DuoloLanguage {
  $tag = ''
  $settings = Join-Path (Get-DuoloHome) 'settings.json'
  if (Test-Path $settings) {
    try { $tag = [string](Get-Content -Raw $settings | ConvertFrom-Json).language } catch { $tag = '' }
    if ($tag -eq 'auto') { $tag = '' }
  }
  if (-not $tag) { $tag = (Get-UICulture).Name }
  $tag = $tag.ToLowerInvariant().Replace('_', '-')
  if ($tag.StartsWith('zh')) {
    if ($tag -match 'hant|tw|hk|mo') { return 'zh-TW' } else { return 'zh-CN' }
  }
  if ($tag.StartsWith('pt')) { return 'pt-BR' }
  $base = $tag.Split('-')[0]
  if ($Messages.ContainsKey($base)) { return $base }
  return 'en'
}

function Get-DuoloHome {
  if ($env:DUOLO_HOME) { return $env:DUOLO_HOME }
  return Join-Path $HOME '.duolo'
}

# Message in the user's language (English if missing), with `{name}` replaced by the given values.
function Get-Text([string]$Key, [hashtable]$Vars = @{}) {
  $text = $Messages[$script:DuoloLang][$Key]
  if (-not $text) { $text = $Messages['en'][$Key] }
  if (-not $text) { $text = $Key }
  foreach ($name in $Vars.Keys) { $text = $text.Replace("{$name}", [string]$Vars[$name]) }
  return $text
}

function Say([string]$Key, [hashtable]$Vars = @{}) { Write-Host (Get-Text $Key $Vars) }
function Warn([string]$Key, [hashtable]$Vars = @{}) { Write-Host ('! ' + (Get-Text $Key $Vars)) -ForegroundColor Yellow }
function Stop-Install([string]$Key, [hashtable]$Vars = @{}) {
  Write-Host ('x ' + (Get-Text $Key $Vars)) -ForegroundColor Red
  throw $DuoloStop
}

function Get-File([string]$Url, [string]$Path) {
  Invoke-WebRequest -Uri $Url -OutFile $Path -UseBasicParsing
}

# SHA-256 of a release file: from its .sha256 file, or (older releases) from the digest GitHub records.
function Get-ExpectedHash([string]$Name, [string]$Dir) {
  try {
    Get-File "$DuoloBase/download/v$script:DuoloVersion/$Name.sha256" (Join-Path $Dir 'sum')
    $line = (Get-Content (Join-Path $Dir 'sum') -TotalCount 1)
    if ($line -match '^([0-9a-fA-F]{64})') { return $Matches[1].ToLowerInvariant() }
  } catch { }
  try {
    $release = Invoke-RestMethod -Uri "$DuoloApi/tags/v$script:DuoloVersion" -UseBasicParsing
    $asset = @($release.assets | Where-Object { $_.name -ceq $Name })
    if ($asset.Count -eq 1 -and $asset[0].digest -match '^sha256:([0-9a-f]{64})$') { return $Matches[1] }
  } catch { }
  return ''
}

# The folder Duolo is installed in: the one picked in the setup program, which keeps it here, or else its default.
function Get-DuoloAppDir {
  $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Duolo'
  $dir = [string](Get-ItemProperty -Path $key -ErrorAction SilentlyContinue).InstallLocation
  if ($dir) { return $dir.Trim('"') }
  return Join-Path $env:LOCALAPPDATA 'Duolo'
}

function Get-RunningDuolo([string]$Exe) {
  @(Get-Process -Name Duolo -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Exe })
}

function Install-DuoloApp([string]$Dir) {
  $appDir = Get-DuoloAppDir
  $exe = [IO.Path]::Combine($appDir, 'Duolo.exe') # Join-Path fails when the drive is gone
  if (Test-Path $exe) {
    $installed = (Get-Item $exe).VersionInfo.ProductVersion
    if ($installed -eq $script:DuoloVersion) {
      Say "install.upToDate" @{ version = $script:DuoloVersion; path = $appDir }
      return $exe
    }
    if ((Get-RunningDuolo $exe).Count -gt 0) { Stop-Install "install.errRunning" }
  }
  $name = "Duolo_$($script:DuoloVersion)_x64-setup.exe"
  $setup = Join-Path $Dir $name
  $url = "$DuoloBase/download/v$script:DuoloVersion/$name"
  Say "install.downloading" @{ version = $script:DuoloVersion }
  try {
    Get-File $url $setup
  } catch {
    if ($script:DuoloPinned) { Stop-Install "install.errVersion" @{ version = $script:DuoloVersion; url = "https://github.com/$DuoloRepo/releases" } }
    Stop-Install "install.errDownload" @{ url = $url }
  }
  $want = Get-ExpectedHash $name $Dir
  if (-not $want) { Stop-Install "install.errNoChecksum" @{ file = $name } }
  if ((Get-FileHash -Algorithm SHA256 $setup).Hash.ToLowerInvariant() -ne $want) { Stop-Install "install.errChecksum" @{ file = $name } }
  if ((Get-AuthenticodeSignature $setup).Status -ne 'Valid') { Stop-Install "install.errSignature" @{ url = "https://github.com/$DuoloRepo/releases/latest" } }
  Say "install.installing" @{ version = $script:DuoloVersion }
  $process = Start-Process -FilePath $setup -ArgumentList '/S' -Wait -PassThru
  # Read again: after an uninstall the setup program goes back to the folder Duolo was in before.
  $appDir = Get-DuoloAppDir
  $exe = [IO.Path]::Combine($appDir, 'Duolo.exe')
  if ($process.ExitCode -ne 0 -or -not (Test-Path $exe)) { Stop-Install "install.errInstaller" @{ code = $process.ExitCode } }
  Say "install.installed" @{ version = $script:DuoloVersion; path = $appDir }
  return $exe
}

# The user's PATH as stored, without expanding %VARIABLES%.
function Get-UserPath {
  $key = Get-Item 'HKCU:\Environment'
  return [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
}

function Set-UserPath([string]$Value) {
  Set-ItemProperty -Path 'HKCU:\Environment' -Name Path -Value $Value -Type ExpandString
  # Setting a variable through .NET broadcasts WM_SETTINGCHANGE, so new terminals see the new PATH.
  [Environment]::SetEnvironmentVariable('DUOLO_INSTALL_REFRESH', '1', 'User')
  [Environment]::SetEnvironmentVariable('DUOLO_INSTALL_REFRESH', $null, 'User')
}

function Get-PathEntries([string]$Path) { @($Path.Split(';') | Where-Object { $_ }) }

# The `duolo` command: byte for byte what the app writes on every start, so the app leaves it alone.
function Install-DuoloCli([string]$Exe) {
  $bin = Join-Path (Get-DuoloHome) 'bin'
  New-Item -ItemType Directory -Force -Path $bin | Out-Null
  $script = "@`"$($Exe.Replace('%', '%%'))`" __cli %*`r`n@exit /b %ERRORLEVEL%`r`n"
  [IO.File]::WriteAllText((Join-Path $bin 'duolo.cmd'), $script)
  Say "install.cliReady" @{ path = (Join-Path $bin 'duolo.cmd') }
  $entries = Get-PathEntries (Get-UserPath)
  if ($entries -contains $bin) { return }
  if ($NoModifyPath) {
    Say "install.pathManual" @{ dir = $bin }
    return
  }
  Set-UserPath ((@($bin) + $entries) -join ';')
  $env:Path = "$bin;$env:Path"
  Say "install.pathAddedWindows" @{ dir = $bin }
}

function Uninstall-Duolo {
  $appDir = Get-DuoloAppDir
  $exe = [IO.Path]::Combine($appDir, 'Duolo.exe')
  $found = $false
  if (Test-Path $exe) {
    if ((Get-RunningDuolo $exe).Count -gt 0) { Stop-Install "install.errRunning" }
    $uninstaller = Join-Path $appDir 'uninstall.exe'
    if (Test-Path $uninstaller) {
      $process = Start-Process -FilePath $uninstaller -ArgumentList '/S' -Wait -PassThru
      if ($process.ExitCode -ne 0) { Stop-Install "install.errInstaller" @{ code = $process.ExitCode } }
    }
    $found = $true
  }
  $bin = Join-Path (Get-DuoloHome) 'bin'
  foreach ($name in 'duolo.cmd', 'duolo.exe', 'duolo.target') { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $bin $name) }
  $entries = Get-PathEntries (Get-UserPath)
  if ($entries -contains $bin) { Set-UserPath (($entries | Where-Object { $_ -ne $bin }) -join ';') }
  if ($found) { Say "install.uninstalled" @{ path = (Get-DuoloHome) } } else { Say "install.notInstalled" }
}

function Invoke-DuoloInstall {
  $site = 'https://github.com/OtterMind/duolo/releases/latest/download' # @public-url
  if ($env:DUOLO_PUBLIC_URL) { $site = $env:DUOLO_PUBLIC_URL.TrimEnd('/') }
  $ErrorActionPreference = 'Stop'
  # Windows PowerShell 5.1 draws its progress bar so slowly that it slows downloads down a lot.
  $ProgressPreference = 'SilentlyContinue'
  $script:DuoloLang = Get-DuoloLanguage
  if ($env:OS -ne 'Windows_NT') { Stop-Install "install.errOsWindows" @{ command = "curl -fsSL $site/install.sh | sh" } }
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
  if ($Uninstall) {
    Uninstall-Duolo
    return
  }
  $dir = Join-Path ([IO.Path]::GetTempPath()) ("duolo-install-" + [Guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Path $dir | Out-Null
  try {
    $script:DuoloPinned = [bool]$Version
    $script:DuoloVersion = $Version
    if (-not $script:DuoloVersion) {
      try {
        $script:DuoloVersion = [string](Invoke-RestMethod -Uri "$DuoloBase/latest/download/latest.json" -UseBasicParsing).version
      } catch {
        Stop-Install "install.errDownload" @{ url = "$DuoloBase/latest" }
      }
    }
    $script:DuoloVersion = $script:DuoloVersion.TrimStart('v')
    $exe = Install-DuoloApp $dir
    Install-DuoloCli $exe
    if (-not (Get-Command git -ErrorAction SilentlyContinue)) { Warn "install.needGit" }
    Say "install.next"
  } finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $dir
  }
}

try {
  Invoke-DuoloInstall
} catch {
  if ($_.Exception.Message -ne $DuoloStop) { Write-Host ('x ' + $_.Exception.Message) -ForegroundColor Red }
}
