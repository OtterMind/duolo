<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Alle Coding-Agenten auf deinem Computer, gesteuert von einem Ort.</b><br>Jeder CLI-Agent und jeder ACP-Agent: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot und der Rest, nebeneinander, mit den Abos, die du schon bezahlst.<br>Einer schreibt, ein anderer prüft, und Duolo Bot hält jede Aufgabe in Bewegung.<br>Natives Rust, kein Electron: höchstens ein Siebtel der Größe, ein Drittel des Speichers und die Hälfte der CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lizenz: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=de">Website</a> · <a href="#installation">Installation</a> · <a href="#warum-duolo">Warum Duolo</a> · <a href="#duolo-im-vergleich-mit-orca-und-t3-code">Duolo im Vergleich mit Orca und T3 Code</a> · <a href="docs/guide.md">Handbuch (Englisch)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <b>Deutsch</b> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: Aufgaben mit ihrem Status in der Seitenleiste, Claude Code im Hauptbereich und ein Codex-Review seiner Änderungen"></p>

Duolo ist eine Desktop-App, die Coding-Agenten parallel laufen lässt. Jede Aufgabe bekommt ihren eigenen Git-Branch und Worktree, darin läuft die echte CLI des Agenten. Ein zweites Modell prüft die Arbeit, und ein einziger Bot kann das alles für dich steuern. Alles läuft auf deinem Computer mit deinen eigenen Konten. macOS, Windows und Linux, dazu Apps für [iPhone](https://apps.apple.com/de/app/duolo/id6839929556) und [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Warum Duolo

### Alle deine Agenten an einem Ort

- **Jeder CLI-Agent und jeder ACP-Agent, und zwar der echte.** 43 sind eingebaut: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp und mehr. Jeder andere Kommandozeilen-Agent wird unter Einstellungen → Agenten mit seinem Befehl hinzugefügt, oder mit [einer Datei](docs/agents.md). Jeder Agent, der das [Agent Client Protocol](https://agentclientprotocol.com) spricht, wird dort ebenfalls hinzugefügt, über seinen Befehl oder mit einem Klick aus der ACP Registry. Jeder läuft als er selbst, in seinem eigenen Terminal oder in einer Chat-Ansicht derselben Sitzung.
- **Alle Aufgaben nebeneinander.** Jede Aufgabe hat ihren eigenen Branch und Worktree, sodass sich Agenten nie in die Quere kommen und deinen Checkout nicht anfassen. Bis zu sechs gleichzeitig im Blick.
- **Eine Zeile sagt dir, wer auf dich wartet.** Agenten melden ihren Status selbst, Duolo muss ihn also nicht vom Bildschirm erraten. Die Zeile jeder Aufgabe zeigt läuft, wartet auf dich, fertig oder fehlgeschlagen, und `⌥↓` springt zur nächsten, die dich braucht. Agenten starten, ohne an Vertrauens- oder Update-Abfragen hängen zu bleiben.
- **Mehrere Agenten in einer Aufgabe.** Claude schreibt, Codex prüft, und Gemini übernimmt auf halber Strecke. Du kannst eine Aufgabe auch abzweigen, damit zwei Agenten es parallel versuchen. Wechsle zurück, und jeder Agent setzt seine eigene Unterhaltung fort.
- **Steuere es von überall.** Vom Schreibtisch, vom Handy, per Sprache, über die `duolo`-Kommandozeile oder über eine Terminal-Oberfläche per SSH. Alle arbeiten mit denselben Aufgaben.

### Einer schreibt, ein anderer prüft

Du musst nicht jeden Diff selbst lesen. Jeder Agent kann die Arbeit eines anderen in einer Wegwerfkopie prüfen, die auch nicht committete Änderungen enthält. Befunde sind nummeriert, von P0 (bricht nach dem Merge) bis P2, und gehen mit einem Klick an den Autor zurück. Der Autor beantwortet jeden einzeln: behoben, oder nicht geändert und warum. Über die abgelehnten entscheidest du. Die nächste Runde prüft die Korrekturen und was sich seitdem geändert hat, ohne bereits Geklärtes wieder aufzurollen. Wenn du zufrieden bist, merge oder öffne einen Pull Request im selben Fenster.

### Ein Bot für alle deine Aufgaben

Oben in der Seitenleiste angeheftet ist Duolo Bot dein Startpunkt. Sag ihm, was du willst, über alle deine Projekte hinweg. Er teilt die Arbeit in Aufgaben auf, hält abhängige Schritte in einer Aufgabe zusammen, wählt die Agenten, startet sie und sagt dir in einer Zeile, wer was bekommen hat. Danach bleibt er dran: Er stellt sich Erinnerungen, schaut nach Aufgaben, wenn sie anhalten, und meldet sich nur, wenn eine Entscheidung nötig ist. Große Pläne warten auf deine Zustimmung. Mergen, Pushen, Pull Requests und das Installieren von Plugins tun das immer, und diese Regel wird im Code durchgesetzt, nicht dem Bot überlassen. Er merkt sich, wie du gerne arbeitest, in einer `memory.md`, die du bearbeiten kannst, und auf dem Handy ist er der erste Bildschirm.

### Leicht genug, um es laufen zu lassen

Duolo ist ein Rust-Kern in einer Tauri-Hülle, die die WebView des Systems nutzt, und seine Handy-Apps sind natives Swift und Kotlin. Damit ist es nur ein Bruchteil so groß wie Tools auf Basis von Electron und React Native: 33 MB Download auf dem Mac und 12 MB unter Windows, 10,5 MB auf dem iPhone und 4,5 MB unter Android. Mit zehn offenen Claude-Code-Aufgaben braucht es 160–370 MB Speicher, ein Drittel bis ein Sechstel dessen, was Orca für dieselben Aufgaben braucht, und etwa die Hälfte seiner CPU. Untätige Aufgaben kosten fast nichts. Ist das Fenster ausgeblendet, stoppen Animationen, Timer und Bildschirmaktualisierungen, und die Änderungen einer Aufgabe werden nur neu gezählt, wenn sich etwas geändert haben könnte – CPU und GPU gehören deinen Agenten. Hintergrundprüfungen, etwa das Finden von Aufgabenordnern, deren Build-Ausgaben Speicherplatz belegen, sind normaler Code und kosten keine Tokens.

### Und mehr

- **Spracheingabe, die deinen Code kennt.** Drück `⌥Space` und sprich. Die Erkennung kennt die Dateinamen und Bezeichner der Aufgabe und setzt in Stücken gesprochene Namen zusammen („use state“ → `useState`). Funktioniert auch auf dem Handy.
- **Kein Stillstand beim Nutzungslimit.** Melde dich mit mehreren Claude- oder ChatGPT-Konten an. Ist eines aufgebraucht, wechselt die Aufgabe zum nächsten und setzt dieselbe Unterhaltung fort.
- **Nichts geht verloren.** Beim Schließen einer Aufgabe werden ihre nicht committeten Änderungen zuerst auf ihren Branch committet. Ein Merge fasst deinen eigenen Checkout nie an, wenn dabei etwas verloren gehen könnte.
- **Dein Handy, Ende-zu-Ende-verschlüsselt.** Aufgaben verfolgen, Agenten antworten, neue starten und die Seite deines Entwicklungsservers öffnen. Der Duolo-Server leitet nur Nachrichten weiter, die er nicht lesen kann.
- **Automatisierungen.** Lass Dinge nach Zeitplan laufen. Du kannst einem Agenten auch einfach sagen: „Jeden Werktag um 9 …“.
- **14 Sprachen** in der App, der Kommandozeile, der Terminal-Oberfläche und den Handy-Apps.

Jede Funktion, jedes Tastenkürzel und jede Einstellung steht im [Handbuch](docs/guide.md) (Englisch).

## Duolo im Vergleich mit Orca und T3 Code

[Orca](https://github.com/stablyai/orca) und [T3 Code](https://github.com/pingdotgg/t3code) sind gute Open-Source-Tools, und ein Wechsel kostet wenig. Alle drei führen die echten CLIs der Agenten mit deinen eigenen Abos in Git-Worktrees aus, mit einer Handy-App. Duolo kann die Konten nutzen, mit denen du in Orca bereits angemeldet bist, und du kannst beide installiert lassen, während du es ausprobierst. Wo Duolo vorne liegt: Es ist nur ein Bruchteil so groß, braucht ein Drittel des Speichers und die Hälfte der CPU und nimmt dir mehr von der Arbeit rund um die Agenten ab.

### Ein Bruchteil der Größe

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Download, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Download, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Installiert auf einem Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| iPhone-App | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| Android-App | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| Desktop-App basiert auf | Rust und der System-WebView | Electron | Electron |
| Handy-App basiert auf | Natives Swift und Kotlin | React Native | React Native |

Woher der Unterschied kommt: Eine Electron-App bringt ihre eigene Kopie von Chromium und Node.js mit und führt ihr Fenster darin aus. Duolos Kern ist Rust, und sein Fenster nutzt die WebView, die das System schon hat (WebKit auf macOS und Linux, WebView2 unter Windows). Auf dem Handy bringt eine React-Native-App eine JavaScript-Engine, die React-Native-Laufzeit und ihre nativen Module mit, und unter Android eine Kopie der nativen Teile für jeden von vier CPU-Typen; Duolos Apps sind schlichtes Swift und Kotlin.

### Weniger Speicher und CPU im Betrieb

Im Vergleich mit Orca auf demselben Mac, mit denselben Claude-Code-Aufgaben (T3 Code haben wir nicht gemessen):

| | Duolo | Orca |
|---|---|---|
| Speicher, 10–16 Aufgaben | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, Aufgaben untätig, im Schnitt | **1,3 %** | 2,6 % (2×) |
| CPU, drei Agenten arbeiten | **3,5 %** | 9,9 % (2,8×) |
| GPU, Aufgaben untätig | **0 %** | 0–1 % |
| Vom Start bis zu deinen Aufgaben auf dem Bildschirm | **1,0 s** | 1,6 s |

Duolo bleibt ruhig, solange sich nichts ändert: Es aktualisiert das Fenster, wenn ein Agent schreibt oder sich der Status einer Aufgabe ändert, nicht in festem Takt, und zählt die Änderungen einer Aufgabe nur neu, wenn sich etwas geändert haben könnte.

### Dieselben Grundlagen, und mehr obendrauf

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Die Grundlagen** | | | |
| Die echten CLIs der Agenten, mit deinen eigenen Abos | ✓ | ✓ | ✓ |
| Ein Git-Worktree pro Aufgabe, Aufgaben parallel | ✓ | ✓ | ✓ |
| Viele Agenten, und Platz für deine eigenen | ✓ jeder CLI-Agent und jeder ACP-Agent (43 eingebaut) | ✓ jeder CLI-Agent | ✓ jeder ACP-Agent |
| Diff, Merge und Pull Requests | ✓ | ✓ | ✓ |
| Handy-App | ✓ nativ | ✓ | ✓ |
| **Wo Duolo mehr tut** | | | |
| Ein zweites Modell prüft die Änderung, Befunde gehen mit einem Klick zurück | ✓ in Runden, bis alles geklärt ist | Du prüfst den Diff und kommentierst Zeilen | Du prüfst den Diff |
| Ein Bot, der Aufgaben über all deine Projekte steuert | ✓ bleibt dran, fragt, bevor etwas deinen Computer verlässt | Ein Orchestrator-Agent verteilt einen Auftrag auf Worker | – |
| Spracheingabe, die die Bezeichner der Aufgabe kennt | ✓ automatisch | Diktat mit einem Vokabular, das du pflegst | – |
| Eine Aufgabe mittendrin samt Unterhaltung an einen anderen Agenten übergeben | ✓ im selben Ordner, oder abgezweigt nebeneinander | – | ✓ Modell im Thread wechseln |
| Nächstes Konto beim Nutzungslimit, gleiche Unterhaltung | ✓ | Nutzungsanzeige und Kontowechsel | – |
| Terminal- und Chat-Ansicht derselben Sitzung | ✓ | ✓ | – |
| Geplante Automatisierungen | ✓ | ✓ | – |
| Terminal-Oberfläche und Kommandozeile | ✓ | Kommandozeile | – |
| **Wo sie mehr tun** | | | |
| Agenten auf entfernten Rechnern | – | SSH-Hosts, entfernter Server, Cloud-VMs | Lokales Netzwerk, Tailscale, T3 Connect |
| Bots in Slack, GitHub und Linear | – | ✓ | – |
| Web-Client | – | – | ✓ |

Die Download-Größen gelten für Duolo 0.2.30 (ein Mac-Build für Apple Silicon und Intel), Orca 1.4.309 und T3 Code 0.1.16 (Mac-Builds für Apple Silicon). Die installierten Größen sind Duolo 0.2.32, Orca 1.4.301 und T3 Code 0.1.16 auf einem Mac mit Apple Silicon. Speicher, CPU, GPU und Startzeit wurden auf einem Mac mit Apple Silicon mit [scripts/measure-resources.py](scripts/measure-resources.py) gemessen, Duolo 0.2.34 gegen Orca 1.4.301, jeweils frisch gestartet mit leerem Datenordner und zehn Claude-Code-Aufgaben, die je eine Nachricht beantwortet hatten. Jede Zahl umfasst 60 Sekunden der eigenen Prozesse der App und der von ihr ausgeführten Git-Befehle, ohne die Agenten, mit dem Fenster im Vordergrund, verdeckt oder ausgeblendet. Duolos Speicher liegt bei 160 MB ohne offene Aufgabe und bei 320–370 MB mit dem Terminal einer Aufgabe auf dem Bildschirm (16 Aufgaben); Orca blieb bei 940–1.060 MB, egal was sein Fenster zeigte. Die Leerlauf-CPU ist ein Mittel über zehn Minuten bei Duolo (meist 0,3–0,5 %, etwa 4 % in der Minute, in der es Änderungen neu zählt) und fünf bei Orca (meist 1,3–2,2 %, bis zu 6,7 %). „Arbeiten“ heißt: drei Agenten führen je einen Befehl aus, der jede Sekunde eine Zeile ausgibt, bei ausgeblendeten Fenstern. Die Startzeit ist der Median aus fünf Starts; ein dabei gestarteter Agent wartet außerdem auf die Variablen deiner Login-Shell, wie in einem Terminal. Die Handy-Größen sind die App-Store-Größe und das universelle APK auf GitHub (Google Play lädt nur den Teil für dein Handy, der bei den React-Native-Apps kleiner ist). Die Funktionen stammen aus README und Website des jeweiligen Projekts im Dezember 2026; „–“ heißt, dass wir sie dort nicht gefunden haben. Die Projekte entwickeln sich schnell, schau für den neuesten Stand auf ihre Websites.

## Installation

**macOS und Linux**, in einem Terminal:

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

Das Skript wählt den passenden Build für dein System, prüft ihn, installiert die App und legt den Befehl `duolo` in deinen PATH. Du kannst auch ein Paket (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) aus dem [neuesten Release](https://github.com/OtterMind/duolo/releases/latest) herunterladen. Duolo aktualisiert sich selbst.

**Handy:** Hol dir Duolo aus dem [App Store](https://apps.apple.com/de/app/duolo/id6839929556) oder von [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (oder die `.apk` aus dem neuesten Release) und scanne dann den QR-Code unter Einstellungen → Handy auf deinem Computer.

Du brauchst außerdem Git und mindestens eine Agenten-CLI. Duolo kann Claude Code und Codex für dich installieren und dich mit deinem Claude- oder ChatGPT-Konto anmelden. Installationsoptionen, alle Pakete, eine reine Kommandozeilen-Installation für Server und das Bauen aus dem Quellcode stehen im [Handbuch](docs/guide.md#install) (Englisch).

## Schnellstart

1. **Projekt hinzufügen** (`⌘O`): Öffne einen Ordner, klone von GitHub oder wähle ein Repository, das Duolo auf deinem Computer gefunden hat.
2. **Aufgabe beschreiben** (`⌘N`): Tippe oder sag, was du willst, und drück Enter. Duolo legt einen Branch und einen Worktree an und startet den Agenten. Oder sag es Duolo Bot, und er startet die Aufgaben für dich.
3. **Prüfen** (`⌘⇧R`): Ein zweiter Agent prüft die Änderung, und du schickst seine Befunde zurück. Öffne dann Änderungen, um den Branch zu mergen oder einen Pull Request zu erstellen.

Von der Kommandozeile:

```sh
cd ~/code/shop
duolo                                                          # Duolo mit diesem Repository öffnen
duolo new "Bestellungen als CSV exportieren, nach Datum filtern"   # Aufgabe anlegen, ohne die App zu öffnen
duolo new --issue 123                                          # Aufgabe aus GitHub-Issue #123 anlegen
duolo review 3 -r codex                                        # Codex Aufgabe 3 prüfen lassen
duolo handoff 3 --to gemini --fork                             # Gemini versucht es in einer neuen Aufgabe; Aufgabe 3 läuft weiter
duolo pr 3                                                     # Branch von Aufgabe 3 pushen und Pull Request öffnen
duolo tui                                                      # Terminal-Oberfläche, praktisch per SSH
```

## Mitwirken

Issues und Pull Requests sind willkommen. Wie der Code aufgebaut ist, steht in [docs/architecture.md](docs/architecture.md) (Chinesisch). Führe vor dem Einreichen aus:

```sh
(cd app && pnpm build)          # Typprüfung und Sprachdateien
(cd app && pnpm test)           # Layout-Tests laufen in WebKit: einmalig pnpm exec playwright install webkit
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # wenn du den Server geändert hast; vorher docker compose up -d ausführen
```

Die Konventionen stehen in [AGENTS.md](AGENTS.md): Jeder für Nutzer sichtbare Text muss in allen 14 Sprachen vorliegen, und die Desktop-App muss auf allen drei Systemen funktionieren.

## Lizenz

[MIT](LICENSE). Claude und Claude Code sind Marken von Anthropic, Codex ist eine Marke von OpenAI. Duolo ist ein unabhängiges Projekt und steht in keiner Verbindung zu diesen Unternehmen oder zu Orca oder T3 Code.
