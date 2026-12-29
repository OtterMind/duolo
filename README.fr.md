<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Tous les agents de code de votre ordinateur, pilotés depuis un seul endroit.</b><br>Tout agent CLI et tout agent ACP : Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot et les autres, côte à côte, avec les abonnements que vous payez déjà.<br>L’un écrit, un autre relit, et Duolo Bot fait avancer chaque tâche.<br>Du Rust natif, pas Electron : au moins sept fois plus léger, un tiers de la mémoire et la moitié du CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Version" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licence : MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=fr">Site web</a> · <a href="#installation">Installation</a> · <a href="#pourquoi-duolo">Pourquoi Duolo</a> · <a href="#duolo-face-à-orca">Duolo face à Orca</a> · <a href="docs/guide.md">Guide (en anglais)</a> · <a href="#communauté">Communauté</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <b>Français</b> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="La fenêtre complète de Duolo : quatre tâches côte à côte, Claude Code qui écrit, Codex qui attend votre accord, la modification de Gemini CLI en cours de revue et une revue de Claude Code qui a trouvé deux problèmes"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot sur iPhone : vous dites quoi faire, il vous dit ce qui vous attend">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo sur iPhone : les tâches de tous les projets, dont deux qui vous attendent">
</p>

Duolo est une application de bureau pour faire tourner des agents de code en parallèle. Chaque tâche a sa propre branche git et son propre worktree, avec le vrai CLI de l’agent à l’intérieur. Un second modèle relit le travail, et un seul bot peut tout orchestrer pour vous. Tout tourne sur votre propre ordinateur ou serveur, avec vos propres comptes. macOS, Windows et Linux, plus des applications pour [iPhone](https://apps.apple.com/fr/app/duolo/id6839929556) et [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Principes de conception

- **Simple à utiliser, pas simple à l’intérieur.** Trois panneaux : les tâches, l’agent, sa revue et ses modifications. Pas de visite guidée, pas de fenêtres à fermer. Le travail se cache derrière un bouton : demandes de confiance et de mise à jour traitées d’avance, état signalé par les agents eux-mêmes, fusions qui ne peuvent pas perdre votre travail, compte suivant quand l’un est épuisé.
- **Un petit cœur, le reste en plugins.** Le cœur connaît les tâches, les agents, les terminaux et git. Bases de données, communauté, issues GitHub, notifications, consommation de tokens et thèmes sont des plugins sur la même API que ceux de n’importe qui, et en désactiver un le retire entièrement. Un agent est une déclaration : en ajouter un ne demande aucune modification du cœur.
- **Les agents forment une équipe.** L’un écrit, un autre relit, un troisième prend le relais à mi-chemin, et Duolo Bot distribue le travail et fait le suivi.
- **Vous gardez la main.** Les agents tournent avec leurs vrais CLI, où vous pouvez les voir et reprendre la main. Fusions, push, pull requests, écritures en base et nettoyages vous attendent, et c’est imposé par le code.

## Pourquoi Duolo

### Tous vos agents, au même endroit

- **Tout agent CLI et tout agent ACP, le vrai.** 45 sont intégrés : Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp et d’autres. Tout autre agent en ligne de commande s’ajoute dans Réglages → Agents avec sa commande, ou avec [un seul fichier](docs/agents.md). Tout agent qui parle l’[Agent Client Protocol](https://agentclientprotocol.com) s’ajoute au même endroit, par sa commande ou en un clic depuis l’ACP Registry. Chacun tourne tel qu’il est, dans son propre terminal ou dans une vue de discussion de la même session, avec le modèle que vous choisissez pour la tâche.
- **Toutes les tâches côte à côte.** Chaque tâche a sa branche et son worktree : les agents ne se marchent jamais dessus et ne touchent pas à votre copie de travail. Affichez-en jusqu’à six à la fois.
- **Des tâches à la taille du travail.** Une tâche peut modifier plusieurs dépôts à la fois, chacun sur la même branche, et la fusion ou l’ouverture des pull requests les couvre tous. Une tâche rapide ne demande ni projet ni git : elle a son propre dossier vide, que vous pourrez garder comme projet plus tard.
- **Reprenez là où vous en étiez.** Importez une session commencée hors de Duolo, depuis n’importe quel agent installé et n’importe quel dossier : elle reprend sur place, avec son propre historique.
- **Une ligne vous dit qui vous attend.** Les agents signalent eux-mêmes leur état, Duolo n’a donc pas à le deviner à l’écran. La ligne de chaque tâche indique en cours, vous attend, terminée ou en échec, et `⌥↓` saute à la prochaine qui a besoin de vous. Les agents démarrent sans s’arrêter sur les demandes de confiance ou de mise à jour.
- **Plusieurs agents dans une même tâche.** Claude écrit, Codex relit, et Gemini prend le relais à mi-chemin. Vous pouvez aussi dupliquer une tâche pour que deux agents s’y essaient en parallèle. Revenez en arrière et chaque agent reprend sa propre conversation.
- **Pilotez-le de partout.** Depuis votre bureau, votre téléphone, un navigateur, à la voix, depuis la ligne de commande `duolo` ou depuis une interface terminal via SSH. Tous travaillent sur les mêmes tâches.

### L’un écrit, un autre relit

Inutile de lire chaque diff vous-même. N’importe quel agent peut relire le travail d’un autre dans une copie jetable qui inclut les modifications non commitées. Les remarques sont numérotées, de P0 (casse une fois fusionné) à P2, et repartent vers l’auteur en un clic. L’auteur répond à chacune : corrigé, ou pas modifié et pourquoi. Vous tranchez celles qu’il a refusées. La manche suivante vérifie les corrections et ce qui a changé depuis, sans rouvrir ce qui est réglé. Quand vous êtes satisfait, fusionnez ou ouvrez une pull request depuis la même fenêtre.

### Un seul bot pour toutes vos tâches

Épinglé en haut de la barre latérale, Duolo Bot est votre point de départ. Dites-lui ce que vous voulez, sur tous vos projets. Il découpe le travail en tâches, en gardant les étapes dépendantes dans une même tâche, choisit les agents, les lance et vous dit en une ligne qui a reçu quoi. Ensuite il fait le suivi : il se programme des rappels, vérifie les tâches quand elles s’arrêtent et ne revient vers vous que lorsqu’une décision est nécessaire. Les grands plans attendent votre accord. Fusionner, pousser, ouvrir une pull request et installer des plugins l’attendent toujours, et cette règle est imposée par le code, pas laissée au bot. Il tourne sur l’agent de votre choix, retient votre façon de travailler dans un `memory.md` que vous pouvez modifier, et sur votre téléphone, c’est le premier écran que vous voyez.

### Sur votre propre serveur, depuis n’importe quel navigateur

Les agents n’ont pas besoin de tourner sur votre portable. Ajoutez un serveur Linux accessible en SSH : ses projets, ses agents et ses terminaux apparaissent dans l’application de bureau à côté des vôtres. Fermez le portable, ils continuent. Ou lancez `duolo serve --web` sur le serveur, directement ou avec [Docker Compose](docker/compose.yml), et ouvrez Duolo dans n’importe quel navigateur, sans rien installer là où vous êtes : créez des tâches, parlez aux agents, relisez, fusionnez et ouvrez des pull requests. L’application de bureau et le navigateur montrent les mêmes tâches. C’est votre propre copie, pour vous seul, et elle n’est joignable que depuis le serveur lui-même tant que vous n’avez pas ouvert un accès par SSH, Tailscale ou HTTPS.

### Assez léger pour rester ouvert

Duolo est un cœur en Rust dans une coque Tauri qui utilise la WebView du système, et ses applications mobiles sont en Swift et Kotlin natifs. Il ne pèse donc qu’une fraction des outils bâtis sur Electron et React Native : 33 Mo à télécharger sur Mac et 12 Mo sur Windows, 10,5 Mo sur iPhone et 4,5 Mo sur Android. Avec dix tâches Claude Code ouvertes, il utilise 160 à 370 Mo de mémoire, d’un tiers à un sixième de ce qu’utilise Orca pour les mêmes tâches, et environ la moitié de son CPU. Les tâches inactives ne coûtent presque rien. Quand la fenêtre est masquée, ses animations, minuteurs et rafraîchissements d’écran s’arrêtent, et les modifications d’une tâche ne sont recomptées que si quelque chose a pu les changer : le CPU et le GPU vont à vos agents. Les vérifications en arrière-plan, comme repérer les dossiers de tâches dont les artefacts de build occupent le disque, sont du code ordinaire et ne consomment aucun token.

### Et encore

- **GitHub et GitLab, de l’issue à la fusion.** Démarrez une tâche depuis une issue ou une pull request ou merge request ouverte. Suivez ses vérifications et ses commentaires à côté de la tâche, envoyez les échecs et les remarques à l’agent, et fusionnez quand tout est prêt. GitLab auto-hébergé est aussi pris en charge.
- **Changez de cap en cours de route.** Dans la vue chat, vous pouvez continuer à écrire pendant que l’agent travaille ; Claude Code et Codex le lisent aussitôt. Avec ces deux-là, vous pouvez aussi revenir à un message précédent et ramener les fichiers au même point.
- **Une saisie vocale qui connaît votre code.** Appuyez sur `⌥Space` et parlez. La reconnaissance connaît les noms de fichiers et les identifiants de la tâche, et recolle les noms prononcés en morceaux (« use state » → `useState`). Ça marche aussi sur votre téléphone.
- **Montrez à l’agent exactement ce que vous voulez dire.** Tapez `@` dans la discussion, ou appuyez sur `⌘⇧U` dans le terminal, pour joindre un fichier, les modifications de la tâche, une branche, une table ou les lignes choisies dans le résultat d’une requête. L’agent reçoit ce que vous avez choisi, en tant que données, et rien ne part tant que vous ne l’envoyez pas.
- **Des agents qui lisent votre base de données.** Ajoutez à un projet une connexion à l’une des 20 bases de données prises en charge (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng et d’autres), via un hôte de rebond SSH si besoin, puis décidez tâche par tâche : lecture seule, confirmation de chaque écriture, ou lecture et écriture. L’agent demande quand il lui en faut plus, et à côté de la tâche vous voyez chaque requête exécutée, avec les résultats en tableau ou en graphique. Les mots de passe sont conservés dans le gestionnaire d’identifiants du système.
- **Fichiers et notes à côté de la tâche.** Ouvrez, modifiez et parcourez les fichiers avec coloration syntaxique, prévisualisez Markdown et HTML, et gardez des notes à confier à un agent.
- **Plugins.** Installez-les depuis le catalogue, ou demandez à Duolo Bot d’en créer un pour vous. Un plugin qui exécute du code reste désactivé tant que vous n’avez pas accepté ce qu’il peut faire.
- **Pas d’arrêt à la limite d’utilisation.** Connectez plusieurs comptes Claude ou ChatGPT. Quand l’un est épuisé, la tâche passe au suivant et continue la même conversation.
- **Voyez où partent les tokens.** Une page montre les tokens utilisés par vos agents sur un jour, une semaine ou jusqu’à 90 jours, par agent et par modèle, sessions lancées hors de Duolo comprises.
- **Rien ne se perd.** Fermer une tâche commite d’abord ses modifications non commitées sur sa branche. Une fusion ne touche jamais à votre copie de travail si cela risque de perdre quoi que ce soit.
- **Votre téléphone, chiffré de bout en bout.** Suivez les tâches, répondez aux agents, lancez-en de nouvelles, fusionnez ou ouvrez une pull request, et ouvrez la page de votre serveur de développement. Voyez le terminal de n’importe quel agent tel qu’il est sur votre ordinateur et tapez-y directement. Le serveur Duolo ne fait que relayer des messages qu’il ne peut pas lire.
- **Automatisations.** Lancez des choses selon un calendrier. Vous pouvez aussi simplement dire à un agent « chaque jour de semaine à 9 h, … ».
- **14 langues** dans l’application, la ligne de commande, l’interface terminal et les applications mobiles.

Chaque fonctionnalité, raccourci et réglage se trouve dans le [Guide](docs/guide.md) (en anglais).

## Duolo face à Orca

**Tout ce pour quoi vous utilisez Orca, avec un téléchargement huit fois plus léger, un tiers de la mémoire et la moitié du CPU, et la revue, le passage de relais et un bot intégrés.**

Les deux exécutent les vrais CLI des agents avec vos propres abonnements, un worktree git par tâche, avec diff, fusion, pull requests, application mobile, automatisations, et vues terminal et discussion. Duolo peut utiliser les comptes auxquels vous êtes déjà connecté dans Orca : vous pouvez donc garder les deux installés pendant l’essai.

### Taille et rapidité

| | Duolo | Orca |
|---|---|---|
| Bâti sur | Rust et la WebView du système | Electron |
| Téléchargement, macOS / Windows | **33 Mo / 12 Mo** | 262 Mo / 208 Mo |
| Installé sur un Mac | **75 Mo** | 650 Mo |
| Application mobile, iPhone / Android | **10,5 Mo / 4,5 Mo**, Swift et Kotlin natifs | 37,6 Mo / 127 Mo, React Native |
| Mémoire, 10 à 16 tâches | **160–370 Mo** | 940–1 060 Mo |
| CPU, tâches inactives / trois agents au travail | **1,3 % / 3,5 %** | 2,6 % / 9,9 % |
| Du lancement à vos tâches à l’écran | **1,0 s** | 1,6 s |

Une application Electron embarque son propre Chromium et son propre Node.js ; la fenêtre de Duolo utilise la WebView que le système possède déjà. Il ne fait rien non plus tant que rien ne change : la fenêtre se met à jour quand un agent écrit ou que l’état d’une tâche bouge, et tout s’arrête quand la fenêtre est masquée.

### Ce qui change

| | Duolo | Orca |
|---|---|---|
| Un second modèle relit, les remarques repartent en un clic | ✓ par manches, jusqu’à accord | Vous relisez le diff |
| Passer une tâche à un autre agent en cours de route, avec la conversation | ✓ | – |
| Compte suivant à la limite d’utilisation, même conversation | ✓ automatique | Vous changez de compte |
| Un seul bot qui mène les tâches de tous vos projets | ✓ fait le suivi, demande avant que quoi que ce soit ne quitte votre ordinateur | Un agent orchestrateur répartit un travail entre des exécutants |
| Des agents qui interrogent votre base, avec des droits par tâche | ✓ | – |
| Vérification quotidienne des dossiers de tâches qui gaspillent le disque | ✓ sans dépenser de tokens | – |
| Saisie vocale qui connaît les identifiants de la tâche | ✓ automatique | Dictée avec un vocabulaire que vous entretenez |
| Interface terminal via SSH | ✓ | – |
| Agents sur des machines distantes | ✓ serveurs SSH | ✓ hôtes SSH, serveur distant, VM cloud |
| Dans un navigateur, depuis votre propre serveur | ✓ installé ou avec Docker Compose | ✓ `orca serve` |
| Bots dans Slack, GitHub et Linear | – | ✓ |

Mesuré sur un Mac Apple silicon avec [scripts/measure-resources.py](scripts/measure-resources.py) : Duolo 0.2.34 contre Orca 1.4.301, chacun avec dix tâches Claude Code, en comptant les processus propres à l’application et les commandes git qu’elle lance, sans les agents. Les tailles de téléchargement sont celles de Duolo 0.2.30 et d’Orca 1.4.309 ; les tailles mobiles sont celle de l’App Store et celle de l’APK universel. Les fonctionnalités d’Orca proviennent de son README et de son site en décembre 2026 ; « – » signifie que nous ne l’y avons pas trouvée.

## Installation

**macOS et Linux**, dans un terminal :

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS) :

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, dans PowerShell :

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

Le script choisit la version adaptée à votre système, la vérifie, installe l’application et ajoute la commande `duolo` à votre PATH. Vous pouvez aussi télécharger un paquet (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) depuis la [dernière version](https://github.com/OtterMind/duolo/releases/latest). Duolo se met à jour tout seul.

**Téléphone :** scannez le QR code de téléchargement dans Réglages → Téléphone sur votre ordinateur, ou installez Duolo depuis l’[App Store](https://apps.apple.com/fr/app/duolo/id6839929556) ou [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (ou le `.apk` de la dernière version). Associez-le ensuite avec le QR code au même endroit.

**Sur un serveur Linux, pour l’utiliser depuis un navigateur :**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # tourne jusqu’à ce que vous l’arrêtiez
duolo web link      # dans un autre terminal : affiche un lien qui connecte un navigateur
```

Il écoute sur `127.0.0.1:7420` du serveur. L’accès depuis ailleurs, systemd et Docker sont expliqués dans le [Guide](docs/guide.md#duolo-in-a-browser) (en anglais).

Il vous faut aussi git et au moins un CLI d’agent. Duolo peut installer Claude Code et Codex pour vous et vous connecter avec votre compte Claude ou ChatGPT. Les options d’installation, tous les paquets, l’installation en ligne de commande seule pour les serveurs et la compilation depuis les sources sont dans le [Guide](docs/guide.md#install) (en anglais).

## Démarrage rapide

1. **Ajoutez un projet** (`⌘O`) : ouvrez un dossier, clonez un ou plusieurs dépôts depuis GitHub ou GitLab ou choisissez un dépôt que Duolo a trouvé sur votre ordinateur. Pour une tâche ponctuelle sans projet, appuyez sur `⌘⌥N` pour une tâche rapide.
2. **Décrivez la tâche** (`⌘N`) : tapez ou dites ce que vous voulez et appuyez sur Entrée. Duolo crée une branche et un worktree et lance l’agent. Ou dites-le à Duolo Bot, qui lance les tâches pour vous.
3. **Relisez** (`⌘⇧R`) : un second agent relit la modification et vous lui renvoyez ses remarques. Ouvrez ensuite Modifications pour fusionner la branche ou créer une pull request.

Depuis la ligne de commande :

```sh
cd ~/code/shop
duolo                                                          # ouvrir Duolo avec ce dépôt
duolo new "Exporter les commandes en CSV, filtre par date"     # créer une tâche sans ouvrir l’application
duolo new --issue 123                                          # créer une tâche à partir de l’issue GitHub ou GitLab #123
duolo new --repo api --repo web "Renommer userId"              # une seule tâche sur deux dépôts
duolo new --no-project "Convertir ces CSV en JSON"             # une tâche rapide, sans projet ni git
duolo review 3 -r codex                                        # faire relire la tâche 3 par Codex
duolo handoff 3 --to gemini --fork                             # Gemini s’y essaie dans une nouvelle tâche ; la tâche 3 continue
duolo pr 3                                                     # pousser la branche de la tâche 3 et ouvrir une pull request
duolo tui                                                      # interface terminal, pratique via SSH
duolo serve --web                                              # utiliser Duolo dans un navigateur, depuis votre serveur
```

## Communauté

- **Dans l’application.** Le bouton avec des silhouettes en haut de la barre latérale ouvre la communauté de Duolo à côté de vos tâches. Signalez des bugs, demandez des fonctionnalités et obtenez des réponses, sans quitter votre travail.
- **Groupe WeChat** (en chinois). Pour essayer les nouvelles versions en premier et décider de la suite, scannez le code avec WeChat. Un code de groupe est valable sept jours ; s’il a expiré, vous nous trouverez dans la communauté intégrée à l’application.
- **GitHub.** Les [issues](https://github.com/OtterMind/duolo/issues) sont lues aussi.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="QR code du groupe WeChat de Duolo"></p>

## Contribuer

Les issues et les pull requests sont les bienvenues. L’organisation du code est décrite dans [docs/architecture.md](docs/architecture.md) (en chinois). Avant de soumettre, lancez :

```sh
(cd app && pnpm build)          # vérification des types et des fichiers de langue
(cd app && pnpm test)           # les tests de mise en page tournent dans WebKit : pnpm exec playwright install webkit, une fois
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # si vous avez modifié le serveur ; lancez d’abord docker compose up -d
```

Les conventions sont dans [AGENTS.md](AGENTS.md) : tout texte visible par l’utilisateur doit exister dans les 14 langues, et l’application de bureau doit fonctionner sur les trois systèmes.

## Licence

[MIT](LICENSE). Claude et Claude Code sont des marques d’Anthropic, et Codex est une marque d’OpenAI. Duolo est un projet indépendant, sans lien avec ces deux entreprises, ni avec Orca.
