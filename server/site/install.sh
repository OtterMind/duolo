#!/bin/sh
# One-line install of Duolo on macOS and Linux:
#   curl -fsSL $DUOLO_PUBLIC_URL/install.sh | sh
#   curl -fsSL $DUOLO_PUBLIC_URL/install.sh | sh -s -- --version 0.2.15
#   curl -fsSL $DUOLO_PUBLIC_URL/install.sh | sh -s -- --uninstall
#
# Downloads the desktop app from GitHub Releases (a universal Duolo.app on macOS, the AppImage on x86_64 / ARM Linux),
# checks its SHA-256, installs it, and sets up the `duolo` command (the same ~/.duolo/bin/duolo the app writes
# itself, see install_cli in crates/duolo-app/src/platform.rs). The app then updates itself; running this script
# again also updates it to the latest version.
#
# User-facing text lives in locales/*.json (install.*). The "generated messages" block below is written by
# server/scripts/install-messages.mjs; don't edit it by hand.
# Tests: server/test/install.test.ts (DUOLO_DOWNLOAD_BASE / DUOLO_API_BASE point at a fake local release).

set -eu

default_site='https://github.com/OtterMind/duolo/releases/latest/download' # @public-url
site=${DUOLO_PUBLIC_URL:-$default_site}
site=${site%/}
REPO=OtterMind/duolo
BASE=${DUOLO_DOWNLOAD_BASE:-https://github.com/$REPO/releases}
API=${DUOLO_API_BASE:-https://api.github.com/repos/$REPO/releases}
# Ends the line added to shell startup files, so uninstalling can find and remove it.
MARK='# duolo-install'

# BEGIN generated messages
lookup() {
  case $1 in
    'en|install.cliReady') m='The duolo command is ready: {path}' ;;
    'en|install.downloading') m='Downloading Duolo {version}…' ;;
    'en|install.errArch') m='There is no Duolo build for {system} yet. You can build it from source: {url}' ;;
    'en|install.errChecksum') m='{file} did not download correctly (the checksum doesn'\''t match). Try again.' ;;
    'en|install.errCliOnly') m='The standalone duolo command is for Linux. On {system}, install the app: it includes the duolo command.' ;;
    'en|install.errDownload') m='Could not download {url}. Check your network connection and try again.' ;;
    'en|install.errDownloader') m='Installing needs curl or wget. Install one of them and try again.' ;;
    'en|install.errMacOs') m='Duolo needs macOS 12 or later.' ;;
    'en|install.errNoChecksum') m='Could not get the checksum of {file}, so the download can'\''t be verified. Try again later.' ;;
    'en|install.errNoCli') m='Duolo {version} has no standalone duolo command; it is available from 0.2.16 on. Run without --version to install the latest.' ;;
    'en|install.errOption') m='Unknown option: {option}. Run with --help to see the options.' ;;
    'en|install.errOs') m='This script installs Duolo on macOS and Linux. On Windows, run this in PowerShell: {command}' ;;
    'en|install.errRunning') m='Duolo is running. Quit it, then run the command again.' ;;
    'en|install.errVersion') m='Duolo {version} was not found. See the available versions at {url}' ;;
    'en|install.installed') m='Installed Duolo {version} in {path}' ;;
    'en|install.needFuse') m='FUSE 2 (libfuse2) was not found; the AppImage needs it to run. Install it with your package manager, for example sudo apt install libfuse2 (libfuse2t64 on Ubuntu 24.04 and later).' ;;
    'en|install.needGit') m='git was not found. Install it before using Duolo.' ;;
    'en|install.next') m='Open Duolo, or run duolo in a git repository.' ;;
    'en|install.notInstalled') m='Duolo is not installed.' ;;
    'en|install.pathAdded') m='Added {dir} to PATH in {file}. Open a new terminal to use the duolo command.' ;;
    'en|install.pathManual') m='To use the duolo command, add {dir} to your PATH.' ;;
    'en|install.restart') m='Duolo is running. Quit and reopen it to use the new version.' ;;
    'en|install.uninstalled') m='Duolo was removed. Your tasks and settings are still in {path}; delete that folder to remove them too.' ;;
    'en|install.upToDate') m='Duolo {version} is already installed in {path}' ;;
    'en|install.usage') m='Installs Duolo, or updates it to the latest version.

Usage: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Install this version, for example 0.2.15
  --dir <folder>       Install the app in this folder
  --no-modify-path     Don'\''t add the duolo command to PATH
  --cli-only           Only the duolo command, for servers without a desktop (Linux)
  --uninstall          Remove Duolo (your tasks and settings are kept)
  -h, --help           Show this help' ;;
    'de|install.cliReady') m='Der Befehl duolo ist bereit: {path}' ;;
    'de|install.downloading') m='Duolo {version} wird heruntergeladen…' ;;
    'de|install.errArch') m='Für {system} gibt es noch keine Duolo-Version. Du kannst es aus dem Quellcode bauen: {url}' ;;
    'de|install.errChecksum') m='{file} wurde nicht korrekt heruntergeladen (die Prüfsumme stimmt nicht). Versuche es erneut.' ;;
    'de|install.errCliOnly') m='Der eigenständige Befehl duolo ist für Linux. Unter {system} installiere die App: Sie enthält den Befehl duolo.' ;;
    'de|install.errDownload') m='{url} konnte nicht heruntergeladen werden. Prüfe deine Internetverbindung und versuche es erneut.' ;;
    'de|install.errDownloader') m='Zum Installieren wird curl oder wget benötigt. Installiere eines davon und versuche es erneut.' ;;
    'de|install.errMacOs') m='Duolo benötigt macOS 12 oder neuer.' ;;
    'de|install.errNoChecksum') m='Die Prüfsumme von {file} ist nicht abrufbar, daher kann der Download nicht geprüft werden. Versuche es später erneut.' ;;
    'de|install.errNoCli') m='Duolo {version} hat keinen eigenständigen Befehl duolo; es gibt ihn ab 0.2.16. Ohne --version wird die neueste Version installiert.' ;;
    'de|install.errOption') m='Unbekannte Option: {option}. Mit --help siehst du die Optionen.' ;;
    'de|install.errOs') m='Dieses Skript installiert Duolo unter macOS und Linux. Unter Windows führe dies in PowerShell aus: {command}' ;;
    'de|install.errRunning') m='Duolo läuft. Beende es und führe den Befehl dann erneut aus.' ;;
    'de|install.errVersion') m='Duolo {version} wurde nicht gefunden. Die verfügbaren Versionen findest du unter {url}' ;;
    'de|install.installed') m='Duolo {version} wurde in {path} installiert' ;;
    'de|install.needFuse') m='FUSE 2 (libfuse2) wurde nicht gefunden; das AppImage braucht es zum Starten. Installiere es mit deinem Paketmanager, zum Beispiel sudo apt install libfuse2 (libfuse2t64 ab Ubuntu 24.04).' ;;
    'de|install.needGit') m='git wurde nicht gefunden. Installiere es, bevor du Duolo verwendest.' ;;
    'de|install.next') m='Öffne Duolo oder führe duolo in einem git-Repository aus.' ;;
    'de|install.notInstalled') m='Duolo ist nicht installiert.' ;;
    'de|install.pathAdded') m='{dir} wurde in {file} zum PATH hinzugefügt. Öffne ein neues Terminal, um den Befehl duolo zu verwenden.' ;;
    'de|install.pathManual') m='Um den Befehl duolo zu verwenden, füge {dir} zu deinem PATH hinzu.' ;;
    'de|install.restart') m='Duolo läuft. Beende es und öffne es erneut, um die neue Version zu verwenden.' ;;
    'de|install.uninstalled') m='Duolo wurde entfernt. Deine Aufgaben und Einstellungen liegen weiterhin in {path}; lösche diesen Ordner, um sie ebenfalls zu entfernen.' ;;
    'de|install.upToDate') m='Duolo {version} ist bereits in {path} installiert' ;;
    'de|install.usage') m='Installiert Duolo oder aktualisiert es auf die neueste Version.

