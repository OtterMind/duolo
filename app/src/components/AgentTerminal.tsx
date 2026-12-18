import { useCallback, useEffect, useRef, useState } from "react";
import { errorCode, errorMessage, useT } from "../i18n";
import { api, type Agent, type Task } from "../lib/api";
import { isLive } from "../lib/format";
import { useHosts } from "../lib/hosts";
import { onSetupReady, requestSetup } from "../lib/setup";
import { requestShell } from "../lib/shellPanel";
import { onTerminalFontSizeChange } from "../lib/terminalFont";
import * as terminals from "../lib/terminals";
import { WallpaperLayer } from "./WallpaperLayer";

/** Wait for pane resizing to settle before asking the PTY to redraw. */
const RESIZE_SETTLE_MS = 150;

export function AgentTerminal({ task, agent, onHandoff, onError }: {
  task: Task;
  agent: Agent;
  /** Hands the task to another agent (offered when this one was removed). */
  onHandoff?(): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const host = useRef<HTMLDivElement>(null);
  const ref = { task: task.id, agent: agent.id };
  const [starting, setStarting] = useState(false);
  // Keep startup failures visible until the user retries.
  const [failure, setFailure] = useState<string | null>(null);
  // It failed to start because the user removed this agent (Settings): starting it again won't help.
  const [gone, setGone] = useState(false);
  // Its command isn't on this computer: offer to install it (then it starts by itself).
  const [missing, setMissing] = useState(false);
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
    if (!el || terminals.isClosedShell(ref)) return;
    const unmount = terminals.mount(ref, el, task.host != null);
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
    terminals.terminalFor(ref)?.term.focus();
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
    if (terminals.isClosedShell(ref)) return;
    setStarting(true);
    setFailure(null);
    try {
      await api.startAgent(ref);
      terminals.terminalFor(ref)?.term.focus();
    } catch (err) {
      setGone(errorCode(err) === "unknownAgent");
      setMissing(errorCode(err) === "commandNotFound" && task.host == null);
      setFailure(errorMessage(t, err));
    } finally {
      setStarting(false);
    }
  }, [task.id, agent.id, t]);

  // Installed from here: start it.
  useEffect(
    () => onSetupReady((kind) => missing && kind === agent.kind && void start()),
    [missing, agent.kind, start],
  );

  // Clear the previous error if the agent was started elsewhere.
  useEffect(() => {
    if (agent.status !== "not_started") setFailure(null);
  }, [agent.status]);

  // Start a missing session or subscribe to the current one (and re-attach after a persistent server reconnects).
  const remoteHost = useHosts().find((h) => h.id === task.host);
  const hostReady = !task.host || remoteHost?.status.state === "connected";
  const hostGeneration = remoteHost?.generation ?? 0;
  useEffect(() => {
    if (!hostReady) return;
    if (agent.session != null) {
      terminals.attach(ref, agent.session).catch(onError);
    } else if (agent.status === "not_started" && !starting && !failure) {
      void start();
    }
  }, [agent.session, agent.status, task.id, agent.id, hostReady, hostGeneration]);

  return (
    <div className="terminal-wrap" data-part="terminal">
      <WallpaperLayer region="terminal" />
      <div ref={host} className="terminal" />
      {(starting || agent.status === "not_started") && !live && !failure && (
        <div className="terminal-note">{t("task.starting", { agent: agent.name })}</div>
      )}
      {failure && !live && !starting && (
        <div className="terminal-ended">
          <span>{gone ? t("task.agentRemoved", { agent: agent.name }) : failure}</span>
          {gone ? (
            onHandoff && (
              <button className="btn primary" onClick={onHandoff}>
                {t("handoff.button")}
              </button>
            )
          ) : (
            <>
              {missing && (
                <button className="btn primary" onClick={() => requestSetup(agent.kind)}>
                  {t("task.installAgent", { agent: agent.name })}
                </button>
              )}
              <button className={missing ? "btn" : "btn primary"} onClick={() => void start()}>
                {t("task.retryStart")}
              </button>
            </>
          )}
        </div>
      )}
      {early && (
        <div className="terminal-ended">
          <span>{t("task.agentQuitEarly", { agent: agent.name, code: agent.earlyExit ?? 0 })}</span>
          <button className="btn primary" onClick={() => void start()} disabled={starting}>
            {t("task.retryStart")}
          </button>
          <button className="btn" onClick={() => void tryInShell()} title={t("task.tryInShellHint")}>
            {t("task.tryInShell")}
          </button>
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
          {agent.kind !== "shell" && (
            <button className="btn" onClick={() => requestShell(task.id, "new")}>
              {t("shell.openHere")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
