// The bar along the bottom of a task, in the terminal and in chat: who does the task (click to hand it off), what
// it may do, terminal or chat, the context to hand it, and on the right merging the task's branch.

import { useEffect, useRef, useState } from "react";
import {
  ArrowUpRight,
  Bell,
  ChevronDown,
  ChevronRight,
  GitMerge,
  GitPullRequest,
  MessagesSquare,
  SquareTerminal,
  TriangleAlert,
} from "lucide-react";
import { errorMessage, useT } from "../i18n";
import { api, isUnknownMethod, type Agent, type MergeCheck, type Permission, type Surface, type Task } from "../lib/api";
import { isLive } from "../lib/format";
import { terminalFor } from "../lib/terminals";
import { useDiff } from "../lib/useDiff";
import { AgentIcon } from "./AgentIcon";
import type { ConfirmSpec } from "./Confirm";
import { PermissionMenu, useLaunchSettings } from "./PermissionMenu";
import { MergeDialog, PrDialog } from "./PublishDialogs";
import { useReferences, useTaskContext } from "./TaskContext";

/** The same task-local activities appear beside the chat composer and in the terminal footer. */
export function TaskActivity() {
  const t = useT();
  const { sources, active, setActive } = useTaskContext();
  const items = Object.entries(sources)
    .filter(([id, s]) => s.activity && active !== id)
    .map(([id, s]) => ({ id, label: [s.title, s.activity].join(" · "), attention: s.attention }))
    .sort((a, b) => Number(!!b.attention) - Number(!!a.attention));
  const [first, ...rest] = items;
  const [expanded, setExpanded] = useState(false);
  const group = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!expanded) return;
    if (!rest.length) {
      setExpanded(false);
      return;
    }
    const outside = (e: Event) => {
      if (!group.current?.contains(e.target as Node)) setExpanded(false);
    };
    window.addEventListener("pointerdown", outside);
    window.addEventListener("focusin", outside);
    return () => {
      window.removeEventListener("pointerdown", outside);
      window.removeEventListener("focusin", outside);
    };
  }, [expanded, rest.length]);
  if (!first) return null;
  const open = (id: string) => {
    setExpanded(false);
    setActive(id);
  };
  return (
    <div
      className="task-activity"
      ref={group}
      onKeyDown={(e) => {
        if (expanded && e.key === "Escape") {
          e.stopPropagation();
          setExpanded(false);
          toggle.current?.focus();
        }
      }}
    >
      <button
        type="button"
        className={`ctx-activity ${first.attention ? "is-pending" : ""}`}
        title={first.label}
        aria-label={first.label}
        onClick={() => open(first.id)}
      >
        <Bell size={14} />
        <span className="ellipsis">{first.label}</span>
        <ChevronRight size={13} />
      </button>
      {!!rest.length && (
        <button
          ref={toggle}
          type="button"
          className="activity-more"
          title={t("common.more")}
          aria-label={t("common.more")}
          aria-expanded={expanded}
          onClick={(e) => {
            e.currentTarget.focus();
            setExpanded(!expanded);
          }}
        >
          +{rest.length}
        </button>
      )}
      {expanded && !!rest.length && (
        <div className="menu activity-list">
          {rest.map(({ id, label, attention }) => (
            <button key={id} type="button" className={`menu-item ${attention ? "need" : ""}`} onClick={() => open(id)}>
              {label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

interface FooterProps {
  task: Task;
  /** The agent the task page shows (the writer, or the first agent). */
  agent: Agent;
  /** References can be handed to it: a local terminal agent. */
  context: boolean;
  /** Duolo Bot: no branch to merge. */
  bot: boolean;
  onHandoff(): void;
  onConfirm(spec: ConfirmSpec): void;
  onCloseTask(): void;
  onError(err: unknown): void;
}

/** Keep the agent's controls reachable while the context selection uses the remaining width. */
export function TaskFooter(props: FooterProps) {
  const { task, agent, onError } = props;
  const t = useT();
  const chat = agent.surface === "chat";
  return (
    <footer className="task-footer">
      <div className="task-footer-main">
        <button className="foot-agent" title={t("task.writer", { agent: agent.name })} onClick={props.onHandoff}>
          <AgentIcon kind={agent.kind} size={14} />
          <span className="ellipsis">{agent.name}</span>
          <ChevronDown size={12} strokeWidth={1.75} className="dim" />
        </button>
        {agent.kind !== "shell" && agent.role === "writer" && (
          <FooterPermission task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />
        )}
        {agent.chat && <SurfaceSwitch task={task} agent={agent} onConfirm={props.onConfirm} onError={onError} />}
        {props.context && !chat && <TerminalContext agent={agent} onError={onError} />}
      </div>
      {/* In chat the composer shows them, right above. */}
      {!chat && <TaskActivity />}
      {!task.inPlace && !props.bot && agent.kind !== "shell" && (
        <MergeButton task={task} agent={agent} onCloseTask={props.onCloseTask} onError={onError} />
      )}
    </footer>
  );
}

/** Pick references to hand the terminal agent, and hand them over. */
function TerminalContext({ agent, onError }: { agent: Agent; onError(err: unknown): void }) {
  const t = useT();
  const { task, refs, take, unavailable } = useTaskContext();
  const key = { task: task.id, agent: agent.id };
  const focus = () => terminalFor(key)?.term.focus();
  const picker = useReferences({ returnFocus: focus });
  const [busy, setBusy] = useState(false);
  const ready = !unavailable && agent.status === "idle" && agent.session != null && !agent.setup;
  const insert = async () => {
    if (!ready || busy || !refs.length || agent.session == null) return;
    picker.close();
    setBusy(true);
    const restore = take();
    try {
      await api.insertContext(key, agent.session, refs);
      focus();
    } catch (err) {
      restore();
      onError(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      {picker.button}
      {picker.bar}
      {!!refs.length && (
        <span title={unavailable || t(ready ? "context.insert" : "error.contextWait")}>
          <button
            type="button"
            className="btn small ctx-insert"
            aria-label={t("context.insert")}
            disabled={!ready || busy}
            onClick={() => void insert()}
          >
            <span>{t("context.insert")}</span>
            <ArrowUpRight size={14} />
          </button>
        </span>
      )}
    </>
  );
}

/** The task's permission. In the terminal a running agent is restarted to take it, after asking. */
function FooterPermission({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const settings = useLaunchSettings();
  if (!settings) return null;
  const surface = agent.surface;
  const pick = async (permission: Permission | null) => {
    try {
      await api.setTaskPermission(task.id, permission);
    } catch (err) {
      return onError(err);
    }
    // A chat takes the new permission with its next turn.
    if (surface === "chat" || !isLive(agent.status)) return;
    onConfirm({
      title: t("permission.restartTitle", { agent: agent.name }),
      body: t("permission.restartBody", { agent: agent.name }),
      action: t("permission.restart"),
      run: () => api.setTaskPermission(task.id, permission, true),
    });
  };
  return (
    <PermissionMenu agent={agent.kind} surface={surface} chosen={task.permission} settings={settings} up onPick={(p) => void pick(p)} />
  );
}

/** Switch between terminal and chat: restart the other way and continue the same session. Asks first while
 *  the agent is working (that turn gets interrupted). */
function SurfaceSwitch({
  task,
  agent,
  onConfirm,
  onError,
}: {
  task: Task;
  agent: Agent;
  onConfirm(spec: ConfirmSpec): void;
  onError(err: unknown): void;
}) {
  const t = useT();
  const pick = (surface: Surface) => {
    if (surface === agent.surface) return;
    const busy = agent.status === "running" || agent.status === "needs_input";
    if (!busy) return void api.setSurface(task.id, surface).catch(onError);
    onConfirm({
      title: t(surface === "chat" ? "task.surfaceChatTitle" : "task.surfaceTerminalTitle"),
      body: t("task.surfaceBusyBody", { agent: agent.name }),
      action: t("task.switchWriterAction"),
      run: async () => {
        await api.setSurface(task.id, surface);
      },
    });
  };
  return (
    <div className="segmented" role="group">
      <button
        className={`icon-btn ${agent.surface === "terminal" ? "is-on" : ""}`}
        title={t("task.surfaceTerminal", { agent: agent.name })}
        onClick={() => pick("terminal")}
      >
        <SquareTerminal size={14} strokeWidth={1.75} />
      </button>
      <button
        className={`icon-btn ${agent.surface === "chat" ? "is-on" : ""}`}
        title={t("task.surfaceChat", { agent: agent.name })}
        onClick={() => pick("chat")}
      >
        <MessagesSquare size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
}

/**
 * Merging the task's branch, by what a merge would do now: nothing to merge disables it; conflicts hand the merge to
 * the agent (it merges the base in and resolves them); otherwise merge into the base. A pull request is always offered.
 * Checked again only when the result may have changed: the task's changes or its base changed, or a turn ended.
 */
function MergeButton({ task, agent, onCloseTask, onError }: { task: Task; agent: Agent; onCloseTask(): void; onError(err: unknown): void }) {
  const t = useT();
  const diff = useDiff(task.id);
  const stamp = diff ? `${diff.files}:${diff.insertions}:${diff.deletions}` : "";
  const running = agent.status === "running";
  const [check, setCheck] = useState<MergeCheck | null>(null);
  /** Why the check failed (no such base branch, for one): said on the disabled buttons. */
  const [failure, setFailure] = useState<string | null>(null);
  /** An older remote host can't check: merging is offered as it was before, and its dialog says what goes wrong. */
  const [unchecked, setUnchecked] = useState(false);
  const [checked, setChecked] = useState(0);
  const [dialog, setDialog] = useState<"merge" | "pr" | null>(null);
  /** The conflicts were handed to the agent: until the next check finds them gone, or its turn on them ends,
   * it's working on them. `worked` once it has been seen at work since. */
  const [asked, setAsked] = useState<{ signature: string; worked: boolean } | null>(null);
  /** The conflicts are on their way to the agent: one click sends them once. */
  const [sending, setSending] = useState(false);
  /** The task last checked: another task is checked at once, even while its agent works. */
  const loaded = useRef<number | null>(null);
  useEffect(() => {
    // While the agent works the result keeps changing: check once when the task opens, then when the turn ends.
    if (running && loaded.current === task.id) return;
    loaded.current = task.id;
    let alive = true;
    api.mergeCheck(task.id).then(
      (found) => {
        if (!alive) return;
        setCheck(found);
        setFailure(null);
        setUnchecked(false);
      },
      (err) => {
        if (!alive) return;
        setCheck(null);
        setUnchecked(isUnknownMethod(err));
        setFailure(isUnknownMethod(err) ? null : errorMessage(t, err));
      },
    );
    return () => {
      alive = false;
    };
  }, [task.id, task.base, stamp, running, checked]);
  const conflicts = check != null && check.base === task.base ? check.conflicts : [];
  const signature = conflicts.join("\n");
  useEffect(() => {
    if (asked != null && asked.signature !== signature) setAsked(null);
  }, [asked, signature]);
  /** The status the effect below last saw: a start failing is the status turning `failed`, not an old failure. */
  const lastStatus = useRef(agent.status);
  useEffect(() => {
    const before = lastStatus.current;
    lastStatus.current = agent.status;
    // Until the agent takes them up (a stopped one has to start first), they are still on their way; its turn
    // over (or its start failed) with the conflicts still there, they can be handed again. Also run when they are
    // handed: the agent may have been seen at work before the send returned.
    if (asked == null) return;
    if (running) {
      if (!asked.worked) setAsked({ ...asked, worked: true });
    } else if ((asked.worked && agent.status !== "needs_input") || (agent.status === "failed" && before !== "failed")) {
      setAsked(null);
    }
  }, [asked, agent.status]);
  const current = check != null && check.base === task.base ? check : null;
  // Always there, so it's clear where merging is; disabled, with the reason, while there is nothing to merge.
  const nothing = current != null && !current.ahead && !current.uncommitted;
  const blocked = !unchecked && (!current || nothing);
  const why = failure ?? (current ? t("changes.none", { base: task.base }) : undefined);
  const uncommitted = current?.uncommitted ?? false;
  const done = () => {
    setDialog(null);
    setChecked((n) => n + 1);
  };
  const dialogs = (
    <>
      {dialog === "merge" && <MergeDialog task={task} uncommitted={uncommitted} onDone={done} onCloseTask={onCloseTask} />}
      {dialog === "pr" && <PrDialog task={task} uncommitted={uncommitted} onDone={done} />}
    </>
  );
  const pr = (
    // A disabled button shows no tooltip in WebKit: the reason is on the span around it.
    // A failed check doesn't stop a pull request (a base that isn't a local branch may be on the remote): its
    // dialog reports its own errors.
    <span className="foot-merge-item" title={nothing ? why : t("changes.prHint")}>
      <button className="btn small" disabled={nothing || (!current && failure == null && !unchecked)} onClick={() => setDialog("pr")}>
        <GitPullRequest size={13} strokeWidth={1.75} />
        <span className="ellipsis">{t("merge.prButton")}</span>
      </button>
    </span>
  );
  if (conflicts.length > 0) {
    const files = conflicts.join(", ");
    // Handed over and not yet back: another click would ask again.
    const handing = asked?.signature === signature;
    const resolve = () => {
      const text = t("merge.resolveSay", { base: task.base, files });
      setSending(true);
      // As a message to the writer, which starts or resumes it when it isn't running.
      api
        .execute({ type: "send_message", task: task.id, text })
        .then((r) => (r.ok ? setAsked({ signature, worked: false }) : onError({ code: r.error ?? "internal" })), onError)
        .finally(() => setSending(false));
    };
    return (
      <div className="foot-merge">
        {pr}
        <button
          className="btn small is-conflict"
          disabled={handing || sending}
          title={t("merge.conflictTitle", { base: task.base, files, agent: agent.name })}
          onClick={resolve}
        >
          <TriangleAlert size={13} strokeWidth={1.75} />
          <span className="ellipsis">{t(handing ? "merge.resolving" : "merge.conflict", { agent: agent.name })}</span>
        </button>
        {dialogs}
      </div>
    );
  }
  return (
    <div className="foot-merge">
      {pr}
      <span className="foot-merge-item" title={blocked ? why : t("merge.hint", { base: task.base })}>
        <button className="btn small" disabled={blocked} onClick={() => setDialog("merge")}>
          <GitMerge size={13} strokeWidth={1.75} />
          <span className="ellipsis">{t("merge.button")}</span>
        </button>
      </span>
      {dialogs}
    </div>
  );
}