Verwendung: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Diese Version installieren, zum Beispiel 0.2.15
  --dir <folder>       Die App in diesem Ordner installieren
  --no-modify-path     Den Befehl duolo nicht zum PATH hinzufügen
  --cli-only           Nur den Befehl duolo, für Server ohne Desktop (Linux)
  --uninstall          Duolo entfernen (Aufgaben und Einstellungen bleiben erhalten)
  -h, --help           Diese Hilfe anzeigen' ;;
    'es|install.cliReady') m='El comando duolo está listo: {path}' ;;
    'es|install.downloading') m='Descargando Duolo {version}…' ;;
    'es|install.errArch') m='Todavía no hay una versión de Duolo para {system}. Puedes compilarlo desde el código fuente: {url}' ;;
    'es|install.errChecksum') m='{file} no se descargó bien (la suma de comprobación no coincide). Vuelve a intentarlo.' ;;
    'es|install.errCliOnly') m='El comando duolo independiente es para Linux. En {system}, instala la app: incluye el comando duolo.' ;;
    'es|install.errDownload') m='No se pudo descargar {url}. Comprueba tu conexión y vuelve a intentarlo.' ;;
    'es|install.errDownloader') m='Para instalar hace falta curl o wget. Instala uno de los dos y vuelve a intentarlo.' ;;
    'es|install.errMacOs') m='Duolo necesita macOS 12 o posterior.' ;;
    'es|install.errNoChecksum') m='No se pudo obtener la suma de comprobación de {file}, así que no se puede verificar la descarga. Inténtalo más tarde.' ;;
    'es|install.errNoCli') m='Duolo {version} no tiene el comando duolo independiente; está disponible desde la 0.2.16. Ejecuta sin --version para instalar la última.' ;;
    'es|install.errOption') m='Opción desconocida: {option}. Usa --help para ver las opciones.' ;;
    'es|install.errOs') m='Este script instala Duolo en macOS y Linux. En Windows, ejecuta esto en PowerShell: {command}' ;;
    'es|install.errRunning') m='Duolo está abierto. Ciérralo y vuelve a ejecutar el comando.' ;;
    'es|install.errVersion') m='No se encontró Duolo {version}. Consulta las versiones disponibles en {url}' ;;
    'es|install.installed') m='Duolo {version} instalado en {path}' ;;
    'es|install.needFuse') m='No se encontró FUSE 2 (libfuse2), que el AppImage necesita para ejecutarse. Instálalo con tu gestor de paquetes, por ejemplo sudo apt install libfuse2 (libfuse2t64 en Ubuntu 24.04 y posteriores).' ;;
    'es|install.needGit') m='No se encontró git. Instálalo antes de usar Duolo.' ;;
    'es|install.next') m='Abre Duolo o ejecuta duolo en un repositorio git.' ;;
    'es|install.notInstalled') m='Duolo no está instalado.' ;;
    'es|install.pathAdded') m='Se añadió {dir} al PATH en {file}. Abre una terminal nueva para usar el comando duolo.' ;;
    'es|install.pathManual') m='Para usar el comando duolo, añade {dir} a tu PATH.' ;;
    'es|install.restart') m='Duolo está abierto. Ciérralo y vuelve a abrirlo para usar la nueva versión.' ;;
    'es|install.uninstalled') m='Duolo se ha eliminado. Tus tareas y ajustes siguen en {path}; borra esa carpeta para eliminarlos también.' ;;
    'es|install.upToDate') m='Duolo {version} ya está instalado en {path}' ;;
    'es|install.usage') m='Instala Duolo o lo actualiza a la última versión.

Uso: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Instala esta versión, por ejemplo 0.2.15
  --dir <folder>       Instala la app en esta carpeta
  --no-modify-path     No añade el comando duolo al PATH
  --cli-only           Solo el comando duolo, para servidores sin escritorio (Linux)
  --uninstall          Desinstala Duolo (tus tareas y ajustes se conservan)
  -h, --help           Muestra esta ayuda' ;;
    'fr|install.cliReady') m='La commande duolo est prête : {path}' ;;
    'fr|install.downloading') m='Téléchargement de Duolo {version}…' ;;
    'fr|install.errArch') m='Il n'\''existe pas encore de version de Duolo pour {system}. Vous pouvez le compiler depuis les sources : {url}' ;;
    'fr|install.errChecksum') m='{file} n'\''a pas été téléchargé correctement (la somme de contrôle ne correspond pas). Réessayez.' ;;
    'fr|install.errCliOnly') m='La commande duolo autonome est pour Linux. Sur {system}, installez l'\''app : elle inclut la commande duolo.' ;;
    'fr|install.errDownload') m='Impossible de télécharger {url}. Vérifiez votre connexion et réessayez.' ;;
    'fr|install.errDownloader') m='L'\''installation nécessite curl ou wget. Installez l'\''un des deux et réessayez.' ;;
    'fr|install.errMacOs') m='Duolo nécessite macOS 12 ou une version ultérieure.' ;;
    'fr|install.errNoChecksum') m='Impossible d'\''obtenir la somme de contrôle de {file} ; le téléchargement ne peut pas être vérifié. Réessayez plus tard.' ;;
    'fr|install.errNoCli') m='Duolo {version} n'\''a pas de commande duolo autonome ; elle existe depuis la 0.2.16. Lancez sans --version pour installer la dernière.' ;;
    'fr|install.errOption') m='Option inconnue : {option}. Lancez avec --help pour voir les options.' ;;
    'fr|install.errOs') m='Ce script installe Duolo sur macOS et Linux. Sous Windows, lancez ceci dans PowerShell : {command}' ;;
    'fr|install.errRunning') m='Duolo est ouvert. Quittez-le, puis relancez la commande.' ;;
    'fr|install.errVersion') m='Duolo {version} est introuvable. Consultez les versions disponibles sur {url}' ;;
    'fr|install.installed') m='Duolo {version} est installé dans {path}' ;;
    'fr|install.needFuse') m='FUSE 2 (libfuse2) est introuvable ; l'\''AppImage en a besoin pour se lancer. Installez-le avec votre gestionnaire de paquets, par exemple sudo apt install libfuse2 (libfuse2t64 sur Ubuntu 24.04 et versions ultérieures).' ;;
    'fr|install.needGit') m='git est introuvable. Installez-le avant d'\''utiliser Duolo.' ;;
    'fr|install.next') m='Ouvrez Duolo, ou lancez duolo dans un dépôt git.' ;;
    'fr|install.notInstalled') m='Duolo n'\''est pas installé.' ;;
    'fr|install.pathAdded') m='{dir} a été ajouté au PATH dans {file}. Ouvrez un nouveau terminal pour utiliser la commande duolo.' ;;
    'fr|install.pathManual') m='Pour utiliser la commande duolo, ajoutez {dir} à votre PATH.' ;;
    'fr|install.restart') m='Duolo est ouvert. Quittez-le puis rouvrez-le pour utiliser la nouvelle version.' ;;
    'fr|install.uninstalled') m='Duolo a été supprimé. Vos tâches et réglages sont toujours dans {path} ; supprimez ce dossier pour les effacer aussi.' ;;
    'fr|install.upToDate') m='Duolo {version} est déjà installé dans {path}' ;;
    'fr|install.usage') m='Installe Duolo, ou le met à jour vers la dernière version.

Utilisation: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Installer cette version, par exemple 0.2.15
  --dir <folder>       Installer l'\''app dans ce dossier
  --no-modify-path     Ne pas ajouter la commande duolo au PATH
  --cli-only           Uniquement la commande duolo, pour les serveurs sans bureau (Linux)
  --uninstall          Désinstaller Duolo (vos tâches et réglages sont conservés)
  -h, --help           Afficher cette aide' ;;
    'id|install.cliReady') m='Perintah duolo siap dipakai: {path}' ;;
    'id|install.downloading') m='Mengunduh Duolo {version}…' ;;
    'id|install.errArch') m='Belum ada versi Duolo untuk {system}. Anda bisa membangunnya dari kode sumber: {url}' ;;
    'id|install.errChecksum') m='{file} tidak terunduh dengan benar (checksum tidak cocok). Coba lagi.' ;;
    'id|install.errCliOnly') m='Perintah duolo mandiri hanya untuk Linux. Di {system}, pasang aplikasinya: perintah duolo sudah termasuk.' ;;
    'id|install.errDownload') m='Tidak dapat mengunduh {url}. Periksa koneksi jaringan lalu coba lagi.' ;;
    'id|install.errDownloader') m='Pemasangan memerlukan curl atau wget. Pasang salah satunya lalu coba lagi.' ;;
    'id|install.errMacOs') m='Duolo memerlukan macOS 12 atau yang lebih baru.' ;;
    'id|install.errNoChecksum') m='Tidak bisa mendapatkan checksum {file}, jadi unduhan tidak dapat diverifikasi. Coba lagi nanti.' ;;
    'id|install.errNoCli') m='Duolo {version} belum punya perintah duolo mandiri; tersedia mulai 0.2.16. Jalankan tanpa --version untuk memasang versi terbaru.' ;;
    'id|install.errOption') m='Opsi tidak dikenal: {option}. Jalankan dengan --help untuk melihat opsi.' ;;
    'id|install.errOs') m='Skrip ini memasang Duolo di macOS dan Linux. Di Windows, jalankan ini di PowerShell: {command}' ;;
    'id|install.errRunning') m='Duolo sedang berjalan. Tutup dulu, lalu jalankan perintahnya lagi.' ;;
    'id|install.errVersion') m='Duolo {version} tidak ditemukan. Lihat versi yang tersedia di {url}' ;;
    'id|install.installed') m='Duolo {version} terpasang di {path}' ;;
    'id|install.needFuse') m='FUSE 2 (libfuse2) tidak ditemukan; AppImage membutuhkannya untuk berjalan. Pasang dengan pengelola paket, misalnya sudo apt install libfuse2 (libfuse2t64 di Ubuntu 24.04 dan setelahnya).' ;;
    'id|install.needGit') m='git tidak ditemukan. Pasang git sebelum memakai Duolo.' ;;
    'id|install.next') m='Buka Duolo, atau jalankan duolo di repositori git.' ;;
    'id|install.notInstalled') m='Duolo tidak terpasang.' ;;
    'id|install.pathAdded') m='{dir} ditambahkan ke PATH di {file}. Buka terminal baru untuk memakai perintah duolo.' ;;
    'id|install.pathManual') m='Untuk memakai perintah duolo, tambahkan {dir} ke PATH.' ;;
    'id|install.restart') m='Duolo sedang berjalan. Tutup lalu buka lagi untuk memakai versi baru.' ;;
    'id|install.uninstalled') m='Duolo telah dihapus. Tugas dan pengaturan Anda masih ada di {path}; hapus folder itu untuk menghapusnya juga.' ;;
    'id|install.upToDate') m='Duolo {version} sudah terpasang di {path}' ;;
    'id|install.usage') m='Memasang Duolo, atau memperbaruinya ke versi terbaru.

