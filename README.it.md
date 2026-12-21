<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Tutti gli agenti di programmazione del tuo computer, guidati da un unico posto.</b><br>Qualsiasi agente CLI e qualsiasi agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot e gli altri, fianco a fianco, con gli abbonamenti che paghi già.<br>Uno scrive, un altro revisiona, e Duolo Bot fa andare avanti ogni attività.<br>Rust nativo, non Electron: un settimo delle dimensioni o meno, un terzo della memoria e metà della CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versione" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licenza: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=it">Sito web</a> · <a href="#installazione">Installazione</a> · <a href="#perché-duolo">Perché Duolo</a> · <a href="#duolo-a-confronto-con-orca-e-t3-code">Duolo a confronto con Orca e T3 Code</a> · <a href="docs/guide.md">Guida (in inglese)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <b>Italiano</b> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: le attività con il loro stato nella barra laterale, Claude Code nel pannello principale e una revisione di Codex delle sue modifiche"></p>

Duolo è un'app desktop per far lavorare agenti di programmazione in parallelo. Ogni attività ha il suo branch git e il suo worktree, con dentro la vera CLI dell'agente. Un secondo modello revisiona il lavoro, e un solo bot può gestire tutto per te. Tutto gira sul tuo computer, con i tuoi account. macOS, Windows e Linux, più app per [iPhone](https://apps.apple.com/it/app/duolo/id6839929556) e [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Perché Duolo

### Tutti i tuoi agenti, in un unico posto

- **Qualsiasi agente CLI e qualsiasi agente ACP, quello vero.** Ne sono integrati 43: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp e altri. Qualsiasi altro agente da riga di comando si aggiunge in Impostazioni → Agenti con il suo comando, oppure con [un solo file](docs/agents.md). Qualsiasi agente che parli l'[Agent Client Protocol](https://agentclientprotocol.com) si aggiunge lì, con il suo comando o con un clic dall'ACP Registry. Ognuno gira così com'è, nel proprio terminale o in una vista chat della stessa sessione.
- **Tutte le attività fianco a fianco.** Ogni attività ha il suo branch e il suo worktree, così gli agenti non si pestano mai i piedi né toccano la tua copia di lavoro. Seguine fino a sei insieme.
- **Una riga ti dice chi ha bisogno di te.** Gli agenti comunicano da soli il proprio stato, quindi Duolo non deve indovinarlo dallo schermo. La riga di ogni attività dice in corso, ti aspetta, completata o non riuscita, e `⌥↓` salta alla prossima che ha bisogno di te. Gli agenti partono senza fermarsi su richieste di fiducia o di aggiornamento.
- **Più agenti in un'attività.** Claude scrive, Codex revisiona e a metà strada subentra Gemini. Puoi anche biforcare un'attività perché due agenti ci provino in parallelo. Torna indietro e ogni agente riprende la propria conversazione.
- **Guidalo da ovunque.** Dalla scrivania, dal telefono, a voce, dalla riga di comando `duolo` o da un'interfaccia da terminale via SSH. Tutti lavorano sulle stesse attività.

### Uno scrive, un altro revisiona

Non devi leggere ogni diff da solo. Qualsiasi agente può revisionare il lavoro di un altro in una copia usa e getta che include le modifiche non committate. I rilievi sono numerati, da P0 (si rompe dopo il merge) a P2, e tornano all'autore con un clic. L'autore risponde a ognuno: corretto, oppure non lo cambio e perché. Decidi tu su quelli rifiutati. Il giro successivo controlla le correzioni e ciò che è cambiato da allora, senza riaprire quanto già chiuso. Quando sei soddisfatto, fai il merge o apri una pull request dalla stessa finestra.

### Un solo bot per tutte le tue attività

Fissato in cima alla barra laterale, Duolo Bot è da dove parti. Digli cosa vuoi, su tutti i tuoi progetti. Divide il lavoro in attività, tenendo i passaggi dipendenti nella stessa attività, sceglie gli agenti, li avvia e ti dice in una riga chi ha preso cosa. Poi segue il lavoro: si imposta dei promemoria, controlla le attività quando si fermano e torna da te solo quando serve una decisione. I piani grandi aspettano la tua approvazione. Merge, push, pull request e installazione di plugin la aspettano sempre, e questa regola è imposta dal codice, non lasciata al bot. Ricorda come ti piace lavorare in un `memory.md` che puoi modificare, e sul telefono è la prima schermata che vedi.

### Abbastanza leggero da lasciarlo aperto

Duolo è un nucleo in Rust in un guscio Tauri che usa la WebView del sistema, e le sue app per telefono sono in Swift e Kotlin nativi. Questo lo rende una frazione delle dimensioni degli strumenti basati su Electron e React Native: 33 MB da scaricare su Mac e 12 MB su Windows, 10,5 MB su iPhone e 4,5 MB su Android. Con dieci attività di Claude Code aperte usa 160–370 MB di memoria, da un terzo a un sesto di quanto usa Orca per le stesse attività, e circa metà della sua CPU. Le attività inattive non costano quasi nulla. Quando la finestra è nascosta, animazioni, timer e aggiornamenti dello schermo si fermano, e le modifiche di un'attività vengono ricontate solo quando qualcosa può averle cambiate, così CPU e GPU restano ai tuoi agenti. I controlli in background, come trovare le cartelle delle attività i cui file di build occupano spazio su disco, sono codice normale e non consumano token.

### E altro ancora

- **Una voce che conosce il tuo codice.** Premi `⌥Space` e parla. Il riconoscimento conosce i nomi dei file e gli identificatori dell'attività e ricompone i nomi detti a pezzi («use state» → `useState`). Funziona anche sul telefono.
- **Non si ferma al limite di utilizzo.** Accedi con più account Claude o ChatGPT. Quando uno si esaurisce, l'attività passa al successivo e continua la stessa conversazione.
- **Non si perde niente.** Chiudere un'attività committa prima le sue modifiche in sospeso sul suo branch. Il merge non tocca mai la tua copia di lavoro se rischia di farti perdere qualcosa.
- **Il tuo telefono, con crittografia end-to-end.** Segui le attività, rispondi agli agenti, avviane di nuove e apri la pagina del tuo server di sviluppo. Il server di Duolo inoltra solo messaggi che non può leggere.
- **Automazioni.** Esegui cose secondo un calendario. Puoi anche dire semplicemente a un agente «ogni giorno feriale alle 9, …».
- **14 lingue** nell'app, nella riga di comando, nell'interfaccia da terminale e nelle app per telefono.

Ogni funzione, scorciatoia e impostazione è nella [Guida](docs/guide.md) (in inglese).

## Duolo a confronto con Orca e T3 Code

[Orca](https://github.com/stablyai/orca) e [T3 Code](https://github.com/pingdotgg/t3code) sono buoni strumenti open source, e cambiare costa poco. Tutti e tre eseguono le vere CLI degli agenti con i tuoi abbonamenti, in worktree git, con un'app per telefono. Duolo può usare gli account con cui hai già effettuato l'accesso in Orca, e puoi tenerli installati entrambi mentre lo provi. Dove Duolo è avanti: ha una frazione delle loro dimensioni, usa un terzo della memoria e metà della CPU, e si occupa di più lavoro attorno agli agenti.

### Una frazione delle dimensioni

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Download, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Download, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Installato su un Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| App per iPhone | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| App per Android | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| App desktop basata su | Rust e la WebView di sistema | Electron | Electron |
| App per telefono basata su | Swift e Kotlin nativi | React Native | React Native |

Perché tanta differenza: un'app Electron porta con sé la propria copia di Chromium e Node.js e ci fa girare dentro la finestra. Il nucleo di Duolo è in Rust, e la sua finestra usa la WebView che il sistema ha già (WebKit su macOS e Linux, WebView2 su Windows). Sul telefono, un'app React Native si porta dietro un motore JavaScript, il runtime di React Native e i suoi moduli nativi, e su Android una copia delle parti native per ciascuno di quattro tipi di CPU; le app di Duolo sono semplice Swift e Kotlin.

### Meno memoria e CPU mentre lavora

Contro Orca sullo stesso Mac, con le stesse attività di Claude Code (T3 Code non l'abbiamo misurato):

| | Duolo | Orca |
|---|---|---|
| Memoria, 10–16 attività | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, attività inattive, in media | **1,3%** | 2,6% (2×) |
| CPU, tre agenti al lavoro | **3,5%** | 9,9% (2,8×) |
| GPU, attività inattive | **0%** | 0–1% |
| Dall'avvio alle attività sullo schermo | **1,0 s** | 1,6 s |

Duolo resta tranquillo finché nulla cambia: aggiorna la finestra quando un agente scrive o lo stato di un'attività cambia, non a ritmo fisso, e riconta le modifiche di un'attività solo quando qualcosa può averle cambiate.

### Le stesse basi, e di più

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Le basi** | | | |
| Le vere CLI degli agenti, con i tuoi abbonamenti | ✓ | ✓ | ✓ |
| Un worktree git per attività, attività in parallelo | ✓ | ✓ | ✓ |
| Molti agenti, e spazio per i tuoi | ✓ qualsiasi agente CLI e qualsiasi agente ACP (43 integrati) | ✓ qualsiasi agente CLI | ✓ qualsiasi agente ACP |
| Diff, merge e pull request | ✓ | ✓ | ✓ |
| App per telefono | ✓ nativa | ✓ | ✓ |
| **Dove Duolo fa di più** | | | |
| Un secondo modello revisiona la modifica, i rilievi tornano con un clic | ✓ a giri, fino alla chiusura | Revisioni tu il diff e commenti le righe | Revisioni tu il diff |
| Un bot che gestisce le attività di tutti i tuoi progetti | ✓ segue il lavoro, chiede prima che qualcosa esca dal tuo computer | Un agente orchestratore divide un lavoro tra esecutori | – |
| Input vocale che conosce gli identificatori dell'attività | ✓ automatico | Dettatura con un vocabolario che mantieni tu | – |
| Passare un'attività a un altro agente a metà, con la conversazione | ✓ nella stessa cartella, o biforcata per lavorare in parallelo | – | ✓ cambiare modello in un thread |
| Account successivo al limite di utilizzo, stessa conversazione | ✓ | Monitoraggio dell'utilizzo e cambio di account | – |
| Viste terminale e chat della stessa sessione | ✓ | ✓ | – |
| Automazioni pianificate | ✓ | ✓ | – |
| Interfaccia da terminale e riga di comando | ✓ | Riga di comando | – |
| **Dove fanno di più loro** | | | |
| Agenti su macchine remote | – | Host SSH, server remoto, VM cloud | Rete locale, Tailscale, T3 Connect |
| Bot in Slack, GitHub e Linear | – | ✓ | – |
| Client web | – | – | ✓ |

Le dimensioni di download si riferiscono a Duolo 0.2.30 (una sola build per Mac con Apple silicon e Intel), Orca 1.4.309 e T3 Code 0.1.16 (build per Mac con Apple silicon). Le dimensioni installate sono quelle di Duolo 0.2.32, Orca 1.4.301 e T3 Code 0.1.16 su un Mac con Apple silicon. Memoria, CPU, GPU e avvio sono stati misurati su un Mac con Apple silicon con [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 contro Orca 1.4.301, ciascuno avviato da zero con una cartella dati vuota e dieci attività di Claude Code che avevano risposto a un messaggio. Ogni numero copre 60 secondi dei processi dell'app e dei comandi git che esegue, esclusi gli agenti, con la finestra in primo piano, coperta o nascosta. La memoria di Duolo è di 160 MB senza attività aperte e di 320–370 MB con il terminale di un'attività sullo schermo (16 attività); quella di Orca è rimasta a 940–1.060 MB qualunque cosa mostrasse la finestra. La CPU a riposo è la media di dieci minuti per Duolo (0,3–0,5% quasi sempre, circa il 4% nel minuto in cui riconta le modifiche) e di cinque per Orca (1,3–2,2% quasi sempre, fino al 6,7%). «Al lavoro» sono tre agenti che eseguono ciascuno un comando che stampa una riga al secondo, con le finestre nascoste. L'avvio è la mediana di cinque avvii; un agente avviato in quel momento aspetta anche le variabili della tua shell di login, come farebbe in un terminale. Le dimensioni per telefono sono quella dell'App Store e quella dell'APK universale su GitHub (Google Play scarica solo la parte per il tuo telefono, più piccola per le app React Native). Le funzioni sono tratte dal README e dal sito di ciascun progetto a dicembre 2026; «–» significa che non l'abbiamo trovata lì. Si evolvono in fretta, quindi controlla i loro siti per le ultime novità.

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

**Telefono:** scarica Duolo dall'[App Store](https://apps.apple.com/it/app/duolo/id6839929556) o da [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (oppure l'`.apk` dell'ultima versione), poi inquadra il codice QR in Impostazioni → Telefono sul tuo computer.

Ti servono anche git e almeno una CLI di agente. Duolo può installare Claude Code e Codex per te e farti accedere con il tuo account Claude o ChatGPT. Le opzioni di installazione, tutti i pacchetti, un'installazione solo da riga di comando per i server e la compilazione dai sorgenti sono nella [Guida](docs/guide.md#install) (in inglese).

## Per iniziare

1. **Aggiungi un progetto** (`⌘O`): apri una cartella, clona da GitHub o scegli un repository che Duolo ha trovato sul tuo computer.
2. **Descrivi l'attività** (`⌘N`): scrivi o di' cosa vuoi e premi Invio. Duolo crea un branch e un worktree e avvia l'agente. Oppure dillo a Duolo Bot, che avvierà le attività per te.
3. **Revisiona** (`⌘⇧R`): un secondo agente revisiona la modifica e tu gli rimandi i rilievi. Poi apri Modifiche per fare il merge del branch o creare una pull request.

Dalla riga di comando:

```sh
cd ~/code/shop
duolo                                                       # aprire Duolo con questo repository
duolo new "Esportare gli ordini in CSV, filtro per data"    # creare un'attività senza aprire l'app
duolo new --issue 123                                       # creare un'attività dall'issue GitHub #123
duolo review 3 -r codex                                     # far revisionare l'attività 3 a Codex
duolo handoff 3 --to gemini --fork                          # Gemini ci prova in una nuova attività; l'attività 3 continua
duolo pr 3                                                  # fare push del branch dell'attività 3 e aprire una pull request
duolo tui                                                   # interfaccia da terminale, comoda via SSH
```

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

[MIT](LICENSE). Claude e Claude Code sono marchi di Anthropic, e Codex è un marchio di OpenAI. Duolo è un progetto indipendente e non è affiliato a nessuna delle due aziende, né a Orca o T3 Code.
