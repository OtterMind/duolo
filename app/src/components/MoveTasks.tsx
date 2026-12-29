import { useEffect, useRef, useState } from "react";

import { useI18n } from "../i18n";
import { api, type Snapshot, type Task } from "../lib/api";
import { allTasks, listOf, writerOf } from "../lib/format";
import { taskOn } from "../lib/hosts";
import { useModalFocus } from "../lib/modal";
import { pluginsOn } from "../lib/plugins";
import { AgentIcon } from "./AgentIcon";

/** The user chose another account for an agent: `name` is what the lists call it, `task` one on the same host. */
export interface AccountSwitch {
  agent: string;
  account: string;
  name: string;
  task?: number;
}

const CHOSEN = "duolo:account-chosen";

/** Asks whether the agents still running with another account go on with the one just chosen. */
export function offerToMove(change: AccountSwitch) {
  window.dispatchEvent(new CustomEvent(CHOSEN, { detail: change }));
}

/**
 * Tasks whose agent keeps running with the account it started with. Not those with an account of their own, nor those
 * waiting for usage: choosing an account already sends them on.
 */
function leftBehind(snap: Snapshot | null, change: AccountSwitch): Task[] {
  // By its number: the task may have been closed meanwhile.
  const host = change.task === undefined ? undefined : taskOn(change.task)?.host;
  // A Duolo there too old to bring them over: it says nothing about its agents' sessions either.
  if (host && pluginsOn(host).find((p) => p.id === change.agent)?.sessionsApart === undefined) return [];
  return allTasks(snap).filter((task) => {
    const writer = writerOf(task);
    return (
      task.host === host &&
      writer?.kind === change.agent &&
      task.account === null &&
      task.startedAccount !== undefined &&
      task.startedAccount !== change.account &&
      task.accountNote?.kind !== "waiting"
    );
  });
}

/**
 * After choosing another account: the conversations still running with an earlier one, to bring over or leave there.
 * Without any, nothing shows.
 */
export function MoveTasks({ snap, onError }: { snap: Snapshot | null; onError(err: unknown): void }) {
  const latest = useRef(snap);
  latest.current = snap;
  const [asked, setAsked] = useState<{ n: number; change: AccountSwitch; tasks: Task[] } | null>(null);
  useEffect(() => {
    let n = 0;
    const ask = (e: Event) => {
      const change = (e as CustomEvent<AccountSwitch>).detail;
      const tasks = leftBehind(latest.current, change);
      setAsked(tasks.length > 0 ? { n: ++n, change, tasks } : null);
    };
    window.addEventListener(CHOSEN, ask);
    return () => window.removeEventListener(CHOSEN, ask);
  }, []);
  if (!asked) return null;
  // Then each one starts a new session.
  const apart = !!pluginsOn(asked.tasks[0].host).find((p) => p.id === asked.change.agent)?.sessionsApart;
  // Chosen again while it is open: asked anew, with ticks of its own, and the one before doesn't close it.
  const onDone = () => setAsked((now) => (now === asked ? null : now));
  return <MoveDialog key={asked.n} change={asked.change} apart={apart} tasks={asked.tasks} onDone={onDone} onError={onError} />;
}

function MoveDialog({ change, apart, tasks, onDone, onError }: {
  change: AccountSwitch;
  apart: boolean;
  tasks: Task[];
  onDone(): void;
  onError(err: unknown): void;
}) {
  const { t, locale } = useI18n();
  const drafts = tasks.filter((task) => writerOf(task)?.inputHeld);
  // A finished conversation is left where it can be read on, unless the user wants it started anew; one with something
  // typed and not sent, where that is.
  const [left, setLeft] = useState<ReadonlySet<number>>(
    () => new Set([...drafts, ...(apart ? tasks.filter((task) => writerOf(task)?.status === "idle") : [])].map((task) => task.id)),
  );
  const [moving, setMoving] = useState(false);
  // The dialog takes the keys: its button can't while nothing is ticked, and they would reach the agent behind.
  const dialog = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  useModalFocus(dialog);
  useEffect(() => button.current?.focus(), []);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      if (!moving) onDone();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [moving, onDone]);

  const picked = tasks.filter((task) => !left.has(task.id));
  const toggle = (id: number) =>
    setLeft((now) => {
      const next = new Set(now);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  const move = async () => {
    setMoving(true);
    // One that can't start again doesn't keep the others from moving.
    // Ticked though it was named as having something unsent: the user knows. Typed since (on a phone), it stays.
    for (const task of picked) {
      const writer = { task: task.id, agent: writerOf(task)!.id };
      await api.followChosenAccount(writer, change.account, drafts.includes(task)).catch(onError);
    }
    onDone();
  };

  return (
    <div className="scrim" onMouseDown={() => !moving && onDone()}>
      <div ref={dialog} tabIndex={-1} className="dialog" role="dialog" aria-modal="true" aria-labelledby="move-tasks-title"
        onMouseDown={(e) => e.stopPropagation()}>
        <h2 id="move-tasks-title">{t("account.moveTitle", { account: change.name })}</h2>
        <p>{t(apart ? "account.moveBodyApart" : "account.moveBody")}</p>
        {drafts.length > 0 && <p>{t("account.moveDrafts", { tasks: listOf(locale, drafts.map((task) => task.title)) })}</p>}
        <div className="move-tasks">
          {tasks.map((task) => {
            const writer = writerOf(task)!;
            return (
              <label key={task.id} className="move-task">
                <input type="checkbox" checked={!left.has(task.id)} disabled={moving} onChange={() => toggle(task.id)} />
                <AgentIcon kind={writer.kind} size={14} />
                <span className="grow ellipsis" title={task.title}>{task.title}</span>
                <span className="meta">{t(`status.${writer.status}`)}</span>
              </label>
            );
          })}
        </div>
        <div className="dialog-actions">
          <button className="btn" disabled={moving} onClick={onDone}>
            {t("account.moveKeep")}
          </button>
          <button ref={button} className="btn primary" disabled={moving || picked.length === 0} onClick={() => void move()}>
            {moving ? t("common.pleaseWait") : t("account.move")}
          </button>
        </div>
      </div>
    </div>
  );
}