Penggunaan: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Pasang versi ini, misalnya 0.2.15
  --dir <folder>       Pasang aplikasi di folder ini
  --no-modify-path     Jangan tambahkan perintah duolo ke PATH
  --cli-only           Hanya perintah duolo, untuk server tanpa desktop (Linux)
  --uninstall          Hapus Duolo (tugas dan pengaturan tetap disimpan)
  -h, --help           Tampilkan bantuan ini' ;;
    'it|install.cliReady') m='Il comando duolo è pronto: {path}' ;;
    'it|install.downloading') m='Download di Duolo {version}…' ;;
    'it|install.errArch') m='Non c'\''è ancora una versione di Duolo per {system}. Puoi compilarlo dai sorgenti: {url}' ;;
    'it|install.errChecksum') m='{file} non è stato scaricato correttamente (il checksum non corrisponde). Riprova.' ;;
    'it|install.errCliOnly') m='Il comando duolo autonomo è per Linux. Su {system} installa l'\''app: include il comando duolo.' ;;
    'it|install.errDownload') m='Impossibile scaricare {url}. Controlla la connessione e riprova.' ;;
    'it|install.errDownloader') m='Per installare serve curl o wget. Installane uno e riprova.' ;;
    'it|install.errMacOs') m='Duolo richiede macOS 12 o successivo.' ;;
    'it|install.errNoChecksum') m='Impossibile ottenere il checksum di {file}, quindi il download non può essere verificato. Riprova più tardi.' ;;
    'it|install.errNoCli') m='Duolo {version} non ha il comando duolo autonomo; è disponibile dalla 0.2.16. Esegui senza --version per installare l'\''ultima.' ;;
    'it|install.errOption') m='Opzione sconosciuta: {option}. Usa --help per vedere le opzioni.' ;;
    'it|install.errOs') m='Questo script installa Duolo su macOS e Linux. Su Windows esegui questo in PowerShell: {command}' ;;
    'it|install.errRunning') m='Duolo è aperto. Chiudilo, poi esegui di nuovo il comando.' ;;
    'it|install.errVersion') m='Duolo {version} non trovato. Vedi le versioni disponibili su {url}' ;;
    'it|install.installed') m='Duolo {version} installato in {path}' ;;
    'it|install.needFuse') m='FUSE 2 (libfuse2) non trovato; serve all'\''AppImage per avviarsi. Installalo con il gestore di pacchetti, per esempio sudo apt install libfuse2 (libfuse2t64 su Ubuntu 24.04 e successivi).' ;;
    'it|install.needGit') m='git non trovato. Installalo prima di usare Duolo.' ;;
    'it|install.next') m='Apri Duolo, oppure esegui duolo in un repository git.' ;;
    'it|install.notInstalled') m='Duolo non è installato.' ;;
    'it|install.pathAdded') m='{dir} aggiunto al PATH in {file}. Apri un nuovo terminale per usare il comando duolo.' ;;
    'it|install.pathManual') m='Per usare il comando duolo, aggiungi {dir} al PATH.' ;;
    'it|install.restart') m='Duolo è aperto. Chiudilo e riaprilo per usare la nuova versione.' ;;
    'it|install.uninstalled') m='Duolo è stato rimosso. Attività e impostazioni sono ancora in {path}; elimina quella cartella per rimuoverle.' ;;
    'it|install.upToDate') m='Duolo {version} è già installato in {path}' ;;
    'it|install.usage') m='Installa Duolo o lo aggiorna all'\''ultima versione.

Uso: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Installa questa versione, per esempio 0.2.15
  --dir <folder>       Installa l'\''app in questa cartella
  --no-modify-path     Non aggiunge il comando duolo al PATH
  --cli-only           Solo il comando duolo, per server senza desktop (Linux)
  --uninstall          Rimuove Duolo (attività e impostazioni restano)
  -h, --help           Mostra questo aiuto' ;;
    'ja|install.cliReady') m='duolo コマンドが使えます: {path}' ;;
    'ja|install.downloading') m='Duolo {version} をダウンロードしています…' ;;
    'ja|install.errArch') m='{system} 向けの Duolo はまだありません。ソースからビルドできます: {url}' ;;
    'ja|install.errChecksum') m='{file} が正しくダウンロードされませんでした（チェックサムが一致しません）。やり直してください。' ;;
    'ja|install.errCliOnly') m='単体の duolo コマンドは Linux 用です。{system} ではアプリをインストールしてください。duolo コマンドも含まれています。' ;;
    'ja|install.errDownload') m='{url} をダウンロードできませんでした。ネットワーク接続を確認してやり直してください。' ;;
    'ja|install.errDownloader') m='インストールには curl か wget が必要です。どちらかをインストールしてからやり直してください。' ;;
    'ja|install.errMacOs') m='Duolo には macOS 12 以降が必要です。' ;;
    'ja|install.errNoChecksum') m='{file} のチェックサムを取得できず、ダウンロードを検証できません。しばらくしてからやり直してください。' ;;
    'ja|install.errNoCli') m='Duolo {version} には単体の duolo コマンドがありません。0.2.16 以降で利用できます。--version を付けずに実行すると最新版をインストールします。' ;;
    'ja|install.errOption') m='不明なオプション: {option}。--help でオプションを確認してください。' ;;
    'ja|install.errOs') m='このスクリプトは macOS と Linux に Duolo をインストールします。Windows では PowerShell で次を実行してください: {command}' ;;
    'ja|install.errRunning') m='Duolo が実行中です。終了してから、もう一度コマンドを実行してください。' ;;
    'ja|install.errVersion') m='Duolo {version} が見つかりません。利用できるバージョンは {url} を見てください' ;;
    'ja|install.installed') m='Duolo {version} をインストールしました: {path}' ;;
    'ja|install.needFuse') m='FUSE 2（libfuse2）が見つかりません。AppImage の実行に必要です。パッケージマネージャーでインストールしてください（例: sudo apt install libfuse2、Ubuntu 24.04 以降は libfuse2t64）。' ;;
    'ja|install.needGit') m='git が見つかりません。Duolo を使う前にインストールしてください。' ;;
    'ja|install.next') m='Duolo を開くか、git リポジトリで duolo を実行してください。' ;;
    'ja|install.notInstalled') m='Duolo はインストールされていません。' ;;
    'ja|install.pathAdded') m='{file} で {dir} を PATH に追加しました。新しいターミナルを開くと duolo コマンドが使えます。' ;;
    'ja|install.pathManual') m='duolo コマンドを使うには、{dir} を PATH に追加してください。' ;;
    'ja|install.restart') m='Duolo が実行中です。終了して開き直すと新しいバージョンになります。' ;;
    'ja|install.uninstalled') m='Duolo を削除しました。タスクと設定は {path} に残っています。これも消すにはこのフォルダを削除してください。' ;;
    'ja|install.upToDate') m='Duolo {version} はすでにインストールされています: {path}' ;;
    'ja|install.usage') m='Duolo をインストールします。インストール済みなら最新版に更新します。

