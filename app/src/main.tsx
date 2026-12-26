// First: built-ins older WebKit lacks, before any code that may call them.
import "./lib/compat";
import React from "react";
import ReactDOM from "react-dom/client";
// 字体参考 Warp：界面用 Roboto，终端和代码用 Hack，都随应用打包，三个系统看起来一样。
import "@fontsource-variable/roboto";
import "hack-font/build/web/hack.css";
// Stylesheets apply in the order they load: the terminal's, then Duolo's, which restyles it, then each plugin
// window's (`loadPluginWindows`), so a plugin's rule wins a tie with a global one.
import "@xterm/xterm/css/xterm.css";
import "./styles.css";

import { listen } from "@tauri-apps/api/event";
import { api } from "./lib/api";

import { App } from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { loadPluginWindows } from "./components/PluginGuard";
import { I18nProvider, loadInitialLocale } from "./i18n";
import { reportError } from "./lib/errorReport";
import { parkFocusOffInput } from "./lib/focus";
import { onVisibility } from "./lib/visibility";
import { isMac } from "./lib/platform";
import { followHostAgents, loadPlugins } from "./lib/plugins";
import { listenForSounds } from "./lib/sounds";
import { loadBundledPlugins } from "./lib/bundledPlugins";
import { loadVoiceSwitch } from "./lib/voiceSwitch";
import { loadAccountPlugins } from "./lib/accountPlugins";
import { applyCachedTheme, loadAppearance } from "./lib/theme";

// Last run's theme first, so the window doesn't show the default dark colors before the real theme loads.
applyCachedTheme();

// 样式里按系统区分的地方（标题栏留白等）用 .mac / .pc。
document.documentElement.classList.add(isMac ? "mac" : "pc");
if (isMac) parkFocusOffInput();
onVisibility((visible) => {
  document.documentElement.toggleAttribute("data-page-hidden", !visible);
  api.pageVisible(visible);
});

// Errors nothing caught go to the backend's log.
const report = api.log;
window.addEventListener("error", (e) => reportError("uncaught", e.error, `${e.message} @ ${e.filename}:${e.lineno}`));
window.addEventListener("unhandledrejection", (e) => reportError("unhandled", e.reason, `unhandled: ${String(e.reason)}`));

// The terminal measures its cells by the glyphs, so the fonts load before one is created; the agents' icons too, so
// their initials don't flash first. The theme is applied before the first render too, so a light theme doesn't flash
// dark. Not awaited at the top level: the plugins' chunks import from this one, and would wait for it forever.
async function start() {
  await Promise.allSettled([
    ...["13px Hack", "bold 13px Hack"].map((font) => document.fonts.load(font)),
    loadPlugins(),
    loadAccountPlugins(),
    loadBundledPlugins(),
    loadVoiceSwitch(),
    listen("plugins-changed", () => void loadAppearance().catch((err) => report(String(err)))).then(loadAppearance),
    loadInitialLocale(),
    loadPluginWindows(),
  ]);

  listenForSounds();
  followHostAgents();

  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <I18nProvider>
        <ErrorBoundary scope="window">
          <App />
        </ErrorBoundary>
      </I18nProvider>
    </React.StrictMode>,
  );
}

void start();
