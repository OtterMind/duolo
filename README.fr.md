<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Tous les agents de code de votre ordinateur, pilotés depuis un seul endroit.</b><br>Tout agent CLI et tout agent ACP : Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot et les autres, côte à côte, avec les abonnements que vous payez déjà.<br>L’un écrit, un autre relit, et Duolo Bot fait avancer chaque tâche.<br>Du Rust natif, pas Electron : au moins sept fois plus léger, un tiers de la mémoire et la moitié du CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Version" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licence : MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=fr">Site web</a> · <a href="#installation">Installation</a> · <a href="#pourquoi-duolo">Pourquoi Duolo</a> · <a href="#duolo-face-à-orca-et-t3-code">Duolo face à Orca et T3 Code</a> · <a href="docs/guide.md">Guide (en anglais)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <b>Français</b> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo : les tâches et leur état dans la barre latérale, Claude Code dans le panneau principal et une revue de ses modifications par Codex"></p>

Duolo est une application de bureau pour faire tourner des agents de code en parallèle. Chaque tâche a sa propre branche git et son propre worktree, avec le vrai CLI de l’agent à l’intérieur. Un second modèle relit le travail, et un seul bot peut tout orchestrer pour vous. Tout tourne sur votre ordinateur, avec vos propres comptes. macOS, Windows et Linux, plus des applications pour [iPhone](https://apps.apple.com/fr/app/duolo/id6839929556) et [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Pourquoi Duolo

### Tous vos agents, au même endroit

- **Tout agent CLI et tout agent ACP, le vrai.** 43 sont intégrés : Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp et d’autres. Tout autre agent en ligne de commande s’ajoute dans Réglages → Agents avec sa commande, ou avec [un seul fichier](docs/agents.md). Tout agent qui parle l’[Agent Client Protocol](https://agentclientprotocol.com) s’ajoute au même endroit, par sa commande ou en un clic depuis l’ACP Registry. Chacun tourne tel qu’il est, dans son propre terminal ou dans une vue de discussion de la même session.
- **Toutes les tâches côte à côte.** Chaque tâche a sa branche et son worktree : les agents ne se marchent jamais dessus et ne touchent pas à votre copie de travail. Affichez-en jusqu’à six à la fois.
- **Une ligne vous dit qui vous attend.** Les agents signalent eux-mêmes leur état, Duolo n’a donc pas à le deviner à l’écran. La ligne de chaque tâche indique en cours, vous attend, terminée ou en échec, et `⌥↓` saute à la prochaine qui a besoin de vous. Les agents démarrent sans s’arrêter sur les demandes de confiance ou de mise à jour.
- **Plusieurs agents dans une même tâche.** Claude écrit, Codex relit, et Gemini prend le relais à mi-chemin. Vous pouvez aussi dupliquer une tâche pour que deux agents s’y essaient en parallèle. Revenez en arrière et chaque agent reprend sa propre conversation.
- **Pilotez-le de partout.** Depuis votre bureau, votre téléphone, à la voix, depuis la ligne de commande `duolo` ou depuis une interface terminal via SSH. Tous travaillent sur les mêmes tâches.

### L’un écrit, un autre relit

Inutile de lire chaque diff vous-même. N’importe quel agent peut relire le travail d’un autre dans une copie jetable qui inclut les modifications non commitées. Les remarques sont numérotées, de P0 (casse une fois fusionné) à P2, et repartent vers l’auteur en un clic. L’auteur répond à chacune : corrigé, ou pas modifié et pourquoi. Vous tranchez celles qu’il a refusées. La manche suivante vérifie les corrections et ce qui a changé depuis, sans rouvrir ce qui est réglé. Quand vous êtes satisfait, fusionnez ou ouvrez une pull request depuis la même fenêtre.

### Un seul bot pour toutes vos tâches

Épinglé en haut de la barre latérale, Duolo Bot est votre point de départ. Dites-lui ce que vous voulez, sur tous vos projets. Il découpe le travail en tâches, en gardant les étapes dépendantes dans une même tâche, choisit les agents, les lance et vous dit en une ligne qui a reçu quoi. Ensuite il fait le suivi : il se programme des rappels, vérifie les tâches quand elles s’arrêtent et ne revient vers vous que lorsqu’une décision est nécessaire. Les grands plans attendent votre accord. Fusionner, pousser, ouvrir une pull request et installer des plugins l’attendent toujours, et cette règle est imposée par le code, pas laissée au bot. Il retient votre façon de travailler dans un `memory.md` que vous pouvez modifier, et sur votre téléphone, c’est le premier écran que vous voyez.

### Assez léger pour rester ouvert

Duolo est un cœur en Rust dans une coque Tauri qui utilise la WebView du système, et ses applications mobiles sont en Swift et Kotlin natifs. Il ne pèse donc qu’une fraction des outils bâtis sur Electron et React Native : 33 Mo à télécharger sur Mac et 12 Mo sur Windows, 10,5 Mo sur iPhone et 4,5 Mo sur Android. Avec dix tâches Claude Code ouvertes, il utilise 160 à 370 Mo de mémoire, d’un tiers à un sixième de ce qu’utilise Orca pour les mêmes tâches, et environ la moitié de son CPU. Les tâches inactives ne coûtent presque rien. Quand la fenêtre est masquée, ses animations, minuteurs et rafraîchissements d’écran s’arrêtent, et les modifications d’une tâche ne sont recomptées que si quelque chose a pu les changer : le CPU et le GPU vont à vos agents. Les vérifications en arrière-plan, comme repérer les dossiers de tâches dont les artefacts de build occupent le disque, sont du code ordinaire et ne consomment aucun token.

### Et encore

- **Une saisie vocale qui connaît votre code.** Appuyez sur `⌥Space` et parlez. La reconnaissance connaît les noms de fichiers et les identifiants de la tâche, et recolle les noms prononcés en morceaux (« use state » → `useState`). Ça marche aussi sur votre téléphone.
- **Pas d’arrêt à la limite d’utilisation.** Connectez plusieurs comptes Claude ou ChatGPT. Quand l’un est épuisé, la tâche passe au suivant et continue la même conversation.
- **Rien ne se perd.** Fermer une tâche commite d’abord ses modifications non commitées sur sa branche. Une fusion ne touche jamais à votre copie de travail si cela risque de perdre quoi que ce soit.
- **Votre téléphone, chiffré de bout en bout.** Suivez les tâches, répondez aux agents, lancez-en de nouvelles et ouvrez la page de votre serveur de développement. Le serveur Duolo ne fait que relayer des messages qu’il ne peut pas lire.
- **Automatisations.** Lancez des choses selon un calendrier. Vous pouvez aussi simplement dire à un agent « chaque jour de semaine à 9 h, … ».
- **14 langues** dans l’application, la ligne de commande, l’interface terminal et les applications mobiles.

Chaque fonctionnalité, raccourci et réglage se trouve dans le [Guide](docs/guide.md) (en anglais).

## Duolo face à Orca et T3 Code

[Orca](https://github.com/stablyai/orca) et [T3 Code](https://github.com/pingdotgg/t3code) sont de bons outils open source, et changer coûte peu. Tous trois exécutent les vrais CLI des agents avec vos propres abonnements, dans des worktrees git, avec une application mobile. Duolo peut utiliser les comptes auxquels vous êtes déjà connecté dans Orca, et vous pouvez garder les deux installés pendant l’essai. Là où Duolo prend l’avantage : il ne pèse qu’une fraction de leur taille, utilise un tiers de la mémoire et la moitié du CPU, et prend en charge davantage du travail autour des agents.

### Une fraction de la taille

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Téléchargement, macOS | **33 Mo** | 262 Mo (8×) | 249 Mo (7,5×) |
| Téléchargement, Windows | **12 Mo** | 208 Mo (17×) | 415 Mo (34×) |
| Installé sur un Mac | **75 Mo** | 650 Mo (9×) | 636 Mo (8,5×) |
| Application iPhone | **10,5 Mo** | 37,6 Mo (3,6×) | 126,7 Mo (12×) |
| Application Android | **4,5 Mo** | 127 Mo (28×) | 148 Mo (33×) |
| Application de bureau bâtie sur | Rust et la WebView du système | Electron | Electron |
| Application mobile bâtie sur | Swift et Kotlin natifs | React Native | React Native |

D’où vient l’écart : une application Electron embarque sa propre copie de Chromium et de Node.js et y exécute sa fenêtre. Le cœur de Duolo est en Rust, et sa fenêtre utilise la WebView déjà présente dans le système (WebKit sur macOS et Linux, WebView2 sur Windows). Sur mobile, une application React Native embarque un moteur JavaScript, le runtime React Native et ses modules natifs, et sur Android une copie des parties natives pour chacun des quatre types de processeur ; les applications de Duolo sont du Swift et du Kotlin simples.

### Moins de mémoire et de CPU à l’usage

Face à Orca sur le même Mac, avec les mêmes tâches Claude Code (nous n’avons pas mesuré T3 Code) :

| | Duolo | Orca |
|---|---|---|
| Mémoire, 10 à 16 tâches | **160–370 Mo** | 940–1 060 Mo (3–6×) |
| CPU, tâches inactives, en moyenne | **1,3 %** | 2,6 % (2×) |
| CPU, trois agents au travail | **3,5 %** | 9,9 % (2,8×) |
| GPU, tâches inactives | **0 %** | 0–1 % |
| Du lancement à vos tâches à l’écran | **1,0 s** | 1,6 s |

Duolo reste silencieux tant que rien ne change : il met à jour la fenêtre quand un agent écrit ou que l’état d’une tâche bouge, pas à intervalle fixe, et ne recompte les modifications d’une tâche que si quelque chose a pu les changer.

### Les mêmes bases, et davantage

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Les bases** | | | |
| Les vrais CLI des agents, avec vos propres abonnements | ✓ | ✓ | ✓ |
| Un worktree git par tâche, tâches en parallèle | ✓ | ✓ | ✓ |
| De nombreux agents, et de la place pour les vôtres | ✓ tout agent CLI et tout agent ACP (43 intégrés) | ✓ tout agent CLI | ✓ tout agent ACP |
| Diff, fusion et pull requests | ✓ | ✓ | ✓ |
| Application mobile | ✓ native | ✓ | ✓ |
| **Là où Duolo en fait plus** | | | |
| Un second modèle relit la modification, les remarques repartent en un clic | ✓ par manches, jusqu’à accord | Vous relisez le diff et commentez les lignes | Vous relisez le diff |
| Un seul bot qui mène les tâches de tous vos projets | ✓ fait le suivi, demande avant que quoi que ce soit ne quitte votre ordinateur | Un agent orchestrateur répartit un travail entre des exécutants | – |
| Saisie vocale qui connaît les identifiants de la tâche | ✓ automatique | Dictée avec un vocabulaire que vous entretenez | – |
| Passer une tâche à un autre agent en cours de route, avec la conversation | ✓ dans le même dossier, ou dupliquée pour tourner côte à côte | – | ✓ changer de modèle dans un fil |
| Compte suivant à la limite d’utilisation, même conversation | ✓ | Suivi d’utilisation et changement de compte | – |
| Vues terminal et discussion de la même session | ✓ | ✓ | – |
| Automatisations planifiées | ✓ | ✓ | – |
| Interface terminal et ligne de commande | ✓ | Ligne de commande | – |
| **Là où ils en font plus** | | | |
| Agents sur des machines distantes | – | Hôtes SSH, serveur distant, VM cloud | Réseau local, Tailscale, T3 Connect |
| Bots dans Slack, GitHub et Linear | – | ✓ | – |
| Client web | – | – | ✓ |

Les tailles de téléchargement concernent Duolo 0.2.30 (une seule version Mac pour Apple silicon et Intel), Orca 1.4.309 et T3 Code 0.1.16 (versions Mac Apple silicon). Les tailles installées sont celles de Duolo 0.2.32, Orca 1.4.301 et T3 Code 0.1.16 sur un Mac Apple silicon. Mémoire, CPU, GPU et démarrage ont été mesurés sur un Mac Apple silicon avec [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 contre Orca 1.4.301, chacun lancé à neuf avec un dossier de données vide et dix tâches Claude Code ayant répondu à un message. Chaque chiffre correspond à 60 secondes des processus propres à l’application et des commandes git qu’elle lance, sans les agents, avec la fenêtre au premier plan, recouverte ou masquée. La mémoire de Duolo est de 160 Mo sans tâche ouverte et de 320 à 370 Mo avec le terminal d’une tâche à l’écran (16 tâches) ; celle d’Orca est restée entre 940 et 1 060 Mo quoi qu’affiche sa fenêtre. Le CPU inactif est une moyenne sur dix minutes pour Duolo (0,3 à 0,5 % la plupart du temps, environ 4 % pendant la minute où il recompte les modifications) et cinq pour Orca (1,3 à 2,2 % la plupart du temps, jusqu’à 6,7 %). « Au travail » signifie trois agents exécutant chacun une commande qui affiche une ligne par seconde, fenêtres masquées. Le démarrage est la médiane de cinq lancements ; un agent lancé à ce moment attend aussi les variables de votre shell de connexion, comme dans un terminal. Les tailles mobiles sont celles de l’App Store et de l’APK universel sur GitHub (Google Play ne télécharge que la partie adaptée à votre téléphone, plus petite pour les applications React Native). Les fonctionnalités proviennent du README et du site de chaque projet en décembre 2026 ; « – » signifie que nous ne l’y avons pas trouvée. Ces projets évoluent vite, consultez leurs sites pour les dernières nouvelles.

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

**Téléphone :** installez Duolo depuis l’[App Store](https://apps.apple.com/fr/app/duolo/id6839929556) ou [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (ou le `.apk` de la dernière version), puis scannez le QR code dans Réglages → Téléphone sur votre ordinateur.

Il vous faut aussi git et au moins un CLI d’agent. Duolo peut installer Claude Code et Codex pour vous et vous connecter avec votre compte Claude ou ChatGPT. Les options d’installation, tous les paquets, l’installation en ligne de commande seule pour les serveurs et la compilation depuis les sources sont dans le [Guide](docs/guide.md#install) (en anglais).

## Démarrage rapide

1. **Ajoutez un projet** (`⌘O`) : ouvrez un dossier, clonez depuis GitHub ou choisissez un dépôt que Duolo a trouvé sur votre ordinateur.
2. **Décrivez la tâche** (`⌘N`) : tapez ou dites ce que vous voulez et appuyez sur Entrée. Duolo crée une branche et un worktree et lance l’agent. Ou dites-le à Duolo Bot, qui lance les tâches pour vous.
3. **Relisez** (`⌘⇧R`) : un second agent relit la modification et vous lui renvoyez ses remarques. Ouvrez ensuite Modifications pour fusionner la branche ou créer une pull request.

Depuis la ligne de commande :

```sh
cd ~/code/shop
duolo                                                     # ouvrir Duolo avec ce dépôt
duolo new "Exporter les commandes en CSV, filtre par date"   # créer une tâche sans ouvrir l’application
duolo new --issue 123                                     # créer une tâche à partir de l’issue GitHub #123
duolo review 3 -r codex                                   # faire relire la tâche 3 par Codex
duolo handoff 3 --to gemini --fork                        # Gemini s’y essaie dans une nouvelle tâche ; la tâche 3 continue
duolo pr 3                                                # pousser la branche de la tâche 3 et ouvrir une pull request
duolo tui                                                 # interface terminal, pratique via SSH
```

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

[MIT](LICENSE). Claude et Claude Code sont des marques d’Anthropic, et Codex est une marque d’OpenAI. Duolo est un projet indépendant, sans lien avec ces deux entreprises, ni avec Orca ou T3 Code.
