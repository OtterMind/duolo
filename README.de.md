<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Alle Coding-Agenten auf deinem Computer, gesteuert von einem Ort.</b><br>Jeder CLI-Agent und jeder ACP-Agent: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot und der Rest, nebeneinander, mit den Abos, die du schon bezahlst.<br>Einer schreibt, ein anderer prüft, und Duolo Bot hält jede Aufgabe in Bewegung.<br>Natives Rust, kein Electron: höchstens ein Siebtel der Größe, ein Drittel des Speichers und die Hälfte der CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Lizenz: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=de">Website</a> · <a href="#installation">Installation</a> · <a href="#warum-duolo">Warum Duolo</a> · <a href="#duolo-im-vergleich-mit-orca">Duolo im Vergleich mit Orca</a> · <a href="docs/guide.md">Handbuch (Englisch)</a> · <a href="#community">Community</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <b>Deutsch</b> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="Das ganze Duolo-Fenster: vier Aufgaben nebeneinander, Claude Code schreibt, Codex wartet auf deine Zustimmung, die Änderung von Gemini CLI wird geprüft, und ein Review von Claude Code hat zwei Probleme gefunden"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot auf dem iPhone: Du sagst, was zu tun ist, und er sagt dir, was auf dich wartet">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo auf dem iPhone: die Aufgaben aller Projekte, zwei davon warten auf dich">
</p>