使い方: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  このバージョンをインストール（例: 0.2.15）
  --dir <folder>       アプリをこのフォルダにインストール
  --no-modify-path     duolo コマンドを PATH に追加しない
  --cli-only           duolo コマンドだけをインストール（デスクトップのないサーバー向け、Linux）
  --uninstall          Duolo をアンインストール（タスクと設定は残ります）
  -h, --help           このヘルプを表示' ;;
    'ko|install.cliReady') m='duolo 명령을 사용할 수 있습니다: {path}' ;;
    'ko|install.downloading') m='Duolo {version} 다운로드 중…' ;;
    'ko|install.errArch') m='{system}용 Duolo는 아직 없습니다. 소스에서 빌드할 수 있습니다: {url}' ;;
    'ko|install.errChecksum') m='{file}이(가) 제대로 다운로드되지 않았습니다(체크섬 불일치). 다시 시도하세요.' ;;
    'ko|install.errCliOnly') m='단독 duolo 명령은 Linux용입니다. {system}에서는 앱을 설치하세요. duolo 명령이 포함되어 있습니다.' ;;
    'ko|install.errDownload') m='{url}을(를) 다운로드할 수 없습니다. 네트워크 연결을 확인하고 다시 시도하세요.' ;;
    'ko|install.errDownloader') m='설치하려면 curl이나 wget이 필요합니다. 둘 중 하나를 설치하고 다시 시도하세요.' ;;
    'ko|install.errMacOs') m='Duolo는 macOS 12 이상이 필요합니다.' ;;
    'ko|install.errNoChecksum') m='{file}의 체크섬을 가져올 수 없어 다운로드를 확인할 수 없습니다. 잠시 후 다시 시도하세요.' ;;
    'ko|install.errNoCli') m='Duolo {version}에는 단독 duolo 명령이 없습니다. 0.2.16부터 제공됩니다. --version 없이 실행하면 최신 버전을 설치합니다.' ;;
    'ko|install.errOption') m='알 수 없는 옵션: {option}. --help로 옵션을 확인하세요.' ;;
    'ko|install.errOs') m='이 스크립트는 macOS와 Linux에 Duolo를 설치합니다. Windows에서는 PowerShell에서 다음을 실행하세요: {command}' ;;
    'ko|install.errRunning') m='Duolo가 실행 중입니다. 종료한 뒤 명령을 다시 실행하세요.' ;;
    'ko|install.errVersion') m='Duolo {version}을(를) 찾을 수 없습니다. 사용할 수 있는 버전은 {url}에서 확인하세요' ;;
    'ko|install.installed') m='Duolo {version}을(를) 설치했습니다: {path}' ;;
    'ko|install.needFuse') m='FUSE 2(libfuse2)를 찾을 수 없습니다. AppImage를 실행하려면 필요합니다. 패키지 관리자로 설치하세요. 예: sudo apt install libfuse2 (Ubuntu 24.04 이상은 libfuse2t64)' ;;
    'ko|install.needGit') m='git을 찾을 수 없습니다. Duolo를 쓰기 전에 설치하세요.' ;;
    'ko|install.next') m='Duolo를 열거나 git 저장소에서 duolo를 실행하세요.' ;;
    'ko|install.notInstalled') m='Duolo가 설치되어 있지 않습니다.' ;;
    'ko|install.pathAdded') m='{file}에서 {dir}을(를) PATH에 추가했습니다. 새 터미널을 열면 duolo 명령을 쓸 수 있습니다.' ;;
    'ko|install.pathManual') m='duolo 명령을 쓰려면 {dir}을(를) PATH에 추가하세요.' ;;
    'ko|install.restart') m='Duolo가 실행 중입니다. 종료했다가 다시 열면 새 버전이 됩니다.' ;;
    'ko|install.uninstalled') m='Duolo를 제거했습니다. 작업과 설정은 {path}에 남아 있습니다. 함께 지우려면 이 폴더를 삭제하세요.' ;;
    'ko|install.upToDate') m='Duolo {version}이(가) 이미 설치되어 있습니다: {path}' ;;
    'ko|install.usage') m='Duolo를 설치합니다. 이미 설치되어 있으면 최신 버전으로 업데이트합니다.

사용법: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  이 버전을 설치 (예: 0.2.15)
  --dir <folder>       앱을 이 폴더에 설치
  --no-modify-path     duolo 명령을 PATH에 추가하지 않음
  --cli-only           duolo 명령만 설치 (데스크톱이 없는 서버용, Linux)
  --uninstall          Duolo 제거 (작업과 설정은 남음)
  -h, --help           이 도움말 표시' ;;
    'pt-BR|install.cliReady') m='O comando duolo está pronto: {path}' ;;
    'pt-BR|install.downloading') m='Baixando o Duolo {version}…' ;;
    'pt-BR|install.errArch') m='Ainda não há uma versão do Duolo para {system}. Você pode compilá-lo a partir do código-fonte: {url}' ;;
    'pt-BR|install.errChecksum') m='{file} não foi baixado corretamente (o checksum não confere). Tente novamente.' ;;
    'pt-BR|install.errCliOnly') m='O comando duolo independente é para Linux. No {system}, instale o app: ele inclui o comando duolo.' ;;
    'pt-BR|install.errDownload') m='Não foi possível baixar {url}. Verifique sua conexão e tente novamente.' ;;
    'pt-BR|install.errDownloader') m='A instalação precisa do curl ou do wget. Instale um deles e tente novamente.' ;;
    'pt-BR|install.errMacOs') m='O Duolo precisa do macOS 12 ou posterior.' ;;
    'pt-BR|install.errNoChecksum') m='Não foi possível obter o checksum de {file}, então o download não pode ser verificado. Tente mais tarde.' ;;
    'pt-BR|install.errNoCli') m='O Duolo {version} não tem o comando duolo independente; ele existe a partir da 0.2.16. Execute sem --version para instalar a mais recente.' ;;
    'pt-BR|install.errOption') m='Opção desconhecida: {option}. Use --help para ver as opções.' ;;
    'pt-BR|install.errOs') m='Este script instala o Duolo no macOS e no Linux. No Windows, execute isto no PowerShell: {command}' ;;
    'pt-BR|install.errRunning') m='O Duolo está aberto. Feche-o e execute o comando novamente.' ;;
    'pt-BR|install.errVersion') m='O Duolo {version} não foi encontrado. Veja as versões disponíveis em {url}' ;;
    'pt-BR|install.installed') m='Duolo {version} instalado em {path}' ;;
    'pt-BR|install.needFuse') m='O FUSE 2 (libfuse2) não foi encontrado; o AppImage precisa dele para rodar. Instale-o com seu gerenciador de pacotes, por exemplo sudo apt install libfuse2 (libfuse2t64 no Ubuntu 24.04 e posteriores).' ;;
    'pt-BR|install.needGit') m='O git não foi encontrado. Instale-o antes de usar o Duolo.' ;;
    'pt-BR|install.next') m='Abra o Duolo ou execute duolo em um repositório git.' ;;
    'pt-BR|install.notInstalled') m='O Duolo não está instalado.' ;;
    'pt-BR|install.pathAdded') m='{dir} foi adicionado ao PATH em {file}. Abra um novo terminal para usar o comando duolo.' ;;
    'pt-BR|install.pathManual') m='Para usar o comando duolo, adicione {dir} ao seu PATH.' ;;
    'pt-BR|install.restart') m='O Duolo está aberto. Feche e abra de novo para usar a nova versão.' ;;
    'pt-BR|install.uninstalled') m='O Duolo foi removido. Suas tarefas e configurações continuam em {path}; apague essa pasta para removê-las também.' ;;
    'pt-BR|install.upToDate') m='O Duolo {version} já está instalado em {path}' ;;
    'pt-BR|install.usage') m='Instala o Duolo ou o atualiza para a versão mais recente.

