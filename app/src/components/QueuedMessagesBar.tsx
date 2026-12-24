import { useState } from "react";
import { ArrowUp, Hourglass, X } from "lucide-react";

import { useT } from "../i18n";
import { api, type Agent } from "../lib/api";

/**
 * Shown when messages are queued in Duolo waiting to be delivered to this agent: it is starting, or an Enter would
 * answer a dialog on screen for the user. A draft in the input box doesn't hold them back (they go after it, as in
 * Orca). Lets the user cancel them.
 */
export function QueuedMessagesBar({
  task,
  agent,
  onError,
}: {
  task: number;
  agent: Agent;
  onError(err: unknown): void;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const count = agent.queuedMessages ?? 0;

  if (count <= 0) return null;

  const ref = { task, agent: agent.id };
  const act = (action: Promise<void>) => {
    setBusy(true);
    action.catch(onError).finally(() => setBusy(false));
  };

  return (
    <div className="fresh-session" role="status">
      <Hourglass size={14} strokeWidth={1.75} className="dim" />
      <span className="grow">
        {agent.queuedHeld ? t("chat.held", { agent: agent.name }) : t("queued.waiting", { n: count })}
      </span>
      {agent.queuedHeld && (
        <button
          className="icon-btn"
          title={t("chat.send")}
          aria-label={t("chat.send")}
          disabled={busy}
          onClick={() => act(api.flushQueued(ref))}
        >
          <ArrowUp size={14} strokeWidth={1.75} />
        </button>
      )}
      <button
        className="icon-btn"
        title={t("queued.cancel")}
        aria-label={t("queued.cancel")}
        disabled={busy}
        onClick={() => act(api.clearQueued(ref))}
      >
        <X size={14} strokeWidth={1.75} />
      </button>
    </div>
  );
}
