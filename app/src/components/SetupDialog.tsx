import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { CircleCheck, Copy, ExternalLink, Sparkles, TriangleAlert } from "lucide-react";

import { errorMessage, useT } from "../i18n";
import { api, type Check, type SetupExit, type SetupStep } from "../lib/api";
import { agentOptions, firstSetupStep, type AgentOption } from "../lib/agents";
import { notifySetupReady } from "../lib/setup";
import { terminalFamily, terminalTheme } from "../lib/terminals";
import { AgentIcon } from "./AgentIcon";
import { LocateAgent } from "./LocateAgent";

/** A failed install also says who could still install it: an agent on this computer (`helpers`), or the user's AI. */
type Phase = { kind: "running" } | { kind: "done" } | { kind: "failed"; why: string; helpers?: string[] };

/** 登录时隔多久查一次登录了没有。 */
const SIGN_IN_POLL_MS = 3000;

const TITLE = {
  install: "setup.installTitle",
  update: "setup.updateTitle",
  login: "setup.signInTitle",
  chatLogin: "setup.signInTitle",
  fix: "setup.fixTitle",
} as const satisfies Record<SetupStep, string>;

/** Why an install failed, by cause (see `SetupExit.cause`). */
const CAUSE = {
  nodeNeeded: "setup.cause.nodeNeeded",
  nodeMissing: "setup.cause.nodeMissing",
  nodeTooOld: "setup.cause.nodeTooOld",
  permission: "setup.cause.permission",
  network: "setup.cause.network",
} as const satisfies Record<NonNullable<SetupExit["cause"]>, string>;

/**
 * One-click install, update and sign-in: runs the commands the plugin declares in a terminal in the window (as T3
 * Code and Orca do). Only a first install can lead into sign-in. Updates end after the version check, even when
 * the agent is signed out.
 * When it fails, the terminal's output stays, showing why.
 * An install that failed (docs/design/agent-auto-setup.md) can be handed to another agent on this computer, in this
 * same terminal, or copied for the user's own AI.
 */