Uso: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Instala esta versão, por exemplo 0.2.15
  --dir <folder>       Instala o app nesta pasta
  --no-modify-path     Não adiciona o comando duolo ao PATH
  --cli-only           Só o comando duolo, para servidores sem desktop (Linux)
  --uninstall          Remove o Duolo (suas tarefas e configurações são mantidas)
  -h, --help           Mostra esta ajuda' ;;
    'ru|install.cliReady') m='Команда duolo готова: {path}' ;;
    'ru|install.downloading') m='Загрузка Duolo {version}…' ;;
    'ru|install.errArch') m='Сборки Duolo для {system} пока нет. Можно собрать из исходников: {url}' ;;
    'ru|install.errChecksum') m='{file} загружен с ошибками (контрольная сумма не совпадает). Повторите попытку.' ;;
    'ru|install.errCliOnly') m='Отдельная команда duolo есть только для Linux. На {system} установите приложение: команда duolo входит в него.' ;;
    'ru|install.errDownload') m='Не удалось загрузить {url}. Проверьте подключение к сети и повторите.' ;;
    'ru|install.errDownloader') m='Для установки нужен curl или wget. Установите один из них и повторите.' ;;
    'ru|install.errMacOs') m='Для Duolo нужна macOS 12 или новее.' ;;
    'ru|install.errNoChecksum') m='Не удалось получить контрольную сумму {file}, поэтому загрузку нельзя проверить. Повторите позже.' ;;
    'ru|install.errNoCli') m='В Duolo {version} нет отдельной команды duolo; она есть начиная с 0.2.16. Запустите без --version, чтобы установить последнюю версию.' ;;
    'ru|install.errOption') m='Неизвестный параметр: {option}. Запустите с --help, чтобы увидеть параметры.' ;;
    'ru|install.errOs') m='Этот скрипт устанавливает Duolo на macOS и Linux. В Windows выполните в PowerShell: {command}' ;;
    'ru|install.errRunning') m='Duolo запущен. Закройте его и выполните команду ещё раз.' ;;
    'ru|install.errVersion') m='Duolo {version} не найден. Доступные версии: {url}' ;;
    'ru|install.installed') m='Duolo {version} установлен в {path}' ;;
    'ru|install.needFuse') m='Не найден FUSE 2 (libfuse2), без него AppImage не запустится. Установите его через менеджер пакетов, например sudo apt install libfuse2 (libfuse2t64 в Ubuntu 24.04 и новее).' ;;
    'ru|install.needGit') m='git не найден. Установите его, прежде чем пользоваться Duolo.' ;;
    'ru|install.next') m='Откройте Duolo или выполните duolo в git-репозитории.' ;;
    'ru|install.notInstalled') m='Duolo не установлен.' ;;
    'ru|install.pathAdded') m='{dir} добавлен в PATH в файле {file}. Откройте новый терминал, чтобы пользоваться командой duolo.' ;;
    'ru|install.pathManual') m='Чтобы пользоваться командой duolo, добавьте {dir} в PATH.' ;;
    'ru|install.restart') m='Duolo запущен. Закройте и откройте его снова, чтобы перейти на новую версию.' ;;
    'ru|install.uninstalled') m='Duolo удалён. Задачи и настройки остались в {path}; удалите эту папку, чтобы стереть и их.' ;;
    'ru|install.upToDate') m='Duolo {version} уже установлен в {path}' ;;
    'ru|install.usage') m='Устанавливает Duolo или обновляет его до последней версии.

Использование: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Установить эту версию, например 0.2.15
  --dir <folder>       Установить приложение в эту папку
  --no-modify-path     Не добавлять команду duolo в PATH
  --cli-only           Только команда duolo, для серверов без рабочего стола (Linux)
  --uninstall          Удалить Duolo (задачи и настройки сохранятся)
  -h, --help           Показать эту справку' ;;
    'tr|install.cliReady') m='duolo komutu hazır: {path}' ;;
    'tr|install.downloading') m='Duolo {version} indiriliyor…' ;;
    'tr|install.errArch') m='{system} için henüz bir Duolo sürümü yok. Kaynak koddan derleyebilirsin: {url}' ;;
    'tr|install.errChecksum') m='{file} düzgün indirilmedi (sağlama toplamı eşleşmiyor). Tekrar dene.' ;;
    'tr|install.errCliOnly') m='Bağımsız duolo komutu Linux içindir. {system} üzerinde uygulamayı kur: duolo komutu onunla gelir.' ;;
    'tr|install.errDownload') m='{url} indirilemedi. Ağ bağlantını kontrol edip tekrar dene.' ;;
    'tr|install.errDownloader') m='Kurulum için curl veya wget gerekir. Birini kurup tekrar dene.' ;;
    'tr|install.errMacOs') m='Duolo için macOS 12 veya sonrası gerekir.' ;;
    'tr|install.errNoChecksum') m='{file} için sağlama toplamı alınamadı, bu yüzden indirme doğrulanamıyor. Daha sonra tekrar dene.' ;;
    'tr|install.errNoCli') m='Duolo {version} sürümünde bağımsız duolo komutu yok; 0.2.16'\''dan itibaren var. En son sürümü kurmak için --version olmadan çalıştır.' ;;
    'tr|install.errOption') m='Bilinmeyen seçenek: {option}. Seçenekleri görmek için --help ile çalıştır.' ;;
    'tr|install.errOs') m='Bu betik Duolo'\''yu macOS ve Linux'\''a kurar. Windows'\''ta PowerShell'\''de şunu çalıştır: {command}' ;;
    'tr|install.errRunning') m='Duolo çalışıyor. Kapat, sonra komutu yeniden çalıştır.' ;;
    'tr|install.errVersion') m='Duolo {version} bulunamadı. Mevcut sürümler için: {url}' ;;
    'tr|install.installed') m='Duolo {version} kuruldu: {path}' ;;
    'tr|install.needFuse') m='FUSE 2 (libfuse2) bulunamadı; AppImage çalışmak için buna ihtiyaç duyar. Paket yöneticinle kur, örneğin sudo apt install libfuse2 (Ubuntu 24.04 ve sonrasında libfuse2t64).' ;;
    'tr|install.needGit') m='git bulunamadı. Duolo'\''yu kullanmadan önce kur.' ;;
    'tr|install.next') m='Duolo'\''yu aç ya da bir git deposunda duolo çalıştır.' ;;
    'tr|install.notInstalled') m='Duolo kurulu değil.' ;;
    'tr|install.pathAdded') m='{dir}, {file} içinde PATH'\''e eklendi. duolo komutunu kullanmak için yeni bir terminal aç.' ;;
    'tr|install.pathManual') m='duolo komutunu kullanmak için {dir} klasörünü PATH'\''e ekle.' ;;
    'tr|install.restart') m='Duolo çalışıyor. Yeni sürümü kullanmak için kapatıp yeniden aç.' ;;
    'tr|install.uninstalled') m='Duolo kaldırıldı. Görevlerin ve ayarların hâlâ {path} içinde; onları da silmek için bu klasörü sil.' ;;
    'tr|install.upToDate') m='Duolo {version} zaten kurulu: {path}' ;;
    'tr|install.usage') m='Duolo'\''yu kurar veya en son sürüme günceller.

Kullanım: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Bu sürümü kur, örneğin 0.2.15
  --dir <folder>       Uygulamayı bu klasöre kur
  --no-modify-path     duolo komutunu PATH'\''e ekleme
  --cli-only           Yalnızca duolo komutu, masaüstü olmayan sunucular için (Linux)
  --uninstall          Duolo'\''yu kaldır (görevlerin ve ayarların kalır)
  -h, --help           Bu yardımı göster' ;;
    'vi|install.cliReady') m='Lệnh duolo đã sẵn sàng: {path}' ;;
    'vi|install.downloading') m='Đang tải Duolo {version}…' ;;
    'vi|install.errArch') m='Chưa có bản Duolo cho {system}. Bạn có thể tự build từ mã nguồn: {url}' ;;
    'vi|install.errChecksum') m='{file} tải về không đúng (checksum không khớp). Hãy thử lại.' ;;
    'vi|install.errCliOnly') m='Lệnh duolo độc lập chỉ có cho Linux. Trên {system}, hãy cài ứng dụng: nó đã có sẵn lệnh duolo.' ;;
    'vi|install.errDownload') m='Không tải được {url}. Hãy kiểm tra kết nối mạng rồi thử lại.' ;;
    'vi|install.errDownloader') m='Cần curl hoặc wget để cài. Hãy cài một trong hai rồi thử lại.' ;;
    'vi|install.errMacOs') m='Duolo cần macOS 12 trở lên.' ;;
    'vi|install.errNoChecksum') m='Không lấy được checksum của {file} nên không thể kiểm tra bản tải về. Hãy thử lại sau.' ;;
    'vi|install.errNoCli') m='Duolo {version} chưa có lệnh duolo độc lập; có từ 0.2.16. Chạy không kèm --version để cài bản mới nhất.' ;;
    'vi|install.errOption') m='Tùy chọn không xác định: {option}. Chạy với --help để xem các tùy chọn.' ;;
    'vi|install.errOs') m='Script này cài Duolo trên macOS và Linux. Trên Windows, hãy chạy lệnh này trong PowerShell: {command}' ;;
    'vi|install.errRunning') m='Duolo đang chạy. Hãy thoát rồi chạy lại lệnh.' ;;
    'vi|install.errVersion') m='Không tìm thấy Duolo {version}. Xem các phiên bản có sẵn tại {url}' ;;
    'vi|install.installed') m='Đã cài Duolo {version} vào {path}' ;;
    'vi|install.needFuse') m='Không tìm thấy FUSE 2 (libfuse2); AppImage cần nó để chạy. Hãy cài bằng trình quản lý gói, ví dụ sudo apt install libfuse2 (libfuse2t64 trên Ubuntu 24.04 trở về sau).' ;;
    'vi|install.needGit') m='Không tìm thấy git. Hãy cài git trước khi dùng Duolo.' ;;
    'vi|install.next') m='Mở Duolo, hoặc chạy duolo trong một kho git.' ;;
    'vi|install.notInstalled') m='Duolo chưa được cài.' ;;
    'vi|install.pathAdded') m='Đã thêm {dir} vào PATH trong {file}. Mở một terminal mới để dùng lệnh duolo.' ;;
    'vi|install.pathManual') m='Để dùng lệnh duolo, hãy thêm {dir} vào PATH.' ;;
    'vi|install.restart') m='Duolo đang chạy. Thoát rồi mở lại để dùng phiên bản mới.' ;;
    'vi|install.uninstalled') m='Đã gỡ Duolo. Tác vụ và cài đặt vẫn nằm trong {path}; xóa thư mục đó nếu muốn xóa luôn.' ;;
    'vi|install.upToDate') m='Duolo {version} đã được cài trong {path}' ;;
    'vi|install.usage') m='Cài Duolo, hoặc cập nhật lên phiên bản mới nhất.

