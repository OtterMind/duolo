import { useCallback, useEffect, useRef, useState } from "react";
import { errorMessage, useT } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { useViewPlugin } from "../lib/bundledPlugins";
import { isLive } from "../lib/format";
import { requestShell } from "../lib/shellPanel";
import { onTerminalFontSizeChange } from "../lib/terminalFont";
import * as terminals from "../lib/terminals";
import { WallpaperLayer } from "./WallpaperLayer";

/** Wait for pane resizing to settle before asking the PTY to redraw. */
const RESIZE_SETTLE_MS = 150;

export function AgentTerminal({ task, agent, onError }: { task: Task; agent: Agent; onError(err: unknown): void }) {
  const t = useT();
  const terminalEnabled = useViewPlugin("terminal") != null;
  const host = useRef<HTMLDivElement>(null);
  const ref = { task: task.id, agent: agent.id };
  const [starting, setStarting] = useState(false);
  // Keep startup failures visible until the user retries.
  const [failure, setFailure] = useState<string | null>(null);
  const live = isLive(agent.status);
  const ended = agent.status === "exited" || agent.status === "failed";
  // Quit right after starting: it most likely could not start, and what it printed may be lost (macOS).
  const early = ended && agent.kind !== "shell" && agent.earlyExit != null;
  const tryInShell = useCallback(async () => {
    try {
      const shell = await api.openLaunchShell(task.id, agent.id);
      requestShell(task.id, { show: shell });
    } catch (err) {
      setFailure(errorMessage(t, err));
    }
  }, [task.id, agent.id, t]);

  // Mount the persistent xterm instance and follow the pane size.
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const unmount = terminals.mount(ref, el);
    let last = "";
    const resize = () => {
      const size = terminals.fit(ref);
      if (!size) return;
      const key = `${size.rows}x${size.cols}`;
      if (key !== last) {
        last = key;
        void api.resize(ref, size.rows, size.cols);
      }
    };
    resize();
    terminals.terminalFor(ref).term.focus();
    // Resize once after a drag so repeated redraws do not corrupt the scrollback.
    let timer = 0;
    const observer = new ResizeObserver(() => {
      window.clearTimeout(timer);
      timer = window.setTimeout(resize, RESIZE_SETTLE_MS);
    });
    observer.observe(el);
    // A font size change also changes the dimensions in cells.
    const refit = () => { requestAnimationFrame(resize); };
    const offFontSize = onTerminalFontSizeChange(refit);
    window.addEventListener("duolo:terminal-font", refit);
    return () => {
      window.clearTimeout(timer);
      observer.disconnect();
      offFontSize();
      window.removeEventListener("duolo:terminal-font", refit);
      unmount();
    };
  }, [task.id, agent.id]);

  const start = useCallback(async () => {
    setStarting(true);
    setFailure(null);
    try {
      await api.startAgent(ref);
      terminals.terminalFor(ref).term.focus();
    } catch (err) {
      setFailure(errorMessage(t, err));
    } finally {
      setStarting(false);
    }
  }, [task.id, agent.id, t]);

  // Clear the previous error if the agent was started elsewhere.
  useEffect(() => {
    if (agent.status !== "not_started") setFailure(null);
  }, [agent.status]);

  // Start a missing session or subscribe to the current one.
  useEffect(() => {
    if (agent.session != null) {
      terminals.attach(ref, agent.session).catch(onError);
    } else if (agent.status === "not_started" && !starting && !failure) {
      void start();
    }
  }, [agent.session, agent.status, task.id, agent.id]);

  return (
    <div className="terminal-wrap" data-part="terminal">
      <WallpaperLayer region="terminal" />
      <div ref={host} className="terminal" />
      {(starting || agent.status === "not_started") && !live && !failure && (
        <div className="terminal-note">{t("task.starting", { agent: agent.name })}</div>
      )}
      {failure && !live && !starting && (
        <div className="terminal-ended">
          <span>{failure}</span>
          <button className="btn primary" onClick={() => void start()}>
            {t("task.retryStart")}
          </button>
        </div>
      )}
      {early && (
        <div className="terminal-ended">
          <span>{t("task.agentQuitEarly", { agent: agent.name, code: agent.earlyExit ?? 0 })}</span>
          <button className="btn primary" onClick={() => void start()} disabled={starting}>
            {t("task.retryStart")}
          </button>
          {terminalEnabled && (
            <button className="btn" onClick={() => void tryInShell()} title={t("task.tryInShellHint")}>
              {t("task.tryInShell")}
            </button>
          )}
        </div>
      )}
      {ended && !early && (
        <div className="terminal-ended">
          <span>
            {agent.kind === "shell"
              ? t(agent.status === "failed" ? "shell.failed" : "shell.exited")
              : t(agent.status === "failed" ? "task.agentFailed" : "task.agentExited", { agent: agent.name })}
          </span>
          <button className="btn primary" onClick={() => void start()} disabled={starting}>
            {t(agent.kind === "shell" ? "shell.reopen" : "task.resume")}
          </button>
          {/* Keep the agent session available when the user opens a shell alongside it. */}
          {terminalEnabled && agent.kind !== "shell" && (
            <button className="btn" onClick={() => requestShell(task.id, "new")}>
              {t("shell.openHere")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
