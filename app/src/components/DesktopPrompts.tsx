import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { useT } from "../i18n";
import { api, type DesktopPrompt } from "../lib/api";
import { Confirm } from "./Confirm";
import { PluginConsent } from "./PluginConsent";

/** Stays mounted when Settings closes. Subscribe before peeking so a pairing or installation
 * that completes during startup, while hidden, or between two dialogs is picked up. */
export function DesktopPrompts({ onError }: { onError(err: unknown): void }) {
  const t = useT();
  const [prompt, setPrompt] = useState<DesktopPrompt | null>(null);
  const loginShown = useRef(false);
  useEffect(() => {
    if (prompt) return;
    let active = true;
    let latest = 0;
    const refresh = async () => {
      const request = ++latest;
      try {
        const next = await api.nextDesktopPrompt();
        if (active && latest === request && !(next?.kind === "login" && loginShown.current)) setPrompt(next);
      } catch (err) {
        if (active) onError(err);
      }
    };
    const listeners = Promise.all(["desktop-prompts-changed", "plugins-changed", "window-shown"].map((event) => listen(event, refresh)));
    void listeners.then(() => { if (active) void refresh(); }, onError);
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      void listeners.then((off) => off.forEach((stop) => stop()), onError);
    };
  }, [prompt, onError]);

  useEffect(() => {
    if (prompt?.kind === "login" && !loginShown.current) {
      loginShown.current = true;
      void api.setLoginAsked().catch(onError);
    }
  }, [prompt, onError]);

  if (!prompt) return null;
  if (prompt.kind === "plugin") {
    const done = () => {
      void api.finishPluginConsent(prompt.plugin.id, prompt.plugin.fingerprint).then(() => setPrompt(null), onError);
    };
    return <PluginConsent plugin={prompt.plugin} node={prompt.node} onDone={done} onError={onError} />;
  }
  return <Confirm spec={{
    title: t("phone.loginTitle"), body: t("phone.loginBody"), action: t("phone.loginAction"),
    run: () => api.setLaunchAtLogin(true),
  }} onDone={() => setPrompt(null)} onError={onError} />;
}