Cách dùng: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  Cài phiên bản này, ví dụ 0.2.15
  --dir <folder>       Cài ứng dụng vào thư mục này
  --no-modify-path     Không thêm lệnh duolo vào PATH
  --cli-only           Chỉ cài lệnh duolo, cho máy chủ không có giao diện (Linux)
  --uninstall          Gỡ Duolo (giữ lại tác vụ và cài đặt)
  -h, --help           Hiện trợ giúp này' ;;
    'zh-CN|install.cliReady') m='duolo 命令可以用了：{path}' ;;
    'zh-CN|install.downloading') m='正在下载 Duolo {version}…' ;;
    'zh-CN|install.errArch') m='还没有 {system} 版的 Duolo。可以从源码构建：{url}' ;;
    'zh-CN|install.errChecksum') m='{file} 没有下载完整（校验和不一致），请再试一次。' ;;
    'zh-CN|install.errCliOnly') m='单独的 duolo 命令只有 Linux 版。{system} 上请安装应用，它自带 duolo 命令。' ;;
    'zh-CN|install.errDownload') m='无法下载 {url}。请检查网络后再试。' ;;
    'zh-CN|install.errDownloader') m='安装要用到 curl 或 wget，请先装上其中一个再试。' ;;
    'zh-CN|install.errMacOs') m='Duolo 需要 macOS 12 或更新的版本。' ;;
    'zh-CN|install.errNoChecksum') m='拿不到 {file} 的校验和，没法确认下载是否完整。请稍后再试。' ;;
    'zh-CN|install.errNoCli') m='Duolo {version} 没有单独的 duolo 命令，0.2.16 起才有。去掉 --version 就会装最新版。' ;;
    'zh-CN|install.errOption') m='不认识的选项：{option}。加上 --help 查看可用的选项。' ;;
    'zh-CN|install.errOs') m='这个脚本在 macOS 和 Linux 上安装 Duolo。Windows 上请在 PowerShell 里运行：{command}' ;;
    'zh-CN|install.errRunning') m='Duolo 正在运行。请先退出，再运行一次这条命令。' ;;
    'zh-CN|install.errVersion') m='没有找到 Duolo {version}。可用的版本见 {url}' ;;
    'zh-CN|install.installed') m='已安装 Duolo {version}：{path}' ;;
    'zh-CN|install.needFuse') m='没有找到 FUSE 2（libfuse2），AppImage 要用它才能运行。请用包管理器安装，例如 sudo apt install libfuse2（Ubuntu 24.04 及以后是 libfuse2t64）。' ;;
    'zh-CN|install.needGit') m='没有找到 git。使用 Duolo 前请先安装它。' ;;
    'zh-CN|install.next') m='打开 Duolo，或者在 git 仓库里运行 duolo。' ;;
    'zh-CN|install.notInstalled') m='没有安装 Duolo。' ;;
    'zh-CN|install.pathAdded') m='已在 {file} 里把 {dir} 加到 PATH。打开一个新终端就能用 duolo 命令。' ;;
    'zh-CN|install.pathManual') m='要用 duolo 命令，请把 {dir} 加到 PATH。' ;;
    'zh-CN|install.restart') m='Duolo 正在运行，退出后重新打开就是新版本。' ;;
    'zh-CN|install.uninstalled') m='已卸载 Duolo。任务和设置还在 {path}，要一起删掉的话删除这个文件夹。' ;;
    'zh-CN|install.upToDate') m='Duolo {version} 已经装好了：{path}' ;;
    'zh-CN|install.usage') m='安装 Duolo，已经装了的更新到最新版。

用法: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  安装这个版本，例如 0.2.15
  --dir <folder>       把应用装在这个文件夹
  --no-modify-path     不把 duolo 命令加到 PATH
  --cli-only           只装 duolo 命令，给没有桌面的服务器用（Linux）
  --uninstall          卸载 Duolo（任务和设置会保留）
  -h, --help           显示这份说明' ;;
    'zh-TW|install.cliReady') m='duolo 指令可以用了：{path}' ;;
    'zh-TW|install.downloading') m='正在下載 Duolo {version}…' ;;
    'zh-TW|install.errArch') m='還沒有 {system} 版的 Duolo。可以從原始碼建置：{url}' ;;
    'zh-TW|install.errChecksum') m='{file} 沒有下載完整（總和檢查碼不一致），請再試一次。' ;;
    'zh-TW|install.errCliOnly') m='單獨的 duolo 指令只有 Linux 版。{system} 上請安裝應用程式，它內含 duolo 指令。' ;;
    'zh-TW|install.errDownload') m='無法下載 {url}。請檢查網路後再試。' ;;
    'zh-TW|install.errDownloader') m='安裝需要 curl 或 wget，請先裝上其中一個再試。' ;;
    'zh-TW|install.errMacOs') m='Duolo 需要 macOS 12 或更新的版本。' ;;
    'zh-TW|install.errNoChecksum') m='取不到 {file} 的總和檢查碼，無法確認下載是否完整。請稍後再試。' ;;
    'zh-TW|install.errNoCli') m='Duolo {version} 沒有單獨的 duolo 指令，0.2.16 起才有。拿掉 --version 就會裝最新版。' ;;
    'zh-TW|install.errOption') m='無法辨識的選項：{option}。加上 --help 查看可用的選項。' ;;
    'zh-TW|install.errOs') m='這個腳本在 macOS 和 Linux 上安裝 Duolo。Windows 上請在 PowerShell 裡執行：{command}' ;;
    'zh-TW|install.errRunning') m='Duolo 正在執行。請先結束它，再執行一次這個指令。' ;;
    'zh-TW|install.errVersion') m='找不到 Duolo {version}。可用的版本見 {url}' ;;
    'zh-TW|install.installed') m='已安裝 Duolo {version}：{path}' ;;
    'zh-TW|install.needFuse') m='找不到 FUSE 2（libfuse2），AppImage 需要它才能執行。請用套件管理員安裝，例如 sudo apt install libfuse2（Ubuntu 24.04 及以後是 libfuse2t64）。' ;;
    'zh-TW|install.needGit') m='找不到 git。使用 Duolo 前請先安裝它。' ;;
    'zh-TW|install.next') m='開啟 Duolo，或在 git 儲存庫裡執行 duolo。' ;;
    'zh-TW|install.notInstalled') m='沒有安裝 Duolo。' ;;
    'zh-TW|install.pathAdded') m='已在 {file} 裡把 {dir} 加到 PATH。開啟一個新終端機就能用 duolo 指令。' ;;
    'zh-TW|install.pathManual') m='要用 duolo 指令，請把 {dir} 加到 PATH。' ;;
    'zh-TW|install.restart') m='Duolo 正在執行，結束後重新開啟就是新版本。' ;;
    'zh-TW|install.uninstalled') m='已解除安裝 Duolo。任務和設定還在 {path}，要一起刪掉的話刪除這個資料夾。' ;;
    'zh-TW|install.upToDate') m='Duolo {version} 已經裝好了：{path}' ;;
    'zh-TW|install.usage') m='安裝 Duolo，已經裝了的更新到最新版。