export function SetupDialog({
  agent,
  account,
  step,
  chat,
  checkEnv,
  onClose: close,
}: {
  agent: AgentOption;
  /** 只登录这个账号（`new` 是新添加一个，见 `api.setupStart`）。 */
  account?: string;
  /** 从哪一步开始；没给时按现状决定。 */
  step?: SetupStep;
  /** With `chatLogin`: the task whose chat-mode writer offered the sign-in method `method`. */
  chat?: { task: number; method: string };
  /** Checks the environment again after each step, through the app's check so a later one isn't undone (null when it failed). */
  checkEnv(): Promise<Check[] | null>;
  onClose(): void;
}) {
  const t = useT();
  // A helper can repair either operation, and the environment check can change the agent's reported status.
  const [initialStep] = useState(() => step ?? (account === undefined ? firstSetupStep(agent) : "login"));
  /** 第几次运行哪一步：换一步、重试都是新的一次，开一个新终端。 */
  const [run, setRun] = useState<{ step: SetupStep; n: number; helper?: string }>({
    step: initialStep,
    n: 0,
  });
  /** 登录的账号：新添加的开始后换成它的文件夹，重试时还登录这一个。 */
  const target = useRef(account);
  /** 这次新添加的账号：没登录好就关掉时删掉，不留下空的账号。 */
  const added = useRef<string | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "running" });
  /** The last environment check: the names of the agents that could help. */
  const [env, setEnv] = useState<Check[] | null>(null);
  const [copied, setCopied] = useState(false);
  /** The program the user chose is being checked: starting anything else now would be cut off by its answer. */
  const [locating, setLocating] = useState(false);
  /** What "Copy for your AI" copies, fetched when the install fails: the click must write it at once (WebKit). */
  const [aiPrompt, setAiPrompt] = useState<string | null>(null);
  /** Helpers asked already: each is offered once, so two can't take turns. */
  const asked = useRef(new Set<string>());
  const host = useRef<HTMLDivElement>(null);
  const done = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!host.current) return;
    const { step } = run;
    setCopied(false);
    setAiPrompt(null);
    const term = new Terminal({
      fontFamily: terminalFamily(),
      fontSize: 12.5,
      lineHeight: 1.2,
      cursorStyle: "bar",
      allowTransparency: true,
      scrollback: 2000,
      theme: terminalTheme(),
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current);
    fit.fit();
    term.focus();
    const input = term.onData((data) => void api.setupWrite(data).catch(() => {}));
    const resize = new ResizeObserver(() => {
      fit.fit();
      void api.setupResize(term.rows, term.cols).catch(() => {});
    });
    resize.observe(host.current);
    let current = true;
    let finished = false;
    const finish = (exit: Omit<SetupExit, "run">) => {
      if (!current || finished) return;
      finished = true;
      void next(step, exit);
    };
    // 先订阅再开始：命令出错时可能马上就结束了。只认这次开始的那个（事件带着第几次）。
    let runId: number | null = null;
    // It can end before `setupStart` answers (a command that can't start): kept until the run is known.
    const early: SetupExit[] = [];
    const exited = listen<SetupExit>("setup-exit", (e) => {
      if (runId === null) early.push(e.payload);
      else if (e.payload.run === runId) finish(e.payload);
    });
    void exited
      .then(() =>
        api.setupStart(
          agent.id,
          step,
          target.current,
          term.rows,
          term.cols,
          (bytes) => term.write(bytes),
          chat,
          run.helper,
        ),
      )
      .then((started) => {
        runId = started.run;
        if (started.account) target.current = added.current = started.account;
        const ended = early.find((exit) => exit.run === started.run);
        if (ended) finish(ended);
      })
      .catch((err: unknown) => current && setPhase({ kind: "failed", why: String(err) }));
    // 登录：浏览器授权完，有的 CLI 不会自己退出（Windows 上的 Codex，Orca 也是这么处理的）。查到登录了就算完成。
    const poll =
      step === "login" && agent.canSignIn
        ? window.setInterval(() => {
            void api.setupSignedIn(agent.id, target.current).then((ok) => {
              if (ok !== true || !current || finished) return;
              void api.setupStop().catch(() => {});
              finish({ success: true });
            }, () => {});
          }, SIGN_IN_POLL_MS)
        : undefined;
    return () => {
      current = false;
      window.clearInterval(poll);
      input.dispose();
      resize.disconnect();
      void exited.then((f) => f());
      void api.setupStop().catch(() => {});
      term.dispose();
    };
  }, [run]);

  /** A step ended: checks the environment again and picks the next step. */
  const next = async (finished: SetupStep, exit: Omit<SetupExit, "run">) => {
    const { success } = exit;
    // Signed in the way the chat offered: that task's chat starts again (also when it sits idle, refused a turn),
    // and no other; whether it worked shows there.
    if (finished === "chatLogin") {
      if (!success || !chat) return setPhase({ kind: "failed", why: t("setup.failed") });
      try {
        await api.chatSignIn(chat.task, chat.method);
        setPhase({ kind: "done" });
      } catch (err) {
        setPhase({ kind: "failed", why: errorMessage(t, err) });
      }
      return;
    }
    const env = await checkEnv();
    setEnv(env);
    const fresh = env && agentOptions(env).find((a) => a.id === agent.id);
    // Another agent may have installed it, whatever it ended with; one still too old (a failed update) isn't.
    const installing = finished === "install" || finished === "update" || finished === "fix";
    // Nor is one that still only chats: what was to be installed is its terminal interface.
    if (!success && !(finished === "fix" && fresh?.installed && !fresh.tooOld && !fresh.part)) {
      const why = exit.cause ? t(CAUSE[exit.cause], { agent: agent.name, need: exit.detail ?? "" }) : t("setup.failed");
      return setPhase({ kind: "failed", why, helpers: installing ? (exit.helpers ?? []) : undefined });
    }
    // 登录某个账号：只看这个账号登录好了没有。
    if (account !== undefined) {
      const ok = await api.setupSignedIn(agent.id, target.current).catch(() => null);
      if (ok === false) return setPhase({ kind: "failed", why: t("setup.failed") });
      added.current = null;
      setPhase({ kind: "done" });
      notifySetupReady(agent.id);
      return;
    }
    if (!fresh?.installed || (installing && (fresh.tooOld || fresh.part))) {
      const why = fresh?.tooOld
        ? t("newTask.tooOld", fresh.tooOld)
        : t("setup.notFound", { agent: fresh?.installed && fresh.part ? fresh.part.command : agent.name });
      return setPhase({ kind: "failed", why, helpers: installing ? (exit.helpers ?? []) : undefined });
    }
    const needsSignIn = initialStep === "install" && installing && fresh.canSignIn && fresh.signedIn !== true;
    if (needsSignIn) return setRun((r) => ({ step: "login", n: r.n + 1 }));
    if (finished === "login" && fresh.signedIn === false) return setPhase({ kind: "failed", why: t("setup.failed") });
    setPhase({ kind: "done" });
    notifySetupReady(agent.id, env?.find((c) => c.kind === "agent" && c.agent === agent.id));
  };

  useEffect(() => {
    if (phase.kind === "done") done.current?.focus();
  }, [phase.kind]);

  const offersHelp = phase.kind === "failed" && phase.helpers !== undefined;
  useEffect(() => {
    if (!offersHelp) return;
    let current = true;
    void api.setupAiPrompt(agent.id).then((text) => current && setAiPrompt(text), () => {});
    return () => {
      current = false;
    };
  }, [offersHelp, run]);

  const onClose = () => {
    if (added.current) void api.removeAccount(agent.id, added.current).catch(() => {});
    close();
  };

  const nameOf = (id: string | undefined) => agentOptions(env).find((a) => a.id === id)?.name ?? id ?? "";
  // Another agent installs it, in this terminal: the first that hasn't tried yet.
  const helper = phase.kind === "failed" ? phase.helpers?.find((id) => !asked.current.has(id)) : undefined;
  const askHelper = (id: string) => {
    asked.current.add(id);
    setPhase({ kind: "running" });
    setRun((r) => ({ step: "fix", helper: id, n: r.n + 1 }));
  };
  // What went wrong with a way of getting help shows where why it failed did.
  const helpFailed = (err: unknown) =>
    setPhase({ kind: "failed", why: errorMessage(t, err), helpers: phase.kind === "failed" ? phase.helpers : [] });
  const copyForAi = async () => {
    if (aiPrompt === null) return;
    try {
      await navigator.clipboard.writeText(aiPrompt);
      setCopied(true);
    } catch (err) {
      helpFailed(err);
    }
  };

  const adding = account === "new";
  const title =
    // Duolo only knows the agent's own sign-in ended, not that it worked: keep the step's title.
    phase.kind === "done" && run.step !== "chatLogin"
      ? t(adding ? "account.added" : "setup.ready", { agent: agent.name })
      : t(adding ? "account.addTitle" : TITLE[run.step], { agent: agent.name, helper: nameOf(run.helper) });
  const hint = adding
    ? t("account.addHint", { agent: agent.name })
    : {
        install: t("setup.installHint", { command: agent.install }),
        update: t("setup.updateHint", { agent: agent.name }),
        login: t("setup.signInHint", { agent: agent.name }),
        chatLogin: t("setup.chatLoginHint", { agent: agent.name }),
        fix: t("setup.fixHint", { helper: nameOf(run.helper) }),
      }[run.step];

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && phase.kind !== "running" && onClose()}>
      <div className="dialog setup-dialog" role="dialog" aria-label={title}>
        <h2 className="setup-title">
          <AgentIcon kind={agent.id} size={16} />
          {title}
        </h2>
        <p>{hint}</p>
        <div ref={host} className="setup-terminal" />
        {phase.kind === "done" && (
          <p className="setup-result">
            <CircleCheck size={15} strokeWidth={1.75} className="ok" />
            {t(
              run.step === "chatLogin"
                ? "setup.chatLoginDone"
                : account !== undefined
                  ? "account.addedBody"
                  : initialStep !== "update" && agent.canSignIn
                    ? "setup.readyBody"
                    : "setup.readyInstalledBody",
              { agent: agent.name },
            )}
          </p>
        )}
        {phase.kind === "failed" && (
          <p className="setup-result">
            <TriangleAlert size={15} strokeWidth={1.75} className="warn" />
            {phase.why}
          </p>
        )}
        {phase.kind === "failed" && phase.helpers && (!agent.installed || agent.part) && !agent.tooOld && (
          // Installed after all, where Duolo doesn't look: goes on as after an install that worked.
          <div className="setup-help">
            <span className="settings-hint">{t("agentLocate.hint")}</span>
            <LocateAgent
              agent={agent}
              onBusy={setLocating}
              onLocated={() => void next("install", { success: true })}
              onError={helpFailed}
            />
          </div>
        )}
        {phase.kind === "failed" && phase.helpers && (
          <div className="setup-help">
            <span className="setup-help-title">{t("setup.helpTitle")}</span>
            {helper && (
              <button className="btn small" disabled={locating} onClick={() => askHelper(helper)}>
                <Sparkles size={13} strokeWidth={1.75} />
                {t("setup.askHelper", { helper: nameOf(helper), agent: agent.name })}
              </button>
            )}
            <button className="btn small" disabled={aiPrompt === null} onClick={() => void copyForAi()}>
              <Copy size={13} strokeWidth={1.75} />
              {t(copied ? "setup.aiPromptCopied" : "setup.copyForAi")}
            </button>
            {agent.app && agent.appOpens && (
              <button className="btn small" onClick={() => void api.openAgentApp(agent.id).catch(helpFailed)}>
                <ExternalLink size={13} strokeWidth={1.75} />
                {t("setup.openApp", { app: agent.app })}
              </button>
            )}
            {copied && (
              <span className="setup-help-note">{t(agent.app ? "setup.pasteIntoApp" : "setup.pasteIntoAi", { app: agent.app })}</span>
            )}
          </div>
        )}
        <div className="dialog-actions">
          {phase.kind === "running" && (
            <button className="btn" onClick={onClose}>
              {t("common.cancel")}
            </button>
          )}
          {phase.kind === "failed" && (
            <>
              <button className="btn" onClick={onClose}>
                {t("common.collapse")}
              </button>
              <button
                className="btn primary"
                disabled={locating}
                onClick={() => {
                  setPhase({ kind: "running" });
                  setRun((r) => ({ ...r, n: r.n + 1 }));
                }}
              >
                {t("setup.retry")}
              </button>
            </>
          )}
          {phase.kind === "done" && (
            <button ref={done} className="btn primary" onClick={onClose}>
              {t("setup.done")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
