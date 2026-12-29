<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Tutti gli agenti di programmazione del tuo computer, guidati da un unico posto.</b><br>Qualsiasi agente CLI e qualsiasi agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot e gli altri, fianco a fianco, con gli abbonamenti che paghi già.<br>Uno scrive, un altro revisiona, e Duolo Bot fa andare avanti ogni attività.<br>Rust nativo, non Electron: un settimo delle dimensioni o meno, un terzo della memoria e metà della CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versione" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licenza: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=it">Sito web</a> · <a href="#installazione">Installazione</a> · <a href="#perché-duolo">Perché Duolo</a> · <a href="#duolo-a-confronto-con-orca">Duolo a confronto con Orca</a> · <a href="docs/guide.md">Guida (in inglese)</a> · <a href="#community">Community</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <b>Italiano</b> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="La finestra completa di Duolo: quattro attività fianco a fianco, Claude Code che scrive, Codex che aspetta la tua approvazione, la modifica di Gemini CLI in revisione e una revisione di Claude Code che ha trovato due problemi"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot su iPhone: dici cosa fare e ti dice cosa ti aspetta">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo su iPhone: le attività di tutti i progetti, due delle quali ti aspettano">
</p>

Duolo è un'app desktop per far lavorare agenti di programmazione in parallelo. Ogni attività ha il suo branch git e il suo worktree, con dentro la vera CLI dell'agente. Un secondo modello revisiona il lavoro, e un solo bot può gestire tutto per te. Tutto gira sul tuo computer o sul tuo server, con i tuoi account. macOS, Windows e Linux, più app per [iPhone](https://apps.apple.com/it/app/duolo/id6839929556) e [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Principi di progettazione

- **Semplice da usare, non semplice dentro.** Tre pannelli: le attività, l'agente, la sua revisione e le sue modifiche. Niente tour guidati, niente popup da chiudere. Il lavoro si nasconde dietro un pulsante: richieste di fiducia e di aggiornamento gestite in anticipo, stato comunicato dagli agenti stessi, merge che non possono perdere il tuo lavoro, l'account successivo quando uno si esaurisce.
- **Un nucleo piccolo, il resto plugin.** Il nucleo conosce attività, agenti, terminali e git. Database, community, issue di GitHub, notifiche, consumo di token e temi sono plugin sulla stessa API di chiunque altro, e disattivarne uno lo rimuove del tutto. Un agente è una dichiarazione, quindi uno nuovo non richiede modifiche al nucleo.
- **Gli agenti come una squadra.** Uno scrive, un altro revisiona, un terzo subentra a metà strada, e Duolo Bot distribuisce il lavoro e lo segue.
- **Le decisioni restano a te.** Gli agenti girano come le loro vere CLI, dove puoi vederli e prendere il controllo. Merge, push, pull request, scritture sul database e pulizie aspettano te, e questo è imposto dal codice.

## Perché Duolo

### Tutti i tuoi agenti, in un unico posto

- **Qualsiasi agente CLI e qualsiasi agente ACP, quello vero.** Ne sono integrati 45: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp e altri. Qualsiasi altro agente da riga di comando si aggiunge in Impostazioni → Agenti con il suo comando, oppure con [un solo file](docs/agents.md). Qualsiasi agente che parli l'[Agent Client Protocol](https://agentclientprotocol.com) si aggiunge lì, con il suo comando o con un clic dall'ACP Registry. Ognuno gira così com'è, nel proprio terminale o in una vista chat della stessa sessione, con il modello che scegli per l'attività.
- **Tutte le attività fianco a fianco.** Ogni attività ha il suo branch e il suo worktree, così gli agenti non si pestano mai i piedi né toccano la tua copia di lavoro. Seguine fino a sei insieme.
- **Attività su misura del lavoro.** Un'attività può modificare più repository insieme, tutti sullo stesso branch, e il merge o l'apertura delle pull request li copre tutti. Un'attività rapida non richiede né progetto né git: ha una sua cartella vuota, che più avanti puoi tenere come progetto.
- **Riprendi da dove avevi lasciato.** Importa una sessione iniziata fuori da Duolo, da qualsiasi agente installato e da qualsiasi cartella, e riprende sul posto, con la sua cronologia.
- **Una riga ti dice chi ha bisogno di te.** Gli agenti comunicano da soli il proprio stato, quindi Duolo non deve indovinarlo dallo schermo. La riga di ogni attività dice in corso, ti aspetta, completata o non riuscita, e `⌥↓` salta alla prossima che ha bisogno di te. Gli agenti partono senza fermarsi su richieste di fiducia o di aggiornamento.
- **Più agenti in un'attività.** Claude scrive, Codex revisiona e a metà strada subentra Gemini. Puoi anche biforcare un'attività perché due agenti ci provino in parallelo. Torna indietro e ogni agente riprende la propria conversazione.
- **Guidalo da ovunque.** Dalla scrivania, dal telefono, da un browser, a voce, dalla riga di comando `duolo` o da un'interfaccia da terminale via SSH. Tutti lavorano sulle stesse attività.

### Uno scrive, un altro revisiona

Non devi leggere ogni diff da solo. Qualsiasi agente può revisionare il lavoro di un altro in una copia usa e getta che include le modifiche non committate. I rilievi sono numerati, da P0 (si rompe dopo il merge) a P2, e tornano all'autore con un clic. L'autore risponde a ognuno: corretto, oppure non lo cambio e perché. Decidi tu su quelli rifiutati. Il giro successivo controlla le correzioni e ciò che è cambiato da allora, senza riaprire quanto già chiuso. Quando sei soddisfatto, fai il merge o apri una pull request dalla stessa finestra.

### Un solo bot per tutte le tue attività

Fissato in cima alla barra laterale, Duolo Bot è da dove parti. Digli cosa vuoi, su tutti i tuoi progetti. Divide il lavoro in attività, tenendo i passaggi dipendenti nella stessa attività, sceglie gli agenti, li avvia e ti dice in una riga chi ha preso cosa. Poi segue il lavoro: si imposta dei promemoria, controlla le attività quando si fermano e torna da te solo quando serve una decisione. I piani grandi aspettano la tua approvazione. Merge, push, pull request e installazione di plugin la aspettano sempre, e questa regola è imposta dal codice, non lasciata al bot. Gira sull'agente che scegli, ricorda come ti piace lavorare in un `memory.md` che puoi modificare, e sul telefono è la prima schermata che vedi.

### Sul tuo server, da qualsiasi browser

Gli agenti non devono per forza girare sul tuo portatile. Aggiungi un server Linux che raggiungi via SSH e i suoi progetti, agenti e terminali compaiono nell'app desktop accanto a quelli locali. Chiudi il portatile e continuano a lavorare. Oppure esegui `duolo serve --web` sul server, direttamente o con [Docker Compose](docker/compose.yml), e apri Duolo in qualsiasi browser, senza installare nulla dove ti trovi: crea attività, parla con gli agenti, revisiona, fai il merge e apri pull request. L'app desktop e il browser mostrano le stesse attività. È la tua copia, solo per te, e si raggiunge soltanto dal server stesso finché non apri un accesso via SSH, Tailscale o HTTPS.

### Abbastanza leggero da lasciarlo aperto

Duolo è un nucleo in Rust in un guscio Tauri che usa la WebView del sistema, e le sue app per telefono sono in Swift e Kotlin nativi. Questo lo rende una frazione delle dimensioni degli strumenti basati su Electron e React Native: 33 MB da scaricare su Mac e 12 MB su Windows, 10,5 MB su iPhone e 4,5 MB su Android. Con dieci attività di Claude Code aperte usa 160–370 MB di memoria, da un terzo a un sesto di quanto usa Orca per le stesse attività, e circa metà della sua CPU. Le attività inattive non costano quasi nulla. Quando la finestra è nascosta, animazioni, timer e aggiornamenti dello schermo si fermano, e le modifiche di un'attività vengono ricontate solo quando qualcosa può averle cambiate, così CPU e GPU restano ai tuoi agenti. I controlli in background, come trovare le cartelle delle attività i cui file di build occupano spazio su disco, sono codice normale e non consumano token.

### E altro ancora

- **GitHub e GitLab, dall'issue al merge.** Avvia un'attività da un'issue o da una pull request o merge request aperta. Segui controlli e commenti accanto all'attività, invia all'agente i controlli falliti e le osservazioni, e fai il merge quando è pronta. Funziona anche con GitLab self-hosted.
- **Cambia rotta a metà strada.** Nella vista chat puoi continuare a scrivere mentre l'agente lavora; Claude Code e Codex leggono subito. Con questi due puoi anche tornare a un messaggio precedente e riportare indietro anche i file.
- **Una voce che conosce il tuo codice.** Premi `⌥Space` e parla. Il riconoscimento conosce i nomi dei file e gli identificatori dell'attività e ricompone i nomi detti a pezzi («use state» → `useState`). Funziona anche sul telefono.
- **Indica all'agente esattamente ciò che intendi.** Scrivi `@` nella chat, o premi `⌘⇧U` nel terminale, per allegare un file, le modifiche dell'attività, un branch, una tabella o le righe che hai scelto da una query. L'agente riceve ciò che hai scelto, come dati, e nulla viene inviato finché non lo invii tu.
- **Agenti che leggono il tuo database.** Aggiungi a un progetto una connessione a uno dei 20 database supportati (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng e altri), tramite un jump host SSH se serve, poi decidi attività per attività: sola lettura, conferma di ogni scrittura, oppure lettura e scrittura. L'agente chiede quando gli serve di più, e accanto all'attività vedi ogni query eseguita, con i risultati come tabella o grafico. Le password restano nell'archivio delle credenziali del sistema.
- **File e note accanto all'attività.** Apri, modifica e cerca nei file con evidenziazione della sintassi, visualizza l'anteprima di Markdown e HTML e tieni note da passare a un agente.
- **Plugin.** Installali dal catalogo, o chiedi a Duolo Bot di crearne uno per te. Un plugin che esegue codice resta disattivato finché non accetti ciò che può fare.
- **Non si ferma al limite di utilizzo.** Accedi con più account Claude o ChatGPT. Quando uno si esaurisce, l'attività passa al successivo e continua la stessa conversazione.
- **Guarda dove vanno i token.** Una pagina mostra i token usati dai tuoi agenti in un giorno, una settimana o fino a 90 giorni, per agente e modello, comprese le sessioni eseguite fuori da Duolo.
- **Non si perde niente.** Chiudere un'attività committa prima le sue modifiche in sospeso sul suo branch. Il merge non tocca mai la tua copia di lavoro se rischia di farti perdere qualcosa.
- **Il tuo telefono, con crittografia end-to-end.** Segui le attività, rispondi agli agenti, avviane di nuove, fai il merge o apri una pull request e apri la pagina del tuo server di sviluppo. Vedi il terminale di qualsiasi agente così com'è sul tuo computer e scrivici dentro. Il server di Duolo inoltra solo messaggi che non può leggere.
- **Automazioni.** Esegui cose secondo un calendario. Puoi anche dire semplicemente a un agente «ogni giorno feriale alle 9, …».
- **14 lingue** nell'app, nella riga di comando, nell'interfaccia da terminale e nelle app per telefono.

Ogni funzione, scorciatoia e impostazione è nella [Guida](docs/guide.md) (in inglese).

## Duolo a confronto con Orca

**Tutto ciò per cui usi Orca, con un ottavo del download, un terzo della memoria e metà della CPU, e con revisione, passaggio di consegne e un bot inclusi.**

Entrambi eseguono le vere CLI degli agenti con i tuoi abbonamenti, un worktree git per attività, con diff, merge, pull request, app per telefono, automazioni e viste terminale e chat. Duolo può usare gli account con cui hai già effettuato l'accesso in Orca, quindi puoi tenerli installati entrambi mentre lo provi.

### Dimensioni e velocità

| | Duolo | Orca |
|---|---|---|
| Basato su | Rust e la WebView di sistema | Electron |
| Download, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Installato su un Mac | **75 MB** | 650 MB |
| App per telefono, iPhone / Android | **10,5 MB / 4,5 MB**, Swift e Kotlin nativi | 37,6 MB / 127 MB, React Native |
| Memoria, 10–16 attività | **160–370 MB** | 940–1.060 MB |
| CPU, attività inattive / tre agenti al lavoro | **1,3% / 3,5%** | 2,6% / 9,9% |
| Dall'avvio alle attività sullo schermo | **1,0 s** | 1,6 s |

Un'app Electron si porta dietro il proprio Chromium e il proprio Node.js; la finestra di Duolo usa la WebView che il sistema ha già. Inoltre non fa nulla finché nulla cambia: la finestra si aggiorna quando un agente scrive o lo stato di un'attività cambia, e tutto si ferma quando la finestra è nascosta.

### Cosa cambia

| | Duolo | Orca |
|---|---|---|
| Un secondo modello revisiona, i rilievi tornano con un clic | ✓ a giri, fino alla chiusura | Revisioni tu il diff |
| Passare un'attività a un altro agente a metà, con la conversazione | ✓ | – |
| Account successivo al limite di utilizzo, stessa conversazione | ✓ automatico | Cambi tu account |
| Un bot che gestisce le attività di tutti i tuoi progetti | ✓ segue il lavoro, chiede prima che qualcosa esca dal tuo computer | Un agente orchestratore divide un lavoro tra esecutori |
| Agenti che interrogano il tuo database, con permessi per attività | ✓ | – |
| Controllo giornaliero delle cartelle di attività che sprecano disco | ✓ senza consumare token | – |
| Input vocale che conosce gli identificatori dell'attività | ✓ automatico | Dettatura con un vocabolario che mantieni tu |
| Interfaccia da terminale via SSH | ✓ | – |
| Agenti su macchine remote | ✓ server SSH | ✓ host SSH, server remoto, VM cloud |
| In un browser, dal tuo server | ✓ installato o con Docker Compose | ✓ `orca serve` |
| Bot in Slack, GitHub e Linear | – | ✓ |

Misurato su un Mac con Apple silicon con [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 contro Orca 1.4.301, ciascuno con dieci attività di Claude Code, contando i processi dell'app e i comandi git che esegue, non gli agenti. Le dimensioni di download sono di Duolo 0.2.30 e Orca 1.4.309; le dimensioni per telefono sono quella dell'App Store e quella dell'APK universale. Le funzioni di Orca sono tratte dal suo README e dal suo sito a dicembre 2026; «–» significa che non l'abbiamo trovata lì.

## Installazione

**macOS e Linux**, in un terminale:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, in PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

Lo script sceglie la build per il tuo sistema, la verifica, installa l'app e aggiunge il comando `duolo` al tuo PATH. Puoi anche scaricare un pacchetto (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) dall'[ultima versione](https://github.com/OtterMind/duolo/releases/latest). Duolo si aggiorna da solo.

**Telefono:** inquadra il codice QR di download in Impostazioni → Telefono sul tuo computer, oppure scarica Duolo dall'[App Store](https://apps.apple.com/it/app/duolo/id6839929556) o da [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (o l'`.apk` dell'ultima versione). Poi abbinalo con il codice QR nello stesso punto.

**Su un server Linux, per usarlo da un browser:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # resta attivo finché non lo fermi
duolo web link      # in un altro terminale: mostra un link che fa accedere un browser
```

È in ascolto su `127.0.0.1:7420` del server. L'accesso da altrove, systemd e Docker sono nella [Guida](docs/guide.md#duolo-in-a-browser) (in inglese).

Ti servono anche git e almeno una CLI di agente. Duolo può installare Claude Code e Codex per te e farti accedere con il tuo account Claude o ChatGPT. Le opzioni di installazione, tutti i pacchetti, un'installazione solo da riga di comando per i server e la compilazione dai sorgenti sono nella [Guida](docs/guide.md#install) (in inglese).

## Per iniziare

1. **Aggiungi un progetto** (`⌘O`): apri una cartella, clona uno o più repository da GitHub o GitLab o scegli un repository che Duolo ha trovato sul tuo computer. Per qualcosa di occasionale senza progetto, premi `⌘⌥N` per un'attività rapida.
2. **Descrivi l'attività** (`⌘N`): scrivi o di' cosa vuoi e premi Invio. Duolo crea un branch e un worktree e avvia l'agente. Oppure dillo a Duolo Bot, che avvierà le attività per te.
3. **Revisiona** (`⌘⇧R`): un secondo agente revisiona la modifica e tu gli rimandi i rilievi. Poi apri Modifiche per fare il merge del branch o creare una pull request.

Dalla riga di comando:

```sh
cd ~/code/shop
duolo                                                       # aprire Duolo con questo repository
duolo new "Esportare gli ordini in CSV, filtro per data"    # creare un'attività senza aprire l'app
duolo new --issue 123                                       # creare un'attività dall'issue GitHub o GitLab #123
duolo new --repo api --repo web "Rinominare userId"         # un'attività su due repository
duolo new --no-project "Convertire questi CSV in JSON"      # un'attività rapida, senza progetto né git
duolo review 3 -r codex                                     # far revisionare l'attività 3 a Codex
duolo handoff 3 --to gemini --fork                          # Gemini ci prova in una nuova attività; l'attività 3 continua
duolo pr 3                                                  # fare push del branch dell'attività 3 e aprire una pull request
duolo tui                                                   # interfaccia da terminale, comoda via SSH
duolo serve --web                                           # usare Duolo in un browser, dal tuo server
```

## Community

- **Nell'app.** Il pulsante con le persone in cima alla barra laterale apre la community di Duolo accanto alle tue attività. Segnala bug, chiedi funzioni e ricevi risposte lì, senza lasciare il lavoro.
- **Gruppo WeChat** (in cinese). Per provare per primo le nuove build e decidere insieme cosa viene dopo, inquadra il codice con WeChat. Il codice del gruppo dura sette giorni; se è scaduto, ci trovi nella community dentro l'app.
- **GitHub.** Leggiamo anche le [issue](https://github.com/OtterMind/duolo/issues).

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Codice QR del gruppo WeChat di Duolo"></p>

## Contribuire

Issue e pull request sono benvenute. L'organizzazione del codice è in [docs/architecture.md](docs/architecture.md) (in cinese). Prima di inviare, esegui:

```sh
(cd app && pnpm build)          # controllo dei tipi e dei file di lingua
(cd app && pnpm test)           # i test di layout girano in WebKit: pnpm exec playwright install webkit, una volta
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # se hai modificato il server; prima esegui docker compose up -d
```

Le convenzioni sono in [AGENTS.md](AGENTS.md): ogni testo visibile all'utente deve esistere in tutte le 14 lingue, e l'app desktop deve funzionare su tutti e tre i sistemi.

## Licenza

[MIT](LICENSE). Claude e Claude Code sono marchi di Anthropic, e Codex è un marchio di OpenAI. Duolo è un progetto indipendente e non è affiliato a nessuna delle due aziende, né a Orca.