用法: curl -fsSL {site}/install.sh | sh -s -- [options]

  --version <version>  安裝這個版本，例如 0.2.15
  --dir <folder>       把應用程式裝在這個資料夾
  --no-modify-path     不把 duolo 指令加到 PATH
  --cli-only           只裝 duolo 指令，給沒有桌面的伺服器用（Linux）
  --uninstall          解除安裝 Duolo（任務和設定會保留）
  -h, --help           顯示這份說明' ;;
    *) return 1 ;;
  esac
}
# END generated messages

# Message in the user's language (English if missing), with `{name}` replaced by the name/value pairs that follow.
text() {
  key=$1
  shift
  lookup "$lang|$key" || lookup "en|$key" || m=$key
  while [ $# -ge 2 ]; do
    out=
    rest=$m
    while :; do
      case $rest in
        *"{$1}"*)
          out=$out${rest%%"{$1}"*}$2
          rest=${rest#*"{$1}"}
          ;;
        *) break ;;
      esac
    done
    m=$out$rest
    shift 2
  done
}
say() {
  text "$@"
  printf '%s\n' "$m" >&2
}
warn() {
  text "$@"
  printf '! %s\n' "$m" >&2
}
die() {
  text "$@"
  printf '✗ %s\n' "$m" >&2
  exit 1
}

# Language: the one picked in the app's settings (unless "auto"), then the macOS system language, then
# LC_ALL / LC_MESSAGES / LANG. Mapped like duolo_core::i18n::match_locale.
detect_lang() {
  tag=
  settings=${DUOLO_HOME:-$HOME/.duolo}/settings.json
  if [ -f "$settings" ]; then
    tag=$(sed -n 's/.*"language"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$settings" | head -n 1)
    [ "$tag" = auto ] && tag=
  fi
  if [ -z "$tag" ] && [ "$(uname -s)" = Darwin ]; then
    tag=$(defaults read -g AppleLanguages 2>/dev/null | sed -n '2s/[[:space:]",]//gp')
  fi
  [ -n "$tag" ] || tag=${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}
  case $tag in
    zh*[Hh]ant* | zh*TW* | zh*tw* | zh*HK* | zh*hk* | zh*MO* | zh*mo*) lang=zh-TW ;;
    zh*) lang=zh-CN ;;
    pt*) lang=pt-BR ;;
    ja* | ko* | es* | fr* | de* | ru* | it* | tr* | vi* | id*) lang=$(printf '%s' "$tag" | cut -c1-2) ;;
    *) lang=en ;;
  esac
}

has() { command -v "$1" >/dev/null 2>&1; }

# Download to a file; `progress` shows a progress bar (for big files).
fetch() {
  if has curl; then
    if [ "${3:-}" = progress ] && [ -t 2 ]; then
      curl -fL --retry 3 --progress-bar -o "$2" "$1"
    else
      curl -fsSL --retry 3 -o "$2" "$1"
    fi
  else
    wget -q -O "$2" "$1"
  fi
}

sha256() {
  if has sha256sum; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

# SHA-256 of a release file: from its .sha256 file, or (older releases) from the digest GitHub records.
expected_sha256() {
  if fetch "$BASE/download/v$version/$1.sha256" "$tmp/sum" 2>/dev/null; then
    sed -n '1s/^\([0-9a-fA-F]\{64\}\).*/\1/p' "$tmp/sum" | tr 'A-F' 'a-f'
    return
  fi
  fetch "$API/tags/v$version" "$tmp/release.json" 2>/dev/null || return 0
  # No jq: strip whitespace, split on commas, and take the first digest after this file's name
  # (starting over at any other file's name).
  tr -d ' \t\r\n' <"$tmp/release.json" | tr ',' '\n' | awk -v want="\"name\":\"$1\"" '
    index($0, "\"name\":\"") { found = index($0, want) > 0 }
    found && match($0, /"digest":"sha256:[0-9a-f]+"/) { print substr($0, RSTART + 17, 64); exit }'
}

# Download a release file into $tmp and stop if it doesn't verify.
download() {
  url=$BASE/download/v$version/$1
  if ! fetch "$url" "$tmp/$1" progress; then
    # Releases before 0.2.16 have no ARM build: the release exists (it has an update manifest) but not this file.
    if { [ -n "${missing_arch:-}" ] || [ -n "${missing_cli:-}" ]; } &&
      fetch "$BASE/download/v$version/latest.json" "$tmp/release.json" 2>/dev/null; then
      [ -z "${missing_cli:-}" ] || die "install.errNoCli" version "$version"
      die "install.errArch" system "$missing_arch" url "https://github.com/$REPO#install"
    fi
    # A pinned version without this file is most likely a mistyped version.
    [ -z "$pinned" ] || die "install.errVersion" version "$version" url "https://github.com/$REPO/releases"
    die "install.errDownload" url "$url"
  fi
  want=$(expected_sha256 "$1")
  [ -n "$want" ] || die "install.errNoChecksum" file "$1"
  [ "$(sha256 "$tmp/$1")" = "$want" ] || die "install.errChecksum" file "$1"
}

resolve_version() {
  pinned=$version
  if [ -z "$version" ]; then
    fetch "$BASE/latest/download/latest.json" "$tmp/latest.json" || die "install.errDownload" url "$BASE/latest"
    version=$(sed -n 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$tmp/latest.json" | head -n 1)
    [ -n "$version" ] || die "install.errDownload" url "$BASE/latest"
  fi
  version=${version#v}
}

# Whether this Duolo.app (not a copy elsewhere) is running.
mac_running() {
  pgrep -f "$1/Contents/MacOS/Duolo" >/dev/null 2>&1
}

install_mac() {
  major=$(sw_vers -productVersion | cut -d . -f 1)
  [ "$major" -ge 12 ] || die "install.errMacOs"
  if [ -n "$dir" ]; then
    mkdir -p "$dir"
  elif [ -w /Applications ]; then
    dir=/Applications
  else
    dir=$HOME/Applications
    mkdir -p "$dir"
  fi
  app=$dir/Duolo.app
  installed=
  if [ -d "$app" ]; then
    installed=$(defaults read "$app/Contents/Info" CFBundleShortVersionString 2>/dev/null || true)
  fi
  if [ "$installed" = "$version" ]; then
    say "install.upToDate" version "$version" path "$app"
  else
    say "install.downloading" version "$version"
    # The updater bundle: the signed, notarized universal Duolo.app; no disk image to mount.
    download Duolo.app.tar.gz
    staging=$dir/.duolo-install-$$
    rm -rf "$staging"
    mkdir "$staging"
    tar -xzf "$tmp/Duolo.app.tar.gz" -C "$staging"
    [ -d "$staging/Duolo.app" ] || die "install.errDownload" url "$url"
    # Move the old app aside and the new one in, as the in-app updater does; a running Duolo gets the new
    # version when reopened.
    if [ -e "$app" ]; then
      mv "$app" "$staging/old.app"
    fi
    mv "$staging/Duolo.app" "$app"
    rm -rf "$staging"
    say "install.installed" version "$version" path "$app"
    if mac_running "$app"; then
      warn "install.restart"
    fi
  fi
  exe=$app/Contents/MacOS/Duolo
}

install_linux() {
  # Tauri names the AppImages Duolo_<version>_amd64 / _aarch64.
  case $(uname -m) in
    x86_64 | amd64) arch=amd64 ;;
    aarch64 | arm64)
      arch=aarch64
      missing_arch="Linux $(uname -m), Duolo $version"
      ;;
    *) die "install.errArch" system "Linux $(uname -m)" url "https://github.com/$REPO#install" ;;
  esac
  data=${XDG_DATA_HOME:-$HOME/.local/share}
  dir=${dir:-$data/duolo}
  mkdir -p "$dir"
  # No version in the name: updates replace the file in place, so the menu entry and `duolo` keep working.
  app=$dir/Duolo.AppImage
  say "install.downloading" version "$version"
  download "Duolo_${version}_$arch.AppImage"
  chmod +x "$tmp/Duolo_${version}_$arch.AppImage"
  # Rename within the same folder: a running Duolo keeps using the old file.
  mv "$tmp/Duolo_${version}_$arch.AppImage" "$dir/.Duolo.AppImage.new"
  mv "$dir/.Duolo.AppImage.new" "$app"
  say "install.installed" version "$version" path "$app"
  desktop_entry
  exe=$app
  if ! has_fuse; then
    warn "install.needFuse"
  fi
  if ! has git; then
    warn "install.needGit"
  fi
}

