<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Todos os agentes de programação do seu computador, comandados de um só lugar.</b><br>Qualquer agente CLI e qualquer agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot e os demais, lado a lado, com as assinaturas que você já paga.<br>Um escreve, outro revisa, e o Duolo Bot mantém cada tarefa andando.<br>Rust nativo, não Electron: um sétimo do tamanho ou menos, um terço da memória e metade da CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versão" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licença: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=pt-BR">Site</a> · <a href="#instalação">Instalação</a> · <a href="#por-que-o-duolo">Por que o Duolo</a> · <a href="#duolo-comparado-ao-orca">Duolo comparado ao Orca</a> · <a href="docs/guide.md">Guia (em inglês)</a> · <a href="#comunidade">Comunidade</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <b>Português (Brasil)</b> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="A janela completa do Duolo: quatro tarefas lado a lado, o Claude Code escrevendo, o Codex esperando sua aprovação, a alteração do Gemini CLI em revisão e uma revisão do Claude Code que encontrou dois problemas"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot no iPhone: você diz o que fazer e ele diz o que está esperando por você">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo no iPhone: as tarefas de todos os projetos, duas delas esperando por você">
</p>

O Duolo é um aplicativo de desktop para rodar agentes de programação em paralelo. Cada tarefa ganha seu próprio branch git e worktree, com a CLI real do agente dentro. Um segundo modelo revisa o trabalho, e um único bot pode cuidar de tudo para você. Tudo roda no seu próprio computador ou servidor, com as suas contas. macOS, Windows e Linux, além de apps para [iPhone](https://apps.apple.com/br/app/duolo/id6839929556) e [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Princípios de design

- **Simples de usar, não simples por dentro.** Três painéis: tarefas, o agente, sua revisão e suas alterações. Sem tour guiado, sem pop-ups para fechar. O trabalho fica atrás de um botão: avisos de confiança e de atualização respondidos de antemão, estado informado pelos próprios agentes, merges que não perdem seu trabalho, a próxima conta quando uma acaba.
- **Um núcleo pequeno, o resto plugins.** O núcleo conhece tarefas, agentes, terminais e git. Bancos de dados, a comunidade, issues do GitHub, notificações, uso de tokens e temas são plugins na mesma API que os de qualquer pessoa, e desligar um remove tudo dele. Um agente é uma declaração, então adicionar um novo não exige mudar o núcleo.
- **Agentes como um time.** Um escreve, outro revisa, um terceiro assume no meio do caminho, e o Duolo Bot distribui o trabalho e acompanha.
- **Você continua no controle.** Os agentes rodam como suas CLIs reais, onde você pode vê-los e assumir. Merge, push, pull requests, escritas no banco de dados e limpezas esperam por você, e isso é imposto pelo código.

## Por que o Duolo

### Todos os seus agentes, em um só lugar

- **Qualquer agente CLI e qualquer agente ACP, o de verdade.** 45 já vêm embutidos: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp e outros. Qualquer outro agente de linha de comando é adicionado em Ajustes → Agentes com o comando dele, ou com [um único arquivo](docs/agents.md). Qualquer agente que fale o [Agent Client Protocol](https://agentclientprotocol.com) também é adicionado ali, pelo comando ou com um clique no ACP Registry. Cada um roda como ele mesmo, no próprio terminal ou numa visão de chat da mesma sessão, com o modelo que você escolher para a tarefa.
- **Todas as tarefas lado a lado.** Cada tarefa tem seu branch e seu worktree, então os agentes nunca atrapalham uns aos outros nem mexem na sua cópia de trabalho. Acompanhe até seis ao mesmo tempo.
- **Tarefas do tamanho do trabalho.** Uma tarefa pode alterar vários repositórios de uma vez, todos no mesmo branch, e o merge ou a abertura de pull requests cobre todos eles. Uma tarefa rápida não precisa de projeto nem de git: ganha uma pasta vazia própria, e você pode mantê-la como projeto depois.
- **Continue de onde parou.** Importe uma sessão iniciada fora do Duolo, de qualquer agente instalado e de qualquer pasta, e ela continua ali mesmo, com o próprio histórico.
- **Uma linha diz quem precisa de você.** Os agentes informam o próprio estado, então o Duolo não precisa adivinhar pela tela. A linha de cada tarefa mostra rodando, esperando você, concluída ou com falha, e `⌥↓` pula para a próxima que precisa de você. Os agentes iniciam sem parar em avisos de confiança ou de atualização.
- **Vários agentes numa tarefa.** O Claude escreve, o Codex revisa e o Gemini assume no meio do caminho. Você também pode bifurcar uma tarefa para dois agentes tentarem em paralelo. Volte e cada agente retoma a própria conversa.
- **Comande de qualquer lugar.** Da sua mesa, do celular, do navegador, por voz, pela linha de comando `duolo` ou por uma interface de terminal via SSH. Todos trabalham com as mesmas tarefas.

### Um escreve, outro revisa

Você não precisa ler cada diff. Qualquer agente pode revisar o trabalho de outro numa cópia descartável que inclui as alterações não commitadas. Os apontamentos vêm numerados, de P0 (quebra depois do merge) a P2, e voltam para quem escreveu com um clique. Quem escreveu responde a cada um: corrigido, ou não vou mudar e por quê. Você decide os que foram recusados. A rodada seguinte confere as correções e o que mudou desde então, sem reabrir o que já foi resolvido. Quando estiver satisfeito, faça o merge ou abra um pull request na mesma janela.

### Um bot para todas as suas tarefas

Fixado no topo da barra lateral, o Duolo Bot é onde você começa. Diga o que quer, em todos os seus projetos. Ele divide o trabalho em tarefas, mantendo etapas dependentes na mesma tarefa, escolhe os agentes, inicia cada um e diz numa linha quem ficou com o quê. Depois ele acompanha: agenda lembretes para si mesmo, confere as tarefas quando param e só volta a você quando algo precisa de uma decisão. Planos grandes esperam a sua aprovação. Merge, push, pull requests e instalação de plugins sempre esperam, e essa regra é imposta pelo código, não deixada a cargo do bot. Ele roda no agente que você escolher, guarda como você gosta de trabalhar num `memory.md` que você pode editar, e no celular é a primeira tela que você vê.

### No seu próprio servidor, de qualquer navegador

Os agentes não precisam rodar no seu notebook. Adicione um servidor Linux que você acessa por SSH, e os projetos, agentes e terminais dele aparecem no aplicativo de desktop ao lado dos locais. Feche o notebook e eles continuam trabalhando. Ou rode `duolo serve --web` no servidor, direto ou com [Docker Compose](docker/compose.yml), e abra o Duolo em qualquer navegador, sem instalar nada onde você está: crie tarefas, converse com os agentes, revise, faça merge e abra pull requests. O aplicativo de desktop e o navegador mostram as mesmas tarefas. É a sua própria cópia, só para você, e só pode ser acessada do próprio servidor até você abrir um caminho por SSH, Tailscale ou HTTPS.

### Leve o bastante para deixar aberto

O Duolo é um núcleo em Rust dentro de uma casca Tauri que usa a WebView do próprio sistema, e seus apps de celular são Swift e Kotlin nativos. Isso o torna uma fração do tamanho de ferramentas feitas com Electron e React Native: 33 MB de download no Mac e 12 MB no Windows, 10,5 MB no iPhone e 4,5 MB no Android. Com dez tarefas do Claude Code abertas, usa de 160 a 370 MB de memória, de um terço a um sexto do que o Orca usa para as mesmas tarefas, e cerca de metade da CPU dele. Tarefas ociosas quase não custam nada. Quando a janela está oculta, animações, timers e atualizações de tela param, e as alterações de uma tarefa só são recontadas quando algo pode tê-las mudado, então a CPU e a GPU ficam para os seus agentes. Verificações em segundo plano, como encontrar pastas de tarefas cujos artefatos de build ocupam disco, são código comum e não gastam tokens.

### E mais

- **GitHub e GitLab, da issue ao merge.** Comece uma tarefa a partir de uma issue ou de um pull request ou merge request aberto. Acompanhe as verificações e os comentários ao lado da tarefa, envie as falhas e os comentários ao agente e faça o merge quando estiver pronto. GitLab auto-hospedado também funciona.
- **Mude de rumo no meio do caminho.** Na visualização de chat, você pode continuar escrevendo enquanto o agente trabalha; o Claude Code e o Codex leem na hora. Com esses dois, você também pode voltar a uma mensagem anterior e levar os arquivos de volta junto.
- **Voz que conhece o seu código.** Aperte `⌥Space` e fale. O reconhecimento conhece os nomes de arquivos e identificadores da tarefa e junta nomes ditos em pedaços ("use state" → `useState`). Funciona no celular também.
- **Mostre ao agente exatamente o que você quer dizer.** Digite `@` no chat, ou aperte `⌘⇧U` no terminal, para anexar um arquivo, as alterações da tarefa, um branch, uma tabela ou as linhas que você escolheu numa consulta. O agente recebe o que você escolheu, como dados, e nada é enviado até você enviar.
- **Agentes que leem o seu banco de dados.** Adicione a um projeto uma conexão com qualquer um de 20 bancos de dados (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng e outros), por um jump host SSH se precisar, e decida por tarefa: só leitura, confirmar cada escrita, ou leitura e escrita. O agente pergunta quando precisa de mais, e ao lado da tarefa você vê cada consulta que ele rodou, com os resultados em tabela ou gráfico. As senhas ficam no repositório de credenciais do sistema.
- **Arquivos e notas ao lado da tarefa.** Abra, edite e pesquise arquivos com realce de sintaxe, visualize Markdown e HTML e guarde notas que você pode passar a um agente.
- **Plugins.** Instale pelo catálogo ou peça ao Duolo Bot para criar um para você. Um plugin que executa código fica desligado até você concordar com o que ele pode fazer.
- **Não para no limite de uso.** Entre com várias contas do Claude ou do ChatGPT. Quando uma acaba, a tarefa passa para a próxima e continua a mesma conversa.
- **Veja para onde vão os tokens.** Uma página mostra os tokens que seus agentes usaram em um dia, uma semana ou até 90 dias, por agente e modelo, incluindo sessões rodadas fora do Duolo.
- **Nada se perde.** Fechar uma tarefa primeiro commita as alterações pendentes no branch dela. O merge nunca mexe na sua cópia de trabalho se isso puder perder algo.
- **Seu celular, com criptografia de ponta a ponta.** Acompanhe tarefas, responda aos agentes, crie novas, faça merge ou abra um pull request, e abra a página do seu servidor de desenvolvimento. Veja o terminal de qualquer agente como ele está no seu computador e digite nele. O servidor do Duolo só repassa mensagens que não consegue ler.
- **Automações.** Rode coisas conforme uma agenda. Você também pode simplesmente dizer a um agente "todo dia útil às 9, …".
- **14 idiomas** no app, na linha de comando, na interface de terminal e nos apps de celular.

Todos os recursos, atalhos e ajustes estão no [Guia](docs/guide.md) (em inglês).

## Duolo comparado ao Orca

**Tudo o que você faz no Orca, com um oitavo do download, um terço da memória e metade da CPU, e com revisão, passagem de bastão e um bot já incluídos.**

Os dois rodam as CLIs reais dos agentes com as suas assinaturas, um worktree git por tarefa, com diff, merge, pull requests, app de celular, automações e visões de terminal e de chat. O Duolo pode usar as contas em que você já entrou no Orca, então dá para manter os dois instalados enquanto testa.

### Tamanho e velocidade

| | Duolo | Orca |
|---|---|---|
| Feito com | Rust e a WebView do sistema | Electron |
| Download, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Instalado num Mac | **75 MB** | 650 MB |
| App de celular, iPhone / Android | **10,5 MB / 4,5 MB**, Swift e Kotlin nativos | 37,6 MB / 127 MB, React Native |
| Memória, 10–16 tarefas | **160–370 MB** | 940–1.060 MB |
| CPU, tarefas ociosas / três agentes trabalhando | **1,3% / 3,5%** | 2,6% / 9,9% |
| Da abertura até suas tarefas na tela | **1,0 s** | 1,6 s |

Um app Electron carrega seu próprio Chromium e Node.js; a janela do Duolo usa a WebView que o sistema já tem. Ele também não faz nada enquanto nada muda: a janela é atualizada quando um agente escreve ou o estado de uma tarefa muda, e tudo para quando a janela está oculta.

### O que muda

| | Duolo | Orca |
|---|---|---|
| Um segundo modelo revisa e os apontamentos voltam com um clique | ✓ em rodadas, até resolver | Você revisa o diff |
| Passar uma tarefa a outro agente no meio, com a conversa | ✓ | – |
| Próxima conta no limite de uso, mesma conversa | ✓ automática | Você troca de conta |
| Um bot que toca as tarefas de todos os seus projetos | ✓ acompanha e pergunta antes que algo saia do seu computador | Um agente orquestrador divide um trabalho entre outros |
| Agentes que consultam seu banco de dados, com permissões por tarefa | ✓ | – |
| Verificação diária de pastas de tarefas que desperdiçam disco | ✓ sem gastar tokens | – |
| Entrada de voz que conhece os identificadores da tarefa | ✓ automática | Ditado com um vocabulário que você mantém |
| Interface de terminal via SSH | ✓ | – |
| Agentes em máquinas remotas | ✓ servidores SSH | ✓ hosts SSH, servidor remoto, VMs na nuvem |
| No navegador, a partir do seu próprio servidor | ✓ instalado ou com Docker Compose | ✓ `orca serve` |
| Bots no Slack, GitHub e Linear | – | ✓ |

Medido num Mac com Apple silicon com [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 contra Orca 1.4.301, cada um com dez tarefas do Claude Code, contando os processos do próprio app e os comandos git que ele executa, não os agentes. Os tamanhos de download são do Duolo 0.2.30 e do Orca 1.4.309; os tamanhos de celular são o da App Store e o do APK universal. Os recursos do Orca foram tirados do README e do site dele em dezembro de 2026; "–" significa que não encontramos lá.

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

**Celular:** escaneie o QR code de download em Ajustes → Celular no seu computador, ou baixe o Duolo na [App Store](https://apps.apple.com/br/app/duolo/id6839929556) ou no [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (ou o `.apk` da versão mais recente). Depois pareie com o QR code no mesmo lugar.

**Em um servidor Linux, para usar pelo navegador:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # continua rodando até você parar
duolo web link      # em outro terminal: mostra um link que conecta um navegador
```

Ele escuta em `127.0.0.1:7420` do servidor. O acesso de outros lugares, systemd e Docker estão no [Guia](docs/guide.md#duolo-in-a-browser) (em inglês).

Você também precisa do git e de pelo menos uma CLI de agente. O Duolo pode instalar o Claude Code e o Codex para você e entrar com sua conta do Claude ou do ChatGPT. Opções de instalação, todos os pacotes, uma instalação só de linha de comando para servidores e como compilar a partir do código-fonte estão no [Guia](docs/guide.md#install) (em inglês).

## Início rápido

1. **Adicione um projeto** (`⌘O`): abra uma pasta, clone um ou mais repositórios do GitHub ou GitLab ou escolha um repositório que o Duolo encontrou no seu computador. Para algo pontual sem projeto, aperte `⌘⌥N` para uma tarefa rápida.
2. **Descreva a tarefa** (`⌘N`): digite ou diga o que você quer e aperte Enter. O Duolo cria um branch e um worktree e inicia o agente. Ou fale com o Duolo Bot, e ele inicia as tarefas por você.
3. **Revise** (`⌘⇧R`): um segundo agente revisa a alteração e você devolve os apontamentos. Depois abra Alterações para fazer o merge do branch ou criar um pull request.

Pela linha de comando:

```sh
cd ~/code/shop
duolo                                                     # abrir o Duolo com este repositório
duolo new "Exportar pedidos como CSV, filtrar por data"   # criar uma tarefa sem abrir o app
duolo new --issue 123                                     # criar uma tarefa a partir da issue #123 do GitHub ou GitLab
duolo new --repo api --repo web "Renomear userId"         # uma tarefa em dois repositórios
duolo new --no-project "Converter estes CSVs em JSON"     # uma tarefa rápida, sem projeto nem git
duolo review 3 -r codex                                   # pedir ao Codex para revisar a tarefa 3
duolo handoff 3 --to gemini --fork                        # o Gemini tenta numa nova tarefa; a tarefa 3 continua
duolo pr 3                                                # fazer push do branch da tarefa 3 e abrir um pull request
duolo tui                                                 # interface de terminal, prática via SSH
duolo serve --web                                         # usar o Duolo no navegador, do seu próprio servidor
```

## Comunidade

- **No app.** O botão com ícone de pessoas no topo da barra lateral abre a comunidade do Duolo ao lado das suas tarefas. Relate bugs, peça recursos e tire dúvidas ali mesmo, sem sair do trabalho.
- **Grupo no WeChat** (em chinês). Para testar as novas versões primeiro e decidir o que vem a seguir, escaneie o código com o WeChat. O código do grupo vale sete dias; se este tiver expirado, você nos encontra na comunidade dentro do app.
- **GitHub.** As [issues](https://github.com/OtterMind/duolo/issues) também são lidas.

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="QR code do grupo do Duolo no WeChat"></p>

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

[MIT](LICENSE). Claude e Claude Code são marcas da Anthropic, e Codex é uma marca da OpenAI. O Duolo é um projeto independente e não tem vínculo com nenhuma dessas empresas, nem com o Orca.