Duolo ist eine Desktop-App, die Coding-Agenten parallel laufen lässt. Jede Aufgabe bekommt ihren eigenen Git-Branch und Worktree, darin läuft die echte CLI des Agenten. Ein zweites Modell prüft die Arbeit, und ein einziger Bot kann das alles für dich steuern. Alles läuft auf deinem eigenen Computer oder Server, mit deinen eigenen Konten. macOS, Windows und Linux, dazu Apps für [iPhone](https://apps.apple.com/de/app/duolo/id6839929556) und [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Designprinzipien

- **Einfach zu bedienen, nicht einfach gebaut.** Drei Bereiche: Aufgaben, der Agent, sein Review und seine Änderungen. Keine Touren, keine Pop-ups zum Wegklicken. Die Arbeit steckt hinter einem Knopf: Vertrauens- und Update-Abfragen vorab beantwortet, Status, den die Agenten selbst melden, Merges, die deine Arbeit nicht verlieren können, das nächste Konto, wenn eines aufgebraucht ist.
- **Ein kleiner Kern, der Rest Plugins.** Der Kern kennt Aufgaben, Agenten, Terminals und Git. Datenbanken, Community, GitHub-Issues, Benachrichtigungen, Token-Verbrauch und Themes sind Plugins auf derselben API wie die aller anderen, und wer eins abschaltet, entfernt es komplett. Ein Agent ist eine Deklaration, ein neuer braucht also keine Änderung am Kern.
- **Agenten als Team.** Einer schreibt, ein anderer prüft, ein dritter übernimmt auf halber Strecke, und Duolo Bot verteilt die Arbeit und bleibt dran.
- **Du behältst die Kontrolle.** Agenten laufen als ihre echten CLIs, wo du sie sehen und übernehmen kannst. Mergen, Pushen, Pull Requests, Schreibzugriffe auf Datenbanken und Aufräumen warten auf dich, und das ist im Code durchgesetzt.

## Warum Duolo

### Alle deine Agenten an einem Ort

- **Jeder CLI-Agent und jeder ACP-Agent, und zwar der echte.** 45 sind eingebaut: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp und mehr. Jeder andere Kommandozeilen-Agent wird unter Einstellungen → Agenten mit seinem Befehl hinzugefügt, oder mit [einer Datei](docs/agents.md). Jeder Agent, der das [Agent Client Protocol](https://agentclientprotocol.com) spricht, wird dort ebenfalls hinzugefügt, über seinen Befehl oder mit einem Klick aus der ACP Registry. Jeder läuft als er selbst, in seinem eigenen Terminal oder in einer Chat-Ansicht derselben Sitzung, mit dem Modell, das du für die Aufgabe wählst.
- **Alle Aufgaben nebeneinander.** Jede Aufgabe hat ihren eigenen Branch und Worktree, sodass sich Agenten nie in die Quere kommen und deinen Checkout nicht anfassen. Bis zu sechs gleichzeitig im Blick.
- **Aufgaben in der Größe der Arbeit.** Eine Aufgabe kann mehrere Repositories auf einmal ändern, jedes auf demselben Branch, und Mergen oder Pull Requests decken alle ab. Eine schnelle Aufgabe braucht weder Projekt noch Git: Sie bekommt einen eigenen leeren Ordner, den du später als Projekt behalten kannst.
- **Mach weiter, wo du aufgehört hast.** Importiere eine Sitzung, die du außerhalb von Duolo begonnen hast, von jedem installierten Agenten und aus jedem Ordner, und sie läuft an Ort und Stelle mit ihrem eigenen Verlauf weiter.
- **Eine Zeile sagt dir, wer auf dich wartet.** Agenten melden ihren Status selbst, Duolo muss ihn also nicht vom Bildschirm erraten. Die Zeile jeder Aufgabe zeigt läuft, wartet auf dich, fertig oder fehlgeschlagen, und `⌥↓` springt zur nächsten, die dich braucht. Agenten starten, ohne an Vertrauens- oder Update-Abfragen hängen zu bleiben.
- **Mehrere Agenten in einer Aufgabe.** Claude schreibt, Codex prüft, und Gemini übernimmt auf halber Strecke. Du kannst eine Aufgabe auch abzweigen, damit zwei Agenten es parallel versuchen. Wechsle zurück, und jeder Agent setzt seine eigene Unterhaltung fort.
- **Steuere es von überall.** Vom Schreibtisch, vom Handy, im Browser, per Sprache, über die `duolo`-Kommandozeile oder über eine Terminal-Oberfläche per SSH. Alle arbeiten mit denselben Aufgaben.

### Einer schreibt, ein anderer prüft

Du musst nicht jeden Diff selbst lesen. Jeder Agent kann die Arbeit eines anderen in einer Wegwerfkopie prüfen, die auch nicht committete Änderungen enthält. Befunde sind nummeriert, von P0 (bricht nach dem Merge) bis P2, und gehen mit einem Klick an den Autor zurück. Der Autor beantwortet jeden einzeln: behoben, oder nicht geändert und warum. Über die abgelehnten entscheidest du. Die nächste Runde prüft die Korrekturen und was sich seitdem geändert hat, ohne bereits Geklärtes wieder aufzurollen. Wenn du zufrieden bist, merge oder öffne einen Pull Request im selben Fenster.

### Ein Bot für alle deine Aufgaben

Oben in der Seitenleiste angeheftet ist Duolo Bot dein Startpunkt. Sag ihm, was du willst, über alle deine Projekte hinweg. Er teilt die Arbeit in Aufgaben auf, hält abhängige Schritte in einer Aufgabe zusammen, wählt die Agenten, startet sie und sagt dir in einer Zeile, wer was bekommen hat. Danach bleibt er dran: Er stellt sich Erinnerungen, schaut nach Aufgaben, wenn sie anhalten, und meldet sich nur, wenn eine Entscheidung nötig ist. Große Pläne warten auf deine Zustimmung. Mergen, Pushen, Pull Requests und das Installieren von Plugins tun das immer, und diese Regel wird im Code durchgesetzt, nicht dem Bot überlassen. Er läuft auf dem Agenten deiner Wahl, merkt sich, wie du gerne arbeitest, in einer `memory.md`, die du bearbeiten kannst, und auf dem Handy ist er der erste Bildschirm.

### Auf deinem eigenen Server, aus jedem Browser

Agenten müssen nicht auf deinem Laptop laufen. Füge einen Linux-Server hinzu, den du per SSH erreichst, und seine Projekte, Agenten und Terminals stehen in der Desktop-App neben deinen lokalen. Klapp den Laptop zu, und sie arbeiten weiter. Oder starte `duolo serve --web` auf dem Server, direkt oder mit [Docker Compose](docker/compose.yml), und öffne Duolo in jedem Browser, ohne vor Ort etwas zu installieren: Aufgaben anlegen, mit Agenten sprechen, prüfen, mergen und Pull Requests öffnen. Desktop-App und Browser zeigen dieselben Aufgaben. Es ist deine eigene Installation, nur für dich, und sie ist nur vom Server selbst erreichbar, bis du einen Zugang über SSH, Tailscale oder HTTPS öffnest.

### Leicht genug, um es laufen zu lassen

Duolo ist ein Rust-Kern in einer Tauri-Hülle, die die WebView des Systems nutzt, und seine Handy-Apps sind natives Swift und Kotlin. Damit ist es nur ein Bruchteil so groß wie Tools auf Basis von Electron und React Native: 33 MB Download auf dem Mac und 12 MB unter Windows, 10,5 MB auf dem iPhone und 4,5 MB unter Android. Mit zehn offenen Claude-Code-Aufgaben braucht es 160–370 MB Speicher, ein Drittel bis ein Sechstel dessen, was Orca für dieselben Aufgaben braucht, und etwa die Hälfte seiner CPU. Untätige Aufgaben kosten fast nichts. Ist das Fenster ausgeblendet, stoppen Animationen, Timer und Bildschirmaktualisierungen, und die Änderungen einer Aufgabe werden nur neu gezählt, wenn sich etwas geändert haben könnte – CPU und GPU gehören deinen Agenten. Hintergrundprüfungen, etwa das Finden von Aufgabenordnern, deren Build-Ausgaben Speicherplatz belegen, sind normaler Code und kosten keine Tokens.

### Und mehr

- **GitHub und GitLab, vom Issue bis zum Merge.** Starte eine Aufgabe aus einem Issue oder einem offenen Pull oder Merge Request. Verfolge Checks und Kommentare neben der Aufgabe, schick fehlgeschlagene Checks und Rückmeldungen an den Agenten und merge, wenn alles bereit ist. Selbst gehostetes GitLab funktioniert auch.
- **Mittendrin den Kurs ändern.** In der Chat-Ansicht kannst du weiterschreiben, während der Agent arbeitet; Claude Code und Codex lesen es sofort. Mit diesen beiden kannst du auch zu einer früheren Nachricht zurückgehen und die Dateien mit zurücksetzen.
- **Spracheingabe, die deinen Code kennt.** Drück `⌥Space` und sprich. Die Erkennung kennt die Dateinamen und Bezeichner der Aufgabe und setzt in Stücken gesprochene Namen zusammen („use state“ → `useState`). Funktioniert auch auf dem Handy.
- **Zeig dem Agenten genau, was du meinst.** Tippe `@` im Chat oder drück `⌘⇧U` im Terminal, um eine Datei, die Änderungen der Aufgabe, einen Branch, eine Tabelle oder die Zeilen anzuhängen, die du aus einer Abfrage ausgewählt hast. Der Agent bekommt, was du gewählt hast, als Daten, und nichts wird gesendet, bevor du es sendest.
- **Agenten, die deine Datenbank lesen können.** Füge einem Projekt eine Verbindung zu einer von 20 Datenbanken hinzu (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng und weitere), bei Bedarf über einen SSH-Jumphost, und entscheide pro Aufgabe: nur lesen, jeden Schreibvorgang bestätigen oder lesen und schreiben. Der Agent fragt, wenn er mehr braucht, und neben der Aufgabe siehst du jede Abfrage, die er ausgeführt hat, mit den Ergebnissen als Tabelle oder Diagramm. Passwörter liegen im Anmeldedatenspeicher des Systems.
- **Dateien und Notizen neben der Aufgabe.** Öffne, bearbeite und durchsuche Dateien mit Syntaxhervorhebung, sieh dir Markdown und HTML in der Vorschau an und schreib Notizen, die du einem Agenten geben kannst.
- **Plugins.** Installiere sie aus dem Katalog oder lass Duolo Bot eins für dich bauen. Ein Plugin, das Code ausführt, bleibt aus, bis du zustimmst, was es tun darf.
- **Kein Stillstand beim Nutzungslimit.** Melde dich mit mehreren Claude- oder ChatGPT-Konten an. Ist eines aufgebraucht, wechselt die Aufgabe zum nächsten und setzt dieselbe Unterhaltung fort.
- **Sieh, wohin die Tokens gehen.** Eine Seite zeigt die Tokens, die deine Agenten an einem Tag, in einer Woche oder in bis zu 90 Tagen verbraucht haben, pro Agent und Modell, auch Sitzungen außerhalb von Duolo.
- **Nichts geht verloren.** Beim Schließen einer Aufgabe werden ihre nicht committeten Änderungen zuerst auf ihren Branch committet. Ein Merge fasst deinen eigenen Checkout nie an, wenn dabei etwas verloren gehen könnte.
- **Dein Handy, Ende-zu-Ende-verschlüsselt.** Aufgaben verfolgen, Agenten antworten, neue starten, mergen oder einen Pull Request öffnen und die Seite deines Entwicklungsservers öffnen. Sieh das Terminal jedes Agenten so, wie es auf deinem Computer aussieht, und tippe direkt hinein. Der Duolo-Server leitet nur Nachrichten weiter, die er nicht lesen kann.
- **Automatisierungen.** Lass Dinge nach Zeitplan laufen. Du kannst einem Agenten auch einfach sagen: „Jeden Werktag um 9 …“.
- **14 Sprachen** in der App, der Kommandozeile, der Terminal-Oberfläche und den Handy-Apps.

Jede Funktion, jedes Tastenkürzel und jede Einstellung steht im [Handbuch](docs/guide.md) (Englisch).

## Duolo im Vergleich mit Orca

**Alles, wofür du Orca nutzt, mit einem Achtel des Downloads, einem Drittel des Speichers und der Hälfte der CPU – Review, Übergabe und ein Bot inklusive.**

Beide führen die echten CLIs der Agenten mit deinen eigenen Abos aus, einen Git-Worktree pro Aufgabe, mit Diff, Merge, Pull Requests, einer Handy-App, Automatisierungen sowie Terminal- und Chat-Ansicht. Duolo kann die Konten nutzen, mit denen du in Orca bereits angemeldet bist, du kannst also beide installiert lassen, während du es ausprobierst.

### Größe und Tempo

| | Duolo | Orca |
|---|---|---|
| Basiert auf | Rust und der System-WebView | Electron |
| Download, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Installiert auf einem Mac | **75 MB** | 650 MB |
| Handy-App, iPhone / Android | **10,5 MB / 4,5 MB**, natives Swift und Kotlin | 37,6 MB / 127 MB, React Native |
| Speicher, 10–16 Aufgaben | **160–370 MB** | 940–1.060 MB |
| CPU, Aufgaben untätig / drei Agenten arbeiten | **1,3 % / 3,5 %** | 2,6 % / 9,9 % |
| Vom Start bis zu deinen Aufgaben auf dem Bildschirm | **1,0 s** | 1,6 s |

Eine Electron-App bringt ihr eigenes Chromium und Node.js mit; Duolos Fenster nutzt die WebView, die das System schon hat. Außerdem tut es nichts, solange sich nichts ändert: Das Fenster wird aktualisiert, wenn ein Agent schreibt oder sich der Status einer Aufgabe ändert, und alles hält an, wenn das Fenster ausgeblendet ist.

### Was anders ist

| | Duolo | Orca |
|---|---|---|
| Ein zweites Modell prüft, Befunde gehen mit einem Klick zurück | ✓ in Runden, bis alles geklärt ist | Du prüfst den Diff |
| Eine Aufgabe mittendrin samt Unterhaltung an einen anderen Agenten übergeben | ✓ | – |
| Nächstes Konto beim Nutzungslimit, gleiche Unterhaltung | ✓ automatisch | Du wechselst das Konto |
| Ein Bot, der Aufgaben über all deine Projekte steuert | ✓ bleibt dran, fragt, bevor etwas deinen Computer verlässt | Ein Orchestrator-Agent verteilt einen Auftrag auf Worker |
| Agenten, die deine Datenbank abfragen, mit Rechten pro Aufgabe | ✓ | – |
| Tägliche Prüfung auf Aufgabenordner, die Speicherplatz verschwenden | ✓ ohne Tokens | – |
| Spracheingabe, die die Bezeichner der Aufgabe kennt | ✓ automatisch | Diktat mit einem Vokabular, das du pflegst |
| Terminal-Oberfläche per SSH | ✓ | – |
| Agenten auf entfernten Rechnern | ✓ SSH-Server | ✓ SSH-Hosts, entfernter Server, Cloud-VMs |
| Im Browser, vom eigenen Server | ✓ installiert oder mit Docker Compose | ✓ `orca serve` |
| Bots in Slack, GitHub und Linear | – | ✓ |

Gemessen auf einem Mac mit Apple Silicon mit [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 gegen Orca 1.4.301, jeweils mit zehn Claude-Code-Aufgaben, gezählt wurden die eigenen Prozesse der App und die von ihr ausgeführten Git-Befehle, nicht die Agenten. Die Download-Größen gelten für Duolo 0.2.30 und Orca 1.4.309; die Handy-Größen sind die App-Store-Größe und das universelle APK. Orcas Funktionen stammen aus seinem README und seiner Website im Dezember 2026; „–“ heißt, dass wir sie dort nicht gefunden haben.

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

**Handy:** Scanne den Download-QR-Code unter Einstellungen → Handy auf deinem Computer oder hol dir Duolo aus dem [App Store](https://apps.apple.com/de/app/duolo/id6839929556) oder von [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (oder die `.apk` aus dem neuesten Release). Koppele es dann mit dem QR-Code an derselben Stelle.

**Auf einem Linux-Server, zur Nutzung im Browser:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # läuft, bis du es beendest
duolo web link      # in einem anderen Terminal: gibt einen Link aus, der einen Browser anmeldet
```

Es lauscht auf `127.0.0.1:7420` des Servers. Zugriff von anderswo, systemd und Docker stehen im [Handbuch](docs/guide.md#duolo-in-a-browser) (Englisch).

Du brauchst außerdem Git und mindestens eine Agenten-CLI. Duolo kann Claude Code und Codex für dich installieren und dich mit deinem Claude- oder ChatGPT-Konto anmelden. Installationsoptionen, alle Pakete, eine reine Kommandozeilen-Installation für Server und das Bauen aus dem Quellcode stehen im [Handbuch](docs/guide.md#install) (Englisch).

## Schnellstart

1. **Projekt hinzufügen** (`⌘O`): Öffne einen Ordner, klone ein oder mehrere Repositories von GitHub oder GitLab oder wähle ein Repository, das Duolo auf deinem Computer gefunden hat. Für etwas Einmaliges ohne Projekt drück `⌘⌥N` für eine schnelle Aufgabe.
2. **Aufgabe beschreiben** (`⌘N`): Tippe oder sag, was du willst, und drück Enter. Duolo legt einen Branch und einen Worktree an und startet den Agenten. Oder sag es Duolo Bot, und er startet die Aufgaben für dich.
3. **Prüfen** (`⌘⇧R`): Ein zweiter Agent prüft die Änderung, und du schickst seine Befunde zurück. Öffne dann Änderungen, um den Branch zu mergen oder einen Pull Request zu erstellen.

Von der Kommandozeile:

```sh
cd ~/code/shop
duolo                                                             # Duolo mit diesem Repository öffnen
duolo new "Bestellungen als CSV exportieren, nach Datum filtern"  # Aufgabe anlegen, ohne die App zu öffnen
duolo new --issue 123                                             # Aufgabe aus GitHub- oder GitLab-Issue #123 anlegen
duolo new --repo api --repo web "userId umbenennen"               # eine Aufgabe über zwei Repositories
duolo new --no-project "Diese CSVs in JSON umwandeln"             # schnelle Aufgabe, ohne Projekt und Git
duolo review 3 -r codex                                           # Codex Aufgabe 3 prüfen lassen
duolo handoff 3 --to gemini --fork                                # Gemini versucht es in einer neuen Aufgabe; Aufgabe 3 läuft weiter
duolo pr 3                                                        # Branch von Aufgabe 3 pushen und Pull Request öffnen
duolo tui                                                         # Terminal-Oberfläche, praktisch per SSH
duolo serve --web                                                 # Duolo im Browser nutzen, vom eigenen Server
```

## Community

- **In der App.** Der Personen-Knopf oben in der Seitenleiste öffnet die Duolo-Community neben deinen Aufgaben. Melde Fehler, wünsch dir Funktionen und bekomm Antworten dort, ohne deine Arbeit zu verlassen.
- **WeChat-Gruppe** (auf Chinesisch). Wer neue Builds als Erster ausprobieren und mitentscheiden will, was als Nächstes kommt, scannt den Code mit WeChat. Ein Gruppencode gilt sieben Tage; ist dieser abgelaufen, findest du uns in der Community in der App.
- **GitHub.** [Issues](https://github.com/OtterMind/duolo/issues) werden ebenfalls gelesen.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="QR-Code der Duolo-WeChat-Gruppe"></p>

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

[MIT](LICENSE). Claude und Claude Code sind Marken von Anthropic, Codex ist eine Marke von OpenAI. Duolo ist ein unabhängiges Projekt und steht in keiner Verbindung zu diesen Unternehmen oder zu Orca.
