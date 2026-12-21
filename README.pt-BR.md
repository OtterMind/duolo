<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Todos os agentes de programação do seu computador, comandados de um só lugar.</b><br>Qualquer agente CLI e qualquer agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot e os demais, lado a lado, com as assinaturas que você já paga.<br>Um escreve, outro revisa, e o Duolo Bot mantém cada tarefa andando.<br>Rust nativo, não Electron: um sétimo do tamanho ou menos, um terço da memória e metade da CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versão" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licença: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=pt-BR">Site</a> · <a href="#instalação">Instalação</a> · <a href="#por-que-o-duolo">Por que o Duolo</a> · <a href="#duolo-comparado-ao-orca-e-ao-t3-code">Duolo comparado ao Orca e ao T3 Code</a> · <a href="docs/guide.md">Guia (em inglês)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <b>Português (Brasil)</b> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: tarefas com seu estado na barra lateral, Claude Code no painel principal e uma revisão do Codex sobre as alterações"></p>

O Duolo é um aplicativo de desktop para rodar agentes de programação em paralelo. Cada tarefa ganha seu próprio branch git e worktree, com a CLI real do agente dentro. Um segundo modelo revisa o trabalho, e um único bot pode cuidar de tudo para você. Tudo roda no seu computador, com as suas contas. macOS, Windows e Linux, além de apps para [iPhone](https://apps.apple.com/br/app/duolo/id6839929556) e [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Por que o Duolo

### Todos os seus agentes, em um só lugar

- **Qualquer agente CLI e qualquer agente ACP, o de verdade.** 43 já vêm embutidos: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp e outros. Qualquer outro agente de linha de comando é adicionado em Ajustes → Agentes com o comando dele, ou com [um único arquivo](docs/agents.md). Qualquer agente que fale o [Agent Client Protocol](https://agentclientprotocol.com) também é adicionado ali, pelo comando ou com um clique no ACP Registry. Cada um roda como ele mesmo, no próprio terminal ou numa visão de chat da mesma sessão.
- **Todas as tarefas lado a lado.** Cada tarefa tem seu branch e seu worktree, então os agentes nunca atrapalham uns aos outros nem mexem na sua cópia de trabalho. Acompanhe até seis ao mesmo tempo.
- **Uma linha diz quem precisa de você.** Os agentes informam o próprio estado, então o Duolo não precisa adivinhar pela tela. A linha de cada tarefa mostra rodando, esperando você, concluída ou com falha, e `⌥↓` pula para a próxima que precisa de você. Os agentes iniciam sem parar em avisos de confiança ou de atualização.
- **Vários agentes numa tarefa.** O Claude escreve, o Codex revisa e o Gemini assume no meio do caminho. Você também pode bifurcar uma tarefa para dois agentes tentarem em paralelo. Volte e cada agente retoma a própria conversa.
- **Comande de qualquer lugar.** Da sua mesa, do celular, por voz, pela linha de comando `duolo` ou por uma interface de terminal via SSH. Todos trabalham com as mesmas tarefas.

### Um escreve, outro revisa

Você não precisa ler cada diff. Qualquer agente pode revisar o trabalho de outro numa cópia descartável que inclui as alterações não commitadas. Os apontamentos vêm numerados, de P0 (quebra depois do merge) a P2, e voltam para quem escreveu com um clique. Quem escreveu responde a cada um: corrigido, ou não vou mudar e por quê. Você decide os que foram recusados. A rodada seguinte confere as correções e o que mudou desde então, sem reabrir o que já foi resolvido. Quando estiver satisfeito, faça o merge ou abra um pull request na mesma janela.

### Um bot para todas as suas tarefas

Fixado no topo da barra lateral, o Duolo Bot é onde você começa. Diga o que quer, em todos os seus projetos. Ele divide o trabalho em tarefas, mantendo etapas dependentes na mesma tarefa, escolhe os agentes, inicia cada um e diz numa linha quem ficou com o quê. Depois ele acompanha: agenda lembretes para si mesmo, confere as tarefas quando param e só volta a você quando algo precisa de uma decisão. Planos grandes esperam a sua aprovação. Merge, push, pull requests e instalação de plugins sempre esperam, e essa regra é imposta pelo código, não deixada a cargo do bot. Ele guarda como você gosta de trabalhar num `memory.md` que você pode editar, e no celular é a primeira tela que você vê.

### Leve o bastante para deixar aberto

O Duolo é um núcleo em Rust dentro de uma casca Tauri que usa a WebView do próprio sistema, e seus apps de celular são Swift e Kotlin nativos. Isso o torna uma fração do tamanho de ferramentas feitas com Electron e React Native: 33 MB de download no Mac e 12 MB no Windows, 10,5 MB no iPhone e 4,5 MB no Android. Com dez tarefas do Claude Code abertas, usa de 160 a 370 MB de memória, de um terço a um sexto do que o Orca usa para as mesmas tarefas, e cerca de metade da CPU dele. Tarefas ociosas quase não custam nada. Quando a janela está oculta, animações, timers e atualizações de tela param, e as alterações de uma tarefa só são recontadas quando algo pode tê-las mudado, então a CPU e a GPU ficam para os seus agentes. Verificações em segundo plano, como encontrar pastas de tarefas cujos artefatos de build ocupam disco, são código comum e não gastam tokens.

### E mais

- **Voz que conhece o seu código.** Aperte `⌥Space` e fale. O reconhecimento conhece os nomes de arquivos e identificadores da tarefa e junta nomes ditos em pedaços ("use state" → `useState`). Funciona no celular também.
- **Não para no limite de uso.** Entre com várias contas do Claude ou do ChatGPT. Quando uma acaba, a tarefa passa para a próxima e continua a mesma conversa.
- **Nada se perde.** Fechar uma tarefa primeiro commita as alterações pendentes no branch dela. O merge nunca mexe na sua cópia de trabalho se isso puder perder algo.
- **Seu celular, com criptografia de ponta a ponta.** Acompanhe tarefas, responda aos agentes, crie novas e abra a página do seu servidor de desenvolvimento. O servidor do Duolo só repassa mensagens que não consegue ler.
- **Automações.** Rode coisas conforme uma agenda. Você também pode simplesmente dizer a um agente "todo dia útil às 9, …".
- **14 idiomas** no app, na linha de comando, na interface de terminal e nos apps de celular.

Todos os recursos, atalhos e ajustes estão no [Guia](docs/guide.md) (em inglês).

## Duolo comparado ao Orca e ao T3 Code

O [Orca](https://github.com/stablyai/orca) e o [T3 Code](https://github.com/pingdotgg/t3code) são boas ferramentas de código aberto, e trocar custa pouco. Os três rodam as CLIs reais dos agentes com as suas assinaturas, em worktrees git, com um app de celular. O Duolo pode usar as contas em que você já entrou no Orca, e dá para manter os dois instalados enquanto testa. Onde o Duolo sai na frente: tem uma fração do tamanho deles, usa um terço da memória e metade da CPU, e faz mais do trabalho em volta dos agentes por você.

### Uma fração do tamanho

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Download, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Download, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Instalado num Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| App para iPhone | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| App para Android | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| App de desktop feito com | Rust e a WebView do sistema | Electron | Electron |
| App de celular feito com | Swift e Kotlin nativos | React Native | React Native |

Por que a diferença: um app Electron traz sua própria cópia do Chromium e do Node.js e roda a janela dentro deles. O núcleo do Duolo é Rust, e a janela usa a WebView que o sistema já tem (WebKit no macOS e no Linux, WebView2 no Windows). No celular, um app React Native carrega um motor JavaScript, o runtime do React Native e seus módulos nativos, e no Android uma cópia das partes nativas para cada um de quatro tipos de CPU; os apps do Duolo são Swift e Kotlin puros.

### Menos memória e CPU em uso

Contra o Orca no mesmo Mac, com as mesmas tarefas do Claude Code (não medimos o T3 Code):

| | Duolo | Orca |
|---|---|---|
| Memória, 10–16 tarefas | **160–370 MB** | 940–1.060 MB (3–6×) |
| CPU, tarefas ociosas, em média | **1,3%** | 2,6% (2×) |
| CPU, três agentes trabalhando | **3,5%** | 9,9% (2,8×) |
| GPU, tarefas ociosas | **0%** | 0–1% |
| Da abertura até suas tarefas na tela | **1,0 s** | 1,6 s |

O Duolo fica quieto enquanto nada muda: atualiza a janela quando um agente escreve ou o estado de uma tarefa muda, não num ritmo fixo, e só reconta as alterações de uma tarefa quando algo pode tê-las mudado.

### O mesmo básico, e mais por cima

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **O básico** | | | |
| As CLIs reais dos agentes, com as suas assinaturas | ✓ | ✓ | ✓ |
| Um worktree git por tarefa, tarefas em paralelo | ✓ | ✓ | ✓ |
| Muitos agentes, e espaço para os seus | ✓ qualquer agente CLI e qualquer agente ACP (43 embutidos) | ✓ qualquer agente CLI | ✓ qualquer agente ACP |
| Diff, merge e pull requests | ✓ | ✓ | ✓ |
| App de celular | ✓ nativo | ✓ | ✓ |
| **Onde o Duolo faz mais** | | | |
| Um segundo modelo revisa a alteração e os apontamentos voltam com um clique | ✓ em rodadas, até resolver | Você revisa o diff e comenta linhas | Você revisa o diff |
| Um bot que toca as tarefas de todos os seus projetos | ✓ acompanha e pergunta antes que algo saia do seu computador | Um agente orquestrador divide um trabalho entre outros | – |
| Entrada de voz que conhece os identificadores da tarefa | ✓ automática | Ditado com um vocabulário que você mantém | – |
| Passar uma tarefa a outro agente no meio, com a conversa | ✓ na mesma pasta, ou bifurcada para rodar lado a lado | – | ✓ trocar de modelo numa thread |
| Próxima conta no limite de uso, mesma conversa | ✓ | Acompanhamento de uso e troca de conta | – |
| Visões de terminal e de chat da mesma sessão | ✓ | ✓ | – |
| Automações agendadas | ✓ | ✓ | – |
| Interface de terminal e linha de comando | ✓ | Linha de comando | – |
| **Onde eles fazem mais** | | | |
| Agentes em máquinas remotas | – | Hosts SSH, servidor remoto, VMs na nuvem | Rede local, Tailscale, T3 Connect |
| Bots no Slack, GitHub e Linear | – | ✓ | – |
| Cliente web | – | – | ✓ |

Os tamanhos de download são do Duolo 0.2.30 (um único build para Mac com Apple silicon e Intel), Orca 1.4.309 e T3 Code 0.1.16 (builds para Mac com Apple silicon). Os tamanhos instalados são do Duolo 0.2.32, Orca 1.4.301 e T3 Code 0.1.16 num Mac com Apple silicon. Memória, CPU, GPU e inicialização foram medidos num Mac com Apple silicon com [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 contra Orca 1.4.301, cada um iniciado do zero com uma pasta de dados vazia e dez tarefas do Claude Code que tinham respondido a uma mensagem. Cada número cobre 60 segundos dos processos do próprio app e dos comandos git que ele executa, sem os agentes, com a janela na frente, coberta ou oculta. A memória do Duolo é de 160 MB sem nenhuma tarefa aberta e de 320–370 MB com o terminal de uma tarefa na tela (16 tarefas); a do Orca ficou em 940–1.060 MB independentemente do que a janela mostrava. A CPU ociosa é a média de dez minutos do Duolo (0,3–0,5% na maior parte, cerca de 4% no minuto em que reconta as alterações) e cinco do Orca (1,3–2,2% na maior parte, até 6,7%). "Trabalhando" são três agentes rodando, cada um, um comando que imprime uma linha por segundo, com as janelas ocultas. A inicialização é a mediana de cinco aberturas; um agente iniciado nesse momento também espera as variáveis do seu shell de login, como faria num terminal. Os tamanhos de celular são o da App Store e o do APK universal no GitHub (o Google Play baixa só a parte para o seu aparelho, que é menor nos apps React Native). Os recursos foram tirados do README e do site de cada projeto em dezembro de 2026; "–" significa que não encontramos lá. Eles evoluem rápido, então confira os sites deles para o mais recente.

## Instalação

**macOS e Linux**, num terminal:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, no PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

O script escolhe o build para o seu sistema, verifica, instala o app e coloca o comando `duolo` no seu PATH. Você também pode baixar um pacote (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) da [versão mais recente](https://github.com/OtterMind/duolo/releases/latest). O Duolo se atualiza sozinho.

**Celular:** baixe o Duolo na [App Store](https://apps.apple.com/br/app/duolo/id6839929556) ou no [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (ou o `.apk` da versão mais recente) e escaneie o QR code em Ajustes → Celular no seu computador.

Você também precisa do git e de pelo menos uma CLI de agente. O Duolo pode instalar o Claude Code e o Codex para você e entrar com sua conta do Claude ou do ChatGPT. Opções de instalação, todos os pacotes, uma instalação só de linha de comando para servidores e como compilar a partir do código-fonte estão no [Guia](docs/guide.md#install) (em inglês).

## Início rápido

1. **Adicione um projeto** (`⌘O`): abra uma pasta, clone do GitHub ou escolha um repositório que o Duolo encontrou no seu computador.
2. **Descreva a tarefa** (`⌘N`): digite ou diga o que você quer e aperte Enter. O Duolo cria um branch e um worktree e inicia o agente. Ou fale com o Duolo Bot, e ele inicia as tarefas por você.
3. **Revise** (`⌘⇧R`): um segundo agente revisa a alteração e você devolve os apontamentos. Depois abra Alterações para fazer o merge do branch ou criar um pull request.

Pela linha de comando:

```sh
cd ~/code/shop
duolo                                                       # abrir o Duolo com este repositório
duolo new "Exportar pedidos como CSV, filtrar por data"     # criar uma tarefa sem abrir o app
duolo new --issue 123                                       # criar uma tarefa a partir da issue #123 do GitHub
duolo review 3 -r codex                                     # pedir ao Codex para revisar a tarefa 3
duolo handoff 3 --to gemini --fork                          # o Gemini tenta numa nova tarefa; a tarefa 3 continua
duolo pr 3                                                  # fazer push do branch da tarefa 3 e abrir um pull request
duolo tui                                                   # interface de terminal, prática via SSH
```

## Contribuindo

Issues e pull requests são bem-vindos. A organização do código está em [docs/architecture.md](docs/architecture.md) (em chinês). Antes de enviar, rode:

```sh
(cd app && pnpm build)          # checagem de tipos e dos arquivos de idioma
(cd app && pnpm test)           # os testes de layout rodam no WebKit: pnpm exec playwright install webkit, uma vez
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # se você mudou o servidor; rode docker compose up -d antes
```

As convenções estão em [AGENTS.md](AGENTS.md): todo texto visível ao usuário precisa existir nos 14 idiomas, e o app de desktop precisa funcionar nos três sistemas.

## Licença

[MIT](LICENSE). Claude e Claude Code são marcas da Anthropic, e Codex é uma marca da OpenAI. O Duolo é um projeto independente e não tem vínculo com nenhuma dessas empresas, nem com o Orca ou o T3 Code.
