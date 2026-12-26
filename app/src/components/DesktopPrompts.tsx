import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { useT } from "../i18n";
import { api, type DesktopPrompt } from "../lib/api";
import { Confirm } from "./Confirm";
import { PluginConsent } from "./PluginConsent";

function logPromptError(err: unknown) {
  const detail = err instanceof Error ? err.message : JSON.stringify(err);
  api.log(`desktop prompts: ${detail}`);
}

/** Stays mounted when Settings closes. Subscribe before peeking so a pairing or installation
 * that completes during startup, while hidden, or between two dialogs is picked up. */
export function DesktopPrompts({ blocked, onError }: { blocked: boolean; onError(err: unknown): void }) {
  const t = useT();
  const [prompt, setPrompt] = useState<DesktopPrompt | null>(null);
  const loginShown = useRef(false);
  useEffect(() => {
    if (blocked || prompt) return;
    let active = true;
    let latest = 0;
    const refresh = async () => {
      const request = ++latest;
      try {
        const next = await api.nextDesktopPrompt();
        if (active && latest === request && !(next?.kind === "login" && loginShown.current)) setPrompt(next);
      } catch (err) {
        if (active) logPromptError(err);
      }
    };
    const listeners = Promise.all(["desktop-prompts-changed", "plugins-changed", "window-shown"].map(
      (event) => listen(event, refresh).catch(logPromptError),
    ));
    void listeners.then(() => { if (active) void refresh(); });
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      void listeners.then((off) => off.forEach((stop) => stop?.()));
    };
  }, [blocked, prompt]);

  useEffect(() => {
    if (!blocked && prompt?.kind === "login" && !loginShown.current) {
      loginShown.current = true;
      void api.setLoginAsked().catch(logPromptError);
    }
  }, [blocked, prompt]);

  if (blocked || !prompt) return null;
  if (prompt.kind === "plugin") {
    const done = () => {
      void api.finishPluginConsent(prompt.plugin.id, prompt.plugin.fingerprint).then(() => setPrompt(null), onError);
    };
    return <PluginConsent plugin={prompt.plugin} node={prompt.node} onDone={done} onError={onError} />;
  }
  if (prompt.kind === "shareUsage") {
    // Closing it any way but "Share" is a no: it isn't asked again.
    let share = false;
    const answer = () => {
      void api.setShareUsage(share).catch(onError).finally(() => setPrompt(null));
    };
    return <Confirm spec={{
      title: t("stats.askTitle"), body: t("stats.askBody"), action: t("stats.askYes"), cancel: t("stats.askNo"),
      run: async () => { share = true; },
    }} onDone={answer} onError={onError} />;
  }
  return <Confirm spec={{
    title: t("phone.loginTitle"), body: t("phone.loginBody"), action: t("phone.loginAction"),
    run: () => api.setLaunchAtLogin(true),
  }} onDone={() => setPrompt(null)} onError={onError} />;
}