# The app menu entry, with the icon taken from the AppImage (extracting needs no FUSE).
desktop_entry() {
  icon=
  if (cd "$tmp" && "$app" --appimage-extract 'usr/share/icons/hicolor/128x128/apps/Duolo.png') >/dev/null 2>&1 &&
    [ -f "$tmp/squashfs-root/usr/share/icons/hicolor/128x128/apps/Duolo.png" ]; then
    cp "$tmp/squashfs-root/usr/share/icons/hicolor/128x128/apps/Duolo.png" "$dir/duolo.png"
    icon=$dir/duolo.png
  fi
  apps=$data/applications
  mkdir -p "$apps"
  {
    printf '[Desktop Entry]\nType=Application\nName=Duolo\n'
    printf 'Exec="%s" %%U\n' "$app"
    [ -z "$icon" ] || printf 'Icon=%s\n' "$icon"
    printf 'Categories=Development;\nStartupWMClass=Duolo\nTerminal=false\n'
  } >"$apps/duolo.desktop"
  if has update-desktop-database; then
    update-desktop-database "$apps" >/dev/null 2>&1 || true
  fi
}

# AppImages need FUSE 2 to run. Without ldconfig we can't tell, so assume it's there rather than warn wrongly.
has_fuse() {
  for ldconfig in ldconfig /sbin/ldconfig /usr/sbin/ldconfig; do
    if has "$ldconfig"; then
      "$ldconfig" -p 2>/dev/null | grep -q 'libfuse\.so\.2' && return 0
      return 1
    fi
  done
  return 0
}

# The `duolo` command: byte for byte what the app writes on every start, so the app leaves it alone.
install_cli() {
  bin=${DUOLO_HOME:-$HOME/.duolo}/bin
  mkdir -p "$bin"
  quoted=$(printf '%s' "$exe" | sed "s/'/'\\\\''/g")
  printf '#!/bin/sh\n# Duolo 的命令行，由桌面应用生成。\nexec %s __cli "$@"\n' "'$quoted'" >"$bin/duolo"
  chmod 755 "$bin/duolo"
  say "install.cliReady" path "$bin/duolo"
  add_to_path
}

# Only the `duolo` command (no desktop app), for servers without a desktop: the standalone binary built for
# each release (duolo-<version>-linux-<arch>.tar.gz, from 0.2.16 on).
install_cli_only() {
  [ "$(uname -s)" = Linux ] || die "install.errCliOnly" system "$(uname -s)"
  case $(uname -m) in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "install.errArch" system "Linux $(uname -m)" url "https://github.com/$REPO#install" ;;
  esac
  missing_cli=1
  archive=duolo-$version-linux-$arch.tar.gz
  say "install.downloading" version "$version"
  download "$archive"
  tar -xzf "$tmp/$archive" -C "$tmp" duolo
  bin=${DUOLO_HOME:-$HOME/.duolo}/bin
  mkdir -p "$bin"
  # Replace through a rename, so a running `duolo` keeps its file.
  mv "$tmp/duolo" "$bin/.duolo.new"
  chmod 755 "$bin/.duolo.new"
  mv "$bin/.duolo.new" "$bin/duolo"
  say "install.cliReady" path "$bin/duolo"
  add_to_path
  if ! has git; then
    warn "install.needGit"
  fi
}

on_path() {
  case ":$PATH:" in
    *":$1:"*) return 0 ;;
  esac
  return 1
}

# Make `duolo` reachable: nothing to do if it's on PATH; link it into ~/.local/bin if that is on PATH;
# otherwise add a line to the shell's startup file (with --no-modify-path, only say how).
add_to_path() {
  if on_path "$bin"; then
    return
  fi
  local_bin=$HOME/.local/bin
  if on_path "$local_bin" && [ -d "$local_bin" ]; then
    if [ ! -e "$local_bin/duolo" ] || [ "$(readlink "$local_bin/duolo" 2>/dev/null)" = "$bin/duolo" ]; then
      ln -sf "$bin/duolo" "$local_bin/duolo"
      return
    fi
  fi
  if [ "$modify_path" = 0 ]; then
    say "install.pathManual" dir "$bin"
    return
  fi
  # Write a literal $HOME into the startup file.
  shown=$bin
  # shellcheck disable=SC2016
  case $bin in
    "$HOME"/*) shown='$HOME'${bin#"$HOME"} ;;
  esac
  case ${SHELL:-} in
    */zsh)
      rc=${ZDOTDIR:-$HOME}/.zshrc
      line="export PATH=\"$shown:\$PATH\" $MARK"
      ;;
    */bash)
      if [ "$(uname -s)" = Darwin ]; then rc=$HOME/.bash_profile; else rc=$HOME/.bashrc; fi
      line="export PATH=\"$shown:\$PATH\" $MARK"
      ;;
    */fish)
      rc=${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/duolo.fish
      mkdir -p "$(dirname "$rc")"
      line="fish_add_path -g \"$bin\" $MARK"
      ;;
    *)
      rc=$HOME/.profile
      line="export PATH=\"$shown:\$PATH\" $MARK"
      ;;
  esac
  if ! grep -qF "$MARK" "$rc" 2>/dev/null; then
    printf '\n%s\n' "$line" >>"$rc"
  fi
  say "install.pathAdded" dir "$bin" file "$rc"
}

remove_mac_app() {
  [ -d "$1" ] || return 0
  if mac_running "$1"; then
    die "install.errRunning"
  fi
  rm -rf "$1"
  found=1
}

uninstall() {
  found=
  if [ "$(uname -s)" = Darwin ]; then
    if [ -n "$dir" ]; then
      remove_mac_app "$dir/Duolo.app"
    else
      remove_mac_app /Applications/Duolo.app
      remove_mac_app "$HOME/Applications/Duolo.app"
    fi
  else
    data=${XDG_DATA_HOME:-$HOME/.local/share}
    d=${dir:-$data/duolo}
    if [ -f "$d/Duolo.AppImage" ]; then
      rm -f "$d/Duolo.AppImage" "$d/duolo.png"
      rmdir "$d" 2>/dev/null || true
      rm -f "$data/applications/duolo.desktop"
      found=1
    fi
  fi
  home=${DUOLO_HOME:-$HOME/.duolo}
  bin=$home/bin
  if [ "$(readlink "$HOME/.local/bin/duolo" 2>/dev/null)" = "$bin/duolo" ]; then
    rm -f "$HOME/.local/bin/duolo"
  fi
  rm -f "$bin/duolo"
  for rc in "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile"; do
    if grep -qF "$MARK" "$rc" 2>/dev/null; then
      grep -vF "$MARK" "$rc" >"$rc.duolo-tmp" || true
      cat "$rc.duolo-tmp" >"$rc"
      rm -f "$rc.duolo-tmp"
    fi
  done
  rm -f "${XDG_CONFIG_HOME:-$HOME/.config}/fish/conf.d/duolo.fish"
  if [ -n "$found" ]; then
    say "install.uninstalled" path "$home"
  else
    say "install.notInstalled"
  fi
}

main() {
  detect_lang
  version=${DUOLO_VERSION:-}
  dir=
  modify_path=1
  action=install
  while [ $# -gt 0 ]; do
    case $1 in
      --version)
        [ $# -ge 2 ] || die "install.errOption" option "$1"
        version=$2
        shift
        ;;
      --version=*) version=${1#*=} ;;
      --dir)
        [ $# -ge 2 ] || die "install.errOption" option "$1"
        dir=$2
        shift
        ;;
      --dir=*) dir=${1#*=} ;;
      --no-modify-path) modify_path=0 ;;
      --uninstall) action=uninstall ;;
      --cli-only) action=cli ;;
      -h | --help)
        say "install.usage" site "$site"
        exit 0
        ;;
      *) die "install.errOption" option "$1" ;;
    esac
    shift
  done
  case $(uname -s) in
    Darwin | Linux) ;;
    *) die "install.errOs" command "irm $site/install.ps1 | iex" ;;
  esac
  if [ "$action" = uninstall ]; then
    uninstall
    return
  fi
  has curl || has wget || die "install.errDownloader"
  tmp=$(mktemp -d 2>/dev/null || mktemp -d -t duolo)
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' INT TERM
  resolve_version
  if [ "$action" = cli ]; then
    install_cli_only
    return
  fi
  if [ "$(uname -s)" = Darwin ]; then
    install_mac
  else
    install_linux
  fi
  install_cli
  say "install.next"
}

# Runs only once the whole script has arrived, so a cut-off `curl | sh` doesn't run half of it.
main "$@"
