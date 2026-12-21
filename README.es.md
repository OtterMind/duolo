<p align="center"><img src="crates/duolo-app/icons/128x128@2x.png" width="96" height="96" alt=""></p>

<h1 align="center">Duolo</h1>

<p align="center"><b>Todos los agentes de programación de tu ordenador, dirigidos desde un solo lugar.</b><br>Cualquier agente CLI y cualquier agente ACP: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot y el resto, uno al lado del otro, con las suscripciones que ya pagas.<br>Uno escribe, otro revisa, y Duolo Bot mantiene en marcha cada tarea.<br>Rust nativo, no Electron: una séptima parte del tamaño o menos, un tercio de la memoria y la mitad de la CPU.</p>

<p align="center">
  <a href="https://github.com/OtterMind/duolo/releases/latest"><img alt="Versión" src="https://img.shields.io/github/v/release/OtterMind/duolo"></a>
  <a href="https://github.com/OtterMind/duolo/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/OtterMind/duolo/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licencia: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center"><a href="https://duolo.ottermind.cn/?lang=es">Sitio web</a> · <a href="#instalación">Instalación</a> · <a href="#por-qué-duolo">Por qué Duolo</a> · <a href="#duolo-frente-a-orca-y-t3-code">Duolo frente a Orca y T3 Code</a> · <a href="docs/guide.md">Guía (en inglés)</a></p>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <b>Español</b> · <a href="README.fr.md">Français</a> · <a href="README.de.md">Deutsch</a> · <a href="README.pt-BR.md">Português (Brasil)</a> · <a href="README.ru.md">Русский</a> · <a href="README.it.md">Italiano</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.vi.md">Tiếng Việt</a> · <a href="README.id.md">Bahasa Indonesia</a></p>

<p align="center"><img src="docs/images/duolo.png" width="900" alt="Duolo: las tareas con su estado en la barra lateral, Claude Code en el panel principal y una revisión de Codex de sus cambios"></p>

