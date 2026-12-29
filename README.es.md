<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Todos los agentes de programación de tu ordenador, dirigidos desde un solo lugar.</b><br>Cualquier agente CLI y cualquier agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot y el resto, uno al lado del otro, con las suscripciones que ya pagas.<br>Uno escribe, otro revisa, y Duolo Bot mantiene en marcha cada tarea.<br>Rust nativo, no Electron: una séptima parte del tamaño o menos, un tercio de la memoria y la mitad de la CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versión" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licencia: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=es">Sitio web</a> · <a href="#instalación">Instalación</a> · <a href="#por-qué-duolo">Por qué Duolo</a> · <a href="#duolo-frente-a-orca">Duolo frente a Orca</a> · <a href="docs/guide.md">Guía (en inglés)</a> · <a href="#comunidad">Comunidad</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <b>Español</b> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="server/site/shots/desktop.webp" width="900" alt="La ventana completa de Duolo: cuatro tareas una al lado de otra, Claude Code escribiendo, Codex esperando tu aprobación, el cambio de Gemini CLI en revisión y una revisión de Claude Code que encontró dos problemas"></p>

<p align="center">
  <img src="server/site/shots/phone-bot.webp" height="420" alt="Duolo Bot en iPhone: dices qué hacer y te dice qué te está esperando">
  &nbsp;&nbsp;
  <img src="server/site/shots/phone-tasks.webp" height="420" alt="Duolo en iPhone: las tareas de todos los proyectos, dos de ellas esperándote">
</p>

