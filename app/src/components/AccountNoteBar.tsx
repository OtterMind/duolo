import { useEffect, useState } from "react";
import { ArrowRightLeft, Hourglass, RotateCw, TriangleAlert, X } from "lucide-react";

import { useI18n } from "../i18n";
import { api, type AgentAccount, type Task } from "../lib/api";
import { accountLabel } from "./AccountPicker";
import { pluginName } from "../lib/plugins";
import { clock } from "../lib/usage";

/** Notes closed (task:event), remembered on this computer only. */
const KEY = "duolo.accountNote.dismissed";

function dismissed(): string[] {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return Array.isArray(saved) ? saved.filter((s): s is string => typeof s === "string") : [];
  } catch {
    return [];
  }
}

function dismiss(id: string) {
  try {
    localStorage.setItem(KEY, JSON.stringify([...dismissed(), id].slice(-100)));
  } catch {
    // Not remembered: shown again next time.
  }
}

/**
 * How the task's agent fares with its accounts (docs/design/task-accounts.md): waiting for usage to come back (goes on
 * by itself, or try now), couldn't start after switching (try again), or went on with another account (closable).
 */
export function AccountNoteBar({ task, onError }: { task: Task; onError(err: unknown): void }) {
  const { t, locale } = useI18n();
  const note = task.accountNote;
  const id = note ? `${task.id}:${note.seq}` : "";
  const [closed, setClosed] = useState(() => dismissed());
  const [busy, setBusy] = useState(false);
  const [accounts, setAccounts] = useState<AgentAccount[]>([]);
  const agent = note?.agent ?? "";
  const named = note?.kind === "switched" || note?.kind === "failed";
  useEffect(() => {
    if (!named) return;
    let live = true;
    api.agentAccounts(agent, task.id).then((list) => live && setAccounts(list), () => {});
    return () => {
      live = false;
    };
  }, [agent, named, task.id]);
  if (!note || (note.kind === "switched" && closed.includes(id))) return null;

  const name = (account: string) => {
    const at = accounts.findIndex((a) => a.id === account);
    const a = accounts[at];
    if (a) return accountLabel(t, a, at);
    return account === "" ? t("account.default") : t("account.unnamed", { n: "?" });
  };
  const restart = () => {
    setBusy(true);
    api.restartAgent(task.id).catch(onError).finally(() => setBusy(false));
  };
  // A task with its own account waits for it; this lets it go on with the others.
  const useOthers = () => {
    setBusy(true);
    api.setTaskAccount(task.id, null, true).catch(onError).finally(() => setBusy(false));
  };
  const who = pluginName(agent);

  let icon = <ArrowRightLeft size={14} strokeWidth={1.75} className="dim" />;
  let text: string;
  let action: { label: string; run(): void } | null = null;
  if (note.kind === "waiting") {
    icon = <Hourglass size={14} strokeWidth={1.75} className="dim" />;
    text = note.choose
      ? t("accountNote.choose", { agent: who })
      : note.signedOut
        ? t("accountNote.waitingSignedOut", { agent: who })
        : note.until != null
          ? t("accountNote.waitingUntil", { agent: who, time: clock(note.until / 1000, locale) })
          : t("accountNote.waiting", { agent: who });
    action = { label: t("accountNote.tryNow"), run: restart };
  } else if (note.kind === "failed") {
    icon = <TriangleAlert size={14} strokeWidth={1.75} className="dim" />;
    text = t("accountNote.failed", { agent: who, account: name(note.to) });
    action = { label: t("accountNote.tryAgain"), run: restart };
  } else if (note.from === note.to) {
    // Went on with the same account after waiting: usage is back (or it was signed in again), nothing was switched.
    text = t("accountNote.lineBack");
  } else {
    const said = note.signedOut
      ? note.apart ? "accountNote.switchedSignedOutApart" : "accountNote.switchedSignedOut"
      : note.apart ? "accountNote.switchedApart" : "accountNote.switched";
    text = t(said, { agent: who, from: name(note.from), to: name(note.to) });
  }

  return (
    <div className="fresh-session" role="status">
      {icon}
      <span className="grow">{text}</span>
      {note.kind === "waiting" && task.account != null && (
        <button className="btn small" onClick={useOthers} disabled={busy}>
          {t("accountNote.useOthers")}
        </button>
      )}
      {action && (
        <button className="btn small" onClick={action.run} disabled={busy}>
          <RotateCw size={12} strokeWidth={1.75} />
          {action.label}
        </button>
      )}
      {note.kind === "switched" && (
        <button
          className="icon-btn"
          title={t("freshSession.dismiss")}
          onClick={() => {
            dismiss(id);
            setClosed((c) => [...c, id]);
          }}
        >
          <X size={14} strokeWidth={1.75} />
        </button>
      )}
    </div>
  );
}