Duolo es una aplicación de escritorio para ejecutar agentes de programación en paralelo. Cada tarea tiene su propia rama de git y su propio worktree, con la CLI real del agente dentro. Un segundo modelo revisa el trabajo, y un solo bot puede encargarse de todo por ti. Todo se ejecuta en tu ordenador con tus propias cuentas. macOS, Windows y Linux, además de aplicaciones para [iPhone](https://apps.apple.com/es/app/duolo/id6839929556) y [Android](https://play.google.com/store/apps/details?id=io.duolo.app).

## Por qué Duolo

### Todos tus agentes, en un solo lugar

- **Cualquier agente CLI y cualquier agente ACP, el de verdad.** Incluye 43: Claude Code, Codex, Gemini CLI, Cursor, GitHub Copilot, OpenCode, Grok, Qwen Code, Kimi Code, Droid, Kiro, Aider, Amp y más. Cualquier otro agente de línea de comandos se añade en Ajustes → Agentes con su comando, o con [un solo archivo](docs/agents.md). Cualquier agente que hable el [Agent Client Protocol](https://agentclientprotocol.com) se añade ahí también, con su comando o con un clic desde el ACP Registry. Cada uno se ejecuta tal cual es, en su propio terminal o en una vista de chat de la misma sesión.
- **Todas las tareas, una al lado de otra.** Cada tarea tiene su rama y su worktree, así que los agentes nunca se pisan entre sí ni tocan tu copia de trabajo. Mira hasta seis a la vez.
- **Una fila te dice quién te necesita.** Los agentes informan de su propio estado, así que Duolo no tiene que adivinarlo por la pantalla. La fila de cada tarea dice en curso, esperándote, terminada o con error, y `⌥↓` salta a la siguiente que te necesita. Los agentes arrancan sin detenerse en avisos de confianza o de actualización.
- **Varios agentes en una tarea.** Claude escribe, Codex revisa y Gemini toma el relevo a mitad de camino. También puedes bifurcar una tarea para que dos agentes la intenten en paralelo. Vuelve atrás y cada agente retoma su propia conversación.
- **Contrólalo desde cualquier parte.** Desde tu mesa, tu móvil, por voz, desde la línea de comandos `duolo` o desde una interfaz de terminal por SSH. Todos trabajan con las mismas tareas.

### Uno escribe, otro revisa

No tienes que leer cada diff tú mismo. Cualquier agente puede revisar el trabajo de otro en una copia desechable que incluye los cambios sin confirmar. Los hallazgos vienen numerados, de P0 (se rompe al fusionar) a P2, y vuelven al autor con un clic. El autor responde a cada uno: corregido, o no se cambia y por qué. Tú decides los que rechazó. La siguiente ronda comprueba las correcciones y lo que ha cambiado desde entonces, sin reabrir lo ya resuelto. Cuando estés conforme, fusiona o abre un pull request desde la misma ventana.

### Un solo bot para todas tus tareas

Fijado en lo alto de la barra lateral, Duolo Bot es donde empiezas. Dile lo que quieres, en todos tus proyectos. Divide el trabajo en tareas, manteniendo los pasos dependientes en una misma tarea, elige los agentes, los pone en marcha y te dice en una línea quién recibió qué. Después hace el seguimiento: se programa recordatorios, revisa las tareas cuando se detienen y solo vuelve a ti cuando hace falta una decisión. Los planes grandes esperan tu aprobación. Fusionar, hacer push, abrir pull requests e instalar plugins siempre la esperan, y esa regla la impone el código, no se deja en manos del bot. Recuerda cómo te gusta trabajar en un `memory.md` que puedes editar, y en tu móvil es la primera pantalla que ves.

### Tan ligero que puedes dejarlo abierto

Duolo es un núcleo de Rust en un envoltorio de Tauri que usa la WebView del propio sistema, y sus aplicaciones móviles son Swift y Kotlin nativos. Eso lo hace una fracción del tamaño de las herramientas hechas con Electron y React Native: 33 MB de descarga en Mac y 12 MB en Windows, 10,5 MB en iPhone y 4,5 MB en Android. Con diez tareas de Claude Code abiertas usa entre 160 y 370 MB de memoria, de un tercio a un sexto de lo que usa Orca para las mismas tareas, y más o menos la mitad de su CPU. Las tareas inactivas apenas cuestan. Cuando la ventana está oculta, sus animaciones, temporizadores y actualizaciones de pantalla se detienen, y los cambios de una tarea solo se vuelven a contar cuando algo ha podido cambiarlos, así que la CPU y la GPU quedan para tus agentes. Las comprobaciones en segundo plano, como encontrar carpetas de tareas cuyos resultados de compilación ocupan disco, son código normal y no gastan tokens.

### Y más

- **Voz que conoce tu código.** Pulsa `⌥Space` y habla. El reconocimiento conoce los nombres de archivo y los identificadores de la tarea, y une los nombres dichos por partes («use state» → `useState`). También funciona en tu móvil.
- **No se detiene en el límite de uso.** Inicia sesión con varias cuentas de Claude o ChatGPT. Cuando una se agota, la tarea pasa a la siguiente y continúa la misma conversación.
- **No se pierde nada.** Al cerrar una tarea, primero se confirman sus cambios pendientes en su rama. Una fusión nunca toca tu propia copia de trabajo si eso pudiera hacerte perder algo.
- **Tu móvil, con cifrado de extremo a extremo.** Sigue las tareas, responde a los agentes, crea tareas nuevas y abre la página de tu servidor de desarrollo. El servidor de Duolo solo retransmite mensajes que no puede leer.
- **Automatizaciones.** Ejecuta cosas según un calendario. También puedes decirle a un agente «cada día laborable a las 9, …».
- **14 idiomas** en la aplicación, la línea de comandos, la interfaz de terminal y las aplicaciones móviles.

Todas las funciones, atajos y ajustes están en la [Guía](docs/guide.md) (en inglés).

## Duolo frente a Orca y T3 Code

[Orca](https://github.com/stablyai/orca) y [T3 Code](https://github.com/pingdotgg/t3code) son buenas herramientas de código abierto, y cambiar cuesta poco. Las tres ejecutan las CLI reales de los agentes con tus propias suscripciones, en worktrees de git, con una aplicación móvil. Duolo puede usar las cuentas con las que ya has iniciado sesión en Orca, y puedes tener ambas instaladas mientras lo pruebas. Donde Duolo va por delante: ocupa una fracción de su tamaño, usa un tercio de la memoria y la mitad de la CPU, y se encarga de más trabajo alrededor de los agentes.

### Una fracción del tamaño

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| Descarga, macOS | **33 MB** | 262 MB (8×) | 249 MB (7,5×) |
| Descarga, Windows | **12 MB** | 208 MB (17×) | 415 MB (34×) |
| Instalado en un Mac | **75 MB** | 650 MB (9×) | 636 MB (8,5×) |
| Aplicación para iPhone | **10,5 MB** | 37,6 MB (3,6×) | 126,7 MB (12×) |
| Aplicación para Android | **4,5 MB** | 127 MB (28×) | 148 MB (33×) |
| Aplicación de escritorio hecha con | Rust y la WebView del sistema | Electron | Electron |
| Aplicación móvil hecha con | Swift y Kotlin nativos | React Native | React Native |

Por qué hay tanta diferencia: una aplicación Electron lleva su propia copia de Chromium y Node.js y ejecuta su ventana dentro de ellos. El núcleo de Duolo es Rust, y su ventana usa la WebView que el sistema ya tiene (WebKit en macOS y Linux, WebView2 en Windows). En el móvil, una aplicación React Native lleva un motor de JavaScript, el entorno de ejecución de React Native y sus módulos nativos, y en Android una copia de las partes nativas para cada uno de cuatro tipos de CPU; las aplicaciones de Duolo son Swift y Kotlin sin más.

### Menos memoria y CPU mientras funciona

Frente a Orca en el mismo Mac, con las mismas tareas de Claude Code (no hemos medido T3 Code):

| | Duolo | Orca |
|---|---|---|
| Memoria, 10–16 tareas | **160–370 MB** | 940–1060 MB (3–6×) |
| CPU, tareas inactivas, de media | **1,3 %** | 2,6 % (2×) |
| CPU, tres agentes trabajando | **3,5 %** | 9,9 % (2,8×) |
| GPU, tareas inactivas | **0 %** | 0–1 % |
| Desde el arranque hasta ver tus tareas | **1,0 s** | 1,6 s |

Duolo se queda en silencio mientras nada cambia: actualiza la ventana cuando un agente escribe o cambia el estado de una tarea, no a un ritmo fijo, y vuelve a contar los cambios de una tarea solo cuando algo ha podido cambiarlos.

### Lo mismo de base, y más encima

| | Duolo | Orca | T3 Code |
|---|---|---|---|
| **Lo básico** | | | |
| Las CLI reales de los agentes, con tus propias suscripciones | ✓ | ✓ | ✓ |
| Un worktree de git por tarea, tareas en paralelo | ✓ | ✓ | ✓ |
| Muchos agentes, y sitio para los tuyos | ✓ cualquier agente CLI y cualquier agente ACP (43 incluidos) | ✓ cualquier agente CLI | ✓ cualquier agente ACP |
| Diff, fusión y pull requests | ✓ | ✓ | ✓ |
| Aplicación móvil | ✓ nativa | ✓ | ✓ |
| **Donde Duolo hace más** | | | |
| Un segundo modelo revisa el cambio y los hallazgos vuelven con un clic | ✓ por rondas, hasta resolverlo | Tú revisas el diff y comentas líneas | Tú revisas el diff |
| Un bot que gestiona tareas de todos tus proyectos | ✓ hace seguimiento y pregunta antes de que algo salga de tu ordenador | Un agente orquestador reparte un trabajo entre otros | – |
| Entrada de voz que conoce los identificadores de la tarea | ✓ automática | Dictado con un vocabulario que mantienes tú | – |
| Pasar una tarea a otro agente a mitad de camino, con la conversación | ✓ en la misma carpeta, o bifurcada para ir en paralelo | – | ✓ cambiar de modelo en un hilo |
| Siguiente cuenta al llegar al límite de uso, misma conversación | ✓ | Seguimiento de uso y cambio de cuenta | – |
| Vistas de terminal y de chat de la misma sesión | ✓ | ✓ | – |
| Automatizaciones programadas | ✓ | ✓ | – |
| Interfaz de terminal y línea de comandos | ✓ | Línea de comandos | – |
| **Donde ellos hacen más** | | | |
| Agentes en máquinas remotas | – | Hosts SSH, servidor remoto, VM en la nube | Red local, Tailscale, T3 Connect |
| Bots en Slack, GitHub y Linear | – | ✓ | – |
| Cliente web | – | – | ✓ |

Los tamaños de descarga corresponden a Duolo 0.2.30 (una sola compilación para Mac con Apple silicon e Intel), Orca 1.4.309 y T3 Code 0.1.16 (compilaciones para Mac con Apple silicon). Los tamaños instalados son de Duolo 0.2.32, Orca 1.4.301 y T3 Code 0.1.16 en un Mac con Apple silicon. Memoria, CPU, GPU y arranque se midieron en un Mac con Apple silicon con [scripts/measure-resources.py](scripts/measure-resources.py), Duolo 0.2.34 frente a Orca 1.4.301, cada uno arrancado de cero con una carpeta de datos vacía y diez tareas de Claude Code que habían respondido a un mensaje. Cada cifra son 60 segundos de los procesos propios de la aplicación y de los comandos git que ejecuta, sin contar los agentes, con la ventana delante, tapada u oculta. La memoria de Duolo es de 160 MB sin ninguna tarea abierta y de 320–370 MB con el terminal de una tarea en pantalla (16 tareas); la de Orca se mantuvo en 940–1060 MB mostrara lo que mostrara su ventana. La CPU en reposo es la media de diez minutos de Duolo (0,3–0,5 % casi siempre, alrededor del 4 % en el minuto en que vuelve a contar los cambios) y cinco de Orca (1,3–2,2 % casi siempre, hasta el 6,7 %). «Trabajando» son tres agentes ejecutando cada uno un comando que imprime una línea por segundo, con las ventanas ocultas. El arranque es la mediana de cinco inicios; un agente arrancado entonces también espera a las variables de tu shell de inicio de sesión, como haría en un terminal. Los tamaños móviles son el del App Store y el del APK universal en GitHub (Google Play descarga solo la parte para tu móvil, que es más pequeña en las aplicaciones React Native). Las funciones se tomaron del README y el sitio web de cada proyecto en diciembre de 2026; «–» significa que no lo encontramos ahí. Avanzan rápido, así que consulta sus sitios para lo más reciente.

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

**Móvil:** descarga Duolo del [App Store](https://apps.apple.com/es/app/duolo/id6839929556) o de [Google Play](https://play.google.com/store/apps/details?id=io.duolo.app) (o el `.apk` de la última versión) y escanea el código QR de Ajustes → Móvil en tu ordenador.

También necesitas git y al menos una CLI de agente. Duolo puede instalar Claude Code y Codex por ti e iniciar sesión con tu cuenta de Claude o ChatGPT. Las opciones de instalación, todos los paquetes, una instalación solo de línea de comandos para servidores y la compilación desde el código fuente están en la [Guía](docs/guide.md#install) (en inglés).

## Inicio rápido

1. **Añade un proyecto** (`⌘O`): abre una carpeta, clona desde GitHub o elige un repositorio que Duolo encontró en tu ordenador.
2. **Describe la tarea** (`⌘N`): escribe o di lo que quieres y pulsa Intro. Duolo crea una rama y un worktree y arranca el agente. O díselo a Duolo Bot, y él pone en marcha las tareas por ti.
3. **Revisa** (`⌘⇧R`): un segundo agente revisa el cambio y tú le devuelves sus hallazgos. Luego abre Cambios para fusionar la rama o crear un pull request.

Desde la línea de comandos:

```sh
cd ~/code/shop
duolo                                                      # abrir Duolo con este repositorio
duolo new "Exportar pedidos como CSV, filtrar por fecha"   # crear una tarea sin abrir la aplicación
duolo new --issue 123                                      # crear una tarea a partir del issue #123 de GitHub
duolo review 3 -r codex                                    # que Codex revise la tarea 3
duolo handoff 3 --to gemini --fork                         # Gemini lo intenta en una tarea nueva; la tarea 3 sigue
duolo pr 3                                                 # hacer push de la rama de la tarea 3 y abrir un pull request
duolo tui                                                  # interfaz de terminal, útil por SSH
```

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

[MIT](LICENSE). Claude y Claude Code son marcas registradas de Anthropic, y Codex es una marca registrada de OpenAI. Duolo es un proyecto independiente y no está afiliado a ninguna de esas empresas, ni a Orca ni a T3 Code.