Duolo es una aplicación de escritorio para ejecutar agentes de programación en paralelo. Cada tarea tiene su propia rama de git y su propio worktree, con la CLI real del agente dentro. Un segundo modelo revisa el trabajo, y un solo bot puede encargarse de todo por ti. Todo se ejecuta en tu propio ordenador o servidor, con tus propias cuentas. macOS, Windows y Linux, además de aplicaciones para [iPhone](https://apps.apple.com/es/app/duolo/id6839929556) y [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Principios de diseño

- **Fácil de usar, no simple por dentro.** Tres paneles: las tareas, el agente, su revisión y sus cambios. Sin recorridos guiados ni ventanas emergentes que cerrar. El trabajo se esconde detrás de un botón: los avisos de confianza y actualización, respondidos de antemano; el estado, informado por los propios agentes; fusiones que no pueden perder tu trabajo; la siguiente cuenta cuando una se agota.
- **Un núcleo pequeño, el resto plugins.** El núcleo conoce tareas, agentes, terminales y git. Bases de datos, la comunidad, issues de GitHub, notificaciones, consumo de tokens y temas son plugins sobre la misma API que los de cualquiera, y desactivar uno lo quita por completo. Un agente es una declaración, así que uno nuevo no requiere cambiar el núcleo.
- **Los agentes, como un equipo.** Uno escribe, otro revisa, un tercero toma el relevo a mitad de camino, y Duolo Bot reparte el trabajo y hace el seguimiento.
- **Tú sigues al mando.** Los agentes se ejecutan como sus CLI reales, donde puedes verlos y tomar el control. Fusionar, hacer push, los pull requests, las escrituras en bases de datos y las limpiezas esperan por ti, y eso lo impone el código.

## Por qué Duolo

### Todos tus agentes, en un solo lugar

- **Cualquier agente CLI y cualquier agente ACP, el de verdad.** Incluye 45: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp y más. Cualquier otro agente de línea de comandos se añade en Ajustes → Agentes con su comando, o con [un solo archivo](docs/agents.md). Cualquier agente que hable el [Agent Client Protocol](https://agentclientprotocol.com) se añade ahí también, con su comando o con un clic desde el ACP Registry. Cada uno se ejecuta tal cual es, en su propio terminal o en una vista de chat de la misma sesión, con el modelo que elijas para la tarea.
- **Todas las tareas, una al lado de otra.** Cada tarea tiene su rama y su worktree, así que los agentes nunca se pisan entre sí ni tocan tu copia de trabajo. Mira hasta seis a la vez.
- **Tareas a la medida del trabajo.** Una tarea puede cambiar varios repositorios a la vez, todos en la misma rama, y fusionar o abrir pull requests los cubre a todos. Una tarea rápida no necesita proyecto ni git: tiene su propia carpeta vacía, y más adelante puedes conservarla como proyecto.
- **Retoma donde lo dejaste.** Importa una sesión que empezaste fuera de Duolo, desde cualquier agente instalado y cualquier carpeta, y continúa en su sitio, con su propio historial.
- **Una fila te dice quién te necesita.** Los agentes informan de su propio estado, así que Duolo no tiene que adivinarlo por la pantalla. La fila de cada tarea dice en curso, esperándote, terminada o con error, y `⌥↓` salta a la siguiente que te necesita. Los agentes arrancan sin detenerse en avisos de confianza o de actualización.
- **Varios agentes en una tarea.** Claude escribe, Codex revisa y Gemini toma el relevo a mitad de camino. También puedes bifurcar una tarea para que dos agentes la intenten en paralelo. Vuelve atrás y cada agente retoma su propia conversación.
- **Contrólalo desde cualquier parte.** Desde tu mesa, tu móvil, un navegador, por voz, desde la línea de comandos `duolo` o desde una interfaz de terminal por SSH. Todos trabajan con las mismas tareas.

### Uno escribe, otro revisa

No tienes que leer cada diff tú mismo. Cualquier agente puede revisar el trabajo de otro en una copia desechable que incluye los cambios sin confirmar. Los hallazgos vienen numerados, de P0 (se rompe al fusionar) a P2, y vuelven al autor con un clic. El autor responde a cada uno: corregido, o no se cambia y por qué. Tú decides los que rechazó. La siguiente ronda comprueba las correcciones y lo que ha cambiado desde entonces, sin reabrir lo ya resuelto. Cuando estés conforme, fusiona o abre un pull request desde la misma ventana.

### Un solo bot para todas tus tareas

Fijado en lo alto de la barra lateral, Duolo Bot es donde empiezas. Dile lo que quieres, en todos tus proyectos. Divide el trabajo en tareas, manteniendo los pasos dependientes en una misma tarea, elige los agentes, los pone en marcha y te dice en una línea quién recibió qué. Después hace el seguimiento: se programa recordatorios, revisa las tareas cuando se detienen y solo vuelve a ti cuando hace falta una decisión. Los planes grandes esperan tu aprobación. Fusionar, hacer push, abrir pull requests e instalar plugins siempre la esperan, y esa regla la impone el código, no se deja en manos del bot. Funciona con el agente que elijas, recuerda cómo te gusta trabajar en un `memory.md` que puedes editar, y en tu móvil es la primera pantalla que ves.

### En tu propio servidor, desde cualquier navegador

Los agentes no tienen por qué ejecutarse en tu portátil. Añade un servidor Linux al que llegues por SSH y sus proyectos, agentes y terminales aparecen en la aplicación de escritorio junto a los locales. Cierra el portátil y siguen trabajando. O ejecuta `duolo serve --web` en el servidor, directamente o con [Docker Compose](docker/compose.yml), y abre Duolo en cualquier navegador, sin instalar nada donde estés: crea tareas, habla con los agentes, revisa, fusiona y abre pull requests. La aplicación de escritorio y el navegador muestran las mismas tareas. Es tu propia copia, solo para ti, y únicamente se puede acceder a ella desde el propio servidor hasta que abras un camino por SSH, Tailscale o HTTPS.

### Tan ligero que puedes dejarlo abierto

Duolo es un núcleo de Rust en un envoltorio de Tauri que usa la WebView del propio sistema, y sus aplicaciones móviles son Swift y Kotlin nativos. Eso lo hace una fracción del tamaño de las herramientas hechas con Electron y React Native: 33 MB de descarga en Mac y 12 MB en Windows, 10,5 MB en iPhone y 4,5 MB en Android. Con diez tareas de Claude Code abiertas usa entre 160 y 370 MB de memoria, de un tercio a un sexto de lo que usa Orca para las mismas tareas, y más o menos la mitad de su CPU. Las tareas inactivas apenas cuestan. Cuando la ventana está oculta, sus animaciones, temporizadores y actualizaciones de pantalla se detienen, y los cambios de una tarea solo se vuelven a contar cuando algo ha podido cambiarlos, así que la CPU y la GPU quedan para tus agentes. Las comprobaciones en segundo plano, como encontrar carpetas de tareas cuyos resultados de compilación ocupan disco, son código normal y no gastan tokens.

### Y más

- **GitHub y GitLab, del issue a la fusión.** Empieza una tarea desde un issue o desde una pull request o merge request abierta. Sigue sus comprobaciones y comentarios junto a la tarea, envía al agente los fallos y las observaciones, y fusiona cuando esté lista. También funciona con GitLab autoalojado.
- **Cambia de rumbo a mitad de camino.** En la vista de chat puedes seguir escribiendo mientras el agente trabaja; Claude Code y Codex lo leen al momento. Con esos dos también puedes volver a un mensaje anterior y devolver los archivos a ese punto.
- **Voz que conoce tu código.** Pulsa `⌥Space` y habla. El reconocimiento conoce los nombres de archivo y los identificadores de la tarea, y une los nombres dichos por partes («use state» → `useState`). También funciona en tu móvil.
- **Señala al agente exactamente lo que quieres decir.** Escribe `@` en el chat, o pulsa `⌘⇧U` en el terminal, para adjuntar un archivo, los cambios de la tarea, una rama, una tabla o las filas que elegiste de una consulta. El agente recibe lo que elegiste, como datos, y no se envía nada hasta que lo envías tú.
- **Agentes que pueden leer tu base de datos.** Añade a un proyecto una conexión a cualquiera de 20 bases de datos (SQLite, PostgreSQL, MySQL, SQL Server, Oracle, Db2, ClickHouse, DuckDB, TiDB, Dameng y más), a través de un host de salto SSH si hace falta, y decide por tarea: solo lectura, confirmar cada escritura, o lectura y escritura. El agente pregunta cuando necesita más, y junto a la tarea ves cada consulta que ejecutó, con los resultados como tabla o gráfico. Las contraseñas se guardan en el almacén de credenciales del sistema.
- **Archivos y notas junto a la tarea.** Abre, edita y busca en archivos con resaltado de sintaxis, previsualiza Markdown y HTML, y guarda notas que puedes pasar a un agente.
- **Plugins.** Instálalos desde el catálogo, o pide a Duolo Bot que te haga uno. Un plugin que ejecuta código permanece desactivado hasta que aceptes lo que puede hacer.
- **No se detiene en el límite de uso.** Inicia sesión con varias cuentas de Claude o ChatGPT. Cuando una se agota, la tarea pasa a la siguiente y continúa la misma conversación.
- **Mira adónde van los tokens.** Una página muestra los tokens que usaron tus agentes en un día, una semana o hasta 90 días, por agente y modelo, incluidas las sesiones ejecutadas fuera de Duolo.
- **No se pierde nada.** Al cerrar una tarea, primero se confirman sus cambios pendientes en su rama. Una fusión nunca toca tu propia copia de trabajo si eso pudiera hacerte perder algo.
- **Tu móvil, con cifrado de extremo a extremo.** Sigue las tareas, responde a los agentes, crea tareas nuevas, fusiona o abre un pull request, y abre la página de tu servidor de desarrollo. Ve el terminal de cualquier agente tal como está en tu ordenador y escribe en él. El servidor de Duolo solo retransmite mensajes que no puede leer.
- **Automatizaciones.** Ejecuta cosas según un calendario. También puedes decirle a un agente «cada día laborable a las 9, …».
- **14 idiomas** en la aplicación, la línea de comandos, la interfaz de terminal y las aplicaciones móviles.

Todas las funciones, atajos y ajustes están en la [Guía](docs/guide.md) (en inglés).

## Duolo frente a Orca

**Todo lo que haces con Orca, con una octava parte de la descarga, un tercio de la memoria y la mitad de la CPU, y con revisión, relevo y un bot de serie.**

Ambos ejecutan las CLI reales de los agentes con tus propias suscripciones, un worktree de git por tarea, con diff, fusión, pull requests, aplicación móvil, automatizaciones y vistas de terminal y de chat. Duolo puede usar las cuentas con las que ya has iniciado sesión en Orca, así que puedes tener ambos instalados mientras lo pruebas.

### Tamaño y velocidad

| | Duolo | Orca |
|---|---|---|
| Hecho con | Rust y la WebView del sistema | Electron |
| Descarga, macOS / Windows | **33 MB / 12 MB** | 262 MB / 208 MB |
| Instalado en un Mac | **75 MB** | 650 MB |
| Aplicación móvil, iPhone / Android | **10,5 MB / 4,5 MB**, Swift y Kotlin nativos | 37,6 MB / 127 MB, React Native |
| Memoria, 10–16 tareas | **160–370 MB** | 940–1060 MB |
| CPU, tareas inactivas / tres agentes trabajando | **1,3 % / 3,5 %** | 2,6 % / 9,9 % |
| Desde el arranque hasta ver tus tareas | **1,0 s** | 1,6 s |

Una aplicación Electron lleva su propio Chromium y su propio Node.js; la ventana de Duolo usa la WebView que el sistema ya tiene. Además, no hace nada mientras nada cambia: la ventana se actualiza cuando un agente escribe o cambia el estado de una tarea, y todo se detiene cuando la ventana está oculta.

### Qué cambia

| | Duolo | Orca |
|---|---|---|
| Un segundo modelo revisa y los hallazgos vuelven con un clic | ✓ por rondas, hasta resolverlo | Tú revisas el diff |
| Pasar una tarea a otro agente a mitad de camino, con la conversación | ✓ | – |
| Siguiente cuenta al llegar al límite de uso, misma conversación | ✓ automático | Cambias tú de cuenta |
| Un bot que gestiona tareas de todos tus proyectos | ✓ hace seguimiento y pregunta antes de que algo salga de tu ordenador | Un agente orquestador reparte un trabajo entre otros |
| Agentes que consultan tu base de datos, con permisos por tarea | ✓ | – |
| Revisión diaria de carpetas de tareas que desperdician disco | ✓ sin gastar tokens | – |
| Entrada de voz que conoce los identificadores de la tarea | ✓ automática | Dictado con un vocabulario que mantienes tú |
| Interfaz de terminal por SSH | ✓ | – |
| Agentes en máquinas remotas | ✓ servidores SSH | ✓ hosts SSH, servidor remoto, VM en la nube |
| En un navegador, desde tu propio servidor | ✓ instalado o con Docker Compose | ✓ `orca serve` |
| Bots en Slack, GitHub y Linear | – | ✓ |

Medido en un Mac con Apple silicon con [scripts/measure-resources.py](scripts/measure-resources.py): Duolo 0.2.34 frente a Orca 1.4.301, cada uno con diez tareas de Claude Code, contando los procesos propios de la aplicación y los comandos git que ejecuta, no los agentes. Los tamaños de descarga son de Duolo 0.2.30 y Orca 1.4.309; los tamaños móviles son el del App Store y el del APK universal. Las funciones de Orca se tomaron de su README y su sitio web en diciembre de 2026; «–» significa que no lo encontramos ahí.

## Instalación

**macOS y Linux**, en un terminal:

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh
```

**Homebrew** (macOS):

```sh
brew install --cask ottermind/duolo/duolo
```

**Windows**, en PowerShell:

```powershell
irm https://duolo.ottermind.cn/install.ps1 | iex
```

El script elige la compilación para tu sistema, la verifica, instala la aplicación y pone el comando `duolo` en tu PATH. También puedes descargar un paquete (`.dmg`, `.exe`, `.msi`, `.AppImage`, `.deb`, `.rpm`) de la [última versión](https://github.com/OtterMind/duolo/releases/latest). Duolo se actualiza solo.

**Móvil:** escanea el código QR de descarga en Ajustes → Móvil en tu ordenador, o descarga Duolo del [App Store](https://apps.apple.com/es/app/duolo/id6839929556) o de [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (o el `.apk` de la última versión). Después vincúlalo con el código QR del mismo lugar.

**En un servidor Linux, para usarlo desde un navegador:**

```sh
curl -fsSL https://duolo.ottermind.cn/install.sh | sh -s -- --cli-only
duolo serve --web   # sigue en marcha hasta que lo pares
duolo web link      # en otra terminal: muestra un enlace que inicia sesión en un navegador
```

Escucha en `127.0.0.1:7420` del servidor. Cómo acceder desde otro lugar, systemd y Docker están en la [Guía](docs/guide.md#duolo-in-a-browser) (en inglés).

También necesitas git y al menos una CLI de agente. Duolo puede instalar Claude Code y Codex por ti e iniciar sesión con tu cuenta de Claude o ChatGPT. Las opciones de instalación, todos los paquetes, una instalación solo de línea de comandos para servidores y la compilación desde el código fuente están en la [Guía](docs/guide.md#install) (en inglés).

## Inicio rápido

1. **Añade un proyecto** (`⌘O`): abre una carpeta, clona uno o varios repositorios desde GitHub o GitLab o elige un repositorio que Duolo encontró en tu ordenador. Para algo puntual sin proyecto, pulsa `⌘⌥N` para crear una tarea rápida.
2. **Describe la tarea** (`⌘N`): escribe o di lo que quieres y pulsa Intro. Duolo crea una rama y un worktree y arranca el agente. O díselo a Duolo Bot, y él pone en marcha las tareas por ti.
3. **Revisa** (`⌘⇧R`): un segundo agente revisa el cambio y tú le devuelves sus hallazgos. Luego abre Cambios para fusionar la rama o crear un pull request.

Desde la línea de comandos:

```sh
cd ~/code/shop
duolo                                                      # abrir Duolo con este repositorio
duolo new "Exportar pedidos como CSV, filtrar por fecha"   # crear una tarea sin abrir la aplicación
duolo new --issue 123                                      # crear una tarea a partir del issue #123 de GitHub o GitLab
duolo new --repo api --repo web "Renombrar userId"         # una tarea en dos repositorios
duolo new --no-project "Convertir estos CSV a JSON"        # una tarea rápida, sin proyecto ni git
duolo review 3 -r codex                                    # que Codex revise la tarea 3
duolo handoff 3 --to gemini --fork                         # Gemini lo intenta en una tarea nueva; la tarea 3 sigue
duolo pr 3                                                 # hacer push de la rama de la tarea 3 y abrir un pull request
duolo tui                                                  # interfaz de terminal, útil por SSH
duolo serve --web                                          # usar Duolo en un navegador, desde tu propio servidor
```

## Comunidad

- **En la aplicación.** El botón con el icono de personas en la parte superior de la barra lateral abre la comunidad de Duolo junto a tus tareas. Informa de errores, pide funciones y obtén respuestas allí, sin salir de tu trabajo.
- **Grupo de WeChat** (en chino). Para probar antes que nadie las nuevas versiones y decidir qué viene después, escanea el código con WeChat. Un código de grupo dura siete días; si este ha caducado, nos encontrarás en la comunidad de la aplicación.
- **GitHub.** También leemos los [issues](https://github.com/OtterMind/duolo/issues).

<p align="center"><img src="docs/images/wechat-group.png" width="280" alt="Código QR del grupo de WeChat de Duolo"></p>

## Contribuir

Los issues y pull requests son bienvenidos. La organización del código está en [docs/architecture.md](docs/architecture.md) (en chino). Antes de enviar, ejecuta:

```sh
(cd app && pnpm build)          # comprobación de tipos y de archivos de idioma
(cd app && pnpm test)           # las pruebas de maquetación se ejecutan en WebKit: pnpm exec playwright install webkit, una vez
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
(cd server && pnpm check && pnpm test)   # si cambiaste el servidor; ejecuta antes docker compose up -d
```

Las convenciones están en [AGENTS.md](AGENTS.md): todo texto visible para el usuario debe existir en los 14 idiomas, y la aplicación de escritorio debe funcionar en los tres sistemas.

## Licencia

[MIT](LICENSE). Claude y Claude Code son marcas registradas de Anthropic, y Codex es una marca registrada de OpenAI. Duolo es un proyecto independiente y no está afiliado a ninguna de esas empresas, ni a Orca.
